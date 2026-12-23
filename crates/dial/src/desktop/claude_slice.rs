//! A Claude Desktop login is a "slice" of its user-data dir: the cookie and
//! web-storage databases plus three keys in config.json (the encrypted OAuth
//! token caches and lastKnownAccountUuid). Everything else (settings, MCP
//! config, sessions keyed by account) stays put.
//!
//! Each account's slice lives in exactly one place, so no two copies of its
//! rotating tokens ever diverge: either in the app's user-data dir (live) or in
//! `~/.dial/desktop/claude/<accountUuid>/` (parked). A parked dir is laid out
//! like a user-data dir, so it doubles as the --user-data-dir of a side-by-side
//! instance for that account.

use crate::fsutil::{self, PathContext};
use crate::gojson::{self, RawMap};
use crate::{paths, time::Time};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SLICE_ITEMS: [&str; 9] = [
    "Cookies",
    "Cookies-journal",
    "DIPS",
    "DIPS-wal",
    "fcache",
    "Local Storage",
    "Session Storage",
    "IndexedDB",
    "Network Persistent State",
];

const TOKEN_KEYS: [&str; 2] = ["oauth:tokenCacheV2", "oauth:tokenCache"];
const AUTH_KEYS: [&str; 3] = [TOKEN_KEYS[0], TOKEN_KEYS[1], "lastKnownAccountUuid"];

/// Settings copied into a fresh instance dir so it looks like the main app.
const SHARED_FILES: [&str; 3] = [
    "claude_desktop_config.json",
    "ssh_configs.json",
    "extensions-installations.json",
];

/// The root of parked Claude Desktop accounts.
pub fn homes() -> PathBuf {
    paths::dial_home().join("desktop/claude")
}

/// The parked dir (and instance user-data dir) of an account.
pub fn home(account_uuid: &str) -> PathBuf {
    homes().join(account_uuid)
}

/// A login found in a user-data dir.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DesktopAccount {
    pub account_uuid: String,
    pub logged_in: bool,
    pub dir: PathBuf,
}

fn read_config(dir: &Path) -> Result<RawMap> {
    fsutil::read_json_map(&dir.join("config.json"))
}

fn write_config(dir: &Path, m: &RawMap) -> Result<()> {
    fsutil::write_json(&dir.join("config.json"), m, 0o600)
}

/// The Claude Desktop login stored in `dir`.
pub fn account_in(dir: &Path) -> DesktopAccount {
    let m = read_config(dir).unwrap_or_default();
    let account_uuid = gojson::str_field(&m, "lastKnownAccountUuid");
    // An encrypted "{}" token cache is ~30 base64 chars; a real one is >400.
    let has_tokens = TOKEN_KEYS
        .iter()
        .any(|k| gojson::str_field(&m, k).len() > 120);
    DesktopAccount {
        logged_in: !account_uuid.is_empty() && has_tokens,
        account_uuid,
        dir: dir.into(),
    }
}

/// Account homes under ~/.dial/desktop/claude, as (name, path).
fn home_dirs() -> Vec<(String, PathBuf)> {
    fsutil::read_dir(&homes())
        .into_iter()
        .filter(|e| e.is_dir && !e.name.starts_with('.'))
        .map(|e| (e.name, e.path))
        .collect()
}

/// Accounts parked under ~/.dial/desktop/claude.
pub fn parked() -> Vec<DesktopAccount> {
    let mut out: Vec<DesktopAccount> = home_dirs()
        .into_iter()
        .map(|(name, path)| {
            let mut a = account_in(&path);
            if a.account_uuid.is_empty() {
                a.account_uuid = name;
            }
            a
        })
        .collect();
    out.sort_by(|a, b| a.account_uuid.cmp(&b.account_uuid));
    out
}

fn move_path(src: &Path, dst: &Path) -> Result<()> {
    match std::fs::rename(src, dst) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {
            copy_tree(src, dst)?;
            fsutil::remove_all(src)
        }
        r => r.at("rename", src),
    }
}

fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    let kind = std::fs::symlink_metadata(src).at("lstat", src)?.file_type();
    if kind.is_dir() {
        fsutil::mkdir_all(dst, 0o700)?;
        for e in fsutil::try_read_dir(src).at("open", src)? {
            copy_tree(&e.path, &dst.join(&e.name))?;
        }
        Ok(())
    } else if kind.is_symlink() {
        let link = std::fs::read_link(src).at("readlink", src)?;
        std::os::unix::fs::symlink(link, dst).at("symlink", dst)
    } else {
        fsutil::copy_file(src, dst, 0o600)
    }
}

/// Moves slice items and auth keys from `src` to `dst`. Items already in `dst`
/// are moved into `trash` first so nothing is overwritten blindly.
fn move_slice(src: &Path, dst: &Path, trash: &Path) -> Result<()> {
    fsutil::mkdir_all(dst, 0o700)?;
    for item in SLICE_ITEMS {
        let from = src.join(item);
        if !fsutil::lexists(&from) {
            continue;
        }
        let to = dst.join(item);
        if fsutil::lexists(&to) {
            fsutil::mkdir_all(trash, 0o700)?;
            move_path(&to, &trash.join(item))?;
        }
        move_path(&from, &to).with_context(|| format!("move {item}"))?;
    }
    let mut sm = read_config(src)?;
    let mut dm = read_config(dst)?;
    for k in AUTH_KEYS {
        match sm.remove(k) {
            Some(v) => dm.insert(k.into(), v),
            None => dm.remove(k),
        };
    }
    write_config(dst, &dm)?;
    write_config(src, &sm)
}

