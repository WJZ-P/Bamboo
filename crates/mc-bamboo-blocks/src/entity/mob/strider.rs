//! 炽足兽（`Strider`）：岩浆上行走、离开岩浆发抖、找岩浆的目标、骑乘手感和生成骑手。
//!
//! 岩浆面的碰撞在 [`crate::shape::EntityContext::lava_floor`]，在岩浆里按空中走在
//! `living::travel`，摔落、步长和脚步声在 `motion`；这里放炽足兽自己的规则。
//!
//! The strider: walking on lava, shivering off it, the go-to-lava goal, riding and the
//! spawn-time jockeys. The lava floor collision lives in
//! [`crate::shape::EntityContext::lava_floor`], travelling-as-in-air in `living::travel`,
//! fall, step distance and step sounds in `motion`; the strider's own rules live here.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{
    PathType, blocks,
    registries::attribute,
    tags::{block_tags, fluid_tags},
};
use mc_bamboo_protocol::packet::play::EquipmentSlot;

use super::{
    Mob, MobType,
    attributes::{Attributes, Modifier, Operation},
    cat::MoveToBlock,
    goals::{Flag, Goal, GoalSelector, PLAIN_STROLL, WrappedGoal, reduced_tick_delay},
    living,
    navigation::Navigation,
    path::Malus,
    spawn::{AgeableGroupData, SpawnGroup, finalize_ageable},
};
use crate::{
    entity::{
        Entity, KindPublic,
        ctx::{BlockView, EntityCtx},
    },
    state::{BlockState, FluidState},
};

/// `Strider.SUFFOCATING_MODIFIER_ID`。
pub const SUFFOCATING_MODIFIER: &str = "minecraft:suffocating";
/// `Strider.SUFFOCATING_MODIFIER` 的数值（`ADD_MULTIPLIED_BASE`）。
///
/// The amount of `Strider.SUFFOCATING_MODIFIER` (`ADD_MULTIPLIED_BASE`).
pub const SUFFOCATING_AMOUNT: f64 = -0.3400000035762787;
/// `Strider.STEERING_MODIFIER` / `SUFFOCATE_STEERING_MODIFIER`。
const STEERING_MODIFIER: f32 = 0.55;
const SUFFOCATE_STEERING_MODIFIER: f32 = 0.35;

/// 成年和幼年的（宽，高，眼高）。成年取 `EntityTypes.STRIDER`（`sized(0.9, 1.7)`，
/// 缺省眼高）；幼年是 `BABY_DIMENSIONS = scalable(0.45, 0.85).withEyeHeight(0.4375)`。
///
/// (width, height, eye height). Adults use `EntityTypes.STRIDER` (`sized(0.9, 1.7)`,
/// default eye height); babies use `BABY_DIMENSIONS`.
pub(super) const fn dimensions(baby: bool) -> (f32, f32, f32) {
    if baby {
        (0.45, 0.85, 0.4375)
    } else {
        let facts = &mc_bamboo_data::entity_types::FACTS
            [mc_bamboo_data::registries::entity_type::STRIDER as usize];
        (facts.width, facts.height, facts.eye_height)
    }
}

/// 乘客挂点的 y：成年是 `EntityTypes.STRIDER` 的缺省 `(0, height, 0)`，幼年是
/// `BABY_DIMENSIONS` 的 `attach(PASSENGER, 0, 0.65625, 0)`。服务端不加客户端的颠簸。
///
/// The passenger attachment y: the default `(0, height, 0)` for adults and
/// `attach(PASSENGER, 0, 0.65625, 0)` for babies. The server adds no client-side bob.
pub const fn passenger_attachment_y(baby: bool) -> f64 {
    if baby { 0.65625 } else { 1.7f32 as f64 }
}

