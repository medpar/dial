//! What `dial … --json` prints, as the app reads it.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The three providers Dial manages, in sidebar and segment order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Claude,
    Codex,
    Antigravity,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 3] = [
        ProviderKind::Claude,
        ProviderKind::Codex,
        ProviderKind::Antigravity,
    ];

    pub fn parse(s: &str) -> Option<ProviderKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Claude => "claude",
            ProviderKind::Codex => "codex",
            ProviderKind::Antigravity => "antigravity",
        }
    }

    /// Also the name of the desktop app the account opens in.
    pub fn title(self) -> &'static str {
        match self {
            ProviderKind::Claude => "Claude",
            ProviderKind::Codex => "Codex",
            ProviderKind::Antigravity => "Antigravity",
        }
    }
}

/// Seconds since 1970, read from the engine's RFC 3339 timestamps.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Default)]
pub struct Stamp(pub f64);

impl Stamp {
    pub fn now() -> Stamp {
        Stamp(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64()),
        )
    }

    /// Seconds from now until this moment; negative once it has passed.
    pub fn from_now(self) -> f64 {
        self.0 - Stamp::now().0
    }

    pub fn is_future(self) -> bool {
        self.from_now() > 0.0
    }

    pub fn parse(s: &str) -> Option<Stamp> {
        let b = s.as_bytes();
        let num = |r: std::ops::Range<usize>| -> Option<i64> { s.get(r)?.parse().ok() };
        if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
            return None;
        }
        let days = crate::cal::days_from_civil(num(0..4)?, num(5..7)? as u32, num(8..10)? as u32);
        let mut secs =
            (days * 86400 + num(11..13)? * 3600 + num(14..16)? * 60 + num(17..19)?) as f64;
        let mut i = 19;
        if b[i] == b'.' {
            let end = i + 1 + s[i + 1..].bytes().take_while(u8::is_ascii_digit).count();
            secs += s[i..end].parse::<f64>().ok()?;
            i = end;
        }
        match b.get(i)? {
            b'Z' | b'z' if i + 1 == b.len() => Some(Stamp(secs)),
            sign @ (b'+' | b'-') if b.len() == i + 6 && b[i + 3] == b':' => {
                let off = (num(i + 1..i + 3)? * 3600 + num(i + 4..i + 6)? * 60) as f64;
                Some(Stamp(if *sign == b'+' {
                    secs - off
                } else {
                    secs + off
                }))
            }
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Stamp {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Stamp, D::Error> {
        let s = String::deserialize(d)?;
        Stamp::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("bad date {s}")))
    }
}

/// Reads JSON `null` as an empty list: Go prints nil slices that way.
pub fn list<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DialStatus {
    pub version: String,
    pub generated_at: Stamp,
    pub config: DialConfig,
    pub providers: Vec<ProviderStatus>,
    pub desktop: DesktopInfo,
    #[serde(default, deserialize_with = "list")]
    pub remotes: Vec<RemoteStatus>,
    #[serde(default, deserialize_with = "list")]
    pub events: Vec<ActivityEvent>,
}

impl DialStatus {
    pub fn provider(&self, kind: ProviderKind) -> Option<&ProviderStatus> {
        self.providers.iter().find(|p| p.provider == kind.as_str())
    }

    pub fn profile(&self, kind: ProviderKind, id: &str) -> Option<&ProfileStatus> {
        self.provider(kind)?.profiles.iter().find(|p| p.id == id)
    }

    pub fn remote(&self, name: &str) -> Option<&RemoteStatus> {
        self.remotes.iter().find(|r| r.name == name)
    }

    pub fn expired_count(&self) -> usize {
        self.providers
            .iter()
            .map(ProviderStatus::expired_count)
            .sum()
    }

    pub fn has_remote_issue(&self) -> bool {
        self.remotes.iter().any(RemoteStatus::has_issue)
    }

    pub fn desktop(&self, kind: ProviderKind) -> &DesktopStatus {
        match kind {
            ProviderKind::Claude => &self.desktop.claude,
            ProviderKind::Codex => &self.desktop.codex,
            ProviderKind::Antigravity => &self.desktop.antigravity,
        }
    }

