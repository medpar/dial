//! Antigravity (the app and the agy CLI) keeps one SQLite database per
//! conversation. Each generated step stores a protobuf whose field 9 is the
//! model call's usage (1 model number, 2 uncached input, 3 output, 4 cache
//! write, 5 cache read, 7 message id, 9 thinking, 11 response id);
//! gen_metadata maps the model number to its id ("gemini-4-neon").

use super::protowire::Message;
use super::record::{hash_key, ById, FileEntry, ModelNames, Rec};
use super::roots::file_name;
use super::sqlite;
use crate::ctx::Ctx;
use crate::vault::unhex;
use anyhow::Result;
use regex_lite::Regex;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::OnceLock;

const SQL: &str = "SELECT 'S', idx, hex(metadata) FROM steps WHERE metadata IS NOT NULL;
SELECT 'G', idx, hex(data) FROM gen_metadata;
SELECT 'T', 0, hex(data) FROM trajectory_metadata_blob LIMIT 1;";

/// Stands for a model whose name isn't known yet.
const NUMBERED: &str = "ag-enum:";

/// Fills `file` from one conversation and returns the model names it taught.
pub fn parse(ctx: &Ctx, file: &mut FileEntry) -> Result<BTreeMap<u64, String>> {
    let (out, res) = sqlite::lines(ctx, Path::new(&file.path), SQL);
    if out.is_empty() {
        res?;
    }
    let name = file_name(Path::new(&file.path));
    file.session = name.strip_suffix(".db").unwrap_or(&name).into();
    file.app = if file.path.contains("antigravity-cli") {
        "antigravity-cli"
    } else {
        "antigravity-app"
    }
    .into();

    let mut learned = BTreeMap::new();
    let mut models = ModelNames::default();
    let mut by_id: HashMap<u64, usize, ById> = HashMap::default();
    for line in String::from_utf8_lossy(&out).lines() {
        let mut parts = line.splitn(3, '|');
        let (Some(table), Some(idx), Some(blob)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(blob) = unhex(blob) else { continue };
        let Some(m) = Message::parse(&blob) else {
            continue;
        };
        match table {
            "G" => {
                let Some(g) = m.sub(1) else { continue };
                let (id, number) = (g.str(19), g.int(3) as u64);
                if !id.is_empty() && number != 0 {
                    prefer_name(learned.entry(number).or_default(), &id);
                }
            }
            "T" => {
                if let Some(t) = m.sub(1).filter(|_| file.cwd.is_empty()) {
                    file.cwd = file_uri_path(&t.str(1));
                }
            }
            "S" => {
                let Some(usage) = m.sub(9) else { continue };
                let mut r = Rec {
                    input: usage.int(2),
                    out: usage.int(3),
                    cw5: usage.int(4),
                    cr: usage.int(5),
                    rs: usage.int(9),
                    ts: m.sub(1).map_or(0, |t| t.int(1)),
                    ..Rec::default()
                };
                if r.total() == 0 {
                    continue;
                }
                let number = [usage.int(1), m.int(11)]
                    .into_iter()
                    .find(|n| *n != 0)
                    .unwrap_or(0) as u64;
                r.model = models.get(&format!("{NUMBERED}{number}"));
                // 9.7 is the model call's message id; field 12 of the step is
                // shared by every call of a turn, so it can't identify a call.
                let key = [usage.str(7), usage.str(11)]
                    .into_iter()
                    .find(|k| !k.is_empty());
                r.id = match key {
                    Some(key) => hash_key(&["ag", &key]),
                    None => hash_key(&["ag-step", &file.session, idx]),
                };
                if let Some(&i) = by_id.get(&r.id) {
                    let known = &mut file.recs[i];
                    known.merge(&r);
                    if known.ts == 0 {
                        known.ts = r.ts;
                    }
                    continue;
                }
                by_id.insert(r.id, file.recs.len());
                file.recs.push(r);
            }
            _ => {}
        }
    }
    Ok(learned)
}

/// One model number can be logged under several serving variants: keeps the
/// base name ("gemini-3.8-flash" over "gemini-3.8-flash-control").
pub fn prefer_name(current: &mut String, next: &str) {
    if current.is_empty() || (next.len(), next) < (current.len(), current.as_str()) {
        *current = next.into();
    }
}

/// Resolves a numbered model with the names learned so far.
pub fn model_name<'a>(model: &'a str, names: &[&BTreeMap<u64, String>]) -> Cow<'a, str> {
    let Some(number) = model.strip_prefix(NUMBERED) else {
        return model.into();
    };
    let number = number.parse().unwrap_or(0);
    match names.iter().find_map(|n| n.get(&number)) {
        Some(id) => canonical_model(id).into(),
        None => format!("antigravity-model-{number}").into(),
    }
}

