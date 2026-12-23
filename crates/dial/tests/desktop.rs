mod common;

use common::{read, TestHome};
use dial::desktop::{claude_slice as slice, codex_home};
use serde_json::{json, Value};
use std::path::Path;

fn write_desktop(dir: &Path, account: &str, marker: &str) {
    std::fs::create_dir_all(dir.join("Local Storage/leveldb")).unwrap();
    std::fs::write(dir.join("Cookies"), format!("cookies-{marker}")).unwrap();
    std::fs::write(
        dir.join("Local Storage/leveldb/000001.log"),
        format!("ls-{marker}"),
    )
    .unwrap();
    let cfg = json!({
        "darkMode": "dark",
        "lastKnownAccountUuid": account,
        "oauth:tokenCacheV2": format!("djEw{}{marker}", "x".repeat(400)),
    });
    std::fs::write(dir.join("config.json"), cfg.to_string()).unwrap();
}

#[test]
fn park_and_unpark() {
    let home = TestHome::new();
    let data = home.path("data");
    write_desktop(&data, "acct-A", "A");

    assert_eq!(slice::park(&data).unwrap().account_uuid, "acct-A");
    assert!(
        !data.join("Cookies").exists(),
        "cookies left behind after park"
    );
    assert!(!slice::account_in(&data).logged_in);
    let cfg: Value = serde_json::from_str(&read(data.join("config.json"))).unwrap();
    assert_eq!(
        cfg["darkMode"], "dark",
        "preferences stay in the app's config"
    );
    assert!(slice::account_in(&slice::home("acct-A")).logged_in);

    // Sign B in, then switch back to A: B gets parked, A restored.
    write_desktop(&data, "acct-B", "B");
    slice::park(&data).unwrap();
    slice::unpark("acct-A", &data).unwrap();
    assert_eq!(read(data.join("Cookies")), "cookies-A");
    assert_eq!(read(data.join("Local Storage/leveldb/000001.log")), "ls-A");
    let live = slice::account_in(&data);
    assert!(live.logged_in && live.account_uuid == "acct-A");
    assert!(slice::account_in(&slice::home("acct-B")).logged_in);
    assert!(
        !slice::account_in(&slice::home("acct-A")).logged_in,
        "a slice lives in exactly one place"
    );
    assert!(slice::unpark("acct-missing", &data).is_err());
}

#[test]
fn adopt_and_reconcile() {
    let _home = TestHome::new();
    // A fresh sign-in becomes the account's home.
    let dir = slice::new_signin_dir().unwrap();
    write_desktop(&dir, "acct-N", "N");
    let a = slice::adopt_signin(&dir).unwrap();
    assert_eq!(
        (a.account_uuid.as_str(), a.dir),
        ("acct-N", slice::home("acct-N"))
    );
    // Re-signing replaces the login inside an existing home.
    let dir = slice::new_signin_dir().unwrap();
    write_desktop(&dir, "acct-N", "N2");
    slice::adopt_signin(&dir).unwrap();
    assert_eq!(read(slice::home("acct-N").join("Cookies")), "cookies-N2");
    assert!(!dir.exists());
    // A window signed into a different account than its name gets fixed.
    write_desktop(&slice::home("acct-X"), "acct-Y", "Y");
    slice::reconcile_homes(|_| false);
    assert!(slice::account_in(&slice::home("acct-Y")).logged_in);
    assert!(!slice::account_in(&slice::home("acct-X")).logged_in);
    // Busy dirs are never touched.
    write_desktop(&slice::home("acct-P"), "acct-Q", "Q");
    slice::reconcile_homes(|d| d.ends_with("acct-P"));
    assert!(!slice::account_in(&slice::home("acct-Q")).logged_in);
}

#[test]
fn codex_home_shares_setup_but_not_state() {
    let home = TestHome::new();
    std::fs::create_dir_all(home.path(".codex/sessions")).unwrap();
    std::fs::create_dir_all(home.path(".codex/skills")).unwrap();
    home.write(".codex/config.toml", "model = \"x\"\n");
    let state = json!({
        "electron-saved-workspace-roots": ["/w"],
        "electron-local-remote-control-environment-id": "env_main",
        "electron-mac-push-deregistration-token": "secret",
        "thread-project-assignments": {"t1": "p"},
    })
    .to_string();
    home.write(".codex/.codex-global-state.json", &state);

    let work = codex_home::home("work");
    codex_home::prepare(&work, false).unwrap();
    let got: Value = serde_json::from_str(&read(work.join(".codex-global-state.json"))).unwrap();
    assert_eq!(got, json!({"electron-saved-workspace-roots": ["/w"]}));
    assert!(
        !work.join("sessions").is_symlink(),
        "sessions must not be shared"
    );
    assert_eq!(
        std::fs::read_link(work.join("config.toml")).unwrap(),
        home.path(".codex/config.toml")
    );

    // An old (v1) home: shared sessions link and a full copy of main's state.
    let old = codex_home::home("legacy");
    std::fs::create_dir_all(&old).unwrap();
    std::os::unix::fs::symlink(home.path(".codex/sessions"), old.join("sessions")).unwrap();
    std::fs::write(old.join(".codex-global-state.json"), &state).unwrap();
    codex_home::prepare(&old, true).unwrap();
    assert!(
        old.join("sessions").is_symlink(),
        "a busy home is not migrated"
    );
    codex_home::prepare(&old, false).unwrap();
    assert!(!old.join("sessions").is_symlink());
    assert!(!read(old.join(".codex-global-state.json")).contains("env_main"));
}
