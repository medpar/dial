//! `gob`, the self-describing binary format of the token index. Every index on
//! disk and every remote running an older build speaks it, so both directions
//! have to stay compatible.
//!
//! A stream is a sequence of length-prefixed messages. Each starts with a type
//! id: negative for a message that defines that type, positive for a value of
//! it. Structs are written as (field number delta, value) pairs that leave out
//! zero values, and a reader matches fields by name, so either side can add,
//! drop or reorder them.

use crate::time::Time;
use anyhow::{bail, Result};
use std::any::TypeId as RustType;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub type TypeId = i64;

const BOOL: TypeId = 1;
const INT: TypeId = 2;
const UINT: TypeId = 3;
const FLOAT: TypeId = 4;
const BYTES: TypeId = 5;
const STRING: TypeId = 6;
const COMPLEX: TypeId = 7;
/// Ids below this one are built in and never described.
const FIRST_USER: TypeId = 64;

#[derive(Debug, Default)]
struct TypeDef {
    name: String,
    kind: Kind,
}

#[derive(Debug, Default)]
enum Kind {
    Array {
        elem: TypeId,
        len: i64,
    },
    Slice {
        elem: TypeId,
    },
    Map {
        key: TypeId,
        elem: TypeId,
    },
    Struct(Vec<(String, TypeId)>),
    /// A type that encodes itself; its value is a byte string.
    #[default]
    Opaque,
}

type Types = BTreeMap<TypeId, TypeDef>;

/// A type that can be part of a gob value.
pub trait Gob: Default + 'static {
    /// The type's id in `schema`, defining it there on first use.
    fn describe(schema: &mut Schema) -> TypeId;
    /// Whether a struct leaves the field out.
    fn is_zero(&self) -> bool;
    fn encode(&self, out: &mut Vec<u8>);
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()>;
}

/// Implements [`Gob`] for a struct: wire field name => where the value lives,
/// in wire order.
macro_rules! gob_struct {
    ($ty:ident { $($name:literal => $($field:ident).+),+ $(,)? }) => {
        impl $crate::tokens::gob::Gob for $ty {
            fn describe(schema: &mut $crate::tokens::gob::Schema) -> $crate::tokens::gob::TypeId {
                schema.structure::<Self>(stringify!($ty), |s| {
                    vec![$(($name, $crate::tokens::gob::field_type(|v: &Self| &v.$($field).+, s))),+]
                })
            }
            fn is_zero(&self) -> bool {
                false
            }
            fn encode(&self, out: &mut Vec<u8>) {
                let mut fields = $crate::tokens::gob::Fields::new(out);
                $(fields.put(&self.$($field).+);)+
                fields.end();
            }
            fn decode(
                &mut self,
                wire: $crate::tokens::gob::TypeId,
                r: &mut $crate::tokens::gob::Reader<'_>,
            ) -> anyhow::Result<()> {
                r.structure(wire, |r, name, id| match name {
                    $($name => self.$($field).+.decode(id, r),)+
                    _ => r.skip(id),
                })
            }
        }
    };
}
pub(super) use gob_struct;

/// Encodes a struct as a complete stream.
pub fn encode<T: Gob>(v: &T) -> Vec<u8> {
    let mut schema = Schema::default();
    let id = T::describe(&mut schema);
    let mut out = Vec::new();
    for (i, def) in schema.defs.iter().enumerate() {
        let mut message = Vec::new();
        put_int(&mut message, -(FIRST_USER + i as TypeId));
        def.encode(FIRST_USER + i as TypeId, &mut message);
        put_uint(&mut out, message.len() as u64);
        out.append(&mut message);
    }
    let mut value = Vec::new();
    put_int(&mut value, id);
    v.encode(&mut value);
    put_uint(&mut out, value.len() as u64);
    out.append(&mut value);
    out
}

