//! Which account does a live Claude credential belong to?
//!
//! Claude Code stores the login (keychain or .credentials.json) separately from
//! oauthAccount in .claude.json, and Claude Desktop's built-in Claude Code can
//! rewrite .claude.json from another window. Identity is therefore established
//! from the credential itself, never trusting .claude.json alone:
//!
//! 1. an exact refresh- or access-token match against a vault profile;
//! 2. a historical refresh-token fingerprint (`prev_refresh_fps`), handling
//!    one-step rotations;
//! 3. a persistent fingerprint cache (~/.dial/identity.json, kept 30 days so an
//!    expired 8 h access token does not make the active indicator vanish);
//! 4. with `network` and an unexpired access token, GET /api/oauth/profile,
//!    cached for 30 days under both fingerprints.

use super::Core;
use crate::claude::{self, Account, OAuth, Target};
use crate::codex::{self, Auth};
use crate::ctx::Ctx;
use crate::gojson::{is_zero_i64, raw_text, Raw};
use crate::time::{Time, DAY};
use crate::vault::{token_fp, Profile, Provider};
use crate::{antigravity, fsutil, paths, procs, ui};
use anyhow::Result;
use base64::prelude::{Engine, BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Identity {
    /// "claude:<account>/<org>", "" when unknown.
    pub key: String,
    /// The stored profile with this key.
    pub profile: Option<Profile>,
    /// oauthAccount of the identified account.
    pub account: Option<Raw>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Entry {
    key: String,
    /// Base64 of the oauthAccount JSON.
    #[serde(skip_serializing_if = "String::is_empty")]
    account: String,
    /// Unix milliseconds.
    #[serde(skip_serializing_if = "is_zero_i64")]
    cached_at: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    until: i64,
}

type IdCache = BTreeMap<String, Entry>;

const RETENTION_MS: i64 = 30 * DAY * 1000;

static CACHE_LOCK: Mutex<()> = Mutex::new(());

fn cache_path() -> PathBuf {
    paths::dial_home().join("identity.json")
}

fn load_cache() -> IdCache {
    fsutil::read_json(&cache_path()).unwrap_or_default()
}

pub(super) fn record_claude_identity(o: &OAuth, key: &str, acct: Option<&Raw>) {
    let fps = [
        ("r:", token_fp(&o.refresh_token())),
        ("a:", token_fp(&o.access_token())),
    ];
    if key.is_empty() || fps.iter().all(|(_, fp)| fp.is_empty()) {
        return;
    }
    let now = Time::now().unix_milli();
    let entry = Entry {
        key: key.into(),
        account: acct.map_or_else(String::new, |a| BASE64_STANDARD.encode(a.get())),
        cached_at: now,
        until: o.expires_at(),
    };
    let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cache = load_cache();
    for (prefix, fp) in fps.iter().filter(|(_, fp)| !fp.is_empty()) {
        cache.insert(format!("{prefix}{fp}"), entry.clone());
    }
    cache.retain(|_, e| {
        let ts = if e.cached_at == 0 {
            e.until
        } else {
            e.cached_at
        };
        ts <= 0 || ts >= now - RETENTION_MS
    });
    let _ = fsutil::write_json(&cache_path(), &cache, 0o600);
}

fn cached_identity(refresh_fp: &str, access_fp: &str) -> Option<Entry> {
    let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cache = load_cache();
    let mut take = |prefix: &str, fp: &str| {
        if fp.is_empty() {
            return None;
        }
        cache
            .remove(&format!("{prefix}{fp}"))
            .filter(|e| !e.key.is_empty())
    };
    take("r:", refresh_fp)
        .or_else(|| take("a:", access_fp))
        .or_else(|| take("", access_fp))
}

/// The exact state of a provider's live CLI credential store.
#[derive(Clone, Debug, Default, Serialize)]
pub struct LiveProbe {
    /// "active" (matches a vault profile), "unsaved" (valid login not in the
    /// vault), "signed_out", "unidentified" (a login whose owner is unknown),
    /// "env" (overridden by an API key variable) or "error" (unreadable).
    pub state: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub env_var: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl LiveProbe {
    fn state(state: &'static str) -> LiveProbe {
        LiveProbe {
            state,
            ..LiveProbe::default()
        }
    }
    fn env(var: &str) -> LiveProbe {
        LiveProbe {
            env_var: var.into(),
            ..LiveProbe::state("env")
        }
    }
    fn error(e: &anyhow::Error) -> LiveProbe {
        LiveProbe {
            error: ui::error_text(e),
            ..LiveProbe::state("error")
        }
    }
    /// A login with a known key: active when stored, unsaved otherwise.
    fn login(key: String, profile: Option<Profile>, live_email: String) -> LiveProbe {
        match profile {
            Some(p) => LiveProbe {
                profile_id: p.id,
                key,
                email: p.email,
                ..LiveProbe::state("active")
            },
            None => LiveProbe {
                key,
                email: live_email,
                ..LiveProbe::state("unsaved")
            },
        }
    }
}

impl Core {
    /// Resolves the account behind `o` without trusting .claude.json. Without
    /// `network` it never blocks.
    pub(super) fn identify_claude(&self, ctx: &Ctx, o: &OAuth, network: bool) -> Identity {
        if !o.has_login() {
            return Identity::default();
        }
        let (refresh, access) = (o.refresh_token(), o.access_token());
        let (refresh_fp, access_fp) = (token_fp(&refresh), token_fp(&access));
        let known = |p: Profile, account| Identity {
            key: p.key(),
            profile: Some(p),
            account,
        };

        let list = self.vault.list_or_empty(Provider::Claude);
        for p in &list {
            let Ok(cr) = self.load_claude(p) else {
                continue;
            };
            if cr.oauth.has_login()
                && (cr.oauth.refresh_token() == refresh
                    || (!access.is_empty() && cr.oauth.access_token() == access))
            {
                return known(p.clone(), cr.account);
            }
        }
        if let Some(p) = list.into_iter().find(|p| p.has_refresh_fp(&refresh_fp)) {
            let account = self.load_claude(&p).ok().and_then(|c| c.account);
            return known(p, account);
        }
        if let Some(e) = cached_identity(&refresh_fp, &access_fp) {
            let account = BASE64_STANDARD
                .decode(&e.account)
                .ok()
                .and_then(|b| raw_text(std::str::from_utf8(&b).ok()?).ok());
            return Identity {
                profile: self.vault.find_by_key(Provider::Claude, &e.key),
                key: e.key,
                account,
            };
        }
        if !network || o.access_expired() {
            return Identity::default();
        }
        let ctx = ctx.with_timeout(Duration::from_secs(10));
        let prof = match claude::fetch_profile(&ctx, o) {
            Ok(p) if !p.account.uuid.is_empty() && !p.organization.uuid.is_empty() => p,
            _ => return Identity::default(),
        };
        let account = claude::account_from_profile(&prof);
        let key = format!("claude:{}/{}", prof.account.uuid, prof.organization.uuid);
        record_claude_identity(o, &key, Some(&account));
        Identity {
            profile: self.vault.find_by_key(Provider::Claude, &key),
            key,
            account: Some(account),
        }
    }

    /// An expired login in the default store that nothing can identify, unless
    /// a claude CLI is running (it will refresh its own login).
    fn unidentified_expired_login(&self, ctx: &Ctx, t: &Target) -> Option<OAuth> {
        let o = t.read_oauth().ok()?;
        let stuck = o.has_login()
            && o.access_expired()
            && self.identify_claude(ctx, &o, false).key.is_empty()
            && procs::claude_clis(&procs::list()).is_empty();
        stuck.then_some(o)
    }

    /// Resolves an expired CLI login dial can't identify by doing what Claude
    /// Code would do on its next run: refreshing it in place while no claude
    /// CLI is running, then writing back and syncing.
    pub(super) fn heal_live_claude(&self, ctx: &Ctx) {
        let t = Target::default();
        if self.unidentified_expired_login(ctx, &t).is_none() {
            return;
        }
        let Ok(_lock) = self.lock() else { return };
        let Some(mut o) = self.unidentified_expired_login(ctx, &t) else {
            return;
        };
        let before = o.refresh_token();
        if claude::refresh(ctx, &mut o).is_err() {
            return;
        }
        // Only write back if the live store wasn't changed while refreshing.
        if t.read_oauth()
            .is_ok_and(|cur| cur.refresh_token() == before)
            && t.write_oauth(&o).is_err()
        {
            return;
        }
        self.sync_back_claude(ctx, &t);
    }

    /// Reads target `t`'s login and identifies it.
    pub(super) fn live_claude(
        &self,
        ctx: &Ctx,
        t: &Target,
        network: bool,
    ) -> Result<(OAuth, Identity)> {
        let o = t.read_oauth()?;
        let id = self.identify_claude(ctx, &o, network);
        Ok((o, id))
    }

    /// The account key of the Claude login in target `t` (no network).
    pub fn live_key_for(&self, t: &Target) -> String {
        self.live_claude(&Ctx::background(), t, false)
            .map_or_else(|_| String::new(), |(_, id)| id.key)
    }

    /// Inspects the live CLI credential store without mutating it.
    pub fn probe_live(&self, ctx: &Ctx, prov: Provider, network: bool) -> LiveProbe {
        match prov {
            Provider::Claude => self.probe_claude(ctx, network),
            Provider::Codex => self.probe_codex(),
            Provider::Antigravity => self.probe_antigravity(),
            Provider::Unknown => LiveProbe::state("signed_out"),
        }
    }

    fn probe_claude(&self, ctx: &Ctx, network: bool) -> LiveProbe {
        match self.live_claude(ctx, &Target::default(), network) {
            Err(e) => LiveProbe::error(&e),
            Ok((o, _)) if !o.has_login() => LiveProbe::state("signed_out"),
            Ok((_, id)) if id.key.is_empty() => LiveProbe::state("unidentified"),
            Ok((_, id)) => LiveProbe::login(
                id.key,
                id.profile,
                Account::parse(id.account.as_ref()).email,
            ),
        }
    }

    fn probe_codex(&self) -> LiveProbe {
        let Ok(a) = Auth::load(&codex::live_path()) else {
            return LiveProbe::state("signed_out");
        };
        if !a.has_login() {
            return if a.api_key().is_empty() {
                LiveProbe::state("signed_out")
            } else {
                LiveProbe::env("OPENAI_API_KEY")
            };
        }
        let id = a.identity();
        if id.user_id.is_empty() || id.account_id.is_empty() {
            return LiveProbe {
                email: id.email,
                ..LiveProbe::state("unidentified")
            };
        }
        let key = id.key();
        let profile = self.vault.find_by_key(Provider::Codex, &key);
        LiveProbe::login(key, profile, id.email)
    }

    fn probe_antigravity(&self) -> LiveProbe {
        if let Some(var) = antigravity::active_env_auth() {
            return LiveProbe::env(var);
        }
        let cred = match antigravity::Target::default().read() {
            Ok(c) if c.has_login() => c,
            Ok(_) => return LiveProbe::state("signed_out"),
            Err(e) if antigravity::is(&e, antigravity::AgyError::NoLogin) => {
                return LiveProbe::state("signed_out")
            }
            Err(e) => return LiveProbe::error(&e),
        };
        let key = cred.key();
        if key.is_empty() {
            return LiveProbe::state("unidentified");
        }
        let profile = self.vault.find_by_key(Provider::Antigravity, &key);
        LiveProbe::login(key, profile, cred.email())
    }
}
