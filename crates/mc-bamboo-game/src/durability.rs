//! 把玩家的两只手交给方块逻辑，动作结束后写回物品栏。
//!
//! 创造模式只把用掉的那只手的数量改回去，耐久不改。物品损坏时发实体事件，
//! 没有打开菜单时再把那一格发给客户端。
//!
//! Installs the player's hands for block logic and writes them back afterwards.
//!
//! Creative mode restores only the used hand's count; damage stays. A break sends an entity
//! event, and the slot is sent when no menu is open.

use mc_bamboo_blocks::{
    World,
    durability::{ActiveHands, with_player_hands},
};
use mc_bamboo_core::Hand;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_protocol::packet::play::{EntityEvent, EquipmentSlot, GameMode};

use crate::{
    inbound::PlayerId,
    inventory::{self, Inventory},
    links::encode_frames,
    region::Region,
};

/// `LivingEntity.entityEventForEquipmentBreak`：主手 47，副手 48。
const BREAK_MAIN_HAND: u8 = 47;
const BREAK_OFF_HAND: u8 = 48;

/// 磨损的那一件在哪。 / Where the worn item is.
#[derive(Clone, Copy)]
enum Worn {
    Equipped(EquipmentSlot),
    /// 不在手上也没穿着，菜单槽位。 / Neither held nor worn, as a menu slot.
    Stored(usize),
}

/// 事件里「不在手上也没穿着」的槽。 / The event slot of an item neither held nor worn.
pub(crate) const WEAR_STORED: u8 = u8::MAX;

impl Worn {
    fn event_slot(self) -> u8 {
        match self {
            Self::Equipped(slot) => slot as u8,
            Self::Stored(_) => WEAR_STORED,
        }
    }
    fn get(self, inventory: &Inventory) -> Option<&ItemStack> {
        match self {
            Self::Equipped(slot) => inventory.equipment(slot),
            Self::Stored(index) => inventory.slots.get(index),
        }
    }
    fn get_mut(self, inventory: &mut Inventory) -> Option<&mut ItemStack> {
        match self {
            Self::Equipped(slot) => inventory.equipment_mut(slot),
            Self::Stored(index) => inventory.slots.get_mut(index),
        }
    }
}

/// 受伤、格挡、飞行和附魔共用。装备在玩家身上，不能再借一次方块世界。
/// Shared by hits, blocking, flight and enchantments while the player's equipment is borrowed.
pub(crate) fn hurt_equipped(
    player: &mut crate::player::Player,
    slot: EquipmentSlot,
    amount: i32,
    hurt: Option<mc_bamboo_blocks::entity::mob::DamageKind>,
    random: &mc_bamboo_blocks::LevelRandom,
    mask: mc_bamboo_plugin::HookMask,
    plugins: &Option<Box<crate::plugin::IslandPlugins>>,
) -> Option<mc_bamboo_blocks::durability::EquipmentDamage> {
    hurt_worn(
        player,
        Worn::Equipped(slot),
        amount,
        hurt,
        random,
        mask,
        plugins,
    )
}

fn hurt_worn(
    player: &mut crate::player::Player,
    worn: Worn,
    amount: i32,
    hurt: Option<mc_bamboo_blocks::entity::mob::DamageKind>,
    random: &mc_bamboo_blocks::LevelRandom,
    mask: mc_bamboo_plugin::HookMask,
    plugins: &Option<Box<crate::plugin::IslandPlugins>>,
) -> Option<mc_bamboo_blocks::durability::EquipmentDamage> {
    use mc_bamboo_plugin::abi;
    let stack = worn.get(&player.inventory)?;
    let item = stack.item;
    let slot = worn.event_slot();
    let mut wear = mc_bamboo_blocks::durability::equipment_wear(
        stack,
        amount,
        hurt,
        random.source(),
        player.game_mode == GameMode::Creative,
    )?;
    if mask & (1 << abi::PLAYER_ITEM_DAMAGE) != 0
        && wear.loss > 0
        && let Some(local) = plugins
        && crate::plugin::equipment_damage(local, player, slot, item, amount, &mut wear.loss)
    {
        return None;
    }
    let result = wear.apply(worn.get_mut(&mut player.inventory)?)?;
    if result.broke
        && mask & (1 << abi::PLAYER_ITEM_BREAK) != 0
        && let Some(local) = plugins
    {
        crate::plugin::equipment_break(local, player, slot, item);
    }
    Some(result)
}