/// `Strider.createAttributes`：`Animal.createAnimalAttributes()` 加移速 `0.175F`，生命缺省 20。
///
/// `Strider.createAttributes`: `Animal.createAnimalAttributes()` plus a `0.175F` speed.
pub(super) fn attributes() -> Attributes {
    let mut attributes = Attributes::cow();
    attributes.set_base(
        attribute::MAX_HEALTH,
        mc_bamboo_data::registries::attribute_defaults::MAX_HEALTH,
    );
    attributes.set_base(attribute::MOVEMENT_SPEED, f64::from(0.175_f32));
    attributes
}

/// `Strider` 构造函数在 `Animal` 的两项之上改的四项寻路代价：水 -1，岩浆、
/// 邻近火焰和火焰都是 0。
///
/// The four maluses the `Strider` constructor sets over the `Animal` pair: water -1,
/// lava, fire-in-neighbour and fire all 0.
pub(super) fn malus() -> Malus {
    let mut malus = Malus::animal();
    malus.set(PathType::Water, -1.0);
    malus.set(PathType::Lava, 0.0);
    malus.set(PathType::FireInNeighbor, 0.0);
    malus.set(PathType::Fire, 0.0);
    malus
}

/// `Strider.registerGoals`。
///
/// `Strider.registerGoals`. The constructor's path maluses are set in `Mob::new`.
pub(super) fn goals(navigation: &mut Navigation) -> GoalSelector {
    // `createNavigation` 是 `StriderPathNavigation`：`WalkNodeEvaluator` 和地面导航一样，
    // 只有 `isStableDestination` 多认岩浆。没有 `FloatGoal`，`canFloat` 保持缺省。
    // `createNavigation` is a `StriderPathNavigation`: the same `WalkNodeEvaluator` as
    // ground navigation, with lava also a stable destination. No `FloatGoal`, so
    // `canFloat` keeps its default.
    navigation.lava_stable = true;
    let goals = vec![
        (
            1,
            Goal::Panic {
                speed: 1.65,
                target: Vec3::default(),
            },
        ),
        (
            2,
            Goal::Breed {
                speed: 1.0,
                partner: None,
                love_time: 0,
            },
        ),
        (
            3,
            Goal::Tempt {
                speed: 1.4,
                steering_item: false,
                player: None,
                calm_down: 0,
                scare: None,
            },
        ),
        (
            4,
            Goal::Strider(StriderGoal::GoToLava(MoveToBlock::new(1.0, 8, 2, 0))),
        ),
        (
            5,
            Goal::FollowParent {
                speed: 1.0,
                parent: None,
                time_to_recalc_path: 0,
            },
        ),
        (
            7,
            Goal::Stroll {
                speed: 1.0,
                interval: 60,
                probability: PLAIN_STROLL,
                wanted: Vec3::default(),
                force_trigger: false,
            },
        ),
        (
            8,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
        (
            8,
            Goal::RandomLookAround {
                rel_x: 0.0,
                rel_z: 0.0,
                look_time: 0,
            },
        ),
        (
            9,
            Goal::LookAtMob {
                kind: Some(MobType::Strider),
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
    ];
    let mut selector = GoalSelector::default();
    selector.goals = goals
        .into_iter()
        .map(|(priority, goal)| WrappedGoal {
            priority,
            running: false,
            goal,
        })
        .collect();
    selector
}

/// `Strider.getWalkTargetValue`：这一格的流体是岩浆给 10；自己在岩浆里给负无穷；否则 0。
/// `isInLava` 的 `firstTick` 只在第一刻 `baseTick` 之前为真，走动目标在那之后才算。
///
/// `Strider.getWalkTargetValue`: 10 for a lava cell, negative infinity while in lava,
/// 0 otherwise. `isInLava`'s `firstTick` is only true before the first `baseTick`, and
/// walk targets are evaluated after it.
pub(super) fn walk_target_value(mob: &Mob, view: &dyn BlockView, pos: BlockPos) -> f32 {
    if view.fluid_state(pos).is_lava() {
        10.0
    } else if living::fluid_height(mob, fluid_tags::LAVA) > 0.0 {
        f32::NEG_INFINITY
    } else {
        0.0
    }
}

/// `StriderGoToLavaGoal.isValidTarget`：这一格是岩浆方块，上一格陆地可通行。
///
/// `StriderGoToLavaGoal.isValidTarget`: a lava block with a land-pathfindable cell above.
fn is_valid_lava_target(view: &dyn BlockView, pos: BlockPos) -> bool {
    view.block_state(pos).is(blocks::LAVA) && view.block_state(pos.above()).is_pathfindable_land()
}

/// 炽足兽自己的目标。
///
/// The strider's own goals.
#[derive(Debug, Clone, PartialEq)]
pub enum StriderGoal {
    /// `Strider.StriderGoToLavaGoal`：`MoveToBlockGoal(1.0, 8, 2)`，不在岩浆里时往附近的
    /// 岩浆走；目标就是岩浆格本身（不是上一格），每 20 次尝试重算路径。
    ///
    /// `Strider.StriderGoToLavaGoal`: a `MoveToBlockGoal(1.0, 8, 2)` that walks to nearby
    /// lava while out of it; the target is the lava cell itself (not the one above), and
    /// the path is recomputed every 20 tries.
    GoToLava(MoveToBlock),
}

impl StriderGoal {
    pub const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::GoToLava(_) => &[Flag::Move, Flag::Jump],
        }
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::GoToLava(_) => "StriderGoToLavaGoal",
        }
    }

    /// `MoveToBlockGoal.requiresUpdateEveryTick` 为真。
    pub const fn every_tick(&self) -> bool {
        true
    }

    pub(super) fn can_use(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> bool {
        let Self::GoToLava(move_to) = self;
        if living::is_in_lava(me, mob) {
            return false;
        }
        if move_to.next_start_tick > 0 {
            move_to.next_start_tick -= 1;
            return false;
        }
        move_to.next_start_tick = reduced_tick_delay(200 + me.random.next_int_bounded(200));
        move_to.find_nearest(me, mob, ctx.blocks(), is_valid_lava_target)
    }

    pub(super) fn can_continue(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &dyn EntityCtx,
    ) -> bool {
        let Self::GoToLava(move_to) = self;
        !living::is_in_lava(me, mob) && is_valid_lava_target(ctx.blocks(), move_to.block_pos)
    }

    pub(super) fn start(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
        let Self::GoToLava(move_to) = self;
        move_to.start(me, mob, ctx.blocks());
    }

    /// `MoveToBlockGoal.tick`，目标是 `getMoveToTarget() = blockPos`，
    /// `shouldRecalculatePath = tryTicks % 20 == 0`。
    ///
    /// `MoveToBlockGoal.tick` with `getMoveToTarget() = blockPos` and
    /// `shouldRecalculatePath = tryTicks % 20 == 0`.
    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
        let Self::GoToLava(move_to) = self;
        let target = move_to.block_pos;
        let center = Vec3::new(
            f64::from(target.x) + 0.5,
            f64::from(target.y) + 0.5,
            f64::from(target.z) + 0.5,
        );
        if me.position.distance_to_sqr(center) >= 1.0 {
            move_to.reached_target = false;
            move_to.try_ticks += 1;
            if move_to.try_ticks % 20 == 0 {
                let view = ctx.blocks();
                let nav = living::nav_mob(me, mob, view);
                mob.navigation.move_to(
                    view,
                    &nav,
                    Vec3::new(
                        f64::from(target.x) + 0.5,
                        f64::from(target.y),
                        f64::from(target.z) + 0.5,
                    ),
                    move_to.speed,
                );
            }
        } else {
            move_to.reached_target = true;
            move_to.try_ticks -= 1;
        }
    }
}

