package core

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"runtime"
	"strings"
	"sync"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/codex"
	"github.com/medpar/dial/internal/remote"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/stream"
	"github.com/medpar/dial/internal/usage"
	"github.com/medpar/dial/internal/vault"
)

type RemoteProfile struct {
	Provider        vault.Provider  `json:"provider"`
	ID              string          `json:"id"`
	Key             string          `json:"key"`
	Label           string          `json:"label"`
	Email           string          `json:"email,omitempty"`
	Plan            string          `json:"plan,omitempty"`
	Lineage         string          `json:"lineage,omitempty"`
	Active          bool            `json:"active"`
	LoggedIn        bool            `json:"logged_in"`
	AuthState       usage.AuthState `json:"auth_state,omitempty"`
	AuthError       string          `json:"auth_error,omitempty"`
	ExpiredSince    *time.Time      `json:"expired_since,omitempty"`
	LastRefreshedAt *time.Time      `json:"last_refreshed_at,omitempty"`
}

type RemoteInfo struct {
	Version  string          `json:"version"`
	Host     string          `json:"host"`
	OS       string          `json:"os,omitempty"`
	Arch     string          `json:"arch,omitempty"`
	CLIs     map[string]bool `json:"clis,omitempty"`
	Profiles []RemoteProfile `json:"profiles"`
}

type Push struct {
	Profile vault.Profile `json:"profile"`
	Secret  Secret        `json:"secret"`
}

type ApplyRequest struct {
	Provider vault.Provider `json:"provider"`
	Key      string         `json:"key"`
	Label    string         `json:"label,omitempty"`
	Activate bool           `json:"activate"`
	Seed     bool           `json:"seed,omitempty"`
	Remove   bool           `json:"remove,omitempty"`
	Force    bool           `json:"force,omitempty"`
	Push     *Push          `json:"push,omitempty"`
	From     string         `json:"from,omitempty"`
}

type ApplyResponse struct {
	OK        bool   `json:"ok"`
	ProfileID string `json:"profile_id,omitempty"`
	Missing   bool   `json:"missing,omitempty"`
	Expired   bool   `json:"expired,omitempty"`
	Message   string `json:"message,omitempty"`
}

// Info describes this host for a remote caller (never includes secrets).
func (c *Core) Info(version string) RemoteInfo {
	host, _ := os.Hostname()
	clis := map[string]bool{}
	for _, pair := range [][2]string{{"claude", "claude"}, {"codex", "codex"}, {"antigravity", "agy"}} {
		_, err := FindBinary(pair[1])
		clis[pair[0]] = err == nil
	}
	info := RemoteInfo{
		Version:  version,
		Host:     host,
		OS:       runtime.GOOS,
		Arch:     runtime.GOARCH,
		CLIs:     clis,
		Profiles: []RemoteProfile{},
	}
	cache := usage.LoadCache()
	for _, prov := range vault.Providers {
		live := c.LiveKey(prov)
		list, _ := c.Vault.List(prov)
		for _, p := range list {
			loggedIn := c.ProfileHasLogin(p)
			tokFP := c.ProfileTokenFP(p)
			as := usage.AuthUnknown
			ae := ""
			if !loggedIn {
				as = usage.AuthLoggedOut
			} else if r, ok := cache.Get(p.Ref()); ok {
				if r.IsExpiredFor(tokFP) {
					as, ae = usage.AuthExpired, r.Error
				} else if r.AuthState == usage.AuthOK || (r.Error == "" && !r.FetchedAt.IsZero()) {
					as = usage.AuthOK
				} else if r.AuthState == usage.AuthError {
					as, ae = usage.AuthError, r.Error
				}
			}
			info.Profiles = append(info.Profiles, RemoteProfile{
				Provider:        prov,
				ID:              p.ID,
				Key:             p.Key(),
				Label:           p.Display(),
				Email:           p.Email,
				Plan:            p.Plan,
				Lineage:         p.Lineage,
				Active:          live != "" && strings.EqualFold(p.Key(), live),
				LoggedIn:        loggedIn,
				AuthState:       as,
				AuthError:       ae,
				ExpiredSince:    p.ExpiredSince,
				LastRefreshedAt: p.LastRefreshedAt,
			})
		}
	}
	return info
}

