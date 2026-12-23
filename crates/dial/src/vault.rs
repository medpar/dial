//! Account profiles on disk under ~/.dial/profiles.
//!
//! Layout (directories 0700, files 0600):
//!
//! ```text
//! profiles/<provider>/<id>/profile.json    metadata, no secrets
//! profiles/<provider>/<id>/<secret files>  provider-owned credentials
//! ```
//!
//! Each profile directory is the single source of truth for that account on
//! this machine; the live CLI location only ever holds a copy of the active
//! profile, which is reconciled back before every switch.

use crate::gojson::{is_false, is_zero_i64};
use crate::{fsutil, paths, time::Time};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Provider {
    Claude,
    Codex,
    Antigravity,
    /// Absent or not recognised.
    #[default]
    Unknown,
}

pub const PROVIDERS: [Provider; 3] = [Provider::Claude, Provider::Codex, Provider::Antigravity];

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Antigravity => "antigravity",
            Provider::Unknown => "",
        }
    }

    /// Accepts names and the short aliases the CLI documents.
    pub fn parse(s: &str) -> Option<Provider> {
        match s.trim().to_lowercase().as_str() {
            "claude" | "cc" | "anthropic" | "c" => Some(Provider::Claude),
            "codex" | "cx" | "openai" | "chatgpt" | "x" => Some(Provider::Codex),
            "antigravity" | "agy" | "ag" | "google" | "gemini" | "g" => Some(Provider::Antigravity),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Antigravity => "Antigravity",
            Provider::Unknown => "",
        }
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Provider {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Provider {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(PROVIDERS
            .into_iter()
            .find(|p| p.as_str() == s)
            .unwrap_or_default())
    }
}

/// The non-secret metadata of one stored account.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub provider: Provider,
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Claude's accountUuid, Codex's chatgpt_account_id, or Antigravity's
    /// normalized email.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    /// Codex's chatgpt_user_id; empty for Claude/Antigravity.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub org_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub org_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// Identifies a rotating token family. Copies sharing a lineage merge
    /// newest-wins; a fresh login gets a new lineage and replaces the old one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lineage: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub order: i64,
    #[serde(skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Recent refresh-token hashes, so a live login rotated once by a running
    /// CLI can still be matched back to this profile.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prev_refresh_fps: Vec<String>,
    pub created_at: Time,
    pub updated_at: Time,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_auth_at: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_refreshed_at: Option<Time>,
    /// Set when the provider authoritatively rejects the refresh token (or
    /// credentials are missing). Profiles that stay expired past
    /// `prune_expired_days` are removed automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expired_since: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown_until: Option<Time>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// A short non-reversible fingerprint of a token.
pub fn token_fp(tok: &str) -> String {
    if tok.is_empty() {
        return String::new();
    }
    hex(&Sha256::digest(tok.as_bytes())[..12])
}

/// Case-insensitive equality.
pub fn eq_fold(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl Profile {
    /// Records `fp` at the front of the fingerprint history, keeping up to 5.
    pub fn remember_refresh_fp(&mut self, fp: &str) {
        if fp.is_empty() {
            return;
        }
        let mut out = vec![fp.to_string()];
        out.extend(
            self.prev_refresh_fps
                .iter()
                .filter(|x| !x.is_empty() && *x != fp)
                .take(4)
                .cloned(),
        );
        self.prev_refresh_fps = out;
    }

    pub fn has_refresh_fp(&self, fp: &str) -> bool {
        !fp.is_empty() && self.prev_refresh_fps.iter().any(|x| x == fp)
    }

    /// Identifies the account across machines, independent of local ids.
    pub fn key(&self) -> String {
        match self.provider {
            Provider::Codex => format!("codex:{}/{}", self.user_id, self.account_id),
            Provider::Antigravity => {
                let id = if self.account_id.is_empty() {
                    &self.email
                } else {
                    &self.account_id
                };
                format!("antigravity:{}", id.to_lowercase())
            }
            _ => format!("claude:{}/{}", self.account_id, self.org_id),
        }
    }

    /// The canonical "provider:id" identifier.
    pub fn reference(&self) -> String {
        format!("{}:{}", self.provider, self.id)
    }

    /// The short human label for lists and the menu bar.
    pub fn display(&self) -> &str {
        [&self.label, &self.email]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }

    /// Whether the user has paused this profile.
    pub fn in_cooldown(&self, now: &Time) -> bool {
        self.cooldown_until.is_some_and(|u| now.before(&u))
    }
}

#[derive(Clone, Debug)]
pub struct Vault {
    pub root: PathBuf,
}

impl Default for Vault {
    fn default() -> Self {
        Vault::open()
    }
}

impl Vault {
    pub fn open() -> Vault {
        Vault {
            root: paths::dial_home().join("profiles"),
        }
    }

    pub fn dir(&self, p: Provider, id: &str) -> PathBuf {
        self.root.join(p.as_str()).join(id)
    }

    pub fn list(&self, p: Provider) -> Result<Vec<Profile>> {
        let dir = self.root.join(p.as_str());
        let entries = match fsutil::try_read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(fsutil::PathError {
                    op: "open",
                    path: dir,
                    err,
                }
                .into())
            }
        };
        let mut out: Vec<Profile> = entries
            .iter()
            .filter(|e| e.is_dir && !e.name.starts_with('.'))
            .filter_map(|e| self.get(p, &e.name).ok())
            .collect();
        out.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(a.order.cmp(&b.order))
                .then(a.created_at.cmp(&b.created_at))
        });
        Ok(out)
    }

    pub fn list_or_empty(&self, p: Provider) -> Vec<Profile> {
        self.list(p).unwrap_or_default()
    }

    pub fn all(&self) -> Result<Vec<Profile>> {
        let mut all = Vec::new();
        for p in PROVIDERS {
            all.extend(self.list(p)?);
        }
        Ok(all)
    }

    pub fn get(&self, p: Provider, id: &str) -> Result<Profile> {
        let mut prof: Profile = fsutil::read_json(&self.dir(p, id).join("profile.json"))?;
        prof.id = id.to_string();
        prof.provider = p;
        Ok(prof)
    }

    pub fn save(&self, prof: &Profile) -> Result<()> {
        if prof.id.is_empty() || prof.provider == Provider::Unknown {
            bail!("profile needs id and provider");
        }
        let mut prof = prof.clone();
        let now = Time::now();
        if prof.created_at.is_zero() {
            prof.created_at = now;
        }
        prof.updated_at = now;
        let dir = self.dir(prof.provider, &prof.id);
        fsutil::mkdir_all(&dir, 0o700)?;
        fsutil::write_json(&dir.join("profile.json"), &prof, 0o600)
    }

    pub fn delete(&self, p: Provider, id: &str) -> Result<()> {
        let dir = self.dir(p, id);
        if id.is_empty() || !dir.exists() {
            bail!("no {p} profile {id:?}");
        }
        fsutil::remove_all(&dir)
    }

    pub fn rename(&self, p: Provider, old_id: &str, new_id: &str) -> Result<()> {
        let new_id = slug(new_id);
        if new_id == old_id {
            return Ok(());
        }
        let to = self.dir(p, &new_id);
        if to.exists() {
            bail!("{p} profile {new_id:?} already exists");
        }
        let from = self.dir(p, old_id);
        std::fs::rename(&from, &to).map_err(|err| fsutil::PathError {
            op: "rename",
            path: from,
            err,
        })?;
        self.save(&self.get(p, &new_id)?)
    }

    /// The profile with the given cross-machine key.
    pub fn find_by_key(&self, p: Provider, key: &str) -> Option<Profile> {
        if key.is_empty() {
            return None;
        }
        self.list_or_empty(p)
            .into_iter()
            .find(|prof| eq_fold(&prof.key(), key))
    }

    /// `base`, or `base-2`, `base-3`… if taken.
    pub fn unique_id(&self, p: Provider, base: &str) -> String {
        let base = slug(base);
        let mut id = base.clone();
        let mut i = 2;
        while self.dir(p, &id).exists() {
            id = format!("{base}-{i}");
            i += 1;
        }
        id
    }

    /// Finds a profile from a user reference: "work", "claude:work", "agy/2"
    /// (1-based index), an email, or a unique id prefix.
    pub fn resolve(&self, reference: &str, hint: Option<Provider>) -> Result<Profile> {
        let mut r = reference.trim();
        let mut provs: Vec<Provider> = hint.map_or_else(|| PROVIDERS.to_vec(), |h| vec![h]);
        if let Some(i) = r.find([':', '/']).filter(|i| *i > 0) {
            if let Some(p) = Provider::parse(&r[..i]) {
                provs = vec![p];
                r = &r[i + 1..];
            }
        }
        let mut matches: Vec<Profile> = Vec::new();
        for p in &provs {
            let list = self.list(*p)?;
            if let (Ok(n), 1) = (r.parse::<usize>(), provs.len()) {
                if (1..=list.len()).contains(&n) {
                    return Ok(list[n - 1].clone());
                }
            }
            matches.extend(
                list.into_iter()
                    .filter(|x| x.id == r || eq_fold(&x.email, r) || eq_fold(&x.label, r)),
            );
        }
        if matches.is_empty() {
            let low = r.to_lowercase();
            for p in &provs {
                matches.extend(self.list_or_empty(*p).into_iter().filter(|x| {
                    x.id.to_lowercase().starts_with(&low)
                        || x.label.to_lowercase().starts_with(&low)
                }));
            }
        }
        match matches.len() {
            0 => Err(anyhow!("no profile matches {r:?}")),
            1 => Ok(matches.remove(0)),
            _ => {
                let names: Vec<String> = matches.iter().map(Profile::reference).collect();
                Err(anyhow!("{r:?} is ambiguous: {}", names.join(", ")))
            }
        }
    }
}

