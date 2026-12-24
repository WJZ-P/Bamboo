//! 二进制 NBT 的读写，只做插件和宿主之间交换数据要用的那一点。
//! Reads and writes binary NBT, only as much as plugins and the host exchange.
use std::collections::BTreeSet;

/// 一个 NBT 值。 / One NBT value.
#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    /// 8 位整数，也用来放布尔。 / An 8-bit integer, also used for booleans.
    Byte(i8),
    /// 16 位整数。 / A 16-bit integer.
    Short(i16),
    /// 32 位整数。 / A 32-bit integer.
    Int(i32),
    /// 64 位整数。 / A 64-bit integer.
    Long(i64),
    /// 单精度小数。 / A single-precision float.
    Float(f32),
    /// 双精度小数。 / A double-precision float.
    Double(f64),
    /// 字节数组。 / A byte array.
    ByteArray(Vec<i8>),
    /// 文本，编码后最多 65535 字节。 / Text of at most 65535 encoded bytes.
    String(String),
    /// 列表，元素种类可以混着。 / A list, whose items may differ in kind.
    List(Vec<Tag>),
    /// 复合，键不能重复。 / A compound with distinct keys.
    Compound(Vec<(String, Tag)>),
    /// 32 位整数数组。 / An array of 32-bit integers.
    IntArray(Vec<i32>),
    /// 64 位整数数组。 / An array of 64-bit integers.
    LongArray(Vec<i64>),
}

/// 嵌套上限，再深的数据谁都读不回去。 / Nesting limit; nothing reads deeper data back.
const DEPTH: usize = 512;
const COMPOUND: u8 = 10;

