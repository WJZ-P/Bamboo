//! 十一个阶段，官方 `phases.*`：`EnderDragonPhaseManager.setPhase`（同阶段不换；旧阶段
//! `end()`、写 `DATA_PHASE`、新阶段 `begin()`）和每个阶段的 `doServerTick`、目标点、
//! 速度、转向、受伤修正。阶段实例官方懒建后一直复用，字段跨 `setPhase` 保留，这里
//! 十一份状态一直在。
//!
//! The eleven phases, vanilla `phases.*`. Instances are reused, so their
//! fields survive `setPhase`; all eleven states live here.

use mc_bamboo_core::{BlockPos, Vec3, mth};

use super::{
    DEG, DragonState, HEAD,
    path::{self, DragonPath},
};
use crate::entity::{
    Entity, EntityUid,
    ctx::{Command, EntityCtx, PlayerView},
    dragon_fireball::DragonFireballShot,
    mob::{DamageKind, DamageSource, Mob, goals, living},
};

pub const HOLDING_PATTERN: i32 = 0;
pub const STRAFE_PLAYER: i32 = 1;
pub const LANDING_APPROACH: i32 = 2;
pub const LANDING: i32 = 3;
pub const TAKEOFF: i32 = 4;
pub const SITTING_FLAMING: i32 = 5;
pub const SITTING_SCANNING: i32 = 6;
pub const SITTING_ATTACKING: i32 = 7;
pub const CHARGING_PLAYER: i32 = 8;
pub const DYING: i32 = 9;
pub const HOVERING: i32 = 10;
/// `EnderDragonPhase.getCount()`。
const COUNT: i32 = 11;

/// `EnderDragonPhase.getById`：越界的编号当 `HOLDING_PATTERN`。
pub fn by_id(id: i32) -> i32 {
    if (0..COUNT).contains(&id) {
        id
    } else {
        HOLDING_PATTERN
    }
}

/// 扫射的目标（官方拿着玩家对象；玩家走了以后还按最后的样子算）。
///
/// The strafe target; vanilla keeps the player object, so a player who left
/// is still read as last seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrafeTarget {
    pub uid: EntityUid,
    pub position: Vec3,
    pub height: f32,
    pub eye_height: f32,
}

impl StrafeTarget {
    fn of(player: &PlayerView) -> Self {
        Self {
            uid: player.uid,
            position: player.position,
            height: player.height,
            eye_height: player.eye_height,
        }
    }
}

/// `DragonHoldingPatternPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Holding {
    pub path: Option<DragonPath>,
    pub target: Option<Vec3>,
    pub clockwise: bool,
}

/// `DragonStrafePlayerPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strafe {
    pub fireball_charge: i32,
    pub path: Option<DragonPath>,
    pub target: Option<Vec3>,
    pub attack_target: Option<StrafeTarget>,
    pub clockwise: bool,
}

/// `DragonLandingApproachPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Approach {
    pub path: Option<DragonPath>,
    pub target: Option<Vec3>,
}

/// `DragonTakeoffPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Takeoff {
    pub first_tick: bool,
    pub path: Option<DragonPath>,
    pub target: Option<Vec3>,
}

/// `DragonSittingFlamingPhase`：喷出去的龙息云只记「还在不在」，云上标了是这条龙喷的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flaming {
    pub flame_ticks: i32,
    pub flame_count: i32,
    pub flame: bool,
}

/// `DragonChargePlayerPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Charge {
    pub target: Option<Vec3>,
    pub time_since_charge: i32,
}

/// `DragonDeathPhase`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dying {
    pub target: Option<Vec3>,
    pub time: i32,
}

/// 十一个阶段实例。
///
/// The eleven phase instances.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Phases {
    pub holding: Holding,
    pub strafe: Strafe,
    pub approach: Approach,
    /// `DragonLandingPhase.targetLocation`。
    pub landing: Option<Vec3>,
    pub takeoff: Takeoff,
    pub flaming: Flaming,
    /// `DragonSittingScanningPhase.scanningTime`。
    pub scanning_time: i32,
    /// `DragonSittingAttackingPhase.attackingTicks`。
    pub attacking_ticks: i32,
    pub charge: Charge,
    pub dying: Dying,
    /// `DragonHoverPhase.targetLocation`。
    pub hover: Option<Vec3>,
}

