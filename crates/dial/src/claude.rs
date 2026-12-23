//! Reads, writes, refreshes and meters Claude Code logins.
//!
//! Live locations, matching Claude Code 2.1.x:
//! - credentials: macOS keychain generic password "Claude Code-credentials"
//!   (plus `-<sha256(configDir)[:8]>` when CLAUDE_CONFIG_DIR is set), account
//!   $USER; on Linux `<configDir>/.credentials.json`. The JSON holds
//!   claudeAiOauth and other keys (mcpOAuth) that must be preserved.
//! - identity: oauthAccount in ~/.claude.json (or `<configDir>/.claude.json`).

use crate::ctx::Ctx;
use crate::gojson::{self, Raw, RawMap};
use crate::usage::{self, Extra, Report, Window};
use crate::vault::hex;
use crate::{fsutil, httpx, keychain, paths, time::Time};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";

pub const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
pub const BETA_HEADER: &str = "oauth-2025-04-20";
pub const USER_AGENT: &str = "claude-cli/2.1.345 (external, cli)";

/// In a dial profile dir.
pub const CREDS_FILE: &str = "credentials.json";
/// oauthAccount snapshot in a dial profile dir.
pub const ACCOUNT_FILE: &str = "account.json";

const DEFAULT_SCOPES: [&str; 6] = [
    "user:file_upload",
    "user:inference",
    "user:mcp_servers",
    "user:plugins",
    "user:profile",
    "user:sessions:claude_code",
];

/// The claudeAiOauth object. `raw` preserves fields dial does not model, so a
/// round trip never drops data newer CLIs add.
#[derive(Clone, Debug, Default)]
pub struct OAuth {
    pub raw: RawMap,
}

impl OAuth {
    pub fn parse(raw: Option<&Raw>) -> Result<OAuth> {
        Ok(OAuth {
            raw: raw.map_or_else(
                || Ok(RawMap::new()),
                |r| gojson::raw_map(r.get().as_bytes()),
            )?,
        })
    }

    pub fn from_bytes(data: &[u8]) -> Result<OAuth> {
        Ok(OAuth {
            raw: gojson::raw_map(data)?,
        })
    }

    fn num(&self, k: &str) -> i64 {
        gojson::field::<f64>(&self.raw, k).map_or(0, |f| f as i64)
    }

    fn set<T: Serialize + ?Sized>(&mut self, k: &str, v: &T) {
        self.raw.insert(k.into(), gojson::raw(v));
    }

    pub fn access_token(&self) -> String {
        gojson::str_field(&self.raw, "accessToken")
    }
    pub fn refresh_token(&self) -> String {
        gojson::str_field(&self.raw, "refreshToken")
    }
    pub fn expires_at(&self) -> i64 {
        self.num("expiresAt")
    }
    pub fn refresh_expires_at(&self) -> i64 {
        self.num("refreshTokenExpiresAt")
    }
    pub fn subscription(&self) -> String {
        gojson::str_field(&self.raw, "subscriptionType")
    }
    pub fn rate_limit_tier(&self) -> String {
        gojson::str_field(&self.raw, "rateLimitTier")
    }
    pub fn scopes(&self) -> Vec<String> {
        gojson::field(&self.raw, "scopes").unwrap_or_default()
    }

    /// Whether these credentials can authenticate.
    pub fn has_login(&self) -> bool {
        !self.refresh_token().is_empty()
    }

    /// Whether the access token is expired or about to be.
    pub fn access_expired(&self) -> bool {
        let exp = self.expires_at();
        exp == 0 || Time::now().unix_milli() + 120_000 >= exp
    }

    /// Whether this is a later state of the same token family than `p`.
    pub fn newer(&self, p: Option<&OAuth>) -> bool {
        self.has_login()
            && match p.filter(|p| p.has_login()) {
                Some(p) => self.expires_at() > p.expires_at(),
                None => true,
            }
    }

    pub fn same_tokens(&self, p: &OAuth) -> bool {
        self.access_token() == p.access_token() && self.refresh_token() == p.refresh_token()
    }

    pub fn json(&self) -> Raw {
        gojson::raw(&self.raw)
    }
}

/// One Claude Code installation: the default one, or an isolated
/// CLAUDE_CONFIG_DIR used to run a profile side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub config_dir: PathBuf,
    /// CLAUDE_CONFIG_DIR is set for this target.
    pub custom: bool,
}

