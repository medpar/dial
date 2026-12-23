//! The command line: argument parsing, dispatch and output. Every command
//! returns an error instead of exiting, so `main` is the only place that turns
//! one into `error: …` and exit status 1.

mod accounts;
mod desktop;
mod remote;
mod run;
mod status;
mod switch;
mod system;
pub mod tokens;

use crate::core::Core;
use crate::gojson::RawMap;
use crate::stream::Emitter;
use crate::vault::{Profile, Provider};
use crate::{gojson, outln, ui};
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::collections::BTreeMap;

const USAGE: &str = include_str!("usage.txt");

pub fn main(args: Vec<String>) {
    if let Err(e) = dispatch(args) {
        ui::fatal(&ui::error_text(&e));
    }
}

fn dispatch(args: Vec<String>) -> Result<()> {
    let mut args = args.into_iter();
    let Some(cmd) = args.next() else {
        return status::status(Vec::new());
    };
    let rest: Vec<String> = args.collect();
    match cmd.as_str() {
        "status" | "st" | "s" => status::status(rest),
        "use" | "switch" | "u" => switch::use_account(rest),
        "claude" | "codex" | "antigravity" | "agy" | "cc" | "cx" | "ag" => {
            let p = Provider::parse(&cmd).unwrap_or_default();
            let Some((account, flags)) = rest.split_first() else {
                return status::status(vec!["--provider".into(), p.to_string()]);
            };
            let mut args = vec![format!("{p}:{account}")];
            args.extend_from_slice(flags);
            switch::use_account(args)
        }
        "next" => switch::cycle(rest, false),
        "best" => switch::cycle(rest, true),
        "reload" => switch::reload(rest),
        "add" | "new" => accounts::add(rest),
        "login" | "relogin" => accounts::login(rest),
        "import" => accounts::import(rest),
        "ls" | "list" => accounts::list(rest),
        "rename" | "mv" | "label" => accounts::rename(rest),
        "edit" => accounts::edit(rest),
        "cooldown" | "pause" => accounts::cooldown(rest),
        "reorder" => accounts::reorder(rest),
        "rm" | "remove" | "delete" => accounts::remove(rest),
        "prune" => accounts::prune(rest),
        "run" | "exec" => run::run(rest),
        "env" => run::env(rest),
        "open" | "window" => desktop::open(rest),
        "show" | "focus" => {
            let mut args = vec!["show".to_string()];
            args.extend(rest);
            desktop::desktop(args)
        }
        "desktop" | "app" => desktop::desktop(rest),
        "remote" | "remotes" => remote::remote(rest),
        "remote-agent" => remote::agent(rest),
        "usage" => status::usage(rest),
        "tokens" | "tok" | "spend" => tokens::run(rest),
        "watch" | "top" => status::watch(rest),
        "waybar" | "bar" => status::waybar(),
        "keepalive" | "refresh" => system::keep_alive(rest),
        "follow" => system::follow(rest),
        "doctor" => system::doctor(rest),
        "config" => system::config(rest),
        "completion" => {
            system::completion(rest.first().map_or("", String::as_str));
            Ok(())
        }
        "version" | "--version" | "-v" => {
            outln!("dial {}", crate::VERSION);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            ui::write_out(USAGE);
            Ok(())
        }
        _ => {
            eprint!("unknown command {cmd:?}\n\n");
            ui::write_out(USAGE);
            std::process::exit(2);
        }
    }
}

/// A lightweight flag parser that accepts flags anywhere.
#[derive(Debug, Default)]
pub struct Opts {
    pub pos: Vec<String>,
    flags: BTreeMap<String, String>,
    /// Everything after `--`.
    pub rest: Vec<String>,
}

