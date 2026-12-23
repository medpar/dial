//! Side-by-side CLI sessions: `dial run <profile>` starts claude or codex with
//! a private config dir for that profile, so several accounts can work at once
//! without touching the global login.

use super::Core;
use crate::claude::Target;
use crate::ctx::Ctx;
use crate::exec::{self, ExecError};
use crate::gojson::{raw, RawMap};
use crate::vault::{Profile, Provider};
use crate::{fsutil, paths};
use anyhow::{bail, Result};
use std::io::Write;
use std::os::unix::fs::{symlink, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Shared from ~/.claude into every run dir. Credentials, policy caches and
/// per-process state stay private.
const CLAUDE_SHARED: [&str; 16] = [
    "settings.json",
    "CLAUDE.md",
    "AGENTS.md",
    "commands",
    "agents",
    "skills",
    "plugins",
    "output-styles",
    "hooks",
    "projects",
    "history.jsonl",
    "keybindings.json",
    "file-history",
    "todos",
    "plans",
    "statusline.sh",
];

/// Account-bound .claude.json fields a run dir must not inherit.
const CLAUDE_PRIVATE: [&str; 8] = [
    "oauthAccount",
    "userID",
    "primaryApiKey",
    "customApiKeyResponses",
    "s1mAccessCache",
    "groveConfigCache",
    "passesEligibilityCache",
    "cachedExtraUsageDisabledReason",
];

const PID_FILE: &str = ".dial.pid";

pub fn claude_run_dir(id: &str) -> PathBuf {
    paths::dial_home().join("run/claude").join(id)
}

fn read_pids(file: &Path) -> Vec<i32> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.split_whitespace()
        .filter_map(|f| f.parse().ok())
        .collect()
}

pub(super) fn pid_alive(home: &Path) -> bool {
    read_pids(&home.join(PID_FILE))
        .into_iter()
        .any(|pid| pid > 0 && exec::alive(pid))
}

fn append_pid(file: &Path, pid: i32) {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file);
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{pid}");
    }
}

fn remove_pid(file: &Path, pid: i32) {
    let keep: Vec<String> = read_pids(file)
        .into_iter()
        .filter(|&n| n != pid && exec::alive(n))
        .map(|n| n.to_string())
        .collect();
    if keep.is_empty() {
        let _ = std::fs::remove_file(file);
    } else {
        let _ = std::fs::write(file, keep.join("\n") + "\n");
    }
}

/// Ignores ctrl-c and ctrl-\ while a child owns the terminal.
struct IgnoreInterrupts;

impl IgnoreInterrupts {
    fn new() -> Self {
        Self::set(libc::SIG_IGN);
        IgnoreInterrupts
    }
    fn set(how: libc::sighandler_t) {
        // SAFETY: only standard dispositions are installed.
        unsafe {
            libc::signal(libc::SIGINT, how);
            libc::signal(libc::SIGQUIT, how);
        }
    }
}

impl Drop for IgnoreInterrupts {
    fn drop(&mut self) {
        Self::set(libc::SIG_DFL);
    }
}

impl Core {
    /// Whether `p` is in use by a `dial run` session or its own Codex window.
    pub(super) fn instance_running(&self, p: &Profile) -> bool {
        match p.provider {
            Provider::Codex => self.codex_home_busy(p),
            Provider::Claude => pid_alive(&claude_run_dir(&p.id)),
            _ => false,
        }
    }

