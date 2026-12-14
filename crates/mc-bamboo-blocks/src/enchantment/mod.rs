//! 附魔：从定义解析出的服务端模型，以及按模型执行效果组件的解释器。
//!
//! 原版世界用 [`core`]（从官方核心配置帧解析一次）；包改过附魔的世界用开世界时解析好、存在
//! 本世界注册表里的那一份。读者一律走 [`with_table`]，没有包改附魔时不碰线程局部。
//!
//! Enchantments: the server model parsed from definitions, and the interpreter that runs effect
//! components from it. Vanilla worlds use [`core`] (parsed once from the official core
//! configuration frame); worlds whose packs change enchantments use the table parsed when the world
//! opened and kept in its registries. Readers go through [`with_table`], which never touches the
//! thread-local when no pack changes enchantments.

use std::sync::LazyLock;

use mc_bamboo_data::enchantment::{Enchantment, EnchantmentTable};
use mc_bamboo_nbt::Tag;

pub mod attack;
pub mod entity;
pub mod eval;
pub mod item;
pub mod killer;
pub mod location;
pub mod parse;

/// 包更改过的装备、袭击和搬运方块掉落附魔规则。
/// Equipment, raid and carried-block loot rules supplied by packs.
pub trait EnchantmentProviders {
    /// 按键选提供器，保留物品已有的更高等级。
    /// Use the named provider, keeping any higher levels already present.
    fn apply(
        &self,
        key: &str,
        stack: &mut mc_bamboo_protocol::item::ItemStack,
        special: f32,
        random: &dyn crate::RandomSource,
    );
}

/// 使用实体自己的随机源处理这一次附魔。
/// Draw from the entity's own random stream for this enchantment.
pub(crate) fn apply_for_entity(
    providers: &dyn EnchantmentProviders,
    key: &str,
    stack: &mut mc_bamboo_protocol::item::ItemStack,
    special: f32,
    me: &mut crate::entity::Entity,
) {
    let random = crate::entity::EntityRandom(me.random.into());
    providers.apply(key, stack, special, &random);
    me.random = random.0.into_inner();
}

/// 官方核心配置帧里的附魔表，按核心 ID 下标。
///
/// The enchantment table of the official core configuration frame, indexed by core id.
pub fn core() -> &'static EnchantmentTable {
    static CORE: LazyLock<EnchantmentTable> = LazyLock::new(|| {
        let entries = core_entries();
        let keys: Vec<String> = entries.iter().map(|(key, _)| key.clone()).collect();
        let env = parse::ParseEnv {
            enchantment_keys: &keys,
            particle: &parse::simple_particle,
        };
        EnchantmentTable {
            enchantments: entries
                .iter()
                .map(|(key, tag)| parse::enchantment(key, tag, &env))
                .collect(),
        }
    });
    &CORE
}

/// 用当前世界的附魔表读。
///
/// Read with the bound world's enchantment table.
#[inline]
pub fn with_table<R>(read: impl FnOnce(&EnchantmentTable) -> R) -> R {
    mc_bamboo_data::keyed::with_enchantments(core(), read)
}

/// 当前世界里一个附魔的定义，交给 `read` 读。
///
/// Hand the bound world's definition of an enchantment to `read`.
#[inline]
pub fn with_enchantment<R>(id: i32, read: impl FnOnce(&Enchantment) -> R) -> Option<R> {
    with_table(|table| table.get(id).map(read))
}

/// 当前世界里一个附魔的数字 ID（服务端按键用的附魔，比如掠夺者的穿透）。
///
/// The bound world's numeric id of an enchantment (enchantments the server uses by key, such as
/// a pillager's piercing).
pub fn id(key: &str) -> Option<i32> {
    mc_bamboo_data::keyed::id(mc_bamboo_data::keyed::ENCHANTMENT, key)
}

/// 物品上（含默认组件）某个附魔的等级；没有是 0。
///
/// The level of an enchantment on a stack (defaults included); 0 when absent.
pub fn level_of(stack: &mc_bamboo_protocol::item::ItemStack, key: &str) -> i32 {
    let Some(wanted) = id(key) else {
        return 0;
    };
    let mut found = 0;
    crate::entity::mob::damage::for_each_enchantment(stack, |enchantment, level| {
        if enchantment == wanted {
            found = level;
        }
    });
    found
}

/// 从官方核心帧切出附魔表每一条的（键，网络 NBT）。
///
/// Cut (key, network NBT) for every enchantment out of the official core frame.
fn core_entries() -> Vec<(String, Tag)> {
    let mut rest = mc_bamboo_data::world_registries::CORE_FULL;
    while !rest.is_empty() {
        let mut at = 0;
        let Some(length) = varint(rest, &mut at) else {
            break;
        };
        let Some(frame) = rest.get(at..at + length) else {
            break;
        };
        rest = &rest[at + length..];
        let mut at = 0;
        let _packet = varint(frame, &mut at);
        if string(frame, &mut at).as_deref() != Some(mc_bamboo_data::keyed::ENCHANTMENT) {
            continue;
        }
        let count = varint(frame, &mut at).unwrap_or(0);
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let Some(key) = string(frame, &mut at) else {
                break;
            };
            let present = frame.get(at).copied().unwrap_or(0) != 0;
            at += 1;
            let tag = if present {
                let mut reader = mc_bamboo_nbt::Reader::new(
                    &frame[at..],
                    mc_bamboo_nbt::Accounter::with_depth(u64::MAX, 512),
                );
                let tag = reader.any_tag().ok().flatten();
                at += reader.read();
                tag
            } else {
                None
            };
            out.push((key, tag.unwrap_or(Tag::Compound(Vec::new()))));
        }
        return out;
    }
    Vec::new()
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let (value, read) = mc_bamboo_protocol::codec::decode_varint(bytes.get(*at..)?).ok()?;
    *at += read;
    usize::try_from(value).ok()
}

fn string(bytes: &[u8], at: &mut usize) -> Option<String> {
    let length = varint(bytes, at)?;
    let text = std::str::from_utf8(bytes.get(*at..*at + length)?).ok()?;
    *at += length;
    Some(text.to_owned())
}

#[cfg(test)]
mod tests;