/// `isSitting()`：三个坐着的阶段和悬停。
pub fn is_sitting(phase: i32) -> bool {
    matches!(
        phase,
        SITTING_FLAMING | SITTING_SCANNING | SITTING_ATTACKING | HOVERING
    )
}

/// `getFlySpeed()`。
pub fn fly_speed(phase: i32) -> f32 {
    match phase {
        LANDING => 1.5,
        CHARGING_PLAYER | DYING => 3.0,
        HOVERING => 1.0,
        _ => 0.6,
    }
}

/// `getTurnSpeed()`：降落时 `min(h+1, 40)/(h+1)`，其余 `0.7/min(h+1, 40)/(h+1)`。
pub fn turn_speed(phase: i32, delta: Vec3) -> f32 {
    let speed = ((delta.x * delta.x + delta.z * delta.z).sqrt() as f32) + 1.0;
    let capped = mth::java_min_f32(speed, 40.0);
    if phase == LANDING {
        capped / speed
    } else {
        0.7 / capped / speed
    }
}

/// `getFlyTargetLocation()`。
pub fn fly_target(state: &DragonState) -> Option<Vec3> {
    let phases = &state.phases;
    match state.phase {
        HOLDING_PATTERN => phases.holding.target,
        STRAFE_PLAYER => phases.strafe.target,
        LANDING_APPROACH => phases.approach.target,
        LANDING => phases.landing,
        TAKEOFF => phases.takeoff.target,
        CHARGING_PLAYER => phases.charge.target,
        DYING => phases.dying.target,
        HOVERING => phases.hover,
        _ => None,
    }
}

/// `begin()`。
fn begin(phases: &mut Phases, phase: i32) {
    match phase {
        HOLDING_PATTERN => {
            phases.holding.path = None;
            phases.holding.target = None;
        }
        STRAFE_PLAYER => {
            phases.strafe.fireball_charge = 0;
            phases.strafe.target = None;
            phases.strafe.path = None;
            phases.strafe.attack_target = None;
        }
        LANDING_APPROACH => {
            phases.approach.path = None;
            phases.approach.target = None;
        }
        LANDING => phases.landing = None,
        TAKEOFF => {
            phases.takeoff.first_tick = true;
            phases.takeoff.path = None;
            phases.takeoff.target = None;
        }
        SITTING_FLAMING => {
            phases.flaming.flame_ticks = 0;
            phases.flaming.flame_count += 1;
        }
        SITTING_SCANNING => phases.scanning_time = 0,
        SITTING_ATTACKING => phases.attacking_ticks = 0,
        CHARGING_PLAYER => {
            phases.charge.target = None;
            phases.charge.time_since_charge = 0;
        }
        DYING => {
            phases.dying.target = None;
            phases.dying.time = 0;
        }
        HOVERING => phases.hover = None,
        _ => {}
    }
}

/// `setPhase`，不在实体 tick 里（读档、龙战生成）：旧阶段的 `end()` 只有喷火会动世界，
/// 刚造出来的龙没有喷出去的云。
///
/// `setPhase` outside the entity tick (loading, the fight's spawn).
pub fn set_phase_quiet(state: &mut DragonState, phase: i32) {
    if state.phase == phase {
        return;
    }
    if state.phase == SITTING_FLAMING {
        state.phases.flaming.flame = false;
    }
    state.phase = phase;
    begin(&mut state.phases, phase);
}

/// `EnderDragonPhaseManager.setPhase`：同阶段不换；旧阶段 `end()`（喷火阶段收回龙息云）；
/// 写 `DATA_PHASE`；新阶段 `begin()`。
///
/// `EnderDragonPhaseManager.setPhase`.
pub fn set_phase(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, phase: i32) {
    if mob.dragon.phase == phase {
        return;
    }
    if mob.dragon.phase == STRAFE_PLAYER
        && crate::entity::hooks::active(crate::entity::hooks::TARGET)
        && crate::entity::hooks::rejects_target(
            mob.dragon.phases.strafe.attack_target.map(|t| t.uid),
            None,
        )
    {
        return;
    }
    if mob.dragon.phase == SITTING_FLAMING && mob.dragon.phases.flaming.flame {
        mob.dragon.phases.flaming.flame = false;
        ctx.emit(Command::DiscardDragonFlame { dragon: me.id }, me);
    }
    mob.dragon.phase = phase;
    begin(&mut mob.dragon.phases, phase);
}

