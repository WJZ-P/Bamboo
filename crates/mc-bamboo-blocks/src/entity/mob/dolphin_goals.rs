//! 海豚专属目标：官方 `Dolphin.registerGoals` 里那几个没有通用版本的目标。
//! 通用目标（`RandomSwimmingGoal`、`RandomLookAroundGoal`、`LookAtPlayerGoal`、
//! `MeleeAttackGoal`、`AvoidEntityGoal`、`HurtByTargetGoal`）直接复用 `goals.rs` 的变体，
//! 这里只放海豚自己的：`BreathAirGoal`、`TryFindLiquidGoal`、
//! `DolphinSwimToTreasureGoal`、`DolphinSwimWithPlayerGoal`、`DolphinJumpGoal`、
//! `MoveToItemGoal`、`PlayWithItemsGoal`、`FollowPlayerRiddenEntityGoal`。
//!
//! 引路去宝藏要结构定位，目标里还没接：`start` 照官方找不到结构的那一支把 `stuck` 置真。
//! 其余目标都按官方字节码走真逻辑。
//!
//! Dolphin-specific goals: the ones in `Dolphin.registerGoals` with no shared version.
//! Shared goals (`RandomSwimmingGoal`, `RandomLookAroundGoal`, `LookAtPlayerGoal`,
//! `MeleeAttackGoal`, `AvoidEntityGoal`, `HurtByTargetGoal`) reuse the variants in
//! `goals.rs`; this module holds the dolphin's own: `BreathAirGoal`,
//! `TryFindLiquidGoal`, `DolphinSwimToTreasureGoal`, `DolphinSwimWithPlayerGoal`,
//! `DolphinJumpGoal`, `MoveToItemGoal`, `PlayWithItemsGoal`,
//! `FollowPlayerRiddenEntityGoal`.
//!
//! Leading to treasure needs a structure lookup that is not wired into the goal, so
//! `start` takes vanilla's no-structure branch and sets `stuck`. Every other goal follows
//! the vanilla bytecode.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::registries::{entity_type, mob_effect};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob,
    goals::{self, Flag, reduced_tick_delay},
    living,
};
use crate::entity::{
    Entity, EntityUid,
    ctx::{Command, EntityCtx},
};

/// 海豚专属目标和它们自己的字段。
///
/// The dolphin-specific goals and their own state.
#[derive(Debug, Clone, PartialEq)]
pub enum DolphinGoal {
    /// `BreathAirGoal`：氧气低于 140 时找水面。MOVE|LOOK、不可打断。
    ///
    /// `BreathAirGoal`: surface for air below 140. MOVE|LOOK, not interruptable.
    BreathAir,
    /// `TryFindLiquidGoal`：着地且脚下不是水时找一格水。不锁标志位。
    ///
    /// `TryFindLiquidGoal`: find water when grounded out of water. No flags.
    TryFindLiquid,
    /// `DolphinSwimToTreasureGoal`：被喂鱼后带路去沉船 / 遗迹。MOVE|LOOK、不可打断。
    ///
    /// `DolphinSwimToTreasureGoal`: lead to a shipwreck / ruins after being fed.
    /// MOVE|LOOK, not interruptable.
    SwimToTreasure { stuck: bool },
    /// `DolphinSwimWithPlayerGoal`：跟着游泳的玩家、给海豚恩惠。MOVE|LOOK。
    ///
    /// `DolphinSwimWithPlayerGoal`: follow a swimming player and grant Dolphin's Grace.
    /// MOVE|LOOK.
    SwimWithPlayer { player: Option<EntityUid> },
    /// `DolphinJumpGoal`：在水里隔一阵跃出水面。继承 `JumpGoal`，锁 MOVE|JUMP、不可打断。
    ///
    /// `DolphinJumpGoal`: breach now and then. Inherits `JumpGoal`, locking MOVE|JUMP;
    /// not interruptable.
    Jump { breached: bool },
    /// `MoveToItemGoal`：游向附近的掉落物。MOVE。
    ///
    /// `MoveToItemGoal`: swim towards a nearby item entity. MOVE.
    MoveToItem { cooldown: i32 },
    /// `PlayWithItemsGoal`：手里有东西就一直抛着玩。不锁标志位。
    ///
    /// `PlayWithItemsGoal`: toss the held item around. No flags.
    PlayWithItems,
    /// `FollowPlayerRiddenEntityGoal`（船 / 鹦鹉螺）：跟着被玩家骑的实体。不锁标志位。
    ///
    /// `FollowPlayerRiddenEntityGoal` (boat / nautilus): follow a player-ridden entity.
    /// No flags.
    FollowRidden(FollowRidden),
}

/// `FollowPlayerRiddenEntityGoal` 跟的载具种类（构造参数 `entityTypeToFollow`）。
///
/// The vehicle class a `FollowPlayerRiddenEntityGoal` follows (`entityTypeToFollow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiddenKind {
    /// `AbstractBoat`：船和竹筏，带不带箱子都算。
    Boat,
    /// `AbstractNautilus`：鹦鹉螺和僵尸鹦鹉螺。
    Nautilus,
}

/// `FollowPlayerRiddenEntityGoal` 的字段：跟的类、`following`、`timeToRecalcPath`，
/// 以及 `currentGoal` 是否是 `GO_IN_ENTITY_DIRECTION`。
///
/// `FollowPlayerRiddenEntityGoal`'s fields: the class, `following`, `timeToRecalcPath`
/// and whether `currentGoal` is `GO_IN_ENTITY_DIRECTION`.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowRidden {
    kind: RiddenKind,
    following: Option<EntityUid>,
    recalc: i32,
    in_direction: bool,
}

