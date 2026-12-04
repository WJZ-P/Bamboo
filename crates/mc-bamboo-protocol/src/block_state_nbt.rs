//! 方块状态在存档 NBT 里的写法：官方 26.3 的 `BlockState.CODEC`。
//!
//! `BlockState.CODEC` 是 `Codec.either(BLOCK.byNameCodec(), FULL_CODEC)`：默认状态写成
//! 裸注册名字符串，其它状态写成 `{ id, properties: { ... } }`（`StateHolder.codec` 按
//! `id` 分派，属性放在 `lenientOptionalFieldOf("properties")` 里，每个属性都写、值都是
//! 字符串）。区块调色板、下落方块、末影人手上的方块、矿车的显示方块、移动中的活塞等
//! 都用它，所以区块存档和实体存档共用这一份。
//!
//! 26.3 之前（DataVersion < 5006）键名是 `Name` / `Properties`，官方读老存档时先由
//! `BlockStateFieldNamesFix` 改名。Bamboo 以前的存档把这种写法和 DataVersion 5023 写在
//! 一起（官方不会再跑修复器，读不出来），这里读的时候两种都认，写一律用新键名。
//!
//! The on-disk NBT shape of a block state: the 26.3 `BlockState.CODEC`, which is
//! `Codec.either(BLOCK.byNameCodec(), FULL_CODEC)`. The default state is a bare registry
//! name; any other state is `{ id, properties: { ... } }` with every property as a string.
//! Chunk palettes and entity / block entity fields all use it. Before DataVersion 5006 the
//! keys were `Name` / `Properties` (renamed by `BlockStateFieldNamesFix`); older Bamboo
//! saves wrote those keys next to DataVersion 5023, which vanilla cannot read, so reading
//! accepts both and writing always uses the new keys.

use mc_bamboo_data::{Block, block_by_name, block_of_state};
use mc_bamboo_nbt::Tag;

/// 官方 `StateHolder.ID_TAG`。
pub const ID_TAG: &str = "id";
/// 官方 `StateHolder.PROPERTIES_TAG`。
pub const PROPERTIES_TAG: &str = "properties";
/// 改名前的键，官方 `NbtUtils.LEGACY_BLOCK_STATE_ID_TAG`。只读不写。
pub const LEGACY_ID_TAG: &str = "Name";
/// 改名前的键，官方 `NbtUtils.LEGACY_BLOCKSTATE_PROPERTY_TAG`。只读不写。
pub const LEGACY_PROPERTIES_TAG: &str = "Properties";

/// 按 `BlockState.CODEC` 写一个状态。状态 ID 不存在时返回 `None`。
///
/// Encode a state the way `BlockState.CODEC` does; `None` for an unknown state id.
pub fn encode(state: u32) -> Option<Tag> {
    let block = block_of_state(state)?;
    if state == block.default_state {
        return Some(Tag::String(block.name.to_owned()));
    }
    let properties: Vec<(String, Tag)> = property_values(block, state)
        .map(|(name, value)| (name.to_owned(), Tag::String(value.to_owned())))
        .collect();
    let mut entries = Vec::with_capacity(2);
    entries.push((ID_TAG.to_owned(), Tag::String(block.name.to_owned())));
    if !properties.is_empty() {
        entries.push((PROPERTIES_TAG.to_owned(), Tag::Compound(properties)));
    }
    Some(Tag::Compound(entries))
}

/// 按 `BlockState.CODEC` 读一个状态：裸注册名，或者 `{ id, properties }`；以前 Bamboo
/// 写过的 `{ Name, Properties }` 也接受（同时有 `id` 时以 `id` 为准）。
///
/// 和官方一样宽松：`properties` 不是复合标签就当没写（默认状态）；某个属性缺了、值不认识
/// 或者不是字符串，就取默认状态里的那个值（`StateDefinition.appendPropertyCodec` 的
/// `fieldOf(name).orElseGet(...)`）；多出来的键不管。值按 `Property.getValue` 读，整数属性
/// 的 `"07"` 就是 7。注册名没有命名空间时补 `minecraft:`（`Identifier.CODEC`）。方块不认识、
/// 形状不对才报错。
///
/// Decode like `BlockState.CODEC`: a bare registry name or `{ id, properties }`; the old
/// Bamboo `{ Name, Properties }` is accepted too (`id` wins when both exist). Missing,
/// unknown or non-string property values take the default state's value, a non-compound
/// `properties` counts as absent, and a name without a namespace gets `minecraft:`.
/// Unknown blocks and wrong shapes are errors.
pub fn decode(tag: &Tag) -> Result<u32, String> {
    decode_checked(tag).map_err(|error| error.to_string())
}

