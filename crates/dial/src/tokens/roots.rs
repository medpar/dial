//! Where the apps keep their logs on this machine, and which files there hold
//! usage.

use super::record::Source;
use crate::{fsutil, paths};
use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The log directories found, by source.
#[derive(Debug, Default)]
pub struct Roots {
    pub claude: Vec<PathBuf>,
    pub codex: Vec<CodexHome>,
    pub antigravity: Vec<PathBuf>,
    pub gemini: Option<PathBuf>,
}

#[derive(Debug)]
pub struct CodexHome {
    pub dir: PathBuf,
    /// "codex:<profile id>" for a home dial manages, else empty.
    pub profile: String,
}

/// A log file as it is on disk now.
#[derive(Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub source: Source,
    pub profile: String,
    pub size: i64,
    pub mtime: i64,
}

pub fn mtime_nanos(m: &Metadata) -> i64 {
    m.mtime() * 1_000_000_000 + m.mtime_nsec()
}

impl Candidate {
    fn new(path: &Path, source: Source, profile: &str, m: &Metadata) -> Option<Candidate> {
        m.is_file().then(|| Candidate {
            path: path.to_path_buf(),
            source,
            profile: profile.into(),
            size: m.len() as i64,
            mtime: mtime_nanos(m),
        })
    }
}

impl Roots {
    pub fn discover() -> Roots {
        let (home, dial, gemini) = (paths::home(), paths::dial_home(), paths::gemini_dir());
        // Several names can lead to one directory; each is read once.
        let mut seen = HashSet::new();
        let mut resolve = |p: &Path| {
            fs::canonicalize(p)
                .ok()
                .filter(|real| seen.insert(real.clone()))
        };

        let fixed = [
            paths::claude_config_dir().join("projects"),
            home.join(".claude/projects"),
            home.join(".config/claude/projects"),
        ];
        let runs = fsutil::glob(&dial.join("run/claude/*/projects"));
        let claude = fixed
            .iter()
            .chain(&runs)
            .filter_map(|p| resolve(p))
            .collect();

        let mut homes = vec![
            (paths::codex_home(), String::new()),
            (home.join(".codex"), String::new()),
        ];
        for h in fsutil::glob(&dial.join("desktop/codex/*/home")) {
            let id = h.parent().map(file_name).unwrap_or_default();
            homes.push((h, format!("codex:{id}")));
        }
        for h in fsutil::glob(&dial.join("run/codex/*")) {
            let id = file_name(&h);
            homes.push((h, format!("codex:{id}")));
        }
        let codex = homes
            .into_iter()
            .filter_map(|(dir, profile)| resolve(&dir).map(|dir| CodexHome { dir, profile }))
            .collect();

        let mut antigravity = fsutil::glob(&gemini.join("antigravity*/conversations"));
        antigravity.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));

        Roots {
            claude,
            codex,
            antigravity,
            gemini: Some(gemini.join("tmp")).filter(|p| p.exists()),
        }
    }

    /// Every log file, and the directories that exist right now: a file missing
    /// from one of those was deleted, one elsewhere is merely out of reach.
    pub fn candidates(&self) -> (Vec<Candidate>, Vec<PathBuf>) {
        let mut out = Vec::new();
        let mut live = Vec::new();
        for root in &self.claude {
            live.push(root.clone());
            // <project>/<session>.jsonl or <project>/<session>/subagents/<agent>.jsonl.
            walk(root, 3, &mut |path, meta| {
                if has_suffix(path, ".jsonl") {
                    out.extend(Candidate::new(path, Source::ClaudeCode, "", meta));
                }
            });
        }
        for home in &self.codex {
            for sub in ["sessions", "archived_sessions"] {
                let root = home.dir.join(sub);
                if !root.exists() {
                    continue;
                }
                if !root.is_symlink() {
                    walk(&root, usize::MAX, &mut |path, meta| {
                        let name = file_name(path);
                        if name.starts_with("rollout-")
                            && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
                        {
                            out.extend(Candidate::new(path, Source::Codex, &home.profile, meta));
                        }
                    });
                }
                live.push(root);
            }
        }
        for root in &self.antigravity {
            live.push(root.clone());
            walk(root, 0, &mut |path, meta| {
                if !has_suffix(path, ".db") {
                    return;
                }
                let Some(mut c) = Candidate::new(path, Source::Antigravity, "", meta) else {
                    return;
                };
                // A live conversation writes to its -wal file first.
                if let Ok(wal) = fs::metadata(wal_path(path)) {
                    c.size += wal.len() as i64;
                    c.mtime = c.mtime.max(mtime_nanos(&wal));
                }
                out.push(c);
            });
        }
        if let Some(root) = &self.gemini {
            for path in fsutil::glob(&root.join("*/chats/*.json*")) {
                if let Ok(meta) = fs::metadata(&path) {
                    out.extend(Candidate::new(&path, Source::Gemini, "", &meta));
                }
            }
            live.push(root.clone());
        }
        (out, live)
    }
}

/// SQLite's write-ahead log next to a database.
pub fn wal_path(db: &Path) -> PathBuf {
    let mut p = db.as_os_str().to_owned();
    p.push("-wal");
    p.into()
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn has_suffix(p: &Path, suffix: &str) -> bool {
    p.as_os_str()
        .as_encoded_bytes()
        .ends_with(suffix.as_bytes())
}

/// Visits the files under `dir`, up to `depth` directories down, without
/// following symlinks.
fn walk(dir: &Path, depth: usize, f: &mut impl FnMut(&Path, &Metadata)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            if depth > 0 {
                walk(&e.path(), depth - 1, f);
            }
        } else if let Ok(meta) = e.metadata() {
            f(&e.path(), &meta);
        }
    }
}
