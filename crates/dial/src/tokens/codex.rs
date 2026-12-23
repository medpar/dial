//! Codex (CLI, IDE extension, desktop app, exec, SDK) writes one rollout per
//! thread under ~/.codex/sessions/YYYY/MM/DD, zstd-compressed once a thread
//! goes idle. Usage appears as:
//!
//!   - token_usage_record (late 2026+): the usage of one response, keyed by
//!     response_id, plus the thread's running total;
//!   - event_msg/token_count (2025-10+): the thread's running total after each
//!     response, sometimes repeated.
//!
//! Records come from token_usage_record when present and otherwise from the
//! increase of the running total, so repeated token_count events never count
//! twice.

use super::json::{self, record, Raw};
use super::record::{hash_key, unix_time, FileEntry, ModelNames, Rec, FAST};
use memchr::memmem::Finder;

record!(Usage {
    "input_tokens" => input: i64,
    "cached_input_tokens" => cached: i64,
    "cache_write_input_tokens" => cache_write: i64,
    "output_tokens" => output: i64,
    "reasoning_output_tokens" => reasoning: i64,
});
record!(Line { "timestamp" => timestamp: String, "type" => kind: String, "payload" => payload: Raw });
record!(SessionMeta {
    "id" => id: String,
    "cwd" => cwd: String,
    "originator" => originator: String,
    "source" => source: Raw,
    "creator_user_id" => creator_user: String,
    "creator_account_id" => creator_account: String,
});
record!(Settings { "model" => model: String, "service_tier" => tier: String });
record!(Totals { "total_token_usage" => total: Option<Usage> });
record!(Event {
    "type" => kind: String,
    "info" => info: Option<Totals>,
    "thread_settings" => settings: Option<Settings>,
});
record!(Response { "response_id" => id: String, "usage" => usage: Option<Usage> });

const MARKERS: [&str; 5] = [
    r#""type":"session_meta""#,
    r#""type":"turn_context""#,
    r#""type":"token_usage_record""#,
    r#""token_count""#,
    r#""thread_settings_applied""#,
];

/// Input (cached included), cached, cache write, output (reasoning included)
/// and reasoning tokens.
type Counts = [i64; 5];

impl Usage {
    fn counts(&self) -> Counts {
        [
            self.input,
            self.cached,
            self.cache_write,
            self.output,
            self.reasoning,
        ]
    }
}

/// Counts as they have always been spelled inside record ids.
fn spell(c: &Counts) -> String {
    format!("[{} {} {} {} {}]", c[0], c[1], c[2], c[3], c[4])
}

pub struct Parser<'a> {
    file: &'a mut FileEntry,
    models: ModelNames,
    markers: [Finder<'static>; 5],
}

