//! `Item.use` 的 `EQUIPPABLE` 一支：手持可穿戴物品（盔甲、鞘翅等）对着空气右键穿戴 / 互换，
//! 对应官方 `Item.use` → `Equippable.swapWithEquipmentSlot`、`LivingEntity.onEquipItem` 与
//! `ServerPlayerGameMode.useItem`。
//!
//! The `EQUIPPABLE` branch of `Item.use`: right-clicking a swappable equippable item
//! (armour, elytra, etc.) to wear or swap it, matching `Equippable.swapWithEquipmentSlot`,
//! `LivingEntity.onEquipItem` and `ServerPlayerGameMode.useItem`.

use mc_bamboo_blocks::{
    InteractionResult, World,
    entity::arrow::enchantment_level,
    game_event::{GameEvent, dispatch::EventContext},
};
use mc_bamboo_core::Hand;
use mc_bamboo_data::{
    registries::{data_component_type as components, entity_type},
    sounds,
};
use mc_bamboo_protocol::{
    components::{
        ComponentValue,
        cursor::{Holder, HolderSet},
        defaults,
    },
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode, Sound},
};

use crate::{inbound::PlayerId, interaction, region::Region};

/// 检查手持物品是否带有 `swappable` 的 `equippable` 组件，并在可穿戴时执行互换。
///
/// 返回 `None` 表示 `PASS`（不是可右键穿戴的装备、冷却中、或玩家不能穿），调用方继续
/// 往下走；返回 `Some(InteractionResult::Fail)` 表示被绑定诅咒或相同物品拦截；
/// 返回 `Some(InteractionResult::Success)` 表示穿戴完成。
///
/// Handle `Item.use`'s `EQUIPPABLE` branch for the item in `hand`.
/// Returns `None` for `PASS` (not swappable, on cooldown, or player not allowed),
/// `Some(InteractionResult::Fail)` when blocked by Binding Curse or an identical worn stack,
/// or `Some(InteractionResult::Success)` once swapped.
pub(crate) fn try_swap(region: &mut Region, id: PlayerId, hand: Hand) -> Option<InteractionResult> {
    let (held, equippable, slot, creative, existing) = {
        let player = region.players.get(&id)?;
        let held = player.inventory.held(hand).clone();
        if held.is_empty() || crate::ender_pearl::on_cooldown(player, &held) {
            return None;
        }
        let patch = held.patch();
        let equippable = match defaults::resolve(held.item, &patch, components::EQUIPPABLE) {
            Some(ComponentValue::Equippable(equippable)) if equippable.swappable => {
                equippable.clone()
            }
            _ => return None,
        };
        let slot = wire_slot(equippable.slot)?;
        if !allowed_for_player(equippable.allowed_entities.as_ref()) {
            return None;
        }
        let existing = player.inventory.equipment(slot)?.clone();
        let creative = player.game_mode == GameMode::Creative;
        (held, equippable, slot, creative, existing)
    };

    // `Equippable.swapWithEquipmentSlot`: 现有装备带绑定诅咒（非创造）或与手里完全相同则 FAIL。
    // `Equippable.swapWithEquipmentSlot`: FAIL on Binding Curse (non-creative) or identical stack.
    let cursed = !creative && enchantment_level(&existing, "minecraft:binding_curse") > 0;
    if cursed || held.is_same_item_same_components(&existing) {
        return Some(InteractionResult::Fail);
    }

    crate::item_use_stats::award(region, id, held.item);

    let (equipped, held_after, returned) = if held.count <= 1 {
        let held_after = if existing.is_empty() {
            if creative {
                held.clone()
            } else {
                ItemStack::empty()
            }
        } else {
            existing.clone()
        };
        (held.clone(), held_after, None)
    } else {
        let mut one = held.clone();
        one.count = 1;
        let mut rest = held.clone();
        if !creative {
            rest.count -= 1;
        }
        let returned = (!existing.is_empty()).then_some(existing.clone());
        (one, rest, returned)
    };

    let (position, context, sound, hand_slot, eq_slot, leftover) = {
        let Some(player) = region.players.get_mut(&id) else {
            return Some(InteractionResult::Success);
        };
        let hand_slot = player.inventory.hand_slot(hand);
        let eq_slot = player.inventory.equipment_index(slot);
        if let Some(worn) = player.inventory.equipment_mut(slot) {
            *worn = equipped.clone();
        }
        player.inventory.slots[hand_slot] = held_after;
        let leftover = returned.map(|old| player.inventory.receive(old, creative));
        let position = player.position();
        let context = EventContext {
            source_entity: Some(id.0),
            source_player: Some(id.0),
            sneaking: player.sync.shift_key_down,
            ..Default::default()
        };
        let sound = if player.game_mode != GameMode::Spectator {
            let (sound_id, inline, range) = match &equippable.equip_sound {
                Holder::Id(sound_id) => (*sound_id, None, None),
                Holder::Inline(sound) => (0, Some(sound.location.clone()), sound.fixed_range),
            };
            Some((
                Sound {
                    sound: sound_id,
                    inline,
                    source: sounds::PLAYERS,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    volume: 1.0,
                    pitch: 1.0,
                    seed: player.random.next_long(),
                },
                range,
            ))
        } else {
            None
        };
        (position, context, sound, hand_slot, eq_slot, leftover)
    };

    if let Some((sound, range)) = sound {
        interaction::send_ranged_sound(&region.players, &mut region.links, None, &sound, range);
    }
    // `Player.doesEmitEquipEvent` 只对盔甲四槽发 `EQUIP` 游戏事件。
    // `Player.doesEmitEquipEvent` emits `GameEvent.EQUIP` only for humanoid armour slots.
    if matches!(
        slot,
        EquipmentSlot::Feet | EquipmentSlot::Legs | EquipmentSlot::Chest | EquipmentSlot::Head
    ) {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.game_event(GameEvent::Equip, position, context);
        let effects = world.into_effects();
        interaction::send_effects(region, None, &effects);
    }

    if let Some(leftover) = leftover {
        if !leftover.is_empty() {
            crate::drops::spawn_throw(region, id, leftover);
        }
        let Region {
            players,
            links,
            menus,
            ..
        } = region;
        if let Some(player) = players.get_mut(&id) {
            if menus.contains_key(&id) {
                for slot_index in 0..player.inventory.slots.len() {
                    crate::menu::station::mark_inventory_slot(player, slot_index);
                }
            } else {
                crate::inventory::send_all_slots(player, links);
            }
        }
    } else {
        let mut changed = [Some(hand_slot), eq_slot].into_iter().flatten();
        if region.menus.contains_key(&id) {
            if let Some(player) = region.players.get_mut(&id) {
                for slot_index in changed {
                    crate::menu::station::mark_inventory_slot(player, slot_index);
                }
            }
        } else if let Some(player) = region.players.get_mut(&id) {
            for slot_index in &mut changed {
                crate::inventory::send_slot(player, &mut region.links, slot_index);
            }
        }
    }

    crate::advancement_triggers::inventory_changed(region, id);
    Some(InteractionResult::Success)
}

