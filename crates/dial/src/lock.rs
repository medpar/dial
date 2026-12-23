//! An advisory, process-wide file lock so concurrent dial invocations (menu
//! bar, CLI, remote sync) never interleave a switch.

use crate::fsutil::{self, PathContext};
use anyhow::{bail, Result};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// Held until dropped.
pub struct Lock(File);

impl Lock {
    /// Blocks until the lock at `path` is held or `timeout` elapses.
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Lock> {
        if let Some(dir) = path.parent() {
            fsutil::mkdir_all(dir, 0o700)?;
        }
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .at("open", path)?;
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: the descriptor is open for the duration of the call.
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Lock(f));
            }
            if Instant::now() > deadline {
                bail!("another dial process holds {}", path.display());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: the descriptor is still open.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}
