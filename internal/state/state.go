// Package state keeps dial's settings (config.json) and runtime state
// (state.json, including the bounded activity log) under ~/.dial.
package state

import (
	"errors"
	"io/fs"
	"path/filepath"
	"time"

	"github.com/medpar/dial/internal/fsutil"
	"github.com/medpar/dial/internal/paths"
)

type Remote struct {
	Name string `json:"name"`
	// SSH is the ssh destination, e.g. "user@host" or a ~/.ssh/config alias.
	SSH string `json:"ssh"`
	// Dial is the dial binary path on the remote host (default ~/.local/bin/dial).
	Dial string `json:"dial,omitempty"`
	// Providers limits which providers follow local switches (empty = all).
	Providers []string `json:"providers,omitempty"`
	// Auto makes every local switch propagate to this host.
	Auto bool `json:"auto"`
}

type Config struct {
	Remotes []Remote `json:"remotes,omitempty"`
	// SwitchDesktop makes `dial use` also switch/relaunch the desktop app (macOS).
	SwitchDesktop bool `json:"switch_desktop"`
	// RestartApps relaunches a running Codex desktop app after a switch.
	RestartApps bool `json:"restart_apps"`
	// AutoReloadAntigravity restarts running Antigravity.app / IDE after switching.
	// Default false so switching never kills an in-flight IDE conversation unexpectedly.
	AutoReloadAntigravity bool `json:"auto_reload_antigravity"`
	// ClaudeClickAction controls what clicking a Claude account does in the app:
	// "cli_and_focus" (default: switch CLI + focus window if open),
	// "cli_only", or "cli_and_show" (switch CLI + focus or open own window).
	ClaudeClickAction string `json:"claude_click_action,omitempty"`
	// UsageTTL is how long fetched usage stays fresh, in seconds.
	UsageTTL int `json:"usage_ttl_seconds"`
	// RefreshInactive keeps stored logins alive by refreshing idle tokens before expiry.
	RefreshInactive bool `json:"refresh_inactive"`
	// KeepAliveHours is how often keepalive runs (default 3).
	KeepAliveHours int `json:"keepalive_hours"`
	// PruneExpiredDays automatically deletes accounts that remain expired/logged-out
	// for this many days (default 5; 0 disables auto-removal).
	PruneExpiredDays int `json:"prune_expired_days"`
	// PreferredTerminal names the macOS terminal used when opening a CLI session:
	// "Terminal", "iTerm", "Ghostty", "Warp", "Kitty", "WezTerm".
	PreferredTerminal string `json:"preferred_terminal,omitempty"`
	// AutoImportExternal automatically saves newly detected external logins during follow.
	AutoImportExternal bool `json:"auto_import_external"`
}

func DefaultConfig() Config {
	return Config{
		SwitchDesktop:         true,
		RestartApps:           true,
		AutoReloadAntigravity: false,
		ClaudeClickAction:     "cli_and_focus",
		UsageTTL:              180,
		RefreshInactive:       true,
		KeepAliveHours:        3,
		PruneExpiredDays:      5,
		PreferredTerminal:     "Terminal",
		AutoImportExternal:    true,
	}
}

func configPath() string { return filepath.Join(paths.DialHome(), "config.json") }
func statePath() string  { return filepath.Join(paths.DialHome(), "state.json") }

func LoadConfig() Config {
	c := DefaultConfig()
	if err := fsutil.ReadJSON(configPath(), &c); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return DefaultConfig()
	}
	if c.UsageTTL <= 0 {
		c.UsageTTL = 180
	}
	if c.KeepAliveHours <= 0 {
		c.KeepAliveHours = 3
	}
	if c.PruneExpiredDays < 0 {
		c.PruneExpiredDays = 5
	}
	if c.ClaudeClickAction == "" {
		c.ClaudeClickAction = "cli_and_focus"
	}
	if c.PreferredTerminal == "" {
		c.PreferredTerminal = "Terminal"
	}
	return c
}

func SaveConfig(c Config) error { return fsutil.WriteJSON(configPath(), c, 0o600) }

type SyncResult struct {
	Remote    string    `json:"remote"`
	At        time.Time `json:"at"`
	OK        bool      `json:"ok"`
	ProfileID string    `json:"profile_id,omitempty"`
	Missing   bool      `json:"missing,omitempty"`
	Expired   bool      `json:"expired,omitempty"`
	Message   string    `json:"message,omitempty"`
}

// Event records a notable action (switch, refresh, prune, remote sync, import).
type Event struct {
	At       time.Time `json:"at"`
	Kind     string    `json:"kind"` // switch | refresh | prune | remote | import | login | reload | error
	Provider string    `json:"provider,omitempty"`
	Profile  string    `json:"profile,omitempty"`
	OK       bool      `json:"ok"`
	Message  string    `json:"message"`
}

const maxEvents = 100

type State struct {
	// Active maps a target ("claude", "codex", "antigravity", "claude-desktop")
	// to the profile id (or account uuid) dial last observed or applied there.
	Active   map[string]string     `json:"active"`
	Switched map[string]time.Time  `json:"switched,omitempty"`
	Sync     map[string]SyncResult `json:"sync,omitempty"`
	Events   []Event               `json:"events,omitempty"`
	// PendingReload records when a provider was switched while its desktop app
	// was running and not yet restarted (e.g. Antigravity).
	PendingReload map[string]time.Time `json:"pending_reload,omitempty"`
}

func Load() State {
	s := State{}
	_ = fsutil.ReadJSON(statePath(), &s)
	if s.Active == nil {
		s.Active = map[string]string{}
	}
	if s.Switched == nil {
		s.Switched = map[string]time.Time{}
	}
	if s.Sync == nil {
		s.Sync = map[string]SyncResult{}
	}
	if s.PendingReload == nil {
		s.PendingReload = map[string]time.Time{}
	}
	return s
}

func Save(s State) error { return fsutil.WriteJSON(statePath(), s, 0o600) }

// Update loads, mutates and saves state in one step.
func Update(fn func(*State)) error {
	s := Load()
	fn(&s)
	return Save(s)
}

// LogEvent appends an event to the front of State.Events, keeping at most maxEvents.
func LogEvent(ev Event) {
	if ev.At.IsZero() {
		ev.At = time.Now().UTC()
	}
	_ = Update(func(s *State) {
		s.Events = append([]Event{ev}, s.Events...)
		if len(s.Events) > maxEvents {
			s.Events = s.Events[:maxEvents]
		}
	})
}
