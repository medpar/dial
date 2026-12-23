//! Reads, writes and meters Google Antigravity logins shared by the `agy` CLI,
//! Antigravity.app (2.x) and Antigravity IDE (2.6+).
//!
//! Storage follows agy's slotted token storage protocol:
//! - Keyring hosts (macOS login keychain, Linux Secret Service via
//!   secret-tool): service "gemini", user "antigravity-unified" when
//!   ~/.gemini/antigravity-unified-session exists, else "antigravity". On macOS
//!   the value is `go-keyring-base64:<base64(json)>`.
//! - File hosts (headless Linux, WSL, AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1,
//!   DIAL_AGY_STORE=file, or an isolated temp HOME):
//!   ~/.gemini/antigravity-cli/antigravity-oauth-token (legacy) or
//!   antigravity-oauth-token-unified + antigravity-oauth-token-unified-session.
//! - Updates are written in place (-U) and verified via read-back so macOS
//!   Keychain ACLs stay intact. Existing jetski-standalone-oauth-token(-unified)
//!   fallback files are updated only after the primary write.
//! - Quota is fetched through the official unmodified `agy usage --json` CLI
//!   (no direct calls to internal Google endpoints).

use crate::ctx::Ctx;
use crate::exec::{self, ExecError};
use crate::gojson::{self, RawMap};
use crate::usage::{self, Report, Window};
use crate::vault::unhex;
use crate::{fsutil, httpx, jwt, keychain, paths, time::Time};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::{general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const KEYRING_SERVICE: &str = "gemini";
const KEYRING_LEGACY: &str = "antigravity";
const KEYRING_UNIFIED: &str = "antigravity-unified";
const KEYRING_B64_PREFIX: &str = "go-keyring-base64:";
const KEYRING_HEX_PREFIX: &str = "go-keyring-encoded:";

/// In a dial profile dir.
pub const CRED_FILE: &str = "credential.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyError {
    NoLogin,
    SignedOut,
    EnvAuth,
}

impl fmt::Display for AgyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AgyError::NoLogin => "no Antigravity login found",
            AgyError::SignedOut => "Antigravity session signed out or expired",
            AgyError::EnvAuth => {
                "Antigravity is configured via environment variable rather than a Google account"
            }
        })
    }
}

impl std::error::Error for AgyError {}

pub fn is(e: &anyhow::Error, kind: AgyError) -> bool {
    e.chain()
        .any(|c| c.downcast_ref::<AgyError>() == Some(&kind))
}

const ENV_AUTH_VARS: [&str; 4] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "AGY_ADC_AUTH",
    "GOOGLE_GENAI_USE_VERTEXAI",
];

/// The name of any env var overriding Google account auth.
pub fn active_env_auth() -> Option<&'static str> {
    ENV_AUTH_VARS.into_iter().find(|k| paths::env(k).is_some())
}

/// The decoded JSON payload stored by agy, preserving every unknown field so a
/// switch never drops fields newer versions add.
#[derive(Clone, Debug, Default)]
pub struct Credential {
    pub raw: RawMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Token {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expiry: String,
    pub id_token: String,
}

impl Credential {
    /// Decodes raw bytes (plain JSON or any of the keyring envelopes).
    pub fn parse(raw: &[u8]) -> Result<Credential> {
        let decoded = decode_raw(raw);
        if decoded.trim_ascii().is_empty() {
            return Ok(Credential::default());
        }
        let raw = gojson::raw_map(&decoded).context("parse antigravity credential")?;
        Ok(Credential { raw })
    }

    /// Reads a decoded credential JSON file (e.g. from the vault).
    pub fn load(path: &Path) -> Result<Credential> {
        Credential::parse(&fsutil::read(path)?)
    }

    pub fn compact(&self) -> Result<String> {
        gojson::to_compact(&self.raw)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        fsutil::write_json(path, &self.raw, 0o600)
    }

    fn str(&self, k: &str) -> String {
        gojson::str_field(&self.raw, k)
    }

    pub fn unified(&self) -> bool {
        gojson::field(&self.raw, "unified").unwrap_or(false)
    }

    pub fn auth_method(&self) -> String {
        match self.str("auth_method").trim() {
            "" => "oauth".into(),
            m => m.into(),
        }
    }

    pub fn token(&self) -> Token {
        gojson::field(&self.raw, "token").unwrap_or_default()
    }

