//! Loads the token dashboard and runs token commands. The live refresh runs
//! only while the dashboard is on screen; in the background a low-priority
//! sync about every half hour keeps the history complete.

use super::{Dashboard, Settings};
use crate::client::{self, run, Failure, Reply, Run, Stream};
use crate::defaults;
use crate::model::Stamp;
use crate::rt::{self, Timer};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const LIVE_SECS: f64 = 20.0;
const SYNC_SECS: f64 = 15.0 * 60.0;
pub const BACKGROUND_SECS: f64 = 30.0 * 60.0;
/// How long a closed dashboard stays in memory.
const KEEP_AFTER_CLOSE: f64 = 180.0;

const BACKGROUND_KEY: &str = "tokens.background";
const LAST_SYNC_KEY: &str = "tokens.lastSync";

type Changed = Box<dyn Fn()>;
type Toast = Box<dyn Fn(&str, bool)>;

pub struct TokenStore {
    dashboard: RefCell<Option<Rc<Dashboard>>>,
    settings: RefCell<Option<Rc<Settings>>>,
    /// What a running sync is doing.
    syncing: RefCell<Option<String>>,
    sync: RefCell<Option<Stream>>,
    last_error: RefCell<Option<String>>,
    updated_at: Cell<Option<Stamp>>,
    last_checked: Cell<Option<Stamp>>,
    background_running: Cell<bool>,
    visible: Cell<bool>,
    on_screen: Cell<bool>,
    /// Counts openings and closings, so a delayed release can tell it is stale.
    visits: Cell<u64>,
    generation: Cell<u64>,
    timer: RefCell<Option<Timer>>,
    scheduler: RefCell<Option<Scheduler>>,
    ui: RefCell<Option<(Changed, Toast)>>,
}

pub enum PlanChange {
    Save {
        name: String,
        price: f64,
        currency: String,
        since: Option<String>,
        until: Option<String>,
    },
    NoPlan,
    Detected,
}

impl TokenStore {
    pub fn new() -> Rc<TokenStore> {
        Rc::new(TokenStore {
            dashboard: RefCell::default(),
            settings: RefCell::default(),
            syncing: RefCell::default(),
            sync: RefCell::default(),
            last_error: RefCell::default(),
            updated_at: Cell::default(),
            last_checked: Cell::new(defaults::stamp(LAST_SYNC_KEY).map(Stamp)),
            background_running: Cell::default(),
            visible: Cell::default(),
            on_screen: Cell::new(true),
            visits: Cell::default(),
            generation: Cell::default(),
            timer: RefCell::default(),
            scheduler: RefCell::default(),
            ui: RefCell::default(),
        })
    }

    pub fn connect_ui(&self, changed: impl Fn() + 'static, toast: impl Fn(&str, bool) + 'static) {
        *self.ui.borrow_mut() = Some((Box::new(changed), Box::new(toast)));
    }

    fn changed(&self) {
        if let Some(ui) = self.ui.borrow().as_ref() {
            (ui.0)();
        }
    }

    fn toast(&self, text: &str, ok: bool) {
        if let Some(ui) = self.ui.borrow().as_ref() {
            (ui.1)(text, ok);
        }
    }

    pub fn dashboard(&self) -> Option<Rc<Dashboard>> {
        self.dashboard.borrow().clone()
    }

    pub fn settings(&self) -> Option<Rc<Settings>> {
        self.settings.borrow().clone()
    }

    pub fn sync_text(&self) -> Option<String> {
        self.syncing.borrow().clone()
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.borrow().clone()
    }

    /// When logs, servers and APIs were last read, across launches.
    pub fn last_checked(&self) -> Option<Stamp> {
        self.last_checked.get()
    }

