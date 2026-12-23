//! What usage would have cost on the providers' pay-as-you-go APIs, which is
//! how dial values usage covered by a subscription.

use super::dir;
use super::models::{self, normalize};
use super::price_table;
use super::record::{Rec, FAST, US_ONLY};
use crate::fsutil;
use crate::gojson::{self, is_false, is_zero_f64, is_zero_i64};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A model's public API list price in USD per million tokens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Price {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub input: f64,
    pub output: f64,
    #[serde(rename = "cache_write_5m")]
    pub cw5: f64,
    #[serde(rename = "cache_write_1h")]
    pub cw1: f64,
    #[serde(rename = "cache_read")]
    pub cr: f64,
    /// Above this many prompt tokens (input + cache), the long_* rates apply.
    #[serde(rename = "long_context_above", skip_serializing_if = "is_zero_i64")]
    pub long_at: i64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub long_input: f64,
    #[serde(skip_serializing_if = "is_zero_f64")]
    pub long_output: f64,
    #[serde(rename = "long_cache_write_5m", skip_serializing_if = "is_zero_f64")]
    pub long_cw5: f64,
    #[serde(rename = "long_cache_write_1h", skip_serializing_if = "is_zero_f64")]
    pub long_cw1: f64,
    #[serde(rename = "long_cache_read", skip_serializing_if = "is_zero_f64")]
    pub long_cr: f64,
    /// The fast-mode or priority-tier multiplier (0 means 2).
    #[serde(rename = "fast_multiplier", skip_serializing_if = "is_zero_f64")]
    pub fast: f64,
    /// The server-side web search fee per 1,000 searches.
    #[serde(rename = "web_search_per_1k", skip_serializing_if = "is_zero_f64")]
    pub web_per_1k: f64,
    /// Codex's plan-credit rate per million tokens: input, cached, output.
    #[serde(rename = "codex_credits", skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<f64>,
    /// Taken from an earlier edition of the official list.
    #[serde(skip_serializing_if = "is_false")]
    pub legacy: bool,
    /// Set by the user in ~/.dial/tokens/pricing.json.
    #[serde(skip_serializing_if = "is_false")]
    pub custom: bool,
    /// Replaces this price for calls made at or after `next_from` (Unix time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Box<Price>>,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub next_from: i64,
}

/// The rates one call is billed at.
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cw5: f64,
    pub cw1: f64,
    pub cr: f64,
}

impl Price {
    fn rates(&self, prompt: i64) -> Rates {
        if self.long_at > 0 && prompt > self.long_at {
            Rates {
                input: self.long_input,
                output: self.long_output,
                cw5: self.long_cw5,
                cw1: self.long_cw1,
                cr: self.long_cr,
            }
        } else {
            Rates {
                input: self.input,
                output: self.output,
                cw5: self.cw5,
                cw1: self.cw1,
                cr: self.cr,
            }
        }
    }

    /// What `r` would have cost at list price, in USD.
    pub fn cost(&self, r: &Rec) -> f64 {
        if let Some(next) = self
            .next
            .as_ref()
            .filter(|_| self.next_from > 0 && r.ts >= self.next_from)
        {
            return next.cost(r);
        }
        let rate = self.rates(r.input + r.cw5 + r.cw1 + r.cr);
        let mut c = (r.input as f64 * rate.input
            + r.cw5 as f64 * rate.cw5
            + r.cw1 as f64 * rate.cw1
            + r.cr as f64 * rate.cr
            + r.out as f64 * rate.output)
            / 1e6;
        if r.flags & FAST != 0 {
            c *= if self.fast == 0.0 { 2.0 } else { self.fast };
        }
        if r.flags & US_ONLY != 0 {
            c *= 1.1;
        }
        c + f64::from(r.web) * self.web_per_1k / 1000.0
    }

    /// The plan-credit equivalent of `r`; 0 when the model has no credit rate.
    pub fn codex_credits(&self, r: &Rec) -> f64 {
        let [input, cached, output] = self.credits[..] else {
            return 0.0;
        };
        ((r.input + r.cw5 + r.cw1) as f64 * input + r.cr as f64 * cached + r.out as f64 * output)
            / 1e6
    }
}

type PriceList = BTreeMap<String, Price>;

fn builtin() -> &'static PriceList {
    static LIST: OnceLock<PriceList> = OnceLock::new();
    LIST.get_or_init(|| {
        price_table::builtin()
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect()
    })
}