// Apply handles a remote caller's request on this host.
func (c *Core) Apply(ctx context.Context, req ApplyRequest) ApplyResponse {
	p, ok := c.Vault.FindByKey(req.Provider, req.Key)
	if req.Remove {
		if !ok {
			return ApplyResponse{OK: true, Message: "already absent"}
		}
		if err := c.DeleteProfile(p); err != nil {
			return ApplyResponse{Message: err.Error()}
		}
		return ApplyResponse{OK: true, ProfileID: p.ID, Message: "removed"}
	}
	if req.Push != nil {
		var err error
		p, err = c.acceptPush(req, p, ok)
		if err != nil {
			return ApplyResponse{Message: err.Error()}
		}
		ok = true
	}
	if !ok {
		return ApplyResponse{Missing: true, Message: fmt.Sprintf("no %s login for %s on this host", req.Provider, req.Label)}
	}
	// Only block activation when the cached verdict is an authoritative terminal
	// expiry matching the CURRENT refresh token fingerprint (and not a fresh push).
	if req.Activate && req.Push == nil && !req.Force {
		if r, cached := usage.LoadCache().Get(p.Ref()); cached && r.IsExpiredFor(c.ProfileTokenFP(p)) {
			return ApplyResponse{Missing: true, Expired: true, ProfileID: p.ID, Message: fmt.Sprintf("%s login for %s expired on this host", req.Provider, req.Label)}
		}
	}
	if req.Activate {
		if err := c.Use(ctx, p); err != nil {
			return ApplyResponse{ProfileID: p.ID, Message: err.Error()}
		}
	}
	return ApplyResponse{OK: true, ProfileID: p.ID}
}

func (c *Core) acceptPush(req ApplyRequest, existing vault.Profile, exists bool) (vault.Profile, error) {
	l, err := c.Lock()
	if err != nil {
		return existing, err
	}
	defer l.Release()
	meta := req.Push.Profile
	origin := "remote"
	if req.From != "" {
		origin = "remote:" + req.From
	}
	var p vault.Profile
	switch req.Provider {
	case vault.Claude:
		o, err := claude.NewOAuth(req.Push.Secret.Claude)
		if err != nil || !o.HasLogin() {
			return existing, errors.New("pushed Claude credentials are empty")
		}
		raw := req.Push.Secret.Account
		acct := claude.ParseAccount(raw)
		if acct.Key() != req.Key {
			return existing, errors.New("pushed credentials do not match the requested account")
		}
		if exists && !req.Seed && existing.Lineage != meta.Lineage {
			return existing, nil
		}
		p, _, err = c.storeClaude(o, raw, acct, req.Label, origin, meta.Lineage)
		if err != nil {
			return existing, err
		}
	case vault.Codex:
		a, err := codex.Parse(req.Push.Secret.Codex)
		if err != nil || !a.HasLogin() {
			return existing, errors.New("pushed Codex auth is empty")
		}
		if a.Identity().Key() != req.Key {
			return existing, errors.New("pushed credentials do not match the requested account")
		}
		if exists && !req.Seed && existing.Lineage != meta.Lineage {
			return existing, nil
		}
		p, _, err = c.ImportCodexAuth(a, req.Label, origin, meta.Lineage)
		if err != nil {
			return existing, err
		}
	case vault.Antigravity:
		cred, err := antigravity.Parse(req.Push.Secret.Antigravity)
		if err != nil || !cred.HasLogin() {
			return existing, errors.New("pushed Antigravity credentials are empty")
		}
		if !strings.EqualFold(cred.Key(), req.Key) {
			return existing, errors.New("pushed credentials do not match the requested account")
		}
		if exists && !req.Seed && existing.Lineage != meta.Lineage {
			return existing, nil
		}
		p, _, err = c.ImportAntigravity(cred, req.Label, origin, meta.Lineage)
		if err != nil {
			return existing, err
		}
	default:
		return existing, errors.New("unknown provider")
	}
	// Always clear any stale cached "expired" verdict after a seed/push!
	c.clearStaleUsage(p)
	return p, nil
}

func (c *Core) Remote(name string) (state.Remote, error) {
	for _, r := range c.Config.Remotes {
		if r.Name == name {
			return r, nil
		}
	}
	return state.Remote{}, fmt.Errorf("no remote named %q", name)
}

func RemoteFollows(r state.Remote, p vault.Provider) bool {
	if len(r.Providers) == 0 {
		return true
	}
	for _, x := range r.Providers {
		if pp, ok := vault.ParseProvider(x); ok && pp == p {
			return true
		}
		if strings.EqualFold(x, string(p)) {
			return true
		}
	}
	return false
}

func callApply(ctx context.Context, r state.Remote, req ApplyRequest) (ApplyResponse, error) {
	body, _ := json.Marshal(req)
	out, err := remote.Run(ctx, r, []string{"remote-agent", "apply"}, body, 40*time.Second)
	var resp ApplyResponse
	if jerr := json.Unmarshal(out, &resp); jerr == nil && (resp.OK || resp.Message != "") {
		return resp, nil
	}
	if err != nil {
		return resp, err
	}
	return resp, fmt.Errorf("%s: unexpected reply from dial", r.Name)
}

func (c *Core) RemoteInfo(ctx context.Context, r state.Remote) (RemoteInfo, error) {
	out, err := remote.Run(ctx, r, []string{"remote-agent", "info"}, nil, 20*time.Second)
	if err != nil {
		return RemoteInfo{}, err
	}
	var info RemoteInfo
	if err := json.Unmarshal(out, &info); err != nil {
		return info, fmt.Errorf("%s: unexpected reply from dial", r.Name)
	}
	return info, nil
}

