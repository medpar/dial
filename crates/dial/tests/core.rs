//! Accounts end to end: storing, syncing, refreshing and expiring logins.
#![cfg(debug_assertions)] // the local test endpoint exists in debug builds only

mod common;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use common::{serve, TestHome};
use dial::antigravity::{self, Credential};
use dial::claude::{self, Account, OAuth};
use dial::codex::Auth;
use dial::core::{new_lineage, ApplyRequest, Core, Push, Secret, UsageOptions};
use dial::ctx::Ctx;
use dial::gojson::{raw, Raw};
use dial::time::{Time, DAY, HOUR};
use dial::usage::{auth, Cache, Report};
use dial::vault::{Profile, Provider};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const FORCE: UsageOptions = UsageOptions {
    max_age: 0.0,
    force: true,
};

fn ctx() -> Ctx {
    Ctx::background()
}

fn hours(n: i64) -> Time {
    Time::now().add_secs(n * HOUR)
}

fn jwt(claims: Value) -> String {
    format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
}

fn codex_login(user: &str, account: &str, email: &str, refresh: &str, last_refresh: Time) -> Auth {
    let id = json!({
        "email": email,
        "https://api.openai.com/auth": {
            "chatgpt_user_id": user, "chatgpt_account_id": account, "chatgpt_plan_type": "plus",
        },
    });
    let auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": jwt(id),
            "access_token": jwt(json!({ "exp": hours(240).unix() })),
            "refresh_token": refresh,
            "account_id": account,
        },
        "last_refresh": last_refresh,
    });
    Auth::parse(auth.to_string().as_bytes()).unwrap()
}

fn claude_login(
    access: &str,
    refresh: &str,
    expires: Time,
    refresh_expires: Option<Time>,
) -> OAuth {
    let mut o = json!({
        "accessToken": access,
        "refreshToken": refresh,
        "expiresAt": expires.unix_milli(),
        "scopes": ["user:inference"],
        "subscriptionType": "max",
        "rateLimitTier": "default_claude_max_20x",
    });
    if let Some(t) = refresh_expires {
        o["refreshTokenExpiresAt"] = t.unix_milli().into();
    }
    OAuth::from_bytes(o.to_string().as_bytes()).unwrap()
}

fn claude_account(uuid: &str, org: &str, email: &str) -> Raw {
    raw(&json!({ "accountUuid": uuid, "organizationUuid": org, "emailAddress": email }))
}

fn store(c: &Core, o: &OAuth, account: &Raw) -> Profile {
    let acct = Account::parse(Some(account));
    c.store_claude(o, Some(account), &acct, "", "test", "")
        .unwrap()
        .0
}

fn claude_refresh_token(c: &Core, p: &Profile) -> String {
    c.load_claude(p).unwrap().oauth.refresh_token()
}

fn codex_refresh_token(c: &Core, p: &Profile) -> String {
    c.load_codex(p).unwrap().tokens().refresh_token
}

#[test]
fn newest_codex_login_wins() {
    let _home = TestHome::new();
    let c = Core::new();
    let now = Time::now();
    let import = |account, refresh, at, label, lineage: &str| {
        c.import_codex(
            &codex_login("u1", account, "x@y.z", refresh, at),
            label,
            "test",
            lineage,
        )
        .unwrap()
    };
    let (p, created) = import("a1", "new", now, "work", "");
    assert!(created && p.id == "work");
    // An older copy of the same family must not overwrite the newer one.
    import("a1", "old", hours(-1), "", "");
    assert_eq!(codex_refresh_token(&c, &p), "new");
    // A fresh login replaces it even if its timestamp is older.
    import("a1", "fresh", hours(-2), "", &new_lineage());
    assert_eq!(codex_refresh_token(&c, &p), "fresh");
    // The same user in a different workspace is a different profile.
    let (other, created) = import("a2", "r2", now, "", "");
    assert!(created && other.id != p.id);
}