impl FollowRidden {
    /// `new FollowPlayerRiddenEntityGoal(mob, kind)`。
    pub(crate) const fn new(kind: RiddenKind) -> Self {
        Self {
            kind,
            following: None,
            recalc: 0,
            in_direction: false,
        }
    }
}

impl DolphinGoal {
    /// `DolphinJumpGoal(this, 10)` 的间隔：`reducedTickDelay(10)`。
    ///
    /// The interval of `DolphinJumpGoal(this, 10)`: `reducedTickDelay(10)`.
    const JUMP_INTERVAL: i32 = reduced_tick_delay(10);

    pub(crate) const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::BreathAir | Self::SwimToTreasure { .. } | Self::SwimWithPlayer { .. } => {
                &[Flag::Move, Flag::Look]
            }
            Self::MoveToItem { .. } => &[Flag::Move],
            // `JumpGoal` 构造函数：`setFlags(MOVE, JUMP)`。
            // `JumpGoal` constructor: `setFlags(MOVE, JUMP)`.
            Self::Jump { .. } => &[Flag::Move, Flag::Jump],
            Self::TryFindLiquid | Self::PlayWithItems | Self::FollowRidden(_) => &[],
        }
    }

    pub(crate) const fn name(&self) -> &'static str {
        match self {
            Self::BreathAir => "BreathAirGoal",
            Self::TryFindLiquid => "TryFindLiquidGoal",
            Self::SwimToTreasure { .. } => "DolphinSwimToTreasureGoal",
            Self::SwimWithPlayer { .. } => "DolphinSwimWithPlayerGoal",
            Self::Jump { .. } => "DolphinJumpGoal",
            Self::MoveToItem { .. } => "MoveToItemGoal",
            Self::PlayWithItems => "PlayWithItemsGoal",
            Self::FollowRidden(_) => "FollowPlayerRiddenEntityGoal",
        }
    }

    /// `Goal.isInterruptable`：找气、找宝藏、跃水三支官方返回假。
    ///
    /// `Goal.isInterruptable`: breath, treasure and jump return false in vanilla.
    pub(crate) const fn interruptable(&self) -> bool {
        !matches!(
            self,
            Self::BreathAir | Self::SwimToTreasure { .. } | Self::Jump { .. }
        )
    }

    pub(crate) fn can_use(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) -> bool {
        match self {
            // `BreathAirGoal.canUse`：`getAirSupply() < 140`；不取随机数。
            // `BreathAirGoal.canUse`: `getAirSupply() < 140`; no random draw.
            Self::BreathAir => mob.air_supply < 140,
            // `TryFindLiquidGoal.canUse`：着地且 `blockPosition()` 那格的流体不是水；不取随机数。
            // `TryFindLiquidGoal.canUse`: grounded with no water in the `blockPosition()`
            // cell; no draw.
            Self::TryFindLiquid => {
                me.on_ground
                    && !ctx
                        .blocks()
                        .fluid_state(BlockPos::containing(me.position))
                        .is_water()
            }
            // `DolphinSwimToTreasureGoal.canUse`：`gotFish && air >= 100`；不取随机数。
            // `DolphinSwimToTreasureGoal.canUse`: `gotFish && air >= 100`; no draw.
            Self::SwimToTreasure { .. } => mob.dolphin.got_fish && mob.air_supply >= 100,
            // `DolphinSwimWithPlayerGoal.canUse`：`getNearestPlayer(SWIM_WITH_PLAYER_TARGETING,
            // this)`，条件是玩家在游泳且不是自己的攻击目标。
            // `DolphinSwimWithPlayerGoal.canUse`: `getNearestPlayer(SWIM_WITH_PLAYER_TARGETING,
            // this)`, requiring a swimming player that is not the dolphin's target.
            Self::SwimWithPlayer { player } => {
                let found = nearest_swim_player(me, mob, ctx);
                *player = found;
                found.is_some_and(|uid| {
                    ctx.player(uid).is_some_and(|view| view.swimming) && mob.target != Some(uid)
                })
            }
            // `DolphinJumpGoal.canUse`：先取一次 `nextInt(reducedTickDelay(10))`，
            // 再看 6 个步长上的水与水面是否清空。封闭水柱里上方仍是水，几何
            // 判定恒假；照官方保住这一取数后返回假。
            // `DolphinJumpGoal.canUse`: draw `nextInt(reducedTickDelay(10))`, then
            // check water and surface clearance at six steps. A closed water column
            // keeps water above, so geometry fails; keep the draw and return false.
            Self::Jump { .. } => {
                me.random.next_int_bounded(Self::JUMP_INTERVAL) == 0 && jump_geometry_clear(me, ctx)
            }
            Self::MoveToItem { cooldown } => {
                *cooldown <= me.tick_count && nearby_item(me, ctx).is_some()
            }
            Self::PlayWithItems => !mob.equipment.get(EquipmentSlot::MainHand).is_empty(),
            // `FollowPlayerRiddenEntityGoal.canUse`：上次跟的玩家最近还在水平移动就继续；
            // 否则看 5 格内这一类载具，控制者是最近在水平移动的玩家就启动。不取随机数。
            // `FollowPlayerRiddenEntityGoal.canUse`: keep the last followed player while he
            // still moves horizontally; otherwise start for a vehicle of the class within
            // five blocks whose controlling player moved horizontally. No draw.
            Self::FollowRidden(follow) => {
                if follow
                    .following
                    .is_some_and(|uid| moved_horizontally_recently(ctx, uid))
                {
                    return true;
                }
                let mut found = false;
                for_each_ridden(me, ctx, follow.kind, &mut |player| {
                    if !found && moved_horizontally_recently(ctx, player) {
                        found = true;
                    }
                });
                found
            }
        }
    }

    pub(crate) fn can_continue(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) -> bool {
        match self {
            // `BreathAirGoal.canContinueToUse` == `canUse`。
            // `BreathAirGoal.canContinueToUse` == `canUse`.
            Self::BreathAir => mob.air_supply < 140,
            // `DolphinSwimToTreasureGoal.canContinueToUse`：没到宝藏、没卡住、氧气够。
            // `DolphinSwimToTreasureGoal.canContinueToUse`: not at the treasure, not
            // stuck, enough air.
            Self::SwimToTreasure { stuck } => {
                !*stuck && mob.dolphin.treasure_pos.is_some() && mob.air_supply >= 100
            }
            // `DolphinSwimWithPlayerGoal.canContinueToUse`：玩家还在游泳、距离 < 256。
            // `DolphinSwimWithPlayerGoal.canContinueToUse`: the player still swims and is
            // within 256 (squared, so a 16-block radius).
            Self::SwimWithPlayer { player } => player.is_some_and(|uid| {
                ctx.player(uid).is_some_and(|view| {
                    view.swimming && me.position.distance_to_sqr(view.position) < 256.0
                })
            }),
            // `DolphinJumpGoal.canContinueToUse`：还在上冲且没着地。
            // 官方是 `!(yd*yd < 0.03)` / `!(|xRot| < 10)`；NaN 时这两个比较都假、取反为真，
            // 所以用 `partial_cmp` 而不是 `>=` 保住 NaN 语义。
            // `DolphinJumpGoal.canContinueToUse`: still rising and not on the ground.
            // Vanilla uses `!(yd*yd < 0.03)` / `!(|xRot| < 10)`; on NaN both comparisons
            // are false and negate to true, so `partial_cmp` (not `>=`) keeps that.
            Self::Jump { .. } => {
                let yd = me.delta.y;
                let not_slow =
                    !matches!((yd * yd).partial_cmp(&0.03), Some(std::cmp::Ordering::Less));
                let not_level = !matches!(
                    mob.x_rot.abs().partial_cmp(&10.0),
                    Some(std::cmp::Ordering::Less)
                );
                (not_slow || mob.x_rot == 0.0 || not_level || !me.in_water) && !me.on_ground
            }
            // 其余目标官方没有覆写 `canContinueToUse`，交给 `canUse` 的语义。
            // The rest do not override `canContinueToUse`; fall back to `canUse`.
            // `FollowPlayerRiddenEntityGoal.canContinueToUse`：跟的玩家还骑着东西、
            // 最近还在水平移动。
            // `FollowPlayerRiddenEntityGoal.canContinueToUse`: the followed player still
            // rides something and moved horizontally recently.
            Self::FollowRidden(follow) => follow.following.is_some_and(|uid| {
                ctx.player(uid)
                    .is_some_and(|player| player.combat.vehicle.is_some())
                    && moved_horizontally_recently(ctx, uid)
            }),
            Self::TryFindLiquid | Self::MoveToItem { .. } | Self::PlayWithItems => {
                self.can_use(me, mob, ctx)
            }
        }
    }

    pub(crate) fn start(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            // `BreathAirGoal.start`：停导航、找一格给气的方块、游过去。
            // `BreathAirGoal.start`: stop, find a breathable spot, swim to it.
            Self::BreathAir => {
                mob.navigation.stop();
                breath_destination(me, mob, ctx);
            }
            // `TryFindLiquidGoal.start`：脚下 5×5×3 里找第一格水，设成想去的位置。
            // `TryFindLiquidGoal.start`: find the first water block in the 5×5×3
            // neighbourhood and set it as the wanted position.
            Self::TryFindLiquid => find_liquid_start(me, mob, ctx),
            // `DolphinSwimToTreasureGoal.start`：清 stuck、停导航、定位结构。
            // 仓库没有结构定位，按官方找不到结构时把 `stuck` 置真、位置留空。
            // `DolphinSwimToTreasureGoal.start`: clear stuck, stop, locate the
            // structure. With no structure lookup, vanilla sets `stuck` true.
            Self::SwimToTreasure { stuck } => {
                *stuck = true;
                mob.navigation.stop();
                mob.dolphin.treasure_pos = None;
            }
            // `DolphinSwimWithPlayerGoal.start`：给玩家 100 刻 `DOLPHINS_GRACE`。
            // `DolphinSwimWithPlayerGoal.start`: grant the player 100 ticks of
            // `DOLPHINS_GRACE`.
            Self::SwimWithPlayer { player } => {
                if let Some(uid) = *player {
                    give_dolphins_grace(me, ctx, uid, 100);
                }
            }
            // `DolphinJumpGoal.start`：按运动方向给一个上冲速度、停导航。
            // `DolphinJumpGoal.start`: add an upward impulse along the motion
            // direction and stop navigating.
            Self::Jump { breached } => {
                *breached = false;
                let (sx, sz) = motion_step(me);
                me.delta = me
                    .delta
                    .add(Vec3::new(f64::from(sx) * 0.6, 0.7, f64::from(sz) * 0.6));
                mob.navigation.stop();
            }
            Self::MoveToItem { cooldown } => {
                if move_to_item(me, mob, ctx) {
                    living::play_sound(me, mob, "minecraft:entity.dolphin.play", 1.0, 1.0);
                }
                *cooldown = 0;
            }
            // `FollowPlayerRiddenEntityGoal.start`：5 格内第一辆由玩家控制的这类载具，
            // 记下那名玩家（这里不再看他动没动），重算倒计时归零，先 `GO_TO_ENTITY`。
            // `FollowPlayerRiddenEntityGoal.start`: remember the controlling player of the
            // first vehicle of the class within five blocks (no movement check here),
            // reset the recalculation timer and begin with `GO_TO_ENTITY`.
            Self::FollowRidden(follow) => {
                let mut first = None;
                for_each_ridden(me, ctx, follow.kind, &mut |player| {
                    first.get_or_insert(player);
                });
                if first.is_some() {
                    follow.following = first;
                }
                follow.recalc = 0;
                follow.in_direction = false;
            }
            Self::PlayWithItems => {}
        }
    }

    pub(crate) fn stop(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            // `BreathAirGoal` / `TryFindLiquidGoal` 的 `stop` 为空。
            // `BreathAirGoal` / `TryFindLiquidGoal` have an empty `stop`.
            Self::BreathAir | Self::TryFindLiquid => {}
            // `DolphinSwimToTreasureGoal.stop`：到点 / 卡住时清掉 `gotFish`。
            // `DolphinSwimToTreasureGoal.stop`: clear `gotFish` on arrival / stuck.
            Self::SwimToTreasure { stuck } => {
                if *stuck || mob.dolphin.treasure_pos.is_none() {
                    mob.dolphin.got_fish = false;
                }
            }
            // `DolphinSwimWithPlayerGoal.stop`：清玩家、停导航。
            // `DolphinSwimWithPlayerGoal.stop`: clear the player and stop navigating.
            Self::SwimWithPlayer { player } => {
                *player = None;
                mob.navigation.stop();
            }
            // `DolphinJumpGoal.stop`：俯仰归零。
            // `DolphinJumpGoal.stop`: reset pitch.
            Self::Jump { .. } => mob.x_rot = 0.0,
            Self::MoveToItem { cooldown } => {
                if toss_item(me, mob, ctx) {
                    *cooldown = me.tick_count.wrapping_add(me.random.next_int_bounded(100));
                }
            }
            Self::PlayWithItems => {
                toss_item(me, mob, ctx);
            }
            // `FollowPlayerRiddenEntityGoal.stop`：`following = null`。
            Self::FollowRidden(follow) => follow.following = None,
        }
    }

    pub(crate) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            // `DolphinJumpGoal.tick`：出水时记 breached、按速度调俯仰。
            // `DolphinJumpGoal.tick`: track breaching and set pitch from the velocity.
            Self::Jump { breached } => {
                if !*breached && me.in_water {
                    *breached = true;
                }
                let movement = me.delta;
                if movement.y * movement.y < 0.03 && mob.x_rot != 0.0 {
                    // `Mth.rotLerp(0.2F, xRot, 0)`。
                    // `Mth.rotLerp(0.2F, xRot, 0)`.
                    mob.x_rot *= 0.8;
                } else if movement.length() > 1.0e-5 {
                    let horizontal = (movement.x * movement.x + movement.z * movement.z).sqrt();
                    // `180.0F / (float) Math.PI` 是 float 除法，再变成 double。
                    // `180.0F / (float) Math.PI` is a float division promoted to double.
                    let rotation = (-movement.y).atan2(horizontal)
                        * f64::from(180.0_f32 / std::f32::consts::PI);
                    mob.x_rot = rotation as f32;
                }
            }
            // `DolphinSwimWithPlayerGoal.tick`：盯住玩家；2.5 格内停下，否则游过去
            // （速度倍率 4.0）；玩家还在游泳时每刻按世界随机源 1/6 的概率续上恩惠。
            //
            // `DolphinSwimWithPlayerGoal.tick`: look at the player, stop within 2.5
            // blocks or swim over at speed 4.0, and refresh the grace with a 1-in-6
            // world-random roll each tick while the player swims.
            Self::SwimWithPlayer { player } => {
                let Some(uid) = *player else {
                    return;
                };
                let Some(target) = ctx.player(uid) else {
                    return;
                };
                // `getMaxHeadYRot() + 20` 与 `getMaxHeadXRot()`：海豚两个都是 1。
                // `getMaxHeadYRot() + 20` and `getMaxHeadXRot()`: both are 1 on a dolphin.
                mob.look.set_look_at(
                    target.position.x,
                    target.eye_y(),
                    target.position.z,
                    21.0,
                    1.0,
                );
                if me.position.distance_to_sqr(target.position) < 6.25 {
                    mob.navigation.stop();
                } else {
                    let view = ctx.blocks();
                    let nav = living::nav_mob(me, mob, view);
                    mob.navigation
                        .move_to_entity(view, &nav, target.position, 4.0, 1);
                }
                if target.swimming && ctx.blocks().level_random_int(6) == 0 {
                    give_dolphins_grace(me, ctx, uid, 100);
                }
            }
            Self::MoveToItem { .. } => {
                move_to_item(me, mob, ctx);
            }
            Self::PlayWithItems => {
                toss_item(me, mob, ctx);
            }
            Self::FollowRidden(follow) => follow_ridden_tick(follow, me, mob, ctx),
            Self::BreathAir | Self::TryFindLiquid | Self::SwimToTreasure { .. } => {}
        }
    }
}

