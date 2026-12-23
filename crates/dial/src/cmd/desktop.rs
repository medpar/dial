//! Desktop app windows and sign-ins.

use super::status::{provider_title, DesktopInfo};
use super::{account_arg, need, object, outcome, print_json, streamed, switch, Opts};
use crate::core::{AlreadyMain, Core, SigninOptions};
use crate::ctx::Ctx;
use crate::desktop::claude_slice;
use crate::gojson::{raw, raw_plain};
use crate::stream::Emitter;
use crate::vault::Provider;
use crate::{out, outln, ui};
use anyhow::{bail, Result};
use std::time::Duration;

pub fn open(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 1, "dial open <account>")?;
    let c = Core::new();
    let p = account_arg(&c, &o, 0)?;
    let r = match p.provider {
        Provider::Claude => c.open_claude_window(&p),
        Provider::Codex => c.open_codex_window(&p),
        _ => c.show_desktop(&p).1,
    };
    if o.json() {
        return print_json(&outcome(&r));
    }
    r?;
    ui::ok(&format!(
        "Opened {} window as {}",
        p.provider.display_name(),
        ui::bold(p.display())
    ));
    Ok(())
}

pub fn desktop(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    let c = Core::new();
    match o.pos.first().map_or("", String::as_str) {
        "" | "status" => status(&c, &o),
        "add" | "login" => {
            let emit = o.emitter();
            streamed(&emit, add(&c, &o, &emit))
        }
        "use" | "switch" => {
            need(&o, 2, "dial desktop use <account>")?;
            let p = account_arg(&c, &o, 1)?;
            let flags = Opts::parse(vec!["--desktop".into(), "--no-remote".into()], &[]);
            let res = switch::switch_to(&c, &p, &flags);
            if o.json() {
                return print_json(&res);
            }
            switch::report(&res);
            Ok(())
        }
        "where" => {
            need(&o, 2, "dial desktop where <account> [--json]")?;
            let p = account_arg(&c, &o, 1)?;
            let w = c.where_desktop(&p);
            if o.json() {
                return print_json(&w);
            }
            out!("{} {}", p.reference(), w.kind);
            if w.running {
                out!(" (pid {})", w.pid);
            }
            outln!();
            Ok(())
        }
        "show" => {
            need(&o, 2, "dial desktop show <account>")?;
            let (w, r) = c.show_desktop(&account_arg(&c, &o, 1)?);
            if o.json() {
                let mut m = outcome(&r);
                m.insert("where".into(), raw_plain(&w));
                return print_json(&m);
            }
            r
        }
        "close" => {
            need(&o, 2, "dial desktop close <account>")?;
            let p = account_arg(&c, &o, 1)?;
            let r = c.close_desktop(&p);
            if o.json() {
                return print_json(&outcome(&r));
            }
            r?;
            ui::ok(&format!("Closed {} window", p.display()));
            Ok(())
        }
        "accounts" => match claude_slice::parked() {
            // No saved login has always printed null here.
            list if list.is_empty() => print_json(&()),
            list => print_json(&list),
        },
        sub => bail!("unknown desktop command {sub:?}"),
    }
}

fn status(c: &Core, o: &Opts) -> Result<()> {
    let d = DesktopInfo::load(c);
    if o.json() {
        return print_json(&d);
    }
    let state = |installed: bool, running: bool| match (installed, running) {
        (false, _) => ui::dim("not installed"),
        (_, true) => ui::green("running"),
        _ => ui::dim("closed"),
    };
    let title = |p, suffix: &str| ui::bold(&(provider_title(p) + suffix));
    outln!(
        "{} {}",
        title(Provider::Claude, " Desktop"),
        state(d.claude.installed, d.claude.running)
    );
    for a in &d.claude.accounts {
        let tag = if a.live {
            ui::green("main window")
        } else if a.window {
            ui::cyan("own window")
        } else {
            ui::dim("saved")
        };
        outln!("   {:<36} {tag}", a.label);
    }
    outln!(
        "{} {} {}",
        title(Provider::Codex, " Desktop"),
        state(d.codex.installed, d.codex.running),
        ui::dim("(shares CLI login)")
    );
    for w in &d.codex.windows {
        outln!("   {w:<36} {}", ui::cyan("own window"));
    }
    outln!(
        "{} {} {}",
        title(Provider::Antigravity, ""),
        state(d.antigravity.installed, d.antigravity.running),
        ui::dim("(shares unified session)")
    );
    Ok(())
}

/// Signs another account into Claude Desktop, or renews one's sign-in.
fn add(c: &Core, o: &Opts, emit: &Emitter) -> Result<()> {
    let mut expect = String::new();
    if let Some(arg) = o.pos.get(1) {
        match Provider::parse(arg) {
            Some(Provider::Claude) => {}
            Some(p) => {
                bail!(
                    "{} Desktop shares the CLI login; use `dial add {p}`",
                    p.display_name()
                )
            }
            None if o.pos[0] == "login" => {
                expect = c.vault.resolve(arg, Some(Provider::Claude))?.account_id;
            }
            None => {}
        }
    }
    let progress = |s: &str| {
        if emit.is_some() {
            emit.status(s);
        } else if !o.json() {
            outln!("{}{s}", ui::cyan("→ "));
        }
    };
    let opt = SigninOptions {
        expect,
        no_window: o.has("no-window"),
        timeout: Duration::from_secs(15 * 60),
        progress: &progress,
    };
    let r = c.add_claude_desktop(&Ctx::with_signals(), &opt);
    if o.json() && !emit.is_some() {
        let mut m = outcome(&r);
        let account = r.or_else(|e| e.downcast::<AlreadyMain>().map(|e| e.0));
        m.append(&mut object! { "account": account.unwrap_or_default() });
        return print_json(&m);
    }
    let acct = r?;
    if emit.is_some() {
        emit.done_ok(
            &format!("Saved Claude Desktop sign-in for {}", acct.label),
            Some(raw(&acct)),
        );
    } else {
        ui::ok(&format!(
            "Saved Claude Desktop login for {}",
            ui::bold(&acct.label)
        ));
    }
    Ok(())
}
