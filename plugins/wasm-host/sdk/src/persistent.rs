//! 类型化的持久数据、物品副本和岛内状态。 / Typed persistent data, stack copies and island state.
use crate::{DataTarget, Item, Status, api, bindings};
use std::{fmt::Display, marker::PhantomData, str::FromStr};

const DATA_PLAYER: u8 = 1;
const DATA_ENTITY: u8 = 2;
const DATA_CHUNK: u8 = 3;
const DATA_BLOCK_ENTITY: u8 = 4;
const DATA_ITEM: u8 = 5;
const DATA_PLAYER_FILE: u8 = 6;

fn target(kind: u8, owner: u64, pos: crate::BlockPos) -> DataTarget {
    DataTarget { owner, pos, kind }
}
const ORIGIN: crate::BlockPos = crate::BlockPos { x: 0, y: 0, z: 0 };

impl DataTarget {
    /// 玩家。 / A player.
    pub fn player(player: u64) -> Self {
        target(DATA_PLAYER, player, ORIGIN)
    }
    /// 离线玩家的存档，句柄来自 [`api::open_player`]。
    /// An offline player's save, with the handle from [`api::open_player`].
    pub fn player_file(data: u64) -> Self {
        target(DATA_PLAYER_FILE, data, ORIGIN)
    }
    /// 非玩家实体。 / A non-player entity.
    pub fn entity(entity: u64) -> Self {
        target(DATA_ENTITY, entity, ORIGIN)
    }
    /// 含这一格的区块。 / The chunk containing a cell.
    pub fn chunk(dimension: u64, pos: crate::BlockPos) -> Self {
        target(DATA_CHUNK, dimension, pos)
    }
    /// 方块实体。 / A block entity.
    pub fn block_entity(dimension: u64, pos: crate::BlockPos) -> Self {
        target(DATA_BLOCK_ENTITY, dimension, pos)
    }
}

/// 能存进持久数据的值，编码成一个无名的网络格式 NBT 标签。
/// A value stored in persistent data, encoded as one nameless network NBT tag.
///
/// 列表是 `Vec<Tag>`，复合是 [`Compound`](crate::Compound)；自己的结构也可以实现这个 trait。
/// Lists are `Vec<Tag>` and compounds are [`Compound`](crate::Compound); types of your own can
/// implement this trait too.
pub trait PersistentValue: Sized {
    /// NBT 类型编号。 / NBT type id.
    const KIND: u8;
    /// 编码内容，不含类型编号。 / Encode the payload without its type id.
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status>;
    /// 解码内容，必须用完全部字节。 / Decode a payload, consuming every byte.
    fn decode(payload: &[u8]) -> Result<Self, Status>;
}

macro_rules! number {
    ($ty:ty, $kind:literal) => {
        impl PersistentValue for $ty {
            const KIND: u8 = $kind;
            fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
                out.extend_from_slice(&self.to_be_bytes());
                Ok(())
            }
            fn decode(payload: &[u8]) -> Result<Self, Status> {
                Ok(Self::from_be_bytes(
                    payload.try_into().map_err(|_| Status::INVALID)?,
                ))
            }
        }
    };
}
number!(i8, 1);
number!(i16, 2);
number!(i32, 3);
number!(i64, 4);
number!(f32, 5);
number!(f64, 6);

macro_rules! array {
    ($ty:ty, $kind:literal) => {
        impl PersistentValue for Vec<$ty> {
            const KIND: u8 = $kind;
            fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
                let len = i32::try_from(self.len()).map_err(|_| Status::INVALID)?;
                out.extend_from_slice(&len.to_be_bytes());
                out.extend(self.iter().flat_map(|value| value.to_be_bytes()));
                Ok(())
            }
            fn decode(payload: &[u8]) -> Result<Self, Status> {
                let (len, rest) = payload.split_first_chunk::<4>().ok_or(Status::INVALID)?;
                let (values, extra) = rest.as_chunks::<{ size_of::<$ty>() }>();
                if !extra.is_empty()
                    || usize::try_from(i32::from_be_bytes(*len)) != Ok(values.len())
                {
                    return Err(Status::INVALID);
                }
                Ok(values
                    .iter()
                    .map(|value| <$ty>::from_be_bytes(*value))
                    .collect())
            }
        }
    };
}
array!(i32, 11);
array!(i64, 12);

impl PersistentValue for Vec<u8> {
    const KIND: u8 = 7;
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
        let len = i32::try_from(self.len()).map_err(|_| Status::INVALID)?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(self);
        Ok(())
    }
    fn decode(payload: &[u8]) -> Result<Self, Status> {
        let (len, rest) = payload.split_first_chunk::<4>().ok_or(Status::INVALID)?;
        if usize::try_from(i32::from_be_bytes(*len)) != Ok(rest.len()) {
            return Err(Status::INVALID);
        }
        Ok(rest.to_vec())
    }
}

