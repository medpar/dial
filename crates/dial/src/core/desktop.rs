//! Which account each desktop window holds, and moving accounts between them.

use super::run::pid_alive;
use super::Core;
use crate::antigravity;
use crate::codex::{Auth, AUTH_FILE};
use crate::ctx::Ctx;
use crate::desktop::{self, claude_slice, codex_home, App, Instance, ANTIGRAVITY, CLAUDE, CODEX};
use crate::gojson::{is_false, is_zero_i32, is_zero_i64};
use crate::state::{self, Event, State};
use crate::time::Time;
use crate::vault::{Profile, Provider};
use crate::{exec, fsutil, paths, procs, tokens, ui};
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const QUIT_TIMEOUT: Duration = Duration::from_secs(25);
const NOT_INSTALLED: &str = "Claude desktop app is not installed";

/// One Claude Desktop login dial knows about.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DesktopAccount {
    pub account_uuid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_id: String,
    pub label: String,
    /// Signed in to the main window.
    pub live: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub pid: i32,
    /// Running in its own window.
    pub window: bool,
    /// A saved login exists (not running).
    pub saved: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DesktopStatus {
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub pending_reload: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub busy: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<DesktopAccount>,
    /// Codex profiles running in their own window.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
}

/// Where an account's desktop app is: its main window, its own window, saved
/// but closed, or nowhere.
#[derive(Clone, Debug, Serialize)]
pub struct Where {
    pub provider: Provider,
    pub profile: String,
    /// main | window | saved | none
    pub kind: &'static str,
    pub running: bool,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub pid: i32,
    #[serde(skip_serializing_if = "no_path")]
    pub dir: PathBuf,
}

fn no_path(p: &Path) -> bool {
    p.as_os_str().is_empty()
}

/// The user signed in with the account the main window already has.
#[derive(Debug)]
pub struct AlreadyMain(pub DesktopAccount);

impl fmt::Display for AlreadyMain {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{} is already the main window's account; sign in with a different account",
            self.0.label
        )
    }
}

impl std::error::Error for AlreadyMain {}

/// Tunes [`Core::add_claude_desktop`].
pub struct SigninOptions<'a> {
    /// The account uuid the user should sign in as (renewals), or "".
    pub expect: String,
    /// Don't open the new account in its own window.
    pub no_window: bool,
    /// How long to wait for the sign-in.
    pub timeout: Duration,
    /// Receives status lines.
    pub progress: &'a dyn Fn(&str),
}

/// The outcome of an Antigravity client reload.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ReloadResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub desktop_restarted: bool,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub stopped_acp: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub stopped_cli: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// The Claude windows running right now, each identified by the account inside
/// its data dir, never by the dir's name.
struct ClaudeView(Vec<Window>);

struct Window {
    instance: Instance,
    dir: PathBuf,
    /// Signed-in account uuid, "" when logged out.
    account: String,
}

impl ClaudeView {
    fn load() -> ClaudeView {
        let under = |dir: &Path, root: &Path| dir.starts_with(paths::clean(root));
        let windows = CLAUDE
            .running_instances(&procs::list())
            .into_iter()
            .filter_map(|instance| {
                let dir = paths::clean(&instance.dir);
                // With a relocated data dir (tests, demos) only dial's own dirs
                // count, so real windows are never quit or relaunched.
                if CLAUDE.overridden()
                    && !under(&dir, &CLAUDE.data_dir())
                    && !under(&dir, &claude_slice::homes())
                {
                    return None;
                }
                let a = claude_slice::account_in(&instance.dir);
                let account = if a.logged_in {
                    a.account_uuid
                } else {
                    String::new()
                };
                Some(Window {
                    instance,
                    dir,
                    account,
                })
            });
        ClaudeView(windows.collect())
    }

    /// The current windows, after tidying account homes no window uses.
    fn reconciled() -> ClaudeView {
        let v = ClaudeView::load();
        claude_slice::reconcile_homes(|d| v.is_busy(d));
        claude_slice::remove_stale_signins(|d| v.is_busy(d));
        v
    }

    fn is_busy(&self, dir: &Path) -> bool {
        let dir = paths::clean(dir);
        self.0.iter().any(|w| w.dir == dir)
    }

