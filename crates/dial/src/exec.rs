//! Subprocess helpers: captured output, deadlines and PATH lookup.

use crate::ctx::Ctx;
use std::fmt;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum ExecError {
    Start(String),
    Exit(ExitStatus),
    TimedOut,
    Cancelled,
}

impl ExecError {
    /// The exit code, or 0 when the process did not exit by itself.
    pub fn code(&self) -> i32 {
        match self {
            ExecError::Exit(s) => s.code().unwrap_or(-1),
            _ => 0,
        }
    }
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecError::Start(m) => f.write_str(m),
            ExecError::Exit(s) => f.write_str(&status_text(s)),
            ExecError::TimedOut => f.write_str("context deadline exceeded"),
            ExecError::Cancelled => f.write_str("context canceled"),
        }
    }
}

impl std::error::Error for ExecError {}

pub fn status_text(s: &ExitStatus) -> String {
    match (s.code(), s.signal()) {
        (Some(c), _) => format!("exit status {c}"),
        (None, Some(sig)) => format!("signal: {}", signal_name(sig)),
        _ => "unknown exit status".into(),
    }
}

fn signal_name(sig: i32) -> String {
    match sig {
        libc::SIGHUP => "hangup".into(),
        libc::SIGINT => "interrupt".into(),
        libc::SIGQUIT => "quit".into(),
        libc::SIGABRT => "aborted".into(),
        libc::SIGKILL => "killed".into(),
        libc::SIGSEGV => "segmentation fault".into(),
        libc::SIGPIPE => "broken pipe".into(),
        libc::SIGTERM => "terminated".into(),
        n => format!("signal {n}"),
    }
}

#[derive(Default)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

pub fn start_error(program: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound && !program.contains('/') {
        format!("exec: {program:?}: executable file not found in $PATH")
    } else {
        format!("fork/exec {program}: {}", crate::fsutil::errno_text(e))
    }
}

/// Runs `cmd` to completion, feeding `stdin` (or /dev/null) and capturing both
/// output streams. The process is killed when `ctx` ends first.
pub fn run(ctx: &Ctx, cmd: &mut Command, stdin: Option<&[u8]>) -> (Output, Result<(), ExecError>) {
    if ctx.cancelled() {
        return (Output::default(), Err(ExecError::Cancelled));
    }
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let name = cmd.get_program().to_string_lossy().into_owned();
            return (
                Output::default(),
                Err(ExecError::Start(start_error(&name, &e))),
            );
        }
    };
    if let (Some(data), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let data = data.to_vec();
        // Written from its own thread: a child that prints before it reads
        // must not deadlock against a full pipe.
        std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
    }
    let out = collect(child.stdout.take());
    let err = collect(child.stderr.take());
    let res = wait(ctx, &mut child);
    // A killed process can leave a grandchild holding the pipes open.
    let grace = if res.is_ok() || matches!(res, Err(ExecError::Exit(_))) {
        Duration::from_secs(3600)
    } else {
        Duration::from_secs(1)
    };
    let output = Output {
        stdout: out.recv_timeout(grace).unwrap_or_default(),
        stderr: err.recv_timeout(grace).unwrap_or_default(),
    };
    (output, res)
}

fn collect<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

fn check(status: ExitStatus) -> Result<(), ExecError> {
    if status.success() {
        Ok(())
    } else {
        Err(ExecError::Exit(status))
    }
}

/// Waits for `child`, killing it once `ctx` ends.
pub fn wait(ctx: &Ctx, child: &mut Child) -> Result<(), ExecError> {
    if !ctx.can_cancel() && ctx.remaining().is_none() {
        return match child.wait() {
            Ok(s) => check(s),
            Err(e) => Err(ExecError::Start(crate::fsutil::errno_text(&e))),
        };
    }
    let mut pause = Duration::from_micros(500);
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return check(s),
            Ok(None) => {}
            Err(e) => return Err(ExecError::Start(crate::fsutil::errno_text(&e))),
        }
        if ctx.done() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if ctx.cancelled() {
                ExecError::Cancelled
            } else {
                ExecError::TimedOut
            });
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(15));
    }
}

/// stdout of a command that must succeed; stderr is discarded.
pub fn output(cmd: &mut Command) -> Result<Vec<u8>, ExecError> {
    let (out, res) = run(&Ctx::background(), cmd, None);
    res.map(|()| out.stdout)
}

/// Runs a command for its effect, ignoring its output.
pub fn quiet(cmd: &mut Command) -> Result<(), ExecError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cmd.status() {
        Ok(s) => check(s),
        Err(e) => Err(ExecError::Start(start_error(
            &cmd.get_program().to_string_lossy(),
            &e,
        ))),
    }
}

pub fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
}

/// Finds `name` on PATH.
pub fn look_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return is_executable(Path::new(name)).then(|| PathBuf::from(name));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

pub fn kill(pid: i32, sig: i32) -> bool {
    // SAFETY: plain syscall.
    unsafe { libc::kill(pid, sig) == 0 }
}

pub fn alive(pid: i32) -> bool {
    kill(pid, 0)
}

/// Polls `f` every `step` until it holds or `timeout` passes.
pub fn wait_until(timeout: Duration, step: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(step);
    }
}
