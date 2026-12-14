//! 末影龙，官方 `EnderDragon`。
//!
//! - 飞行：`aiStep` 照字节码逐步走（扇翅计时、`DragonFlightHistory`、阶段 `doServerTick`、
//!   朝目标转向和加速、`noPhysics` 的移动、八个分体定位），见 [`ai_step`]；
//! - 11 个阶段（`phases.*`）在 [`phases`]，24 个路径点和 A* 寻路在 [`path`]；
//! - 撞墙毁方块、翅膀击退、头颈伤害、水晶回血在 [`combat`]；
//! - 受伤按分体分派（头颈全额，其余 1/4 加 1），致命一击不死而是进 `DYING` 阶段，
//!   死亡动画 `tickDeath` 放经验、最后通知龙战，见 [`hurt`] / [`tick_death`]；
//! - 属性照 `createAttributes`（生命 200、镜头距离 16），尺寸 16 × 8，`isPickable` 假，
//!   `checkDespawn` 空，`canUsePortal` 假，`addEffect` 恒假；
//! - 网络编号连取 9 个：客户端把八个分体排在龙后面（`recreateFromPacket` 里 `id + i + 1`），
//!   打分体的包、箭、爆炸按这个编号找回龙和分体。
//!
//! The ender dragon, vanilla `EnderDragon`: the `aiStep` flight model, the
//! eleven phases, the 24-node path graph, wall breaking, wing knockback, head
//! damage, crystal healing, part damage dispatch, the `DYING` phase instead of
//! death and the `tickDeath` animation that awards experience and tells the
//! fight. Nine network ids: one per part after the dragon.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::registries::attribute;
use mc_bamboo_nbt::Tag;

use super::{DamageSource, Mob, MobType, attributes::Attributes, living};
use crate::{
    Effect, World,
    archive::tag,
    entity::{
        Entity, EntityKind, EntityUid,
        ctx::{Command, EntityCtx},
    },
    game_event::{GameEvent, dispatch::EventContext},
};

pub mod combat;
pub mod path;
pub mod phases;

pub use phases::{HOLDING_PATTERN, HOVERING};

/// 一条龙占的网络编号：自己加八个分体（`subEntities.length + 1`）。
pub const NETWORK_IDS: i32 = 9;

/// 分体的下标，和 `subEntities` 的顺序一致。
pub const HEAD: usize = 0;
pub const NECK: usize = 1;
pub const BODY: usize = 2;
pub const TAIL1: usize = 3;
pub const TAIL2: usize = 4;
pub const TAIL3: usize = 5;
pub const WING1: usize = 6;
pub const WING2: usize = 7;

/// 八个分体的 `EntityDimensions.scalable(w, h)`：头、颈、身、三节尾、两翼。
pub const PART_SIZES: [(f32, f32); 8] = [
    (1.0, 1.0),
    (3.0, 3.0),
    (5.0, 3.0),
    (2.0, 2.0),
    (2.0, 2.0),
    (2.0, 2.0),
    (4.0, 2.0),
    (4.0, 2.0),
];

/// `(float) Math.PI / 180`。
const DEG: f32 = 0.017_453_292;

/// 龙战给龙看的那几个数，游戏层每刻在实体 tick 之前写进方块层（官方龙直接拿着
/// `EnderDragonFight` 的引用）。
///
/// What the dragon reads from the fight, published by the game layer before
/// the entity tick (vanilla holds an `EnderDragonFight` reference).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FightView {
    /// `dragonUUID`。
    pub dragon_uuid: Option<[u8; 16]>,
    /// `aliveCrystals()`。
    pub alive_crystals: i32,
    /// `hasPreviouslyKilledDragon()`。
    pub previously_killed: bool,
}

/// 龙绑定的龙战（官方 `dragonFight` 字段，绑上就不解）：最近一次读到的计数。
///
/// The fight this dragon is bound to (vanilla's `dragonFight` field, never
/// unbound), with the last counts read from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FightLink {
    pub alive_crystals: i32,
    pub previously_killed: bool,
}

/// 一个分体：位置和上一刻的位置（`xo` / `xOld`）。分体不进实体表，也不存档。
///
/// One part: its position and the previous one. Parts are not in the entity
/// table and are not saved.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Part {
    pub position: Vec3,
    pub old: Vec3,
    /// 分体自己的火刻数。 / The part's own remaining fire ticks.
    pub remaining_fire_ticks: i32,
}

