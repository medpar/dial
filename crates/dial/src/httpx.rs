//! A shared HTTP client with tight timeouts, Retry-After parsing, and helpers
//! that never echo response bodies containing tokens.

use crate::{ctx::Ctx, gojson, time::Time};
use anyhow::{anyhow, Result};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;
use std::io::Read;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::OnceLock;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

fn client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2)
            .build()
            .map_err(|e| root_cause(&e))
    });
    client.as_ref().map_err(|e| anyhow!("HTTP client: {e}"))
}

/// A non-2xx HTTP response. `code` is the machine-readable OAuth or API error
/// code when present; `body` is a truncated, token-safe message.
#[derive(Clone, Debug, Default)]
pub struct StatusError {
    pub status: u16,
    pub code: String,
    pub body: String,
    /// Seconds to wait, from Retry-After; 0 when absent.
    pub retry_after: f64,
}

impl fmt::Display for StatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HTTP {}", self.status)?;
        match (self.body.is_empty(), self.code.is_empty()) {
            (false, false) if !self.body.to_lowercase().contains(&self.code.to_lowercase()) => {
                write!(f, " ({}): {}", self.code, self.body)
            }
            (false, _) => write!(f, ": {}", self.body),
            (true, false) => write!(f, ": {}", self.code),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for StatusError {}

const TERMINAL_CODES: [&str; 9] = [
    "invalid_grant",
    "refresh_token_expired",
    "refresh_token_reused",
    "refresh_token_invalidated",
    "invalid_token",
    "token_revoked",
    "account_deactivated",
    "account_suspended",
    "unauthorized_client",
];

const TERMINAL_PHRASES: [&str; 14] = [
    "invalid_grant",
    "refresh token expired",
    "refresh token has expired",
    "refresh token is invalid",
    "refresh token was revoked",
    "refresh token has been revoked",
    "refresh token has already been used",
    "refresh_token_reused",
    "refresh_token_expired",
    "could not validate your refresh token",
    "please try signing in again",
    "session has been revoked",
    "account has been deactivated",
    "token has been expired or revoked",
];

impl StatusError {
    /// Whether this is an authoritative rejection of a refresh token or
    /// session, as opposed to rate limiting, a server error, or a transient
    /// network failure.
    pub fn is_terminal_grant(&self) -> bool {
        if !matches!(self.status, 400 | 401 | 403) {
            return false;
        }
        let body = self.body.to_lowercase();
        TERMINAL_CODES.contains(&self.code.trim().to_lowercase().as_str())
            || TERMINAL_PHRASES.iter().any(|p| body.contains(p))
    }
}

/// Finds a `StatusError` anywhere in an error chain.
pub fn status_error(e: &anyhow::Error) -> Option<&StatusError> {
    e.chain().find_map(|c| c.downcast_ref::<StatusError>())
}

pub type Headers<'a> = &'a [(&'a str, &'a str)];

fn header_map(headers: Headers) -> Result<HeaderMap> {
    let mut m = HeaderMap::new();
    for (k, v) in headers {
        m.insert(
            HeaderName::from_bytes(k.as_bytes())?,
            HeaderValue::from_str(v)
                .map_err(|_| anyhow!("invalid header field value for {k:?}"))?,
        );
    }
    Ok(m)
}

/// Sends a JSON request and returns the body of a 2xx response.
pub fn send<B: Serialize + ?Sized>(
    ctx: &Ctx,
    method: &str,
    url: &str,
    headers: Headers,
    body: Option<&B>,
) -> Result<Vec<u8>> {
    ctx.check()?;
    let method = reqwest::Method::from_bytes(method.as_bytes())?;
    let mut req = client()?
        .request(method.clone(), endpoint(url).as_ref())
        .header("Accept", "application/json")
        .headers(header_map(headers)?);
    if let Some(b) = body {
        req = req
            .header("Content-Type", "application/json")
            .body(gojson::to_compact(b)?);
    }
    let wait = ctx.remaining().map_or(TIMEOUT, |r| r.min(TIMEOUT));
    let what = format!("{} {url:?}", title(method.as_str()));
    let (status, retry, data) = perform(ctx, req.timeout(wait), &what, 4 << 20)?;
    if !(200..300).contains(&status) {
        let (code, body) = parse_error_body(&data);
        return Err(StatusError {
            status,
            code,
            body,
            retry_after: parse_retry_after(&retry),
        }
        .into());
    }
    Ok(data)
}

/// Where `url` is served from: debug builds, and so tests, can answer every
/// request from a local server.
fn endpoint(url: &str) -> Cow<'_, str> {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("DIAL_TEST_ENDPOINT") {
        return url.replacen("https://", &format!("{base}/"), 1).into();
    }
    url.into()
}

fn title(s: &str) -> String {
    let low = s.to_lowercase();
    low[..1].to_uppercase() + &low[1..]
}

type Reply = (u16, String, Vec<u8>);

fn read_reply(res: reqwest::Result<Response>, limit: u64, what: &str) -> Result<Reply> {
    let resp = res.map_err(|e| anyhow!("{what}: {}", root_cause(&e)))?;
    let status = resp.status().as_u16();
    let retry = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut data = Vec::new();
    resp.take(limit)
        .read_to_end(&mut data)
        .map_err(|e| anyhow!("{what}: {e}"))?;
    Ok((status, retry, data))
}

