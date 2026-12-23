//! 随机传送：`LivingEntity.randomTeleport` 的落点判定，以及紫颂果
//! `TeleportRandomlyConsumeEffect.apply` 的取点和打包。玩家（游戏层）和狐狸（实体刻）共用。
//!
//! Random teleports: the landing check of `LivingEntity.randomTeleport` plus the target draw
//! and packing of the chorus fruit's `TeleportRandomlyConsumeEffect.apply`. Players (game
//! layer) and foxes (entity tick) share these.

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::tags::block_tags;

use super::{Mob, MobEvent, MobType};
use crate::{
    entity::{
        Entity,
        ctx::{BlockView, Command, EntityCtx},
    },
    game_event::{GameEvent, dispatch::EventContext},
    shape::{Aabb, CollisionContext},
    state::BlockState,
};

/// `TeleportRandomlyConsumeEffect.apply` 最多试几次。
///
/// How many tries `TeleportRandomlyConsumeEffect.apply` makes.
pub const CONSUME_ATTEMPTS: usize = 16;

/// 吃紫颂果时落点不能踩、包围盒里也不能有的方块（`BlockTags.CONSUMABLE_DOES_NOT_TELEPORT_TO`，
/// 原版数据里没有这个标签文件，数据包可以加）。
///
/// Blocks a consumable teleport may not land on or overlap
/// (`BlockTags.CONSUMABLE_DOES_NOT_TELEPORT_TO`; vanilla ships no file for it, data packs may).
pub fn consumable_does_not_teleport_to(state: BlockState) -> bool {
    mc_bamboo_data::in_tag(
        "minecraft:block",
        "minecraft:consumable_does_not_teleport_to",
        state.block_id() as i32,
    )
}

/// `TeleportRandomlyConsumeEffect.apply` 一次尝试想去的点：依次取 x、y、z 三个 `nextDouble`，
/// 各自 `(r - 0.5) * diameter` 加到当前位置上；y 再夹到 `[minY, minY + logicalHeight - 1]`。
///
/// One try of `TeleportRandomlyConsumeEffect.apply`: three `nextDouble`s for x, y and z in
/// turn, each adding `(r - 0.5) * diameter` to the current position; y is then clamped to
/// `[minY, minY + logicalHeight - 1]`.
pub fn consume_attempt(
    position: Vec3,
    diameter: f32,
    min_y: i32,
    logical_height: i32,
    next_double: &mut dyn FnMut() -> f64,
) -> Vec3 {
    let diameter = f64::from(diameter);
    let x = position.x + (next_double() - 0.5) * diameter;
    let top = min_y.wrapping_add(logical_height).wrapping_sub(1);
    let y = mth::clamp(
        position.y + (next_double() - 0.5) * diameter,
        f64::from(min_y),
        f64::from(top),
    );
    let z = position.z + (next_double() - 0.5) * diameter;
    Vec3::new(x, y, z)
}

/// `LivingEntity.randomTeleport(x, y, z, broadcast, predicate)` 走到 `teleportTo` 之前的判定：
/// 先把 x/z 夹进世界边界；这一列加载了才往下找，直到第一个 `#entities_can_teleport_to` 的方块
/// （每往下一格，想去的 y 也减 1）；然后 `checkPositionAndTeleport`：脚下方块不能是 `forbidden`，
/// 新包围盒没有方块碰撞（`CollisionContext.empty()`）、没有硬碰撞实体（`entity_collision`）、
/// 不含液体、也不含 `forbidden` 的方块。成功时返回落点，调用方负责真的移过去。
///
/// The checks of `LivingEntity.randomTeleport(x, y, z, broadcast, predicate)` up to
/// `teleportTo`: clamp x/z into the world border; only if that column is loaded, scan down to
/// the first `#entities_can_teleport_to` block (the wanted y drops by one per block); then
/// `checkPositionAndTeleport`: the block below may not be `forbidden`, and the new box needs
/// no block collision (`CollisionContext.empty()`), no hard-colliding entity
/// (`entity_collision`), no liquid and no `forbidden` block. Returns the landing spot; the
/// caller does the actual move.
pub fn random_teleport_target(
    view: &dyn BlockView,
    wanted: Vec3,
    bounds_at: &dyn Fn(Vec3) -> Aabb,
    entity_collision: &dyn Fn(Aabb) -> bool,
    forbidden: fn(BlockState) -> bool,
) -> Option<Vec3> {
    let clamped = view.world_border().clamp_vec3(wanted);
    let mut pos = BlockPos::containing(clamped);
    if !view.has_chunk(pos.chunk()) {
        return None;
    }
    let mut y = wanted.y;
    while pos.y > view.min_y() {
        pos.y -= 1;
        let below = view.block_state(pos);
        if below.is_tagged(block_tags::ENTITIES_CAN_TELEPORT_TO) {
            let landing = Vec3::new(clamped.x, y, clamped.z);
            return position_is_free(view, below, landing, bounds_at, entity_collision, forbidden)
                .then_some(landing);
        }
        y -= 1.0;
    }
    None
}

