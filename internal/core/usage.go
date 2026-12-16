package core

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/httpx"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/procs"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

// Backoff durations for transient refresh failures (does NOT reset on skipped polls).
var refreshBackoffs = []time.Duration{
	2 * time.Minute,
	5 * time.Minute,
	15 * time.Minute,
	30 * time.Minute,
}

func nextBackoff(failures int) time.Duration {
	if failures <= 0 {
		return refreshBackoffs[0]
	}
	if failures >= len(refreshBackoffs) {
		return refreshBackoffs[len(refreshBackoffs)-1]
	}
	return refreshBackoffs[failures]
}

type refreshTransientErr struct {
	err        error
	retryAfter time.Duration
}

func (e *refreshTransientErr) Error() string { return e.err.Error() }
func (e *refreshTransientErr) Unwrap() error { return e.err }

type refreshExpiredErr struct{ err error }

func (e *refreshExpiredErr) Error() string { return e.err.Error() }
func (e *refreshExpiredErr) Unwrap() error { return e.err }

// backoffSkipErr signals that a refresh was skipped due to an active backoff
// window; callers MUST NOT extend RefreshBackoffUntil when seeing this.
type backoffSkipErr struct{ reason string }

func (e *backoffSkipErr) Error() string { return e.reason }

// UsageOptions controls one usage pass.
type UsageOptions struct {
	MaxAge time.Duration // reuse cached reports younger than this
	Force  bool          // ignore cache TTL & re-check even previously expired profiles
}

type liveInfo struct {
	claudeKey     string
	codexKey      string
	agyKey        string
	claudeCLIBusy bool
	codexCLIBusy  bool
	agyCLIBusy    bool
	claudeUnknown bool
}

func (c *Core) live(ctx context.Context) liveInfo {
	ps := procs.List()
	cp := c.ProbeLive(ctx, vault.Claude, true)
	xp := c.ProbeLive(ctx, vault.Codex, false)
	ap := c.ProbeLive(ctx, vault.Antigravity, false)
	return liveInfo{
		claudeKey:     cp.Key,
		codexKey:      xp.Key,
		agyKey:        ap.Key,
		claudeCLIBusy: len(procs.ClaudeCLIs(ps)) > 0,
		codexCLIBusy:  len(procs.CodexCLIs(ps)) > 0,
		agyCLIBusy:    len(procs.AgyProcs(ps)) > 0,
		claudeUnknown: cp.State == "unidentified",
	}
}

// Usage returns reports for profiles, fetching stale ones concurrently.
func (c *Core) Usage(ctx context.Context, profiles []vault.Profile, opt UsageOptions) []usage.Report {
	cache := usage.LoadCache()
	c.healLiveClaude(ctx)
	li := c.live(ctx)
	out := make([]usage.Report, len(profiles))
	var wg sync.WaitGroup
	now := time.Now().UTC()

	for i, p := range profiles {
		cached, ok := cache.Get(p.Ref())
		tokFP := c.ProfileTokenFP(p)

		// If the stored token changed since cached report, discard stale error/expiry.
		tokenChanged := ok && cached.TokenFP != "" && tokFP != "" && cached.TokenFP != tokFP
		if tokenChanged {
			cached = usage.Report{}
			ok = false
		}

		// Honour 429 Retry-After even on Force.
		if ok && cached.RetryAfter != nil && now.Before(*cached.RetryAfter) {
			cached.Stale = true
			out[i] = cached
			continue
		}
		// Don't hammer OAuth endpoint for already-confirmed-expired tokens unless --force.
		if ok && !opt.Force && cached.IsExpiredFor(tokFP) {
			out[i] = cached
			continue
		}
		// Fresh healthy cache.
		if ok && !opt.Force && time.Since(cached.FetchedAt) < opt.MaxAge && cached.Error == "" {
			out[i] = cached
			continue
		}

		wg.Add(1)
		go func(i int, p vault.Profile, cached usage.Report, had bool, tokFP string) {
			defer wg.Done()
			// Stagger requests gently so a burst doesn't trip usage endpoints.
			time.Sleep(time.Duration(i%6) * 140 * time.Millisecond)
			rep, err := c.fetchOne(ctx, p, li, cached, opt.Force)
			newFP := c.ProfileTokenFP(p)
			if newFP != "" {
				tokFP = newFP
			}
			if err != nil {
				rep = c.buildErrorReport(p, cached, had, err, tokFP)
			} else {
				rep.AuthState = usage.AuthOK
				rep.TokenFP = tokFP
				rep.Error = ""
				rep.Stale = false
				rep.RetryAfter = nil
				rep.RefreshBackoffUntil = nil
				rep.RefreshFailures = 0
				if rep.Windows == nil {
					rep.Windows = []usage.Window{}
				}
				c.markHealthy(p, tokFP, false, rep.Plan)
			}
			rep.Provider, rep.ProfileID = string(p.Provider), p.ID
			if rep.Email == "" {
				rep.Email = p.Email
			}
			out[i] = rep
			cache.Put(p.Ref(), rep)
		}(i, p, cached, ok, tokFP)
	}
	wg.Wait()
	_ = cache.Save()
	return out
}