/// `Player.hasMovedHorizontallyRecently()`：`lastKnownSpeed` 的水平长度超过 `1.0E-5F`。
///
/// `Player.hasMovedHorizontallyRecently()`: the horizontal length of `lastKnownSpeed`
/// exceeds `1.0E-5F`.
fn moved_horizontally_recently(ctx: &dyn EntityCtx, uid: EntityUid) -> bool {
    ctx.player(uid).is_some_and(|player| {
        let speed = player.combat.known_movement;
        (speed.x * speed.x + speed.z * speed.z).sqrt() > f64::from(1.0e-5_f32)
    })
}

/// `level.getEntitiesOfClass(kind, getBoundingBox().inflate(5))` 里控制者是玩家的载具，
/// 按遍历顺序把那名玩家交给 `visit`。船看第一位乘客；鹦鹉螺还要上了鞍。
///
/// The vehicles of the class in `getBoundingBox().inflate(5)` whose controlling passenger
/// is a player, handing that player to `visit` in iteration order. Boats use the first
/// passenger; nautiluses must also be saddled.
fn for_each_ridden(
    me: &Entity,
    ctx: &dyn EntityCtx,
    kind: RiddenKind,
    visit: &mut dyn FnMut(EntityUid),
) {
    let area = me.bounding_box().inflate(5.0, 5.0, 5.0);
    ctx.for_each_other_in(area, &mut |other| {
        let controls = match (&other.kind, kind) {
            (crate::entity::KindPublic::Boat(_), RiddenKind::Boat) => true,
            (crate::entity::KindPublic::Mob(mob), RiddenKind::Nautilus) => {
                matches!(
                    mob.mob_type,
                    super::MobType::Nautilus | super::MobType::ZombieNautilus
                ) && mob.first_passenger_controls
            }
            _ => false,
        };
        if !controls {
            return;
        }
        if let Some(&first) = other.passengers.first()
            && first < crate::entity::FIRST_ENTITY_ID
        {
            visit(first);
        }
    });
}

