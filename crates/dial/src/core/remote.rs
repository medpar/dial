//! Accounts on other machines: what this host reports and accepts as a
//! remote, and driving the remotes in the config.

use super::{find_binary, ClaudeCreds, Core, LoginOptions, Secret};
use crate::antigravity::Credential;
use crate::claude::{Account, OAuth};
use crate::codex::Auth;
use crate::ctx::Ctx;
use crate::gojson::{self, is_false, Raw};
use crate::state::{self, Event, Remote, SyncResult};
use crate::time::Time;
use crate::usage::{auth, Cache};
use crate::vault::{eq_fold, Profile, Provider, PROVIDERS};
use crate::{paths, remote, ui};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteProfile {
    pub provider: Provider,
    pub id: String,
    pub key: String,
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lineage: String,
    pub active: bool,
    pub logged_in: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_since: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_refreshed_at: Option<Time>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteInfo {
    pub version: String,
    pub host: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub os: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arch: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub clis: BTreeMap<String, bool>,
    pub profiles: Vec<RemoteProfile>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Push {
    pub profile: Profile,
    pub secret: Secret,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ApplyRequest {
    pub provider: Provider,
    pub key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub activate: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub seed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub remove: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub force: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<Push>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ApplyResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_id: String,
    #[serde(skip_serializing_if = "is_false")]
    pub missing: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub expired: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl ApplyResponse {
    pub fn failed(message: impl Into<String>) -> ApplyResponse {
        ApplyResponse {
            message: message.into(),
            ..ApplyResponse::default()
        }
    }
}

/// Whether `r` follows switches of provider `p`.
pub fn remote_follows(r: &Remote, p: Provider) -> bool {
    r.providers.is_empty()
        || r.providers
            .iter()
            .any(|x| Provider::parse(x) == Some(p) || eq_fold(x, p.as_str()))
}

fn sync_key(r: &Remote, p: Provider) -> String {
    format!("{}:{p}", r.name)
}

/// The part of a pushed credential every provider's branch checks.
fn required<T>(raw: Option<&Raw>, parse: impl Fn(&Raw) -> Result<T>, what: &str) -> Result<T> {
    raw.and_then(|r| parse(r).ok())
        .ok_or_else(|| anyhow!("pushed {what}"))
}

const MISMATCH: &str = "pushed credentials do not match the requested account";

impl Core {
    /// Describes this host for a remote caller (never includes secrets).
    pub fn info(&self, version: &str) -> RemoteInfo {
        let clis = [
            ("claude", "claude"),
            ("codex", "codex"),
            ("antigravity", "agy"),
        ];
        let cache = Cache::load();
        let mut profiles = Vec::new();
        for prov in PROVIDERS {
            let live = self.live_key(prov);
            for p in self.vault.list_or_empty(prov) {
                let logged_in = self.profile_has_login(&p);
                let fp = self.profile_token_fp(&p);
                let (state, error) = match cache.get(&p.reference()) {
                    _ if !logged_in => (auth::LOGGED_OUT, String::new()),
                    Some(r) if r.is_expired_for(&fp) => (auth::EXPIRED, r.error),
                    Some(r)
                        if r.auth_state == auth::OK
                            || (r.error.is_empty() && !r.fetched_at.is_zero()) =>
                    {
                        (auth::OK, String::new())
                    }
                    Some(r) if r.auth_state == auth::ERROR => (auth::ERROR, r.error),
                    _ => (auth::UNKNOWN, String::new()),
                };
                let key = p.key();
                profiles.push(RemoteProfile {
                    provider: prov,
                    label: p.display().to_string(),
                    active: !live.is_empty() && eq_fold(&key, &live),
                    key,
                    logged_in,
                    auth_state: state.into(),
                    auth_error: error,
                    id: p.id,
                    email: p.email,
                    plan: p.plan,
                    lineage: p.lineage,
                    expired_since: p.expired_since,
                    last_refreshed_at: p.last_refreshed_at,
                });
            }
        }
        RemoteInfo {
            version: version.into(),
            host: paths::hostname(),
            os: paths::goos().into(),
            arch: paths::goarch().into(),
            clis: clis
                .iter()
                .map(|(k, bin)| (k.to_string(), find_binary(bin).is_ok()))
                .collect(),
            profiles,
        }
    }

    /// Handles a remote caller's request on this host.
    pub fn apply(&self, ctx: &Ctx, req: &ApplyRequest) -> ApplyResponse {
        let mut found = self.vault.find_by_key(req.provider, &req.key);
        if req.remove {
            let Some(p) = found else {
                return ApplyResponse {
                    ok: true,
                    ..ApplyResponse::failed("already absent")
                };
            };
            return match self.delete_profile(&p) {
                Ok(()) => ApplyResponse {
                    ok: true,
                    profile_id: p.id,
                    ..ApplyResponse::failed("removed")
                },
                Err(e) => ApplyResponse::failed(ui::error_text(&e)),
            };
        }
        if let Some(push) = &req.push {
            match self.accept_push(req, push, found) {
                Ok(p) => found = Some(p),
                Err(e) => return ApplyResponse::failed(ui::error_text(&e)),
            }
        }
        let Some(p) = found else {
            let msg = format!("no {} login for {} on this host", req.provider, req.label);
            return ApplyResponse {
                missing: true,
                ..ApplyResponse::failed(msg)
            };
        };
        // Only an authoritative expiry of the current token blocks activation.
        if req.activate && req.push.is_none() && !req.force {
            let fp = self.profile_token_fp(&p);
            if Cache::load()
                .get(&p.reference())
                .is_some_and(|r| r.is_expired_for(&fp))
            {
                let msg = format!(
                    "{} login for {} expired on this host",
                    req.provider, req.label
                );
                return ApplyResponse {
                    missing: true,
                    expired: true,
                    profile_id: p.id,
                    ..ApplyResponse::failed(msg)
                };
            }
        }
        if req.activate {
            if let Err(e) = self.use_profile(ctx, &p) {
                return ApplyResponse {
                    profile_id: p.id,
                    ..ApplyResponse::failed(ui::error_text(&e))
                };
            }
        }
        ApplyResponse {
            ok: true,
            profile_id: p.id,
            ..ApplyResponse::default()
        }
    }

    /// Stores a pushed login. A login of another token family never replaces
    /// this host's own unless the caller is seeding.
    fn accept_push(
        &self,
        req: &ApplyRequest,
        push: &Push,
        existing: Option<Profile>,
    ) -> Result<Profile> {
        let _lock = self.lock()?;
        let lineage = &push.profile.lineage;
        let origin = if req.from.is_empty() {
            "remote".into()
        } else {
            format!("remote:{}", req.from)
        };
        let foreign = existing.filter(|p| !req.seed && p.lineage != *lineage);
        let secret = &push.secret;
        let bytes = |r: &Raw| r.get().as_bytes().to_vec();
        let p = match req.provider {
            Provider::Claude => {
                let oauth = required(
                    secret.claude.as_ref(),
                    |r| OAuth::parse(Some(r)),
                    "Claude credentials are empty",
                )?;
                if !oauth.has_login() {
                    bail!("pushed Claude credentials are empty");
                }
                let cr = ClaudeCreds {
                    oauth,
                    account: secret.account.clone(),
                };
                let acct = Account::parse(cr.account.as_ref());
                if acct.key() != req.key {
                    bail!(MISMATCH);
                }
                if let Some(p) = foreign {
                    return Ok(p);
                }
                self.store_claude(
                    &cr.oauth,
                    cr.account.as_ref(),
                    &acct,
                    &req.label,
                    &origin,
                    lineage,
                )?
                .0
            }
            Provider::Codex => {
                let a = required(
                    secret.codex.as_ref(),
                    |r| Auth::parse(&bytes(r)),
                    "Codex auth is empty",
                )?;
                if !a.has_login() {
                    bail!("pushed Codex auth is empty");
                }
                if a.identity().key() != req.key {
                    bail!(MISMATCH);
                }
                if let Some(p) = foreign {
                    return Ok(p);
                }
                self.import_codex(&a, &req.label, &origin, lineage)?.0
            }
            Provider::Antigravity => {
                let cred = required(
                    secret.antigravity.as_ref(),
                    |r| Credential::parse(&bytes(r)),
                    "Antigravity credentials are empty",
                )?;
                if !cred.has_login() {
                    bail!("pushed Antigravity credentials are empty");
                }
                if !eq_fold(&cred.key(), &req.key) {
                    bail!(MISMATCH);
                }
                if let Some(p) = foreign {
                    return Ok(p);
                }
                self.import_antigravity(&cred, &req.label, &origin, lineage)?
                    .0
            }
            Provider::Unknown => bail!("unknown provider"),
        };
        self.clear_stale_usage(&p);
        Ok(p)
    }

    /// The configured remote called `name`.
    pub fn remote(&self, name: &str) -> Result<Remote> {
        let found = self.config.remotes.iter().find(|r| r.name == name).cloned();
        found.ok_or_else(|| anyhow!("no remote named {name:?}"))
    }

    fn call_apply(&self, ctx: &Ctx, r: &Remote, req: &ApplyRequest) -> Result<ApplyResponse> {
        let body = gojson::to_compact(req)?;
        let args = ["remote-agent", "apply"];
        let res = remote::run(
            ctx,
            r,
            &args,
            Some(body.as_bytes()),
            Duration::from_secs(40),
        );
        // A refusal exits non-zero but still explains itself on stdout.
        let (out, err) = match res {
            Ok(out) => (out, None),
            Err(e) => (e.stdout, Some(e.err)),
        };
        match gojson::from_slice::<ApplyResponse>(&out) {
            Ok(resp) if resp.ok || !resp.message.is_empty() => Ok(resp),
            _ => Err(err.unwrap_or_else(|| anyhow!("{}: unexpected reply from dial", r.name))),
        }
    }

    pub fn remote_info(&self, ctx: &Ctx, r: &Remote) -> Result<RemoteInfo> {
        let out = remote::run(
            ctx,
            r,
            &["remote-agent", "info"],
            None,
            Duration::from_secs(20),
        )?;
        gojson::from_slice(&out).map_err(|_| anyhow!("{}: unexpected reply from dial", r.name))
    }

    fn request(&self, p: &Profile, activate: bool) -> ApplyRequest {
        ApplyRequest {
            provider: p.provider,
            key: p.key(),
            label: p.display().into(),
            activate,
            from: paths::hostname(),
            ..ApplyRequest::default()
        }
    }

    /// Activates `p` on one remote, even if it does not follow switches.
    pub fn remote_use(&self, ctx: &Ctx, r: &Remote, p: &Profile) -> SyncResult {
        let mut res = SyncResult {
            remote: r.name.clone(),
            at: Time::now(),
            profile_id: p.id.clone(),
            ..SyncResult::default()
        };
        match self.call_apply(ctx, r, &self.request(p, true)) {
            Err(e) => res.message = ui::error_text(&e),
            Ok(resp) if resp.missing => {
                res.missing = true;
                res.expired = resp.expired || resp.message.contains("expired");
                let what = if res.expired {
                    "login expired"
                } else {
                    "not yet set up"
                };
                res.message = format!("{} {what} on {}", p.display(), r.name);
            }
            Ok(resp) if !resp.ok => res.message = resp.message,
            Ok(resp) => {
                res.ok = true;
                res.profile_id = resp.profile_id;
                res.message = p.display().into();
            }
        }
        state::update(|s| {
            s.sync.insert(sync_key(r, p.provider), res.clone());
        });
        res
    }

    /// Deletes an account from remote `r`.
    pub fn remote_remove_profile(
        &self,
        ctx: &Ctx,
        r: &Remote,
        prov: Provider,
        key: &str,
    ) -> Result<ApplyResponse> {
        let req = ApplyRequest {
            provider: prov,
            key: key.into(),
            remove: true,
            ..ApplyRequest::default()
        };
        self.call_apply(ctx, r, &req)
    }

    /// Makes every auto remote following `p`'s provider switch to `p`.
    pub fn sync_remotes(&self, ctx: &Ctx, p: &Profile) -> Vec<SyncResult> {
        std::thread::scope(|s| {
            let jobs: Vec<_> = self
                .config
                .remotes
                .iter()
                .filter(|r| r.auto && remote_follows(r, p.provider))
                .map(|r| s.spawn(move || self.remote_use(ctx, r, p)))
                .collect();
            jobs.into_iter()
                .map(|j| j.join().unwrap_or_default())
                .collect()
        })
    }

    /// Mints a fresh login for `p` here (browser) and installs it on `r` as its
    /// own independent token family. Nothing changes in the local vault.
    pub fn seed(
        &self,
        ctx: &Ctx,
        r: &Remote,
        p: &Profile,
        mut opt: LoginOptions,
        activate: bool,
    ) -> Result<ApplyResponse> {
        if opt.email.is_empty() {
            opt.email = p.email.clone();
        }
        let (meta, secret) = self.mint(ctx, p.provider, &opt)?;
        if !eq_fold(&meta.key(), &p.key()) {
            bail!(
                "you signed in as {}, expected {}; sign in to the matching account and retry",
                meta.email,
                p.email
            );
        }
        opt.emitter
            .status(&format!("Installing login on {}…", r.name));
        let push = Some(Push {
            profile: meta,
            secret,
        });
        let req = ApplyRequest {
            seed: true,
            push,
            ..self.request(p, activate)
        };
        let resp = self.call_apply(ctx, r, &req)?;
        if resp.ok {
            if activate {
                let res = SyncResult {
                    remote: r.name.clone(),
                    at: Time::now(),
                    ok: true,
                    profile_id: resp.profile_id.clone(),
                    message: p.display().into(),
                    ..SyncResult::default()
                };
                state::update(|s| {
                    s.sync.insert(sync_key(r, p.provider), res);
                });
            }
            state::log_event(Event {
                at: Time::now(),
                kind: "remote".into(),
                provider: p.provider.as_str().into(),
                profile: p.id.clone(),
                ok: true,
                message: format!(
                    "Seeded {} ({}) to {}",
                    p.display(),
                    p.provider.display_name(),
                    r.name
                ),
            });
        }
        Ok(resp)
    }

    /// Copies this host's login for `p` to `r` (same token family). Prefer
    /// [`Core::seed`] when both machines may use the account concurrently.
    pub fn share(
        &self,
        ctx: &Ctx,
        r: &Remote,
        p: &Profile,
        activate: bool,
    ) -> Result<ApplyResponse> {
        let push = Some(Push {
            profile: p.clone(),
            secret: self.export_secret(p)?,
        });
        self.call_apply(
            ctx,
            r,
            &ApplyRequest {
                seed: true,
                push,
                ..self.request(p, activate)
            },
        )
    }
}
