//! Decoding of log lines. The logs come from several programs and versions, so
//! this is more forgiving than a derived decoder: unknown keys are skipped, key
//! case is ignored, `null` keeps a field's default, a repeated key overwrites,
//! and text that isn't valid Unicode is repaired instead of losing the line.
//! A value of the wrong type still rejects the line.

use serde::de::{self, DeserializeSeed, Deserializer, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::fmt;

pub fn parse<T: for<'de> Deserialize<'de>>(line: &[u8]) -> Option<T> {
    match std::str::from_utf8(line) {
        Ok(s) => serde_json::from_str(s).ok(),
        Err(_) => serde_json::from_str(&repair(line, 1)).ok(),
    }
}

/// Replaces every `unit` invalid bytes with one U+FFFD.
pub fn repair(bytes: &[u8], unit: usize) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut invalid = 0;
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        invalid += chunk.invalid().len();
        while invalid >= unit {
            out.push('\u{fffd}');
            invalid -= unit;
        }
    }
    out
}

/// A value of one field; `None` stands for `null`.
pub trait Field: Sized {
    fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error>;
}

macro_rules! plain_field {
    ($($ty:ty),+) => {$(
        impl Field for $ty {
            fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
                Option::deserialize(d)
            }
        }
    )+};
}

plain_field!(bool, i64);

impl Field for String {
    fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
        Ok(Option::<Text>::deserialize(d)?.map(|t| t.0))
    }
}

impl<T: for<'de> Deserialize<'de>> Field for Option<T> {
    fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

impl<T: Field + Default> Field for Vec<T> {
    fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
        let list = Option::<Vec<Nullable<T>>>::deserialize(d)?;
        Ok(list.map(|l| l.into_iter().map(|v| v.0.unwrap_or_default()).collect()))
    }
}

/// Adapts a [`Field`] to where a `Deserialize` type is needed.
pub struct Nullable<T>(pub Option<T>);

impl<'de, T: Field> Deserialize<'de> for Nullable<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        T::read(d).map(Nullable)
    }
}

/// The text of a member that is decoded later, or only searched.
pub type Raw = Option<Box<RawValue>>;

struct Text(String);

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Bytes;
        impl Visitor<'_> for Bytes {
            type Value = Text;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<Text, E> {
                Ok(Text(s.into()))
            }
            /// Escaped lone surrogates arrive as three bytes each.
            fn visit_bytes<E: de::Error>(self, b: &[u8]) -> Result<Text, E> {
                Ok(Text(match std::str::from_utf8(b) {
                    Ok(s) => s.into(),
                    Err(_) => repair(b, 3),
                }))
            }
        }
        d.deserialize_bytes(Bytes)
    }
}

/// Resolves an object key to its spelling in the list; `None` when it isn't
/// there.
pub struct OneOf(pub &'static [&'static str]);

impl<'de> DeserializeSeed<'de> for OneOf {
    type Value = Option<&'static str>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_identifier(self)
    }
}

impl Visitor<'_> for OneOf {
    type Value = Option<&'static str>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
        let exact = self.0.iter().find(|k| **k == s);
        Ok(exact
            .or_else(|| self.0.iter().find(|k| k.eq_ignore_ascii_case(s)))
            .copied())
    }
}

/// Declares a struct decoded as described above: key => field: type.
macro_rules! record {
    ($(#[$meta:meta])* $name:ident { $($key:literal => $field:ident: $ty:ty),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Default)]
        struct $name { $($field: $ty),+ }

        impl $crate::tokens::json::Field for $name {
            fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Self>, D::Error> {
                <Option<Self> as serde::Deserialize>::deserialize(d)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Members;
                impl<'de> serde::de::Visitor<'de> for Members {
                    type Value = $name;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("an object")
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<$name, A::Error> {
                        use $crate::tokens::json::{Nullable, OneOf};
                        let mut out = $name::default();
                        while let Some(key) = map.next_key_seed(OneOf(&[$($key),+]))? {
                            match key {
                                $(Some($key) => {
                                    if let Some(v) = map.next_value::<Nullable<$ty>>()?.0 {
                                        out.$field = v;
                                    }
                                })+
                                _ => {
                                    map.next_value::<serde::de::IgnoredAny>()?;
                                }
                            }
                        }
                        Ok(out)
                    }
                }
                d.deserialize_map(Members)
            }
        }
    };
}
pub(super) use record;

#[cfg(test)]
mod tests {
    use super::*;

    record!(#[derive(Debug, PartialEq)] Inner { "n" => n: i64 });
    record!(#[derive(Debug, PartialEq)] Doc {
        "name" => name: String,
        "count" => count: i64,
        "on" => on: bool,
        "inner" => inner: Option<Inner>,
        "list" => list: Vec<Inner>,
        "tags" => tags: Vec<String>,
    });

    fn doc(s: &[u8]) -> Option<Doc> {
        parse(s)
    }

    #[test]
    fn forgiving_decoder() {
        let d = doc(br#"{"Name":"a","x":{"name":[1,{}]},"count":1,"count":2,"on":null,"inner":{"n":3},"list":[{"n":1},null],"tags":["a",null]}"#).unwrap();
        assert_eq!((d.name.as_str(), d.count, d.on), ("a", 2, false));
        assert_eq!(d.inner, Some(Inner { n: 3 }));
        assert_eq!(d.list, [Inner { n: 1 }, Inner::default()]);
        assert_eq!(d.tags, ["a", ""]);
        assert_eq!(doc(br#"{"name":null,"inner":null}"#), Some(Doc::default()));
    }

    #[test]
    fn rejects_what_is_not_the_document() {
        for s in [
            &br#"{"name":1}"#[..],
            br#"{"count":1.5}"#,
            br#"{"count":"1"}"#,
            br#"{"name":"a""#,
            br#"{} x"#,
            b"[]",
            b"null",
        ] {
            assert!(doc(s).is_none(), "{}", String::from_utf8_lossy(s));
        }
    }

    #[test]
    fn repairs_text() {
        let name = |s: &[u8]| doc(s).unwrap().name;
        assert_eq!(name(br#"{"name":"cut \ud83d"}"#), "cut \u{fffd}");
        assert_eq!(
            name(br#"{"name":"\ud83d\ude00 \ud83d\ud83d\ude00"}"#),
            "😀 \u{fffd}😀"
        );
        assert_eq!(
            name(b"{\"name\":\"a\xff\xe2\x82b\"}"),
            "a\u{fffd}\u{fffd}\u{fffd}b"
        );
        assert_eq!(name(br#"{"other":"\ud83d","name":"b"}"#), "b");
    }
}