/// `FollowPlayerRiddenEntityGoal.tick`：先按当前子目标的速度（`GO_IN_ENTITY_DIRECTION`
/// 0.01、否则 0.015）沿自身输入 `moveRelative` 再 `move(SELF)`；`timeToRecalcPath` 减到 0
/// 时重设成 `adjustedTickDelay(10)`，`GO_TO_ENTITY` 走到玩家身后一格的下方、近于 4 格
/// 换成 `GO_IN_ENTITY_DIRECTION`；后者走到玩家朝向前方 10 格的下方、远于 12 格换回来。
///
/// `FollowPlayerRiddenEntityGoal.tick`: `moveRelative` along the mob's own input at the
/// current speed (0.01 for `GO_IN_ENTITY_DIRECTION`, else 0.015) and `move(SELF)`. When
/// `timeToRecalcPath` runs out it is reset to `adjustedTickDelay(10)`: `GO_TO_ENTITY` heads
/// below the block behind the player and switches within 4 blocks; `GO_IN_ENTITY_DIRECTION`
/// heads below the block 10 ahead along the player's facing and switches back beyond 12.
fn follow_ridden_tick(
    follow: &mut FollowRidden,
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
) {
    let speed = if follow.in_direction { 0.01 } else { 0.015 };
    living::move_relative(
        me,
        speed,
        Vec3::new(f64::from(mob.xxa), f64::from(mob.yya), f64::from(mob.zza)),
    );
    let delta = me.delta;
    super::motion::move_living(me, mob, ctx, delta);
    follow.recalc -= 1;
    if follow.recalc > 0 {
        return;
    }
    // `adjustedTickDelay(10)`：这个目标不要求每刻更新，所以是 `reducedTickDelay(10)`。
    // `adjustedTickDelay(10)`: the goal does not update every tick, so `reducedTickDelay(10)`.
    follow.recalc = reduced_tick_delay(10);
    let Some(player) = follow.following.and_then(|uid| ctx.player(uid)) else {
        return;
    };
    let feet = BlockPos::containing(player.position);
    let facing = mc_bamboo_core::Direction::from_yaw(f64::from(player.yaw));
    let target = if follow.in_direction {
        let ahead = feet.relative_by(facing, 10);
        Vec3::new(
            f64::from(ahead.x),
            f64::from(ahead.y - 1),
            f64::from(ahead.z),
        )
    } else {
        let behind = feet.relative(facing.opposite()).offset(0, -1, 0);
        Vec3::new(
            f64::from(behind.x),
            f64::from(behind.y),
            f64::from(behind.z),
        )
    };
    let view = ctx.blocks();
    let nav = living::nav_mob(me, mob, view);
    mob.navigation.move_to(view, &nav, target, 1.0);
    let distance = distance_to(me.position, player.position);
    if !follow.in_direction && distance < 4.0 {
        follow.recalc = 0;
        follow.in_direction = true;
    } else if follow.in_direction && distance > 12.0 {
        follow.recalc = 0;
        follow.in_direction = false;
    }
}

