//! Switching accounts: `use`, `next`, `best` and `reload`.

use super::status::usage_options;
use super::{account_arg, need, outcome, print_json, provider_arg, Opts};
use crate::core::Core;
use crate::ctx::Ctx;
use crate::gojson::is_false;
use crate::state::{self, SyncResult};
use crate::time::Time;
use crate::usage::{auth, Cache, Report};
use crate::vault::{Profile, Provider};
use crate::{desktop, outln, ui};
use anyhow::{bail, Result};
use serde::Serialize;

#[derive(Default, Serialize)]
pub struct UseResult {
    pub ok: bool,
    provider: Provider,
    profile: String,
    label: String,
    /// ok | skipped | error text
    cli: String,
    /// ok | skipped: … | needs_reload | error text
    desktop: String,
    #[serde(skip_serializing_if = "is_false")]
    pending_reload: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remotes: Vec<SyncResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
}

fn text(r: Result<()>) -> String {
    r.map_or_else(|e| ui::error_text(&e), |()| "ok".into())
}

pub fn use_account(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(
        &o,
        1,
        "dial use <account> [--cli|--desktop] [--focus|--show] [--no-remote] [--no-restart] [--reload] [--force]",
    )?;
    let c = Core::new();
    let p = account_arg(&c, &o, 0)?;
    let res = switch_to(&c, &p, &o);
    if o.json() {
        return print_json(&res);
    }
    report(&res);
    if !res.ok {
        bail!("switch incomplete");
    }
    Ok(())
}

pub fn switch_to(c: &Core, p: &Profile, o: &Opts) -> UseResult {
    let ctx = Ctx::background();
    let mut res = UseResult {
        ok: true,
        provider: p.provider,
        profile: p.id.clone(),
        label: p.display().into(),
        ..UseResult::default()
    };
    // An authoritatively expired login is only used with --force.
    if !o.has("force") {
        let fp = c.profile_token_fp(p);
        if Cache::load()
            .get(&p.reference())
            .is_some_and(|r| r.is_expired_for(&fp))
        {
            res.ok = false;
            res.cli = format!(
                "{}'s session expired; sign in again (or pass --force)",
                p.display()
            );
            return res;
        }
    }
    let only_desktop = o.has_any(&["desktop", "app"]);
    let do_desktop = only_desktop || (!o.has("cli") && c.config.switch_desktop);
    if p.provider == Provider::Codex && c.codex_desktop_status().windows.contains(&p.id) {
        res.ok = false;
        res.cli = format!(
            "{} is open in its own Codex window; close that window first",
            p.display()
        );
        return res;
    }

    // Codex and Antigravity apps share the CLI login; Claude's has its own.
    let shared_login = matches!(p.provider, Provider::Codex | Provider::Antigravity);
    res.cli = if !only_desktop || (shared_login && do_desktop) {
        let used = c.use_profile(&ctx, p);
        res.ok = used.is_ok();
        text(used)
    } else {
        "skipped".into()
    };
    let cli_ok = res.cli == "ok";
    res.desktop = match p.provider {
        _ if !do_desktop => "skipped".into(),
        Provider::Claude => {
            let (ok, text) = apply_claude_desktop(c, p, o, only_desktop);
            res.ok &= ok;
            text
        }
        _ if !cli_ok => "skipped".into(),
        Provider::Codex if o.has("no-restart") || !c.config.restart_apps => {
            "ok (restart Codex app to apply)".into()
        }
        Provider::Codex => text(c.restart_codex_app()),
        _ => apply_antigravity_desktop(c, o, &mut res.pending_reload),
    };
    if cli_ok && !o.has_any(&["no-remote", "local"]) {
        res.remotes = c.sync_remotes(&ctx, p);
    }
    c.follow_external_changes(&ctx);
    res.warnings = c.warnings();
    res
}

fn apply_antigravity_desktop(c: &Core, o: &Opts, pending_reload: &mut bool) -> String {
    if !c.antigravity_desktop_status().running {
        return "skipped: Antigravity not running".into();
    }
    if (o.has("reload") || c.config.auto_reload_antigravity) && !o.has("no-restart") {
        let r = c.reload_antigravity(false);
        return if r.ok { "ok".into() } else { r.message };
    }
    *pending_reload = true;
    state::update(|s| {
        s.pending_reload.insert("antigravity".into(), Time::now());
    });
    "needs_reload".into()
}