func (c *Core) buildErrorReport(p vault.Profile, cached usage.Report, had bool, err error, tokFP string) usage.Report {
	now := time.Now().UTC()
	var rep usage.Report
	var expErr *refreshExpiredErr
	var transErr *refreshTransientErr
	var skipErr *backoffSkipErr
	var se *httpx.StatusError

	switch {
	case errors.As(err, &expErr) || errors.Is(err, antigravity.ErrSignedOut):
		rep = usage.Report{
			FetchedAt: now,
			AuthState: usage.AuthExpired,
			TokenFP:   tokFP,
			Error:     cleanExpiredMessage(err),
			Windows:   []usage.Window{},
		}
		c.markExpired(p)
		return rep

	case errors.As(err, &skipErr):
		// Preserve existing backoff & prior windows without extending the timer!
		if had {
			cached.Stale = true
			return cached
		}
		return usage.Report{FetchedAt: now, AuthState: usage.AuthError, TokenFP: tokFP, Error: skipErr.Error(), Windows: []usage.Window{}}

	case errors.As(err, &transErr):
		if had && len(cached.Windows) > 0 {
			rep = cached
			rep.Stale = true
		} else {
			rep = usage.Report{FetchedAt: now, Windows: []usage.Window{}}
		}
		rep.AuthState = usage.AuthError
		rep.TokenFP = tokFP
		rep.Error = transErr.Error()
		rep.RefreshFailures = cached.RefreshFailures + 1
		wait := nextBackoff(cached.RefreshFailures)
		if transErr.retryAfter > wait {
			wait = transErr.retryAfter
		}
		until := now.Add(wait)
		rep.RefreshBackoffUntil = &until
		return rep

	default:
		if had && len(cached.Windows) > 0 {
			rep = cached
			rep.Stale = true
		} else {
			rep = usage.Report{FetchedAt: now, Windows: []usage.Window{}}
		}
		rep.AuthState = usage.AuthError
		if had && cached.AuthState == usage.AuthOK {
			rep.AuthState = usage.AuthOK // temporary usage endpoint hiccup; auth is fine
		}
		rep.TokenFP = tokFP
		rep.Error = err.Error()
		rep.RefreshBackoffUntil = cached.RefreshBackoffUntil
		rep.RefreshFailures = cached.RefreshFailures
		if errors.As(err, &se) && se.Status == 429 {
			wait := 5 * time.Minute
			if se.RetryAfter > 0 {
				wait = se.RetryAfter
			}
			ra := now.Add(wait)
			rep.RetryAfter = &ra
			rep.Error = fmt.Sprintf("rate limited; retrying in %s", wait.Round(time.Second))
		}
		return rep
	}
}

func cleanExpiredMessage(err error) string {
	s := err.Error()
	s = strings.TrimPrefix(s, "claude token refresh: ")
	s = strings.TrimPrefix(s, "codex token refresh: ")
	if s == "" {
		return "session expired — sign in again"
	}
	return "Session expired (" + s + ")"
}

