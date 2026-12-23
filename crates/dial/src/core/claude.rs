//! Importing, syncing back and switching Claude logins.

use super::creds::{loading, no_login};
use super::identity::record_claude_identity;
use super::{claude_plan, note_lineage, note_new_login, or_new_lineage, ClaudeCreds, Core};
use crate::claude::{self, Account, OAuth, Target};
use crate::ctx::Ctx;
use crate::gojson::Raw;
use crate::procs;
use crate::time::Time;
use crate::vault::{token_fp, Profile, Provider};
use anyhow::{bail, Result};

fn plan_of(o: &OAuth) -> String {
    claude_plan(&o.subscription(), &o.rate_limit_tier())
}

impl Core {
    /// Stores the login found in `t`, creating or updating the matching
    /// profile. Returns the profile and whether it is new.
    pub fn import_claude(
        &self,
        ctx: &Ctx,
        t: &Target,
        label: &str,
        origin: &str,
    ) -> Result<(Profile, bool)> {
        let mut o = t.read_oauth()?;
        if !o.has_login() {
            bail!("no Claude login found (add one in Dial or run `dial add claude`)");
        }
        let mut id = self.identify_claude(ctx, &o, true);
        if id.key.is_empty() && o.access_expired() {
            if *t == Target::default() && !procs::claude_clis(&procs::list()).is_empty() {
                bail!(
                    "Claude login is expired and claude is running; close that session and retry"
                );
            }
            claude::refresh(ctx, &mut o)?;
            t.write_oauth(&o)?;
            id = self.identify_claude(ctx, &o, true);
        }
        if id.key.is_empty() {
            bail!("could not identify the Claude login (offline?)");
        }
        let acct = Account::parse(id.account.as_ref());
        if acct.key() != id.key {
            bail!("could not identify the Claude login");
        }
        let (p, created) = self.store_claude(&o, id.account.as_ref(), &acct, label, origin, "")?;
        Ok((self.enrich_claude(ctx, p, &o), created))
    }

    pub fn store_claude(
        &self,
        o: &OAuth,
        raw_acct: Option<&Raw>,
        acct: &Account,
        label: &str,
        origin: &str,
        lineage: &str,
    ) -> Result<(Profile, bool)> {
        let key = acct.key();
        let fp = token_fp(&o.refresh_token());
        let plan = plan_of(o);
        record_claude_identity(o, &key, raw_acct);
        let creds = ClaudeCreds {
            oauth: o.clone(),
            account: raw_acct.cloned(),
        };

        if let Some(mut p) = self.vault.find_by_key(Provider::Claude, &key) {
            let cur = self.load_claude(&p).ok();
            let same_family = lineage.is_empty() || p.lineage == lineage;
            if let Some(cur) = &cur {
                if cur.oauth.same_tokens(o) {
                    return Ok((self.mark_healthy(&p, &fp, &plan), false));
                }
                if cur.oauth.has_login() && same_family && !o.newer(Some(&cur.oauth)) {
                    return Ok((p, false));
                }
            }
            self.save_claude(&p, &creds)?;
            if !plan.is_empty() {
                p.plan = plan;
            }
            let tier = o.rate_limit_tier();
            if !tier.is_empty() {
                p.tier = tier;
            }
            note_new_login(&mut p, &fp);
            note_lineage(&mut p, lineage, same_family);
            self.vault.save(&p)?;
            self.clear_stale_usage(&p);
            return Ok((p, false));
        }

        let label = if label.is_empty() { &acct.email } else { label };
        let now = Some(Time::now());
        let mut p = Profile {
            id: self.vault.unique_id(
                Provider::Claude,
                if label.is_empty() { "claude" } else { label },
            ),
            provider: Provider::Claude,
            label: label.into(),
            email: acct.email.clone(),
            name: acct.display_name.clone(),
            account_id: acct.account_uuid.clone(),
            org_id: acct.organization_uuid.clone(),
            org_name: acct.organization_name.clone(),
            plan,
            tier: o.rate_limit_tier(),
            lineage: or_new_lineage(lineage),
            origin: origin.into(),
            last_auth_at: now,
            last_refreshed_at: now,
            ..Profile::default()
        };
        p.remember_refresh_fp(&fp);
        self.vault.save(&p)?;
        self.save_claude(&p, &creds)?;
        Ok((p, true))
    }