/// `onHurt(source, damage)`：坐着的三个阶段（不含悬停）里，直接打来的是箭或风弹时点着它、
/// 伤害归零。
///
/// `onHurt(source, damage)`.
pub fn on_hurt(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    source: &DamageSource,
    amount: f32,
) -> f32 {
    if !matches!(
        mob.dragon.phase,
        SITTING_FLAMING | SITTING_SCANNING | SITTING_ATTACKING
    ) {
        return amount;
    }
    let Some(direct) = source.direct else {
        return amount;
    };
    use mc_bamboo_data::registries::entity_type as types;
    // `instanceof AbstractArrow`（箭、光灵箭、三叉戟）或 `instanceof WindCharge`（玩家的风弹，
    // 旋风人的不算）。
    let arrow_or_charge = match source.direct_type() {
        Some(kind) => matches!(
            kind,
            types::ARROW | types::SPECTRAL_ARROW | types::TRIDENT | types::WIND_CHARGE
        ),
        None => matches!(
            source.kind,
            DamageKind::Arrow | DamageKind::Trident | DamageKind::WindCharge
        ),
    };
    if !arrow_or_charge {
        return amount;
    }
    ctx.emit(
        Command::IgniteEntity {
            target: direct,
            ticks: 20,
        },
        me,
    );
    0.0
}

/// 当前阶段的 `doServerTick`。
pub fn do_server_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    match mob.dragon.phase {
        HOLDING_PATTERN => holding_tick(me, mob, ctx),
        STRAFE_PLAYER => strafe_tick(me, mob, ctx),
        LANDING_APPROACH => approach_tick(me, mob, ctx),
        LANDING => landing_tick(me, mob, ctx),
        TAKEOFF => takeoff_tick(me, mob, ctx),
        SITTING_FLAMING => flaming_tick(me, mob, ctx),
        SITTING_SCANNING => scanning_tick(me, mob, ctx),
        SITTING_ATTACKING => {
            let ticks = mob.dragon.phases.attacking_ticks;
            mob.dragon.phases.attacking_ticks += 1;
            if ticks >= 40 {
                set_phase(me, mob, ctx, SITTING_FLAMING);
            }
        }
        CHARGING_PLAYER => charge_tick(me, mob, ctx),
        DYING => dying_tick(me, mob, ctx),
        HOVERING if mob.dragon.phases.hover.is_none() => {
            mob.dragon.phases.hover = Some(me.position);
        }
        _ => {}
    }
}

/// `distanceToSqr` 到目标；没有目标时 0。
fn target_distance(target: Option<Vec3>, me: &Entity) -> f64 {
    target.map_or(0.0, |target| target.distance_to_sqr(me.position))
}

/// 好几个阶段共用的「该换下一个路径点了」：太近（< 10）、太远（> 150）、撞了东西。
fn needs_new_target(target: Option<Vec3>, me: &Entity) -> bool {
    let distance = target_distance(target, me);
    distance < 100.0 || distance > 22_500.0 || me.horizontal_collision || me.vertical_collision
}

/// 领奖台顶上：`getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, getPodiumLocation(fightOrigin))`。
pub(super) fn podium_top(state: &DragonState, ctx: &dyn EntityCtx) -> BlockPos {
    let podium = state.fight_origin;
    let y = ctx.blocks().motion_blocking_no_leaves_y(podium);
    BlockPos::new(podium.x, y, podium.z)
}

/// `navigateToNextPathNode()`（盘旋 / 扫射 / 降落接近）：取下一个点、前进一步、
/// 高度加 `nextFloat()·20`。
fn navigate(path: &mut Option<DragonPath>, target: &mut Option<Vec3>, me: &mut Entity) {
    let Some(path) = path.as_mut() else {
        return;
    };
    if path.is_done() {
        return;
    }
    let pos = path.next_pos();
    path.advance();
    *target = Some(node_target(pos, me));
}

/// 路径点的目标位置：`do { y = pos.y + nextFloat() * 20 } while (y < pos.y)`。
fn node_target(pos: BlockPos, me: &mut Entity) -> Vec3 {
    let mut y;
    loop {
        y = f64::from(pos.y as f32 + me.random.next_float() * 20.0);
        if y >= f64::from(pos.y) {
            break;
        }
    }
    Vec3::new(f64::from(pos.x), y, f64::from(pos.z))
}

