//! Controls the Claude, Codex and Antigravity desktop apps on macOS: finding,
//! quitting and relaunching them, and running extra instances with their own
//! user-data directory (and, for Codex, CODEX_HOME).

pub mod claude_slice;
pub mod codex_home;

use crate::procs::{self, Proc};
use crate::{exec, paths};
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// An Electron desktop app.
pub struct App {
    pub name: &'static str,
    pub bundle_id: &'static str,
    /// Candidate bundle names in /Applications.
    bundles: &'static [&'static str],
    /// Main executable inside Contents/MacOS; the bundle's name when empty.
    exec: &'static str,
    data_dir: fn() -> PathBuf,
    /// Env var that relocates the data dir (tests, demos). When set, the
    /// "default" instance is the one launched with --user-data-dir, never the
    /// real app launched without it.
    override_var: &'static str,
}

pub static CLAUDE: App = App {
    name: "Claude",
    bundle_id: "com.anthropic.claudefordesktop",
    bundles: &["Claude.app"],
    exec: "Claude",
    data_dir: paths::claude_desktop_data,
    override_var: "DIAL_CLAUDE_DESKTOP_DATA",
};

pub static CODEX: App = App {
    name: "Codex",
    bundle_id: "com.openai.codex",
    bundles: &["ChatGPT.app", "Codex.app"],
    exec: "",
    data_dir: paths::codex_desktop_data,
    override_var: "DIAL_CODEX_DESKTOP_DATA",
};

pub static ANTIGRAVITY: App = App {
    name: "Antigravity",
    bundle_id: "com.google.antigravity",
    bundles: &["Antigravity.app"],
    exec: "Antigravity",
    data_dir: paths::antigravity_desktop_data,
    override_var: "DIAL_ANTIGRAVITY_DESKTOP_DATA",
};

/// One running copy of the app and the user-data dir it uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub pid: i32,
    pub dir: PathBuf,
    /// The app's normal window (no --user-data-dir).
    pub default: bool,
}

fn user_data_arg(args: &str) -> &str {
    let Some((_, rest)) = args.split_once("--user-data-dir=") else {
        return "";
    };
    // Paths may contain spaces; the flag is the last argument dial passes, and
    // Chromium switches that follow always start with " --".
    rest.split(" --").next().unwrap_or(rest).trim()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => paths::clean(a) == paths::clean(b),
    }
}

impl App {
    /// The default user-data directory.
    pub fn data_dir(&self) -> PathBuf {
        (self.data_dir)()
    }

    /// Whether the data dir was relocated (tests, demos).
    pub fn overridden(&self) -> bool {
        paths::env(self.override_var).is_some()
    }

    /// The installed bundle.
    pub fn path(&self) -> Result<PathBuf> {
        for root in [
            PathBuf::from("/Applications"),
            paths::home().join("Applications"),
        ] {
            if let Some(p) = self
                .bundles
                .iter()
                .map(|b| root.join(b))
                .find(|p| p.is_dir())
            {
                return Ok(p);
            }
        }
        let query = format!("kMDItemCFBundleIdentifier == '{}'", self.bundle_id);
        if let Ok(out) = exec::output(Command::new("mdfind").arg(query)) {
            if let Some(l) = String::from_utf8_lossy(&out)
                .lines()
                .find(|l| l.ends_with(".app"))
            {
                return Ok(l.into());
            }
        }
        bail!("{} desktop app not found", self.name)
    }

    /// Whether the app exists on this machine.
    pub fn installed(&self) -> bool {
        paths::is_mac() && self.path().is_ok()
    }

