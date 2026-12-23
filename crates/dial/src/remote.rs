//! Runs dial on another machine over the system ssh client, discovers
//! ~/.ssh/config host aliases, and installs or updates dial remotely.

use crate::ctx::Ctx;
use crate::exec::{self, ExecError};
use crate::state::Remote;
use crate::stream::Emitter;
use crate::{fsutil, httpx, paths};
use anyhow::{anyhow, bail, Error, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn shell_quote(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:@=".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// The remote dial binary as a shell word.
fn binary(r: &Remote) -> String {
    if r.dial.is_empty() {
        r#""$HOME/.local/bin/dial""#.into()
    } else if let Some(rest) = r.dial.strip_prefix("~/") {
        format!(r#""$HOME/"{}"#, shell_quote(rest))
    } else {
        shell_quote(&r.dial)
    }
}

/// Builds the remote shell command for dial args.
pub fn command<S: AsRef<str>>(r: &Remote, args: &[S]) -> String {
    let words: Vec<String> = args.iter().map(|a| shell_quote(a.as_ref())).collect();
    format!("{} {}", binary(r), words.join(" "))
}

/// A failed remote command, with whatever it printed before failing.
pub struct RemoteError {
    pub stdout: Vec<u8>,
    pub err: Error,
}

impl From<RemoteError> for Error {
    fn from(e: RemoteError) -> Error {
        e.err
    }
}

/// Executes dial on `r` with `stdin` and returns stdout.
pub fn run<S: AsRef<str>>(
    ctx: &Ctx,
    r: &Remote,
    args: &[S],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Vec<u8>, RemoteError> {
    run_shell(ctx, &r.name, &r.ssh, &command(r, args), stdin, timeout)
}

/// Executes an arbitrary command string on `target`.
pub fn run_shell(
    ctx: &Ctx,
    label: &str,
    target: &str,
    remote_cmd: &str,
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Vec<u8>, RemoteError> {
    let mut cmd = Command::new("ssh");
    for opt in [
        "BatchMode=yes",
        "ConnectTimeout=6",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=2",
        "LogLevel=ERROR",
    ] {
        cmd.args(["-o", opt]);
    }
    cmd.args([target, remote_cmd]);
    let (out, res) = exec::run(&ctx.with_timeout(timeout), &mut cmd, stdin);
    let Err(e) = res else { return Ok(out.stdout) };
    let msg = match e {
        ExecError::TimedOut => "timed out".to_string(),
        _ => {
            let stderr = out.stderr_str();
            let msg = httpx::clip(stderr.trim(), 300)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            if msg.is_empty() {
                e.to_string()
            } else {
                msg
            }
        }
    };
    Err(RemoteError {
        stdout: out.stdout,
        err: anyhow!("{label}: {msg}"),
    })
}

const CRON: &str = r#"if command -v crontab >/dev/null 2>&1; then
  bin=$(eval echo DEST)
  cur=$(crontab -l 2>/dev/null | grep -v 'dial keepalive' || true)
  line="17 */3 * * * $bin keepalive >/dev/null 2>&1"
  if [ -n "$cur" ]; then printf '%s\n%s\n' "$cur" "$line" | crontab -; else printf '%s\n' "$line" | crontab -; fi
fi"#;

/// Installs or updates dial on `r` (Linux amd64/arm64) and sets up the
/// 3-hourly keepalive cron job. If `local_dir` contains dial-linux-<arch> it is
/// uploaded directly over SSH; otherwise the remote fetches it from GitHub.
pub fn install(ctx: &Ctx, r: &Remote, local_dir: Option<&Path>, emit: &Emitter) -> Result<String> {
    let short = Duration::from_secs(15);
    let long = Duration::from_secs(120);
    let shell = |cmd: &str, stdin: Option<&[u8]>, t| run_shell(ctx, &r.name, &r.ssh, cmd, stdin, t);

    emit.status(&format!("Connecting to {}…", r.ssh));
    let out = shell("uname -s; uname -m", None, short)?;
    let out = String::from_utf8_lossy(&out);
    let mut fields = out.split_whitespace();
    let (Some(os), Some(machine)) = (fields.next(), fields.next()) else {
        bail!("{}: unexpected uname output {:?}", r.name, out);
    };
    let arch = match machine {
        "x86_64" | "amd64" => "amd64",
        "arm64" | "aarch64" => "arm64",
        m => bail!("{}: unsupported architecture {m}", r.name),
    };
    let os = os.to_lowercase();
    if os != "linux" {
        bail!(
            "{}: automatic remote install supports Linux hosts (got {os})",
            r.name
        );
    }

    let asset = format!("dial-linux-{arch}");
    let dest = binary(r);
    let place = |fetch: &str| {
        format!(
            r#"set -e; d=$(dirname {dest}); mkdir -p "$d"; {fetch}; chmod 755 {dest}.tmp; mv -f {dest}.tmp {dest}"#
        )
    };
    let local = local_dir
        .and_then(|d| fsutil::read(&d.join(&asset)).ok())
        .filter(|d| !d.is_empty());
    if let Some(data) = local {
        let mb = data.len() as f64 / 1e6;
        emit.status(&format!("Uploading {asset} ({mb:.1} MB) to {}…", r.name));
        shell(&place(&format!("cat > {dest}.tmp")), Some(&data), long)?;
    } else {
        emit.status(&format!("Downloading {asset} on {}…", r.name));
        let url = format!("https://github.com/medpar/dial/releases/latest/download/{asset}");
        shell(
            &place(&format!("curl -fsSL {} -o {dest}.tmp", shell_quote(&url))),
            None,
            long,
        )?;
    }

    emit.status("Configuring 3-hourly keepalive cron…");
    let _ = shell(&CRON.replace("DEST", &dest), None, short);

    let version = run(ctx, r, &["version"], None, short)?;
    Ok(String::from_utf8_lossy(&version).trim().to_string())
}

/// A host alias found in ~/.ssh/config.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DiscoveredHost {
    pub alias: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hostname: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
}

/// Parses ~/.ssh/config (and Include globs) for concrete host aliases,
/// skipping wildcard patterns and duplicates.
pub fn discover_hosts() -> Vec<DiscoveredHost> {
    discover_in(&paths::home())
}

fn discover_in(home: &Path) -> Vec<DiscoveredHost> {
    let mut found = Discovery {
        home: home.to_path_buf(),
        ..Discovery::default()
    };
    found.parse(&home.join(".ssh/config"), 0);
    found.hosts.sort_by(|a, b| a.alias.cmp(&b.alias));
    found.hosts
}

#[derive(Default)]
struct Discovery {
    home: PathBuf,
    hosts: Vec<DiscoveredHost>,
    visited: HashSet<PathBuf>,
}

impl Discovery {
    fn parse(&mut self, path: &Path, depth: usize) {
        if depth > 2 || !self.visited.insert(path.to_path_buf()) {
            return;
        }
        let Ok(data) = std::fs::read(path) else {
            return;
        };
        let mut current: Vec<usize> = Vec::new();
        for line in String::from_utf8_lossy(&data).lines() {
            let mut fields = line.split_whitespace();
            let (Some(key), Some(first)) = (fields.next(), fields.next()) else {
                continue;
            };
            let values = std::iter::once(first).chain(fields);
            match key.to_lowercase().as_str() {
                "include" => {
                    for pat in values {
                        let pat = match pat.strip_prefix("~/") {
                            Some(rest) => self.home.join(rest),
                            None => path.parent().unwrap_or(Path::new("/")).join(pat),
                        };
                        for m in fsutil::glob(&pat) {
                            self.parse(&m, depth + 1);
                        }
                    }
                }
                "host" => {
                    current = values
                        .filter(|a| !a.contains(['*', '?', '!']))
                        .map(|a| {
                            self.hosts
                                .iter()
                                .position(|h| h.alias == a)
                                .unwrap_or_else(|| {
                                    self.hosts.push(DiscoveredHost {
                                        alias: a.into(),
                                        ..Default::default()
                                    });
                                    self.hosts.len() - 1
                                })
                        })
                        .collect();
                }
                k @ ("hostname" | "user") => {
                    for &i in &current {
                        let h = &mut self.hosts[i];
                        let slot = if k == "user" {
                            &mut h.user
                        } else {
                            &mut h.hostname
                        };
                        if slot.is_empty() {
                            *slot = first.into();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        let mut r = Remote {
            name: "n".into(),
            ssh: "h".into(),
            ..Remote::default()
        };
        assert_eq!(
            command(&r, &["use", "a b", "it's"]),
            r#""$HOME/.local/bin/dial" use 'a b' 'it'\''s'"#
        );
        r.dial = "~/bin/my dial".into();
        assert_eq!(
            command(&r, &["version"]),
            r#""$HOME/"'bin/my dial' version"#
        );
        r.dial = "/opt/dial".into();
        assert_eq!(command(&r, &[""]), "/opt/dial ''");
    }

    #[test]
    fn ssh_config_hosts() {
        let home = fsutil::mkdir_temp(&std::env::temp_dir(), "dial-ssh-").unwrap();
        let ssh = home.join(".ssh");
        let config = "\nInclude config.d/*.conf\nHost *\n  ServerAliveInterval 60\nHost atlantic prod-1\n  HostName 10.0.0.5\n  User caudals\nHost *.internal\n  User root\n";
        fsutil::write_atomic(&ssh.join("config"), config.as_bytes(), 0o600).unwrap();
        let extra = "Host staging\n  HostName staging.example.com\n  User deploy\n";
        fsutil::write_atomic(&ssh.join("config.d/extra.conf"), extra.as_bytes(), 0o600).unwrap();
        let host = |a: &str, h: &str, u: &str| DiscoveredHost {
            alias: a.into(),
            hostname: h.into(),
            user: u.into(),
        };
        assert_eq!(
            discover_in(&home),
            [
                host("atlantic", "10.0.0.5", "caudals"),
                host("prod-1", "10.0.0.5", "caudals"),
                host("staging", "staging.example.com", "deploy"),
            ]
        );
        fsutil::remove_all(&home).unwrap();
    }
}
