package core

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

func newIsolatedCore(t *testing.T) *Core {
	t.Helper()
	home := t.TempDir()
	t.Setenv("HOME", home)
	t.Setenv("DIAL_HOME", filepath.Join(home, ".dial"))
	t.Setenv("CODEX_HOME", filepath.Join(home, ".codex"))
	t.Setenv("CLAUDE_CONFIG_DIR", filepath.Join(home, ".claude"))
	t.Setenv("DIAL_GEMINI_DIR", filepath.Join(home, ".gemini"))
	t.Setenv("DIAL_CLAUDE_STORE", "file")
	t.Setenv("DIAL_AGY_STORE", "file")
	t.Setenv("DIAL_CLAUDE_DESKTOP_DATA", filepath.Join(home, "claude-desktop"))
	t.Setenv("DIAL_CODEX_DESKTOP_DATA", filepath.Join(home, "codex-desktop"))
	t.Setenv("DIAL_ANTIGRAVITY_DESKTOP_DATA", filepath.Join(home, "agy-desktop"))
	return &Core{Vault: vault.Open(), Config: state.DefaultConfig()}
}

func makeClaudeOAuth(access, refresh string, exp, rexp time.Time) *claude.OAuth {
	m := map[string]any{
		"accessToken":      access,
		"refreshToken":     refresh,
		"expiresAt":        exp.UnixMilli(),
		"subscriptionType": "max",
		"rateLimitTier":    "default_claude_max_5x",
	}
	if !rexp.IsZero() {
		m["refreshTokenExpiresAt"] = rexp.UnixMilli()
	}
	b, _ := json.Marshal(m)
	o, _ := claude.NewOAuth(b)
	return o
}

func makeClaudeAcct(uuid, org, email string) ([]byte, claude.Account) {
	a := claude.Account{AccountUUID: uuid, OrganizationUUID: org, EmailAddress: email, OrganizationName: "Acme"}
	b, _ := json.Marshal(a)
	return b, a
}

// Reproduces the exact v0.3.3 bug where refreshing a live Claude profile with
// an expired access token updated the vault but failed to write the new token
// back to the live credential store.
func TestClaudeLiveRefreshWritesBackToLive(t *testing.T) {
	c := newIsolatedCore(t)
	origTok, origUsage, origProf := claude.TokenURL, claude.UsageURL, claude.ProfileURL
	defer func() { claude.TokenURL, claude.UsageURL, claude.ProfileURL = origTok, origUsage, origProf }()

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/token":
			w.Write([]byte(`{"access_token":"at-new","refresh_token":"rt-new","expires_in":28800,"refresh_token_expires_in":432000}`))
		case "/usage":
			if r.Header.Get("Authorization") != "Bearer at-new" {
				w.WriteHeader(401)
				return
			}
			w.Write([]byte(`{"five_hour":{"utilization":12},"seven_day":{"utilization":34}}`))
		}
	}))
	defer srv.Close()
	claude.TokenURL, claude.UsageURL, claude.ProfileURL = srv.URL+"/token", srv.URL+"/usage", srv.URL+"/profile"

	expiredAt := time.Now().Add(-time.Hour)
	o := makeClaudeOAuth("at-old", "rt-old", expiredAt, time.Now().Add(48*time.Hour))
	rawAcct, acct := makeClaudeAcct("acc-1", "org-1", "mario@example.com")
	p, _, err := c.storeClaude(o, rawAcct, acct, "mario", "test", "lin1")
	if err != nil {
		t.Fatal(err)
	}
	if err := c.Use(context.Background(), p); err != nil {
		t.Fatal(err)
	}

	reps := c.Usage(context.Background(), []vault.Profile{p}, UsageOptions{Force: true})
	if reps[0].Error != "" || reps[0].AuthState != usage.AuthOK {
		t.Fatalf("usage failed: %+v", reps[0])
	}
	liveO, err := claude.DefaultTarget().ReadOAuth()
	if err != nil {
		t.Fatal(err)
	}
	if liveO.RefreshToken() != "rt-new" || liveO.AccessToken() != "at-new" {
		t.Fatalf("live store not updated after refresh! got refresh=%q access=%q", liveO.RefreshToken(), liveO.AccessToken())
	}
	// Active indicator must still recognize the profile immediately (no network).
	if got := c.ActiveID(vault.Claude); got != p.ID {
		t.Fatalf("ActiveID = %q, want %q", got, p.ID)
	}
}