/// `Strider.isBeingTempted`：`TemptGoal.isRunning()`。
///
/// `Strider.isBeingTempted`: `TemptGoal.isRunning()`.
pub fn is_being_tempted(mob: &Mob) -> bool {
    mob.goals
        .goals
        .iter()
        .any(|wrapped| wrapped.running && matches!(wrapped.goal, Goal::Tempt { .. }))
}

/// `Strider.setSuffocating`：写同步位，再加或删 `minecraft:suffocating` 临时修饰符。
/// 同一个修饰符实例重复加不改值也不触发同步。
///
/// `Strider.setSuffocating`: set the synced flag, then add or remove the transient
/// `minecraft:suffocating` modifier. Re-adding the same instance changes nothing.
pub fn set_suffocating(mob: &mut Mob, suffocating: bool) {
    mob.strider_suffocating = suffocating;
    let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) else {
        return;
    };
    if suffocating {
        if speed.modifier(SUFFOCATING_MODIFIER).is_none() {
            speed.modifiers.push(Modifier {
                id: SUFFOCATING_MODIFIER.to_owned(),
                amount: SUFFOCATING_AMOUNT,
                operation: Operation::AddMultipliedBase,
                permanent: false,
            });
        }
    } else {
        speed.remove_modifier(SUFFOCATING_MODIFIER);
    }
}