/// 磨损背包里任意一格（菜单槽位），连同进度、统计、破损动画和发包一起结算。
/// Wear the item in any inventory slot (a menu slot), settling the criterion, the statistic, the
/// break animation and the packet.
pub(crate) fn hurt_slot(region: &mut Region, id: PlayerId, index: usize, amount: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let equipped = [
        EquipmentSlot::MainHand,
        EquipmentSlot::OffHand,
        EquipmentSlot::Feet,
        EquipmentSlot::Legs,
        EquipmentSlot::Chest,
        EquipmentSlot::Head,
    ]
    .into_iter()
    .find(|&slot| player.inventory.equipment_index(slot) == Some(index));
    let item = player.inventory.slots[index].item;
    let Some(spent) = hurt_worn(
        player,
        equipped.map_or(Worn::Stored(index), Worn::Equipped),
        amount,
        None,
        &region.random,
        region.hook_mask,
        &region.plugins,
    ) else {
        return;
    };
    let stack = &mut player.inventory.slots[index];
    if stack.is_empty() {
        *stack = ItemStack::empty();
    }
    inventory::send_slot(player, &mut region.links, index);
    let player = crate::advancement_triggers::player_descriptor(region, id);
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:item_durability_changed",
        serde_json::json!({
            "item": mc_bamboo_data::items::ITEMS
                .get(item as usize)
                .map_or("minecraft:air", |item| item.name),
            "durability": spent.after,
            "delta": spent.after - spent.before,
            "player": player,
        }),
    );
    if spent.broke {
        if let Some(slot) = equipped {
            broadcast_equipment_break(region, id, slot);
        }
        award_broken(region, id, item);
    }
}

struct Prepared {
    hands: ActiveHands,
    used_count: i32,
}

/// 跑 `body` 时方块逻辑看得到这名玩家的手。玩家不在了就只跑 `body`。
pub(crate) fn run<R>(
    region: &mut Region,
    id: PlayerId,
    hand: Hand,
    body: impl FnOnce(&mut Region) -> R,
) -> R {
    let Some(prepared) = prepare(region, id, hand) else {
        return body(region);
    };
    let before = (
        mc_bamboo_blocks::durability::damage_of(&prepared.hands.main),
        mc_bamboo_blocks::durability::damage_of(&prepared.hands.off),
    );
    let (result, hands) = with_player_hands(prepared.hands, || body(region));
    let after = (
        mc_bamboo_blocks::durability::damage_of(&hands.main),
        mc_bamboo_blocks::durability::damage_of(&hands.off),
    );
    // `ItemStack.applyDamage` 每次耐久变化都触发 ITEM_DURABILITY_CHANGED。
    for (hand, (before, after)) in [
        (Hand::Main, (before.0, after.0)),
        (Hand::Off, (before.1, after.1)),
    ] {
        let Some(delta) = after.zip(before).map(|(after, before)| after - before) else {
            continue;
        };
        if delta == 0 {
            continue;
        }
        let stack = match hand {
            Hand::Main => &hands.main,
            Hand::Off => &hands.off,
        };
        // `ItemDurabilityTrigger` 的 player 谓词（`ride_strider` 看载具）读玩家描述。
        // The `ItemDurabilityTrigger` player predicate (`ride_strider` checks the vehicle)
        // reads the player description.
        let player = crate::advancement_triggers::player_descriptor(region, id);
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:item_durability_changed",
            serde_json::json!({
                "item": mc_bamboo_data::items::ITEMS
                    .get(stack.item as usize)
                    .map(|item| item.name)
                    .unwrap_or("minecraft:air"),
                "durability": after.unwrap_or(0),
                "delta": delta,
                "player": player,
            }),
        );
    }
    finish(region, id, hand, prepared.used_count, hands);
    result
}

