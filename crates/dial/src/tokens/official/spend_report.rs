//! Spend report CSVs exported from claude.ai, whose columns vary between plans
//! and over time.

use super::official_dir;
use crate::fsutil;
use crate::gojson::is_zero_i64;
use crate::time::Time;
use crate::tokens::calendar::day_number;
use crate::tokens::csv;
use crate::tokens::json::repair;
use crate::tokens::record::random_id;
use crate::vault::eq_fold;
use anyhow::{bail, Result};
use regex_lite::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One imported report.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SpendReport {
    pub id: String,
    pub file: String,
    #[serde(rename = "imported_at")]
    pub imported: Time,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to: String,
    pub rows: Vec<SpendRow>,
    pub totals: SpendRow,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
}

/// One user × product × model line of a report.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpendRow {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub day: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub product: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub requests: i64,
    pub input: i64,
    pub output: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub cache_read: i64,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub cache_write: i64,
    pub net_usd: f64,
    pub gross_usd: f64,
}

fn path() -> PathBuf {
    official_dir().join("imports.json")
}

pub fn imports() -> Vec<SpendReport> {
    fsutil::read_json(&path()).unwrap_or_default()
}

pub fn remove_import(id: &str) -> Result<()> {
    let mut list = imports();
    let before = list.len();
    list.retain(|r| r.id != id);
    if list.len() == before {
        bail!("no import {id:?}");
    }
    fsutil::write_json(&path(), &list, 0o600)
}

/// Parses an exported report and stores it. `from` and `to` (YYYY-MM-DD) name
/// the period when the file has no date column.
pub fn import(file: &Path, from: &str, to: &str) -> Result<SpendReport> {
    let mut report = parse(&repair(&fsutil::read(file)?, 1))?;
    report.id = random_id()[..8].into();
    report.file = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    report.imported = Time::now();
    if report.from.is_empty() {
        report.from = from.into();
    }
    if report.to.is_empty() {
        report.to = to.into();
    }
    if report.from.is_empty() && report.to.is_empty() {
        let date = Regex::new(r"\d{4}-\d{2}-\d{2}").expect("date pattern");
        let dates: Vec<&str> = date.find_iter(&report.file).map(|m| m.as_str()).collect();
        if let [first, .., last] = dates[..] {
            (report.from, report.to) = (normalize_date(first), normalize_date(last));
        }
    }
    let mut list = imports();
    list.push(report.clone());
    fsutil::write_json(&path(), &list, 0o600)?;
    Ok(report)
}

/// Finds the columns of a report by what their headers mention.
struct Header(Vec<String>);

impl Header {
    fn new(row: &[String]) -> Header {
        let normalize = |h: &String| {
            let h = h
                .strip_prefix('\u{feff}')
                .unwrap_or(h)
                .trim()
                .to_lowercase();
            h.replace(['_', '-', '(', ')'], " ")
        };
        Header(row.iter().map(normalize).collect())
    }

    fn position(&self, matches: impl Fn(&str) -> bool) -> Option<usize> {
        self.0.iter().position(|h| matches(h))
    }

    /// The first column mentioning any of `words`.
    fn any(&self, words: &[&str]) -> Option<usize> {
        self.position(|h| words.iter().any(|w| h.contains(w)))
    }
}

fn parse(text: &str) -> Result<SpendReport> {
    let rows = csv::read(text);
    let [head, rows @ ..] = &rows[..] else {
        bail!("the file has no data rows")
    };
    if rows.is_empty() {
        bail!("the file has no data rows");
    }
    let h = Header::new(head);
    let day = h.any(&["date", "day", "period", "month"]);
    let user = h.any(&["email", "user", "member", "name"]);
    let product = h.any(&["product", "surface", "source"]);
    let model = h.any(&["model"]);
    let requests = h.any(&["request", "messages"]);
    let input = h.any(&["prompt", "input"]);
    let output = h.any(&["completion", "output"]);
    let cache_read = h.position(|h| h.contains("cache") && h.contains("read"));
    let cache_write =
        h.position(|h| h.contains("cache") && (h.contains("write") || h.contains("creation")));
    let net = h.any(&["net"]);
    let gross = h.any(&["gross"]).or_else(|| {
        h.position(|h| {
            !h.contains("net") && ["cost", "spend", "amount"].iter().any(|w| h.contains(w))
        })
    });
    if [input, output, net, gross].iter().all(Option::is_none) {
        bail!("no token or spend columns found (expected e.g. prompt_tokens, completion_tokens, net_spend_usd)");
    }

    let mut report = SpendReport {
        columns: head.clone(),
        ..SpendReport::default()
    };
    for row in rows {
        if let [only] = &row[..] {
            if only.trim().is_empty() {
                continue;
            }
        }
        let get = |i: Option<usize>| i.and_then(|i| row.get(i)).map_or("", |v| v.trim());
        let r = SpendRow {
            day: normalize_date(get(day)),
            user: get(user).into(),
            product: get(product).into(),
            model: get(model).into(),
            requests: parse_count(get(requests)),
            input: parse_count(get(input)),
            output: parse_count(get(output)),
            cache_read: parse_count(get(cache_read)),
            cache_write: parse_count(get(cache_write)),
            net_usd: parse_money(get(net)),
            gross_usd: parse_money(get(gross)),
        };
        if eq_fold(&r.user, "total") || eq_fold(&r.model, "total") {
            continue;
        }
        report.totals.add(&r);
        if !r.day.is_empty() {
            if report.from.is_empty() || r.day < report.from {
                report.from.clone_from(&r.day);
            }
            if r.day > report.to {
                report.to.clone_from(&r.day);
            }
        }
        report.rows.push(r);
    }
    if report.rows.is_empty() {
        bail!("the file has no usable rows");
    }
    Ok(report)
}

