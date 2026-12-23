//! Structured NDJSON progress events for the macOS app, and interactive
//! login/install subprocesses in their own process group with clean
//! cancellation, URL/device-code extraction, partial-prompt flushing, and
//! stdin routing (including local OAuth loopback callback delivery).

use crate::ctx::Ctx;
use crate::exec::{self, ExecError};
use crate::gojson::{self, is_false, Raw};
use crate::httpx;
use crate::paths;
use anyhow::{anyhow, Result};
use regex_lite::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use url::Url;

/// One line of NDJSON emitted when --stream-json is active.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Event {
    /// status | url | code | prompt | log | done
    pub event: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "is_false")]
    pub secret: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Raw>,
}

type Sink = Box<dyn FnMut(Event) + Send>;

/// Receives progress events during a long-running operation. The default
/// emitter discards them.
#[derive(Clone, Default)]
pub struct Emitter(Option<Arc<Mutex<Sink>>>);

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Emitter {
    pub fn none() -> Emitter {
        Emitter(None)
    }

    pub fn new(f: impl FnMut(Event) + Send + 'static) -> Emitter {
        Emitter(Some(Arc::new(Mutex::new(Box::new(f)))))
    }

    /// One JSON object per line on stdout.
    pub fn stdout() -> Emitter {
        Emitter::new(|ev| {
            if let Ok(line) = gojson::to_compact(&ev) {
                crate::ui::write_out(&(line + "\n"));
            }
        })
    }

    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }

    pub fn emit(&self, ev: Event) {
        if let Some(sink) = &self.0 {
            locked(sink)(ev);
        }
    }

    pub fn status(&self, msg: &str) {
        self.emit(Event {
            event: "status",
            message: msg.into(),
            ..Event::default()
        });
    }
    pub fn status_with(&self, msg: &str, data: Option<Raw>) {
        self.emit(Event {
            event: "status",
            message: msg.into(),
            data,
            ..Event::default()
        });
    }
    pub fn url(&self, u: &str) {
        self.emit(Event {
            event: "url",
            url: u.into(),
            ..Event::default()
        });
    }
    pub fn code(&self, c: &str) {
        self.emit(Event {
            event: "code",
            code: c.into(),
            ..Event::default()
        });
    }
    pub fn prompt(&self, text: &str, secret: bool) {
        self.emit(Event {
            event: "prompt",
            text: text.into(),
            secret,
            ..Event::default()
        });
    }
    pub fn log(&self, text: &str) {
        self.emit(Event {
            event: "log",
            text: text.into(),
            ..Event::default()
        });
    }
    pub fn done_ok(&self, msg: &str, data: Option<Raw>) {
        self.emit(Event {
            event: "done",
            ok: true,
            message: msg.into(),
            data,
            ..Event::default()
        });
    }
    pub fn done_err(&self, err: &str) {
        self.emit(Event {
            event: "done",
            error: err.into(),
            ..Event::default()
        });
    }
}

struct Patterns {
    ansi: Regex,
    url: Regex,
    code: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        ansi: Regex::new(
            r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]",
        )
        .expect("ansi pattern"),
        url: Regex::new(r#"https?://[^\s"'<>)\]]+"#).expect("url pattern"),
        code: Regex::new(r"\b[A-Z0-9]{4,5}-[A-Z0-9]{4,5}\b").expect("code pattern"),
    })
}

/// Removes terminal escape sequences.
pub fn strip_ansi(s: &str) -> String {
    patterns().ansi.replace_all(s, "").into_owned()
}

/// A subprocess whose output is streamed.
#[derive(Default)]
pub struct RunOptions {
    pub path: PathBuf,
    pub args: Vec<OsString>,
    /// The complete environment; inherited when `None`.
    pub env: Option<Vec<(OsString, OsString)>>,
    pub dir: Option<PathBuf>,
    /// Wrap in `script -q /dev/null` on macOS so CLIs flush and prompt.
    pub use_pty: bool,
    /// Without an emitter, attach directly to the terminal.
    pub interactive: bool,
    pub emitter: Emitter,
    /// Input lines; the process's stdin when `None`.
    pub stdin: Option<Box<dyn Read + Send>>,
}

#[derive(Default)]
struct OauthState {
    /// Loopback redirect_uri extracted from the emitted OAuth URL, if any.
    redirect_uri: String,
    state_param: String,
    saw_stdin_ask: bool,
    is_claude_url: bool,
    last_err_line: String,
    submitted: Vec<(String, Instant)>,
}

