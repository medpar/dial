//! Token accounting end to end, from the apps' log files to the dashboard.
#![cfg(debug_assertions)] // the local test endpoint exists in debug builds only

mod common;

use common::{read, serve, TestHome};
use dial::ctx::Ctx;
use dial::state::Remote;
use dial::time::Time;
use dial::tokens::{self, Api, Index, Input, Official, Options, RemoteCache, Settings, Zone};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const WAIT: Duration = Duration::from_secs(1);

fn home() -> TestHome {
    std::env::remove_var("DIAL_GEMINI_DIR");
    TestHome::new()
}

fn refresh() -> Index {
    tokens::refresh_local(&Ctx::background(), Options::default(), WAIT).unwrap()
}

fn records(index: &Index) -> usize {
    index.files.values().map(|f| f.recs.len()).sum()
}

fn dashboard(index: &Index) -> Value {
    let dashboard = tokens::build(Input {
        local: index,
        remotes: &RemoteCache::load_all(),
        settings: &Settings::load(),
        official: Official::load(),
        now: Time::now(),
        zone: Zone::local(),
        network: false,
    });
    serde_json::to_value(dashboard).unwrap()
}

/// Tokens per entry of one dimension, by the entry's `label` member.
fn by(d: &Value, dimension: &str, list: &str, label: &str) -> Value {
    let columns = d["fact_columns"].as_array().unwrap();
    let column = columns.iter().position(|c| c == dimension).unwrap();
    let kinds = ["input", "cache_write", "cache_read", "output"]
        .map(|k| columns.iter().position(|c| c == k).unwrap());
    let mut sums = serde_json::Map::new();
    for fact in d["facts"].as_array().unwrap() {
        let name = d[list][fact[column].as_u64().unwrap() as usize][label]
            .as_str()
            .unwrap();
        let tokens: i64 = kinds.iter().map(|k| fact[*k].as_i64().unwrap()).sum();
        let sum = sums.get(name).and_then(Value::as_i64).unwrap_or(0) + tokens;
        sums.insert(name.into(), sum.into());
    }
    sums.into()
}

/// A Claude Code reply of 15 tokens.
fn reply(id: &str, at: &str) -> String {
    let usage = json!({ "input_tokens": 10, "output_tokens": 5 });
    let message = json!({ "id": id, "model": "claude-opus-5-5", "usage": usage });
    let line = json!({
        "type": "assistant", "timestamp": at, "requestId": format!("req-{id}"), "cwd": "/srv/app", "message": message,
    });
    format!("{line}\n")
}

/// The line that names a session's account. As in real logs, its type is first.
fn owner(account: &str) -> String {
    format!("{{\"type\":\"bridge-session\",\"ownerAccountUuid\":\"{account}\",\"ownerOrganizationUuid\":\"org\"}}\n")
}

