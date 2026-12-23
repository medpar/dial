//! OS keyring entries through the system's own CLI tools (/usr/bin/security on
//! macOS, secret-tool on Linux). Using /usr/bin/security matches Claude Code
//! and go-keyring (used by agy), so updated items keep their ACL and never
//! trigger permission prompts. Secrets are passed over stdin whenever possible
//! and verified via read-back.

use crate::ctx::Ctx;
use crate::exec::{self, ExecError};
use crate::paths;
use crate::vault::{hex, unhex};
use anyhow::{bail, Result};
use regex_lite::Regex;
use std::fmt;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum KeychainError {
    NotFound,
    Unavailable,
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeychainError::NotFound => "keychain item not found",
            KeychainError::Unavailable => "keychain unavailable",
        })
    }
}

impl std::error::Error for KeychainError {}

pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<KeychainError>() == Some(&KeychainError::NotFound)
}

const SECURITY: &str = "/usr/bin/security";
const TIMEOUT: Duration = Duration::from_secs(12);
/// `security -i` reads commands with a 4 KiB line limit.
const LINE_LIMIT: usize = 4000;

/// Whether the macOS login keychain can be used.
pub fn available() -> bool {
    paths::is_mac()
}

/// Whether Linux Secret Service (secret-tool) can be used.
pub fn secret_tool_available() -> bool {
    paths::is_linux()
        && paths::env("DBUS_SESSION_BUS_ADDRESS").is_some()
        && exec::look_path("secret-tool").is_some()
}

struct Ran {
    stdout: Vec<u8>,
    stderr: String,
    res: Result<(), ExecError>,
}

impl Ran {
    fn code(&self) -> i32 {
        self.res.as_ref().err().map_or(0, ExecError::code)
    }
}

fn run(bin: &str, args: &[&str], stdin: Option<&[u8]>) -> Ran {
    let ctx = Ctx::background().with_timeout(TIMEOUT);
    let (out, res) = exec::run(&ctx, Command::new(bin).args(args), stdin);
    let stderr = match res {
        Err(ExecError::TimedOut) => "timed out waiting for keychain".into(),
        _ => out.stderr_str(),
    };
    Ran {
        stdout: out.stdout,
        stderr,
        res,
    }
}

fn trim_newlines(mut b: Vec<u8>) -> Vec<u8> {
    while b.last() == Some(&b'\n') {
        b.pop();
    }
    b
}

fn item_args<'a>(verb: &'a str, service: &'a str, account: &'a str) -> Vec<&'a str> {
    let mut args = vec![verb, "-s", service];
    if !account.is_empty() {
        args.extend(["-a", account]);
    }
    args
}

/// The password bytes of the macOS generic password (service, account). An
/// empty account matches any account for that service.
pub fn get(service: &str, account: &str) -> Result<Vec<u8>> {
    if !available() {
        return Err(KeychainError::Unavailable.into());
    }
    let mut args = item_args("find-generic-password", service, account);
    args.push("-w");
    let r = run(SECURITY, &args, None);
    if r.res.is_err() {
        if r.stderr.contains("could not be found") || r.code() == 44 {
            return Err(KeychainError::NotFound.into());
        }
        bail!(
            "security find-generic-password {service:?}: {}",
            r.stderr.trim()
        );
    }
    let data = trim_newlines(r.stdout);
    // security -w prints binary payloads as lowercase hex with no 0x prefix,
    // which is ambiguous with a literal ASCII hex string. Disambiguate with -g.
    if !data.is_empty() && data[0] != b'{' {
        if let Some(decoded) = std::str::from_utf8(&data).ok().and_then(unhex) {
            return Ok(disambiguate_hex(service, account).unwrap_or(decoded));
        }
    }
    Ok(data)
}

fn disambiguate_hex(service: &str, account: &str) -> Option<Vec<u8>> {
    let mut args = item_args("find-generic-password", service, account);
    args.push("-g");
    let r = run(SECURITY, &args, None);
    if r.res.is_err() {
        return None;
    }
    parse_password_detail(&r.stderr)
}