/// `Strider.tick` 在 `super.tick()` 之前的部分：被诱惑时偶尔开心地叫、惊慌时偶尔叫着
/// 逃开；有 AI 时按脚下和载具算发抖。
///
/// The part of `Strider.tick` before `super.tick()`: an occasional happy sound while
/// tempted or retreat sound while panicking, then shivering from the feet and vehicle
/// when the AI is on.
pub(super) fn tick_before(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if is_being_tempted(mob) {
        if me.random.next_int_bounded(140) == 0 {
            living::make_sound(me, mob, "minecraft:entity.strider.happy");
        }
    } else if mob.is_panicking() && me.random.next_int_bounded(60) == 0 {
        living::make_sound(me, mob, "minecraft:entity.strider.retreat");
    }
    if mob.no_ai {
        return;
    }
    let view = ctx.blocks();
    let here = view.block_state(me.block_position());
    let legacy = view.block_state(me.on_pos(view, 0.2));
    let warm = here.is_tagged(block_tags::STRIDER_WARM_BLOCKS)
        || legacy.is_tagged(block_tags::STRIDER_WARM_BLOCKS)
        || living::fluid_height(mob, fluid_tags::LAVA) > 0.0;
    let riding_warm = me.vehicle.is_some_and(|vehicle| {
        ctx.other(vehicle).is_some_and(|public| match &public.kind {
            KindPublic::Mob(other) => {
                other.mob_type == MobType::Strider && !other.strider_suffocating
            }
            _ => false,
        })
    });
    use crate::entity::hooks::{self, EntityEvent, Subject};
    let cold = !warm && !riding_warm;
    if hooks::active(hooks::TEMPERATURE)
        && cold != mob.strider_suffocating
        && hooks::detached(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Temperature(cold),
        )
    {
        return;
    }
    set_suffocating(mob, cold);
}

/// `Strider.floatStrider`，在 `super.tick()` 之后：在岩浆里时，站在岩浆面上（`isAbove`
/// `column(16, 0, 8)` 且上一格不是岩浆）就算着地，否则速度减半再往上浮 0.05。
///
/// `Strider.floatStrider`, after `super.tick()`: in lava, standing on the surface
/// (`isAbove` `column(16, 0, 8)` with no lava above) counts as on ground; otherwise the
/// velocity halves and gains 0.05 upwards.
pub(super) fn float(me: &mut Entity, mob: &Mob, view: &dyn BlockView) {
    if !living::is_in_lava(me, mob) {
        return;
    }
    let pos = me.block_position();
    let above_floor = me.position.y > f64::from(pos.y) + 0.5 - f64::from(1.0e-5_f32);
    if above_floor && !view.fluid_state(pos.above()).is_lava() {
        me.on_ground = true;
    } else {
        me.delta = me.delta.scale(0.5).add(Vec3::new(0.0, 0.05, 0.0));
    }
}

