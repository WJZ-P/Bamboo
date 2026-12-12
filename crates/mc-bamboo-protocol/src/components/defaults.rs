//! 每个物品的默认组件，官方 `Item.components()`。
//!
//! 生成的数据是官方 `DataComponentPatch.STREAM_CODEC` 编出来的字节，解码走的就是
//! [`ComponentPatch::read`]，所以这张表和线上的组件是同一套编解码。
//! 第一次用到时整张表一起解开，之后只是查下标。

use std::sync::LazyLock;

use mc_bamboo_data::item_components::{DEFAULTS, RANGES};

use crate::{
    codec::DecodeError,
    components::{ComponentPatch, ComponentValue, cursor::Cursor},
};

/// 一个空补丁，物品 ID 不认识时返回它。
static EMPTY: ComponentPatch = ComponentPatch::new();

/// 解开的默认组件，下标是物品的注册表 ID。
///
/// 生成的字节来自官方，`components` 对照会逐个物品检查，所以这里解不开只能是 bug。
/// 真解不开时留一个空补丁，不让世界线程崩在静态初始化里；单元测试会把这种情况抓出来。
static TABLE: LazyLock<Vec<ComponentPatch>> = LazyLock::new(|| {
    (0..RANGES.len())
        .map(|item| decode(item).unwrap_or_default())
        .collect()
});

/// 一个物品的默认组件。物品 ID 不认识时是空补丁。
pub fn of_item(item: i32) -> &'static ComponentPatch {
    usize::try_from(item)
        .ok()
        .and_then(|item| TABLE.get(item))
        .unwrap_or(&EMPTY)
}

/// 官方 `PatchedDataComponentMap.get`：补丁里设过就用补丁的，标了移除就当没有，否则看默认组件。
pub fn resolve(item: i32, patch: &ComponentPatch, kind: i32) -> Option<&ComponentValue> {
    match patch.entry(kind) {
        Some(super::PatchEntry::Set(value)) => Some(value),
        Some(super::PatchEntry::Removed) => None,
        None => of_item(item).get(kind),
    }
}

/// 同 [`resolve`]，但默认组件里指向按键表（唱片、盔甲纹饰材料、乐器）的核心 ID 换成当前
/// 世界的 ID（官方在开世界时按键把物品默认组件绑到这个世界的注册表上）。核心条目在本世界
/// 被藏掉时当作没有这个组件。补丁里的 ID 本来就是本世界的，原样返回。
///
/// Like [`resolve`], but core ids in default components pointing into keyed tables (songs, trim
/// materials, instruments) become the bound world's ids (official worlds bind item default
/// components to their registries by key when they open). A core entry hidden in this world counts
/// as no component. Ids in the patch already belong to this world and come back unchanged.
pub fn resolve_in_world<'a>(
    item: i32,
    patch: &'a ComponentPatch,
    kind: i32,
) -> Option<std::borrow::Cow<'a, ComponentValue>> {
    use std::borrow::Cow;
    match patch.entry(kind) {
        Some(super::PatchEntry::Set(value)) => Some(Cow::Borrowed(value)),
        Some(super::PatchEntry::Removed) => None,
        None => default_in_world(item, kind),
    }
}

/// 物品的一个默认组件在当前世界的样子，规则同 [`resolve_in_world`]。
///
/// One default component of an item as the bound world sees it, by the rules of
/// [`resolve_in_world`].
pub fn default_in_world(item: i32, kind: i32) -> Option<std::borrow::Cow<'static, ComponentValue>> {
    use std::borrow::Cow;
    let value = of_item(item).get(kind)?;
    match in_world(value) {
        None => Some(Cow::Borrowed(value)),
        Some(moved) => moved.map(Cow::Owned),
    }
}

