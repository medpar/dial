//! A throwaway home directory for tests that go through environment-derived
//! paths. Only one exists at a time per test binary.
#![allow(dead_code)]

use dial::fsutil;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

pub struct TestHome {
    pub root: PathBuf,
    _guard: MutexGuard<'static, ()>,
}

const KEYCHAIN: &str = "Library/Keychains/login.keychain-db";

fn security() -> Command {
    Command::new("/usr/bin/security")
}

const CLEARED: [&str; 9] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "DIAL_HOME",
    "DIAL_CODEX_DESKTOP_DATA",
    "DIAL_CLAUDE_DESKTOP_DATA",
    "DIAL_ANTIGRAVITY_DESKTOP_DATA",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "DIAL_TEST_ENDPOINT",
];

impl TestHome {
    pub fn new() -> TestHome {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let root = fsutil::mkdir_temp(&std::env::temp_dir(), "dial-test-").unwrap();
        for k in CLEARED {
            std::env::remove_var(k);
        }
        std::env::set_var("HOME", &root);
        std::env::set_var("DIAL_CLAUDE_STORE", "file");
        std::env::set_var("DIAL_AGY_STORE", "file");
        // A `ps` that lists nothing, so CLIs running on this machine never
        // influence a test.
        let home = TestHome {
            root,
            _guard: guard,
        };
        home.script("bin/ps", "exit 0");
        let path = std::env::var("PATH").unwrap_or_default();
        let base = path
            .split(':')
            .filter(|p| !p.contains("dial-test-"))
            .collect::<Vec<_>>()
            .join(":");
        std::env::set_var(
            "PATH",
            format!("{}:{base}", home.root.join("bin").display()),
        );
        home
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    pub fn write(&self, rel: &str, data: &str) -> PathBuf {
        let p = self.root.join(rel);
        fsutil::write_atomic(&p, data.as_bytes(), 0o600).unwrap();
        p
    }

    /// Gives this home a login keychain of its own on a Mac, for tests that
    /// save secrets. `security` finds it through HOME.
    pub fn keychain(&self) {
        if !cfg!(target_os = "macos") {
            return;
        }
        for dir in ["Library/Keychains", "Library/Preferences"] {
            std::fs::create_dir_all(self.path(dir)).unwrap();
        }
        let file = self.path(KEYCHAIN);
        for args in [
            &["create-keychain", "-p", "test"][..],
            &["list-keychains", "-d", "user", "-s"],
            &["default-keychain", "-d", "user", "-s"],
            &["unlock-keychain", "-p", "test"],
            &["set-keychain-settings"],
        ] {
            let done = security().args(args).arg(&file).output().unwrap();
            let why = String::from_utf8_lossy(&done.stderr);
            assert!(done.status.success(), "security {args:?}: {why}");
        }
    }

    /// Installs an executable shell script.
    pub fn script(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.root.join(rel);
        fsutil::write_atomic(&p, format!("#!/bin/sh\n{body}\n").as_bytes(), 0o755).unwrap();
        p
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let keychain = self.path(KEYCHAIN);
        if keychain.exists() {
            let _ = security().arg("delete-keychain").arg(keychain).output();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", p.as_ref().display()))
}

/// A request a test server received.
pub struct Request {
    /// Host and path, e.g. "auth.openai.com/oauth/token".
    pub url: String,
    /// The bearer token.
    pub token: String,
    pub body: Value,
}

/// Answers every request dial makes with `handler`'s (status, body) for as
/// long as the test runs.
pub fn serve(mut handler: impl FnMut(Request) -> (u16, String) + Send + 'static) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::env::set_var("DIAL_TEST_ENDPOINT", format!("http://{addr}"));
    std::env::set_var("NO_PROXY", "127.0.0.1");
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = BufReader::new(conn.unwrap());
            let mut line = String::new();
            conn.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or("/");
            let mut req = Request {
                url: path[1..].into(),
                token: String::new(),
                body: Value::Null,
            };
            let mut length = 0;
            loop {
                let mut header = String::new();
                conn.read_line(&mut header).unwrap();
                let Some((name, value)) = header.trim().split_once(": ") else {
                    break;
                };
                match name.to_lowercase().as_str() {
                    "authorization" => req.token = value.trim_start_matches("Bearer ").into(),
                    "content-length" => length = value.parse().unwrap(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            conn.read_exact(&mut body).unwrap();
            req.body = serde_json::from_slice(&body).unwrap_or_default();
            let (status, text) = handler(req);
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                text.len()
            );
            conn.get_mut().write_all((head + &text).as_bytes()).unwrap();
        }
    });
}
