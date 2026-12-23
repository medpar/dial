//! The user's choices for the token dashboard (settings.json), and the plans
//! accounts are assumed to be on when nothing was chosen.

use super::dir;
use crate::fsutil;
use crate::gojson::{is_false, lenient};
use crate::vault::Provider;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The display currency: "USD" (default) or "EUR".
    #[serde(deserialize_with = "lenient", skip_serializing_if = "String::is_empty")]
    pub currency: String,
    /// Labels and subscription history by account key.
    #[serde(
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub accounts: BTreeMap<String, AccountSettings>,
    /// Leaves configured remotes out of syncs.
    #[serde(deserialize_with = "lenient", skip_serializing_if = "is_false")]
    pub skip_remotes: bool,
    /// Maps "unknown:<platform>" to the account that unattributed usage of that
    /// platform counts towards (older logs carry no account).
    #[serde(
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub assign: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    #[serde(deserialize_with = "lenient", skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The subscription history; an empty list means "use the default".
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<Plan>,
    /// The user pays nothing for this account (overrides defaults).
    #[serde(deserialize_with = "lenient", skip_serializing_if = "is_false")]
    pub no_plan: bool,
}

/// One subscription period.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    #[serde(deserialize_with = "lenient")]
    pub name: String,
    /// Per month.
    #[serde(deserialize_with = "lenient")]
    pub price: f64,
    /// USD or EUR.
    #[serde(deserialize_with = "lenient")]
    pub currency: String,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "String::is_empty")]
    pub since: String,
    #[serde(deserialize_with = "lenient", skip_serializing_if = "String::is_empty")]
    pub until: String,
}

fn path() -> PathBuf {
    dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        let mut s: Settings = fsutil::read_json(&path()).unwrap_or_default();
        if s.currency.is_empty() {
            s.currency = "USD".into();
        }
        s
    }

    pub fn save(&self) -> Result<()> {
        fsutil::write_json(&path(), self, 0o600)
    }
}

/// Common plans, at their public monthly list price.
const CATALOG: [(&str, f64, &str); 13] = [
    ("Claude Pro", 20.0, "USD"),
    ("Claude Max 5x", 100.0, "USD"),
    ("Claude Ultra", 200.0, "USD"),
    ("Claude Team · Standard seat", 25.0, "USD"),
    ("Claude Team · Premium seat", 125.0, "USD"),
    ("Claude Enterprise", 20.0, "USD"),
    ("ChatGPT Go", 8.0, "USD"),
    ("ChatGPT Plus", 20.0, "USD"),
    ("ChatGPT Pro", 200.0, "USD"),
    ("ChatGPT Business", 25.0, "USD"),
    ("Google AI Plus", 4.99, "EUR"),
    ("Google AI Pro", 21.99, "EUR"),
    ("Google AI Ultra", 219.99, "EUR"),
];

pub fn plan_catalog() -> Vec<Plan> {
    CATALOG
        .into_iter()
        .map(|(name, price, currency)| Plan {
            name: name.into(),
            price,
            currency: currency.into(),
            ..Plan::default()
        })
        .collect()
}

/// Guesses the paid subscription of a stored account from what its provider
/// reports. Plans that cost nothing extra count as none.
pub fn default_plan(provider: Provider, plan: &str, tier: &str) -> Option<Plan> {
    let reported = format!("{plan} {tier}").to_lowercase();
    let has = |word: &str| reported.contains(word);
    let name = match provider {
        Provider::Claude if has("enterprise") => "Claude Enterprise",
        Provider::Claude if has("team") && (has("max") || has("premium")) => {
            "Claude Team · Premium seat"
        }
        Provider::Claude if has("team") => "Claude Team · Standard seat",
        Provider::Claude if has("20x") || has("ultra") => "Claude Ultra",
        Provider::Claude if has("max") => "Claude Max 5x",
        Provider::Claude if has("pro") => "Claude Pro",
        Provider::Codex if has("enterprise") || has("edu") => return None,
        Provider::Codex if has("business") || has("team") => "ChatGPT Business",
        Provider::Codex if has("pro") => "ChatGPT Pro",
        Provider::Codex if has("plus") => "ChatGPT Plus",
        Provider::Codex if has("go") => "ChatGPT Go",
        Provider::Antigravity if has("ultra") => "Google AI Ultra",
        Provider::Antigravity if has("pro") => "Google AI Pro",
        Provider::Antigravity if has("plus") => "Google AI Plus",
        _ => return None,
    };
    plan_catalog().into_iter().find(|p| p.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gojson;

    #[test]
    fn default_plans() {
        let name = |p, plan: &str, tier: &str| default_plan(p, plan, tier).map(|p| p.name);
        assert_eq!(
            name(Provider::Claude, "max", "default_claude_max_20x").as_deref(),
            Some("Claude Ultra")
        );
        assert_eq!(
            name(Provider::Claude, "team", "premium").as_deref(),
            Some("Claude Team · Premium seat")
        );
        assert_eq!(name(Provider::Claude, "free", ""), None);
        assert_eq!(name(Provider::Codex, "education", ""), None);
        assert_eq!(
            name(Provider::Codex, "Pro", "").as_deref(),
            Some("ChatGPT Pro")
        );
        assert_eq!(
            name(Provider::Antigravity, "Google AI Pro", "").as_deref(),
            Some("Google AI Pro")
        );
        assert_eq!(name(Provider::Unknown, "pro", ""), None);
    }

    #[test]
    fn a_bad_value_costs_only_itself() {
        let text = br#"{"currency":"EUR","skip_remotes":"yes","accounts":{"claude:a/b":{"label":7,"plans":[{"name":"Mine","price":"9"}]}}}"#;
        let s: Settings = gojson::from_slice(text).unwrap();
        assert_eq!((s.currency.as_str(), s.skip_remotes), ("EUR", false));
        let a = &s.accounts["claude:a/b"];
        assert_eq!(
            (a.label.as_str(), a.plans[0].name.as_str(), a.plans[0].price),
            ("", "Mine", 0.0)
        );
    }
}