/// 一个默认组件在当前世界的样子：`None` 是不用换，`Some(None)` 是核心条目不在本世界。
/// A default component as the bound world sees it: `None` needs no change, `Some(None)` means the
/// core entry is not in this world.
fn in_world(value: &ComponentValue) -> Option<Option<ComponentValue>> {
    use mc_bamboo_data::keyed;

    use super::cursor::Holder;
    let (registry, core) = match value {
        ComponentValue::JukeboxPlayable(Holder::Id(id)) => (keyed::JUKEBOX_SONG, *id),
        ComponentValue::ProvidesTrimMaterial(Holder::Id(id)) => (keyed::TRIM_MATERIAL, *id),
        ComponentValue::DamageType(id) => (keyed::DAMAGE_TYPE, *id),
        ComponentValue::BlockTransformer(id) => (keyed::BLOCK_TRANSFORMER, *id),
        ComponentValue::Instrument(Holder::Id(id)) => (keyed::INSTRUMENT, *id),
        _ => return None,
    };
    if !keyed::changed(registry) {
        return None;
    }
    let Some(id) = keyed::from_core(registry, core) else {
        return Some(None);
    };
    Some(Some(match value {
        ComponentValue::JukeboxPlayable(_) => ComponentValue::JukeboxPlayable(Holder::Id(id)),
        ComponentValue::ProvidesTrimMaterial(_) => {
            ComponentValue::ProvidesTrimMaterial(Holder::Id(id))
        }
        ComponentValue::DamageType(_) => ComponentValue::DamageType(id),
        ComponentValue::BlockTransformer(_) => ComponentValue::BlockTransformer(id),
        _ => ComponentValue::Instrument(Holder::Id(id)),
    }))
}

/// 解开一个物品的默认组件，要求刚好用完它那一段字节。
fn decode(item: usize) -> Result<ComponentPatch, DecodeError> {
    let (start, end) = RANGES[item];
    let mut cursor = Cursor::new(&DEFAULTS[start as usize..end as usize]);
    let patch = ComponentPatch::read(&mut cursor)?;
    cursor.finish()?;
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};

    use super::*;
    use crate::components::PatchEntry;

    #[test]
    fn every_item_decodes_and_encodes_back_to_the_generated_bytes() {
        for (item, &(start, end)) in RANGES.iter().enumerate() {
            let patch = decode(item).unwrap_or_else(|error| {
                panic!("{} 的默认组件解不开：{error}", items::ITEMS[item].name)
            });
            let mut again = Vec::new();
            patch.write(&mut again);
            assert_eq!(
                again,
                &DEFAULTS[start as usize..end as usize],
                "{} 的默认组件写回去不一样",
                items::ITEMS[item].name
            );
        }
    }

    #[test]
    fn the_table_covers_every_item() {
        assert_eq!(RANGES.len(), items::ITEMS.len());
        // 连空气都有官方 `COMMON_ITEM_COMPONENTS` 那一套。
        assert_eq!(
            of_item(items::AIR).get(kinds::MAX_STACK_SIZE),
            Some(&ComponentValue::MaxStackSize(64))
        );
        assert!(
            TABLE.iter().all(|patch| !patch.entries().is_empty()),
            "每个物品都该有默认组件"
        );
    }

    #[test]
    fn the_common_components_are_there() {
        let stone = of_item(items::STONE);
        assert_eq!(
            stone.get(kinds::MAX_STACK_SIZE),
            Some(&ComponentValue::MaxStackSize(64))
        );
        assert_eq!(stone.get(kinds::RARITY), Some(&ComponentValue::Rarity(0)));
        assert!(stone.get(kinds::MAX_DAMAGE).is_none());

        let sword = of_item(items::DIAMOND_SWORD);
        assert_eq!(
            sword.get(kinds::MAX_STACK_SIZE),
            Some(&ComponentValue::MaxStackSize(1))
        );
        assert!(matches!(
            sword.get(kinds::MAX_DAMAGE),
            Some(&ComponentValue::MaxDamage(_))
        ));
        assert!(matches!(
            sword.get(kinds::TOOL),
            Some(&ComponentValue::Tool { .. })
        ));
    }

    #[test]
    fn an_unknown_item_has_no_components() {
        assert_eq!(of_item(-1), &ComponentPatch::new());
        assert_eq!(of_item(items::ITEMS.len() as i32), &ComponentPatch::new());
    }

    #[test]
    fn resolving_prefers_the_patch_and_honours_removals() {
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::MAX_STACK_SIZE,
            PatchEntry::Set(ComponentValue::MaxStackSize(9)),
        );
        assert_eq!(
            resolve(items::STONE, &patch, kinds::MAX_STACK_SIZE),
            Some(&ComponentValue::MaxStackSize(9))
        );
        // 没在补丁里的键看默认组件。
        assert_eq!(
            resolve(items::DIAMOND_SWORD, &patch, kinds::MAX_DAMAGE),
            of_item(items::DIAMOND_SWORD).get(kinds::MAX_DAMAGE)
        );

        let mut patch = ComponentPatch::new();
        patch.put(kinds::MAX_DAMAGE, PatchEntry::Removed);
        assert_eq!(
            resolve(items::DIAMOND_SWORD, &patch, kinds::MAX_DAMAGE),
            None
        );
    }
}