impl SpendRow {
    fn add(&mut self, r: &SpendRow) {
        self.requests += r.requests;
        self.input += r.input;
        self.output += r.output;
        self.cache_read += r.cache_read;
        self.cache_write += r.cache_write;
        self.net_usd += r.net_usd;
        self.gross_usd += r.gross_usd;
    }
}

fn parse_count(s: &str) -> i64 {
    s.replace([',', ' ', '_'], "")
        .parse::<f64>()
        .map_or(0, |v| v as i64)
}

fn parse_money(s: &str) -> f64 {
    let s = s
        .replace(['$', '€', ',', ' '], "")
        .replace("USD", "")
        .replace("usd", "");
    s.parse().unwrap_or(0.0)
}

/// YYYY-MM-DD for any of the date formats seen in reports; "" for anything
/// else. A bare month means its first day.
fn normalize_date(s: &str) -> String {
    let s = s.trim();
    let day = |candidate: String| day_number(&candidate).map(|_| candidate);
    let part = |range| s.get(range).unwrap_or_default();
    let guess = match (s.len(), s.as_bytes().get(4), s.as_bytes().get(2)) {
        (10, Some(b'/'), _) if &s[7..8] == "/" => {
            day(format!("{}-{}-{}", part(0..4), part(5..7), part(8..10)))
        }
        (10, _, Some(b'/')) if part(5..6) == "/" => {
            day(format!("{}-{}-{}", part(6..10), part(0..2), part(3..5)))
        }
        (8, ..) => day(format!("{}-{}-{}", part(0..4), part(4..6), part(6..8))),
        (7, ..) => day(format!("{s}-01")),
        _ => day(part(0..10).into()),
    };
    guess.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spend_report() {
        let text = "\u{feff}User Email,Product,Model,Requests,Prompt Tokens,Completion Tokens,Net Spend (USD),Gross Spend (USD)\n\
            a@x.com,Claude Code,claude-opus-5-5,10,\"1,000\",200,$1.50,2.00\n\
            b@x.com,Chat,claude-sonnet-5-5,5,500,100,0.25,0.30\n\
            Total,,,15,1500,300,1.75,2.30\n";
        let r = parse(text).unwrap();
        assert_eq!(r.rows.len(), 2);
        assert_eq!((r.totals.input, r.totals.output), (1500, 300));
        assert!((r.totals.net_usd - 1.75).abs() < 1e-9 && (r.totals.gross_usd - 2.30).abs() < 1e-9);
        let first = &r.rows[0];
        assert_eq!(
            (first.user.as_str(), first.model.as_str(), first.requests),
            ("a@x.com", "claude-opus-5-5", 10)
        );
    }

    #[test]
    fn periods_and_fallback_columns() {
        let r = parse("Month,Cost\n2026-11,3 USD\n12/05/2026,€2\n").unwrap();
        assert_eq!(
            (r.from.as_str(), r.to.as_str()),
            ("2026-11-01", "2026-12-05")
        );
        assert_eq!((r.totals.gross_usd, r.totals.net_usd), (5.0, 0.0));
        for (text, want) in [
            ("a,b\n", "the file has no data rows"),
            ("a,b\n1,2\n", "no token or spend columns found (expected e.g. prompt_tokens, completion_tokens, net_spend_usd)"),
            ("user,cost\ntotal,5\n", "the file has no usable rows"),
        ] {
            assert_eq!(parse(text).unwrap_err().to_string(), want);
        }
    }

    #[test]
    fn dates() {
        for (s, want) in [
            ("2026-12-01", "2026-12-01"),
            ("2026/12/01", "2026-12-01"),
            ("12/01/2026", "2026-12-01"),
            ("2026-12-01T10:00:00+02:00", "2026-12-01"),
            ("2026-12-01 10:00:00", "2026-12-01"),
            ("2026-12", "2026-12-01"),
            ("20261201", "2026-12-01"),
            ("13/01/2026", ""),
            ("yesterday", ""),
            ("", ""),
        ] {
            assert_eq!(normalize_date(s), want, "{s}");
        }
    }
}
