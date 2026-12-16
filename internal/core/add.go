package core

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/keychain"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/stream"
	"github.com/medpar/dial/internal/vault"
)

// LoginOptions tune an isolated browser login.
type LoginOptions struct {
	Email     string          // Claude: prefill the login page
	SSO       bool            // Claude: force SSO
	Device    bool            // Codex: device-code flow (headless machines)
	NoBrowser bool            // Antigravity: print URL & read code from stdin
	Emitter   *stream.Emitter // When non-nil, stream structured events (no Terminal popup)
}

// isolatedLogin runs the provider's own login command in a throwaway home so
// the current login is never disturbed, returning that throwaway directory.
func isolatedLogin(ctx context.Context, p vault.Provider, opt LoginOptions) (dir string, cleanup func(), err error) {
	root := filepath.Join(paths.DialHome(), "tmp")
	if err := os.MkdirAll(root, 0o700); err != nil {
		return "", nil, err
	}
	cleanStaleLogins(root)
	dir, err = os.MkdirTemp(root, "login-")
	if err != nil {
		return "", nil, err
	}
	cleanup = func() {
		if p == vault.Claude && keychain.Available() {
			_ = keychain.Delete(claude.DirTarget(dir).KeychainService(), "")
		}
		_ = os.RemoveAll(dir)
	}
	var bin string
	var args []string
	var env []string
	for _, kv := range os.Environ() {
		k, _, _ := strings.Cut(kv, "=")
		switch k {
		case "CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN", "CODEX_HOME", "ELECTRON_RUN_AS_NODE":
			continue
		}
		if p == vault.Antigravity && (k == "HOME" || k == "XDG_CONFIG_HOME" || k == "XDG_CACHE_HOME" || k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" || k == "GEMINI_API_KEY" || k == "GOOGLE_API_KEY") {
			continue
		}
		env = append(env, kv)
	}
	switch p {
	case vault.Claude:
		bin = "claude"
		args = []string{"auth", "login", "--claudeai"}
		if opt.Email != "" {
			args = append(args, "--email", opt.Email)
		}
		if opt.SSO {
			args = append(args, "--sso")
		}
		env = append(env, "CLAUDE_CONFIG_DIR="+dir)
	case vault.Codex:
		bin = "codex"
		args = []string{"login", "-c", `cli_auth_credentials_store="file"`}
		if opt.Device {
			args = append(args, "--device-auth")
		}
		env = append(env, "CODEX_HOME="+dir)
	case vault.Antigravity:
		bin = "agy"
		args = []string{"login"}
		if opt.NoBrowser {
			args = append(args, "--no-browser")
		}
		// Force file storage under throwaway HOME so the real macOS Keychain
		// and running Antigravity.app are never touched during sign-in.
		env = append(env,
			"HOME="+dir,
			"XDG_CONFIG_HOME="+filepath.Join(dir, ".config"),
			"XDG_CACHE_HOME="+filepath.Join(dir, ".cache"),
			"AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1",
			"AGY_CLI_DISABLE_AUTO_UPDATE=1",
		)
	default:
		cleanup()
		return "", nil, fmt.Errorf("unknown provider %q", p)
	}
	path, err := FindBinary(bin)
	if err != nil {
		cleanup()
		return "", nil, err
	}
	if opt.NoBrowser {
		opt.Emitter.Status(fmt.Sprintf("Open the %s sign-in link in your browser, then paste the code below…", p.DisplayName()))
	} else {
		opt.Emitter.Status(fmt.Sprintf("Opening %s sign-in in your browser…", p.DisplayName()))
	}
	err = stream.Run(ctx, stream.RunOptions{
		Path:        path,
		Args:        args,
		Env:         env,
		UsePTY:      opt.Emitter != nil,
		Interactive: opt.Emitter == nil,
		Emitter:     opt.Emitter,
	})
	if err != nil {
		cleanup()
		if ctx.Err() != nil {
			return "", nil, fmt.Errorf("sign-in cancelled")
		}
		return "", nil, fmt.Errorf("%s login failed: %w", bin, err)
	}
	return dir, cleanup, nil
}

// cleanStaleLogins removes throwaway homes (and their keychain items) left
// behind by interrupted logins older than an hour.
func cleanStaleLogins(root string) {
	entries, _ := os.ReadDir(root)
	for _, e := range entries {
		if !e.IsDir() || !strings.HasPrefix(e.Name(), "login-") {
			continue
		}
		info, err := e.Info()
		if err != nil || time.Since(info.ModTime()) < time.Hour {
			continue
		}
		dir := filepath.Join(root, e.Name())
		if keychain.Available() {
			_ = keychain.Delete(claude.DirTarget(dir).KeychainService(), "")
		}
		_ = os.RemoveAll(dir)
	}
}

