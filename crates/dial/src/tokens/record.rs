//! What the index stores: one record per model call, grouped by the log file it
//! came from.

use super::gob::{gob_struct, Gob, Reader, Schema, TypeId};
use crate::fsutil;
use crate::time::Time;
use crate::vault::hex;
use anyhow::Result;
use std::collections::BTreeMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// Fast mode or priority tier (premium price).
pub const FAST: u8 = 1 << 0;
/// Subagent or sidechain request.
pub const SIDE: u8 = 1 << 1;
/// Only a total was logged; the split is estimated.
pub const ESTIMATED: u8 = 1 << 2;
/// US-only inference (1.1x).
pub const US_ONLY: u8 = 1 << 3;

/// One model call or, for logs that only keep running totals, the increment
/// since the previous total.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rec {
    /// Dedupe key; 0 means always unique.
    pub id: u64,
    /// Unix seconds; 0 when the log had no usable time.
    pub ts: i64,
    pub model: Arc<str>,
    /// Uncached input tokens.
    pub input: i64,
    /// Cache writes at the 5-minute rate, or the only rate.
    pub cw5: i64,
    /// Cache writes at the 1-hour rate.
    pub cw1: i64,
    /// Cache reads.
    pub cr: i64,
    /// Output tokens, reasoning included.
    pub out: i64,
    /// Reasoning tokens, a subset of `out`.
    pub rs: i64,
    /// Server-side web searches.
    pub web: i32,
    pub flags: u8,
    /// Requests this record stands for; 0 means 1.
    pub n: i32,
}

gob_struct!(Rec {
    "ID" => id, "TS" => ts, "Model" => model, "In" => input, "CW5" => cw5, "CW1" => cw1, "CR" => cr,
    "Out" => out, "Rs" => rs, "Web" => web, "Flags" => flags, "N" => n,
});

impl Rec {
    /// How many model calls this record stands for.
    pub fn requests(&self) -> i64 {
        i64::from(self.n.max(1))
    }

    /// Every token the call moved through the model.
    pub fn total(&self) -> i64 {
        self.input + self.cw5 + self.cw1 + self.cr + self.out
    }

    /// Folds in another report of the same call: a streamed reply is logged
    /// several times with growing counts.
    pub fn merge(&mut self, other: &Rec) {
        self.input = self.input.max(other.input);
        self.cw5 = self.cw5.max(other.cw5);
        self.cw1 = self.cw1.max(other.cw1);
        self.cr = self.cr.max(other.cr);
        self.out = self.out.max(other.out);
        self.rs = self.rs.max(other.rs);
        self.web = self.web.max(other.web);
    }
}

/// A log format dial understands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    #[default]
    ClaudeCode,
    Codex,
    Antigravity,
    Gemini,
}

impl Source {
    const ALL: [Source; 4] = [
        Source::ClaudeCode,
        Source::Codex,
        Source::Antigravity,
        Source::Gemini,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Source::ClaudeCode => "claude-code",
            Source::Codex => "codex",
            Source::Antigravity => "antigravity",
            Source::Gemini => "gemini-cli",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::ClaudeCode => "Claude Code & Claude Desktop transcripts",
            Source::Codex => "Codex rollouts",
            Source::Antigravity => "Antigravity conversations",
            Source::Gemini => "Gemini CLI chats",
        }
    }
}

impl Gob for Source {
    fn describe(schema: &mut Schema) -> TypeId {
        String::describe(schema)
    }
    fn is_zero(&self) -> bool {
        false
    }
    fn encode(&self, out: &mut Vec<u8>) {
        self.id().to_string().encode(out);
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        let mut id = String::new();
        id.decode(wire, r)?;
        *self = Source::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or_default();
        Ok(())
    }
}

/// One log file, or one conversation database.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileEntry {
    pub path: String,
    pub source: Source,
    pub size: i64,
    /// Unix nanoseconds.
    pub mtime: i64,
    /// Bytes already parsed (append-only text logs).
    pub offset: i64,
    /// The index generation that last changed this entry.
    pub generation: u64,
    /// claude-desktop, claude-cli, codex-desktop, …
    pub app: String,
    pub session: String,
    pub cwd: String,
    pub title: String,
    /// The account key found in the file itself.
    pub account: String,
    /// Entrypoint or originator, as logged.
    pub entry: String,
    /// Set when the session ran on another machine over SSH.
    pub ssh_host: String,
    /// "login" (plan) or "api" when known.
    pub cred: String,
    /// "<provider>:<profile id>" when the file lives in a dial-managed home.
    pub profile: String,
    /// The app deleted the file; its records are kept.
    pub gone: bool,
    pub codex: CodexState,
    pub recs: Vec<Rec>,
    pub err: String,
}

