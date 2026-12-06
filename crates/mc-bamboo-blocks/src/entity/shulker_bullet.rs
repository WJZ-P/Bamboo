//! 潜影弹，官方 `ShulkerBullet`（`Projectile` 的一支）。
//!
//! 一刻的顺序照 `ShulkerBullet.tick`：先 `Projectile.tick`（`hasBeenShot`、
//! `checkLeftOwner`、`Entity.baseTick`），再按 UUID 找目标：目标活着时目标速度乘 1.025
//! 夹到 [-1, 1]，实际速度往它靠 20%；没目标时吃 0.04 重力。然后沿这一刻的速度找命中、
//! 直接挪位置（`noPhysics`，不做方块碰撞），若未被弹开则命中后消失；最后朝速度方向转一半，
//! 每隔 10–50 刻或者前面挡住时沿三条轴重选一次前进方向（`selectNextMoveDirection`）。
//! 命中实体打 4 点 `mob_projectile` 并挂 200 刻漂浮；和平难度在 `checkDespawn` 里丢弃。
//!
//! The shulker bullet, vanilla `ShulkerBullet` (a `Projectile`). The tick follows
//! `ShulkerBullet.tick`: `Projectile.tick` (`hasBeenShot`, `checkLeftOwner`,
//! `Entity.baseTick`), then the target is looked up by UUID: while it lives the
//! target velocity grows by 1.025 clamped to [-1, 1] and the real velocity moves 20%
//! towards it; without one, 0.04 gravity applies. Then a hit search along this tick's
//! velocity, a raw position update (`noPhysics`, no block collision), landing and
//! discarding on an undeflected hit; finally the rotation turns halfway towards the velocity and
//! every 10-50 ticks, or when blocked ahead, a new axis-aligned heading is chosen
//! (`selectNextMoveDirection`). An entity hit deals 4 `mob_projectile` damage plus 200
//! ticks of levitation; peaceful discards it in `checkDespawn`.

use mc_bamboo_core::{Aabb, Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::registries::{mob_effect, particle_type};

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    arrow::{clip_entity, clip_including_border, player_box, resolve_owner},
    ctx::{BlockView, Command, EntityCtx},
    mob::{DamageKind, DamageSource, effects::EffectInstance, living, shulker::TargetFacts},
};
use crate::{
    World,
    game_event::{GameEvent, dispatch::EventContext},
};

/// `ShulkerBullet.SPEED`：目标速度的模长。
///
/// `ShulkerBullet.SPEED`: the length of the target velocity.
pub const SPEED: f64 = 0.15;

/// `ShulkerBullet.getDefaultGravity()`。
pub const GRAVITY: f64 = 0.04;

/// `ShulkerBullet.onHitEntity` 的伤害。
///
/// The damage of `ShulkerBullet.onHitEntity`.
pub const DAMAGE: f32 = 4.0;

/// `ShulkerBullet.onHitEntity` 给的漂浮时长。
///
/// The levitation duration from `ShulkerBullet.onHitEntity`.
pub const LEVITATION_TICKS: i32 = 200;

/// 潜影弹自己的状态。
///
/// The bullet's own state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShulkerBullet {
    /// 主人（射它的潜影贝）的实体 ID；读盘后为空，按 `owner_uuid` 再找。
    ///
    /// The owner's entity id; empty after loading until found by `owner_uuid`.
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `finalTarget` 的 UUID；找不到目标时清空。
    ///
    /// The UUID of `finalTarget`; cleared once the target is gone.
    pub target_uuid: Option<[u8; 16]>,
    /// 上次解析到的目标实体 ID，按 UUID 重找前先试它。
    ///
    /// The last resolved target entity id, tried before a UUID lookup.
    pub target: Option<EntityUid>,
    /// `currentMoveDirection`。
    pub direction: Option<Direction>,
    /// `flightSteps`。
    pub flight_steps: i32,
    /// `targetDeltaX/Y/Z`。
    pub target_delta: Vec3,
    /// `xRot`。
    pub pitch: f32,
    /// 上一次弹开本弹的实体。
    /// The last entity to deflect this bullet.
    pub last_deflected_by: Option<EntityUid>,
    /// computeSpeed 在重力和转向前记录的位置、位移。
    /// Position and displacement sampled before gravity and steering.
    pub last_known_position: Option<Vec3>,
    /// `Entity.getKnownSpeed` 返回的上一刻实际位移。
    /// The previous tick’s measured displacement from `Entity.getKnownSpeed`.
    pub known_speed: Vec3,
    pub left_owner: bool,
    pub has_been_shot: bool,
    /// `Entity.needsSync`：选了新方向就置真，到下一刻开头清掉。
    ///
    /// `Entity.needsSync`: set when a new heading is picked, cleared next tick.
    pub needs_sync: bool,
}