func (c *Core) fetchOne(ctx context.Context, p vault.Profile, li liveInfo, prev usage.Report, force bool) (usage.Report, error) {
	ctx, cancel := context.WithTimeout(ctx, 25*time.Second)
	defer cancel()
	switch p.Provider {
	case vault.Claude:
		return c.claudeUsage(ctx, p, li, prev, force)
	case vault.Codex:
		return c.codexUsage(ctx, p, li, prev, force)
	case vault.Antigravity:
		return c.antigravityUsage(ctx, p, li)
	}
	return usage.Report{}, fmt.Errorf("unknown provider %q", p.Provider)
}

func (c *Core) claudeUsage(ctx context.Context, p vault.Profile, li liveInfo, prev usage.Report, force bool) (usage.Report, error) {
	isLive := li.claudeKey != "" && li.claudeKey == p.Key()
	if isLive {
		if l, err := c.Lock(); err == nil {
			c.SyncBackClaude(ctx, claude.DefaultTarget())
			l.Release()
		}
	}
	// Also sync closed dial-run dir if present.
	runDir := ClaudeRunDir(p.ID)
	if !c.instanceRunning(p) {
		if l, err := c.Lock(); err == nil {
			c.SyncBackClaude(ctx, claude.DirTarget(runDir))
			l.Release()
		}
	}
	cr, err := c.LoadClaude(p)
	if err != nil {
		return usage.Report{}, err
	}
	o := cr.OAuth
	if !o.HasLogin() {
		return usage.Report{}, &refreshExpiredErr{errors.New("no credentials stored")}
	}
	if o.AccessExpired() {
		if c.instanceRunning(p) || (isLive && li.claudeCLIBusy) {
			return usage.Report{}, errors.New("waiting for running claude session to refresh token")
		}
		if !isLive && li.claudeUnknown {
			return usage.Report{}, errors.New("waiting until the CLI's current login is identified")
		}
		if err := c.refreshClaude(ctx, p, isLive, prev, force); err != nil {
			return usage.Report{}, err
		}
		if cr, err = c.LoadClaude(p); err != nil {
			return usage.Report{}, err
		}
		o = cr.OAuth
	}
	rep, err := claude.FetchUsage(ctx, o)
	if isUnauthorized(err) && !c.instanceRunning(p) && !(isLive && li.claudeCLIBusy) {
		if !isLive && li.claudeUnknown {
			return rep, errors.New("waiting until the CLI's current login is identified")
		}
		if rerr := c.refreshClaude(ctx, p, isLive, prev, true); rerr != nil {
			return rep, rerr
		}
		if cr, err = c.LoadClaude(p); err != nil {
			return rep, err
		}
		o = cr.OAuth
		rep, err = claude.FetchUsage(ctx, o)
	}
	if err != nil {
		return rep, err
	}
	rep.Plan = ClaudePlan(o.Subscription(), o.RateLimitTier())
	return rep, nil
}

