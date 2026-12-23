//! Managing stored accounts: add, renew, import, list, edit and remove.

use super::{account_arg, need, need_streamed, object, print_json, provider_arg, streamed, Opts};
use crate::core::{Core, LoginOptions, PrunedProfile};
use crate::ctx::Ctx;
use crate::gojson::raw;
use crate::time::{self, Time, HOUR};
use crate::usage::Cache;
use crate::vault::PROVIDERS;
use crate::{out, outln, ui};
use anyhow::{bail, Result};

pub fn login_options(o: &Opts) -> LoginOptions {
    LoginOptions {
        email: o.get("email").into(),
        sso: o.has("sso"),
        device: o.has_any(&["device", "device-auth", "headless"]),
        no_browser: o.has("no-browser"),
        emitter: o.emitter(),
    }
}

pub fn add(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["label", "email"]);
    let opt = login_options(&o);
    let emit = opt.emitter.clone();
    let usage = "dial add claude|codex|antigravity [--label name] [--email you@x] [--device]";
    need_streamed(&o, &emit, 1, usage)?;
    streamed(
        &emit,
        (|| {
            let prov = provider_arg(&o.pos[0])?;
            let c = Core::new();
            let mut label = o.get("label").to_string();
            if label.is_empty() {
                label = o.pos[1..].join(" ");
            }
            if !emit.is_some() && !o.json() {
                let note = "Your current login stays untouched. Pick the account you want to add in your browser.";
                outln!("{}", ui::dim(note));
            }
            let (p, created) = c.add(&Ctx::with_signals(), prov, &label, &opt)?;
            let verb = if created { "Added" } else { "Updated" };
            if emit.is_some() {
                let msg = format!("{verb} {} ({})", p.display(), p.provider.display_name());
                emit.done_ok(&msg, Some(raw(&p)));
            } else if o.json() {
                print_json(&object! { "ok": true, "created": created, "profile": p })?;
            } else {
                ui::ok(&format!(
                    "{verb} {} ({} {})",
                    p.reference(),
                    p.email,
                    p.plan
                ));
            }
            Ok(())
        })(),
    )
}

pub fn login(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["email"]);
    let mut opt = login_options(&o);
    let emit = opt.emitter.clone();
    need_streamed(&o, &emit, 1, "dial login <account>")?;
    streamed(
        &emit,
        (|| {
            let c = Core::new();
            let p = account_arg(&c, &o, 0)?;
            let was_active = c.active_id(p.provider) == p.id;
            if opt.email.is_empty() {
                opt.email = p.email.clone();
            }
            let (np, _) = c.add(&Ctx::with_signals(), p.provider, &p.label, &opt)?;
            if np.id != p.id {
                let msg = format!(
                    "signed in as {} ({}), which is a different account than {}",
                    np.email,
                    np.reference(),
                    p.display()
                );
                if emit.is_some() {
                    emit.done_ok(&msg, Some(raw(&np)));
                } else {
                    ui::warn(&msg);
                }
                return Ok(());
            }
            if was_active {
                let _ = c.use_profile(&Ctx::background(), &np);
            }
            if emit.is_some() {
                emit.done_ok(&format!("Renewed {}", p.display()), Some(raw(&np)));
            } else {
                ui::ok(&format!("Renewed login for {}", p.reference()));
            }
            Ok(())
        })(),
    )
}

pub fn import(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let src = o.pos.first().map_or("all", String::as_str);
    let c = Core::new();
    let ctx = Ctx::background();
    let mut results = Vec::new();
    if matches!(src, "all" | "codex-auth") {
        results.extend(c.import_codex_auth_tool());
    }
    if matches!(src, "cps" | "codex-profile-switcher") || (src == "all" && o.has("cps")) {
        results.extend(c.import_cps(&ctx, o.has("disable-cps")));
    }
    if matches!(src, "all" | "live" | "current") {
        results.extend(c.import_live(&ctx));
    }
    if o.json() {
        return print_json(&results.iter().map(raw).collect::<Vec<_>>());
    }
    if results.is_empty() {
        outln!("Nothing to import. Sign in with `dial add claude|codex|antigravity`.");
    }
    for r in &results {
        let p = &r.profile;
        if !r.error.is_empty() {
            outln!("{} {}: {}", ui::yellow("!"), r.source, r.error);
        } else if r.created {
            ui::ok(&format!("{} → {} ({})", r.source, p.reference(), p.email));
        } else {
            outln!(
                "{} {} → {} already saved",
                ui::dim("="),
                r.source,
                p.reference()
            );
        }
    }
    Ok(())
}

pub fn list(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let c = Core::new();
    let all = c.vault.all()?;
    if o.json() {
        // An empty vault has always printed null here.
        return if all.is_empty() {
            print_json(&())
        } else {
            print_json(&all)
        };
    }
    for prov in PROVIDERS {
        let active = c.active_id(prov);
        for p in all.iter().filter(|p| p.provider == prov) {
            let mark = if p.id == active {
                ui::green("● ")
            } else {
                "  ".into()
            };
            outln!(
                "{mark}{:<24} {:<34} {}",
                p.reference(),
                p.email,
                ui::dim(&p.plan)
            );
        }
    }
    Ok(())
}

pub fn rename(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 2, "dial rename <account> <new label> [--id]")?;
    let c = Core::new();
    let mut p = account_arg(&c, &o, 0)?;
    let label = o.pos[1..].join(" ");
    p.label = label.clone();
    c.vault.save(&p)?;
    if o.has("id") {
        c.vault.rename(p.provider, &p.id, &label)?;
        let cache = Cache::load();
        cache.delete(&p.reference());
        let _ = cache.save();
    }
    if o.json() {
        return print_json(&object! { "ok": true, "profile": p });
    }
    ui::ok(&format!("{} is now {label:?}", p.reference()));
    Ok(())
}

