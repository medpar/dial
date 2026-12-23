//! Cancellation and deadlines for long-running operations.

use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Ctx {
    cancel: Option<Arc<AtomicBool>>,
    signals: bool,
    deadline: Option<Instant>,
}

static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

impl Ctx {
    /// Never cancelled, no deadline.
    pub fn background() -> Ctx {
        Ctx::default()
    }

    /// Cancelled by the first SIGINT or SIGTERM.
    pub fn with_signals() -> Ctx {
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            libc::signal(libc::SIGINT, handler);
            libc::signal(libc::SIGTERM, handler);
        }
        Ctx {
            signals: true,
            ..Ctx::default()
        }
    }

    /// Cancelled when the returned flag is set.
    pub fn with_cancel(&self) -> (Ctx, Arc<AtomicBool>) {
        let flag = self.cancel.clone().unwrap_or_default();
        (
            Ctx {
                cancel: Some(flag.clone()),
                ..self.clone()
            },
            flag,
        )
    }

    pub fn with_timeout(&self, d: Duration) -> Ctx {
        let at = Instant::now() + d;
        let deadline = Some(self.deadline.map_or(at, |cur| cur.min(at)));
        Ctx {
            deadline,
            ..self.clone()
        }
    }

    pub fn cancelled(&self) -> bool {
        (self.signals && SIGNALLED.load(Ordering::SeqCst))
            || self
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::SeqCst))
    }

    pub fn timed_out(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    pub fn done(&self) -> bool {
        self.cancelled() || self.timed_out()
    }

    pub fn can_cancel(&self) -> bool {
        self.signals || self.cancel.is_some()
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    pub fn check(&self) -> Result<()> {
        if self.cancelled() {
            bail!("context canceled");
        }
        if self.timed_out() {
            bail!("context deadline exceeded");
        }
        Ok(())
    }

    /// Sleeps for `d`, waking early when cancelled. Returns false if cancelled.
    pub fn sleep(&self, d: Duration) -> bool {
        let end = Instant::now() + d;
        loop {
            if self.done() {
                return false;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}