// RemoteUse activates p directly on a single remote r (even if r.Auto is false).
func (c *Core) RemoteUse(ctx context.Context, r state.Remote, p vault.Profile) state.SyncResult {
	host, _ := os.Hostname()
	res := state.SyncResult{Remote: r.Name, At: time.Now().UTC(), ProfileID: p.ID}
	resp, err := callApply(ctx, r, ApplyRequest{Provider: p.Provider, Key: p.Key(), Label: p.Display(), Activate: true, From: host})
	switch {
	case err != nil:
		res.Message = err.Error()
	case resp.Missing:
		res.Missing = true
		res.Expired = resp.Expired || strings.Contains(resp.Message, "expired")
		if res.Expired {
			res.Message = fmt.Sprintf("%s login expired on %s", p.Display(), r.Name)
		} else {
			res.Message = fmt.Sprintf("%s not yet set up on %s", p.Display(), r.Name)
		}
	case !resp.OK:
		res.Message = resp.Message
	default:
		res.OK = true
		res.ProfileID = resp.ProfileID
		res.Message = p.Display()
	}
	_ = state.Update(func(s *state.State) {
		s.Sync[r.Name+":"+string(p.Provider)] = res
	})
	return res
}

// RemoteRemoveProfile deletes an account profile from remote r.
func (c *Core) RemoteRemoveProfile(ctx context.Context, r state.Remote, prov vault.Provider, key string) (ApplyResponse, error) {
	return callApply(ctx, r, ApplyRequest{Provider: prov, Key: key, Remove: true})
}

// SyncRemotes makes every auto remote following p.Provider switch to p.
func (c *Core) SyncRemotes(ctx context.Context, p vault.Profile) []state.SyncResult {
	var targets []state.Remote
	for _, r := range c.Config.Remotes {
		if r.Auto && RemoteFollows(r, p.Provider) {
			targets = append(targets, r)
		}
	}
	if len(targets) == 0 {
		return nil
	}
	results := make([]state.SyncResult, len(targets))
	var wg sync.WaitGroup
	for i, r := range targets {
		wg.Add(1)
		go func(i int, r state.Remote) {
			defer wg.Done()
			results[i] = c.RemoteUse(ctx, r, p)
		}(i, r)
	}
	wg.Wait()
	return results
}

// Seed mints a fresh login for p here (browser) and installs it on r as r's
// own independent token family. Nothing changes in the local vault.
func (c *Core) Seed(ctx context.Context, r state.Remote, p vault.Profile, opt LoginOptions, activate bool) (ApplyResponse, error) {
	if opt.Email == "" {
		opt.Email = p.Email
	}
	meta, secret, err := c.Mint(ctx, p.Provider, opt)
	if err != nil {
		return ApplyResponse{}, err
	}
	if !strings.EqualFold(meta.Key(), p.Key()) {
		return ApplyResponse{}, fmt.Errorf("you signed in as %s, expected %s; sign in to the matching account and retry", meta.Email, p.Email)
	}
	opt.Emitter.Status(fmt.Sprintf("Installing login on %s…", r.Name))
	host, _ := os.Hostname()
	resp, err := callApply(ctx, r, ApplyRequest{
		Provider: p.Provider, Key: p.Key(), Label: p.Display(), Activate: activate, Seed: true,
		Push: &Push{Profile: meta, Secret: secret}, From: host,
	})
	if err == nil && resp.OK {
		_ = state.Update(func(s *state.State) {
			if activate {
				s.Sync[r.Name+":"+string(p.Provider)] = state.SyncResult{
					Remote: r.Name, At: time.Now().UTC(), OK: true, ProfileID: resp.ProfileID, Message: p.Display(),
				}
			}
		})
		state.LogEvent(state.Event{
			At: time.Now().UTC(), Kind: "remote", Provider: string(p.Provider), Profile: p.ID, OK: true,
			Message: fmt.Sprintf("Seeded %s (%s) to %s", p.Display(), p.Provider.DisplayName(), r.Name),
		})
	}
	return resp, err
}

// Share copies this host's login for p to r (same token family). Prefer Seed
// when both machines may use the account concurrently.
func (c *Core) Share(ctx context.Context, r state.Remote, p vault.Profile, activate bool) (ApplyResponse, error) {
	secret, err := c.ExportSecret(p)
	if err != nil {
		return ApplyResponse{}, err
	}
	host, _ := os.Hostname()
	return callApply(ctx, r, ApplyRequest{
		Provider: p.Provider, Key: p.Key(), Label: p.Display(), Activate: activate, Seed: true,
		Push: &Push{Profile: p, Secret: secret}, From: host,
	})
}

// InstallRemote installs or updates dial on r over SSH.
func (c *Core) InstallRemote(ctx context.Context, r state.Remote, localDir string, emit *stream.Emitter) (string, error) {
	return remote.Install(ctx, r, localDir, emit)
}
