//! Finds running Claude, Codex and Antigravity processes with a single `ps`
//! call, so dial never races a running session on a rotating token.

use crate::{exec, paths};
use regex_lite::Regex;
use std::process::Command;
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub args: String,
}

pub fn list() -> Vec<Proc> {
    let Ok(out) = exec::output(Command::new("ps").args(["-axww", "-o", "pid=,args="])) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|line| {
            let (pid, args) = line.trim().split_once(' ')?;
            let pid = pid.parse().ok().filter(|p| *p > 0)?;
            Some(Proc {
                pid,
                args: args.trim().to_string(),
            })
        })
        .collect()
}

fn first_token(args: &str) -> &str {
    match args.find(' ') {
        Some(i) if i > 0 => &args[..i],
        _ => args,
    }
}

/// A running Claude Code CLI that reads a credential store (desktop-embedded
/// copies receive a token via environment).
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeCli {
    pub pid: i32,
    pub version: String,
}

pub fn claude_clis(ps: &[Proc]) -> Vec<ClaudeCli> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r"claude/versions/(\d+\.\d+\.\d+)").expect("valid pattern"));
    const SKIP: [&str; 4] = [
        "Claude.app/",
        "Application Support/Claude/",
        "--chrome-native-host",
        "auth login",
    ];
    ps.iter()
        .filter(|p| !SKIP.iter().any(|s| p.args.contains(s)))
        .filter_map(|p| {
            let first = first_token(&p.args);
            if let Some(m) = re.captures(first) {
                return Some(ClaudeCli {
                    pid: p.pid,
                    version: m[1].to_string(),
                });
            }
            (paths::base(first) == "claude").then(|| ClaudeCli {
                pid: p.pid,
                version: String::new(),
            })
        })
        .collect()
}

/// Running codex CLI / app-server processes (excluding `codex login`).
pub fn codex_clis(ps: &[Proc]) -> Vec<Proc> {
    ps.iter()
        .filter(|p| !p.args.contains(" login") && paths::base(first_token(&p.args)) == "codex")
        .cloned()
        .collect()
}

/// A running agy CLI or ACP server process.
#[derive(Clone, Debug, PartialEq)]
pub struct AgyProc {
    pub pid: i32,
    pub acp: bool,
}

pub fn agy_procs(ps: &[Proc]) -> Vec<AgyProc> {
    ps.iter()
        .filter(|p| {
            ![" login", " usage", "Antigravity.app/"]
                .iter()
                .any(|s| p.args.contains(s))
        })
        .filter(|p| paths::base(first_token(&p.args)) == "agy")
        .map(|p| {
            let sub = p
                .args
                .split_whitespace()
                .skip(1)
                .find(|f| *f == "acp" || !f.starts_with('-'));
            AgyProc {
                pid: p.pid,
                acp: sub == Some("acp"),
            }
        })
        .collect()
}

/// Compares dotted numeric versions.
pub fn version_less(a: &str, b: &str) -> bool {
    let part = |s: &str, i: usize| {
        s.split('.')
            .nth(i)
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(0)
    };
    let n = a.split('.').count().max(b.split('.').count());
    for i in 0..n {
        let (x, y) = (part(a, i), part(b, i));
        if x != y {
            return x < y;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, args: &str) -> Proc {
        Proc {
            pid,
            args: args.into(),
        }
    }

    #[test]
    fn classification() {
        let ps = [
            p(1, "/Users/a/.local/share/claude/versions/2.1.300 --resume"),
            p(2, "claude"),
            p(3, "/Applications/Claude.app/Contents/MacOS/Claude"),
            p(4, "claude auth login --claudeai"),
            p(5, "codex app-server"),
            p(6, "codex login"),
            p(7, "/usr/local/bin/agy --verbose acp"),
            p(8, "agy chat acp"),
            p(9, "agy usage --json"),
        ];
        let c = claude_clis(&ps);
        assert_eq!(c.iter().map(|x| x.pid).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(c[0].version, "2.1.300");
        assert_eq!(codex_clis(&ps).len(), 1);
        assert_eq!(
            agy_procs(&ps),
            [
                AgyProc { pid: 7, acp: true },
                AgyProc { pid: 8, acp: false }
            ]
        );
        assert!(version_less("2.1.9", "2.1.296"));
        assert!(!version_less("2.1.296", "2.1.296"));
        assert!(version_less("2.1", "2.1.1"));
    }
}