const STDIN_ASKS: [&str; 6] = [
    "paste code",
    "enter code",
    "authorization code",
    "password",
    "passphrase",
    "if prompted",
];
const FAILURE_WORDS: [&str; 7] = [
    "couldn't",
    "could not",
    "failed",
    "error:",
    "invalid",
    "expired",
    "denied",
];

fn contains_any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

fn query(u: &Url, key: &str) -> String {
    u.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

impl OauthState {
    fn record_submitted(&mut self, raw: &str) {
        let s = raw.trim();
        if s.len() < 3 {
            return;
        }
        self.submitted.push((s.to_string(), Instant::now()));
        if self.submitted.len() > 8 {
            self.submitted.remove(0);
        }
    }

    fn contains_submitted(&self, line: &str) -> bool {
        self.submitted
            .iter()
            .any(|(v, at)| at.elapsed() <= Duration::from_secs(10) && line.contains(v.as_str()))
    }

    fn observe_url(&mut self, raw: &str) {
        let Ok(u) = Url::parse(raw) else { return };
        let host = u.host_str().unwrap_or_default().to_lowercase();
        if contains_any(&host, &["claude.ai", "claude.com", "anthropic.com"]) {
            self.is_claude_url = true;
        }
        let redirect = query(&u, "redirect_uri");
        if is_loopback_url(&redirect) {
            self.redirect_uri = redirect;
        }
        let state = query(&u, "state");
        if !state.is_empty() {
            self.state_param = state;
        }
    }

    fn observe_line(&mut self, clean: &str) {
        let low = clean.to_lowercase();
        if contains_any(&low, &STDIN_ASKS) {
            self.saw_stdin_ask = true;
        }
        if contains_any(&low, &FAILURE_WORDS) {
            self.last_err_line = clean.to_string();
        }
    }
}

fn is_loopback_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw.trim()) else {
        return false;
    };
    matches!(u.scheme(), "http" | "https")
        && matches!(
            u.host_str().unwrap_or_default().to_lowercase().as_str(),
            "localhost" | "127.0.0.1" | "::1" | "[::1]"
        )
}

/// State shared by the output readers, the stdin router and the watchdog of
/// one running subprocess.
struct Session {
    ctx: Ctx,
    emitter: Emitter,
    done: AtomicBool,
    state: Mutex<OauthState>,
    seen: Mutex<HashSet<String>>,
    child_stdin: Mutex<Option<ChildStdin>>,
}

impl Session {
    fn over(&self) -> bool {
        self.done.load(Ordering::SeqCst) || self.ctx.done()
    }

    fn write_stdin(&self, s: &str) {
        if let Some(pipe) = locked(&self.child_stdin).as_mut() {
            let _ = pipe.write_all(s.as_bytes()).and_then(|()| pipe.flush());
        }
    }

    fn first_sight(&self, what: &str) -> bool {
        locked(&self.seen).insert(what.to_string())
    }

    fn handle_line(&self, raw: &str) {
        let clean = strip_ansi(raw);
        let clean = clean.trim();
        if clean.is_empty() {
            return;
        }
        {
            // Never echo back recently submitted codes, callback URLs, or
            // passwords.
            let mut st = locked(&self.state);
            if st.contains_submitted(clean) {
                return;
            }
            st.observe_line(clean);
        }
        self.emitter.log(clean);
        for m in patterns().url.find_iter(clean) {
            let u = m.as_str().trim_end_matches(['.', ',', ';', ':']);
            if is_loopback_url(u) {
                continue;
            }
            locked(&self.state).observe_url(u);
            if self.first_sight(u) {
                self.emitter.url(u);
            }
        }
        let low = clean.to_lowercase();
        if let Some(m) = patterns().code.find(clean) {
            if (low.contains("code") || clean.len() <= 24) && self.first_sight(m.as_str()) {
                self.emitter.code(m.as_str());
            }
        }
        if contains_any(&low, &["password", "passphrase"]) {
            self.emitter.prompt(clean, true);
        } else if contains_any(&low, &["paste code", "authorization code", "enter code"]) {
            self.emitter.prompt(clean, false);
        }
    }

    /// Routes one input line (from the app's Paste/Submit or piped stdin).
    fn handle_input(self: &Arc<Self>, raw: &str) {
        if self.over() {
            return;
        }
        let raw = raw.trim_end_matches(['\r', '\n']);
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        locked(&self.state).record_submitted(trimmed);
        if !self.try_deliver_oauth(trimmed) {
            // Default: verbatim (auth code, code#state, password).
            self.write_stdin(&format!("{raw}\n"));
        }
    }

