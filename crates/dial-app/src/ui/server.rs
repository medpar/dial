//! One server reached over SSH and which of your accounts it can use. It
//! speaks up only when something needs you.

use super::el::*;
use super::form::*;
use super::parts::*;
use super::style::*;
use crate::desk;
use crate::model::{
    DialStatus, ProfileStatus, ProviderKind, RemoteCheck, RemoteInfo, RemoteProfile, RemoteStatus,
};
use crate::store::{account_ref, Store};
use crate::with;
use std::rc::Rc;

pub fn page(store: &Rc<Store>, st: &DialStatus, remote: &RemoteStatus) -> El {
    let check = {
        let s = store.state();
        s.remote_checks
            .iter()
            .find(|c| c.name == remote.name)
            .cloned()
    };
    let mut head = vec![header(store, remote, check.as_ref())];
    head.extend(problem(store, remote, check.as_ref()));

    let info = check
        .as_ref()
        .filter(|c| c.reachable)
        .and_then(|c| c.info.as_ref());
    let Some(info) = info else {
        let rows = if check.is_none() && store.state().remotes_loading {
            vec![spinner().wide(Align::Center)]
        } else {
            vec![]
        };
        return form(vec![section(rows).header(column(20.0, Align::Start, head))]);
    };

    let mut sections = Vec::new();
    for kind in ProviderKind::ALL {
        let rows = account_rows(store, st, &remote.name, info, kind);
        if rows.is_empty() {
            continue;
        }
        let s = section(rows);
        sections.push(if sections.is_empty() {
            head.push(heading(kind.title()));
            s.header(column(20.0, Align::Start, std::mem::take(&mut head)))
        } else {
            s.titled(kind.title())
        });
    }
    if sections.is_empty() {
        sections.push(section(vec![]).header(column(20.0, Align::Start, head)));
    }
    form(sections)
}

fn sync_button(store: &Rc<Store>, name: &str) -> El {
    let name = name.to_string();
    button(
        "Sync Now",
        with!(store => move || {
            let name = name.clone();
            store.go(|s| s.sync_remote(name));
        }),
    )
}

fn header(store: &Rc<Store>, remote: &RemoteStatus, check: Option<&RemoteCheck>) -> El {
    let reachable = check.is_some_and(|c| c.reachable);
    let name = Rc::new(remote.name.clone());
    let menu = with!(store, name => move || {
        let install = if reachable { "Update Dial on Server…" } else { "Install Dial on Server…" };
        vec![
            item(install, with!(store, name => move || store.install_remote(&name))),
            item("Set Up All Accounts…", with!(store, name => move || store.seed_all(&name)))
                .enabled(reachable),
            item("Check Again", with!(store => move || {
                store.go(|s| async move { s.refresh_remotes().await });
            })),
            MenuItem::Separator,
            item("Remove Server…", with!(store, name => move || {
                let sure = desk::ask(
                    &format!("Remove {name}?"),
                    "Dial stops syncing with this server. Nothing on the server is deleted.",
                    "Remove",
                );
                if sure {
                    let name = name.to_string();
                    store.go(|s| s.remove_remote(name));
                }
            })),
        ]
    });
    page_header(
        vec![page_title(&remote.name)],
        text(&remote.ssh).color(SECONDARY).lines(1).selectable(),
        vec![
            sync_button(store, &remote.name)
                .prominent()
                .enabled(reachable),
            more_menu(format!("More for {}", remote.name), menu),
        ],
    )
}

/// Only what the account rows can't show: no connection, or a sync that
/// failed for a reason other than a missing or expired login.
fn problem(store: &Rc<Store>, remote: &RemoteStatus, check: Option<&RemoteCheck>) -> Option<El> {
    if let Some(c) = check.filter(|c| !c.reachable) {
        let name = remote.name.clone();
        return Some(notice(
            "bolt.horizontal.circle",
            CAUTION,
            c.error
                .as_deref()
                .unwrap_or("Dial isn't installed on this server."),
            Some(button(
                "Install Dial…",
                with!(store => move || store.install_remote(&name)),
            )),
        ));
    }
    let failure = remote.syncs().find(|s| !s.ok && !s.missing && !s.expired)?;
    Some(notice(
        "exclamationmark.triangle.fill",
        CAUTION,
        failure
            .message
            .as_deref()
            .unwrap_or("The last sync failed."),
        Some(sync_button(store, &remote.name)),
    ))
}

fn account_rows(
    store: &Rc<Store>,
    st: &DialStatus,
    server: &str,
    info: &RemoteInfo,
    kind: ProviderKind,
) -> Vec<El> {
    let local = st.provider(kind).map_or(&[][..], |ps| &ps.profiles);
    let there = || info.profiles.iter().filter(|p| p.provider == kind.as_str());
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let mut rows: Vec<El> = local
        .iter()
        .map(|p| {
            account_row(
                store,
                server,
                kind,
                p,
                there().find(|r| same(&r.key, &p.key)),
            )
        })
        .collect();
    let only_there = there().filter(|r| !local.iter().any(|p| same(&p.key, &r.key)));
    rows.extend(only_there.map(|r| {
        detailed(
            text(&r.label).middle(),
            "Only on this server",
            button("Remove", remove(store, server, kind, &r.key)),
        )
    }));
    rows
}

fn remove(store: &Rc<Store>, server: &str, kind: ProviderKind, key: &str) -> impl Fn() + 'static {
    let (server, key) = (server.to_string(), key.to_string());
    with!(store => move || {
        let (server, key) = (server.clone(), key.clone());
        store.go(|s| s.remote_remove_account(server, kind, key));
    })
}

fn account_row(
    store: &Rc<Store>,
    server: &str,
    kind: ProviderKind,
    local: &ProfileStatus,
    remote: Option<&RemoteProfile>,
) -> El {
    let server = Rc::new(server.to_string());
    let (id, label) = (local.id.clone(), local.label.clone());
    let set_up: Action = Rc::new(with!(store, server, id => move || {
        store.seed_remote(&server, account_ref(kind, &id), &label);
    }));
    let set_up_button = |title: &str| button(title, with!(set_up => move || set_up()));
    let control = match remote {
        None => set_up_button("Set Up…"),
        Some(r) if r.auth_state.as_deref() == Some("expired") || !r.logged_in => {
            set_up_button("Renew…")
        }
        Some(r) if r.active => symbol("checkmark.circle.fill", 13.0)
            .color(ACCENT)
            .help(format!("In use on {server}"))
            .label(format!("In use on {server}")),
        Some(_) => button(
            "Use",
            with!(store, server, id => move || {
                let (server, id) = (server.to_string(), id.clone());
                store.go(|s| s.remote_use(server, kind, id));
            }),
        ),
    };
    let key = remote.map(|r| r.key.clone());
    let menu = with!(store => move || match &key {
        Some(key) => vec![item(format!("Remove from {server}"), remove(&store, &server, kind, key))],
        None => vec![
            item("Set Up…", with!(set_up => move || set_up())),
            item("Share This Mac's Login", with!(store, server, id => move || {
                let (server, id) = (server.to_string(), id.clone());
                store.go(|s| s.remote_share(server, kind, id));
            })),
        ],
    });
    labeled(text(&local.label).middle(), control).context(menu)
}
