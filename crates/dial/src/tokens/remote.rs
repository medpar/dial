//! Remotes (hosts configured with `dial remote add`) keep their own index:
//! `dial remote-agent tokens` refreshes it there and answers with the files
//! that changed since the generation this machine already has, as gzipped gob.

use super::gob::{self, gob_struct};
use super::record::{FileEntry, Index, SessMeta, INDEX_VERSION};
use super::timeline::{timeline, TimelineEntry};
use super::{dir, refresh, Options};
use crate::ctx::Ctx;
use crate::state::{Config, Remote};
use crate::time::{Time, MINUTE};
use crate::{fsutil, gojson, paths, remote};
use anyhow::{anyhow, Result};
use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// What a host is asked for.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    /// The index the caller has a copy of.
    id: String,
    /// The generation of that copy.
    since: u64,
}

/// A host's answer.
#[derive(Default)]
struct Payload {
    id: String,
    generation: u64,
    /// The files that changed.
    files: Vec<FileEntry>,
    /// Every file the index has now.
    paths: Vec<String>,
    meta: BTreeMap<String, SessMeta>,
    ag_models: BTreeMap<u64, String>,
    timeline: Vec<TimelineEntry>,
    host: String,
}

gob_struct!(Payload {
    "ID" => id, "Gen" => generation, "Files" => files, "Paths" => paths, "Meta" => meta,
    "AGModels" => ag_models, "Timeline" => timeline, "Host" => host,
});

/// Answers a pull, on the host.
pub fn serve(ctx: &Ctx, req: &Request) -> Result<Vec<u8>> {
    let opts = Options {
        workers: 4,
        ..Options::default()
    };
    let (idx, _) = refresh(ctx, opts, Duration::from_secs(3 * MINUTE as u64));
    let since = if req.id == idx.id { req.since } else { 0 };
    let answer = Payload {
        paths: idx.files.keys().cloned().collect(),
        files: idx
            .files
            .into_values()
            .filter(|f| f.generation > since)
            .collect(),
        id: idx.id,
        generation: idx.generation,
        meta: idx.meta,
        ag_models: idx.ag_models,
        timeline: timeline(),
        host: paths::hostname(),
    };
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&gob::encode(&answer))?;
    Ok(gz.finish()?)
}

/// The copy of a host's index kept on this machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteCache {
    pub name: String,
    pub ssh: String,
    pub synced: Time,
    pub ok: bool,
    pub message: String,
    generation: u64,
    index: Option<Index>,
    pub timeline: Vec<TimelineEntry>,
    host: String,
}

gob_struct!(RemoteCache {
    "Name" => name, "SSH" => ssh, "Synced" => synced, "OK" => ok, "Message" => message,
    "Gen" => generation, "Index" => index, "Timeline" => timeline, "Host" => host,
});

fn path(name: &str) -> PathBuf {
    dir().join("remotes").join(format!("{name}.gob"))
}

impl RemoteCache {
    /// The cached index of a remote, empty when it was never pulled.
    pub fn load(name: &str) -> RemoteCache {
        let saved = fsutil::read(&path(name)).and_then(|data| gob::decode::<RemoteCache>(&data));
        let mut cache = saved.unwrap_or_else(|_| RemoteCache {
            name: name.into(),
            ..RemoteCache::default()
        });
        if cache
            .index
            .as_ref()
            .is_none_or(|idx| idx.version != INDEX_VERSION)
        {
            cache.index = Some(Index {
                id: String::new(),
                ..Index::new()
            });
            cache.generation = 0;
        }
        cache
    }

    /// The caches of every configured remote.
    pub fn load_all() -> Vec<RemoteCache> {
        Config::load()
            .remotes
            .iter()
            .map(|r| RemoteCache::load(&r.name))
            .collect()
    }

    pub fn index(&self) -> &Index {
        self.index.as_ref().expect("a loaded cache has an index")
    }

    fn save(&self) -> Result<()> {
        fsutil::write_atomic(&path(&self.name), &gob::encode(self), 0o600)
    }

    fn apply(&mut self, answer: Payload) {
        let known = self.index.take().filter(|idx| idx.id == answer.id);
        let mut idx = known.unwrap_or_else(|| Index {
            id: answer.id,
            ..Index::new()
        });
        self.ok = true;
        self.message = format!("{} files updated", answer.files.len());
        idx.files
            .extend(answer.files.into_iter().map(|f| (f.path.clone(), f)));
        let keep: HashSet<String> = answer.paths.into_iter().collect();
        idx.files.retain(|path, _| keep.contains(path));
        idx.meta = answer.meta;
        idx.ag_models = answer.ag_models;
        idx.generation = answer.generation;
        self.index = Some(idx);
        self.generation = answer.generation;
        self.timeline = answer.timeline;
        self.host = answer.host;
    }
}

/// Refreshes the cached index of one remote over SSH. A failure is recorded in
/// the cache too.
pub fn pull(ctx: &Ctx, r: &Remote, timeout: Duration) -> Result<()> {
    let mut cache = RemoteCache::load(&r.name);
    cache.ssh.clone_from(&r.ssh);
    let req = Request {
        id: cache.index().id.clone(),
        since: cache.generation,
    };
    let answer = ask(ctx, r, &req, timeout);
    cache.synced = Time::now();
    match answer {
        Ok(answer) => {
            cache.apply(answer);
            cache.save()
        }
        Err(e) => {
            cache.ok = false;
            cache.message = format!("{e:#}");
            let _ = cache.save();
            Err(e)
        }
    }
}