/// NBT 文本用改良的 UTF-8：零字符写成两个字节，基本平面以外的字符写成两个三字节的代理。
/// NBT text is modified UTF-8: NUL takes two bytes and characters beyond the basic plane
/// become two three-byte surrogates.
impl PersistentValue for String {
    const KIND: u8 = 8;
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), Status> {
        let mut text = Vec::with_capacity(self.len());
        for c in self.chars() {
            match c as u32 {
                0 => text.extend_from_slice(&[0xC0, 0x80]),
                n if n < 0x1_0000 => text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                n => {
                    let n = n - 0x1_0000;
                    for unit in [0xD800 + (n >> 10), 0xDC00 + (n & 0x3FF)] {
                        text.extend_from_slice(&[
                            0xE0 | (unit >> 12) as u8,
                            0x80 | ((unit >> 6) & 0x3F) as u8,
                            0x80 | (unit & 0x3F) as u8,
                        ]);
                    }
                }
            }
        }
        let len = u16::try_from(text.len()).map_err(|_| Status::INVALID)?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&text);
        Ok(())
    }
    fn decode(payload: &[u8]) -> Result<Self, Status> {
        let (len, rest) = payload.split_first_chunk::<2>().ok_or(Status::INVALID)?;
        if usize::from(u16::from_be_bytes(*len)) != rest.len() {
            return Err(Status::INVALID);
        }
        let mut units = Vec::with_capacity(rest.len());
        let mut bytes = rest.iter().copied();
        while let Some(first) = bytes.next() {
            let mut tail = || bytes.next().filter(|b| b & 0xC0 == 0x80).map(u16::from);
            let unit = match first {
                0x00..=0x7F => u16::from(first),
                0xC0..=0xDF => {
                    (u16::from(first & 0x1F) << 6) | (tail().ok_or(Status::INVALID)? & 0x3F)
                }
                0xE0..=0xEF => {
                    let second = tail().ok_or(Status::INVALID)? & 0x3F;
                    let third = tail().ok_or(Status::INVALID)? & 0x3F;
                    (u16::from(first & 0x0F) << 12) | (second << 6) | third
                }
                _ => return Err(Status::INVALID),
            };
            units.push(unit);
        }
        String::from_utf16(&units).map_err(|_| Status::INVALID)
    }
}

fn check(key: &str) -> Result<(), Status> {
    if key.is_empty() {
        return Err(Status::INVALID);
    }
    Ok(())
}

/// 类型化的键，名字空间是本插件：别的插件读不到也写不了。键名只用小写字母、数字和 `/._-`。
/// A typed key in this plugin's namespace, invisible to other plugins. Names use lowercase
/// letters, digits and `/._-`.
pub struct PersistentKey<'a, T> {
    name: &'a str,
    ty: PhantomData<fn() -> T>,
}

impl<'a, T: PersistentValue> PersistentKey<'a, T> {
    /// 声明一个键。 / Declare a key.
    pub const fn new(name: &'a str) -> Self {
        Self {
            name,
            ty: PhantomData,
        }
    }
    /// 读一项；存在但类型不符时返回 `INVALID`。 / Read a value; a type mismatch is `INVALID`.
    pub fn get(&self, target: DataTarget) -> Result<Option<T>, Status> {
        check(self.name)?;
        match bindings::persistent_get(target, self.name, T::KIND) {
            Ok(data) => match data.split_first() {
                Some((&kind, payload)) if kind == T::KIND => T::decode(payload).map(Some),
                _ => Err(Status::INVALID),
            },
            Err(status) if status == Status::NOT_FOUND.0 => Ok(None),
            Err(status) => Err(Status(status)),
        }
    }
    /// 写一项。 / Store a value.
    pub fn set(&self, target: DataTarget, value: &T) -> Result<(), Status> {
        check(self.name)?;
        let mut data = vec![T::KIND];
        value.encode(&mut data)?;
        bindings::persistent_set(target, self.name, T::KIND, &data).map_err(Status)
    }
    /// 键是否存在。 / Whether the key exists.
    pub fn has(&self, target: DataTarget) -> Result<bool, Status> {
        bindings::persistent_has(target, self.name).map_err(Status)
    }
    /// 删掉一项。 / Remove a value.
    pub fn remove(&self, target: DataTarget) -> Result<(), Status> {
        bindings::persistent_remove(target, self.name).map_err(Status)
    }
}

/// 本次回调内宿主持有的完整物品副本。 / A complete stack copy the host holds for this callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemCopy(pub(crate) u64);

impl ItemCopy {
    /// Encode this callback-scoped stack as an owned NBT payload.
    pub fn encode(self) -> Result<Vec<u8>, Status> {
        bindings::item_encode(self.0).map_err(Status)
    }