/// 绕圈的下一个点：`nextInt(8) == 0` 换方向并跳 6 个，再顺 / 逆一格；没有龙战（或者
/// `inner` 为真）时落在内圈 12..19，否则落在外圈 0..11。
fn next_ring_node(me: &mut Entity, clockwise: &mut bool, from: usize, inner: bool) -> usize {
    let mut next = from as i32;
    if me.random.next_int_bounded(8) == 0 {
        *clockwise = !*clockwise;
        next += 6;
    }
    if *clockwise {
        next += 1;
    } else {
        next -= 1;
    }
    if inner {
        next -= 12;
        next &= 7;
        next += 12;
    } else {
        next %= 12;
        if next < 0 {
            next += 12;
        }
    }
    next as usize
}

/// 最近的一名能打的玩家（`getNearestPlayer(conditions, dragon, x, y, z)`）。
/// `range` 为 0 不看距离；`line_of_sight` 走感知缓存（龙的缓存从不清空）。
fn nearest_player(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    at: Vec3,
    range: f64,
    line_of_sight: bool,
    selector: impl Fn(&PlayerView) -> bool,
) -> Option<PlayerView> {
    let view = ctx.blocks();
    let mut players = Vec::new();
    view.for_each_player(&mut |player| players.push(*player));
    let team = view.entity_team(&me.uuid);
    let mut best = -1.0_f64;
    let mut found = None;
    for player in players {
        if !player.alive || player.spectator || !selector(&player) {
            continue;
        }
        // `canAttack` = `canBeSeenAsEnemy`（创造不算）；`isAlliedTo` 同队不算。
        if player.creative || team.is_some_and(|team| player.team == Some(team)) {
            continue;
        }
        if !goals::targeting_test(me, mob, view, &player, range, line_of_sight, true) {
            continue;
        }
        let distance = player.position.distance_to_sqr(at);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(player);
        }
    }
    found
}

// ---- 盘旋 ----

fn holding_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if needs_new_target(mob.dragon.phases.holding.target, me) {
        holding_find_new_target(me, mob, ctx);
    }
}

/// `DragonHoldingPatternPhase.findNewTarget`。
fn holding_find_new_target(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let done = mob
        .dragon
        .phases
        .holding
        .path
        .as_ref()
        .is_some_and(DragonPath::is_done);
    if done {
        let podium = podium_top(&mob.dragon, ctx);
        let alive = mob.dragon.alive_crystals().unwrap_or(0);
        if me.random.next_int_bounded(alive + 3) == 0 {
            set_phase(me, mob, ctx, LANDING_APPROACH);
            return;
        }
        let at = Vec3::new(
            f64::from(podium.x),
            f64::from(podium.y),
            f64::from(podium.z),
        );
        let player = nearest_player(me, mob, ctx, at, 0.0, false, |_| true);
        let chance = match &player {
            Some(player) => dist_to_center_sqr(podium, player.position) / 512.0,
            None => 64.0,
        };
        if let Some(player) = player
            && (me.random.next_int_bounded((chance + 2.0) as i32) == 0
                || me.random.next_int_bounded(alive + 2) == 0)
        {
            strafe_player(me, mob, ctx, &player);
            return;
        }
    }
    let state = &mut mob.dragon;
    if state
        .phases
        .holding
        .path
        .as_ref()
        .is_none_or(DragonPath::is_done)
    {
        let start = path::find_closest_node_to_self(state, ctx.blocks(), me.position);
        // 字节码这里比的是 `aliveCrystals() < 0`：有龙战就一直走外圈。
        let inner = state.alive_crystals().is_none_or(|alive| alive < 0);
        let mut clockwise = state.phases.holding.clockwise;
        let end = next_ring_node(me, &mut clockwise, start, inner);
        state.phases.holding.clockwise = clockwise;
        state.phases.holding.path = path::find_path(state, start, end, None);
        if let Some(path) = &mut state.phases.holding.path {
            path.advance();
        }
    }
    let holding = &mut state.phases.holding;
    navigate(&mut holding.path, &mut holding.target, me);
}

/// `Vec3i.distToCenterSqr(Position)`。
fn dist_to_center_sqr(pos: BlockPos, at: Vec3) -> f64 {
    let dx = f64::from(pos.x) + 0.5 - at.x;
    let dy = f64::from(pos.y) + 0.5 - at.y;
    let dz = f64::from(pos.z) + 0.5 - at.z;
    dx * dx + dy * dy + dz * dz
}