/// Decodes the struct a stream holds.
pub fn decode<T: Gob>(mut stream: &[u8]) -> Result<T> {
    let mut types = Types::new();
    loop {
        let len = take_uint(&mut stream)?;
        let mut r = Reader::new(take(&mut stream, len)?, &types);
        let id = r.int()?;
        if id < 0 {
            let def = r.type_def()?;
            types.insert(-id, def);
            continue;
        }
        let mut v = T::default();
        v.decode(id, &mut r)?;
        return Ok(v);
    }
}

// ---- Writing ---------------------------------------------------------------

/// The user types of one stream, numbered from [`FIRST_USER`].
#[derive(Default)]
pub struct Schema {
    ids: HashMap<RustType, TypeId>,
    defs: Vec<TypeDef>,
}

impl Schema {
    /// Reserves an id before `kind` runs, so a type may refer to itself.
    fn define<T: 'static>(&mut self, name: &str, kind: impl FnOnce(&mut Schema) -> Kind) -> TypeId {
        if let Some(&id) = self.ids.get(&RustType::of::<T>()) {
            return id;
        }
        let slot = self.defs.len();
        let id = FIRST_USER + slot as TypeId;
        self.ids.insert(RustType::of::<T>(), id);
        self.defs.push(TypeDef {
            name: name.into(),
            kind: Kind::Opaque,
        });
        self.defs[slot].kind = kind(self);
        id
    }

    pub fn structure<T: 'static>(
        &mut self,
        name: &str,
        fields: impl FnOnce(&mut Schema) -> Vec<(&'static str, TypeId)>,
    ) -> TypeId {
        self.define::<T>(name, |s| {
            Kind::Struct(
                fields(s)
                    .into_iter()
                    .map(|(name, id)| (name.to_string(), id))
                    .collect(),
            )
        })
    }
}

fn put_uint(out: &mut Vec<u8>, v: u64) {
    if v < 128 {
        out.push(v as u8);
        return;
    }
    let bytes = v.to_be_bytes();
    let skip = v.leading_zeros() as usize / 8;
    out.push((skip as u8).wrapping_sub(8));
    out.extend_from_slice(&bytes[skip..]);
}

fn put_int(out: &mut Vec<u8>, v: i64) {
    put_uint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_uint(out, b.len() as u64);
    out.extend_from_slice(b);
}

/// Writes a struct's fields in order, leaving out zero values.
pub struct Fields<'a> {
    out: &'a mut Vec<u8>,
    skipped: u64,
}

impl<'a> Fields<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Fields<'a> {
        Fields { out, skipped: 0 }
    }

    pub fn put<T: Gob>(&mut self, v: &T) {
        self.skipped += 1;
        if !v.is_zero() {
            put_uint(self.out, std::mem::take(&mut self.skipped));
            v.encode(self.out);
        }
    }

    pub fn end(self) {
        self.out.push(0);
    }
}

impl TypeDef {
    /// Written as a struct with one field per kind of type, of which one is
    /// set; that field is a struct starting with the type's name and id.
    fn encode(&self, id: TypeId, out: &mut Vec<u8>) {
        let kind = match self.kind {
            Kind::Array { .. } => 1,
            Kind::Slice { .. } => 2,
            Kind::Struct(_) => 3,
            Kind::Map { .. } => 4,
            Kind::Opaque => 5,
        };
        put_uint(out, kind);
        let mut fields = Fields::new(out);
        fields.put(&Common {
            name: self.name.clone(),
            id,
        });
        match &self.kind {
            Kind::Array { elem, len } => {
                fields.put(elem);
                fields.put(len);
            }
            Kind::Slice { elem } => fields.put(elem),
            Kind::Map { key, elem } => {
                fields.put(key);
                fields.put(elem);
            }
            Kind::Struct(list) => fields.put(
                &list
                    .iter()
                    .map(|(name, id)| Common {
                        name: name.clone(),
                        id: *id,
                    })
                    .collect::<Vec<_>>(),
            ),
            Kind::Opaque => {}
        }
        fields.end();
        out.push(0);
    }
}

