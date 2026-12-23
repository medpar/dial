//! The incremental index under ~/.dial/tokens: loading, saving, and bringing it
//! up to date by reading only what the apps logged since.

use super::record::{FileEntry, Index, Source, INDEX_VERSION, META_VERSION};
use super::roots::{mtime_nanos, wal_path, Candidate, Roots};
use super::{antigravity, claude, codex, dir, gemini, gob, lines, meta};
use crate::ctx::Ctx;
use crate::lock::Lock;
use crate::time::Time;
use crate::{fsutil, paths};
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How far a refresh got.
#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
    pub bytes: i64,
    pub total_bytes: i64,
}

/// Tunes a refresh.
#[derive(Default)]
pub struct Options<'a> {
    /// Drops the index and parses everything again.
    pub full: bool,
    /// Skips writing the index when it was saved less than five minutes ago:
    /// the next pass re-reads only the lines appended since, so the live
    /// dashboard doesn't rewrite the whole file every few seconds.
    pub lazy: bool,
    /// Parser threads; 0 picks a number for this machine.
    pub workers: usize,
    pub progress: Option<&'a mut dyn FnMut(Progress)>,
}

const LAZY_SAVE_SECS: f64 = 300.0;
const REPORT_EVERY: Duration = Duration::from_millis(150);

pub fn path() -> PathBuf {
    dir().join("index.gob")
}

/// The index as last saved.
pub fn load() -> Index {
    load_from(&path())
}

/// An empty index when the file is missing, unreadable or of another version.
fn load_from(path: &Path) -> Index {
    let saved = fsutil::read(path).and_then(|data| gob::decode::<Index>(&data));
    let Some(mut idx) = saved.ok().filter(|idx| idx.version == INDEX_VERSION) else {
        return Index::new();
    };
    if idx.meta_version != META_VERSION {
        idx.meta.clear();
        idx.meta_stamp.clear();
        idx.meta_version = META_VERSION;
    }
    idx
}

fn save(idx: &Index) -> Result<()> {
    fsutil::write_atomic(&path(), &gob::encode(idx), 0o600)
}

/// Loads, refreshes and saves the local index. The index is usable even when
/// the pass was cancelled or couldn't be saved; when another process is at it,
/// this is the index as last saved.
pub fn refresh(ctx: &Ctx, mut opts: Options, wait: Duration) -> (Index, Result<()>) {
    let Ok(_lock) = Lock::acquire(&dir().join(".lock"), wait) else {
        return (load(), Ok(()));
    };
    let mut idx = load();
    let (mut changed, mut res) = idx.refresh(ctx, &mut opts);
    if changed && opts.lazy && fsutil::age_secs(&path()).is_some_and(|age| age < LAZY_SAVE_SECS) {
        changed = false;
    }
    if changed {
        res = res.and(save(&idx));
    }
    (idx, res)
}

/// [`refresh`] for callers that need the pass to have completed.
pub fn refresh_local(ctx: &Ctx, opts: Options, wait: Duration) -> Result<Index> {
    let (idx, res) = refresh(ctx, opts, wait);
    res.map(|()| idx)
}

/// One file to parse, and how far it was read before.
struct Job<'a> {
    file: Candidate,
    old: Option<&'a FileEntry>,
}

struct Parsed {
    entry: FileEntry,
    models: BTreeMap<u64, String>,
    bytes: i64,
}

