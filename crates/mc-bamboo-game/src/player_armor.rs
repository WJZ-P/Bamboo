//! 玩家受伤时扣头盔和盔甲的耐久。
//!
//! 官方 `LivingEntity.hurtServer` 在 `#damages_helmet` 的伤害、头上又有东西时先
//! `hurtHelmet(source, amount)`（乘 0.75 之前的量，冷却挡下的一击也扣），
//! `Player.actuallyHurt` → `getDamageAfterArmorAbsorb` 在伤害不绕过护甲时再
//! `hurtArmor(source, amount)`（通过冷却判定后的量）。`Player` 把两者接到
//! `doHurtEquipment`：头盔只扣头，盔甲按脚、腿、胸、头的顺序扣。别的生物这两个方法是空的，
//! 狼铠和马铠各有自己的覆盖。
//!
//! 每件扣 `(int) max(1, amount / 4)`，要 `equippable.damage_on_hurt`、能损耗、
//! `canBeHurtBy(source)`。耐久附魔从 `level.random` 取数，创造模式在取数之前返回。
//! 坏了：数量减一，广播装备破损事件，撤掉这件的属性修饰符（同一击后面的护甲值就不算它了），
//! 记 `broken` 统计。槽位标脏，玩家 tick 随物品栏菜单的 `broadcastChanges` 发出去。
//!
//! Spends helmet and armour durability when a player is hurt.
//!
//! Vanilla `LivingEntity.hurtServer` calls `hurtHelmet(source, amount)` for a
//! `#damages_helmet` hit with something on the head (the amount before the 0.75 scale, even
//! when the cooldown then rejects the hit), and `Player.actuallyHurt` →
//! `getDamageAfterArmorAbsorb` calls `hurtArmor(source, amount)` with the amount past the
//! cooldown unless the damage bypasses armour. `Player` routes both into `doHurtEquipment`:
//! the helmet hits only the head, armour goes feet, legs, chest, head. Other mobs leave both
//! methods empty; wolf and horse armour have their own overrides.
//!
//! Each piece takes `(int) max(1, amount / 4)` when it has `equippable.damage_on_hurt`, is
//! damageable and `canBeHurtBy(source)`. Durability enchantments draw from `level.random`;
//! creative returns before the draws. On a break the count drops by one, the break event is
//! broadcast, the piece's attribute modifiers come off (so the rest of the same hit no longer
//! counts its armour) and `broken` is awarded. The slot is marked dirty and the player tick
//! sends it with the inventory menu's `broadcastChanges`.

use mc_bamboo_blocks::{
    durability::{self, EquipmentDamage},
    entity::mob::{DamageKind, DamageSource, equipment::stack_modifiers},
};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EntityEvent, EquipmentSlot, GameMode},
};

use crate::{inbound::PlayerId, links::encode_frames, player_hurt::HurtParts};

/// `Player.hurtArmor` 的槽位顺序。
///
/// The slot order of `Player.hurtArmor`.
const ARMOR_SLOTS: [EquipmentSlot; 4] = [
    EquipmentSlot::Feet,
    EquipmentSlot::Legs,
    EquipmentSlot::Chest,
    EquipmentSlot::Head,
];

/// 按官方顺序扣这一击的头盔和盔甲耐久。返回扣之前头上有没有东西：官方先看这个再扣头盔，
/// 头盔当场坏掉这一击也照样乘 0.75。`amount` 是进 `hurtServer` 的原始量，`blocked` 是
/// 举起的盾在难度缩放之后挡下的量（`applyItemBlocking` 排在扣头盔和盔甲之前）。
///
/// Spends this hit's helmet and armour durability in vanilla order. Returns whether
/// something was on the head beforehand: vanilla checks that before spending the helmet, so
/// the hit is still scaled by 0.75 when the helmet breaks on the spot. `amount` is the raw
/// amount entering `hurtServer`; `blocked` is what a raised shield took after difficulty
/// scaling (`applyItemBlocking` runs before the helmet and armour are spent).
pub(crate) fn hurt_equipment(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    amount: f32,
    blocked: f32,
) -> bool {
    let Some(player) = parts.players.get(&id) else {
        return false;
    };
    let head_worn = player
        .inventory
        .equipment(EquipmentSlot::Head)
        .is_some_and(|stack| !stack.is_empty());
    let Some(gate) = player
        .health
        .hurt_gate(amount, source, parts.difficulty, head_worn, blocked)
    else {
        return head_worn;
    };
    if let Some(helmet) = gate.helmet {
        hurt_slots(parts, id, source.kind, helmet, &[EquipmentSlot::Head]);
    }
    if let Some(applied) = gate.applied
        && !source.kind.bypasses_armor()
    {
        hurt_slots(parts, id, source.kind, applied, &ARMOR_SLOTS);
    }
    head_worn
}

