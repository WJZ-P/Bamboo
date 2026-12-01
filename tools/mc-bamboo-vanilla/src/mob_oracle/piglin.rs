//! 猪灵和猪灵蛮兵在通用逐刻场景里的那几处：按「年龄」那一列装备、开局的金锭掉落物、
//! 场景里的 `angerNearbyPiglins` 和状态列。场景本身（大脑、移动、攻击、换物、僵尸化、
//! 掉落）走通用的逐刻对拍。
//!
//! The piglin and piglin brute pieces of the generic tick scenes: equipment from the age
//! column, the starting gold ingot stack, the scripted `angerNearbyPiglins` and the state
//! column. The scenes themselves (brain, movement, attacks, bartering, zombification and
//! drops) go through the generic tick comparison.

use mc_bamboo_blocks::{
    World,
    entity::{
        Entity,
        mob::{Mob, MobType, brain::memory::MemoryType, brain::memory::MemoryValue, piglin_ai},
    },
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{
    components::value::GlobalPos, item::ItemStack, packet::play::EquipmentSlot,
};

/// `PiglinScenes.setup`：「年龄」位 1 幼年、2 弩、4 空手、8 不免疫；蛮兵拿金斧、`HOME`
/// 记在出生的那一格。
///
/// `PiglinScenes.setup`: age bits 1 baby, 2 crossbow, 4 empty-handed, 8 not immune;
/// brutes hold a golden axe with `HOME` at their spawn block.
pub(super) fn setup(bits: i32, home: BlockPos, mob: &mut Mob) {
    if !matches!(mob.mob_type, MobType::Piglin | MobType::PiglinBrute) {
        return;
    }
    if bits & 8 == 0 {
        mob.piglin.immune_to_zombification = true;
    }
    if mob.mob_type == MobType::PiglinBrute {
        mob.equipment.set(
            EquipmentSlot::MainHand,
            ItemStack::new(items::GOLDEN_AXE, 1),
        );
        if let Some(brain) = mob.brain.as_mut() {
            brain.memories.set(
                MemoryType::Home,
                MemoryValue::GlobalPos(GlobalPos {
                    dimension: "minecraft:overworld".to_owned(),
                    pos: home,
                }),
            );
        }
        return;
    }
    if bits & 1 != 0 {
        mob.zombie_baby = true;
        set_baby_without_entity(mob);
    }
    if bits & 1 == 0 && bits & 4 == 0 {
        let item = if bits & 2 != 0 {
            items::CROSSBOW
        } else {
            items::GOLDEN_SWORD
        };
        mob.equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(item, 1));
    }
}

/// 幼年的尺寸在实体上，这里先改生物这一半；实体那一半由 [`fix_baby_dimensions`] 补。
fn set_baby_without_entity(mob: &mut Mob) {
    let mut scratch = Entity::by_mob_type(MobType::Piglin, Vec3::default());
    mc_bamboo_blocks::entity::mob::piglin::set_baby(&mut scratch, mob, true);
}

/// 幼年猪灵的实体尺寸（宽、高）。
pub(super) fn fix_baby_dimensions(entity: &mut Entity) {
    if let Some(mob) = entity.kind.mob()
        && mob.mob_type == MobType::Piglin
        && mob.is_baby()
    {
        let (width, height, _) = mc_bamboo_blocks::entity::mob::piglin::dimensions(true);
        entity.dimensions = (width, height);
    }
}

/// 开局的金锭掉落物：零速度、立即可捡，和 Java 一侧的 `new ItemEntity(..., 0, 0, 0)` +
/// `setNoPickUpDelay()` 对齐。
pub(super) fn spawn_gold(drop: Option<[i64; 4]>, world: &mut World<'_>) {
    let Some([x, y, z, count]) = drop else {
        return;
    };
    let position = Vec3::new(
        f64::from_bits(x as u64),
        f64::from_bits(y as u64),
        f64::from_bits(z as u64),
    );
    let stack = ItemStack::new(items::GOLD_INGOT, count as i32);
    world.spawn_entity(Entity::ground_item_with_delta(
        position,
        stack,
        Vec3::default(),
    ));
}

/// 这一刻新生成的掉落物（换来的东西、玩家死亡掉落）和生物（僵尸化变成的僵尸猪灵）：
/// 官方假世界不收进实体表，既不 tick 也查不到，这边记完生成就丢掉。
///
/// The items (barter results, player death drops) and mobs (zombified piglins from
/// zombification) spawned this tick: vanilla's fake level keeps them out of its entity
/// list, so they never tick and are never found; discard them once recorded.
pub(super) fn discard_born(
    level: &mut super::MobLevel,
    ticks: &mut mc_bamboo_blocks::BlockTicks,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) {
    let mut world = World::new(level, ticks);
    for public in spawned {
        if matches!(
            public.kind,
            mc_bamboo_blocks::entity::KindPublic::Item { .. }
                | mc_bamboo_blocks::entity::KindPublic::Mob(_)
        ) {
            world.with_entity_mut(public.uid, &mut |entity| entity.discard());
        }
    }
}

/// 场景里的 `PiglinAi.angerNearbyPiglins(level, player, requireLineOfSight)`。
pub(super) fn anger(world: &mut World<'_>, player: i32, sight: bool) {
    piglin_ai::anger_nearby_piglins(world, player, sight);
}

/// 状态列：和 `PiglinScenes.state` 同样的格式。
pub(super) fn state(mob: &Mob) -> String {
    let item = |stack: &ItemStack| {
        if stack.is_empty() {
            "-".to_owned()
        } else {
            format!("{}x{}", stack.item, stack.count)
        }
    };
    let off = item(mob.equipment.get(EquipmentSlot::OffHand));
    let main = item(mob.equipment.get(EquipmentSlot::MainHand));
    let mut out = format!(
        "piglin:{}:{}",
        mob.piglin.immune_to_zombification, mob.piglin.time_in_overworld
    );
    if mob.mob_type == MobType::Piglin {
        let inventory: Vec<String> = (0..8)
            .map(|index| mob.piglin.inventory.get(index))
            .filter(|stack| !stack.is_empty())
            .map(|stack| item(&stack))
            .collect();
        out.push_str(&format!(
            ":{}:{}:{}:{}:{}:{}",
            mob.piglin.dancing,
            mob.crossbow.charging,
            mob.is_baby(),
            off,
            main,
            inventory.join(";")
        ));
    } else {
        out.push_str(&format!(":false:false:false:{off}:{main}:"));
    }
    out
}
