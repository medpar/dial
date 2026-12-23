//! Importing, syncing back and switching Antigravity logins.

use super::creds::{loading, no_login};
use super::{note_lineage, note_new_login, or_new_lineage, Core};
use crate::antigravity::{active_env_auth, AgyError, Credential, Target};
use crate::paths;
use crate::time::Time;
use crate::vault::{token_fp, Profile, Provider};
use anyhow::{bail, Result};

impl Core {
    /// Stores an Antigravity credential, creating or updating its profile.
    /// Returns the profile and whether it is new.
    pub fn import_antigravity(
        &self,
        cred: &Credential,
        label: &str,
        origin: &str,
        lineage: &str,
    ) -> Result<(Profile, bool)> {
        if !cred.has_login() {
            return Err(AgyError::NoLogin.into());
        }
        let email = cred.email();
        if email.is_empty() {
            bail!("cannot identify Antigravity login (missing email)");
        }
        let fp = token_fp(&cred.refresh_token());

        if let Some(mut p) = self.vault.find_by_key(Provider::Antigravity, &cred.key()) {
            let same_family = lineage.is_empty() || p.lineage == lineage;
            if let Ok(cur) = self.load_antigravity(&p) {
                if cur.same_login(cred) {
                    return Ok((self.mark_healthy(&p, &fp, ""), false));
                }
                // Prefer unified over legacy in the same family, else newest expiry.
                let same_track = cur.unified() == cred.unified();
                if cur.has_login() && same_family && same_track && cur.newer(Some(cred)) {
                    return Ok((p, false));
                }
            }
            self.save_antigravity(&p, cred)?;
            note_new_login(&mut p, &fp);
            note_lineage(&mut p, lineage, same_family);
            if p.name.is_empty() {
                p.name = cred.name();
            }
            self.vault.save(&p)?;
            self.clear_stale_usage(&p);
            return Ok((p, false));
        }

        let label = if label.is_empty() { &email } else { label };
        let now = Some(Time::now());
        let mut p = Profile {
            id: self.vault.unique_id(Provider::Antigravity, label),
            provider: Provider::Antigravity,
            label: label.into(),
            email: email.clone(),
            name: cred.name(),
            account_id: email.clone(),
            plan: cred.auth_method(),
            lineage: or_new_lineage(lineage),
            origin: origin.into(),
            last_auth_at: now,
            last_refreshed_at: now,
            ..Profile::default()
        };
        p.remember_refresh_fp(&fp);
        self.vault.save(&p)?;
        self.save_antigravity(&p, cred)?;
        Ok((p, true))
    }

    /// Folds a live Antigravity credential back into its profile.
    pub fn sync_back_antigravity(&self, t: &Target) -> Option<Profile> {
        let live = t
            .read()
            .ok()
            .filter(|c| c.has_login() && !c.email().is_empty())?;
        let Some(mut p) = self.vault.find_by_key(Provider::Antigravity, &live.key()) else {
            return self
                .import_antigravity(&live, "", "import", "")
                .ok()
                .map(|(p, _)| p);
        };
        let Ok(cur) = self.load_antigravity(&p) else {
            return Some(p);
        };
        if cur.same_login(&live) {
            return Some(p);
        }
        let wanted =
            live.newer(Some(&cur)) || (!cur.unified() && live.unified()) || !cur.has_login();
        if wanted && self.save_antigravity(&p, &live).is_ok() {
            note_new_login(&mut p, &token_fp(&live.refresh_token()));
            let _ = self.vault.save(&p);
            self.clear_stale_usage(&p);
        }
        Some(p)
    }

    /// Writes `p`'s credential into target `t`. The live credential is first
    /// backed up under ~/.dial/tmp and synced into its own vault profile.
    pub(super) fn use_antigravity(&self, p: &Profile, t: &Target) -> Result<()> {
        if let Some(var) = active_env_auth() {
            bail!("Antigravity is using {var}; unset it to switch Google accounts");
        }
        if let Some(cur) = t.read().ok().filter(Credential::has_login) {
            let _ = cur.save(&paths::dial_home().join("tmp/agy-last-backup.json"));
            self.sync_back_antigravity(t);
        }
        let cred = loading(p, self.load_antigravity(p))?;
        if !cred.has_login() {
            return Err(no_login(p));
        }
        t.write(&cred)
    }
}
