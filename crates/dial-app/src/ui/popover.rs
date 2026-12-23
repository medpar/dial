//! Menu bar popover: provider tabs, every account as a card with its usage,
//! and quick actions.

use super::el::*;
use super::menus::{account_menu, confirm_remove, Extras};
use super::parts::*;
use super::screen::{Screen, Ui};
use super::style::*;
use crate::desk;
use crate::fmt;
use crate::model::{DialStatus, ProfileStatus, ProviderKind, ProviderStatus, UsageWindow};
use crate::store::{Section, Store};
use crate::sys;
use crate::with;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const WIDTH: f64 = 444.0;
const EDGE: f64 = 14.0;

/// ⌘ plus one of these.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    Search,
    Refresh,
    Add,
    Settings,
    Quit,
    UseBest,
    Provider(ProviderKind),
}

impl Command {
    pub fn from_key(key: &str) -> Option<Command> {
        Some(match key {
            "f" => Command::Search,
            "r" => Command::Refresh,
            "n" => Command::Add,
            "," => Command::Settings,
            "q" => Command::Quit,
            "\r" | "\u{3}" => Command::UseBest,
            "1" => Command::Provider(ProviderKind::Claude),
            "2" => Command::Provider(ProviderKind::Codex),
            "3" => Command::Provider(ProviderKind::Antigravity),
            _ => return None,
        })
    }
}

pub struct Popover {
    store: Rc<Store>,
    ui: Rc<Ui>,
    search: RefCell<String>,
    searching: Cell<bool>,
    focus: Cell<u64>,
    selected: Cell<Option<usize>>,
    /// The tab the search and selection belong to.
    tab: Cell<ProviderKind>,
}

impl Popover {
    pub fn new(store: &Rc<Store>) -> Rc<Popover> {
        Rc::new(Popover {
            store: store.clone(),
            ui: Rc::default(),
            search: RefCell::default(),
            searching: Cell::default(),
            focus: Cell::default(),
            selected: Cell::default(),
            tab: Cell::new(store.provider.get()),
        })
    }

    fn kind(&self) -> ProviderKind {
        self.store.provider.get()
    }

    fn healthy(&self) -> usize {
        self.store
            .status()
            .and_then(|s| s.provider(self.kind()).map(ProviderStatus::healthy_count))
            .unwrap_or(0)
    }

    /// The accounts on this tab that match the search.
    fn accounts(&self) -> Vec<Rc<ProfileStatus>> {
        let Some(st) = self.store.status() else {
            return vec![];
        };
        let q = self.search.borrow().trim().to_lowercase();
        let all = st.provider(self.kind()).map_or(&[][..], |ps| &ps.profiles);
        all.iter()
            .filter(|p| {
                let has = |s: Option<&str>| s.is_some_and(|s| s.to_lowercase().contains(&q));
                q.is_empty()
                    || has(Some(&p.label))
                    || [&p.email, &p.org, &p.plan, &p.note]
                        .into_iter()
                        .any(|f| has(f.as_deref()))
            })
            .cloned()
            .map(Rc::new)
            .collect()
    }

    // Behavior

    pub fn run(&self, c: Command) {
        match c {
            Command::Search => self.toggle_search(),
            Command::Refresh => self.store.go(|s| async move { s.load_forced().await }),
            Command::Add => self.store.add_account(self.kind(), "", false, false),
            Command::Settings => self.store.open_settings(),
            Command::Quit => desk::quit(),
            Command::UseBest => {
                if self.healthy() >= 2 {
                    let kind = self.kind();
                    self.store.go(|s| s.use_best(kind));
                }
            }
            Command::Provider(k) => self.store.select_provider(k),
        }
    }

    fn toggle_search(&self) {
        self.searching.set(!self.searching.get());
        if self.searching.get() {
            self.focus.set(self.focus.get() + 1);
        } else {
            self.search.borrow_mut().clear();
        }
        self.ui.redraw();
    }

    fn step(&self, delta: isize) -> bool {
        let count = self.accounts().len() as isize;
        if count == 0 {
            return false;
        }
        let next = match self.selected.get() {
            None if delta > 0 => 0,
            None => count - 1,
            Some(i) => (i as isize + delta).rem_euclid(count),
        };
        self.selected.set(Some(next as usize));
        self.ui.redraw();
        true
    }

