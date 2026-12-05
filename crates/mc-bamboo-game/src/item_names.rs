//! 物品堆的名字：官方 `ItemStack.getItemName` / `getCustomName` / `getHoverName`。
//!
//! `getItemName` 交给 `Item.getName(stack)`，缺省读 `item_name` 组件；药水、药水箭、
//! 指南针、玩家头颅和盾牌各自覆写，名字跟着组件变。
//!
//! Item stack names: vanilla `ItemStack.getItemName` / `getCustomName` / `getHoverName`.
//! `getItemName` defers to `Item.getName(stack)`, which reads the `item_name` component
//! by default; potions, tipped arrows, compasses, player heads and shields override it
//! so the name follows their components.

use mc_bamboo_data::{
    items,
    registries::{data_component_type as kinds, potion},
};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
    text::Component,
};

/// `ItemStack.getItemName()`：`Item.getName(stack)`。
pub(crate) fn item_name(stack: &ItemStack) -> Component {
    let patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    match stack.item {
        // `PotionItem.getName` / `TippedArrowItem.getName`：有 `potion_contents` 时是
        // `<descriptionId>.effect.<名字>`，名字先取 `custom_name`，再取药水的
        // `Potion.name()`（长效、加强版和基础版同名），都没有是 `empty`。
        // `PotionItem.getName` / `TippedArrowItem.getName`: with `potion_contents` the key
        // is `<descriptionId>.effect.<name>`, the name being `custom_name`, else the
        // potion's `Potion.name()` (long and strong variants share the base name), else
        // `empty`.
        items::POTION | items::SPLASH_POTION | items::LINGERING_POTION | items::TIPPED_ARROW => {
            if let Some(ComponentValue::PotionContents {
                potion,
                custom_name,
                ..
            }) = resolve(kinds::POTION_CONTENTS)
            {
                let name = custom_name
                    .as_deref()
                    .or_else(|| potion.and_then(potion_base_name))
                    .unwrap_or("empty");
                return Component::translate(
                    format!("{}.effect.{name}", description_id(stack.item)),
                    [],
                );
            }
        }
        // `CompassItem.getName`：带 `lodestone_tracker` 就是磁石指针。
        // `CompassItem.getName`: a `lodestone_tracker` makes it a lodestone compass.
        items::COMPASS => {
            if resolve(kinds::LODESTONE_TRACKER).is_some() {
                return Component::translate("item.minecraft.lodestone_compass", []);
            }
        }
        // `PlayerHeadItem.getName`：档案里有名字时是 `<descriptionId>.named`，参数是名字。
        // `PlayerHeadItem.getName`: a named profile gives `<descriptionId>.named` with the
        // name as its argument.
        items::PLAYER_HEAD => {
            if let Some(ComponentValue::Profile(profile)) = resolve(kinds::PROFILE) {
                let name = match &profile.profile {
                    Ok(full) => Some(full.name.clone()),
                    Err(partial) => partial.name.clone(),
                };
                if let Some(name) = name {
                    return Component::translate(
                        "block.minecraft.player_head.named",
                        [name.into()],
                    );
                }
            }
        }
        // `ShieldItem.getName`：有 `base_color` 时是 `<descriptionId>.<颜色>`。
        // `ShieldItem.getName`: a `base_color` gives `<descriptionId>.<colour>`.
        items::SHIELD => {
            if let Some(ComponentValue::BaseColor(color)) = resolve(kinds::BASE_COLOR) {
                let color = mc_bamboo_core::sign::DyeColor::from_id(*color).name();
                return Component::translate(format!("item.minecraft.shield.{color}"), []);
            }
        }
        _ => {}
    }
    // `Item.getName`：`item_name` 组件，没有就是空文本。`AirItem` 只看类型的默认组件，
    // 空物品堆本来就没有补丁，结果相同。
    // `Item.getName`: the `item_name` component, else empty text. `AirItem` only reads the
    // type's defaults, which an empty stack has anyway.
    match resolve(kinds::ITEM_NAME) {
        Some(ComponentValue::ItemName(name)) => name.clone(),
        _ => Component::text(""),
    }
}

