//! Official data comes from the providers themselves rather than local logs:
//!
//!   - Anthropic Admin API (Console organizations): usage_report/messages and
//!     cost_report, daily, with an Admin key (sk-ant-admin...);
//!   - OpenAI Administration API: organization/usage/completions and
//!     organization/costs, daily, with an Admin key;
//!   - the spend report CSV a Claude Team or Enterprise owner downloads from
//!     claude.ai (Analytics), imported as-is.
//!
//! Keys live in the macOS Keychain. Subscription logins (Claude Pro/Max/Team,
//! ChatGPT) have no history API: that usage only exists in the local logs.

mod api;
mod spend_report;

pub use api::verify_key;
pub use spend_report::{import, imports, remove_import, SpendReport};

use super::dir;
use crate::ctx::Ctx;
use crate::gojson::is_zero_i64;
use crate::time::Time;
use crate::{fsutil, keychain};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Anthropic,
    OpenAi,
}

impl Api {
    pub const ALL: [Api; 2] = [Api::Anthropic, Api::OpenAi];

    pub fn id(self) -> &'static str {
        match self {
            Api::Anthropic => "anthropic",
            Api::OpenAi => "openai",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Api::Anthropic => "Anthropic",
            Api::OpenAi => "OpenAI",
        }
    }

    fn file(self, extension: &str) -> PathBuf {
        official_dir().join(format!("{}.{extension}", self.id()))
    }

    fn keychain_service(self) -> String {
        format!("dial-tokens-{}-admin", self.id())
    }
}

impl fmt::Display for Api {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// The official data shown in the dashboard.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Official {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anthropic: Option<History>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openai: Option<History>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<SpendReport>,
}

/// One provider's API history.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub provider: String,
    pub connected: bool,
    #[serde(rename = "synced_at")]
    pub synced: Time,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub org: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub first_day: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_day: String,
    pub cost_usd: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<DayUsage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub costs: Vec<DayCost>,
}

/// One model's usage on one day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayUsage {
    pub day: String,
    pub model: String,
    pub input: i64,
    #[serde(rename = "cache_write_5m", skip_serializing_if = "is_zero_i64")]
    pub cw5: i64,
    #[serde(rename = "cache_write_1h", skip_serializing_if = "is_zero_i64")]
    pub cw1: i64,
    pub cache_read: i64,
    pub output: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub requests: i64,
    #[serde(rename = "web_searches", skip_serializing_if = "is_zero_i64")]
    pub web: i64,
}

impl DayUsage {
    fn tokens(&self) -> i64 {
        self.input + self.cw5 + self.cw1 + self.cache_read + self.output
    }
}

/// One day's billed amount for one line item.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayCost {
    pub day: String,
    pub usd: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub item: String,
}

fn official_dir() -> PathBuf {
    dir().join("official")
}

const KEYCHAIN_ACCOUNT: &str = "dial";

/// Stores an admin key: in the Keychain on macOS, a private file elsewhere.
pub fn set_admin_key(api: Api, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        bail!("empty key");
    }
    if keychain::available() {
        keychain::set(&api.keychain_service(), KEYCHAIN_ACCOUNT, key.as_bytes())
    } else {
        fsutil::write_atomic(&api.file("key"), key.as_bytes(), 0o600)
    }
}

/// The stored admin key, if any.
pub fn admin_key(api: Api) -> Option<String> {
    let key = if keychain::available() {
        keychain::get(&api.keychain_service(), KEYCHAIN_ACCOUNT)
    } else {
        fsutil::read(&api.file("key"))
    };
    let key = key.ok().filter(|k| !k.is_empty())?;
    Some(String::from_utf8_lossy(&key).trim().to_string())
}

/// Deletes the key and the downloaded history.
pub fn remove_admin_key(api: Api) -> Result<()> {
    keychain::delete(&api.keychain_service(), KEYCHAIN_ACCOUNT)?;
    let _ = fsutil::remove_all(&api.file("key"));
    let _ = fsutil::remove_all(&api.file("json"));
    Ok(())
}

