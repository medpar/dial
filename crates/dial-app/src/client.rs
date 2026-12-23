//! Runs the bundled `dial` CLI. All account, vault and server logic lives
//! there, so the window and the command line always agree on state.

use crate::model::*;
use crate::rt;
use serde::de::DeserializeOwned;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Why a dial command failed, worded for the person using the app.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure(pub String);

pub type Reply<T> = Result<T, Failure>;

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

fn executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn binary() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        // …/Dial.app/Contents/MacOS/Dial → …/Dial.app/Contents/Helpers/dial
        let bundled = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .ok()
            .and_then(|p| Some(p.parent()?.parent()?.join("Helpers/dial")));
        bundled
            .into_iter()
            .chain([
                PathBuf::from(home()).join(".local/bin/dial"),
                "/opt/homebrew/bin/dial".into(),
                "/usr/local/bin/dial".into(),
            ])
            .find(|p| executable(p))
            .unwrap_or_else(|| "/usr/local/bin/dial".into())
    })
}

fn command(args: &[String]) -> Command {
    let mut c = Command::new(binary());
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    c.args(args)
        .env("NO_COLOR", "1")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env(
            "PATH",
            format!(
                "{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{path}",
                home()
            ),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// How urgently someone waits for the reply.
#[derive(Clone, Copy, PartialEq)]
pub enum Urgency {
    Now,
    /// Throttled, on efficiency cores, for work nobody is waiting on.
    Background,
}

pub struct Run {
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    urgency: Urgency,
}

pub fn run<S: Into<String>>(args: impl IntoIterator<Item = S>) -> Run {
    Run {
        args: args.into_iter().map(Into::into).collect(),
        stdin: None,
        timeout: Duration::from_secs(90),
        urgency: Urgency::Now,
    }
}

impl Run {
    pub fn timeout(mut self, secs: u64) -> Run {
        self.timeout = Duration::from_secs(secs);
        self
    }

    /// Secrets go through a pipe, never the argument list.
    pub fn stdin(mut self, data: Vec<u8>) -> Run {
        self.stdin = Some(data);
        self
    }

    pub fn background(mut self) -> Run {
        self.urgency = Urgency::Background;
        self
    }

    /// What dial printed.
    pub async fn output(self) -> Reply<Vec<u8>> {
        rt::blocking(move || self.wait()).await
    }

    /// What dial printed, read as JSON.
    pub async fn json<T: DeserializeOwned>(self) -> Reply<T> {
        let data = self.output().await?;
        serde_json::from_slice(&data).map_err(|e| {
            let preview = String::from_utf8_lossy(&data[..data.len().min(200)]).into_owned();
            Failure(format!("Unexpected reply from dial: {e} ({preview})"))
        })
    }

    fn wait(self) -> Reply<Vec<u8>> {
        let mut c = command(&self.args);
        c.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        if self.urgency == Urgency::Background {
            throttle(&mut c);
        }
        let mut child = c
            .spawn()
            .map_err(|e| Failure(format!("Cannot run dial: {e}")))?;
        if let (Some(data), Some(mut pipe)) = (self.stdin, child.stdin.take()) {
            let _ = pipe.write_all(&data);
        }
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let errors = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = stderr.read_to_end(&mut b);
            b
        });
        let pid = child.id() as i32;
        let (done, expired) = std::sync::mpsc::channel::<()>();
        let timeout = self.timeout;
        let watchdog = std::thread::spawn(move || {
            if expired.recv_timeout(timeout) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // Not reaped yet: `done` closes only after the output ends.
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        });
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        drop(done);
        let _ = watchdog.join();
        let status = child
            .wait()
            .map_err(|e| Failure(format!("Cannot run dial: {e}")))?;
        let errors = errors.join().unwrap_or_default();
        if !status.success() && out.is_empty() {
            let msg = String::from_utf8_lossy(&errors)
                .replace("error: ", "")
                .trim()
                .to_string();
            return Err(Failure(if msg.is_empty() {
                format!("dial exited with {}", exit_code(status))
            } else {
                msg
            }));
        }
        Ok(out)
    }
}

fn exit_code(s: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    s.code().or(s.signal()).unwrap_or(1)
}

fn throttle(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            #[cfg(target_os = "macos")]
            libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG);
            #[cfg(not(target_os = "macos"))]
            libc::nice(10);
            Ok(())
        });
    }
}

