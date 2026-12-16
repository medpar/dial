package core

import (
	"context"
	"path/filepath"
	"sync"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/procs"
	"github.com/medpar/dial/internal/vault"
)

// Which account does a live Claude credential belong to?
//
// Claude Code stores the login (keychain or .credentials.json) separately from
// oauthAccount in .claude.json, and Claude Desktop's built-in Claude Code can
// rewrite .claude.json from another window. We therefore establish identity
// from the credential itself, never trusting .claude.json alone:
//
//  1. Exact refresh-token or access-token match against a vault profile;
//  2. Historical refresh-token fingerprint match (profile.PrevRefreshFPs),
//     handling one-step rotations cleanly;
//  3. Persistent fingerprint cache (~/.dial/identity.json, retained 30 days so
//     an expired 8h access token does NOT make the active indicator vanish!);
//  4. If allowNetwork is true and the access token isn't expired,
//     GET /api/oauth/profile, cached for 30 days under both refresh & access FP.

type identity struct {
	Key     string // "claude:<account>/<org>", "" when unknown
	Profile vault.Profile
	Found   bool            // a stored profile has this key
	Fetched *claude.Profile // set when the API was asked
	Account []byte          // oauthAccount JSON for the identified account
}

type idEntry struct {
	Key      string `json:"key"`
	Account  []byte `json:"account,omitempty"`
	CachedAt int64  `json:"cached_at,omitempty"` // unix ms
	Until    int64  `json:"until,omitempty"`     // legacy field
}

const idCacheRetention = 30 * 24 * time.Hour

var idCacheMu sync.Mutex

func idCachePath() string { return filepath.Join(paths.DialHome(), "identity.json") }

func loadIDCache() map[string]idEntry {
	m := map[string]idEntry{}
	_ = fsutil.ReadJSON(idCachePath(), &m)
	return m
}

func saveIDCache(m map[string]idEntry) {
	cutoff := time.Now().Add(-idCacheRetention).UnixMilli()
	for k, e := range m {
		ts := e.CachedAt
		if ts == 0 {
			ts = e.Until
		}
		if ts > 0 && ts < cutoff {
			delete(m, k)
		}
	}
	_ = fsutil.WriteJSON(idCachePath(), m, 0o600)
}

func recordClaudeIdentity(o *claude.OAuth, key string, acct []byte) {
	if o == nil || key == "" {
		return
	}
	rfp := vault.TokenFP(o.RefreshToken())
	afp := vault.TokenFP(o.AccessToken())
	if rfp == "" && afp == "" {
		return
	}
	now := time.Now().UnixMilli()
	idCacheMu.Lock()
	defer idCacheMu.Unlock()
	cache := loadIDCache()
	entry := idEntry{Key: key, Account: acct, CachedAt: now, Until: o.ExpiresAt()}
	if rfp != "" {
		cache["r:"+rfp] = entry
	}
	if afp != "" {
		cache["a:"+afp] = entry
	}
	saveIDCache(cache)
}

// identifyClaude resolves the account behind o without trusting .claude.json.
// Pass allowNetwork=false on fast status reads (never blocks offline).
func (c *Core) identifyClaude(ctx context.Context, o *claude.OAuth, allowNetwork bool) identity {
	if o == nil || !o.HasLogin() {
		return identity{}
	}
	rfp := vault.TokenFP(o.RefreshToken())
	afp := vault.TokenFP(o.AccessToken())

	// 1. Exact token match against stored vault profiles.
	list, _ := c.Vault.List(vault.Claude)
	for _, p := range list {
		cr, err := c.LoadClaude(p)
		if err != nil || !cr.OAuth.HasLogin() {
			continue
		}
		if (o.RefreshToken() != "" && cr.OAuth.RefreshToken() == o.RefreshToken()) ||
			(o.AccessToken() != "" && cr.OAuth.AccessToken() == o.AccessToken()) {
			return identity{Key: p.Key(), Profile: p, Found: true, Account: cr.Account}
		}
	}
	// 2. Previously seen refresh token fingerprint (handles rotation without network).
	if rfp != "" {
		for _, p := range list {
			if p.HasRefreshFP(rfp) {
				var acct []byte
				if cr, err := c.LoadClaude(p); err == nil {
					acct = cr.Account
				}
				return identity{Key: p.Key(), Profile: p, Found: true, Account: acct}
			}
		}
	}
	// 3. Persistent fingerprint cache (30-day retention, independent of 8h access expiry).
	idCacheMu.Lock()
	cache := loadIDCache()
	var e idEntry
	var hit bool
	for _, k := range []string{"r:" + rfp, "a:" + afp, afp} {
		if k == "r:" || k == "a:" || k == "" {
			continue
		}
		if v, ok := cache[k]; ok && v.Key != "" {
			e, hit = v, true
			break
		}
	}
	idCacheMu.Unlock()
	if hit {
		id := identity{Key: e.Key, Account: e.Account}
		id.Profile, id.Found = c.Vault.FindByKey(vault.Claude, e.Key)
		return id
	}
	if !allowNetwork || o.AccessExpired() {
		return identity{}
	}
	// 4. Ask the API (only when access token is still valid and network allowed).
	cctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	prof, err := claude.FetchProfile(cctx, o)
	if err != nil || prof.Account.UUID == "" || prof.Organization.UUID == "" {
		return identity{}
	}
	acct := claude.AccountFromProfile(prof)
	key := "claude:" + prof.Account.UUID + "/" + prof.Organization.UUID
	recordClaudeIdentity(o, key, acct)
	id := identity{Key: key, Fetched: &prof, Account: acct}
	id.Profile, id.Found = c.Vault.FindByKey(vault.Claude, key)
	return id
}