/// DIAL_CLAUDE_STORE=file forces the Linux-style file store.
fn use_keychain() -> bool {
    keychain::available() && paths::env("DIAL_CLAUDE_STORE").as_deref() != Some("file")
}

fn keychain_account() -> String {
    let name = paths::env("USER").unwrap_or_else(|| {
        // SAFETY: getpwuid returns a pointer into static storage or null.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_name.is_null() {
                return String::new();
            }
            std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned()
        }
    });
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if name.is_empty() || !name.chars().all(safe) {
        "claude-code-user".into()
    } else {
        name
    }
}

impl Default for Target {
    /// What a bare `claude` in this environment would use.
    fn default() -> Target {
        Target {
            config_dir: paths::claude_config_dir(),
            custom: paths::env("CLAUDE_CONFIG_DIR").is_some(),
        }
    }
}

impl Target {
    /// A profile-isolated installation rooted at `dir`.
    pub fn dir(dir: impl Into<PathBuf>) -> Target {
        Target {
            config_dir: dir.into(),
            custom: true,
        }
    }

    pub fn global_config(&self) -> PathBuf {
        if self.custom {
            self.config_dir.join(".claude.json")
        } else {
            paths::home().join(".claude.json")
        }
    }

    /// Mirrors Claude Code's service-name derivation.
    pub fn keychain_service(&self) -> String {
        if !self.custom {
            return "Claude Code-credentials".into();
        }
        // Claude Code NFC-normalises the path first; dial paths are ASCII.
        let sum = hex(&Sha256::digest(
            self.config_dir.to_string_lossy().as_bytes(),
        ));
        format!("Claude Code-credentials-{}", &sum[..8])
    }

    fn credentials_file(&self) -> PathBuf {
        self.config_dir.join(".credentials.json")
    }

    fn read_store(&self) -> Result<RawMap> {
        if !use_keychain() {
            return fsutil::read_json_map(&self.credentials_file());
        }
        match keychain::get(&self.keychain_service(), &keychain_account()) {
            Ok(data) if data.is_empty() => Ok(RawMap::new()),
            Ok(data) => gojson::raw_map(&data).context("parse keychain credentials"),
            Err(e) if keychain::is_not_found(&e) => Ok(RawMap::new()),
            Err(e) => Err(e),
        }
    }

    fn write_store(&self, store: &RawMap) -> Result<()> {
        let data = gojson::to_compact(store)?;
        if use_keychain() {
            keychain::set(
                &self.keychain_service(),
                &keychain_account(),
                data.as_bytes(),
            )
        } else {
            fsutil::write_atomic(&self.credentials_file(), data.as_bytes(), 0o600)
        }
    }

    /// The live claudeAiOauth (empty if logged out).
    pub fn read_oauth(&self) -> Result<OAuth> {
        OAuth::parse(self.read_store()?.get("claudeAiOauth"))
    }

    /// Replaces claudeAiOauth and keeps every other key (mcpOAuth…).
    pub fn write_oauth(&self, o: &OAuth) -> Result<()> {
        let mut store = self.read_store()?;
        let mut o = o.clone();
        if o.has_login() {
            o.raw.remove("loginEnded");
        }
        store.insert("claudeAiOauth".into(), o.json());
        self.write_store(&store)
    }

    /// The raw oauthAccount object from .claude.json.
    pub fn read_account(&self) -> Result<Option<Raw>> {
        Ok(fsutil::read_json_map(&self.global_config())?.remove("oauthAccount"))
    }

    /// Swaps oauthAccount in .claude.json, preserving all else.
    pub fn write_account(&self, acct: Option<&Raw>) -> Result<()> {
        let path = self.global_config();
        let mut m = fsutil::read_json_map(&path)?;
        match acct {
            Some(a) => m.insert("oauthAccount".into(), a.clone()),
            None => m.remove("oauthAccount"),
        };
        let perm = std::fs::metadata(&path).map_or(0o600, |m| m.permissions().mode() & 0o777);
        fsutil::write_json(&path, &m, perm)
    }
}