    fn activate(&self) -> bool {
        let list = self.accounts();
        let first_match = (!self.search.borrow().is_empty()).then_some(0);
        let Some(p) = self
            .selected
            .get()
            .or(first_match)
            .and_then(|i| list.get(i))
        else {
            return false;
        };
        choose(&self.store, self.kind(), p);
        true
    }

    fn escape(&self) {
        if self.searching.get() || !self.search.borrow().is_empty() {
            self.search.borrow_mut().clear();
            self.searching.set(false);
            self.ui.redraw();
        } else {
            self.store.close_popover();
        }
    }

    // Header

    fn header(self: &Rc<Self>) -> El {
        let store = &self.store;
        let me = self;
        let loading = store.state().loading;
        let updated = store.status().map_or(empty(), |st| {
            let words = if loading {
                "Updating…".into()
            } else {
                format!("Updated {}", fmt::ago(st.generated_at))
            };
            text(words)
                .font(SMALL.digits())
                .color(TERTIARY)
                .lines(1)
                .soft()
        });
        let compact = store.compact();
        let icons = vec![
            icon_button(
                &self.ui,
                if compact {
                    "rectangle.grid.1x2"
                } else {
                    "list.bullet"
                },
                if compact {
                    "Show cards"
                } else {
                    "Show compact list"
                },
                false,
                with!(store => move || store.toggle_compact()),
            ),
            icon_button(
                &self.ui,
                "magnifyingglass",
                "Search accounts (⌘F)",
                false,
                with!(me => move || me.run(Command::Search)),
            ),
            icon_button(
                &self.ui,
                "arrow.clockwise",
                "Refresh usage (⌘R)",
                loading && !sys::reduce_motion(),
                with!(me => move || me.run(Command::Refresh)),
            ),
        ];
        let kind = self.kind();
        row(
            8.0,
            Align::Center,
            vec![
                text("Dial")
                    .font(font(14.0, Weight::Semibold))
                    .tracking(-0.2),
                updated,
                spacer(8.0),
                row(2.0, Align::Center, icons),
                button(
                    "Manage",
                    with!(store => move || store.open_window(Some(Section::Provider(kind)))),
                )
                .small()
                .help("Open the Dial window"),
                symbol("ellipsis.circle", 13.0)
                    .color(MENU)
                    .frame(21.0, 22.0)
                    .drop_menu(with!(me => move || me.menu()))
                    .help("More")
                    .label("More"),
            ],
        )
        .pad_xy(EDGE, 10.0)
    }

    fn menu(self: &Rc<Self>) -> Vec<MenuItem> {
        let store = &self.store;
        let me = self;
        let mut out = Vec::new();
        if self.healthy() >= 2 {
            out.push(item(
                "Switch to Least-Used Account",
                with!(me => move || me.run(Command::UseBest)),
            ));
            out.push(MenuItem::Separator);
        }
        out.push(item(
            "Save Current Logins",
            with!(store => move || store.go(Store::import_logins)),
        ));
        out.push(item(
            "Refresh All Logins Now",
            with!(store => move || store.go(|s| async move { s.keep_alive(false).await })),
        ));
        let expired = store.status().map_or(0, |s| s.expired_count());
        if expired > 0 {
            out.push(item(
                format!("Remove {expired} Expired Account{}…", fmt::plural(expired)),
                with!(store => move || {
                    if desk::confirm_remove_expired(expired) {
                        store.go(Store::remove_expired);
                    }
                }),
            ));
        }
        let open = |title: &str, section: Section| {
            item(
                title,
                with!(store => move || store.open_window(Some(section.clone()))),
            )
        };
        let at_login = desk::opens_at_login();
        out.extend([
            MenuItem::Separator,
            open("Servers…", Section::Remotes),
            open("Activity…", Section::Activity),
            item("Settings…", with!(store => move || store.open_settings())),
            MenuItem::Separator,
            item("Open at Login", move || desk::open_at_login(!at_login)).checked(at_login),
            MenuItem::Separator,
            item("Quit Dial", desk::quit),
        ]);
        out
    }

    // Tabs

