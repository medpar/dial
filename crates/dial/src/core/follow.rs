//! Following account changes made outside dial.

use super::Core;
use crate::ctx::Ctx;
use crate::state::{State, SyncResult};
use crate::time::Time;
use crate::vault::{Profile, Provider, PROVIDERS};
use crate::{antigravity, claude, desktop, paths, tokens};

const CLAUDE_DESKTOP: &str = "claude-desktop";

impl Core {
    /// Detects account changes made outside dial (`/login`, `codex login`,
    /// `agy login`, or signing in inside Claude Desktop), folds newer tokens
    /// back into the vault, records them, and notifies auto remotes.
    pub fn follow_external_changes(&self, ctx: &Ctx) -> Vec<SyncResult> {
        if self.config.auto_import_external {
            self.locked(|| {
                self.sync_back_claude(ctx, &claude::Target::default());
                self.sync_back_codex(&paths::codex_home());
                self.sync_back_antigravity(&antigravity::Target::default());
            });
        }
        let mut s = State::load();
        let mut state_changed = false;
        let mut changed: Vec<Profile> = Vec::new();
        for prov in PROVIDERS {
            let probe = self.probe_live(ctx, prov, false);
            let name = prov.as_str();
            let prev = s.active.get(name).cloned().unwrap_or_default();
            if probe.state != "active" || probe.profile_id.is_empty() || prev == probe.profile_id {
                continue;
            }
            s.active.insert(name.into(), probe.profile_id.clone());
            s.switched.insert(name.into(), Time::now());
            state_changed = true;
            if let Ok(p) = self.vault.get(prov, &probe.profile_id) {
                tokens::record_switch(name, &p.key(), Time::now());
                if !prev.is_empty() {
                    changed.push(p);
                }
            }
        }
        if desktop::CLAUDE.installed() {
            let cur = desktop::claude_slice::account_in(&desktop::CLAUDE.data_dir());
            let prev = s.active.get(CLAUDE_DESKTOP).cloned().unwrap_or_default();
            if cur.logged_in && prev != cur.account_uuid {
                s.active
                    .insert(CLAUDE_DESKTOP.into(), cur.account_uuid.clone());
                s.switched.insert(CLAUDE_DESKTOP.into(), Time::now());
                state_changed = true;
                let key = self.desktop_account_key(&cur.account_uuid);
                tokens::record_switch(CLAUDE_DESKTOP, &key, Time::now());
                if let Some(p) = self
                    .claude_profile_for(&cur.account_uuid)
                    .filter(|_| !prev.is_empty())
                {
                    // The desktop login wins over a CLI change seen just now.
                    if let Some(i) = changed.iter().position(|c| c.provider == Provider::Claude) {
                        changed.remove(i);
                    }
                    changed.push(p);
                }
            }
        }
        if state_changed {
            let _ = s.save();
        }
        changed
            .iter()
            .flat_map(|p| self.sync_remotes(ctx, p))
            .collect()
    }
}
