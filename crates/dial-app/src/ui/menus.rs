//! Every action for an account, for context menus and "more" menus in both
//! the popover and the window, so they always match.

use super::el::*;
use crate::desk;
use crate::model::{ProfileStatus, ProviderKind};
use crate::store::{account_ref, Edit, Store};
use crate::with;
use std::rc::Rc;

/// Extra entries only some places offer.
#[derive(Default)]
pub struct Extras {
    pub details: Option<Action>,
    pub edit_label: Option<Action>,
}

/// The desktop-window action for an account, when its app can show it.
fn window_action(
    store: &Rc<Store>,
    kind: ProviderKind,
    p: &ProfileStatus,
    installed: bool,
) -> Option<MenuItem> {
    let possible = match kind {
        ProviderKind::Claude => p.desktop.is_some(),
        ProviderKind::Codex => true,
        ProviderKind::Antigravity => false,
    };
    if !installed || p.is_expired() || !possible {
        return None;
    }
    let title = if p.desktop_running {
        format!("Show {} Window", kind.title())
    } else {
        format!("Open in {}", kind.title())
    };
    let id = p.id.clone();
    Some(item(
        title,
        with!(store => move || {
            let id = id.clone();
            store.go(|s| s.focus_or_open(kind, id));
        }),
    ))
}

pub fn confirm_remove(store: &Rc<Store>, kind: ProviderKind, p: &ProfileStatus) {
    if desk::confirm_remove(kind, p) {
        let (id, label) = (p.id.clone(), p.label.clone());
        store.go(|s| s.remove_account(kind, id, label));
    }
}

pub fn account_menu(
    store: &Rc<Store>,
    kind: ProviderKind,
    p: &Rc<ProfileStatus>,
    extras: Extras,
) -> Vec<MenuItem> {
    let status = store.status();
    let desk = status.as_ref().map(|s| s.desktop(kind));
    let installed = desk.is_some_and(|d| d.installed);
    let mut out = Vec::new();

    if !p.is_expired() {
        if !p.active {
            let switch = |title: &str, flags: Option<Vec<&'static str>>| {
                item(
                    title,
                    with!(store, p => move || {
                        let (id, flags) = (p.id.clone(), flags.clone());
                        store.go(|s| s.use_account(kind, id, flags));
                    }),
                )
            };
            out.push(switch("Use Account", None));
            if kind == ProviderKind::Claude {
                out.push(switch("Use for Claude Code Only", Some(vec!["--cli"])));
            }
        }
        out.extend(window_action(store, kind, p, installed));
        if kind == ProviderKind::Claude
            && installed
            && p.desktop.as_deref().is_some_and(|d| d != "main")
        {
            out.push(item(
                "Make Main Claude Window",
                with!(store, p => move || {
                    let id = p.id.clone();
                    store.go(|s| s.use_account(kind, id, Some(vec!["--desktop", "--no-remote"])));
                }),
            ));
        }
        if kind != ProviderKind::Antigravity && p.desktop_running {
            out.push(item(
                format!("Close {} Window", kind.title()),
                with!(store, p => move || {
                    let (id, label) = (p.id.clone(), p.label.clone());
                    store.go(|s| s.close_window(kind, id, label));
                }),
            ));
        }
        if kind == ProviderKind::Antigravity && p.active && desk.is_some_and(|d| d.running) {
            out.push(item(
                "Reload Antigravity",
                with!(store => move || store.go(Store::reload_antigravity)),
            ));
        }
        if kind != ProviderKind::Antigravity {
            out.push(item(
                "Open in Terminal",
                with!(store, p => move || store.open_terminal(kind, &p.id)),
            ));
        }
        out.push(MenuItem::Separator);
        out.push(pause_menu(store, kind, p));
    }
    if let Some(edit) = extras.edit_label {
        out.push(item("Edit Label…", move || edit()));
    }
    let pin = !p.pinned;
    out.push(item(
        if p.pinned { "Unpin" } else { "Pin to Top" },
        with!(store, p => move || {
            let id = p.id.clone();
            let edit = Edit { pin: Some(pin), ..Edit::default() };
            store.go(|s| s.edit_account(kind, id, edit));
        }),
    ));
    if let Some(details) = extras.details {
        out.push(item("Show Details", move || details()));
    }
    out.push(MenuItem::Separator);
    out.push(item(
        "Renew Sign-In…",
        with!(store, p => move || store.renew_account(kind, &p)),
    ));
    if kind == ProviderKind::Claude && installed {
        out.push(item(
            if p.desktop.is_none() {
                "Sign In to Claude App…"
            } else {
                "Renew Claude App Sign-In…"
            },
            with!(store, p => move || store.claude_app_sign_in(Some(&p))),
        ));
    }
    out.push(item(
        "Copy Account ID",
        with!(p => move || desk::copy(&account_ref(kind, &p.id))),
    ));
    out.push(MenuItem::Separator);
    out.push(item(
        "Remove Account…",
        with!(store, p => move || confirm_remove(&store, kind, &p)),
    ));
    out
}

fn pause_menu(store: &Rc<Store>, kind: ProviderKind, p: &Rc<ProfileStatus>) -> MenuItem {
    let pause = |title: &str, value: &'static str| {
        item(
            title,
            with!(store, p => move || {
                let id = p.id.clone();
                store.go(|s| s.set_cooldown(kind, id, value));
            }),
        )
    };
    let mut items = Vec::new();
    if p.is_paused() {
        items.extend([pause("Resume", "clear"), MenuItem::Separator]);
    }
    items.extend([
        pause("For 1 Hour", "1h"),
        pause("For 3 Hours", "3h"),
        pause("For 5 Hours", "5h"),
        pause("Until the Limit Resets", "reset"),
    ]);
    MenuItem::Sub {
        title: if p.is_paused() { "Paused" } else { "Pause" }.into(),
        items,
    }
}