/// `ItemStack.getCustomName()`：`custom_name`，没有时成书标题不空白就用标题的原文。
pub(crate) fn custom_name(stack: &ItemStack) -> Option<Component> {
    let patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    if let Some(ComponentValue::CustomName(name)) = resolve(kinds::CUSTOM_NAME) {
        return Some(name.clone());
    }
    match resolve(kinds::WRITTEN_BOOK_CONTENT) {
        Some(ComponentValue::WrittenBookContent { title, .. })
            if !title.raw.chars().all(char::is_whitespace) =>
        {
            Some(Component::text(title.raw.clone()))
        }
        _ => None,
    }
}

/// `ItemStack.getHoverName()`：自定义名字，没有就是 [`item_name`]。
pub(crate) fn hover_name(stack: &ItemStack) -> Component {
    custom_name(stack).unwrap_or_else(|| item_name(stack))
}

/// 这几种覆写了 `getName` 的物品的 `descriptionId`。
fn description_id(item: i32) -> &'static str {
    match item {
        items::SPLASH_POTION => "item.minecraft.splash_potion",
        items::LINGERING_POTION => "item.minecraft.lingering_potion",
        items::TIPPED_ARROW => "item.minecraft.tipped_arrow",
        _ => "item.minecraft.potion",
    }
}

/// `Potion.name()`：`Potions` 注册时给的基础名，就是注册名去掉 `long_` / `strong_`。
///
/// `Potion.name()`: the base name `Potions` registers, i.e. the registry path without
/// `long_` / `strong_`.
fn potion_base_name(id: i32) -> Option<&'static str> {
    let name = usize::try_from(id)
        .ok()
        .and_then(|index| potion::NAMES.get(index))?;
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    Some(
        path.strip_prefix("long_")
            .or_else(|| path.strip_prefix("strong_"))
            .unwrap_or(path),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(item: i32, kind: i32, value: ComponentValue) -> ItemStack {
        let mut bytes = Vec::new();
        value.write(&mut bytes);
        ItemStack {
            item,
            count: 1,
            added: vec![(kind, bytes)],
            removed: Vec::new(),
            bundle_selected: None,
        }
    }

    fn potion(item: i32, potion: Option<&str>, custom_name: Option<&str>) -> ItemStack {
        let potion = potion.map(|name| {
            mc_bamboo_data::registries::potion::NAMES
                .iter()
                .position(|candidate| *candidate == name)
                .expect("药水名字在注册表里") as i32
        });
        with(
            item,
            kinds::POTION_CONTENTS,
            ComponentValue::PotionContents {
                potion,
                custom_color: None,
                custom_effects: Vec::new(),
                custom_name: custom_name.map(str::to_owned),
            },
        )
    }

    #[test]
    fn potions_are_named_by_their_contents() {
        assert_eq!(
            item_name(&potion(items::POTION, Some("minecraft:healing"), None)),
            Component::translate("item.minecraft.potion.effect.healing", [])
        );
        assert_eq!(
            item_name(&potion(
                items::SPLASH_POTION,
                Some("minecraft:strong_healing"),
                None
            )),
            Component::translate("item.minecraft.splash_potion.effect.healing", [])
        );
        assert_eq!(
            item_name(&potion(
                items::LINGERING_POTION,
                Some("minecraft:long_night_vision"),
                Some("odd")
            )),
            Component::translate("item.minecraft.lingering_potion.effect.odd", [])
        );
        assert_eq!(
            item_name(&ItemStack::new(items::TIPPED_ARROW, 1)),
            Component::translate("item.minecraft.tipped_arrow.effect.empty", [])
        );
    }

    #[test]
    fn plain_items_use_the_item_name_component() {
        assert_eq!(
            item_name(&ItemStack::new(items::STONE, 1)),
            Component::translate("block.minecraft.stone", [])
        );
        assert_eq!(
            item_name(&with(
                items::SHIELD,
                kinds::BASE_COLOR,
                ComponentValue::BaseColor(14)
            )),
            Component::translate("item.minecraft.shield.red", [])
        );
    }
}
