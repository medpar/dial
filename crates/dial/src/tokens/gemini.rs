//! Gemini CLI saves chats under ~/.gemini/tmp/<project>/chats as one JSON
//! document per session (older) or JSONL whose lines replace the message list
//! with {"$set":{"messages":[...]}} (newer). Each model reply carries tokens
//! {input (cached included), output, cached, thoughts, tool}.

use super::json::{self, record};
use super::record::{hash_key, unix_time, FileEntry, ModelNames, Rec};
use super::roots::file_name;
use crate::fsutil;
use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;

record!(Tokens {
    "input" => input: i64,
    "output" => output: i64,
    "cached" => cached: i64,
    "thoughts" => thoughts: i64,
    "tool" => tool: i64,
});
record!(Message {
    "id" => id: String,
    "timestamp" => timestamp: String,
    "type" => kind: String,
    "model" => model: String,
    "tokens" => tokens: Option<Tokens>,
});
record!(Update { "messages" => messages: Vec<Message> });
record!(Document {
    "sessionId" => session: String,
    "messages" => messages: Vec<Message>,
    "$set" => set: Option<Update>,
});

pub fn parse(file: &mut FileEntry) -> Result<()> {
    let path = Path::new(&file.path);
    let data = fsutil::read(path)?;
    file.app = "gemini-cli".into();
    let project = path.ancestors().nth(2).map(file_name).unwrap_or_default();
    if !is_hash(&project) {
        file.cwd = format!("gemini:{project}");
    }

    // The latest version of a message replaces earlier ones in place.
    let mut messages: Vec<(String, Message)> = Vec::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    let mut take = |text: &[u8]| {
        let Some(doc) = json::parse::<Document>(text) else {
            return;
        };
        if file.session.is_empty() {
            file.session = doc.session;
        }
        for m in doc
            .messages
            .into_iter()
            .chain(doc.set.into_iter().flat_map(|s| s.messages))
        {
            let key = if m.id.is_empty() { &m.timestamp } else { &m.id }.clone();
            match position.get(&key) {
                Some(&i) => messages[i].1 = m,
                None => {
                    position.insert(key.clone(), messages.len());
                    messages.push((key, m));
                }
            }
        }
    };
    if file.path.ends_with(".jsonl") {
        data.split(|&b| b == b'\n')
            .filter(|l| !l.trim_ascii().is_empty())
            .for_each(&mut take);
    } else {
        take(&data);
    }
    if file.session.is_empty() {
        file.session = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
    }

    let mut models = ModelNames::default();
    for (key, m) in messages {
        let Some(t) = m.tokens.filter(|_| m.kind == "gemini") else {
            continue;
        };
        let r = Rec {
            id: hash_key(&["gm", &file.session, &key]),
            ts: unix_time(&m.timestamp),
            model: models.get(if m.model.is_empty() {
                "gemini-unknown"
            } else {
                &m.model
            }),
            input: (t.input - t.cached).max(0) + t.tool,
            cr: t.cached,
            out: t.output + t.thoughts,
            rs: t.thoughts,
            ..Rec::default()
        };
        if r.total() != 0 {
            file.recs.push(r);
        }
    }
    Ok(())
}

/// Projects without a name are stored under the hash of their path.
fn is_hash(dir: &str) -> bool {
    (40..=64).contains(&dir.len()) && dir.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(name: &str, text: &str) -> FileEntry {
        let dir = fsutil::mkdir_temp(&std::env::temp_dir(), "dial-gemini-").unwrap();
        let path = dir.join("myproj/chats").join(name);
        fsutil::write_atomic(&path, text.as_bytes(), 0o600).unwrap();
        let mut f = FileEntry {
            path: path.to_string_lossy().into_owned(),
            ..FileEntry::default()
        };
        parse(&mut f).unwrap();
        fsutil::remove_all(&dir).unwrap();
        f
    }

    #[test]
    fn document() {
        let f = parse_text(
            "session-1.json",
            r#"{"sessionId":"g1","messages":[
                {"id":"m1","type":"user","content":"hi","timestamp":"2026-12-01T10:00:00Z"},
                {"id":"m2","type":"gemini","model":"gemini-2.5-pro","timestamp":"2026-12-01T10:00:01Z","tokens":{"input":1000,"output":50,"cached":400,"thoughts":20,"tool":5}}
            ]}"#,
        );
        assert_eq!(f.recs.len(), 1);
        let r = &f.recs[0];
        assert_eq!((r.input, r.cr, r.out, r.rs), (605, 400, 70, 20));
        assert_eq!(
            (f.session.as_str(), f.cwd.as_str()),
            ("g1", "gemini:myproj")
        );
    }

    #[test]
    fn updates_replace_messages() {
        let f = parse_text(
            "session-2.jsonl",
            concat!(
                r#"{"kind":"main"}"#,
                "\n",
                r#"{"$set":{"messages":[{"id":"a","type":"gemini","tokens":{"input":1,"output":1}}]}}"#,
                "\n\n",
                r#"{"$set":{"messages":[{"id":"a","type":"gemini","tokens":{"input":1,"output":9}},{"timestamp":"2026-12-01T10:00:00Z","type":"gemini","model":"x","tokens":{"output":2}}]}}"#,
            ),
        );
        assert_eq!(f.recs.iter().map(|r| r.out).collect::<Vec<_>>(), [9, 2]);
        assert_eq!(
            (f.session.as_str(), f.recs[0].model.as_ref()),
            ("session-2", "gemini-unknown")
        );
    }
}