/// Turns a label or email into a short, filesystem-safe id.
pub fn slug(s: &str) -> String {
    let s = s.trim().to_lowercase();
    let s = match s.find('@') {
        Some(i) if i > 0 => &s[..i],
        _ => &s,
    };
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(32);
    let out = out.trim_matches('-');
    if out.is_empty() {
        "account".into()
    } else {
        out.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        for (i, o) in [
            ("Mario@Example.com", "mario"),
            ("Work Account!", "work-account"),
            ("@x", "x"),
            ("  ", "account"),
            (
                "a-very-long-label-that-goes-beyond-the-limit",
                "a-very-long-label-that-goes-beyo",
            ),
        ] {
            assert_eq!(slug(i), o, "{i:?}");
        }
    }

    #[test]
    fn fingerprint_history() {
        let mut p = Profile::default();
        for i in 0..7 {
            p.remember_refresh_fp(&format!("f{i}"));
        }
        p.remember_refresh_fp("f4");
        assert_eq!(p.prev_refresh_fps, ["f4", "f6", "f5", "f3", "f2"]);
        assert!(p.has_refresh_fp("f5") && !p.has_refresh_fp("f0") && !p.has_refresh_fp(""));
    }

    fn vault() -> Vault {
        let root = fsutil::mkdir_temp(&std::env::temp_dir(), "dial-vault-").unwrap();
        Vault { root }
    }

    #[test]
    fn resolve_and_unique_ids() {
        let v = vault();
        for (p, id, label, email) in [
            (Provider::Claude, "work", "Work", "a@corp.com"),
            (Provider::Claude, "home", "Home", "b@me.com"),
            (Provider::Codex, "work", "Codex Work", "a@corp.com"),
        ] {
            v.save(&Profile {
                id: id.into(),
                provider: p,
                label: label.into(),
                email: email.into(),
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(
            v.resolve("claude:work", None).unwrap().reference(),
            "claude:work"
        );
        assert_eq!(v.resolve("cc/2", None).unwrap().id, "home");
        assert_eq!(v.resolve("b@ME.com", None).unwrap().id, "home");
        assert_eq!(v.resolve("ho", None).unwrap().id, "home");
        assert_eq!(
            v.resolve("work", None).unwrap_err().to_string(),
            "\"work\" is ambiguous: claude:work, codex:work"
        );
        assert_eq!(
            v.resolve("zzz", None).unwrap_err().to_string(),
            "no profile matches \"zzz\""
        );
        assert_eq!(v.unique_id(Provider::Claude, "work"), "work-2");
        v.rename(Provider::Claude, "home", "Casa").unwrap();
        assert_eq!(v.get(Provider::Claude, "casa").unwrap().label, "Home");
        v.delete(Provider::Claude, "casa").unwrap();
        assert!(v.delete(Provider::Claude, "casa").is_err());
        fsutil::remove_all(&v.root).unwrap();
    }
}
