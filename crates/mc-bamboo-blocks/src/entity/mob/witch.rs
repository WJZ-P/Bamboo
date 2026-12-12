//! 女巫：官方 `Raider` → `Witch`。Bamboo 没有袭击系统，所以 `Raider` 的四个目标和
//! 「治疗袭击者」目标只保留注册顺序和官方那一次 `nextBoolean` 取数。
//!
//! 自己的行为：主手拿药水喝（水下呼吸 / 抗火 / 治疗 / 速度），喝的时候移速 -0.25；
//! 每 60 刻朝目标扔一瓶喷溅药水（伤害 / 缓慢 / 中毒 / 虚弱）；魔法和荆棘伤害只吃 15%。
//!
//! Witch: vanilla `Raider` → `Witch`. Bamboo has no raids, so the four `Raider` goals and
//! the heal-raiders goal only keep their registration order and vanilla's `nextBoolean`
//! draw. Its own behaviour: drink a potion (water breathing, fire resistance, healing,
//! swiftness) with a -0.25 speed modifier while drinking; throw a splash potion at the
//! target every 60 ticks; magic and thorns damage is cut to 15%.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::{
    registries::{attribute, mob_effect, potion},
    tags::fluid_tags,
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob,
    attributes::Attributes,
    goals::{Goal, GoalSelector, TargetType},
    living,
    navigation::Navigation,
};
use crate::entity::{Entity, ctx::EntityCtx};

/// `Witch.SPEED_MODIFIER_DRINKING_ID`：喝药时移速 -0.25。
///
/// `Witch.SPEED_MODIFIER_DRINKING_ID`: movement speed -0.25 while drinking.
const DRINKING_SPEED: &str = "minecraft:drinking";

/// 一瓶药水的使用时长（`Items.POTION` 的 `useDuration`）。
///
/// The use duration of a potion.
const POTION_USE_DURATION: i32 = 32;

/// 女巫自己的状态：`usingTime`。喝不喝药另有一个同步布尔。
///
/// The witch's own state: `usingTime`. Whether it is drinking is a separate synced boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WitchState {
    pub using_time: i32,
    /// `NearestAttackableWitchTargetGoal.canAttack` 取反：治疗袭击者的冷却还没过完时为真，
    /// 这期间不找玩家当目标。每刻在 `aiStep` 开头按冷却重算，不存档。
    ///
    /// The negation of `NearestAttackableWitchTargetGoal.canAttack`: true while the heal
    /// cooldown runs, when players are not targeted. Recomputed at the start of every
    /// `aiStep` and never saved.
    pub players_blocked: bool,
}

/// `Witch.createAttributes()`：`Monster` 的缺省加 26 血、0.25 移速。
///
/// `Witch.createAttributes()`: the monster defaults plus 26 health and 0.25 speed.
pub(super) fn attributes() -> Attributes {
    use mc_bamboo_data::registries::attribute_defaults as defaults;
    let mut table = Attributes::skeleton();
    table.set_base(attribute::MAX_HEALTH, 26.0);
    table.set_base(attribute::MOVEMENT_SPEED, 0.25);
    // `Mob.createMobAttributes` 的跟随距离是 16；`attribute_defaults` 里的 32 是属性自己的
    // 缺省值，不是生物注册的值。
    //
    // `Mob.createMobAttributes` registers a follow range of 16; the 32 in
    // `attribute_defaults` is the attribute's own default, not the mob's.
    table.set_base(attribute::FOLLOW_RANGE, 16.0);
    table.set_base(attribute::ATTACK_DAMAGE, defaults::ATTACK_DAMAGE);
    table
}

/// 只有自然生成的女巫不能加入袭击。
/// Only naturally spawned witches cannot join a raid.
pub(super) fn finalize_spawn(
    entity: &mut Entity,
    random: &dyn crate::random::RandomSource,
    reason: super::spawn::SpawnReason,
) {
    entity.with_mob(|_, mob| {
        mob.raider.can_join_raid = reason != super::spawn::SpawnReason::Natural;
        super::raider::finalize_patrol(mob, random, reason, false);
        super::spawn::finalize_mob(random, mob);
    });
}

