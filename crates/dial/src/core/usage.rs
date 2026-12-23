//! Metering accounts and keeping their logins alive.

use super::{claude_plan, claude_run_dir, find_binary, note_new_login, Core, PrunedProfile};
use crate::antigravity::{self, AgyError};
use crate::ctx::Ctx;
use crate::gojson::Raw;
use crate::state::{self, Event};
use crate::time::{self, Time, DAY, HOUR};
use crate::usage::{auth, Cache, Report};
use crate::vault::{token_fp, Profile, Provider};
use crate::{claude, codex, httpx, paths, procs, ui};
use anyhow::{anyhow, Error};
use serde::Serialize;
use std::thread::ScopedJoinHandle;
use std::time::Duration;

/// Pauses after transient refresh failures; a skipped poll never extends them.
const REFRESH_BACKOFFS: [i64; 4] = [120, 300, 900, 1800];

fn next_backoff(failures: i64) -> i64 {
    REFRESH_BACKOFFS[failures.clamp(0, REFRESH_BACKOFFS.len() as i64 - 1) as usize]
}

/// Why a report or a token refresh could not be obtained.
enum Failure {
    /// The provider authoritatively rejected the login, or it is missing.
    Expired(Error),
    /// The refresh failed for now; `retry_after` seconds came from the server.
    Transient {
        err: Error,
        retry_after: f64,
    },
    /// An earlier refresh failure is still backing off; must not extend it.
    BackingOff(String),
    Other(Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Failure {
        Failure::Other(e)
    }
}

impl Failure {
    fn msg(text: &str) -> Failure {
        Failure::Other(anyhow!("{text}"))
    }

    fn missing(text: &str) -> Failure {
        Failure::Expired(anyhow!("{text}"))
    }

    fn signed_out(&self) -> bool {
        matches!(self, Failure::Other(e) if antigravity::is(e, AgyError::SignedOut))
    }

    /// Classifies a failed call to an OAuth token endpoint.
    fn refresh(err: Error) -> Failure {
        match httpx::status_error(&err) {
            Some(se) if se.is_terminal_grant() => Failure::Expired(err),
            Some(se) => {
                let retry_after = se.retry_after;
                Failure::Transient { err, retry_after }
            }
            None => Failure::Transient {
                err,
                retry_after: 0.0,
            },
        }
    }
}

fn unauthorized<T>(r: &anyhow::Result<T>) -> bool {
    r.as_ref()
        .err()
        .and_then(httpx::status_error)
        .is_some_and(|s| s.status == 401)
}

const BUSY_CLAUDE: &str = "waiting for running claude session to refresh token";
const BUSY_CODEX: &str = "waiting for running codex session to refresh token";
const UNIDENTIFIED: &str = "waiting until the CLI's current login is identified";
const SESSION_RUNNING: &str = "skipped refresh while session is running";

/// Controls one usage pass.
#[derive(Clone, Copy, Default)]
pub struct UsageOptions {
    /// Reuse cached reports younger than this many seconds.
    pub max_age: f64,
    /// Ignore the cache and re-check even previously expired profiles.
    pub force: bool,
}

#[allow(clippy::large_enum_variant)]
enum Job<'scope> {
    Cached(Report),
    Fetching(ScopedJoinHandle<'scope, Report>),
}

struct Live {
    claude_key: String,
    codex_key: String,
    agy_key: String,
    claude_busy: bool,
    codex_busy: bool,
    claude_unknown: bool,
}

/// What one fetch or refresh knows about its profile.
struct Attempt<'a> {
    p: &'a Profile,
    is_live: bool,
    prev: &'a Report,
    force: bool,
}

impl Attempt<'_> {
    /// Whether an earlier failure still pauses this refresh.
    fn paused(&self, force: bool) -> Result<(), Failure> {
        let backing_off = self
            .prev
            .refresh_backoff_until
            .is_some_and(|u| Time::now().before(&u));
        if !force && backing_off {
            return Err(Failure::BackingOff(self.prev.error.clone()));
        }
        Ok(())
    }
}