/// `strafePlayer(player)`：换到扫射，再 `setTarget(player)`。
pub(super) fn strafe_player(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    player: &PlayerView,
) {
    set_phase(me, mob, ctx, STRAFE_PLAYER);
    strafe_set_target(me, mob, ctx, StrafeTarget::of(player));
}

// ---- 扫射 ----

/// `DragonStrafePlayerPhase.setTarget`：从最近的点飞到离目标最近的点，最后一段对准
/// 目标头顶 `min(0.4 + d/80 - 1, 10)` 格。
fn strafe_set_target(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    target: StrafeTarget,
) {
    let state = &mut mob.dragon;
    if crate::entity::hooks::active(crate::entity::hooks::TARGET)
        && crate::entity::hooks::rejects_target(
            state.phases.strafe.attack_target.map(|t| t.uid),
            Some(target.uid),
        )
    {
        return;
    }
    state.phases.strafe.attack_target = Some(target);
    let start = path::find_closest_node_to_self(state, ctx.blocks(), me.position);
    let end = path::find_closest_node(
        state,
        target.position.x,
        target.position.y,
        target.position.z,
    );
    let block_x = mth::floor(target.position.x);
    let block_z = mth::floor(target.position.z);
    let dx = f64::from(block_x) - me.position.x;
    let dz = f64::from(block_z) - me.position.z;
    let horizontal = (dx * dx + dz * dz).sqrt();
    let lift = (0.400_000_005_960_464_5 + horizontal / 80.0 - 1.0).min(10.0);
    let last = BlockPos::new(block_x, mth::floor(target.position.y + lift), block_z);
    state.phases.strafe.path = path::find_path(state, start, end, Some(last));
    let strafe = &mut state.phases.strafe;
    if let Some(path) = &mut strafe.path {
        path.advance();
        navigate(&mut strafe.path, &mut strafe.target, me);
    }
}

/// 扫射目标这一刻的样子：还在就读新的，走了就用最后看到的。
fn refresh_strafe_target(mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<StrafeTarget> {
    let target = mob.dragon.phases.strafe.attack_target.as_mut()?;
    if let Some(player) = ctx.blocks().player_by_uid(target.uid) {
        *target = StrafeTarget::of(&player);
    }
    Some(*target)
}

fn strafe_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let Some(target) = refresh_strafe_target(mob, ctx) else {
        tracing::warn!("Skipping player strafe phase because no player was found");
        set_phase(me, mob, ctx, HOLDING_PATTERN);
        return;
    };
    let strafe = &mut mob.dragon.phases.strafe;
    if strafe.path.as_ref().is_some_and(DragonPath::is_done) {
        let dx = target.position.x - me.position.x;
        let dz = target.position.z - me.position.z;
        let horizontal = (dx * dx + dz * dz).sqrt();
        let lift = (0.400_000_005_960_464_5 + horizontal / 80.0 - 1.0).min(10.0);
        strafe.target = Some(Vec3::new(
            target.position.x,
            target.position.y + lift,
            target.position.z,
        ));
    }
    let distance = target_distance(strafe.target, me);
    if distance < 100.0 || distance > 22_500.0 {
        strafe_find_new_target(me, mob, ctx);
    }
    let strafe = &mut mob.dragon.phases.strafe;
    if target.position.distance_to_sqr(me.position) >= 4096.0 {
        if strafe.fireball_charge > 0 {
            strafe.fireball_charge -= 1;
        }
        return;
    }
    if !has_line_of_sight(me, mob, ctx, &target) {
        let strafe = &mut mob.dragon.phases.strafe;
        if strafe.fireball_charge > 0 {
            strafe.fireball_charge -= 1;
        }
        return;
    }
    let strafe = &mut mob.dragon.phases.strafe;
    strafe.fireball_charge += 1;
    let to_target = Vec3::new(
        target.position.x - me.position.x,
        0.0,
        target.position.z - me.position.z,
    )
    .normalize();
    let facing = Vec3::new(
        f64::from(mth::sin(f64::from(me.y_rot * DEG))),
        0.0,
        f64::from(-mth::cos(f64::from(me.y_rot * DEG))),
    )
    .normalize();
    let dot = (facing.x * to_target.x + facing.y * to_target.y + facing.z * to_target.z) as f32;
    let angle = (mc_bamboo_core::jmath::acos(f64::from(dot)) * 57.295_776_367_187_5) as f32 + 0.5;
    if strafe.fireball_charge < 5 || !(0.0..10.0).contains(&angle) {
        return;
    }
    let view = Vec3::view_vector(mob.y_head_rot, mob.x_rot);
    let head = mob.dragon.parts[HEAD].position;
    let x = head.x - view.x;
    let y = head.y + f64::from(super::PART_SIZES[HEAD].1) * 0.5 + 0.5;
    let z = head.z - view.z;
    let aim = Vec3::new(
        target.position.x - x,
        target.position.y + f64::from(target.height) * 0.5 - y,
        target.position.z - z,
    );
    if !mob.silent {
        ctx.emit(
            Command::MobLevelEvent {
                event: 1017,
                pos: me.block_position(),
                data: 0,
            },
            me,
        );
    }
    ctx.emit(
        Command::ShootDragonFireball(Box::new(DragonFireballShot {
            position: Vec3::new(x, y, z),
            direction: aim.normalize(),
            owner: Some(me.id),
            owner_uuid: Some(me.uuid),
        })),
        me,
    );
    let strafe = &mut mob.dragon.phases.strafe;
    strafe.fireball_charge = 0;
    if let Some(path) = &mut strafe.path {
        while !path.is_done() {
            path.advance();
        }
    }
    set_phase(me, mob, ctx, HOLDING_PATTERN);
}