impl Index {
    /// Brings the index up to date with the logs on disk. Returns whether
    /// anything changed, which a cancelled pass may have done too.
    fn refresh(&mut self, ctx: &Ctx, opts: &mut Options) -> (bool, Result<()>) {
        if opts.full {
            *self = Index::new();
        }
        let roots = Roots::discover();
        let (files, live) = roots.candidates();
        let mut report = |p: Progress| {
            if let Some(f) = opts.progress.as_mut() {
                f(p);
            }
        };
        report(Progress {
            phase: "discover",
            done: 0,
            total: files.len(),
            bytes: 0,
            total_bytes: 0,
        });

        let mut changed = self.mark_deleted(&files, &live);
        let generation = self.generation + 1;
        let mut jobs: Vec<Job> = files
            .into_iter()
            .map(|file| Job {
                old: self.files.get(file.path.to_string_lossy().as_ref()),
                file,
            })
            .filter(|j| !j.up_to_date())
            .collect();
        if !jobs.is_empty() {
            // Big files first so the pool stays busy to the end.
            jobs.sort_by_key(|j| std::cmp::Reverse(j.file.size));
            let workers = match opts.workers {
                0 => std::thread::available_parallelism()
                    .map_or(1, |n| n.get())
                    .min(10),
                n => n,
            };
            for p in parse_all(ctx, &jobs, workers, &mut report) {
                for (number, name) in p.models {
                    antigravity::prefer_name(self.ag_models.entry(number).or_default(), &name);
                }
                self.files.insert(
                    p.entry.path.clone(),
                    FileEntry {
                        generation,
                        ..p.entry
                    },
                );
                changed = true;
            }
            if let Err(e) = ctx.check() {
                return (changed, Err(e));
            }
        }
        changed |= self.refresh_meta(ctx, &roots);
        if changed {
            self.generation = generation;
            self.updated = Time::now();
        }
        (changed, Ok(()))
    }

    /// Files the apps deleted keep their records: the dashboard is a history.
    fn mark_deleted(&mut self, files: &[Candidate], live: &[PathBuf]) -> bool {
        let present: HashSet<_> = files.iter().map(|c| c.path.to_string_lossy()).collect();
        let mut changed = false;
        for f in self
            .files
            .values_mut()
            .filter(|f| !f.gone && !present.contains(f.path.as_str()))
        {
            if live.iter().any(|root| Path::new(&f.path).starts_with(root)) {
                f.gone = true;
                changed = true;
            }
        }
        changed
    }

    /// Re-reads the apps' session lists that changed.
    fn refresh_meta(&mut self, ctx: &Ctx, roots: &Roots) -> bool {
        const SESSIONS: &str = "claude-code-sessions/*/*/*.json";
        let mut changed = false;
        let mut update = |list: PathBuf, read: &dyn Fn(&Path) -> Option<meta::Found>| {
            let key = list.to_string_lossy().into_owned();
            let Some(stamp) = stamp(&list).filter(|s| self.meta_stamp.get(&key) != Some(s)) else {
                return;
            };
            let Some(found) = read(&list) else { return };
            for (session, m) in found {
                self.meta.entry(session).or_default().merge(&m);
            }
            self.meta_stamp.insert(key, stamp);
            changed = true;
        };
        // Claude Desktop's Code tab: the main app and dial's own windows.
        let windows = paths::dial_home().join("desktop/claude/*");
        for data in [paths::claude_desktop_data(), windows] {
            for p in fsutil::glob(&data.join(SESSIONS)) {
                update(p, &|p| Some(meta::desktop_session(p)));
            }
        }
        for home in &roots.codex {
            for db in fsutil::glob(&home.dir.join("state_*.sqlite")) {
                update(db, &|db| meta::codex_threads(ctx, db));
            }
        }
        for db in fsutil::glob(&paths::gemini_dir().join("antigravity*/conversation_summaries.db"))
        {
            update(db, &|db| meta::antigravity_summaries(ctx, db));
        }
        changed
    }
}

/// Size and mtime of a file and its write-ahead log; `None` when it's gone.
fn stamp(p: &Path) -> Option<String> {
    let of = |p: &Path| {
        fs::metadata(p)
            .ok()
            .map(|m| format!("{}:{}", m.len(), mtime_nanos(&m)))
    };
    let own = of(p)?;
    Some(match of(&wal_path(p)) {
        Some(wal) => format!("{own}:{wal}"),
        None => own,
    })
}

