//! Counts every LLM token dial can find on this machine and on remotes.

use crate::ctx::Ctx;
use crate::time::Time;
use anyhow::Result;
use std::time::Duration;

/// Records which account became active, so usage is attributed correctly.
pub fn record_switch(_provider: &str, _key: &str, _at: Time) {}

#[derive(Default)]
pub struct Options {
    pub full: bool,
    pub lazy: bool,
    pub workers: usize,
}

pub fn refresh_local(_ctx: &Ctx, _opts: Options, _wait: Duration) -> Result<()> {
    Ok(())
}