/// `DragonFlightHistory`：64 格环形记录（高度、朝向），`head` 从 -1 开始。
///
/// `DragonFlightHistory`: a 64-entry ring of (y, yRot), head starting at -1.
#[derive(Debug, Clone, PartialEq)]
pub struct FlightHistory {
    samples: Box<[(f64, f32); 64]>,
    head: i32,
}

impl Default for FlightHistory {
    fn default() -> Self {
        Self {
            samples: Box::new([(0.0, 0.0); 64]),
            head: -1,
        }
    }
}

impl FlightHistory {
    /// `record(y, yRot)`：第一次把整圈填满。
    pub fn record(&mut self, y: f64, y_rot: f32) {
        if self.head < 0 {
            self.samples.fill((y, y_rot));
        }
        self.head += 1;
        if self.head == 64 {
            self.head = 0;
        }
        self.samples[self.head as usize] = (y, y_rot);
    }

    /// `get(delay)`：`samples[(head - delay) & 63]`。
    pub fn get(&self, delay: i32) -> (f64, f32) {
        self.samples[(self.head.wrapping_sub(delay) & 63) as usize]
    }
}

/// 末影龙自己的状态。存档的只有阶段编号、`dragonDeathTime` 和
/// `sittingDamageReceived`，其余都是运行时状态。
///
/// The dragon's own state. Only the phase id, death time and sitting damage
/// are saved; the rest is runtime state.
#[derive(Debug, Clone, PartialEq)]
pub struct DragonState {
    /// 当前阶段编号，也是 `DATA_PHASE`。
    pub phase: i32,
    /// 十一个阶段实例（官方懒建后一直复用，字段跨 `setPhase` 保留）。
    pub phases: Box<phases::Phases>,
    /// `dragonDeathTime`。
    pub death_time: i32,
    /// `sittingDamageReceived`。
    pub sitting_damage_received: f32,
    /// `flightHistory`。
    pub flight: FlightHistory,
    /// 八个分体。
    pub parts: [Part; 8],
    /// `flapTime` / `oFlapTime`。
    pub flap_time: f32,
    pub o_flap_time: f32,
    /// `inWall`：上一刻头、颈、身撞到了挡路的方块。
    pub in_wall: bool,
    /// `yRotA`：转向的角速度。
    pub y_rot_a: f32,
    /// `nearestCrystal`。
    pub nearest_crystal: Option<EntityUid>,
    /// `fightOrigin`。
    pub fight_origin: BlockPos,
    /// `nodes`：24 个路径点，第一次 `findClosestNode()` 时按高度图建。
    pub nodes: Option<Box<[BlockPos; 24]>>,
    /// `dragonFight`（绑上之后的计数快照）。
    pub fight: Option<FightLink>,
    /// `die()` 跑过一次：`setPose(DYING)`（官方空中被打死时血量回到 1、仍然在飞）。
    pub pose_dying: bool,
}

impl Default for DragonState {
    fn default() -> Self {
        Self {
            phase: HOVERING,
            phases: Box::default(),
            death_time: 0,
            sitting_damage_received: 0.0,
            flight: FlightHistory::default(),
            parts: [Part::default(); 8],
            flap_time: 0.0,
            o_flap_time: 0.0,
            in_wall: false,
            y_rot_a: 0.0,
            nearest_crystal: None,
            fight_origin: BlockPos::new(0, 0, 0),
            nodes: None,
            fight: None,
            pose_dying: false,
        }
    }
}

impl DragonState {
    /// 第 `index` 个分体的碰撞盒。
    pub fn part_box(&self, index: usize) -> Aabb {
        part_box(index, self.parts[index].position)
    }

    /// 八个分体的碰撞盒，按 `subEntities` 的顺序。
    pub fn part_boxes(&self) -> [Aabb; 8] {
        std::array::from_fn(|index| self.part_box(index))
    }

    /// `aliveCrystals()`；没绑龙战时是 `None`（官方 `dragonFight == null`）。
    pub fn alive_crystals(&self) -> Option<i32> {
        self.fight.map(|link| link.alive_crystals)
    }
}