    /// Runs one of the async commands below.
    fn go<F: std::future::Future<Output = ()> + 'static>(
        self: &Rc<Self>,
        f: impl FnOnce(Rc<TokenStore>) -> F,
    ) {
        rt::spawn(f(self.clone()));
    }

    // On screen or not

    pub fn appear(self: &Rc<Self>) {
        if self.visible.replace(true) {
            return;
        }
        self.visits.set(self.visits.get() + 1);
        self.go(|t| async move {
            if t.dashboard().is_none() {
                t.load(true).await;
            }
            if t.is_stale(SYNC_SECS) {
                t.start_sync(false, true);
            } else {
                t.load(false).await;
            }
        });
        let me = Rc::downgrade(self);
        *self.timer.borrow_mut() = Some(Timer::every(LIVE_SECS, 5.0, move || {
            if let Some(t) = me.upgrade() {
                t.tick();
            }
        }));
    }

    pub fn disappear(self: &Rc<Self>) {
        if !self.visible.replace(false) {
            return;
        }
        self.visits.set(self.visits.get() + 1);
        *self.timer.borrow_mut() = None;
        // Reopening reads it back from the index in about a tenth of a second.
        let (me, visit) = (Rc::downgrade(self), self.visits.get());
        rt::after(KEEP_AFTER_CLOSE, move || {
            if let Some(t) = me.upgrade().filter(|t| t.visits.get() == visit) {
                *t.dashboard.borrow_mut() = None;
                t.updated_at.set(None);
            }
        });
    }

    /// Off screen means minimized, covered, on another Space or asleep.
    pub fn set_on_screen(self: &Rc<Self>, on: bool) {
        let was = self.on_screen.replace(on);
        // Back after missing a refresh: catch up now.
        if on
            && !was
            && self
                .updated_at
                .get()
                .is_some_and(|at| -at.from_now() > LIVE_SECS)
        {
            self.tick();
        }
    }

    fn tick(self: &Rc<Self>) {
        if !self.visible.get() || !self.on_screen.get() || self.is_working() {
            return;
        }
        if self.is_stale(SYNC_SECS) {
            self.start_sync(false, true);
        } else {
            self.go(|t| async move { t.load(false).await });
        }
    }

    fn is_working(&self) -> bool {
        self.syncing.borrow().is_some() || self.background_running.get()
    }

    fn is_stale(&self, age: f64) -> bool {
        self.last_checked
            .get()
            .is_none_or(|at| -at.from_now() > age)
    }

    fn mark_checked(&self) {
        let now = Stamp::now();
        self.last_checked.set(Some(now));
        defaults::set_stamp(LAST_SYNC_KEY, now.0);
    }

    // Background tracking

    pub fn background_on(&self) -> bool {
        defaults::flag(BACKGROUND_KEY).unwrap_or(true)
    }

    pub fn set_background(self: &Rc<Self>, on: bool) {
        defaults::set_flag(BACKGROUND_KEY, on);
        self.start_background();
        self.changed();
    }

    /// Reads new logs, servers and connected APIs about every half hour while
    /// Dial runs, window or not. macOS picks the moment and holds the work
    /// back on low battery, under thermal pressure or heavy use.
    pub fn start_background(self: &Rc<Self>) {
        *self.scheduler.borrow_mut() = None;
        if !self.background_on() {
            return;
        }
        let me = Rc::downgrade(self);
        *self.scheduler.borrow_mut() =
            Some(Scheduler::every(BACKGROUND_SECS, move |done| {
                match me.upgrade() {
                    Some(t) => t.go(|t| async move {
                        t.background_sync().await;
                        done();
                    }),
                    None => done(),
                }
            }));
        // Catch up shortly after launch if the Mac was off.
        if self.is_stale(BACKGROUND_SECS) {
            self.go(|t| async move {
                rt::sleep(60.0).await;
                t.background_sync().await;
            });
        }
    }

    async fn background_sync(self: Rc<Self>) {
        // Skip when a sync ran in the last ten minutes (the page was open).
        if !self.background_on() || self.is_working() || !self.is_stale(BACKGROUND_SECS / 3.0) {
            return;
        }
        self.background_running.set(true);
        let _ = run(["tokens", "sync", "--background"])
            .timeout(600)
            .background()
            .output()
            .await;
        self.mark_checked();
        self.background_running.set(false);
        if self.visible.get() {
            self.load(true).await;
        }
    }

    // Loading

    pub async fn load(&self, cached: bool) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let mut args = vec!["tokens", "--json"];
        if cached {
            args.push("--cached");
        }
        let reply: Reply<Dashboard> = run(args).timeout(120).json().await;
        if generation != self.generation.get() {
            return;
        }
        match reply {
            Ok(d) => {
                *self.dashboard.borrow_mut() = Some(Rc::new(d));
                self.updated_at.set(Some(Stamp::now()));
                *self.last_error.borrow_mut() = None;
            }
            Err(e) if self.dashboard.borrow().is_none() => {
                *self.last_error.borrow_mut() = Some(e.0)
            }
            Err(_) => {}
        }
        self.changed();
    }

    pub fn retry(self: &Rc<Self>) {
        self.go(|t| async move { t.load(false).await });
    }

    /// Reads every new log, server and connected API, then reloads. Automatic
    /// syncs call the providers' APIs at most hourly.
    pub fn sync(self: &Rc<Self>) {
        self.start_sync(false, false);
    }

    pub fn reread_everything(self: &Rc<Self>) {
        self.start_sync(true, false);
    }

    fn start_sync(self: &Rc<Self>, full: bool, auto: bool) {
        if self.is_working() {
            return;
        }
        let text = if full {
            "Rebuilding the token index…"
        } else {
            "Reading logs…"
        };
        *self.syncing.borrow_mut() = Some(text.into());
        let mut args = vec!["tokens", "sync"];
        if full {
            args.push("--full");
        }
        if auto {
            args.push("--background");
        }
        let (a, b) = (self.clone(), self.clone());
        let stream = client::stream(
            args,
            move |ev| match ev.event.as_str() {
                "status" => {
                    if let Some(m) = ev.message {
                        *a.syncing.borrow_mut() = Some(m);
                        a.changed();
                    }
                }
                "done" if ev.ok == Some(false) => {
                    if let Some(e) = ev.error.or(ev.message) {
                        a.toast(&e, false);
                    }
                }
                _ => {}
            },
            move |_, _| {
                *b.syncing.borrow_mut() = None;
                *b.sync.borrow_mut() = None;
                b.mark_checked();
                b.changed();
                b.go(|t| async move { t.load(true).await });
            },
        );
        if self.syncing.borrow().is_some() {
            *self.sync.borrow_mut() = stream;
        }
        self.changed();
    }

    // Settings

    pub fn load_settings(self: &Rc<Self>) {
        self.go(|t| async move { t.read_settings().await });
    }

    async fn read_settings(&self) {
        let s = run(["tokens", "settings", "--json"])
            .timeout(30)
            .json()
            .await
            .ok();
        *self.settings.borrow_mut() = s.map(Rc::new);
        self.changed();
    }

    /// Runs one command, says how it went and reads everything again.
    async fn command(&self, cmd: Run, done: &str) -> bool {
        match cmd.output().await.and_then(|data| refused(&data)) {
            Ok(()) => {
                if !done.is_empty() {
                    self.toast(done, true);
                }
                self.read_settings().await;
                self.load(true).await;
                true
            }
            Err(e) => {
                self.toast(&e.0, false);
                self.changed();
                false
            }
        }
    }

    fn start<S: Into<String>>(
        self: &Rc<Self>,
        args: impl IntoIterator<Item = S>,
        done: impl Into<String>,
    ) {
        let cmd = run(args
            .into_iter()
            .map(Into::into)
            .chain(["--json".to_string()]))
        .timeout(60);
        let done = done.into();
        self.go(|t| async move {
            t.command(cmd, &done).await;
        });
    }

    pub fn set_currency(self: &Rc<Self>, c: &str) {
        self.start(["tokens", "settings", "--currency", c], "");
    }

    pub fn set_include_servers(self: &Rc<Self>, on: bool) {
        self.start(
            [
                "tokens",
                "settings",
                "--remotes",
                if on { "on" } else { "off" },
            ],
            "",
        );
    }

    pub fn change_plan(self: &Rc<Self>, account: &str, change: PlanChange) {
        match change {
            PlanChange::Save {
                name,
                price,
                currency,
                since,
                until,
            } => {
                let price = price.to_string();
                let mut args = vec![
                    "tokens",
                    "plan",
                    account,
                    "--name",
                    &name,
                    "--price",
                    &price,
                    "--currency",
                    &currency,
                ];
                for (flag, day) in [("--since", &since), ("--until", &until)] {
                    if let Some(d) = day {
                        args.extend([flag, d]);
                    }
                }
                self.start(args, "Saved plan");
            }
            PlanChange::NoPlan => self.start(
                ["tokens", "plan", account, "--none"],
                "Marked as no subscription",
            ),
            PlanChange::Detected => self.start(
                ["tokens", "plan", account, "--reset"],
                "Back to the detected plan",
            ),
        }
    }

    pub fn set_label(self: &Rc<Self>, account: &str, label: &str) {
        self.start(["tokens", "label", account, label], "Renamed");
    }

    /// Counts a provider's unattributed usage towards one account, or none.
    pub fn assign(self: &Rc<Self>, platform: &str, account: Option<&str>) {
        let done = if account.is_some() {
            "Assigned"
        } else {
            "Kept separate"
        };
        self.start(
            ["tokens", "assign", platform, account.unwrap_or("none")],
            done,
        );
    }

    pub async fn connect(&self, provider: &str, key: &str) -> bool {
        let cmd = run(["tokens", "connect", provider, "--json"])
            .stdin(key.as_bytes().to_vec())
            .timeout(300);
        self.command(cmd, "Connected and downloaded the usage history")
            .await
    }

    pub fn disconnect(self: &Rc<Self>, provider: &str) {
        self.start(["tokens", "disconnect", provider], "Disconnected");
    }

    pub fn import_csv(self: &Rc<Self>, path: &std::path::Path) {
        let file = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.start(
            ["tokens", "import-csv", &path.to_string_lossy()],
            format!("Imported {file}"),
        );
    }

    pub fn remove_import(self: &Rc<Self>, id: &str) {
        self.start(["tokens", "imports", "rm", id], "Removed import");
    }

    pub fn export_csv(self: &Rc<Self>, path: std::path::PathBuf) {
        self.go(|t| async move {
            let r = match run(["tokens", "export", "--cached"])
                .timeout(60)
                .output()
                .await
            {
                Ok(data) => std::fs::write(&path, data).map_err(Failure::from),
                Err(e) => Err(e),
            };
            match r {
                Ok(()) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    t.toast(&format!("Exported {file}"), true);
                }
                Err(e) => t.toast(&e.0, false),
            }
        });
    }
}