/// The user's own prices.
fn custom() -> &'static PriceList {
    static LIST: OnceLock<PriceList> = OnceLock::new();
    LIST.get_or_init(|| {
        let data = fsutil::read(&dir().join("pricing.json")).unwrap_or_default();
        let mut list: BTreeMap<String, Map<String, Value>> =
            gojson::from_slice(&data).unwrap_or_default();
        // The file is written by hand, so key case is forgiven.
        for price in list.values_mut() {
            *price = std::mem::take(price)
                .into_iter()
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect();
        }
        let list: PriceList =
            gojson::from_slice(&serde_json::to_vec(&list).unwrap_or_default()).unwrap_or_default();
        list.into_iter()
            .map(|(model, p)| {
                let id = normalize(&model);
                (
                    id.clone(),
                    Price {
                        id,
                        custom: true,
                        ..p
                    },
                )
            })
            .collect()
    })
}

/// The list price of a model, if dial knows it.
pub fn price_for(model: &str) -> Option<&'static Price> {
    let id = normalize(model);
    if id.is_empty() {
        return None;
    }
    let listed = |id: &str| {
        custom()
            .get(id)
            .or_else(|| builtin().get(models::alias(id).unwrap_or(id)))
    };
    listed(&id).or_else(|| {
        let base = models::base(&id);
        listed(base).filter(|_| base != id)
    })
}

/// Every known price, custom ones included, by vendor and id.
pub fn prices() -> Vec<&'static Price> {
    let mut all: BTreeMap<&str, &Price> =
        builtin().iter().map(|(id, p)| (id.as_str(), p)).collect();
    all.extend(custom().iter().map(|(id, p)| (id.as_str(), p)));
    let mut list: Vec<&Price> = all.into_values().collect();
    list.sort_by(|a, b| (&a.vendor, &a.id).cmp(&(&b.vendor, &b.id)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Time;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn variants_share_a_price() {
        for id in [
            "gemini-3.8-flash-control",
            "gemini-3.8-flash-n",
            "gemini-4-hydrogen-tiered-high",
            "claude-opus-4-6-thinking",
            "sonnet",
        ] {
            assert!(price_for(id).is_some(), "{id}");
        }
        assert!(price_for("gpt-reserve").is_none());
        assert_eq!(price_for("gemini-4-neon-h").unwrap().id, "gemini-4-neon");
    }

    #[test]
    fn cost() {
        let p = price_for("claude-opus-5-5").unwrap();
        // 1M of each kind: 4 in + 5 cw5 + 8 cw1 + 0.20 cr + 20 out.
        let m = 1_000_000;
        let mut r = Rec {
            input: m,
            cw5: m,
            cw1: m,
            cr: m,
            out: m,
            ..Rec::default()
        };
        approx(p.cost(&r), 4.0 + 5.0 + 8.0 + 0.20 + 20.0);
        r.flags = FAST;
        approx(p.cost(&r), 2.0 * (4.0 + 5.0 + 8.0 + 0.20 + 20.0));
        r.flags = US_ONLY;
        approx(p.cost(&r), 1.1 * (4.0 + 5.0 + 8.0 + 0.20 + 20.0));
        // Long context: a >200K prompt on Sonnet 4.5 uses the higher rates.
        let long = Rec {
            input: 300_000,
            out: 1000,
            ..Rec::default()
        };
        approx(
            price_for("claude-sonnet-4-5").unwrap().cost(&long),
            0.3 * 6.0 + 0.001 * 22.5,
        );
        // Web searches are billed per thousand.
        approx(
            p.cost(&Rec {
                web: 10,
                ..Rec::default()
            }),
            0.10,
        );
        let codex = Rec {
            input: m,
            cr: m,
            out: m,
            ..Rec::default()
        };
        approx(
            price_for("gpt-6.1-sol").unwrap().codex_credits(&codex),
            50.0 + 2.5 + 250.0,
        );
        approx(p.codex_credits(&codex), 0.0);
    }

    #[test]
    fn dated_prices() {
        let p = price_for("gemini-3.8-flash").unwrap();
        let at = |s: &str| Rec {
            ts: Time::parse(s).unwrap().unix(),
            input: 1_000_000,
            out: 1_000_000,
            ..Rec::default()
        };
        approx(p.cost(&at("2026-12-31T12:00:00Z")), 0.75 + 3.75);
        approx(p.cost(&at("2027-01-02T00:00:00Z")), 1.50 + 7.50);
    }
}
