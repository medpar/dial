//! Reads, writes, refreshes and meters OpenAI Codex logins (the auth.json used
//! by both the Codex CLI and the Codex desktop app).

use crate::ctx::Ctx;
use crate::gojson::{self, RawMap};
use crate::usage::{self, Extra, Report};
use crate::{fsutil, httpx, jwt, paths, time, time::Time};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub const AUTH_FILE: &str = "auth.json";
const AUTH_CLAIM: &str = "https://api.openai.com/auth";
pub const USER_AGENT: &str = "codex_cli_rs/0.171.0 (dial)";
const REFRESH_AGE: f64 = (8 * time::DAY) as f64;

/// auth.json. `raw` keeps unknown top-level keys intact on rewrite.
#[derive(Clone, Debug, Default)]
pub struct Auth {
    pub raw: RawMap,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub account_id: String,
}

/// What the id_token says about the login.
#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub email: String,
    pub name: String,
    pub user_id: String,
    pub account_id: String,
    pub plan: String,
    pub active_until: String,
}

impl Identity {
    /// Matches `vault::Profile::key` for codex profiles.
    pub fn key(&self) -> String {
        format!("codex:{}/{}", self.user_id, self.account_id)
    }
}

/// The auth.json the CLI and desktop app read.
pub fn live_path() -> PathBuf {
    paths::codex_home().join(AUTH_FILE)
}

