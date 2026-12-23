//! Setup problems, if any, then what Dial did recently. Expired accounts are
//! not listed here: the sidebar and their own pages already show them.

use super::el::*;
use super::form::*;
use super::parts::*;
use super::style::*;
use crate::desk;
use crate::fmt;
use crate::store::Store;
use crate::sys::{self, Template};
use crate::with;
use std::rc::Rc;

pub fn page(store: &Rc<Store>) -> El {
    let status = store.status();
    let failing: Vec<El> = {
        let s = store.state();
        let checks = s.doctor.as_ref().map_or(&[][..], |d| &d.checks);
        let bad = checks.iter().filter(|c| !c.ok);
        bad.map(|c| detailed(text(&c.label), &c.detail, empty()))
            .collect()
    };
    let events = status.as_ref().map_or(&[][..], |s| &s.events);
    let recent: Vec<El> = if events.is_empty() {
        vec![text("Switches, sign-ins and refreshes will show up here.").color(SECONDARY)]
    } else {
        let row = |ev: &crate::model::ActivityEvent| {
            labeled(
                with_icon(
                    symbol(icon(&ev.kind), 13.0).color(if ev.ok { SECONDARY } else { CAUTION }),
                    text(&ev.message).lines(2),
                ),
                text(fmt::ago(ev.at))
                    .font(BODY.digits())
                    .color(SECONDARY)
                    .lines(1)
                    .help(sys::format_time(ev.at, Template::Relative)),
            )
        };
        events.iter().take(20).map(row).collect()
    };

    // The page title sits in the first section's header, above its label.
    let expired = status.map_or(0, |s| s.expired_count());
    let titled = |label: &str| {
        column(
            20.0,
            Align::Start,
            vec![header(store, expired), heading(label)],
        )
    };
    if failing.is_empty() {
        return form(vec![section(recent).header(titled("Recent"))]);
    }
    form(vec![
        section(failing).header(titled("Needs attention")),
        section(recent).titled("Recent"),
    ])
}

/// A symbol before a name, as in a native label.
pub fn with_icon(icon: El, words: El) -> El {
    let icon = icon.min_width(16.0, Align::Center).height(16.0);
    row(10.0, Align::Center, vec![icon, words])
}

fn header(store: &Rc<Store>, expired: usize) -> El {
    let menu = with!(store => move || {
        let mut out = vec![
            item("Refresh All Logins Now", with!(store => move || {
                store.go(|s| async move { s.keep_alive(false).await });
            })),
            item("Run Checks Including Servers", with!(store => move || {
                store.go(|s| s.refresh_doctor(true));
            })),
        ];
        if expired > 0 {
            out.push(MenuItem::Separator);
            out.push(item("Remove All Expired Accounts…", with!(store => move || {
                if desk::confirm_remove_expired(expired) {
                    store.go(Store::remove_expired);
                }
            })));
        }
        out
    });
    page_header(
        vec![page_title("Activity")],
        empty(),
        vec![more_menu("More", menu)],
    )
}

fn icon(kind: &str) -> &'static str {
    match kind {
        "switch" => "arrow.left.arrow.right",
        "refresh" => "arrow.clockwise",
        "prune" => "trash",
        "remote" => "server.rack",
        "login" | "import" => "person.crop.circle.badge.plus",
        "reload" => "arrow.triangle.2.circlepath",
        _ => "circle",
    }
}