/// A name and a type id: what every type definition starts with, and how a
/// struct definition lists its fields.
#[derive(Default)]
struct Common {
    name: String,
    id: TypeId,
}

gob_struct!(Common { "Name" => name, "Id" => id });

// ---- Reading ---------------------------------------------------------------

/// Splits `n` bytes off the front of `data`.
fn take<'a>(data: &mut &'a [u8], n: u64) -> Result<&'a [u8]> {
    match usize::try_from(n)
        .ok()
        .and_then(|n| data.split_at_checked(n))
    {
        Some((head, rest)) => {
            *data = rest;
            Ok(head)
        }
        None => bail!("unexpected EOF"),
    }
}

fn take_uint(data: &mut &[u8]) -> Result<u64> {
    let first = take(data, 1)?[0];
    if first < 128 {
        return Ok(u64::from(first));
    }
    let width = first.wrapping_neg();
    if width > 8 {
        bail!("gob: encoded unsigned integer out of range");
    }
    Ok(take(data, u64::from(width))?
        .iter()
        .fold(0, |v, &b| v << 8 | u64::from(b)))
}

/// Walks one message.
pub struct Reader<'a> {
    data: &'a [u8],
    types: &'a Types,
    names: HashSet<Arc<str>>,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], types: &'a Types) -> Reader<'a> {
        Reader {
            data,
            types,
            names: HashSet::new(),
        }
    }

    fn take(&mut self, n: u64) -> Result<&'a [u8]> {
        take(&mut self.data, n)
    }

    fn uint(&mut self) -> Result<u64> {
        take_uint(&mut self.data)
    }

    fn int(&mut self) -> Result<i64> {
        let u = self.uint()?;
        Ok((u >> 1) as i64 ^ -((u & 1) as i64))
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.uint()?;
        self.take(n)
    }

    fn text(&mut self) -> Result<Cow<'a, str>> {
        Ok(String::from_utf8_lossy(self.bytes()?))
    }

    /// An element count, which can't exceed the bytes left to read.
    fn count(&mut self) -> Result<usize> {
        let n = self.uint()?;
        if n > self.data.len() as u64 {
            bail!("gob: length exceeds input size");
        }
        Ok(n as usize)
    }

    /// Calls `f` with the number of each field present in a struct value.
    fn fields(&mut self, mut f: impl FnMut(&mut Self, usize) -> Result<()>) -> Result<()> {
        let mut next = 0usize;
        loop {
            let delta = self.uint()?;
            if delta == 0 {
                return Ok(());
            }
            next = next.wrapping_add(delta as usize);
            f(self, next.wrapping_sub(1))?;
        }
    }

    /// Calls `f` with the name and type of each field present in a struct
    /// value of type `wire`.
    pub fn structure(
        &mut self,
        wire: TypeId,
        mut f: impl FnMut(&mut Self, &str, TypeId) -> Result<()>,
    ) -> Result<()> {
        let types = self.types;
        let Some(TypeDef {
            kind: Kind::Struct(list),
            ..
        }) = types.get(&wire)
        else {
            bail!("gob: type mismatch: expected a struct");
        };
        self.fields(|r, i| match list.get(i) {
            Some((name, id)) => f(r, name, *id),
            None => bail!("gob: unknown field number {i}"),
        })
    }

    /// Reads past a value nobody asked for.
    pub fn skip(&mut self, wire: TypeId) -> Result<()> {
        let types = self.types;
        match wire {
            BOOL | INT | UINT | FLOAT => {
                self.uint()?;
            }
            COMPLEX => {
                self.uint()?;
                self.uint()?;
            }
            BYTES | STRING => {
                self.bytes()?;
            }
            _ => match types.get(&wire).map(|t| &t.kind) {
                Some(Kind::Array { elem, .. } | Kind::Slice { elem }) => {
                    for _ in 0..self.count()? {
                        self.skip(*elem)?;
                    }
                }
                Some(Kind::Map { key, elem }) => {
                    for _ in 0..self.count()? {
                        self.skip(*key)?;
                        self.skip(*elem)?;
                    }
                }
                Some(Kind::Struct(_)) => self.structure(wire, |r, _, id| r.skip(id))?,
                Some(Kind::Opaque) => {
                    self.bytes()?;
                }
                None => bail!("gob: type {wire} is not defined"),
            },
        }
        Ok(())
    }

    fn type_def(&mut self) -> Result<TypeDef> {
        let mut def = TypeDef::default();
        self.fields(|r, kind| {
            let mut ids = [0i64; 2];
            let mut list = Vec::new();
            r.fields(|r, i| {
                match i {
                    0 => def.name = r.common()?.name,
                    1 if kind == 2 => {
                        for _ in 0..r.count()? {
                            let field = r.common()?;
                            list.push((field.name, field.id));
                        }
                    }
                    1 | 2 => ids[i - 1] = r.int()?,
                    _ => bail!("gob: malformed type definition"),
                }
                Ok(())
            })?;
            def.kind = match kind {
                0 => Kind::Array {
                    elem: ids[0],
                    len: ids[1],
                },
                1 => Kind::Slice { elem: ids[0] },
                2 => Kind::Struct(std::mem::take(&mut list)),
                3 => Kind::Map {
                    key: ids[0],
                    elem: ids[1],
                },
                4..=6 => Kind::Opaque,
                _ => bail!("gob: malformed type definition"),
            };
            Ok(())
        })?;
        Ok(def)
    }

    fn common(&mut self) -> Result<Common> {
        let mut c = Common::default();
        self.fields(|r, i| {
            match i {
                0 => c.name = r.text()?.into_owned(),
                1 => c.id = r.int()?,
                _ => bail!("gob: malformed type definition"),
            }
            Ok(())
        })?;
        Ok(c)
    }
}

