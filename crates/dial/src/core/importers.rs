//! Importing logins the CLIs and other account switchers already have.

use super::Core;
use crate::codex::Auth;
use crate::ctx::Ctx;
use crate::vault::Profile;
use crate::{antigravity, claude, codex, exec, fsutil, gojson, paths, ui};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// One imported or updated profile, or why it could not be.
#[derive(Debug, Default, Serialize)]
pub struct ImportResult {
    pub profile: Profile,
    pub created: bool,
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl ImportResult {
    fn new(source: impl Into<String>, r: Result<(Profile, bool)>) -> ImportResult {
        let source = source.into();
        match r {
            Ok((profile, created)) => ImportResult {
                profile,
                created,
                source,
                error: String::new(),
            },
            Err(e) => ImportResult::failed(source, ui::error_text(&e)),
        }
    }

    fn failed(source: impl Into<String>, error: impl Into<String>) -> ImportResult {
        ImportResult {
            source: source.into(),
            error: error.into(),
            ..ImportResult::default()
        }
    }
}

const CPS: &str = "codex-profile-switcher";
const CPS_HELPER: &str = "/Applications/CodexProfileSwitcher.app/Contents/Helpers/codex-profile";

impl Core {
    /// Imports whatever the CLIs are logged into right now.
    pub fn import_live(&self, ctx: &Ctx) -> Vec<ImportResult> {
        let _lock = match self.lock() {
            Ok(l) => l,
            Err(e) => return vec![ImportResult::failed("", ui::error_text(&e))],
        };
        let mut out = Vec::new();
        let target = claude::Target::default();
        if target.read_oauth().is_ok_and(|o| o.has_login()) {
            let r = self.import_claude(ctx, &target, "", "import");
            out.push(ImportResult::new("claude (current login)", r));
        }
        if let Some(a) = Auth::load(&codex::live_path()).ok().filter(Auth::has_login) {
            out.push(ImportResult::new(
                "codex (current login)",
                self.import_codex(&a, "", "import", ""),
            ));
        }
        if antigravity::active_env_auth().is_none() {
            for cred in antigravity::Target::default().read_both() {
                let r = self.import_antigravity(&cred, "", "import", "");
                out.push(ImportResult::new("antigravity (current login)", r));
            }
        }
        out
    }

