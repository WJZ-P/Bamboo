//! 僵尸和尸壳的 `finalizeSpawn`（官方 `Zombie.finalizeSpawn`、`Husk.finalizeSpawn`）。
//!
//! 世界随机源的取数顺序：`Mob.finalizeSpawn` 的跟随距离 `triangle` 和左撇子 →
//! 捡物 → 组里第一只抽幼年 → 幼年时的鸡骑士两次判定 → 破门 → 盔甲与武器 →
//! 装备附魔 → 万圣节头饰 → 尸壳的骆驼尸壳判定。`handleAttributes` 用实体自己的随机源。
//!
//! Zombie and husk `finalizeSpawn` (vanilla `Zombie.finalizeSpawn`, `Husk.finalizeSpawn`).
//! Level-random order: the `Mob.finalizeSpawn` follow-range triangle and left-handedness,
//! loot pickup, the group's baby roll, the two chicken-jockey rolls for babies, door
//! breaking, armour and weapon, equipment enchantments, the Halloween head, then the
//! husk's camel-husk roll. `handleAttributes` draws from the entity's own random.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{items, registries::attribute, registries::entity_type};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob, MobType,
    attributes::{Modifier, Operation},
    skeleton,
    spawn::{RANDOM_SPAWN_BONUS, SpawnGroup, SpawnReason},
};
use crate::{
    entity::{Entity, ctx::BlockView, random::JavaRandom},
    random::RandomSource,
    shape::Aabb,
    world::World,
};

/// `Zombie.hurtServer` 先按调用者的随机源试位置，刷怪条件使用世界随机源。
/// Candidate offsets use the caller's random, placement rules use the world's random.
pub(crate) fn reinforce(
    me: &mut Entity,
    mob: &mut Mob,
    world: &mut World,
    target: i32,
    valid: bool,
) {
    let kind = mob.mob_type;
    let origin = me.block_position();
    let mut callee =
        world.prepare_entity(Entity::by_mob_type(kind, mc_bamboo_core::Vec3::default()));
    for _ in 0..50 {
        let mut offset =
            || (7 + me.random.next_int_bounded(34)) * (me.random.next_int_bounded(3) - 1);
        let pos = BlockPos::new(
            origin.x.wrapping_add(offset()),
            origin.y.wrapping_add(offset()),
            origin.z.wrapping_add(offset()),
        );
        // 两种生成位置都需要下方有实体方块或水；超出高度的下方是虚空。
        // Both placement types require solid footing or water below; outside build height it is void.
        if !world.is_inside_build_height(pos.y.saturating_sub(1))
            || !super::natural::spawn_placement_ok(world, kind, pos)
            || !super::natural::check_spawn_rules(world, kind, pos, world.sea_level())
        {
            continue;
        }
        callee.position =
            mc_bamboo_core::Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let bounds = callee.bounding_box();
        let mut player_near = false;
        world.for_each_player(&mut |p| {
            player_near |=
                p.alive && !p.spectator && p.position.distance_to_sqr(callee.position) < 49.
        });
        if player_near
            || (!me.removed && mob.health > 0. && me.bounding_box().intersects(bounds))
            || !super::natural::is_unobstructed_by_entities(world, bounds)
            || !super::natural::no_collision(world, bounds)
            || kind != MobType::Drowned && super::natural::contains_any_liquid(world, bounds)
        {
            continue;
        }
        callee.with_mob(|e, m| {
            super::zombified_piglin::before_set_target(e, m, false, Some(target));
            m.set_attack_target(valid.then_some(target));
        });
        super::spawn::finalize_spawn(world, kind, &mut callee, SpawnReason::Reinforcement);
        let uid = world
            .add_prepared_entity_with_reason(callee, crate::entity::hooks::SpawnReason::Summon);
        world.finish_jockeys(uid);
        const CALLER: &str = "minecraft:reinforcement_caller_charge";
        let previous = mob
            .attributes
            .instance(attribute::SPAWN_REINFORCEMENTS)
            .and_then(|a| a.modifier(CALLER))
            .map_or(0., |m| m.amount);
        replace_modifier(
            mob,
            attribute::SPAWN_REINFORCEMENTS,
            CALLER,
            previous - 0.05,
            Operation::AddValue,
        );
        world.with_entity_mut(uid, &mut |e| {
            e.with_mob(|_, m| {
                replace_modifier(
                    m,
                    attribute::SPAWN_REINFORCEMENTS,
                    "minecraft:reinforcement_callee_charge",
                    f64::from(-0.05_f32),
                    Operation::AddValue,
                )
            });
        });
        break;
    }
}

