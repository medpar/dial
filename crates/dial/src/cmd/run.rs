//! Side-by-side CLI sessions: `run` and `env`.

use super::{account_arg, need, Opts};
use crate::core::Core;
use crate::ctx::Ctx;
use crate::outln;
use anyhow::Result;

pub fn run(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 1, "dial run <account> [-- claude/codex args]")?;
    let c = Core::new();
    let p = account_arg(&c, &o, 0)?;
    let args: Vec<String> = o.pos[1..].iter().chain(&o.rest).cloned().collect();
    std::process::exit(c.run(&Ctx::background(), &p, &args)?);
}

pub fn env(args: Vec<String>) -> Result<()> {
    let o = Opts::parse(args, &[]);
    need(&o, 1, "eval \"$(dial env <account>)\"")?;
    let c = Core::new();
    let (var, home) = c.env(&Ctx::background(), &account_arg(&c, &o, 0)?)?;
    outln!("export {var}={:?}", home.to_string_lossy());
    Ok(())
}