#[test]
fn live_codex_login_is_folded_back() {
    let home = TestHome::new();
    let c = Core::new();
    let live = home.path("live");
    let login = |user, account, email, refresh, at| codex_login(user, account, email, refresh, at);
    let (p, _) = c
        .import_codex(
            &login("u1", "a1", "x@y.z", "r1", hours(-1)),
            "work",
            "test",
            "",
        )
        .unwrap();
    // The CLI refreshed in place: live is newer than the vault.
    login("u1", "a1", "x@y.z", "r2", Time::now())
        .save(&live.join("auth.json"))
        .unwrap();
    assert_eq!(c.sync_back_codex(&live).unwrap().id, p.id);
    assert_eq!(codex_refresh_token(&c, &p), "r2");
    // An unknown live login is imported rather than lost.
    login("u9", "a9", "new@y.z", "r9", Time::now())
        .save(&live.join("auth.json"))
        .unwrap();
    assert_eq!(c.sync_back_codex(&live).unwrap().email, "new@y.z");
}

#[test]
fn newest_claude_login_wins() {
    let _home = TestHome::new();
    let c = Core::new();
    let account = claude_account("acc", "org", "me@x.y");
    let p = store(&c, &claude_login("a1", "r1", hours(8), None), &account);
    assert_eq!(p.plan, "max 20x");
    store(&c, &claude_login("a0", "r0", hours(1), None), &account);
    assert_eq!(claude_refresh_token(&c, &p), "r1");
    store(&c, &claude_login("a2", "r2", hours(9), None), &account);
    assert_eq!(claude_refresh_token(&c, &p), "r2");
}

#[test]
fn remote_requests_never_replace_the_hosts_own_login() {
    let _home = TestHome::new();
    let c = Core::new();
    let account = claude_account("acc", "org", "me@x.y");
    let key = Account::parse(Some(&account)).key();
    let request = |push| ApplyRequest {
        provider: Provider::Claude,
        key: key.clone(),
        label: "me".into(),
        push,
        ..ApplyRequest::default()
    };
    let push = |lineage: &str, o: OAuth, account: &Raw| {
        Some(Push {
            profile: Profile {
                lineage: lineage.into(),
                ..Profile::default()
            },
            secret: Secret {
                claude: Some(o.json()),
                account: Some(account.clone()),
                ..Secret::default()
            },
        })
    };
    let resp = c.apply(&ctx(), &request(None));
    assert!(!resp.ok && resp.missing);

    // Seeding installs this host's own login.
    let seed = push("L1", claude_login("a", "seed", hours(1), None), &account);
    assert!(
        c.apply(
            &ctx(),
            &ApplyRequest {
                seed: true,
                ..request(seed)
            }
        )
        .ok
    );
    let p = c.vault.find_by_key(Provider::Claude, &key).unwrap();
    assert_eq!(p.lineage, "L1");

    // A plain push from another family must never overwrite it.
    c.apply(
        &ctx(),
        &request(push(
            "L2",
            claude_login("b", "other", hours(5), None),
            &account,
        )),
    );
    assert_eq!(claude_refresh_token(&c, &p), "seed");

    // Credentials for a different account are rejected.
    let stranger = claude_account("zzz", "org", "z@x.y");
    let bad = push("", claude_login("c", "r", hours(0), None), &stranger);
    assert!(
        !c.apply(
            &ctx(),
            &ApplyRequest {
                seed: true,
                ..request(bad)
            }
        )
        .ok
    );
}

