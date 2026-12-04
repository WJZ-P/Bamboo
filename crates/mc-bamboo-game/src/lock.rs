//! 容器锁，官方 `LockCode.canUnlock` 和 `ItemPredicate.test`。
//!
//! 空锁（没有 `lock`，或谓词是空的）什么都能开。旁观者在调用方放行。
//! 谓词里 `items`、`count`、`components` 按官方比较。`predicates` 支持官方
//! `DataComponentPredicates` 注册表里的全部 15 种子谓词和“组件在不在”（`AnyValue`）。
//!
//! Container locks, `LockCode.canUnlock` and `ItemPredicate.test`.
//!
//! An absent or empty lock opens for anything. The caller lets spectators through.
//! `items`, `count` and `components` follow vanilla. `predicates` supports all 15
//! sub-predicates of the official `DataComponentPredicates` registry and the
//! “component present” check (`AnyValue`).

use mc_bamboo_data::{
    item_tag,
    items::ITEMS,
    registries::data_component_type::{self as kinds},
};
use mc_bamboo_loot::{ItemSubPredicate, PatchSource, compare_nbt, tag_to_json};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, archive::components::same_decoded, defaults},
    item::ItemStack,
};

use crate::{block_items, region::Region};
use mc_bamboo_core::BlockPos;

/// 这一格的锁能不能被 `stack` 打开。没有锁就是能开。
///
/// Whether `stack` opens the lock on this block. No lock means yes.
pub(crate) fn unlocks(region: &Region, pos: BlockPos, stack: &ItemStack) -> bool {
    let Some(lock) = block_items::lock_tag(region, pos) else {
        return true;
    };
    // 锁里的子谓词在判定时才解析，`#标签` 按世界当前那一代。
    // The lock's sub-predicates are parsed while matching; `#tags` resolve in the world's
    // current generation.
    region
        .global
        .data
        .loot
        .scope(|| predicate_matches(&lock, stack))
}

/// 官方 `ItemPredicate.test`。
///
/// `ItemPredicate.test`.
pub(crate) fn predicate_matches(lock: &Tag, stack: &ItemStack) -> bool {
    let Tag::Compound(entries) = lock else {
        return false;
    };
    let patch = stack.patch();
    items_match(field(entries, "items"), stack.item)
        && count_match(field(entries, "count"), stack.count)
        && exact_components(field(entries, "components"), stack.item, &patch)
        && predicates_match(field(entries, "predicates"), stack.item, &patch)
}

fn items_match(items: Option<&Tag>, item: i32) -> bool {
    let Some(items) = items else {
        return true;
    };
    holder_contains(items, item)
}

fn holder_contains(tag: &Tag, item: i32) -> bool {
    match tag {
        Tag::String(name) => one_item(name, item),
        Tag::List(values) => values.iter().any(|value| match value {
            Tag::String(name) => one_item(name, item),
            _ => false,
        }),
        _ => false,
    }
}

fn one_item(name: &str, item: i32) -> bool {
    if let Some(tag) = name.strip_prefix('#') {
        return item_tag(&qualify(tag)).is_some_and(|ids| ids.contains(&item));
    }
    item_id(&qualify(name)) == Some(item)
}

fn count_match(count: Option<&Tag>, actual: i32) -> bool {
    bounds(count).matches(actual)
}

fn exact_components(components: Option<&Tag>, item: i32, patch: &ComponentPatch) -> bool {
    let Some(Tag::Compound(entries)) = components else {
        return components.is_none();
    };
    entries.iter().all(|(name, expected)| {
        let Some(kind) = component_id(name) else {
            return false;
        };
        defaults::resolve(item, patch, kind)
            .is_some_and(|actual| same_decoded(kind, expected, actual))
    })
}

fn predicates_match(predicates: Option<&Tag>, item: i32, patch: &ComponentPatch) -> bool {
    let Some(Tag::Compound(entries)) = predicates else {
        return predicates.is_none();
    };
    entries
        .iter()
        .all(|(name, body)| predicate_one(name, body, item, patch))
}

/// 谓词表里的一项，官方 `DataComponentPredicate.Type.CODEC`：键是谓词类型就按那个类型的
/// `Codec` 解再求值，否则按组件名当 `AnyValue`（组件在就行）。
///
/// `custom_data` 留在这里按 NBT 比，数值类型不能丢；其余 14 种交给 `mc-bamboo-loot` 的
/// [`ItemSubPredicate`]，谓词体按 `NbtOps.convertTo(JsonOps)` 转成 JSON 再解析，
/// 解不开的谓词算不通过。
///
/// One entry of the predicate map, the official `DataComponentPredicate.Type.CODEC`: a
/// predicate type is decoded by its own codec and evaluated, anything else is a component
/// name treated as `AnyValue`. `custom_data` stays here and compares NBT so numeric types
/// survive; the other 14 types go to [`ItemSubPredicate`] in `mc-bamboo-loot`, with the
/// body converted like `NbtOps.convertTo(JsonOps)`. A body that fails to parse does not
/// match.
fn predicate_one(name: &str, body: &Tag, item: i32, patch: &ComponentPatch) -> bool {
    let name = qualify(name);
    if name == "minecraft:custom_data" {
        return custom_data_matches(body, item, patch);
    }
    match ItemSubPredicate::parse(&name, &tag_to_json(body), "lock") {
        Ok(Some(predicate)) => predicate
            .matches(&PatchSource { item, patch })
            .unwrap_or(false),
        Ok(None) => {
            component_id(&name).is_some_and(|kind| defaults::resolve(item, patch, kind).is_some())
        }
        Err(_) => false,
    }
}

