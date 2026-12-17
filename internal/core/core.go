// Package core ties the vault, live CLI locations, desktop apps, remotes and
// dial's runtime state together: import, reconcile, switch, refresh, prune and meter.
package core

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/lock"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/procs"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/tokens"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

// MinLiveSwapVersion is the first Claude Code that re-reads its credential
// store when it changes; older running sessions can write the previous
// login back at their next refresh.
const MinLiveSwapVersion = "2.1.296"

type Core struct {
	Vault  *vault.Vault
	Config state.Config
	// Warnings collects non-fatal notes for the caller to display.
	Warnings []string
}

func New() *Core {
	return &Core{Vault: vault.Open(), Config: state.LoadConfig()}
}

func (c *Core) warn(format string, a ...any) {
	c.Warnings = append(c.Warnings, fmt.Sprintf(format, a...))
}

// Lock serialises every mutation of live credentials or the vault.
func (c *Core) Lock() (*lock.Lock, error) {
	return lock.Acquire(filepath.Join(paths.DialHome(), ".lock"), 30*time.Second)
}

func NewLineage() string {
	b := make([]byte, 8)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// ClaudePlan renders subscriptionType + rateLimitTier, e.g. "max 5x".
func ClaudePlan(sub, tier string) string {
	sub = strings.ToLower(sub)
	t := strings.ToLower(tier)
	for _, m := range []string{"20x", "5x"} {
		if strings.Contains(t, "max_"+m) {
			if sub == "" || sub == "max" {
				return "max " + m
			}
			return sub + " · max " + m
		}
	}
	return sub
}

// clearStaleUsage removes any cached usage error / expired verdict for p
// whenever fresh or newer credentials are persisted (login, seed, import, sync).
func (c *Core) clearStaleUsage(p vault.Profile) {
	cache := usage.LoadCache()
	if r, ok := cache.Get(p.Ref()); ok && (r.Error != "" || r.AuthState == usage.AuthExpired || r.AuthState == usage.AuthLoggedOut || r.RefreshBackoffUntil != nil || r.RetryAfter != nil) {
		r.Error = ""
		r.AuthState = usage.AuthOK
		r.Stale = false
		r.RetryAfter = nil
		r.RefreshBackoffUntil = nil
		r.RefreshFailures = 0
		r.TokenFP = c.ProfileTokenFP(p)
		if len(r.Windows) == 0 {
			cache.Delete(p.Ref())
		} else {
			cache.Put(p.Ref(), r)
		}
		_ = cache.Save()
	}
}

// markExpired records ExpiredSince on p (if not already set) so the 5-day
// auto-prune countdown begins cleanly without resetting on subsequent checks.
func (c *Core) markExpired(p vault.Profile) {
	cur, err := c.Vault.Get(p.Provider, p.ID)
	if err != nil || cur.ExpiredSince != nil {
		return
	}
	now := time.Now().UTC()
	cur.ExpiredSince = &now
	_ = c.Vault.Save(cur)
}

// markHealthy clears ExpiredSince and records a refresh/auth timestamp on p.
func (c *Core) markHealthy(p vault.Profile, refreshFP string, isFreshAuth bool, newPlan string) vault.Profile {
	cur, err := c.Vault.Get(p.Provider, p.ID)
	if err != nil {
		cur = p
	}
	now := time.Now().UTC()
	changed := false
	if cur.ExpiredSince != nil {
		cur.ExpiredSince = nil
		changed = true
	}
	if refreshFP != "" && !cur.HasRefreshFP(refreshFP) {
		cur.RememberRefreshFP(refreshFP)
		changed = true
	}
	if isFreshAuth {
		cur.LastAuthAt = &now
		cur.LastRefreshedAt = &now
		cur.CooldownUntil = nil
		changed = true
	}
	if newPlan != "" && !strings.EqualFold(cur.Plan, newPlan) {
		cur.Plan = newPlan
		changed = true
	}
	if changed {
		_ = c.Vault.Save(cur)
	}
	return cur
}

// ---------------------------------------------------------------- Claude

// ImportClaude stores the login found in t, creating or updating the matching
// profile. Identity is derived from the credential itself, never .claude.json.
func (c *Core) ImportClaude(ctx context.Context, t claude.Target, label, origin string) (vault.Profile, bool, error) {
	o, err := t.ReadOAuth()
	if err != nil {
		return vault.Profile{}, false, err
	}
	if !o.HasLogin() {
		return vault.Profile{}, false, errors.New("no Claude login found (add one in Dial or run `dial add claude`)")
	}
	id := c.identifyClaude(ctx, o, true)
	if id.Key == "" && o.AccessExpired() {
		if len(procs.ClaudeCLIs(procs.List())) > 0 && t == claude.DefaultTarget() {
			return vault.Profile{}, false, errors.New("Claude login is expired and claude is running; close that session and retry")
		}
		if err := claude.Refresh(ctx, o); err != nil {
			return vault.Profile{}, false, err
		}
		if err := t.WriteOAuth(o); err != nil {
			return vault.Profile{}, false, err
		}
		id = c.identifyClaude(ctx, o, true)
	}
	if id.Key == "" {
		return vault.Profile{}, false, errors.New("could not identify the Claude login (offline?)")
	}
	rawAcct := id.Account
	acct := claude.ParseAccount(rawAcct)
	if acct.Key() != id.Key {
		return vault.Profile{}, false, errors.New("could not identify the Claude login")
	}
	p, created, err := c.storeClaude(o, rawAcct, acct, label, origin, "")
	if err == nil {
		p = c.enrichClaude(ctx, p, o)
	}
	return p, created, err
}

func (c *Core) storeClaude(o *claude.OAuth, rawAcct []byte, acct claude.Account, label, origin, lineage string) (vault.Profile, bool, error) {
	key := acct.Key()
	rfp := vault.TokenFP(o.RefreshToken())
	recordClaudeIdentity(o, key, rawAcct)
	now := time.Now().UTC()

	if p, ok := c.Vault.FindByKey(vault.Claude, key); ok {
		cur, err := c.LoadClaude(p)
		if err == nil && cur.OAuth.Equal(o) {
			p = c.markHealthy(p, rfp, false, ClaudePlan(o.Subscription(), o.RateLimitTier()))
			return p, false, nil
		}
		sameFamily := lineage == "" || p.Lineage == lineage
		if err == nil && cur.OAuth.HasLogin() && sameFamily && !o.Newer(cur.OAuth) {
			return p, false, nil
		}
		if err := c.SaveClaude(p, &ClaudeCreds{OAuth: o, Account: rawAcct}); err != nil {
			return p, false, err
		}
		if plan := ClaudePlan(o.Subscription(), o.RateLimitTier()); plan != "" {
			p.Plan = plan
		}
		if tier := o.RateLimitTier(); tier != "" {
			p.Tier = tier
		}
		if lineage != "" {
			p.Lineage = lineage
		}
		p.RememberRefreshFP(rfp)
		p.ExpiredSince = nil
		p.LastRefreshedAt = &now
		if !sameFamily {
			p.LastAuthAt = &now
			p.CooldownUntil = nil
		}
		if err := c.Vault.Save(p); err != nil {
			return p, false, err
		}
		c.clearStaleUsage(p)
		return p, false, nil
	}
	if label == "" {
		label = acct.EmailAddress
	}
	base := label
	if base == "" {
		base = "claude"
	}
	if lineage == "" {
		lineage = NewLineage()
	}
	p := vault.Profile{
		ID:              c.Vault.UniqueID(vault.Claude, base),
		Provider:        vault.Claude,
		Label:           label,
		Email:           acct.EmailAddress,
		Name:            acct.DisplayName,
		AccountID:       acct.AccountUUID,
		OrgID:           acct.OrganizationUUID,
		OrgName:         acct.OrganizationName,
		Plan:            ClaudePlan(o.Subscription(), o.RateLimitTier()),
		Tier:            o.RateLimitTier(),
		Lineage:         lineage,
		Origin:          origin,
		LastAuthAt:      &now,
		LastRefreshedAt: &now,
	}
	p.RememberRefreshFP(rfp)
	if err := c.Vault.Save(p); err != nil {
		return p, false, err
	}
	return p, true, c.SaveClaude(p, &ClaudeCreds{OAuth: o, Account: rawAcct})
}

// SyncBackClaude folds a newer live login in t back into its vault profile.
// Unknown logins that can be identified are imported so a manual `/login` is never lost.
func (c *Core) SyncBackClaude(ctx context.Context, t claude.Target) (vault.Profile, bool) {
	o, id, err := c.liveClaude(ctx, t, true)
	if err != nil || !o.HasLogin() || id.Key == "" {
		return vault.Profile{}, false
	}
	if !id.Found {
		acct := claude.ParseAccount(id.Account)
		if acct.Key() != id.Key {
			return vault.Profile{}, false
		}
		p, _, err := c.storeClaude(o, id.Account, acct, "", "import", "")
		if err != nil {
			return vault.Profile{}, false
		}
		return c.enrichClaude(ctx, p, o), true
	}
	p := id.Profile
	cur, err := c.LoadClaude(p)
	if err != nil {
		return p, true
	}
	if cur.OAuth.Equal(o) {
		return p, true
	}
	if o.Newer(cur.OAuth) || !cur.OAuth.HasLogin() {
		acct := cur.Account
		if len(acct) == 0 {
			acct = id.Account
		}
		if c.SaveClaude(p, &ClaudeCreds{OAuth: o, Account: acct}) == nil {
			now := time.Now().UTC()
			p.RememberRefreshFP(vault.TokenFP(o.RefreshToken()))
			p.ExpiredSince = nil
			p.LastRefreshedAt = &now
			_ = c.Vault.Save(p)
			recordClaudeIdentity(o, p.Key(), acct)
			c.clearStaleUsage(p)
		}
	}
	return p, true
}

// UseClaude makes p the login of target t and verifies the write.
func (c *Core) UseClaude(ctx context.Context, p vault.Profile, t claude.Target) error {
	c.SyncBackClaude(ctx, t)
	cr, err := c.LoadClaude(p)
	if err != nil {
		return fmt.Errorf("load %s: %w", p.ID, err)
	}
	if !cr.OAuth.HasLogin() {
		return fmt.Errorf("profile %s has no usable login; sign in again", p.Display())
	}
	if len(cr.Account) == 0 {
		if prof, err := claude.FetchProfile(ctx, cr.OAuth); err == nil {
			cr.Account = claude.AccountFromProfile(prof)
			_ = c.SaveClaude(p, cr)
		}
	}
	if err := t.WriteOAuth(cr.OAuth); err != nil {
		return err
	}
	// Verify read-back.
	if got, err := t.ReadOAuth(); err != nil || got.RefreshToken() != cr.OAuth.RefreshToken() {
		return errors.New("Claude credential write could not be verified")
	}
	recordClaudeIdentity(cr.OAuth, p.Key(), cr.Account)
	if len(cr.Account) > 0 {
		if err := t.WriteAccount(cr.Account); err != nil {
			return err
		}
	}
	for _, cli := range procs.ClaudeCLIs(procs.List()) {
		if cli.Version != "" && procs.VersionLess(cli.Version, MinLiveSwapVersion) {
			c.warn("claude %s (pid %d) is running; versions before %s keep the old login until restarted", cli.Version, cli.PID, MinLiveSwapVersion)
			break
		}
	}
	return nil
}

// ----------------------------------------------------------------- Codex

func codexLabel(id codex.Identity) string {
	if id.Email != "" {
		return id.Email
	}
	return "codex"
}

// ImportCodexAuth stores a Codex auth, creating or updating its profile.
func (c *Core) ImportCodexAuth(a *codex.Auth, label, origin, lineage string) (vault.Profile, bool, error) {
	if !a.HasLogin() {
		if a.APIKey() != "" {
			return vault.Profile{}, false, errors.New("API-key Codex auth is not supported; dial manages ChatGPT logins")
		}
		return vault.Profile{}, false, errors.New("no Codex login found")
	}
	id := a.Identity()
	if id.UserID == "" || id.AccountID == "" {
		return vault.Profile{}, false, errors.New("cannot identify Codex login (id_token missing claims)")
	}
	now := time.Now().UTC()
	rfp := vault.TokenFP(a.Tokens().RefreshToken)

	if p, ok := c.Vault.FindByKey(vault.Codex, id.Key()); ok {
		cur, err := c.LoadCodex(p)
		if err == nil && cur.Tokens().RefreshToken == a.Tokens().RefreshToken && !a.LastRefresh().After(cur.LastRefresh()) {
			p = c.markHealthy(p, rfp, false, id.Plan)
			return p, false, nil
		}
		sameFamily := lineage == "" || p.Lineage == lineage
		if err == nil && cur.HasLogin() && sameFamily && cur.LastRefresh().After(a.LastRefresh()) {
			return p, false, nil
		}
		if err := c.SaveCodex(p, a); err != nil {
			return p, false, err
		}
		if id.Plan != "" {
			p.Plan = id.Plan
		}
		if lineage != "" {
			p.Lineage = lineage
		}
		p.RememberRefreshFP(rfp)
		p.ExpiredSince = nil
		p.LastRefreshedAt = &now
		if !sameFamily {
			p.LastAuthAt = &now
			p.CooldownUntil = nil
		}
		if err := c.Vault.Save(p); err != nil {
			return p, false, err
		}
		c.clearStaleUsage(p)
		return p, false, nil
	}
	if label == "" {
		label = codexLabel(id)
	}
	if lineage == "" {
		lineage = NewLineage()
	}
	p := vault.Profile{
		ID:              c.Vault.UniqueID(vault.Codex, label),
		Provider:        vault.Codex,
		Label:           label,
		Email:           id.Email,
		Name:            id.Name,
		AccountID:       id.AccountID,
		UserID:          id.UserID,
		OrgName:         id.OrgName,
		Plan:            id.Plan,
		Lineage:         lineage,
		Origin:          origin,
		LastAuthAt:      &now,
		LastRefreshedAt: &now,
	}
	p.RememberRefreshFP(rfp)
	if err := c.Vault.Save(p); err != nil {
		return p, false, err
	}
	return p, true, c.SaveCodex(p, a)
}

// SyncBackCodex copies a newer live auth.json back into its profile.
func (c *Core) SyncBackCodex(home string) (vault.Profile, bool) {
	live, err := codex.Load(filepath.Join(home, codex.AuthFile))
	if err != nil || !live.HasLogin() {
		return vault.Profile{}, false
	}
	id := live.Identity()
	if id.UserID == "" || id.AccountID == "" {
		return vault.Profile{}, false
	}
	p, ok := c.Vault.FindByKey(vault.Codex, id.Key())
	if !ok {
		p, _, err = c.ImportCodexAuth(live, "", "import", "")
		return p, err == nil
	}
	cur, err := c.LoadCodex(p)
	if err != nil {
		return p, true
	}
	ct, lt := cur.Tokens(), live.Tokens()
	if ct.RefreshToken == lt.RefreshToken && ct.AccessToken == lt.AccessToken {
		return p, true
	}
	if !live.LastRefresh().Before(cur.LastRefresh()) || !cur.HasLogin() {
		if c.SaveCodex(p, live) == nil {
			now := time.Now().UTC()
			p.RememberRefreshFP(vault.TokenFP(lt.RefreshToken))
			p.ExpiredSince = nil
			p.LastRefreshedAt = &now
			if id.Plan != "" {
				p.Plan = id.Plan
			}
			_ = c.Vault.Save(p)
			c.clearStaleUsage(p)
		}
	}
	return p, true
}

// UseCodex makes p the login in CODEX_HOME (CLI and desktop app) and verifies it.
func (c *Core) UseCodex(p vault.Profile, home string) error {
	c.SyncBackCodex(home)
	a, err := c.LoadCodex(p)
	if err != nil {
		return fmt.Errorf("load %s: %w", p.ID, err)
	}
	if !a.HasLogin() {
		return fmt.Errorf("profile %s has no usable login; sign in again", p.Display())
	}
	target := filepath.Join(home, codex.AuthFile)
	if err := a.Save(target); err != nil {
		return err
	}
	if got, err := codex.Load(target); err != nil || got.Tokens().RefreshToken != a.Tokens().RefreshToken {
		return errors.New("Codex auth.json write could not be verified")
	}
	c.restartCodexDaemon(home)
	return nil
}

// ----------------------------------------------------------- Antigravity

// ImportAntigravity stores an Antigravity credential, creating or updating its profile.
func (c *Core) ImportAntigravity(cred *antigravity.Credential, label, origin, lineage string) (vault.Profile, bool, error) {
	if !cred.HasLogin() {
		return vault.Profile{}, false, antigravity.ErrNoLogin
	}
	email := cred.Email()
	if email == "" {
		return vault.Profile{}, false, errors.New("cannot identify Antigravity login (missing email)")
	}
	key := cred.Key()
	now := time.Now().UTC()
	rfp := vault.TokenFP(cred.RefreshToken())

	if p, ok := c.Vault.FindByKey(vault.Antigravity, key); ok {
		cur, err := c.LoadAntigravity(p)
		if err == nil && cur.Equal(cred) {
			p = c.markHealthy(p, rfp, false, "")
			return p, false, nil
		}
		sameFamily := lineage == "" || p.Lineage == lineage
		// Prefer unified over legacy when same family, else newest expiry.
		if err == nil && cur.HasLogin() && sameFamily && cur.Unified() == cred.Unified() && cur.Newer(cred) {
			return p, false, nil
		}
		if err := c.SaveAntigravity(p, cred); err != nil {
			return p, false, err
		}
		if lineage != "" {
			p.Lineage = lineage
		}
		p.RememberRefreshFP(rfp)
		p.ExpiredSince = nil
		p.LastRefreshedAt = &now
		if !sameFamily {
			p.LastAuthAt = &now
			p.CooldownUntil = nil
		}
		if name := cred.Name(); name != "" && p.Name == "" {
			p.Name = name
		}
		if err := c.Vault.Save(p); err != nil {
			return p, false, err
		}
		c.clearStaleUsage(p)
		return p, false, nil
	}
	if label == "" {
		label = email
	}
	if lineage == "" {
		lineage = NewLineage()
	}
	p := vault.Profile{
		ID:              c.Vault.UniqueID(vault.Antigravity, label),
		Provider:        vault.Antigravity,
		Label:           label,
		Email:           email,
		Name:            cred.Name(),
		AccountID:       email,
		Plan:            cred.AuthMethod(),
		Lineage:         lineage,
		Origin:          origin,
		LastAuthAt:      &now,
		LastRefreshedAt: &now,
	}
	p.RememberRefreshFP(rfp)
	if err := c.Vault.Save(p); err != nil {
		return p, false, err
	}
	return p, true, c.SaveAntigravity(p, cred)
}

// SyncBackAntigravity folds a live Antigravity credential back into its profile.
func (c *Core) SyncBackAntigravity(t antigravity.Target) (vault.Profile, bool) {
	live, err := t.Read()
	if err != nil || !live.HasLogin() || live.Email() == "" {
		return vault.Profile{}, false
	}
	p, ok := c.Vault.FindByKey(vault.Antigravity, live.Key())
	if !ok {
		p, _, err = c.ImportAntigravity(live, "", "import", "")
		return p, err == nil
	}
	cur, err := c.LoadAntigravity(p)
	if err != nil || cur.Equal(live) {
		return p, true
	}
	if live.Newer(cur) || (!cur.Unified() && live.Unified()) || !cur.HasLogin() {
		if c.SaveAntigravity(p, live) == nil {
			now := time.Now().UTC()
			p.RememberRefreshFP(vault.TokenFP(live.RefreshToken()))
			p.ExpiredSince = nil
			p.LastRefreshedAt = &now
			_ = c.Vault.Save(p)
			c.clearStaleUsage(p)
		}
	}
	return p, true
}

// UseAntigravity writes p's credential into target t and verifies read-back.
// Before overwriting, the live credential is safely backed up to ~/.dial/tmp/
// and synced back into its own vault profile.
func (c *Core) UseAntigravity(p vault.Profile, t antigravity.Target) error {
	if v := antigravity.ActiveEnvAuth(); v != "" {
		return fmt.Errorf("Antigravity is using %s; unset it to switch Google accounts", v)
	}
	if cur, err := t.Read(); err == nil && cur.HasLogin() {
		// Safety snapshot of previous live credential before mutating.
		_ = cur.Save(filepath.Join(paths.DialHome(), "tmp", "agy-last-backup.json"))
		c.SyncBackAntigravity(t)
	}
	cred, err := c.LoadAntigravity(p)
	if err != nil {
		return fmt.Errorf("load %s: %w", p.ID, err)
	}
	if !cred.HasLogin() {
		return fmt.Errorf("profile %s has no usable login; sign in again", p.Display())
	}
	if err := t.Write(cred); err != nil {
		return err
	}
	return nil
}

// ------------------------------------------------------------ live state

// LiveKey returns the account key currently live in the default location (no network).
func (c *Core) LiveKey(p vault.Provider) string {
	return c.ProbeLive(context.Background(), p, false).Key
}

// LiveKeyFor returns the account key of the Claude login in target t.
func (c *Core) LiveKeyFor(t claude.Target) string {
	_, id, err := c.liveClaude(context.Background(), t, false)
	if err != nil {
		return ""
	}
	return id.Key
}

// ActiveID returns the id of the profile live in the default location (no network).
func (c *Core) ActiveID(p vault.Provider) string {
	return c.ProbeLive(context.Background(), p, false).ProfileID
}

// Use switches provider p's CLI credential store to prof and records it.
func (c *Core) Use(ctx context.Context, prof vault.Profile) error {
	l, err := c.Lock()
	if err != nil {
		return err
	}
	defer l.Release()
	switch prof.Provider {
	case vault.Claude:
		err = c.UseClaude(ctx, prof, claude.DefaultTarget())
	case vault.Codex:
		err = c.UseCodex(prof, paths.CodexHome())
	case vault.Antigravity:
		err = c.UseAntigravity(prof, antigravity.DefaultTarget())
	default:
		err = fmt.Errorf("unknown provider %q", prof.Provider)
	}
	if err != nil {
		return err
	}
	now := time.Now().UTC()
	if cur, gerr := c.Vault.Get(prof.Provider, prof.ID); gerr == nil {
		cur.LastUsedAt = &now
		_ = c.Vault.Save(cur)
	}
	_ = state.Update(func(s *state.State) {
		s.Active[string(prof.Provider)] = prof.ID
		s.Switched[string(prof.Provider)] = now
	})
	tokens.RecordSwitch(string(prof.Provider), prof.Key(), now)
	state.LogEvent(state.Event{
		At:       now,
		Kind:     "switch",
		Provider: string(prof.Provider),
		Profile:  prof.ID,
		OK:       true,
		Message:  fmt.Sprintf("Switched %s to %s", prof.Provider.DisplayName(), prof.Display()),
	})
	return nil
}

// DeleteProfile removes p from the vault, clears its usage cache entry and
// idle isolated run directory, and removes any stale Codex desktop home.
func (c *Core) DeleteProfile(p vault.Profile) error {
	if err := c.Vault.Delete(p.Provider, p.ID); err != nil {
		return err
	}
	cache := usage.LoadCache()
	cache.Delete(p.Ref())
	_ = cache.Save()
	switch p.Provider {
	case vault.Claude:
		runDir := ClaudeRunDir(p.ID)
		if !pidAlive(filepath.Join(runDir, ".dial.pid")) {
			_ = os.RemoveAll(runDir)
		}
	case vault.Codex:
		root := filepath.Join(paths.DialHome(), "desktop", "codex", p.ID)
		if !c.codexHomeBusy(p) {
			_ = os.RemoveAll(root)
		}
	}
	return nil
}

// PrunedProfile describes an expired profile removed by PruneExpired.
type PrunedProfile struct {
	Provider     string    `json:"provider"`
	ID           string    `json:"id"`
	Label        string    `json:"label"`
	Email        string    `json:"email,omitempty"`
	ExpiredSince time.Time `json:"expired_since"`
}

// PruneExpired removes profiles that have remained expired or logged out for
// at least maxDays (defaults to c.Config.PruneExpiredDays). Active CLI profiles
// and profiles with running desktop windows are never removed automatically.
func (c *Core) PruneExpired(maxDays int, dryRun bool) []PrunedProfile {
	if maxDays <= 0 {
		return nil
	}
	cutoff := time.Duration(maxDays) * 24 * time.Hour
	active := map[vault.Provider]string{}
	for _, prov := range vault.Providers {
		active[prov] = c.ActiveID(prov)
	}
	cache := usage.LoadCache()
	all, _ := c.Vault.All()
	var pruned []PrunedProfile
	now := time.Now().UTC()

	for _, p := range all {
		if p.ID == active[p.Provider] || c.instanceRunning(p) {
			continue
		}
		hasLogin := c.ProfileHasLogin(p)
		r, hasRep := cache.Get(p.Ref())
		isExpired := !hasLogin || (hasRep && r.IsExpiredFor(c.ProfileTokenFP(p)))
		if !isExpired {
			// Healthy: clear any lingering ExpiredSince.
			if p.ExpiredSince != nil && !dryRun {
				p.ExpiredSince = nil
				_ = c.Vault.Save(p)
			}
			continue
		}
		if p.ExpiredSince == nil {
			if !dryRun {
				c.markExpired(p)
			}
			continue
		}
		if now.Sub(*p.ExpiredSince) < cutoff {
			continue
		}
		// Never delete a Claude account currently open in a desktop window.
		if p.Provider == vault.Claude && paths.IsMac() {
			if w := c.WhereDesktop(p); w.Running {
				continue
			}
		}
		pruned = append(pruned, PrunedProfile{
			Provider:     string(p.Provider),
			ID:           p.ID,
			Label:        p.Display(),
			Email:        p.Email,
			ExpiredSince: *p.ExpiredSince,
		})
		if !dryRun {
			_ = c.DeleteProfile(p)
			state.LogEvent(state.Event{
				At:       now,
				Kind:     "prune",
				Provider: string(p.Provider),
				Profile:  p.ID,
				OK:       true,
				Message:  fmt.Sprintf("Removed %s (%s): expired for %d+ days without sign-in", p.Display(), p.Provider.DisplayName(), maxDays),
			})
		}
	}
	return pruned
}

// restartCodexDaemon stops the managed app-server daemon of home so the next
// codex invocation starts a fresh one with the new auth.json. Leaves it alone
// (and warns) while interactive codex sessions are running.
func (c *Core) restartCodexDaemon(home string) {
	var info struct {
		PID int `json:"pid"`
	}
	if fsutil.ReadJSON(filepath.Join(home, "app-server-daemon", "daemon.pid"), &info) != nil || info.PID <= 0 {
		return
	}
	if syscall.Kill(info.PID, 0) != nil {
		return
	}
	sessions := 0
	for _, p := range procs.CodexCLIs(procs.List()) {
		if !strings.Contains(p.Args, "app-server") && !strings.Contains(p.Args, ".app/Contents/") {
			sessions++
		}
	}
	if sessions > 0 {
		c.warn("%d codex session(s) running keep the previous account until restarted", sessions)
		return
	}
	_ = syscall.Kill(info.PID, syscall.SIGTERM)
}

// enrichClaude fills a missing plan/org from /api/oauth/profile.
func (c *Core) enrichClaude(ctx context.Context, p vault.Profile, o *claude.OAuth) vault.Profile {
	if p.Plan != "" || o == nil || o.AccessExpired() {
		return p
	}
	prof, err := claude.FetchProfile(ctx, o)
	if err != nil {
		return p
	}
	p.Plan = ClaudePlan(strings.TrimPrefix(prof.Organization.OrganizationType, "claude_"), prof.Organization.RateLimitTier)
	if p.Tier == "" {
		p.Tier = prof.Organization.RateLimitTier
	}
	if p.OrgName == "" {
		p.OrgName = prof.Organization.Name
	}
	_ = c.Vault.Save(p)
	return p
}