#[test]
fn codex_usage_refreshes_a_rejected_token() {
    let _home = TestHome::new();
    let c = Core::new();
    let mut refreshed = false;
    serve(move |r| match r.url.as_str() {
        "auth.openai.com/oauth/token" => {
            assert_eq!(r.body["grant_type"], "refresh_token");
            assert_eq!(r.body["refresh_token"], "r1");
            refreshed = true;
            let access = jwt(json!({ "exp": hours(1).unix(), "v": 2 }));
            (
                200,
                json!({ "access_token": access, "refresh_token": "r2" }).to_string(),
            )
        }
        _ if !refreshed => (401, String::new()),
        _ => {
            let primary = json!({ "used_percent": 42, "limit_window_seconds": 18000, "reset_at": 1900000000 });
            let secondary = json!({ "used_percent": 7, "limit_window_seconds": 604800, "reset_after_seconds": 3600 });
            let limits = json!({ "primary_window": primary, "secondary_window": secondary });
            (
                200,
                json!({ "plan_type": "plus", "rate_limit": limits }).to_string(),
            )
        }
    });
    let (p, _) = c
        .import_codex(
            &codex_login("u1", "a1", "x@y.z", "r1", Time::now()),
            "w",
            "test",
            "",
        )
        .unwrap();
    let r = &c.usage(&ctx(), std::slice::from_ref(&p), FORCE)[0];
    assert_eq!(r.error, "");
    let windows: Vec<_> = r
        .windows
        .iter()
        .map(|w| (w.label.as_str(), w.used_percent))
        .collect();
    assert_eq!(windows, [("5h session", 42.0), ("Weekly", 7.0)]);
    assert_eq!(codex_refresh_token(&c, &p), "r2");
}

#[test]
fn expired_login_is_not_activated() {
    let _home = TestHome::new();
    let c = Core::new();
    let (p, _) = c
        .import_codex(
            &codex_login("u1", "a1", "x@y.z", "r1", Time::now()),
            "w",
            "test",
            "",
        )
        .unwrap();
    let cache = Cache::load();
    let report = Report {
        fetched_at: Time::now(),
        auth_state: auth::EXPIRED.into(),
        token_fp: c.profile_token_fp(&p),
        error: "Session expired".into(),
        ..Report::default()
    };
    cache.put(&p.reference(), report);
    cache.save().unwrap();
    let req = ApplyRequest {
        provider: Provider::Codex,
        key: p.key(),
        activate: true,
        ..ApplyRequest::default()
    };
    let resp = c.apply(&ctx(), &req);
    assert!(
        !resp.ok && resp.missing && resp.message.contains("expired"),
        "{}",
        resp.message
    );
}

/// Claude Desktop's built-in Claude Code rewrites ~/.claude.json from every
/// window, so it may name a different account than the login in the credential
/// store. Sync-back must follow the credential, never the file.
#[test]
fn sync_back_ignores_claude_json() {
    let home = TestHome::new();
    let c = Core::new();
    let target = claude::Target::dir(home.path("cfg"));
    // The API says which account an access token belongs to.
    let owners: Arc<Mutex<HashMap<String, (&str, &str)>>> = Arc::default();
    let known = owners.clone();
    serve(move |r| match known.lock().unwrap().get(&r.token) {
        None => (401, String::new()),
        Some((acct, org)) => {
            let account = json!({ "uuid": acct, "email": format!("{acct}@x.y") });
            let organization = json!({ "uuid": org, "organization_type": "claude_max" });
            (
                200,
                json!({ "account": account, "organization": organization }).to_string(),
            )
        }
    });
    let (acct_a, acct_b) = (
        claude_account("A", "orgA", "a@x.y"),
        claude_account("B", "orgB", "b@x.y"),
    );
    let a = store(&c, &claude_login("a1", "rA1", hours(2), None), &acct_a);
    let b = store(&c, &claude_login("b1", "rB1", hours(2), None), &acct_b);

    // 1. Live holds A's exact tokens while .claude.json names B.
    target
        .write_oauth(&claude_login("a1", "rA1", hours(2), None))
        .unwrap();
    target.write_account(Some(&acct_b)).unwrap();
    assert_eq!(c.sync_back_claude(&ctx(), &target).unwrap().id, a.id);

    // 2. The CLI rotated A's tokens, unknown to dial; .claude.json still says B.
    owners.lock().unwrap().insert("a2".into(), ("A", "orgA"));
    target
        .write_oauth(&claude_login("a2", "rA2", hours(8), None))
        .unwrap();
    c.sync_back_claude(&ctx(), &target);
    assert_eq!(claude_refresh_token(&c, &a), "rA2");
    assert_eq!(claude_refresh_token(&c, &b), "rB1");
    assert_eq!(c.live_key_for(&target), a.key());

    // 3. An expired login nobody can identify is left alone.
    target
        .write_oauth(&claude_login("zz", "rZZ", hours(-1), None))
        .unwrap();
    assert!(c.sync_back_claude(&ctx(), &target).is_none());
    assert_eq!(claude_refresh_token(&c, &b), "rB1");

    // 4. API answers are cached per access token.
    owners.lock().unwrap().clear();
    target
        .write_oauth(&claude_login("a2", "other-family", hours(8), None))
        .unwrap();
    assert_eq!(c.live_key_for(&target), a.key());
    assert!(home.path(".dial/identity.json").exists());
}

