//! Everything the app knows and does. Lives on the main thread; every change
//! ends in `changed()`, which redraws whatever is on screen.

use crate::client::{self, run, Failure, Reply, Stream};
use crate::defaults;
use crate::fmt::plural;
use crate::model::*;
use crate::rt::{self, Timer};
use crate::tokens::TokenStore;
use std::cell::{Cell, Ref, RefCell};
use std::future::Future;
use std::rc::Rc;

/// What the menu bar shows next to the dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarReadout {
    None,
    Peak,
    All,
    ActiveName,
}

impl BarReadout {
    pub const ALL: [(BarReadout, &'static str, &'static str); 4] = [
        (BarReadout::None, "none", "Dial only"),
        (BarReadout::Peak, "peak", "Highest usage"),
        (BarReadout::All, "all", "Usage per provider"),
        (BarReadout::ActiveName, "activeName", "Account in use"),
    ];
}

/// What the Dial window shows. `Provider` stands for that provider's active
/// (or first) account.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Provider(ProviderKind),
    Account(ProviderKind, String),
    Server(String),
    Remotes,
    Activity,
    Tokens,
}

impl Section {
    /// Turns `Provider` and `Remotes` into a row that exists.
    pub fn resolve(&self, st: &DialStatus) -> Section {
        match self {
            Section::Provider(kind) => {
                let first = |k: ProviderKind| {
                    let ps = st.provider(k)?;
                    let p = ps
                        .active_profile()
                        .filter(|_| k == *kind)
                        .or(ps.profiles.first())?;
                    Some(Section::Account(k, p.id.clone()))
                };
                first(*kind)
                    .or_else(|| st.visible_kinds().into_iter().find_map(first))
                    .unwrap_or(Section::Activity)
            }
            Section::Remotes => st
                .remotes
                .first()
                .map_or(Section::Activity, |r| Section::Server(r.name.clone())),
            Section::Account(kind, id) if st.profile(*kind, id).is_none() => {
                Section::Provider(*kind).resolve(st)
            }
            Section::Server(name) if st.remote(name).is_none() => Section::Activity,
            _ => self.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    id: u64,
    pub text: String,
    pub ok: bool,
}

/// A running sign-in, server setup or install, shown in a sheet.
pub struct Task {
    pub id: u64,
    pub title: String,
    pub subtitle: String,
    pub now: RefCell<TaskNow>,
    stream: RefCell<Option<Stream>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskNow {
    pub status: String,
    pub url: Option<String>,
    pub code: Option<String>,
    pub prompt: Option<String>,
    pub secret: bool,
    pub feedback: Option<String>,
    pub logs: Vec<String>,
    pub running: bool,
    pub succeeded: bool,
    pub error: Option<String>,
    pub asks_code: bool,
}

impl TaskNow {
    fn apply(&mut self, ev: StreamEvent) {
        let filled = |s: Option<String>| s.filter(|s| !s.is_empty());
        match ev.event.as_str() {
            "status" => {
                if let Some(m) = filled(ev.message) {
                    self.status = m;
                    self.feedback = None;
                }
            }
            "url" => self.url = filled(ev.url).or(self.url.take()),
            "code" => self.code = filled(ev.code).or(self.code.take()),
            "prompt" => {
                self.asks_code = true;
                self.prompt = filled(ev.text).or(self.prompt.take());
                self.secret = ev.secret;
                self.feedback = None;
            }
            "log" => {
                if let Some(t) = filled(ev.text) {
                    self.logs.push(t);
                    let extra = self.logs.len().saturating_sub(200);
                    self.logs.drain(..extra);
                }
            }
            "done" => {
                self.running = false;
                self.feedback = None;
                self.succeeded = ev.ok == Some(true);
                if self.succeeded {
                    self.status = ev.message.unwrap_or_else(|| "Done".into());
                } else {
                    self.error = Some(ev.error.unwrap_or_else(|| "Operation failed".into()));
                    self.status = "Failed".into();
                }
            }
            _ => {}
        }
    }

    /// The process ended without saying how it went.
    fn ended(&mut self, code: i32, cancelled: bool) {
        if !self.running {
            return;
        }
        self.running = false;
        self.feedback = None;
        if cancelled {
            self.error = Some("Cancelled".into());
            self.status = "Cancelled".into();
        } else if code == 0 {
            self.succeeded = true;
            self.status = "Done".into();
        } else {
            self.error = Some(format!("Exited with status {code}"));
            self.status = "Failed".into();
        }
    }
}

impl Task {
    pub fn cancel(&self) {
        if let Some(s) = self.stream.borrow().as_ref() {
            s.cancel();
        }
    }

    pub fn send(&self, value: &str) {
        let mut now = self.now.borrow_mut();
        let value = trim_reply(value, now.secret);
        if value.is_empty() {
            return;
        }
        if let Some(s) = self.stream.borrow().as_ref() {
            s.send_line(value);
        }
        let sent = if now.secret {
            "› sent password"
        } else {
            "› sent response"
        };
        now.logs.push(sent.into());
        now.feedback = Some("Sent. Waiting for confirmation…".into());
        now.secret = false;
    }
}

/// A password may start or end with spaces; a pasted code never does.
pub fn trim_reply(value: &str, secret: bool) -> &str {
    if secret {
        value.trim_matches(['\n', '\r'])
    } else {
        value.trim()
    }
}

/// What the app shell does on the store's behalf.
pub struct Hooks {
    pub close_popover: Box<dyn Fn()>,
    pub open_window: Box<dyn Fn(Option<Section>)>,
    pub open_settings: Box<dyn Fn()>,
    /// Brings one process to the front.
    pub activate: Box<dyn Fn(i32)>,
}

#[derive(Default)]
pub struct State {
    pub status: Option<Rc<DialStatus>>,
    pub loading: bool,
    /// `provider:id` of the account being switched or opened.
    pub busy: Option<String>,
    pub toast: Option<Toast>,
    pub last_error: Option<String>,
    pub task: Option<Rc<Task>>,
    pub remote_checks: Vec<RemoteCheck>,
    pub remotes_loading: bool,
    pub discovered: Vec<DiscoveredHost>,
    pub doctor: Option<DoctorReport>,
}

pub struct Store {
    state: RefCell<State>,
    pub tokens: Rc<TokenStore>,
    pub provider: Cell<ProviderKind>,
    section: RefCell<Section>,
    hooks: RefCell<Option<Hooks>>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    refresh_timer: RefCell<Option<Timer>>,
    keepalive_timer: RefCell<Option<Timer>>,
    generation: Cell<u64>,
    refreshes: Cell<u64>,
    picked_tab: Cell<bool>,
    ids: Cell<u64>,
}

pub fn account_ref(kind: ProviderKind, id: &str) -> String {
    format!("{}:{id}", kind.as_str())
}

impl Store {
    pub fn new() -> Rc<Store> {
        let store = Rc::new(Store {
            state: RefCell::default(),
            tokens: TokenStore::new(),
            provider: Cell::new(ProviderKind::Claude),
            section: RefCell::new(Section::Provider(ProviderKind::Claude)),
            hooks: RefCell::new(None),
            listeners: RefCell::default(),
            refresh_timer: RefCell::default(),
            keepalive_timer: RefCell::default(),
            generation: Cell::new(0),
            refreshes: Cell::new(0),
            picked_tab: Cell::new(false),
            ids: Cell::new(0),
        });
        let (a, b) = (Rc::downgrade(&store), Rc::downgrade(&store));
        store.tokens.connect_ui(
            move || {
                if let Some(s) = a.upgrade() {
                    s.changed();
                }
            },
            move |text, ok| {
                if let Some(s) = b.upgrade() {
                    s.show_toast(text, ok);
                }
            },
        );
        store
    }

    pub fn set_hooks(&self, hooks: Hooks) {
        *self.hooks.borrow_mut() = Some(hooks);
    }

    fn hook(&self, f: impl FnOnce(&Hooks)) {
        if let Some(h) = self.hooks.borrow().as_ref() {
            f(h);
        }
    }

    pub fn on_change(&self, f: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    pub fn changed(&self) {
        let all = self.listeners.borrow().clone();
        for f in all {
            f();
        }
    }

    pub fn state(&self) -> Ref<'_, State> {
        self.state.borrow()
    }

    fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.borrow_mut());
        self.changed();
    }

    /// Runs one of the async actions below.
    pub fn go<F: Future<Output = ()> + 'static>(self: &Rc<Self>, f: impl FnOnce(Rc<Store>) -> F) {
        rt::spawn(f(self.clone()));
    }

