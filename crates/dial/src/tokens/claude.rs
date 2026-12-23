//! Claude Code (CLI, IDE and the Claude Desktop Code tab) writes one JSONL
//! transcript per session under ~/.claude/projects. Every assistant line
//! carries the API usage of its message; a streamed message is written once
//! per content block with the same message id, and resumed sessions copy
//! earlier messages into a new file, so records are keyed by message id +
//! request id and merged with the largest counts.

use super::json::{self, record};
use super::record::{hash_key, unix_time, ById, FileEntry, ModelNames, Rec, FAST, SIDE, US_ONLY};
use memchr::memmem::Finder;
use std::collections::HashMap;
use std::path::Path;

record!(CacheCreation {
    "ephemeral_5m_input_tokens" => five_minutes: i64,
    "ephemeral_1h_input_tokens" => one_hour: i64,
});
record!(OutputDetails { "thinking_tokens" => thinking: i64 });
record!(ServerTools { "web_search_requests" => web_searches: i64 });
record!(Usage {
    "input_tokens" => input: i64,
    "cache_creation_input_tokens" => cache_creation_total: i64,
    "cache_read_input_tokens" => cache_read: i64,
    "output_tokens" => output: i64,
    "cache_creation" => cache_creation: Option<CacheCreation>,
    "output_tokens_details" => output_details: Option<OutputDetails>,
    "server_tool_use" => server_tools: Option<ServerTools>,
    "speed" => speed: String,
    "inference_geo" => inference_geo: String,
});
record!(Message { "id" => id: String, "model" => model: String, "usage" => usage: Option<Usage> });
record!(Line {
    "type" => kind: String,
    "sessionId" => session: String,
    "cwd" => cwd: String,
    "entrypoint" => entrypoint: String,
    "isSidechain" => sidechain: bool,
    "timestamp" => timestamp: String,
    "requestId" => request: String,
    "uuid" => uuid: String,
    "message" => message: Option<Message>,
    "ownerAccountUuid" => owner_account: String,
    "ownerOrganizationUuid" => owner_org: String,
    "credential" => credential: String,
    "customTitle" => custom_title: String,
    "agentName" => agent_name: String,
    "summary" => summary: String,
});

/// Line types worth decoding that carry no usage.
const META_TYPES: [&[u8]; 5] = [
    b"bridge-session\"",
    b"api-request-route\"",
    b"custom-title\"",
    b"agent-name\"",
    b"summary\"",
];

pub struct Parser<'a> {
    file: &'a mut FileEntry,
    by_id: HashMap<u64, usize, ById>,
    models: ModelNames,
    usage_key: Finder<'static>,
}

impl<'a> Parser<'a> {
    pub fn new(file: &'a mut FileEntry) -> Parser<'a> {
        let path = Path::new(&file.path);
        if file.session.is_empty() {
            file.session = session_of(path);
        }
        if file.ssh_host.is_empty() && name(project_dir(path)).starts_with("ssh-") {
            file.ssh_host = "?".into();
        }
        let by_id = file
            .recs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.id != 0)
            .map(|(i, r)| (r.id, i))
            .collect();
        Parser {
            file,
            by_id,
            models: ModelNames::default(),
            usage_key: Finder::new(b"\"usage\""),
        }
    }

    /// Most lines are prompts and tool results without usage: those are told
    /// apart without decoding them.
    fn is_relevant(&self, line: &[u8]) -> bool {
        line.strip_prefix(b"{\"type\":\"")
            .is_some_and(|rest| META_TYPES.iter().any(|t| rest.starts_with(t)))
            || self.usage_key.find(line).is_some()
    }

