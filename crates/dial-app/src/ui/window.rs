//! The Dial window: every account in the sidebar, grouped by provider, with
//! servers, tokens and activity below. Selecting a row shows its details.

use super::account;
use super::activity;
use super::el::*;
use super::menus::{account_menu, confirm_remove, Extras};
use super::parts::*;
use super::popover::toast_symbol;
use super::screen::{Screen, Ui};
use super::server;
use super::sheets::{AddAccount, AddServer, Close, EditLabel, TaskSheet};
use super::style::*;
use super::tokens::TokensPage;
use crate::model::{DialStatus, ProfileStatus, ProviderKind};
use crate::store::{Section, Store};
use crate::with;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The line before an account's name: in use, expired, paused or idle.
#[derive(Clone, PartialEq, Debug)]
pub enum Glyph {
    Symbol(&'static str, Color),
    Busy,
}

/// What a line of the sidebar does.
#[derive(Clone, PartialEq, Debug)]
pub enum Goes {
    To(Section),
    /// Offers to add the first account.
    Add(ProviderKind),
}

/// One line of the sidebar.
#[derive(Clone, PartialEq, Debug)]
pub struct SideRow {
    pub goes: Goes,
    pub glyph: Glyph,
    pub title: String,
    pub dimmed: bool,
    /// Right after the name.
    pub tag: Option<Color>,
    /// At the far end: needs attention.
    pub alert: bool,
    pub help: &'static str,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SideGroup {
    pub title: Option<&'static str>,
    pub rows: Vec<SideRow>,
}

pub struct Window {
    pub store: Rc<Store>,
    ui: Rc<Ui>,
    pub tokens: Rc<TokensPage>,
    sheet: Rc<RefCell<Option<Rc<dyn Screen>>>>,
    task: RefCell<Option<Rc<TaskSheet>>>,
    /// What was shown last, to notice when a page opens or closes.
    shown: RefCell<Option<Section>>,
    open: Cell<bool>,
}

fn side_row(goes: Goes, glyph: Glyph, title: &str) -> SideRow {
    SideRow {
        goes,
        glyph,
        title: title.into(),
        dimmed: false,
        tag: None,
        alert: false,
        help: "",
    }
}

impl Window {
    pub fn new(store: &Rc<Store>) -> Rc<Window> {
        let ui: Rc<Ui> = Rc::default();
        let sheet: Rc<RefCell<Option<Rc<dyn Screen>>>> = Rc::default();
        let close: Close = Rc::new(with!(ui, sheet => move || {
            *sheet.borrow_mut() = None;
            ui.redraw();
        }));
        let present = with!(ui, sheet => move |s: Rc<dyn Screen>| {
            *sheet.borrow_mut() = Some(s);
            ui.redraw();
        });
        Rc::new(Window {
            store: store.clone(),
            tokens: TokensPage::new(store, &ui, present, close),
            ui,
            sheet,
            task: RefCell::default(),
            shown: RefCell::default(),
            open: Cell::default(),
        })
    }

    fn present(&self, s: Rc<dyn Screen>) {
        *self.sheet.borrow_mut() = Some(s);
        self.ui.redraw();
    }

    fn close_sheet(&self) -> Close {
        let (ui, sheet) = (self.ui.clone(), self.sheet.clone());
        Rc::new(move || {
            *sheet.borrow_mut() = None;
            ui.redraw();
        })
    }

    pub fn add_account(&self, kind: ProviderKind) {
        self.present(AddAccount::new(&self.store, kind, self.close_sheet()));
    }

    pub fn add_server(&self) {
        self.present(AddServer::new(&self.store, self.close_sheet()));
    }

    /// The sheet to show now. A running task goes first.
    pub fn sheet(&self) -> Option<Rc<dyn Screen>> {
        let task = self.store.state().task.clone();
        let mut shown = self.task.borrow_mut();
        let Some(task) = task else {
            *shown = None;
            return self.sheet.borrow().clone();
        };
        if shown.as_ref().is_none_or(|s| !Rc::ptr_eq(&s.task, &task)) {
            *shown = Some(TaskSheet::new(&self.store, task));
        }
        shown.clone().map(|s| s as Rc<dyn Screen>)
    }

