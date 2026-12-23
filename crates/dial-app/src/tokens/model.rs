//! What `dial tokens --json` and `dial tokens settings --json` print.

use crate::model::{list, Stamp};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
pub struct Dashboard {
    pub currency: String,
    #[serde(default)]
    pub usd_per_eur: Option<f64>,
    pub today: String,
    pub first_day: String,
    pub days: i64,
    #[serde(deserialize_with = "list")]
    pub platforms: Vec<Platform>,
    #[serde(deserialize_with = "list")]
    pub apps: Vec<App>,
    #[serde(deserialize_with = "list")]
    pub machines: Vec<Machine>,
    #[serde(deserialize_with = "list")]
    pub accounts: Vec<Account>,
    #[serde(deserialize_with = "list")]
    pub models: Vec<Model>,
    #[serde(deserialize_with = "list")]
    pub projects: Vec<Project>,
    #[serde(deserialize_with = "list")]
    pub facts: Vec<Fact>,
    #[serde(deserialize_with = "list")]
    pub hours: Vec<Hour>,
    #[serde(deserialize_with = "list")]
    pub sessions: Vec<Session>,
    pub recent: Recent,
    pub totals: Totals,
    #[serde(default, deserialize_with = "list")]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub official: Option<Official>,
    #[serde(default, deserialize_with = "list")]
    pub sources: Vec<Source>,
    #[serde(default, deserialize_with = "list")]
    pub remotes: Vec<Remote>,
    #[serde(default, deserialize_with = "list")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Platform {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct App {
    pub name: String,
    pub platform: String,
}

#[derive(Debug, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub remote: bool,
}

#[derive(Debug, Deserialize)]
pub struct Project {
    pub name: String,
    #[serde(default, deserialize_with = "list")]
    pub paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Account {
    pub id: String,
    pub platform: String,
    pub label: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
    pub known: bool,
    #[serde(default)]
    pub unattributed: bool,
}

#[derive(Debug, Deserialize)]
pub struct Model {
    pub name: String,
    pub priced: bool,
    #[serde(default)]
    pub input_price: Option<f64>,
    #[serde(default)]
    pub output_price: Option<f64>,
    #[serde(default)]
    pub cache_read_price: Option<f64>,
}

/// One day of one combination, in the order of the engine's `fact_columns`.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "[i64; 15]")]
pub struct Fact {
    pub day: i64,
    pub platform: usize,
    pub app: usize,
    pub machine: usize,
    pub account: usize,
    pub model: usize,
    pub project: usize,
    pub requests: i64,
    pub input: i64,
    pub cache_write: i64,
    pub cache_read: i64,
    pub output: i64,
    pub reasoning: i64,
    /// USD millionths
    pub cost: i64,
}

impl From<[i64; 15]> for Fact {
    fn from(f: [i64; 15]) -> Fact {
        Fact {
            day: f[0],
            platform: f[1] as usize,
            app: f[2] as usize,
            machine: f[3] as usize,
            account: f[4] as usize,
            model: f[5] as usize,
            project: f[6] as usize,
            requests: f[8],
            input: f[9],
            cache_write: f[10],
            cache_read: f[11],
            output: f[12],
            reasoning: f[13],
            cost: f[14],
        }
    }
}

impl Fact {
    pub fn tokens(&self) -> i64 {
        self.input + self.cache_write + self.cache_read + self.output
    }
}

/// One hour of one combination, in the order of `hour_columns`.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "[i64; 9]")]
pub struct Hour {
    pub day: i64,
    pub hour: usize,
    pub platform: usize,
    pub app: usize,
    pub machine: usize,
    pub account: usize,
    pub tokens: i64,
    pub cost: i64,
}

impl From<[i64; 9]> for Hour {
    fn from(h: [i64; 9]) -> Hour {
        Hour {
            day: h[0],
            hour: h[1] as usize,
            platform: h[2] as usize,
            app: h[3] as usize,
            machine: h[4] as usize,
            account: h[5] as usize,
            tokens: h[6],
            cost: h[7],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Session {
    pub platform: usize,
    pub app: usize,
    pub machine: usize,
    pub account: usize,
    pub project: usize,
    pub model: usize,
    #[serde(default)]
    pub title: Option<String>,
    pub end: i64,
    pub tokens: i64,
    pub cost_micros: i64,
}

#[derive(Debug, Deserialize)]
pub struct Window {
    pub tokens: i64,
    pub cost_micros: i64,
    pub requests: i64,
}

#[derive(Debug, Deserialize)]
pub struct Recent {
    pub last_hour: Window,
    pub last_5h: Window,
    #[serde(deserialize_with = "list")]
    pub per_minute: Vec<i64>,
}

#[derive(Debug, Deserialize)]
pub struct Totals {
    pub tokens: i64,
    pub active_days: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Subscription {
    pub account: usize,
    pub name: String,
    pub price: f64,
    pub currency: String,
    pub since: String,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub machine: String,
    pub files: i64,
    pub kept_deleted: i64,
    pub errors: i64,
    pub records: i64,
    pub tokens: i64,
    #[serde(default)]
    pub first: Option<String>,
    #[serde(default)]
    pub last: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Remote {
    pub name: String,
    #[serde(default)]
    pub synced_at: Option<String>,
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
    pub files: i64,
    pub records: i64,
    #[serde(default)]
    pub disabled: bool,
}

impl Remote {
    pub fn synced(&self) -> Option<Stamp> {
        moment(self.synced_at.as_deref())
    }

    pub fn too_old(&self) -> bool {
        !self.ok
            && self
                .message
                .as_deref()
                .is_some_and(|m| m.contains("too old"))
    }
}

#[derive(Debug, Deserialize)]
pub struct Official {
    #[serde(default)]
    pub anthropic: Option<OfficialSource>,
    #[serde(default)]
    pub openai: Option<OfficialSource>,
    #[serde(default, deserialize_with = "list")]
    pub imports: Vec<Import>,
}

#[derive(Debug, Deserialize)]
pub struct OfficialSource {
    pub connected: bool,
    #[serde(default)]
    pub synced_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub first_day: Option<String>,
    #[serde(default)]
    pub last_day: Option<String>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct Import {
    pub id: String,
    pub file: String,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    pub totals: ImportTotals,
}

#[derive(Debug, Deserialize)]
pub struct ImportTotals {
    #[serde(default)]
    pub input: Option<i64>,
    #[serde(default)]
    pub output: Option<i64>,
    #[serde(default)]
    pub net_usd: Option<f64>,
    #[serde(default)]
    pub gross_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Plan {
    pub name: String,
    pub price: f64,
    pub currency: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub skip_remotes: bool,
    #[serde(deserialize_with = "list")]
    pub catalog: Vec<Plan>,
    #[serde(default)]
    pub assign: Option<BTreeMap<String, String>>,
}

/// A sync time, or nothing for Go's zero time.
pub fn moment(s: Option<&str>) -> Option<Stamp> {
    Stamp::parse(s?).filter(|s| s.0 > 0.0)
}