impl<'a> Parser<'a> {
    pub fn new(file: &'a mut FileEntry) -> Parser<'a> {
        Parser {
            file,
            models: ModelNames::default(),
            markers: MARKERS.map(Finder::new),
        }
    }

    pub fn line(&mut self, line: &[u8]) {
        // The type always comes early; what follows can be megabytes.
        let head = &line[..line.len().min(240)];
        if !self.markers.iter().any(|m| m.find(head).is_some()) {
            return;
        }
        let Some(Line {
            timestamp,
            kind,
            payload: Some(payload),
        }) = json::parse(line)
        else {
            return;
        };
        let payload = payload.get().as_bytes();
        match kind.as_str() {
            "session_meta" => self.session_meta(payload),
            "turn_context" => {
                if let Some(s) = json::parse(payload) {
                    self.settings(s);
                }
            }
            "token_usage_record" => {
                let Some(Response {
                    id,
                    usage: Some(usage),
                }) = json::parse(payload)
                else {
                    return;
                };
                let counts = usage.counts();
                let id = match id.as_str() {
                    "" => hash_key(&["cx-rec", &timestamp, &spell(&counts)]),
                    id => hash_key(&["cx-resp", id]),
                };
                self.file.codex.per_response = true;
                self.emit(id, &timestamp, counts);
            }
            "event_msg" => {
                let Some(event) = json::parse::<Event>(payload) else {
                    return;
                };
                match (event.kind.as_str(), event.settings, event.info) {
                    ("thread_settings_applied", Some(s), _) => self.settings(s),
                    ("token_count", _, Some(Totals { total: Some(total) })) => {
                        self.running_total(&timestamp, total.counts());
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn session_meta(&mut self, payload: &[u8]) {
        let Some(m) = json::parse::<SessionMeta>(payload) else {
            return;
        };
        let file = &mut *self.file;
        if file.session.is_empty() {
            file.session = m.id;
        }
        if file.cwd.is_empty() {
            file.cwd = m.cwd;
        }
        if file.entry.is_empty() {
            file.app = app(&m.originator, m.source.as_ref().map_or("", |s| s.get())).into();
            file.entry = m.originator;
        }
        if file.account.is_empty() && !m.creator_account.is_empty() {
            file.account = format!("codex:{}/{}", m.creator_user, m.creator_account);
        }
    }

    fn settings(&mut self, s: Settings) {
        if !s.model.is_empty() {
            self.file.codex.model = s.model;
        }
        if !s.tier.is_empty() {
            self.file.codex.tier = s.tier;
        }
    }

    fn running_total(&mut self, timestamp: &str, total: Counts) {
        let state = &mut self.file.codex;
        // Threads with per-response records keep a second running total that
        // drifts from this one; never mix the two.
        if state.per_response {
            return;
        }
        let previous = std::mem::replace(&mut state.total, total);
        // A total that went backwards is a new baseline: counting it would
        // count the whole thread again.
        if total[0] + total[3] < previous[0] + previous[3] {
            return;
        }
        let delta: Counts = std::array::from_fn(|i| (total[i] - previous[i]).max(0));
        if delta[0] + delta[3] > 0 {
            self.emit(
                hash_key(&["cx-total", timestamp, &spell(&total)]),
                timestamp,
                delta,
            );
        }
    }

    fn emit(
        &mut self,
        id: u64,
        timestamp: &str,
        [input, cached, cache_write, output, reasoning]: Counts,
    ) {
        let file = &mut *self.file;
        let mut uncached = input - cached - cache_write;
        if uncached < 0 {
            uncached = (input - cached).max(0);
        }
        let model = if file.codex.model.is_empty() {
            "codex-unknown"
        } else {
            &file.codex.model
        };
        let fast = matches!(file.codex.tier.to_lowercase().as_str(), "priority" | "fast");
        let r = Rec {
            id,
            ts: unix_time(timestamp),
            model: self.models.get(model),
            input: uncached,
            cw5: cache_write,
            cr: cached,
            out: output,
            rs: reasoning,
            flags: if fast { FAST } else { 0 },
            ..Rec::default()
        };
        if r.total() != 0 {
            file.recs.push(r);
        }
    }
}

/// Maps the logged originator to a dashboard app id. `source` is the raw
/// session source, which older versions logged instead.
fn app(originator: &str, source: &str) -> &'static str {
    let o = originator.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| o.contains(w));
    if has(&["desktop"]) {
        "codex-desktop"
    } else if has(&["vscode", "jetbrains", "ide"]) {
        "codex-ide"
    } else if has(&["exec"]) {
        "codex-exec"
    } else if has(&["sdk"]) {
        "codex-sdk"
    } else if has(&["chrome"]) {
        "codex-chrome"
    } else if has(&["cli", "tui"]) {
        "codex-cli"
    } else if !o.is_empty() {
        "codex-other"
    } else if source.to_lowercase().contains("vscode") {
        "codex-ide"
    } else {
        "codex-cli"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(lines: &[&str]) -> FileEntry {
        let mut f = FileEntry::default();
        let mut p = Parser::new(&mut f);
        lines.iter().for_each(|l| p.line(l.as_bytes()));
        f
    }

    #[test]
    fn per_response_records_win() {
        let f = feed(&[
            r#"{"timestamp":"2026-12-01T10:00:00Z","type":"session_meta","payload":{"id":"t1","cwd":"/Users/x/dial","originator":"Codex Desktop","creator_user_id":"user-1","creator_account_id":"acc-1"}}"#,
            r#"{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.4"}}"#,
            r#"{"timestamp":"2026-12-01T10:00:05Z","type":"token_usage_record","payload":{"response_id":"resp_1","usage":{"input_tokens":1000,"cached_input_tokens":800,"cache_write_input_tokens":0,"output_tokens":20,"reasoning_output_tokens":5,"total_tokens":1020}}}"#,
            // Running totals are ignored once per-response records exist.
            r#"{"timestamp":"2026-12-01T10:00:06Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":5000,"cached_input_tokens":800,"output_tokens":20,"reasoning_output_tokens":5,"total_tokens":5020}}}}"#,
        ]);
        assert_eq!(f.recs.len(), 1);
        let r = &f.recs[0];
        assert_eq!(
            (r.input, r.cr, r.out, r.rs, r.model.as_ref()),
            (200, 800, 20, 5, "gpt-5.4")
        );
        assert_eq!(
            (f.account.as_str(), f.app.as_str()),
            ("codex:user-1/acc-1", "codex-desktop")
        );
    }

    #[test]
    fn running_totals() {
        let count = |ts: &str, input: i64, cached: i64, out: i64| {
            format!(
                r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{out},"reasoning_output_tokens":0,"total_tokens":{}}}}}}}}}"#,
                input + out
            )
        };
        let lines = [
            r#"{"timestamp":"2026-12-01T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.3-codex"}}"#.to_string(),
            count("2026-12-01T10:00:01Z", 100, 0, 10),
            count("2026-12-01T10:00:02Z", 100, 0, 10), // repeated total: nothing new
            count("2026-12-01T10:00:03Z", 300, 150, 30),
            count("2026-12-01T10:00:04Z", 50, 0, 5), // reset: new baseline, nothing counted
            count("2026-12-01T10:00:05Z", 80, 0, 9),
        ];
        let f = feed(&lines.each_ref().map(String::as_str));
        let sum = |get: fn(&Rec) -> i64| f.recs.iter().map(get).sum::<i64>();
        assert_eq!(
            (sum(|r| r.input), sum(|r| r.cr), sum(|r| r.out)),
            (100 + 50 + 30, 150, 10 + 20 + 4)
        );
    }

    #[test]
    fn apps() {
        for (originator, source, want) in [
            ("codex_vscode", "", "codex-ide"),
            ("codex_exec", "", "codex-exec"),
            ("codex_cli_rs", "", "codex-cli"),
            ("", r#""VSCode""#, "codex-ide"),
            ("", r#"{"subagent":"review"}"#, "codex-cli"),
            ("something", "", "codex-other"),
        ] {
            assert_eq!(app(originator, source), want, "{originator} {source}");
        }
    }
}