    fn tabs(&self, st: &DialStatus) -> El {
        let tab = |k: ProviderKind| {
            let ps = st.provider(k);
            let count = ps.map_or(0, |p| p.profiles.len());
            let on = self.kind() == k;
            let lit = if ps.is_some_and(|p| p.active.is_some()) {
                k.accent()
            } else {
                SECONDARY.opacity(0.3)
            };
            // The list already shows the open tab's state; the dot only
            // points at another tab that needs you.
            let mark = if on {
                empty()
            } else if ps.is_some_and(|p| p.expired_count() > 0) {
                dot(CAUTION, 6.0).help("An account needs to sign in again")
            } else if ps.is_some_and(|p| p.pending_reload || p.live_state == "unsaved") {
                dot(ACCENT, 6.0)
            } else {
                empty()
            };
            let words = vec![
                dot(lit, 7.0),
                text(k.title())
                    .font(font(
                        12.0,
                        if on { Weight::Semibold } else { Weight::Medium },
                    ))
                    .color(if on { PRIMARY } else { SECONDARY })
                    .lines(1),
                mark,
            ];
            let look = Look {
                fill: on.then_some(rgba(0xffff_ffff, 0xffff_ff1f)),
                radius: 7.0,
                shadow: on.then_some(Shadow {
                    color: rgba(0x0000_0014, 0x0000_004d),
                    radius: 1.5,
                    y: 0.5,
                }),
                ..Look::default()
            };
            let store = &self.store;
            row(6.0, Align::Center, words)
                .wide(Align::Center)
                .pad_xy(0.0, 6.0)
                .panel(look, Act::default())
                .on_click(with!(store => move || store.select_provider(k)))
                .label(format!(
                    "{}, {count} account{}",
                    k.title(),
                    fmt::plural(count)
                ))
                .act(|a| a.selected = on)
                .keyed(k.as_str())
        };
        row(3.0, Align::Center, ProviderKind::ALL.map(tab).into())
            .pad_all(3.0)
            .background(ink(0.055), 9.0)
            .pad(10.0, EDGE, 6.0, EDGE)
    }

    // Accounts

    fn content(self: &Rc<Self>, st: &DialStatus) -> El {
        let kind = self.kind();
        let me = self;
        let mut parts = Vec::new();
        if self.searching.get() || !self.search.borrow().is_empty() {
            let change = with!(me => move |s: String| {
                *me.search.borrow_mut() = s;
                me.ui.redraw();
            });
            let keys = with!(me => move |k: FieldKey| me.clone().key(k));
            let hint = format!("Search {} accounts", kind.title());
            let edit = field(self.search.borrow().as_str(), hint, change).edit_field(|f| {
                f.look = FieldLook::Search;
                f.focus = self.focus.get();
                f.key = Rc::new(keys);
            });
            parts.push(edit.pad(2.0, EDGE, 0.0, EDGE).keyed("search"));
        }
        let Some(ps) = st.provider(kind) else {
            return column(8.0, Align::Center, parts);
        };
        let notices = provider_notices(&self.store, ps);
        parts.extend(notices.into_iter().map(|n| n.pad_xy(EDGE, 0.0)));

        let list = self.accounts();
        if ps.profiles.is_empty() {
            parts.push(self.no_accounts(ps));
        } else if list.is_empty() {
            let q = self.search.borrow();
            let clear = with!(me => move || {
                me.search.borrow_mut().clear();
                me.ui.redraw();
            });
            parts.push(
                column(
                    8.0,
                    Align::Center,
                    vec![
                        text(format!("No accounts match “{q}”"))
                            .color(SECONDARY)
                            .text_align(Align::Center),
                        button("Clear Search", clear).small(),
                    ],
                )
                .wide(Align::Center)
                .pad_xy(EDGE, 28.0),
            );
        } else {
            parts.push(self.account_list(st, &list));
        }
        column(8.0, Align::Start, parts)
    }

    fn account_list(&self, st: &DialStatus, list: &[Rc<ProfileStatus>]) -> El {
        let kind = self.kind();
        let compact = self.store.compact();
        let selected = self.selected.get();
        let rows = list.iter().enumerate().map(|(i, p)| {
            AccountRow {
                store: &self.store,
                ui: &self.ui,
                kind,
                p,
                installed: st.desktop(kind).installed,
                compact,
                selected: selected == Some(i),
            }
            .view()
        });
        let rows = column(
            if compact { 3.0 } else { 6.0 },
            Align::Start,
            rows.collect(),
        )
        .pad_xy(EDGE, 6.0);
        if list.len() <= if compact { 9 } else { 4 } {
            return rows;
        }
        let show = selected.and_then(|i| list.get(i)).map(|p| row_key(p));
        scroll_showing(show, rows).height(if compact { 400.0 } else { 440.0 })
    }