/// `LivingEntity.checkPositionAndTeleport` 的判定部分（`canRandomlyTeleportTo` 只有末影人覆写）。
///
/// The checks of `LivingEntity.checkPositionAndTeleport` (`canRandomlyTeleportTo` is only
/// overridden by endermen).
fn position_is_free(
    view: &dyn BlockView,
    below: BlockState,
    landing: Vec3,
    bounds_at: &dyn Fn(Vec3) -> Aabb,
    entity_collision: &dyn Fn(Aabb) -> bool,
    forbidden: fn(BlockState) -> bool,
) -> bool {
    if forbidden(below) {
        return false;
    }
    let bounds = bounds_at(landing);
    if !view
        .block_collisions(bounds, CollisionContext::Empty)
        .is_empty()
        || entity_collision(bounds)
    {
        return false;
    }
    // `containsAnyLiquid` 和 `findBlocksIn(...).filterState(predicate).anyMatched()` 都扫
    // `BlockPos.containing(min)` 到 `BlockPos.containing(max)` 的闭区间。
    // `containsAnyLiquid` and `findBlocksIn(...).filterState(predicate).anyMatched()` both scan
    // the closed box from `BlockPos.containing(min)` to `BlockPos.containing(max)`.
    let min = BlockPos::containing(Vec3::new(bounds.min_x, bounds.min_y, bounds.min_z));
    let max = BlockPos::containing(Vec3::new(bounds.max_x, bounds.max_y, bounds.max_z));
    let mut liquid = false;
    let mut blocked = false;
    for x in min.x..=max.x {
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                let cell = BlockPos::new(x, y, z);
                liquid |= !view.fluid_state(cell).is_empty();
                blocked |= forbidden(view.block_state(cell));
            }
        }
    }
    !liquid && !blocked
}

/// `BlockUtil.clampedPackDifferenceInPosition(from, to, 127, 127, 127)`：三个轴的差各夹到
/// `[-127, 127]`，加 127 后按 x、y、z 各占一个字节打进一个 int（等级事件 2017、2018 的数据）。
///
/// `BlockUtil.clampedPackDifferenceInPosition(from, to, 127, 127, 127)`: each axis difference
/// clamped to `[-127, 127]`, offset by 127 and packed one byte per axis (the data of level
/// events 2017 and 2018).
pub fn clamped_pack_difference(from: BlockPos, to: BlockPos) -> i32 {
    let axis = |from: i32, to: i32| (to.wrapping_sub(from).clamp(-127, 127) + 127) & 255;
    (axis(from.x, to.x) << 16) | (axis(from.y, to.y) << 8) | axis(from.z, to.z)
}

