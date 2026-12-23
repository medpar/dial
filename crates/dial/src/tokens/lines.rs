//! Line-by-line reading of logs that may be gigabytes long.

use std::io::{self, BufRead, BufReader, Read};

/// Feeds each complete line of `r` to `f`, without its line ending, and
/// returns how many bytes were consumed. A last line without a newline is only
/// parsed when `whole` is set: an append-only log may still be writing it.
pub fn each_line(r: impl Read, whole: bool, mut f: impl FnMut(&[u8])) -> (i64, io::Result<()>) {
    let mut r = BufReader::with_capacity(1 << 20, r);
    let mut line = Vec::new();
    let mut consumed = 0;
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) => return (consumed, Ok(())),
            Ok(_) => {}
            Err(e) => return (consumed, Err(e)),
        }
        match line.strip_suffix(b"\n") {
            Some(text) => {
                consumed += line.len() as i64;
                f(text.strip_suffix(b"\r").unwrap_or(text));
            }
            None if whole => {
                consumed += line.len() as i64;
                if !line.trim_ascii().is_empty() {
                    f(&line);
                }
            }
            None => return (consumed, Ok(())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, whole: bool) -> (i64, Vec<String>) {
        let mut lines = Vec::new();
        let (n, res) = each_line(text.as_bytes(), whole, |l| {
            lines.push(String::from_utf8_lossy(l).into_owned())
        });
        res.unwrap();
        (n, lines)
    }

    #[test]
    fn unfinished_lines_wait() {
        assert_eq!(
            read("a\r\n\nbc", false),
            (4, vec!["a".into(), String::new()])
        );
        assert_eq!(read("a\nbc", true), (4, vec!["a".into(), "bc".into()]));
        assert_eq!(read("a\n  ", true), (4, vec!["a".into()]));
        assert_eq!(read("", true), (0, vec![]));
        let long = "x".repeat(3 << 20);
        assert_eq!(
            read(&format!("{long}\ny\n"), false),
            ((3 << 20) + 3, vec![long, "y".into()])
        );
    }
}