    pub fn status(&self) -> Option<Rc<DialStatus>> {
        self.state.borrow().status.clone()
    }

    pub fn config(&self) -> DialConfig {
        self.status().map(|s| s.config.clone()).unwrap_or_default()
    }

    pub fn section(&self) -> Section {
        self.section.borrow().clone()
    }

    pub fn set_section(&self, s: Section) {
        *self.section.borrow_mut() = s;
        self.changed();
    }

    pub fn select_provider(&self, kind: ProviderKind) {
        self.provider.set(kind);
        self.changed();
    }

    pub fn is_busy(&self, kind: ProviderKind, id: &str) -> bool {
        self.state.borrow().busy.as_deref() == Some(account_ref(kind, id).as_str())
    }

    pub fn close_popover(&self) {
        self.hook(|h| (h.close_popover)());
    }

    pub fn open_window(&self, section: Option<Section>) {
        self.hook(|h| (h.open_window)(section));
    }

    pub fn open_settings(&self) {
        self.hook(|h| (h.open_settings)());
    }

    // Preferences

    pub fn compact(&self) -> bool {
        defaults::flag("compactMode").unwrap_or(false)
    }

    pub fn toggle_compact(&self) {
        defaults::set_flag("compactMode", !self.compact());
        self.changed();
    }

