//! dial's settings (config.json) and runtime state (state.json, including the
//! bounded activity log) under ~/.dial.

use crate::gojson::is_false;
use crate::{fsutil, lock::Lock, paths, time::Time};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub name: String,
    /// The ssh destination, e.g. "user@host" or a ~/.ssh/config alias.
    pub ssh: String,
    /// The dial binary path on the remote host (default ~/.local/bin/dial).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dial: String,
    /// Limits which providers follow local switches (empty = all).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    /// Makes every local switch propagate to this host.
    pub auto: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<Remote>,
    /// Makes `dial use` also switch/relaunch the desktop app (macOS).
    pub switch_desktop: bool,
    /// Relaunches a running Codex desktop app after a switch.
    pub restart_apps: bool,
    /// Restarts a running Antigravity.app / IDE after switching. Off by default
    /// so switching never kills an in-flight IDE conversation unexpectedly.
    pub auto_reload_antigravity: bool,
    /// What clicking a Claude account does in the app: "cli_and_focus"
    /// (default), "cli_only", or "cli_and_show".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub claude_click_action: String,
    /// How long fetched usage stays fresh, in seconds.
    pub usage_ttl_seconds: i64,
    /// Keeps stored logins alive by refreshing idle tokens before expiry.
    pub refresh_inactive: bool,
    pub keepalive_hours: i64,
    /// Deletes accounts that stay expired or logged out for this many days
    /// (0 disables auto-removal).
    pub prune_expired_days: i64,
    /// The macOS terminal used when opening a CLI session.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preferred_terminal: String,
    /// Saves newly detected external logins during follow.
    pub auto_import_external: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            remotes: Vec::new(),
            switch_desktop: true,
            restart_apps: true,
            auto_reload_antigravity: false,
            claude_click_action: "cli_and_focus".into(),
            usage_ttl_seconds: 180,
            refresh_inactive: true,
            keepalive_hours: 3,
            prune_expired_days: 5,
            preferred_terminal: "Terminal".into(),
            auto_import_external: true,
        }
    }
}

impl Config {
    /// Every field empty or off: what a partial document is decoded over when
    /// absent keys must not fall back to the defaults.
    pub fn zero() -> Config {
        Config {
            remotes: Vec::new(),
            switch_desktop: false,
            restart_apps: false,
            auto_reload_antigravity: false,
            claude_click_action: String::new(),
            usage_ttl_seconds: 0,
            refresh_inactive: false,
            keepalive_hours: 0,
            prune_expired_days: 0,
            preferred_terminal: String::new(),
            auto_import_external: false,
        }
    }

    pub fn load() -> Config {
        let mut c: Config = fsutil::read_json(&config_path()).unwrap_or_default();
        if c.usage_ttl_seconds <= 0 {
            c.usage_ttl_seconds = 180;
        }
        if c.keepalive_hours <= 0 {
            c.keepalive_hours = 3;
        }
        if c.prune_expired_days < 0 {
            c.prune_expired_days = 5;
        }
        if c.claude_click_action.is_empty() {
            c.claude_click_action = "cli_and_focus".into();
        }
        if c.preferred_terminal.is_empty() {
            c.preferred_terminal = "Terminal".into();
        }
        c
    }

    pub fn save(&self) -> Result<()> {
        fsutil::write_json(&config_path(), self, 0o600)
    }
}

fn config_path() -> PathBuf {
    paths::dial_home().join("config.json")
}

fn state_path() -> PathBuf {
    paths::dial_home().join("state.json")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncResult {
    pub remote: String,
    pub at: Time,
    pub ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_id: String,
    #[serde(skip_serializing_if = "is_false")]
    pub missing: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub expired: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// A notable action (switch, refresh, prune, remote sync, import).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub at: Time,
    /// switch | refresh | prune | remote | import | login | reload | error
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile: String,
    pub ok: bool,
    pub message: String,
}

const MAX_EVENTS: usize = 100;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Maps a target ("claude", "codex", "antigravity", "claude-desktop") to
    /// the profile id (or account uuid) dial last observed or applied there.
    pub active: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub switched: BTreeMap<String, Time>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sync: BTreeMap<String, SyncResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
    /// When a provider was switched while its desktop app was running and not
    /// yet restarted (e.g. Antigravity).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_reload: BTreeMap<String, Time>,
}

impl State {
    pub fn load() -> State {
        fsutil::read_json(&state_path()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        fsutil::write_json(&state_path(), self, 0o600)
    }
}

/// Loads, mutates and saves state in one step. Remotes sync in parallel and
/// several dials may run at once, so updates take turns.
pub fn update(f: impl FnOnce(&mut State)) {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock();
    let _lock = Lock::acquire(
        &paths::dial_home().join("state.lock"),
        Duration::from_secs(2),
    );
    let mut s = State::load();
    f(&mut s);
    let _ = s.save();
}

/// Adds an event to the front of the activity log.
pub fn log_event(mut ev: Event) {
    if ev.at.is_zero() {
        ev.at = Time::now();
    }
    update(|s| {
        s.events.insert(0, ev);
        s.events.truncate(MAX_EVENTS);
    });
}
