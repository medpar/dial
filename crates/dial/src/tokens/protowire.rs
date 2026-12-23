//! A minimal protobuf wire-format reader: Antigravity stores its per-step
//! metadata as serialized protobufs without a published schema, so dial reads
//! the fields it needs by number.

use std::collections::HashMap;

/// The first occurrence of each field of one message.
#[derive(Default)]
pub struct Message<'a> {
    numbers: HashMap<u64, u64>,
    bytes: HashMap<u64, &'a [u8]>,
}

impl<'a> Message<'a> {
    /// `None` when `b` isn't a well-formed message.
    pub fn parse(mut b: &'a [u8]) -> Option<Message<'a>> {
        let mut m = Message::default();
        while !b.is_empty() {
            let key = varint(&mut b)?;
            let field = key >> 3;
            let number = match key & 7 {
                0 => varint(&mut b)?,
                1 => u64::from_le_bytes(*take_array(&mut b)?),
                5 => u32::from_le_bytes(*take_array(&mut b)?).into(),
                2 => {
                    let len = usize::try_from(varint(&mut b)?).ok()?;
                    let (payload, rest) = b.split_at_checked(len)?;
                    b = rest;
                    m.bytes.entry(field).or_insert(payload);
                    continue;
                }
                _ => return None,
            };
            m.numbers.entry(field).or_insert(number);
        }
        Some(m)
    }

    /// 0 when absent.
    pub fn int(&self, field: u64) -> i64 {
        self.numbers.get(&field).map_or(0, |&v| v as i64)
    }

    /// "" when absent.
    pub fn str(&self, field: u64) -> String {
        self.bytes
            .get(&field)
            .map_or(String::new(), |b| String::from_utf8_lossy(b).into_owned())
    }

    pub fn sub(&self, field: u64) -> Option<Message<'a>> {
        Message::parse(self.bytes.get(&field)?)
    }
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for (i, &c) in b.iter().take(10).enumerate() {
        v |= u64::from(c & 0x7f) << (7 * i);
        if c < 0x80 {
            *b = &b[i + 1..];
            return Some(v);
        }
    }
    None
}

fn take_array<'a, const N: usize>(b: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (head, rest) = b.split_first_chunk()?;
    *b = rest;
    Some(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_by_number() {
        // { 1: 150, 2: "hi", 3: { 1: 7 }, 1: 9, 4: fixed32 1 }
        let b = [
            0x08, 0x96, 0x01, 0x12, 2, b'h', b'i', 0x1a, 2, 0x08, 7, 0x08, 9, 0x25, 1, 0, 0, 0,
        ];
        let m = Message::parse(&b).unwrap();
        assert_eq!(
            (m.int(1), m.str(2).as_str(), m.int(4), m.int(9)),
            (150, "hi", 1, 0)
        );
        assert_eq!(m.sub(3).unwrap().int(1), 7);
        assert!(m.sub(9).is_none());
        assert!(
            Message::parse(&[0x0a, 50, 1]).is_none(),
            "truncated message parsed"
        );
    }
}