    /// Handles pasted redirect URLs or bare OAuth codes when the provider CLI
    /// is waiting on a local loopback HTTP callback server (e.g. `codex login`
    /// on 127.0.0.1:1455 or default `agy login`).
    fn try_deliver_oauth(self: &Arc<Self>, line: &str) -> bool {
        let mut st = locked(&self.state);

        // The user pasted a loopback callback URL.
        if is_loopback_url(line) {
            if let Ok(u) = Url::parse(line) {
                st.record_submitted(&query(&u, "code"));
            }
            self.deliver(line.to_string());
            return true;
        }

        // The user pasted an https:// redirect URL containing ?code=...
        if line.starts_with("https://") || line.starts_with("http://") {
            if let Ok(u) = Url::parse(line) {
                let (code, got_state) = (query(&u, "code"), query(&u, "state"));
                if !code.is_empty() {
                    st.record_submitted(&code);
                    if !st.redirect_uri.is_empty() && !st.saw_stdin_ask {
                        self.deliver_code(&mut st, &code, &got_state);
                        return true;
                    }
                    let payload = if st.is_claude_url && !got_state.is_empty() {
                        format!("{code}#{got_state}")
                    } else {
                        code
                    };
                    st.record_submitted(&payload);
                    self.write_stdin(&format!("{payload}\n"));
                    self.emitter.status("Submitted authorization code…");
                    return true;
                }
                // The initial authorize URL, pasted back by accident.
                if !query(&u, "client_id").is_empty() && !query(&u, "redirect_uri").is_empty() {
                    self.emitter.status("That looks like the sign-in page URL — paste the redirect link or code shown after signing in.");
                    return true;
                }
            }
        }

        // A bare code while a loopback callback server is active and the CLI
        // never prompted on stdin (Codex, default agy).
        if !st.redirect_uri.is_empty() && !st.saw_stdin_ask && !line.contains([' ', '\t']) {
            let (code, got_state) = line.split_once('#').unwrap_or((line, ""));
            st.record_submitted(code);
            self.deliver_code(&mut st, code, got_state);
            return true;
        }
        false
    }

    fn deliver_code(self: &Arc<Self>, st: &mut OauthState, code: &str, got_state: &str) {
        let state = if got_state.is_empty() {
            &st.state_param
        } else {
            got_state
        };
        let target = build_callback_url(&st.redirect_uri, code, state);
        st.record_submitted(&target);
        self.deliver(target);
    }

    fn deliver(self: &Arc<Self>, target: String) {
        let me = self.clone();
        std::thread::spawn(move || deliver_loopback(&me.ctx, &target, &me.emitter));
    }
}

fn build_callback_url(base: &str, code: &str, state: &str) -> String {
    let Ok(mut u) = Url::parse(base) else {
        return base.to_string();
    };
    let mut q: BTreeMap<String, String> = u.query_pairs().into_owned().collect();
    q.insert("code".into(), code.into());
    if !state.is_empty() {
        q.insert("state".into(), state.into());
    }
    u.query_pairs_mut().clear().extend_pairs(q);
    u.to_string()
}

fn deliver_loopback(ctx: &Ctx, target: &str, emit: &Emitter) {
    if !is_loopback_url(target) {
        return;
    }
    emit.status("Delivering callback link to local sign-in server…");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build();
    let sent = match client {
        Ok(c) => httpx::perform(ctx, c.get(target), "callback", 4096),
        Err(e) => Err(anyhow!("{}", httpx::root_cause(&e))),
    };
    match sent {
        Ok((status, _, _)) => {
            emit.log(&format!(
                "Callback delivered to local server (HTTP {status})"
            ));
            if (200..400).contains(&status) {
                emit.status("Callback received — finishing sign-in…");
            }
        }
        Err(e) => {
            // The message never includes the URL, so auth codes stay out of
            // the logs.
            let msg = e.to_string();
            let msg = msg.strip_prefix("callback: ").unwrap_or(&msg);
            emit.log(&format!("callback request failed: {msg}"));
            emit.status("Could not reach local callback server — try pasting a fresh link");
        }
    }
}

fn command(opt: &RunOptions, path: &std::ffi::OsStr, args: &[OsString]) -> Command {
    let mut cmd = Command::new(path);
    cmd.args(args);
    if let Some(env) = &opt.env {
        cmd.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    }
    if let Some(dir) = &opt.dir {
        cmd.current_dir(dir);
    }
    cmd
}