    /// Providers worth showing: they have accounts, a CLI, or an unsaved login.
    pub fn visible_kinds(&self) -> Vec<ProviderKind> {
        ProviderKind::ALL
            .into_iter()
            .filter(|k| {
                self.provider(*k).is_some_and(|ps| {
                    !ps.profiles.is_empty() || ps.cli_installed || ps.live_state == "unsaved"
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DialConfig {
    pub restart_apps: bool,
    pub auto_reload_antigravity: bool,
    #[serde(default)]
    pub claude_click_action: Option<String>,
    pub refresh_inactive: bool,
    pub keepalive_hours: i64,
    pub prune_expired_days: i64,
    #[serde(default)]
    pub preferred_terminal: Option<String>,
    pub auto_import_external: bool,
}

impl Default for DialConfig {
    fn default() -> Self {
        DialConfig {
            restart_apps: true,
            auto_reload_antigravity: false,
            claude_click_action: Some("cli_and_focus".into()),
            refresh_inactive: true,
            keepalive_hours: 3,
            prune_expired_days: 5,
            preferred_terminal: Some("Terminal".into()),
            auto_import_external: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ProviderStatus {
    pub provider: String,
    pub display_name: String,
    #[serde(default)]
    pub active: Option<String>,
    /// active | unsaved | signed_out | unidentified | env | error
    pub live_state: String,
    #[serde(default)]
    pub live_email: Option<String>,
    #[serde(default)]
    pub live_env_var: Option<String>,
    #[serde(default)]
    pub live_error: Option<String>,
    pub cli_installed: bool,
    #[serde(default)]
    pub pending_reload: bool,
    #[serde(default, deserialize_with = "list")]
    pub profiles: Vec<ProfileStatus>,
}

impl ProviderStatus {
    pub fn active_profile(&self) -> Option<&ProfileStatus> {
        self.profiles.iter().find(|p| p.active)
    }

    pub fn healthy_count(&self) -> usize {
        self.profiles
            .iter()
            .filter(|p| !p.is_expired() && !p.is_paused())
            .count()
    }

    pub fn expired_count(&self) -> usize {
        self.profiles.iter().filter(|p| p.is_expired()).count()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ProfileStatus {
    pub id: String,
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub org: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub active: bool,
    pub logged_in: bool,
    /// ok | expired | logged_out | error | unknown
    pub auth_state: String,
    #[serde(default)]
    pub auth_error: Option<String>,
    /// main | window | saved
    #[serde(default)]
    pub desktop: Option<String>,
    #[serde(default)]
    pub desktop_running: bool,
    #[serde(default)]
    pub prune_at: Option<Stamp>,
    #[serde(default)]
    pub cooldown_until: Option<Stamp>,
    #[serde(default)]
    pub usage: Option<UsageReport>,
}

impl ProfileStatus {
    pub fn is_expired(&self) -> bool {
        self.auth_state == "expired" || self.auth_state == "logged_out" || !self.logged_in
    }

    pub fn is_paused(&self) -> bool {
        self.cooldown_until.is_some_and(Stamp::is_future)
    }

    pub fn is_offline(&self) -> bool {
        self.auth_state == "error"
    }

    pub fn max_used(&self) -> Option<f64> {
        let ws = &self.usage.as_ref()?.windows;
        ws.iter().map(|w| w.used_percent).reduce(f64::max)
    }

    /// Email shown under the name, only when the name isn't already the email.
    pub fn secondary_email(&self) -> Option<&str> {
        let e = self.email.as_deref()?;
        (!e.is_empty() && e.to_lowercase() != self.label.to_lowercase()).then_some(e)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UsageReport {
    #[serde(default, deserialize_with = "list")]
    pub windows: Vec<UsageWindow>,
    #[serde(default, deserialize_with = "list")]
    pub extra: Vec<UsageExtra>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stale: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UsageWindow {
    pub key: String,
    pub label: String,
    pub used_percent: f64,
    #[serde(default)]
    pub resets_at: Option<Stamp>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UsageExtra {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DesktopInfo {
    pub claude: DesktopStatus,
    pub codex: DesktopStatus,
    pub antigravity: DesktopStatus,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DesktopStatus {
    pub installed: bool,
    pub running: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RemoteStatus {
    pub name: String,
    pub ssh: String,
    #[serde(default)]
    pub sync: Option<BTreeMap<String, SyncResult>>,
}

impl RemoteStatus {
    pub fn has_issue(&self) -> bool {
        self.syncs().any(|s| !s.ok)
    }

    pub fn syncs(&self) -> impl Iterator<Item = &SyncResult> {
        self.sync.iter().flat_map(|m| m.values())
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SyncResult {
    pub remote: String,
    pub ok: bool,
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub expired: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RemoteCheck {
    pub name: String,
    pub reachable: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub info: Option<RemoteInfo>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RemoteInfo {
    #[serde(default, deserialize_with = "list")]
    pub profiles: Vec<RemoteProfile>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RemoteProfile {
    pub provider: String,
    pub key: String,
    pub label: String,
    pub active: bool,
    pub logged_in: bool,
    #[serde(default)]
    pub auth_state: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DiscoveredHost {
    pub alias: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ActivityEvent {
    pub at: Stamp,
    pub kind: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DoctorReport {
    #[serde(default, deserialize_with = "list")]
    pub checks: Vec<DoctorCheck>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DoctorCheck {
    pub ok: bool,
    pub label: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UseResult {
    pub ok: bool,
    pub label: String,
    pub cli: String,
    pub desktop: String,
    #[serde(default)]
    pub pending_reload: bool,
    #[serde(default, deserialize_with = "list")]
    pub remotes: Vec<SyncResult>,
    #[serde(default, deserialize_with = "list")]
    pub warnings: Vec<String>,
}

/// Any reply that says whether it worked and, if not, why.
#[derive(Clone, Debug, Deserialize)]
pub struct SimpleResult {
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WhereResult {
    pub running: bool,
    #[serde(default)]
    pub pid: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct StreamEvent {
    /// status | url | code | prompt | log | done
    pub event: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_go_timestamps() {
        assert_eq!(Stamp::parse("1970-01-02T00:00:01Z"), Some(Stamp(86401.0)));
        assert_eq!(
            Stamp::parse("2026-01-02T03:04:05.123456789+02:00").map(|s| s.0.floor()),
            Some(1767315845.0)
        );
        assert_eq!(Stamp::parse("2026-01-02"), None);
        assert_eq!(Stamp::parse("2026-01-02T03:04:05"), None);
        assert!(Stamp::parse("0001-01-01T00:00:00Z").is_some_and(|s| s.0 < 0.0));
    }

    #[test]
    fn email_hides_when_it_is_the_name() {
        let p = |label: &str| -> ProfileStatus {
            serde_json::from_value(serde_json::json!({
                "id": "a", "key": "k", "label": label, "email": "Ann@x.io",
                "active": false, "logged_in": true, "auth_state": "ok"
            }))
            .unwrap()
        };
        assert_eq!(p("ann@x.io").secondary_email(), None);
        assert_eq!(p("Work").secondary_email(), Some("Ann@x.io"));
    }
}
