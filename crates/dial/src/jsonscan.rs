//! Says what is wrong with a text that isn't JSON, and where it gave itself
//! away, in the words dial has always used.

use std::fmt::Write;

type Check = Result<(), String>;

struct Scan<'a> {
    data: &'a [u8],
    at: usize,
}

/// The first error in `data`, if there is any.
pub fn error(data: &[u8]) -> Option<String> {
    Scan { data, at: 0 }.document().err()
}

impl Scan<'_> {
    fn document(&mut self) -> Check {
        // Whether each thing around the current value is an object.
        let mut around = Vec::new();
        loop {
            match self.next()? {
                open @ (b'{' | b'[') => {
                    self.at += 1;
                    let (object, close) = (open == b'{', open + 2);
                    if self.next()? == close {
                        self.at += 1;
                    } else {
                        if object {
                            self.key()?;
                        }
                        around.push(object);
                        continue;
                    }
                }
                b'"' => self.text()?,
                b't' => self.word("true")?,
                b'f' => self.word("false")?,
                b'n' => self.word("null")?,
                b'-' | b'0'..=b'9' => self.number()?,
                _ => return self.invalid("looking for beginning of value"),
            }
            loop {
                let Some(&object) = around.last() else {
                    return match self.next() {
                        Ok(_) => self.invalid("after top-level value"),
                        Err(_) => Ok(()),
                    };
                };
                match self.next()? {
                    b',' => {
                        self.at += 1;
                        if object {
                            self.key()?;
                        }
                        break;
                    }
                    c if c == if object { b'}' } else { b']' } => {
                        self.at += 1;
                        around.pop();
                    }
                    _ if object => return self.invalid("after object key:value pair"),
                    _ => return self.invalid("after array element"),
                }
            }
        }
    }

    fn peek(&self) -> Result<u8, String> {
        let end = || "unexpected end of JSON input".to_string();
        self.data.get(self.at).copied().ok_or_else(end)
    }

    /// The next byte that isn't blank.
    fn next(&mut self) -> Result<u8, String> {
        while let b' ' | b'\t' | b'\r' | b'\n' = self.peek()? {
            self.at += 1;
        }
        self.peek()
    }

    /// The character here is wrong.
    fn invalid(&self, place: &str) -> Check {
        let rest = &self.data[self.at..];
        let n = (1..=rest.len().min(4)).find(|&n| std::str::from_utf8(&rest[..n]).is_ok());
        let shown = quoted(&rest[..n.unwrap_or(1)], '\'');
        Err(format!("invalid character {shown} {place}"))
    }

    /// A key and its colon.
    fn key(&mut self) -> Check {
        if self.next()? != b'"' {
            return self.invalid("looking for beginning of object key string");
        }
        self.text()?;
        if self.next()? != b':' {
            return self.invalid("after object key");
        }
        self.at += 1;
        Ok(())
    }

    fn text(&mut self) -> Check {
        self.at += 1;
        loop {
            match self.peek()? {
                b'"' => break,
                b'\\' => self.escape()?,
                0..=0x1f => return self.invalid("in string"),
                _ => self.at += 1,
            }
        }
        self.at += 1;
        Ok(())
    }

    fn escape(&mut self) -> Check {
        let rest = &self.data[self.at..];
        let (known, len) = match rest.get(1) {
            Some(b'u') => {
                let digits = &rest[2..rest.len().min(6)];
                (digits.iter().all(u8::is_ascii_hexdigit), 6)
            }
            Some(c) => (br#"bfnrt\/""#.contains(c), 2),
            None => (true, 2),
        };
        if known {
            self.at += len;
            return Ok(());
        }
        let shown = quoted(&rest[..rest.len().min(len)], '`');
        Err(format!("invalid escape sequence {shown} in string"))
    }

    fn word(&mut self, word: &str) -> Check {
        for c in word.chars() {
            if char::from(self.peek()?) != c {
                return self.invalid(&format!("in literal {word} (expecting '{c}')"));
            }
            self.at += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Check {
        self.at += usize::from(self.peek()? == b'-');
        if self.peek()? == b'0' {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Ok(b'.') {
            self.at += 1;
            self.digits()?;
        }
        if let Ok(b'e' | b'E') = self.peek() {
            self.at += 1;
            self.at += usize::from(matches!(self.peek()?, b'+' | b'-'));
            self.digits()?;
        }
        Ok(())
    }

    fn digits(&mut self) -> Check {
        if !self.peek()?.is_ascii_digit() {
            return self.invalid("in numeric literal");
        }
        while self.peek().is_ok_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        Ok(())
    }
}

/// `what` in quotes, with everything that can't be shown escaped.
fn quoted(what: &[u8], quote: char) -> String {
    let odd = |c: char| c.escape_debug().nth(1) == Some('u') || c.is_whitespace();
    let clear = |s: &str| !s.contains(|c: char| c == '`' || c.is_control() || odd(c));
    if quote == '`' {
        return match std::str::from_utf8(what) {
            Ok(s) if clear(s) => format!("`{s}`"),
            _ => quoted(what, '"'),
        };
    }
    let mut out = String::from(quote);
    for part in what.utf8_chunks() {
        for c in part.valid().chars() {
            let _ = match c {
                '\\' => write!(out, r"\\"),
                '\x07' => write!(out, r"\a"),
                '\x08' => write!(out, r"\b"),
                '\x0b' => write!(out, r"\v"),
                '\x0c' => write!(out, r"\f"),
                '\n' => write!(out, r"\n"),
                '\r' => write!(out, r"\r"),
                '\t' => write!(out, r"\t"),
                _ if c == quote => write!(out, r"\{c}"),
                _ if c.is_ascii_control() => write!(out, r"\x{:02x}", c as u32),
                _ if odd(c) && c != ' ' => write!(out, r"\u{:04x}", c as u32),
                _ => write!(out, "{c}"),
            };
        }
        for b in part.invalid() {
            let _ = write!(out, r"\x{b:02x}");
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::error;

    #[test]
    fn names_the_first_wrong_character() {
        for (text, want) in [
            (
                "[1,]",
                "invalid character ']' looking for beginning of value",
            ),
            (
                "{'a':1}",
                r"invalid character '\'' looking for beginning of object key string",
            ),
            ("{\"a\" 1}", "invalid character '1' after object key"),
            (
                "{\"a\":1 \"b\"",
                "invalid character '\"' after object key:value pair",
            ),
            ("[1 2]", "invalid character '2' after array element"),
            ("{} x", "invalid character 'x' after top-level value"),
            ("\"a\nb\"", r"invalid character '\n' in string"),
            (r#""\x""#, r"invalid escape sequence `\x` in string"),
            (
                r#""\u00 0""#,
                r#"invalid escape sequence "\\u00 0" in string"#,
            ),
            ("-x", "invalid character 'x' in numeric literal"),
            (
                "trxe",
                "invalid character 'x' in literal true (expecting 'u')",
            ),
            ("ü", "invalid character 'ü' looking for beginning of value"),
            (" ", "unexpected end of JSON input"),
            ("[1.", "unexpected end of JSON input"),
        ] {
            assert_eq!(error(text.as_bytes()).as_deref(), Some(want), "{text}");
        }
        for text in ["0", "-1.5e+3 ", "[]", "{\"a\":[{},\"\\u00fc\",null]}\n"] {
            assert_eq!(error(text.as_bytes()), None, "{text}");
        }
    }
}