/// `LivingEntity.doHurtEquipment(source, amount, slots)`。
fn hurt_slots(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    kind: DamageKind,
    amount: f32,
    slots: &[EquipmentSlot],
) {
    let Some(damage) = durability::equipment_damage(amount) else {
        return;
    };
    for &slot in slots {
        hurt_slot(parts, id, kind, damage, slot);
    }
}

/// 一件装备的 `hurtAndBreak(damage, player, slot)`。
fn hurt_slot(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    kind: DamageKind,
    damage: i32,
    slot: EquipmentSlot,
) {
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let infinite_materials = player.game_mode == GameMode::Creative;
    let Some(index) = player.inventory.equipment_index(slot) else {
        return;
    };
    let worn = player.inventory.slots[index].clone();
    let stack = &mut player.inventory.slots[index];
    let Some(spent) = durability::hurt_equipment_on_damage(
        stack,
        damage,
        kind,
        parts.level_random.source(),
        infinite_materials,
    ) else {
        return;
    };
    settle_slot(parts, id, index, &worn, slot, spent);
}

/// 附魔效果 `change_item_damage`（荆棘）落到玩家这个装备槽：
/// `hurtAndBreak(amount, level, player, item.onBreak())`，不看 `doHurtEquipment` 的装备条件。
/// 玩家的身体槽和鞍槽总是空的。
///
/// The `change_item_damage` enchantment effect (Thorns) on this equipment slot of a player:
/// `hurtAndBreak(amount, level, player, item.onBreak())`, without `doHurtEquipment`'s
/// equipment checks. A player's body and saddle slots are always empty.
pub(crate) fn hurt_slot_by_effect(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    slot: EquipmentSlot,
    amount: i32,
) {
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let infinite_materials = player.game_mode == GameMode::Creative;
    let Some(index) = player.inventory.equipment_index(slot) else {
        return;
    };
    let worn = player.inventory.slots[index].clone();
    let Some(spent) = durability::hurt_and_break_tracked(
        &mut player.inventory.slots[index],
        amount,
        parts.level_random.source(),
        infinite_materials,
    ) else {
        return;
    };
    settle_slot(parts, id, index, &worn, slot, spent);
}

/// `applyDamage` 之后：标脏这一格、触发 `item_durability_changed`，坏了走 `onEquippedItemBroken`。
///
/// After `applyDamage`: mark the slot dirty, fire `item_durability_changed`, and run
/// `onEquippedItemBroken` on a break.
fn settle_slot(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    index: usize,
    worn: &ItemStack,
    slot: EquipmentSlot,
    spent: EquipmentDamage,
) {
    let EquipmentDamage {
        before,
        after,
        broke,
    } = spent;
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let stack = &mut player.inventory.slots[index];
    if stack.is_empty() {
        *stack = ItemStack::empty();
    }
    crate::menu::station::mark_inventory_slot(player, index);
    // `ItemStack.applyDamage` 写耐久之前触发 ITEM_DURABILITY_CHANGED，载荷和手上物品那条一样。
    // `ItemStack.applyDamage` fires ITEM_DURABILITY_CHANGED before writing the damage; the
    // payload matches the held-item one.
    if let Some(events) = parts.pending_triggers.as_deref_mut() {
        events.push(crate::advancement_triggers::PendingEvent {
            player: id,
            trigger: "minecraft:item_durability_changed",
            payload: serde_json::json!({
                "item": mc_bamboo_data::items::ITEMS
                    .get(worn.item as usize)
                    .map_or("minecraft:air", |item| item.name),
                "durability": after,
                "delta": after - before,
            }),
        });
    }
    if broke {
        on_broken(parts, id, worn, slot);
    }
}