    /// Folds a newer live login in `t` back into its vault profile. Unknown
    /// logins that can be identified are imported, so a manual `/login` is
    /// never lost.
    pub fn sync_back_claude(&self, ctx: &Ctx, t: &Target) -> Option<Profile> {
        let (o, id) = self.live_claude(ctx, t, true).ok()?;
        if !o.has_login() || id.key.is_empty() {
            return None;
        }
        let Some(mut p) = id.profile else {
            let acct = Account::parse(id.account.as_ref());
            if acct.key() != id.key {
                return None;
            }
            let (p, _) = self
                .store_claude(&o, id.account.as_ref(), &acct, "", "import", "")
                .ok()?;
            return Some(self.enrich_claude(ctx, p, &o));
        };
        let Ok(cur) = self.load_claude(&p) else {
            return Some(p);
        };
        if cur.oauth.same_tokens(&o) || !(o.newer(Some(&cur.oauth)) || !cur.oauth.has_login()) {
            return Some(p);
        }
        let creds = ClaudeCreds {
            oauth: o,
            account: cur.account.or(id.account),
        };
        if self.save_claude(&p, &creds).is_ok() {
            note_new_login(&mut p, &token_fp(&creds.oauth.refresh_token()));
            let _ = self.vault.save(&p);
            record_claude_identity(&creds.oauth, &p.key(), creds.account.as_ref());
            self.clear_stale_usage(&p);
        }
        Some(p)
    }

    /// Makes `p` the login of target `t` and verifies the write.
    pub(super) fn use_claude(&self, ctx: &Ctx, p: &Profile, t: &Target) -> Result<()> {
        self.sync_back_claude(ctx, t);
        let mut cr = loading(p, self.load_claude(p))?;
        if !cr.oauth.has_login() {
            return Err(no_login(p));
        }
        if cr.account.is_none() {
            if let Ok(prof) = claude::fetch_profile(ctx, &cr.oauth) {
                cr.account = Some(claude::account_from_profile(&prof));
                let _ = self.save_claude(p, &cr);
            }
        }
        t.write_oauth(&cr.oauth)?;
        if !t
            .read_oauth()
            .is_ok_and(|got| got.refresh_token() == cr.oauth.refresh_token())
        {
            bail!("Claude credential write could not be verified");
        }
        record_claude_identity(&cr.oauth, &p.key(), cr.account.as_ref());
        if cr.account.is_some() {
            t.write_account(cr.account.as_ref())?;
        }
        if let Some(cli) = outdated_claude_cli() {
            self.warn(format!(
                "claude {} (pid {}) is running; versions before {} keep the old login until restarted",
                cli.version,
                cli.pid,
                super::MIN_LIVE_SWAP_VERSION
            ));
        }
        Ok(())
    }

    /// Fills a missing plan and organisation from /api/oauth/profile.
    pub(super) fn enrich_claude(&self, ctx: &Ctx, mut p: Profile, o: &OAuth) -> Profile {
        if !p.plan.is_empty() || o.access_expired() {
            return p;
        }
        let Ok(prof) = claude::fetch_profile(ctx, o) else {
            return p;
        };
        let org = prof.organization;
        let sub = org
            .organization_type
            .strip_prefix("claude_")
            .unwrap_or(&org.organization_type);
        p.plan = claude_plan(sub, &org.rate_limit_tier);
        if p.tier.is_empty() {
            p.tier = org.rate_limit_tier;
        }
        if p.org_name.is_empty() {
            p.org_name = org.name;
        }
        let _ = self.vault.save(&p);
        p
    }
}

/// The first running claude too old to notice a login change.
pub fn outdated_claude_cli() -> Option<procs::ClaudeCli> {
    procs::claude_clis(&procs::list()).into_iter().find(|c| {
        !c.version.is_empty() && procs::version_less(&c.version, super::MIN_LIVE_SWAP_VERSION)
    })
}