    /// Imports accounts saved by loongphy/codex-auth from ~/.codex/accounts
    /// (both the old `<name>.json` and the newer registry).
    pub fn import_codex_auth_tool(&self) -> Vec<ImportResult> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Registry {
            accounts: Vec<Account>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Account {
            record_key: String,
            alias: String,
        }
        let dir = paths::codex_home().join("accounts");
        let Ok(mut entries) = fsutil::try_read_dir(&dir) else {
            return Vec::new();
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let registry: Registry = fsutil::read_json(&dir.join("registry.json")).unwrap_or_default();
        let aliases: HashMap<String, String> = registry
            .accounts
            .into_iter()
            .filter(|a| !a.alias.is_empty())
            .map(|a| (a.record_key, a.alias))
            .collect();
        let _lock = match self.lock() {
            Ok(l) => l,
            Err(e) => return vec![ImportResult::failed("", ui::error_text(&e))],
        };
        let mut out = Vec::new();
        for e in entries {
            let Some(base) = e.name.strip_suffix(".json") else {
                continue;
            };
            if e.is_dir || e.name == "registry.json" {
                continue;
            }
            let Some(a) = Auth::load(&e.path).ok().filter(Auth::has_login) else {
                continue;
            };
            let base = base.strip_suffix(".auth").unwrap_or(base);
            let label = match aliases.get(base) {
                Some(alias) => alias,
                // A long name is a base64url record key without an alias.
                None if base.len() > 40 => "",
                None => base,
            };
            let r = self.import_codex(&a, label, "codex-auth", "");
            out.push(ImportResult::new(format!("codex-auth {base}"), r));
        }
        out
    }

    /// Imports profiles from 4LAU/codex-profile-switcher through its own CLI
    /// (`lease begin` materialises one profile's auth in a private CODEX_HOME).
    /// `disable` then stops its daily token renewal, which would otherwise
    /// rotate the refresh tokens dial now holds.
    pub fn import_cps(&self, ctx: &Ctx, disable: bool) -> Vec<ImportResult> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Item {
            id: String,
            label: String,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Config {
            profiles: Vec<Item>,
        }
        if !fsutil::exists(Path::new(CPS_HELPER)) {
            return Vec::new();
        }
        let list: Vec<Item> = match exec::output(Command::new(CPS_HELPER).args(["list", "--json"]))
        {
            Err(e) => {
                return vec![ImportResult::failed(
                    CPS,
                    format!("codex-profile list: {e}"),
                )]
            }
            Ok(out) => match gojson::from_slice(&out) {
                Err(e) => return vec![ImportResult::failed(CPS, ui::error_text(&e))],
                Ok(list) => list,
            },
        };
        let config: Config = fsutil::read_json(&paths::home().join(".codex-switcher/config.json"))
            .unwrap_or_default();
        let labels: HashMap<String, String> = config
            .profiles
            .into_iter()
            .map(|p| (p.id, p.label))
            .collect();
        let mut results = Vec::new();
        for item in &list {
            let label = labels.get(&item.id).map_or("", String::as_str);
            let mut source = format!("{CPS} {}", item.id);
            if !label.is_empty() {
                source += &format!(" ({label})");
            }
            let others: Vec<&str> = list
                .iter()
                .map(|o| o.id.as_str())
                .filter(|id| *id != item.id)
                .collect();
            results.extend(self.import_cps_profile(ctx, source, label, &others));
        }
        if disable {
            // SAFETY: getuid always succeeds.
            let agent = format!("gui/{}/com.4lau.codex-profile-switcher.renew", unsafe {
                libc::getuid()
            });
            let _ = exec::quiet(Command::new("launchctl").args(["disable", &agent]));
            let _ = exec::quiet(Command::new("launchctl").args(["bootout", &agent]));
            let quit = r#"tell application id "com.4lau.codex-profile-switcher" to quit"#;
            let _ = exec::quiet(Command::new("osascript").args(["-e", quit]));
        }
        results
    }

    fn import_cps_profile(
        &self,
        ctx: &Ctx,
        source: String,
        label: &str,
        others: &[&str],
    ) -> Option<ImportResult> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Lease {
            profile: String,
            home: String,
            token: String,
        }
        let mut cmd = Command::new(CPS_HELPER);
        cmd.args([
            "lease",
            "begin",
            "--json",
            "--non-interactive",
            "--ttl",
            "120",
        ]);
        if !others.is_empty() {
            cmd.args(["--exclude", &others.join(",")]);
        }
        let (out, res) = exec::run(&ctx.with_timeout(Duration::from_secs(90)), &mut cmd, None);
        if res.is_err() {
            return Some(ImportResult::failed(
                source,
                "skipped: codex-profile-switcher will not export a profile at its usage limit \
                 (if it is your current login, it was imported from ~/.codex)",
            ));
        }
        let lease = match gojson::from_slice::<Lease>(&out.stdout) {
            Ok(l) if !l.home.is_empty() => l,
            _ => return Some(ImportResult::failed(source, "unexpected lease output")),
        };
        let result = match Auth::load(&Path::new(&lease.home).join(codex::AUTH_FILE)) {
            Ok(a) => self
                .locked(|| self.import_codex(&a, clean_cps_label(label), CPS, ""))
                .map(|r| ImportResult::new(source, r)),
            Err(e) => Some(ImportResult::failed(source, ui::error_text(&e))),
        };
        let end = [
            "lease",
            "end",
            &lease.token,
            "--profile",
            &lease.profile,
            "--non-interactive",
        ];
        let _ = exec::quiet(Command::new(CPS_HELPER).args(end));
        result
    }
}

/// "Profile 4 - paki1" → "paki1".
fn clean_cps_label(s: &str) -> &str {
    match s.split_once(" - ") {
        Some((head, rest)) if head.starts_with("Profile ") => rest.trim(),
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cps_labels() {
        assert_eq!(super::clean_cps_label("Profile 4 - paki1"), "paki1");
        assert_eq!(super::clean_cps_label("Work - main"), "Work - main");
        assert_eq!(super::clean_cps_label("Profile"), "Profile");
    }
}