    fn exec_path(&self) -> Option<String> {
        let p = self.path().ok()?;
        let name = if self.exec.is_empty() {
            p.file_stem()?.to_string_lossy().into_owned()
        } else {
            self.exec.to_string()
        };
        Some(
            p.join("Contents/MacOS")
                .join(name)
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn is_default(&self, dir: &Path) -> bool {
        !self.overridden() && same_path(dir, &self.data_dir())
    }

    /// Every running main process of the app.
    pub fn running_instances(&self, ps: &[Proc]) -> Vec<Instance> {
        let Some(exe) = self.exec_path() else {
            return Vec::new();
        };
        self.instances_of(&exe, ps)
    }

    fn instances_of(&self, exe: &str, ps: &[Proc]) -> Vec<Instance> {
        ps.iter()
            .filter_map(|p| {
                // Helpers live under Frameworks/, so the main executable
                // followed by end-of-string or a space is the app itself.
                let rest = p
                    .args
                    .strip_prefix(exe)
                    .filter(|r| r.is_empty() || r.starts_with(' '))?;
                match user_data_arg(rest) {
                    // The real app is never part of an overridden (test) world.
                    "" if self.overridden() => None,
                    "" => Some(Instance {
                        pid: p.pid,
                        dir: self.data_dir(),
                        default: true,
                    }),
                    ud => {
                        let dir = PathBuf::from(ud);
                        let default = same_path(&dir, &self.data_dir());
                        Some(Instance {
                            pid: p.pid,
                            dir,
                            default,
                        })
                    }
                }
            })
            .collect()
    }

    /// Main-process pids of the instance using `dir`.
    pub fn pids(&self, ps: &[Proc], dir: &Path) -> Vec<i32> {
        self.running_instances(ps)
            .iter()
            .filter(|i| same_path(&i.dir, dir))
            .map(|i| i.pid)
            .collect()
    }

    /// The main process of the instance using `dir`.
    pub fn pid(&self, dir: &Path) -> Option<i32> {
        self.pids(&procs::list(), dir).first().copied()
    }

    pub fn running(&self, dir: &Path) -> bool {
        self.pid(dir).is_some()
    }

    /// User-data dirs of every running non-default instance.
    pub fn instances(&self, ps: &[Proc]) -> Vec<PathBuf> {
        let overridden = self.overridden();
        self.running_instances(ps)
            .into_iter()
            .filter(|i| overridden || !i.default)
            .map(|i| i.dir)
            .collect()
    }

    /// Closes the instance using `dir` and waits for it to exit.
    pub fn quit(&self, dir: &Path, timeout: Duration) -> Result<()> {
        let ps = procs::list();
        let pids = self.pids(&ps, dir);
        if pids.is_empty() {
            return Ok(());
        }
        // Codex keeps an app-server child.
        let kids: Vec<i32> = pids.iter().flat_map(|p| child_pids(*p)).collect();
        if self.is_default(dir) && self.instances(&ps).is_empty() {
            // AppleScript quit runs the app's own quit path (flushes cookies,
            // LevelDB). It is ambiguous once extra instances run, so then we
            // fall back to SIGTERM, which Chromium also handles gracefully.
            let script = format!(r#"tell application id "{}" to quit"#, self.bundle_id);
            let _ = exec::quiet(Command::new("osascript").args(["-e", &script]));
        } else {
            for pid in &pids {
                exec::kill(*pid, libc::SIGTERM);
            }
        }
        if !exec::wait_until(timeout, Duration::from_millis(200), || !self.running(dir)) {
            bail!(
                "{} did not quit within {}s; close it and retry",
                self.name,
                timeout.as_secs()
            );
        }
        for k in kids {
            exec::kill(k, libc::SIGTERM);
        }
        std::thread::sleep(Duration::from_millis(300));
        Ok(())
    }

    /// Starts the instance using `dir`, or brings it to the front when it
    /// already runs. Claude Desktop takes no single-instance lock, so a second
    /// process on the same data dir would fight over its cookie and LevelDB
    /// stores; that never happens. `open -n` is always used because a plain
    /// `open -a` just focuses whichever instance is already running.
    pub fn launch(&self, dir: &Path, env: &[(&str, String)]) -> Result<()> {
        if let Some(pid) = self.pid(dir) {
            return activate(pid);
        }
        let mut cmd = Command::new("/usr/bin/open");
        cmd.arg("-n");
        for (k, v) in env {
            cmd.arg("--env").arg(format!("{k}={v}"));
        }
        cmd.arg("-a").arg(self.path()?);
        if !self.is_default(dir) {
            cmd.arg("--args")
                .arg(format!("--user-data-dir={}", dir.display()));
        }
        cmd.env_remove("ELECTRON_RUN_AS_NODE");
        let (out, res) = exec::run(&crate::ctx::Ctx::background(), &mut cmd, None);
        res.map_err(|e| {
            let text = out.stdout_str() + &out.stderr_str();
            anyhow!("open {}: {e} {}", self.name, text.trim())
        })
    }

    /// Polls until the instance using `dir` is up.
    pub fn wait_running(&self, dir: &Path, timeout: Duration) -> bool {
        exec::wait_until(timeout, Duration::from_millis(250), || self.running(dir))
    }

    /// Brings the instance using `dir` to the front.
    pub fn focus(&self, dir: &Path) -> Result<()> {
        activate(self.pid(dir).ok_or_else(|| anyhow!("not running"))?)
    }
}

fn child_pids(pid: i32) -> Vec<i32> {
    let out =
        exec::output(Command::new("pgrep").args(["-P", &pid.to_string()])).unwrap_or_default();
    String::from_utf8_lossy(&out)
        .split_whitespace()
        .filter_map(|f| f.parse().ok())
        .collect()
}

/// Dial.app's executable, which can activate a specific process natively (no
/// Automation permission needed).
fn dial_app() -> Option<PathBuf> {
    // …/Dial.app/Contents/Helpers/dial → …/Dial.app/Contents/MacOS/Dial
    let bundled = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .and_then(|p| Some(p.parent()?.parent()?.join("MacOS/Dial")));
    let installed = "Applications/Dial.app/Contents/MacOS/Dial";
    bundled
        .into_iter()
        .chain([
            Path::new("/").join(installed),
            paths::home().join(installed),
        ])
        .find(|p| p.is_file())
}

/// Brings process `pid` to the front: one specific instance, even when several
/// of the same app run.
pub fn activate(pid: i32) -> Result<()> {
    if let Some(helper) = dial_app() {
        if exec::quiet(Command::new(helper).args(["--activate-pid", &pid.to_string()])).is_ok() {
            return Ok(());
        }
    }
    let script = format!(
        r#"tell application "System Events" to set frontmost of (first process whose unix id is {pid}) to true"#
    );
    Ok(exec::quiet(
        Command::new("osascript").args(["-e", &script]),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instances_from_ps() {
        let exe = "/Applications/Claude.app/Contents/MacOS/Claude";
        let p = |pid, args: String| Proc { pid, args };
        let ps = [
            p(1, exe.into()),
            p(2, format!("{exe} --user-data-dir=/tmp/My Dir/x --lang=en")),
            p(3, format!("{exe}Helper --type=gpu")),
        ];
        let got = CLAUDE.instances_of(exe, &ps);
        assert_eq!(
            got.iter().map(|i| (i.pid, i.default)).collect::<Vec<_>>(),
            [(1, true), (2, false)]
        );
        assert_eq!(got[1].dir, Path::new("/tmp/My Dir/x"));
    }
}