impl ShulkerBullet {
    pub(crate) const fn public(&self) -> ShulkerBulletPublic {
        ShulkerBulletPublic {
            owner: self.owner,
            pitch: self.pitch,
            needs_sync: self.needs_sync,
        }
    }
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShulkerBulletPublic {
    pub owner: Option<EntityUid>,
    pub pitch: f32,
    pub needs_sync: bool,
}

/// 一发潜影弹的输入：`new ShulkerBullet(level, shulker, target, attachFace.getAxis())`。
///
/// One bullet's inputs: `new ShulkerBullet(level, shulker, target, attachFace.getAxis())`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BulletShot {
    pub owner: EntityUid,
    pub owner_uuid: [u8; 16],
    /// 主人这一刻的碰撞箱，弹从它的中心出发。
    ///
    /// The owner's box this tick; the bullet starts at its centre.
    pub owner_box: Aabb,
    pub target: EntityUid,
    pub axis: Axis,
}

/// 一次命中：实体（是不是玩家）或者方块（命中点、格子、面）。
///
/// One hit: an entity (and whether it is a player) or a block (location, cell, face).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BulletHit {
    pub location: Vec3,
    pub target: Option<(EntityUid, bool)>,
    pub block: Option<crate::BlockHit>,
}

/// `AABB.getCenter()`：`Mth.lerp(0.5, min, max)`。
fn box_centre(bounds: Aabb) -> Vec3 {
    Vec3::new(
        mth::lerp(0.5, bounds.min_x, bounds.max_x),
        mth::lerp(0.5, bounds.min_y, bounds.max_y),
        mth::lerp(0.5, bounds.min_z, bounds.max_z),
    )
}

/// [`Command::ShootShulkerBullet`] 的落地：构造（实体自己的随机源先取 UUID）、
/// `snapTo(主人碰撞箱中心)`、方向设成 `UP` 再选一次方向，然后加进世界。
///
/// Landing of [`Command::ShootShulkerBullet`]: build (the bullet's own random draws
/// the UUID first), `snapTo(owner box centre)`, set the heading to `UP` and choose
/// once, then add it to the world.
pub fn spawn(world: &mut World<'_>, shot: &BulletShot) -> EntityUid {
    let start = box_centre(shot.owner_box);
    let mut entity = world.prepare_entity(Entity::new(
        EntityKind::ShulkerBullet(Box::default()),
        start,
    ));
    let target = {
        let view: &dyn BlockView = &*world;
        target_from_world(world, view, shot.target)
    };
    entity.old_position = start;
    if let EntityKind::ShulkerBullet(bullet) = &mut entity.kind {
        bullet.owner = Some(shot.owner);
        bullet.owner_uuid = Some(shot.owner_uuid);
        bullet.target = Some(shot.target);
        bullet.target_uuid = target.map(|(_, uuid)| uuid);
        bullet.direction = Some(Direction::Up);
    }
    let facts = target.map(|(facts, _)| facts);
    if let Some(mut bullet) = take(&mut entity) {
        select_next_move_direction(&mut entity, &mut bullet, Some(shot.axis), facts, &*world);
        entity.kind = EntityKind::ShulkerBullet(bullet);
    }
    world.add_prepared_entity(entity)
}

/// 把潜影弹的状态从实体上拿下来，换成一个占位（tick 期间要同时借实体和弹自己）。
///
/// Take the bullet state off the entity, leaving a placeholder (the tick borrows
/// the entity and the bullet at once).
fn take(me: &mut Entity) -> Option<Box<ShulkerBullet>> {
    match std::mem::replace(&mut me.kind, EntityKind::Tnt(super::PrimedTnt::new())) {
        EntityKind::ShulkerBullet(bullet) => Some(bullet),
        other => {
            me.kind = other;
            None
        }
    }
}

/// 在落地阶段（拿得到整个世界）按 uid 读目标的位置、尺寸和 UUID。
///
/// Read the target's position, size and UUID by uid in the landing phase.
fn target_from_world(
    world: &World<'_>,
    view: &dyn BlockView,
    uid: EntityUid,
) -> Option<(TargetFacts, [u8; 16])> {
    if let Some(player) = view.player_by_uid(uid) {
        return Some((
            TargetFacts {
                uid,
                position: player.position,
                height: player.height,
                eye_height: player.eye_height,
                alive: player.alive,
                player: true,
                spectator: player.spectator,
            },
            player.uuid.unwrap_or([0; 16]),
        ));
    }
    let public = world.level().entity_public(uid)?;
    let (_, height) = public.kind.dimensions();
    let uuid = public.uuid;
    let alive = !public.removed
        && match &public.kind {
            KindPublic::Mob(mob) => mob.is_alive(),
            _ => true,
        };
    Some((
        TargetFacts {
            uid,
            position: public.position,
            height,
            eye_height: height * 0.85,
            alive,
            player: false,
            spectator: false,
        },
        uuid,
    ))
}