    pub fn refresh_minutes(&self) -> i64 {
        defaults::number("refreshMinutes").unwrap_or(5)
    }

    pub fn set_refresh_minutes(self: &Rc<Self>, n: i64) {
        defaults::set_number("refreshMinutes", n);
        self.schedule();
        self.changed();
    }

    pub fn bar_readout(&self) -> BarReadout {
        let raw = defaults::string("barReadout").unwrap_or_default();
        BarReadout::ALL
            .iter()
            .find(|r| r.1 == raw)
            .map_or(BarReadout::None, |r| r.0)
    }

    pub fn set_bar_readout(&self, raw: &str) {
        defaults::set_string("barReadout", raw);
        self.changed();
    }

    // Lifecycle

    /// Login files that change when an account is switched outside Dial.
    pub fn watched_paths() -> Vec<String> {
        let home = client::home();
        let env = |k: &str| std::env::var(k).ok();
        vec![
            format!(
                "{}/auth.json",
                env("CODEX_HOME").unwrap_or(format!("{home}/.codex"))
            ),
            format!(
                "{}/config.json",
                env("DIAL_CLAUDE_DESKTOP_DATA")
                    .unwrap_or(format!("{home}/Library/Application Support/Claude"))
            ),
            format!(
                "{}/antigravity-unified-session",
                env("DIAL_GEMINI_DIR").unwrap_or(format!("{home}/.gemini"))
            ),
            format!("{}/.claude.json", env("CLAUDE_CONFIG_DIR").unwrap_or(home)),
        ]
    }

    pub fn start(self: &Rc<Self>) {
        self.go(|s| async move {
            s.load(false).await;
            s.load(true).await;
            // Catch up on logins shortly after launch, in case the Mac slept.
            rt::sleep(4.0).await;
            s.keep_alive(true).await;
        });
        self.schedule();
        self.schedule_keep_alive();
        self.tokens.start_background();
    }

    pub fn logins_changed_outside(self: &Rc<Self>) {
        self.go(|s| async move {
            let _ = run(["follow", "--json"]).timeout(60).output().await;
            s.load(false).await;
        });
    }

    pub fn woke_up(self: &Rc<Self>) {
        self.go(|s| async move {
            s.keep_alive(true).await;
            s.load(true).await;
        });
    }

    fn schedule(self: &Rc<Self>) {
        let secs = (self.refresh_minutes().max(1) * 60) as f64;
        let me = Rc::downgrade(self);
        *self.refresh_timer.borrow_mut() = Some(Timer::every(secs, secs * 0.2, move || {
            if let Some(s) = me.upgrade() {
                s.go(|s| async move { s.load(true).await });
            }
        }));
    }

    fn schedule_keep_alive(self: &Rc<Self>) {
        let hours = self.config().keepalive_hours.max(1);
        let me = Rc::downgrade(self);
        *self.keepalive_timer.borrow_mut() =
            Some(Timer::every((hours * 3600) as f64, 600.0, move || {
                if let Some(s) = me.upgrade() {
                    s.go(|s| async move { s.keep_alive(true).await });
                }
            }));
    }

    // Loading

    pub async fn load(self: &Rc<Self>, refresh: bool) {
        self.load_with(refresh, false).await;
    }

    /// Asks every provider again, however fresh the numbers are.
    pub async fn load_forced(self: &Rc<Self>) {
        self.load_with(true, true).await;
    }