// refreshClaude refreshes p under the global lock using strict CAS, and updates
// the live store whenever its refresh token matches beforeRefresh (fixing the
// v0.3.3 bug where liveClaude failed to identify the just-replaced old token).
func (c *Core) refreshClaude(ctx context.Context, p vault.Profile, isLive bool, prev usage.Report, force bool) error {
	if !force && prev.RefreshBackoffUntil != nil && time.Now().Before(*prev.RefreshBackoffUntil) {
		return &backoffSkipErr{reason: prev.Error}
	}
	l, err := c.Lock()
	if err != nil {
		return err
	}
	defer l.Release()
	// Re-check liveness & sync back under lock before rotating.
	if c.instanceRunning(p) {
		return errors.New("skipped refresh while session is running")
	}
	t := claude.DefaultTarget()
	c.SyncBackClaude(ctx, t)
	if isLive && len(procs.ClaudeCLIs(procs.List())) > 0 {
		return errors.New("waiting for running claude session to refresh token")
	}
	cr, err := c.LoadClaude(p)
	if err != nil {
		return err
	}
	if !cr.OAuth.HasLogin() {
		return &refreshExpiredErr{errors.New("no refresh token")}
	}
	if !force && !cr.OAuth.AccessExpired() {
		return nil
	}
	beforeRefresh := cr.OAuth.RefreshToken()
	beforeJSON := string(cr.OAuth.JSON())
	if err := claude.Refresh(ctx, cr.OAuth); err != nil {
		return classifyRefreshErr(err)
	}
	// Verify nobody else mutated the vault copy while the HTTP call was in flight.
	if again, err := c.LoadClaude(p); err == nil && string(again.OAuth.JSON()) != beforeJSON {
		return nil
	}
	if err := c.SaveClaude(p, cr); err != nil {
		return err
	}
	// Update profile metadata (remember both old and new refresh FPs).
	now := time.Now().UTC()
	if cur, gerr := c.Vault.Get(p.Provider, p.ID); gerr == nil {
		cur.RememberRefreshFP(vault.TokenFP(beforeRefresh))
		cur.RememberRefreshFP(vault.TokenFP(cr.OAuth.RefreshToken()))
		cur.ExpiredSince = nil
		cur.LastRefreshedAt = &now
		if plan := ClaudePlan(cr.OAuth.Subscription(), cr.OAuth.RateLimitTier()); plan != "" {
			cur.Plan = plan
		}
		_ = c.Vault.Save(cur)
	}
	recordClaudeIdentity(cr.OAuth, p.Key(), cr.Account)
	// Exact CAS write-back to the live keychain/file store — works even if
	// the old access token was expired and doesn't need identifyClaude!
	if lo, lerr := t.ReadOAuth(); lerr == nil && lo.RefreshToken() == beforeRefresh {
		_ = t.WriteOAuth(cr.OAuth)
	}
	// Also write back to p's idle run dir if it still holds beforeRefresh.
	rt := claude.DirTarget(ClaudeRunDir(p.ID))
	if ro, rerr := rt.ReadOAuth(); rerr == nil && ro.RefreshToken() == beforeRefresh {
		_ = rt.WriteOAuth(cr.OAuth)
	}
	return nil
}

func (c *Core) codexUsage(ctx context.Context, p vault.Profile, li liveInfo, prev usage.Report, force bool) (usage.Report, error) {
	isLive := li.codexKey != "" && li.codexKey == p.Key()
	if isLive {
		if l, err := c.Lock(); err == nil {
			c.SyncBackCodex(paths.CodexHome())
			l.Release()
		}
	}
	a, err := c.LoadCodex(p)
	if err != nil {
		return usage.Report{}, err
	}
	if !a.HasLogin() {
		return usage.Report{}, &refreshExpiredErr{errors.New("no credentials stored")}
	}
	if codex.AccessExpired(a) {
		if c.instanceRunning(p) || (isLive && li.codexCLIBusy) {
			return usage.Report{}, errors.New("waiting for running codex session to refresh token")
		}
		if err := c.refreshCodex(ctx, p, isLive, prev, force); err != nil {
			return usage.Report{}, err
		}
		if a, err = c.LoadCodex(p); err != nil {
			return usage.Report{}, err
		}
	}
	rep, err := codex.FetchUsage(ctx, a)
	if isUnauthorized(err) && !c.instanceRunning(p) && !(isLive && li.codexCLIBusy) {
		if rerr := c.refreshCodex(ctx, p, isLive, prev, true); rerr != nil {
			return rep, rerr
		}
		if a, err = c.LoadCodex(p); err != nil {
			return rep, err
		}
		rep, err = codex.FetchUsage(ctx, a)
	}
	return rep, err
}

func (c *Core) refreshCodex(ctx context.Context, p vault.Profile, isLive bool, prev usage.Report, force bool) error {
	if !force && prev.RefreshBackoffUntil != nil && time.Now().Before(*prev.RefreshBackoffUntil) {
		return &backoffSkipErr{reason: prev.Error}
	}
	l, err := c.Lock()
	if err != nil {
		return err
	}
	defer l.Release()
	if c.instanceRunning(p) {
		return errors.New("skipped refresh while session is running")
	}
	c.SyncBackCodex(paths.CodexHome())
	if isLive && len(procs.CodexCLIs(procs.List())) > 0 {
		return errors.New("waiting for running codex session to refresh token")
	}
	a, err := c.LoadCodex(p)
	if err != nil {
		return err
	}
	if !a.HasLogin() {
		return &refreshExpiredErr{errors.New("no refresh token")}
	}
	before := a.Tokens().RefreshToken
	if err := codex.Refresh(ctx, a); err != nil {
		return classifyRefreshErr(err)
	}
	if again, err := c.LoadCodex(p); err == nil && again.Tokens().RefreshToken != before {
		return nil
	}
	if err := c.SaveCodex(p, a); err != nil {
		return err
	}
	now := time.Now().UTC()
	if cur, gerr := c.Vault.Get(p.Provider, p.ID); gerr == nil {
		cur.RememberRefreshFP(vault.TokenFP(before))
		cur.RememberRefreshFP(vault.TokenFP(a.Tokens().RefreshToken))
		cur.ExpiredSince = nil
		cur.LastRefreshedAt = &now
		if id := a.Identity(); id.Plan != "" {
			cur.Plan = id.Plan
		}
		_ = c.Vault.Save(cur)
	}
	// Exact CAS write-back to live ~/.codex/auth.json if it still holds before.
	if live, err := codex.Load(codex.LivePath()); err == nil && live.Tokens().RefreshToken == before {
		_ = a.Save(codex.LivePath())
	}
	return nil
}