/// `Witch.registerGoals`：父类链先注册 `PatrollingMonster` 的巡逻目标和 `Raider` 的四个
/// 袭击目标，然后是漂浮、远程、闲逛、看玩家、随便看看。女巫自己不会开始巡逻，
/// 但巡逻队长会给 16 格内的 `PatrollingMonster` 设巡逻目标。
///
/// `Witch.registerGoals`: the superclass chain first registers the `PatrollingMonster`
/// patrol goal and the four `Raider` raid goals, then float, ranged, stroll, look at
/// player and random look. A witch never starts a patrol itself, but a patrol leader
/// hands its target to every `PatrollingMonster` within 16 blocks.
pub(super) fn goals(navigation: &mut Navigation) -> GoalSelector {
    let mut goals = vec![(4, Goal::Raider(super::raider::RaiderGoal::patrol()))];
    goals.extend(super::raider::raider_goals(
        super::raider::RaiderGoal::raid_goals(),
    ));
    goals.extend([
        (1, Goal::Float),
        (
            2,
            Goal::WitchRangedAttack {
                target: None,
                attack_time: -1,
                see_time: 0,
            },
        ),
        (
            2,
            Goal::Stroll {
                speed: 1.0,
                interval: 120,
                probability: 0.001,
                wanted: Vec3::default(),
                force_trigger: false,
            },
        ),
        (
            3,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
        (
            3,
            Goal::RandomLookAround {
                rel_x: 0.0,
                rel_z: 0.0,
                look_time: 0,
            },
        ),
    ]);
    navigation.flags.can_float = true;
    GoalSelector::from_ordered_pairs(goals)
}

/// `Witch.registerGoals` 的 `targetSelector`：受伤反击、治疗袭击者
/// （`NearestHealableRaiderTargetGoal`）、打玩家（`NearestAttackableWitchTargetGoal`）。
///
/// The `targetSelector` of `Witch.registerGoals`: hurt by, heal raiders
/// (`NearestHealableRaiderTargetGoal`) and attack players
/// (`NearestAttackableWitchTargetGoal`).
pub(super) fn targets() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (
            1,
            Goal::HurtByTarget {
                timestamp: -1,
                unseen_ticks: 0,
            },
        ),
        (
            2,
            Goal::WitchHealRaiders {
                cooldown: 0,
                found: None,
                unseen_ticks: 0,
            },
        ),
        (
            3,
            Goal::NearestAttackableTarget {
                kind: TargetType::Player,
                interval: super::goals::reduced_tick_delay(10),
                unseen_ticks: 0,
                found: None,
                must_see: true,
                light_gate: false,
            },
        ),
    ])
}

/// `Witch.aiStep` 里 `super.aiStep()` 之前的那一段：治疗袭击者的冷却、喝药、偶尔冒烟。
///
/// The part of `Witch.aiStep` before `super.aiStep()`: the heal cooldown, drinking and the
/// occasional smoke event.
pub(super) fn ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if !living::is_alive(me, mob) {
        return;
    }
    // `healRaidersGoal.decrementCooldown()`，然后 `attackPlayersGoal.setCanAttack(
    // getCooldown() <= 0)`：治疗过袭击者以后的 100 刻里不找玩家。没有袭击时冷却从 0
    // 开始一直减，攻击玩家始终可用。
    // `healRaidersGoal.decrementCooldown()`, then `attackPlayersGoal.setCanAttack(
    // getCooldown() <= 0)`: no player targets for 100 ticks after healing a raider.
    if let Some(Goal::WitchHealRaiders { cooldown, .. }) = mob
        .target_goals
        .goals
        .iter_mut()
        .find(|wrapped| matches!(wrapped.goal, Goal::WitchHealRaiders { .. }))
        .map(|wrapped| &mut wrapped.goal)
    {
        *cooldown -= 1;
        mob.witch.players_blocked = *cooldown > 0;
    }
    if mob.witch_drinking {
        drink_tick(me, mob, ctx);
    } else if let Some(potion) = choose_potion(me, mob, ctx) {
        start_drinking(me, mob, ctx, potion);
    }
    if me.random.next_float() < 7.5e-4 {
        mob.events.push(super::MobEvent::EntityEvent { event: 15 });
    }
}