    fn no_accounts(&self, ps: &ProviderStatus) -> El {
        let kind = self.kind();
        let store = &self.store;
        column(
            12.0,
            Align::Center,
            vec![
                symbol(kind.symbol(), 26.0).color(kind.accent()),
                text(format!("No {} accounts yet", ps.display_name)).font(BODY_STRONG),
                button(
                    format!("Add {} Account", ps.display_name),
                    with!(store => move || store.add_account(kind, "", false, false)),
                )
                .prominent()
                .tint(kind.accent()),
            ],
        )
        .wide(Align::Center)
        .pad_xy(0.0, 32.0)
    }

    // Footer

    fn footer(self: &Rc<Self>, st: &DialStatus) -> El {
        let store = &self.store;
        let kind = self.kind();
        let me = self;
        let mut parts = Vec::new();
        if let Some(t) = &store.state().toast {
            let tint = if t.ok { GREEN } else { CAUTION };
            let line = row(
                8.0,
                Align::Center,
                vec![
                    symbol(toast_symbol(t.ok), 12.0).color(tint),
                    text(&t.text).font(SMALL).lines(2).selectable(),
                    spacer(4.0),
                    dismiss_button(TERTIARY, with!(store => move || store.dismiss_toast())),
                ],
            )
            .pad_xy(EDGE, 8.0)
            .background(tint.opacity(0.07), 0.0);
            parts.push(divider());
            parts.push(line.look(|l| l.fade = true).keyed("toast"));
        }
        let mut line = vec![
            button(
                format!("Add {}", kind.title()),
                with!(me => move || me.run(Command::Add)),
            )
            .with_symbol("plus")
            .small()
            .help(format!("Sign in to another {} account (⌘N)", kind.title())),
            spacer(8.0),
        ];
        if !st.remotes.is_empty() {
            let issue = st.has_remote_issue();
            let name = match &st.remotes[..] {
                [only] => only.name.clone(),
                many => format!("{} servers", many.len()),
            };
            let words = vec![
                symbol("server.rack", 10.5).color(SECONDARY),
                dot(if issue { CAUTION } else { GREEN }, 6.0),
                text(name).font(SMALL).color(SECONDARY).lines(1),
            ];
            line.push(
                row(5.0, Align::Center, words)
                    .on_click(with!(store => move || store.open_window(Some(Section::Remotes))))
                    .help(if issue {
                        "A server needs attention"
                    } else {
                        "Servers are in sync"
                    }),
            );
        }
        parts.push(divider());
        parts.push(row(6.0, Align::Center, line).pad_xy(EDGE, 9.0));
        column(0.0, Align::Start, parts)
    }
}

/// SwiftUI's divider at 60%.
fn divider() -> El {
    hairline(rgba(0x0000_000f, 0xffff_ff17))
}

pub fn toast_symbol(ok: bool) -> &'static str {
    if ok {
        "checkmark.circle.fill"
    } else {
        "exclamationmark.triangle.fill"
    }
}

impl Screen for Popover {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let kind = self.kind();
        if self.tab.replace(kind) != kind {
            self.search.borrow_mut().clear();
            self.selected.set(None);
        }
        let mut parts = vec![self.header(), divider()];
        let error = self.store.state().last_error.clone();
        match (self.store.status(), error) {
            (Some(st), _) => {
                parts.push(self.tabs(&st));
                parts.push(self.content(&st));
                parts.push(self.footer(&st));
            }
            (None, Some(err)) => {
                let store = &self.store;
                parts.push(
                    column(
                        10.0,
                        Align::Center,
                        vec![
                            symbol("exclamationmark.triangle", 22.0).color(CAUTION),
                            text("Dial can't load your accounts").font(BODY_STRONG),
                            text(err)
                                .font(SMALL)
                                .color(SECONDARY)
                                .text_align(Align::Center)
                                .lines(4),
                            button(
                                "Try Again",
                                with!(store => move || store.go(|s| async move {
                                    s.load(false).await;
                                })),
                            ),
                        ],
                    )
                    .wide(Align::Center)
                    .pad_all(28.0),
                );
            }
            (None, None) => parts.push(spinner().wide(Align::Center).pad_all(40.0)),
        }
        column(0.0, Align::Start, parts).width(WIDTH, Align::Start)
    }

    fn key(self: Rc<Self>, key: FieldKey) -> bool {
        match key {
            FieldKey::Down => self.step(1),
            FieldKey::Up => self.step(-1),
            FieldKey::Return => self.activate(),
            FieldKey::Escape => {
                self.escape();
                true
            }
        }
    }
}

