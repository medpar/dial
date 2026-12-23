//! Decides which account and machine each log file's usage belongs to.

use super::Platform;
use crate::httpx::clip;
use crate::paths;
use crate::state::{Config, Remote};
use crate::tokens::calendar::{day_string, Zone};
use crate::tokens::meta::looks_uuid;
use crate::tokens::record::{FileEntry, SessMeta};
use crate::tokens::settings::{default_plan, Settings};
use crate::tokens::timeline::{timeline, TimelineEntry};
use crate::vault::{Profile, Provider, Vault};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Account {
    pub id: String,
    platform: String,
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    alias: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    org: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    plan: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    profile_id: String,
    known: bool,
    #[serde(rename = "unattributed", skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
}

/// One paid plan period of an account.
#[derive(Clone, Debug, Serialize)]
pub struct Subscription {
    pub account: usize,
    pub name: String,
    pub price: f64,
    pub currency: String,
    pub since: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub until: String,
    /// Guessed from the stored account.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    default: bool,
}

/// The switches that apply to a file: this machine's, or those its host sent.
pub type Switches<'a> = Option<&'a [TimelineEntry]>;

pub struct Resolver<'a> {
    settings: &'a Settings,
    /// Stored accounts with their keys.
    profiles: Vec<(String, Profile)>,
    /// This machine's switches by target.
    timeline: HashMap<String, Vec<TimelineEntry>>,
    remotes: Vec<Remote>,
    /// The parent of dial's own Claude Desktop windows.
    windows: String,
}