    /// Builds `p`'s private CLAUDE_CONFIG_DIR and installs its credentials.
    fn prepare_claude_dir(&self, ctx: &Ctx, p: &Profile) -> Result<PathBuf> {
        use fsutil::PathContext;
        let dir = claude_run_dir(&p.id);
        fsutil::mkdir_all(&dir, 0o700)?;
        let src = paths::claude_config_dir();
        for name in CLAUDE_SHARED {
            let (target, link) = (src.join(name), dir.join(name));
            if fsutil::lexists(&target) && !fsutil::lexists(&link) {
                symlink(&target, &link).at("symlink", &link)?;
            }
        }
        let t = Target::dir(&dir);
        let _lock = self.lock()?;
        // Fold back anything a previous run refreshed, then install the newest.
        self.sync_back_claude(ctx, &t);
        let cr = self.load_claude(p)?;
        if !cr.oauth.has_login() {
            bail!("profile {} has no usable login", p.id);
        }
        t.write_oauth(&cr.oauth)?;
        // Seed .claude.json from the main one so onboarding is skipped and
        // per-project trust carries over, with this profile's identity.
        let config = t.global_config();
        let mut m: RawMap = fsutil::read_json_map(&config).unwrap_or_default();
        if m.is_empty() {
            m = fsutil::read_json_map(&paths::claude_global_config()).unwrap_or_default();
            for k in CLAUDE_PRIVATE {
                m.remove(k);
            }
        }
        m.insert("hasCompletedOnboarding".into(), raw(&true));
        if let Some(a) = cr.account {
            m.insert("oauthAccount".into(), a);
        }
        fsutil::write_json(&config, &m, 0o600)?;
        Ok(dir)
    }

    /// The private home of `p` and the variable that points its CLI there.
    fn private_home(&self, ctx: &Ctx, p: &Profile) -> Result<(&'static str, PathBuf)> {
        Ok(match p.provider {
            Provider::Claude => ("CLAUDE_CONFIG_DIR", self.prepare_claude_dir(ctx, p)?),
            Provider::Codex => ("CODEX_HOME", self.prepare_codex_home(p)?),
            _ => bail!("unknown provider"),
        })
    }

    /// Starts the provider CLI for `p` in its private home, waits, and returns
    /// its exit code.
    pub fn run(&self, ctx: &Ctx, p: &Profile, args: &[String]) -> Result<i32> {
        if p.provider == Provider::Antigravity {
            bail!(
                "agy uses a single unified session; run `dial use agy:{}` then `agy`",
                p.id
            );
        }
        let (var, home) = self.private_home(ctx, p)?;
        let bin = find_binary(p.provider.as_str())?;
        let pid_file = home.join(PID_FILE);
        let ignore = IgnoreInterrupts::new();
        let mut child = Command::new(&bin)
            .args(args)
            .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
            .env(var, &home)
            .spawn()
            .map_err(|e| anyhow::anyhow!(exec::start_error(&bin.to_string_lossy(), &e)))?;
        let pid = child.id() as i32;
        append_pid(&pid_file, pid);
        let result = exec::wait(&Ctx::background(), &mut child);
        remove_pid(&pid_file, pid);
        // Fold refreshed tokens back into the vault.
        self.locked(|| match p.provider {
            Provider::Claude => self.sync_back_claude(ctx, &Target::dir(&home)),
            _ => self.sync_back_codex(&home),
        });
        drop(ignore);
        match result {
            Ok(()) => Ok(0),
            Err(e @ ExecError::Exit(_)) => Ok(e.code()),
            Err(e) => Err(e.into()),
        }
    }

    /// The variable that points a shell at `p`'s private home.
    pub fn env(&self, ctx: &Ctx, p: &Profile) -> Result<(&'static str, PathBuf)> {
        self.private_home(ctx, p)
    }
}

/// Locates a CLI even when PATH is minimal (ssh, launchd).
pub fn find_binary(name: &str) -> Result<PathBuf> {
    if let Some(p) = exec::look_path(name) {
        return Ok(p);
    }
    let home = paths::home();
    let dirs = [
        home.join(".local/bin"),
        home.join(".claude/local"),
        home.join(".npm-global/bin"),
        home.join(".bun/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/snap/bin".into(),
        "/usr/bin".into(),
    ];
    match dirs
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| exec::is_executable(p))
    {
        Some(p) => Ok(p),
        None => bail!("{name} not found in PATH"),
    }
}