    /// The window currently signed in as `account`.
    fn running_with(&self, account: &str) -> Option<&Instance> {
        self.0
            .iter()
            .find(|w| w.account == account)
            .map(|w| &w.instance)
    }
}

fn main_account() -> Option<String> {
    let a = claude_slice::account_in(&CLAUDE.data_dir());
    a.logged_in.then_some(a.account_uuid)
}

fn has_saved_login(account: &str) -> bool {
    claude_slice::account_in(&claude_slice::home(account)).logged_in
}

/// Starts the main window first and waits for it, then every other dir: the
/// Dock binds its pinned Claude icon to the first instance it sees.
fn launch_in_order(app: &App, dirs: &[PathBuf]) {
    let main = paths::clean(&app.data_dir());
    let (first, rest): (Vec<_>, Vec<_>) = dirs
        .iter()
        .partition(|d| paths::clean(d) == main && !app.overridden());
    for d in first {
        if app.launch(d, &[]).is_ok() {
            app.wait_running(d, Duration::from_secs(20));
        }
    }
    for d in rest {
        let _ = app.launch(d, &[]);
    }
}

/// Polls `dir` until a login is present and stable, the window is closed, `ctx`
/// is cancelled, or `timeout` passes.
fn wait_for_signin(ctx: &Ctx, app: &App, dir: &Path, timeout: Duration) -> Result<String> {
    let wait = ctx.with_timeout(timeout);
    let mut started = false;
    let mut last = String::new();
    let mut stable = 0;
    while !wait.timed_out() {
        if ctx.cancelled() {
            bail!("sign-in cancelled");
        }
        if app.running(dir) {
            started = true;
        } else if started {
            bail!("the sign-in window was closed before signing in");
        }
        let a = claude_slice::account_in(dir);
        if a.logged_in && a.account_uuid == last {
            stable += 1;
            if stable >= 2 {
                return Ok(last);
            }
        } else {
            stable = 0;
        }
        if a.logged_in {
            last = a.account_uuid;
        }
        ctx.sleep(Duration::from_secs(1));
    }
    bail!("timed out waiting for the sign-in")
}

/// Whether an Antigravity conversation wrote a turn in the last 15 seconds.
fn antigravity_busy() -> bool {
    ["agyhub_summaries_proto.pb", "conversation_summaries.db-wal"]
        .iter()
        .any(|f| fsutil::age_secs(&paths::antigravity_app_dir().join(f)).is_some_and(|a| a < 15.0))
}

impl Core {
    pub(super) fn claude_profile_for(&self, account_uuid: &str) -> Option<Profile> {
        self.vault
            .list_or_empty(Provider::Claude)
            .into_iter()
            .find(|p| p.account_id == account_uuid)
    }

    /// The account key of a Claude Desktop account uuid.
    pub(super) fn desktop_account_key(&self, account_uuid: &str) -> String {
        self.claude_profile_for(account_uuid)
            .map_or_else(|| format!("claude:{account_uuid}/"), |p| p.key())
    }

    fn desktop_account(&self, account_uuid: &str) -> DesktopAccount {
        let (profile_id, label) = match self.claude_profile_for(account_uuid) {
            Some(p) => (p.id.clone(), p.display().to_string()),
            None => (
                String::new(),
                format!("account {}", account_uuid.get(..8).unwrap_or(account_uuid)),
            ),
        };
        DesktopAccount {
            account_uuid: account_uuid.into(),
            profile_id,
            label,
            ..DesktopAccount::default()
        }
    }