    /// 这份物品的持久数据目标。 / Persistent data target of this stack.
    pub fn target(self) -> DataTarget {
        target(DATA_ITEM, self.0, ORIGIN)
    }
    /// 物品编号和数量。 / Item id and count.
    pub fn info(self) -> Result<Item, Status> {
        bindings::item_info(self.0).map_err(Status)
    }
    /// 改数量。 / Change the count.
    pub fn set_count(self, count: i32) -> Result<(), Status> {
        bindings::item_count(self.0, count).map_err(Status)
    }
    /// 按注册名读组件：文本类组件是 JSON，其余是存档格式的 NBT。
    /// Read a component by registry name: JSON for text components, archive NBT otherwise.
    pub fn component(self, name: &str) -> Result<Vec<u8>, Status> {
        bindings::item_component(self.0, name).map_err(Status)
    }
    /// 按注册名写组件，空内容表示删掉这个组件。
    /// Write a component by registry name; empty data removes it.
    pub fn set_component(self, name: &str, data: &[u8]) -> Result<(), Status> {
        bindings::set_item_component(self.0, name, data).map_err(Status)
    }
    /// 设置 JSON 名称。 / Set the JSON custom name.
    pub fn set_custom_name(self, json: &str) -> Result<(), Status> {
        if json.is_empty() {
            return Err(Status::INVALID);
        }
        self.set_component("custom_name", json.as_bytes())
    }
    /// 设置描述，内容是 JSON 文本组件数组。 / Set lore from a JSON component array.
    pub fn set_lore(self, json: &str) -> Result<(), Status> {
        if json.is_empty() {
            return Err(Status::INVALID);
        }
        self.set_component("lore", json.as_bytes())
    }
}

/// 由岛持有的插件状态：新岛取缺省值，合岛保留接收岛的值。值存成文本。
/// Plugin state owned by an island: new islands start from the default and merges keep the
/// survivor's value. Values are stored as text.
pub struct IslandLocal<T> {
    slot: u64,
    marker: PhantomData<fn() -> T>,
}

impl<T> IslandLocal<T> {
    /// 绑定本插件里的一个槽号。
    /// Bind a slot of this plugin.
    pub const fn new(slot: u64) -> Self {
        Self {
            slot,
            marker: PhantomData,
        }
    }
}

impl<T: Default + FromStr + Display> IslandLocal<T> {
    /// 读本岛的值。 / Read this island's value.
    pub fn get(&self) -> Result<T, Status> {
        match api::island_value(self.slot)? {
            None => Ok(T::default()),
            Some(text) => text.parse().map_err(|_| Status::INVALID),
        }
    }
    /// 写本岛的值。 / Write this island's value.
    pub fn set(&self, value: &T) -> Result<(), Status> {
        api::set_island_value(self.slot, &value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round<T: PersistentValue + PartialEq + std::fmt::Debug>(value: T, bytes: &[u8]) {
        let mut out = Vec::new();
        value.encode(&mut out).unwrap();
        assert_eq!(out, bytes);
        assert_eq!(T::decode(&out).unwrap(), value);
    }

    #[test]
    fn values_use_big_endian_network_nbt() {
        round(-2i8, &[0xFE]);
        round(0x0102_0304i32, &[1, 2, 3, 4]);
        round(-1i64, &[0xFF; 8]);
        round(-2i16, &[0xFF, 0xFE]);
        round(1.5f64, &1.5f64.to_be_bytes());
        round(0.1f32, &0.1f32.to_be_bytes());
        round(
            vec![1i32, -1],
            &[0, 0, 0, 2, 0, 0, 0, 1, 255, 255, 255, 255],
        );
        round(vec![2i64], &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
        round(Vec::<i64>::new(), &[0; 4]);
        round(vec![7u8, 8], &[0, 0, 0, 2, 7, 8]);
        round("hé".to_owned(), &[0, 3, b'h', 0xC3, 0xA9]);
    }

    #[test]
    fn text_uses_modified_utf8() {
        round("\0".to_owned(), &[0, 2, 0xC0, 0x80]);
        round("😀".to_owned(), &[0, 6, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]);
        assert_eq!(String::decode(&[0, 1, 0xFF]), Err(Status::INVALID));
        assert_eq!(i32::decode(&[1, 2, 3]), Err(Status::INVALID));
        assert_eq!(Vec::<u8>::decode(&[0, 0, 0, 3, 1]), Err(Status::INVALID));
        for wrong in [&[0, 0, 0, 1][..], &[0, 0, 0, 1, 0, 0, 0, 0, 9], &[0; 8]] {
            assert_eq!(Vec::<i32>::decode(wrong), Err(Status::INVALID));
        }
    }
}