/// `Strider.finalizeSpawn`。幼年直接走 `Animal` 那层。成年先抽 `nextInt(30)`：命中且
/// `isSpawningMonsters` 时造一个拿诡异菌钓竿的僵尸猪灵骑手、给自己上鞍并设必掉；没命中再抽
/// `nextInt(10)`，命中就让一只小炽足兽骑上来。有骑手时组数据换成 `spawnJockey` 返回的
/// `AgeableMobGroupData(0)`，都没中时换成 `AgeableMobGroupData(0.5)`。最后走
/// `AgeableMob` / `Mob` 两层。骑手和官方一样当场构造、跑完它自己的 `finalizeSpawn`，
/// 等父实体进表后由 [`crate::World::finish_jockeys`] 放进世界并骑上来。
///
/// `Strider.finalizeSpawn`. Babies go straight to the `Animal` layer. Adults draw
/// `nextInt(30)`: on a hit while `isSpawningMonsters` a zombified piglin rider with a
/// warped fungus on a stick mounts and the strider saddles itself with a guaranteed drop;
/// otherwise `nextInt(10)` lets a baby strider ride along. With a rider the group data
/// becomes `spawnJockey`'s `AgeableMobGroupData(0)`, otherwise `AgeableMobGroupData(0.5)`.
/// Then the `AgeableMob` / `Mob` layers. As in vanilla, the rider is built and finalized
/// right here; [`crate::World::finish_jockeys`] adds and mounts it after the parent joins.
pub(super) fn finalize_spawn(
    world: &mut crate::World<'_>,
    entity: &mut Entity,
    group: &mut Option<SpawnGroup>,
) {
    let baby = entity.kind.mob().is_some_and(Mob::is_baby);
    if !baby {
        let rules = world.block_game_rules();
        let spawning_monsters = rules.spawn_mobs && rules.spawn_monsters;
        let piglin_roll = world.random().next_int(30) == 0;
        if piglin_roll && spawning_monsters {
            zombified_piglin_jockey(world, entity);
            *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(0.0)));
        } else if world.random().next_int(10) == 0 {
            // `EntityTypes.STRIDER.create(JOCKEY)`，`setAge(-24000)`，再 `spawnJockey(null)`。
            // `EntityTypes.STRIDER.create(JOCKEY)`, `setAge(-24000)`, then `spawnJockey(null)`.
            let mut rider =
                world.prepare_entity(Entity::by_mob_type(MobType::Strider, entity.position));
            rider.with_mob(|me, mob| living::set_age(me, mob, super::spawn::BABY_START_AGE));
            let rider = spawn_jockey(world, entity, rider, &mut None);
            world.queue_ready_rider(rider);
            *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(0.0)));
        } else {
            *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(0.5)));
        }
    }
    finalize_ageable(entity, world.random(), group, 0.05);
}

/// `Strider.spawnJockey`：骑手 `snapTo(父实体位置, yRot, 0)`、按给定组数据跑
/// `finalizeSpawn(JOCKEY)`，再骑上父实体（落在 [`crate::World::finish_jockeys`]）。
///
/// `Strider.spawnJockey`: `snapTo(parent position, yRot, 0)`, `finalizeSpawn(JOCKEY)` with
/// the given group data, then mount the parent (landed in [`crate::World::finish_jockeys`]).
fn spawn_jockey(
    world: &mut crate::World<'_>,
    parent: &Entity,
    mut rider: Entity,
    rider_group: &mut Option<SpawnGroup>,
) -> Entity {
    super::spawn::snap_to(&mut rider, parent.position, parent.y_rot, 0.0);
    rider.with_mob(|me, mob| {
        mob.y_head_rot = me.y_rot;
        mob.y_body_rot = me.y_rot;
    });
    let kind = rider
        .kind
        .mob()
        .map_or(MobType::Strider, |mob| mob.mob_type);
    super::spawn::finalize_spawn_with_reason(
        world,
        kind,
        &mut rider,
        super::spawn::SpawnReason::Jockey,
        rider_group,
    );
    rider
}