pub fn edit(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["label", "note", "color"]);
    need(
        &o,
        1,
        "dial edit <account> [--label x] [--note x] [--pin|--unpin] [--color c]",
    )?;
    let c = Core::new();
    let mut p = account_arg(&c, &o, 0)?;
    for (flag, field) in [
        ("label", &mut p.label),
        ("note", &mut p.note),
        ("color", &mut p.color),
    ] {
        if o.has(flag) {
            *field = o.get(flag).trim().into();
        }
    }
    p.pinned = (p.pinned || o.has("pin")) && !o.has("unpin");
    c.vault.save(&p)?;
    if o.json() {
        return print_json(&object! { "ok": true, "profile": p });
    }
    ui::ok(&format!("Updated {}", p.reference()));
    Ok(())
}

/// When a used-up account becomes usable again: once every exhausted window
/// has reset or, with none exhausted, at the soonest reset.
fn next_reset(reference: &str) -> Option<Time> {
    let report = Cache::load().get(reference)?;
    let upcoming = || {
        report
            .windows
            .iter()
            .filter_map(|w| Some((w.used_percent, w.resets_at.filter(|t| t.until() > 0.0)?)))
    };
    let latest = |a: Time, b: Time| if b.after(&a) { b } else { a };
    let soonest = |a: Time, b: Time| if b.before(&a) { b } else { a };
    let blocked = upcoming()
        .filter(|(used, _)| *used >= 100.0)
        .map(|(_, t)| t)
        .reduce(latest);
    blocked.or_else(|| upcoming().map(|(_, t)| t).reduce(soonest))
}

pub fn cooldown(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 2, "dial cooldown <account> <1h|3h|5h|reset|clear>")?;
    let c = Core::new();
    let mut p = account_arg(&c, &o, 0)?;
    let val = o.pos[1].trim().to_lowercase();
    p.cooldown_until = match val.as_str() {
        "clear" | "off" | "none" => None,
        "reset" => {
            Some(next_reset(&p.reference()).unwrap_or_else(|| Time::now().add_secs(3 * HOUR)))
        }
        _ => match time::parse_duration(&val).filter(|d| *d > 0.0) {
            Some(d) => Some(Time::now().add(time::secs(d))),
            None => bail!("invalid duration {val:?} (use e.g. 1h, 3h, 5h, reset, clear)"),
        },
    };
    c.vault.save(&p)?;
    if o.json() {
        return print_json(&object! { "ok": true, "cooldown_until": p.cooldown_until });
    }
    match &p.cooldown_until {
        None => ui::ok(&format!("Cleared pause on {}", p.display())),
        Some(t) => ui::ok(&format!("Paused {} for {}", p.display(), ui::until(t))),
    }
    Ok(())
}

pub fn reorder(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 2, "dial reorder <provider> <id1,id2,...>")?;
    let prov = provider_arg(&o.pos[0])?;
    let c = Core::new();
    for (i, id) in o.pos[1].split(',').map(str::trim).enumerate() {
        if id.is_empty() {
            continue;
        }
        if let Ok(mut p) = c.vault.get(prov, id) {
            p.order = i as i64 + 1;
            let _ = c.vault.save(&p);
        }
    }
    if o.json() {
        return print_json(&object! { "ok": true });
    }
    ui::ok(&format!(
        "Updated account order for {}",
        prov.display_name()
    ));
    Ok(())
}

pub fn remove(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 1, "dial rm <account> [-y]")?;
    let c = Core::new();
    let p = account_arg(&c, &o, 0)?;
    if !o.has_any(&["y", "yes", "json"]) {
        out!(
            "Remove {} ({}) from dial? The login itself is not revoked. [y/N] ",
            p.reference(),
            p.email
        );
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        if !line.trim().to_lowercase().starts_with('y') {
            outln!("Cancelled.");
            return Ok(());
        }
    }
    c.delete_profile(&p)?;
    if o.json() {
        return print_json(&object! { "ok": true, "removed": p.reference() });
    }
    ui::ok(&format!("Removed {}", p.reference()));
    Ok(())
}

pub fn prune(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["days"]);
    let c = Core::new();
    let (all, dry_run) = (o.has("all"), o.has("dry-run"));
    let days = match o.get("days") {
        _ if all => 0,
        "" if c.config.prune_expired_days == 0 => 5,
        "" => c.config.prune_expired_days,
        v => match v.parse::<i64>() {
            Ok(n) if n >= 0 => n,
            _ => bail!("invalid --days {v:?}"),
        },
    };
    let pruned = if all && !dry_run {
        prune_all_expired(&c)
    } else {
        c.prune_expired(days, dry_run)
    };
    if o.json() {
        return print_json(
            &object! { "ok": true, "dry_run": dry_run, "days": days, "pruned": pruned },
        );
    }
    if pruned.is_empty() {
        outln!("{}", ui::dim("No expired accounts to remove."));
    }
    let verb = if dry_run { "Would remove" } else { "Removed" };
    for p in &pruned {
        ui::ok(&format!("{verb} {}:{} ({})", p.provider, p.id, p.label));
    }
    Ok(())
}

/// Removes every expired account that is not active, however recently it
/// expired.
fn prune_all_expired(c: &Core) -> Vec<PrunedProfile> {
    let cache = Cache::load();
    let active = c.active_ids();
    let all = c.vault.all().unwrap_or_default();
    all.iter()
        .filter(|p| active.get(&p.provider) != Some(&p.id) && c.is_expired(&cache, p))
        .filter(|p| c.delete_profile(p).is_ok())
        .map(|p| PrunedProfile::new(p, p.expired_since.unwrap_or_else(Time::now)))
        .collect()
}