// liveClaude reads target t's login and identifies it.
func (c *Core) liveClaude(ctx context.Context, t claude.Target, allowNetwork bool) (*claude.OAuth, identity, error) {
	o, err := t.ReadOAuth()
	if err != nil {
		return nil, identity{}, err
	}
	return o, c.identifyClaude(ctx, o, allowNetwork), nil
}

// healLiveClaude resolves an expired CLI login dial can't identify by doing
// what Claude Code would do on its next run: refreshing it in place while no
// claude CLI process is running, then immediately writing back and syncing.
func (c *Core) healLiveClaude(ctx context.Context) {
	t := claude.DefaultTarget()
	o, err := t.ReadOAuth()
	if err != nil || !o.HasLogin() || !o.AccessExpired() {
		return
	}
	if id := c.identifyClaude(ctx, o, false); id.Key != "" {
		return
	}
	if len(procs.ClaudeCLIs(procs.List())) > 0 {
		return
	}
	l, err := c.Lock()
	if err != nil {
		return
	}
	defer l.Release()
	if o, err = t.ReadOAuth(); err != nil || !o.HasLogin() || !o.AccessExpired() {
		return
	}
	if id := c.identifyClaude(ctx, o, false); id.Key != "" {
		return
	}
	if len(procs.ClaudeCLIs(procs.List())) > 0 {
		return
	}
	oldRefresh := o.RefreshToken()
	if err := claude.Refresh(ctx, o); err != nil {
		return
	}
	// CAS: only write back if live store wasn't changed while refreshing.
	if cur, cerr := t.ReadOAuth(); cerr == nil && cur.RefreshToken() == oldRefresh {
		if err := t.WriteOAuth(o); err != nil {
			return
		}
	}
	c.SyncBackClaude(ctx, t)
}

// LiveProbe describes the exact state of a provider's live CLI credential store.
type LiveProbe struct {
	// State is "active" (matches a vault profile), "unsaved" (valid login not in vault),
	// "signed_out" (no live login), "unidentified" (live login exists, can't resolve owner),
	// "env" (overridden by API key env var), or "error" (store unreadable, e.g. locked keychain).
	State     string `json:"state"`
	ProfileID string `json:"profile_id,omitempty"`
	Key       string `json:"key,omitempty"`
	Email     string `json:"email,omitempty"`
	EnvVar    string `json:"env_var,omitempty"`
	Error     string `json:"error,omitempty"`
}

// ProbeLive inspects the live CLI credential store for prov without mutating it.
func (c *Core) ProbeLive(ctx context.Context, prov vault.Provider, allowNetwork bool) LiveProbe {
	switch prov {
	case vault.Claude:
		o, err := claude.DefaultTarget().ReadOAuth()
		if err != nil {
			return LiveProbe{State: "error", Error: err.Error()}
		}
		if !o.HasLogin() {
			return LiveProbe{State: "signed_out"}
		}
		id := c.identifyClaude(ctx, o, allowNetwork)
		if id.Found {
			return LiveProbe{State: "active", ProfileID: id.Profile.ID, Key: id.Key, Email: id.Profile.Email}
		}
		if id.Key != "" {
			email := claude.ParseAccount(id.Account).EmailAddress
			return LiveProbe{State: "unsaved", Key: id.Key, Email: email}
		}
		return LiveProbe{State: "unidentified"}

	case vault.Codex:
		a, err := codex.Load(codex.LivePath())
		if err != nil {
			return LiveProbe{State: "signed_out"}
		}
		if !a.HasLogin() {
			if a.APIKey() != "" {
				return LiveProbe{State: "env", EnvVar: "OPENAI_API_KEY"}
			}
			return LiveProbe{State: "signed_out"}
		}
		id := a.Identity()
		if id.UserID == "" || id.AccountID == "" {
			return LiveProbe{State: "unidentified", Email: id.Email}
		}
		if p, ok := c.Vault.FindByKey(vault.Codex, id.Key()); ok {
			return LiveProbe{State: "active", ProfileID: p.ID, Key: id.Key(), Email: p.Email}
		}
		return LiveProbe{State: "unsaved", Key: id.Key(), Email: id.Email}

	case vault.Antigravity:
		if v := antigravity.ActiveEnvAuth(); v != "" {
			return LiveProbe{State: "env", EnvVar: v}
		}
		cred, err := antigravity.DefaultTarget().Read()
		if err != nil {
			if err == antigravity.ErrNoLogin {
				return LiveProbe{State: "signed_out"}
			}
			return LiveProbe{State: "error", Error: err.Error()}
		}
		if !cred.HasLogin() {
			return LiveProbe{State: "signed_out"}
		}
		key := cred.Key()
		if key == "" {
			return LiveProbe{State: "unidentified"}
		}
		if p, ok := c.Vault.FindByKey(vault.Antigravity, key); ok {
			return LiveProbe{State: "active", ProfileID: p.ID, Key: key, Email: p.Email}
		}
		return LiveProbe{State: "unsaved", Key: key, Email: cred.Email()}
	}
	return LiveProbe{State: "signed_out"}
}