func (c *Core) antigravityUsage(ctx context.Context, p vault.Profile, li liveInfo) (usage.Report, error) {
	agyBin, err := FindBinary("agy")
	if err != nil {
		return usage.Report{}, errors.New("agy CLI not installed (install to view Antigravity quota)")
	}
	isLive := li.agyKey != "" && li.agyKey == p.Key()
	if isLive {
		if l, err := c.Lock(); err == nil {
			c.SyncBackAntigravity(antigravity.DefaultTarget())
			l.Release()
		}
		rep, _, err := antigravity.FetchUsage(ctx, agyBin, nil)
		if err == nil {
			if l, lerr := c.Lock(); lerr == nil {
				c.SyncBackAntigravity(antigravity.DefaultTarget())
				l.Release()
			}
		}
		return rep, err
	}
	cred, err := c.LoadAntigravity(p)
	if err != nil {
		return usage.Report{}, err
	}
	if !cred.HasLogin() {
		return usage.Report{}, &refreshExpiredErr{errors.New("no credentials stored")}
	}
	beforeFP := vault.TokenFP(cred.RefreshToken())
	rep, refreshed, err := antigravity.FetchUsage(ctx, agyBin, cred)
	if refreshed != nil {
		// Safely fold back refreshed access_token + expiry via CAS.
		if l, lerr := c.Lock(); lerr == nil {
			if cur, cerr := c.LoadAntigravity(p); cerr == nil && vault.TokenFP(cur.RefreshToken()) == beforeFP {
				if cur.MergeRefreshed(refreshed) {
					_ = c.SaveAntigravity(p, cur)
					now := time.Now().UTC()
					if prof, gerr := c.Vault.Get(p.Provider, p.ID); gerr == nil {
						prof.LastRefreshedAt = &now
						prof.ExpiredSince = nil
						_ = c.Vault.Save(prof)
					}
				}
			}
			l.Release()
		}
	}
	return rep, err
}

func classifyRefreshErr(err error) error {
	var se *httpx.StatusError
	if errors.As(err, &se) {
		if se.IsTerminalOAuthGrant() {
			return &refreshExpiredErr{err}
		}
		return &refreshTransientErr{err: err, retryAfter: se.RetryAfter}
	}
	return &refreshTransientErr{err: err}
}

func isUnauthorized(err error) bool {
	var se *httpx.StatusError
	return errors.As(err, &se) && se.Status == 401
}

// KeepAliveResult reports what a keepalive pass did.
type KeepAliveResult struct {
	Refreshed []string        `json:"refreshed,omitempty"`
	Expired   []string        `json:"expired,omitempty"`
	Pruned    []PrunedProfile `json:"pruned,omitempty"`
}