/// The CLI renewed its login since dial last saw it, then went idle: the live
/// login is expired and unknown, the stored copy superseded. dial must renew
/// the live one, as Claude Code would, and never send the superseded refresh
/// token, which could revoke the live login.
#[test]
fn expired_unknown_live_login_is_healed() {
    let _home = TestHome::new();
    let c = Core::new();
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = sent.clone();
    serve(move |r| match r.url.as_str() {
        "platform.claude.com/v1/oauth/token" => {
            seen.lock().unwrap().push(r.body["refresh_token"].clone());
            if r.body["refresh_token"] != "rA2" {
                return (400, String::new());
            }
            (
                200,
                json!({ "access_token": "a3", "refresh_token": "rA3", "expires_in": 28800 })
                    .to_string(),
            )
        }
        _ if r.token != "a3" => (401, String::new()),
        "api.anthropic.com/api/oauth/profile" => (
            200,
            json!({ "account": { "uuid": "A" }, "organization": { "uuid": "orgA" } }).to_string(),
        ),
        _ => (
            200,
            json!({ "limits": [{ "kind": "session", "percent": 5 }] }).to_string(),
        ),
    });
    let p = store(
        &c,
        &claude_login("a1", "rA1", hours(-50), None),
        &claude_account("A", "orgA", "a@x.y"),
    );
    let live = claude::Target::default();
    live.write_oauth(&claude_login("a2", "rA2", hours(-2), None))
        .unwrap();

    let reports = c.usage(&ctx(), std::slice::from_ref(&p), FORCE);
    assert_eq!(*sent.lock().unwrap(), ["rA2"]);
    assert_eq!(claude_refresh_token(&c, &p), "rA3");
    assert_eq!(live.read_oauth().unwrap().refresh_token(), "rA3");
    assert_eq!(reports[0].error, "");
}

#[test]
fn refreshing_the_live_claude_login_updates_the_cli() {
    let _home = TestHome::new();
    let c = Core::new();
    serve(|r| match r.url.as_str() {
        "platform.claude.com/v1/oauth/token" => {
            let fresh = json!({
                "access_token": "at-new", "refresh_token": "rt-new",
                "expires_in": 28800, "refresh_token_expires_in": 432000,
            });
            (200, fresh.to_string())
        }
        "api.anthropic.com/api/oauth/usage" if r.token == "at-new" => (
            200,
            json!({ "five_hour": { "utilization": 12 }, "seven_day": { "utilization": 34 } })
                .to_string(),
        ),
        _ => (401, String::new()),
    });
    let old = claude_login("at-old", "rt-old", hours(-1), Some(hours(48)));
    let p = store(
        &c,
        &old,
        &claude_account("acc-1", "org-1", "mario@example.com"),
    );
    c.use_profile(&ctx(), &p).unwrap();

    let r = &c.usage(&ctx(), std::slice::from_ref(&p), FORCE)[0];
    assert_eq!((r.error.as_str(), &*r.auth_state), ("", auth::OK));
    let live = claude::Target::default().read_oauth().unwrap();
    assert_eq!(
        (live.refresh_token(), live.access_token()),
        ("rt-new".into(), "at-new".into())
    );
    // The profile is still recognised as active, without asking the network.
    assert_eq!(c.active_id(Provider::Claude), p.id);
}