/// `Entity.distanceTo`：各轴差先转 float，再 `Mth.sqrt`。
///
/// `Entity.distanceTo`: each axis difference is cast to float before `Mth.sqrt`.
fn distance_to(a: Vec3, b: Vec3) -> f32 {
    let dx = (a.x - b.x) as f32;
    let dy = (a.y - b.y) as f32;
    let dz = (a.z - b.z) as f32;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// `Dolphin.SWIM_WITH_PLAYER_TARGETING`：`forNonCombat().range(10.0).ignoreLineOfSight()`。
/// 返回最近的合格玩家；官方 `getNearestEntity` 不取随机数。
///
/// `Dolphin.SWIM_WITH_PLAYER_TARGETING`: `forNonCombat().range(10.0).ignoreLineOfSight()`.
/// Returns the nearest qualifying player; vanilla's `getNearestEntity` draws nothing.
fn nearest_swim_player(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    let view = ctx.blocks();
    let mut players = Vec::new();
    view.for_each_player(&mut |player| players.push(*player));
    let mut best = -1.0_f64;
    let mut found = None;
    for player in players {
        if !goals::targeting_test(me, mob, view, &player, 10.0, false, false) {
            continue;
        }
        let distance = me.position.distance_to_sqr(player.position);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(player.uid);
        }
    }
    found
}