impl Tag {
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
            Self::Compound(_) => COMPOUND,
            Self::IntArray(_) => 11,
            Self::LongArray(_) => 12,
        }
    }
    /// 复合里的一项。 / A field of a compound.
    pub fn get(&self, key: &str) -> Option<&Tag> {
        let Self::Compound(fields) = self else {
            return None;
        };
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, tag)| tag)
    }

    /// 编成无名根：种类字节加内容。先用 [`Self::flaw`] 查过。
    /// Encodes as an unnamed root: the kind byte and the payload. Check [`Self::flaw`] first.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        out.push(self.kind());
        self.payload(&mut out);
        out
    }
    fn payload(&self, out: &mut Vec<u8>) {
        fn count(out: &mut Vec<u8>, len: usize) {
            out.extend((len as i32).to_be_bytes());
        }
        match self {
            Self::Byte(v) => out.push(*v as u8),
            Self::Short(v) => out.extend(v.to_be_bytes()),
            Self::Int(v) => out.extend(v.to_be_bytes()),
            Self::Long(v) => out.extend(v.to_be_bytes()),
            Self::Float(v) => out.extend(v.to_be_bytes()),
            Self::Double(v) => out.extend(v.to_be_bytes()),
            Self::ByteArray(all) => {
                count(out, all.len());
                out.extend(all.iter().map(|v| *v as u8));
            }
            Self::String(text) => write_text(out, text),
            Self::List(all) => {
                let kind = common_kind(all);
                out.push(kind);
                count(out, all.len());
                for item in all {
                    // 种类混着的列表按复合存，不是复合的、看着像包装的，都再包一层。
                    // A mixed list is stored as compounds; anything else, or a compound that
                    // looks like a wrapper, gets wrapped.
                    let wrap = kind == COMPOUND
                        && match item {
                            Self::Compound(fields) => wraps(fields),
                            _ => true,
                        };
                    if wrap {
                        out.push(item.kind());
                        write_text(out, "");
                        item.payload(out);
                        out.push(0);
                    } else {
                        item.payload(out);
                    }
                }
            }
            Self::Compound(fields) => {
                for (key, value) in fields {
                    out.push(value.kind());
                    write_text(out, key);
                    value.payload(out);
                }
                out.push(0);
            }
            Self::IntArray(all) => {
                count(out, all.len());
                all.iter().for_each(|v| out.extend(v.to_be_bytes()));
            }
            Self::LongArray(all) => {
                count(out, all.len());
                all.iter().for_each(|v| out.extend(v.to_be_bytes()));
            }
        }
    }

    /// 存不下原样的那一项在哪，例如 `.effects[2].id`；都存得下是 `None`。
    /// Where the value would not survive storing, such as `.effects[2].id`, or `None`.
    pub(crate) fn flaw(&self) -> Option<String> {
        self.flaw_at(0)
    }
    fn flaw_at(&self, depth: usize) -> Option<String> {
        let long = |text: &str| text.len() > 0xFFFF / 2 && encoded_len(text) > 0xFFFF;
        match self {
            Self::List(_) | Self::Compound(_) if depth >= DEPTH => Some(String::new()),
            Self::String(text) => long(text).then(String::new),
            Self::List(all) => all
                .iter()
                .enumerate()
                .find_map(|(at, item)| Some(format!("[{at}]{}", item.flaw_at(depth + 1)?))),
            Self::Compound(fields) => {
                let mut seen = BTreeSet::new();
                fields.iter().find_map(|(key, value)| {
                    let inner = if long(key) || (fields.len() > 1 && !seen.insert(key)) {
                        String::new()
                    } else {
                        value.flaw_at(depth + 1)?
                    };
                    // 键名太长时只留开头。 / Only the start of an overlong key.
                    Some(format!(".{key:.64}{inner}"))
                })
            }
            _ => None,
        }
    }

    /// 读一个无名根，必须正好用完全部字节。 / Reads an unnamed root that must use every byte.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut input = Input(bytes);
        let kind = input.byte()?;
        let tag = input.tag(kind, 0)?;
        input.0.is_empty().then_some(tag)
    }

    /// 从 JSON 换过来：整数、小数、文本、列表、对象各归各位，布尔是 0 / 1，空值没有对应的。
    /// From JSON: numbers, text, arrays and objects map directly, booleans become 0 or 1, and
    /// null has no counterpart.
    pub(crate) fn from_json(value: &serde_json::Value) -> Option<Self> {
        use serde_json::Value;
        Some(match value {
            Value::Null => return None,
            Value::Bool(on) => Self::Byte((*on).into()),
            Value::Number(n) => match n.as_i64() {
                Some(n) => i32::try_from(n).map_or(Self::Long(n), Self::Int),
                None => Self::Double(n.as_f64()?),
            },
            Value::String(text) => Self::String(text.clone()),
            Value::Array(all) => {
                Self::List(all.iter().map(Self::from_json).collect::<Option<_>>()?)
            }
            Value::Object(all) => Self::Compound(
                all.iter()
                    .map(|(key, value)| Some((key.clone(), Self::from_json(value)?)))
                    .collect::<Option<_>>()?,
            ),
        })
    }
}

fn wraps(fields: &[(String, Tag)]) -> bool {
    matches!(fields, [(key, _)] if key.is_empty())
}
fn common_kind(all: &[Tag]) -> u8 {
    let Some(first) = all.first().map(Tag::kind) else {
        return 0;
    };
    if all.iter().all(|item| item.kind() == first) {
        first
    } else {
        COMPOUND
    }
}

