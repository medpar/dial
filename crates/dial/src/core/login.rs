//! Browser logins in a throwaway home, so the current login is never disturbed.

use super::{claude_plan, new_lineage, ClaudeCreds, Core, Secret};
use crate::antigravity::{self, Credential};
use crate::claude::{self, Account, Target};
use crate::codex::{self, Auth};
use crate::ctx::Ctx;
use crate::gojson::raw_text;
use crate::state::{self, Event};
use crate::stream::{self, Emitter, RunOptions};
use crate::time::{Time, HOUR};
use crate::vault::{Profile, Provider};
use crate::{fsutil, keychain, paths};
use anyhow::{anyhow, bail, Context, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Tunes an isolated browser login.
#[derive(Clone, Default)]
pub struct LoginOptions {
    /// Claude: prefill the login page.
    pub email: String,
    /// Claude: force SSO.
    pub sso: bool,
    /// Codex: device-code flow (headless machines).
    pub device: bool,
    /// Antigravity: print the URL and read the code from stdin.
    pub no_browser: bool,
    /// Streams structured events instead of using the terminal.
    pub emitter: Emitter,
}

/// The throwaway home of one login, removed with its keychain item on drop.
struct LoginHome {
    dir: PathBuf,
    provider: Provider,
}

impl Drop for LoginHome {
    fn drop(&mut self) {
        if self.provider == Provider::Claude {
            forget_keychain_item(&self.dir);
        }
        let _ = fsutil::remove_all(&self.dir);
    }
}

fn forget_keychain_item(dir: &Path) {
    if keychain::available() {
        let _ = keychain::delete(&Target::dir(dir).keychain_service(), "");
    }
}

/// Removes throwaway homes left behind by logins interrupted over an hour ago.
fn clean_stale_logins(root: &Path) {
    for e in fsutil::read_dir(root) {
        let stale = fsutil::age_secs(&e.path).is_some_and(|a| a >= HOUR as f64);
        if e.is_dir && e.name.starts_with("login-") && stale {
            forget_keychain_item(&e.path);
            let _ = fsutil::remove_all(&e.path);
        }
    }
}

/// Variables that would point a login at the user's own stores.
const PRIVATE_VARS: [&str; 4] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CODEX_HOME",
    "ELECTRON_RUN_AS_NODE",
];
const AGY_PRIVATE_VARS: [&str; 6] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Runs the provider's own login command in a throwaway home.
fn isolated_login(ctx: &Ctx, p: Provider, opt: &LoginOptions) -> Result<LoginHome> {
    let root = paths::dial_home().join("tmp");
    fsutil::mkdir_all(&root, 0o700)?;
    clean_stale_logins(&root);
    let home = LoginHome {
        dir: fsutil::mkdir_temp(&root, "login-")?,
        provider: p,
    };
    let dir = &home.dir;

    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            let is = |list: &[&str]| list.iter().any(|v| k == v);
            !is(&PRIVATE_VARS) && !(p == Provider::Antigravity && is(&AGY_PRIVATE_VARS))
        })
        .collect();
    let mut set = |k: &str, v: OsString| env.push((k.into(), v));
    let (bin, args): (&str, Vec<&str>) = match p {
        Provider::Claude => {
            set("CLAUDE_CONFIG_DIR", dir.into());
            let mut args = vec!["auth", "login", "--claudeai"];
            if !opt.email.is_empty() {
                args.extend(["--email", &opt.email]);
            }
            if opt.sso {
                args.push("--sso");
            }
            ("claude", args)
        }
        Provider::Codex => {
            set("CODEX_HOME", dir.into());
            let mut args = vec!["login", "-c", r#"cli_auth_credentials_store="file""#];
            if opt.device {
                args.push("--device-auth");
            }
            ("codex", args)
        }
        Provider::Antigravity => {
            // File storage under a throwaway HOME keeps the real keychain and a
            // running Antigravity.app out of the sign-in.
            set("HOME", dir.into());
            set("XDG_CONFIG_HOME", dir.join(".config").into());
            set("XDG_CACHE_HOME", dir.join(".cache").into());
            set("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1".into());
            set("AGY_CLI_DISABLE_AUTO_UPDATE", "1".into());
            let mut args = vec!["login"];
            if opt.no_browser {
                args.push("--no-browser");
            }
            ("agy", args)
        }
        Provider::Unknown => bail!("unknown provider {:?}", p.as_str()),
    };
    let path = super::find_binary(bin)?;
    let name = p.display_name();
    opt.emitter.status(&if opt.no_browser {
        format!("Open the {name} sign-in link in your browser, then paste the code below…")
    } else {
        format!("Opening {name} sign-in in your browser…")
    });
    let run = RunOptions {
        path,
        args: args.into_iter().map(OsString::from).collect(),
        env: Some(env),
        dir: None,
        use_pty: opt.emitter.is_some(),
        interactive: !opt.emitter.is_some(),
        emitter: opt.emitter.clone(),
        stdin: None,
    };
    match stream::run(ctx, run) {
        Ok(()) => Ok(home),
        Err(_) if ctx.cancelled() => bail!("sign-in cancelled"),
        Err(e) => Err(e.context(format!("{bin} login failed"))),
    }
}