fn new_trash() -> PathBuf {
    let now = Time::now().utc();
    let stamp = now.inner().format("%Y%m%d-%H%M%S%.3f").to_string();
    homes().join(".trash").join(stamp)
}

/// Moves the login in `data_dir` to its parked home and returns it. The app
/// using `data_dir` must not be running.
pub fn park(data_dir: &Path) -> Result<DesktopAccount> {
    let mut cur = account_in(data_dir);
    if cur.account_uuid.is_empty() {
        // No identifiable login: clear stray slice items into trash.
        let trash = new_trash();
        for item in SLICE_ITEMS {
            let p = data_dir.join(item);
            if fsutil::lexists(&p) {
                let _ = fsutil::mkdir_all(&trash, 0o700);
                let _ = move_path(&p, &trash.join(item));
            }
        }
        return Ok(cur);
    }
    let home = home(&cur.account_uuid);
    move_slice(data_dir, &home, &new_trash())?;
    seed_settings(data_dir, &home);
    cur.dir = home;
    Ok(cur)
}

/// Moves an account's parked login into `data_dir`. The app using `data_dir`
/// must not be running, and `data_dir` should have been parked first.
pub fn unpark(account_uuid: &str, data_dir: &Path) -> Result<()> {
    let home = home(account_uuid);
    if !account_in(&home).logged_in {
        bail!("no saved Claude Desktop login for account {account_uuid}");
    }
    move_slice(&home, data_dir, &new_trash())
}

/// Copies app-wide settings (MCP config, preferences) into an instance dir
/// once.
pub fn seed_settings(from: &Path, to: &Path) {
    for f in SHARED_FILES {
        let (src, dst) = (from.join(f), to.join(f));
        if !dst.exists() && src.exists() {
            let _ = fsutil::copy_file(&src, &dst, 0o600);
        }
    }
    // Carry over non-auth preferences (theme, locale…) on first use.
    let (Ok(fm), Ok(mut tm)) = (read_config(from), read_config(to)) else {
        return;
    };
    let before = tm.len();
    for (k, v) in fm {
        if !AUTH_KEYS.contains(&k.as_str()) && !k.starts_with("updater") {
            tm.entry(k).or_insert(v);
        }
    }
    if tm.len() != before {
        let _ = write_config(to, &tm);
    }
}

/// Removes trash older than a week.
pub fn clean_trash() {
    for e in fsutil::read_dir(&homes().join(".trash")) {
        if fsutil::age_secs(&e.path).is_some_and(|a| a > 7.0 * 86400.0) {
            let _ = fsutil::remove_all(&e.path);
        }
    }
}

const SIGNIN_PREFIX: &str = ".signin-";

/// Creates an empty user-data dir for signing in a new account.
pub fn new_signin_dir() -> Result<PathBuf> {
    fsutil::mkdir_all(&homes(), 0o700)?;
    fsutil::mkdir_temp(&homes(), SIGNIN_PREFIX)
}

/// Turns a finished sign-in dir into that account's home. A home that already
/// exists gets the fresh login; the old one goes to trash.
pub fn adopt_signin(dir: &Path) -> Result<DesktopAccount> {
    let mut acct = account_in(dir);
    if !acct.logged_in {
        bail!("no sign-in found");
    }
    let home = home(&acct.account_uuid);
    acct.dir = home.clone();
    if !home.exists() {
        std::fs::rename(dir, &home).at("rename", dir)?;
        return Ok(acct);
    }
    let trash = new_trash();
    move_slice(dir, &home, &trash)?;
    let _ = fsutil::mkdir_all(&trash, 0o700);
    let _ = move_path(dir, &trash.join("signin"));
    Ok(acct)
}

/// Makes every idle home hold the account it is named after. Someone may have
/// signed a different account into a window; its login is moved under the right
/// name so lookups by account stay correct. `busy` holds dirs of running
/// instances, which are never touched.
pub fn reconcile_homes(busy: impl Fn(&Path) -> bool) {
    for (name, dir) in home_dirs() {
        let acct = account_in(&dir);
        if !acct.logged_in || acct.account_uuid == name || busy(&dir) {
            continue;
        }
        let target = home(&acct.account_uuid);
        if busy(&target) || account_in(&target).logged_in {
            continue; // the right home already holds a login; leave both alone
        }
        let _ = move_slice(&dir, &target, &new_trash());
        seed_settings(&dir, &target);
    }
}

/// Removes sign-in dirs abandoned more than a day ago.
pub fn remove_stale_signins(busy: impl Fn(&Path) -> bool) {
    for e in fsutil::read_dir(&homes()) {
        let stale = e.is_dir
            && e.name.starts_with(SIGNIN_PREFIX)
            && fsutil::age_secs(&e.path).is_some_and(|a| a > 86400.0);
        if stale && !busy(&e.path) {
            let _ = fsutil::remove_all(&e.path);
        }
    }
}