/// Runs a request, returning early when `ctx` is cancelled.
pub fn perform(ctx: &Ctx, req: RequestBuilder, what: &str, limit: u64) -> Result<Reply> {
    if !ctx.can_cancel() {
        return read_reply(req.send(), limit, what);
    }
    let (tx, rx) = mpsc::channel();
    let name = what.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(read_reply(req.send(), limit, &name));
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(r) => return r,
            Err(RecvTimeoutError::Timeout) if ctx.cancelled() => {
                return Err(anyhow!("{what}: context canceled"))
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(anyhow!("{what}: request failed")),
        }
    }
}

/// The innermost message of a transport error, without the request URL.
pub fn root_cause(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out waiting for a response".into();
    }
    let mut cur: &dyn std::error::Error = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    match cur.downcast_ref::<std::io::Error>() {
        Some(io) => crate::fsutil::errno_text(io),
        None => cur.to_string(),
    }
}

pub fn get<T: DeserializeOwned>(ctx: &Ctx, url: &str, headers: Headers) -> Result<T> {
    gojson::from_slice(&send::<()>(ctx, "GET", url, headers, None)?)
}

pub fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
    ctx: &Ctx,
    url: &str,
    headers: Headers,
    body: &B,
) -> Result<T> {
    gojson::from_slice(&send(ctx, "POST", url, headers, Some(body))?)
}

/// The body of a plain GET, whatever its format.
pub fn download(ctx: &Ctx, url: &str, timeout: Duration) -> Result<Vec<u8>> {
    let what = format!("Get {url:?}");
    let (status, _, data) = perform(
        ctx,
        client()?.get(endpoint(url).as_ref()).timeout(timeout),
        &what,
        4 << 20,
    )?;
    if status != 200 {
        return Err(StatusError {
            status,
            ..StatusError::default()
        }
        .into());
    }
    Ok(data)
}

fn parse_retry_after(h: &str) -> f64 {
    let h = h.trim();
    if h.is_empty() {
        return 0.0;
    }
    if let Ok(secs) = h.parse::<i64>() {
        if secs > 0 {
            return secs as f64;
        }
    }
    chrono::DateTime::parse_from_rfc2822(h)
        .map(|t| Time::from_unix(t.timestamp()).until().max(0.0))
        .unwrap_or(0.0)
}

fn parse_error_body(data: &[u8]) -> (String, String) {
    let text = String::from_utf8_lossy(data);
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text) else {
        return (String::new(), redact_tokens(&trim(&text)));
    };
    let mut code = String::new();
    match m.get("error") {
        Some(Value::String(e)) => code = trim(e),
        Some(Value::Object(e)) => {
            if let Some(Value::String(c)) =
                e.get("code").filter(|c| c.is_string()).or(e.get("type"))
            {
                code = trim(c);
            }
            if let Some(Value::String(msg)) = e.get("message") {
                return (code, redact_tokens(&trim(msg)));
            }
        }
        _ => {}
    }
    if let (Some(Value::String(c)), true) = (m.get("code"), code.is_empty()) {
        code = trim(c);
    }
    for k in ["error_description", "message", "detail"] {
        if let Some(Value::String(s)) = m.get(k) {
            if !s.trim().is_empty() {
                return (code, redact_tokens(&trim(s)));
            }
        }
    }
    (code, String::new())
}

/// Never echo raw JWTs or long opaque bearer strings.
fn redact_tokens(s: &str) -> String {
    const PREFIXES: [&str; 4] = ["sk-ant-", "rt_", "ya29.", "1//"];
    s.split_whitespace()
        .map(|f| {
            let jwt = f.len() > 64 && f.matches('.').count() >= 2;
            if jwt || PREFIXES.iter().any(|p| f.starts_with(p)) {
                "[redacted]"
            } else {
                f
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// At most `max` bytes of `s`, cut at a character boundary.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn trim(s: &str) -> String {
    let s = s.trim();
    if s.len() > 220 {
        format!("{}…", clip(s, 220))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(status: u16, body: &str) -> StatusError {
        let (code, body) = parse_error_body(body.as_bytes());
        StatusError {
            status,
            code,
            body,
            retry_after: 0.0,
        }
    }

    #[test]
    fn terminal_grants() {
        assert!(err(
            400,
            r#"{"error":"invalid_grant","error_description":"Refresh token expired"}"#
        )
        .is_terminal_grant());
        assert!(err(
            401,
            r#"{"error":{"code":"refresh_token_reused","message":"used"}}"#
        )
        .is_terminal_grant());
        assert!(!err(429, r#"{"error":"invalid_grant"}"#).is_terminal_grant());
        assert!(!err(500, "oops").is_terminal_grant());
        assert!(
            !err(403, r#"{"error":{"type":"forbidden","message":"nope"}}"#).is_terminal_grant()
        );
    }

    #[test]
    fn messages() {
        assert_eq!(
            err(
                400,
                r#"{"error":"invalid_grant","error_description":"Bad token"}"#
            )
            .to_string(),
            "HTTP 400 (invalid_grant): Bad token"
        );
        assert_eq!(
            err(401, r#"{"error":{"type":"auth","message":"auth failed"}}"#).to_string(),
            "HTTP 401: auth failed"
        );
        assert_eq!(err(404, "{}").to_string(), "HTTP 404");
        assert_eq!(
            err(502, "bad  gateway sk-ant-abc").to_string(),
            "HTTP 502: bad gateway [redacted]"
        );
        assert_eq!(parse_retry_after("30"), 30.0);
        assert_eq!(parse_retry_after("x"), 0.0);
    }
}