/// Serving variants of one model are logged under their own ids
/// ("gemini-3.8-flash-control", "gemini-4-neon-h", "gemini-4-hydrogen-tiered-high",
/// "claude-opus-4-6-thinking"); they count as the model itself.
fn canonical_model(id: &str) -> String {
    static VARIANT: OnceLock<[Regex; 2]> = OnceLock::new();
    let [suffixes, letters] = VARIANT.get_or_init(|| {
        [
            r"(-(control|tiered|thinking|high|low|medium))+$",
            r"^(gemini-.*\d.*?)(-[a-z])+$",
        ]
        .map(|p| Regex::new(p).expect("variant pattern"))
    });
    let id = suffixes.replace(id, "");
    match letters.captures(&id) {
        Some(m) => m[1].to_string(),
        None => id.into_owned(),
    }
}

/// The path of a file:// address; anything else is returned as it is.
pub fn file_uri_path(uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file://") else {
        return uri.into();
    };
    let address = rest.split(['#', '?']).next().unwrap_or_default();
    let path = address.find('/').map_or("", |i| &address[i..]);
    unescape(path).unwrap_or_else(|| rest.into())
}

/// Decodes %XX escapes; `None` when one is malformed.
fn unescape(s: &str) -> Option<String> {
    let mut parts = s.split('%');
    let mut out = parts.next()?.as_bytes().to_vec();
    for part in parts {
        out.extend(unhex(part.get(..2)?)?);
        out.extend_from_slice(&part.as_bytes()[2..]);
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_models() {
        for (id, want) in [
            ("gemini-3.8-flash-control", "gemini-3.8-flash"),
            ("gemini-4-neon-h", "gemini-4-neon"),
            ("gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen"),
            ("gemini-3-flash-a", "gemini-3-flash"),
            ("claude-opus-4-6-thinking", "claude-opus-4-6"),
            ("gemini-2.5-flash-lite", "gemini-2.5-flash-lite"),
            ("gemini-pro-default", "gemini-pro-default"),
        ] {
            assert_eq!(canonical_model(id), want, "{id}");
        }
    }

    #[test]
    fn numbered_models() {
        let local = BTreeMap::from([(7, "gemini-4-neon-h".to_string())]);
        let none = BTreeMap::new();
        assert_eq!(model_name("ag-enum:7", &[&none, &local]), "gemini-4-neon");
        assert_eq!(
            model_name("ag-enum:8", &[&none, &local]),
            "antigravity-model-8"
        );
        assert_eq!(model_name("gpt-6", &[&local]), "gpt-6");
        let mut name = String::new();
        for next in [
            "gemini-3.8-flash-control",
            "gemini-3.8-flash",
            "gemini-3.8-flash-n",
        ] {
            prefer_name(&mut name, next);
        }
        assert_eq!(name, "gemini-3.8-flash");
    }

    #[test]
    fn file_addresses() {
        for (uri, want) in [
            ("file:///Users/x/My%20Dir", "/Users/x/My Dir"),
            ("file://host/a?q#f", "/a"),
            ("file:///bad%zz", "/bad%zz"),
            ("/plain", "/plain"),
            ("", ""),
        ] {
            assert_eq!(file_uri_path(uri), want, "{uri}");
        }
    }
}