// Verifies transient errors (503/429) never mark a profile AuthExpired and
// that repeated polls during backoff do NOT extend RefreshBackoffUntil.
func TestTransientRefreshErrorAndNonResettingBackoff(t *testing.T) {
	c := newIsolatedCore(t)
	origTok, origUsage := claude.TokenURL, claude.UsageURL
	defer func() { claude.TokenURL, claude.UsageURL = origTok, origUsage }()

	var tokenHits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/token":
			tokenHits.Add(1)
			w.WriteHeader(503)
			w.Write([]byte(`{"error":"server_error","error_description":"temporarily unavailable"}`))
		case "/usage":
			w.WriteHeader(401)
		}
	}))
	defer srv.Close()
	claude.TokenURL, claude.UsageURL = srv.URL+"/token", srv.URL+"/usage"

	o := makeClaudeOAuth("at-old", "rt-old", time.Now().Add(-time.Hour), time.Now().Add(48*time.Hour))
	rawAcct, acct := makeClaudeAcct("acc-1", "org-1", "a@b.com")
	p, _, _ := c.storeClaude(o, rawAcct, acct, "a", "test", "lin1")

	reps1 := c.Usage(context.Background(), []vault.Profile{p}, UsageOptions{MaxAge: time.Minute})
	if reps1[0].AuthState == usage.AuthExpired {
		t.Fatalf("503 should NOT mark profile expired: %+v", reps1[0])
	}
	if reps1[0].RefreshBackoffUntil == nil {
		t.Fatal("expected RefreshBackoffUntil to be set")
	}
	firstUntil := *reps1[0].RefreshBackoffUntil
	gotProf, _ := c.Vault.Get(vault.Claude, p.ID)
	if gotProf.ExpiredSince != nil {
		t.Fatalf("503 must not set ExpiredSince: %v", gotProf.ExpiredSince)
	}

	time.Sleep(25 * time.Millisecond)
	reps2 := c.Usage(context.Background(), []vault.Profile{p}, UsageOptions{MaxAge: time.Minute})
	if tokenHits.Load() != 1 {
		t.Fatalf("expected backoff to skip second token call, got %d hits", tokenHits.Load())
	}
	if reps2[0].RefreshBackoffUntil == nil || !reps2[0].RefreshBackoffUntil.Equal(firstUntil) {
		t.Fatalf("backoff timer was reset! first=%v second=%v", firstUntil, reps2[0].RefreshBackoffUntil)
	}
	// Remote Apply must still allow activating a transiently-errored profile.
	resp := c.Apply(context.Background(), ApplyRequest{Provider: vault.Claude, Key: p.Key(), Activate: true})
	if !resp.OK {
		t.Fatalf("transient error blocked Apply: %+v", resp)
	}
}

// Verifies terminal 400 invalid_grant marks expired + sets ExpiredSince, and
// a fresh Seed/Import clears both immediately.
func TestTerminalExpiryAndSeedClearsStale(t *testing.T) {
	c := newIsolatedCore(t)
	origTok, origUsage := codex.TokenURL, codex.UsageURL
	defer func() { codex.TokenURL, codex.UsageURL = origTok, origUsage }()

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(401)
		if r.URL.Path == "/token" {
			w.Write([]byte(`{"error":"invalid_grant","error_description":"Could not validate your refresh token. Please try signing in again."}`))
		}
	}))
	defer srv.Close()
	codex.TokenURL, codex.UsageURL = srv.URL+"/token", srv.URL+"/usage"

	p, _, _ := c.ImportCodexAuth(codexAuth("u1", "a1", "a@b.com", "r-dead", time.Now()), "work", "test", "lin1")
	reps := c.Usage(context.Background(), []vault.Profile{p}, UsageOptions{Force: true})
	if reps[0].AuthState != usage.AuthExpired {
		t.Fatalf("expected AuthExpired, got %+v", reps[0])
	}
	gotProf, _ := c.Vault.Get(vault.Codex, p.ID)
	if gotProf.ExpiredSince == nil {
		t.Fatal("expected ExpiredSince to be set")
	}

	// Apply without Push refuses the expired token.
	resp := c.Apply(context.Background(), ApplyRequest{Provider: vault.Codex, Key: p.Key(), Activate: true})
	if resp.OK || !resp.Expired {
		t.Fatalf("expected Apply to reject expired token, got %+v", resp)
	}

	// Seeding a fresh login clears ExpiredSince and stale usage cache.
	fresh := codexAuth("u1", "a1", "a@b.com", "r-fresh", time.Now())
	fb, _ := fresh.Bytes()
	meta := p
	meta.Lineage = "lin2"
	seedResp := c.Apply(context.Background(), ApplyRequest{
		Provider: vault.Codex, Key: p.Key(), Label: "work", Seed: true, Activate: false,
		Push: &Push{Profile: meta, Secret: Secret{Codex: fb}},
	})
	if !seedResp.OK {
		t.Fatalf("seed failed: %+v", seedResp)
	}
	gotProf, _ = c.Vault.Get(vault.Codex, p.ID)
	if gotProf.ExpiredSince != nil {
		t.Fatalf("ExpiredSince not cleared after seed: %v", gotProf.ExpiredSince)
	}
	// Subsequent Apply (no Push) MUST succeed immediately!
	actResp := c.Apply(context.Background(), ApplyRequest{Provider: vault.Codex, Key: p.Key(), Activate: true})
	if !actResp.OK {
		t.Fatalf("Apply failed after fresh seed: %+v", actResp)
	}
}

