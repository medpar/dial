//! Downloads daily usage and costs from the Anthropic Admin API and the OpenAI
//! Administration API.

use super::{Api, DayCost, DayUsage, History};
use crate::ctx::Ctx;
use crate::httpx::{self, StatusError};
use crate::time::{Time, DAY};
use crate::tokens::calendar::{day_number, day_string};
use anyhow::{anyhow, Result};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;
use std::ops::Range;
use url::form_urlencoded;

/// Where the first sync stops walking back: 2023-01-01, before either API.
const FIRST_DAY: i64 = 19_358;
/// The most days one request may ask for.
const WINDOW: i64 = 31;
/// Reports can still change for a few days, so those are downloaded again.
const OVERLAP: i64 = 3;

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default)]
    data: Vec<Bucket<T>>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    next_page: String,
}

#[derive(Deserialize)]
struct Bucket<T> {
    /// Anthropic's start of the day.
    #[serde(default)]
    starting_at: String,
    /// OpenAI's.
    #[serde(default)]
    start_time: i64,
    #[serde(default)]
    results: Vec<T>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AnthropicUsage {
    uncached_input_tokens: i64,
    cache_creation: CacheCreation,
    cache_read_input_tokens: i64,
    output_tokens: i64,
    model: String,
    server_tool_use: ServerTools,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CacheCreation {
    ephemeral_1h_input_tokens: i64,
    ephemeral_5m_input_tokens: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ServerTools {
    web_search_requests: i64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AnthropicCost {
    /// In cents, as text.
    amount: String,
    description: String,
    model: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Organization {
    name: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpenAiUsage {
    input_tokens: i64,
    input_cached_tokens: i64,
    output_tokens: i64,
    num_model_requests: i64,
    model: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpenAiCost {
    amount: Amount,
    line_item: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Amount {
    value: f64,
}

/// Checks a key against its provider before it is stored, so a wrong key never
/// shows up as a connection.
pub fn verify_key(ctx: &Ctx, api: Api, key: &str) -> Result<()> {
    Client::new(api, key).verify(ctx)
}

fn rejected(e: &anyhow::Error) -> bool {
    httpx::status_error(e).is_some_and(|StatusError { status, .. }| matches!(status, 401 | 403))
}

pub struct Client {
    api: Api,
    base: &'static str,
    headers: Vec<(&'static str, String)>,
}

impl Client {
    pub fn new(api: Api, key: &str) -> Client {
        let (base, auth) = match api {
            Api::Anthropic => (
                "https://api.anthropic.com/v1/organizations",
                vec![
                    ("x-api-key", key.to_string()),
                    ("anthropic-version", "2023-06-01".into()),
                ],
            ),
            Api::OpenAi => (
                "https://api.openai.com/v1/organization",
                vec![("Authorization", format!("Bearer {key}"))],
            ),
        };
        let headers = auth
            .into_iter()
            .chain([("User-Agent", "dial".to_string())])
            .collect();
        Client { api, base, headers }
    }

    fn get<T: DeserializeOwned>(&self, ctx: &Ctx, path: &str) -> Result<T> {
        let headers: Vec<(&str, &str)> =
            self.headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        httpx::get(ctx, &format!("{}/{path}", self.base), &headers)
    }

    fn verify(&self, ctx: &Ctx) -> Result<()> {
        let res = match self.api {
            Api::Anthropic => self.get::<Organization>(ctx, "me").map(drop),
            Api::OpenAi => {
                let since = Time::now().unix() - DAY;
                self.get::<IgnoredAny>(ctx, &format!("costs?limit=1&start_time={since}"))
                    .map(drop)
            }
        };
        res.map_err(|e| match self.api {
            _ if !rejected(&e) => e.context("couldn't check the key"),
            Api::Anthropic => anyhow!("Anthropic rejected the key; usage reports need an Admin key (sk-ant-admin…) from Console → Settings → Admin keys"),
            Api::OpenAi => anyhow!("OpenAI rejected the key; usage reports need an Admin key from platform.openai.com → Organization → Admin keys"),
        })
    }

    /// Brings `history` up to `now`: the last days when it has some, everything
    /// on a first sync.
    pub fn fetch(&self, ctx: &Ctx, history: &mut History, now: &Time) -> Result<()> {
        if self.api == Api::Anthropic {
            match self.get::<Organization>(ctx, "me") {
                Ok(org) if !org.name.is_empty() => history.org = org.name,
                Err(e) if rejected(&e) => {
                    return Err(anyhow!("the Admin API rejected the key ({e:#}); it needs an Admin key (sk-ant-admin…) from a Console organization"));
                }
                _ => {}
            }
        }
        let resumed = day_number(&history.last_day).map(|day| day - OVERLAP);
        let start = resumed.unwrap_or(FIRST_DAY);
        history.truncate_from(&resumed.map_or(String::new(), day_string));
        // Newest first; a first sync stops after a year of silence before the
        // oldest usage, or two years without any.
        let mut end = now.unix().div_euclid(DAY) + 1;
        let mut silent = 0;
        while end > start {
            let found = self.window(ctx, history, (end - WINDOW).max(start)..end).map_err(|e| {
                if self.api == Api::OpenAi && rejected(&e) {
                    anyhow!("the Administration API rejected the key ({e:#}); it needs an Admin key from platform.openai.com")
                } else {
                    e
                }
            })?;
            silent = if found { 0 } else { silent + 1 };
            if resumed.is_none() && (silent >= 24 || silent >= 12 && !history.usage.is_empty()) {
                break;
            }
            end -= WINDOW;
        }
        Ok(())
    }

    /// Adds what happened on `days`. Returns whether anything did.
    fn window(&self, ctx: &Ctx, history: &mut History, days: Range<i64>) -> Result<bool> {
        let before = history.usage.len() + history.costs.len();
        match self.api {
            Api::Anthropic => {
                self.pages(
                    ctx,
                    "usage_report/messages",
                    "model",
                    true,
                    days.clone(),
                    |b: Bucket<AnthropicUsage>| {
                        let day = day_of(&b.starting_at);
                        history.usage.extend(
                            b.results
                                .into_iter()
                                .map(|r| DayUsage {
                                    day: day.clone(),
                                    model: r.model,
                                    input: r.uncached_input_tokens,
                                    cw5: r.cache_creation.ephemeral_5m_input_tokens,
                                    cw1: r.cache_creation.ephemeral_1h_input_tokens,
                                    cache_read: r.cache_read_input_tokens,
                                    output: r.output_tokens,
                                    requests: 0,
                                    web: r.server_tool_use.web_search_requests,
                                })
                                .filter(|u| u.tokens() > 0),
                        );
                    },
                )?;
                self.pages(
                    ctx,
                    "cost_report",
                    "description",
                    false,
                    days,
                    |b: Bucket<AnthropicCost>| {
                        let day = day_of(&b.starting_at);
                        history.costs.extend(
                            b.results
                                .into_iter()
                                .map(|r| DayCost {
                                    day: day.clone(),
                                    usd: r.amount.parse().unwrap_or(0.0) / 100.0,
                                    item: if r.description.is_empty() {
                                        r.model
                                    } else {
                                        r.description
                                    },
                                })
                                .filter(|c| c.usd != 0.0),
                        );
                    },
                )?;
            }
            Api::OpenAi => {
                self.pages(
                    ctx,
                    "usage/completions",
                    "model",
                    true,
                    days.clone(),
                    |b: Bucket<OpenAiUsage>| {
                        let day = day_string(b.start_time.div_euclid(DAY));
                        history.usage.extend(
                            b.results
                                .into_iter()
                                .map(|r| DayUsage {
                                    day: day.clone(),
                                    model: r.model,
                                    input: (r.input_tokens - r.input_cached_tokens).max(0),
                                    cache_read: r.input_cached_tokens,
                                    output: r.output_tokens,
                                    requests: r.num_model_requests,
                                    ..DayUsage::default()
                                })
                                .filter(|u| u.tokens() > 0),
                        );
                    },
                )?;
                self.pages(
                    ctx,
                    "costs",
                    "line_item",
                    true,
                    days,
                    |b: Bucket<OpenAiCost>| {
                        let day = day_string(b.start_time.div_euclid(DAY));
                        history.costs.extend(
                            b.results
                                .into_iter()
                                .map(|r| DayCost {
                                    day: day.clone(),
                                    usd: r.amount.value,
                                    item: r.line_item,
                                })
                                .filter(|c| c.usd != 0.0),
                        );
                    },
                )?;
            }
        }
        Ok(history.usage.len() + history.costs.len() > before)
    }

    /// Calls `f` with every daily bucket of a report over `days`.
    fn pages<T: DeserializeOwned + Default>(
        &self,
        ctx: &Ctx,
        report: &str,
        group_by: &str,
        daily: bool,
        days: Range<i64>,
        mut f: impl FnMut(Bucket<T>),
    ) -> Result<()> {
        let midnight = |day: i64| match self.api {
            Api::Anthropic => format!("{}T00:00:00Z", day_string(day)),
            Api::OpenAi => (day * DAY).to_string(),
        };
        let (group, start, end) = match self.api {
            Api::Anthropic => ("group_by[]", "starting_at", "ending_at"),
            Api::OpenAi => ("group_by", "start_time", "end_time"),
        };
        let mut page = String::new();
        loop {
            let mut query = form_urlencoded::Serializer::new(String::new());
            if daily {
                query.append_pair("bucket_width", "1d");
            }
            query.append_pair(end, &midnight(days.end));
            query.append_pair(group, group_by);
            query.append_pair("limit", &WINDOW.to_string());
            if !page.is_empty() {
                query.append_pair("page", &page);
            }
            query.append_pair(start, &midnight(days.start));
            let answer: Page<T> = self.get(ctx, &format!("{report}?{}", query.finish()))?;
            answer.data.into_iter().for_each(&mut f);
            if !answer.has_more || answer.next_page.is_empty() {
                return Ok(());
            }
            page = answer.next_page;
        }
    }
}

/// The UTC day of a timestamp.
fn day_of(s: &str) -> String {
    match Time::parse(s) {
        Some(t) => day_string(t.unix().div_euclid(DAY)),
        None => s.get(..10).unwrap_or(s).into(),
    }
}
