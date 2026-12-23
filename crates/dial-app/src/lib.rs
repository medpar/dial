//! Dial for macOS. The window, popover and settings are described as plain
//! data (`ui`), laid out here, and turned into native controls by `mac`.

pub mod cal;
pub mod client;
pub mod defaults;
pub mod desk;
pub mod fmt;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod model;
pub mod rt;
pub mod store;
pub mod sys;
pub mod terminal;
pub mod tokens;
pub mod ui;
