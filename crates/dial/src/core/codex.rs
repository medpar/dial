//! Importing, syncing back and switching Codex logins.

use super::creds::{loading, no_login};
use super::{note_lineage, note_new_login, or_new_lineage, Core};
use crate::codex::{Auth, AUTH_FILE};
use crate::time::Time;
use crate::vault::{token_fp, Profile, Provider};
use crate::{exec, fsutil, procs};
use anyhow::{bail, Result};
use serde::Deserialize;
use std::path::Path;

impl Core {
    /// Stores a Codex auth, creating or updating its profile. Returns the
    /// profile and whether it is new.
    pub fn import_codex(
        &self,
        a: &Auth,
        label: &str,
        origin: &str,
        lineage: &str,
    ) -> Result<(Profile, bool)> {
        if !a.has_login() {
            if !a.api_key().is_empty() {
                bail!("API-key Codex auth is not supported; dial manages ChatGPT logins");
            }
            bail!("no Codex login found");
        }
        let id = a.identity();
        if id.user_id.is_empty() || id.account_id.is_empty() {
            bail!("cannot identify Codex login (id_token missing claims)");
        }
        let refresh = a.tokens().refresh_token;
        let fp = token_fp(&refresh);

        if let Some(mut p) = self.vault.find_by_key(Provider::Codex, &id.key()) {
            let same_family = lineage.is_empty() || p.lineage == lineage;
            if let Ok(cur) = self.load_codex(&p) {
                let same_token = cur.tokens().refresh_token == refresh;
                if same_token && !a.last_refresh().after(&cur.last_refresh()) {
                    return Ok((self.mark_healthy(&p, &fp, &id.plan), false));
                }
                if cur.has_login() && same_family && cur.last_refresh().after(&a.last_refresh()) {
                    return Ok((p, false));
                }
            }
            self.save_codex(&p, a)?;
            if !id.plan.is_empty() {
                p.plan = id.plan;
            }
            note_new_login(&mut p, &fp);
            note_lineage(&mut p, lineage, same_family);
            self.vault.save(&p)?;
            self.clear_stale_usage(&p);
            return Ok((p, false));
        }

        let label = [label, &id.email, "codex"]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let now = Some(Time::now());
        let mut p = Profile {
            id: self.vault.unique_id(Provider::Codex, label),
            provider: Provider::Codex,
            label: label.into(),
            email: id.email.clone(),
            name: id.name,
            account_id: id.account_id,
            user_id: id.user_id,
            plan: id.plan,
            lineage: or_new_lineage(lineage),
            origin: origin.into(),
            last_auth_at: now,
            last_refreshed_at: now,
            ..Profile::default()
        };
        p.remember_refresh_fp(&fp);
        self.vault.save(&p)?;
        self.save_codex(&p, a)?;
        Ok((p, true))
    }

    /// Copies a newer auth.json in `home` back into its profile.
    pub fn sync_back_codex(&self, home: &Path) -> Option<Profile> {
        let live = Auth::load(&home.join(AUTH_FILE))
            .ok()
            .filter(Auth::has_login)?;
        let id = live.identity();
        if id.user_id.is_empty() || id.account_id.is_empty() {
            return None;
        }
        let Some(mut p) = self.vault.find_by_key(Provider::Codex, &id.key()) else {
            return self
                .import_codex(&live, "", "import", "")
                .ok()
                .map(|(p, _)| p);
        };
        let Ok(cur) = self.load_codex(&p) else {
            return Some(p);
        };
        let (ct, lt) = (cur.tokens(), live.tokens());
        if ct.refresh_token == lt.refresh_token && ct.access_token == lt.access_token {
            return Some(p);
        }
        let newer = !live.last_refresh().before(&cur.last_refresh()) || !cur.has_login();
        if newer && self.save_codex(&p, &live).is_ok() {
            note_new_login(&mut p, &token_fp(&lt.refresh_token));
            if !id.plan.is_empty() {
                p.plan = id.plan;
            }
            let _ = self.vault.save(&p);
            self.clear_stale_usage(&p);
        }
        Some(p)
    }

    /// Makes `p` the login in CODEX_HOME (CLI and desktop app) and verifies it.
    pub(super) fn use_codex(&self, p: &Profile, home: &Path) -> Result<()> {
        self.sync_back_codex(home);
        let a = loading(p, self.load_codex(p))?;
        if !a.has_login() {
            return Err(no_login(p));
        }
        let target = home.join(AUTH_FILE);
        a.save(&target)?;
        let refresh = a.tokens().refresh_token;
        if !Auth::load(&target).is_ok_and(|got| got.tokens().refresh_token == refresh) {
            bail!("Codex auth.json write could not be verified");
        }
        self.restart_codex_daemon(home);
        Ok(())
    }

    /// Stops the managed app-server daemon of `home` so the next codex starts a
    /// fresh one with the new auth.json. Leaves it alone (and warns) while
    /// interactive codex sessions are running.
    fn restart_codex_daemon(&self, home: &Path) {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Info {
            pid: i32,
        }
        let info: Info =
            fsutil::read_json(&home.join("app-server-daemon/daemon.pid")).unwrap_or_default();
        if info.pid <= 0 || !exec::alive(info.pid) {
            return;
        }
        let sessions = procs::codex_clis(&procs::list())
            .iter()
            .filter(|p| !p.args.contains("app-server") && !p.args.contains(".app/Contents/"))
            .count();
        if sessions > 0 {
            self.warn(format!(
                "{sessions} codex session(s) running keep the previous account until restarted"
            ));
            return;
        }
        exec::kill(info.pid, libc::SIGTERM);
    }
}