/// The subset of oauthAccount dial displays and matches on.
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub account_uuid: String,
    pub email: String,
    pub organization_uuid: String,
    pub organization_name: String,
    pub organization_type: String,
    pub display_name: String,
    pub seat_tier: String,
    pub org_rate_limit_tier: String,
}

impl Account {
    pub fn parse(raw: Option<&Raw>) -> Account {
        let m = raw
            .and_then(|r| gojson::raw_map(r.get().as_bytes()).ok())
            .unwrap_or_default();
        let s = |k| gojson::str_field(&m, k);
        Account {
            account_uuid: s("accountUuid"),
            email: s("emailAddress"),
            organization_uuid: s("organizationUuid"),
            organization_name: s("organizationName"),
            organization_type: s("organizationType"),
            display_name: s("displayName"),
            seat_tier: s("seatTier"),
            org_rate_limit_tier: s("organizationRateLimitTier"),
        }
    }

    pub fn key(&self) -> String {
        format!("claude:{}/{}", self.account_uuid, self.organization_uuid)
    }
}

pub fn load_account(path: &Path) -> Option<Raw> {
    let text = String::from_utf8(fsutil::read(path).ok()?).ok()?;
    gojson::raw_text(&text).ok()
}

/// Exchanges the refresh token. Anthropic rotates refresh tokens, so the
/// result must be persisted before the old copy is used anywhere.
pub fn refresh(ctx: &Ctx, o: &mut OAuth) -> Result<()> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Resp {
        access_token: String,
        refresh_token: String,
        expires_in: i64,
        refresh_token_expires_in: i64,
        scope: String,
    }
    if !o.has_login() {
        bail!("no refresh token");
    }
    let mut scopes = o.scopes();
    if scopes.is_empty() {
        scopes = DEFAULT_SCOPES.map(String::from).to_vec();
    }
    let body = json!({
        "grant_type": "refresh_token",
        "refresh_token": o.refresh_token(),
        "client_id": CLIENT_ID,
        "scope": scopes.join(" "),
    });
    let resp: Resp = httpx::post(ctx, TOKEN_URL, &[("User-Agent", USER_AGENT)], &body)
        .context("claude token refresh")?;
    if resp.access_token.is_empty() {
        bail!("claude token refresh: empty access token");
    }
    let now = Time::now().unix_milli();
    o.set("accessToken", &resp.access_token);
    if !resp.refresh_token.is_empty() {
        o.set("refreshToken", &resp.refresh_token);
    }
    o.set("expiresAt", &(now + resp.expires_in * 1000));
    if resp.refresh_token_expires_in > 0 {
        o.set(
            "refreshTokenExpiresAt",
            &(now + resp.refresh_token_expires_in * 1000),
        );
    }
    if !resp.scope.is_empty() {
        o.set("scopes", &resp.scope.split_whitespace().collect::<Vec<_>>());
    }
    o.raw.remove("loginEnded");
    Ok(())
}

fn authed<T: serde::de::DeserializeOwned>(ctx: &Ctx, url: &str, o: &OAuth) -> Result<T> {
    let bearer = format!("Bearer {}", o.access_token());
    let headers = [
        ("Authorization", bearer.as_str()),
        ("anthropic-beta", BETA_HEADER),
        ("User-Agent", USER_AGENT),
    ];
    httpx::get(ctx, url, &headers)
}

