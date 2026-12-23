//! Ties the vault, live CLI stores, desktop apps, remotes and dial's runtime
//! state together: import, reconcile, switch, refresh, prune and meter.

mod antigravity;
mod claude;
mod codex;
mod creds;
mod desktop;
mod follow;
mod identity;
mod importers;
mod login;
mod remote;
mod run;
mod usage;

pub use claude::outdated_claude_cli;
pub use creds::{ClaudeCreds, Secret};
pub use desktop::{AlreadyMain, DesktopAccount, DesktopStatus, ReloadResult, SigninOptions, Where};
pub use identity::LiveProbe;
pub use importers::ImportResult;
pub use login::LoginOptions;
pub use remote::{remote_follows, ApplyRequest, ApplyResponse, Push, RemoteInfo, RemoteProfile};
pub use run::{claude_run_dir, find_binary};
pub use usage::{KeepAliveResult, UsageOptions};

use crate::ctx::Ctx;
use crate::lock::Lock;
use crate::state::{self, Config, Event};
use crate::time::{Time, DAY};
use crate::usage::{auth, Cache};
use crate::vault::{eq_fold, hex, Profile, Provider, Vault, PROVIDERS};
use crate::{fsutil, paths, tokens};
use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

/// The first Claude Code that re-reads its credential store when it changes;
/// older running sessions can write the previous login back at their next
/// refresh.
pub const MIN_LIVE_SWAP_VERSION: &str = "2.1.296";

pub struct Core {
    pub vault: Vault,
    pub config: Config,
    warnings: Mutex<Vec<String>>,
}

impl Default for Core {
    fn default() -> Self {
        Core::new()
    }
}

pub fn new_lineage() -> String {
    let mut b = [0u8; 8];
    fsutil::random(&mut b);
    hex(&b)
}

/// Renders subscriptionType + rateLimitTier, e.g. "max 5x".
pub fn claude_plan(sub: &str, tier: &str) -> String {
    let sub = sub.to_lowercase();
    let tier = tier.to_lowercase();
    match ["20x", "5x"]
        .into_iter()
        .find(|m| tier.contains(&format!("max_{m}")))
    {
        Some(m) if sub.is_empty() || sub == "max" => format!("max {m}"),
        Some(m) => format!("{sub} · max {m}"),
        None => sub,
    }
}

/// An expired profile removed by [`Core::prune_expired`].
#[derive(Clone, Debug, Serialize)]
pub struct PrunedProfile {
    pub provider: Provider,
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    pub expired_since: Time,
}

impl PrunedProfile {
    pub fn new(p: &Profile, expired_since: Time) -> PrunedProfile {
        PrunedProfile {
            provider: p.provider,
            id: p.id.clone(),
            label: p.display().to_string(),
            email: p.email.clone(),
            expired_since,
        }
    }
}

impl Core {
    pub fn new() -> Core {
        Core {
            vault: Vault::open(),
            config: Config::load(),
            warnings: Mutex::default(),
        }
    }

    /// Non-fatal notes for the caller to display.
    pub fn warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn warn(&self, msg: String) {
        self.warnings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(msg);
    }

    /// Serialises every mutation of live credentials or the vault.
    pub fn lock(&self) -> Result<Lock> {
        Lock::acquire(&paths::dial_home().join(".lock"), Duration::from_secs(30))
    }