/// 官方 `CustomDataPredicate` → `NbtPredicate.matches(DataComponentGetter)`：
/// `getOrDefault(CUSTOM_DATA, EMPTY)` 再 `NbtUtils.compareNbt(期望, 实际, true)`。
/// 没有这个组件时按空复合标签比；列表是「期望的每一项都能在实际里找到」。
///
/// The official `CustomDataPredicate`, i.e. `NbtPredicate.matches(DataComponentGetter)`:
/// `getOrDefault(CUSTOM_DATA, EMPTY)` and then `NbtUtils.compareNbt(expected, actual,
/// true)`. A missing component compares as an empty compound, and a list needs each
/// expected element to be found among the actual ones.
fn custom_data_matches(body: &Tag, item: i32, patch: &ComponentPatch) -> bool {
    let expected = match body {
        Tag::String(text) => match mc_bamboo_nbt::parse_snbt(text) {
            Ok(tag @ Tag::Compound(_)) => tag,
            _ => return false,
        },
        Tag::Compound(_) => body.clone(),
        _ => return false,
    };
    let actual = match defaults::resolve(item, patch, kinds::CUSTOM_DATA) {
        Some(ComponentValue::CustomData(actual)) => actual.clone(),
        _ => Vec::new(),
    };
    compare_nbt(&expected, &Tag::Compound(actual))
}

struct Bounds {
    min: Option<i32>,
    max: Option<i32>,
}

impl Bounds {
    fn matches(&self, value: i32) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }
}

fn bounds(tag: Option<&Tag>) -> Bounds {
    match tag {
        None => Bounds {
            min: None,
            max: None,
        },
        Some(Tag::Compound(entries)) => Bounds {
            min: field(entries, "min").and_then(int_value),
            max: field(entries, "max").and_then(int_value),
        },
        Some(other) => int_value(other).map_or(
            Bounds {
                min: Some(i32::MAX),
                max: Some(i32::MIN),
            },
            |point| Bounds {
                min: Some(point),
                max: Some(point),
            },
        ),
    }
}

fn int_value(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Byte(value) => Some(i32::from(*value)),
        Tag::Short(value) => Some(i32::from(*value)),
        Tag::Int(value) => Some(*value),
        Tag::Long(value) => i32::try_from(*value).ok(),
        _ => None,
    }
}

fn field<'a>(entries: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn qualify(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

fn item_id(name: &str) -> Option<i32> {
    ITEMS
        .iter()
        .position(|item| item.name == name)
        .map(|id| id as i32)
}

fn component_id(name: &str) -> Option<i32> {
    let name = qualify(name);
    kinds::NAMES
        .iter()
        .position(|entry| *entry == name)
        .map(|id| id as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::items;

    fn named(name: &str) -> Tag {
        Tag::Compound(vec![("items".to_owned(), Tag::String(name.to_owned()))])
    }

    #[test]
    fn an_empty_predicate_matches_anything() {
        let stack = ItemStack::new(items::STONE, 1);
        assert!(predicate_matches(&Tag::Compound(Vec::new()), &stack));
    }

    fn lock(text: &str) -> Tag {
        mc_bamboo_nbt::parse_snbt(text).expect("valid SNBT")
    }

    #[test]
    fn sub_predicates_read_the_prototype_components() {
        let cat = ItemStack::new(items::MUSIC_DISC_CAT, 1);
        let thirteen = ItemStack::new(items::MUSIC_DISC_13, 1);
        let song = lock(r#"{predicates:{"minecraft:jukebox_playable":{song:"minecraft:cat"}}}"#);
        assert!(predicate_matches(&song, &cat));
        assert!(!predicate_matches(&song, &thirteen));

        let sword = ItemStack::new(items::DIAMOND_SWORD, 1);
        let stone = ItemStack::new(items::STONE, 1);
        let modifiers = lock(
            r#"{predicates:{"minecraft:attribute_modifiers":{modifiers:{contains:[
                {attribute:"minecraft:attack_damage",slot:"mainhand",amount:{min:6.0d}}]}}}}"#,
        );
        assert!(predicate_matches(&modifiers, &sword));
        assert!(!predicate_matches(&modifiers, &stone));
    }

    #[test]
    fn custom_data_compares_against_an_empty_compound_when_absent() {
        let stone = ItemStack::new(items::STONE, 1);
        assert!(predicate_matches(
            &lock(r#"{predicates:{"minecraft:custom_data":"{}"}}"#),
            &stone
        ));
        assert!(!predicate_matches(
            &lock(r#"{predicates:{"minecraft:custom_data":{key:1b}}}"#),
            &stone
        ));
        // 解不开的谓词体算不通过，不是放行。
        // A body that fails to parse does not match rather than opening the lock.
        assert!(!predicate_matches(
            &lock(r#"{predicates:{"minecraft:trim":{material:"minecraft:nope"}}}"#),
            &stone
        ));
    }

    #[test]
    fn the_item_set_and_count_both_have_to_match() {
        let hook = ItemStack::new(items::TRIPWIRE_HOOK, 1);
        let stone = ItemStack::new(items::STONE, 1);
        let lock = named("minecraft:tripwire_hook");
        assert!(predicate_matches(&lock, &hook));
        assert!(!predicate_matches(&lock, &stone));

        let counted = Tag::Compound(vec![
            (
                "items".to_owned(),
                Tag::String("minecraft:stone".to_owned()),
            ),
            ("count".to_owned(), Tag::Int(2)),
        ]);
        assert!(!predicate_matches(&counted, &stone));
        assert!(predicate_matches(
            &counted,
            &ItemStack::new(items::STONE, 2)
        ));
    }
}