/// `ShulkerBullet.selectNextMoveDirection`：离目标格还远时，在不和当前轴相同的两条轴
/// 上挑朝目标、前面空着的方向（都没有就乱选、最多重抽 5 次找空格）；然后把目标速度设成
/// 指向「自己 + 方向」（近时指向目标格）的 0.15 长向量，再抽下一次换向的刻数。
///
/// `ShulkerBullet.selectNextMoveDirection`: while far from the target cell, pick a
/// direction towards it with free space ahead on the axes other than the current one
/// (or a random one, redrawing up to 5 times for a free cell); then aim the 0.15-long
/// target velocity at "self + direction" (or the target cell when close) and draw the
/// ticks until the next change.
fn select_next_move_direction(
    me: &mut Entity,
    bullet: &mut ShulkerBullet,
    axis: Option<Axis>,
    target: Option<TargetFacts>,
    view: &dyn BlockView,
) {
    let mut height = 0.5;
    let goal = match target {
        None => me.block_position().below(),
        Some(target) => {
            height = f64::from(target.height) * 0.5;
            BlockPos::containing(Vec3::new(
                target.position.x,
                target.position.y + height,
                target.position.z,
            ))
        }
    };
    let mut tx = f64::from(goal.x) + 0.5;
    let mut ty = f64::from(goal.y) + height;
    let mut tz = f64::from(goal.z) + 0.5;
    let mut direction = None;
    if !super::mob::goals::closer_to_center_than(goal, me.position, 2.0) {
        let pos = me.block_position();
        let mut options = Vec::new();
        let empty = |cell: BlockPos| view.block_state(cell).is_air();
        if axis != Some(Axis::X) {
            if pos.x < goal.x && empty(pos.relative(Direction::East)) {
                options.push(Direction::East);
            } else if pos.x > goal.x && empty(pos.relative(Direction::West)) {
                options.push(Direction::West);
            }
        }
        if axis != Some(Axis::Y) {
            if pos.y < goal.y && empty(pos.relative(Direction::Up)) {
                options.push(Direction::Up);
            } else if pos.y > goal.y && empty(pos.relative(Direction::Down)) {
                options.push(Direction::Down);
            }
        }
        if axis != Some(Axis::Z) {
            if pos.z < goal.z && empty(pos.relative(Direction::South)) {
                options.push(Direction::South);
            } else if pos.z > goal.z && empty(pos.relative(Direction::North)) {
                options.push(Direction::North);
            }
        }
        // `Direction.getRandom(random)` 不管有没有候选都先抽一次。
        // `Direction.getRandom(random)` is drawn whether or not there are candidates.
        let mut chosen = Direction::ALL[me.random.next_int_bounded(6) as usize];
        if options.is_empty() {
            let mut tries = 5;
            while !empty(pos.relative(chosen)) && tries > 0 {
                chosen = Direction::ALL[me.random.next_int_bounded(6) as usize];
                tries -= 1;
            }
        } else {
            chosen = options[me.random.next_int_bounded(options.len() as i32) as usize];
        }
        let (sx, sy, sz) = chosen.normal();
        tx = me.position.x + f64::from(sx);
        ty = me.position.y + f64::from(sy);
        tz = me.position.z + f64::from(sz);
        direction = Some(chosen);
    }
    bullet.direction = direction;
    let dx = tx - me.position.x;
    let dy = ty - me.position.y;
    let dz = tz - me.position.z;
    let distance = (dx * dx + dy * dy + dz * dz).sqrt();
    bullet.target_delta = if distance == 0.0 {
        Vec3::default()
    } else {
        Vec3::new(
            dx / distance * SPEED,
            dy / distance * SPEED,
            dz / distance * SPEED,
        )
    };
    bullet.needs_sync = true;
    bullet.flight_steps = 10 + me.random.next_int_bounded(5) * 10;
}

/// `ShulkerBullet.checkDespawn`：和平难度直接丢弃。
///
/// `ShulkerBullet.checkDespawn`: discarded on peaceful.
pub(crate) fn check_despawn(me: &mut Entity, view: &dyn BlockView) {
    if view.difficulty() == 0 {
        me.discard();
    }
}

