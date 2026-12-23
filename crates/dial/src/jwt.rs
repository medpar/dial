//! Decodes JWT payloads without verifying them. dial only reads claims from
//! tokens the CLIs already trust; it never makes auth decisions from them.

use base64::engine::{general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{Map, Value};

pub fn claims(token: &str) -> Option<Map<String, Value>> {
    let seg = token.split('.').nth(1)?;
    let data = URL_SAFE_NO_PAD.decode(seg.trim_end_matches('=')).ok()?;
    match serde_json::from_slice(&data).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The exp claim in unix seconds, or 0.
pub fn exp(token: &str) -> i64 {
    claims(token)
        .and_then(|c| c.get("exp")?.as_f64())
        .map_or(0, |f| f as i64)
}