/// Clicking an account: switch to it, or sign in again.
fn choose(store: &Rc<Store>, kind: ProviderKind, p: &ProfileStatus) {
    if p.is_expired() {
        store.renew_account(kind, p);
    } else if !p.active {
        let id = p.id.clone();
        store.go(|s| s.use_account(kind, id, None));
    }
}

fn row_key(p: &ProfileStatus) -> String {
    format!("row:{}", p.id)
}

/// One account: a card with usage meters, or a single compact row. Click to
/// switch; the tiles give its other quick actions.
struct AccountRow<'a> {
    store: &'a Rc<Store>,
    ui: &'a Rc<Ui>,
    kind: ProviderKind,
    p: &'a Rc<ProfileStatus>,
    installed: bool,
    compact: bool,
    selected: bool,
}

impl AccountRow<'_> {
    fn view(&self) -> El {
        let (store, p, kind) = (self.store, self.p, self.kind);
        let key = row_key(p);
        let mut body = if self.compact {
            self.line()
        } else {
            self.card()
        };
        let mut look = self.look(self.ui.hot(&key));
        if p.is_paused() && !p.active {
            look.opacity = 0.7;
            body.each(&mut |k| match k {
                Kind::Text(t) => t.spans.iter_mut().for_each(|s| s.color = s.color.mix()),
                Kind::Symbol(s) => s.color = s.color.mix(),
                _ => {}
            });
        }
        let details: Action = {
            let id = p.id.clone();
            Rc::new(with!(store => move || {
                store.open_window(Some(Section::Account(kind, id.clone())));
            }))
        };
        let spoken = if p.active { ", active" } else { "" };
        let el = body
            .panel(look, Act::default())
            .on_click(with!(store, p => move || choose(&store, kind, &p)))
            .context(with!(store, p => move || {
                let extras = Extras { details: Some(details.clone()), edit_label: None };
                account_menu(&store, kind, &p, extras)
            }))
            .label(format!("{}{spoken}", p.label));
        self.ui.track(&key, el).keyed(key)
    }

    fn look(&self, hot: bool) -> Look {
        let pick = |a: f64, b: f64| if hot { a } else { b };
        let (fill, line, width) = if self.p.active {
            let c = self.kind.accent();
            (c.opacity(pick(0.14, 0.10)), c.opacity(pick(0.55, 0.4)), 1.0)
        } else if self.selected {
            (ink(pick(0.09, 0.07)), ink(0.18), 0.75)
        } else {
            // Primary ink is 85% opaque.
            let fill = if hot {
                rgba(0x0000_000c, 0xffff_ff10)
            } else {
                rgba(0x0000_0007, 0xffff_ff0a)
            };
            (fill, ink(pick(0.12, 0.06)), 0.75)
        };
        Look {
            fill: Some(fill),
            radius: if self.compact { 8.0 } else { 10.0 },
            border: Some(Border { color: line, width }),
            ..Look::default()
        }
    }

    fn name(&self, weight: Weight) -> El {
        text(&self.p.label)
            .font(font(13.0, weight))
            .middle()
            .priority(1)
    }

    fn pin(&self, size: f64) -> El {
        if self.p.pinned {
            symbol("pin.fill", size).color(TERTIARY).label("Pinned")
        } else {
            empty()
        }
    }

    fn card(&self) -> El {
        let p = self.p;
        let weight = if p.active {
            Weight::Semibold
        } else {
            Weight::Medium
        };
        let words = column(
            2.0,
            Align::Start,
            vec![
                row(
                    6.0,
                    Align::Center,
                    vec![self.name(weight), tag_dot(p), self.pin(8.5)],
                ),
                self.meta().unwrap_or(empty()),
            ],
        );
        let mut parts = vec![row(
            10.0,
            Align::Center,
            vec![
                self.indicator(),
                words.help(self.tooltip()).priority(1),
                spacer(4.0),
                self.tiles(26.0).priority(2),
            ],
        )];
        if !p.is_expired() {
            parts.push(self.usage().pad(0.0, 26.0, 0.0, 0.0));
        }
        column(8.0, Align::Start, parts).pad_xy(11.0, 10.0)
    }

    fn line(&self) -> El {
        let p = self.p;
        let weight = if p.active {
            Weight::Semibold
        } else {
            Weight::Regular
        };
        let state = if p.is_expired() {
            let left = p.prune_at.filter(|at| at.is_future()).map(fmt::until_short);
            status_pill(left.as_deref().unwrap_or("Expired"), CAUTION)
        } else if let Some(until) = p.cooldown_until.filter(|at| at.is_future()) {
            status_pill(&fmt::until_short(until), SECONDARY)
        } else {
            let windows = p.usage.as_ref().map_or(&[][..], |u| &u.windows);
            usage_pills(windows)
        };
        row(
            8.0,
            Align::Center,
            vec![
                self.indicator(),
                self.name(weight).help(self.tooltip()).priority(1),
                tag_dot(p),
                self.pin(8.0),
                spacer(4.0),
                state.priority(2),
                self.tiles(23.0).width(3.0 * 23.0 + 2.0 * 3.0, Align::End),
            ],
        )
        .pad_xy(10.0, 6.0)
    }

    /// Plan, email and state on one quiet line, set apart by weight and tone.
    fn meta(&self) -> Option<El> {
        let p = self.p;
        let mut parts: Vec<Span> = Vec::new();
        let mut add = |s: String, font: Font, color: Color| {
            if !parts.is_empty() {
                parts.push(Span {
                    text: "   ".into(),
                    font: SMALL,
                    color,
                });
            }
            parts.push(Span {
                text: s,
                font,
                color,
            });
        };
        if let Some(plan) = fmt::plan(p.plan.as_deref()) {
            add(plan, SMALL_STRONG, SECONDARY);
        }
        if let Some(email) = p.secondary_email() {
            add(email.into(), SMALL, SECONDARY);
        }
        if let Some((words, color)) = self.state() {
            add(words, SMALL, color);
        }
        (!parts.is_empty()).then(|| spans(parts).middle())
    }

    fn state(&self) -> Option<(String, Color)> {
        let p = self.p;
        if p.is_expired() {
            let words = match p.prune_at {
                Some(at) if at.is_future() => format!("Removed in {}", fmt::until_short(at)),
                Some(_) => "Removing soon".into(),
                None => "Sign in again".into(),
            };
            return Some((words, CAUTION));
        }
        if let Some(until) = p.cooldown_until.filter(|at| at.is_future()) {
            return Some((format!("Paused {}", fmt::until_short(until)), SECONDARY));
        }
        if p.is_offline() {
            let err = p.auth_error.as_deref().unwrap_or_default().to_lowercase();
            let words = if err.contains("rate limit") {
                "Rate limited"
            } else {
                "Offline"
            };
            return Some((words.into(), SECONDARY));
        }
        None
    }

    fn tooltip(&self) -> String {
        let p = self.p;
        let org = p
            .org
            .clone()
            .filter(|o| !o.to_lowercase().contains("organization"));
        let plan = fmt::plan(p.plan.as_deref());
        [
            p.email.clone(),
            org,
            plan,
            p.note.clone(),
            p.auth_error.clone(),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    }

    fn busy(&self) -> bool {
        self.store.is_busy(self.kind, &self.p.id)
    }

    fn indicator(&self) -> El {
        let p = self.p;
        let size = if self.compact { 14.5 } else { 16.0 };
        let mark = |name: &str, color: Color| symbol(name, size).color(color);
        let el = if self.busy() {
            mini_spinner()
        } else if p.active {
            mark("checkmark.circle.fill", self.kind.accent())
        } else if p.is_expired() {
            mark("exclamationmark.circle.fill", CAUTION)
        } else if p.is_paused() {
            mark("pause.circle.fill", SECONDARY)
        } else {
            let a = if self.ui.hot(&row_key(p)) { 0.6 } else { 0.35 };
            ring(SECONDARY.opacity(a), 1.5, size - 1.5)
        };
        el.frame(16.0, 16.0)
    }

    fn usage(&self) -> El {
        let Some(u) = &self.p.usage else {
            return text("Checking usage…").font(SMALL).color(TERTIARY);
        };
        if let Some(err) = u.error.as_deref().filter(|e| !e.is_empty()) {
            if u.windows.is_empty() {
                return text(err).font(SMALL).color(SECONDARY).lines(1);
            }
        }
        // The card keeps to the two main limits; a model limit joins them
        // only when it is the one about to stop you.
        let shown = u.windows.iter().enumerate();
        let shown = shown.filter(|(i, w)| *i < 2 || w.used_percent >= 90.0);
        let rows = shown.map(|(_, w)| meter_row(self.kind, w).keyed(w.key.clone()));
        column(5.0, Align::Start, rows.collect())
    }

    // Tiles

    fn tiles(&self, size: f64) -> El {
        let (store, p, kind) = (self.store, self.p, self.kind);
        if self.busy() {
            let spin = if self.compact {
                mini_spinner()
            } else {
                spinner()
            };
            return spin.frame(size, size);
        }
        let mut out = Vec::new();
        if p.is_expired() {
            out.push(self.tile(
                Tile {
                    symbol: "arrow.clockwise",
                    tone: Tone::Tinted(CAUTION),
                    weight: Weight::Semibold,
                    help: "Sign in again".into(),
                },
                size,
                with!(store, p => move || store.renew_account(kind, &p)),
            ));
            out.push(self.tile(
                Tile {
                    symbol: "trash",
                    tone: Tone::Destructive,
                    weight: Weight::Medium,
                    help: "Remove account".into(),
                },
                size,
                with!(store, p => move || confirm_remove(&store, kind, &p)),
            ));
            out.push(self.more_tile(size));
            return row(3.0, Align::Center, out);
        }
        if !p.active {
            out.push(self.tile(
                Tile {
                    symbol: "checkmark",
                    tone: Tone::Tinted(kind.accent()),
                    weight: Weight::Bold,
                    help: format!("Switch to {}", p.label),
                },
                size,
                with!(store, p => move || {
                    let id = p.id.clone();
                    store.go(|s| s.use_account(kind, id, None));
                }),
            ));
        }
        if self.installed && kind == ProviderKind::Claude && p.desktop.is_none() {
            out.push(self.tile(
                Tile {
                    symbol: "person.badge.key",
                    tone: Tone::Neutral,
                    weight: Weight::Medium,
                    help: "Sign in to the Claude app".into(),
                },
                size,
                with!(store, p => move || store.claude_app_sign_in(Some(&p))),
            ));
        } else if self.installed && (kind != ProviderKind::Antigravity || p.active) {
            let running = p.desktop_running;
            out.push(self.tile(
                Tile {
                    symbol: if running {
                        "macwindow"
                    } else {
                        "arrow.up.forward.app"
                    },
                    tone: if running {
                        Tone::Tinted(kind.accent())
                    } else {
                        Tone::Neutral
                    },
                    weight: Weight::Medium,
                    help: if running {
                        format!("Show its {} window", kind.title())
                    } else {
                        format!("Open in {}", kind.title())
                    },
                },
                size,
                with!(store, p => move || {
                    let id = p.id.clone();
                    store.go(|s| s.focus_or_open(kind, id));
                }),
            ));
        }
        out.push(self.more_tile(size));
        row(3.0, Align::Center, out)
    }

    fn tile(&self, t: Tile, size: f64, action: impl Fn() + 'static) -> El {
        let key = format!("{}:{}", self.p.id, t.symbol);
        let (fg, bg) = t.tone.colors(self.ui.hot(&key));
        let big = size >= 25.0;
        let el = symbol(t.symbol, if big { 12.5 } else { 11.0 })
            .weight(t.weight)
            .color(fg)
            .frame(size, size)
            .background(bg, if big { 7.0 } else { 6.0 })
            .on_click(action)
            .help(t.help.clone())
            .label(t.help);
        self.ui.track(&key, el).keyed(t.symbol)
    }

    fn more_tile(&self, size: f64) -> El {
        let (store, p, kind) = (self.store, self.p, self.kind);
        let key = format!("{}:more", p.id);
        let (_, bg) = Tone::Neutral.colors(self.ui.hot(&key));
        let big = size >= 25.0;
        let menu = {
            let id = p.id.clone();
            with!(store, p => move || {
                let (s, id) = (store.clone(), id.clone());
                let details: Action = Rc::new(move || {
                    s.open_window(Some(Section::Account(kind, id.clone())));
                });
                let extras = Extras { details: Some(details), edit_label: None };
                account_menu(&store, kind, &p, extras)
            })
        };
        let el = symbol("ellipsis", 13.0)
            .color(MENU)
            // SwiftUI's menus keep room for an arrow.
            .pad(0.0, 0.0, 0.0, if size >= 25.0 { 6.0 } else { 3.0 })
            .frame(size, size)
            .background(bg, if big { 7.0 } else { 6.0 })
            .drop_menu(menu)
            .help("More actions")
            .label("More actions");
        self.ui.track(&key, el).keyed("more")
    }
}