/// dial can exit cleanly and still say `"ok": false`.
fn refused(data: &[u8]) -> Reply<()> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(data) else {
        return Ok(());
    };
    if v["ok"] != false {
        return Ok(());
    }
    let errors: Vec<&str> = v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str())
        .collect();
    Err(Failure(if !errors.is_empty() {
        errors.join("; ")
    } else {
        v["error"]
            .as_str()
            .unwrap_or("dial reported a failure")
            .to_string()
    }))
}

/// Repeats work at a moment macOS finds convenient.
struct Scheduler {
    #[cfg(target_os = "macos")]
    inner: objc2::rc::Retained<objc2_foundation::NSBackgroundActivityScheduler>,
}

type Done = Box<dyn FnOnce()>;
#[cfg(target_os = "macos")]
type Work = Rc<dyn Fn(Done)>;

#[cfg(target_os = "macos")]
impl Scheduler {
    fn every(secs: f64, work: impl Fn(Done) + 'static) -> Scheduler {
        use block2::{DynBlock, RcBlock};
        use objc2_foundation::*;

        // The block runs on a queue of the system's choosing, so the work
        // itself stays here and is only looked up from the main thread.
        thread_local! {
            static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
        }
        WORK.with(|w| *w.borrow_mut() = Some(Rc::new(work)));

        let id = NSBundle::mainBundle()
            .bundleIdentifier()
            .map_or_else(|| "dial".into(), |s| s.to_string());
        let inner = NSBackgroundActivityScheduler::initWithIdentifier(
            <NSBackgroundActivityScheduler as objc2::AnyThread>::alloc(),
            &NSString::from_str(&format!("{id}.tokens-sync")),
        );
        inner.setRepeats(true);
        inner.setInterval(secs);
        inner.setTolerance(secs / 2.0);
        inner.setQualityOfService(NSQualityOfService::Background);

        struct Finish(RcBlock<dyn Fn(NSBackgroundActivityResult)>);
        // Safety: the completion handler may be called from any thread.
        unsafe impl Send for Finish {}

        let block = RcBlock::new(
            move |finish: *mut DynBlock<dyn Fn(NSBackgroundActivityResult)>| {
                let Some(finish) = (unsafe { finish.as_ref() }) else {
                    return;
                };
                let finish = Finish(finish.copy());
                rt::on_main(move || {
                    let work = WORK.with(|w| w.borrow().clone());
                    let done: Done = Box::new(move || {
                        let finish = finish;
                        finish.0.call((NSBackgroundActivityResult::Finished,));
                    });
                    match work {
                        Some(work) => work(done),
                        None => done(),
                    }
                });
            },
        );
        unsafe { inner.scheduleWithBlock(&block) };
        Scheduler { inner }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Scheduler {
    fn drop(&mut self) {
        self.inner.invalidate();
    }
}

#[cfg(not(target_os = "macos"))]
impl Scheduler {
    fn every(_: f64, _: impl Fn(Done) + 'static) -> Scheduler {
        Scheduler {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_exit_can_still_refuse() {
        assert_eq!(refused(b"not json"), Ok(()));
        assert_eq!(refused(br#"{"ok": true}"#), Ok(()));
        assert_eq!(
            refused(br#"{"ok": false, "error": "no"}"#),
            Err(Failure("no".into()))
        );
        assert_eq!(
            refused(br#"{"ok": false, "errors": ["a", "b"]}"#),
            Err(Failure("a; b".into()))
        );
    }
}
