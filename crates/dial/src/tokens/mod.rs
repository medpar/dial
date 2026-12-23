//! Counts every LLM token dial can find on this machine and on remotes: from
//! the logs Claude Code, Claude Desktop, Codex, Antigravity and Gemini CLI
//! already write, plus the providers' own usage reports when connected.
//!
//! Everything lives under ~/.dial/tokens: the incremental index of the local
//! logs, one cached index per remote, the account timeline, settings, custom
//! prices and official data.

mod antigravity;
mod calendar;
mod claude;
mod codex;
mod csv;
mod dashboard;
mod fx;
mod gemini;
mod gob;
mod index;
mod json;
mod lines;
mod meta;
mod models;
mod official;
mod price_table;
mod pricing;
mod protowire;
mod record;
mod remote;
mod roots;
mod settings;
mod sqlite;
mod timeline;

pub use calendar::{day_number, day_string, Zone};
pub use csv::write_row as write_csv_row;
pub use dashboard::{build, column, Dashboard, Input, Session};
pub use index::{load as load_index, refresh, refresh_local, Options, Progress};
pub use official::{
    admin_key, import, imports, remove_admin_key, remove_import, set_admin_key,
    sync as sync_official, verify_key, Api, Official, SpendReport,
};
pub use pricing::{prices, Price};
pub use record::Index;
pub use remote::{
    pull as pull_remote, serve as serve_remote, RemoteCache, Request as RemoteRequest,
};
pub use settings::{plan_catalog, AccountSettings, Plan, Settings};
pub use timeline::{record_switch, timeline, TimelineEntry};

use crate::paths;
use std::path::PathBuf;

/// Where all of this is kept.
pub fn dir() -> PathBuf {
    paths::dial_home().join("tokens")
}