/// Executes the command in its own process group. When `ctx` is cancelled the
/// whole group receives SIGTERM, followed shortly by SIGKILL. With an emitter,
/// pasted stdin lines are inspected so users can paste full OAuth redirect
/// URLs, bare auth codes, or passwords.
pub fn run(ctx: &Ctx, mut opt: RunOptions) -> Result<()> {
    if opt.interactive && !opt.emitter.is_some() {
        let mut cmd = command(&opt, opt.path.as_os_str(), &opt.args);
        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("{}", exec::start_error(&opt.path.to_string_lossy(), &e)))?;
        return Ok(exec::wait(ctx, &mut child)?);
    }

    let mut path = opt.path.clone().into_os_string();
    let mut args = opt.args.clone();
    if opt.use_pty && paths::is_mac() {
        if let Some(script) = exec::look_path("script") {
            let mut wrapped: Vec<OsString> = vec!["-q".into(), "/dev/null".into(), path];
            wrapped.append(&mut args);
            args = wrapped;
            path = script.into_os_string();
        }
    }

    let mut cmd = command(&opt, &path, &args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("{}", exec::start_error(&path.to_string_lossy(), &e)))?;
    let pgid = child.id() as i32;

    let session = Arc::new(Session {
        ctx: ctx.clone(),
        emitter: opt.emitter.clone(),
        done: AtomicBool::new(false),
        state: Mutex::default(),
        seen: Mutex::default(),
        child_stdin: Mutex::new(child.stdin.take()),
    });

    let guard = session.clone();
    let watchdog = std::thread::spawn(move || watch(&guard, pgid));

    let router = session.clone();
    let handler: Handler = Arc::new(move |line: &str| router.handle_input(line));
    let registration = match opt.stdin.take() {
        Some(src) => {
            let me = session.clone();
            std::thread::spawn(move || {
                each_line(src, |line| {
                    if me.over() {
                        return false;
                    }
                    handler(line);
                    true
                })
            });
            None
        }
        None => Some(register_stdin(handler)),
    };

    let readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|pipe| {
        let me = session.clone();
        std::thread::spawn(move || read_streaming_lines(pipe, |l| me.handle_line(l)))
    })
    .collect();
    for r in readers {
        let _ = r.join();
    }
    if let Some(id) = registration {
        unregister_stdin(id);
    }
    drop(locked(&session.child_stdin).take());
    let status = child.wait();
    session.done.store(true, Ordering::SeqCst);
    let _ = watchdog.join();
    ctx.check()?;
    let status = status?;
    if status.success() {
        return Ok(());
    }
    let last = locked(&session.state).last_err_line.clone();
    if last.is_empty() {
        Err(ExecError::Exit(status).into())
    } else {
        Err(anyhow!(last))
    }
}

/// Terminates the process group once the session's context ends.
fn watch(session: &Session, pgid: i32) {
    let finished = |limit: Duration, stop: &dyn Fn() -> bool| {
        exec::wait_until(limit, Duration::from_millis(25), stop)
    };
    let year = Duration::from_secs(365 * 86400);
    finished(year, &|| session.over());
    if session.done.load(Ordering::SeqCst) {
        return;
    }
    exec::kill(-pgid, libc::SIGTERM);
    if !finished(Duration::from_millis(1500), &|| {
        session.done.load(Ordering::SeqCst)
    }) {
        exec::kill(-pgid, libc::SIGKILL);
    }
}

