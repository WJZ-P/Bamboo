//! 玩家盔甲耐久对拍（`zombie_armor_*`）：僵尸打穿不同盔甲的玩家，下落的铁砧砸戴头盔的玩家。
//!
//! 官方一侧 `Player.hurtHelmet` / `hurtArmor` → `doHurtEquipment` 在真实受伤链路里跑，这里
//! 穿上同样的盔甲，生物和铁砧打玩家时走游戏层正式入口（[`mc_bamboo_game::ReplayPlayers`]），
//! 逐刻比 0 号玩家四个盔甲槽的物品、耐久损耗、数量和护甲属性值；血量、受伤冷却在
//! `compare_zombie_player` 里比，世界随机源（耐久附魔取数）在每只生物的 `lr` 里比。
//!
//! Player armour durability scenes (`zombie_armor_*`): a zombie hits players in different
//! armour, and a falling anvil lands on a helmeted player. Vanilla's `Player.hurtHelmet` /
//! `hurtArmor` → `doHurtEquipment` run in the real hurt path; this dresses the replay player
//! the same way, lets mob and anvil hits go through the game layer's production entry
//! ([`mc_bamboo_game::ReplayPlayers`]) and compares, per tick, player 0's four armour slots
//! (item, damage, count) and the armour attribute. Health and cooldowns are compared by
//! `compare_zombie_player`, and the level random (the durability enchantment draws) by every
//! mob's `lr`.

use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    packet::play::EquipmentSlot,
};

use super::*;

/// Java 场景的槽号：0 脚、1 腿、2 胸、3 头。
///
/// The Java scene's slot numbers: 0 feet, 1 legs, 2 chest, 3 head.
pub(super) const SLOTS: [EquipmentSlot; 4] = [
    EquipmentSlot::Feet,
    EquipmentSlot::Legs,
    EquipmentSlot::Chest,
    EquipmentSlot::Head,
];

/// `minecraft:enchantment` 注册表里这个附魔的 ID。
///
/// This enchantment's id in the `minecraft:enchantment` registry.
fn enchantment_id(name: &str) -> i32 {
    mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| registry.entries.iter().position(|entry| *entry == name))
        .expect("scene enchantment exists") as i32
}

/// 一件场景盔甲：耐久损耗、耐久附魔、保护附魔和荆棘附魔照官方 `setDamageValue` / `enchant`
/// 的顺序。
///
/// One scene piece: damage, unbreaking, protection and thorns in the order of vanilla
/// `setDamageValue` / `enchant`.
pub(super) fn armor_piece(
    [_, item, damage, unbreaking, protection, thorns]: [i32; 6],
) -> ItemStack {
    let mut stack = ItemStack::new(item, 1);
    if damage != 0 {
        mc_bamboo_blocks::durability::set_damage_value(&mut stack, damage);
    }
    let mut levels = Vec::new();
    if unbreaking > 0 {
        levels.push((enchantment_id("minecraft:unbreaking"), unbreaking));
    }
    if protection > 0 {
        levels.push((enchantment_id("minecraft:protection"), protection));
    }
    if thorns > 0 {
        levels.push((enchantment_id("minecraft:thorns"), thorns));
    }
    if !levels.is_empty() {
        let mut patch = ComponentPatch::from_opaque(&stack).unwrap_or_default();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
    }
    stack
}

/// 给 0 号玩家穿上场景的盔甲。
///
/// Dress player 0 in the scene's armour.
pub(super) fn equip(case: &Case, level: &mut MobLevel) {
    let (Some(game), Some(player)) = (level.game.as_mut(), case.players.first()) else {
        return;
    };
    for &piece in &case.player_armor {
        let Some(&slot) = SLOTS.get(piece[0] as usize) else {
            continue;
        };
        game.equip(player.id, slot, armor_piece(piece));
    }
}

/// `FallingBlockEntity.fall` 加 `AnvilBlock.falling` 的 `setHurtsEntities(2.0F, 40)`；
/// 实体随机源照官方场景换成给定的种子。
///
/// `FallingBlockEntity.fall` plus `AnvilBlock.falling`'s `setHurtsEntities(2.0F, 40)`; the
/// entity random is reseeded like the official scene.
pub(super) fn spawn_anvil(case: &Case, world: &mut World) {
    let Some([x, y, z]) = case.anvil else {
        return;
    };
    let anvil = world.spawn_falling_block(
        BlockPos::new(x, y, z),
        mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::ANVIL),
    );
    let seed = case.anvil_seed;
    world.with_entity_mut(anvil, &mut |entity| {
        entity.set_hurts_entities(2.0, 40);
        entity.random = mc_bamboo_blocks::entity::JavaRandom::new(seed);
    });
}

impl Report {
    /// 这一刻 0 号玩家的盔甲状态。
    ///
    /// Player 0's armour state this tick.
    pub(super) fn compare_player_armor(&mut self, case: &Case, level: &MobLevel, index: usize) {
        let (Some(expected), Some(game), Some(player)) = (
            case.zombie_player_armor
                .as_ref()
                .and_then(|steps| steps.get(index)),
            level.game.as_ref(),
            case.players.first(),
        ) else {
            return;
        };
        let ours = game.armor_state(player.id);
        if &ours != expected && self.mismatches.len() < self.show {
            self.mismatches.push(format!(
                "{} tick {index} armour: official {expected:?} bamboo {ours:?}",
                case.name
            ));
        }
    }
}
