//! Side-by-side Codex instances get their own CODEX_HOME (own auth.json,
//! SQLite state, daemon sockets and thread history) that symlinks the user's
//! shared setup from ~/.codex, so config, skills, rules, memories and plugins
//! are the same in every window.
//!
//! Not shared, on purpose:
//! - SQLite files: concurrent app-servers on one WAL database stall.
//! - sessions/: each instance keeps its own thread database, so shared rollout
//!   files would show threads the instance knows nothing about.

use crate::fsutil::{self, PathContext};
use crate::gojson;
use crate::paths;
use anyhow::Result;
use std::path::{Path, PathBuf};

const SHARED: [&str; 21] = [
    "config.toml",
    "AGENTS.md",
    "instructions.md",
    "prompts",
    "rules",
    "skills",
    "memories",
    "memories_v2",
    "history.jsonl",
    "plugins",
    "hooks.json",
    "keybindings.json",
    "vendor_imports",
    "packages",
    "generated_images",
    "artifacts",
    "attachments",
    "automations",
    "pets",
    "visualizations",
    "computer-use",
];

/// Links that earlier versions created and that must go.
const NO_LONGER_SHARED: [&str; 4] = [
    "sessions",
    "archived_sessions",
    "session_index.jsonl",
    "worktrees",
];

/// Global-state keys a new window may inherit: plain preferences and remote
/// host definitions. Everything else in .codex-global-state.json is tied to an
/// account (remote-control enrollments and environment ids, push tokens, cached
/// account ids) or to the main window's projects and threads.
const STATE_KEEP: [&str; 14] = [
    "electron-saved-workspace-roots",
    "electron-workspace-root-labels",
    "codex-managed-remote-connections",
    "remote-connection-auto-connect-by-host-id",
    "remote-projects",
    "selected-remote-host-id",
    "use-copilot-auth-if-available",
    "electron-prefer-mxc-enabled",
    "computer-use-bundled-plugin-auto-install-disabled",
    "global-dictation-keep-visible",
    "electron-initial-follow-up-queue-mode",
    "electron-openai-mcp-form-elicitations-enabled",
    "electron-remote-hosted-pip-content-max-display-size",
    "electron-internal-update-cdn-enabled",
];

const STATE_FILE: &str = ".codex-global-state.json";

/// Marks homes laid out by this version of dial.
const HOME_VERSION: &str = ".dial-home-v2";

/// Holds the instance for one dial profile.
pub fn root(profile_id: &str) -> PathBuf {
    paths::dial_home().join("desktop/codex").join(profile_id)
}

pub fn home(profile_id: &str) -> PathBuf {
    root(profile_id).join("home")
}

pub fn data(profile_id: &str) -> PathBuf {
    root(profile_id).join("data")
}

/// Writes the global state at `src` to `dst`, reduced to keys a window for
/// another account may safely inherit.
fn copy_sanitized_state(src: &Path, dst: &Path) -> Result<()> {
    let mut m = gojson::raw_map(&fsutil::read(src)?)?;
    m.retain(|k, _| STATE_KEEP.contains(&k.as_str()));
    fsutil::write_json(dst, &m, 0o644)
}

/// Creates or repairs the instance CODEX_HOME. It never touches auth.json; the
/// caller places credentials. `busy` means an app or CLI is using the home
/// right now, so its state files are left alone.
pub fn prepare(home: &Path, busy: bool) -> Result<()> {
    fsutil::mkdir_all(home, 0o700)?;
    let src = paths::codex_home();
    let state = home.join(STATE_FILE);
    let fresh = !state.exists();
    if !busy && !home.join(HOME_VERSION).exists() {
        // Homes from dial ≤ 0.1.5 linked thread history and copied the main
        // window's whole global state; undo both once.
        for name in NO_LONGER_SHARED {
            let link = home.join(name);
            if link.is_symlink() {
                let _ = std::fs::remove_file(link);
            }
        }
        if !fresh && copy_sanitized_state(&state, &state).is_ok() {
            let _ = std::fs::remove_file(home.join(format!("{STATE_FILE}.bak")));
        }
    }
    for name in SHARED {
        let (target, link) = (src.join(name), home.join(name));
        // A real file there is one the instance created; keep it.
        if fsutil::lexists(&target) && !fsutil::lexists(&link) {
            std::os::unix::fs::symlink(&target, &link).at("symlink", &link)?;
        }
    }
    if fresh {
        let _ = copy_sanitized_state(&src.join(STATE_FILE), &state);
    }
    if !busy {
        let _ = fsutil::write_private(&home.join(HOME_VERSION), b"2\n");
    }
    Ok(())
}