/// Where a Codex rollout's parser stopped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodexState {
    pub model: String,
    pub tier: String,
    /// The last running total: input, cached, cache write, output, reasoning.
    pub total: [i64; 5],
    /// The thread logs per-response records, so running totals are ignored.
    pub per_response: bool,
}

gob_struct!(FileEntry {
    "Path" => path, "Source" => source, "Size" => size, "MTime" => mtime, "Offset" => offset,
    "Gen" => generation, "App" => app, "Session" => session, "CWD" => cwd, "Title" => title,
    "Account" => account, "Entry" => entry, "SSHHost" => ssh_host, "Cred" => cred,
    "Profile" => profile, "Gone" => gone, "CxModel" => codex.model, "CxTier" => codex.tier,
    "CxPrev" => codex.total, "CxRec" => codex.per_response, "Recs" => recs, "Err" => err,
});

/// What the apps' own session lists know about a session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessMeta {
    pub title: String,
    pub account: String,
    pub ssh_host: String,
    pub cwd: String,
    pub model: String,
    /// The thread's own token total (Codex).
    pub tokens: i64,
    pub created: i64,
    pub updated: i64,
    pub source: String,
}

gob_struct!(SessMeta {
    "Title" => title, "Account" => account, "SSHHost" => ssh_host, "CWD" => cwd, "Model" => model,
    "Tokens" => tokens, "Created" => created, "Updated" => updated, "Source" => source,
});

impl SessMeta {
    /// Overlays what `newer` knows.
    pub fn merge(&mut self, newer: &SessMeta) {
        for (mine, theirs) in [
            (&mut self.title, &newer.title),
            (&mut self.account, &newer.account),
            (&mut self.ssh_host, &newer.ssh_host),
            (&mut self.cwd, &newer.cwd),
            (&mut self.model, &newer.model),
            (&mut self.source, &newer.source),
        ] {
            if !theirs.is_empty() {
                mine.clone_from(theirs);
            }
        }
        self.tokens = self.tokens.max(newer.tokens);
        self.updated = self.updated.max(newer.updated);
        if newer.created != 0 && (self.created == 0 || newer.created < self.created) {
            self.created = newer.created;
        }
    }
}

/// The persisted scan state of one machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Index {
    pub version: i64,
    /// Random; changes when the index is rebuilt.
    pub id: String,
    pub generation: u64,
    pub files: BTreeMap<String, FileEntry>,
    /// Antigravity model number -> model id.
    pub ag_models: BTreeMap<u64, String>,
    /// By "claude:<session>", "codex:<thread>" or "ag:<conversation>".
    pub meta: BTreeMap<String, SessMeta>,
    /// Session list path -> size and mtime when last read.
    pub meta_stamp: BTreeMap<String, String>,
    pub meta_version: i64,
    pub updated: Time,
}

gob_struct!(Index {
    "Version" => version, "ID" => id, "Gen" => generation, "Files" => files, "AGModels" => ag_models,
    "Meta" => meta, "MetaStamp" => meta_stamp, "MetaVersion" => meta_version, "Updated" => updated,
});

pub const INDEX_VERSION: i64 = 5;

/// Changes when session metadata is read differently; a new value re-reads the
/// session lists without parsing any log again.
pub const META_VERSION: i64 = 2;

impl Index {
    pub fn new() -> Index {
        Index {
            version: INDEX_VERSION,
            id: random_id(),
            meta_version: META_VERSION,
            ..Index::default()
        }
    }

    pub fn records(&self) -> usize {
        self.files.values().map(|f| f.recs.len()).sum()
    }
}

pub fn random_id() -> String {
    let mut b = [0u8; 8];
    fsutil::random(&mut b);
    hex(&b)
}

/// Turns a dedupe key into a non-zero 64-bit id (FNV-1a). Ids are compared
/// across files, machines and releases, so this can never change.
pub fn hash_key(parts: &[&str]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for b in part.bytes().chain([0]) {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h.max(1)
}

/// Record ids are hashes already, so maps keyed by them needn't hash again.
#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, _: &[u8]) {
        unreachable!("only used for u64 keys")
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type ById = BuildHasherDefault<IdHasher>;

/// The Unix time of an RFC 3339 timestamp, 0 when there is none.
pub fn unix_time(s: &str) -> i64 {
    Time::parse(s).map_or(0, |t| t.unix())
}

/// Hands out one shared string per model name.
#[derive(Default)]
pub struct ModelNames(Vec<Arc<str>>);

impl ModelNames {
    pub fn get(&mut self, name: &str) -> Arc<str> {
        if let Some(known) = self.0.iter().find(|n| n.as_ref() == name) {
            return known.clone();
        }
        let name: Arc<str> = name.into();
        self.0.push(name.clone());
        name
    }
}
