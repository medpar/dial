//! A throwaway home directory for tests that go through environment-derived
//! paths. Only one exists at a time per test binary.
#![allow(dead_code)]

use dial::fsutil;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

pub struct TestHome {
    pub root: PathBuf,
    _guard: MutexGuard<'static, ()>,
}

const CLEARED: [&str; 8] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "DIAL_HOME",
    "DIAL_CODEX_DESKTOP_DATA",
    "DIAL_CLAUDE_DESKTOP_DATA",
    "DIAL_ANTIGRAVITY_DESKTOP_DATA",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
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
        let home = TestHome { root, _guard: guard };
        home.script("bin/ps", "exit 0");
        let path = std::env::var("PATH").unwrap_or_default();
        let base = path.split(':').filter(|p| !p.contains("dial-test-")).collect::<Vec<_>>().join(":");
        std::env::set_var("PATH", format!("{}:{base}", home.root.join("bin").display()));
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

    /// Installs an executable shell script.
    pub fn script(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.root.join(rel);
        fsutil::write_atomic(&p, format!("#!/bin/sh\n{body}\n").as_bytes(), 0o755).unwrap();
        p
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", p.as_ref().display()))
}
