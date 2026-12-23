//! One account: what it has used, the action that matters now, and its app
//! window. Labels and the rest live in the More menu.

use super::el::*;
use super::form::*;
use super::menus::{account_menu, Extras};
use super::parts::*;
use super::style::*;
use crate::fmt;
use crate::model::{DialStatus, ProfileStatus, ProviderKind, UsageWindow};
use crate::store::Store;
use crate::with;
use std::rc::Rc;

pub fn page(
    store: &Rc<Store>,
    st: &DialStatus,
    kind: ProviderKind,
    p: &Rc<ProfileStatus>,
    edit_label: Action,
) -> El {
    let mut head = vec![header(store, kind, p, edit_label)];
    head.extend(state_notice(store, kind, p));
    let mut sections = Vec::new();
    if p.is_expired() {
        sections.push(section(vec![]).header(column(20.0, Align::Start, head)));
    } else {
        head.push(heading("Usage"));
        let mut s = section(usage_rows(p)).header(column(20.0, Align::Start, head));
        // Only speaks up when the numbers above may be out of date.
        if let Some(u) = p.usage.as_ref().filter(|u| u.stale) {
            if let Some(err) = u.error.as_deref().filter(|e| !e.is_empty()) {
                s = s.footer(text(err).font(SMALL).color(CAUTION).lines(1));
            }
        }
        sections.push(s);
    }
    if let Some(row) = app_row(store, st, kind, p) {
        sections.push(section(vec![row]).titled("App"));
    }
    form(sections)
}

fn header(store: &Rc<Store>, kind: ProviderKind, p: &Rc<ProfileStatus>, edit_label: Action) -> El {
    let identity: Vec<String> = [
        p.secondary_email().map(String::from),
        fmt::plan(p.plan.as_deref()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let identity = if identity.is_empty() {
        empty()
    } else {
        text(identity.join(", ")).color(SECONDARY).middle()
    };
    let action = if store.is_busy(kind, &p.id) {
        spinner()
    } else if p.is_expired() {
        button(
            "Sign In Again",
            with!(store, p => move || store.renew_account(kind, &p)),
        )
        .prominent()
    } else if !p.active {
        button(
            "Use Account",
            with!(store, p => move || {
                let id = p.id.clone();
                store.go(|s| s.use_account(kind, id, None));
            }),
        )
        .prominent()
    } else {
        empty()
    };
    let more = more_menu(
        format!("More for {}", p.label),
        with!(store, p => move || {
            let extras = Extras { details: None, edit_label: Some(edit_label.clone()) };
            account_menu(&store, kind, &p, extras)
        }),
    );
    page_header(
        vec![page_title(&p.label).selectable(), tag_dot(p)],
        identity,
        vec![action, more],
    )
}

fn state_notice(store: &Rc<Store>, kind: ProviderKind, p: &Rc<ProfileStatus>) -> Option<El> {
    if p.is_expired() {
        let at = p.prune_at.filter(|at| at.is_future())?;
        return Some(notice(
            "exclamationmark.triangle.fill",
            CAUTION,
            &format!("Expired. Dial removes it in {}.", fmt::countdown(at)),
            None,
        ));
    }
    let until = p.cooldown_until.filter(|at| at.is_future())?;
    let resume = button(
        "Resume",
        with!(store, p => move || {
            let id = p.id.clone();
            store.go(|s| s.set_cooldown(kind, id, "clear"));
        }),
    );
    Some(notice(
        "pause.circle.fill",
        SECONDARY,
        &format!("Paused until {}.", fmt::clock(until)),
        Some(resume),
    ))
}

fn usage_rows(p: &ProfileStatus) -> Vec<El> {
    let Some(u) = p.usage.as_ref().filter(|u| !u.windows.is_empty()) else {
        let why = p
            .auth_error
            .as_deref()
            .or(p.usage.as_ref().and_then(|u| u.error.as_deref()));
        return vec![text(why.unwrap_or("No usage yet. Refresh to check.")).color(SECONDARY)];
    };
    let mut out: Vec<El> = u.windows.iter().map(usage_row).collect();
    out.extend(u.extra.iter().map(|e| {
        labeled(
            text(&e.label),
            text(&e.value).font(BODY.digits()).color(SECONDARY),
        )
    }));
    out
}

/// One usage window: name, bar, percentage, reset.
fn usage_row(w: &UsageWindow) -> El {
    let v = w.used_percent;
    let reset = w.resets_at.map(|at| format!("in {}", fmt::countdown(at)));
    let clock = w.resets_at.map(|at| format!("Resets {}", fmt::clock(at)));
    row(
        12.0,
        Align::Center,
        vec![
            text(fmt::window_name(&w.label))
                .lines(1)
                .width(128.0, Align::Start),
            meter(
                v / 100.0,
                ink(0.1),
                level(v).opacity(if v >= 75.0 { 1.0 } else { 0.8 }),
                5.0,
                4.0,
            ),
            text(fmt::percent(v))
                .font(BODY.digits())
                .color(level(v))
                .width(40.0, Align::End),
            text(reset.unwrap_or_default())
                .font(BODY.digits())
                .color(SECONDARY)
                .lines(1)
                .width(64.0, Align::End)
                .help(clock.unwrap_or_default()),
        ],
    )
}

/// The account's window in its desktop app.
fn app_row(
    store: &Rc<Store>,
    st: &DialStatus,
    kind: ProviderKind,
    p: &Rc<ProfileStatus>,
) -> Option<El> {
    let desk = st.desktop(kind);
    if !desk.installed || p.is_expired() {
        return None;
    }
    let running = p.desktop_running;
    match kind {
        ProviderKind::Claude => {
            let Some(role) = p.desktop.as_deref() else {
                return Some(detailed(
                    text("Claude window"),
                    "Not signed in to the Claude app",
                    button(
                        "Sign In…",
                        with!(store, p => move || store.claude_app_sign_in(Some(&p))),
                    ),
                ));
            };
            let place = match (role, running) {
                ("main", true) => "Open in the main window",
                ("main", false) => "Uses the main window",
                ("window", true) => "Open in its own window",
                ("window", false) => "Has its own window",
                _ => "Signed in, not open",
            };
            Some(window_row(store, kind, p, place))
        }
        ProviderKind::Codex => Some(window_row(
            store,
            kind,
            p,
            if running { "Open" } else { "Closed" },
        )),
        ProviderKind::Antigravity => {
            if !p.active {
                return None;
            }
            let state = if st.provider(kind).is_some_and(|ps| ps.pending_reload) {
                "Still on the previous account"
            } else if desk.running {
                "Running"
            } else {
                "Closed"
            };
            let reload = if desk.running {
                button(
                    "Reload",
                    with!(store => move || store.go(Store::reload_antigravity)),
                )
            } else {
                empty()
            };
            Some(detailed(text("Antigravity app"), state, reload))
        }
    }
}

fn window_row(store: &Rc<Store>, kind: ProviderKind, p: &Rc<ProfileStatus>, state: &str) -> El {
    let running = p.desktop_running;
    let close = if running {
        button(
            "Close",
            with!(store, p => move || {
                let (id, label) = (p.id.clone(), p.label.clone());
                store.go(|s| s.close_window(kind, id, label));
            }),
        )
    } else {
        empty()
    };
    let open = button(
        if running { "Show" } else { "Open" },
        with!(store, p => move || {
            let id = p.id.clone();
            store.go(|s| s.focus_or_open(kind, id));
        }),
    );
    detailed(
        text(format!("{} window", kind.title())),
        state,
        row(8.0, Align::Center, vec![close, open]),
    )
}
