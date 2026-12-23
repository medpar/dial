//! Which account each target (claude, claude-desktop, codex, antigravity) used
//! from when on. dial appends an entry on every switch, so usage whose log
//! doesn't name an account can still be attributed.

use super::dir;
use super::gob::gob_struct;
use super::meta::looks_uuid;
use crate::state::State;
use crate::time::Time;
use crate::vault::{Provider, Vault};
use crate::{fsutil, gojson};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineEntry {
    pub at: Time,
    pub target: String,
    pub key: String,
}

gob_struct!(TimelineEntry { "At" => at, "Target" => target, "Key" => key });

fn path() -> PathBuf {
    dir().join("timeline.jsonl")
}

fn lock() -> MutexGuard<'static, ()> {
    static WRITING: Mutex<()> = Mutex::new(());
    WRITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Records which account became active, so usage is attributed correctly.
/// Errors are ignored: the timeline only improves attribution.
pub fn record_switch(provider: &str, key: &str, at: Time) {
    if provider.is_empty() || key.is_empty() {
        return;
    }
    let _writing = lock();
    seed();
    if read()
        .iter()
        .rfind(|e| e.target == provider)
        .is_some_and(|last| last.key == key)
    {
        return;
    }
    let entry = TimelineEntry {
        at: at.utc(),
        target: provider.into(),
        key: key.into(),
    };
    let _ = append(&[entry], OpenOptions::new().create(true).append(true));
}

/// Every known switch, oldest first.
pub fn timeline() -> Vec<TimelineEntry> {
    let writing = lock();
    seed();
    drop(writing);
    read()
}

fn append(entries: &[TimelineEntry], how: &mut OpenOptions) -> io::Result<()> {
    let text: String = entries
        .iter()
        .filter_map(|e| gojson::to_compact(e).ok())
        .map(|line| line + "\n")
        .collect();
    fsutil::mkdir_all(&dir(), 0o700).map_err(io::Error::other)?;
    how.mode(0o600).open(path())?.write_all(text.as_bytes())
}

fn read() -> Vec<TimelineEntry> {
    let data = fsutil::read(&path()).unwrap_or_default();
    let mut out: Vec<TimelineEntry> = data
        .split(|&b| b == b'\n')
        .filter_map(|line| gojson::from_slice(line).ok())
        .filter(|e: &TimelineEntry| !e.key.is_empty())
        .collect();
    out.sort_by_key(|e| e.at);
    out
}

/// Starts the timeline from dial's state the first time: the recent switch
/// events and the accounts active now.
fn seed() {
    if fsutil::lexists(&path()) {
        return;
    }
    let state = State::load();
    let vault = Vault::open();
    let switches = state
        .events
        .iter()
        .rev()
        .filter(|e| e.kind == "switch" && e.ok && !e.profile.is_empty())
        .map(|e| (e.at, &e.provider, &e.profile));
    let active = state.active.iter().map(|(target, id)| {
        let at = state.switched.get(target).filter(|at| !at.is_zero());
        (at.copied().unwrap_or_else(Time::now), target, id)
    });
    let mut entries: Vec<TimelineEntry> = switches
        .chain(active)
        .filter_map(|(at, target, id)| {
            Some(TimelineEntry {
                at,
                target: target.clone(),
                key: account_key(&vault, target, id)?,
            })
        })
        .collect();
    entries.sort_by_key(|e| e.at);
    let _ = append(&entries, OpenOptions::new().write(true).create_new(true));
}

/// The account behind a profile id. Claude Desktop targets may name the account
/// uuid instead.
fn account_key(vault: &Vault, target: &str, id: &str) -> Option<String> {
    let provider = match target {
        "claude-desktop" if looks_uuid(id) => {
            let stored = vault
                .list_or_empty(Provider::Claude)
                .into_iter()
                .find(|p| p.account_id == id);
            return Some(stored.map_or_else(|| format!("claude:{id}/"), |p| p.key()));
        }
        "claude-desktop" => Provider::Claude,
        t => Provider::parse(t)?,
    };
    vault.get(provider, id).ok().map(|p| p.key())
}