/// What a keepalive pass did.
#[derive(Debug, Default, Serialize)]
pub struct KeepAliveResult {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refreshed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub expired: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pruned: Vec<PrunedProfile>,
}

impl Core {
    fn live(&self, ctx: &Ctx) -> Live {
        let ps = procs::list();
        let claude = self.probe_live(ctx, Provider::Claude, true);
        Live {
            claude_unknown: claude.state == "unidentified",
            claude_key: claude.key,
            codex_key: self.probe_live(ctx, Provider::Codex, false).key,
            agy_key: self.probe_live(ctx, Provider::Antigravity, false).key,
            claude_busy: !procs::claude_clis(&ps).is_empty(),
            codex_busy: !procs::codex_clis(&ps).is_empty(),
        }
    }

    /// Reports for `profiles`, in order, fetching stale ones concurrently.
    pub fn usage(&self, ctx: &Ctx, profiles: &[Profile], opt: UsageOptions) -> Vec<Report> {
        let cache = Cache::load();
        self.heal_live_claude(ctx);
        let live = self.live(ctx);
        let now = Time::now();
        let reports = std::thread::scope(|s| {
            let jobs: Vec<_> = profiles
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let fp = self.profile_token_fp(p);
                    // A report about a since-replaced token says nothing.
                    let cached = cache
                        .get(&p.reference())
                        .filter(|r| r.token_fp.is_empty() || fp.is_empty() || r.token_fp == fp);
                    if let Some(r) = &cached {
                        // Honour a 429's Retry-After even when forced.
                        if r.retry_after.is_some_and(|t| now.before(&t)) {
                            return Job::Cached(Report {
                                stale: true,
                                ..r.clone()
                            });
                        }
                        let fresh = r.fetched_at.elapsed() < opt.max_age && r.error.is_empty();
                        if !opt.force && (r.is_expired_for(&fp) || fresh) {
                            return Job::Cached(r.clone());
                        }
                    }
                    let (live, cache) = (&live, &cache);
                    Job::Fetching(s.spawn(move || {
                        // Stagger gently so a burst doesn't trip usage endpoints.
                        std::thread::sleep(Duration::from_millis((i % 6) as u64 * 140));
                        let r = self.report(ctx, p, live, cached, fp, opt.force);
                        cache.put(&p.reference(), r.clone());
                        r
                    }))
                })
                .collect();
            jobs.into_iter()
                .map(|j| match j {
                    Job::Fetching(handle) => handle.join().unwrap_or_default(),
                    Job::Cached(r) => r,
                })
                .collect()
        });
        let _ = cache.save();
        reports
    }

    fn report(
        &self,
        ctx: &Ctx,
        p: &Profile,
        live: &Live,
        cached: Option<Report>,
        fp: String,
        force: bool,
    ) -> Report {
        let prev = cached.clone().unwrap_or_default();
        let res = self.fetch(ctx, p, live, &prev, force);
        let fp = Some(self.profile_token_fp(p))
            .filter(|s| !s.is_empty())
            .unwrap_or(fp);
        let mut rep = match res {
            Err(f) => self.failure_report(p, cached, f, &fp),
            Ok(r) => {
                self.mark_healthy(p, &fp, &r.plan);
                Report {
                    auth_state: auth::OK.into(),
                    token_fp: fp,
                    error: String::new(),
                    stale: false,
                    retry_after: None,
                    refresh_backoff_until: None,
                    refresh_failures: 0,
                    ..r
                }
            }
        };
        rep.provider = p.provider.as_str().into();
        rep.profile_id = p.id.clone();
        if rep.email.is_empty() {
            rep.email = p.email.clone();
        }
        rep
    }

    fn failure_report(&self, p: &Profile, cached: Option<Report>, f: Failure, fp: &str) -> Report {
        let now = Time::now();
        let blank = Report {
            fetched_at: now,
            token_fp: fp.into(),
            ..Report::default()
        };
        // Earlier windows stay visible, marked stale.
        let keep = |cached: &Option<Report>| match cached {
            Some(r) if !r.windows.is_empty() => Report {
                stale: true,
                token_fp: fp.into(),
                ..r.clone()
            },
            _ => blank.clone(),
        };
        match f {
            f if f.signed_out() => self.expired_report(p, &f, blank),
            f @ Failure::Expired(_) => self.expired_report(p, &f, blank),
            Failure::BackingOff(reason) => match cached {
                Some(r) => Report { stale: true, ..r },
                None => Report {
                    auth_state: auth::ERROR.into(),
                    error: reason,
                    ..blank
                },
            },
            Failure::Transient { err, retry_after } => {
                let failures = cached.as_ref().map_or(0, |r| r.refresh_failures);
                let wait = (next_backoff(failures) as f64).max(retry_after);
                Report {
                    auth_state: auth::ERROR.into(),
                    error: ui::error_text(&err),
                    refresh_failures: failures + 1,
                    refresh_backoff_until: Some(now.add(time::secs(wait))),
                    ..keep(&cached)
                }
            }
            Failure::Other(err) => {
                let mut rep = keep(&cached);
                let prev = cached.unwrap_or_default();
                // A usage endpoint hiccup does not make a good login bad.
                let was_ok = prev.auth_state == auth::OK;
                rep.auth_state = if was_ok { auth::OK } else { auth::ERROR }.into();
                rep.error = ui::error_text(&err);
                rep.refresh_backoff_until = prev.refresh_backoff_until;
                rep.refresh_failures = prev.refresh_failures;
                if let Some(se) = httpx::status_error(&err).filter(|s| s.status == 429) {
                    let wait = if se.retry_after > 0.0 {
                        se.retry_after
                    } else {
                        300.0
                    };
                    rep.retry_after = Some(now.add(time::secs(wait)));
                    rep.error = format!(
                        "rate limited; retrying in {}",
                        time::format_seconds(wait.round() as i64)
                    );
                }
                rep
            }
        }
    }

    fn expired_report(&self, p: &Profile, f: &Failure, blank: Report) -> Report {
        let (Failure::Expired(e) | Failure::Other(e)) = f else {
            return blank;
        };
        let text = ui::error_text(e);
        let text = text.strip_prefix("claude token refresh: ").unwrap_or(&text);
        let text = text.strip_prefix("codex token refresh: ").unwrap_or(text);
        self.mark_expired(p);
        Report {
            auth_state: auth::EXPIRED.into(),
            error: format!("Session expired ({text})"),
            ..blank
        }
    }

    fn fetch(
        &self,
        ctx: &Ctx,
        p: &Profile,
        live: &Live,
        prev: &Report,
        force: bool,
    ) -> Result<Report, Failure> {
        let ctx = &ctx.with_timeout(Duration::from_secs(25));
        let key = p.key();
        let attempt = |live_key: &str| Attempt {
            p,
            is_live: live_key == key,
            prev,
            force,
        };
        match p.provider {
            Provider::Claude => self.claude_usage(ctx, &attempt(&live.claude_key), live),
            Provider::Codex => self.codex_usage(ctx, &attempt(&live.codex_key), live),
            Provider::Antigravity => self.antigravity_usage(ctx, p, live.agy_key == key),
            Provider::Unknown => Err(anyhow!("unknown provider {:?}", p.provider.as_str()).into()),
        }
    }

    fn claude_usage(&self, ctx: &Ctx, a: &Attempt, live: &Live) -> Result<Report, Failure> {
        let p = a.p;
        if a.is_live {
            self.locked(|| self.sync_back_claude(ctx, &claude::Target::default()));
        }
        // Also pick up what a closed `dial run` session refreshed.
        if !self.instance_running(p) {
            self.locked(|| self.sync_back_claude(ctx, &claude::Target::dir(claude_run_dir(&p.id))));
        }
        let mut o = self.load_claude(p)?.oauth;
        if !o.has_login() {
            return Err(Failure::missing("no credentials stored"));
        }
        let blocked = || self.instance_running(p) || (a.is_live && live.claude_busy);
        let unknown = !a.is_live && live.claude_unknown;
        if o.access_expired() {
            if blocked() {
                return Err(Failure::msg(BUSY_CLAUDE));
            }
            if unknown {
                return Err(Failure::msg(UNIDENTIFIED));
            }
            self.refresh_claude(ctx, a, a.force)?;
            o = self.load_claude(p)?.oauth;
        }
        let mut rep = claude::fetch_usage(ctx, &o);
        if unauthorized(&rep) && !blocked() {
            if unknown {
                return Err(Failure::msg(UNIDENTIFIED));
            }
            self.refresh_claude(ctx, a, true)?;
            o = self.load_claude(p)?.oauth;
            rep = claude::fetch_usage(ctx, &o);
        }
        Ok(Report {
            plan: claude_plan(&o.subscription(), &o.rate_limit_tier()),
            ..rep?
        })
    }

    /// Refreshes `a.p` under the global lock, saving only if nobody replaced the
    /// stored login meanwhile, and updates every live store that still holds
    /// the token this refresh consumed.
    fn refresh_claude(&self, ctx: &Ctx, a: &Attempt, force: bool) -> Result<(), Failure> {
        a.paused(force)?;
        let p = a.p;
        let _lock = self.lock()?;
        if self.instance_running(p) {
            return Err(Failure::msg(SESSION_RUNNING));
        }
        let t = claude::Target::default();
        self.sync_back_claude(ctx, &t);
        if a.is_live && !procs::claude_clis(&procs::list()).is_empty() {
            return Err(Failure::msg(BUSY_CLAUDE));
        }
        let mut cr = self.load_claude(p)?;
        if !cr.oauth.has_login() {
            return Err(Failure::missing("no refresh token"));
        }
        if !force && !cr.oauth.access_expired() {
            return Ok(());
        }
        let before = cr.oauth.refresh_token();
        let text = |r: Raw| r.get().to_string();
        let before_json = text(cr.oauth.json());
        claude::refresh(ctx, &mut cr.oauth).map_err(Failure::refresh)?;
        if self
            .load_claude(p)
            .is_ok_and(|again| text(again.oauth.json()) != before_json)
        {
            return Ok(());
        }
        self.save_claude(p, &cr)?;
        let plan = claude_plan(&cr.oauth.subscription(), &cr.oauth.rate_limit_tier());
        self.note_refresh(p, &before, &cr.oauth.refresh_token(), plan);
        super::identity::record_claude_identity(&cr.oauth, &p.key(), cr.account.as_ref());
        for store in [t, claude::Target::dir(claude_run_dir(&p.id))] {
            if store
                .read_oauth()
                .is_ok_and(|o| o.refresh_token() == before)
            {
                let _ = store.write_oauth(&cr.oauth);
            }
        }
        Ok(())
    }

    /// Records a completed token rotation, remembering both fingerprints.
    fn note_refresh(&self, p: &Profile, before: &str, after: &str, plan: String) {
        let Ok(mut cur) = self.vault.get(p.provider, &p.id) else {
            return;
        };
        cur.remember_refresh_fp(&token_fp(before));
        note_new_login(&mut cur, &token_fp(after));
        if !plan.is_empty() {
            cur.plan = plan;
        }
        let _ = self.vault.save(&cur);
    }

    fn codex_usage(&self, ctx: &Ctx, a: &Attempt, live: &Live) -> Result<Report, Failure> {
        let p = a.p;
        if a.is_live {
            self.locked(|| self.sync_back_codex(&paths::codex_home()));
        }
        let mut login = self.load_codex(p)?;
        if !login.has_login() {
            return Err(Failure::missing("no credentials stored"));
        }
        let blocked = || self.instance_running(p) || (a.is_live && live.codex_busy);
        if login.access_expired() {
            if blocked() {
                return Err(Failure::msg(BUSY_CODEX));
            }
            self.refresh_codex(ctx, a, a.force)?;
            login = self.load_codex(p)?;
        }
        let rep = codex::fetch_usage(ctx, &login);
        if unauthorized(&rep) && !blocked() {
            self.refresh_codex(ctx, a, true)?;
            login = self.load_codex(p)?;
            return Ok(codex::fetch_usage(ctx, &login)?);
        }
        Ok(rep?)
    }

    fn refresh_codex(&self, ctx: &Ctx, a: &Attempt, force: bool) -> Result<(), Failure> {
        a.paused(force)?;
        let p = a.p;
        let _lock = self.lock()?;
        if self.instance_running(p) {
            return Err(Failure::msg(SESSION_RUNNING));
        }
        self.sync_back_codex(&paths::codex_home());
        if a.is_live && !procs::codex_clis(&procs::list()).is_empty() {
            return Err(Failure::msg(BUSY_CODEX));
        }
        let mut login = self.load_codex(p)?;
        if !login.has_login() {
            return Err(Failure::missing("no refresh token"));
        }
        let before = login.tokens().refresh_token;
        codex::refresh(ctx, &mut login).map_err(Failure::refresh)?;
        if self
            .load_codex(p)
            .is_ok_and(|again| again.tokens().refresh_token != before)
        {
            return Ok(());
        }
        self.save_codex(p, &login)?;
        self.note_refresh(
            p,
            &before,
            &login.tokens().refresh_token,
            login.identity().plan,
        );
        let live = codex::live_path();
        if codex::Auth::load(&live).is_ok_and(|l| l.tokens().refresh_token == before) {
            let _ = login.save(&live);
        }
        Ok(())
    }

    fn antigravity_usage(&self, ctx: &Ctx, p: &Profile, is_live: bool) -> Result<Report, Failure> {
        let agy = find_binary("agy").map_err(|_| {
            Failure::msg("agy CLI not installed (install to view Antigravity quota)")
        })?;
        if is_live {
            let sync =
                || self.locked(|| self.sync_back_antigravity(&antigravity::Target::default()));
            sync();
            let (rep, _) = antigravity::fetch_usage(ctx, &agy, None);
            if rep.is_ok() {
                sync();
            }
            return Ok(rep?);
        }
        let cred = self.load_antigravity(p)?;
        if !cred.has_login() {
            return Err(Failure::missing("no credentials stored"));
        }
        let before = cred.refresh_token();
        let (rep, refreshed) = antigravity::fetch_usage(ctx, &agy, Some(&cred));
        if let Some(fresh) = refreshed {
            // Fold the refreshed access token back, unless the login changed.
            self.locked(|| {
                let Ok(mut cur) = self.load_antigravity(p) else {
                    return;
                };
                if cur.refresh_token() != before || !cur.merge_refreshed(&fresh) {
                    return;
                }
                let _ = self.save_antigravity(p, &cur);
                if let Ok(mut prof) = self.vault.get(p.provider, &p.id) {
                    prof.last_refreshed_at = Some(Time::now());
                    prof.expired_since = None;
                    let _ = self.vault.save(&prof);
                }
            });
        }
        Ok(rep?)
    }

    /// Refreshes idle stored logins before their refresh tokens expire, marks
    /// authoritatively expired accounts, and prunes accounts expired longer
    /// than `prune_expired_days`.
    pub fn keep_alive(&self, ctx: &Ctx) -> KeepAliveResult {
        let mut res = KeepAliveResult::default();
        self.heal_live_claude(ctx);
        let live = self.live(ctx);
        let cache = Cache::load();
        for p in self.vault.all().unwrap_or_default() {
            let key = p.key();
            if !self.config.refresh_inactive && key != live.claude_key && key != live.codex_key {
                continue;
            }
            let prev = cache.get(&p.reference()).unwrap_or_default();
            let fp = self.profile_token_fp(&p);
            if prev.is_expired_for(&fp) {
                self.mark_expired(&p);
                continue;
            }
            if self.instance_running(&p) {
                continue;
            }
            let Some(outcome) = self.keep_profile_alive(ctx, &p, &live, &prev) else {
                continue;
            };
            match outcome {
                Ok(()) => res.refreshed.push(p.reference()),
                Err(f) if f.signed_out() || matches!(f, Failure::Expired(_)) => {
                    res.expired.push(p.reference());
                    cache.put(&p.reference(), self.failure_report(&p, None, f, &fp));
                }
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let _ = cache.save();
        res.pruned = self.prune_expired(self.config.prune_expired_days, false);
        res
    }

    /// Refreshes one idle login if it needs it; `None` when there was nothing
    /// to do.
    fn keep_profile_alive(
        &self,
        ctx: &Ctx,
        p: &Profile,
        live: &Live,
        prev: &Report,
    ) -> Option<Result<(), Failure>> {
        let now = Time::now();
        let since = |t: &Time| now.since(t);
        let res = match p.provider {
            Provider::Claude => {
                let is_live = p.key() == live.claude_key;
                if (is_live && live.claude_busy) || (!is_live && live.claude_unknown) {
                    return None;
                }
                let Some(o) = self
                    .load_claude(p)
                    .ok()
                    .map(|c| c.oauth)
                    .filter(|o| o.has_login())
                else {
                    self.mark_expired(p);
                    return None;
                };
                // Claude refresh tokens last about 5 days: refresh once expiry is
                // within 4, at most every 12 h. Without a known expiry, refresh
                // whenever the access token has run out.
                let expiry = o.refresh_expires_at();
                let needed = if expiry > 0 {
                    Time::from_unix_milli(expiry).until() <= (4 * DAY) as f64
                        && p.last_refreshed_at
                            .is_none_or(|t| t.is_zero() || since(&t) >= (12 * HOUR) as f64)
                } else {
                    o.access_expired()
                };
                if !needed || prev.refresh_backoff_until.is_some_and(|u| now.before(&u)) {
                    return None;
                }
                self.refresh_claude(
                    ctx,
                    &Attempt {
                        p,
                        is_live,
                        prev,
                        force: true,
                    },
                    true,
                )
            }
            Provider::Codex => {
                let is_live = p.key() == live.codex_key;
                if is_live && live.codex_busy {
                    return None;
                }
                let Some(login) = self.load_codex(p).ok().filter(codex::Auth::has_login) else {
                    self.mark_expired(p);
                    return None;
                };
                // Codex refresh tokens go stale after 8-14 days; refresh every 3.
                let last = login.last_refresh();
                if !last.is_zero() && since(&last) < (3 * DAY) as f64 {
                    return None;
                }
                self.refresh_codex(
                    ctx,
                    &Attempt {
                        p,
                        is_live,
                        prev,
                        force: false,
                    },
                    false,
                )
            }
            Provider::Antigravity => {
                // Google refresh tokens are long-lived; check every 4 days.
                if p.last_refreshed_at
                    .is_some_and(|t| since(&t) < (4 * DAY) as f64)
                {
                    return None;
                }
                let r = self.antigravity_usage(ctx, p, p.key() == live.agy_key);
                return Some(match r {
                    // Only the provider's own verdict marks an agy login expired here.
                    Err(Failure::Expired(e)) => Err(Failure::Other(e)),
                    r => r.map(|_| ()),
                });
            }
            Provider::Unknown => return None,
        };
        if res.is_ok() {
            self.clear_stale_usage(p);
            state::log_event(Event {
                at: now,
                kind: "refresh".into(),
                provider: p.provider.as_str().into(),
                profile: p.id.clone(),
                ok: true,
                message: format!(
                    "Kept {} login alive for {}",
                    p.provider.display_name(),
                    p.display()
                ),
            });
        }
        Some(res)
    }
}
