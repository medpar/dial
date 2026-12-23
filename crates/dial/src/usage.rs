//! The provider-neutral usage report, structured auth health states, and the
//! on-disk cache (~/.dial/usage.json).

use crate::gojson::{is_false, is_zero_i64};
use crate::{fsutil, paths, time::Time};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// Auth states. Only a terminal rejection from the OAuth token endpoint (or
/// missing tokens) produces `EXPIRED` / `LOGGED_OUT`; transient errors (429,
/// 5xx, offline, busy CLI) produce `ERROR` or `OK` and never block switching.
pub mod auth {
    pub const UNKNOWN: &str = "unknown";
    pub const OK: &str = "ok";
    pub const EXPIRED: &str = "expired";
    pub const LOGGED_OUT: &str = "logged_out";
    pub const ERROR: &str = "error";
}

/// One rate-limit window, e.g. the 5-hour session or the week.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub key: String,
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Time>,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub window_seconds: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub provider: String,
    pub profile_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_state: String,
    /// Fingerprint of the refresh token this report was evaluated against, so
    /// a refreshed or re-logged-in token never inherits a stale verdict.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token_fp: String,
    pub windows: Vec<Window>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<Extra>,
    #[serde(skip_serializing_if = "is_false")]
    pub limit_reached: bool,
    pub fetched_at: Time,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "is_false")]
    pub stale: bool,
    /// Pauses usage polling after an HTTP 429.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<Time>,
    /// Pauses token refresh retries after a transient failure, without
    /// resetting on skipped polls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_backoff_until: Option<Time>,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub refresh_failures: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Extra {
    pub label: String,
    pub value: String,
}

impl Report {
    /// The highest used percentage across windows.
    pub fn max(&self) -> f64 {
        self.windows.iter().fold(0.0, |m, w| {
            if w.used_percent > m {
                w.used_percent
            } else {
                m
            }
        })
    }

    /// Whether this cached report authoritatively marks the given token
    /// fingerprint as expired.
    pub fn is_expired_for(&self, token_fp: &str) -> bool {
        self.auth_state == auth::EXPIRED
            && (self.token_fp.is_empty() || token_fp.is_empty() || self.token_fp == token_fp)
    }
}

/// Names a window from its length: (key, label).
pub fn window_label(seconds: i64) -> (String, String) {
    const D: i64 = 86400;
    match seconds {
        0 => ("window".into(), "Window".into()),
        s if s <= 6 * 3600 => (format!("{}h", s / 3600), format!("{}h session", s / 3600)),
        s if (6 * D..=8 * D).contains(&s) => ("7d".into(), "Weekly".into()),
        s if (28 * D..=31 * D).contains(&s) => ("30d".into(), "Monthly".into()),
        s if s % D == 0 => (format!("{}d", s / D), format!("{} days", s / D)),
        s => (format!("{}h", s / 3600), format!("{}h window", s / 3600)),
    }
}

/// Reports keyed by "provider:id".
pub struct Cache {
    path: PathBuf,
    reports: Mutex<BTreeMap<String, Report>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct CacheFile {
    reports: BTreeMap<String, Report>,
}

impl Cache {
    pub fn load() -> Cache {
        let path = paths::dial_home().join("usage.json");
        let file: CacheFile = fsutil::read_json(&path).unwrap_or_default();
        Cache {
            path,
            reports: Mutex::new(file.reports),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Report>> {
        self.reports.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, key: &str) -> Option<Report> {
        self.lock().get(key).cloned()
    }

    pub fn put(&self, key: &str, r: Report) {
        self.lock().insert(key.to_string(), r);
    }

    pub fn delete(&self, key: &str) {
        self.lock().remove(key);
    }

    pub fn save(&self) -> Result<()> {
        let reports = self.lock();
        fsutil::write_json(
            &self.path,
            &CacheFile {
                reports: reports.clone(),
            },
            0o600,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(window_label(5 * 3600).1, "5h session");
        assert_eq!(window_label(7 * 86400), ("7d".into(), "Weekly".into()));
        assert_eq!(window_label(30 * 86400).1, "Monthly");
        assert_eq!(window_label(3 * 86400), ("3d".into(), "3 days".into()));
        assert_eq!(window_label(10 * 3600), ("10h".into(), "10h window".into()));
    }
}