/// `TeleportRandomlyConsumeEffect.apply` 落到生物身上（狐狸吃紫颂果）：最多 16 次，每次先从
/// 实体随机源取三个 `nextDouble` 定目标；骑着东西就先下来；`randomTeleport` 成功后照官方顺序
/// `teleportTo`（`snapTo` 连同上一刻位置一起改）、46 号实体事件、`PathfinderMob` 停寻路，
/// 再在原位置发 `TELEPORT` 游戏事件、在新位置放声音（狐狸是 `entity.fox.teleport` /
/// NEUTRAL，别的是 `item.chorus_fruit.teleport` / PLAYERS）、按需发 2017 等级事件，最后清掉
/// 摔落距离（`resetCurrentImpulseContext` 的冲量记录 Bamboo 的生物没有建模）。
///
/// `TeleportRandomlyConsumeEffect.apply` on a mob (a fox eating chorus fruit): up to 16 tries,
/// each drawing three `nextDouble`s from the entity random for the target; a riding mob
/// dismounts first; after a successful `randomTeleport`, in vanilla order: `teleportTo`
/// (`snapTo` also moves the previous-tick position), entity event 46, `PathfinderMob`
/// navigation stop, then the `TELEPORT` game event at the old position, the sound at the new
/// one (`entity.fox.teleport` / NEUTRAL for foxes, `item.chorus_fruit.teleport` / PLAYERS
/// otherwise), level event 2017 when asked, and finally the fall distance reset (Bamboo's mobs
/// do not model the impulse record of `resetCurrentImpulseContext`).
pub(crate) fn consume_teleport(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    diameter: f32,
    directional_particles: bool,
) -> bool {
    for _ in 0..CONSUME_ATTEMPTS {
        let (min_y, logical_height) = {
            let view = ctx.blocks();
            (view.min_y(), view.dimension().logical_height)
        };
        let random = &mut me.random;
        let wanted = consume_attempt(me.position, diameter, min_y, logical_height, &mut || {
            random.next_double()
        });
        if let Some(v) = me.vehicle {
            if crate::entity::hooks::active(crate::entity::hooks::RIDE) {
                crate::entity::hooks::ride_detached(
                    me,
                    mob.mob_type.entity_type(),
                    me.id,
                    v,
                    false,
                    crate::entity::hooks::RideReason::Other,
                );
            }
            // 载具那一侧的名单和 `ENTITY_DISMOUNT` 落地时补上。
            // The vehicle side and `ENTITY_DISMOUNT` follow when the command lands.
            ctx.emit(Command::LeaveVehicle { vehicle: v }, me);
        }
        crate::entity::riding::dismount(me, None);
        let old = me.position;
        let landing = {
            let view = ctx.blocks();
            let bounds_at = |at: Vec3| me.make_bounding_box_at(at);
            let entity_collision = |bounds: Aabb| {
                let area = bounds.inflated(1.0e-7);
                let mut hit = false;
                // `Level.noCollision(AABB)`：来源为空。 / `Level.noCollision(AABB)`: no source.
                super::shulker::hard_colliders_in(&*ctx, None, area, &mut |other| {
                    hit |= other.intersects(area);
                });
                hit
            };
            random_teleport_target(
                view,
                wanted,
                &bounds_at,
                &entity_collision,
                consumable_does_not_teleport_to,
            )
        };
        let Some(landing) = landing else {
            continue;
        };
        // 插件事件（Paper 的 `EntityTeleportEvent`）：拒绝时 `randomTeleport` 当成失败，接着试
        // 下一次。
        // The plugin event: a refusal fails this `randomTeleport` and the next try follows.
        if crate::entity::hooks::rejects_teleport(me, mob.mob_type.entity_type(), landing) {
            continue;
        }
        let (y_rot, x_rot) = (me.y_rot, mob.x_rot);
        super::spawn::snap_to(me, landing, y_rot, x_rot);
        mob.events.push(MobEvent::EntityEvent { event: 46 });
        mob.navigation.stop();
        ctx.emit(
            Command::GameEvent {
                event: GameEvent::Teleport,
                position: old,
                context: EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
        if mob.mob_type == MobType::Fox {
            mob.events.push(MobEvent::Sound {
                sound: "minecraft:entity.fox.teleport",
                volume: 1.0,
                pitch: 1.0,
                position: me.position,
                hostile: false,
                seed: None,
            });
        } else {
            mob.events.push(MobEvent::PlayerSound {
                sound: "minecraft:item.chorus_fruit.teleport",
                position: me.position,
            });
        }
        if directional_particles {
            let from = BlockPos::containing(old);
            ctx.emit(
                Command::MobLevelEvent {
                    event: 2017,
                    pos: from,
                    data: clamped_pack_difference(from, me.block_position()),
                },
                me,
            );
        }
        me.fall_distance = 0.0;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 差值按轴夹到 ±127：跨 300 格也只记 127。
    /// Differences clamp to ±127 per axis: 300 blocks still pack as 127.
    #[test]
    fn pack_difference_clamps_each_axis() {
        let origin = BlockPos::new(10, 64, -5);
        assert_eq!(
            clamped_pack_difference(origin, origin),
            (127 << 16) | (127 << 8) | 127
        );
        let far = BlockPos::new(310, 60, -6);
        assert_eq!(
            clamped_pack_difference(origin, far),
            (254 << 16) | (123 << 8) | 126
        );
        let below = BlockPos::new(-290, 64, -5);
        assert_eq!(clamped_pack_difference(origin, below) >> 16, 0);
    }

    /// y 先加偏移再夹到逻辑高度以内，x / z 不夹。
    /// y is offset and then clamped to the logical height; x and z are not.
    #[test]
    fn consume_attempt_clamps_only_y() {
        let mut draws = [1.0, 0.0, 0.75].into_iter();
        let mut next = || draws.next().unwrap_or(0.5);
        let target = consume_attempt(Vec3::new(0.5, 250.0, 0.5), 16.0, -64, 384, &mut next);
        assert_eq!(target.x, 8.5);
        assert_eq!(target.y, 242.0);
        assert_eq!(target.z, 4.5);
        let mut high = [0.5, 1.0, 0.5].into_iter();
        let mut next = || high.next().unwrap_or(0.5);
        let target = consume_attempt(Vec3::new(0.5, 315.0, 0.5), 16.0, -64, 384, &mut next);
        assert_eq!(target.y, 319.0);
    }
}