/// `FoodOnAStickItem.use` 的 `ItemStack.hurtAndConvertOnBreak`：扣 `consumeItemDamage`
/// 点耐久（胡萝卜钓竿 7、诡异菌钓竿 1）；物品用坏时按官方
/// `transmuteCopyIgnoreEmpty(FISHING_ROD, 1)` 保留组件，再把新钓竿的 `DAMAGE` 设为 0，
/// 交回给这次动作替换手里的物品堆。
///
/// `FoodOnAStickItem.use`'s `ItemStack.hurtAndConvertOnBreak`: spend
/// `consumeItemDamage` durability points (7 for the carrot, 1 for the warped fungus
/// on a stick). On break, `transmuteCopyIgnoreEmpty(FISHING_ROD, 1)` carries the
/// components over and resets the new rod's damage to zero; the returned stack
/// replaces the held one.
pub(crate) fn hurt_and_convert_on_break(
    region: &mut Region,
    id: PlayerId,
    hand: Hand,
    amount: i32,
) {
    // `ServerPlayerGameMode.useItem` 在 `ItemStack.use` 之后才把变换过的物品堆
    // 放回手上；这里同样先让 `run` 把破损状态和破损事件落地，再写变换结果。
    //
    // `ServerPlayerGameMode.useItem` writes the transformed stack back only
    // after `ItemStack.use`; likewise, let `run` settle the broken stack and
    // its break event before replacing it.
    let replacement = run(region, id, hand, |region| {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        mc_bamboo_blocks::durability::hurt_hand(&world, hand, amount);
        mc_bamboo_blocks::durability::active_hand(hand).and_then(|stack| {
            stack.is_empty().then(|| {
                let mut rod = stack.clone();
                rod.item = mc_bamboo_data::items::FISHING_ROD;
                rod.count = 1;
                mc_bamboo_blocks::durability::set_damage_value(&mut rod, 0);
                rod
            })
        })
    });
    let Some(replacement) = replacement else {
        return;
    };
    if let Some(player) = region.players.get_mut(&id) {
        let slot = player.inventory.hand_slot(hand);
        player.inventory.slots[slot] = replacement;
        crate::inventory::send_slot(player, &mut region.links, slot);
    }
}

fn prepare(region: &Region, id: PlayerId, hand: Hand) -> Option<Prepared> {
    let player = region.players.get(&id)?;
    let inventory = &player.inventory;
    Some(Prepared {
        used_count: inventory.held(hand).count,
        hands: ActiveHands {
            main: inventory.held(Hand::Main).clone(),
            off: inventory.held(Hand::Off).clone(),
            infinite_materials: player.game_mode == GameMode::Creative,
            broken: Vec::new(),
            holder: Some((id.0, player.position())),
        },
    })
}