fn append(home: &TestHome, rel: &str, text: &str) {
    let mut f = OpenOptions::new()
        .append(true)
        .open(home.path(rel))
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn modified(home: &TestHome) -> SystemTime {
    fs::metadata(home.path(".dial/tokens/index.gob"))
        .unwrap()
        .modified()
        .unwrap()
}

#[test]
fn copies_of_a_reply_count_once() {
    let home = home();
    let first = reply("m1", "2026-12-01T10:00:00Z");
    home.write(
        ".claude/projects/-a/original.jsonl",
        &(owner("acct") + &first),
    );
    home.write(
        ".claude/projects/-a/resumed.jsonl",
        &(first + &reply("m2", "2026-12-01T10:01:00Z")),
    );

    let d = dashboard(&refresh());
    assert_eq!(
        (&d["totals"]["tokens"], &d["totals"]["requests"]),
        (&json!(30), &json!(2))
    );
    assert!(d["totals"]["cost_micros"].as_i64() > Some(0));
    // The copy whose log names the account wins.
    assert_eq!(
        by(&d, "account", "accounts", "id"),
        json!({ "claude:acct/org": 15, "unknown:claude": 15 })
    );
}

#[test]
fn lazy_refreshes_defer_the_save() {
    let home = home();
    let log = ".claude/projects/-p/s.jsonl";
    home.write(log, &reply("m1", "2026-12-01T10:00:01Z"));
    refresh();
    let saved = modified(&home);

    // A recent index isn't rewritten, but the new line is still read.
    append(&home, log, &reply("m2", "2026-12-01T10:00:02Z"));
    let lazy = || {
        tokens::refresh_local(
            &Ctx::background(),
            Options {
                lazy: true,
                ..Options::default()
            },
            WAIT,
        )
        .unwrap()
    };
    assert_eq!(records(&lazy()), 2);
    assert_eq!(modified(&home), saved);
    assert_eq!(records(&tokens::load_index()), 1);

    // Once the saved index is old enough, a lazy refresh writes it.
    let index = File::options()
        .write(true)
        .open(home.path(".dial/tokens/index.gob"))
        .unwrap();
    index
        .set_modified(SystemTime::now() - Duration::from_secs(600))
        .unwrap();
    assert_eq!(records(&lazy()), 2);
    assert_eq!(records(&tokens::load_index()), 2);
}

#[test]
fn only_what_was_appended_is_read_again() {
    let home = home();
    let log = ".claude/projects/-p/s.jsonl";
    let second = reply("m2", "2026-12-01T10:00:02Z");
    let (start, end) = second.split_at(80);
    home.write(log, &(reply("m1", "2026-12-01T10:00:01Z") + start));
    home.write(
        ".claude/projects/-p/gone.jsonl",
        &reply("m3", "2026-12-01T10:00:03Z"),
    );
    assert_eq!(records(&refresh()), 2);

    append(&home, log, end);
    fs::remove_file(home.path(".claude/projects/-p/gone.jsonl")).unwrap();
    let index = refresh();
    // Claude Code deletes old transcripts; what they recorded stays.
    assert_eq!(records(&index), 3);
    assert_eq!(dashboard(&index)["sources"][0]["kept_deleted"], 1);
    assert_eq!(records(&tokens::load_index()), 3);

    let full = Options {
        full: true,
        ..Options::default()
    };
    assert_eq!(
        records(&tokens::refresh_local(&Ctx::background(), full, WAIT).unwrap()),
        2
    );
}

#[test]
fn switches_attribute_usage() {
    let home = home();
    for (id, account) in [("work", "acct-1"), ("home", "acct-2")] {
        let profile = json!({ "id": id, "provider": "claude", "label": id, "account_id": account, "org_id": "org" });
        home.write(
            &format!(".dial/profiles/claude/{id}/profile.json"),
            &profile.to_string(),
        );
    }
    let state = json!({ "events": [
        { "at": "2026-11-01T00:00:00Z", "kind": "switch", "provider": "claude", "profile": "work", "ok": true },
    ] });
    home.write(".dial/state.json", &state.to_string());
    let at = |s: &str| Time::parse(s).unwrap();
    tokens::record_switch("claude", "claude:acct-2/org", at("2026-12-01T00:00:00Z"));
    tokens::record_switch("claude", "claude:acct-2/org", at("2026-12-02T00:00:00Z"));

    // The first use starts the timeline from the switches dial remembers.
    let entries: Vec<_> = tokens::timeline()
        .into_iter()
        .map(|e| (e.at.unix(), e.key))
        .collect();
    let want = [
        ("2026-11-01T00:00:00Z", "claude:acct-1/org"),
        ("2026-12-01T00:00:00Z", "claude:acct-2/org"),
    ];
    assert_eq!(
        entries,
        want.map(|(t, key)| (at(t).unix(), key.to_string()))
    );

    // A session belongs to the account it started with, even past a switch.
    let early = reply("m1", "2026-11-30T00:00:00Z") + &reply("m2", "2026-12-15T00:00:00Z");
    home.write(".claude/projects/-p/early.jsonl", &early);
    home.write(
        ".claude/projects/-p/late.jsonl",
        &reply("m3", "2026-12-15T00:00:00Z"),
    );
    let d = dashboard(&refresh());
    assert_eq!(
        by(&d, "account", "accounts", "id"),
        json!({ "claude:acct-1/org": 30, "claude:acct-2/org": 15 })
    );
}

#[test]
fn compressed_rollouts_and_deleted_threads() {
    let home = home();
    let line = |kind: &str, payload: Value| {
        format!(
            "{}\n",
            json!({ "timestamp": "2026-12-01T10:00:00Z", "type": kind, "payload": payload })
        )
    };
    let usage = json!({ "input_tokens": 100, "cached_input_tokens": 40, "output_tokens": 10 });
    let rollout = line(
        "session_meta",
        json!({ "id": "t1", "cwd": "/srv/app", "originator": "codex_cli_rs" }),
    ) + &line("turn_context", json!({ "model": "gpt-5.4" }))
        + &line(
            "event_msg",
            json!({ "type": "token_count", "info": { "total_token_usage": usage } }),
        );
    let packed = zstd::encode_all(rollout.as_bytes(), 0).unwrap();
    let path = home.write(".codex/sessions/2026/12/01/rollout-1.jsonl.zst", "");
    fs::write(path, packed).unwrap();
    // Codex's own database still knows the total of a deleted rollout.
    home.write(".codex/state_5.sqlite", "");
    let threads = json!([
        { "id": "t1", "title": "Kept", "tokens_used": 110, "updated_at": 1_796_000_000 },
        { "id": "t2", "title": "Deleted", "model": "gpt-5.4", "tokens_used": 1000, "updated_at": 1_796_000_000 },
    ]);
    home.script("bin/sqlite3", &format!("cat <<'END'\n{threads}\nEND"));

    let d = dashboard(&refresh());
    let mut sessions: Vec<_> = d["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["title"].as_str(), s["tokens"].as_i64()))
        .collect();
    sessions.sort();
    assert_eq!(
        sessions,
        [(Some("Deleted"), Some(1000)), (Some("Kept"), Some(110))]
    );
    assert_eq!(d["totals"]["estimated_tokens"], 1000);
}

#[test]
fn unreadable_databases_are_tried_again_once_they_change() {
    let home = home();
    home.write(".gemini/antigravity/conversations/c1.db", "x");
    home.script(
        "bin/sqlite3",
        "echo 'Error: database is locked' >&2; exit 1",
    );
    let d = dashboard(&refresh());
    assert_eq!(
        (&d["totals"]["tokens"], &d["sources"][0]["errors"]),
        (&json!(0), &json!(1))
    );

    // One reply of 200 tokens in and 30 out: field 1 holds its time, 9 its usage.
    home.script("bin/sqlite3", "echo 'S|0|0A0608808BB2C9064A0510C801181E'");
    assert_eq!(records(&refresh()), 0);
    home.write(".gemini/antigravity/conversations/c1.db", "more");
    let d = dashboard(&refresh());
    assert_eq!(
        (&d["totals"]["tokens"], &d["sources"][0]["errors"]),
        (&json!(230), &json!(0))
    );
}

#[test]
fn remotes_send_what_changed() {
    let home = home();
    let log = "far/.claude/projects/-p/s.jsonl";
    home.write(log, &(owner("acct") + &reply("m1", "2026-12-01T10:00:00Z")));
    let remote = Remote {
        name: "vps".into(),
        ssh: "root@vps".into(),
        ..Remote::default()
    };
    home.write(
        ".dial/config.json",
        &json!({ "remotes": [remote] }).to_string(),
    );
    let far = home.path("far");
    let ssh = format!(
        "HOME='{}' DIAL_HOME= exec '{}' remote-agent tokens",
        far.display(),
        env!("CARGO_BIN_EXE_dial")
    );
    home.script("bin/ssh", &ssh);
    let pull = || tokens::pull_remote(&Ctx::background(), &remote, Duration::from_secs(20));

    pull().unwrap();
    append(&home, log, &reply("m2", "2026-12-01T10:01:00Z"));
    home.write(
        "far/.claude/projects/-p/unowned.jsonl",
        &reply("m3", "2026-12-01T10:02:00Z"),
    );
    pull().unwrap();
    let d = dashboard(&refresh());
    assert_eq!(by(&d, "machine", "machines", "id"), json!({ "vps": 45 }));
    assert_eq!(
        (&d["remotes"][0]["ok"], &d["remotes"][0]["message"]),
        (&json!(true), &json!("2 files updated"))
    );

    // A failed pull keeps the last answer.
    for (script, want) in [
        (
            "exit 2",
            "dial on vps is too old for token sync; update it with `dial remote install vps`",
        ),
        (
            "echo motd",
            "dial on vps is too old for token sync; update it with `dial remote install vps`",
        ),
        ("true", "no answer"),
    ] {
        home.script("bin/ssh", &format!("cat >/dev/null; {script}"));
        assert_eq!(format!("{:#}", pull().unwrap_err()), want);
        let d = dashboard(&refresh());
        assert_eq!(
            (&d["remotes"][0]["message"], &d["totals"]["tokens"]),
            (&json!(want), &json!(45))
        );
    }
}

#[test]
fn spend_reports() {
    let home = home();
    let csv = "Date,User Email,Model,Requests,Prompt Tokens,Completion Tokens,Net Spend (USD)\n\
               12/01/2026,a@x.com,claude-opus-5-5,10,\"1,000\",200,$1.50\nTotal,,,10,1000,200,1.50\n";
    let path = home.write("spend.csv", csv);
    let report = tokens::import(&path, "", "").unwrap();
    let listed = serde_json::to_value(tokens::imports()).unwrap();
    assert_eq!(
        (&listed[0]["from"], &listed[0]["rows"][0]["net_usd"]),
        (&json!("2026-12-01"), &json!(1.5))
    );
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(
        tokens::remove_import("nope").unwrap_err().to_string(),
        "no import \"nope\""
    );
    tokens::remove_import(&report.id).unwrap();
    assert!(tokens::imports().is_empty());
}

#[test]
fn anthropic_history_downloads_once() {
    let home = home();
    home.keychain();
    let urls = Arc::new(Mutex::new(Vec::new()));
    let seen = urls.clone();
    let today = Time::now().unix().div_euclid(86_400);
    let day = move |ago: i64| format!("{}T00:00:00Z", tokens::day_string(today - ago));
    let newest = day(-1);
    serve(move |req| {
        seen.lock().unwrap().push(req.url.clone());
        let (path, query) = req.url.split_once('?').unwrap_or((&req.url, ""));
        let current = query.contains(&newest.replace(':', "%3A"));
        let bucket = |ago, result| json!([{ "starting_at": day(ago), "results": [result] }]);
        let usage = |ago, n| {
            bucket(
                ago,
                json!({ "uncached_input_tokens": n, "output_tokens": 1, "model": "claude-opus-5-5", "cache_creation": null }),
            )
        };
        let page = match path.trim_start_matches("api.anthropic.com/v1/organizations/") {
            "me" => json!({ "name": "Acme" }),
            _ if !current => json!({ "data": [], "has_more": false, "next_page": null }),
            "usage_report/messages" if query.contains("page=p%2F2") => {
                json!({ "data": usage(1, 20), "has_more": false, "next_page": null })
            }
            "usage_report/messages" => {
                json!({ "data": usage(2, 10), "has_more": true, "next_page": "p/2" })
            }
            "cost_report" => {
                json!({ "data": bucket(1, json!({ "amount": "123.45", "description": "Opus" })), "has_more": false })
            }
            path => panic!("unexpected request for {path}"),
        };
        (200, page.to_string())
    });
    tokens::set_admin_key(Api::Anthropic, "sk-ant-admin-1").unwrap();
    let sync = || tokens::sync_official(&Ctx::background(), Duration::ZERO, |_| {});
    let history = || {
        serde_json::from_str::<Value>(&read(home.path(".dial/tokens/official/anthropic.json")))
            .unwrap()
    };

    assert!(sync().is_empty());
    let first = history();
    assert_eq!(
        (&first["org"], &first["cost_usd"]),
        (&json!("Acme"), &json!(1.2345))
    );
    assert_eq!(
        first["usage"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["input"].as_i64())
            .collect::<Vec<_>>(),
        [Some(10), Some(20)]
    );
    // A first sync walks back until a year without usage: 13 windows of two
    // reports, one of them in two pages.
    assert_eq!(
        std::mem::take(&mut *urls.lock().unwrap()).len(),
        1 + 13 * 2 + 1
    );

    // Later ones only cover the last days again, without counting them twice.
    assert!(sync().is_empty());
    assert_eq!(history()["usage"], first["usage"]);
    assert_eq!(urls.lock().unwrap().len(), 4);
}

#[test]
fn rejected_keys() {
    let home = home();
    home.keychain();
    serve(|_| {
        (
            401,
            json!({ "error": { "type": "authentication_error", "message": "invalid x-api-key" } })
                .to_string(),
        )
    });
    let ctx = Ctx::background();
    let error = |api| format!("{:#}", tokens::verify_key(&ctx, api, "k").unwrap_err());
    assert_eq!(error(Api::Anthropic), "Anthropic rejected the key; usage reports need an Admin key (sk-ant-admin…) from Console → Settings → Admin keys");
    assert_eq!(error(Api::OpenAi), "OpenAI rejected the key; usage reports need an Admin key from platform.openai.com → Organization → Admin keys");

    tokens::set_admin_key(Api::OpenAi, "k").unwrap();
    let errors = tokens::sync_official(&ctx, Duration::ZERO, |_| {});
    let want = "openai: the Administration API rejected the key (HTTP 401 (authentication_error): invalid x-api-key); it needs an Admin key from platform.openai.com";
    assert_eq!(
        errors.iter().map(|e| format!("{e:#}")).collect::<Vec<_>>(),
        [want]
    );
}