/// `EntityDimensions.makeBoundingBox`：宽度的一半先在 `float` 上算。
pub fn part_box(index: usize, position: Vec3) -> Aabb {
    let (width, height) = PART_SIZES[index];
    let half = f64::from(width / 2.0);
    Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + f64::from(height),
        position.z + half,
    )
}

/// `EnderDragon.createAttributes()`：`Mob.createMobAttributes()` 加生命 200、镜头距离 16。
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::mob();
    table.set_base(attribute::MAX_HEALTH, 200.0);
    table.set_base(attribute::CAMERA_DISTANCE, 16.0);
    table
}

/// 构造函数里的 `noPhysics = true`。
pub(super) fn init(mob: &mut Mob) {
    mob.no_physics = true;
}

fn max_health(mob: &Mob) -> f32 {
    mob.attributes.value(attribute::MAX_HEALTH) as f32
}

/// `setYRot`：不是有限数时不改。
fn set_y_rot(me: &mut Entity, value: f32) {
    if value.is_finite() {
        me.y_rot = value;
    }
}

/// `isFlapping()`：上一刻的 `cos` 不大于 -0.3，这一刻的不小于 -0.3。
fn is_flapping(state: &DragonState) -> bool {
    let now = mth::cos(f64::from(state.flap_time * std::f32::consts::TAU));
    let before = mth::cos(f64::from(state.o_flap_time * std::f32::consts::TAU));
    before <= -0.3 && now >= -0.3
}

/// `getHeadYOffset()`：坐着时 -1，否则第 5 格和第 0 格的高度差。
fn head_y_offset(state: &DragonState) -> f32 {
    if phases::is_sitting(state.phase) {
        return -1.0;
    }
    (state.flight.get(5).0 - state.flight.get(0).0) as f32
}

/// `tickPart(part, dx, dy, dz)`：`part.setPos(x + dx, y + dy, z + dz)`。
fn tick_part(state: &mut DragonState, me: &Entity, index: usize, dx: f64, dy: f64, dz: f64) {
    state.parts[index].position =
        Vec3::new(me.position.x + dx, me.position.y + dy, me.position.z + dz);
}