impl Job<'_> {
    fn up_to_date(&self) -> bool {
        self.old.is_some_and(|old| {
            !old.gone
                && old.size == self.file.size
                && old.mtime == self.file.mtime
                && old.source == self.file.source
        })
    }

    /// Bytes this job is expected to read.
    fn growth(&self) -> i64 {
        let read = self.old.map_or(0, |old| old.offset);
        if (1..=self.file.size).contains(&read) {
            self.file.size - read
        } else {
            self.file.size
        }
    }

    /// The entry to continue from: append-only logs resume where the previous
    /// pass stopped, anything else starts over.
    fn resume(&self) -> FileEntry {
        let c = &self.file;
        let append_only = match c.source {
            Source::ClaudeCode => true,
            Source::Codex => !self.compressed(),
            Source::Antigravity | Source::Gemini => false,
        };
        let old = self.old.filter(|old| {
            append_only
                && !old.gone
                && old.source == c.source
                && (1..=c.size).contains(&old.offset)
                && old.err.is_empty()
        });
        FileEntry {
            size: c.size,
            mtime: c.mtime,
            profile: c.profile.clone(),
            ..old.cloned().unwrap_or_else(|| FileEntry {
                path: c.path.to_string_lossy().into_owned(),
                source: c.source,
                ..FileEntry::default()
            })
        }
    }

    fn compressed(&self) -> bool {
        self.file.path.extension().is_some_and(|e| e == "zst")
    }

    fn parse(&self, ctx: &Ctx) -> Parsed {
        let c = &self.file;
        let mut entry = self.resume();
        let mut models = BTreeMap::new();
        let (bytes, res) = match c.source {
            Source::ClaudeCode => {
                let offset = entry.offset;
                let mut p = claude::Parser::new(&mut entry);
                let (n, res) = read_from(&c.path, offset, |l| p.line(l));
                entry.offset += n;
                (n, res)
            }
            Source::Codex if self.compressed() => {
                let mut p = codex::Parser::new(&mut entry);
                let res = read_compressed(&c.path, |l| p.line(l));
                entry.offset = c.size;
                (c.size, res)
            }
            Source::Codex => {
                let offset = entry.offset;
                let mut p = codex::Parser::new(&mut entry);
                let (n, res) = read_from(&c.path, offset, |l| p.line(l));
                entry.offset += n;
                (n, res)
            }
            Source::Antigravity => {
                let res = antigravity::parse(ctx, &mut entry).map(|learned| models = learned);
                (c.size, res)
            }
            Source::Gemini => (c.size, gemini::parse(&mut entry)),
        };
        if let Err(e) = res {
            entry.err = format!("{e:#}");
        }
        Parsed {
            entry,
            models,
            bytes,
        }
    }
}

fn read_from(path: &Path, offset: i64, f: impl FnMut(&[u8])) -> (i64, Result<()>) {
    use fsutil::PathContext;
    let file = File::open(path).at("open", path).and_then(|mut file| {
        file.seek(SeekFrom::Start(offset as u64)).at("seek", path)?;
        Ok(file)
    });
    match file {
        Ok(file) => {
            let (n, res) = lines::each_line(file, false, f);
            (n, res.at("read", path))
        }
        Err(e) => (0, Err(e)),
    }
}

fn read_compressed(path: &Path, f: impl FnMut(&[u8])) -> Result<()> {
    use fsutil::PathContext;
    let file = File::open(path).at("open", path)?;
    let (_, res) = lines::each_line(zstd::Decoder::new(file)?, true, f);
    res.map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => anyhow!("unexpected EOF"),
        _ if e.to_string() == "Unknown frame descriptor" => {
            anyhow!("invalid input: magic number mismatch")
        }
        _ => anyhow!("{e}"),
    })
}

/// Parses `jobs` on `workers` threads. When cancelled, files not started yet
/// are left out.
fn parse_all(
    ctx: &Ctx,
    jobs: &[Job],
    workers: usize,
    report: &mut dyn FnMut(Progress),
) -> Vec<Parsed> {
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    let mut out = Vec::with_capacity(jobs.len());
    let mut progress = Progress {
        phase: "parse",
        done: 0,
        total: jobs.len(),
        bytes: 0,
        total_bytes: jobs.iter().map(Job::growth).sum(),
    };
    std::thread::scope(|s| {
        for _ in 0..workers.min(jobs.len()) {
            let (tx, next) = (tx.clone(), &next);
            s.spawn(move || {
                while let Some(job) = jobs
                    .get(next.fetch_add(1, Ordering::Relaxed))
                    .filter(|_| !ctx.cancelled())
                {
                    let _ = tx.send(job.parse(ctx));
                }
            });
        }
        drop(tx);
        let mut last: Option<Instant> = None;
        for p in rx {
            progress.done += 1;
            progress.bytes += p.bytes;
            out.push(p);
            if last.is_none_or(|t| t.elapsed() > REPORT_EVERY) || progress.done == jobs.len() {
                last = Some(Instant::now());
                report(progress.clone());
            }
        }
    });
    out
}