impl Opts {
    /// `valued` names the flags that take the next argument as their value;
    /// `--flag=value` always works.
    pub fn parse(args: Vec<String>, valued: &[&str]) -> Opts {
        let mut o = Opts::default();
        let mut args = args.into_iter().peekable();
        while let Some(a) = args.next() {
            if a == "--" {
                o.rest = args.collect();
                break;
            }
            if !a.starts_with('-') || a.len() == 1 {
                o.pos.push(a);
                continue;
            }
            let name = a.trim_start_matches('-');
            let (name, value) = match name.split_once('=') {
                Some((k, v)) => (k, v.to_string()),
                None if valued.contains(&name) && args.peek().is_some() => {
                    (name, args.next().unwrap_or_default())
                }
                None => (name, "true".to_string()),
            };
            o.flags.insert(name.to_string(), value);
        }
        o
    }

    pub fn has(&self, name: &str) -> bool {
        self.flags.contains_key(name)
    }

    pub fn has_any(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.has(n))
    }

    /// The flag's value, or "" when absent.
    pub fn get(&self, name: &str) -> &str {
        self.flags.get(name).map_or("", String::as_str)
    }

    pub fn json(&self) -> bool {
        self.has("json")
    }

    /// NDJSON progress on stdout with --stream-json, otherwise silent.
    pub fn emitter(&self) -> Emitter {
        if self.has("stream-json") {
            Emitter::stdout()
        } else {
            Emitter::none()
        }
    }
}

/// Indented JSON on stdout.
pub fn print_json<T: Serialize + ?Sized>(v: &T) -> Result<()> {
    ui::write_out(&gojson::to_pretty(v)?);
    Ok(())
}

/// Builds a JSON object whose members keep their own field order.
macro_rules! object {
    ($($k:literal: $v:expr),* $(,)?) => {
        $crate::gojson::RawMap::from([$(($k.to_string(), $crate::gojson::raw_plain(&$v))),*])
    };
}
use object;

/// `{"ok": …, "message": …}` describing the outcome of an action.
fn outcome<T>(r: &Result<T>) -> RawMap {
    let message = r.as_ref().map_or_else(ui::error_text, |_| "ok".into());
    object! { "ok": r.is_ok(), "message": message }
}

/// Requires at least `n` positional arguments.
fn need(o: &Opts, n: usize, usage: &str) -> Result<()> {
    if o.pos.len() < n {
        bail!("usage: {usage}");
    }
    Ok(())
}

/// Reports a missing argument; with --stream-json as the final event, with
/// exit status 2.
fn need_streamed(o: &Opts, emit: &Emitter, n: usize, usage: &str) -> Result<()> {
    let r = need(o, n, usage);
    if let (Err(e), true) = (&r, emit.is_some()) {
        emit.done_err(&ui::error_text(e));
        std::process::exit(2);
    }
    r
}

/// With --stream-json an error becomes the final event instead of a message.
fn streamed(emit: &Emitter, r: Result<()>) -> Result<()> {
    if let (Err(e), true) = (&r, emit.is_some()) {
        emit.done_err(&ui::error_text(e));
        std::process::exit(1);
    }
    r
}

fn provider_arg(s: &str) -> Result<Provider> {
    Provider::parse(s).ok_or_else(|| anyhow!("unknown provider {s:?}"))
}

/// The account named by positional argument `i`.
fn account_arg(c: &Core, o: &Opts, i: usize) -> Result<Profile> {
    c.vault.resolve(&o.pos[i], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_anywhere() {
        let args = [
            "work", "--label", "My Name", "-r", "--days=3", "--cli", "-", "--", "--resume", "x",
        ];
        let o = Opts::parse(args.map(String::from).to_vec(), &["label"]);
        assert_eq!(o.pos, ["work", "-"]);
        assert_eq!(o.rest, ["--resume", "x"]);
        assert_eq!(
            (o.get("label"), o.get("days"), o.get("cli")),
            ("My Name", "3", "true")
        );
        assert!(o.has("r") && !o.has("x") && o.has_any(&["x", "cli"]));
        let o = Opts::parse(vec!["--label".into()], &["label"]);
        assert_eq!(o.get("label"), "true");
    }
}