impl<'a> Resolver<'a> {
    pub fn new(settings: &'a Settings) -> Resolver<'a> {
        let profiles = Vault::open()
            .all()
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.key(), p))
            .collect();
        let mut by_target: HashMap<String, Vec<TimelineEntry>> = HashMap::new();
        for e in timeline() {
            by_target.entry(e.target.clone()).or_default().push(e);
        }
        Resolver {
            settings,
            profiles,
            timeline: by_target,
            remotes: Config::load().remotes,
            windows: format!("{}/desktop/claude/", paths::dial_home().display()),
        }
    }

    /// The first stored account of `provider` that satisfies `is`.
    fn stored(
        &self,
        provider: Provider,
        is: impl Fn(&Profile) -> bool,
    ) -> Option<&(String, Profile)> {
        self.profiles
            .iter()
            .find(|(_, p)| p.provider == provider && is(p))
    }

    /// Maps partial keys (missing org or user) onto stored accounts.
    pub fn normalize(&self, key: &str) -> String {
        if key.is_empty() || self.profiles.iter().any(|(k, _)| k == key) {
            return key.into();
        }
        let (platform, rest) = key.split_once(':').unwrap_or_default();
        let (first, second) = rest.split_once('/').unwrap_or((rest, ""));
        let stored = match platform {
            "claude" => self
                .stored(Provider::Claude, |p| p.account_id == first)
                .filter(|(_, p)| second.is_empty() || second == p.org_id),
            "codex" => self.stored(Provider::Codex, |p| p.account_id == second),
            "antigravity" => self.stored(Provider::Antigravity, |p| p.email.to_lowercase() == rest),
            _ => None,
        };
        match stored {
            Some((key, _)) => key.clone(),
            None if platform == "claude" => format!("claude:{first}/{second}"),
            None => key.into(),
        }
    }

    /// The account a file's usage counts towards, and whether the log or the
    /// app's own index says so (as opposed to a guess from the switches).
    pub fn account(
        &self,
        file: &FileEntry,
        recorded: &str,
        platform: Platform,
        meta: &SessMeta,
        switches: Switches,
        first_use: i64,
    ) -> (String, bool) {
        for key in [recorded, &meta.account] {
            if !key.is_empty() {
                return (self.normalize(key), true);
            }
        }
        let home_of = |p: &Profile| format!("{}:{}", p.provider.as_str(), p.id) == file.profile;
        if let Some((key, _)) = self
            .profiles
            .iter()
            .find(|(_, p)| !file.profile.is_empty() && home_of(p))
        {
            return (key.clone(), true);
        }
        if platform == Platform::Claude {
            let window = file
                .cwd
                .strip_prefix(&self.windows)
                .and_then(|rest| rest.split('/').next());
            if let Some(account) = window.filter(|w| looks_uuid(w)) {
                return (self.normalize(&format!("claude:{account}/")), true);
            }
        }
        let target = match platform {
            Platform::Claude if file.app == "claude-desktop" => "claude-desktop",
            Platform::Gemini => "",
            p => p.id(),
        };
        let key = self.active_at(target, first_use, switches);
        (key.unwrap_or_else(|| self.unattributed(platform)), false)
    }

    /// Where usage without a recorded account goes: the account the user
    /// assigned for that platform, or an "Unattributed" bucket.
    pub fn unattributed(&self, platform: Platform) -> String {
        let key = format!("unknown:{}", platform.id());
        self.settings
            .assign
            .get(&key)
            .filter(|a| !a.is_empty())
            .cloned()
            .unwrap_or(key)
    }

    /// The account active on `target` at `ts`.
    pub fn active_at(&self, target: &str, ts: i64, switches: Switches) -> Option<String> {
        if ts == 0 {
            return None;
        }
        let own = || self.timeline.get(target).map_or(&[][..], Vec::as_slice);
        let last = switches
            .unwrap_or_else(own)
            .iter()
            .filter(|e| e.target == target)
            .take_while(|e| e.at.unix() <= ts)
            .last()?;
        Some(self.normalize(&last.key)).filter(|k| !k.is_empty())
    }

    /// Maps an SSH destination ("user@host") to a configured remote's name.
    pub fn machine_for_host(&self, host: &str, fallback: &str) -> String {
        if matches!(host, "" | "?") {
            return if fallback == "local" { "ssh" } else { fallback }.into();
        }
        let without_user = |s: &'_ str| s.rfind('@').map_or(0, |i| i + 1);
        let bare = host[without_user(host)..]
            .split(':')
            .next()
            .unwrap_or_default();
        self.remotes
            .iter()
            .find(|r| r.ssh == host || &r.ssh[without_user(&r.ssh)..] == bare || r.name == bare)
            .map_or(bare, |r| &r.name)
            .into()
    }

    pub fn describe(&self, key: &str) -> Account {
        let (platform, rest) = key.split_once(':').unwrap_or((key, ""));
        let stored = self
            .profiles
            .iter()
            .rfind(|(k, _)| k == key)
            .map(|(_, p)| p);
        let mut a = match stored {
            Some(p) => Account {
                label: if p.email.is_empty() {
                    p.display()
                } else {
                    &p.email
                }
                .into(),
                alias: p.label.clone(),
                email: p.email.clone(),
                org: p.org_name.clone(),
                plan: p.plan.clone(),
                profile_id: p.id.clone(),
                known: true,
                ..Account::default()
            },
            None => Account::default(),
        };
        a.id = key.into();
        a.platform = platform.into();
        let (first, second) = rest.split_once('/').unwrap_or((rest, ""));
        match platform {
            "unknown" => {
                a.platform = rest.into();
                a.unknown = true;
                a.label = format!("Unattributed · {}", Platform::name_of(rest));
            }
            "claude" if !a.known => a.label = format!("Claude account {}", clip(first, 8)),
            "codex" if !a.known => a.label = format!("Codex account {}", clip(second, 8)),
            "antigravity" if !a.known => a.label = rest.into(),
            "org" => a.label = rest.into(),
            _ => {}
        }
        if let Some(label) = self
            .settings
            .accounts
            .get(key)
            .map(|s| &s.label)
            .filter(|l| !l.is_empty())
        {
            a.label.clone_from(label);
        }
        a
    }

    /// The subscription periods of an account: the user's own history when set,
    /// otherwise one open period guessed from the stored plan.
    pub fn plans(
        &self,
        account: usize,
        key: &str,
        first_use: &str,
        zone: &Zone,
    ) -> Vec<Subscription> {
        let set = self.settings.accounts.get(key);
        if set.is_some_and(|s| s.no_plan) {
            return Vec::new();
        }
        if let Some(plans) = set.map(|s| &s.plans).filter(|p| !p.is_empty()) {
            let or = |a: &str, b: &str| if a.is_empty() { b } else { a }.to_string();
            return plans
                .iter()
                .map(|p| Subscription {
                    account,
                    name: p.name.clone(),
                    price: p.price,
                    currency: or(&p.currency, "USD"),
                    since: or(&p.since, first_use),
                    until: p.until.clone(),
                    default: false,
                })
                .collect();
        }
        let Some((_, p)) = self.profiles.iter().rfind(|(k, _)| k == key) else {
            return Vec::new();
        };
        let Some(plan) = default_plan(p.provider, &p.plan, &p.tier) else {
            return Vec::new();
        };
        let created = Some(&p.created_at)
            .filter(|t| !t.is_zero())
            .map(|t| day_string(zone.day(t.unix())));
        let since = match created {
            Some(created) if first_use.is_empty() || created.as_str() < first_use => created,
            _ => first_use.into(),
        };
        vec![Subscription {
            account,
            name: plan.name,
            price: plan.price,
            currency: plan.currency,
            since,
            until: String::new(),
            default: true,
        }]
    }
}