    /// The main window's login, every extra window and every saved login.
    pub fn claude_desktop_status(&self) -> DesktopStatus {
        let mut st = DesktopStatus {
            installed: CLAUDE.installed(),
            ..DesktopStatus::default()
        };
        if !st.installed {
            return st;
        }
        let v = ClaudeView::reconciled();
        let mut accounts: Vec<DesktopAccount> = Vec::new();
        let mut update = |uuid: &str, f: &dyn Fn(&mut DesktopAccount)| {
            if uuid.is_empty() {
                return;
            }
            let i = accounts
                .iter()
                .position(|a| a.account_uuid == uuid)
                .unwrap_or_else(|| {
                    accounts.push(self.desktop_account(uuid));
                    accounts.len() - 1
                });
            f(&mut accounts[i]);
        };
        for w in &v.0 {
            let main = w.instance.default;
            st.running |= main;
            update(&w.account, &|a| {
                if main {
                    a.live = true;
                } else {
                    a.window = true;
                }
                a.running = true;
                a.pid = w.instance.pid;
            });
        }
        if !st.running {
            if let Some(uuid) = main_account() {
                update(&uuid, &|a| a.live = true);
            }
        }
        for a in claude_slice::parked() {
            if a.logged_in && !v.is_busy(&a.dir) {
                update(&a.account_uuid, &|d| d.saved |= !d.live && !d.window);
            }
        }
        st.accounts = accounts;
        st
    }

    /// Signs the main Claude window into `p`'s account by swapping saved
    /// logins. The app is quit and relaunched if it was open; extra windows
    /// keep running.
    pub fn switch_claude_desktop(&self, p: &Profile) -> Result<()> {
        if p.provider != Provider::Claude {
            bail!("not a Claude profile");
        }
        self.switch_claude_desktop_account(&p.account_id, p.display())
    }

    fn switch_claude_desktop_account(&self, target: &str, label: &str) -> Result<()> {
        if !CLAUDE.installed() {
            bail!(NOT_INSTALLED);
        }
        let data = CLAUDE.data_dir();
        if main_account().as_deref() == Some(target) {
            return Ok(());
        }
        if ClaudeView::reconciled()
            .running_with(target)
            .is_some_and(|i| !i.default)
        {
            bail!("{label} is open in its own Claude window; close that window first");
        }
        if !has_saved_login(target) {
            bail!(
                "no saved Claude Desktop login for {label} yet: run `dial desktop add claude` and sign in as {label}"
            );
        }
        let was_running = CLAUDE.running(&data);
        if was_running {
            CLAUDE.quit(&data, QUIT_TIMEOUT)?;
        }
        let swapped = {
            let _lock = self.lock()?;
            claude_slice::park(&data).and_then(|parked| {
                claude_slice::unpark(target, &data).inspect_err(|_| {
                    if !parked.account_uuid.is_empty() {
                        let _ = claude_slice::unpark(&parked.account_uuid, &data);
                    }
                })
            })
        };
        claude_slice::clean_trash();
        if let Err(e) = swapped {
            if was_running {
                let _ = CLAUDE.launch(&data, &[]);
            }
            return Err(e);
        }
        let now = Time::now();
        state::update(|s| {
            s.active.insert("claude-desktop".into(), target.into());
            s.switched.insert("claude-desktop".into(), now);
        });
        tokens::record_switch("claude-desktop", &self.desktop_account_key(target), now);
        if was_running || self.config.restart_apps {
            CLAUDE.launch(&data, &[])?;
        }
        Ok(())
    }

    /// Signs a new account into Claude Desktop.
    ///
    /// Claude Desktop finishes a sign-in through a claude:// link carrying a
    /// token only the instance that started it accepts, and macOS hands that
    /// link to just one running instance. So every Claude window is closed first
    /// and the sign-in happens in a single, fresh window. When it completes,
    /// that login is saved as the account's home, the windows that were open
    /// come back, and the new account opens in its own window. Nothing is logged
    /// out.
    pub fn add_claude_desktop(&self, ctx: &Ctx, opt: &SigninOptions) -> Result<DesktopAccount> {
        if !CLAUDE.installed() {
            bail!(NOT_INSTALLED);
        }
        let before: Vec<PathBuf> = ClaudeView::reconciled()
            .0
            .into_iter()
            .map(|w| w.instance.dir)
            .collect();
        if !before.is_empty() {
            (opt.progress)(&format!(
                "Closing {} Claude window(s) so the sign-in reaches the right one…",
                before.len()
            ));
        }
        for dir in &before {
            CLAUDE.quit(dir, QUIT_TIMEOUT)?;
        }
        let result = self.signin_in_fresh_window(ctx, opt);
        let mut reopen = before;
        if let Ok((res, dir)) = &result {
            let was_open = reopen.iter().any(|d| paths::clean(d) == paths::clean(dir));
            if !opt.no_window && !was_open {
                reopen.push(dir.clone());
                launch_in_order(&CLAUDE, &reopen);
                return Ok(DesktopAccount {
                    window: true,
                    saved: false,
                    ..res.clone()
                });
            }
        }
        launch_in_order(&CLAUDE, &reopen);
        result.map(|(res, _)| res)
    }

