//! Small pieces shared by the screens.

use super::el::*;
use super::screen::Ui;
use super::style::*;
use crate::model::{ProfileStatus, ProviderKind, ProviderStatus};
use crate::store::Store;
use crate::with;
use std::rc::Rc;

/// Primary ink at `a`, as SwiftUI's `Color.primary.opacity(a)`.
pub fn ink(a: f64) -> Color {
    PRIMARY.opacity(a)
}

impl ProviderKind {
    pub fn accent(self) -> Color {
        let hex = match self {
            ProviderKind::Claude => 0xd67554,
            ProviderKind::Codex => 0x1a9e8a,
            ProviderKind::Antigravity => 0x4280f2,
        };
        rgb(hex, hex)
    }

    pub fn symbol(self) -> &'static str {
        match self {
            ProviderKind::Claude => "sparkle",
            ProviderKind::Codex => "chevron.left.forwardslash.chevron.right",
            ProviderKind::Antigravity => "atom",
        }
    }
}

/// Borderless icon button that darkens under the pointer.
pub fn icon_button(
    ui: &Rc<Ui>,
    name: &str,
    help: &str,
    spin: bool,
    action: impl Fn() + 'static,
) -> El {
    let key = format!("icon:{help}");
    let hot = ui.hot(&key);
    let icon = symbol(name, 12.0)
        .weight(Weight::Medium)
        .color(if hot { PRIMARY } else { SECONDARY })
        .spin(spin)
        .frame(22.0, 22.0)
        .background(ink(if hot { 0.08 } else { 0.0 }), 5.0)
        .on_click(action)
        .help(help)
        .label(help);
    ui.track(&key, icon).keyed(key)
}

/// A "more" menu behind a quiet icon, matching `icon_button`.
pub fn more_menu(help: impl Into<String>, menu: impl Fn() -> Vec<MenuItem> + 'static) -> El {
    let help = help.into();
    symbol("ellipsis.circle", 13.0)
        .frame(21.0, 22.0)
        .drop_menu(menu)
        .help(help.clone())
        .label(help)
}

/// A small quiet x.
pub fn dismiss_button(color: Color, action: impl Fn() + 'static) -> El {
    symbol("xmark", 9.0)
        .weight(Weight::Bold)
        .color(color)
        .frame(16.0, 16.0)
        .on_click(action)
        .help("Dismiss")
        .label("Dismiss")
}

/// One inline notice: what happened, plus at most one way to fix it.
pub fn notice(symbol_name: &str, tint: Color, words: &str, action: Option<El>) -> El {
    row(
        8.0,
        Align::Center,
        vec![
            symbol(symbol_name, 12.0)
                .weight(Weight::Semibold)
                .color(tint),
            // Text that can be selected doesn't blend with the popover, which
            // a color with any opacity doesn't either.
            text(words)
                .font(SMALL)
                .color(PRIMARY.opacity(0.999))
                .lines(3)
                .selectable(),
            spacer(4.0),
            action.map_or(empty(), |a| a.small().priority(1)),
        ],
    )
    .wide(Align::Start)
    .notice_surface()
}

impl El {
    /// Tinted surface used for inline notices.
    pub fn notice_surface(self) -> El {
        self.pad_xy(10.0, 8.0).background(ink(0.05), 8.0)
    }
}

/// Notices about a provider's live login.
pub fn provider_notices(store: &Rc<Store>, ps: &ProviderStatus) -> Vec<El> {
    let mut out = Vec::new();
    if ps.pending_reload {
        out.push(notice(
            "arrow.triangle.2.circlepath",
            ACCENT,
            "Antigravity is still using the previous account.",
            Some(button(
                "Reload",
                with!(store => move || store.go(Store::reload_antigravity)),
            )),
        ));
    }
    let or = |s: &Option<String>, default: &str| s.clone().unwrap_or_else(|| default.into());
    match ps.live_state.as_str() {
        "unsaved" => out.push(notice(
            "person.crop.circle.badge.plus",
            ACCENT,
            &format!(
                "{} is signed in but not saved.",
                or(&ps.live_email, "A new login")
            ),
            Some(button(
                "Save",
                with!(store => move || store.go(Store::import_logins)),
            )),
        )),
        "signed_out" if !ps.profiles.is_empty() => out.push(notice(
            "person.crop.circle.badge.questionmark",
            SECONDARY,
            &format!(
                "{} is signed out. Choose an account to use.",
                ps.display_name
            ),
            None,
        )),
        "env" => out.push(notice(
            "exclamationmark.triangle.fill",
            CAUTION,
            &format!(
                "{} overrides your saved accounts.",
                or(&ps.live_env_var, "An API key variable")
            ),
            None,
        )),
        "unidentified" => out.push(notice(
            "questionmark.circle",
            CAUTION,
            "Can't tell which account is signed in yet. Refresh when online.",
            None,
        )),
        "error" => out.push(notice(
            "lock.fill",
            LIMIT,
            &or(&ps.live_error, "Can't read the current login."),
            None,
        )),
        _ => {}
    }
    out
}

/// Small Finder-style color tag after an account name.
pub fn tag_dot(p: &ProfileStatus) -> El {
    tag_color(p.color.as_deref()).map_or(empty(), |c| dot(c, 7.0))
}

/// Small state label.
pub fn status_pill(words: &str, tint: Color) -> El {
    text(words)
        .font(font(10.0, Weight::Semibold))
        .color(tint)
        .lines(1)
        .pad_xy(6.0, 2.0)
        .background(tint.opacity(0.14), 7.5)
}

/// Nothing to show here, why, and what to do about it.
pub fn unavailable(symbol_name: &str, title: &str, detail: &str, action: El) -> El {
    column(
        0.0,
        Align::Center,
        vec![
            symbol(symbol_name, 40.0).color(SECONDARY),
            text(title)
                .font(font(17.0, Weight::Bold))
                .text_align(Align::Center)
                .pad(12.0, 0.0, 4.0, 0.0),
            text(detail)
                .font(font(11.0, Weight::Regular))
                .color(SECONDARY)
                .text_align(Align::Center)
                .max_width(320.0, Align::Center),
            action.pad(16.0, 0.0, 0.0, 0.0),
        ],
    )
    .pad_all(20.0)
    .centered()
}

/// The page title with what can be done on this page beside it.
pub fn page_header(title: Vec<El>, detail: El, actions: Vec<El>) -> El {
    row(
        12.0,
        Align::Center,
        vec![
            column(
                3.0,
                Align::Start,
                vec![row(8.0, Align::Center, title), detail],
            ),
            spacer(12.0),
            row(8.0, Align::Center, actions).priority(1),
        ],
    )
    .pad(4.0, 0.0, 0.0, 0.0)
}

pub fn page_title(s: impl Into<String>) -> El {
    text(s).font(DISPLAY).tracking(-0.3).middle()
}