/// The /api/oauth/profile response subset dial uses.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub account: ProfileAccount,
    pub organization: ProfileOrganization,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProfileAccount {
    pub uuid: String,
    pub email: String,
    pub full_name: String,
    pub display_name: String,
    pub has_claude_max: bool,
    pub has_claude_pro: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ProfileOrganization {
    pub uuid: String,
    pub name: String,
    pub organization_type: String,
    pub billing_type: String,
    pub rate_limit_tier: String,
    pub has_extra_usage_enabled: bool,
    pub subscription_created_at: String,
}

pub fn fetch_profile(ctx: &Ctx, o: &OAuth) -> Result<Profile> {
    authed(ctx, PROFILE_URL, o)
}

/// Builds an oauthAccount object the CLI accepts when dial imported
/// credentials without a matching .claude.json.
pub fn account_from_profile(p: &Profile) -> Raw {
    let (a, org) = (&p.account, &p.organization);
    let mut m = json!({
        "accountUuid": a.uuid,
        "emailAddress": a.email,
        "organizationUuid": org.uuid,
        "organizationName": org.name,
        "displayName": a.display_name,
        "fullName": a.full_name,
        "hasExtraUsageEnabled": org.has_extra_usage_enabled,
    });
    for (k, v) in [
        ("billingType", &org.billing_type),
        ("organizationType", &org.organization_type),
        ("organizationRateLimitTier", &org.rate_limit_tier),
    ] {
        if !v.is_empty() {
            m[k] = json!(v);
        }
    }
    gojson::raw(&m)
}

/// Reads subscription utilisation for the account behind `o`. The modern
/// response lists every limit in limits[]; older responses only had the
/// five_hour / seven_day* objects, which remain the fallback.
pub fn fetch_usage(ctx: &Ctx, o: &OAuth) -> Result<Report> {
    let raw: serde_json::Map<String, serde_json::Value> = authed(ctx, USAGE_URL, o)?;
    let mut windows = parse_limits(raw.get("limits"));
    if windows.is_empty() {
        windows = parse_legacy_windows(&raw);
    }
    Ok(Report {
        provider: "claude".into(),
        plan: o.subscription(),
        auth_state: usage::auth::OK.into(),
        fetched_at: Time::now().utc(),
        limit_reached: windows.iter().any(|w| w.used_percent >= 100.0),
        windows,
        extra: parse_spend(&raw),
        ..Report::default()
    })
}

type Object = serde_json::Map<String, serde_json::Value>;

fn parse_time(s: Option<&str>) -> Option<Time> {
    Time::parse(s?).map(|t| t.utc())
}

fn decode<T: serde::de::DeserializeOwned>(v: Option<&serde_json::Value>) -> Option<T> {
    T::deserialize(v?).ok()
}

fn parse_limits(data: Option<&serde_json::Value>) -> Vec<Window> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Limit {
        kind: String,
        percent: Option<f64>,
        resets_at: Option<String>,
        scope: Option<Scope>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Scope {
        model: Option<Model>,
        surface: Option<String>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Model {
        display_name: Option<String>,
    }
    let limits: Vec<Limit> = decode(data).unwrap_or_default();
    limits
        .into_iter()
        .filter_map(|l| {
            let (key, label, window_seconds) = match l.kind.as_str() {
                "session" => ("5h".into(), "5h session".into(), 5 * 3600),
                "weekly_all" => ("7d".into(), "Weekly".into(), 7 * 86400),
                "weekly_scoped" => {
                    let scope = l.scope.unwrap_or_default();
                    let name = scope
                        .model
                        .and_then(|m| m.display_name)
                        .or(scope.surface)
                        .unwrap_or_else(|| "scoped".into());
                    (
                        format!("7d-{}", name.to_lowercase()),
                        format!("Weekly · {name}"),
                        7 * 86400,
                    )
                }
                kind => (kind.to_string(), kind.replace('_', " "), 0),
            };
            // is_active marks the limit currently binding, not whether the
            // window has started: every window carries a real reset time.
            Some(Window {
                key,
                label,
                used_percent: l.percent?,
                window_seconds,
                resets_at: parse_time(l.resets_at.as_deref()),
                ..Window::default()
            })
        })
        .collect()
}

const LEGACY_WINDOWS: [(&str, &str, &str); 6] = [
    ("five_hour", "5h", "5h session"),
    ("seven_day", "7d", "Weekly"),
    ("seven_day_sonnet", "7d-sonnet", "Weekly · Sonnet"),
    ("seven_day_opus", "7d-opus", "Weekly · Opus"),
    ("seven_day_oauth_apps", "7d-apps", "Weekly · apps"),
    ("seven_day_cowork", "7d-cowork", "Weekly · Cowork"),
];

fn parse_legacy_windows(raw: &Object) -> Vec<Window> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Legacy {
        utilization: Option<f64>,
        resets_at: Option<String>,
    }
    LEGACY_WINDOWS
        .iter()
        .filter_map(|(field, key, label)| {
            let w: Legacy = decode(raw.get(*field))?;
            Some(Window {
                key: key.to_string(),
                label: label.to_string(),
                used_percent: w.utilization?,
                window_seconds: if *field == "five_hour" {
                    5 * 3600
                } else {
                    7 * 86400
                },
                resets_at: parse_time(w.resets_at.as_deref()),
                ..Window::default()
            })
        })
        .collect()
}

fn parse_spend(raw: &Object) -> Vec<Extra> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Spend {
        enabled: bool,
        used: Option<Amount>,
        limit: Option<Amount>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Amount {
        amount_minor: f64,
        currency: String,
        exponent: i32,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct ExtraUsage {
        is_enabled: bool,
        monthly_limit: Option<f64>,
        used_credits: Option<f64>,
        currency: Option<String>,
    }
    if let Some(Spend {
        enabled: true,
        used: Some(used),
        limit,
    }) = decode(raw.get("spend"))
    {
        let div = 10f64.powi(used.exponent.max(0));
        let spent = used.amount_minor / div;
        let value = match limit {
            Some(l) => format!("{spent:.2} / {:.2} {}", l.amount_minor / div, used.currency),
            None => format!("{spent:.2} {}", used.currency),
        };
        return vec![Extra {
            label: "Usage credits".into(),
            value,
        }];
    }
    if let Some(ExtraUsage {
        is_enabled: true,
        monthly_limit: Some(limit),
        used_credits: Some(used),
        currency,
    }) = decode(raw.get("extra_usage"))
    {
        let cur = currency.unwrap_or_else(|| "USD".into());
        let value = format!("{:.2} / {:.2} {cur}", used / 100.0, limit / 100.0);
        return vec![Extra {
            label: "Extra usage".into(),
            value,
        }];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychain_services() {
        let default = Target {
            config_dir: "/x/.claude".into(),
            custom: false,
        };
        assert_eq!(default.keychain_service(), "Claude Code-credentials");
        let dir = "/Users/me/.dial/run/claude/work";
        let want = format!(
            "Claude Code-credentials-{}",
            &hex(&Sha256::digest(dir.as_bytes()))[..8]
        );
        assert_eq!(Target::dir(dir).keychain_service(), want);
    }

    #[test]
    fn limits() {
        let data = json!([
            {"kind":"session","group":"session","percent":57,"resets_at":"2026-10-12T14:39:59.801709+00:00","is_active":true},
            {"kind":"weekly_all","percent":12,"resets_at":"2026-10-15T09:00:00+00:00","is_active":true},
            {"kind":"weekly_scoped","percent":0,"resets_at":"2026-10-12T13:00:00+00:00","scope":{"model":{"display_name":"Fable"}},"is_active":false}
        ]);
        let w = parse_limits(Some(&data));
        assert_eq!(w.len(), 3);
        assert_eq!(
            (w[0].label.as_str(), w[0].used_percent),
            ("5h session", 57.0)
        );
        assert!(w[0].resets_at.is_some());
        assert_eq!(w[1].label, "Weekly");
        assert_eq!(w[2].label, "Weekly · Fable");
        assert!(w[2].resets_at.is_some(), "inactive window keeps its reset");
    }

    #[test]
    fn legacy_windows() {
        let raw = json!({
            "five_hour": {"utilization":20.5,"resets_at":"2026-10-12T14:00:00Z"},
            "seven_day": {"utilization":3},
        });
        let w = parse_legacy_windows(raw.as_object().unwrap());
        assert_eq!(
            w.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(),
            ["5h", "7d"]
        );
        assert!(w[1].resets_at.is_none());
    }

    #[test]
    fn spend() {
        let raw = json!({"spend":{"enabled":true,"used":{"amount_minor":1234,"currency":"USD","exponent":2},"limit":{"amount_minor":5000}}});
        assert_eq!(
            parse_spend(raw.as_object().unwrap())[0].value,
            "12.34 / 50.00 USD"
        );
        let raw =
            json!({"extra_usage":{"is_enabled":true,"monthly_limit":2000,"used_credits":150}});
        assert_eq!(
            parse_spend(raw.as_object().unwrap())[0].value,
            "1.50 / 20.00 USD"
        );
    }

    #[test]
    fn unknown_fields_survive() {
        let o = OAuth::from_bytes(
            br#"{"accessToken":"a","refreshToken":"r","expiresAt":1,"futureField":{"x":1}}"#,
        )
        .unwrap();
        assert!(o.json().get().contains(r#""futureField":{"x":1}"#));
        assert!(o.has_login() && o.access_expired());
    }
}