/// `Witch.aiStep` 的喝药分支：`usingTime--`，到点把主手的药水效果吃下去、清空主手、
/// 记一次喝水游戏事件、去掉减速。
///
/// The drinking branch of `Witch.aiStep`: tick `usingTime` down, then apply the potion's
/// effects, clear the hand, record the drink game event and drop the speed modifier.
fn drink_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let old = mob.witch.using_time;
    mob.witch.using_time = old - 1;
    if old > 0 {
        return;
    }
    mob.witch_drinking = false;
    let stack = mob.equipment.get(EquipmentSlot::MainHand).clone();
    mob.equipment
        .set(EquipmentSlot::MainHand, ItemStack::empty());
    if !stack.is_empty() {
        own_event(me, ctx, crate::game_event::GameEvent::Unequip, true);
    }
    if stack.item == mc_bamboo_data::items::POTION {
        for effect in crate::entity::arrow::potion_effect_instances(&stack) {
            living::add_effect(mob, effect);
        }
    }
    // `gameEvent(GameEvent.DRINK)`：效果之后、去掉减速之前，来源是自己。
    // `gameEvent(GameEvent.DRINK)` from this witch, after the effects and before the speed
    // modifier goes.
    own_event(me, ctx, crate::game_event::GameEvent::Drink, false);
    if let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) {
        speed.remove_modifier(DRINKING_SPEED);
    }
}

/// `Witch.aiStep` 选药的四支：水下呼吸、抗火、治疗、速度。四次 `nextFloat` 按短路顺序取。
///
/// The four potion choices of `Witch.aiStep`, with the `nextFloat` draws in short-circuit
/// order.
fn choose_potion(me: &mut Entity, mob: &Mob, ctx: &dyn EntityCtx) -> Option<i32> {
    let eye_water = living::eye_in_fluid(mob, fluid_tags::WATER);
    if me.random.next_float() < 0.15 && eye_water && !mob.effects.has(mob_effect::WATER_BREATHING) {
        return Some(potion::WATER_BREATHING);
    }
    let fire_damage = living::last_damage_source(mob, ctx.blocks().game_time())
        .is_some_and(|source| source.kind.is_fire());
    if me.random.next_float() < 0.15
        && (me.remaining_fire_ticks > 0 || fire_damage)
        && !mob.effects.has(mob_effect::FIRE_RESISTANCE)
    {
        return Some(potion::FIRE_RESISTANCE);
    }
    if me.random.next_float() < 0.05
        && mob.health < mob.attributes.value(attribute::MAX_HEALTH) as f32
    {
        return Some(potion::HEALING);
    }
    let far_target = super::goals::current_combat_target(me, mob, ctx)
        .is_some_and(|target| me.position.distance_to_sqr(target.position) > 121.0);
    if me.random.next_float() < 0.5 && far_target && !mob.effects.has(mob_effect::SPEED) {
        return Some(potion::SWIFTNESS);
    }
    None
}

/// `Witch.aiStep` 拿到药水之后：放进主手、设 `usingTime`、同步喝药标志、放喝药音效
/// （音高取数一次）、加 -0.25 移速。
///
/// After `Witch.aiStep` picks a potion: put it in the main hand, set `usingTime`, sync the
/// drinking flag, play the drink sound (one pitch draw) and add the -0.25 speed modifier.
fn start_drinking(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, potion: i32) {
    let stack = potion_stack(mc_bamboo_data::items::POTION, potion);
    if !mob
        .equipment
        .get(EquipmentSlot::MainHand)
        .is_same_item_same_components(&stack)
    {
        // 药水没有 `equippable`，`onEquipItem` 发的是 `UNEQUIP`。
        // A potion has no `equippable`, so `onEquipItem` emits `UNEQUIP`.
        own_event(me, ctx, crate::game_event::GameEvent::Unequip, true);
    }
    mob.equipment.set(EquipmentSlot::MainHand, stack);
    mob.witch.using_time = POTION_USE_DURATION;
    mob.witch_drinking = true;
    if !mob.silent {
        let first = me.random.next_float();
        let pitch = 0.8 + first * 0.4;
        living::play_sound(me, mob, "minecraft:entity.witch.drink", 1.0, pitch);
    }
    if let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) {
        speed.remove_modifier(DRINKING_SPEED);
        speed.modifiers.push(super::attributes::Modifier {
            id: DRINKING_SPEED.to_owned(),
            amount: -0.25,
            operation: super::attributes::Operation::AddValue,
            permanent: false,
        });
    }
}