/// `LivingEntity.hasLineOfSight(target)`（不走感知缓存）：眼睛连眼睛，超过 128 格算看不见。
fn has_line_of_sight(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx, target: &StrafeTarget) -> bool {
    let from = Vec3::new(me.position.x, living::eye_y(me, mob), me.position.z);
    let to = Vec3::new(
        target.position.x,
        target.position.y + f64::from(target.eye_height),
        target.position.z,
    );
    if to.distance_to_sqr(from).sqrt() > 128.0 {
        return false;
    }
    ctx.blocks()
        .clip_collider(from, to, me.mob_collision_context(mob))
        .is_none()
}

/// `DragonStrafePlayerPhase.findNewTarget`。
fn strafe_find_new_target(me: &mut Entity, _mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let state = &mut _mob.dragon;
    if state
        .phases
        .strafe
        .path
        .as_ref()
        .is_none_or(DragonPath::is_done)
    {
        let start = path::find_closest_node_to_self(state, ctx.blocks(), me.position);
        let inner = state.alive_crystals().is_none_or(|alive| alive <= 0);
        let mut clockwise = state.phases.strafe.clockwise;
        let end = next_ring_node(me, &mut clockwise, start, inner);
        state.phases.strafe.clockwise = clockwise;
        state.phases.strafe.path = path::find_path(state, start, end, None);
        if let Some(path) = &mut state.phases.strafe.path {
            path.advance();
        }
    }
    let strafe = &mut state.phases.strafe;
    navigate(&mut strafe.path, &mut strafe.target, me);
}

// ---- 降落接近 ----

fn approach_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if needs_new_target(mob.dragon.phases.approach.target, me) {
        approach_find_new_target(me, mob, ctx);
    }
}

/// `DragonLandingApproachPhase.findNewTarget`：路径从最近的点飞到离最近玩家反方向 40 格
/// 的点（没有玩家时 (40, 领奖台高, 0)），最后一段对准领奖台顶；走完了就降落。
fn approach_find_new_target(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob
        .dragon
        .phases
        .approach
        .path
        .as_ref()
        .is_none_or(DragonPath::is_done)
    {
        let start = path::find_closest_node_to_self(&mut mob.dragon, ctx.blocks(), me.position);
        let podium = podium_top(&mob.dragon, ctx);
        let at = Vec3::new(
            f64::from(podium.x),
            f64::from(podium.y),
            f64::from(podium.z),
        );
        let player = nearest_player(me, mob, ctx, at, 0.0, false, |_| true);
        let end = match player {
            Some(player) => {
                let away = Vec3::new(player.position.x, 0.0, player.position.z).normalize();
                path::find_closest_node(&mob.dragon, -away.x * 40.0, 105.0, -away.z * 40.0)
            }
            None => path::find_closest_node(&mob.dragon, 40.0, f64::from(podium.y), 0.0),
        };
        let state = &mut mob.dragon;
        state.phases.approach.path = path::find_path(state, start, end, Some(podium));
        if let Some(path) = &mut state.phases.approach.path {
            path.advance();
        }
    }
    let approach = &mut mob.dragon.phases.approach;
    navigate(&mut approach.path, &mut approach.target, me);
    if approach.path.as_ref().is_some_and(DragonPath::is_done) {
        set_phase(me, mob, ctx, LANDING);
    }
}