    pub fn line(&mut self, line: &[u8]) {
        if !self.is_relevant(line) {
            return;
        }
        let Some(l) = json::parse::<Line>(line) else {
            return;
        };
        let file = &mut *self.file;
        match l.kind.as_str() {
            "bridge-session" => {
                if !l.owner_account.is_empty() && file.account.is_empty() {
                    file.account = format!("claude:{}/{}", l.owner_account, l.owner_org);
                }
            }
            "api-request-route" => {
                let credential = l.credential.to_lowercase();
                if l.credential == "login" {
                    if file.cred.is_empty() {
                        file.cred = l.credential;
                    }
                } else if credential.contains("api") || credential.contains("key") {
                    file.cred = "api".into();
                }
            }
            "custom-title" => {
                if !l.custom_title.is_empty() {
                    file.title = l.custom_title;
                }
            }
            "agent-name" => set_once(&mut file.title, l.agent_name),
            "summary" => set_once(&mut file.title, l.summary),
            "assistant" => self.reply(l),
            _ => {}
        }
    }

    fn reply(&mut self, l: Line) {
        let file = &mut *self.file;
        set_once(&mut file.session, l.session);
        set_once(&mut file.cwd, l.cwd);
        if file.entry.is_empty() && !l.entrypoint.is_empty() {
            file.app = app(&l.entrypoint);
            file.entry = l.entrypoint;
        }
        let Some(Message {
            id,
            model,
            usage: Some(u),
        }) = l.message
        else {
            return;
        };
        if model.is_empty() || model == "<synthetic>" {
            return;
        }
        let mut r = Rec {
            ts: unix_time(&l.timestamp),
            model: self.models.get(&model),
            input: u.input,
            cw5: u.cache_creation_total,
            cr: u.cache_read,
            out: u.output,
            rs: u.output_details.map_or(0, |d| d.thinking),
            web: u.server_tools.map_or(0, |s| s.web_searches as i32),
            ..Rec::default()
        };
        if let Some(c) = u.cache_creation.filter(|c| c.five_minutes + c.one_hour > 0) {
            let unsplit = (u.cache_creation_total - c.five_minutes - c.one_hour).max(0);
            (r.cw5, r.cw1) = (c.five_minutes + unsplit, c.one_hour);
        }
        for (set, flag) in [
            (u.speed == "fast", FAST),
            (u.inference_geo == "us", US_ONLY),
            (l.sidechain, SIDE),
        ] {
            if set {
                r.flags |= flag;
            }
        }
        if r.total() == 0 && r.web == 0 {
            return;
        }
        if !id.is_empty() {
            r.id = hash_key(&["cc", &id, &l.request]);
        } else if !l.uuid.is_empty() {
            r.id = hash_key(&["cc-line", &l.uuid]);
        }
        if r.id != 0 {
            if let Some(&i) = self.by_id.get(&r.id) {
                file.recs[i].merge(&r);
                return;
            }
            self.by_id.insert(r.id, file.recs.len());
        }
        file.recs.push(r);
    }
}

fn set_once(slot: &mut String, value: String) {
    if slot.is_empty() {
        *slot = value;
    }
}

fn name(p: &Path) -> String {
    super::roots::file_name(p)
}

/// A transcript is <project>/<session>.jsonl or, for a subagent,
/// <project>/<session>/subagents/<agent>.jsonl.
fn session_dir(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|dir| name(dir) == "subagents")
        .and_then(Path::parent)
}

/// The ~/.claude/projects/<dir> that holds a transcript.
fn project_dir(path: &Path) -> &Path {
    session_dir(path)
        .unwrap_or(path)
        .parent()
        .unwrap_or(Path::new(""))
}

fn session_of(path: &Path) -> String {
    match session_dir(path) {
        Some(dir) => name(dir),
        None => {
            let file = name(path);
            file.strip_suffix(".jsonl").unwrap_or(&file).into()
        }
    }
}