/// A running `--stream-json` command: sign-in, server setup, install.
#[derive(Clone)]
pub struct Stream(Arc<Mutex<Live>>);

struct Live {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    cancelled: bool,
}

impl Stream {
    pub fn send_line(&self, text: &str) {
        let mut live = self.0.lock().unwrap();
        if live.cancelled {
            return;
        }
        if let Some(pipe) = live.stdin.as_mut() {
            let _ = pipe.write_all(format!("{text}\n").as_bytes());
        }
    }

    pub fn cancel(&self) {
        let mut live = self.0.lock().unwrap();
        if live.cancelled {
            return;
        }
        live.cancelled = true;
        signal(&live, libc::SIGTERM);
        drop(live);
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            signal(&this.0.lock().unwrap(), libc::SIGKILL);
        });
    }
}

/// The child is taken out before it is reaped, so its pid is never stale here.
fn signal(live: &Live, sig: i32) {
    if let Some(c) = &live.child {
        unsafe { libc::kill(c.id() as i32, sig) };
    }
}

/// Starts `dial <args> --stream-json`; each event, then the exit status and
/// whether it was cancelled, arrive on the main thread.
pub fn stream<S: Into<String>>(
    args: impl IntoIterator<Item = S>,
    on_event: impl Fn(StreamEvent) + 'static,
    on_exit: impl FnOnce(i32, bool) + 'static,
) -> Option<Stream> {
    let mut args: Vec<String> = args.into_iter().map(Into::into).collect();
    args.push("--stream-json".into());
    let mut child = match command(&args).stdin(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            on_event(StreamEvent {
                event: "done".into(),
                ok: Some(false),
                error: Some(format!("Cannot start dial: {e}")),
                ..Default::default()
            });
            on_exit(1, false);
            return None;
        }
    };
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let stdin = child.stdin.take();
    let live = Arc::new(Mutex::new(Live {
        child: Some(child),
        stdin,
        cancelled: false,
    }));
    let handle = Stream(live.clone());

    // The callbacks stay on the main thread; the reader only posts to them.
    let key = register(Rc::new(on_event), Box::new(on_exit));
    std::thread::spawn(move || {
        let log = |text: String| StreamEvent {
            event: "log".into(),
            text: Some(text),
            ..Default::default()
        };
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            match serde_json::from_slice::<StreamEvent>(&line) {
                Ok(ev) => rt::on_main(move || deliver(key, ev)),
                Err(_) => {
                    let text = String::from_utf8_lossy(&line).trim().to_string();
                    if !text.is_empty() {
                        rt::on_main(move || deliver(key, log(text)));
                    }
                }
            }
        }
        let mut errors = Vec::new();
        let _ = stderr.read_to_end(&mut errors);
        let errors = String::from_utf8_lossy(&errors).trim().to_string();
        if !errors.is_empty() {
            rt::on_main(move || deliver(key, log(errors)));
        }
        // Output has ended, so this returns as soon as the process is gone.
        let code = loop {
            let mut l = live.lock().unwrap();
            let Some(c) = l.child.as_mut() else { break 1 };
            match c.try_wait() {
                Ok(Some(s)) => {
                    l.child = None;
                    break exit_code(s);
                }
                Ok(None) => {
                    drop(l);
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break 1,
            }
        };
        let cancelled = live.lock().unwrap().cancelled;
        rt::on_main(move || finish(key, code, cancelled));
    });
    Some(handle)
}

type OnEvent = Rc<dyn Fn(StreamEvent)>;
type OnExit = Box<dyn FnOnce(i32, bool)>;

thread_local! {
    static STREAMS: std::cell::RefCell<std::collections::HashMap<u64, (OnEvent, OnExit)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static STREAM_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn register(ev: OnEvent, exit: OnExit) -> u64 {
    let id = STREAM_ID.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    STREAMS.with(|s| s.borrow_mut().insert(id, (ev, exit)));
    id
}

fn deliver(id: u64, ev: StreamEvent) {
    let f = STREAMS.with(|s| s.borrow().get(&id).map(|e| e.0.clone()));
    if let Some(f) = f {
        f(ev);
    }
}

fn finish(id: u64, code: i32, cancelled: bool) {
    if let Some((_, exit)) = STREAMS.with(|s| s.borrow_mut().remove(&id)) {
        exit(code, cancelled);
    }
}