/// 区分无法解析的标签和引用了缺失键的调色板。
/// Distinguish a malformed tag from a reference to a missing block.
#[derive(Debug, thiserror::Error)]
pub enum BlockStateReadError {
    /// 标签形状不符合状态编码。
    /// The tag has the wrong shape.
    #[error("{0}")]
    Malformed(&'static str),
    /// 方块键在当前注册表里找不到。
    /// The block key is absent from the registry.
    #[error("unknown block {0}")]
    Unknown(String),
}

/// 读磁盘状态并保留查找失败的键。
/// Decode a saved state and retain the key if lookup fails.
pub fn decode_checked(tag: &Tag) -> Result<u32, BlockStateReadError> {
    let (name, properties) = match tag {
        Tag::String(name) => (name.as_str(), None),
        Tag::Compound(_) => match (field(tag, ID_TAG), field(tag, LEGACY_ID_TAG)) {
            (Some(Tag::String(name)), _) => (name.as_str(), field(tag, PROPERTIES_TAG)),
            (None, Some(Tag::String(name))) => (name.as_str(), field(tag, LEGACY_PROPERTIES_TAG)),
            _ => return Err(BlockStateReadError::Malformed("block state has no id")),
        },
        _ => {
            return Err(BlockStateReadError::Malformed(
                "block state must be a string or a compound",
            ));
        }
    };
    let block = block_by_name(name)
        .or_else(|| {
            crate::components::cursor::parse_identifier(name)
                .ok()
                .and_then(|key| block_by_name(&key))
        })
        .ok_or_else(|| BlockStateReadError::Unknown(name.to_owned()))?;
    Ok(with_properties(block, properties))
}

/// `FULL_CODEC` 已经认出方块之后的那一半：在默认状态上按 `properties` 改属性，规则同
/// [`decode`]。给已经自己解析好注册名的调用方用（比如粒子参数）。
///
/// The half of `FULL_CODEC` after the block is known: apply `properties` to the default state
/// with the same lenient rules as [`decode`]. For callers that resolve the name themselves.
pub fn with_properties(block: &'static Block, properties: Option<&Tag>) -> u32 {
    // `lenientOptionalFieldOf("properties")`：不是复合标签就当没写，用默认状态。
    // `lenientOptionalFieldOf("properties")`: anything but a compound counts as absent.
    let Some(Tag::Compound(properties)) = properties else {
        return block.default_state;
    };
    let mut offset = 0u32;
    let mut stride = state_span(block);
    let mut default_offset = block.default_state - block.first_state;
    for property in block.properties {
        let choices = property.values.len() as u32;
        stride /= choices;
        let default_index = default_offset / stride;
        default_offset %= stride;
        // 同名键取最后一个，和官方 `HashMap` 一致。
        // The last duplicate key wins, like vanilla's `HashMap`.
        let value = properties
            .iter()
            .rev()
            .find(|(key, _)| key == property.name)
            .map(|(_, value)| value);
        let index = match value {
            Some(Tag::String(value)) => property
                .value_index(value)
                .map_or(default_index, |index| index as u32),
            _ => default_index,
        };
        offset += index * stride;
    }
    block.first_state + offset
}

/// 这一项是不是以前 Bamboo 写的旧键名：有 `Name`、没有 `id`。[`decode`] 读得出来，
/// 官方 26.3 读不出来，所以读到这种项的存档要重新写一遍。
///
/// Whether the entry uses the old Bamboo keys (`Name` without `id`). [`decode`] reads it but
/// vanilla 26.3 cannot, so data holding such entries should be written again.
pub fn uses_legacy_keys(tag: &Tag) -> bool {
    matches!(
        (field(tag, ID_TAG), field(tag, LEGACY_ID_TAG)),
        (None, Some(Tag::String(_)))
    )
}

/// 一个状态的全部属性取值，按官方 `StateDefinition` 的顺序。
///
/// Every property value of a state, in `StateDefinition` order.
pub fn property_values(
    block: &'static Block,
    state: u32,
) -> impl Iterator<Item = (&'static str, &'static str)> {
    let mut offset = state - block.first_state;
    let mut stride = state_span(block);
    block.properties.iter().filter_map(move |property| {
        stride /= property.values.len() as u32;
        let index = offset / stride;
        offset %= stride;
        property
            .values
            .get(index as usize)
            .map(|value| (property.name, *value))
    })
}

/// 方块一共有几个状态：各属性取值个数的乘积。
fn state_span(block: &Block) -> u32 {
    block
        .properties
        .iter()
        .map(|property| property.values.len() as u32)
        .product()
}

fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    entries
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{block_id_of_state, blocks, state_count};

    use super::*;

    fn string(text: &str) -> Tag {
        Tag::String(text.to_owned())
    }

