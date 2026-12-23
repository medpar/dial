//! Upkeep and setup: keepalive, follow, doctor, config and completion.

use super::{object, print_json, Opts};
use crate::antigravity::{self, AgyError};
use crate::core::{find_binary, outdated_claude_cli, Core, MIN_LIVE_SWAP_VERSION};
use crate::ctx::Ctx;
use crate::state::Config;
use crate::{claude, desktop, exec, gojson, keychain, outln, paths, tokens, ui};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{Map, Value};
use std::process::Command;
use std::time::Duration;

pub fn keep_alive(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let c = Core::new();
    let ctx = Ctx::background();
    c.sync_codex_windows();
    c.follow_external_changes(&ctx);
    let res = c.keep_alive(&ctx);
    // Index new token usage while the apps' own transcripts still exist (Claude
    // Code, for one, deletes old ones); a busy index is left alone.
    let index = tokens::Options {
        workers: 2,
        ..tokens::Options::default()
    };
    let _ = tokens::refresh_local(&ctx, index, Duration::ZERO);
    if o.json() {
        return print_json(&res);
    }
    if !res.refreshed.is_empty() {
        ui::ok(&format!("Refreshed {}", res.refreshed.join(", ")));
    }
    if !res.expired.is_empty() {
        ui::warn(&format!(
            "Expired (sign in again): {}",
            res.expired.join(", ")
        ));
    }
    if !res.pruned.is_empty() {
        let names: Vec<String> = res
            .pruned
            .iter()
            .map(|p| format!("{}:{}", p.provider, p.id))
            .collect();
        ui::ok(&format!("Pruned expired accounts: {}", names.join(", ")));
    }
    if res.refreshed.is_empty() && res.expired.is_empty() && res.pruned.is_empty() {
        outln!("{}", ui::dim("All stored logins are fresh."));
    }
    Ok(())
}

pub fn follow(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let res = Core::new().follow_external_changes(&Ctx::background());
    if o.json() {
        return print_json(&object! { "synced": res });
    }
    if res.is_empty() {
        outln!("{}", ui::dim("No account changes to follow."));
    }
    for r in &res {
        if r.ok {
            ui::ok(&format!("{}: {}", r.remote, r.message));
        } else {
            outln!("{}{}: {}", ui::yellow("! "), r.remote, r.message);
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Check {
    ok: bool,
    label: String,
    detail: String,
    group: &'static str,
}

fn run_checks(c: &Core, remotes: bool) -> Vec<Check> {
    let mut checks = Vec::new();
    let mut add = |group, ok, label: &str, detail: String| {
        checks.push(Check {
            group,
            ok,
            label: label.into(),
            detail,
        });
    };
    for (bin, label) in [
        ("claude", "Claude CLI"),
        ("codex", "Codex CLI"),
        ("agy", "Antigravity CLI (agy)"),
    ] {
        match find_binary(bin) {
            Err(_) => add("cli", false, label, "not found".into()),
            Ok(p) => {
                let out = exec::output(Command::new(&p).arg("--version")).unwrap_or_default();
                let version = String::from_utf8_lossy(&out);
                add(
                    "cli",
                    true,
                    label,
                    format!("{} · {}", version.trim(), p.display()),
                );
            }
        }
    }
    let agy = antigravity::Target::default();
    let mut agy_ok = true;
    if keychain::available() {
        let r = keychain::get(&claude::Target::default().keychain_service(), "");
        let ok = r.as_ref().map_or_else(keychain::is_not_found, |_| true);
        add("auth", ok, "macOS Keychain (Claude)", "readable".into());
        agy_ok = agy
            .read()
            .map_or_else(|e| antigravity::is(&e, AgyError::NoLogin), |_| true);
    }
    add("auth", agy_ok, "Antigravity Store", agy.describe());
    if let Some(cli) = outdated_claude_cli() {
        let detail = format!(
            "pid {} is {}; update to ≥ {MIN_LIVE_SWAP_VERSION} for live session switching",
            cli.pid, cli.version
        );
        add("cli", false, "Running Claude Code", detail);
    }
    if paths::is_mac() {
        for app in [&desktop::CLAUDE, &desktop::CODEX, &desktop::ANTIGRAVITY] {
            let label = format!("{} App", app.name);
            match app.path() {
                Ok(p) => add("desktop", true, &label, p.display().to_string()),
                Err(_) => add("desktop", false, &label, "not installed".into()),
            }
        }
    }
    let stored = c.vault.all().unwrap_or_default().len();
    add(
        "vault",
        stored > 0,
        "Stored accounts",
        format!("{stored} in {}", paths::dial_home().display()),
    );
    for r in c.config.remotes.iter().filter(|_| remotes) {
        let label = format!("Remote {}", r.name);
        match c.remote_info(&Ctx::background(), r) {
            Err(e) => add("remote", false, &label, ui::error_text(&e)),
            Ok(i) => {
                let detail = format!(
                    "{} · dial {} · {} accounts",
                    i.host,
                    i.version,
                    i.profiles.len()
                );
                add("remote", true, &label, detail);
            }
        }
    }
    checks
}

pub fn doctor(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let checks = run_checks(&Core::new(), !o.has("local"));
    let home = paths::dial_home();
    if o.json() {
        return print_json(&object! { "version": crate::VERSION, "home": home, "checks": checks });
    }
    outln!(
        "{}",
        ui::bold(&format!("dial {}  ·  {}", crate::VERSION, home.display()))
    );
    for ch in &checks {
        let mark = if ch.ok {
            ui::green("✓")
        } else {
            ui::yellow("!")
        };
        outln!("{mark} {:<24} {}", ch.label, ui::dim(&ch.detail));
    }
    Ok(())
}

fn fields(c: &Config) -> Result<Map<String, Value>> {
    Ok(serde_json::from_value(serde_json::to_value(c)?)?)
}

pub fn config(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let cfg = Config::load();
    let Some(key) = o.pos.first() else {
        return print_json(&cfg);
    };
    let current = fields(&cfg)?;
    let Some(text) = o.pos.get(1) else {
        return match current.get(key) {
            Some(v) => print_json(v),
            None => bail!("unknown key {key:?}"),
        };
    };
    if !fields(&Config::default())?.contains_key(key) {
        bail!("unknown key {key:?}");
    }
    let value = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.clone()));
    let mut next = fields(&Config::zero())?;
    next.extend(current);
    next.insert(key.clone(), value);
    if next[key].is_null() {
        next[key] = fields(&Config::zero())?
            .remove(key)
            .unwrap_or_else(|| "".into());
    }
    let next: Config = gojson::from_slice(gojson::to_compact(&next)?.as_bytes())
        .with_context(|| format!("invalid value for {key}"))?;
    next.save()?;
    if o.json() {
        return print_json(&next);
    }
    ui::ok(&format!("{key} = {text}"));
    Ok(())
}

pub fn completion(shell: &str) {
    ui::write_out(match shell {
        "bash" => include_str!("completion/bash"),
        "fish" => include_str!("completion/fish"),
        _ => include_str!("completion/zsh"),
    });
}