/// `Zombie.ZOMBIE_RANDOM_SPAWN_BONUS_ID`。
const ZOMBIE_RANDOM_SPAWN_BONUS: &str = "minecraft:zombie_random_spawn_bonus";

/// `Zombie.LEADER_ZOMBIE_BONUS_ID`。
const LEADER_ZOMBIE_BONUS: &str = "minecraft:leader_zombie_bonus";

/// `Zombie.ZombieGroupData`：同一组共享的幼年结果和能不能骑鸡。
///
/// `Zombie.ZombieGroupData`: the baby roll and jockey flag shared by one group.
#[derive(Debug, Clone, Copy)]
pub struct ZombieGroupData {
    pub is_baby: bool,
    pub can_spawn_jockey: bool,
}

/// `Zombie.finalizeSpawn`，尸壳再接 `Husk.finalizeSpawn` 的骆驼尸壳分支。
///
/// `Zombie.finalizeSpawn`; husks continue with the camel-husk branch of
/// `Husk.finalizeSpawn`.
pub(super) fn finalize_spawn(
    world: &mut World<'_>,
    kind: MobType,
    entity: &mut Entity,
    reason: SpawnReason,
    group: &mut Option<SpawnGroup>,
    region: Option<&dyn RandomSource>,
) {
    let difficulty = BlockView::difficulty(world);
    let special = special_multiplier(BlockView::effective_difficulty(
        world,
        entity.block_position(),
    ));
    // 和蜘蛛骑士一样：副本随机源取完数再写回，好让闭包里能 `&mut World` 排队。
    let local = crate::random::LegacyRandom::from_raw_seed(world.random().seed());
    let random = region.unwrap_or(&local);
    // 官方在这里读的是 `getBoundingBox()`（幼年尺寸），闭包里 `entity` 被借走，
    // 先按值拷出来。
    let (position, yaw) = (entity.position, entity.y_rot);
    entity.with_mob(|me, mob| {
        mob_finalize_spawn(mob, random);
        // `CONVERSION`（村民被咬成僵尸村民）不重抽捡物，也不发装备：两样都沿用转化前的。
        // `CONVERSION` (a villager bitten into a zombie villager) neither rerolls pickup nor
        // populates equipment; both keep what the conversion carried over.
        let converted = reason == SpawnReason::Conversion;
        if !converted {
            mob.can_pick_up_loot = random.next_float() < 0.55 * special;
        }
        let data = zombie_group(random, group);
        if data.is_baby {
            set_baby(me, mob);
            if data.can_spawn_jockey {
                roll_chicken_jockey(world, kind, position, yaw, random);
            }
        }
        set_can_break_doors(mob, random.next_float() < special * 0.1);
        if !converted {
            // 溺尸的 `populateDefaultEquipmentSlots` 不调用 `super`：没有盔甲，只有三叉戟 / 钓鱼竿。
            // Drowned override `populateDefaultEquipmentSlots` without `super`: no armour,
            // only the trident or fishing rod.
            if kind == MobType::Drowned {
                super::drowned::populate_equipment(mob, random);
            } else if kind == MobType::ZombifiedPiglin {
                // `ZombifiedPiglin.populateDefaultEquipmentSlots` 不调 `super`：只有金剑 / 金矛。
                // `ZombifiedPiglin.populateDefaultEquipmentSlots` skips `super`: just the
                // golden sword or spear.
                super::zombified_piglin::populate_equipment(mob, random);
            } else {
                skeleton::populate_armor(mob, random, difficulty, special);
                populate_weapon(mob, random, difficulty);
            }
            skeleton::enchant_spawn_equipment(world, mob, random, special);
        }
        if mob.equipment.get(EquipmentSlot::Head).is_empty() && world.level().is_halloween() {
            skeleton::equip_halloween_head(mob, random);
        }
        handle_attributes(mob, &mut me.random, special);
    });
    if region.is_none() {
        world.set_level_random_seed(local.seed());
    }
    if kind == MobType::Husk {
        husk_finalize_spawn(world, entity, reason, special, group);
    }
}

/// `DifficultyInstance.getSpecialMultiplier`。
/// `DifficultyInstance.getSpecialMultiplier`：2 以下 0，4 以上 1，中间线性。
///
/// `DifficultyInstance.getSpecialMultiplier`: zero below 2, one above 4, linear between.
pub(super) fn special_multiplier(effective: f32) -> f32 {
    if effective < 2.0 {
        0.0
    } else if effective > 4.0 {
        1.0
    } else {
        (effective - 2.0) / 2.0
    }
}