    /// Runs one sign-in and saves its login, returning the account and its home.
    fn signin_in_fresh_window(
        &self,
        ctx: &Ctx,
        opt: &SigninOptions,
    ) -> Result<(DesktopAccount, PathBuf)> {
        let dir = claude_slice::new_signin_dir()?;
        let account = self.collect_signin(ctx, opt, &dir).inspect_err(|_| {
            let _ = fsutil::remove_all(&dir);
        })?;
        let _lock = self.lock()?;
        let adopted = claude_slice::adopt_signin(&dir)?;
        debug_assert_eq!(adopted.account_uuid, account);
        let res = DesktopAccount {
            saved: true,
            ..self.desktop_account(&adopted.account_uuid)
        };
        Ok((res, adopted.dir))
    }

    /// Waits for the user to sign in inside `dir`'s window and closes it again.
    fn collect_signin(&self, ctx: &Ctx, opt: &SigninOptions, dir: &Path) -> Result<String> {
        claude_slice::seed_settings(&CLAUDE.data_dir(), dir);
        CLAUDE.launch(dir, &[])?;
        (opt.progress)("Sign in with the account to add in the Claude window that just opened.");
        let signed_in = wait_for_signin(ctx, &CLAUDE, dir, opt.timeout);
        if signed_in.is_ok() {
            (opt.progress)("Signed in. Saving the login…");
            // Give the app a moment to persist cookies and tokens.
            std::thread::sleep(Duration::from_secs(3));
        }
        let quit = CLAUDE.quit(dir, QUIT_TIMEOUT);
        let account = signed_in?;
        quit?;
        if !opt.expect.is_empty() && account != opt.expect {
            let want = self.desktop_account(&opt.expect).label;
            bail!("you signed in as a different account than {want}; nothing was changed");
        }
        // Each login lives in one place, so a second one for the main window's
        // account is redundant.
        if main_account().as_ref() == Some(&account) {
            return Err(AlreadyMain(DesktopAccount {
                live: true,
                ..self.desktop_account(&account)
            })
            .into());
        }
        Ok(account)
    }

    /// Runs `p`'s Claude Desktop login in its own window.
    pub fn open_claude_window(&self, p: &Profile) -> Result<()> {
        if !CLAUDE.installed() {
            bail!(NOT_INSTALLED);
        }
        let v = ClaudeView::reconciled();
        if let Some(i) = v.running_with(&p.account_id) {
            return desktop::activate(i.pid);
        }
        if main_account().as_ref() == Some(&p.account_id) {
            return CLAUDE.launch(&CLAUDE.data_dir(), &[]);
        }
        if !has_saved_login(&p.account_id) {
            bail!(
                "no saved Claude Desktop login for {} yet; add it from Dial first",
                p.display()
            );
        }
        CLAUDE.launch(&claude_slice::home(&p.account_id), &[])
    }

    /// Locates `p`'s desktop app instance.
    pub fn where_desktop(&self, p: &Profile) -> Where {
        let at = |kind, pid: Option<i32>, dir| Where {
            provider: p.provider,
            profile: p.id.clone(),
            kind,
            running: pid.is_some(),
            pid: pid.unwrap_or_default(),
            dir,
        };
        let main = |app: &App| at("main", app.pid(&app.data_dir()), app.data_dir());
        let none = || at("none", None, PathBuf::new());
        match p.provider {
            Provider::Claude if CLAUDE.installed() => {
                let v = ClaudeView::reconciled();
                if let Some(i) = v.running_with(&p.account_id) {
                    let kind = if i.default { "main" } else { "window" };
                    return at(kind, Some(i.pid), i.dir.clone());
                }
                if main_account().as_ref() == Some(&p.account_id) {
                    return at("main", None, CLAUDE.data_dir());
                }
                if has_saved_login(&p.account_id) {
                    return at("saved", None, claude_slice::home(&p.account_id));
                }
                none()
            }
            Provider::Codex if CODEX.installed() => {
                if self.active_id(Provider::Codex) == p.id {
                    return main(&CODEX);
                }
                let data = codex_home::data(&p.id);
                if let Some(pid) = CODEX.pid(&data) {
                    return at("window", Some(pid), data);
                }
                if self.profile_has_login(p) {
                    return at("saved", None, data);
                }
                none()
            }
            Provider::Antigravity
                if ANTIGRAVITY.installed() && self.active_id(Provider::Antigravity) == p.id =>
            {
                main(&ANTIGRAVITY)
            }
            _ => none(),
        }
    }

