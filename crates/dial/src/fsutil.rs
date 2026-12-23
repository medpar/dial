//! Small file helpers shared by every provider: atomic writes with private
//! permissions and JSON round trips that keep unknown keys.

use crate::gojson::{self, RawMap};
use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A failed file operation: what was attempted, where, and why.
#[derive(Debug)]
pub struct PathError {
    pub op: &'static str,
    pub path: PathBuf,
    pub err: io::Error,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: {}",
            self.op,
            self.path.display(),
            errno_text(&self.err)
        )
    }
}

impl std::error::Error for PathError {}

/// The system's message for an error, in lower case and without its number.
pub fn errno_text(e: &io::Error) -> String {
    let s = e.to_string();
    let s = s.split(" (os error").next().unwrap_or(&s);
    let mut c = s.chars();
    match c.next() {
        Some(f) if e.raw_os_error().is_some() => f.to_lowercase().chain(c).collect(),
        _ => s.to_string(),
    }
}

pub trait PathContext<T> {
    fn at(self, op: &'static str, path: &Path) -> Result<T>;
}

impl<T> PathContext<T> for io::Result<T> {
    fn at(self, op: &'static str, path: &Path) -> Result<T> {
        self.map_err(|err| {
            PathError {
                op,
                path: path.to_path_buf(),
                err,
            }
            .into()
        })
    }
}

/// Reports whether an error means "no such file".
pub fn not_found(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<PathError>()
            .is_some_and(|p| p.err.kind() == io::ErrorKind::NotFound)
            || c.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let mut f = File::open(path).at("open", path)?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).at("read", path)?;
    Ok(buf)
}

pub fn mkdir_all(path: &Path, mode: u32) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(mode)
        .create(path)
        .at("mkdir", path)
}

/// Six or more characters that are unique to this process and moment.
pub fn unique_suffix() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut b = [0u8; 8];
    random(&mut b);
    let n = u64::from_le_bytes(b) ^ SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:010}", n % 10_000_000_000)
}

pub fn random(buf: &mut [u8]) {
    if File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_err()
    {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let seed = t ^ (u64::from(std::process::id()) << 32);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (seed.rotate_left((i as u32 * 11) % 64) >> 3) as u8;
        }
    }
}

/// Creates a new private directory named `prefix` plus a random suffix.
pub fn mkdir_temp(root: &Path, prefix: &str) -> Result<PathBuf> {
    loop {
        let p = root.join(format!("{prefix}{}", unique_suffix()));
        match DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).at("mkdir", &p),
        }
    }
}

/// Removes a file when dropped, unless it was renamed away first.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Writes data to path through a temp file and rename, so a crash never leaves
/// a half-written credential behind. When path is a symlink the link itself is
/// replaced by a regular file.
pub fn write_atomic(path: &Path, data: &[u8], perm: u32) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    mkdir_all(dir, 0o700)?;
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".dial-{}", unique_suffix()));
    let tmp = TempFile(dir.join(name));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp.0)
        .at("open", &tmp.0)?;
    f.set_permissions(fs::Permissions::from_mode(perm))
        .at("chmod", &tmp.0)?;
    f.write_all(data).at("write", &tmp.0)?;
    f.sync_all().at("sync", &tmp.0)?;
    drop(f);
    fs::rename(&tmp.0, path).at("rename", path)
}

pub fn write_json<T: Serialize + ?Sized>(path: &Path, v: &T, perm: u32) -> Result<()> {
    write_atomic(path, gojson::to_pretty(v)?.as_bytes(), perm)
}

/// Decodes path. A missing file is an error for which [`not_found`] holds.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    gojson::from_slice(&read(path)?)
}