// ---- 降落 ----

fn landing_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let target = match mob.dragon.phases.landing {
        Some(target) => target,
        None => {
            let podium = podium_top(&mob.dragon, ctx);
            let target = bottom_center(podium);
            mob.dragon.phases.landing = Some(target);
            target
        }
    };
    if target.distance_to_sqr(me.position) < 1.0 {
        mob.dragon.phases.flaming.flame_count = 0;
        set_phase(me, mob, ctx, SITTING_SCANNING);
    }
}

/// `Vec3.atBottomCenterOf(pos)`。
fn bottom_center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    )
}

// ---- 起飞 ----

fn takeoff_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.dragon.phases.takeoff.first_tick || mob.dragon.phases.takeoff.path.is_none() {
        mob.dragon.phases.takeoff.first_tick = false;
        takeoff_find_new_target(me, mob, ctx);
        return;
    }
    let podium = podium_top(&mob.dragon, ctx);
    if !closer_to_center_than(podium, me.position, 10.0) {
        set_phase(me, mob, ctx, HOLDING_PATTERN);
    }
}

/// `Vec3i.closerToCenterThan(position, distance)`：到格子中心的距离平方严格小于 d²。
fn closer_to_center_than(pos: BlockPos, at: Vec3, distance: f64) -> bool {
    dist_to_center_sqr(pos, at) < distance * distance
}

/// `DragonTakeoffPhase.findNewTarget`：朝头的反方向 40 格、105 高找点，飞过去。
fn takeoff_find_new_target(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let start = path::find_closest_node_to_self(&mut mob.dragon, ctx.blocks(), me.position);
    let look = head_look_vector(me, mob, ctx);
    let mut end =
        path::find_closest_node(&mob.dragon, -look.x * 40.0, 105.0, -look.z * 40.0) as i32;
    if mob.dragon.alive_crystals().is_none_or(|alive| alive <= 0) {
        end -= 12;
        end &= 7;
        end += 12;
    } else {
        end %= 12;
        if end < 0 {
            end += 12;
        }
    }
    let state = &mut mob.dragon;
    state.phases.takeoff.path = path::find_path(state, start, end as usize, None);
    let takeoff = &mut state.phases.takeoff;
    let Some(path) = &mut takeoff.path else {
        return;
    };
    path.advance();
    if path.is_done() {
        return;
    }
    let pos = path.next_pos();
    path.advance();
    takeoff.target = Some(node_target(pos, me));
}

/// `EnderDragon.getHeadLookVector(1)`：降落 / 起飞时俯仰按离领奖台的远近临时压低，
/// 坐着时临时 -45，其余就是视线（俯仰、头的偏航）。
pub(super) fn head_look_vector(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> Vec3 {
    let phase = mob.dragon.phase;
    let pitch = if phase == LANDING || phase == TAKEOFF {
        let podium = podium_top(&mob.dragon, ctx);
        let far = mth::java_max_f32(
            (dist_to_center_sqr(podium, me.position).sqrt() as f32) / 4.0,
            1.0,
        );
        let tilt = 6.0 / far;
        -tilt * 1.5 * 5.0
    } else if is_sitting(phase) {
        -45.0
    } else {
        mob.x_rot
    };
    Vec3::view_vector(mob.y_head_rot, pitch)
}

// ---- 坐着喷火 ----

fn flaming_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let flaming = &mut mob.dragon.phases.flaming;
    flaming.flame_ticks += 1;
    if flaming.flame_ticks >= 200 {
        let next = if flaming.flame_count >= 4 {
            TAKEOFF
        } else {
            SITTING_SCANNING
        };
        set_phase(me, mob, ctx, next);
        return;
    }
    if flaming.flame_ticks != 10 {
        return;
    }
    let head = mob.dragon.parts[HEAD].position;
    let direction = Vec3::new(head.x - me.position.x, 0.0, head.z - me.position.z).normalize();
    let x = head.x + direction.x * 5.0 / 2.0;
    let z = head.z + direction.z * 5.0 / 2.0;
    let head_y = head.y + f64::from(super::PART_SIZES[HEAD].1) * 0.5;
    let mut y = head_y;
    let view = ctx.blocks();
    let mut pos = BlockPos::containing(Vec3::new(x, y, z));
    while view.block_state(pos).is_air() {
        y -= 1.0;
        if y < 0.0 {
            y = head_y;
            break;
        }
        pos = BlockPos::containing(Vec3::new(x, y, z));
    }
    let y = f64::from(mth::floor(y) + 1);
    mob.dragon.phases.flaming.flame = true;
    ctx.emit(
        Command::DragonFlame {
            dragon: me.id,
            dragon_uuid: me.uuid,
            position: Vec3::new(x, y, z),
        },
        me,
    );
}

