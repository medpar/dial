//! The apps' own session lists: titles, the account that ran a session, where
//! it ran and, for Codex, the thread's own token total.

use super::antigravity::file_uri_path;
use super::json::{self, record};
use super::record::SessMeta;
use super::roots::file_name;
use super::sqlite;
use crate::ctx::Ctx;
use crate::fsutil;
use std::path::Path;

/// Sessions found in one list, by the index's metadata key.
pub type Found = Vec<(String, SessMeta)>;

record!(SshConfig { "sshHost" => host: String });
record!(DesktopSession {
    "cliSessionId" => cli_session: String,
    "lastAssistantCliSessionId" => last_cli_session: String,
    "priorCliSessionIds" => prior: Vec<String>,
    "priorRemoteCliSessionIds" => prior_remote: Vec<String>,
    "title" => title: String,
    "cwd" => cwd: String,
    "model" => model: String,
    "createdAt" => created_at: i64,
    "lastActivityAt" => last_activity_at: i64,
    "sshConfig" => ssh: Option<SshConfig>,
});

/// One Claude Desktop Code-tab session record:
/// claude-code-sessions/<account uuid>/<org uuid>/local_<id>.json. It can span
/// several CLI sessions (resumes, reconnects to a server), and every one of
/// their transcripts belongs to it.
pub fn desktop_session(path: &Path) -> Found {
    let Some(d) = fsutil::read(path)
        .ok()
        .and_then(|data| json::parse::<DesktopSession>(&data))
    else {
        return Found::new();
    };
    if d.cli_session.is_empty() {
        return Found::new();
    }
    let dir = |up| path.ancestors().nth(up).map(file_name).unwrap_or_default();
    let (org, account) = (dir(1), dir(2));
    let meta = SessMeta {
        title: d.title,
        cwd: d.cwd,
        model: d.model,
        created: d.created_at / 1000,
        updated: d.last_activity_at / 1000,
        source: "claude-desktop".into(),
        account: if looks_uuid(&account) {
            format!("claude:{account}/{org}")
        } else {
            String::new()
        },
        ssh_host: d.ssh.map_or(String::new(), |s| s.host),
        ..SessMeta::default()
    };
    [d.cli_session, d.last_cli_session]
        .into_iter()
        .chain(d.prior)
        .chain(d.prior_remote)
        .filter(|id| !id.is_empty())
        .map(|id| (format!("claude:{id}"), meta.clone()))
        .collect()
}

pub fn looks_uuid(s: &str) -> bool {
    s.len() == 36 && s.matches('-').count() == 4
}

/// Codex's thread table. `None` when it can't be read.
pub fn codex_threads(ctx: &Ctx, db: &Path) -> Option<Found> {
    let mut out = Found::new();
    for r in sqlite::rows(ctx, db, "SELECT * FROM threads")? {
        let id = r.str("id");
        if id.is_empty() {
            continue;
        }
        let mut title = [r.str("title"), r.str("name")]
            .into_iter()
            .find(|t| !t.is_empty());
        let title = title
            .take()
            .unwrap_or_else(|| first_line(&r.str("first_user_message"), 80));
        let account = match r.str("creator_account_id") {
            a if a.is_empty() => a,
            a => format!("codex:{}/{a}", r.str("creator_user_id")),
        };
        let meta = SessMeta {
            title,
            account,
            cwd: r.str("cwd"),
            model: r.str("model"),
            tokens: r.int("tokens_used"),
            created: r.int("created_at"),
            updated: r.int("updated_at"),
            source: r.str("source"),
            ..SessMeta::default()
        };
        out.push((format!("codex:{id}"), meta));
    }
    Some(out)
}

/// Antigravity's conversation list. `None` when it can't be read.
pub fn antigravity_summaries(ctx: &Ctx, db: &Path) -> Option<Found> {
    const SQL: &str =
        "SELECT conversation_id, title, workspace_uris, source, agent_name FROM conversation_summaries";
    let mut out = Found::new();
    for r in sqlite::rows(ctx, db, SQL)? {
        let id = r.str("conversation_id");
        if id.is_empty() {
            continue;
        }
        let meta = SessMeta {
            title: r.str("title"),
            source: r.str("source"),
            cwd: file_uri_path(first_workspace(&r.str("workspace_uris")).trim()),
            ..SessMeta::default()
        };
        out.push((format!("ag:{id}"), meta));
    }
    Some(out)
}

/// Workspaces are a JSON list or, in older versions, separated by commas.
fn first_workspace(list: &str) -> String {
    if let Some(first) = serde_json::from_str::<Vec<String>>(list)
        .ok()
        .and_then(|l| l.into_iter().next())
    {
        return first;
    }
    match list.find([',', '\n']) {
        Some(i) if i > 0 => list[..i].into(),
        _ => list.into(),
    }
}

/// The first line of `s`, cut to `n` characters.
fn first_line(s: &str, n: usize) -> String {
    let s = s.trim().split('\n').next().unwrap_or_default();
    if s.chars().count() > n {
        s.chars().take(n - 1).chain(['…']).collect()
    } else {
        s.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_workspaces() {
        assert_eq!(first_line("  one\ntwo", 80), "one");
        assert_eq!(first_line("abcdef", 4), "abc…");
        assert_eq!(first_workspace(r#"["file:///a","file:///b"]"#), "file:///a");
        assert_eq!(first_workspace("file:///a,file:///b"), "file:///a");
        assert_eq!(first_workspace(""), "");
    }

    #[test]
    fn desktop_sessions_cover_every_transcript() {
        let root = fsutil::mkdir_temp(&std::env::temp_dir(), "dial-meta-").unwrap();
        let account = "11111111-2222-3333-4444-555555555555";
        let path = root.join(account).join("org-1/local_x.json");
        let text = r#"{"cliSessionId":"s1","lastAssistantCliSessionId":"s2","priorCliSessionIds":["s1","s3"],"priorRemoteCliSessionIds":null,"title":"T","createdAt":1796119200123,"sshConfig":{"sshHost":"root@box"}}"#;
        fsutil::write_atomic(&path, text.as_bytes(), 0o600).unwrap();
        let found = desktop_session(&path);
        let keys: Vec<&str> = found.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["claude:s1", "claude:s2", "claude:s1", "claude:s3"]);
        let m = &found[0].1;
        assert_eq!(
            (m.account.clone(), m.created),
            (format!("claude:{account}/org-1"), 1_796_119_200)
        );
        assert_eq!(m.ssh_host, "root@box");
        fsutil::remove_all(&root).unwrap();
    }
}