    /// A reply is dropped once a newer load has started, so a slow refresh
    /// never paints over what a switch just changed.
    async fn load_with(self: &Rc<Self>, refresh: bool, force: bool) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let refreshing = refresh.then(|| {
            self.refreshes.set(self.refreshes.get() + 1);
            self.refreshes.get()
        });
        if refresh {
            self.set(|s| s.loading = true);
        }
        let mut args = vec!["status", "--json"];
        if force {
            args.push("--force");
        } else if refresh {
            args.push("--refresh");
        }
        let reply: Reply<DialStatus> = run(args).json().await;
        if refreshing == Some(self.refreshes.get()) {
            self.state.borrow_mut().loading = false;
        }
        if generation == self.generation.get() {
            match reply {
                Ok(st) => {
                    self.pick_first_tab(&st);
                    let mut s = self.state.borrow_mut();
                    s.status = Some(Rc::new(st));
                    s.last_error = None;
                }
                Err(e) => {
                    let mut s = self.state.borrow_mut();
                    if s.status.is_none() {
                        s.last_error = Some(e.0);
                    }
                }
            }
        }
        self.changed();
    }

    /// Opens on the first provider that has something to show.
    fn pick_first_tab(&self, st: &DialStatus) {
        if self.picked_tab.replace(true) {
            return;
        }
        let first = st
            .providers
            .iter()
            .find(|p| !p.profiles.is_empty() || p.live_state == "unsaved")
            .and_then(|p| ProviderKind::parse(&p.provider));
        if let Some(kind) = first {
            self.provider.set(kind);
            // A page asked for before the first load (Tokens, Activity) stays.
            if matches!(self.section(), Section::Provider(_)) {
                *self.section.borrow_mut() = Section::Provider(kind);
            }
        }
    }

    /// Shows how an action went, then reads the new state.
    async fn finish(self: &Rc<Self>, r: Reply<(String, bool)>, refresh: bool) {
        match r {
            Ok((text, ok)) => self.show_toast(&text, ok),
            Err(e) => self.show_toast(&e.0, false),
        }
        self.load(refresh).await;
    }

    async fn while_busy<T>(self: &Rc<Self>, what: String, work: impl Future<Output = T>) -> T {
        self.set(|s| s.busy = Some(what));
        work.await
    }

    fn idle(&self) {
        self.set(|s| s.busy = None);
    }

    // Switching and desktop windows

    pub async fn use_account(
        self: Rc<Self>,
        kind: ProviderKind,
        id: String,
        flags: Option<Vec<&'static str>>,
    ) {
        let flags = flags.unwrap_or_else(|| match kind {
            ProviderKind::Claude => vec![match self.config().claude_click_action.as_deref() {
                Some("cli_only") => "--cli",
                Some("cli_and_show") => "--show",
                _ => "--focus",
            }],
            _ => vec![],
        });
        let account = account_ref(kind, &id);
        let args = ["use", &account, "--json"]
            .into_iter()
            .chain(flags)
            .map(String::from)
            .collect::<Vec<_>>();
        let r = self
            .while_busy(account, run(args).timeout(120).json::<UseResult>())
            .await
            .map(|r| switch_message(&r));
        self.finish(r, false).await;
        self.idle();
        self.go(|s| async move { s.load(true).await });
    }

    pub async fn use_best(self: Rc<Self>, kind: ProviderKind) {
        let mut args = vec!["best", kind.as_str(), "--json"];
        if kind == ProviderKind::Claude {
            args.push("--focus");
        }
        let r = self
            .while_busy(
                account_ref(kind, "__best__"),
                run(args).timeout(120).json::<UseResult>(),
            )
            .await
            .map(|r| {
                if r.ok {
                    (format!("Switched to {}", r.label), true)
                } else {
                    (r.cli, false)
                }
            });
        self.finish(r, false).await;
        self.idle();
    }

    pub async fn reload_antigravity(self: Rc<Self>) {
        let r = self
            .while_busy(
                "antigravity:__reload__".into(),
                run(["reload", "antigravity", "--json"])
                    .timeout(60)
                    .json::<SimpleResult>(),
            )
            .await
            .map(|r| {
                (
                    said(&r, "Reloaded Antigravity".into(), "Reload failed"),
                    r.ok,
                )
            });
        self.finish(r, false).await;
        self.idle();
    }

    /// Brings the account's desktop window forward, opening it if needed.
    pub async fn focus_or_open(self: Rc<Self>, kind: ProviderKind, id: String) {
        let account = account_ref(kind, &id);
        self.set(|s| s.busy = Some(account.clone()));
        let r = self.show_window(&account).await;
        match r {
            Ok(Some(problem)) => self.show_toast(&problem, false),
            Ok(None) => {}
            Err(e) => self.show_toast(&e.0, false),
        }
        self.load(false).await;
        self.idle();
    }

    async fn show_window(&self, account: &str) -> Reply<Option<String>> {
        let w: WhereResult = run(["desktop", "where", account, "--json"]).json().await?;
        if let (true, Some(pid)) = (w.running, w.pid) {
            self.close_popover();
            self.hook(|h| (h.activate)(pid));
            return Ok(None);
        }
        let r: SimpleResult = run(["desktop", "show", account, "--json"])
            .timeout(60)
            .json()
            .await?;
        if r.ok {
            self.close_popover();
            return Ok(None);
        }
        Ok(Some(
            r.message.unwrap_or_else(|| "Could not open window".into()),
        ))
    }

    pub async fn close_window(self: Rc<Self>, kind: ProviderKind, id: String, label: String) {
        let account = account_ref(kind, &id);
        let cmd = run(["desktop", "close", &account, "--json"]).timeout(45);
        let r = self
            .while_busy(account, cmd.json::<SimpleResult>())
            .await
            .map(|r| {
                (
                    said(&r, format!("Closed {label}"), "Couldn't close the window"),
                    r.ok,
                )
            });
        self.finish(r, false).await;
        self.idle();
    }

    pub fn open_terminal(&self, kind: ProviderKind, id: &str) {
        let preferred = self
            .config()
            .preferred_terminal
            .unwrap_or_else(|| "Terminal".into());
        self.close_popover();
        crate::terminal::open_session(
            &["run".into(), account_ref(kind, id)],
            &format!("{}-{id}", kind.as_str()),
            &preferred,
        );
    }

    // Accounts

    pub async fn import_logins(self: Rc<Self>) {
        let r = run(["import", "--json"]).output().await.map(|data| {
            let items: Vec<serde_json::Value> = serde_json::from_slice(&data).unwrap_or_default();
            let n = items.iter().filter(|i| i["created"] == true).count();
            let text = match n {
                0 => "Current logins are already saved".into(),
                n => format!("Saved {n} login{}", plural(n)),
            };
            (text, true)
        });
        self.finish(r, true).await;
    }

    pub async fn edit_account(self: Rc<Self>, kind: ProviderKind, id: String, edit: Edit) {
        let mut args = vec!["edit".to_string(), account_ref(kind, &id), "--json".into()];
        for (flag, v) in [
            ("--label", edit.label),
            ("--note", edit.note),
            ("--color", edit.color),
        ] {
            if let Some(v) = v {
                args.extend([flag.to_string(), v]);
            }
        }
        if let Some(pin) = edit.pin {
            args.push(if pin { "--pin" } else { "--unpin" }.into());
        }
        if let Err(e) = run(args).output().await {
            self.show_toast(&e.0, false);
        }
        self.load(false).await;
    }

    pub async fn set_cooldown(self: Rc<Self>, kind: ProviderKind, id: String, value: &'static str) {
        let r = run(["cooldown", &account_ref(kind, &id), value, "--json"])
            .output()
            .await
            .map(|_| {
                (
                    if value == "clear" {
                        "Resumed"
                    } else {
                        "Paused"
                    }
                    .into(),
                    true,
                )
            });
        self.finish(r, false).await;
    }

    pub async fn remove_account(self: Rc<Self>, kind: ProviderKind, id: String, label: String) {
        let r = run(["rm", &account_ref(kind, &id), "-y", "--json"])
            .output()
            .await
            .map(|_| (format!("Removed {label}"), true));
        self.finish(r, false).await;
    }

    pub async fn remove_expired(self: Rc<Self>) {
        let r = run(["prune", "--json", "--all"])
            .output()
            .await
            .map(|data| {
                let text = match count(&data, "pruned") {
                    0 => "No expired accounts".into(),
                    n => format!("Removed {n} expired account{}", plural(n)),
                };
                (text, true)
            });
        self.finish(r, false).await;
    }

    pub async fn keep_alive(self: &Rc<Self>, silent: bool) {
        match run(["keepalive", "--json"]).timeout(180).output().await {
            Ok(data) => {
                if !silent {
                    let (fresh, gone) = (count(&data, "refreshed"), count(&data, "pruned"));
                    let mut parts = Vec::new();
                    if fresh > 0 {
                        parts.push(format!("Refreshed {fresh} login{}", plural(fresh)));
                    }
                    if gone > 0 {
                        parts.push(format!("removed {gone} expired"));
                    }
                    let text = if parts.is_empty() {
                        "All logins are fresh".into()
                    } else {
                        parts.join(", ")
                    };
                    self.show_toast(&text, true);
                }
                self.load(false).await;
            }
            Err(e) if !silent => self.show_toast(&e.0, false),
            Err(_) => {}
        }
    }

    pub fn set_config(self: &Rc<Self>, key: &'static str, value: String) {
        self.go(|s| async move {
            match run(["config", key, &value, "--json"]).output().await {
                Ok(_) => {
                    s.load(false).await;
                    if key == "keepalive_hours" {
                        s.schedule_keep_alive();
                    }
                }
                Err(e) => {
                    s.show_toast(&e.0, false);
                    s.changed();
                }
            }
        });
    }

    // Servers and checks

    pub async fn refresh_remotes(self: &Rc<Self>) {
        self.set(|s| s.remotes_loading = true);
        let (checks, hosts) = rt::join(
            run(["remote", "status", "--json"])
                .timeout(45)
                .json::<Option<Vec<RemoteCheck>>>(),
            run(["remote", "discover", "--json"])
                .timeout(10)
                .json::<Option<Vec<DiscoveredHost>>>(),
        )
        .await;
        self.set(|s| {
            s.remotes_loading = false;
            if let Ok(c) = checks {
                s.remote_checks = c.unwrap_or_default();
            }
            if let Ok(h) = hosts {
                s.discovered = h.unwrap_or_default();
            }
        });
    }

    async fn finish_remote(self: &Rc<Self>, r: Reply<(String, bool)>, reload: bool) {
        match r {
            Ok((text, ok)) => self.show_toast(&text, ok),
            Err(e) => self.show_toast(&e.0, false),
        }
        if reload {
            self.load(false).await;
        }
        self.refresh_remotes().await;
    }

    pub async fn add_remote(self: &Rc<Self>, r: NewRemote) -> bool {
        let mut args = vec![
            "remote".to_string(),
            "add".into(),
            r.name.clone(),
            r.ssh,
            "--json".into(),
        ];
        if !r.auto {
            args.push("--manual".into());
        }
        if !r.providers.is_empty() {
            args.extend(["--providers".into(), r.providers.join(",")]);
        }
        if !r.dial_path.is_empty() {
            args.extend(["--dial".into(), r.dial_path]);
        }
        match run(args).timeout(30).output().await {
            Ok(_) => {
                self.finish_remote(Ok((format!("Added {}", r.name), true)), true)
                    .await;
                true
            }
            Err(e) => {
                self.show_toast(&e.0, false);
                false
            }
        }
    }

    pub async fn remove_remote(self: Rc<Self>, name: String) {
        match run(["remote", "rm", &name, "--json"]).output().await {
            Ok(_) => {
                self.finish_remote(Ok((format!("Removed {name}"), true)), true)
                    .await
            }
            Err(e) => self.show_toast(&e.0, false),
        }
    }

    pub async fn sync_remote(self: Rc<Self>, name: String) {
        let r = run(["remote", "sync", "--json", &name])
            .timeout(60)
            .output()
            .await
            .map(|_| (format!("Synced {name}"), true));
        self.finish_remote(r, true).await;
    }

    pub async fn remote_use(self: Rc<Self>, server: String, kind: ProviderKind, id: String) {
        let r = run(["remote", "use", &server, &account_ref(kind, &id), "--json"])
            .timeout(45)
            .json::<SyncResult>()
            .await
            .map(|r| match (r.ok, r.message) {
                (true, m) => (format!("{server} now uses {}", m.unwrap_or(id)), true),
                (false, m) => (
                    m.unwrap_or_else(|| format!("Couldn't switch {server}")),
                    false,
                ),
            });
        self.finish_remote(r, true).await;
    }

    pub async fn remote_share(self: Rc<Self>, server: String, kind: ProviderKind, id: String) {
        let r = run([
            "remote",
            "seed",
            &server,
            &account_ref(kind, &id),
            "--share",
            "--json",
        ])
        .timeout(45)
        .output()
        .await
        .map(|_| (format!("Shared login with {server}"), true));
        self.finish_remote(r, false).await;
    }

    pub async fn remote_remove_account(
        self: Rc<Self>,
        server: String,
        kind: ProviderKind,
        key: String,
    ) {
        let r = run([
            "remote",
            "rm-account",
            &server,
            kind.as_str(),
            &key,
            "--json",
        ])
        .timeout(30)
        .output()
        .await
        .map(|_| (format!("Removed from {server}"), true));
        self.finish_remote(r, false).await;
    }

    pub async fn refresh_doctor(self: Rc<Self>, servers_too: bool) {
        let mut args = vec!["doctor", "--json"];
        if !servers_too {
            args.push("--local");
        }
        let report = run(args).timeout(30).json().await.ok();
        self.set(|s| s.doctor = report);
    }

    // Sign-ins and installs, driven from a sheet

    fn launch(
        self: &Rc<Self>,
        title: String,
        subtitle: String,
        kind: Option<ProviderKind>,
        args: Vec<String>,
        asks_code: bool,
        then: Then,
    ) {
        self.ids.set(self.ids.get() + 1);
        let task = Rc::new(Task {
            id: self.ids.get(),
            title,
            subtitle,
            now: RefCell::new(TaskNow {
                status: "Starting…".into(),
                url: None,
                code: None,
                prompt: None,
                secret: false,
                feedback: None,
                logs: vec![],
                running: true,
                succeeded: false,
                error: None,
                asks_code,
            }),
            stream: RefCell::new(None),
        });
        self.close_popover();
        self.open_window(kind.map(Section::Provider));
        // A beat for a new window, or a closing sheet, to settle first.
        let (me, shown) = (self.clone(), task.clone());
        rt::after(0.12, move || me.set(|s| s.task = Some(shown)));

        let (me, t) = (self.clone(), task.clone());
        let on_event = move |ev| {
            t.now.borrow_mut().apply(ev);
            me.changed();
        };
        let (me, t) = (self.clone(), task.clone());
        let on_exit = move |code, cancelled| {
            t.now.borrow_mut().ended(code, cancelled);
            me.changed();
            if t.now.borrow().succeeded {
                if then == Then::RefreshServers {
                    me.go(|s| async move { s.refresh_remotes().await });
                }
                me.go(|s| async move { s.load(true).await });
            }
        };
        *task.stream.borrow_mut() = client::stream(args, on_event, on_exit);
    }

    pub fn dismiss_task(&self) {
        self.set(|s| s.task = None);
    }

    pub fn add_account(
        self: &Rc<Self>,
        kind: ProviderKind,
        label: &str,
        device: bool,
        no_browser: bool,
    ) {
        let mut args = vec!["add".to_string(), kind.as_str().into()];
        if !label.is_empty() {
            args.extend(["--label".into(), label.into()]);
        }
        if device {
            args.push("--device".into());
        }
        if no_browser {
            args.push("--no-browser".into());
        }
        self.launch(
            format!("Add {} Account", kind.title()),
            "Your current login stays as it is.".into(),
            Some(kind),
            args,
            true,
            Then::Nothing,
        );
    }

    pub fn renew_account(self: &Rc<Self>, kind: ProviderKind, p: &ProfileStatus) {
        self.launch(
            format!("Renew {}", p.label),
            format!("Sign in as {}.", p.email.as_deref().unwrap_or(&p.label)),
            Some(kind),
            vec!["login".into(), account_ref(kind, &p.id)],
            true,
            Then::Nothing,
        );
    }

    pub fn claude_app_sign_in(self: &Rc<Self>, p: Option<&ProfileStatus>) {
        let (title, args) = match p {
            Some(p) => (
                format!("Sign In {} to Claude", p.label),
                vec![
                    "desktop".to_string(),
                    "login".into(),
                    account_ref(ProviderKind::Claude, &p.id),
                ],
            ),
            None => (
                "Add Claude App Sign-In".into(),
                vec!["desktop".into(), "add".into(), "claude".into()],
            ),
        };
        self.launch(
            title,
            "Claude windows close briefly and reopen when you're done.".into(),
            Some(ProviderKind::Claude),
            args,
            false,
            Then::Nothing,
        );
    }

    pub fn seed_remote(self: &Rc<Self>, server: &str, account: String, name: &str) {
        self.launch(
            format!("Set Up {name} on {server}"),
            "The server gets its own login, so it never signs your Mac out.".into(),
            None,
            vec!["remote".into(), "seed".into(), server.into(), account],
            true,
            Then::RefreshServers,
        );
    }

    pub fn seed_all(self: &Rc<Self>, server: &str) {
        self.launch(
            format!("Set Up Accounts on {server}"),
            "Each missing or expired account signs in once in your browser.".into(),
            None,
            vec![
                "remote".into(),
                "seed".into(),
                server.into(),
                "--all".into(),
            ],
            true,
            Then::RefreshServers,
        );
    }

    pub fn install_remote(self: &Rc<Self>, server: &str) {
        self.launch(
            format!("Install Dial on {server}"),
            "Installs the latest dial over SSH and keeps logins fresh every 3 hours.".into(),
            None,
            vec!["remote".into(), "install".into(), server.into()],
            false,
            Then::RefreshServers,
        );
    }

    // Toasts

    pub fn show_toast(self: &Rc<Self>, text: &str, ok: bool) {
        self.ids.set(self.ids.get() + 1);
        let id = self.ids.get();
        self.set(|s| {
            s.toast = Some(Toast {
                id,
                text: text.into(),
                ok,
            })
        });
        let me = Rc::downgrade(self);
        rt::after(if ok { 3.5 } else { 8.0 }, move || {
            if let Some(s) = me.upgrade() {
                if s.state.borrow().toast.as_ref().is_some_and(|t| t.id == id) {
                    s.dismiss_toast();
                }
            }
        });
    }

    pub fn dismiss_toast(&self) {
        self.set(|s| s.toast = None);
    }
}