    fn id_claim(&self, name: &str) -> Option<String> {
        [self.str("id_token"), self.token().id_token]
            .iter()
            .find_map(|tok| {
                let claims = jwt::claims(tok)?;
                let v = claims.get(name)?.as_str()?.trim();
                (!v.is_empty()).then(|| v.to_string())
            })
    }

    pub fn email(&self) -> String {
        ["id_token_email", "email"]
            .iter()
            .map(|k| self.str(k).trim().to_string())
            .find(|e| !e.is_empty())
            .or_else(|| self.id_claim("email"))
            .unwrap_or_default()
            .to_lowercase()
    }

    pub fn name(&self) -> String {
        self.id_claim("name").unwrap_or_default()
    }

    pub fn has_login(&self) -> bool {
        !self.refresh_token().is_empty()
    }

    /// The refresh token, or the access token when there is none.
    pub fn refresh_token(&self) -> String {
        let t = self.token();
        if t.refresh_token.is_empty() {
            t.access_token
        } else {
            t.refresh_token
        }
    }

    pub fn expiry(&self) -> Option<Time> {
        Time::parse(&self.token().expiry)
            .map(|t| t.utc())
            .filter(|t| !t.is_zero())
    }

    /// Matches `vault::Profile::key` for antigravity profiles.
    pub fn key(&self) -> String {
        match self.email() {
            e if e.is_empty() => e,
            e => format!("antigravity:{e}"),
        }
    }

    pub fn same_login(&self, o: &Credential) -> bool {
        let (a, b) = (self.token(), o.token());
        a.refresh_token == b.refresh_token
            && a.access_token == b.access_token
            && self.unified() == o.unified()
            && self.email() == o.email()
    }

    /// Whether this has a fresher access or refresh token than `o`.
    pub fn newer(&self, o: Option<&Credential>) -> bool {
        let Some(o) = o.filter(|o| o.has_login()) else {
            return self.has_login();
        };
        if !self.has_login() {
            return false;
        }
        match (self.expiry(), o.expiry()) {
            (Some(a), Some(b)) => a.after(&b),
            (Some(_), None) => self.token().access_token != o.token().access_token,
            _ => false,
        }
    }

