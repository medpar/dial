package core

import (
	"context"
	"time"

	"github.com/medpar/dial/internal/antigravity"
	"github.com/medpar/dial/internal/claude"
	"github.com/medpar/dial/internal/desktop"
	"github.com/medpar/dial/internal/paths"
	"github.com/medpar/dial/internal/state"
	"github.com/medpar/dial/internal/tokens"
	"github.com/medpar/dial/internal/vault"
)

// FollowExternalChanges detects account changes made outside dial (e.g.
// `/login`, `codex login`, `agy login`, or signing in inside Claude Desktop),
// folds newer tokens back into the vault, records them, and notifies auto remotes.
func (c *Core) FollowExternalChanges(ctx context.Context) []state.SyncResult {
	if c.Config.AutoImportExternal {
		if l, err := c.Lock(); err == nil {
			c.SyncBackClaude(ctx, claude.DefaultTarget())
			c.SyncBackCodex(paths.CodexHome())
			c.SyncBackAntigravity(antigravity.DefaultTarget())
			l.Release()
		}
	}
	s := state.Load()
	stateChanged := false
	var changed []vault.Profile
	for _, prov := range vault.Providers {
		probe := c.ProbeLive(ctx, prov, false)
		if probe.State != "active" || probe.ProfileID == "" {
			continue
		}
		if s.Active[string(prov)] == probe.ProfileID {
			continue
		}
		prev := s.Active[string(prov)]
		s.Active[string(prov)] = probe.ProfileID
		s.Switched[string(prov)] = time.Now().UTC()
		stateChanged = true
		if p, err := c.Vault.Get(prov, probe.ProfileID); err == nil {
			tokens.RecordSwitch(string(prov), p.Key(), time.Now())
		}
		if prev != "" {
			if p, err := c.Vault.Get(prov, probe.ProfileID); err == nil {
				changed = append(changed, p)
			}
		}
	}
	if paths.IsMac() && desktop.Claude.Installed() {
		cur := desktop.ClaudeAccountIn(desktop.Claude.DataDir())
		if cur.LoggedIn && s.Active["claude-desktop"] != cur.AccountUUID {
			first := s.Active["claude-desktop"] == ""
			s.Active["claude-desktop"] = cur.AccountUUID
			s.Switched["claude-desktop"] = time.Now().UTC()
			stateChanged = true
			tokens.RecordSwitch("claude-desktop", c.desktopAccountKey(cur.AccountUUID), time.Now())
			if p, ok := c.claudeProfileForAccount(cur.AccountUUID); ok && !first {
				for i := range changed {
					if changed[i].Provider == vault.Claude {
						changed = append(changed[:i], changed[i+1:]...)
						break
					}
				}
				changed = append(changed, p)
			}
		}
	}
	if stateChanged {
		_ = state.Save(s)
	}
	if len(changed) == 0 {
		return nil
	}
	var results []state.SyncResult
	for _, p := range changed {
		results = append(results, c.SyncRemotes(ctx, p)...)
	}
	return results
}