/// `ServerPlayer.onEquippedItemBroken`：广播破损事件、`stopLocationBasedEffects` 撤掉这件的
/// 属性修饰符和 location 效果，再记 `broken` 统计。
///
/// `ServerPlayer.onEquippedItemBroken`: broadcast the break event, let
/// `stopLocationBasedEffects` take off the piece's attribute modifiers and location effects,
/// then award `broken`.
fn on_broken(parts: &mut HurtParts<'_>, id: PlayerId, worn: &ItemStack, slot: EquipmentSlot) {
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let frames = encode_frames(&EntityEvent {
        entity_id: id.0,
        event: break_event(slot),
    });
    parts.links.send_frames(id, &frames);
    player.sync.send_to_viewers(parts.links, &frames);
    for (attribute, modifier) in stack_modifiers(worn, slot) {
        if let Some(instance) = player.attributes.instance(attribute) {
            instance.remove_modifier(&modifier.id);
        }
    }
    // `stopLocationBasedEffects`：这件的 location 效果停掉，装备快照跟上空槽。
    // `stopLocationBasedEffects`: the piece's location effects stop and the equipment snapshot
    // follows the empty slot.
    let _ = crate::player_enchantments::stop_slot(player, slot);
    if let Some(index) = mc_bamboo_blocks::entity::mob::equipment::SLOTS
        .iter()
        .position(|&at| at == slot)
    {
        player.last_location_equipment[index] = ItemStack::empty();
    }
    player.item_use_stats.award(
        crate::stats::Stat::new(crate::stats::StatKind::Broken, worn.item),
        1,
    );
}