/// `groupData == null` 时新建 `ZombieGroupData(getSpawnAsBabyOdds(random), true)`；
/// 组里后面的个体沿用第一只的结果，不再取数。
///
/// A null group gets `ZombieGroupData(getSpawnAsBabyOdds(random), true)`; later members
/// of the group reuse it without drawing.
fn zombie_group(random: &dyn RandomSource, group: &mut Option<SpawnGroup>) -> ZombieGroupData {
    match group {
        Some(SpawnGroup::Zombie(data)) => return *data,
        Some(SpawnGroup::Husk { zombie, .. }) => return *zombie,
        _ => {}
    }
    let data = ZombieGroupData {
        is_baby: random.next_float() < 0.05,
        can_spawn_jockey: true,
    };
    *group = Some(SpawnGroup::Zombie(data));
    data
}

/// `Mob.finalizeSpawn`：跟随距离加 `triangle(0, 0.11485)`（没有时才加），再抽左撇子。
///
/// `Mob.finalizeSpawn`: a `triangle(0, 0.11485)` follow-range bonus when absent, then
/// left-handedness.
fn mob_finalize_spawn(mob: &mut Mob, random: &dyn RandomSource) {
    if let Some(range) = mob.attributes.instance(attribute::FOLLOW_RANGE)
        && range.modifier(RANDOM_SPAWN_BONUS).is_none()
    {
        range.modifiers.push(Modifier {
            id: RANDOM_SPAWN_BONUS.to_owned(),
            amount: random.triangle(0.0, 0.114_850_000_000_000_01),
            operation: Operation::AddMultipliedBase,
            permanent: true,
        });
    }
    mob.left_handed = random.next_float() < 0.05;
}

/// `Zombie.setBaby(true)`：元数据、尺寸、眼高和速度修饰符。
fn set_baby(me: &mut Entity, mob: &mut Mob) {
    mob.set_zombie_baby(true);
    let (width, height, _) = mob.mob_type.dimensions(true);
    me.dimensions = (width, height);
}

/// 鸡骑士的两次判定。第一支 `nextFloat() < 0.05` 时在僵尸碰撞盒外扩 (5,3,5) 里找
/// 没人骑的鸡，找到就让僵尸骑上第一只（`setChickenJockey(true)`）；否则第二支
/// 再 `nextFloat() < 0.05`，命中时排队生成一只 `Chicken(JOCKEY)` 并跑它的
/// `finalizeSpawn`。两次取数的顺序和官方一致。
///
/// The two chicken-jockey rolls: 5% to find a nearby unridden chicken in the
/// inflated (5,3,5) box and mount the first one; otherwise another 5% to queue a
/// fresh `Chicken(JOCKEY)` with its own `finalizeSpawn`. Draw order follows vanilla.
fn roll_chicken_jockey(
    world: &mut World<'_>,
    kind: MobType,
    position: mc_bamboo_core::Vec3,
    yaw: f32,
    random: &dyn RandomSource,
) {
    if f64::from(random.next_float()) < 0.05 {
        // 官方查的是 `getBoundingBox().inflate(5, 3, 5)`；幼年僵尸已经 `setBaby(true)`，
        // 用幼年的尺寸。
        let (width, height, _) = kind.dimensions(true);
        let box_ = Aabb::new(
            position.x - f64::from(width / 2.0),
            position.y,
            position.z - f64::from(width / 2.0),
            position.x + f64::from(width / 2.0),
            position.y + f64::from(height),
            position.z + f64::from(width / 2.0),
        )
        .inflate(5.0, 3.0, 5.0);
        if let Some(chicken) = world.nearby_unridden_chickens(box_).into_iter().next() {
            if world.level().entity_hooks().mask & crate::entity::hooks::SPAWN == 0 {
                world.mark_chicken_jockey(chicken);
            }
            world.set_existing_jockey_vehicle(chicken);
        }
    } else if f64::from(random.next_float()) < 0.05 {
        world.queue_jockey(super::spawn::JockeyRequest {
            kind: MobType::Chicken,
            position,
            yaw,
            rider_is_vehicle: true,
            reason: None,
            persistent: false,
        });
    }
}

/// `Zombie.setCanBreakDoors`：地面寻路才生效；值变了才改寻路和目标。
///
/// `Zombie.setCanBreakDoors`: only for ground navigation, and only on a change.
pub(super) fn set_can_break_doors(mob: &mut Mob, can_break_doors: bool) {
    if mob.can_break_doors == can_break_doors {
        return;
    }
    mob.can_break_doors = can_break_doors;
    mob.navigation.flags.can_open_doors = can_break_doors;
    if can_break_doors {
        mob.goals.insert_break_door();
    }
}