/// `ShulkerBullet.tick`。
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    // `ServerLevel.tick` 在 tick 之前先 `checkDespawn`。
    // `ServerLevel.tick` runs `checkDespawn` ahead of the tick.
    check_despawn(me, ctx.blocks());
    if me.removed {
        return;
    }
    let Some(mut bullet) = take(me) else {
        return;
    };
    bullet.known_speed = me.position.subtract(
        bullet
            .last_known_position
            .replace(me.position)
            .unwrap_or(me.position),
    );
    bullet.needs_sync = false;
    projectile_tick(me, &mut bullet, ctx);
    base_tick(me, ctx);
    let target = resolve_target(&mut bullet, ctx);
    if target.is_none() {
        bullet.target_uuid = None;
        bullet.target = None;
    }
    match target {
        Some(target) if target.alive && !(target.player && target.spectator) => {
            let clamp = |value: f64| mth::clamp(value * 1.025, -1.0, 1.0);
            bullet.target_delta = Vec3::new(
                clamp(bullet.target_delta.x),
                clamp(bullet.target_delta.y),
                clamp(bullet.target_delta.z),
            );
            let delta = me.delta;
            me.delta = delta.add(Vec3::new(
                (bullet.target_delta.x - delta.x) * 0.2,
                (bullet.target_delta.y - delta.y) * 0.2,
                (bullet.target_delta.z - delta.z) * 0.2,
            ));
        }
        _ => me.delta = me.delta.add(Vec3::new(0.0, -GRAVITY, 0.0)),
    }
    let movement = me.delta;
    me.kind = EntityKind::ShulkerBullet(bullet);
    let EntityKind::ShulkerBullet(bullet) = &me.kind else {
        return;
    };
    let hit = find_hit(me, bullet, ctx, movement);
    me.position = me.position.add(movement);
    // `ShulkerBullet.tick`：`setPos` 之后 `applyEffectsFromBlocks()`，若本刻碰到传送门
    // 立刻 `handlePortal()`；先放回 `kind` 才能用潜影弹自己的碰撞箱和传送门冷却。
    // `ShulkerBullet.tick`: `applyEffectsFromBlocks()` after `setPos`, then `handlePortal()`
    // immediately if inside a portal this tick; restore `kind` first for the bullet's own box
    // and portal delay.
    let triggers = me.apply_effects_along(ctx.blocks(), me.old_position);
    triggers.emit(me, ctx);
    let transiting = me
        .portal_process
        .is_some_and(|process| process.inside_this_tick)
        && me.handle_portal(ctx, crate::portal_travel::DelayKind::Projectile);
    if transiting {
        return;
    }
    if let Some(hit) = hit
        && !me.removed
    {
        let deflector = hit.target.and_then(|(uid, player)| {
            if player { return None; }
            ctx.other(uid).filter(|other| matches!(&other.kind, KindPublic::Mob(mob) if mob.mob_type.deflects_projectiles()))
        });
        if let Some(other) = deflector {
            if let EntityKind::ShulkerBullet(bullet) = &mut me.kind
                && bullet.last_deflected_by != Some(other.uid)
            {
                bullet.last_deflected_by = Some(other.uid);
                bullet.needs_sync = true;
                me.delta = me.delta.scale(-0.5);
                me.y_rot += 170.0 + me.random.next_float() * 20.0;
                ctx.emit(Command::BreezeDeflectSound(other.position), me);
            }
        } else {
            ctx.emit(Command::ShulkerBulletHit(hit), me);
            me.removed = true;
        }
    }
    let Some(mut bullet) = take(me) else {
        return;
    };
    rotate_towards_movement(me, &mut bullet);
    if let Some(target) = target {
        let view = ctx.blocks();
        if bullet.flight_steps > 0 {
            bullet.flight_steps -= 1;
            if bullet.flight_steps == 0 {
                let axis = bullet.direction.map(Direction::axis);
                select_next_move_direction(me, &mut bullet, axis, Some(target), view);
            }
        }
        if let Some(direction) = bullet.direction {
            let pos = me.block_position();
            let axis = direction.axis();
            if can_stand_on(view, me, pos.relative(direction)) {
                select_next_move_direction(me, &mut bullet, Some(axis), Some(target), view);
            } else {
                let at = BlockPos::containing(target.position);
                let aligned = match axis {
                    Axis::X => pos.x == at.x,
                    Axis::Z => pos.z == at.z,
                    Axis::Y => pos.y == at.y,
                };
                if aligned {
                    select_next_move_direction(me, &mut bullet, Some(axis), Some(target), view);
                }
            }
        }
    }
    me.kind = EntityKind::ShulkerBullet(bullet);
}

/// `Level.loadedAndEntityCanStandOn(pos, this)`：已加载、碰撞形状的顶面是整面。
///
/// `Level.loadedAndEntityCanStandOn(pos, this)`: loaded and the collision shape's top
/// face is full.
fn can_stand_on(view: &dyn BlockView, me: &Entity, pos: BlockPos) -> bool {
    super::mob::shulker::entity_can_stand_on_face(view, me.collision_context(), pos, Direction::Up)
}