#[derive(PartialEq)]
enum Then {
    Nothing,
    RefreshServers,
}

/// Changes to one account; `None` leaves a field alone.
#[derive(Default)]
pub struct Edit {
    pub label: Option<String>,
    pub note: Option<String>,
    pub color: Option<String>,
    pub pin: Option<bool>,
}

pub struct NewRemote {
    pub name: String,
    pub ssh: String,
    /// Empty means all of them.
    pub providers: Vec<&'static str>,
    pub auto: bool,
    pub dial_path: String,
}

fn said(r: &SimpleResult, done: String, failed: &str) -> String {
    if r.ok {
        done
    } else {
        r.message.clone().unwrap_or_else(|| failed.into())
    }
}

fn count(data: &[u8], key: &str) -> usize {
    serde_json::from_slice::<serde_json::Value>(data)
        .ok()
        .and_then(|v| v[key].as_array().map(Vec::len))
        .unwrap_or(0)
}

fn switch_message(r: &UseResult) -> (String, bool) {
    let mut text = format!("Switched to {}", r.label);
    let mut ok = r.ok;
    let fine = |s: &str| s.is_empty() || s.starts_with("ok") || s.starts_with("skipped");
    if r.cli != "ok" && r.cli != "skipped" {
        (text, ok) = (r.cli.clone(), false);
    } else if r.pending_reload {
        text += ". Reload Antigravity to finish.";
    } else if !fine(&r.desktop) {
        text += &format!(". {}", r.desktop);
        ok = false;
    }
    if let Some(bad) = r.remotes.iter().find(|s| !s.ok) {
        text += &format!(". {}", bad.message.as_ref().unwrap_or(&bad.remote));
        ok = false;
    }
    if let Some(w) = r.warnings.first() {
        text += &format!(". {w}");
    }
    (text, ok)
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(v: serde_json::Value) -> (String, bool) {
        let mut base =
            serde_json::json!({"ok": true, "label": "Work", "cli": "ok", "desktop": "ok"});
        base.as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        switch_message(&serde_json::from_value(base).unwrap())
    }

    #[test]
    fn switch_messages() {
        let j = |v| used(v);
        assert_eq!(j(serde_json::json!({})), ("Switched to Work".into(), true));
        assert_eq!(
            j(serde_json::json!({"cli": "boom"})),
            ("boom".into(), false)
        );
        assert_eq!(
            j(serde_json::json!({"pending_reload": true})),
            (
                "Switched to Work. Reload Antigravity to finish.".into(),
                true
            )
        );
        assert_eq!(
            j(serde_json::json!({"desktop": "Codex is busy", "warnings": ["careful"]})),
            ("Switched to Work. Codex is busy. careful".into(), false)
        );
        assert_eq!(
            j(serde_json::json!({"remotes": [{"remote": "vps", "ok": false}]})),
            ("Switched to Work. vps".into(), false)
        );
    }

    #[test]
    fn task_follows_its_events() {
        let mut t = TaskNow {
            status: "Starting…".into(),
            url: None,
            code: None,
            prompt: None,
            secret: false,
            feedback: None,
            logs: vec![],
            running: true,
            succeeded: false,
            error: None,
            asks_code: false,
        };
        let ev = |j: serde_json::Value| serde_json::from_value::<StreamEvent>(j).unwrap();
        t.apply(ev(
            serde_json::json!({"event": "prompt", "text": "Password", "secret": true}),
        ));
        assert!(t.asks_code && t.secret);
        for i in 0..250 {
            t.apply(ev(
                serde_json::json!({"event": "log", "text": format!("{i}")}),
            ));
        }
        assert_eq!((t.logs.len(), t.logs[0].as_str()), (200, "50"));
        t.apply(ev(
            serde_json::json!({"event": "done", "ok": false, "error": "no"}),
        ));
        t.ended(0, false);
        assert_eq!(
            (t.running, t.succeeded, t.error.as_deref()),
            (false, false, Some("no"))
        );
    }

    #[test]
    fn replies_keep_password_spaces() {
        assert_eq!(trim_reply(" a b \n", true), " a b ");
        assert_eq!(trim_reply(" a b \n", false), "a b");
    }
}
