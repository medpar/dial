//! `dial remote …`, and the agent that answers it on the other machine.

use super::accounts::login_options;
use super::{
    account_arg, need, need_streamed, object, outcome, print_json, provider_arg, streamed, tokens,
    Opts,
};
use crate::core::{remote_follows, ApplyRequest, ApplyResponse, Core, RemoteInfo, RemoteProfile};
use crate::ctx::Ctx;
use crate::gojson::raw;
use crate::state::{Config, Remote};
use crate::stream::Emitter;
use crate::usage::auth;
use crate::vault::{Profile, PROVIDERS};
use crate::{outln, remote as ssh, ui};
use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::Path;

pub fn remote(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &["providers", "dial", "local-dir"]);
    let emit = o.emitter();
    let c = Core::new();
    let ctx = Ctx::with_signals();
    match o.pos.first().map_or("ls", String::as_str) {
        "discover" => discover(&o),
        "add" => add(c, &ctx, &o),
        "rm" | "remove" => remove(&o),
        "ls" | "list" => list(&c, &o),
        "status" => status(&c, &ctx, &o),
        "install" | "update" => {
            need_streamed(
                &o,
                &emit,
                2,
                "dial remote install <name> [--local-dir dist]",
            )?;
            streamed(&emit, install(&c, &ctx, &o, &emit))
        }
        "seed" => {
            let usage = "dial remote seed <name> <account|--all> [--share] [--activate]";
            need_streamed(&o, &emit, 2, usage)?;
            streamed(&emit, seed(&c, &ctx, &o, &emit))
        }
        "use" | "switch" => {
            need(&o, 3, "dial remote use <name> <account>")?;
            let r = c.remote(&o.pos[1])?;
            let p = account_arg(&c, &o, 2)?;
            let res = c.remote_use(&ctx, &r, &p);
            if o.json() {
                return print_json(&res);
            }
            if !res.ok {
                bail!("{}: {}", r.name, res.message);
            }
            ui::ok(&format!(
                "{} {} → {}",
                r.name,
                p.provider.display_name(),
                res.message
            ));
            Ok(())
        }
        "rm-account" => {
            need(&o, 4, "dial remote rm-account <name> <provider> <key>")?;
            let r = c.remote(&o.pos[1])?;
            let res = c.remote_remove_profile(&ctx, &r, provider_arg(&o.pos[2])?, &o.pos[3]);
            if o.json() {
                return match &res {
                    Ok(resp) => print_json(resp),
                    Err(_) => print_json(&outcome(&res)),
                };
            }
            let resp = res?;
            if !resp.ok {
                bail!(resp.message);
            }
            ui::ok(&format!("Removed account from {}", r.name));
            Ok(())
        }
        "sync" => sync(c, &ctx, &o),
        sub => bail!("unknown remote command {sub:?}"),
    }
}

fn discover(o: &Opts) -> Result<()> {
    let hosts = ssh::discover_hosts();
    if o.json() {
        return print_json(&hosts);
    }
    if hosts.is_empty() {
        outln!("No hosts found in ~/.ssh/config.");
    }
    for h in &hosts {
        let detail = if !h.user.is_empty() && !h.hostname.is_empty() {
            format!("{}@{}", h.user, h.hostname)
        } else {
            h.hostname.clone()
        };
        outln!("  {:<20} {}", h.alias, ui::dim(&detail));
    }
    Ok(())
}

fn add(c: Core, ctx: &Ctx, o: &Opts) -> Result<()> {
    need(
        o,
        3,
        "dial remote add <name> <ssh-target> [--providers claude,codex,antigravity] [--manual] [--dial path]",
    )?;
    let providers = o
        .get("providers")
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let r = Remote {
        name: o.pos[1].trim().into(),
        ssh: o.pos[2].trim().into(),
        dial: o.get("dial").into(),
        providers: providers.map(String::from).collect(),
        auto: !o.has("manual"),
    };
    let mut cfg = Config::load();
    match cfg.remotes.iter_mut().find(|x| x.name == r.name) {
        Some(x) => *x = r.clone(),
        None => cfg.remotes.push(r.clone()),
    }
    cfg.save()?;
    let info = c.remote_info(ctx, &r);
    if o.json() {
        let mut m = object! { "ok": true, "remote": r, "reachable": info.is_ok() };
        m.append(&mut match &info {
            Ok(i) => object! { "info": i },
            Err(e) => object! { "error": ui::error_text(e) },
        });
        return print_json(&m);
    }
    match info {
        Ok(i) => ui::ok(&format!(
            "Added {} ({}, dial {}, {} accounts)",
            r.name,
            i.host,
            i.version,
            i.profiles.len()
        )),
        Err(e) => {
            let e = ui::error_text(&e);
            ui::warn(&format!(
                "Saved {}, but dial is not reachable yet: {e}",
                r.name
            ));
            outln!("Install dial remotely with: dial remote install {}", r.name);
        }
    }
    Ok(())
}