fn ask(ctx: &Ctx, r: &Remote, req: &Request, timeout: Duration) -> Result<Payload> {
    let name = &r.name;
    let too_old = || {
        anyhow!(
            "dial on {name} is too old for token sync; update it with `dial remote install {name}`"
        )
    };
    let stdin = gojson::to_compact(req)?;
    let out = match remote::run(
        ctx,
        r,
        &["remote-agent", "tokens"],
        Some(stdin.as_bytes()),
        timeout,
    ) {
        Ok(out) => out,
        // What a dial without this command exits with.
        Err(e) if e.err.to_string().contains("exit status 2") => return Err(too_old()),
        Err(e) => return Err(e.err),
    };
    if out.is_empty() {
        return Err(anyhow!("no answer"));
    }
    let mut gz = GzDecoder::new(&out[..]);
    if gz.header().is_none() {
        return Err(too_old());
    }
    let mut data = Vec::new();
    gz.read_to_end(&mut data)
        .map_err(anyhow::Error::from)
        .and_then(|_| gob::decode(&data))
        .map_err(|e| anyhow!("bad answer from {name}: {e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::record::{CodexState, Rec, Source};
    use std::sync::Arc;

    fn file(path: &str, size: i64) -> FileEntry {
        FileEntry {
            path: path.into(),
            size,
            ..FileEntry::default()
        }
    }

    fn answer(id: &str, files: Vec<FileEntry>, paths: &[&str]) -> Payload {
        Payload {
            id: id.into(),
            generation: 7,
            files,
            paths: paths.iter().map(|p| p.to_string()).collect(),
            ..Payload::default()
        }
    }

    #[test]
    fn answers_update_the_copy() {
        let mut cache = RemoteCache::default();
        cache.apply(answer(
            "one",
            vec![file("/a", 1), file("/b", 1)],
            &["/a", "/b"],
        ));
        cache.apply(answer("one", vec![file("/b", 2)], &["/b"]));
        assert_eq!(
            cache
                .index()
                .files
                .values()
                .map(|f| (f.path.as_str(), f.size))
                .collect::<Vec<_>>(),
            [("/b", 2)]
        );
        assert_eq!(
            (
                cache.message.as_str(),
                cache.generation,
                cache.index().generation
            ),
            ("1 files updated", 7, 7)
        );
        // The host rebuilt its index: nothing known before counts.
        cache.apply(answer("two", vec![file("/c", 1)], &["/b", "/c"]));
        assert_eq!(cache.index().files.keys().collect::<Vec<_>>(), ["/c"]);
        assert_eq!(cache.index().id, "two");
    }

    /// A cache written by an earlier release, whose encoder was not this one.
    #[test]
    fn earlier_caches_are_readable() {
        let saved = include_bytes!("testdata/remote-cache.gob");
        let at = Time::parse("2026-12-20T09:30:00.123456789Z").unwrap();
        let model = "claude-opus-5-5".into();
        let transcript = FileEntry {
            path: "/home/x/.claude/projects/-app/s1.jsonl".into(),
            source: Source::ClaudeCode,
            size: 4096,
            mtime: 1_766_223_000_123_456_789,
            offset: 4000,
            generation: 7,
            app: "claude-cli".into(),
            session: "s1".into(),
            cwd: "/home/x/app".into(),
            title: "Größe ändern".into(),
            account: "claude:a/o".into(),
            entry: "cli".into(),
            cred: "login".into(),
            recs: vec![
                Rec {
                    id: 0xfedc_ba98_7654_3210,
                    ts: 1_766_223_000,
                    model: Arc::clone(&model),
                    input: 10,
                    cw5: 200,
                    cw1: 70_000,
                    cr: 1 << 33,
                    out: 5,
                    web: 2,
                    flags: 3,
                    n: 1,
                    ..Rec::default()
                },
                Rec {
                    ts: -5,
                    model,
                    rs: 1,
                    ..Rec::default()
                },
            ],
            ..FileEntry::default()
        };
        let rollout = FileEntry {
            path: "/home/x/.codex/sessions/rollout-1.jsonl".into(),
            source: Source::Codex,
            generation: 3,
            ssh_host: "root@box".into(),
            profile: "codex:work".into(),
            gone: true,
            codex: CodexState {
                model: "gpt-6.1-sol".into(),
                tier: "priority".into(),
                total: [100, 0, 0, 20, 5],
                per_response: true,
            },
            err: "unexpected EOF".into(),
            ..FileEntry::default()
        };
        let thread = SessMeta {
            title: "T".into(),
            account: "codex:u/a".into(),
            ssh_host: "h".into(),
            cwd: "/w".into(),
            model: "gpt-6.1-sol".into(),
            tokens: 1000,
            created: 1_766_000_000,
            updated: 1_766_000_001,
            source: "vscode".into(),
        };
        let want = RemoteCache {
            name: "box".into(),
            ssh: "root@box".into(),
            synced: at,
            ok: true,
            message: "2 files updated".into(),
            generation: 7,
            index: Some(Index {
                version: 5,
                id: "deadbeef00112233".into(),
                generation: 7,
                files: [transcript, rollout].map(|f| (f.path.clone(), f)).into(),
                ag_models: [(1032, "gemini-4-neon".into())].into(),
                meta: [("codex:t1".into(), thread)].into(),
                meta_stamp: [("/home/x/.codex/state_5.sqlite".into(), "1:2".into())].into(),
                meta_version: 2,
                updated: at,
            }),
            timeline: vec![TimelineEntry {
                at,
                target: "claude".into(),
                key: "claude:a/o".into(),
            }],
            host: "box.lan".into(),
        };
        let cache: RemoteCache = gob::decode(saved).unwrap();
        assert_eq!(cache, want);
        assert_eq!(cache.timeline[0].at.offset_secs(), 3600);
        assert_eq!(
            gob::decode::<RemoteCache>(&gob::encode(&want)).unwrap(),
            want
        );
    }
}