fn wire_slot(registry_slot: i32) -> Option<EquipmentSlot> {
    Some(match registry_slot {
        0 => EquipmentSlot::MainHand,
        1 => EquipmentSlot::Feet,
        2 => EquipmentSlot::Legs,
        3 => EquipmentSlot::Chest,
        4 => EquipmentSlot::Head,
        5 => EquipmentSlot::OffHand,
        6 => EquipmentSlot::Body,
        7 => EquipmentSlot::Saddle,
        _ => return None,
    })
}

fn allowed_for_player(allowed: Option<&HolderSet>) -> bool {
    let Some(set) = allowed else {
        return true;
    };
    match set {
        HolderSet::Ids(ids) => ids.contains(&entity_type::PLAYER),
        HolderSet::Tag(name) => {
            mc_bamboo_data::in_tag("minecraft:entity_type", name, entity_type::PLAYER)
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::InteractionResult;
    use mc_bamboo_core::{Hand, Vec3};
    use mc_bamboo_data::{items, registries::data_component_type as components};
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        item::ItemStack,
        packet::play::{ClientInformation, EquipmentSlot, GameMode},
    };
    use uuid::Uuid;

    use crate::{inbound::PlayerId, player::Player, region::Region};

    fn region_with(mode: GameMode, held: ItemStack, chest: ItemStack) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Glider".to_owned(),
            mode,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.inventory.slots[crate::inventory::HOTBAR_START] = held;
        player.inventory.slots[6] = chest;
        region.insert_player(player);
        (region, id)
    }

    fn cursed_chestplate() -> ItemStack {
        let binding_id = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:enchantment")
            .and_then(|registry| {
                registry
                    .entries
                    .iter()
                    .position(|entry| *entry == "minecraft:binding_curse")
            })
            .expect("binding_curse id") as i32;
        let mut patch = ComponentPatch::new();
        patch.put(
            components::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(binding_id, 1)])),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item: items::IRON_CHESTPLATE,
            count: 1,
            added,
            removed,
            bundle_selected: None,
        }
    }

    #[test]
    fn right_click_equips_elytra_and_swaps_with_worn_armor() {
        // 生存模式：空胸甲栏时穿进胸甲槽、清空主手并记 ITEM_USED。
        // Survival: empty chest slot equips elytra, empties main hand, and awards ITEM_USED.
        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::ELYTRA, 1),
            ItemStack::empty(),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Success)
        );
        let player = &region.players[&id];
        assert_eq!(
            player
                .inventory
                .equipment(EquipmentSlot::Chest)
                .unwrap()
                .item,
            items::ELYTRA
        );
        assert!(player.inventory.held(Hand::Main).is_empty());
        assert_eq!(player.item_use_stats.item_used(items::ELYTRA), 1);

        // 创造模式：空胸甲栏时复制到胸甲槽，手里保留一份。
        // Creative: empty chest slot copies elytra and keeps the held stack.
        let (mut region, id) = region_with(
            GameMode::Creative,
            ItemStack::new(items::ELYTRA, 1),
            ItemStack::empty(),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Success)
        );
        let player = &region.players[&id];
        assert_eq!(
            player
                .inventory
                .equipment(EquipmentSlot::Chest)
                .unwrap()
                .item,
            items::ELYTRA
        );
        assert_eq!(player.inventory.held(Hand::Main).item, items::ELYTRA);

        // 已有不同胸甲：互换，手槽拿到旧胸甲。
        // Different chestplate worn: swaps and places the old chestplate in hand.
        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::ELYTRA, 1),
            ItemStack::new(items::IRON_CHESTPLATE, 1),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Success)
        );
        let player = &region.players[&id];
        assert_eq!(
            player
                .inventory
                .equipment(EquipmentSlot::Chest)
                .unwrap()
                .item,
            items::ELYTRA
        );
        assert_eq!(
            player.inventory.held(Hand::Main).item,
            items::IRON_CHESTPLATE
        );
    }

    #[test]
    fn identical_cursed_non_swappable_and_mob_only_items_follow_vanilla() {
        // 完全相同的鞘翅：FAIL，不计使用统计。
        // Identical elytra already worn: FAIL, no stat awarded.
        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::ELYTRA, 1),
            ItemStack::new(items::ELYTRA, 1),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Fail)
        );
        assert_eq!(
            region.players[&id].item_use_stats.item_used(items::ELYTRA),
            0
        );

        // 绑定诅咒：生存 FAIL，创造允许替换。
        // Binding curse: FAIL in survival, allowed in creative.
        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::ELYTRA, 1),
            cursed_chestplate(),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Fail)
        );
        let (mut region, id) = region_with(
            GameMode::Creative,
            ItemStack::new(items::ELYTRA, 1),
            cursed_chestplate(),
        );
        assert_eq!(
            super::try_swap(&mut region, id, Hand::Main),
            Some(InteractionResult::Success)
        );
        assert_eq!(
            region.players[&id]
                .inventory
                .equipment(EquipmentSlot::Chest)
                .unwrap()
                .item,
            items::ELYTRA
        );

        // 雕刻南瓜 `swappable = false`、马铠 `allowed_entities` 不含玩家：均返回 None（PASS）。
        // Carved pumpkin (`swappable = false`) and horse armour (disallowed for player) return PASS.
        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::CARVED_PUMPKIN, 1),
            ItemStack::empty(),
        );
        assert_eq!(super::try_swap(&mut region, id, Hand::Main), None);

        let (mut region, id) = region_with(
            GameMode::Survival,
            ItemStack::new(items::IRON_HORSE_ARMOR, 1),
            ItemStack::empty(),
        );
        assert_eq!(super::try_swap(&mut region, id, Hand::Main), None);
    }
}