/// A 503 never marks a profile expired, and polling while backing off does not
/// extend the wait.
#[test]
fn transient_errors_back_off_without_expiring() {
    let _home = TestHome::new();
    let c = Core::new();
    let hits = Arc::new(Mutex::new(0));
    let count = hits.clone();
    serve(move |r| {
        if r.url != "platform.claude.com/v1/oauth/token" {
            return (401, String::new());
        }
        *count.lock().unwrap() += 1;
        (
            503,
            json!({ "error": "server_error", "error_description": "temporarily unavailable" })
                .to_string(),
        )
    });
    let old = claude_login("at-old", "rt-old", hours(-1), Some(hours(48)));
    let p = store(&c, &old, &claude_account("acc-1", "org-1", "a@b.com"));
    let poll = || {
        c.usage(
            &ctx(),
            std::slice::from_ref(&p),
            UsageOptions {
                max_age: 60.0,
                force: false,
            },
        )
        .remove(0)
    };

    let first = poll();
    assert_ne!(first.auth_state, auth::EXPIRED);
    assert!(first.refresh_backoff_until.is_some());
    assert!(c
        .vault
        .get(Provider::Claude, &p.id)
        .unwrap()
        .expired_since
        .is_none());

    std::thread::sleep(std::time::Duration::from_millis(25));
    assert_eq!(poll().refresh_backoff_until, first.refresh_backoff_until);
    assert_eq!(*hits.lock().unwrap(), 1);

    // A remote may still switch to it.
    let req = ApplyRequest {
        provider: Provider::Claude,
        key: p.key(),
        activate: true,
        ..ApplyRequest::default()
    };
    let resp = c.apply(&ctx(), &req);
    assert!(resp.ok, "{}", resp.message);
}

#[test]
fn expiry_is_terminal_until_a_fresh_login_arrives() {
    let _home = TestHome::new();
    let c = Core::new();
    serve(|r| match r.url.as_str() {
        "auth.openai.com/oauth/token" => {
            let msg = "Could not validate your refresh token. Please try signing in again.";
            (
                401,
                json!({ "error": "invalid_grant", "error_description": msg }).to_string(),
            )
        }
        _ => (401, String::new()),
    });
    let login = |refresh| codex_login("u1", "a1", "a@b.com", refresh, Time::now());
    let (p, _) = c
        .import_codex(&login("dead"), "work", "test", "lin1")
        .unwrap();
    let expired_since = || c.vault.get(Provider::Codex, &p.id).unwrap().expired_since;
    assert_eq!(
        c.usage(&ctx(), std::slice::from_ref(&p), FORCE)[0].auth_state,
        auth::EXPIRED
    );
    assert!(expired_since().is_some());

    let request = || ApplyRequest {
        provider: Provider::Codex,
        key: p.key(),
        ..ApplyRequest::default()
    };
    let activate = || {
        c.apply(
            &ctx(),
            &ApplyRequest {
                activate: true,
                ..request()
            },
        )
    };
    let resp = activate();
    assert!(!resp.ok && resp.expired);

    let fresh = login("fresh").text().unwrap();
    let push = Push {
        profile: Profile {
            lineage: "lin2".into(),
            ..p.clone()
        },
        secret: Secret {
            codex: Some(serde_json::from_str(&fresh).unwrap()),
            ..Secret::default()
        },
    };
    let resp = c.apply(
        &ctx(),
        &ApplyRequest {
            seed: true,
            push: Some(push),
            ..request()
        },
    );
    assert!(resp.ok, "{}", resp.message);
    assert!(expired_since().is_none());
    assert!(activate().ok);
}

