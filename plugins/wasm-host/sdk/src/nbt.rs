//! 任意形状的 NBT 值，写法和原生 SDK 的 `Tag` 一样。
//! NBT values of any shape, written the way the native SDK writes its `Tag`.
use crate::{PersistentValue, Status};
use std::collections::BTreeSet;

/// 一个 NBT 值。 / One NBT value.
#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    /// 1
    Byte(i8),
    /// 2
    Short(i16),
    /// 3
    Int(i32),
    /// 4
    Long(i64),
    /// 5
    Float(f32),
    /// 6
    Double(f64),
    /// 7
    ByteArray(Vec<i8>),
    /// 8，编码后最多 65535 字节。 / 8, at most 65535 encoded bytes.
    String(String),
    /// 9，元素可以是不同种类。 / 9, whose elements may differ in kind.
    List(Vec<Tag>),
    /// 10，同一个键只能出现一次。 / 10, taking each key once.
    Compound(Compound),
    /// 11
    IntArray(Vec<i32>),
    /// 12
    LongArray(Vec<i64>),
}

/// 复合的字段，按写入的顺序。 / Fields of a compound in the order written.
pub type Compound = Vec<(String, Tag)>;

/// 列表和复合最多套这么多层；guest 的调用栈只有 256 KiB。
/// Deepest nesting of lists and compounds; a guest has a call stack of just 256 KiB.
const DEPTH: u32 = 128;
const COMPOUND: u8 = <Compound as PersistentValue>::KIND;

impl Tag {
    /// 编成一个无名的标签，种类编号在最前面；物品组件就用这种写法。
    /// Encode as one nameless tag led by its kind, the form item components use.
    pub fn encode(&self) -> Result<Vec<u8>, Status> {
        let mut out = vec![self.kind()];
        self.write(&mut out, 0)?;
        Ok(out)
    }

    /// 解码 [`Self::encode`] 的结果，必须用完全部字节。
    /// Decode what [`Self::encode`] writes, consuming every byte.
    pub fn decode(bytes: &[u8]) -> Result<Self, Status> {
        let (&kind, payload) = bytes.split_first().ok_or(Status::INVALID)?;
        whole(kind, payload)
    }

    fn kind(&self) -> u8 {
        match self {
            Self::Byte(_) => 1,
            Self::Short(_) => 2,
            Self::Int(_) => 3,
            Self::Long(_) => 4,
            Self::Float(_) => 5,
            Self::Double(_) => 6,
            Self::ByteArray(_) => 7,
            Self::String(_) => 8,
            Self::List(_) => 9,
            Self::Compound(_) => 10,
            Self::IntArray(_) => 11,
            Self::LongArray(_) => 12,
        }
    }

    fn write(&self, out: &mut Vec<u8>, depth: u32) -> Result<(), Status> {
        match self {
            Self::Byte(value) => value.encode(out),
            Self::Short(value) => value.encode(out),
            Self::Int(value) => value.encode(out),
            Self::Long(value) => value.encode(out),
            Self::Float(value) => value.encode(out),
            Self::Double(value) => value.encode(out),
            Self::ByteArray(values) => {
                length(values.len(), out)?;
                out.extend(values.iter().map(|&value| value as u8));
                Ok(())
            }
            Self::String(value) => value.encode(out),
            Self::List(values) => list(values, out, depth),
            Self::Compound(fields) => compound(fields, out, depth),
            Self::IntArray(values) => values.encode(out),
            Self::LongArray(values) => values.encode(out),
        }
    }
}

fn length(len: usize, out: &mut Vec<u8>) -> Result<(), Status> {
    i32::try_from(len).map_err(|_| Status::INVALID)?.encode(out)
}