    fn compound(entries: &[(&str, Tag)]) -> Tag {
        Tag::Compound(
            entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    /// 生成表里每个方块的状态数都是属性取值个数的乘积。
    #[test]
    fn state_span_matches_the_generated_table() {
        for (id, block) in blocks::BLOCKS.iter().enumerate() {
            assert_eq!(state_span(block), state_count(id), "{}", block.name);
        }
    }

    /// 每个状态写出去再读回来都是它自己；默认状态是裸名，其它状态带 `id` 和全部属性。
    #[test]
    fn every_state_round_trips() {
        for state in 0..blocks::TOTAL_STATES {
            let block = block_of_state(state).expect("state exists");
            let tag = encode(state).expect("state exists");
            if state == block.default_state {
                assert_eq!(tag, string(block.name));
            } else {
                assert_eq!(field(&tag, ID_TAG), Some(&string(block.name)));
                let Some(Tag::Compound(properties)) = field(&tag, PROPERTIES_TAG) else {
                    panic!("{} state {state} has no properties", block.name);
                };
                assert_eq!(properties.len(), block.properties.len());
                assert!(field(&tag, LEGACY_ID_TAG).is_none());
                assert!(field(&tag, LEGACY_PROPERTIES_TAG).is_none());
            }
            assert_eq!(decode(&tag), Ok(state), "{tag:?}");
        }
    }

    /// 以前 Bamboo 写的 `{ Name, Properties }` 读回同一个状态；两套键都有时以 `id` 为准。
    #[test]
    fn legacy_keys_are_read() {
        let log_x = decode(&compound(&[
            ("id", string("minecraft:oak_log")),
            ("properties", compound(&[("axis", string("x"))])),
        ]))
        .unwrap();
        let legacy = compound(&[
            ("Name", string("minecraft:oak_log")),
            ("Properties", compound(&[("axis", string("x"))])),
        ]);
        assert_eq!(decode(&legacy), Ok(log_x));
        assert!(uses_legacy_keys(&legacy));
        assert!(!uses_legacy_keys(&encode(log_x).unwrap()));
        assert!(!uses_legacy_keys(&string("minecraft:oak_log")));
        let both = compound(&[
            ("Name", string("minecraft:stone")),
            ("id", string("minecraft:oak_log")),
            ("properties", compound(&[("axis", string("x"))])),
        ]);
        assert_eq!(decode(&both), Ok(log_x));
        assert!(!uses_legacy_keys(&both));
        // 有 `id` 时只看小写的 `properties`。
        let mixed = compound(&[
            ("id", string("minecraft:oak_log")),
            ("Properties", compound(&[("axis", string("x"))])),
        ]);
        assert_eq!(decode(&mixed), Ok(blocks::OAK_LOG));
    }

    /// 缺的属性、不认识的值、不是字符串的值都取默认状态里的值；`properties` 不是复合
    /// 标签就是默认状态；没有命名空间补 `minecraft:`。
    #[test]
    fn decoding_is_lenient_like_vanilla() {
        let default = blocks::OAK_STAIRS;
        let stairs = block_of_state(default).unwrap();
        let east = decode(&compound(&[
            ("id", string("oak_stairs")),
            (
                "properties",
                compound(&[
                    ("facing", string("east")),
                    ("half", string("sideways")),
                    ("waterlogged", Tag::Byte(1)),
                    ("bogus", string("1")),
                ]),
            ),
        ]))
        .unwrap();
        let values: Vec<_> = property_values(stairs, east).collect();
        let defaults: Vec<_> = property_values(stairs, default).collect();
        for ((name, value), (_, default_value)) in values.iter().zip(&defaults) {
            let expected = if *name == "facing" {
                "east"
            } else {
                default_value
            };
            assert_eq!(value, &expected, "{name}");
        }
        assert_eq!(
            decode(&compound(&[
                ("id", string("minecraft:oak_stairs")),
                ("properties", string("facing=east")),
            ])),
            Ok(default)
        );
        assert_eq!(decode(&string("stone")), Ok(blocks::STONE));
        assert_eq!(block_id_of_state(east), block_id_of_state(default));

        // 整数属性按 `Integer.parseInt` 读；超出范围取默认值。
        // Integer properties go through `Integer.parseInt`; out of range takes the default.
        let wheat = |age: &str| {
            decode(&compound(&[
                ("id", string("minecraft:wheat")),
                ("properties", compound(&[("age", string(age))])),
            ]))
        };
        assert_eq!(wheat("07"), Ok(blocks::WHEAT + 7));
        assert_eq!(wheat("+3"), Ok(blocks::WHEAT + 3));
        assert_eq!(wheat("8"), Ok(blocks::WHEAT));
    }

    #[test]
    fn bad_shapes_are_errors() {
        assert!(decode(&string("minecraft:no_such_block")).is_err());
        assert!(decode(&Tag::Int(1)).is_err());
        assert!(decode(&compound(&[("id", Tag::Int(1))])).is_err());
        assert!(decode(&compound(&[("properties", compound(&[]))])).is_err());
        assert!(encode(blocks::TOTAL_STATES).is_none());
    }
}