fn remove(o: &Opts) -> Result<()> {
    need(o, 2, "dial remote rm <name>")?;
    let mut cfg = Config::load();
    cfg.remotes.retain(|r| r.name != o.pos[1]);
    cfg.save()?;
    if o.json() {
        return print_json(&object! { "ok": true, "removed": o.pos[1] });
    }
    ui::ok(&format!("Removed remote {}", o.pos[1]));
    Ok(())
}

fn list(c: &Core, o: &Opts) -> Result<()> {
    let list = &c.config.remotes;
    if o.json() {
        return print_json(list);
    }
    if list.is_empty() {
        outln!("No remotes. Add one in Dial → Remotes or `dial remote add vps user@host`.");
    }
    for r in list {
        let mode = if r.auto { "follows switches" } else { "manual" };
        let provs = if r.providers.is_empty() {
            "all providers".into()
        } else {
            r.providers.join(",")
        };
        outln!(
            "{:<14} {:<28} {mode:<18} {}",
            r.name,
            r.ssh,
            ui::dim(&provs)
        );
    }
    Ok(())
}

#[derive(Serialize)]
struct Check<'a> {
    name: &'a str,
    ssh: &'a str,
    auto: bool,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    providers: &'a [String],
    reachable: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<RemoteInfo>,
}

fn status(c: &Core, ctx: &Ctx, o: &Opts) -> Result<()> {
    let one = o.pos.get(1);
    let targets = match one {
        Some(name) => vec![c.remote(name)?],
        None => c.config.remotes.clone(),
    };
    let checks: Vec<Check> = targets
        .iter()
        .map(|r| {
            let (info, error) = match c.remote_info(ctx, r) {
                Ok(i) => (Some(i), String::new()),
                Err(e) => (None, ui::error_text(&e)),
            };
            Check {
                name: &r.name,
                ssh: &r.ssh,
                auto: r.auto,
                providers: &r.providers,
                reachable: info.is_some(),
                error,
                info,
            }
        })
        .collect();
    if o.json() {
        return match &checks[..] {
            [check] if one.is_some() => print_json(check),
            _ => print_json(&checks),
        };
    }
    let local = c.vault.all().unwrap_or_default();
    for ch in &checks {
        match &ch.info {
            Some(info) => render_check(ch.name, info, &local),
            None => outln!(
                "{} {} ({}): {}",
                ui::red("✗"),
                ui::bold(ch.name),
                ch.ssh,
                ch.error
            ),
        }
    }
    Ok(())
}

fn render_check(name: &str, info: &RemoteInfo, local: &[Profile]) {
    outln!(
        "{} {} {}",
        ui::bold(name),
        info.host,
        ui::dim(&format!("dial {}", info.version))
    );
    let mut have: BTreeMap<&str, &RemoteProfile> =
        info.profiles.iter().map(|p| (p.key.as_str(), p)).collect();
    for p in local {
        let (mark, note) = match have.remove(p.key().as_str()) {
            None => (ui::yellow("○"), ui::dim("missing")),
            Some(rp) if rp.auth_state == auth::EXPIRED => (ui::red("✗"), ui::red("expired")),
            Some(rp) if rp.active => (ui::green("●"), ui::green("active")),
            Some(_) => (ui::dim("·"), ui::dim("ready")),
        };
        outln!("   {mark} {:<22} {note}", p.reference());
    }
    for rp in have.values() {
        let note = ui::dim(&format!("only on {name}"));
        outln!("   {} {}:{:<16} {note}", ui::dim("·"), rp.provider, rp.id);
    }
}

fn install(c: &Core, ctx: &Ctx, o: &Opts, emit: &Emitter) -> Result<()> {
    let r = c.remote(&o.pos[1])?;
    let local_dir = Some(o.get("local-dir"))
        .filter(|d| !d.is_empty())
        .map(Path::new);
    let version = ssh::install(ctx, &r, local_dir, emit)?;
    if emit.is_some() {
        let msg = format!("Installed {version} on {}", r.name);
        emit.done_ok(&msg, Some(raw(&object! { "version": version })));
    } else if o.json() {
        print_json(&object! { "ok": true, "version": version })?;
    } else {
        ui::ok(&format!(
            "Installed {version} on {} (keepalive cron configured every 3h)",
            r.name
        ));
    }
    Ok(())
}

/// The accounts `r` should have but lacks a working login for.
fn missing_accounts(c: &Core, ctx: &Ctx, r: &Remote) -> Result<Vec<Profile>> {
    let info = c.remote_info(ctx, r)?;
    let have: HashSet<&str> = info
        .profiles
        .iter()
        .filter(|p| p.logged_in && p.auth_state != auth::EXPIRED)
        .map(|p| p.key.as_str())
        .collect();
    let mut all = c.vault.all().unwrap_or_default();
    all.retain(|p| remote_follows(r, p.provider) && !have.contains(p.key().as_str()));
    Ok(all)
}