fn expect(wire: TypeId, want: TypeId) -> Result<()> {
    if wire != want {
        bail!("gob: type mismatch: got type {wire}, want {want}");
    }
    Ok(())
}

// ---- Types -----------------------------------------------------------------

/// The type of the field `_get` returns.
pub fn field_type<S, T: Gob>(_get: fn(&S) -> &T, schema: &mut Schema) -> TypeId {
    T::describe(schema)
}

macro_rules! gob_integer {
    ($($ty:ty => $wire:ident, $put:ident, $get:ident;)+) => {$(
        impl Gob for $ty {
            fn describe(_: &mut Schema) -> TypeId {
                $wire
            }
            fn is_zero(&self) -> bool {
                *self == 0
            }
            fn encode(&self, out: &mut Vec<u8>) {
                $put(out, (*self).into());
            }
            fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
                expect(wire, $wire)?;
                *self = r.$get()?.try_into()?;
                Ok(())
            }
        }
    )+};
}

gob_integer! {
    i64 => INT, put_int, int;
    i32 => INT, put_int, int;
    u64 => UINT, put_uint, uint;
    u8 => UINT, put_uint, uint;
}

impl Gob for bool {
    fn describe(_: &mut Schema) -> TypeId {
        BOOL
    }
    fn is_zero(&self) -> bool {
        !self
    }
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        expect(wire, BOOL)?;
        *self = r.uint()? != 0;
        Ok(())
    }
}