/// `Projectile.tick` 在 `super.tick()` 之前的部分：第一次 tick 发 `PROJECTILE_SHOOT`
/// 游戏事件，再 `checkLeftOwner`。
///
/// The part of `Projectile.tick` before `super.tick()`: the `PROJECTILE_SHOOT` game
/// event on the first tick, then `checkLeftOwner`.
fn projectile_tick(me: &mut Entity, bullet: &mut ShulkerBullet, ctx: &mut dyn EntityCtx) {
    let owner = owner(bullet, ctx);
    bullet.owner = owner;
    if !bullet.has_been_shot {
        bullet.has_been_shot = true;
        ctx.emit(
            Command::GameEvent {
                event: GameEvent::ProjectileShoot,
                position: me.position,
                context: EventContext {
                    source_entity: owner,
                    ..Default::default()
                },
            },
            me,
        );
    }
    if !bullet.left_owner {
        let area = me
            .bounding_box()
            .expanded_towards(me.delta.x, me.delta.y, me.delta.z)
            .inflated(1.0);
        bullet.left_owner = !owner_in_range(ctx, owner, area);
    }
}

/// `Projectile.getOwner`：先用记住的实体 ID，没有就按 UUID 找。
///
/// `Projectile.getOwner`: the remembered entity id, or a lookup by UUID.
fn owner(bullet: &ShulkerBullet, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    match bullet.owner {
        Some(uid) if ctx.other(uid).is_some() || ctx.player(uid).is_some() => Some(uid),
        _ => bullet.owner_uuid.and_then(|uuid| resolve_owner(ctx, uuid)),
    }
}

/// `isOutsideOwnerCollisionRange` 取反：主人（没被移除）的碰撞箱碰到扩大的范围。
///
/// The negation of `isOutsideOwnerCollisionRange`: the owner (not removed)
/// intersects the inflated sweep.
fn owner_in_range(ctx: &dyn EntityCtx, owner: Option<EntityUid>, area: Aabb) -> bool {
    let Some(owner) = owner else {
        return false;
    };
    let mut hit = false;
    if ctx.with_other(owner, &mut |entity| {
        hit = !entity.removed && entity.bounding_box().intersects(area);
    }) {
        return hit;
    }
    ctx.blocks().for_each_player(&mut |player| {
        hit |= player.uid == owner && !player.spectator && player_box(player).intersects(area);
    });
    hit
}

/// `EntityReference.getEntity(finalTarget, level)`：先试上次的 uid，UUID 对不上再按
/// UUID 找（玩家或生物）。
///
/// `EntityReference.getEntity(finalTarget, level)`: try the last uid first and fall
/// back to a UUID lookup (player or mob).
fn resolve_target(bullet: &mut ShulkerBullet, ctx: &dyn EntityCtx) -> Option<TargetFacts> {
    let uuid = bullet.target_uuid?;
    let matches_uuid = |uid: EntityUid| {
        if let Some(player) = ctx.player(uid) {
            return player.uuid == Some(uuid);
        }
        let mut same = false;
        ctx.with_other(uid, &mut |other| {
            same = other.uuid == uuid;
        });
        same
    };
    let uid = match bullet.target {
        Some(uid) if matches_uuid(uid) => uid,
        _ => resolve_owner(ctx, uuid)?,
    };
    bullet.target = Some(uid);
    super::mob::shulker::target_facts(ctx, uid)
}

/// `Entity.baseTick` 里对潜影弹有用的部分：流体状态、着火倒计时、掉出世界。
///
/// The parts of `Entity.baseTick` that matter for a bullet: fluids, the fire
/// countdown and falling out of the world.
fn base_tick(me: &mut Entity, ctx: &dyn EntityCtx) {
    let blocks = ctx.blocks();
    me.update_projectile_fluid(blocks);
    if me.remaining_fire_ticks > 0 {
        me.remaining_fire_ticks -= 1;
    }
    if me.position.y < f64::from(blocks.min_y() - 64) {
        me.removed = true;
    }
    me.first_tick = false;
}