func TestPruneExpiredAfter5Days(t *testing.T) {
	c := newIsolatedCore(t)
	now := time.Now().UTC()
	old := now.Add(-6 * 24 * time.Hour)
	recent := now.Add(-2 * 24 * time.Hour)

	pOld, _, _ := c.ImportCodexAuth(codexAuth("u1", "a1", "old@b.com", "r1", now), "old", "test", "l1")
	pRecent, _, _ := c.ImportCodexAuth(codexAuth("u2", "a2", "rec@b.com", "r2", now), "recent", "test", "l2")
	pActive, _, _ := c.ImportCodexAuth(codexAuth("u3", "a3", "act@b.com", "r3", now), "active", "test", "l3")
	pHealthy, _, _ := c.ImportCodexAuth(codexAuth("u4", "a4", "ok@b.com", "r4", now), "healthy", "test", "l4")

	// Make pActive live.
	_ = c.Use(context.Background(), pActive)

	cache := usage.LoadCache()
	for _, pair := range []struct {
		p  vault.Profile
		ts *time.Time
		st usage.AuthState
	}{
		{pOld, &old, usage.AuthExpired},
		{pRecent, &recent, usage.AuthExpired},
		{pActive, &old, usage.AuthExpired},
		{pHealthy, &old, usage.AuthOK},
	} {
		pair.p.ExpiredSince = pair.ts
		_ = c.Vault.Save(pair.p)
		cache.Put(pair.p.Ref(), usage.Report{FetchedAt: now, AuthState: pair.st, TokenFP: c.ProfileTokenFP(pair.p)})
	}
	_ = cache.Save()

	pruned := c.PruneExpired(5, false)
	if len(pruned) != 1 || pruned[0].ID != pOld.ID {
		t.Fatalf("expected only pOld pruned, got %+v", pruned)
	}
	if _, err := c.Vault.Get(vault.Codex, pOld.ID); err == nil {
		t.Fatal("pOld should be deleted")
	}
	if _, err := c.Vault.Get(vault.Codex, pRecent.ID); err != nil {
		t.Fatal("pRecent should be kept (only 2 days expired)")
	}
	if _, err := c.Vault.Get(vault.Codex, pActive.ID); err != nil {
		t.Fatal("pActive should be kept (currently active)")
	}
	h, err := c.Vault.Get(vault.Codex, pHealthy.ID)
	if err != nil || h.ExpiredSince != nil {
		t.Fatalf("pHealthy should be kept with ExpiredSince cleared: %v %+v", err, h)
	}
}