#[test]
fn only_long_expired_inactive_accounts_are_pruned() {
    let _home = TestHome::new();
    let c = Core::new();
    let cache = Cache::load();
    let now = Time::now();
    let add = |id: &str, days: i64, state: &str| {
        let auth = codex_login(id, id, &format!("{id}@b.com"), id, now);
        let (mut p, _) = c.import_codex(&auth, id, "test", id).unwrap();
        if id == "active" {
            c.use_profile(&ctx(), &p).unwrap();
        }
        p.expired_since = Some(now.add_secs(-days * DAY));
        c.vault.save(&p).unwrap();
        let token_fp = c.profile_token_fp(&p);
        cache.put(
            &p.reference(),
            Report {
                fetched_at: now,
                auth_state: state.into(),
                token_fp,
                ..Report::default()
            },
        );
    };
    add("old", 6, auth::EXPIRED);
    add("recent", 2, auth::EXPIRED);
    add("active", 6, auth::EXPIRED);
    add("healthy", 6, auth::OK);
    cache.save().unwrap();

    let pruned: Vec<String> = c
        .prune_expired(5, false)
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(pruned, ["old"]);
    let left: Vec<Profile> = c.vault.list_or_empty(Provider::Codex);
    let mut ids: Vec<&str> = left.iter().map(|p| p.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["active", "healthy", "recent"]);
    assert!(left
        .iter()
        .all(|p| p.id != "healthy" || p.expired_since.is_none()));
}

#[test]
fn antigravity_switches_between_both_session_kinds() {
    let home = TestHome::new();
    let c = Core::new();
    let login = |email: &str, access: &str, unified: bool| {
        let token = json!({ "access_token": access, "refresh_token": format!("r-{email}"), "expiry": hours(1) });
        let cred = json!({ "id_token_email": email, "auth_method": "consumer", "unified": unified, "token": token });
        Credential::parse(cred.to_string().as_bytes()).unwrap()
    };
    let (one, created) = c
        .import_antigravity(
            &login("one@gmail.com", "a1", true),
            "personal",
            "test",
            "l1",
        )
        .unwrap();
    assert!(created);
    let (two, _) = c
        .import_antigravity(&login("two@company.com", "a2", false), "work", "test", "l2")
        .unwrap();

    c.use_profile(&ctx(), &one).unwrap();
    assert_eq!(c.active_id(Provider::Antigravity), one.id);
    // agy refreshes the access token in place before the next switch.
    antigravity::Target::default()
        .write(&login("one@gmail.com", "a1-refreshed", true))
        .unwrap();
    c.use_profile(&ctx(), &two).unwrap();
    assert_eq!(c.active_id(Provider::Antigravity), two.id);
    assert_eq!(
        c.load_antigravity(&one).unwrap().token().access_token,
        "a1-refreshed"
    );
    let flag = home.path(".gemini/antigravity-cli/antigravity-oauth-token-unified-session");
    assert!(
        !flag.exists(),
        "the unified flag is left on for a legacy login"
    );

    let remove = ApplyRequest {
        provider: Provider::Antigravity,
        key: one.key(),
        remove: true,
        ..ApplyRequest::default()
    };
    assert!(c.apply(&ctx(), &remove).ok);
    assert!(c.vault.get(Provider::Antigravity, &one.id).is_err());
}

#[test]
fn keepalive_renews_logins_before_they_lapse() {
    let _home = TestHome::new();
    let c = Core::new();
    serve(|r| match r.url.as_str() {
        "platform.claude.com/v1/oauth/token" => (
            200,
            json!({ "access_token": "cat2", "refresh_token": "crt2", "expires_in": 28800 })
                .to_string(),
        ),
        "auth.openai.com/oauth/token" => (
            200,
            json!({ "access_token": "xat2", "refresh_token": "xrt2" }).to_string(),
        ),
        _ => (404, String::new()),
    });
    // Its access token is still good, but its refresh token has 2 days left.
    let login = claude_login("cat1", "crt1", hours(4), Some(hours(48)));
    let mut claude = store(&c, &login, &claude_account("acc-k", "org-k", "k@b.com"));
    claude.last_refreshed_at = Some(hours(-24));
    c.vault.save(&claude).unwrap();
    // Last refreshed four days ago.
    let (codex, _) = c
        .import_codex(
            &codex_login("uk", "ak", "xk@b.com", "xrt1", hours(-96)),
            "xk",
            "test",
            "",
        )
        .unwrap();

    assert_eq!(c.keep_alive(&ctx()).refreshed.len(), 2);
    assert_eq!(claude_refresh_token(&c, &claude), "crt2");
    assert_eq!(codex_refresh_token(&c, &codex), "xrt2");
}