/// `player.addEffect(new MobEffectInstance(MobEffects.DOLPHINS_GRACE, ticks), this.dolphin)`。
///
/// `player.addEffect(new MobEffectInstance(MobEffects.DOLPHINS_GRACE, ticks), this.dolphin)`.
fn give_dolphins_grace(me: &mut Entity, ctx: &mut dyn EntityCtx, target: EntityUid, ticks: i32) {
    ctx.emit(
        Command::AddPlayerEffect {
            target,
            effect: mob_effect::DOLPHINS_GRACE,
            duration: ticks,
            amplifier: 0,
        },
        me,
    );
}

/// `Entity.getMotionDirection()` 的水平步向。26.3 里它就是 `getDirection()`，按身体朝向
/// `Direction.fromYRot(yRot)` 取，和速度无关。
///
/// `Entity.getMotionDirection()`'s horizontal step. In 26.3 it is `getDirection()`, the
/// facing `Direction.fromYRot(yRot)`, independent of velocity.
fn motion_step(me: &Entity) -> (i32, i32) {
    let (x, _, z) = mc_bamboo_core::Direction::from_yaw(f64::from(me.y_rot)).normal();
    (x, z)
}

/// `DolphinJumpGoal` 的 `waterIsClear` / `surfaceIsClear`：6 个步长上，水平方向那一格
/// 必须是水、方块不在 `#blocks_dolphin_jump` 里，且上面两格是空气。
///
/// `DolphinJumpGoal`'s `waterIsClear` / `surfaceIsClear`: at six steps the horizontal
/// block must hold water and not be in `#blocks_dolphin_jump`, with air in the two blocks
/// above it.
fn jump_geometry_clear(me: &Entity, ctx: &dyn EntityCtx) -> bool {
    const STEPS: [i32; 6] = [0, 1, 4, 5, 6, 7];
    let view = ctx.blocks();
    let (sx, sz) = motion_step(me);
    let base = me.block_position();
    for step in STEPS {
        let x = base.x + sx * step;
        let z = base.z + sz * step;
        let ahead = BlockPos::new(x, base.y, z);
        if !view.fluid_state(ahead).is_water()
            || view
                .block_state(ahead)
                .is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_DOLPHIN_JUMP)
        {
            return false;
        }
        if !view.block_state(BlockPos::new(x, base.y + 1, z)).is_air()
            || !view.block_state(BlockPos::new(x, base.y + 2, z)).is_air()
        {
            return false;
        }
    }
    true
}

fn nearby_item(me: &Entity, ctx: &dyn EntityCtx) -> Option<Vec3> {
    let mut first = None;
    ctx.for_each_other_of_types_in(me.bounding_box().inflate(8.0,8.0,8.0), &[entity_type::ITEM], &mut |other| {
        if first.is_none() && !other.removed
            && matches!(other.kind, crate::entity::KindPublic::Item { pickup_delay, in_water: true, .. } if pickup_delay <= 0) {
            first = Some(other.position);
        }
    });
    first
}

