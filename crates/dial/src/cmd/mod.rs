//! The command line: argument parsing, dispatch and output. Every command
//! returns an error instead of exiting, so `main` is the only place that turns
//! one into `error: …` and exit status 1.

pub mod tokens;

use crate::ctx::Ctx;
use crate::stream::Emitter;
use crate::{gojson, outln, ui};
use anyhow::Result;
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
    let cmd = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    match cmd.as_str() {
        "tokens" | "tok" | "spend" => tokens::run(rest)?,
        "version" | "--version" | "-v" => outln!("dial {}", crate::VERSION),
        "help" | "--help" | "-h" => ui::write_out(USAGE),
        _ => {
            eprint!("unknown command {cmd:?}\n\n");
            ui::write_out(USAGE);
            std::process::exit(2);
        }
    }
    Ok(())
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

/// A context cancelled by ctrl-c or SIGTERM.
pub fn signal_ctx() -> Ctx {
    Ctx::with_signals()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_anywhere() {
        let args = ["work", "--label", "My Name", "-r", "--days=3", "--cli", "-", "--", "--resume", "x"];
        let o = Opts::parse(args.map(String::from).to_vec(), &["label"]);
        assert_eq!(o.pos, ["work", "-"]);
        assert_eq!(o.rest, ["--resume", "x"]);
        assert_eq!((o.get("label"), o.get("days"), o.get("cli")), ("My Name", "3", "true"));
        assert!(o.has("r") && !o.has("x") && o.has_any(&["x", "cli"]));
        let o = Opts::parse(vec!["--label".into()], &["label"]);
        assert_eq!(o.get("label"), "true");
    }
}
