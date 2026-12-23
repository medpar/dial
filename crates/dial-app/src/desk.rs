//! What the app asks of the desktop around it: alerts, the pasteboard, files.
//! Off macOS these do nothing, so views can be tested anywhere.

use crate::fmt::plural;
use crate::model::{ProfileStatus, ProviderKind};
use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub use crate::mac::desk::*;

#[cfg(not(target_os = "macos"))]
mod stub {
    use super::PathBuf;

    pub fn ask(_title: &str, _detail: &str, _action: &str) -> bool {
        false
    }
    pub fn copy(_text: &str) {}
    pub fn open_url(_url: &str) {}
    pub fn reveal(_path: &str) {}
    pub fn pick_csv() -> Option<PathBuf> {
        None
    }
    pub fn save_csv() -> Option<PathBuf> {
        None
    }
    pub fn opens_at_login() -> bool {
        false
    }
    pub fn open_at_login(_on: bool) {}
    pub fn quit() {}
}

#[cfg(not(target_os = "macos"))]
pub use stub::*;

pub fn confirm_remove(kind: ProviderKind, p: &ProfileStatus) -> bool {
    ask(
        &format!("Remove {}?", p.label),
        &format!(
            "Dial forgets this login. It stays valid at {} until it expires.",
            kind.title()
        ),
        "Remove",
    )
}

pub fn confirm_remove_expired(n: usize) -> bool {
    ask(
        &format!("Remove {n} expired account{}?", plural(n)),
        "Dial forgets these logins. You can add them again later.",
        "Remove",
    )
}