    /// The row to select, once there is something to choose from.
    pub fn section(&self) -> Option<Section> {
        Some(self.store.section().resolve(&*self.store.status()?))
    }

    /// Called whenever the window opens, closes or shows something else.
    pub fn settle(&self, open: bool) {
        let opened = open && !self.open.replace(open);
        self.open.set(open);
        let now = if open { self.section() } else { None };
        let before = self.shown.replace(now.clone());
        if opened && self.store.status().is_none() {
            self.store.go(|s| async move { s.load(true).await });
        }
        if now == before {
            return;
        }
        if before == Some(Section::Tokens) {
            self.store.tokens.disappear();
            self.tokens.release();
        }
        match now {
            Some(Section::Tokens) => {
                self.store.tokens.appear();
                if self.store.tokens.settings().is_none() {
                    self.store.tokens.load_settings();
                }
            }
            Some(Section::Server(_)) => {
                self.store.go(|s| async move { s.refresh_remotes().await });
            }
            Some(Section::Activity) => self.store.go(|s| s.refresh_doctor(false)),
            _ => {}
        }
    }

    // Sidebar

    pub fn sidebar(&self) -> Vec<SideGroup> {
        let Some(st) = self.store.status() else {
            return vec![];
        };
        let mut out = Vec::new();
        for kind in st.visible_kinds() {
            let profiles = st.provider(kind).map_or(&[][..], |ps| &ps.profiles);
            let mut rows: Vec<SideRow> =
                profiles.iter().map(|p| self.account_row(kind, p)).collect();
            if rows.is_empty() {
                rows.push(SideRow {
                    dimmed: true,
                    ..side_row(
                        Goes::Add(kind),
                        Glyph::Symbol("plus", SECONDARY),
                        "Add Account",
                    )
                });
            }
            out.push(SideGroup {
                title: Some(kind.title()),
                rows,
            });
        }
        if !st.remotes.is_empty() {
            let row = |r: &crate::model::RemoteStatus| SideRow {
                alert: r.has_issue(),
                help: if r.has_issue() { "Needs attention" } else { "" },
                ..side_row(
                    Goes::To(Section::Server(r.name.clone())),
                    Glyph::Symbol("server.rack", PRIMARY),
                    &r.name,
                )
            };
            out.push(SideGroup {
                title: Some("Servers"),
                rows: st.remotes.iter().map(row).collect(),
            });
        }
        let page = |s, symbol, title| side_row(Goes::To(s), Glyph::Symbol(symbol, PRIMARY), title);
        out.push(SideGroup {
            title: None,
            rows: vec![
                page(Section::Tokens, "chart.bar.xaxis", "Tokens & Cost"),
                page(Section::Activity, "clock", "Activity"),
            ],
        });
        out
    }

    fn account_row(&self, kind: ProviderKind, p: &ProfileStatus) -> SideRow {
        let glyph = if self.store.is_busy(kind, &p.id) {
            Glyph::Busy
        } else if p.is_expired() {
            Glyph::Symbol("exclamationmark.circle.fill", CAUTION)
        } else if p.is_paused() {
            Glyph::Symbol("pause.circle", SECONDARY)
        } else if p.active {
            Glyph::Symbol("checkmark.circle.fill", ACCENT)
        } else {
            Glyph::Symbol("circle", TERTIARY)
        };
        SideRow {
            dimmed: p.is_expired() || p.is_paused(),
            tag: tag_color(p.color.as_deref()),
            ..side_row(
                Goes::To(Section::Account(kind, p.id.clone())),
                glyph,
                &p.label,
            )
        }
    }

    pub fn sidebar_menu(&self, section: &Section) -> Vec<MenuItem> {
        let Section::Account(kind, id) = section else {
            return vec![];
        };
        let st = self.store.status();
        let p = st.as_ref().and_then(|s| s.profile(*kind, id));
        p.map_or(vec![], |p| {
            account_menu(&self.store, *kind, &Rc::new(p.clone()), Extras::default())
        })
    }