/// `this.gameEvent(event)`：来源是自己、在自己的位置。`equip` 为真时是 `setItemSlot` 里
/// `onEquipItem` 发的那一个，首刻不发。
///
/// `this.gameEvent(event)` from this witch at its position. With `equip` it is the one
/// `onEquipItem` emits inside `setItemSlot`, skipped on the first tick.
fn own_event(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    event: crate::game_event::GameEvent,
    equip: bool,
) {
    if equip && me.first_tick {
        return;
    }
    living::own_game_event(me, ctx, event);
}

/// `PotionContents.createItemStack(Items.POTION, potion)`。
///
/// `PotionContents.createItemStack(Items.POTION, potion)`.
pub(super) fn potion_stack(item: i32, potion: i32) -> ItemStack {
    let mut stack = ItemStack::new(item, 1);
    crate::item_exchange::set_component(
        &mut stack,
        mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
        mc_bamboo_protocol::components::ComponentValue::PotionContents {
            potion: Some(potion),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        },
    );
    stack
}

/// `Witch.performRangedAttack`：按目标的位移提前量算方向，选药水，扔出去，再放投掷音效。
///
/// `Witch.performRangedAttack`: lead the target, pick a potion, throw it and play the
/// throw sound.
pub(super) fn perform_ranged_attack(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    target: super::goals::CombatTarget,
    _power: f32,
) {
    if mob.witch_drinking {
        return;
    }
    let xd = target.position.x + target.delta.x - me.position.x;
    let yd = target.eye_y() - f64::from(1.1_f32) - me.position.y;
    let zd = target.position.z + target.delta.z - me.position.z;
    let dist = (xd * xd + zd * zd).sqrt();
    let potion = choose_throw_potion(me, mob, target, dist);
    let speed = if dist <= 2.0 { 0.45 } else { 0.75 };
    let stack = potion_stack(mc_bamboo_data::items::SPLASH_POTION, potion);
    let shot = crate::entity::splash_potion::SplashShot {
        owner: Some(me.id),
        owner_uuid: Some(me.uuid),
        item: stack,
        direction: Vec3::new(xd, yd + dist * 0.2, zd),
        power: speed,
        uncertainty: 8.0,
        position: Vec3::new(
            me.position.x,
            living::eye_y(me, mob) - f64::from(0.1_f32),
            me.position.z,
        ),
        source_movement: None,
    };
    ctx.emit(
        crate::entity::ctx::Command::ThrowSplashPotion {
            shot: Box::new(shot),
        },
        me,
    );
    if !mob.silent {
        let first = me.random.next_float();
        let pitch = 0.8 + first * 0.4;
        living::play_sound(me, mob, "minecraft:entity.witch.throw", 1.0, pitch);
    }
}

/// `Witch.performRangedAttack` 选药：袭击者按血量给治疗 / 再生并清目标；
/// 8 格外且无缓慢给缓慢；血量 >= 8 且无中毒给剧毒；3 格内、无虚弱且 25% 概率给虚弱；
/// 其余给瞬间伤害。短路顺序和官方一致，只有进了虚弱一支才会取 `nextFloat`。
///
/// The potion choice of `Witch.performRangedAttack`: raiders receive healing or regeneration
/// and clear the target; otherwise slowness at >= 8 blocks if absent, poison at >= 8 health
/// if absent, weakness within 3 blocks at 25% if absent, and harming otherwise. Short-circuit
/// order matches vanilla so `nextFloat` is drawn only on the weakness branch.
fn choose_throw_potion(
    me: &mut Entity,
    mob: &mut Mob,
    target: super::goals::CombatTarget,
    dist: f64,
) -> i32 {
    if target.is_raider {
        mob.set_attack_target(None);
        if target.health <= 4.0 {
            return potion::HEALING;
        }
        return potion::REGENERATION;
    }
    if dist >= 8.0 && !target.effects.slowness {
        return potion::SLOWNESS;
    }
    if target.health >= 8.0 && !target.effects.poison {
        return potion::POISON;
    }
    if dist <= 3.0 && !target.effects.weakness && me.random.next_float() < 0.25 {
        return potion::WEAKNESS;
    }
    potion::HARMING
}