fn move_to_item(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> bool {
    let Some(pos) = nearby_item(me, ctx) else {
        return false;
    };
    let view = ctx.blocks();
    let nav = living::nav_mob(me, mob, view);
    mob.navigation
        .move_to_entity(view, &nav, pos, f64::from(1.2_f32), 1);
    true
}

fn toss_item(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    use mc_bamboo_core::mth::{cos, sin};
    let stack = mob.equipment.get(EquipmentSlot::MainHand).clone();
    if stack.is_empty() {
        return false;
    }
    let position = Vec3::new(
        me.position.x,
        living::eye_y(me, mob) - f64::from(0.3_f32),
        me.position.z,
    );
    let angle = f64::from(me.random.next_float() * std::f32::consts::TAU);
    let spread = 0.02 * me.random.next_float();
    let yaw = f64::from(me.y_rot.to_radians());
    let pitch = f64::from(mob.x_rot.to_radians());
    let delta = Vec3::new(
        f64::from(-0.3 * sin(yaw) * cos(pitch) + cos(angle) * spread),
        f64::from(0.3 * sin(pitch) * 1.5),
        f64::from(0.3 * cos(yaw) * cos(pitch) + sin(angle) * spread),
    );
    // 丢出去以后 `setItemSlot(MAINHAND, EMPTY)`：`onEquipItem` 发 `UNEQUIP`。
    // `setItemSlot(MAINHAND, EMPTY)` after the toss: `onEquipItem` sends `UNEQUIP`.
    let unequip = living::equip_event_kind(me, &stack, &ItemStack::empty());
    ctx.emit(
        Command::DolphinToss {
            stack,
            position,
            delta,
            thrower: me.uuid,
        },
        me,
    );
    mob.equipment
        .set(EquipmentSlot::MainHand, ItemStack::empty());
    if let Some(event) = unequip {
        living::own_game_event(me, ctx, event);
    }
    true
}

/// `BreathAirGoal.findAirPosition`：从脚往上 8 格找第一格给气的方块，否则用 +8 的备点，
/// 再让导航游过去（+1 格）。
///
/// `BreathAirGoal.findAirPosition`: the first breathable block in the eight-block
/// column above, or a +8 fallback, then navigate there (one block up).
fn breath_destination(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let view = ctx.blocks();
    let base = me.block_position();
    let mut destination = None;
    for y in base.y..=base.y + 8 {
        let pos = BlockPos::new(base.x, y, base.z);
        if !view.fluid_state(pos).is_water() && view.block_state(pos).is_pathfindable_land() {
            destination = Some(pos);
            break;
        }
    }
    let target = destination.unwrap_or(BlockPos::new(base.x, base.y + 8, base.z));
    let nav = living::nav_mob(me, mob, view);
    mob.navigation.move_to(
        view,
        &nav,
        Vec3::new(target.x as f64, target.y as f64 + 1.0, target.z as f64),
        1.0,
    );
}

/// `TryFindLiquidGoal.start`：5×5×3 里找第一格水，`setWantedPosition(..., 1.0)`。
///
/// `TryFindLiquidGoal.start`: the first water block in the 5×5×3 neighbourhood,
/// `setWantedPosition(..., 1.0)`.
fn find_liquid_start(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let view = ctx.blocks();
    let base = me.block_position();
    for dy in -2..=0 {
        for dx in -2..=2 {
            for dz in -2..=2 {
                let pos = BlockPos::new(base.x + dx, base.y + dy, base.z + dz);
                if view.fluid_state(pos).is_water() {
                    mob.mover
                        .set_wanted_position(pos.x as f64, pos.y as f64, pos.z as f64, 1.0);
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, registries::mob_effect};

    use super::*;
    use crate::{
        BlockState, BlockTicks, World, entity::Entity, entity::ctx::PlayerView,
        entity::mob::MobType, testing::TestLevel,
    };

    /// 一名在 (x, y, z) 游泳的玩家。
    fn swimmer(uid: EntityUid, position: Vec3) -> PlayerView {
        PlayerView {
            main_arm_right: true,
            fall_flying: false,
            shoulder_left: None,
            shoulder_right: None,
            uid,
            uuid: None,
            position,
            delta: Vec3::default(),
            width: 0.6,
            height: 1.8,
            eye_height: 1.62,
            health: 20.0,
            look_direction: Vec3::default(),
            gaze_disguise: false,
            piglin_safe_armor: false,
            alive: true,
            spectator: false,
            game_mode: 0,
            mining_fatigue: None,
            creative: false,
            flying: false,
            explosion_knockback_resistance: 0.0,
            sneaking: false,
            sprinting: true,
            swimming: true,
            invisible: false,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            team: None,
            yaw: 0.0,
            pitch: 0.0,
            combat: Default::default(),
            effects: Default::default(),
        }
    }

    /// `DolphinJumpGoal` 的检查方向是 `getMotionDirection()`，26.3 里就是身体朝向：
    /// 朝东时沿 x 方向那排水面开阔就能跳，朝南时那排不在前方，跳不了；速度不影响方向。
    ///
    /// `DolphinJumpGoal` checks along `getMotionDirection()`, which is the body facing in
    /// 26.3: facing east the open row along x allows a jump, facing south it does not, and
    /// the velocity plays no part.
    #[test]
    fn jump_checks_along_the_body_facing() {
        let mut level = TestLevel::new();
        for x in 0..=7 {
            level.set(BlockPos::new(x, 64, 0), BlockState(blocks::WATER));
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        for (yaw, expected) in [(-90.0_f32, true), (0.0, false)] {
            let mut dolphin = Entity::by_mob_type(MobType::Dolphin, Vec3::new(0.5, 64.0, 0.5));
            dolphin.y_rot = yaw;
            dolphin.delta = Vec3::new(0.0, 0.0, 0.3);
            let ctx = crate::entity::ctx::PreciseCtx::new(&mut world, dolphin.id);
            assert_eq!(jump_geometry_clear(&dolphin, &ctx), expected, "yaw {yaw}");
            assert_eq!(
                motion_step(&dolphin),
                if expected { (1, 0) } else { (0, 1) }
            );
        }
    }

    /// 一个坐船的玩家：船在 (x, 64, z)、玩家是它的第一位乘客，`moving` 时最近有水平移动。
    ///
    /// A player in a boat at (x, 64, z) as its first passenger, moving horizontally when
    /// `moving`.
    fn boat_with_player(world: &mut World, player: EntityUid, x: f64, z: f64) -> EntityUid {
        let mut boat = Entity::boat(
            mc_bamboo_data::registries::entity_type::OAK_BOAT,
            Vec3::new(x, 64.0, z),
        );
        boat.passengers = vec![player].into();
        world.spawn_entity(boat)
    }

    /// `FollowPlayerRiddenEntityGoal(AbstractBoat)`：5 格内有玩家在开的船、玩家最近在水平
    /// 移动才启动；启动后先 `GO_TO_ENTITY`，玩家不再骑乘时不再继续。鹦鹉螺那一条不认船。
    ///
    /// `FollowPlayerRiddenEntityGoal(AbstractBoat)` starts only for a boat within five
    /// blocks driven by a player who moved horizontally; it begins with `GO_TO_ENTITY` and
    /// stops once the player no longer rides. The nautilus goal ignores boats.
    #[test]
    fn a_dolphin_follows_a_moving_player_driven_boat() {
        const PLAYER: EntityUid = 7;
        for (moving, distance, expected) in
            [(true, 3.0, true), (false, 3.0, false), (true, 9.0, false)]
        {
            let mut level = TestLevel::new();
            let mut player = swimmer(PLAYER, Vec3::new(0.5 + distance, 64.5, 0.5));
            player.swimming = false;
            if moving {
                player.combat.known_movement = Vec3::new(0.2, 0.0, 0.0);
            }
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let boat = boat_with_player(&mut world, PLAYER, 0.5 + distance, 0.5);
            player.combat.vehicle = Some(boat);
            drop(world);
            level.players.push(player);
            let mut world = World::new(&mut level, &mut ticks);
            let mut dolphin = Entity::by_mob_type(MobType::Dolphin, Vec3::new(0.5, 64.0, 0.5));
            dolphin.id = 900;
            let (used, nautilus_used, follow) = dolphin
                .with_mob(|me, mob| {
                    let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
                    let mut goal = DolphinGoal::FollowRidden(FollowRidden::new(RiddenKind::Boat));
                    let used = goal.can_use(me, mob, &mut ctx);
                    if used {
                        goal.start(me, mob, &mut ctx);
                    }
                    let mut other =
                        DolphinGoal::FollowRidden(FollowRidden::new(RiddenKind::Nautilus));
                    let nautilus_used = other.can_use(me, mob, &mut ctx);
                    let DolphinGoal::FollowRidden(follow) = goal else {
                        unreachable!("built above")
                    };
                    (used, nautilus_used, follow)
                })
                .expect("a dolphin is a mob");
            assert_eq!(used, expected, "moving {moving}, distance {distance}");
            assert!(!nautilus_used);
            if expected {
                assert_eq!(follow.following, Some(PLAYER));
                assert!(!follow.in_direction);
            }
        }
    }

    /// 一圈水，海豚在原点、玩家在 6 格外的游泳状态：目标是启动、给一次恩惠、
    /// 把导航指向玩家。
    ///
    /// Water all around, a dolphin at the origin and a swimming player six blocks
    /// away: the goal starts, grants one grace and points the navigation at the player.
    #[test]
    fn a_swimming_player_starts_the_goal_and_gets_grace() {
        let mut level = TestLevel::new();
        for x in -4..=10 {
            for y in 60..=68 {
                for z in -3..=3 {
                    level.set(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                }
            }
        }
        level.players.push(swimmer(77, Vec3::new(6.5, 64.0, 0.5)));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut dolphin = Entity::by_mob_type(MobType::Dolphin, Vec3::new(0.5, 64.0, 0.5));
        let outcome = dolphin
            .with_mob(|me, mob| {
                mob.air_supply = 4800;
                me.in_water = true;
                let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
                let mut goal = DolphinGoal::SwimWithPlayer { player: None };
                let started = goal.can_use(me, mob, &mut ctx);
                goal.start(me, mob, &mut ctx);
                goal.tick(me, mob, &mut ctx);
                (started, mob.look.wanted_x, mob.navigation.is_done())
            })
            .expect("a dolphin is a mob");
        assert!(
            outcome.0,
            "a swimming player within ten blocks starts the goal"
        );
        assert_eq!(outcome.1, 6.5, "the look control aims at the player");
        assert!(!outcome.2, "the navigation has a path towards the player");
        let effects = world.into_effects();
        let graces: Vec<_> = effects
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    crate::Effect::PlayerEffect {
                        effect,
                        duration: 100,
                        amplifier: 0,
                        ..
                    } if *effect == mob_effect::DOLPHINS_GRACE
                )
            })
            .collect();
        // `start` 给一次；`tick` 里 `nextInt(6)` 在测试视图恒为 0，所以再给一次。
        // One from `start`; the test view always answers 0 to `nextInt(6)`, so `tick`
        // grants another.
        assert_eq!(graces.len(), 2, "{effects:?}");
    }

    /// 不游泳的玩家不触发目标：`canUse` 要求 `isSwimming()`。
    ///
    /// A player who is not swimming does not start the goal: `canUse` requires
    /// `isSwimming()`.
    #[test]
    fn a_walking_player_does_not_start_the_goal() {
        let mut level = TestLevel::new();
        level.players.push(PlayerView {
            main_arm_right: true,
            fall_flying: false,
            shoulder_left: None,
            shoulder_right: None,
            swimming: false,
            sprinting: false,
            ..swimmer(78, Vec3::new(6.5, 64.0, 0.5))
        });
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut dolphin = Entity::by_mob_type(MobType::Dolphin, Vec3::new(0.5, 64.0, 0.5));
        let started = dolphin
            .with_mob(|me, mob| {
                let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
                let mut goal = DolphinGoal::SwimWithPlayer { player: None };
                goal.can_use(me, mob, &mut ctx)
            })
            .expect("a dolphin is a mob");
        assert!(!started);
    }
}