// ---- 坐着扫视 ----

fn scanning_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    mob.dragon.phases.scanning_time += 1;
    let dragon_y = me.position.y;
    let player = nearest_player(me, mob, ctx, me.position, 20.0, true, |player| {
        (player.position.y - dragon_y).abs() <= 10.0
    });
    match player {
        Some(player) => {
            if mob.dragon.phases.scanning_time > 25 {
                set_phase(me, mob, ctx, SITTING_ATTACKING);
                return;
            }
            let to_player = Vec3::new(
                player.position.x - me.position.x,
                0.0,
                player.position.z - me.position.z,
            )
            .normalize();
            let facing = Vec3::new(
                f64::from(mth::sin(f64::from(me.y_rot * DEG))),
                0.0,
                f64::from(-mth::cos(f64::from(me.y_rot * DEG))),
            )
            .normalize();
            let dot =
                (facing.x * to_player.x + facing.y * to_player.y + facing.z * to_player.z) as f32;
            let angle =
                (mc_bamboo_core::jmath::acos(f64::from(dot)) * 57.295_776_367_187_5) as f32 + 0.5;
            if angle < 0.0 || angle > 10.0 {
                let head = mob.dragon.parts[HEAD].position;
                let dx = player.position.x - head.x;
                let dz = player.position.z - head.z;
                let rotation = mth::clamp(
                    mth::wrap_degrees_f64(
                        180.0 - mth::atan2(dx, dz) * 57.295_776_367_187_5 - f64::from(me.y_rot),
                    ),
                    -100.0,
                    100.0,
                );
                mob.dragon.y_rot_a *= 0.8;
                let mut speed = ((dx * dx + dz * dz).sqrt() as f32) + 1.0;
                let raw = speed;
                if speed > 40.0 {
                    speed = 40.0;
                }
                mob.dragon.y_rot_a += rotation as f32 * (0.7 / speed / raw);
                super::set_y_rot(me, me.y_rot + mob.dragon.y_rot_a);
            }
        }
        None => {
            if mob.dragon.phases.scanning_time >= 100 {
                let charge = nearest_player(me, mob, ctx, me.position, 150.0, true, |_| true);
                set_phase(me, mob, ctx, TAKEOFF);
                if let Some(player) = charge {
                    set_phase(me, mob, ctx, CHARGING_PLAYER);
                    mob.dragon.phases.charge.target = Some(player.position);
                }
            }
        }
    }
}

// ---- 冲向玩家 ----

fn charge_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let charge = &mut mob.dragon.phases.charge;
    let Some(target) = charge.target else {
        tracing::warn!("Aborting charge player as no target was set.");
        set_phase(me, mob, ctx, HOLDING_PATTERN);
        return;
    };
    if charge.time_since_charge > 0 {
        let time = charge.time_since_charge;
        charge.time_since_charge += 1;
        if time >= 10 {
            set_phase(me, mob, ctx, HOLDING_PATTERN);
            return;
        }
    }
    if needs_new_target(Some(target), me) {
        mob.dragon.phases.charge.time_since_charge += 1;
    }
}

// ---- 死亡 ----

fn dying_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    mob.dragon.phases.dying.time += 1;
    let target = match mob.dragon.phases.dying.target {
        Some(target) => target,
        None => {
            let podium = mob.dragon.fight_origin;
            let y = ctx.blocks().motion_blocking_y(podium);
            let target = bottom_center(BlockPos::new(podium.x, y, podium.z));
            mob.dragon.phases.dying.target = Some(target);
            target
        }
    };
    mob.health = if needs_new_target(Some(target), me) {
        0.0
    } else {
        1.0
    };
}