    /// Updates only the token fields agy refreshes, if `fresh` belongs to the
    /// same email and has a newer expiry.
    pub fn merge_refreshed(&mut self, fresh: &Credential) -> bool {
        if !fresh.has_login() {
            return false;
        }
        let (mine, theirs) = (self.email(), fresh.email());
        if !mine.is_empty() && !theirs.is_empty() && mine != theirs {
            return false;
        }
        let ft = fresh.token();
        if ft.access_token.is_empty() || ft.access_token == self.token().access_token {
            return false;
        }
        match (fresh.expiry(), self.expiry()) {
            (None, _) => return false,
            (Some(f), Some(c)) if !f.after(&c) => return false,
            _ => {}
        }
        let mut tok: Map<String, Value> = self
            .raw
            .get("token")
            .and_then(|r| serde_json::from_str(r.get()).ok())
            .unwrap_or_default();
        for (k, v) in [
            ("access_token", ft.access_token),
            ("expiry", ft.expiry),
            ("refresh_token", ft.refresh_token),
        ] {
            if !v.is_empty() {
                tok.insert(k.into(), v.into());
            }
        }
        self.raw.insert("token".into(), gojson::raw(&tok));
        true
    }
}

/// Unwraps hex, base64 and encoded keyring envelopes.
pub fn decode_raw(raw: &[u8]) -> Vec<u8> {
    let mut s = String::from_utf8_lossy(raw).trim().to_string();
    if let Some(b) = s
        .strip_prefix("0x")
        .or(s.strip_prefix("0X"))
        .and_then(unhex)
    {
        s = String::from_utf8_lossy(&b).trim().to_string();
    }
    let unwrapped = if let Some(b) = s.strip_prefix(KEYRING_B64_PREFIX) {
        STANDARD.decode(b).ok()
    } else {
        s.strip_prefix(KEYRING_HEX_PREFIX).and_then(unhex)
    };
    unwrapped.unwrap_or_else(|| s.into_bytes())
}

/// One agy token slot (legacy or unified).
#[derive(Clone, Debug)]
enum Slot {
    Mac(&'static str),
    Linux(&'static str),
    File(PathBuf),
}

impl Slot {
    fn read(&self) -> Result<Vec<u8>> {
        let missing = |e: anyhow::Error| {
            if keychain::is_not_found(&e) || fsutil::not_found(&e) {
                AgyError::NoLogin.into()
            } else {
                e
            }
        };
        match self {
            Slot::Mac(user) => keychain::get(KEYRING_SERVICE, user),
            Slot::Linux(user) => keychain::linux_get(KEYRING_SERVICE, user),
            Slot::File(path) => fsutil::read(path),
        }
        .map_err(missing)
    }

    fn write(&self, json: &str) -> Result<()> {
        match self {
            Slot::Mac(user) => {
                let wrapped = format!("{KEYRING_B64_PREFIX}{}", STANDARD.encode(json));
                keychain::set(KEYRING_SERVICE, user, wrapped.as_bytes())
            }
            Slot::Linux(user) => {
                keychain::linux_set(KEYRING_SERVICE, user, "antigravity", json.as_bytes())
            }
            Slot::File(path) => fsutil::write_atomic(path, json.as_bytes(), 0o600),
        }
    }
}

/// One slotted token storage (legacy + unified + flag file).
#[derive(Clone, Debug)]
pub struct Target {
    legacy: Slot,
    unified: Slot,
    flag: PathBuf,
    /// Optional ~/.gemini/jetski-standalone-oauth-token(-unified).
    standalone: Option<PathBuf>,
    standalone_unified: Option<PathBuf>,
}

impl Default for Target {
    /// The live agy / Antigravity credential target.
    fn default() -> Target {
        let gem = paths::gemini_dir();
        let standalone = Some(gem.join("jetski-standalone-oauth-token"));
        let standalone_unified = Some(gem.join("jetski-standalone-oauth-token-unified"));
        let slots = if force_file_storage() {
            None
        } else if paths::is_mac() {
            Some((Slot::Mac(KEYRING_LEGACY), Slot::Mac(KEYRING_UNIFIED)))
        } else if !is_wsl() && keychain::secret_tool_available() {
            Some((Slot::Linux(KEYRING_LEGACY), Slot::Linux(KEYRING_UNIFIED)))
        } else {
            None
        };
        match slots {
            Some((legacy, unified)) => Target {
                legacy,
                unified,
                flag: paths::antigravity_unified_flag(),
                standalone,
                standalone_unified,
            },
            None => Target {
                standalone,
                standalone_unified,
                ..Target::file(&paths::home())
            },
        }
    }
}

impl Target {
    /// The file-backed slotted storage rooted at `home`.
    pub fn file(home: &Path) -> Target {
        let base = paths::antigravity_token_file(home);
        let with = |suffix: &str| {
            let mut s = base.clone().into_os_string();
            s.push(suffix);
            PathBuf::from(s)
        };
        Target {
            legacy: Slot::File(base.clone()),
            unified: Slot::File(with("-unified")),
            flag: with("-unified-session"),
            standalone: None,
            standalone_unified: None,
        }
    }

    /// Where this target keeps its credential, for display.
    pub fn describe(&self) -> String {
        match &self.legacy {
            Slot::Mac(_) => "macOS Keychain (gemini)".into(),
            Slot::Linux(_) => "Linux Secret Service (gemini)".into(),
            Slot::File(p) => p.display().to_string(),
        }
    }

    /// The active credential: the current track's, or the other track's when
    /// the preferred one is absent.
    pub fn read(&self) -> Result<Credential> {
        let (first, second) = if self.flag.exists() {
            (&self.unified, &self.legacy)
        } else {
            (&self.legacy, &self.unified)
        };
        let raw = match first.read() {
            Err(e) if is(&e, AgyError::NoLogin) => second.read(),
            r => r,
        }?;
        Credential::parse(&raw)
    }

    /// Every distinct login across both slots, unified first.
    pub fn read_both(&self) -> Vec<Credential> {
        let mut out: Vec<Credential> = Vec::new();
        for slot in [&self.unified, &self.legacy] {
            let Ok(c) = slot.read().and_then(|raw| Credential::parse(&raw)) else {
                continue;
            };
            let email = c.email();
            if c.has_login() && !email.is_empty() && !out.iter().any(|o| o.email() == email) {
                out.push(c);
            }
        }
        out
    }

    /// Stores `c` on its matching track, toggles the unified-session flag
    /// file, and verifies by reading back. The other slot is left untouched as
    /// a safety backup.
    pub fn write(&self, c: &Credential) -> Result<()> {
        if !c.has_login() {
            bail!("cannot write empty Antigravity credential");
        }
        let json = c.compact()?;
        let standalone = if c.unified() {
            self.unified.write(&json)?;
            touch(&self.flag).context("create unified session flag")?;
            &self.standalone_unified
        } else {
            self.legacy.write(&json)?;
            fsutil::remove_all(&self.flag).context("remove unified session flag")?;
            &self.standalone
        };
        if let Some(p) = standalone.as_ref().filter(|p| p.exists()) {
            let _ = fsutil::write_atomic(p, json.as_bytes(), 0o600);
        }
        let got = self.read().context("verify Antigravity write")?;
        if !got.same_login(c) {
            bail!("verify Antigravity write: stored credential did not match");
        }
        Ok(())
    }
}

fn touch(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fsutil::mkdir_all(dir, 0o700)?;
    }
    fsutil::write_private(path, b"")
}

fn force_file_storage() -> bool {
    ["DIAL_AGY_STORE", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"]
        .iter()
        .any(|k| {
            let v = paths::env(k).unwrap_or_default().trim().to_lowercase();
            matches!(v.as_str(), "file" | "1" | "true")
        })
}

fn is_wsl() -> bool {
    paths::env("WSL_DISTRO_NAME").is_some()
        || paths::env("WSL_INTEROP").is_some()
        || Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists()
}

const SIGNED_OUT_PHRASES: [&str; 6] = [
    "please sign in",
    "not signed in",
    "not logged in",
    "unauthenticated",
    "invalid_grant",
    "token has been expired or revoked",
];

const PROXY_VARS: [&str; 8] = [
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
];

/// A private temporary HOME, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Calls the official `agy usage --json`. With a credential (an inactive
/// profile), it is staged in a private temp HOME using file token storage, and
/// whatever agy wrote back is returned so refreshed tokens are never lost. The
/// live keychain is not touched.
pub fn fetch_usage(
    ctx: &Ctx,
    agy_bin: &Path,
    cred: Option<&Credential>,
) -> (Result<Report>, Option<Credential>) {
    let ctx = ctx.with_timeout(Duration::from_secs(25));
    let mut cmd = Command::new(agy_bin);
    cmd.args(["usage", "--json"]);
    let mut staged: Option<(Scratch, Target)> = None;
    if let Some(cred) = cred {
        let scratch = match fsutil::mkdir_temp(&std::env::temp_dir(), "dial-agy-usage-") {
            Ok(d) => Scratch(d),
            Err(e) => return (Err(e), None),
        };
        let target = Target::file(&scratch.0);
        if let Err(e) = target.write(cred) {
            return (Err(e), None);
        }
        let dir = &scratch.0;
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir)
            .env("TMPDIR", dir)
            .env("XDG_CONFIG_HOME", dir.join(".config"))
            .env("XDG_CACHE_HOME", dir.join(".cache"))
            .env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")
            .env("SSH_CONNECTION", "1 2 3 4")
            .envs(PROXY_VARS.iter().filter_map(|k| Some((k, paths::env(k)?))))
            .current_dir(dir);
        staged = Some((scratch, target));
    } else {
        cmd.env_remove("ELECTRON_RUN_AS_NODE");
        if force_file_storage() {
            cmd.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
        }
    }
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");

    let (out, res) = exec::run(&ctx, &mut cmd, None);
    let refreshed = staged
        .and_then(|(_scratch, t)| t.read().ok())
        .filter(Credential::has_login);
    let report = match res {
        Ok(()) => parse_usage_json(&out.stdout),
        Err(e) => Err(usage_failure(&out.stderr_str(), &e)),
    };
    (report, refreshed)
}

fn usage_failure(stderr: &str, e: &ExecError) -> anyhow::Error {
    let mut msg = stderr.trim().to_string();
    let low = msg.to_lowercase();
    if SIGNED_OUT_PHRASES.iter().any(|p| low.contains(p)) {
        return AgyError::SignedOut.into();
    }
    if matches!(e, ExecError::TimedOut) {
        return anyhow!("agy usage timed out");
    }
    if msg.is_empty() {
        msg = e.to_string();
    }
    if msg.len() > 200 {
        msg = format!("{}…", httpx::clip(&msg, 200));
    }
    anyhow!("agy usage: {msg}")
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Envelope {
    status: String,
    command: EnvelopeCommand,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EnvelopeCommand {
    name: String,
    data: EnvelopeData,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EnvelopeData {
    groups: Vec<Group>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Bucket {
    id: String,
    name: String,
    window: String,
    remaining_fraction: Option<f64>,
    reset_time: String,
}

/// Converts `agy usage --json` output into a dial usage report.
pub fn parse_usage_json(data: &[u8]) -> Result<Report> {
    let env: Envelope = gojson::from_slice(data).context("parse agy usage")?;
    if env.status != "SUCCESS" || env.command.name != "usage" {
        bail!("agy usage returned non-success response");
    }
    let mut rep = Report {
        provider: "antigravity".into(),
        auth_state: usage::auth::OK.into(),
        fetched_at: Time::now().utc(),
        ..Report::default()
    };
    for g in &env.command.data.groups {
        // 5h before weekly within each group, then anything else.
        let rank = |b: &&Bucket| match b.window.as_str() {
            "5h" => 0,
            "weekly" => 1,
            _ => 2,
        };
        let mut buckets: Vec<&Bucket> = g.buckets.iter().collect();
        buckets.sort_by_key(rank);
        for b in buckets {
            let Some(rem) = b.remaining_fraction else {
                continue;
            };
            let mut used = (1.0 - rem.clamp(0.0, 1.0)) * 100.0;
            if used >= 99.9 {
                used = 100.0;
                rep.limit_reached = true;
            }
            let (win_label, window_seconds) = match b.window.as_str() {
                "5h" => ("5h", 5 * 3600),
                "weekly" => ("Weekly", 7 * 86400),
                _ if b.name.is_empty() => ("Window", 0),
                _ => (b.name.as_str(), 0),
            };
            rep.windows.push(Window {
                key: b.id.clone(),
                label: format!("{} · {win_label}", short_group_name(&g.name)),
                group: g.name.clone(),
                used_percent: used,
                resets_at: Time::parse(&b.reset_time)
                    .filter(|t| t.unix() > 0)
                    .map(|t| t.utc()),
                window_seconds,
            });
        }
    }
    Ok(rep)
}

fn short_group_name(name: &str) -> &str {
    let low = name.to_lowercase();
    if low.contains("gemini") {
        "Gemini"
    } else if low.contains("claude") || low.contains("gpt") {
        "Claude/GPT"
    } else {
        name.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn cred(json: &str) -> Credential {
        Credential::parse(json.as_bytes()).unwrap()
    }

    fn temp() -> Scratch {
        Scratch(fsutil::mkdir_temp(&std::env::temp_dir(), "dial-agy-test-").unwrap())
    }

    #[test]
    fn envelopes() {
        let json = r#"{"id_token_email":"Alice@Example.com","auth_method":"consumer","unified":true,"token":{"access_token":"at1","refresh_token":"rt1","expiry":"2026-12-20T12:00:00Z"},"extra_keep":"yes"}"#;
        let b64 = format!("{KEYRING_B64_PREFIX}{}", STANDARD.encode(json));
        let hexed = format!("0x{}", crate::vault::hex(b64.as_bytes()));
        for enc in [json, &b64, &hexed] {
            let c = cred(enc);
            assert_eq!(c.key(), "antigravity:alice@example.com");
            assert!(c.unified());
            assert_eq!(c.auth_method(), "consumer");
            assert!(c.compact().unwrap().contains(r#""extra_keep":"yes""#));
        }
        assert!(!cred(" ").has_login());
    }

    #[test]
    fn slots_flag_and_standalone_files() {
        let home = temp();
        let mut t = Target::file(&home.0);
        let gem = home.0.join(".gemini");
        let (alone, alone_unified) = (gem.join("jetski"), gem.join("jetski-unified"));
        t.standalone = Some(alone.clone());
        t.standalone_unified = Some(alone_unified.clone());
        fsutil::mkdir_all(&gem, 0o700).unwrap();
        fsutil::write_private(&alone_unified, b"{}").unwrap();

        t.write(&cred(r#"{"id_token_email":"u@example.com","unified":true,"token":{"access_token":"ua","refresh_token":"ur"}}"#)).unwrap();
        assert!(t.flag.exists());
        assert_eq!(t.read().unwrap().email(), "u@example.com");
        assert!(fsutil::read(&alone_unified).unwrap().len() > 20);
        assert!(!alone.exists());

        t.write(&cred(r#"{"id_token_email":"l@example.com","token":{"access_token":"la","refresh_token":"lr"}}"#)).unwrap();
        assert!(!t.flag.exists());
        assert_eq!(t.read().unwrap().email(), "l@example.com");
        assert_eq!(t.read_both().len(), 2);
    }

    #[test]
    fn missing_login() {
        let home = temp();
        assert!(is(
            &Target::file(&home.0).read().unwrap_err(),
            AgyError::NoLogin
        ));
    }

    #[test]
    fn merging_refreshed_tokens() {
        let mut old = cred(
            r#"{"id_token_email":"a@b.com","token":{"access_token":"old","refresh_token":"rt","expiry":"2026-12-16T08:00:00Z","scope":"s"}}"#,
        );
        let newer = cred(
            r#"{"id_token_email":"a@b.com","token":{"access_token":"new","refresh_token":"rt","expiry":"2026-12-16T10:00:00Z"}}"#,
        );
        let other = cred(
            r#"{"id_token_email":"x@y.com","token":{"access_token":"bad","refresh_token":"rt","expiry":"2026-12-16T12:00:00Z"}}"#,
        );
        assert!(!old.merge_refreshed(&other));
        assert!(newer.newer(Some(&old)) && !old.newer(Some(&newer)));
        assert!(old.merge_refreshed(&newer));
        assert!(!old.merge_refreshed(&newer));
        assert_eq!(old.token().access_token, "new");
        assert!(old.compact().unwrap().contains(r#""scope":"s""#));
        assert_eq!(old.expiry(), newer.expiry());
    }

    #[test]
    fn usage_json() {
        let rep = parse_usage_json(br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"g-w","name":"Weekly","window":"weekly","remaining_fraction":0.7,"reset_time":"2026-12-20T20:00:00Z"},{"id":"g-5","name":"5h","window":"5h","remaining_fraction":0.95,"reset_time":"2026-12-16T14:00:00Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-5","name":"5h","window":"5h","remaining_fraction":0.0}]}]}}}"#).unwrap();
        let got: Vec<_> = rep
            .windows
            .iter()
            .map(|w| (w.label.as_str(), w.used_percent.round()))
            .collect();
        assert_eq!(
            got,
            [
                ("Gemini · 5h", 5.0),
                ("Gemini · Weekly", 30.0),
                ("Claude/GPT · 5h", 100.0)
            ]
        );
        assert!(rep.limit_reached);
        assert!(parse_usage_json(br#"{"status":"ERROR"}"#).is_err());
    }

    #[test]
    fn staged_usage_returns_refreshed_tokens() {
        let dir = temp();
        let bin = dir.0.join("agy");
        let script = r#"#!/bin/sh
f="$HOME/.gemini/antigravity-cli/antigravity-oauth-token-unified"
[ -f "$f" ] || { echo "missing staged token" >&2; exit 1; }
printf '{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"refreshed-at","refresh_token":"rt","expiry":"2099-01-01T00:00:00Z"}}' > "$f"
echo '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"g-5","window":"5h","remaining_fraction":0.8}]}]}}}'
"#;
        fsutil::write_private(&bin, script.as_bytes()).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = cred(
            r#"{"id_token_email":"a@b.com","unified":true,"token":{"access_token":"old-at","refresh_token":"rt","expiry":"2025-01-01T00:00:00Z"}}"#,
        );
        let (rep, fresh) = fetch_usage(&Ctx::background(), &bin, Some(&c));
        assert_eq!(rep.unwrap().windows[0].used_percent.round(), 20.0);
        assert_eq!(fresh.unwrap().token().access_token, "refreshed-at");

        std::fs::write(&bin, "#!/bin/sh\necho 'Please sign in' >&2; exit 1\n").unwrap();
        let (rep, _) = fetch_usage(&Ctx::background(), &bin, Some(&c));
        assert!(is(&rep.unwrap_err(), AgyError::SignedOut));
    }
}