/// `LivingEntity.entityEventForEquipmentBreak`：盔甲槽头 49、胸 50、腿 51、脚 52，荆棘磨坏的
/// 手上物品主手 47、副手 48。
///
/// `LivingEntity.entityEventForEquipmentBreak`: head 49, chest 50, legs 51, feet 52 for armour,
/// and main hand 47 / off hand 48 for held items Thorns wears out.
fn break_event(slot: EquipmentSlot) -> u8 {
    mc_bamboo_blocks::entity::mob::equipment::break_event(slot)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mc_bamboo_blocks::{durability::damage_of, entity::mob::DamageKind};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{items, packets::play::clientbound};
    use mc_bamboo_protocol::{
        codec::Reader,
        frame::{MAX_FRAME_LEN, find_frame},
        packet::play::ClientInformation,
    };
    use uuid::Uuid;

    use super::*;
    use crate::{
        Outgoing, PlayerSink,
        item_use_stats::{ScoreChange, ScoreKey},
        player::Player,
        region::Region,
        stats::{Stat, StatKind},
    };

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl PlayerSink for Sink {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    /// 发出去的包：包 ID 和包体（不含 ID）。
    fn packets(region: &mut Region, sink: &Sink) -> Vec<(i32, Vec<u8>)> {
        region.links.flush();
        let bytes = std::mem::take(&mut *sink.0.lock().unwrap());
        let mut rest = bytes.as_slice();
        let mut out = Vec::new();
        while !rest.is_empty() {
            let bounds = find_frame(rest, MAX_FRAME_LEN).unwrap().unwrap();
            let end = bounds.header_len + bounds.payload_len;
            let frame = &rest[bounds.header_len..end];
            let id = Reader::new(frame).varint().unwrap();
            // 这里只看一字节的包 ID。
            // Only single-byte packet ids are inspected here.
            out.push((id, frame[1..].to_vec()));
            rest = &rest[end..];
        }
        out
    }

    const IRON_SET: [(EquipmentSlot, i32); 4] = [
        (EquipmentSlot::Feet, items::IRON_BOOTS),
        (EquipmentSlot::Legs, items::IRON_LEGGINGS),
        (EquipmentSlot::Chest, items::IRON_CHESTPLATE),
        (EquipmentSlot::Head, items::IRON_HELMET),
    ];

    /// 普通难度的生存玩家，穿上 `armor`（槽、物品、已有耐久损耗），属性表跟着重建。
    fn fixture(armor: &[(EquipmentSlot, i32, i32)]) -> (Region, PlayerId, Sink) {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = crate::world_state::Difficulty::Normal;
        let id = PlayerId(1);
        let sink = Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Armoured".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        for &(slot, item, damage) in armor {
            let mut stack = ItemStack::new(item, 1);
            durability::set_damage_value(&mut stack, damage);
            *player.inventory.equipment_mut(slot).unwrap() = stack;
        }
        crate::player_attributes::rebuild_player(&mut player, false);
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (region, id, sink)
    }

    fn iron_set(damage: i32) -> Vec<(EquipmentSlot, i32, i32)> {
        IRON_SET
            .iter()
            .map(|&(slot, item)| (slot, item, damage))
            .collect()
    }

    fn zombie_hit() -> DamageSource {
        let mut source =
            DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
        source.attacker = Some(1 << 20);
        source.direct = Some(1 << 20);
        source.position = Some(Vec3::new(1.5, 64.0, 0.5));
        source
    }

    fn falling_block() -> DamageSource {
        DamageSource::falling_block(DamageKind::FallingBlock, 1 << 21, Vec3::new(0.5, 65.0, 0.5))
    }

    fn damage(region: &Region, id: PlayerId, slot: EquipmentSlot) -> Option<i32> {
        damage_of(region.players[&id].inventory.equipment(slot).unwrap())
    }

    /// 僵尸一下 10 点：每件盔甲扣 `(int) max(1, 10 / 4)` = 2，没有耐久附魔不取世界随机数；
    /// 槽位当场不发，等玩家 tick 的物品栏菜单同步，按槽号发四格。
    ///
    /// A 10-point zombie hit spends `(int) max(1, 10 / 4)` = 2 on every piece without
    /// touching the level random; the slots are not sent at once but with the player tick's
    /// inventory menu sync, in slot order.
    #[test]
    fn a_mob_hit_spends_every_armour_piece_and_syncs_on_the_player_tick() {
        let (mut region, id, sink) = fixture(&iron_set(0));
        let seed = region.random.source().seed();
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            10.0,
            &mut None
        ));
        for (slot, _) in IRON_SET {
            assert_eq!(damage(&region, id, slot), Some(2), "{slot:?}");
        }
        assert_eq!(region.random.source().seed(), seed);
        let sent = packets(&mut region, &sink);
        assert!(
            !sent
                .iter()
                .any(|(packet, _)| *packet == clientbound::CONTAINER_SET_SLOT),
            "armour slots wait for the player tick"
        );
        crate::menu::tick(&mut region);
        let slots: Vec<i16> = packets(&mut region, &sink)
            .into_iter()
            .filter(|(packet, _)| *packet == clientbound::CONTAINER_SET_SLOT)
            .map(|(_, body)| {
                let mut reader = Reader::new(&body);
                let _container = reader.varint().unwrap();
                let _state = reader.varint().unwrap();
                reader.i16().unwrap()
            })
            .collect();
        assert_eq!(slots, [5, 6, 7, 8]);
        crate::menu::tick(&mut region);
        assert!(packets(&mut region, &sink).is_empty());
        let durability: Vec<_> = region
            .pending_triggers
            .iter()
            .filter(|event| event.trigger == "minecraft:item_durability_changed")
            .map(|event| {
                (
                    event.payload["durability"].clone(),
                    event.payload["delta"].clone(),
                )
            })
            .collect();
        assert_eq!(
            durability,
            vec![(serde_json::json!(2), serde_json::json!(2)); 4],
            "one item_durability_changed per piece"
        );
    }

    /// 玩家 tick 之前先点了一下物品栏：物品栏菜单按远程槽整体同步时已经把扣过耐久的
    /// 盔甲发出去了，玩家 tick 不再重发。
    ///
    /// An inventory click before the player tick syncs the whole inventory menu against its
    /// remote copy, damaged armour included, so the player tick does not send it again.
    #[test]
    fn an_inventory_click_takes_over_the_pending_slots() {
        let (mut region, id, sink) = fixture(&iron_set(0));
        crate::player_hurt::hurt_player(&mut region, id, zombie_hit(), 10.0, &mut None);
        packets(&mut region, &sink);
        let state_id = region.players[&id].inventory.state_id();
        crate::menu::on_click_default(
            &mut region,
            id,
            crate::menu::ClickPacket {
                container_id: 0,
                state_id,
                slot: 20,
                button: 0,
                input: mc_bamboo_protocol::packet::play::ContainerInput::Pickup,
                changed_slots: Default::default(),
                carried: mc_bamboo_protocol::packet::play::HashedStack::Empty,
            },
        );
        let clicked = packets(&mut region, &sink)
            .into_iter()
            .filter(|(packet, _)| *packet == clientbound::CONTAINER_SET_SLOT)
            .count();
        assert_eq!(clicked, 4, "the click syncs the four damaged pieces");
        crate::menu::tick(&mut region);
        assert!(packets(&mut region, &sink).is_empty());
    }

    /// 快坏的胸甲一碰就碎：数量归零、清空槽位、广播 50 号事件、记 `broken`。
    /// 同一击后面的护甲值不再算它，扣的血和根本没穿胸甲一样。
    ///
    /// A nearly broken chestplate shatters: the slot empties, event 50 is broadcast and
    /// `broken` is awarded. The rest of the hit no longer counts its armour, so the health
    /// lost equals wearing no chestplate at all.
    #[test]
    fn a_broken_piece_stops_counting_within_the_same_hit() {
        let mut worn = iron_set(0);
        worn[2].2 = 239;
        let (mut region, id, sink) = fixture(&worn);
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            4.0,
            &mut None
        ));
        let player = &region.players[&id];
        assert!(
            player
                .inventory
                .equipment(EquipmentSlot::Chest)
                .unwrap()
                .is_empty()
        );
        let broken_health = player.health.health;
        let events: Vec<Vec<u8>> = packets(&mut region, &sink)
            .into_iter()
            .filter(|(packet, _)| *packet == clientbound::ENTITY_EVENT)
            .map(|(_, body)| body)
            .collect();
        assert_eq!(events, [vec![0, 0, 0, 1, 50]]);
        let scores = region
            .players
            .get_mut(&id)
            .unwrap()
            .item_use_stats
            .take_scores();
        assert!(scores.contains(&(
            ScoreKey::Stat(Stat::new(StatKind::Broken, items::IRON_CHESTPLATE)),
            ScoreChange::Add(1),
        )));

        let mut bare = iron_set(0);
        bare.remove(2);
        let (mut region, id, _) = fixture(&bare);
        crate::player_hurt::hurt_player(&mut region, id, zombie_hit(), 4.0, &mut None);
        assert_eq!(region.players[&id].health.health, broken_health);
    }

    /// 下落方块砸头：先用乘 0.75 之前的 8 点扣头盔（2），再用 6 点扣盔甲（头盔再扣 1）。
    /// 冷却里再砸一下 4 点：头盔照样扣 1，乘 0.75 后的 3 不超过 `lastHurt` 6，被挡下，
    /// 盔甲那一份不扣，血也不掉。
    ///
    /// A falling block on the head spends the helmet with the 8 points before the 0.75
    /// scale (2), then armour with 6 (the helmet takes 1 more). A 4-point hit inside the
    /// cooldown still spends 1 on the helmet, but its scaled 3 does not beat `lastHurt` 6,
    /// so armour is untouched and no health is lost.
    #[test]
    fn the_helmet_is_spent_before_the_scale_and_even_inside_the_cooldown() {
        let (mut region, id, _) = fixture(&[
            (EquipmentSlot::Head, items::IRON_HELMET, 0),
            (EquipmentSlot::Feet, items::IRON_BOOTS, 0),
        ]);
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            falling_block(),
            8.0,
            &mut None
        ));
        assert_eq!(damage(&region, id, EquipmentSlot::Head), Some(3));
        assert_eq!(damage(&region, id, EquipmentSlot::Feet), Some(1));
        let health = region.players[&id].health.health;
        assert!(!crate::player_hurt::hurt_player(
            &mut region,
            id,
            falling_block(),
            4.0,
            &mut None
        ));
        assert_eq!(damage(&region, id, EquipmentSlot::Head), Some(4));
        assert_eq!(damage(&region, id, EquipmentSlot::Feet), Some(1));
        assert_eq!(region.players[&id].health.health, health);
    }

    /// 绕过护甲的伤害（饥饿）不扣盔甲；鞘翅的 `damage_on_hurt` 是假，受击不扣。
    ///
    /// Armour-bypassing damage (starvation) spends nothing; an elytra has
    /// `damage_on_hurt` false and is not spent on hurt.
    #[test]
    fn bypassing_damage_and_elytra_are_not_spent() {
        let (mut region, id, _) = fixture(&iron_set(0));
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            DamageSource::environment(DamageKind::Starve),
            8.0,
            &mut None
        ));
        for (slot, _) in IRON_SET {
            assert_eq!(damage(&region, id, slot), Some(0), "{slot:?}");
        }
        let (mut region, id, _) = fixture(&[(EquipmentSlot::Chest, items::ELYTRA, 0)]);
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            8.0,
            &mut None
        ));
        assert_eq!(damage(&region, id, EquipmentSlot::Chest), Some(0));
    }
}