impl Gob for String {
    fn describe(_: &mut Schema) -> TypeId {
        STRING
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
    fn encode(&self, out: &mut Vec<u8>) {
        put_bytes(out, self.as_bytes());
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        expect(wire, STRING)?;
        *self = r.text()?.into_owned();
        Ok(())
    }
}

/// Repeated names share one allocation when decoded.
impl Gob for Arc<str> {
    fn describe(_: &mut Schema) -> TypeId {
        STRING
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
    fn encode(&self, out: &mut Vec<u8>) {
        put_bytes(out, self.as_bytes());
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        expect(wire, STRING)?;
        let text = r.text()?;
        *self = match r.names.get(text.as_ref()) {
            Some(known) => known.clone(),
            None => {
                let name: Arc<str> = text.into();
                r.names.insert(name.clone());
                name
            }
        };
        Ok(())
    }
}

impl<const N: usize> Gob for [i64; N]
where
    [i64; N]: Default,
{
    fn describe(schema: &mut Schema) -> TypeId {
        schema.define::<Self>("", |_| Kind::Array {
            elem: INT,
            len: N as i64,
        })
    }
    fn is_zero(&self) -> bool {
        false
    }
    fn encode(&self, out: &mut Vec<u8>) {
        put_uint(out, N as u64);
        for v in self {
            put_int(out, *v);
        }
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        let Some(TypeDef {
            kind: Kind::Array { elem: INT, .. },
            ..
        }) = r.types.get(&wire)
        else {
            bail!("gob: type mismatch: expected an array of integers");
        };
        if r.count()? != N {
            bail!("gob: array length mismatch");
        }
        for v in self {
            *v = r.int()?;
        }
        Ok(())
    }
}

impl<T: Gob> Gob for Vec<T> {
    fn describe(schema: &mut Schema) -> TypeId {
        schema.define::<Self>("", |s| Kind::Slice {
            elem: T::describe(s),
        })
    }
    fn is_zero(&self) -> bool {
        self.is_empty()
    }
    fn encode(&self, out: &mut Vec<u8>) {
        put_uint(out, self.len() as u64);
        for v in self {
            v.encode(out);
        }
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        let Some(TypeDef {
            kind: Kind::Slice { elem },
            ..
        }) = r.types.get(&wire)
        else {
            bail!("gob: type mismatch: expected a list");
        };
        let n = r.count()?;
        self.clear();
        self.reserve_exact(n.min(1 << 20));
        for _ in 0..n {
            let mut v = T::default();
            v.decode(*elem, r)?;
            self.push(v);
        }
        Ok(())
    }
}

/// Always written, even when empty: readers tell "no entries" from "unknown".
impl<K: Gob + Ord, V: Gob> Gob for BTreeMap<K, V> {
    fn describe(schema: &mut Schema) -> TypeId {
        schema.define::<Self>("", |s| Kind::Map {
            key: K::describe(s),
            elem: V::describe(s),
        })
    }
    fn is_zero(&self) -> bool {
        false
    }
    fn encode(&self, out: &mut Vec<u8>) {
        put_uint(out, self.len() as u64);
        for (k, v) in self {
            k.encode(out);
            v.encode(out);
        }
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        let Some(TypeDef {
            kind: Kind::Map { key, elem },
            ..
        }) = r.types.get(&wire)
        else {
            bail!("gob: type mismatch: expected a map");
        };
        for _ in 0..r.count()? {
            let (mut k, mut v) = (K::default(), V::default());
            k.decode(*key, r)?;
            v.decode(*elem, r)?;
            self.insert(k, v);
        }
        Ok(())
    }
}

impl<T: Gob> Gob for Option<T> {
    fn describe(schema: &mut Schema) -> TypeId {
        T::describe(schema)
    }
    fn is_zero(&self) -> bool {
        self.is_none()
    }
    fn encode(&self, out: &mut Vec<u8>) {
        if let Some(v) = self {
            v.encode(out);
        }
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        self.insert(T::default()).decode(wire, r)
    }
}

/// Seconds from year 1, where the binary form of a timestamp counts from, to
/// 1970.
const YEAR_1: i64 = 62_135_596_800;

/// A version byte, seconds, nanoseconds and the zone offset in minutes (-1 for
/// UTC), plus leftover seconds of offset in version 2.
impl Gob for Time {
    fn describe(schema: &mut Schema) -> TypeId {
        schema.define::<Self>("Time", |_| Kind::Opaque)
    }
    fn is_zero(&self) -> bool {
        Time::is_zero(self) && self.offset_secs() == 0
    }
    fn encode(&self, out: &mut Vec<u8>) {
        let offset = self.offset_secs();
        let (minutes, seconds) = if offset == 0 {
            (-1, 0)
        } else {
            (offset / 60, offset % 60)
        };
        let mut b = vec![if seconds == 0 { 1 } else { 2 }];
        b.extend((self.unix() + YEAR_1).to_be_bytes());
        b.extend(self.subsec_nanos().to_be_bytes());
        b.extend((minutes as i16).to_be_bytes());
        if seconds != 0 {
            b.push(seconds as i8 as u8);
        }
        put_bytes(out, &b);
    }
    fn decode(&mut self, wire: TypeId, r: &mut Reader<'_>) -> Result<()> {
        if !matches!(
            r.types.get(&wire),
            Some(TypeDef {
                kind: Kind::Opaque,
                ..
            })
        ) {
            bail!("gob: type mismatch: expected a timestamp");
        }
        let b = r.bytes()?;
        let seconds = match (b.first(), b.len()) {
            (Some(1), 15) => 0,
            (Some(2), 16) => i32::from(b[15] as i8),
            _ => bail!("Time.UnmarshalBinary: unsupported version or length"),
        };
        let mut r = Reader::new(&b[1..], r.types);
        let mut big_endian =
            |n| Ok::<_, anyhow::Error>(r.take(n)?.iter().fold(0u64, |v, &b| v << 8 | u64::from(b)));
        let (secs, nanos, minutes) = (
            big_endian(8)? as i64,
            big_endian(4)? as u32,
            big_endian(2)? as i16,
        );
        let offset = if minutes == -1 {
            0
        } else {
            i32::from(minutes) * 60 + seconds
        };
        *self = Time::with_offset(secs.wrapping_sub(YEAR_1), nanos, offset);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, Default, PartialEq)]
    struct Item {
        name: String,
        count: i64,
    }
    gob_struct!(Item { "Name" => name, "Count" => count });