// Add logs in a new account without disturbing the current one and stores it.
// If the account already exists its login is replaced by the new token family.
func (c *Core) Add(ctx context.Context, p vault.Provider, label string, opt LoginOptions) (vault.Profile, bool, error) {
	dir, cleanup, err := isolatedLogin(ctx, p, opt)
	if err != nil {
		return vault.Profile{}, false, err
	}
	defer cleanup()
	opt.Emitter.Status("Saving credentials to Dial vault…")
	l, err := c.Lock()
	if err != nil {
		return vault.Profile{}, false, err
	}
	defer l.Release()
	var prof vault.Profile
	var created bool
	switch p {
	case vault.Claude:
		prof, created, err = c.importFreshClaude(ctx, claude.DirTarget(dir), label)
	case vault.Codex:
		var a *codex.Auth
		a, err = codex.Load(filepath.Join(dir, codex.AuthFile))
		if err != nil {
			return vault.Profile{}, false, fmt.Errorf("codex login wrote no auth.json: %w", err)
		}
		prof, created, err = c.ImportCodexAuth(a, label, "login", NewLineage())
	case vault.Antigravity:
		var cred *antigravity.Credential
		cred, err = antigravity.FileTarget(dir).Read()
		if err != nil || !cred.HasLogin() {
			return vault.Profile{}, false, fmt.Errorf("agy login wrote no credentials")
		}
		prof, created, err = c.ImportAntigravity(cred, label, "login", NewLineage())
	}
	if err == nil {
		c.clearStaleUsage(prof)
		verb := "Renewed"
		if created {
			verb = "Added"
		}
		state.LogEvent(state.Event{
			At:       time.Now().UTC(),
			Kind:     "login",
			Provider: string(p),
			Profile:  prof.ID,
			OK:       true,
			Message:  fmt.Sprintf("%s %s account %s", verb, p.DisplayName(), prof.Display()),
		})
	}
	return prof, created, err
}

func (c *Core) importFreshClaude(ctx context.Context, t claude.Target, label string) (vault.Profile, bool, error) {
	o, err := t.ReadOAuth()
	if err != nil {
		return vault.Profile{}, false, err
	}
	if !o.HasLogin() {
		return vault.Profile{}, false, fmt.Errorf("claude login produced no credentials")
	}
	raw, _ := t.ReadAccount()
	acct := claude.ParseAccount(raw)
	if acct.AccountUUID == "" || acct.OrganizationUUID == "" {
		prof, err := claude.FetchProfile(ctx, o)
		if err != nil {
			return vault.Profile{}, false, fmt.Errorf("identify Claude login: %w", err)
		}
		raw = claude.AccountFromProfile(prof)
		acct = claude.ParseAccount(raw)
	}
	p, created, err := c.storeClaude(o, raw, acct, label, "login", NewLineage())
	if err == nil {
		p = c.enrichClaude(ctx, p, o)
	}
	return p, created, err
}

// Mint performs an isolated login and returns credentials without storing them,
// for seeding a remote machine with its own independent token family.
func (c *Core) Mint(ctx context.Context, p vault.Provider, opt LoginOptions) (vault.Profile, Secret, error) {
	dir, cleanup, err := isolatedLogin(ctx, p, opt)
	if err != nil {
		return vault.Profile{}, Secret{}, err
	}
	defer cleanup()
	opt.Emitter.Status("Preparing credentials for remote host…")
	switch p {
	case vault.Claude:
		t := claude.DirTarget(dir)
		o, err := t.ReadOAuth()
		if err != nil || !o.HasLogin() {
			return vault.Profile{}, Secret{}, fmt.Errorf("claude login produced no credentials")
		}
		raw, _ := t.ReadAccount()
		acct := claude.ParseAccount(raw)
		if acct.AccountUUID == "" {
			prof, err := claude.FetchProfile(ctx, o)
			if err != nil {
				return vault.Profile{}, Secret{}, err
			}
			raw = claude.AccountFromProfile(prof)
			acct = claude.ParseAccount(raw)
		}
		meta := vault.Profile{Provider: vault.Claude, Email: acct.EmailAddress, AccountID: acct.AccountUUID, OrgID: acct.OrganizationUUID, OrgName: acct.OrganizationName, Plan: ClaudePlan(o.Subscription(), o.RateLimitTier()), Tier: o.RateLimitTier(), Lineage: NewLineage()}
		return meta, Secret{Claude: o.JSON(), Account: raw}, nil
	case vault.Codex:
		a, err := codex.Load(filepath.Join(dir, codex.AuthFile))
		if err != nil {
			return vault.Profile{}, Secret{}, err
		}
		id := a.Identity()
		b, _ := a.Bytes()
		meta := vault.Profile{Provider: vault.Codex, Email: id.Email, AccountID: id.AccountID, UserID: id.UserID, OrgName: id.OrgName, Plan: id.Plan, Lineage: NewLineage()}
		return meta, Secret{Codex: b}, nil
	case vault.Antigravity:
		cred, err := antigravity.FileTarget(dir).Read()
		if err != nil || !cred.HasLogin() {
			return vault.Profile{}, Secret{}, fmt.Errorf("agy login produced no credentials")
		}
		b, _ := cred.Bytes()
		meta := vault.Profile{Provider: vault.Antigravity, Email: cred.Email(), Name: cred.Name(), AccountID: cred.Email(), Plan: cred.AuthMethod(), Lineage: NewLineage()}
		return meta, Secret{Antigravity: b}, nil
	}
	return vault.Profile{}, Secret{}, fmt.Errorf("unknown provider %q", p)
}