/// Applies a switch to Claude Desktop, whose windows keep their own logins:
/// `swap` changes the main window's account, --show and --focus only bring the
/// account's window forward. Returns whether the switch still counts as done.
fn apply_claude_desktop(c: &Core, p: &Profile, o: &Opts, swap: bool) -> (bool, String) {
    if !desktop::CLAUDE.installed() {
        return (true, "skipped: Claude Desktop not installed".into());
    }
    let w = c.where_desktop(p);
    if swap {
        return match w.kind {
            "none" => (
                false,
                "no Claude Desktop sign-in for this account yet".into(),
            ),
            "window" => {
                let name = p.display();
                (false, format!("{name} is open in its own window; close it before making it the main window"))
            }
            _ => {
                let r = c.switch_claude_desktop(p);
                (r.is_ok(), text(r))
            }
        };
    }
    let result = if o.has("show") {
        match c.show_desktop(p).1 {
            Err(_) if w.kind == "none" => "skipped: no Desktop sign-in yet".into(),
            r => text(r),
        }
    } else if o.has("focus") {
        match c.focus_desktop(p) {
            Ok(false) => "skipped: window not open".into(),
            r => text(r.map(|_| ())),
        }
    } else {
        "skipped".into()
    };
    (true, result)
}

pub fn report(res: &UseResult) {
    let name = ui::bold(&res.label);
    match res.cli.as_str() {
        "ok" => ui::ok(&format!("{} → {name}", res.provider)),
        "skipped" => {}
        e => outln!("{}CLI: {e}", ui::red("✗ ")),
    }
    match res.desktop.as_str() {
        "ok" => ui::ok(&format!("{} desktop app → {name}", res.provider)),
        "needs_reload" => outln!(
            "{}Antigravity.app is open — run `dial reload antigravity` (or click Reload) to apply there",
            ui::yellow("↻ ")
        ),
        "skipped" | "" => {}
        d if d.starts_with("skipped:") => outln!("{}", ui::dim(&format!("· desktop {d}"))),
        d if d.starts_with("ok") => ui::ok(&format!("desktop {d}")),
        d => outln!("{}desktop: {d}", ui::red("✗ ")),
    }
    for r in &res.remotes {
        if r.ok {
            ui::ok(&format!("{} → {}", r.remote, r.message));
        } else {
            outln!("{}{}: {}", ui::yellow("! "), r.remote, r.message);
        }
    }
    for w in &res.warnings {
        ui::warn(w);
    }
}

pub fn reload(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let target = o.pos.first().map_or("antigravity", String::as_str);
    let c = Core::new();
    match Provider::parse(target) {
        None => bail!("usage: dial reload antigravity|codex [--cli]"),
        Some(Provider::Antigravity) => {
            let res = c.reload_antigravity(o.has("cli"));
            if o.json() {
                return print_json(&res);
            }
            if !res.ok {
                bail!(res.message);
            }
            ui::ok("Reloaded Antigravity clients");
        }
        Some(Provider::Codex) => {
            let r = c.restart_codex_app();
            if o.json() {
                return print_json(&outcome(&r));
            }
            r?;
            ui::ok("Restarted Codex app");
        }
        Some(_) => bail!("reload is supported for antigravity and codex"),
    }
    Ok(())
}

/// How used an account is: overall peak, then its 5-hour and weekly windows.
fn load_of(r: &Report) -> [f64; 3] {
    let peak_of = |f: &dyn Fn(i64) -> bool| {
        r.windows
            .iter()
            .filter(|w| f(w.window_seconds))
            .map(|w| w.used_percent)
            .fold(0.0, f64::max)
    };
    let unusable = r.auth_state == auth::EXPIRED || (!r.error.is_empty() && r.windows.is_empty());
    let peak = if unusable { 1000.0 } else { r.max() };
    [
        peak,
        peak_of(&|s| s > 0 && s <= 6 * 3600),
        peak_of(&|s| s >= 6 * 86400),
    ]
}

/// Switches to the next healthy account, or with `best` to the one with the
/// most headroom, skipping expired and paused profiles.
pub fn cycle(args: Vec<String>, best: bool) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let name = if best { "best" } else { "next" };
    need(&o, 1, &format!("dial {name} claude|codex|antigravity"))?;
    let prov = provider_arg(&o.pos[0])?;
    let c = Core::new();
    let cache = Cache::load();
    let now = Time::now();
    let mut usable: Vec<Profile> = c
        .vault
        .list_or_empty(prov)
        .into_iter()
        .filter(|p| !p.in_cooldown(&now) && !c.is_expired(&cache, p))
        .collect();
    if usable.is_empty() {
        bail!(
            "no available {} accounts (all expired or paused)",
            prov.display_name()
        );
    }
    let active = c.active_id(prov);
    let target = if best {
        let reports = c.usage(&Ctx::background(), &usable, usage_options(&c, false));
        let mut ranked: Vec<([f64; 3], Profile)> =
            reports.iter().map(load_of).zip(usable).collect();
        ranked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let (load, target) = ranked.swap_remove(0);
        if target.id == active && !o.json() {
            ui::ok(&format!(
                "{} already has the most headroom ({:.0}% used)",
                target.display(),
                load[0]
            ));
            return Ok(());
        }
        target
    } else {
        let next = usable
            .iter()
            .position(|p| p.id == active)
            .map_or(0, |i| (i + 1) % usable.len());
        usable.swap_remove(next)
    };
    let res = switch_to(&c, &target, &o);
    if o.json() {
        return print_json(&res);
    }
    report(&res);
    Ok(())
}