fn seed(c: &Core, ctx: &Ctx, o: &Opts, emit: &Emitter) -> Result<()> {
    let r = c.remote(&o.pos[1])?;
    let profiles = if o.has("all") {
        emit.status(&format!(
            "Checking which accounts are missing on {}…",
            r.name
        ));
        let missing = missing_accounts(c, ctx, &r)?;
        if missing.is_empty() {
            let msg = format!("{} already has fresh logins for every account", r.name);
            if emit.is_some() {
                emit.done_ok(&msg, None);
            } else {
                ui::ok(&msg);
            }
            return Ok(());
        }
        missing
    } else {
        (2..o.pos.len())
            .map(|i| account_arg(c, o, i))
            .collect::<Result<_>>()?
    };
    let quiet = emit.is_some() || o.json();
    let mut seeded = Vec::new();
    for p in &profiles {
        let resp = if o.has("share") {
            emit.status(&format!("Sharing {} login to {}…", p.display(), r.name));
            c.share(ctx, &r, p, o.has("activate"))
        } else {
            let provider = p.provider.display_name();
            emit.status(&format!(
                "Sign in as {} ({provider}) in your browser for {}…",
                p.email, r.name
            ));
            if !quiet {
                outln!(
                    "{} Minting separate {provider} login for {} — sign in as {}",
                    ui::cyan("→"),
                    r.name,
                    ui::bold(&p.email)
                );
            }
            c.seed(ctx, &r, p, login_options(o), o.has("activate"))
        };
        let (transport, resp) = match resp {
            Ok(resp) if !resp.ok => (false, Err(anyhow::anyhow!(resp.message))),
            r => (true, r),
        };
        let Err(e) = resp else {
            seeded.push(p.reference());
            if !quiet {
                ui::ok(&format!(
                    "{} now has its own login for {}",
                    r.name,
                    p.display()
                ));
            }
            continue;
        };
        if !emit.is_some() {
            outln!("{} {}: {}", ui::red("✗"), p.reference(), ui::error_text(&e));
        } else if profiles.len() == 1 {
            return Err(e);
        } else if transport {
            emit.status(&format!("Failed {}: {}", p.display(), ui::error_text(&e)));
        }
    }
    // Nothing seeded has always been null rather than an empty list.
    let list = (!seeded.is_empty()).then_some(&seeded);
    if emit.is_some() {
        let msg = format!("Seeded {} account(s) to {}", seeded.len(), r.name);
        emit.done_ok(&msg, Some(raw(&object! { "seeded": list })));
    } else if o.json() {
        print_json(&object! { "ok": !seeded.is_empty(), "seeded": list })?;
    }
    Ok(())
}

fn sync(mut c: Core, ctx: &Ctx, o: &Opts) -> Result<()> {
    if let Some(name) = o.pos.get(1) {
        c.config.remotes = vec![c.remote(name)?];
    }
    for r in &mut c.config.remotes {
        r.auto = true;
    }
    let mut results = Vec::new();
    for prov in PROVIDERS {
        let id = c.active_id(prov);
        if id.is_empty() {
            continue;
        }
        if let Ok(p) = c.vault.get(prov, &id) {
            results.extend(c.sync_remotes(ctx, &p));
        }
    }
    if o.json() {
        return print_json(&results);
    }
    if results.is_empty() {
        outln!("{}", ui::dim("Nothing to sync."));
    }
    for res in &results {
        if res.ok {
            ui::ok(&format!("{}: {}", res.remote, res.message));
        } else {
            outln!("{}{}: {}", ui::yellow("! "), res.remote, res.message);
        }
    }
    Ok(())
}

/// Runs on a remote host over SSH, reading JSON on stdin and printing JSON on
/// stdout. It never prints secrets.
pub fn agent(args: Vec<String>) -> Result<()> {
    let c = Core::new();
    match args.first().map_or("", String::as_str) {
        "info" => print_json(&c.info(crate::VERSION)),
        "tokens" => tokens::serve_remote(),
        "apply" => {
            let resp = apply(&c);
            print_json(&resp)?;
            if !resp.ok {
                std::process::exit(1);
            }
            Ok(())
        }
        _ => std::process::exit(2),
    }
}

fn apply(c: &Core) -> ApplyResponse {
    let mut data = Vec::new();
    if let Err(e) = std::io::stdin().take(2 << 20).read_to_end(&mut data) {
        return ApplyResponse::failed(e.to_string());
    }
    // Raw credentials only decode straight from the text.
    let req: ApplyRequest = match serde_json::from_slice(&data) {
        Ok(r) => r,
        Err(e) => return ApplyResponse::failed(format!("bad request: {e}")),
    };
    let mut resp = c.apply(&Ctx::background(), &req);
    let warnings = c.warnings();
    if resp.ok && !warnings.is_empty() {
        resp.message = warnings.join("; ");
    }
    resp
}