/// Reads a JSON object with untouched values, so callers can replace a single
/// key and write everything else back. A missing file is an empty object.
pub fn read_json_map(path: &Path) -> Result<RawMap> {
    match read(path) {
        Ok(data) => gojson::raw_map(&data),
        Err(e) if not_found(&e) => Ok(RawMap::new()),
        Err(e) => Err(e),
    }
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Like [`exists`] but true for dangling symlinks too.
pub fn lexists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn copy_file(src: &Path, dst: &Path, perm: u32) -> Result<()> {
    write_atomic(dst, &read(src)?, perm)
}

/// Removes a file or directory tree; a missing path is fine.
pub fn remove_all(path: &Path) -> Result<()> {
    let res = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match res {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r.at("remove", path),
    }
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// The entry itself is a directory (symlinks are not followed).
    pub is_dir: bool,
}

/// Directory entries sorted by name; empty when unreadable.
pub fn read_dir(path: &Path) -> Vec<Entry> {
    try_read_dir(path).unwrap_or_default()
}

pub fn try_read_dir(path: &Path) -> io::Result<Vec<Entry>> {
    let mut out: Vec<Entry> = fs::read_dir(path)?
        .flatten()
        .map(|e| Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path(),
            is_dir: e.file_type().is_ok_and(|t| t.is_dir()),
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Seconds since the path itself was last modified.
pub fn age_secs(path: &Path) -> Option<f64> {
    let m = fs::symlink_metadata(path).ok()?.modified().ok()?;
    Some(crate::time::Time::from_system(m).elapsed())
}

pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .at("open", path)?;
    f.write_all(data)
        .with_context(|| format!("write {}", path.display()))
}

/// Whether `name` matches a shell pattern of `*`, `?` and `[a-z]` classes.
fn matches_pattern(pat: &[char], name: &[char]) -> bool {
    let Some((&p, rest)) = pat.split_first() else {
        return name.is_empty();
    };
    match p {
        '*' => (0..=name.len()).any(|i| matches_pattern(rest, &name[i..])),
        '?' => !name.is_empty() && matches_pattern(rest, &name[1..]),
        '[' => {
            let (Some(&c), Some(end)) = (name.first(), rest.iter().skip(1).position(|&x| x == ']'))
            else {
                return false;
            };
            let (class, rest) = (&rest[..end + 1], &rest[end + 2..]);
            let (negate, class) = match class {
                ['^', c @ ..] => (true, c),
                c => (false, c),
            };
            let mut hit = false;
            let mut i = 0;
            while i < class.len() {
                if class.get(i + 1) == Some(&'-') && i + 2 < class.len() {
                    hit |= (class[i]..=class[i + 2]).contains(&c);
                    i += 3;
                } else {
                    hit |= class[i] == c;
                    i += 1;
                }
            }
            hit != negate && matches_pattern(rest, &name[1..])
        }
        '\\' if !rest.is_empty() => {
            name.first() == Some(&rest[0]) && matches_pattern(&rest[1..], &name[1..])
        }
        c => name.first() == Some(&c) && matches_pattern(rest, &name[1..]),
    }
}

/// Paths matching an absolute shell pattern, sorted. `*` stays within one path
/// component.
pub fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let text = part.as_os_str().to_string_lossy();
        if !text.contains(['*', '?', '[']) {
            found = found
                .into_iter()
                .map(|p| p.join(part))
                .filter(|p| lexists(p))
                .collect();
            continue;
        }
        let pat: Vec<char> = text.chars().collect();
        found = found
            .iter()
            .flat_map(|dir| read_dir(dir))
            .filter(|e| matches_pattern(&pat, &e.name.chars().collect::<Vec<_>>()))
            .map(|e| e.path)
            .collect();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        let m = |p: &str, n: &str| {
            matches_pattern(
                &p.chars().collect::<Vec<_>>(),
                &n.chars().collect::<Vec<_>>(),
            )
        };
        for (p, n) in [
            ("*.conf", "a.conf"),
            ("a?c", "abc"),
            ("[a-c]x", "bx"),
            ("[^a]x", "bx"),
            ("*", ""),
        ] {
            assert!(m(p, n), "{p} {n}");
        }
        for (p, n) in [
            ("*.conf", "a.cfg"),
            ("a?c", "ac"),
            ("[a-c]x", "dx"),
            ("[^a]x", "ax"),
            ("[a", "a"),
        ] {
            assert!(!m(p, n), "{p} {n}");
        }
    }

    #[test]
    fn atomic_writes_keep_modes_and_leave_no_temp_files() {
        let dir = mkdir_temp(&std::env::temp_dir(), "dial-fs-").unwrap();
        let f = dir.join("sub/x.json");
        write_atomic(&f, b"1", 0o600).unwrap();
        write_atomic(&f, b"22", 0o644).unwrap();
        assert_eq!(read(&f).unwrap(), b"22");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(read_dir(&dir.join("sub")).len(), 1);
        assert_eq!(glob(&dir.join("s*/*.json")), [f]);
        let err = read(&dir.join("nope")).unwrap_err();
        assert!(not_found(&err));
        assert!(
            err.to_string().ends_with("nope: no such file or directory"),
            "{err}"
        );
        remove_all(&dir).unwrap();
        remove_all(&dir).unwrap();
    }
}
