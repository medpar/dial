//! Every filesystem location dial reads or writes, honouring the same
//! environment overrides as the Claude, Codex and agy CLIs.

use std::path::{Component, Path, PathBuf};

/// An environment variable, with empty treated as unset.
pub fn env(name: &str) -> Option<String> {
    std::env::var_os(name)
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty())
}

fn dir_from_env(name: &str, default: impl FnOnce() -> PathBuf) -> PathBuf {
    env(name).map(PathBuf::from).unwrap_or_else(default)
}

pub fn home() -> PathBuf {
    dir_from_env("HOME", || {
        // SAFETY: getpwuid returns a pointer into static storage or null.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_dir.is_null() {
                return PathBuf::new();
            }
            PathBuf::from(
                std::ffi::CStr::from_ptr((*pw).pw_dir)
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    })
}

/// dial's own state directory: $DIAL_HOME or ~/.dial.
pub fn dial_home() -> PathBuf {
    dir_from_env("DIAL_HOME", || home().join(".dial"))
}

/// Where Claude Code keeps settings and (on Linux) .credentials.json.
pub fn claude_config_dir() -> PathBuf {
    dir_from_env("CLAUDE_CONFIG_DIR", || home().join(".claude"))
}

/// The .claude.json file that holds oauthAccount.
pub fn claude_global_config() -> PathBuf {
    match env("CLAUDE_CONFIG_DIR") {
        Some(d) => Path::new(&d).join(".claude.json"),
        None => home().join(".claude.json"),
    }
}

pub fn codex_home() -> PathBuf {
    dir_from_env("CODEX_HOME", || home().join(".codex"))
}

pub fn gemini_dir() -> PathBuf {
    dir_from_env("DIAL_GEMINI_DIR", || home().join(".gemini"))
}

/// Where Antigravity.app stores shared state.
pub fn antigravity_app_dir() -> PathBuf {
    gemini_dir().join("antigravity")
}

/// When present, agy 1.5.30+ reads the "antigravity-unified" keyring slot
/// instead of "antigravity".
pub fn antigravity_unified_flag() -> PathBuf {
    gemini_dir().join("antigravity-unified-session")
}

/// File-backed agy token path, used when no keyring is available.
pub fn antigravity_token_file(home: &Path) -> PathBuf {
    home.join(".gemini/antigravity-cli/antigravity-oauth-token")
}

pub const fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

pub const fn is_linux() -> bool {
    cfg!(target_os = "linux")
}

/// Operating system and architecture names used on the wire and in assets.
pub const fn goos() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

pub const fn goarch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    }
}

fn app_data(var: &str, name: &str) -> PathBuf {
    dir_from_env(var, || {
        if is_mac() {
            home().join("Library/Application Support").join(name)
        } else {
            home().join(".config").join(name)
        }
    })
}

pub fn claude_desktop_data() -> PathBuf {
    app_data("DIAL_CLAUDE_DESKTOP_DATA", "Claude")
}

pub fn codex_desktop_data() -> PathBuf {
    app_data("DIAL_CODEX_DESKTOP_DATA", "Codex")
}

pub fn antigravity_desktop_data() -> PathBuf {
    app_data("DIAL_ANTIGRAVITY_DESKTOP_DATA", "Antigravity")
}

/// Lexical cleanup: resolves `.` and `..` and drops duplicate separators.
pub fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) => {}
                _ => out.push(".."),
            },
            c => out.push(c),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Last path element, "." when empty.
pub fn base(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { "." } else { "/" };
    }
    t.rsplit('/').next().unwrap_or(t)
}

pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf outlives the call and is NUL-terminated below.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
    if ok {
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning() {
        for (i, o) in [
            ("/a//b/./c/../d/", "/a/b/d"),
            ("", "."),
            ("../x", "../x"),
            ("/..", "/"),
        ] {
            assert_eq!(clean(Path::new(i)), PathBuf::from(o), "{i}");
        }
        assert_eq!(base("/usr/bin/claude"), "claude");
        assert_eq!(base(""), ".");
    }
}