/// `Strider.finalizeSpawn` 的僵尸猪灵骑手：构造之后用世界随机源抽 `Zombie.getSpawnAsBabyOdds`，
/// 按 `ZombieGroupData(isBaby, false)` 走 `spawnJockey`，主手换成诡异菌钓竿；炽足兽自己上鞍
/// 并设成必掉。
///
/// The zombified piglin rider of `Strider.finalizeSpawn`: after construction draw
/// `Zombie.getSpawnAsBabyOdds` from the level random, go through `spawnJockey` with
/// `ZombieGroupData(isBaby, false)` and hand it a warped fungus on a stick; the strider
/// saddles itself with a guaranteed drop.
fn zombified_piglin_jockey(world: &mut crate::World<'_>, entity: &mut Entity) {
    let rider = world.prepare_entity(Entity::by_mob_type(
        MobType::ZombifiedPiglin,
        entity.position,
    ));
    let is_baby = world.random().next_float() < 0.05;
    let mut rider_group = Some(SpawnGroup::Zombie(super::zombie_spawn::ZombieGroupData {
        is_baby,
        can_spawn_jockey: false,
    }));
    let mut rider = spawn_jockey(world, entity, rider, &mut rider_group);
    rider.with_mob(|_, mob| {
        mob.equipment.set(
            EquipmentSlot::MainHand,
            mc_bamboo_protocol::item::ItemStack::new(
                mc_bamboo_data::items::WARPED_FUNGUS_ON_A_STICK,
                1,
            ),
        );
    });
    world.queue_ready_rider(rider);
    entity.with_mob(|_, mob| {
        mob.equipment.set(
            EquipmentSlot::Saddle,
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::SADDLE, 1),
        );
        mob.equipment.set_drop_chance(
            EquipmentSlot::Saddle,
            super::equipment::GUARANTEED_DROP_CHANCE,
        );
    });
}

/// `SpawnPlacementTypes.IN_LAVA.isSpawnPositionOk`：在世界边界内，且这一格的流体是岩浆。
/// `SpawnPlacements` 给炽足兽登记的是 `IN_LAVA` + `MOTION_BLOCKING_NO_LEAVES`。
///
/// `SpawnPlacementTypes.IN_LAVA.isSpawnPositionOk`: inside the world border with lava as
/// the fluid of the cell. `SpawnPlacements` registers the strider with `IN_LAVA` and
/// `MOTION_BLOCKING_NO_LEAVES`.
pub fn in_lava_position_ok(within_border: bool, fluid: FluidState) -> bool {
    within_border && fluid.is_lava()
}

/// `Strider.checkStriderSpawnRules`：从落点往上越过岩浆（`FluidTags.LAVA`），第一格
/// 不是岩浆的要是空气。世界顶上的格子是虚空空气，所以一路岩浆到顶也会停下。
///
/// `Strider.checkStriderSpawnRules`: step up from the spot through lava
/// (`FluidTags.LAVA`); the first non-lava cell must be air. Cells above the world are void
/// air, so a lava column up to the top still stops.
pub fn check_spawn_rules(block_at: impl Fn(BlockPos) -> BlockState, pos: BlockPos) -> bool {
    let mut cursor = pos.above();
    while block_at(cursor).fluid().is_lava() {
        // 读世界的闭包在建筑高度以上给空气；这里再兜一层，坐标溢出前停下。
        // A world reader gives air above the build height; guard against overflow anyway.
        if cursor.y == i32::MAX {
            return false;
        }
        cursor = cursor.above();
    }
    block_at(cursor).is_air()
}

/// `Strider.playStepSound` 的声音。
///
/// The sound of `Strider.playStepSound`.
pub(super) const fn step_sound(in_lava: bool) -> &'static str {
    if in_lava {
        "minecraft:entity.strider.step_lava"
    } else {
        "minecraft:entity.strider.step"
    }
}