    /// Runs `f` under the lock, or not at all when it cannot be taken.
    fn locked<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        let _lock = self.lock().ok()?;
        Some(f())
    }

    /// Removes any cached usage error or expired verdict for `p` whenever fresh
    /// or newer credentials are persisted (login, seed, import, sync).
    fn clear_stale_usage(&self, p: &Profile) {
        let cache = Cache::load();
        let key = p.reference();
        let Some(mut r) = cache.get(&key) else { return };
        let stale = !r.error.is_empty()
            || r.auth_state == auth::EXPIRED
            || r.auth_state == auth::LOGGED_OUT
            || r.refresh_backoff_until.is_some()
            || r.retry_after.is_some();
        if !stale {
            return;
        }
        if r.windows.is_empty() {
            cache.delete(&key);
        } else {
            r.error.clear();
            r.auth_state = auth::OK.into();
            r.stale = false;
            r.retry_after = None;
            r.refresh_backoff_until = None;
            r.refresh_failures = 0;
            r.token_fp = self.profile_token_fp(p);
            cache.put(&key, r);
        }
        let _ = cache.save();
    }

    /// Records `expired_since` on `p` if not already set, so the auto-prune
    /// countdown begins without resetting on later checks.
    fn mark_expired(&self, p: &Profile) {
        if let Ok(mut cur) = self.vault.get(p.provider, &p.id) {
            if cur.expired_since.is_none() {
                cur.expired_since = Some(Time::now());
                let _ = self.vault.save(&cur);
            }
        }
    }

    /// Clears `expired_since`, remembers the refresh token and adopts a newly
    /// reported plan.
    fn mark_healthy(&self, p: &Profile, refresh_fp: &str, new_plan: &str) -> Profile {
        let mut cur = self
            .vault
            .get(p.provider, &p.id)
            .unwrap_or_else(|_| p.clone());
        let mut changed = cur.expired_since.take().is_some();
        if !refresh_fp.is_empty() && !cur.has_refresh_fp(refresh_fp) {
            cur.remember_refresh_fp(refresh_fp);
            changed = true;
        }
        if !new_plan.is_empty() && !eq_fold(&cur.plan, new_plan) {
            cur.plan = new_plan.into();
            changed = true;
        }
        if changed {
            let _ = self.vault.save(&cur);
        }
        cur
    }

    /// The account key currently live in the default location (no network).
    pub fn live_key(&self, p: Provider) -> String {
        self.probe_live(&Ctx::background(), p, false).key
    }

    /// The id of the profile live in the default location (no network), or "".
    pub fn active_id(&self, p: Provider) -> String {
        self.probe_live(&Ctx::background(), p, false).profile_id
    }

    /// Switches the provider's CLI credential store to `prof` and records it.
    pub fn use_profile(&self, ctx: &Ctx, prof: &Profile) -> Result<()> {
        let _lock = self.lock()?;
        match prof.provider {
            Provider::Claude => self.use_claude(ctx, prof, &crate::claude::Target::default())?,
            Provider::Codex => self.use_codex(prof, &paths::codex_home())?,
            Provider::Antigravity => {
                self.use_antigravity(prof, &crate::antigravity::Target::default())?
            }
            Provider::Unknown => bail!("unknown provider {:?}", prof.provider.as_str()),
        }
        let now = Time::now();
        if let Ok(mut cur) = self.vault.get(prof.provider, &prof.id) {
            cur.last_used_at = Some(now);
            let _ = self.vault.save(&cur);
        }
        let provider = prof.provider.as_str();
        state::update(|s| {
            s.active.insert(provider.into(), prof.id.clone());
            s.switched.insert(provider.into(), now);
        });
        tokens::record_switch(provider, &prof.key(), now);
        state::log_event(Event {
            at: now,
            kind: "switch".into(),
            provider: provider.into(),
            profile: prof.id.clone(),
            ok: true,
            message: format!(
                "Switched {} to {}",
                prof.provider.display_name(),
                prof.display()
            ),
        });
        Ok(())
    }

    /// Removes `p` from the vault with its usage cache entry, idle isolated run
    /// directory and stale Codex desktop home.
    pub fn delete_profile(&self, p: &Profile) -> Result<()> {
        self.vault.delete(p.provider, &p.id)?;
        let cache = Cache::load();
        cache.delete(&p.reference());
        let _ = cache.save();
        match p.provider {
            Provider::Claude if !self.instance_running(p) => {
                let _ = fsutil::remove_all(&claude_run_dir(&p.id));
            }
            Provider::Codex if !self.codex_home_busy(p) => {
                let _ = fsutil::remove_all(&crate::desktop::codex_home::root(&p.id));
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether `p` is logged out, or its cached report says its current token
    /// was rejected.
    pub fn is_expired(&self, cache: &Cache, p: &Profile) -> bool {
        !self.profile_has_login(p)
            || cache
                .get(&p.reference())
                .is_some_and(|r| r.is_expired_for(&self.profile_token_fp(p)))
    }

    pub fn active_ids(&self) -> BTreeMap<Provider, String> {
        PROVIDERS
            .into_iter()
            .map(|p| (p, self.active_id(p)))
            .collect()
    }

    /// Removes profiles that have stayed expired or logged out for at least
    /// `max_days`. Active CLI profiles and profiles with running desktop
    /// windows are never removed automatically.
    pub fn prune_expired(&self, max_days: i64, dry_run: bool) -> Vec<PrunedProfile> {
        if max_days <= 0 {
            return Vec::new();
        }
        let active = self.active_ids();
        let cache = Cache::load();
        let now = Time::now();
        let mut pruned = Vec::new();
        for mut p in self.vault.all().unwrap_or_default() {
            if active.get(&p.provider) == Some(&p.id) || self.instance_running(&p) {
                continue;
            }
            if !self.is_expired(&cache, &p) {
                if p.expired_since.is_some() && !dry_run {
                    p.expired_since = None;
                    let _ = self.vault.save(&p);
                }
                continue;
            }
            let Some(since) = p.expired_since else {
                if !dry_run {
                    self.mark_expired(&p);
                }
                continue;
            };
            if now.since(&since) < (max_days * DAY) as f64 {
                continue;
            }
            // Never delete a Claude account currently open in a desktop window.
            if p.provider == Provider::Claude && paths::is_mac() && self.where_desktop(&p).running {
                continue;
            }
            pruned.push(PrunedProfile::new(&p, since));
            if !dry_run {
                let _ = self.delete_profile(&p);
                state::log_event(Event {
                    at: now,
                    kind: "prune".into(),
                    provider: p.provider.as_str().into(),
                    profile: p.id.clone(),
                    ok: true,
                    message: format!(
                        "Removed {} ({}): expired for {max_days}+ days without sign-in",
                        p.display(),
                        p.provider.display_name()
                    ),
                });
            }
        }
        pruned
    }
}

/// The profile fields every update of a stored login sets.
fn note_new_login(p: &mut Profile, refresh_fp: &str) {
    p.remember_refresh_fp(refresh_fp);
    p.expired_since = None;
    p.last_refreshed_at = Some(Time::now());
}

/// Applies a login of another token family (or the same one) to `p`.
fn note_lineage(p: &mut Profile, lineage: &str, same_family: bool) {
    if !lineage.is_empty() {
        p.lineage = lineage.into();
    }
    if !same_family {
        p.last_auth_at = Some(Time::now());
        p.cooldown_until = None;
    }
}

fn or_new_lineage(lineage: &str) -> String {
    if lineage.is_empty() {
        new_lineage()
    } else {
        lineage.into()
    }
}
