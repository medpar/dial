//! dial's engine: the vault, live CLI stores, desktop apps, remotes, usage and
//! token accounting. The `dial` binary is a thin command layer over it, and the
//! macOS app drives that binary through its `--json` output.

pub mod antigravity;
pub mod claude;
// TODO pub mod cmd;
pub mod codex;
// TODO pub mod core;
pub mod ctx;
pub mod desktop;
pub mod exec;
pub mod fsutil;
pub mod gojson;
pub mod httpx;
pub mod jwt;
pub mod keychain;
pub mod lock;
pub mod paths;
pub mod procs;
pub mod remote;
pub mod state;
pub mod stream;
pub mod time;
// TODO pub mod tokens;
pub mod ui;
pub mod usage;
pub mod vault;

/// Version reported by `dial version`: the release tag when the build script
/// sets `DIAL_VERSION`, otherwise the crate version.
pub const VERSION: &str = match option_env!("DIAL_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
