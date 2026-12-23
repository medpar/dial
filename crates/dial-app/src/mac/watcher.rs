//! Notices logins made outside Dial within seconds: kqueue on the apps' auth
//! files (surviving atomic renames), and the modification dates of their
//! Keychain items. Dates only: that never reads a secret and never prompts.

use objc2_core_foundation::*;
use objc2_security::*;
use std::ffi::CString;
use std::time::{Duration, Instant};

const KEYCHAIN: [(&str, Option<&str>); 3] = [
    ("Claude Code-credentials", None),
    ("gemini", Some("antigravity-unified")),
    ("gemini", Some("antigravity")),
];
const POLL: Duration = Duration::from_secs(5);
/// Files that don't exist yet.
const RETRY: Duration = Duration::from_secs(30);

struct File {
    path: CString,
    fd: i32,
    /// When to open it again.
    again: Option<Instant>,
}

impl File {
    fn arm(&mut self, queue: i32, index: usize) {
        self.close();
        let fd = unsafe { libc::open(self.path.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            self.again = Some(Instant::now() + RETRY);
            return;
        }
        let mut e: libc::kevent = unsafe { std::mem::zeroed() };
        e.ident = fd as usize;
        e.filter = libc::EVFILT_VNODE;
        e.flags = libc::EV_ADD | libc::EV_CLEAR;
        e.fflags = libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_RENAME | libc::NOTE_DELETE;
        e.udata = index as *mut _;
        unsafe { libc::kevent(queue, &e, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        self.fd = fd;
        self.again = None;
    }

    /// Closing a file also takes it off the queue.
    fn close(&mut self) {
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
    }
}

/// Runs `changed` on the main thread once things have been quiet for
/// `settle` after a change.
pub fn watch(paths: Vec<String>, settle: Duration, changed: impl Fn() + Send + Sync + 'static) {
    let changed = std::sync::Arc::new(changed);
    std::thread::spawn(move || {
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
        run(paths, settle, &|| {
            let f = changed.clone();
            crate::rt::on_main(move || f());
        });
    });
}

fn run(paths: Vec<String>, settle: Duration, changed: &dyn Fn()) {
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return;
    }
    let mut files: Vec<File> = paths
        .into_iter()
        .filter_map(|p| CString::new(p).ok())
        .map(|path| File {
            path,
            fd: -1,
            again: None,
        })
        .collect();
    for (i, f) in files.iter_mut().enumerate() {
        f.arm(queue, i);
    }
    let mut dates = keychain_dates();
    let mut poll = Instant::now() + POLL;
    let mut fire: Option<Instant> = None;
    loop {
        let next = files
            .iter()
            .filter_map(|f| f.again)
            .chain(fire)
            .fold(poll, Instant::min);
        let wait = next.saturating_duration_since(Instant::now());
        let wait = libc::timespec {
            tv_sec: wait.as_secs() as _,
            tv_nsec: wait.subsec_nanos() as _,
        };
        let mut e: libc::kevent = unsafe { std::mem::zeroed() };
        let n = unsafe { libc::kevent(queue, std::ptr::null(), 0, &mut e, 1, &wait) };
        let now = Instant::now();
        if n > 0 {
            if e.fflags & (libc::NOTE_RENAME | libc::NOTE_DELETE) != 0 {
                if let Some(f) = files.get_mut(e.udata as usize) {
                    // The new file may not be there yet.
                    f.again = Some(now + Duration::from_millis(300));
                }
            }
            fire = Some(now + settle);
        } else if n < 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        for (i, f) in files.iter_mut().enumerate() {
            if f.again.is_some_and(|t| t <= now) {
                f.arm(queue, i);
            }
        }
        if now >= poll {
            let seen = keychain_dates();
            if seen != dates {
                dates = seen;
                fire = Some(now + settle);
            }
            poll = now + POLL;
        }
        if fire.is_some_and(|t| t <= now) {
            fire = None;
            changed();
        }
    }
}

fn keychain_dates() -> [Option<f64>; 3] {
    KEYCHAIN.map(|(service, account)| modified(service, account))
}

fn modified(service: &str, account: Option<&str>) -> Option<f64> {
    let yes = CFBoolean::new(true);
    let service = CFString::from_str(service);
    let account = account.map(CFString::from_str);
    unsafe {
        let mut keys: Vec<&CFType> = vec![
            kSecClass,
            kSecAttrService,
            kSecReturnAttributes,
            kSecMatchLimit,
        ];
        let mut values: Vec<&CFType> =
            vec![kSecClassGenericPassword, &service, yes, kSecMatchLimitOne];
        if let Some(a) = &account {
            keys.push(kSecAttrAccount);
            values.push(a);
        }
        let query = CFDictionary::from_slices(&keys, &values);
        let mut out: *const CFType = std::ptr::null();
        if SecItemCopyMatching(query.as_opaque(), &mut out) != errSecSuccess {
            return None;
        }
        let found = CFRetained::from_raw(std::ptr::NonNull::new(out.cast_mut())?);
        let found = found.downcast::<CFDictionary>().ok()?;
        let key: *const CFString = kSecAttrModificationDate;
        let date = found.value(key.cast()).cast::<CFType>().as_ref()?;
        Some(date.downcast_ref::<CFDate>()?.absolute_time())
    }
}
