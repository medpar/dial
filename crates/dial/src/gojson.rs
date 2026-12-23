//! JSON exactly as dial's files, wire protocol and `--json` output have always
//! looked: two-space indentation, whole floats without a fraction, sorted map
//! keys, and unknown fields carried through byte for byte.

use anyhow::{anyhow, Result};
use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::error::Category;
use serde_json::ser::{CharEscape, Formatter, Serializer};
use serde_json::value::RawValue;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{self, Write};

pub type Raw = Box<RawValue>;
/// A JSON object whose values are kept verbatim.
pub type RawMap = BTreeMap<String, Raw>;

struct Compact {
    escape_html: bool,
}

/// Shortest decimal form: plain digits between 1e-6 and 1e21, exponent outside.
pub fn format_float(v: f64) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let abs = v.abs();
    if !(1e-6..1e21).contains(&abs) {
        let s = format!("{v:e}");
        return match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        };
    }
    format!("{v}")
}

impl Compact {
    fn escape_into<W: ?Sized + Write>(&self, w: &mut W, fragment: &str) -> io::Result<()> {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            let esc = match c {
                '<' if self.escape_html => "\\u003c",
                '>' if self.escape_html => "\\u003e",
                '&' if self.escape_html => "\\u0026",
                '\u{2028}' => "\\u2028",
                '\u{2029}' => "\\u2029",
                _ => continue,
            };
            w.write_all(&fragment.as_bytes()[start..i])?;
            w.write_all(esc.as_bytes())?;
            start = i + c.len_utf8();
        }
        w.write_all(&fragment.as_bytes()[start..])
    }
}

impl Formatter for Compact {
    fn write_f64<W: ?Sized + Write>(&mut self, w: &mut W, v: f64) -> io::Result<()> {
        w.write_all(format_float(v).as_bytes())
    }

    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        self.escape_into(w, fragment)
    }

    fn write_char_escape<W: ?Sized + Write>(&mut self, w: &mut W, c: CharEscape) -> io::Result<()> {
        let s: &[u8] = match c {
            CharEscape::Quote => b"\\\"",
            CharEscape::ReverseSolidus => b"\\\\",
            CharEscape::Solidus => b"/",
            CharEscape::Backspace => b"\\b",
            CharEscape::FormFeed => b"\\f",
            CharEscape::LineFeed => b"\\n",
            CharEscape::CarriageReturn => b"\\r",
            CharEscape::Tab => b"\\t",
            CharEscape::AsciiControl(b) => return write!(w, "\\u{b:04x}"),
        };
        w.write_all(s)
    }

    /// Raw values are embedded without their original whitespace.
    fn write_raw_fragment<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let bytes = fragment.as_bytes();
        let (mut in_str, mut esc, mut start) = (false, false, 0);
        for (i, &b) in bytes.iter().enumerate() {
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                    self.raw_string(w, &fragment[start..=i])?;
                    start = i + 1;
                }
            } else if b == b'"' {
                w.write_all(&bytes[start..i])?;
                start = i;
                in_str = true;
            } else if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                w.write_all(&bytes[start..i])?;
                start = i + 1;
            }
        }
        w.write_all(&bytes[start..])
    }
}

impl Compact {
    fn raw_string<W: ?Sized + Write>(&self, w: &mut W, s: &str) -> io::Result<()> {
        if self.escape_html {
            self.escape_into(w, s)
        } else {
            w.write_all(s.as_bytes())
        }
    }
}

fn encode<T: Serialize + ?Sized>(v: &T, escape_html: bool) -> Result<String> {
    let mut buf = Vec::with_capacity(256);
    v.serialize(&mut Serializer::with_formatter(
        &mut buf,
        Compact { escape_html },
    ))?;
    Ok(String::from_utf8(buf)?)
}

/// One line, with `<`, `>` and `&` escaped (the wire and credential format).
pub fn to_compact<T: Serialize + ?Sized>(v: &T) -> Result<String> {
    encode(v, true)
}

/// One line and a newline, without HTML escaping.
pub fn to_line<T: Serialize + ?Sized>(v: &T) -> Result<String> {
    let mut s = encode(v, false)?;
    s.push('\n');
    Ok(s)
}

/// Two-space indentation and a trailing newline (files and `--json` output).
pub fn to_pretty<T: Serialize + ?Sized>(v: &T) -> Result<String> {
    let mut s = indent(&encode(v, false)?);
    s.push('\n');
    Ok(s)
}

fn indent(compact: &str) -> String {
    let bytes = compact.as_bytes();
    let mut out = String::with_capacity(compact.len() * 2);
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    };
    let (mut depth, mut i) = (0usize, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                out.push_str(&compact[start..=i]);
            }
            open @ (b'{' | b'[') => {
                out.push(open as char);
                if matches!(bytes.get(i + 1), Some(b'}' | b']')) {
                    out.push(bytes[i + 1] as char);
                    i += 1;
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            close @ (b'}' | b']') => {
                depth -= 1;
                newline(&mut out, depth);
                out.push(close as char);
            }
            b',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            b':' => out.push_str(": "),
            b => out.push(b as char),
        }
        i += 1;
    }
    out
}

fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, v| !v.is_null());
            m.values_mut().for_each(drop_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// Decodes JSON text; what is cut off mid-way is reported as just that, and
/// what isn't JSON at all, such as a web page, by the character that gave it
/// away.
fn parse<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| match e.classify() {
        Category::Eof => anyhow!("unexpected end of JSON input"),
        Category::Syntax if e.to_string().starts_with("expected value") => {
            let line = text
                .split('\n')
                .nth(e.line().saturating_sub(1))
                .unwrap_or_default();
            match line
                .get(e.column().saturating_sub(1)..)
                .and_then(|rest| rest.chars().next())
            {
                Some(c) => anyhow!("invalid character {c:?} looking for beginning of value"),
                None => e.into(),
            }
        }
        _ => e.into(),
    })
}

/// Decodes a typed document. `null` members count as absent, so every field
/// with a default accepts both. Types holding raw values need [`raw_map`].
pub fn from_slice<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    let mut v: Value = parse(&String::from_utf8_lossy(data))?;
    drop_nulls(&mut v);
    Ok(T::deserialize(v)?)
}

/// Decodes an object, keeping each value's text.
pub fn raw_map(data: &[u8]) -> Result<RawMap> {
    let text = String::from_utf8_lossy(data);
    let parsed: Option<RawMap> = parse(&text)?;
    Ok(parsed.unwrap_or_default())
}

/// For `deserialize_with`: a member of the wrong type falls back to its default
/// instead of making the whole document unreadable.
pub fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(T::deserialize(Value::deserialize(d)?).unwrap_or_default())
}

pub fn raw<T: Serialize + ?Sized>(v: &T) -> Raw {
    raw_with(v, true)
}

/// Like [`raw`], without escaping `<`, `>` and `&` (for `--json` output).
pub fn raw_plain<T: Serialize + ?Sized>(v: &T) -> Raw {
    raw_with(v, false)
}

fn raw_with<T: Serialize + ?Sized>(v: &T, escape_html: bool) -> Raw {
    let text = encode(v, escape_html).unwrap_or_else(|_| "null".into());
    RawValue::from_string(text).unwrap_or_else(|_| null())
}

pub fn raw_text(text: &str) -> Result<Raw> {
    parse(text)
}

pub fn null() -> Raw {
    RawValue::from_string("null".into()).expect("null is valid JSON")
}

/// Reads a typed value out of a raw object, if present and well formed.
pub fn field<T: DeserializeOwned>(m: &RawMap, key: &str) -> Option<T> {
    from_slice(m.get(key)?.get().as_bytes()).ok()
}

pub fn str_field(m: &RawMap, key: &str) -> String {
    field::<String>(m, key).unwrap_or_default()
}

// Predicates for `skip_serializing_if`.
pub fn is_false(b: &bool) -> bool {
    !*b
}
pub fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}
pub fn is_zero_i32(n: &i32) -> bool {
    *n == 0
}
pub fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}
pub fn is_zero_f64(n: &f64) -> bool {
    *n == 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn floats_survive_a_round_trip() {
        for text in [
            "3.9134999999999995",
            "0.30000000000000004",
            "1.7976931348623157e+308",
        ] {
            assert_eq!(
                to_compact(&from_slice::<f64>(text.as_bytes()).unwrap()).unwrap(),
                text
            );
        }
    }

    #[test]
    fn decoding_errors() {
        for (text, want) in [
            (
                "<html>",
                "invalid character '<' looking for beginning of value",
            ),
            (
                "{\"a\":\n  x}",
                "invalid character 'x' looking for beginning of value",
            ),
            ("", "unexpected end of JSON input"),
            ("{\"a\":[1", "unexpected end of JSON input"),
        ] {
            assert_eq!(
                from_slice::<Value>(text.as_bytes())
                    .unwrap_err()
                    .to_string(),
                want
            );
        }
    }

    #[test]
    fn numbers_and_escapes() {
        assert_eq!(format_float(1.0), "1");
        assert_eq!(format_float(0.1), "0.1");
        assert_eq!(format_float(1e21), "1e+21");
        assert_eq!(format_float(1.5e-7), "1.5e-7");
        assert_eq!(format_float(1766000000000.0), "1766000000000");
        assert_eq!(
            to_compact("a<b>&\u{2028}\u{1}\n").unwrap(),
            r#""a\u003cb\u003e\u0026\u2028\u0001\n""#
        );
        assert_eq!(to_pretty("a<b").unwrap(), "\"a<b\"\n");
    }

    #[test]
    fn indentation() {
        let v = json!({"b": [], "a": {"x": [1, 2.0, "q\"[{,:"]}, "c": {}});
        assert_eq!(
            to_pretty(&v).unwrap(),
            "{\n  \"a\": {\n    \"x\": [\n      1,\n      2,\n      \"q\\\"[{,:\"\n    ]\n  },\n  \"b\": [],\n  \"c\": {}\n}\n"
        );
    }

    #[test]
    fn raw_values_survive() {
        let m =
            raw_map(br#"{ "z" : 1.50, "a" : { "k" : [ 1 , "a b" ] , "n":12345678901234567890 } }"#)
                .unwrap();
        assert_eq!(
            to_compact(&m).unwrap(),
            r#"{"a":{"k":[1,"a b"],"n":12345678901234567890},"z":1.50}"#
        );
        assert!(raw_map(b"null").unwrap().is_empty());
    }
}