/// `Zombie.populateDefaultEquipmentSlots` 在盔甲之后的武器：困难 5%，其余 1%。
///
/// The weapon roll of `Zombie.populateDefaultEquipmentSlots`: 5% on hard, 1% otherwise.
fn populate_weapon(mob: &mut Mob, random: &dyn RandomSource, difficulty: i32) {
    let chance = if difficulty == 3 { 0.05 } else { 0.01 };
    if random.next_float() >= chance {
        return;
    }
    let item = match random.next_int(6) {
        0 => items::IRON_SWORD,
        1 => items::IRON_SPEAR,
        _ => items::IRON_SHOVEL,
    };
    mob.equipment
        .set(EquipmentSlot::MainHand, ItemStack::new(item, 1));
}

/// `Zombie.handleAttributes`：增援概率、击退抗性、跟随距离和领袖僵尸，取实体随机源。
///
/// `Zombie.handleAttributes`: reinforcement chance, knockback resistance, follow range
/// and the leader bonus, all from the entity's own random.
pub(super) fn handle_attributes(mob: &mut Mob, random: &mut JavaRandom, special: f32) {
    // `randomizeReinforcementsChance`：僵尸猪灵覆写成直接设 0，不取随机数。
    // `randomizeReinforcementsChance`: zombified piglins set 0 without a draw.
    if let Some(chance) = mob.attributes.instance(attribute::SPAWN_REINFORCEMENTS) {
        chance.base = if mob.mob_type == MobType::ZombifiedPiglin {
            0.0
        } else {
            random.next_double() * f64::from(0.1_f32)
        };
    }
    let knockback = random.next_double() * f64::from(0.05_f32);
    replace_modifier(
        mob,
        attribute::KNOCKBACK_RESISTANCE,
        RANDOM_SPAWN_BONUS,
        knockback,
        Operation::AddValue,
    );
    let follow = random.next_double() * 1.5 * f64::from(special);
    if follow > 1.0 {
        replace_modifier(
            mob,
            attribute::FOLLOW_RANGE,
            ZOMBIE_RANDOM_SPAWN_BONUS,
            follow,
            Operation::AddMultipliedTotal,
        );
    }
    if random.next_float() < special * 0.05 {
        let reinforcement = random.next_double() * 0.25 + 0.5;
        replace_modifier(
            mob,
            attribute::SPAWN_REINFORCEMENTS,
            LEADER_ZOMBIE_BONUS,
            reinforcement,
            Operation::AddValue,
        );
        let health = random.next_double() * 3.0 + 1.0;
        replace_modifier(
            mob,
            attribute::MAX_HEALTH,
            LEADER_ZOMBIE_BONUS,
            health,
            Operation::AddMultipliedTotal,
        );
        mob.health = mob.attributes.value(attribute::MAX_HEALTH) as f32;
        set_can_break_doors(mob, true);
    }
}

/// `AttributeInstance.addOrReplacePermanentModifier`。
fn replace_modifier(mob: &mut Mob, id: i32, name: &str, amount: f64, operation: Operation) {
    let Some(instance) = mob.attributes.instance(id) else {
        return;
    };
    instance.remove_modifier(name);
    instance.modifiers.push(Modifier {
        id: name.to_owned(),
        amount,
        operation,
        permanent: true,
    });
}