    #[derive(Debug, Default, PartialEq)]
    struct Newer {
        extra: BTreeMap<String, Vec<Item>>,
        tag: Option<Item>,
        fixed: [i64; 3],
        id: u64,
        items: Vec<Item>,
        at: Time,
        ok: bool,
    }
    gob_struct!(Newer {
        "Extra" => extra, "Tag" => tag, "Fixed" => fixed, "ID" => id, "Items" => items, "At" => at, "OK" => ok,
    });

    #[derive(Debug, Default, PartialEq)]
    struct Older {
        ok: bool,
        items: Vec<Item>,
        id: u64,
        gone: String,
    }
    gob_struct!(Older { "OK" => ok, "Items" => items, "ID" => id, "Gone" => gone });

    fn newer() -> Newer {
        let item = |name: &str, count| Item {
            name: name.into(),
            count,
        };
        Newer {
            extra: [("k".to_string(), vec![item("x", -1), item("", 0)])].into(),
            tag: Some(item("t", i64::MIN)),
            fixed: [0, 128, -129],
            id: u64::MAX,
            items: vec![item("a", 1), item("b", 70_000)],
            at: Time::parse("2026-12-20T10:30:00.5+01:00").unwrap(),
            ok: true,
        }
    }

    #[test]
    fn values_survive() {
        for v in [newer(), Newer::default()] {
            assert_eq!(decode::<Newer>(&encode(&v)).unwrap(), v);
        }
    }

    #[test]
    fn fields_are_matched_by_name() {
        let (new, old): (Newer, Older) = (newer(), decode(&encode(&newer())).unwrap());
        assert_eq!(
            old,
            Older {
                ok: true,
                items: new.items,
                id: new.id,
                gone: String::new()
            }
        );
    }

    #[test]
    fn damaged_streams_are_errors() {
        let data = encode(&newer());
        for len in 0..data.len() {
            assert!(decode::<Newer>(&data[..len]).is_err(), "{len} bytes");
        }
    }
}