    /// Brings `p`'s desktop window forward if it is already running.
    pub fn focus_desktop(&self, p: &Profile) -> Result<bool> {
        let w = self.where_desktop(p);
        if !w.running {
            return Ok(false);
        }
        desktop::activate(w.pid).map(|()| true)
    }

    /// Gracefully quits `p`'s running desktop instance, leaving other accounts'
    /// windows alone.
    pub fn close_desktop(&self, p: &Profile) -> Result<()> {
        let w = self.where_desktop(p);
        match app_of(p.provider) {
            Some(app) if w.running => app.quit(&w.dir, QUIT_TIMEOUT),
            _ => Ok(()),
        }
    }

    /// Brings `p`'s desktop app forward without changing which account any
    /// window holds: a running window comes to the front, a closed one opens (in
    /// its own window for Claude).
    pub fn show_desktop(&self, p: &Profile) -> (Where, Result<()>) {
        let w = self.where_desktop(p);
        let res = match (w.kind, p.provider) {
            _ if w.running => desktop::activate(w.pid),
            ("main", prov) => match app_of(prov) {
                Some(app) => app.launch(&app.data_dir(), &[]),
                None => Ok(()),
            },
            ("saved", Provider::Claude) => self.open_claude_window(p),
            ("saved", Provider::Codex) => self.open_codex_window(p),
            _ => Err(anyhow!("no desktop sign-in for {} yet", p.display())),
        };
        (w, res)
    }

    /// The main Codex app and per-profile windows. A window is attributed to the
    /// account in its CODEX_HOME's auth.json, so one signed into another account
    /// from inside is reported correctly.
    pub fn codex_desktop_status(&self) -> DesktopStatus {
        let mut st = DesktopStatus {
            installed: CODEX.installed(),
            ..DesktopStatus::default()
        };
        if !st.installed {
            return st;
        }
        let ps = procs::list();
        st.running = !CODEX.pids(&ps, &CODEX.data_dir()).is_empty();
        let mut seen = BTreeSet::new();
        for p in self.vault.list_or_empty(Provider::Codex) {
            if CODEX.pids(&ps, &codex_home::data(&p.id)).is_empty() {
                continue;
            }
            let id = Auth::load(&codex_home::home(&p.id).join(AUTH_FILE))
                .ok()
                .filter(Auth::has_login)
                .and_then(|a| self.vault.find_by_key(Provider::Codex, &a.identity().key()))
                .map_or(p.id, |q| q.id);
            if seen.insert(id.clone()) {
                st.windows.push(id);
            }
        }
        st
    }

    /// Relaunches the main Codex app, if open, so it picks up a new auth.json.
    pub fn restart_codex_app(&self) -> Result<()> {
        let data = CODEX.data_dir();
        if !CODEX.installed() || !CODEX.running(&data) {
            return Ok(());
        }
        CODEX.quit(&data, QUIT_TIMEOUT)?;
        CODEX.launch(&data, &[])
    }

    /// Folds credentials refreshed inside closed per-profile homes back into
    /// the vault.
    pub fn sync_codex_windows(&self) {
        for p in self.vault.list_or_empty(Provider::Codex) {
            let home = codex_home::home(&p.id);
            if fsutil::exists(&home.join(AUTH_FILE)) && !self.codex_home_busy(&p) {
                self.sync_back_codex(&home);
            }
        }
    }

    pub(super) fn codex_home_busy(&self, p: &Profile) -> bool {
        (CODEX.installed() && CODEX.running(&codex_home::data(&p.id)))
            || pid_alive(&codex_home::home(&p.id))
    }