/// Maps the logged entrypoint to a dashboard app id.
fn app(entry: &str) -> String {
    match entry {
        "claude-desktop" | "desktop" => "claude-desktop",
        "cli" => "claude-cli",
        "claude-vscode" | "vscode" | "jetbrains" | "claude-jetbrains" => "claude-ide",
        "sdk-ts" | "sdk-py" | "sdk-cli" | "sdk" => "claude-sdk",
        "remote" | "claude-remote" | "web" => "claude-web",
        _ => return format!("claude-{}", entry.strip_prefix("claude-").unwrap_or(entry)),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(file: &mut FileEntry, lines: &[&str]) {
        let mut p = Parser::new(file);
        lines.iter().for_each(|l| p.line(l.as_bytes()));
    }

    #[test]
    fn streamed_replies_merge() {
        let mut f = FileEntry {
            path: "/Users/x/.claude/projects/-Users-x-dial/abc.jsonl".into(),
            ..FileEntry::default()
        };
        feed(
            &mut f,
            &[
                r#"{"type":"bridge-session","sessionId":"s1","ownerAccountUuid":"acct-1","ownerOrganizationUuid":"org-1"}"#,
                r#"{"type":"custom-title","customTitle":"Token dashboard"}"#,
                r#"{"type":"user","message":{"role":"user","content":"hi"},"timestamp":"2026-12-01T10:00:00Z"}"#,
                r#"{"type":"assistant","sessionId":"s1","cwd":"/Users/x/dial","entrypoint":"claude-desktop","timestamp":"2026-12-01T10:00:01Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"cache_read_input_tokens":1000,"output_tokens":5}}}"#,
                // The same response streamed again with a larger output count: merged, not added.
                r#"{"type":"assistant","sessionId":"s1","cwd":"/Users/x/dial","entrypoint":"claude-desktop","timestamp":"2026-12-01T10:00:02Z","requestId":"req_1","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"cache_read_input_tokens":1000,"output_tokens":50}}}"#,
                r#"{"type":"assistant","sessionId":"s1","timestamp":"2026-12-01T10:00:03Z","message":{"id":"msg_2","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}}}"#,
            ],
        );
        assert_eq!(f.recs.len(), 1);
        let r = &f.recs[0];
        assert_eq!(
            (r.input, r.cw5, r.cw1, r.cr, r.out),
            (10, 100, 200, 1000, 50)
        );
        assert_eq!(
            (f.account.as_str(), f.title.as_str()),
            ("claude:acct-1/org-1", "Token dashboard")
        );
        assert_eq!(
            (f.app.as_str(), f.session.as_str()),
            ("claude-desktop", "abc")
        );
    }

    #[test]
    fn null_members_and_flags() {
        let mut f = FileEntry {
            path: "/p/ssh-box/s9/subagents/agent-1.jsonl".into(),
            ..FileEntry::default()
        };
        feed(
            &mut f,
            &[
                r#"{"parentUuid":null,"isSidechain":true,"type":"assistant","uuid":"u1","timestamp":"2026-12-01T10:00:01.5Z","message":{"model":"m","usage":{"input_tokens":1,"cache_creation":null,"cache_creation_input_tokens":7,"server_tool_use":{"web_search_requests":2},"speed":"fast","inference_geo":null,"output_tokens":0}}}"#,
                r#"{"type":"api-request-route","credential":"login"}"#,
                r#"{"type":"api-request-route","credential":"apiKeyHelper"}"#,
                r#"{"type":"agent-name","agentName":"first"}"#,
                r#"{"type":"summary","summary":"second"}"#,
            ],
        );
        let r = &f.recs[0];
        assert_eq!(
            (r.id, r.ts, r.cw5, r.web),
            (hash_key(&["cc-line", "u1"]), 1_796_119_201, 7, 2)
        );
        assert_eq!(r.flags, FAST | SIDE);
        assert_eq!(
            (f.session.as_str(), f.ssh_host.as_str(), f.cred.as_str()),
            ("s9", "?", "api")
        );
        assert_eq!(f.title, "first");
    }

    #[test]
    fn apps() {
        for (entry, want) in [
            ("cli", "claude-cli"),
            ("sdk-py", "claude-sdk"),
            ("claude-slack", "claude-slack"),
            ("x", "claude-x"),
        ] {
            assert_eq!(app(entry), want);
        }
    }
}