/// Reads the `password:` line of `security find-generic-password -g`.
fn parse_password_detail(detail: &str) -> Option<Vec<u8>> {
    let hex_re = Regex::new(r"(?m)^password: 0x([0-9A-Fa-f]+)(?: |$)").ok()?;
    if let Some(dec) = hex_re.captures(detail).and_then(|m| unhex(&m[1])) {
        return Some(dec);
    }
    let text_re = Regex::new(r#"(?m)^password: "([^\n]*)"$"#).ok()?;
    text_re.captures(detail).map(|m| m[1].as_bytes().to_vec())
}

/// Creates or updates (service, account) in place (-U) with `data`.
///
/// Prefers `security -i` on stdin: hex (-X) first, then quoted printable ASCII
/// (-w) if hex exceeds the line limit, falling back to argv only for very
/// large payloads. Verifies the stored bytes via read-back.
pub fn set(service: &str, account: &str, data: &[u8]) -> Result<()> {
    if !available() {
        return Err(KeychainError::Unavailable.into());
    }
    let hex_data = hex(data);
    let ran = match stdin_line(service, account, data, &hex_data) {
        Some(line) => run(SECURITY, &["-i"], Some(line.as_bytes())),
        None => run(
            SECURITY,
            &[
                "add-generic-password",
                "-U",
                "-a",
                account,
                "-s",
                service,
                "-X",
                &hex_data,
            ],
            None,
        ),
    };
    if get(service, account).is_ok_and(|got| got == data) {
        return Ok(());
    }
    let code = match ran.code() {
        0 => String::new(),
        c => format!(" (exit {c})"),
    };
    bail!(
        "keychain write to {service:?} did not persist{code}; unlock the login keychain and retry"
    )
}

fn stdin_line(service: &str, account: &str, data: &[u8], hex_data: &str) -> Option<String> {
    let prefix = format!(
        "add-generic-password -U -a {} -s {}",
        quote(account),
        quote(service)
    );
    let line = format!("{prefix} -X {hex_data}\n");
    if line.len() < LINE_LIMIT {
        return Some(line);
    }
    if data.iter().all(|c| (32..=126).contains(c)) {
        let line = format!("{prefix} -w {}\n", quote(std::str::from_utf8(data).ok()?));
        if line.len() < LINE_LIMIT {
            return Some(line);
        }
    }
    None
}

/// Removes (service, account). Missing items are not an error.
pub fn delete(service: &str, account: &str) -> Result<()> {
    if !available() {
        return Ok(());
    }
    let r = run(
        SECURITY,
        &item_args("delete-generic-password", service, account),
        None,
    );
    if r.res.is_err() && !r.stderr.contains("could not be found") && r.code() != 44 {
        bail!(
            "security delete-generic-password {service:?}: {}",
            r.stderr.trim()
        );
    }
    Ok(())
}

/// Reads a Secret Service entry via secret-tool.
pub fn linux_get(service: &str, username: &str) -> Result<Vec<u8>> {
    if !secret_tool_available() {
        return Err(KeychainError::Unavailable.into());
    }
    let r = run(
        "secret-tool",
        &["lookup", "service", service, "username", username],
        None,
    );
    if r.res.is_err() {
        if r.code() == 1 && r.stderr.trim().is_empty() && r.stdout.is_empty() {
            return Err(KeychainError::NotFound.into());
        }
        bail!(
            "secret-tool lookup {service}/{username}: {}",
            r.stderr.trim()
        );
    }
    Ok(trim_newlines(r.stdout))
}

/// Writes a Secret Service entry via secret-tool (secret on stdin).
pub fn linux_set(service: &str, username: &str, label: &str, data: &[u8]) -> Result<()> {
    if !secret_tool_available() {
        return Err(KeychainError::Unavailable.into());
    }
    let label = if label.is_empty() {
        format!("{service}:{username}")
    } else {
        label.to_string()
    };
    let label = format!("--label={label}");
    let r = run(
        "secret-tool",
        &["store", &label, "service", service, "username", username],
        Some(data),
    );
    if r.res.is_err() {
        bail!(
            "secret-tool store {service}/{username}: {}",
            r.stderr.trim()
        );
    }
    Ok(())
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_details() {
        assert_eq!(
            parse_password_detail("keychain: x\npassword: 0x7B7D  \"{}\"\n").unwrap(),
            b"{}"
        );
        assert_eq!(
            parse_password_detail("password: \"deadbeef\"\n").unwrap(),
            b"deadbeef"
        );
        assert!(parse_password_detail("password: \n").is_none());
    }

    #[test]
    fn stdin_forms() {
        let short = stdin_line("svc", "me", b"hi", "6869").unwrap();
        assert_eq!(
            short,
            "add-generic-password -U -a \"me\" -s \"svc\" -X 6869\n"
        );
        let text = vec![b'"'; 1000];
        assert!(stdin_line("s", "a", &text, &hex(&text))
            .unwrap()
            .contains(" -X "));
        let text = vec![b'a'; 2500];
        assert!(stdin_line("s", "a", &text, &hex(&text))
            .unwrap()
            .contains(" -w "));
        let big = vec![b'a'; 5000];
        assert!(stdin_line("s", "a", &big, &hex(&big)).is_none());
    }
}
