//! Read-only queries through the system's sqlite3 command.

use crate::ctx::Ctx;
use crate::exec;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub fn binary() -> Option<PathBuf> {
    exec::look_path("sqlite3")
        .or_else(|| Some(PathBuf::from("/usr/bin/sqlite3")).filter(|p| p.exists()))
}

fn run(ctx: &Ctx, db: &Path, format: &[&str], sql: &str, limit: Duration) -> (Vec<u8>, Result<()>) {
    let Some(bin) = binary() else {
        return (Vec::new(), Err(anyhow!("sqlite3 not found")));
    };
    let mut cmd = Command::new(bin);
    cmd.args(["-readonly", "-batch"])
        .args(format)
        .arg(db)
        .arg(sql);
    let (out, res) = exec::run(&ctx.with_timeout(limit), &mut cmd, None);
    let res = res.map_err(|e| match out.stderr_str().trim() {
        "" => anyhow!("{e}"),
        msg => anyhow!("{msg}"),
    });
    (out.stdout, res)
}

/// Rows as "a|b|c" lines, along with whatever was printed before a failure.
pub fn lines(ctx: &Ctx, db: &Path, sql: &str) -> (Vec<u8>, Result<()>) {
    run(
        ctx,
        db,
        &["-noheader", "-separator", "|"],
        sql,
        Duration::from_secs(60),
    )
}

/// A row by column name.
pub struct Row(HashMap<String, Value>);

impl Row {
    /// The column as text; "" when NULL or absent.
    pub fn str(&self, column: &str) -> String {
        match self.0.get(column) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => format!("{:.0}", n.as_f64().unwrap_or(0.0)),
            Some(other) => other.to_string(),
        }
    }

    /// The column as a whole number; 0 when it isn't one.
    pub fn int(&self, column: &str) -> i64 {
        match self.0.get(column) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) as i64,
            Some(Value::String(s)) => {
                let s = s.trim_start();
                let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
                let sign = usize::from(s.starts_with(['-', '+']));
                s[..sign + digits(&s[sign..])].parse().unwrap_or(0)
            }
            _ => 0,
        }
    }
}

/// `None` when the query failed.
pub fn rows(ctx: &Ctx, db: &Path, sql: &str) -> Option<Vec<Row>> {
    let (out, res) = run(ctx, db, &["-json"], sql, Duration::from_secs(30));
    res.ok()?;
    let text = String::from_utf8_lossy(&out);
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    let rows: Vec<HashMap<String, Value>> = serde_json::from_str(&text).ok()?;
    Some(rows.into_iter().map(Row).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn columns() {
        let row = Row(HashMap::from([
            ("n".into(), json!(1_796_119_200)),
            ("f".into(), json!(12.6)),
            ("s".into(), json!(" 42x")),
            ("z".into(), Value::Null),
        ]));
        assert_eq!(
            (row.str("n"), row.str("f"), row.str("z")),
            ("1796119200".into(), "13".into(), String::new())
        );
        assert_eq!(
            (row.int("n"), row.int("f"), row.int("s"), row.int("z")),
            (1_796_119_200, 12, 42, 0)
        );
    }
}