/// 种类不同的元素各包一层只有空键的复合，和游戏自己的存法一样。
/// Elements of differing kinds are each wrapped in a compound with one empty key, as the game
/// itself stores them.
fn list(values: &[Tag], out: &mut Vec<u8>, depth: u32) -> Result<(), Status> {
    if depth >= DEPTH {
        return Err(Status::INVALID);
    }
    let kind = match values {
        [] => 0,
        [first, rest @ ..] if rest.iter().all(|tag| tag.kind() == first.kind()) => first.kind(),
        _ => COMPOUND,
    };
    out.push(kind);
    length(values.len(), out)?;
    for value in values {
        // 本来就像包装的也要再包一层，不然读回来会被拆掉。
        // One that already looks wrapped is wrapped again, or reading would unwrap it.
        let plain = matches!(value, Tag::Compound(fields) if !wrapper(fields));
        if kind == COMPOUND && !plain {
            out.extend([value.kind(), 0, 0]);
            value.write(out, depth + 2)?;
            out.push(0);
        } else {
            value.write(out, depth + 1)?;
        }
    }
    Ok(())
}

fn wrapper(fields: &[(String, Tag)]) -> bool {
    matches!(fields, [(key, _)] if key.is_empty())
}

fn compound(fields: &[(String, Tag)], out: &mut Vec<u8>, depth: u32) -> Result<(), Status> {
    let mut keys = BTreeSet::new();
    if depth >= DEPTH || !fields.iter().all(|(key, _)| keys.insert(key)) {
        return Err(Status::INVALID);
    }
    for (key, value) in fields {
        out.push(value.kind());
        key.encode(out)?;
        value.write(out, depth + 1)?;
    }
    out.push(0);
    Ok(())
}

fn take<'a>(from: &mut &'a [u8], len: usize) -> Result<&'a [u8], Status> {
    let (taken, rest) = from.split_at_checked(len).ok_or(Status::INVALID)?;
    *from = rest;
    Ok(taken)
}

/// 前面带四字节个数的一段，每个元素 `size` 字节；个数也留在里面。
/// A run led by its four-byte count, which stays included, with `size` bytes per element.
fn array<'a>(from: &mut &'a [u8], size: usize) -> Result<&'a [u8], Status> {
    let head = from.first_chunk::<4>().ok_or(Status::INVALID)?;
    let len = usize::try_from(i32::from_be_bytes(*head)).map_err(|_| Status::INVALID)?;
    let bytes = len.checked_mul(size).and_then(|len| len.checked_add(4));
    take(from, bytes.ok_or(Status::INVALID)?)
}

fn text(from: &mut &[u8]) -> Result<String, Status> {
    let head = from.first_chunk::<2>().ok_or(Status::INVALID)?;
    let len = usize::from(u16::from_be_bytes(*head));
    String::decode(take(from, len + 2)?)
}

fn read(kind: u8, from: &mut &[u8], depth: u32) -> Result<Tag, Status> {
    if depth > DEPTH {
        return Err(Status::INVALID);
    }
    Ok(match kind {
        1 => Tag::Byte(i8::decode(take(from, 1)?)?),
        2 => Tag::Short(i16::decode(take(from, 2)?)?),
        3 => Tag::Int(i32::decode(take(from, 4)?)?),
        4 => Tag::Long(i64::decode(take(from, 8)?)?),
        5 => Tag::Float(f32::decode(take(from, 4)?)?),
        6 => Tag::Double(f64::decode(take(from, 8)?)?),
        7 => Tag::ByteArray(array(from, 1)?[4..].iter().map(|&b| b as i8).collect()),
        8 => Tag::String(text(from)?),
        9 => {
            let kind = take(from, 1)?[0];
            let len = i32::decode(take(from, 4)?)?;
            if len < 0 || kind == 0 && len != 0 {
                return Err(Status::INVALID);
            }
            let mut values = Vec::new();
            for _ in 0..len {
                values.push(match read(kind, from, depth + 1)? {
                    Tag::Compound(mut fields) if wrapper(&fields) => fields.remove(0).1,
                    value => value,
                });
            }
            Tag::List(values)
        }
        10 => {
            let mut fields = Vec::new();
            loop {
                match take(from, 1)?[0] {
                    0 => break Tag::Compound(fields),
                    kind => fields.push((text(from)?, read(kind, from, depth + 1)?)),
                }
            }
        }
        11 => Tag::IntArray(Vec::decode(array(from, 4)?)?),
        12 => Tag::LongArray(Vec::decode(array(from, 8)?)?),
        _ => return Err(Status::INVALID),
    })
}

fn whole(kind: u8, mut payload: &[u8]) -> Result<Tag, Status> {
    let tag = read(kind, &mut payload, 0)?;
    payload.is_empty().then_some(tag).ok_or(Status::INVALID)
}