/// `ProjectileUtil.getHitResultOnMoveVector(this, this::canHitEntity)`：方块按 `COLLIDER`
/// 裁剪（含世界边界），再在裁剪后的线段上找放大 `computeMargin` 的碰撞箱里最近的生物或
/// 玩家。离开主人之前不打主人；`noPhysics` 的实体（别的潜影弹）打不到。
///
/// Clip blocks with `COLLIDER` (and the world border), then find the nearest mob or
/// player whose box, inflated by `computeMargin`, the clipped segment enters. The
/// owner is skipped until the bullet has left it; `noPhysics` entities (other
/// bullets) cannot be hit.
fn find_hit(
    me: &Entity,
    bullet: &ShulkerBullet,
    ctx: &dyn EntityCtx,
    movement: Vec3,
) -> Option<BulletHit> {
    let blocks = ctx.blocks();
    let from = me.position;
    let block = clip_including_border(blocks, from, from.add(movement), me.collision_context());
    let to = block.map_or(from.add(movement), |hit| hit.location);
    let area = me
        .bounding_box()
        .expanded_towards(movement.x, movement.y, movement.z)
        .inflated(1.0);
    let margin = f64::from(((me.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
    let mut best: Option<(f64, Vec3, EntityUid, bool)> = None;
    let mut consider = |uid: EntityUid, bb: Aabb, player: bool| {
        if !bullet.left_owner && bullet.owner == Some(uid) {
            return;
        }
        let Some(location) = clip_entity(bb.inflated(margin), from, to) else {
            return;
        };
        let distance = from.distance_to_sqr(location);
        if best.is_none_or(|(nearest, _, _, _)| distance < nearest) {
            best = Some((distance, location, uid, player));
        }
    };
    ctx.for_each_other_in(area, &mut |other| {
        if other.is_pickable()
            && !matches!(&other.kind, KindPublic::Mob(mob) if !mob.is_alive() || mob.no_physics)
            && !matches!(other.kind, KindPublic::ShulkerBullet(_))
        {
            consider(other.uid, other.bounding_box(), false);
        }
    });
    blocks.for_each_player(&mut |player| {
        let bb = player_box(player);
        if player.alive && !player.spectator && bb.intersects(area) {
            consider(player.uid, bb, true);
        }
    });
    match (best, block) {
        (Some((_, location, uid, player)), _) => Some(BulletHit {
            location,
            target: Some((uid, player)),
            block: None,
        }),
        (None, Some(hit)) => Some(BulletHit {
            location: hit.location,
            target: None,
            block: Some(hit),
        }),
        (None, None) => None,
    }
}

/// `ProjectileUtil.rotateTowardsMovement(this, 0.5F)`：先把上一刻角度平移到目标角度的
/// [-180, 180) 邻域，再按 0.5 插值。
///
/// `ProjectileUtil.rotateTowardsMovement(this, 0.5F)`: shift last tick's angle into
/// the target's [-180, 180) neighbourhood, then lerp by 0.5.
fn rotate_towards_movement(me: &mut Entity, bullet: &mut ShulkerBullet) {
    let movement = me.delta;
    if movement.length_sqr() == 0.0 {
        return;
    }
    let horizontal = (movement.x * movement.x + movement.z * movement.z).sqrt();
    let deg = |radians: f64| (radians * 57.295_776_367_187_5) as f32;
    let yaw = deg(mth::atan2(movement.z, movement.x)) + 90.0;
    let pitch = deg(mth::atan2(horizontal, movement.y)) - 90.0;
    let near = |old: f32, target: f32| {
        let mut value = old;
        while target - value < -180.0 {
            value -= 360.0;
        }
        while target - value >= 180.0 {
            value += 360.0;
        }
        value
    };
    let old_pitch = near(bullet.pitch, pitch);
    let old_yaw = near(me.y_rot, yaw);
    bullet.pitch = mth::lerp_f32(0.5, old_pitch, pitch);
    me.y_rot = mth::lerp_f32(0.5, old_yaw, yaw);
}

/// [`Command::ShulkerBulletHit`] 的落地：`Projectile.onHit` 分派到 `onHitEntity`
/// （4 点 `mob_projectile`，活体挂 200 刻漂浮）或 `onHitBlock`（爆炸粒子和命中音效），
/// 发 `PROJECTILE_LAND`，再 `destroy()`（`ENTITY_DAMAGE` 游戏事件）。
///
/// Landing of [`Command::ShulkerBulletHit`]: `Projectile.onHit` dispatches to
/// `onHitEntity` (4 `mob_projectile` damage plus 200 ticks of levitation on living
/// targets) or `onHitBlock` (explosion particles and the hit sound), posts
/// `PROJECTILE_LAND`, then `destroy()` (the `ENTITY_DAMAGE` game event).
pub(crate) fn hit(me: &Entity, world: &mut World<'_>, hit: BulletHit) {
    let EntityKind::ShulkerBullet(bullet) = &me.kind else {
        return;
    };
    if let Some((target, player)) = hit.target {
        super::throwable_hit::redirect(me, world, target);
        let owner = bullet
            .owner
            .and_then(|uid| world.level().entity_public(uid))
            .filter(|owner| matches!(owner.kind, KindPublic::Mob(_)));
        let mut source = DamageSource {
            direct: Some(me.id),
            position: Some(me.position),
            projectile_motion: Some(me.delta),
            scale_when_non_player: owner.is_some(),
            post_attack: super::mob::PostAttack::OnHurt,
            ..DamageSource::environment(DamageKind::MobProjectile)
        };
        if let Some(owner) = &owner
            && let KindPublic::Mob(owner_mob) = &owner.kind
        {
            source.attacker = Some(owner.uid);
            source.attacker_uuid = Some(owner.uuid);
            source.attacker_type = Some(owner_mob.mob_type.entity_type());
        }
        if let Some(shooter) = bullet.owner.and_then(|uid| world.level().player_view(uid)) {
            source.attacker = Some(shooter.uid);
            source.attacker_is_player = true;
            source.creative_player = shooter.creative;
            source.attacker_uuid = shooter.uuid;
            source.attacker_type = Some(mc_bamboo_data::registries::entity_type::PLAYER);
        }
        let hurt = if player {
            world.hurt_player_from_mob(target, source, DAMAGE, owner.as_ref())
        } else {
            match world.level().entity_public(target).map(|p| p.kind) {
                Some(KindPublic::Boat(_) | KindPublic::Minecart(_)) => {
                    hurt_vehicle(world, target, &source)
                }
                Some(
                    KindPublic::Painting(_)
                    | KindPublic::ItemFrame(_)
                    | KindPublic::Cushion(_)
                    | KindPublic::LeashKnot { .. },
                ) => world.hurt_hanging(
                    target,
                    super::hanging::HangingHurt::from_damage_kind(
                        source.kind,
                        source.creative_player,
                        source.scale_when_non_player,
                    )
                    .with_source(source.attacker),
                ),
                _ => world.hurt_mob(target, source, DAMAGE),
            }
        };
        if hurt {
            // 先 `EnchantmentHelper.doPostAttackEffects`（被打者的荆棘反打发射它的潜影贝或
            // 玩家；没有主人时没有攻击者），再挂漂浮。
            // `EnchantmentHelper.doPostAttackEffects` first (the victim's Thorns hits the
            // shulker or player that fired it; without an owner there is no attacker), then
            // the levitation.
            let victim = if player {
                super::post_attack::Victim::Player(target)
            } else {
                super::post_attack::Victim::Mob(target)
            };
            super::post_attack::after_world_hit(world, None, victim, &source);
            if player {
                world.give_player_effect(
                    target,
                    EffectInstance::with_amplifier(mob_effect::LEVITATION, LEVITATION_TICKS, 0),
                );
            } else {
                world.with_entity_mut(target, &mut |entity| {
                    entity.with_mob(|_, mob| {
                        living::add_effect(
                            mob,
                            EffectInstance::with_amplifier(
                                mob_effect::LEVITATION,
                                LEVITATION_TICKS,
                                0,
                            ),
                        );
                    });
                });
            }
        }
        super::throwable_hit::land_on_entity(me, world, hit.location, bullet.owner);
    } else if let Some(block) = hit.block {
        super::throwable_hit::hit_block(me, world, block, bullet.owner);
        // `ShulkerBullet.onHitBlock`：`sendParticles(EXPLOSION, x, y, z, 2, 0.2, 0.2, 0.2, 0)`
        // 和 `SHULKER_BULLET_HIT`。
        // `ShulkerBullet.onHitBlock`: `sendParticles(EXPLOSION, x, y, z, 2, 0.2, 0.2, 0.2, 0)`
        // and `SHULKER_BULLET_HIT`.
        world.push_effect(crate::Effect::Particles {
            particle: particle_type::EXPLOSION,
            position: me.position,
            offset: Vec3::new(0.2, 0.2, 0.2),
            speed: 0.0,
            count: 2,
        });
        play_sound(world, me.position, "minecraft:entity.shulker_bullet.hit");
        super::throwable_hit::land_on_block(me, world, block, bullet.owner);
    }
    destroy_event(world, me.id, me.position);
}

/// 载具在累计伤害超过 40 时解体，正好 40 时只晃动。
/// Vehicles shake at forty accumulated damage and break above it.
fn hurt_vehicle(world: &mut World<'_>, uid: EntityUid, source: &DamageSource) -> bool {
    let mut destroy = false;
    let mut position = None;
    world.with_entity_mut(uid, &mut |entity| {
        let (dir, time, damage) = match &mut entity.kind {
            EntityKind::Boat(boat) if !boat.invulnerable || source.creative_player => {
                (&mut boat.hurt_dir, &mut boat.hurt_time, &mut boat.damage)
            }
            EntityKind::Minecart(cart) if !cart.invulnerable || source.creative_player => {
                (&mut cart.hurt_dir, &mut cart.hurt_time, &mut cart.damage)
            }
            _ => return,
        };
        position = Some(entity.position);
        *dir = -*dir;
        *time = 10;
        *damage += DAMAGE * 10.0;
        destroy = source.creative_player || *damage > 40.0;
    });
    let Some(position) = position else {
        return false;
    };
    world.game_event(
        GameEvent::EntityDamage,
        position,
        EventContext {
            source_entity: source.attacker,
            ..Default::default()
        },
    );
    if !destroy {
        return true;
    }
    world.unpack_entity_container_loot_table(uid);
    let mut drops = Vec::new();
    let mut leash = None;
    let mut killed = false;
    let drop_item = world.block_game_rules().entity_drops && !source.creative_player;
    world.with_entity_mut(uid, &mut |entity| {
        match &entity.kind {
            EntityKind::Boat(boat) => {
                if drop_item {
                    drops.push(boat.drop_stack());
                }
                if let Some(chest) = &boat.chest {
                    drops.extend(chest.items.iter().filter(|s| !s.is_empty()).cloned());
                }
            }
            EntityKind::Minecart(cart) => {
                if !source.creative_player
                    && cart.kind() == super::minecart::MinecartKind::Tnt
                    && (entity.delta.x * entity.delta.x + entity.delta.z * entity.delta.z)
                        >= f64::from(0.01_f32)
                {
                    if let EntityKind::Minecart(cart) = &mut entity.kind
                        && cart.fuse < 0
                    {
                        cart.fuse =
                            entity.random.next_int_bounded(20) + entity.random.next_int_bounded(20);
                    }
                    return;
                }
                if drop_item {
                    drops.push(cart.drop_stack());
                }
                drops.extend(cart.items.iter().filter(|s| !s.is_empty()).cloned());
            }
            _ => return,
        }
        leash = entity
            .with_leashable(|me, data| super::mob::leash::begin_drop_leash(me, data))
            .flatten();
        entity.discard();
        killed = !source.creative_player;
    });
    if killed {
        world.game_event(
            GameEvent::EntityDie,
            position,
            EventContext {
                source_entity: Some(uid),
                ..Default::default()
            },
        );
    }
    for stack in drops {
        world.spawn_at_location(position, stack);
    }
    if let Some(leash) = leash {
        super::mob::leash::finish_drop_leash(world, leash);
    }
    true
}

/// `destroy()` 的游戏事件：`ENTITY_DAMAGE` 发在当前位置。
///
/// The game event of `destroy()`: `ENTITY_DAMAGE` at the current position.
fn destroy_event(world: &mut World<'_>, uid: EntityUid, position: Vec3) {
    world.game_event(
        GameEvent::EntityDamage,
        position,
        EventContext {
            source_entity: Some(uid),
            ..Default::default()
        },
    );
}

/// 敌对音源的音效，`Entity.playSound`：潜影弹的 `getSoundSource()` 是 HOSTILE。
///
/// A hostile-source sound via `Entity.playSound`: the bullet's `getSoundSource()` is
/// HOSTILE.
fn play_sound(world: &mut World<'_>, position: Vec3, sound: &'static str) {
    world.play_sound(
        position,
        mc_bamboo_data::sounds::sound_event(sound),
        mc_bamboo_data::sounds::HOSTILE,
        1.0,
        1.0,
        false,
    );
}

/// `ShulkerBullet.hurtServer`：任何伤害都放 `SHULKER_BULLET_HURT`、15 个暴击粒子，
/// 然后 `destroy()`，返回真。
///
/// `ShulkerBullet.hurtServer`: any damage plays `SHULKER_BULLET_HURT`, sends 15 crit
/// particles, then `destroy()`, returning true.
pub fn hurt(world: &mut World<'_>, uid: EntityUid) -> bool {
    let mut found = None;
    world.with_entity_mut(uid, &mut |entity| {
        if matches!(entity.kind, EntityKind::ShulkerBullet(_)) && !entity.removed {
            found = Some(entity.position);
            entity.discard();
        }
    });
    let Some(position) = found else {
        return false;
    };
    play_sound(world, position, "minecraft:entity.shulker_bullet.hurt");
    world.push_effect(crate::Effect::Particles {
        particle: particle_type::CRIT,
        position,
        offset: Vec3::new(0.2, 0.2, 0.2),
        speed: 0.0,
        count: 15,
    });
    destroy_event(world, uid, position);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 离目标很远时目标速度是指向新方向的 0.15 长度向量，抽到的换向刻数在 10–50 之间。
    ///
    /// Far from the target the target velocity is 0.15 long towards the new heading,
    /// and the drawn step count lies in 10-50.
    #[test]
    fn steering_picks_an_axis_towards_the_target() {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::default();
        let world = World::new(&mut level, &mut ticks);
        let mut me = Entity::new(
            EntityKind::ShulkerBullet(Box::default()),
            Vec3::new(0.5, 64.5, 0.5),
        );
        let mut bullet = ShulkerBullet::default();
        let target = TargetFacts {
            uid: 7,
            position: Vec3::new(10.5, 64.0, 0.5),
            height: 1.8,
            eye_height: 1.62,
            alive: true,
            player: true,
            spectator: false,
        };
        select_next_move_direction(&mut me, &mut bullet, Some(Axis::Y), Some(target), &world);
        let length = (bullet.target_delta.x.powi(2)
            + bullet.target_delta.y.powi(2)
            + bullet.target_delta.z.powi(2))
        .sqrt();
        assert!((length - SPEED).abs() < 1.0e-9);
        assert!((10..=50).contains(&bullet.flight_steps));
        assert_eq!(bullet.flight_steps % 10, 0);
        assert!(bullet.needs_sync);
        // 竖直轴被排除，只剩朝东一个候选。
        // The vertical axis is excluded, leaving east as the only candidate.
        assert_eq!(bullet.direction, Some(Direction::East));
    }
}