/// `Husk.finalizeSpawn`：僵尸那一套之后再抽一次捡物，把组数据换成
/// `HuskGroupData`（非自然生成时 `triedToSpawnCamelHusk` 直接为真）。只有自然生成、
/// 这一组还没试过、且骆驼尸壳的生成盒没有碰撞时，才取 `nextFloat() < 0.1`；
/// 命中后给尸壳一把铁矛，并排队生成尸壳骆驼 + 焦骸两名乘客。
///
/// `Husk.finalizeSpawn`: after the zombie part, roll loot pickup again and wrap
/// the group data in `HuskGroupData` (non-natural spawns mark the try as done).
/// Only a natural spawn in a group that has not tried yet, with a clear camel-husk
/// spawn box, draws `nextFloat() < 0.1`. A hit grants the husk an iron spear and
/// queues the camel husk and parched passengers.
fn husk_finalize_spawn(
    world: &mut World<'_>,
    entity: &mut Entity,
    reason: SpawnReason,
    special: f32,
    group: &mut Option<SpawnGroup>,
) {
    if reason != SpawnReason::Conversion {
        let can_pick_up_loot = world.random().next_float() < 0.55 * special;
        entity.with_mob(|_, mob| mob.can_pick_up_loot = can_pick_up_loot);
    }
    // 官方对**每个非空**组数据都新建一份 `HuskGroupData`（连已经是
    // `HuskGroupData` 的也再包一层），所以同一组里第二只尸壳会再试一次。
    // `triedToSpawnCamelHusk` 按生成理由重新初始化（非自然生成直接为真）。
    //
    // Vanilla wraps *every* non-null group in a fresh `HuskGroupData` (even an
    // existing one), so the second husk of a group tries again; the flag is
    // reinitialized from the spawn reason.
    let tried = match group {
        Some(SpawnGroup::Zombie(data)) | Some(SpawnGroup::Husk { zombie: data, .. }) => {
            let data = *data;
            let tried = reason != SpawnReason::Natural;
            *group = Some(SpawnGroup::Husk {
                zombie: data,
                tried_to_spawn_camel_husk: tried,
            });
            tried
        }
        _ => reason != SpawnReason::Natural,
    };
    if reason != SpawnReason::Natural || tried {
        return;
    }
    let area = camel_husk_spawn_box(entity.block_position());
    if !super::natural::no_collision(world, area) {
        return;
    }
    // `triedToSpawnCamelHusk = true` 在概率判定之前，和官方字节码一致。
    if let Some(SpawnGroup::Husk {
        tried_to_spawn_camel_husk,
        ..
    }) = group
    {
        *tried_to_spawn_camel_husk = true;
    }
    if world.random().next_float() < 0.1 {
        entity.with_mob(|_, mob| {
            mob.equipment.set(
                EquipmentSlot::MainHand,
                ItemStack::new(items::IRON_SPEAR, 1),
            );
        });
        // 生成入口 `finish_jockeys` 在根实体进表后按官方顺序构造坐骑和骑手。
        world.queue_husk_jockey();
    }
}

/// `EntityTypes.CAMEL_HUSK.getSpawnAABB(x + 0.5, y, z + 0.5)`。
fn camel_husk_spawn_box(pos: BlockPos) -> Aabb {
    let facts = &mc_bamboo_data::entity_types::FACTS[entity_type::CAMEL_HUSK as usize];
    let half = f64::from(facts.width / 2.0);
    let x = f64::from(pos.x) + 0.5;
    let z = f64::from(pos.z) + 0.5;
    let y = f64::from(pos.y);
    Aabb::new(
        x - half,
        y,
        z - half,
        x + half,
        y + f64::from(facts.height),
        z + half,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reinforcement_offsets_wrap_at_integer_limits() {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::ticks::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        for limit in [i32::MIN, i32::MAX] {
            let at = f64::from(limit);
            let mut entity = Entity::zombie(mc_bamboo_core::Vec3::new(at, at, at));
            entity.with_mob(|me, mob| reinforce(me, mob, &mut world, 1, true));
        }
        assert!(world.live_entities().is_empty());
    }

    /// `Zombie.finalizeSpawn` / `Husk.finalizeSpawn` 在 `CONVERSION` 时跳过捡物重抽和装备：
    /// 被咬的村民变成的僵尸村民、溺水变的尸壳留着原来的 `canPickUpLoot`，别的理由照常重抽
    /// （测试世界的特殊倍率是 0，抽完必为假）。
    ///
    /// `Zombie.finalizeSpawn` / `Husk.finalizeSpawn` skip the pickup reroll and equipment on
    /// `CONVERSION`: the converted mob keeps its `canPickUpLoot`, while other reasons reroll
    /// it (false with the test world's zero special multiplier).
    #[test]
    fn conversion_keeps_the_pickup_flag() {
        for kind in [MobType::ZombieVillager, MobType::Husk] {
            for (reason, kept) in [
                (SpawnReason::Conversion, true),
                (SpawnReason::Command, false),
            ] {
                let mut level = crate::testing::TestLevel::new();
                let mut ticks = crate::ticks::BlockTicks::default();
                let mut world = World::new(&mut level, &mut ticks);
                let mut entity =
                    Entity::by_mob_type(kind, mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5));
                entity.with_mob(|_, mob| mob.can_pick_up_loot = true);
                let mut group = None;
                finalize_spawn(&mut world, kind, &mut entity, reason, &mut group, None);
                assert_eq!(
                    entity.kind.mob().map(|mob| mob.can_pick_up_loot),
                    Some(kept),
                    "{kind:?} {reason:?}"
                );
            }
        }
    }
}