/// The Claude login in `t` with a complete oauthAccount.
fn fresh_claude(ctx: &Ctx, t: &Target) -> Result<(ClaudeCreds, Account)> {
    let oauth = t.read_oauth()?;
    if !oauth.has_login() {
        bail!("claude login produced no credentials");
    }
    let mut account = t.read_account().unwrap_or_default();
    let mut acct = Account::parse(account.as_ref());
    if acct.account_uuid.is_empty() || acct.organization_uuid.is_empty() {
        let prof = claude::fetch_profile(ctx, &oauth).context("identify Claude login")?;
        account = Some(claude::account_from_profile(&prof));
        acct = Account::parse(account.as_ref());
    }
    Ok((ClaudeCreds { oauth, account }, acct))
}

fn fresh_codex(dir: &Path) -> Result<Auth> {
    Auth::load(&dir.join(codex::AUTH_FILE)).context("codex login wrote no auth.json")
}

fn fresh_antigravity(dir: &Path) -> Result<Credential> {
    let cred = antigravity::Target::file(dir)
        .read()
        .ok()
        .filter(Credential::has_login);
    cred.ok_or_else(|| anyhow!("agy login wrote no credentials"))
}

impl Core {
    /// Logs in a new account without disturbing the current one and stores it.
    /// An existing account's login is replaced by the new token family.
    /// Returns the profile and whether it is new.
    pub fn add(
        &self,
        ctx: &Ctx,
        p: Provider,
        label: &str,
        opt: &LoginOptions,
    ) -> Result<(Profile, bool)> {
        let home = isolated_login(ctx, p, opt)?;
        opt.emitter.status("Saving credentials to Dial vault…");
        let _lock = self.lock()?;
        let lineage = new_lineage();
        let (prof, created) = match p {
            Provider::Claude => {
                let (cr, acct) = fresh_claude(ctx, &Target::dir(&home.dir))?;
                let (p, created) = self.store_claude(
                    &cr.oauth,
                    cr.account.as_ref(),
                    &acct,
                    label,
                    "login",
                    &lineage,
                )?;
                (self.enrich_claude(ctx, p, &cr.oauth), created)
            }
            Provider::Codex => {
                self.import_codex(&fresh_codex(&home.dir)?, label, "login", &lineage)?
            }
            _ => {
                self.import_antigravity(&fresh_antigravity(&home.dir)?, label, "login", &lineage)?
            }
        };
        self.clear_stale_usage(&prof);
        let verb = if created { "Added" } else { "Renewed" };
        state::log_event(Event {
            at: Time::now(),
            kind: "login".into(),
            provider: p.as_str().into(),
            profile: prof.id.clone(),
            ok: true,
            message: format!("{verb} {} account {}", p.display_name(), prof.display()),
        });
        Ok((prof, created))
    }

    /// Performs an isolated login and returns its credentials without storing
    /// them, for giving a remote machine its own token family.
    pub(super) fn mint(
        &self,
        ctx: &Ctx,
        p: Provider,
        opt: &LoginOptions,
    ) -> Result<(Profile, Secret)> {
        let home = isolated_login(ctx, p, opt)?;
        opt.emitter.status("Preparing credentials for remote host…");
        let base = Profile {
            provider: p,
            lineage: new_lineage(),
            ..Profile::default()
        };
        Ok(match p {
            Provider::Claude => {
                let (cr, acct) = fresh_claude(ctx, &Target::dir(&home.dir))?;
                let tier = cr.oauth.rate_limit_tier();
                let meta = Profile {
                    email: acct.email,
                    account_id: acct.account_uuid,
                    org_id: acct.organization_uuid,
                    org_name: acct.organization_name,
                    plan: claude_plan(&cr.oauth.subscription(), &tier),
                    tier,
                    ..base
                };
                let claude = Some(cr.oauth.json());
                (
                    meta,
                    Secret {
                        claude,
                        account: cr.account,
                        ..Secret::default()
                    },
                )
            }
            Provider::Codex => {
                let a = fresh_codex(&home.dir)?;
                let id = a.identity();
                let meta = Profile {
                    email: id.email,
                    account_id: id.account_id,
                    user_id: id.user_id,
                    plan: id.plan,
                    ..base
                };
                (
                    meta,
                    Secret {
                        codex: Some(raw_text(&a.text()?)?),
                        ..Secret::default()
                    },
                )
            }
            _ => {
                let cred = fresh_antigravity(&home.dir)?;
                let meta = Profile {
                    email: cred.email(),
                    name: cred.name(),
                    account_id: cred.email(),
                    plan: cred.auth_method(),
                    ..base
                };
                (
                    meta,
                    Secret {
                        antigravity: Some(raw_text(&cred.compact()?)?),
                        ..Secret::default()
                    },
                )
            }
        })
    }
}