    /// The Delete key in the sidebar.
    pub fn remove_selected(&self) {
        let Some(Section::Account(kind, id)) = self.section() else {
            return;
        };
        let st = self.store.status();
        if let Some(p) = st.as_ref().and_then(|s| s.profile(kind, &id)) {
            confirm_remove(&self.store, kind, p);
        }
    }

    // Toolbar

    pub fn refresh(&self) {
        self.store.go(|s| async move { s.load_forced().await });
    }

    pub fn add_menu(self: &Rc<Self>) -> Vec<MenuItem> {
        let me = self;
        let store = &self.store;
        let status = store.status();
        let kinds = status
            .as_ref()
            .map_or(ProviderKind::ALL.to_vec(), |s| s.visible_kinds());
        let mut out: Vec<MenuItem> = kinds
            .into_iter()
            .map(|k| {
                item(
                    format!("{} Account…", k.title()),
                    with!(me => move || me.add_account(k)),
                )
            })
            .collect();
        if status.is_some_and(|s| s.desktop.claude.installed) {
            out.push(item(
                "Claude App Sign-In…",
                with!(store => move || store.claude_app_sign_in(None)),
            ));
        }
        out.extend([
            MenuItem::Separator,
            item("Server…", with!(me => move || me.add_server())),
            MenuItem::Separator,
            item(
                "Save Current Logins",
                with!(store => move || store.go(Store::import_logins)),
            ),
        ]);
        out
    }

    // Detail

    fn detail(self: &Rc<Self>, st: &DialStatus) -> El {
        let store = &self.store;
        let page = match self.store.section().resolve(st) {
            Section::Account(kind, id) => st.profile(kind, &id).map(|p| {
                let p = Rc::new(p.clone());
                let me = self;
                let edit: Action = Rc::new(with!(me, p => move || {
                    me.present(EditLabel::new(&me.store, kind, &p, me.close_sheet()));
                }));
                scroll(account::page(store, st, kind, &p, edit))
                    .keyed(format!("account:{kind:?}:{id}"))
            }),
            Section::Server(name) => st
                .remote(&name)
                .map(|r| scroll(server::page(store, st, r)).keyed(format!("server:{name}"))),
            Section::Tokens => Some(self.tokens.view().keyed("tokens")),
            _ => Some(scroll(activity::page(store)).keyed("activity")),
        };
        page.unwrap_or(empty())
    }
}

impl Screen for Window {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        match self.store.status() {
            Some(st) => self.detail(&st),
            None => spinner().centered(),
        }
    }
}

/// What just happened, at the bottom of the window.
pub struct Toast {
    store: Rc<Store>,
    ui: Rc<Ui>,
}

impl Toast {
    pub const WIDTH: f64 = 520.0;
    /// Up from the window's edge.
    pub const BOTTOM: f64 = 18.0;

    pub fn new(store: &Rc<Store>) -> Rc<Toast> {
        Rc::new(Toast {
            store: store.clone(),
            ui: Rc::default(),
        })
    }
}

impl Screen for Toast {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let store = &self.store;
        let Some(t) = store.state().toast.clone() else {
            return empty();
        };
        let look = Look {
            radius: f64::INFINITY,
            border: Some(Border {
                color: ink(0.08),
                width: 1.0,
            }),
            shadow: Some(Shadow {
                color: BLACK.opacity(0.12),
                radius: 10.0,
                y: 4.0,
            }),
            material: true,
            fade: true,
            ..Look::default()
        };
        row(
            8.0,
            Align::Center,
            vec![
                symbol(toast_symbol(t.ok), 13.0).color(if t.ok { GREEN } else { CAUTION }),
                text(t.text).color(GLASS_PRIMARY).lines(2),
            ],
        )
        .pad_xy(14.0, 8.0)
        .panel(look, Act::default())
        .on_click(with!(store => move || store.dismiss_toast()))
        .keyed("toast")
    }
}