/// `Strider.getAmbientSound`：惊慌或被诱惑时是 null。
///
/// `Strider.getAmbientSound`: null while panicking or tempted.
pub(super) fn ambient_silenced(mob: &Mob) -> bool {
    mob.is_panicking() || is_being_tempted(mob)
}

/// `Mob.isSaddled` 加 `Strider.canUseSlot(SADDLE)`：活着且不是幼年。
///
/// `Mob.isSaddled` with `Strider.canUseSlot(SADDLE)`: alive and not a baby.
pub fn is_saddled(mob: &Mob) -> bool {
    !mob.equipment.get(EquipmentSlot::Saddle).is_empty()
        && !mob.is_baby()
        && !mob.is_dead_or_dying()
}

/// `Strider.getRiddenSpeed`：`MOVEMENT_SPEED * (发抖 ? 0.35 : 0.55) * boostFactor`。
/// 和猪一样，服务端上玩家控制的载具不自己模拟运动，速度只给客户端用。
///
/// `Strider.getRiddenSpeed`: `MOVEMENT_SPEED * (shivering ? 0.35 : 0.55) * boostFactor`.
/// As with pigs, the server does not simulate a player-controlled vehicle.
pub fn ridden_speed(mob: &Mob) -> f32 {
    let modifier = if mob.strider_suffocating {
        SUFFOCATE_STEERING_MODIFIER
    } else {
        STEERING_MODIFIER
    };
    (mob.attributes.value(attribute::MOVEMENT_SPEED)
        * f64::from(modifier)
        * f64::from(mob.pig_steering.boost_factor())) as f32
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Aabb;

    use super::*;

    #[test]
    fn attributes_match_create_attributes() {
        let attributes = attributes();
        assert_eq!(attributes.base(attribute::MAX_HEALTH), 20.0);
        assert_eq!(
            attributes.base(attribute::MOVEMENT_SPEED),
            0.17499999701976776
        );
        assert_eq!(attributes.base(attribute::TEMPT_RANGE), 10.0);
        assert_eq!(attributes.base(attribute::FOLLOW_RANGE), 16.0);
    }

    #[test]
    fn suffocating_modifier_slows_by_a_third() {
        let mut mob = Mob::new(MobType::Strider);
        set_suffocating(&mut mob, true);
        set_suffocating(&mut mob, true);
        let speed = mob
            .attributes
            .get(attribute::MOVEMENT_SPEED)
            .expect("speed");
        assert_eq!(speed.modifiers.len(), 1);
        assert_eq!(
            speed.value(),
            0.17499999701976776 + 0.17499999701976776 * SUFFOCATING_AMOUNT
        );
        set_suffocating(&mut mob, false);
        assert!(
            mob.attributes
                .get(attribute::MOVEMENT_SPEED)
                .expect("speed")
                .modifiers
                .is_empty()
        );
    }

    fn column(cells: &[(i32, u32)]) -> impl Fn(BlockPos) -> BlockState + '_ {
        move |pos: BlockPos| {
            cells
                .iter()
                .find(|(y, _)| *y == pos.y)
                .map_or(BlockState(blocks::AIR), |&(_, state)| BlockState(state))
        }
    }

    /// `checkStriderSpawnRules`：岩浆柱上面是空气才行，中间的岩浆层数不限。
    ///
    /// `checkStriderSpawnRules`: air above the lava column, however deep the lava.
    #[test]
    fn spawn_rules_climb_through_lava_to_air() {
        let lava = blocks::LAVA;
        // 落点上面直接是空气。
        assert!(check_spawn_rules(
            column(&[(0, lava)]),
            BlockPos::new(0, 0, 0)
        ));
        // 往上三层岩浆，再上面是空气。
        let deep = [(0, lava), (1, lava), (2, lava), (3, lava)];
        assert!(check_spawn_rules(column(&deep), BlockPos::new(0, 0, 0)));
        // 岩浆柱顶上是石头。
        let capped = [(0, lava), (1, lava), (2, blocks::STONE)];
        assert!(!check_spawn_rules(column(&capped), BlockPos::new(0, 0, 0)));
        // 落点上面是水（不是岩浆也不是空气）。
        let water = [(0, lava), (1, blocks::WATER)];
        assert!(!check_spawn_rules(column(&water), BlockPos::new(0, 0, 0)));
        // 落点本身不看：石头里往上就是空气也通过。
        assert!(check_spawn_rules(
            column(&[(0, blocks::STONE)]),
            BlockPos::new(0, 0, 0)
        ));
        // 流动的岩浆也算岩浆（`FluidTags.LAVA`），越过它再看。
        let flowing = crate::state::BlockState(blocks::LAVA + 3);
        assert!(flowing.fluid().is_lava());
        let mixed = [(0, lava), (1, flowing.0), (2, blocks::GLASS)];
        assert!(!check_spawn_rules(column(&mixed), BlockPos::new(0, 0, 0)));
    }

    /// `IN_LAVA`：只看边界和这一格的流体。
    ///
    /// `IN_LAVA`: only the border and the fluid of the cell.
    #[test]
    fn in_lava_placement_needs_lava_inside_the_border() {
        let lava = BlockState(blocks::LAVA).fluid();
        let water = BlockState(blocks::WATER).fluid();
        let air = BlockState(blocks::AIR).fluid();
        assert!(in_lava_position_ok(true, lava));
        assert!(!in_lava_position_ok(false, lava));
        assert!(!in_lava_position_ok(true, water));
        assert!(!in_lava_position_ok(true, air));
    }

    /// 岩浆源对炽足兽是半格高的地面：上面是空气才算，流动的岩浆和别的生物都没有。
    ///
    /// A lava source is a half-block floor for striders: only with air above, and never
    /// for flowing lava or other mobs.
    #[test]
    fn lava_sources_are_a_floor_for_striders_only() {
        let at = |cells: Vec<(BlockPos, u32)>| {
            move |pos: BlockPos| {
                cells
                    .iter()
                    .find(|(cell, _)| *cell == pos)
                    .map_or(BlockState(blocks::AIR), |&(_, state)| BlockState(state))
            }
        };
        let collide = |kind: MobType, cells: Vec<(BlockPos, u32)>| {
            let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 63.5, 0.5));
            let context = entity
                .with_mob(|me, mob| me.mob_collision_context(mob))
                .expect("mob");
            let bounds = entity.bounding_box().expanded_towards(0.0, -0.0784, 0.0);
            crate::world::collect_block_collisions(
                bounds,
                context,
                crate::world::CollisionBlocks {
                    block_at: at(cells),
                    piston_at: |_| None,
                    shulker_at: |_| None,
                },
            )
        };
        let source = vec![(BlockPos::new(0, 63, 0), blocks::LAVA)];
        let floor = collide(MobType::Strider, source.clone());
        assert_eq!(floor.len(), 1);
        assert_eq!(floor[0].1, vec![Aabb::new(0.0, 63.0, 0.0, 1.0, 63.5, 1.0)]);
        assert!(collide(MobType::Pig, source).is_empty());
        let flowing = vec![(BlockPos::new(0, 63, 0), blocks::LAVA + 2)];
        assert!(collide(MobType::Strider, flowing).is_empty());
        let covered = vec![
            (BlockPos::new(0, 63, 0), blocks::LAVA),
            (BlockPos::new(0, 64, 0), blocks::LAVA),
        ];
        assert!(collide(MobType::Strider, covered).is_empty());
    }

    #[test]
    fn dimensions_follow_the_baby_override() {
        assert_eq!(dimensions(false), (0.9, 1.7, 1.445));
        assert_eq!(dimensions(true), (0.45, 0.85, 0.4375));
    }
}