/// Java 的「改过的 UTF-8」：零写成两个字节，四字节的字符拆成一对代理项各写三个字节。
/// Java's modified UTF-8: NUL takes two bytes and a four-byte character becomes a surrogate pair
/// of three bytes each.
fn encoded_len(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '\0' => 2,
            c if c.len_utf8() == 4 => 6,
            c => c.len_utf8(),
        })
        .sum()
}
fn write_text(out: &mut Vec<u8>, text: &str) {
    out.extend((encoded_len(text) as u16).to_be_bytes());
    if text.bytes().all(|b| b != 0 && b < 0xF0) {
        out.extend(text.as_bytes());
        return;
    }
    for c in text.chars() {
        if c == '\0' {
            out.extend([0xC0, 0x80]);
        } else if c.len_utf8() < 4 {
            out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                let unit = *unit;
                out.extend([
                    0xE0 | (unit >> 12) as u8,
                    0x80 | (unit >> 6 & 0x3F) as u8,
                    0x80 | (unit & 0x3F) as u8,
                ]);
            }
        }
    }
}
fn read_text(bytes: &[u8]) -> Option<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    let mut units = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        let tail = |b: u8| (b & 0xC0 == 0x80).then_some(u16::from(b & 0x3F));
        rest = match *rest {
            [] => break,
            [a, ref rest @ ..] if a < 0x80 => {
                units.push(a.into());
                rest
            }
            [a, b, ref rest @ ..] if a & 0xE0 == 0xC0 => {
                units.push(u16::from(a & 0x1F) << 6 | tail(b)?);
                rest
            }
            [a, b, c, ref rest @ ..] if a & 0xF0 == 0xE0 => {
                units.push(u16::from(a & 0x0F) << 12 | tail(b)? << 6 | tail(c)?);
                rest
            }
            _ => return None,
        };
    }
    // Java 的字符串里可以有落单的代理项，Rust 的不行，换成替换字符。
    // Java strings may hold lone surrogates and Rust's may not, so those become U+FFFD.
    Some(String::from_utf16_lossy(&units))
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn byte(&mut self) -> Option<u8> {
        self.array::<1>().map(|[b]| b)
    }
    fn text(&mut self) -> Option<String> {
        let len = u16::from_be_bytes(self.array()?);
        read_text(self.take(len.into())?)
    }
    /// 个数，和后面的字节对不上就不分配。 / A count, checked against what is left before allocating.
    fn count(&mut self, least: usize) -> Option<usize> {
        let count = usize::try_from(i32::from_be_bytes(self.array()?)).ok()?;
        (count.checked_mul(least)? <= self.0.len()).then_some(count)
    }
    fn tag(&mut self, kind: u8, depth: usize) -> Option<Tag> {
        if matches!(kind, 9 | COMPOUND) && depth >= DEPTH {
            return None;
        }
        Some(match kind {
            1 => Tag::Byte(self.byte()? as i8),
            2 => Tag::Short(i16::from_be_bytes(self.array()?)),
            3 => Tag::Int(i32::from_be_bytes(self.array()?)),
            4 => Tag::Long(i64::from_be_bytes(self.array()?)),
            5 => Tag::Float(f32::from_be_bytes(self.array()?)),
            6 => Tag::Double(f64::from_be_bytes(self.array()?)),
            7 => {
                let count = self.count(1)?;
                Tag::ByteArray(self.take(count)?.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.text()?),
            9 => {
                let kind = self.byte()?;
                let count = self.count(1)?;
                if kind == 0 && count > 0 {
                    return None;
                }
                let mut all = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    all.push(match self.tag(kind, depth + 1)? {
                        Tag::Compound(mut fields) if wraps(&fields) => fields.pop()?.1,
                        item => item,
                    });
                }
                Tag::List(all)
            }
            COMPOUND => {
                let mut fields: Vec<(String, Tag)> = Vec::new();
                loop {
                    let kind = self.byte()?;
                    if kind == 0 {
                        break Tag::Compound(fields);
                    }
                    let key = self.text()?;
                    let value = self.tag(kind, depth + 1)?;
                    // 键重复时和原版一样，后面的算数。 / Of repeated keys the last counts, as in vanilla.
                    match fields.iter_mut().find(|(name, _)| *name == key) {
                        Some(field) => field.1 = value,
                        None => fields.push((key, value)),
                    }
                }
            }
            11 => {
                let count = self.count(4)?;
                let (all, _) = self.take(count * 4)?.as_chunks();
                Tag::IntArray(all.iter().map(|v| i32::from_be_bytes(*v)).collect())
            }
            12 => {
                let count = self.count(8)?;
                let (all, _) = self.take(count * 8)?.as_chunks();
                Tag::LongArray(all.iter().map(|v| i64::from_be_bytes(*v)).collect())
            }
            _ => return None,
        })
    }
}