fn finish(region: &mut Region, id: PlayerId, hand: Hand, used_count: i32, mut hands: ActiveHands) {
    if hands.infinite_materials {
        // `ServerPlayerGameMode.useItemOn` 把用掉的那只手的数量改回去。耐久留着。
        //
        // `ServerPlayerGameMode.useItemOn` restores the used hand's count. Damage stays.
        match hand {
            Hand::Main => hands.main.count = used_count,
            Hand::Off => hands.off.count = used_count,
        }
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let broken = hands.broken.clone();
    // 官方 `ServerPlayer.onEquippedItemBroken` 在掉屑事件之后记 `broken`；用坏的那堆
    // 数量是 0，但还留着物品 ID。
    // Official `ServerPlayer.onEquippedItemBroken` awards `broken` after the break
    // event; the broken stack has count 0 but still carries its item id.
    let broken_items: Vec<i32> = broken
        .iter()
        .map(|hand| match hand {
            Hand::Main => hands.main.item,
            Hand::Off => hands.off.item,
        })
        .collect();
    let entity_id = player.id.0;
    let changed = write_hands(&mut player.inventory, hands);
    let menu_open = region.menus.contains_key(&id);
    for (hand, item) in broken.into_iter().zip(broken_items) {
        broadcast_break(region, id, entity_id, break_event(hand));
        award_broken(region, id, item);
    }
    if menu_open {
        return;
    }
    for slot in changed {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        inventory::send_slot(player, &mut region.links, slot);
    }
}

fn write_hands(inventory: &mut Inventory, hands: ActiveHands) -> Vec<usize> {
    let mut changed = Vec::new();
    for (hand, stack) in [(Hand::Main, hands.main), (Hand::Off, hands.off)] {
        let slot = inventory.hand_slot(hand);
        if !inventory.slots[slot].matches(&stack) {
            inventory.slots[slot] = stack;
            changed.push(slot);
        }
    }
    changed
}

fn break_event(hand: Hand) -> u8 {
    match hand {
        Hand::Main => BREAK_MAIN_HAND,
        Hand::Off => BREAK_OFF_HAND,
    }
}

/// 广播 `LivingEntity.entityEventForEquipmentBreak` 的掉屑事件。
/// Broadcast the break event for the given equipment slot.
pub(crate) fn broadcast_equipment_break(region: &mut Region, id: PlayerId, slot: EquipmentSlot) {
    let event = match slot {
        EquipmentSlot::MainHand => BREAK_MAIN_HAND,
        EquipmentSlot::OffHand => BREAK_OFF_HAND,
        EquipmentSlot::Head => 49,
        EquipmentSlot::Chest => 50,
        EquipmentSlot::Legs => 51,
        EquipmentSlot::Feet => 52,
        EquipmentSlot::Body => 65,
        EquipmentSlot::Saddle => 68,
    };
    broadcast_break(region, id, id.0, event);
}

/// 官方 `ServerPlayer.onEquippedItemBroken` 的 `awardStat(Stats.ITEM_BROKEN.get(item))`。
///
/// The `awardStat(Stats.ITEM_BROKEN.get(item))` of official
/// `ServerPlayer.onEquippedItemBroken`.
pub(crate) fn award_broken(region: &mut Region, id: PlayerId, item: i32) {
    crate::item_use_stats::award_stat(
        region,
        id,
        crate::stats::Stat::new(crate::stats::StatKind::Broken, item),
        1,
    );
}

/// `broadcastEntityEvent`：自己和跟踪这个玩家的人都收到。
///
/// `broadcastEntityEvent`: the player and everyone tracking them receive it.
fn broadcast_break(region: &mut Region, id: PlayerId, entity_id: i32, event: u8) {
    let frames = encode_frames(&EntityEvent { entity_id, event });
    region.links.send_frames(id, &frames);
    if let Some(player) = region.players.get_mut(&id) {
        player.sync.send_to_viewers(&mut region.links, &frames);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction, Hand};
    use mc_bamboo_data::{
        blocks, items, packets::play::clientbound, registries::data_component_type as kinds,
    };
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry, defaults},
        item::ItemStack,
        packet::play::{PlayRequest, PlayerActionKind},
    };

    use super::*;
    use crate::world::tests::Harness;

    fn almost_broken(item: i32) -> ItemStack {
        let max = match defaults::of_item(item).get(kinds::MAX_DAMAGE) {
            Some(ComponentValue::MaxDamage(value)) => *value,
            _ => panic!("{item} should have max_damage"),
        };
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::DAMAGE,
            PatchEntry::Set(ComponentValue::Damage(max - 1)),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    }

    #[test]
    fn a_tool_on_its_last_point_breaks_in_survival() {
        let mut server = Harness::new(2);
        let client = server.join_and_settle("kitten");
        client.take_frames();
        let slot = {
            let player = server.region().players.get_mut(&client.id).unwrap();
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = almost_broken(items::SHEARS);
            slot
        };
        let pos = BlockPos::new(8, -60, 9);
        server.region().chunks.set_block(pos, blocks::SHORT_GRASS);
        server
            .region()
            .players
            .get_mut(&client.id)
            .unwrap()
            .game_mode = GameMode::Survival;
        client.take_frames();

        server.request(
            &client,
            PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos,
                face: Direction::Up,
                sequence: 1,
            },
        );
        server.tick();
        let frames = client.take_frames();
        let event = frames
            .iter()
            .find(|frame| frame.id == clientbound::ENTITY_EVENT)
            .expect("break event");
        assert_eq!(&event.body[4..], &[BREAK_MAIN_HAND]);
        assert!(
            server
                .region()
                .players
                .get(&client.id)
                .unwrap()
                .inventory
                .slots[slot]
                .is_empty()
        );
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::CONTAINER_SET_SLOT)
        );
    }
}