fn claim(m: &Map<String, Value>, k: &str) -> String {
    m.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

impl Auth {
    pub fn parse(data: &[u8]) -> Result<Auth> {
        Ok(Auth {
            raw: gojson::raw_map(data)?,
        })
    }

    pub fn load(path: &Path) -> Result<Auth> {
        Auth::parse(&fsutil::read(path)?)
    }

    pub fn text(&self) -> Result<String> {
        gojson::to_pretty(&self.raw)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        fsutil::write_atomic(path, self.text()?.as_bytes(), 0o600)
    }

    pub fn tokens(&self) -> Tokens {
        gojson::field(&self.raw, "tokens").unwrap_or_default()
    }

    pub fn set_tokens(&mut self, t: &Tokens) {
        self.raw.insert("tokens".into(), gojson::raw(t));
    }

    pub fn api_key(&self) -> String {
        gojson::str_field(&self.raw, "OPENAI_API_KEY")
    }

    /// The CLI's own refresh timestamp, used to pick the newest copy of a
    /// token family. Zero when absent.
    pub fn last_refresh(&self) -> Time {
        Time::parse(&gojson::str_field(&self.raw, "last_refresh")).unwrap_or_default()
    }

    fn set_last_refresh(&mut self, t: Time) {
        self.raw
            .insert("last_refresh".into(), gojson::raw(&t.utc().rfc3339_nano()));
    }

    /// Whether this auth carries a ChatGPT login.
    pub fn has_login(&self) -> bool {
        !self.tokens().refresh_token.is_empty()
    }

    pub fn identity(&self) -> Identity {
        let t = self.tokens();
        let mut id = Identity {
            account_id: t.account_id,
            ..Identity::default()
        };
        let Some(c) = jwt::claims(&t.id_token) else {
            return id;
        };
        id.email = claim(&c, "email");
        id.name = claim(&c, "name");
        if let Some(Value::Object(au)) = c.get(AUTH_CLAIM) {
            id.user_id = claim(au, "chatgpt_user_id");
            if id.user_id.is_empty() {
                id.user_id = claim(au, "user_id");
            }
            let account = claim(au, "chatgpt_account_id");
            if !account.is_empty() {
                id.account_id = account;
            }
            id.plan = claim(au, "chatgpt_plan_type");
            id.active_until = claim(au, "chatgpt_subscription_active_until");
        }
        if id.user_id.is_empty() {
            id.user_id = claim(&c, "sub");
        }
        id
    }

    /// Mirrors the CLI: refresh when the access token is about to expire or
    /// the last refresh is older than eight days.
    pub fn needs_refresh(&self) -> bool {
        let exp = jwt::exp(&self.tokens().access_token);
        if exp > 0 && Time::from_unix(exp).until() < 600.0 {
            return true;
        }
        let last = self.last_refresh();
        !last.is_zero() && last.elapsed() > REFRESH_AGE
    }

    /// Whether the access token can no longer be used.
    pub fn access_expired(&self) -> bool {
        let exp = jwt::exp(&self.tokens().access_token);
        exp > 0 && Time::from_unix(exp).until() < 60.0
    }
}

/// Exchanges the refresh token for new tokens. OpenAI rotates refresh tokens,
/// so the caller must persist the result before anything else uses the old
/// copy.
pub fn refresh(ctx: &Ctx, a: &mut Auth) -> Result<()> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Resp {
        id_token: String,
        access_token: String,
        refresh_token: String,
    }
    let mut t = a.tokens();
    if t.refresh_token.is_empty() {
        bail!("no refresh token");
    }
    let body = json!({
        "client_id": CLIENT_ID,
        "grant_type": "refresh_token",
        "refresh_token": t.refresh_token,
        "scope": "openid profile email",
    });
    let resp: Resp = httpx::post(ctx, TOKEN_URL, &[("User-Agent", USER_AGENT)], &body)
        .context("codex token refresh")?;
    for (new, cur) in [
        (resp.id_token, &mut t.id_token),
        (resp.access_token, &mut t.access_token),
        (resp.refresh_token, &mut t.refresh_token),
    ] {
        if !new.is_empty() {
            *cur = new;
        }
    }
    a.set_tokens(&t);
    a.set_last_refresh(Time::now());
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct UsageWindow {
    used_percent: f64,
    limit_window_seconds: i64,
    reset_after_seconds: i64,
    reset_at: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RateLimit {
    limit_reached: bool,
    primary_window: Option<UsageWindow>,
    secondary_window: Option<UsageWindow>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Credits {
    has_credits: bool,
    unlimited: bool,
    balance: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ResetCredits {
    available_count: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct UsageResp {
    email: String,
    plan_type: String,
    rate_limit: Option<RateLimit>,
    code_review_rate_limit: Option<RateLimit>,
    credits: Option<Credits>,
    rate_limit_reset_credits: Option<ResetCredits>,
}

impl UsageWindow {
    fn into_window(self, prefix: &str) -> usage::Window {
        let (key, label) = usage::window_label(self.limit_window_seconds);
        let resets_at = if self.reset_at > 0 {
            Some(Time::from_unix(self.reset_at))
        } else if self.reset_after_seconds > 0 {
            Some(Time::now().add_secs(self.reset_after_seconds).utc())
        } else {
            None
        };
        usage::Window {
            key: format!("{prefix}{key}"),
            label: if prefix.is_empty() {
                label
            } else {
                format!("Code review · {}", label.to_lowercase())
            },
            used_percent: self.used_percent,
            window_seconds: self.limit_window_seconds,
            resets_at,
            ..usage::Window::default()
        }
    }
}

/// Calls the same endpoint the Codex CLI uses for /status.
pub fn fetch_usage(ctx: &Ctx, a: &Auth) -> Result<Report> {
    let bearer = format!("Bearer {}", a.tokens().access_token);
    let account = a.identity().account_id;
    let mut headers = vec![
        ("Authorization", bearer.as_str()),
        ("User-Agent", USER_AGENT),
    ];
    if !account.is_empty() {
        headers.push(("ChatGPT-Account-Id", &account));
    }
    Ok(report(httpx::get(ctx, USAGE_URL, &headers)?))
}

fn report(r: UsageResp) -> Report {
    let mut rep = Report {
        provider: "codex".into(),
        email: r.email,
        plan: r.plan_type,
        auth_state: usage::auth::OK.into(),
        fetched_at: Time::now().utc(),
        ..Report::default()
    };
    if let Some(l) = r.rate_limit {
        rep.limit_reached = l.limit_reached;
        rep.windows.extend(
            l.primary_window
                .into_iter()
                .chain(l.secondary_window)
                .map(|w| w.into_window("")),
        );
    }
    if let Some(w) = r.code_review_rate_limit.and_then(|l| l.primary_window) {
        rep.windows.push(w.into_window("review-"));
    }
    if let Some(c) = r.credits.filter(|c| c.has_credits || c.unlimited) {
        let value = if c.unlimited {
            "unlimited".into()
        } else {
            c.balance
        };
        rep.extra.push(Extra {
            label: "Credits".into(),
            value,
        });
    }
    if let Some(c) = r.rate_limit_reset_credits.filter(|c| c.available_count > 0) {
        rep.extra.push(Extra {
            label: "Limit resets available".into(),
            value: c.available_count.to_string(),
        });
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::{general_purpose::URL_SAFE_NO_PAD, Engine};

    fn token(claims: Value) -> String {
        format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn identity_from_id_token() {
        let id_token = token(json!({
            "email": "a@b.com", "name": "A", "sub": "sub1",
            AUTH_CLAIM: {"chatgpt_account_id": "acct", "chatgpt_user_id": "user", "chatgpt_plan_type": "pro"},
        }));
        let doc = json!({"tokens": {"id_token": id_token, "refresh_token": "r"}, "future": [1]});
        let mut a = Auth::parse(doc.to_string().as_bytes()).unwrap();
        let id = a.identity();
        assert_eq!(id.key(), "codex:user/acct");
        assert_eq!((id.email.as_str(), id.plan.as_str()), ("a@b.com", "pro"));
        assert!(a.has_login() && !a.needs_refresh());
        a.set_last_refresh(Time::now().add_secs(-9 * time::DAY));
        assert!(a.needs_refresh());
        assert!(a.text().unwrap().contains("\"future\": [\n    1\n  ]"));
    }

    #[test]
    fn usage_report() {
        let r: UsageResp = gojson::from_slice(
            br#"{"email":"a@b.com","plan_type":"plus","rate_limit":{"limit_reached":true,
              "primary_window":{"used_percent":100,"limit_window_seconds":18000,"reset_at":1766000000},
              "secondary_window":{"used_percent":4.5,"limit_window_seconds":604800,"reset_after_seconds":60}},
              "code_review_rate_limit":{"primary_window":{"used_percent":1,"limit_window_seconds":604800}},
              "credits":{"has_credits":true,"balance":"12.5"},"rate_limit_reset_credits":{"available_count":2}}"#,
        )
        .unwrap();
        let rep = report(r);
        let labels: Vec<_> = rep.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5h session", "Weekly", "Code review · weekly"]);
        assert!(
            rep.limit_reached
                && rep.windows[1].resets_at.is_some()
                && rep.windows[2].resets_at.is_none()
        );
        assert_eq!(rep.extra[0].value, "12.5");
        assert_eq!(rep.extra[1].value, "2");
    }
}