/// Emits lines split on \n or \r and flushes any partial prompt line (like
/// "Enter authorization code: ") after 150ms of inactivity, so prompts without
/// trailing newlines appear immediately.
fn read_streaming_lines(mut r: impl Read + Send + 'static, mut emit: impl FnMut(&str)) {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(8);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    });
    let mut pending: Vec<u8> = Vec::new();
    let mut flush = |pending: &mut Vec<u8>| {
        if !pending.is_empty() {
            emit(&String::from_utf8_lossy(&std::mem::take(pending)));
        }
    };
    loop {
        let wait = if pending.is_empty() {
            Duration::from_secs(3600)
        } else {
            Duration::from_millis(150)
        };
        match rx.recv_timeout(wait) {
            Ok(data) => {
                for b in data {
                    if b == b'\n' || b == b'\r' {
                        flush(&mut pending);
                    } else {
                        pending.push(b);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => flush(&mut pending),
            Err(RecvTimeoutError::Disconnected) => {
                flush(&mut pending);
                return;
            }
        }
    }
}

fn each_line(src: impl Read, mut f: impl FnMut(&str) -> bool) {
    let mut r = BufReader::new(src);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        if !f(text.trim_end_matches('\n').trim_end_matches('\r')) {
            return;
        }
    }
}

type Handler = Arc<dyn Fn(&str) + Send + Sync>;

/// A single process-wide stdin reader, so sequential runs (e.g. `dial remote
/// seed --all`) never compete over stdin or drop buffered lines.
static STDIN_ROUTE: Mutex<(u64, Option<Handler>)> = Mutex::new((0, None));
static STDIN_READER: OnceLock<()> = OnceLock::new();

fn register_stdin(h: Handler) -> u64 {
    let id = {
        let mut route = locked(&STDIN_ROUTE);
        *route = (route.0 + 1, Some(h));
        route.0
    };
    STDIN_READER.get_or_init(|| {
        std::thread::spawn(|| {
            each_line(std::io::stdin(), |line| {
                let h = locked(&STDIN_ROUTE).1.clone();
                if let Some(h) = h {
                    h(line);
                }
                true
            })
        });
    });
    id
}

fn unregister_stdin(id: u64) {
    let mut route = locked(&STDIN_ROUTE);
    if route.0 == id {
        route.1 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc::Receiver;

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn partial_prompts_flush() {
        let (r, mut w) = std::io::pipe().unwrap();
        let (tx, rx) = mpsc::channel();
        let t = std::thread::spawn(move || {
            read_streaming_lines(r, move |l| tx.send(l.to_string()).unwrap())
        });
        w.write_all(b"first\nsecond\rEnter authorization code: ")
            .unwrap();
        for want in ["first", "second", "Enter authorization code: "] {
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), want);
        }
        drop(w);
        t.join().unwrap();
    }

    /// A callback server reporting the (code, state) of each request.
    fn callback_server() -> (String, Receiver<(String, String)>) {
        let srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/auth/callback", srv.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for conn in srv.incoming() {
                let mut conn = conn.unwrap();
                let mut line = String::new();
                BufReader::new(conn.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let path = line.split(' ').nth(1).unwrap().to_string();
                conn.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                )
                .unwrap();
                let u = Url::parse(&format!("http://x{path}")).unwrap();
                if tx.send((query(&u, "code"), query(&u, "state"))).is_err() {
                    return;
                }
            }
        });
        (base, rx)
    }

    /// A session whose child is `cat`, so tests can read what reached stdin.
    fn session(emitter: Emitter) -> (Arc<Session>, std::process::Child) {
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let s = Session {
            ctx: Ctx::background(),
            emitter,
            done: AtomicBool::new(false),
            state: Mutex::default(),
            seen: Mutex::default(),
            child_stdin: Mutex::new(child.stdin.take()),
        };
        (Arc::new(s), child)
    }

    fn stdin_of(s: &Session, child: &mut std::process::Child) -> String {
        drop(locked(&s.child_stdin).take());
        let mut out = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        child.wait().unwrap();
        out
    }

    fn escape(s: &str) -> String {
        url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
    }

    #[test]
    fn oauth_input_routes_to_loopback() {
        let (base, rx) = callback_server();
        let expect = |code: &str, state: &str| {
            assert_eq!(
                rx.recv_timeout(WAIT).unwrap(),
                (code.to_string(), state.to_string())
            )
        };
        let (s, mut child) = session(Emitter::none());
        assert!(s.try_deliver_oauth(&format!("{base}?code=direct123&state=st1")));
        expect("direct123", "st1");

        locked(&s.state).observe_url(&format!(
            "https://auth.openai.com/oauth/authorize?client_id=abc&redirect_uri={}&state=origstate",
            escape(&base)
        ));
        assert!(s.try_deliver_oauth("https://example.com/callback?code=https456"));
        expect("https456", "origstate");
        assert!(s.try_deliver_oauth("bare789"));
        expect("bare789", "origstate");
        assert!(s.try_deliver_oauth("pair111#customst"));
        expect("pair111", "customst");
        assert_eq!(stdin_of(&s, &mut child), "");
    }

    #[test]
    fn oauth_input_routes_to_stdin() {
        let (s, mut child) = session(Emitter::none());
        locked(&s.state).observe_url("https://claude.ai/oauth/authorize?client_id=cl&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&state=cs");
        locked(&s.state).observe_line("Paste code here if prompted >");
        assert!(s.try_deliver_oauth(
            "https://platform.claude.com/oauth/code/callback?code=clcode&state=cs"
        ));
        assert!(locked(&s.state).contains_submitted("clcode#cs"));
        assert!(locked(&s.state).contains_submitted("clcode"));
        assert_eq!(stdin_of(&s, &mut child), "clcode#cs\n");
    }

    #[test]
    fn authorize_urls_and_plain_text() {
        let (tx, rx) = mpsc::channel();
        let (s, mut child) = session(Emitter::new(move |ev| tx.send(ev).unwrap()));
        assert!(s.try_deliver_oauth(
            "https://accounts.google.com/o/oauth2/auth?client_id=g&redirect_uri=http%3A%2F%2Flocalhost%3A1%2F&state=gs"
        ));
        let ev = rx.recv_timeout(WAIT).unwrap();
        assert!(
            ev.event == "status" && ev.message.contains("redirect"),
            "{ev:?}"
        );
        assert!(!s.try_deliver_oauth("my-secret-password"));
        assert_eq!(stdin_of(&s, &mut child), "");
        for bad in [
            "https://example.com/cb",
            "http://127.0.0.1.evil.com/",
            "file:///etc/passwd",
            "not-a-url",
        ] {
            assert!(!is_loopback_url(bad), "{bad}");
        }
        for good in [
            "http://localhost:1455/cb",
            "http://127.0.0.1:8080/cb",
            "http://[::1]:9000/cb",
        ] {
            assert!(is_loopback_url(good), "{good}");
        }
    }

    /// Runs `script`, answering its first prompt with `answer`.
    fn answer(script: &str, answer: &'static str) -> (Result<()>, Vec<Event>) {
        let (r, mut w) = std::io::pipe().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = mpsc::channel();
        let log = events.clone();
        let emitter = Emitter::new(move |ev: Event| {
            if ev.event == "prompt" {
                let _ = tx.send(());
            }
            locked(&log).push(ev);
        });
        std::thread::spawn(move || {
            if rx.recv_timeout(WAIT).is_ok() {
                let _ = w.write_all(answer.as_bytes());
            }
        });
        let res = run(
            &Ctx::background(),
            RunOptions {
                path: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                emitter,
                stdin: Some(Box::new(r)),
                ..RunOptions::default()
            },
        );
        let events = std::mem::take(&mut *locked(&events));
        (res, events)
    }

    #[test]
    fn submitted_codes_are_redacted() {
        let (res, events) = answer(
            r#"
echo "Visit https://claude.ai/oauth/authorize?client_id=x"
printf "Enter authorization code: "
IFS= read -r line
echo "$line"
if [ "$line" = "SUPER_SECRET_CODE_999" ]; then echo "GOT_EXPECTED_CODE"; exit 0; fi
echo "error: code mismatch" >&2
exit 1"#,
            "SUPER_SECRET_CODE_999\n",
        );
        res.unwrap();
        assert!(events
            .iter()
            .any(|e| e.event == "url" && e.url.contains("claude.ai")));
        assert!(events.iter().any(|e| e.event == "prompt" && !e.secret));
        assert!(events.iter().any(|e| e.text == "GOT_EXPECTED_CODE"));
        assert!(!events.iter().any(|e| e.text.contains("SUPER_SECRET")));
    }

    #[test]
    fn password_prompts_and_error_extraction() {
        let (res, events) = answer(
            r#"printf "Enter passphrase: "; IFS= read -r p; if [ "$p" != "pass with spaces" ]; then echo "error: wrong pass"; exit 1; fi; echo "Couldn't log in: rejected"; exit 1"#,
            "pass with spaces\n",
        );
        assert_eq!(res.unwrap_err().to_string(), "Couldn't log in: rejected");
        assert!(events.iter().any(|e| e.event == "prompt" && e.secret));
    }

    #[test]
    fn cancellation_kills_the_group() {
        let (ctx, flag) = Ctx::background().with_cancel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        let res = run(
            &ctx,
            RunOptions {
                path: "/bin/sh".into(),
                args: vec!["-c".into(), "sleep 30 & wait".into()],
                emitter: Emitter::new(|_| {}),
                stdin: Some(Box::new(std::io::empty())),
                ..RunOptions::default()
            },
        );
        assert_eq!(res.unwrap_err().to_string(), "context canceled");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