impl Official {
    /// Gathers the stored official data, without using the network; `None` when
    /// there is none.
    pub fn load() -> Option<Official> {
        let history = |api: Api| {
            let connected = admin_key(api).is_some();
            let stored = History::load(api).or_else(|| connected.then(|| History::new(api)))?;
            Some(History {
                connected,
                ..stored
            })
        };
        let o = Official {
            anthropic: history(Api::Anthropic),
            openai: history(Api::OpenAi),
            imports: imports(),
        };
        Some(o).filter(|o| o.anthropic.is_some() || o.openai.is_some() || !o.imports.is_empty())
    }

    pub fn histories(&self) -> impl Iterator<Item = (Api, &History)> {
        let all = [
            (Api::Anthropic, &self.anthropic),
            (Api::OpenAi, &self.openai),
        ];
        all.into_iter()
            .filter_map(|(api, h)| Some((api, h.as_ref()?)))
    }
}

/// Downloads the usage reports of the connected providers and returns what went
/// wrong. A provider that synced without error less than `min_age` ago is
/// skipped, so frequent background syncs don't call the APIs every time.
pub fn sync(ctx: &Ctx, min_age: Duration, mut progress: impl FnMut(&str)) -> Vec<anyhow::Error> {
    let mut errors = Vec::new();
    for api in Api::ALL {
        let Some(key) = admin_key(api) else { continue };
        let stored = History::load(api);
        let fresh = |h: &History| h.error.is_empty() && h.synced.elapsed() < min_age.as_secs_f64();
        if stored.as_ref().is_some_and(fresh) {
            continue;
        }
        progress(&format!("Downloading {} usage history", api.name()));
        let mut history = stored.unwrap_or_else(|| History::new(api));
        if let Err(e) = history.sync(ctx, api, &key) {
            errors.push(e.context(api));
        }
    }
    errors
}

impl History {
    fn new(api: Api) -> History {
        History {
            provider: api.id().into(),
            ..History::default()
        }
    }

    fn load(api: Api) -> Option<History> {
        fsutil::read_json(&api.file("json")).ok()
    }

    fn sync(&mut self, ctx: &Ctx, api: Api, key: &str) -> Result<()> {
        let now = Time::now();
        let res = api::Client::new(api, key).fetch(ctx, self, &now);
        self.synced = now;
        self.error = res
            .as_ref()
            .err()
            .map_or(String::new(), |e| format!("{e:#}"));
        self.summarize();
        res.and(fsutil::write_json(&api.file("json"), self, 0o600))
    }

    /// Orders the rows and totals them.
    fn summarize(&mut self) {
        self.usage
            .sort_by(|a, b| (&a.day, &a.model).cmp(&(&b.day, &b.model)));
        self.costs
            .sort_by(|a, b| (&a.day, &a.item).cmp(&(&b.day, &b.item)));
        self.cost_usd = self.costs.iter().fold(0.0, |sum, c| sum + c.usd);
        let day = |u: Option<&DayUsage>| u.map(|u| u.day.clone()).unwrap_or_default();
        self.first_day = day(self.usage.first());
        self.last_day = day(self.usage.last());
    }

    /// Drops the rows from `day` on, which are about to be downloaded again.
    fn truncate_from(&mut self, day: &str) {
        self.usage.retain(|u| u.day.as_str() < day);
        self.costs.retain(|c| c.day.as_str() < day);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        let usage = |day: &str, model: &str| DayUsage {
            day: day.into(),
            model: model.into(),
            ..DayUsage::default()
        };
        let cost = |day: &str, usd: f64| DayCost {
            day: day.into(),
            usd,
            item: String::new(),
        };
        let mut h = History {
            usage: vec![
                usage("2026-12-02", "b"),
                usage("2026-12-02", "a"),
                usage("2026-12-01", "z"),
            ],
            costs: vec![cost("2026-12-02", 1.5), cost("2026-11-30", 2.0)],
            ..History::default()
        };
        h.summarize();
        assert_eq!(
            (h.first_day.as_str(), h.last_day.as_str(), h.cost_usd),
            ("2026-12-01", "2026-12-02", 3.5)
        );
        assert_eq!(h.usage[1].model, "a");
        h.truncate_from("2026-12-02");
        h.summarize();
        assert_eq!(
            (h.usage.len(), h.costs.len(), h.last_day.as_str()),
            (1, 1, "2026-12-01")
        );
    }
}