/// `EnderDragon.aiStep`（服务端）。官方没有调 `super.aiStep()`：没有目标选择器、导航、
/// 旅行和推挤，感知缓存也从不清空。
///
/// `EnderDragon.aiStep` on the server. Vanilla never calls `super.aiStep()`.
pub(super) fn ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    mob.needs_sync = std::mem::take(&mut mob.knockback_sync);
    // `processFlappingMovement`：服务端 `onFlap` 什么也不做，只发 `FLAP` 游戏事件。
    if is_flapping(&mob.dragon) {
        ctx.emit(
            Command::GameEvent {
                event: GameEvent::Flap,
                position: me.position,
                context: EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
    }
    bind_fight(me.uuid, mob, ctx);
    mob.dragon.o_flap_time = mob.dragon.flap_time;
    if mob.is_dead_or_dying() {
        // 爆炸粒子的偏移：服务端不发粒子，但三次 `nextFloat` 照取。
        for _ in 0..3 {
            let _ = me.random.next_float();
        }
        return;
    }
    combat::check_crystals(me, mob, ctx);
    let delta = me.delta;
    let mut flap = 0.2 / ((horizontal_distance(delta) as f32) * 10.0 + 1.0);
    flap *= 2.0_f64.powf(delta.y) as f32;
    if phases::is_sitting(mob.dragon.phase) {
        mob.dragon.flap_time += 0.1;
    } else if mob.dragon.in_wall {
        mob.dragon.flap_time += flap * 0.5;
    } else {
        mob.dragon.flap_time += flap;
    }
    set_y_rot(me, mth::wrap_degrees(me.y_rot));
    if mob.no_ai {
        mob.dragon.flap_time = 0.5;
        return;
    }
    mob.dragon.flight.record(me.position.y, me.y_rot);
    let before = mob.dragon.phase;
    phases::do_server_tick(me, mob, ctx);
    if mob.dragon.phase != before {
        phases::do_server_tick(me, mob, ctx);
    }
    if let Some(target) = phases::fly_target(&mob.dragon) {
        fly_towards(me, mob, target);
    }
    // `applyEffectsFromBlocks`：`noPhysics` 的龙穿过的方块对它没有作用（传送门不让龙用，
    // 火对它免疫，蛛网减速只作用在有物理的移动上），这里不跑。
    mob.y_body_rot = me.y_rot;
    let old: [Vec3; 8] = std::array::from_fn(|index| mob.dragon.parts[index].position);
    let tilt = ((mob.dragon.flight.get(5).0 - mob.dragon.flight.get(10).0) as f32) * 10.0 * DEG;
    let tilt_cos = mth::cos(f64::from(tilt));
    let tilt_sin = mth::sin(f64::from(tilt));
    let yaw = me.y_rot * DEG;
    let yaw_sin = mth::sin(f64::from(yaw));
    let yaw_cos = mth::cos(f64::from(yaw));
    let state = &mut mob.dragon;
    tick_part(
        state,
        me,
        BODY,
        f64::from(yaw_sin * 0.5),
        0.0,
        f64::from(-yaw_cos * 0.5),
    );
    tick_part(
        state,
        me,
        WING1,
        f64::from(yaw_cos * 4.5),
        2.0,
        f64::from(yaw_sin * 4.5),
    );
    tick_part(
        state,
        me,
        WING2,
        f64::from(yaw_cos * -4.5),
        2.0,
        f64::from(yaw_sin * -4.5),
    );
    if mob.hurt_time <= 0 {
        // 头、颈的盒子还是上一刻的位置：官方在定位头颈之前就查了。
        combat::wing_knockback(me, mob, ctx);
    }
    let turn = me.y_rot * DEG - mob.dragon.y_rot_a * 0.01;
    let turn_sin = mth::sin(f64::from(turn));
    let turn_cos = mth::cos(f64::from(turn));
    let head_y = head_y_offset(&mob.dragon);
    let state = &mut mob.dragon;
    tick_part(
        state,
        me,
        HEAD,
        f64::from(turn_sin * 6.5 * tilt_cos),
        f64::from(head_y + tilt_sin * 6.5),
        f64::from(-turn_cos * 6.5 * tilt_cos),
    );
    tick_part(
        state,
        me,
        NECK,
        f64::from(turn_sin * 5.5 * tilt_cos),
        f64::from(head_y + tilt_sin * 5.5),
        f64::from(-turn_cos * 5.5 * tilt_cos),
    );
    let (fifth_y, fifth_rot) = state.flight.get(5);
    for (step, index) in [TAIL1, TAIL2, TAIL3].into_iter().enumerate() {
        let (sample_y, sample_rot) = state.flight.get(12 + step as i32 * 2);
        let angle = me.y_rot * DEG
            + (mth::wrap_degrees_f64(f64::from(sample_rot - fifth_rot)) as f32) * DEG;
        let angle_sin = mth::sin(f64::from(angle));
        let angle_cos = mth::cos(f64::from(angle));
        let distance = (step as f32 + 1.0) * 2.0;
        tick_part(
            state,
            me,
            index,
            f64::from(-(yaw_sin * 1.5 + angle_sin * distance) * tilt_cos),
            sample_y - fifth_y - f64::from((distance + 1.5) * tilt_sin) + 1.5,
            f64::from((yaw_cos * 1.5 + angle_cos * distance) * tilt_cos),
        );
    }
    let mut removed = Vec::new();
    let walls = combat::check_walls(me, mob, ctx, HEAD, &mut removed)
        | combat::check_walls(me, mob, ctx, NECK, &mut removed)
        | combat::check_walls(me, mob, ctx, BODY, &mut removed);
    mob.dragon.in_wall = walls;
    if mob.dragon.fight.is_some() {
        update_fight(me, mob, ctx);
    }
    for (part, old) in mob.dragon.parts.iter_mut().zip(old) {
        part.old = old;
    }
}

/// `aiStep` 第 7 步：朝阶段给的目标飞。
fn fly_towards(me: &mut Entity, mob: &mut Mob, target: Vec3) {
    let dx = target.x - me.position.x;
    let mut dy = target.y - me.position.y;
    let dz = target.z - me.position.z;
    let distance_sqr = dx * dx + dy * dy + dz * dz;
    let speed = phases::fly_speed(mob.dragon.phase);
    let horizontal = (dx * dx + dz * dz).sqrt();
    if horizontal > 0.0 {
        dy = mth::clamp(dy / horizontal, f64::from(-speed), f64::from(speed));
    }
    me.delta = me.delta.add(Vec3::new(0.0, dy * 0.01, 0.0));
    set_y_rot(me, mth::wrap_degrees(me.y_rot));
    let to_target = target.subtract(me.position).normalize();
    let facing = Vec3::new(
        f64::from(mth::sin(f64::from(me.y_rot * DEG))),
        me.delta.y,
        f64::from(-mth::cos(f64::from(me.y_rot * DEG))),
    )
    .normalize();
    let align = mth::java_max_f32((dot(facing, to_target) as f32 + 0.5) / 1.5, 0.0);
    let threshold = f64::from(1.0e-5_f32);
    if dx.abs() > threshold || dz.abs() > threshold {
        let wanted = 180.0 - (mth::atan2(dx, dz) as f32) * 57.295_776;
        let rotation = mth::clamp_f32(mth::wrap_degrees(wanted - me.y_rot), -50.0, 50.0);
        mob.dragon.y_rot_a *= 0.8;
        mob.dragon.y_rot_a += rotation * phases::turn_speed(mob.dragon.phase, me.delta);
        set_y_rot(me, me.y_rot + mob.dragon.y_rot_a * 0.1);
    }
    let closeness = (2.0 / (distance_sqr + 1.0)) as f32;
    living::move_relative(
        me,
        0.06 * (align * closeness + (1.0 - closeness)),
        Vec3::new(0.0, 0.0, -1.0),
    );
    let movement = if mob.dragon.in_wall {
        me.delta.scale(0.800_000_011_920_929)
    } else {
        me.delta
    };
    no_physics_move(me, movement);
    let direction = me.delta.normalize();
    let slow = 0.8 + 0.15 * (dot(direction, facing) + 1.0) / 2.0;
    me.delta = me.delta.multiply(slow, 0.910_000_026_226_043_7, slow);
}

/// `Entity.move` 在 `noPhysics` 时：直接挪位置，碰撞标志全清。
fn no_physics_move(me: &mut Entity, movement: Vec3) {
    me.position = me.position.add(movement);
    me.horizontal_collision = false;
    me.vertical_collision = false;
    me.vertical_collision_below = false;
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

fn horizontal_distance(v: Vec3) -> f64 {
    (v.x * v.x + v.z * v.z).sqrt()
}

/// `aiStep` 开头的绑定：还没绑、龙战的 `dragonUUID` 是自己时绑上；以后每刻刷新计数。
fn bind_fight(uuid: [u8; 16], mob: &mut Mob, ctx: &dyn EntityCtx) {
    let view = ctx.blocks().dragon_fight();
    match (&mut mob.dragon.fight, view) {
        (None, Some(view)) if view.dragon_uuid == Some(uuid) => {
            mob.dragon.fight = Some(FightLink {
                alive_crystals: view.alive_crystals,
                previously_killed: view.previously_killed,
            });
        }
        (Some(link), Some(view)) => {
            link.alive_crystals = view.alive_crystals;
            link.previously_killed = view.previously_killed;
        }
        _ => {}
    }
}

/// `dragonFight.updateDragon(this)`：血条进度和「见到龙」的计数交给游戏层的龙战。
fn update_fight(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx) {
    ctx.emit(
        Command::DragonFightUpdate {
            uuid: me.uuid,
            progress: mob.health / max_health(mob),
            name: mob.custom_name.clone(),
            killed: false,
        },
        me,
    );
}

/// `EnderDragon.tickDeath`（`LivingEntity.baseTick` 里血量不大于 0 时调）：通知龙战、
/// 往上飘、150 刻之后每 5 刻放一份经验、200 刻放最后一份并通知龙战龙死了。
///
/// `EnderDragon.tickDeath`.
pub(super) fn tick_death(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let bound = mob.dragon.fight.is_some();
    if bound {
        update_fight(me, mob, ctx);
    }
    mob.dragon.death_time += 1;
    let time = mob.dragon.death_time;
    if (180..=200).contains(&time) {
        // `EXPLOSION_EMITTER` 粒子的偏移：服务端不发，三次 `nextFloat` 照取。
        for _ in 0..3 {
            let _ = me.random.next_float();
        }
    }
    let first_kill = mob.dragon.fight.is_some_and(|link| !link.previously_killed);
    let total = if first_kill { 12_000 } else { 500 };
    let drops = ctx.blocks().block_game_rules().mob_drops;
    if time > 150 && time % 5 == 0 && drops {
        ctx.emit(
            Command::AwardDeathExperience {
                base: mth::floor_f32(total as f32 * 0.08),
                roll: crate::game_event::dispatch::ExperienceRoll::Fixed,
                ignore_consumed: true,
                // `tickDeath` 直接 `ExperienceOrb.award`，不过杀手的附魔。
                // `tickDeath` calls `ExperienceOrb.award` directly, without the killer's
                // enchantments.
                killer: crate::enchantment::killer::ValueProgram::EMPTY,
            },
            me,
        );
    }
    if time == 1 && !mob.silent {
        ctx.emit(
            Command::GlobalLevelEvent {
                event: 1028,
                pos: me.block_position(),
                data: 0,
            },
            me,
        );
    }
    let rise = Vec3::new(0.0, 0.100_000_001_490_116_12, 0.0);
    no_physics_move(me, rise);
    for part in &mut mob.dragon.parts {
        part.old = part.position;
        part.position = part.position.add(rise);
    }
    if time >= 200 {
        if drops {
            ctx.emit(
                Command::AwardDeathExperience {
                    base: mth::floor_f32(total as f32 * 0.2),
                    roll: crate::game_event::dispatch::ExperienceRoll::Fixed,
                    ignore_consumed: true,
                    killer: crate::enchantment::killer::ValueProgram::EMPTY,
                },
                me,
            );
        }
        if bound {
            ctx.emit(
                Command::DragonFightUpdate {
                    uuid: me.uuid,
                    progress: mob.health / max_health(mob),
                    name: mob.custom_name.clone(),
                    killed: true,
                },
                me,
            );
        }
        me.discard();
        ctx.emit(
            Command::GameEvent {
                event: GameEvent::EntityDie,
                position: me.position,
                context: EventContext {
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
    }
}

/// `EnderDragon.hurt(level, part, source, damage)`：`DYING` 里不受伤；阶段先改伤害
/// （坐着时箭和风弹被点着、伤害归零），头颈之外的分体只算 `d/4 + min(d, 1)`；
/// 只有玩家造成的、或 `#always_hurts_ender_dragons`（爆炸）的伤害真的扣血，坐着挨的伤害
/// 累计到最大生命的四分之一就起飞。不是玩家来源也返回真。
///
/// `EnderDragon.hurt(level, part, source, damage)`.
pub(super) fn hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    part: usize,
    source: DamageSource,
    amount: f32,
) -> bool {
    if mob.dragon.phase == phases::DYING {
        return false;
    }
    let mut amount = phases::on_hurt(me, mob, ctx, &source, amount);
    if part != HEAD && part != NECK {
        amount = amount / 4.0 + mth::java_min_f32(amount, 1.0);
    }
    if amount < 0.01 {
        return false;
    }
    if source.attacker_is_player || source.kind.in_tag("minecraft:always_hurts_ender_dragons") {
        let before = mob.health;
        living::living_hurt_server(me, mob, ctx, source, amount);
        if phases::is_sitting(mob.dragon.phase) {
            mob.dragon.sitting_damage_received += before - mob.health;
            if mob.dragon.sitting_damage_received > 0.25 * max_health(mob) {
                mob.dragon.sitting_damage_received = 0.0;
                phases::set_phase(me, mob, ctx, phases::TAKEOFF);
            }
        }
    }
    true
}

/// `EnderDragon.handleKillingBlow`（`die()` 里，取代 `dead = true`）：不坐着时血量回到 1、
/// 进 `DYING` 阶段；坐着时什么也不做（血量留在 0，下一刻起走 `tickDeath`）。
///
/// `EnderDragon.handleKillingBlow`, replacing `dead = true` in `die()`.
pub(super) fn handle_killing_blow(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    mob.dragon.pose_dying = true;
    if !phases::is_sitting(mob.dragon.phase) {
        mob.health = 1.0;
        phases::set_phase(me, mob, ctx, phases::DYING);
    }
}

/// `EnderDragon.knockback`：坐着时不被击退。
pub(super) fn ignores_knockback(mob: &Mob) -> bool {
    phases::is_sitting(mob.dragon.phase)
}

/// `EnderDragon.addAdditionalSaveData` 多写的三个键。
pub(super) fn write_nbt(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    tag::put(out, "DragonPhase", Tag::Int(mob.dragon.phase));
    tag::put(out, "DragonDeathTime", Tag::Int(mob.dragon.death_time));
    tag::put(
        out,
        "sitting_damage_received",
        Tag::Float(mob.dragon.sitting_damage_received),
    );
}

/// `EnderDragon.readAdditionalSaveData`：`DragonPhase` 有才 `setPhase(getById(..))`（会跑
/// 新阶段的 `begin()`），另外两个缺省 0。
pub(super) fn read_nbt(mob: &mut Mob, raw: &Tag) {
    if let Some(phase) = tag::field(raw, "DragonPhase").and_then(|value| tag::java_i32(value).ok())
    {
        phases::set_phase_quiet(&mut mob.dragon, phases::by_id(phase));
    }
    mob.dragon.death_time = tag::int_or(raw, "DragonDeathTime", 0);
    mob.dragon.sitting_damage_received = tag::float_or(raw, "sitting_damage_received", 0.0);
}

/// `EnderDragonFight.createNewDragon` 的实体部分：`ENDER_DRAGON.create(EVENT)`、
/// `setDragonFight`、阶段 `HOLDING_PATTERN`、`snapTo(position, yaw, 0)`、`addFreshEntity`。
/// 返回龙的 UUID。
///
/// The entity part of `createNewDragon`; returns the dragon's UUID.
pub fn spawn_for_fight(
    world: &mut World<'_>,
    position: Vec3,
    yaw: f32,
    origin: BlockPos,
    fight: FightView,
) -> Option<[u8; 16]> {
    let mut entity = world.prepare_entity(Entity::by_mob_type(MobType::EnderDragon, position));
    super::spawn::snap_to(&mut entity, position, yaw, 0.0);
    let uuid = entity.with_mob(|me, mob| {
        mob.dragon.fight_origin = origin;
        mob.dragon.fight = Some(FightLink {
            alive_crystals: fight.alive_crystals,
            previously_killed: fight.previously_killed,
        });
        phases::set_phase_quiet(&mut mob.dragon, HOLDING_PATTERN);
        mob.y_head_rot = me.y_rot;
        mob.y_body_rot = me.y_rot;
        me.uuid
    })?;
    (world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Summon) >= 0)
        .then_some(uuid)
}

/// 这一行是不是末影龙（`/kill` 走 [`kill`]）。
///
/// Whether the entity is an ender dragon.
pub fn is_dragon(me: &Entity) -> bool {
    matches!(&me.kind, EntityKind::Mob(mob) if mob.mob_type == MobType::EnderDragon)
}

/// `EnderDragon.kill`：不走 `LivingEntity.kill` 的伤害和死亡，直接 `remove(KILLED)`、
/// `gameEvent(ENTITY_DIE)`，再把 `updateDragon` + `setDragonKilled` 交给游戏层的龙战
/// （[`Effect::EnderDragonKilled`]，那边按 UUID 认是不是这一场的龙）。
///
/// `EnderDragon.kill`: no damage or death animation; remove, post
/// `ENTITY_DIE`, then hand `updateDragon` and `setDragonKilled` to the fight.
pub fn kill(world: &mut World<'_>, uid: EntityUid) {
    let Some(entity) = world.entity(uid) else {
        return;
    };
    let EntityKind::Mob(mob) = &entity.kind else {
        return;
    };
    let (uuid, position, name) = (entity.uuid, entity.position, mob.custom_name.clone());
    // `getHealth() / getMaxHealth()`。
    let progress = mob.health / max_health(mob);
    use crate::entity::hooks::{DEATH, EntityEvent, RemoveReason, Subject};
    let hooks = world.level().entity_hooks();
    if hooks.mask & DEATH != 0 {
        hooks.notify(
            Subject::of(&entity, mob.mob_type.entity_type()),
            EntityEvent::Death(&DamageSource::environment(super::DamageKind::GenericKill)),
        );
    }
    world.remove_entity_with_reason(uid, RemoveReason::Command);
    world.game_event(
        GameEvent::EntityDie,
        position,
        EventContext {
            source_entity: Some(uid),
            ..Default::default()
        },
    );
    world.push_effect(Effect::EnderDragonKilled {
        uuid,
        progress,
        name,
    });
}

/// `EnderDragon.onCrystalDestroyed(level, crystal, pos, source)`（龙战的
/// `onCrystalDestroyed` 在重数水晶之后调）：打掉水晶的是玩家就是他，不然取离水晶所在格最近的
/// 能打的玩家（`CRYSTAL_DESTROY_TARGETING` 没有判定者：不看距离和视线，和平难度没有）；
/// 毁掉的正是龙在吸的那颗时，龙头挨 10 点爆炸伤害（来源是水晶和那名玩家）；然后交给阶段
/// （盘旋阶段转去扫射那名玩家）。
///
/// `EnderDragon.onCrystalDestroyed`.
pub fn on_crystal_destroyed(
    world: &mut World<'_>,
    dragon: EntityUid,
    crystal: EntityUid,
    pos: BlockPos,
    position: Vec3,
    attacker: Option<EntityUid>,
) {
    let players = world.player_views();
    let peaceful = world.difficulty_id() == 0;
    let player = match attacker.and_then(|uid| players.iter().find(|p| p.uid == uid)) {
        Some(player) => Some(*player),
        None => {
            let at = Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
            let mut best = -1.0_f64;
            let mut found = None;
            for player in &players {
                if !player.alive || player.spectator || player.creative || peaceful {
                    continue;
                }
                let distance = player.position.distance_to_sqr(at);
                if best == -1.0 || distance < best {
                    best = distance;
                    found = Some(*player);
                }
            }
            found
        }
    };
    world.run_on_mob(dragon, |me, mob, ctx| {
        if mob.mob_type != MobType::EnderDragon {
            return;
        }
        if mob.dragon.nearest_crystal == Some(crystal) {
            let mut source = DamageSource::environment(if player.is_some() {
                super::DamageKind::PlayerExplosion
            } else {
                super::DamageKind::Explosion
            });
            source.direct = Some(crystal);
            source.attacker = player.map(|player| player.uid);
            source.attacker_is_player = player.is_some();
            source.attacker_uuid = player.and_then(|player| player.uuid);
            source.position = Some(position);
            hurt(me, mob, ctx, HEAD, source, 10.0);
        }
        // `DragonHoldingPatternPhase.onCrystalDestroyed`：有玩家且 `canAttack` 就去扫射他。
        if mob.dragon.phase == HOLDING_PATTERN
            && let Some(player) = player
            && player.alive
            && !player.spectator
            && !player.creative
        {
            phases::strafe_player(me, mob, ctx, &player);
        }
    });
}

/// 一个网络编号是不是某条龙的分体：返回龙的编号和分体下标。`is_dragon` 回答编号上的
/// 实体是不是龙（调用方按自己的实体表查）。
///
/// Whether a network id belongs to a dragon part: the dragon's id and the
/// part index.
///
/// `is_dragon(owner)`：这个编号上有实体时回答它是不是龙，没有实体时 `None`（接着往下找）。
/// 往下找到的第一个实体不是龙，说明 `id` 不是分体。
pub fn part_owner(
    id: EntityUid,
    is_dragon: impl Fn(EntityUid) -> Option<bool>,
) -> Option<(EntityUid, usize)> {
    for offset in 1..NETWORK_IDS {
        let owner = id.checked_sub(offset)?;
        match is_dragon(owner) {
            Some(true) => return Some((owner, (offset - 1) as usize)),
            Some(false) => return None,
            None => {}
        }
    }
    None
}

/// 方块层的龙受伤入口：`EnderDragonPart.hurtServer`（`isInvulnerableToBase` 先拦）→
/// `EnderDragon.hurt(part)`。
pub(crate) fn hurt_part(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    part: usize,
    source: DamageSource,
    amount: f32,
) -> bool {
    // 分体自己的 `isInvulnerableToBase`：类型是 `ENDER_DRAGON`（防火），自己不会被标无敌。
    if source.kind.is_fire() || (source.kind.is_fall() && MobType::EnderDragon.fall_damage_immune())
    {
        return false;
    }
    hurt(me, mob, ctx, part, source, amount)
}

#[cfg(test)]
mod tests;
