//! Stored credentials of each profile, and the bundle sent to remotes.

use super::Core;
use crate::antigravity::{self, Credential};
use crate::claude::{self, OAuth};
use crate::codex::{self, Auth};
use crate::fsutil;
use crate::gojson::{raw_text, Raw};
use crate::vault::{token_fp, Profile, Provider};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// What dial stores for one Claude profile.
#[derive(Clone, Debug, Default)]
pub struct ClaudeCreds {
    pub oauth: OAuth,
    pub account: Option<Raw>,
}

/// A provider-neutral credential bundle used for remote transfer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Secret {
    #[serde(rename = "claude_oauth", skip_serializing_if = "Option::is_none")]
    pub claude: Option<Raw>,
    #[serde(rename = "claude_account", skip_serializing_if = "Option::is_none")]
    pub account: Option<Raw>,
    #[serde(rename = "codex_auth", skip_serializing_if = "Option::is_none")]
    pub codex: Option<Raw>,
    #[serde(rename = "antigravity_cred", skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<Raw>,
}

impl Core {
    fn cred_path(&self, p: &Profile, file: &str) -> PathBuf {
        self.vault.dir(p.provider, &p.id).join(file)
    }

    pub fn load_claude(&self, p: &Profile) -> Result<ClaudeCreds> {
        let store = fsutil::read_json_map(&self.cred_path(p, claude::CREDS_FILE))?;
        Ok(ClaudeCreds {
            oauth: OAuth::parse(store.get("claudeAiOauth"))?,
            account: claude::load_account(&self.cred_path(p, claude::ACCOUNT_FILE)),
        })
    }

    pub fn save_claude(&self, p: &Profile, cr: &ClaudeCreds) -> Result<()> {
        fsutil::mkdir_all(&self.vault.dir(p.provider, &p.id), 0o700)?;
        let store = BTreeMap::from([("claudeAiOauth", cr.oauth.json())]);
        fsutil::write_json(&self.cred_path(p, claude::CREDS_FILE), &store, 0o600)?;
        if let Some(a) = &cr.account {
            fsutil::write_atomic(
                &self.cred_path(p, claude::ACCOUNT_FILE),
                a.get().as_bytes(),
                0o600,
            )?;
        }
        Ok(())
    }

    pub fn load_codex(&self, p: &Profile) -> Result<Auth> {
        Auth::load(&self.cred_path(p, codex::AUTH_FILE))
    }

    pub fn save_codex(&self, p: &Profile, a: &Auth) -> Result<()> {
        a.save(&self.cred_path(p, codex::AUTH_FILE))
    }

    pub fn load_antigravity(&self, p: &Profile) -> Result<Credential> {
        Credential::load(&self.cred_path(p, antigravity::CRED_FILE))
    }

    pub fn save_antigravity(&self, p: &Profile, cred: &Credential) -> Result<()> {
        cred.save(&self.cred_path(p, antigravity::CRED_FILE))
    }

    fn refresh_token(&self, p: &Profile) -> Option<String> {
        match p.provider {
            Provider::Claude => self.load_claude(p).ok().map(|c| c.oauth.refresh_token()),
            Provider::Codex => self.load_codex(p).ok().map(|a| a.tokens().refresh_token),
            Provider::Antigravity => self.load_antigravity(p).ok().map(|c| c.refresh_token()),
            Provider::Unknown => None,
        }
    }

    /// The fingerprint of the profile's stored refresh token, or "".
    pub fn profile_token_fp(&self, p: &Profile) -> String {
        self.refresh_token(p)
            .map_or_else(String::new, |t| token_fp(&t))
    }

    /// Whether `p` currently has usable credentials on disk.
    pub fn profile_has_login(&self, p: &Profile) -> bool {
        match p.provider {
            Provider::Claude => self.load_claude(p).is_ok_and(|c| c.oauth.has_login()),
            Provider::Codex => self.load_codex(p).is_ok_and(|a| a.has_login()),
            Provider::Antigravity => self.load_antigravity(p).is_ok_and(|c| c.has_login()),
            Provider::Unknown => false,
        }
    }

    pub fn export_secret(&self, p: &Profile) -> Result<Secret> {
        let mut s = Secret::default();
        match p.provider {
            Provider::Claude => {
                let cr = self.load_claude(p)?;
                s.claude = Some(cr.oauth.json());
                s.account = cr.account;
            }
            Provider::Codex => s.codex = Some(raw_text(&self.load_codex(p)?.text()?)?),
            Provider::Antigravity => {
                s.antigravity = Some(raw_text(&self.load_antigravity(p)?.compact()?)?)
            }
            Provider::Unknown => bail!("unknown provider {:?}", p.provider.as_str()),
        }
        Ok(s)
    }
}

/// `load {id}: …`, the prefix of every failed credential read on a switch.
pub(super) fn loading<T>(p: &Profile, r: Result<T>) -> Result<T> {
    r.with_context(|| format!("load {}", p.id))
}

pub(super) fn no_login(p: &Profile) -> anyhow::Error {
    anyhow::anyhow!("profile {} has no usable login; sign in again", p.display())
}