// KeepAlive refreshes idle stored logins before their refresh tokens expire,
// marks authoritatively expired accounts, and prunes accounts expired longer
// than Config.PruneExpiredDays (default 5).
func (c *Core) KeepAlive(ctx context.Context) KeepAliveResult {
	res := KeepAliveResult{}
	c.healLiveClaude(ctx)
	li := c.live(ctx)
	cache := usage.LoadCache()
	all, _ := c.Vault.All()
	now := time.Now().UTC()

	for _, p := range all {
		if !c.Config.RefreshInactive && p.Key() != li.claudeKey && p.Key() != li.codexKey {
			continue
		}
		tokFP := c.ProfileTokenFP(p)
		prev, _ := cache.Get(p.Ref())
		if prev.IsExpiredFor(tokFP) {
			c.markExpired(p)
			continue
		}
		if c.instanceRunning(p) {
			continue
		}

		switch p.Provider {
		case vault.Claude:
			isLive := p.Key() == li.claudeKey
			if (isLive && li.claudeCLIBusy) || (!isLive && li.claudeUnknown) {
				continue
			}
			cr, err := c.LoadClaude(p)
			if err != nil || !cr.OAuth.HasLogin() {
				c.markExpired(p)
				continue
			}
			rexp := cr.OAuth.RefreshExpiresAt()
			lastRef := time.Time{}
			if p.LastRefreshedAt != nil {
				lastRef = *p.LastRefreshedAt
			}
			// Claude refresh tokens last ~5 days. Refresh proactively when:
			//  - refresh token expires within 4 days AND we haven't refreshed in 12h, OR
			//  - refresh expiry is unknown AND access token expired.
			needs := false
			if rexp > 0 {
				if time.Until(time.UnixMilli(rexp)) <= 4*24*time.Hour && (lastRef.IsZero() || now.Sub(lastRef) >= 12*time.Hour) {
					needs = true
				}
			} else if cr.OAuth.AccessExpired() {
				needs = true
			}
			if !needs {
				continue
			}
			if prev.RefreshBackoffUntil != nil && now.Before(*prev.RefreshBackoffUntil) {
				continue
			}
			if err := c.refreshClaude(ctx, p, isLive, prev, true); err == nil {
				res.Refreshed = append(res.Refreshed, p.Ref())
				c.clearStaleUsage(p)
				state.LogEvent(state.Event{At: now, Kind: "refresh", Provider: "claude", Profile: p.ID, OK: true, Message: "Kept Claude login alive for " + p.Display()})
			} else {
				var expErr *refreshExpiredErr
				if errors.As(err, &expErr) {
					res.Expired = append(res.Expired, p.Ref())
					rep := c.buildErrorReport(p, prev, false, err, tokFP)
					cache.Put(p.Ref(), rep)
				}
			}

		case vault.Codex:
			isLive := p.Key() == li.codexKey
			if isLive && li.codexCLIBusy {
				continue
			}
			a, err := c.LoadCodex(p)
			if err != nil || !a.HasLogin() {
				c.markExpired(p)
				continue
			}
			// Codex refresh tokens go stale after ~8-14 days; refresh proactively every 3 days.
			if lr := a.LastRefresh(); !lr.IsZero() && now.Sub(lr) < 3*24*time.Hour {
				continue
			}
			if err := c.refreshCodex(ctx, p, isLive, prev, false); err == nil {
				res.Refreshed = append(res.Refreshed, p.Ref())
				c.clearStaleUsage(p)
				state.LogEvent(state.Event{At: now, Kind: "refresh", Provider: "codex", Profile: p.ID, OK: true, Message: "Kept Codex login alive for " + p.Display()})
			} else {
				var expErr *refreshExpiredErr
				if errors.As(err, &expErr) {
					res.Expired = append(res.Expired, p.Ref())
					rep := c.buildErrorReport(p, prev, false, err, tokFP)
					cache.Put(p.Ref(), rep)
				}
			}

		case vault.Antigravity:
			// Google OAuth refresh tokens are long-lived; only check once every 4 days if expired.
			if p.LastRefreshedAt != nil && now.Sub(*p.LastRefreshedAt) < 4*24*time.Hour {
				continue
			}
			if _, err := c.antigravityUsage(ctx, p, li); err != nil {
				if errors.Is(err, antigravity.ErrSignedOut) {
					res.Expired = append(res.Expired, p.Ref())
					rep := c.buildErrorReport(p, prev, false, err, tokFP)
					cache.Put(p.Ref(), rep)
				}
			} else {
				res.Refreshed = append(res.Refreshed, p.Ref())
			}
		}
		time.Sleep(250 * time.Millisecond)
	}
	_ = cache.Save()
	res.Pruned = c.PruneExpired(c.Config.PruneExpiredDays, false)
	return res
}