    /// Syncs and seeds `p`'s private CODEX_HOME.
    pub(super) fn prepare_codex_home(&self, p: &Profile) -> Result<PathBuf> {
        let home = codex_home::home(&p.id);
        codex_home::prepare(&home, self.codex_home_busy(p))?;
        let _lock = self.lock()?;
        self.sync_back_codex(&home);
        let a = self.load_codex(p)?;
        if !a.has_login() {
            bail!("profile {} has no usable login", p.id);
        }
        a.save(&home.join(AUTH_FILE))?;
        Ok(home)
    }

    /// Runs a separate Codex desktop instance signed in as `p`.
    pub fn open_codex_window(&self, p: &Profile) -> Result<()> {
        if !CODEX.installed() {
            bail!("Codex desktop app is not installed");
        }
        if self.active_id(Provider::Codex) == p.id {
            bail!(
                "{} is the main Codex account; switch the main app to another account first",
                p.display()
            );
        }
        let data = codex_home::data(&p.id);
        if CODEX.running(&data) {
            return CODEX.focus(&data);
        }
        let home = self.prepare_codex_home(p)?;
        fsutil::mkdir_all(&data, 0o700)?;
        let text = |p: &Path| p.to_string_lossy().into_owned();
        CODEX.launch(
            &data,
            &[
                ("CODEX_HOME", text(&home)),
                ("CODEX_ELECTRON_USER_DATA_PATH", text(&data)),
            ],
        )
    }

    /// Whether Antigravity.app is installed and running, and whether a switch
    /// happened while it was open.
    pub fn antigravity_desktop_status(&self) -> DesktopStatus {
        let installed = ANTIGRAVITY.installed();
        let running = installed && ANTIGRAVITY.running(&ANTIGRAVITY.data_dir());
        DesktopStatus {
            installed,
            running,
            busy: running && antigravity_busy(),
            pending_reload: running && State::load().pending_reload.contains_key("antigravity"),
            ..DesktopStatus::default()
        }
    }

    /// Recycles running agy ACP servers, restarts Antigravity.app if open, and
    /// re-checks the active credential afterwards so an exiting process cannot
    /// bring the previous account back.
    pub fn reload_antigravity(&self, include_cli: bool) -> ReloadResult {
        let mut res = ReloadResult {
            ok: true,
            ..ReloadResult::default()
        };
        let t = antigravity::Target::default();
        let expected = t.read().ok().filter(|c| c.has_login());
        for ap in procs::agy_procs(&procs::list()) {
            if (ap.acp || include_cli) && exec::kill(ap.pid, libc::SIGTERM) {
                *if ap.acp {
                    &mut res.stopped_acp
                } else {
                    &mut res.stopped_cli
                } += 1;
            }
        }
        let keep_credential = |pause: u64| {
            std::thread::sleep(Duration::from_millis(pause));
            if let Some(want) = &expected {
                if !t.read().is_ok_and(|got| got.same_login(want)) {
                    let _ = t.write(want);
                }
            }
        };
        let data = ANTIGRAVITY.data_dir();
        if ANTIGRAVITY.installed() && ANTIGRAVITY.running(&data) {
            let restarted = ANTIGRAVITY.quit(&data, QUIT_TIMEOUT).and_then(|()| {
                keep_credential(500);
                ANTIGRAVITY.launch(&data, &[])
            });
            if let Err(e) = restarted {
                res.ok = false;
                res.message = ui::error_text(&e);
                return res;
            }
            res.desktop_restarted = true;
        } else if expected.is_some() && res.stopped_acp + res.stopped_cli > 0 {
            keep_credential(300);
        }
        state::update(|s| {
            s.pending_reload.remove("antigravity");
        });
        state::log_event(Event {
            at: Time::now(),
            kind: "reload".into(),
            provider: "antigravity".into(),
            ok: true,
            message: "Reloaded Antigravity clients".into(),
            ..Event::default()
        });
        res
    }
}

fn app_of(p: Provider) -> Option<&'static App> {
    match p {
        Provider::Claude => Some(&CLAUDE),
        Provider::Codex => Some(&CODEX),
        Provider::Antigravity => Some(&ANTIGRAVITY),
        Provider::Unknown => None,
    }
}