func TestAntigravityImportSwitchAndRemote(t *testing.T) {
	c := newIsolatedCore(t)
	c1, _ := antigravity.Parse([]byte(`{"id_token_email":"one@gmail.com","auth_method":"consumer","unified":true,"token":{"access_token":"a1","refresh_token":"r1","expiry":"2026-12-20T00:00:00Z"}}`))
	c2, _ := antigravity.Parse([]byte(`{"id_token_email":"two@company.com","auth_method":"workspace","unified":false,"token":{"access_token":"a2","refresh_token":"r2","expiry":"2026-12-20T00:00:00Z"}}`))

	p1, created, err := c.ImportAntigravity(c1, "personal", "test", "l1")
	if err != nil || !created {
		t.Fatalf("import p1: %v %v", err, created)
	}
	p2, _, err := c.ImportAntigravity(c2, "work", "test", "l2")
	if err != nil {
		t.Fatal(err)
	}

	if err := c.Use(context.Background(), p1); err != nil {
		t.Fatal(err)
	}
	if got := c.ActiveID(vault.Antigravity); got != p1.ID {
		t.Fatalf("active = %q, want %q", got, p1.ID)
	}
	// Simulate agy refreshing p1's access token in place before switching to p2.
	c1New, _ := antigravity.Parse([]byte(`{"id_token_email":"one@gmail.com","auth_method":"consumer","unified":true,"token":{"access_token":"a1-refreshed","refresh_token":"r1","expiry":"2026-12-21T00:00:00Z"}}`))
	_ = antigravity.DefaultTarget().Write(c1New)

	if err := c.Use(context.Background(), p2); err != nil {
		t.Fatal(err)
	}
	if got := c.ActiveID(vault.Antigravity); got != p2.ID {
		t.Fatalf("active = %q, want %q", got, p2.ID)
	}
	// Verify p1's refreshed token was synced back into the vault before switching away.
	saved1, _ := c.LoadAntigravity(p1)
	if saved1.Token().AccessToken != "a1-refreshed" {
		t.Fatalf("p1 refreshed token not synced back: %q", saved1.Token().AccessToken)
	}
	// Verify unified flag was toggled off when switching to legacy p2.
	flag := filepath.Join(os.Getenv("HOME"), ".gemini", "antigravity-cli", "antigravity-oauth-token-unified-session")
	if _, err := os.Stat(flag); !os.IsNotExist(err) {
		t.Fatal("unified flag should be removed for legacy credential")
	}

	// Remote Apply remove.
	rmResp := c.Apply(context.Background(), ApplyRequest{Provider: vault.Antigravity, Key: p1.Key(), Remove: true})
	if !rmResp.OK {
		t.Fatalf("remote remove failed: %+v", rmResp)
	}
	if _, err := c.Vault.Get(vault.Antigravity, p1.ID); err == nil {
		t.Fatal("p1 should be removed")
	}
}

func TestKeepAliveProactiveRefresh(t *testing.T) {
	c := newIsolatedCore(t)
	origCTok, origXTok := claude.TokenURL, codex.TokenURL
	defer func() { claude.TokenURL, codex.TokenURL = origCTok, origXTok }()

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/ctok":
			w.Write([]byte(`{"access_token":"cat2","refresh_token":"crt2","expires_in":28800,"refresh_token_expires_in":432000}`))
		case "/xtok":
			w.Write([]byte(`{"access_token":"xat2","refresh_token":"xrt2"}`))
		}
	}))
	defer srv.Close()
	claude.TokenURL, codex.TokenURL = srv.URL+"/ctok", srv.URL+"/xtok"

	// Claude account whose access token is still valid, but refresh token expires in 2 days,
	// and last refresh was 24h ago -> KeepAlive must proactively refresh it!
	o := makeClaudeOAuth("cat1", "crt1", time.Now().Add(4*time.Hour), time.Now().Add(48*time.Hour))
	rawAcct, acct := makeClaudeAcct("acc-k", "org-k", "k@b.com")
	pc, _, _ := c.storeClaude(o, rawAcct, acct, "ck", "test", "l1")
	oldRef := time.Now().Add(-24 * time.Hour)
	pc.LastRefreshedAt = &oldRef
	_ = c.Vault.Save(pc)

	// Codex account refreshed 4 days ago -> KeepAlive must proactively refresh it!
	px, _, _ := c.ImportCodexAuth(codexAuth("uk", "ak", "xk@b.com", "xrt1", time.Now().Add(-4*24*time.Hour)), "xk", "test", "l2")

	res := c.KeepAlive(context.Background())
	if len(res.Refreshed) != 2 {
		t.Fatalf("expected 2 proactive refreshes, got %+v", res)
	}
	cr, _ := c.LoadClaude(pc)
	if cr.OAuth.RefreshToken() != "crt2" {
		t.Fatalf("claude not refreshed: %q", cr.OAuth.RefreshToken())
	}
	xa, _ := c.LoadCodex(px)
	if xa.Tokens().RefreshToken != "xrt2" {
		t.Fatalf("codex not refreshed: %q", xa.Tokens().RefreshToken)
	}
}