macro_rules! from {
    ($($ty:ty => $name:ident),*) => {$(
        impl From<$ty> for Tag {
            fn from(value: $ty) -> Self {
                Self::$name(value.into())
            }
        }
    )*};
}
from!(bool => Byte, i8 => Byte, i16 => Short, i32 => Int, i64 => Long, f32 => Float, f64 => Double,
    &str => String, String => String, Vec<Tag> => List, Vec<(String, Tag)> => Compound,
    Vec<i32> => IntArray, Vec<i64> => LongArray);

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_nbt as host;

    /// 和宿主那一份对着看，两边都读得懂对方写的。 / Compared with the host's own implementation.
    fn theirs(tag: &Tag) -> host::Tag {
        match tag {
            Tag::Byte(v) => host::Tag::Byte(*v),
            Tag::Short(v) => host::Tag::Short(*v),
            Tag::Int(v) => host::Tag::Int(*v),
            Tag::Long(v) => host::Tag::Long(*v),
            Tag::Float(v) => host::Tag::Float(*v),
            Tag::Double(v) => host::Tag::Double(*v),
            Tag::ByteArray(v) => host::Tag::ByteArray(v.clone()),
            Tag::String(v) => host::Tag::String(v.clone()),
            Tag::List(v) => host::Tag::List(v.iter().map(theirs).collect()),
            Tag::Compound(v) => {
                host::Tag::Compound(v.iter().map(|(k, v)| (k.clone(), theirs(v))).collect())
            }
            Tag::IntArray(v) => host::Tag::IntArray(v.clone()),
            Tag::LongArray(v) => host::Tag::LongArray(v.clone()),
        }
    }
    fn field(key: &str, value: impl Into<Tag>) -> (String, Tag) {
        (key.to_owned(), value.into())
    }

    fn dice(mut random: u64) -> impl FnMut(u64) -> u64 {
        move |n| {
            random = random.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(9);
            (random >> 33) % n
        }
    }
    fn grow(roll: &mut impl FnMut(u64) -> u64, depth: u32) -> Tag {
        let kinds = if depth > 4 { 10 } else { 12 };
        let len = roll(4) as usize;
        match roll(kinds) {
            0 => Tag::Byte(roll(256) as u8 as i8),
            1 => Tag::Short(roll(65536) as u16 as i16),
            2 => Tag::Int(roll(1 << 31) as i32 - 5),
            3 => Tag::Long(roll(1 << 31) as i64 * -977),
            4 => Tag::Float(roll(999) as f32 / 7.),
            5 => Tag::Double(roll(999) as f64 / -7.),
            6 => Tag::ByteArray(vec![-3; len]),
            7 => ["", "普通", "a\0b", "竹\u{1F43C}子"][len].into(),
            8 => Tag::IntArray(vec![-7; len]),
            9 => Tag::LongArray(vec![1 << 40; len]),
            10 => Tag::List((0..len).map(|_| grow(roll, depth + 1)).collect()),
            _ => {
                let key = |at: usize| {
                    if at == 0 {
                        String::new()
                    } else {
                        at.to_string()
                    }
                };
                let all = (0..len).map(|at| (key(at), grow(roll, depth + 1)));
                Tag::Compound(all.collect())
            }
        }
    }

    /// 每个种类、混着的列表、长得像包装的复合、零字符和表情，写出来的字节和宿主一样。
    /// Every kind, mixed lists, compounds that look like wrappers, NUL and emoji: same bytes.
    #[test]
    fn bytes_agree_with_the_host_both_ways() {
        let wrapper = Tag::Compound(vec![field("", 5)]);
        let mut roll = dice(7);
        let mut all: Vec<_> = (0..3000).map(|_| grow(&mut roll, 0)).collect();
        all.push(Tag::List(vec![
            wrapper.clone(),
            Tag::Int(1),
            wrapper.clone(),
        ]));
        all.push(Tag::List(vec![wrapper]));
        for tag in all {
            let mut expected = Vec::new();
            theirs(&tag).write_network(&mut expected);
            let ours = tag.encode();
            assert_eq!(ours, expected, "{tag:?}");
            assert_eq!(Tag::decode(&ours).as_ref(), Some(&tag));
            assert_eq!(tag.flaw(), None);
            // 截断的不会读出界，也不会当成好的。 / Truncated input neither overreads nor passes.
            for cut in 0..ours.len() {
                assert_eq!(Tag::decode(&ours[..cut]), None, "{cut} of {ours:?}");
            }
        }
    }

    /// 改坏几个字节：宿主收的我们都收、读成一样的，宿主不收的我们也不收。
    /// With a few bytes damaged, both accept the same input, read the same and refuse the rest.
    #[test]
    fn damaged_bytes_mean_the_same_to_both() {
        let mut roll = dice(11);
        let mut taken = 0;
        for _ in 0..60_000 {
            let mut bytes = grow(&mut roll, 0).encode();
            for _ in 0..=roll(3) {
                let at = roll(bytes.len() as u64) as usize;
                match roll(4) {
                    // 多半改成种类编号和小的个数。 / Mostly kinds and small counts.
                    0 => bytes[at] = roll(14) as u8,
                    1 => bytes[at] = roll(256) as u8,
                    2 => bytes.insert(at, roll(14) as u8),
                    _ if bytes.len() > 1 => drop(bytes.remove(at)),
                    _ => {}
                }
            }
            let mut reader = host::Reader::new(&bytes, host::Accounter::default_quota());
            let read = reader.tag().ok().filter(|_| reader.read() == bytes.len());
            let ours = Tag::decode(&bytes);
            taken += u32::from(ours.is_some());
            let [ours, theirs] = [ours.map(|tag| theirs(&tag)), read]
                // 原版读到负零给的是零。 / Vanilla reads a negative zero as zero.
                .map(|tag| format!("{tag:?}").replace("(-0.0)", "(0.0)"));
            // 落单的代理项宿主不收，我们换成替换字符，见 `read_text`。
            // The host refuses a lone surrogate and `read_text` replaces it.
            if theirs != "None" || !ours.contains('\u{FFFD}') {
                assert_eq!(ours, theirs, "{bytes:?}");
            }
        }
        assert!((5_000..55_000).contains(&taken), "{taken}");
    }

    #[test]
    fn what_would_not_survive_is_named_and_nonsense_is_refused() {
        let long = "竹".repeat(21_846);
        for (tag, at) in [
            (long.as_str().into(), ""),
            (Tag::Compound(vec![field("a", 1), field("a", 2)]), ".a"),
            (
                Tag::Compound(vec![field(
                    "effects",
                    vec![Tag::Int(1), Tag::Compound(vec![field("id", long.as_str())])],
                )]),
                ".effects[1].id",
            ),
        ] {
            assert_eq!(tag.flaw().as_deref(), Some(at));
        }
        let deep = |n| (0..n).fold(Tag::Int(1), |inner, _| Tag::List(vec![inner]));
        assert_eq!(deep(DEPTH).flaw(), None);
        assert_eq!(Tag::decode(&deep(DEPTH).encode()), Some(deep(DEPTH)));
        assert!(deep(DEPTH + 1).flaw().is_some());
        assert_eq!(Tag::decode(&deep(DEPTH + 1).encode()), None);
        for bad in [
            &[][..],
            &[0],
            &[13],
            &[3, 0, 0, 0],
            &[3, 0, 0, 0, 1, 9],
            &[9, 0, 0, 0, 0, 1],
            &[9, 1, 0xFF, 0xFF, 0xFF, 0xFF],
            &[12, 0x7F, 0xFF, 0xFF, 0xFF],
            &[8, 0, 1, 0xFF],
        ] {
            assert_eq!(Tag::decode(bad), None, "{bad:?}");
        }
        let json = serde_json::json!({ "on": true, "n": [1, 2.5, 1i64 << 40] });
        assert_eq!(
            Tag::from_json(&json).unwrap().get("n"),
            Some(&Tag::List(vec![
                Tag::Int(1),
                Tag::Double(2.5),
                Tag::Long(1 << 40)
            ]))
        );
        assert_eq!(Tag::from_json(&serde_json::Value::Null), None);
    }
}