impl PersistentValue for Vec<Tag> {
    const KIND: u8 = 9;
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
        list(self, out, 0)
    }
    fn decode(payload: &[u8]) -> Result<Self, Status> {
        match whole(Self::KIND, payload)? {
            Tag::List(values) => Ok(values),
            _ => Err(Status::INVALID),
        }
    }
}

impl PersistentValue for Compound {
    const KIND: u8 = 10;
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
        compound(self, out, 0)
    }
    fn decode(payload: &[u8]) -> Result<Self, Status> {
        match whole(Self::KIND, payload)? {
            Tag::Compound(fields) => Ok(fields),
            _ => Err(Status::INVALID),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &str, value: Tag) -> (String, Tag) {
        (key.to_owned(), value)
    }

    #[test]
    fn every_kind_survives_inside_a_compound() {
        let value = vec![
            field("byte", Tag::Byte(-1)),
            field("short", Tag::Short(-2)),
            field("int", Tag::Int(3)),
            field("long", Tag::Long(i64::MIN)),
            field("float", Tag::Float(0.1)),
            field("double", Tag::Double(0.2)),
            field("bytes", Tag::ByteArray(vec![-1, 2])),
            field("text", Tag::String("\0 😀".into())),
            field("ints", Tag::IntArray(vec![1, -1])),
            field("longs", Tag::LongArray(vec![2])),
            field("empty", Tag::List(vec![])),
            field("same", Tag::List(vec![Tag::Int(1), Tag::Int(2)])),
            field(
                "mixed",
                Tag::List(vec![
                    Tag::Int(1),
                    Tag::String("b".into()),
                    Tag::Compound(vec![field("c", Tag::Byte(1))]),
                    Tag::Compound(vec![field("", Tag::Byte(1))]),
                ]),
            ),
        ];
        let mut out = Vec::new();
        PersistentValue::encode(&value, &mut out).unwrap();
        assert_eq!(Compound::decode(&out).unwrap(), value);
        // 少一个字节、多一个字节都不算。 / One byte less or more is refused.
        for len in 0..out.len() {
            assert_eq!(Compound::decode(&out[..len]), Err(Status::INVALID), "{len}");
        }
        out.push(0);
        assert_eq!(Compound::decode(&out), Err(Status::INVALID));
        let tag = Tag::Compound(value);
        assert_eq!(Tag::decode(&tag.encode().unwrap()).unwrap(), tag);
    }

    #[test]
    fn mixed_lists_use_the_official_wrapping() {
        let bytes = Tag::List(vec![Tag::Byte(5), Tag::Short(6)]).encode();
        let wrapped = [
            &[9, 10, 0, 0, 0, 2][..],
            &[1, 0, 0, 5, 0],
            &[2, 0, 0, 0, 6, 0],
        ];
        assert_eq!(bytes.unwrap(), wrapped.concat());
    }

    #[test]
    fn what_would_not_be_stored_as_given_is_refused() {
        let twice = vec![field("a", Tag::Byte(1)), field("a", Tag::Byte(2))];
        let long = Tag::String("x".repeat(65_536));
        let deep = |levels| (0..levels).fold(Tag::Int(1), |inner, _| Tag::List(vec![inner]));
        for wrong in [Tag::Compound(twice), long, deep(DEPTH + 1)] {
            assert_eq!(wrong.encode(), Err(Status::INVALID));
        }
        let deepest = deep(DEPTH);
        assert_eq!(Tag::decode(&deepest.encode().unwrap()), Ok(deepest));
        // 别人写坏的数据：过深、个数是负数、说得比实际多。
        // Damaged input: too deep, a negative count and more than there is.
        let nested = [&[9][..], &[9, 0, 0, 0, 1].repeat(5000), &[0; 5]].concat();
        assert_eq!(Tag::decode(&nested), Err(Status::INVALID));
        for bad in [
            &[9, 1, 255, 255, 255, 255][..],
            &[9, 0, 0, 0, 0, 1],
            &[11, 127, 255, 255, 255],
            &[13],
            &[],
        ] {
            assert_eq!(Tag::decode(bad), Err(Status::INVALID), "{bad:?}");
        }
    }
}