struct Tile {
    symbol: &'static str,
    tone: Tone,
    weight: Weight,
    help: String,
}

enum Tone {
    Neutral,
    Tinted(Color),
    Destructive,
}

impl Tone {
    fn colors(&self, hot: bool) -> (Color, Color) {
        let pick = |a: f64, b: f64| if hot { a } else { b };
        match self {
            Tone::Neutral => (ink(pick(0.95, 0.7)), ink(pick(0.12, 0.055))),
            Tone::Tinted(c) => (*c, c.opacity(pick(0.26, 0.14))),
            Tone::Destructive if hot => (LIMIT, LIMIT.opacity(0.16)),
            Tone::Destructive => (ink(0.66), ink(0.055)),
        }
    }
}

/// The provider's color until a limit gets close.
fn meter_color(pct: f64, kind: ProviderKind) -> Color {
    if pct >= 75.0 {
        level(pct)
    } else {
        kind.accent()
    }
}

/// One usage window as a labeled bar: name, fill, percent, time to reset.
fn meter_row(kind: ProviderKind, w: &UsageWindow) -> El {
    let pct = fmt::percent(w.used_percent);
    let name = fmt::window_name(&w.label);
    let help = match w.resets_at {
        Some(at) => format!("{name}: {pct} used, resets {}", fmt::clock(at)),
        None => format!("{name}: {pct} used"),
    };
    let label_width = if kind == ProviderKind::Antigravity {
        46.0
    } else {
        40.0
    };
    row(
        8.0,
        Align::Center,
        vec![
            text(fmt::short_window(&w.label))
                .font(SMALL)
                .color(SECONDARY)
                .lines(1)
                .width(label_width, Align::Start),
            meter(
                w.used_percent / 100.0,
                ink(0.08),
                meter_color(w.used_percent, kind),
                5.0,
                4.0,
            ),
            text(pct)
                .font(SMALL_STRONG.digits())
                .color(level(w.used_percent))
                .width(36.0, Align::End),
            text(w.resets_at.map(fmt::until_short).unwrap_or_default())
                .font(SMALL.digits())
                .color(TERTIARY)
                .width(30.0, Align::End),
        ],
    )
    .help(help)
}

/// Up to two usage windows as small pills, for the compact list.
fn usage_pills(windows: &[UsageWindow]) -> El {
    let pill = |w: &UsageWindow| {
        let high = w.used_percent >= 75.0;
        let ink_or = |c: Color| if high { level(w.used_percent) } else { c };
        row(
            3.0,
            Align::Center,
            vec![
                text(fmt::short_window(&w.label))
                    .font(SMALL.digits())
                    .color(SECONDARY),
                text(fmt::percent(w.used_percent))
                    .font(font(11.0, Weight::Semibold).digits())
                    .color(ink_or(PRIMARY)),
            ],
        )
        .pad_xy(6.0, 2.0)
        .background(
            if high {
                ink_or(PRIMARY).opacity(0.14)
            } else {
                ink(0.06)
            },
            5.0,
        )
    };
    if windows.is_empty() {
        return empty();
    }
    row(
        4.0,
        Align::Center,
        windows.iter().take(2).map(pill).collect(),
    )
}