/// `Witch.getDamageAfterMagicAbsorb`：自己打自己为 0，`#witch_resistant_to`（魔法、
/// 间接魔法、音波、荆棘）乘 0.15。
///
/// `Witch.getDamageAfterMagicAbsorb`: self-inflicted damage is zero and
/// `#witch_resistant_to` (magic, indirect magic, sonic boom, thorns) is multiplied by 0.15.
pub(super) fn damage_after_magic_absorb(
    source: super::DamageSource,
    damage: f32,
    victim: i32,
) -> f32 {
    let mut damage = damage;
    if source.attacker == Some(victim) {
        damage = 0.0;
    }
    if source.kind.witch_resistant_to() {
        damage *= 0.15;
    }
    damage
}

#[cfg(test)]
mod tests {
    use super::super::MobType;
    use super::*;

    /// 属性是 `Monster` 的缺省加 26 血、0.25 移速。
    ///
    /// The monster defaults plus 26 health and 0.25 speed.
    #[test]
    fn attributes_follow_vanilla() {
        let table = attributes();
        assert_eq!(table.value(attribute::MAX_HEALTH), 26.0);
        assert_eq!(table.base(attribute::MOVEMENT_SPEED), 0.25);
        assert_eq!(table.base(attribute::FOLLOW_RANGE), 16.0);
        assert_eq!(table.value(attribute::ATTACK_DAMAGE), 2.0);
    }

    /// `aiStep` 先减治疗冷却，再按 `getCooldown() <= 0` 设找玩家目标的 `canAttack`。
    ///
    /// `aiStep` decrements the heal cooldown, then sets the player goal's `canAttack` to
    /// `getCooldown() <= 0`.
    #[test]
    fn ai_step_blocks_players_while_the_heal_cooldown_runs() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(MobType::Witch, Vec3::new(0.5, 64.0, 0.5));
        me.with_mob(|me, mob| {
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            match &mut mob.target_goals.goals[1].goal {
                Goal::WitchHealRaiders { cooldown, .. } => *cooldown = 2,
                other => panic!("unexpected {other:?}"),
            }
            ai_step(me, mob, &mut ctx);
            assert!(mob.witch.players_blocked, "cooldown 1 still blocks");
            ai_step(me, mob, &mut ctx);
            assert!(
                !mob.witch.players_blocked,
                "cooldown 0 lets players through"
            );
        })
        .expect("a witch is a mob");
    }

    /// 目标和目标列表按官方顺序注册。
    ///
    /// Goals and targets keep the vanilla order.
    #[test]
    fn goals_and_targets_follow_vanilla() {
        let mob = Mob::new(MobType::Witch);
        let names: Vec<(i32, &str)> = mob
            .goals
            .goals
            .iter()
            .map(|wrapped| (wrapped.priority, wrapped.goal.name()))
            .collect();
        assert_eq!(
            names,
            vec![
                (4, "LongDistancePatrolGoal"),
                (1, "ObtainRaidLeaderBannerGoal"),
                (3, "PathfindToRaidGoal"),
                (4, "RaiderMoveThroughVillageGoal"),
                (5, "RaiderCelebration"),
                (1, "FloatGoal"),
                (2, "RangedAttackGoal"),
                (2, "WaterAvoidingRandomStrollGoal"),
                (3, "LookAtPlayerGoal"),
                (3, "RandomLookAroundGoal"),
            ]
        );
        assert_eq!(mob.target_goals.goals.len(), 3);
    }
}
