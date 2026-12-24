//! `CreakingHeartBlockEntity`：昼夜状态、绑定的嘎枝、刷出与比较器信号。
//!
//! 心每 20~24 刻复查一次状态，夜里变 `awake`，白天变 `dormant`；两头缺了
//! 苍白橡木且没有绑定的嘎枝时变 `uprooted`。存档的 `creaking` 是官方的
//! int-array UUID。
//!
//! `CreakingHeartBlockEntity`: the day/night state, the bound creaking, its
//! spawn attempt and the comparator signal. The `creaking` key is the int-array
//! UUID.

use std::any::Any;

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, sounds, tags::block_tags};
use mc_bamboo_nbt::Tag;

use crate::{
    BlockEntity, BlockState, World,
    archive::tag::{self, Result},
    behaviour::common::pipe_property,
    entity::{
        Entity,
        mob::{MobType, creaking as mob_creaking, spawn},
    },
    shape::{self, CollisionContext},
    state::{AXIS, CREAKING_HEART_STATE, CreakingHeartState, WATERLOGGED},
};

/// `CreakingHeartBlockEntity` 存档里的 UUID（四个 int）。
type Uuid = [i32; 4];
/// `CreakingHeartBlockEntity.PLAYER_DETECTION_RANGE` 的平方。
const PLAYER_RANGE_SQ: f64 = 32.0 * 32.0;
/// `CreakingHeartBlockEntity` 判定嘎枝离心的距离。
const MAX_PROTECTOR_DISTANCE: f64 = 34.0;

/// `hasRequiredLogs`：这条轴两头都是同一条轴的苍白橡木。
fn has_required_logs(world: &World, pos: BlockPos, state: BlockState) -> bool {
    let Some(axis) = state.try_get(AXIS) else {
        return false;
    };
    [axis.positive(), axis.negative()].into_iter().all(|side| {
        let neighbor = world.block_state(pos.relative(side));
        neighbor.is_tagged(block_tags::PALE_OAK_LOGS) && neighbor.get(AXIS) == axis
    })
}

/// 嘎枝之心方块实体。
#[derive(Debug)]
pub struct CreakingHeartEntity {
    pos: BlockPos,
    /// 绑定的嘎枝 UUID；读盘后用它重新接回实体。
    creaking: Option<Uuid>,
    /// 读盘后还没按 UUID 接回实体。
    loading: bool,
    /// 官方 `ticker`：第一次状态检查前的剩余刻数。
    ticker: i32,
    /// `ticksExisted`：只用来判定读盘后多久还找不到那只嘎枝。
    ticks_existed: i32,
    /// 比较器上一次对外报出的信号。
    output_signal: i32,
    /// 最近一次由实体层算出的嘎枝到心的距离；`None` 表示没接回实体。
    protector_distance: Option<f64>,
    /// `emitter`：心受伤后剩余的连线 / 心跳效果刻数。
    emitter: i32,
    /// `emitterTarget`：连线效果的另一端。
    emitter_target: Option<Vec3>,
}

impl CreakingHeartEntity {
    /// `CreakingHeartBlockEntity(pos, state)`。
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            creaking: None,
            loading: false,
            ticker: 0,
            ticks_existed: 0,
            output_signal: 0,
            protector_distance: None,
            emitter: 0,
            emitter_target: None,
        }
    }

    /// 按官方 `saveAdditional` 解码。UUID 必须是四个 int。
    pub fn read(pos: BlockPos, tag: &Tag) -> Self {
        let raw = tag::int_array(tag, "creaking");
        let creaking = (raw.len() == 4).then(|| {
            let mut uuid = [0; 4];
            uuid.copy_from_slice(&raw[..4]);
            uuid
        });
        Self {
            pos,
            creaking,
            loading: creaking.is_some(),
            ticker: 0,
            ticks_existed: 0,
            output_signal: 0,
            protector_distance: None,
            emitter: 0,
            emitter_target: None,
        }
    }

    /// 绑定（或读盘后重新找到）的那只嘎枝的 UUID。
    pub fn creaking_uuid(&self) -> Option<Uuid> {
        self.creaking
    }

    /// `setCreakingInfo(Creaking)` / `setCreakingInfo(UUID)`。
    pub fn set_creaking_info(&mut self, uuid: Uuid, loaded: bool) {
        self.creaking = Some(uuid);
        self.loading = loaded;
        self.ticks_existed = 0;
    }

    /// `clearCreakingInfo`。
    fn clear_creaking_info(&mut self) {
        self.creaking = None;
        self.loading = false;
        self.protector_distance = None;
        self.emitter = 0;
        self.emitter_target = None;
    }

    /// 活体在自己这一刻已从实体表取出。用它的身份解析存档引用，不能等到心的下一刻。
    /// A ticking creaking is out of the store. Match its identity even before the heart's first tick.
    pub fn protects_creaking(&self, uuid: &[u8; 16]) -> bool {
        self.creaking == Some(uuid_ints(uuid))
    }

    /// `isProtector(Creaking)`：官方按引用比较；Bamboo 按 UUID 比较。
    pub fn is_protector(&self, uuid: Uuid) -> bool {
        self.creaking == Some(uuid) && !self.loading
    }

    /// `computeAnalogOutputSignal`：还没接回实体时是 0；接回后按距离衰减。
    pub fn compute_analog_output_signal(&self) -> i32 {
        let Some(distance) = self.protector_distance else {
            return 0;
        };
        let clamped = distance.clamp(0.0, 32.0);
        15 - (clamped / 32.0 * 15.0).floor() as i32
    }

    /// 方块侧读比较器用。
    pub fn analog_output_signal(&self) -> i32 {
        self.output_signal
    }

    /// 实体层每次刻算出距离后交给心，供比较器读取。
    pub fn set_protector_distance(&mut self, distance: Option<f64>) {
        self.protector_distance = distance;
    }

    /// `updateCreakingState`。
    fn update_state(&self, world: &World, state: BlockState) -> CreakingHeartState {
        if !has_required_logs(world, self.pos, state) && self.creaking.is_none() {
            CreakingHeartState::Uprooted
        } else if world.creaking_active(self.pos) {
            CreakingHeartState::Awake
        } else {
            CreakingHeartState::Dormant
        }
    }

    /// `getCreakingProtector`：按存档 UUID 在实体表里找回这一只嘎枝。
    fn protector(&self, world: &World) -> Option<(i32, Vec3, [u8; 16])> {
        let uuid = uuid_bytes(self.creaking?);
        let entities = world.level().entities_table();
        let id = entities.uid_by_uuid(&uuid)?;
        let public = entities.public_at(id)?;
        matches!(&public.kind, crate::entity::KindPublic::Mob(mob) if mob.mob_type == MobType::Creaking)
            .then_some((id, public.position, uuid))
    }

    /// `CreakingHeartBlockEntity.serverTick`。
    pub fn server_tick(&mut self, world: &mut World) {
        self.ticks_existed = self.ticks_existed.saturating_add(1);
        let protector = self.protector(world);
        if let Some(uuid) = self.creaking {
            if protector.is_some() {
                self.loading = false;
            } else if !self.loading {
                // 原引用离场后退回 UUID，重新给它 30 刻的装入时间。
                // A removed reference becomes a UUID again with a fresh 30-tick grace period.
                self.set_creaking_info(uuid, true);
            } else if self.ticks_existed >= 30 {
                self.clear_creaking_info();
            }
        }
        if self.emitter > 0 {
            self.tick_emitter(world);
        }
        // 绑定的嘎枝每刻把距离交给心，比较器按 15 - floor(d/32*15) 读。
        let distance = protector.map(|(_, position, _)| {
            position
                .distance_to_sqr(Vec3::new(
                    f64::from(self.pos.x) + 0.5,
                    f64::from(self.pos.y),
                    f64::from(self.pos.z) + 0.5,
                ))
                .sqrt()
        });
        self.set_protector_distance(if self.loading { None } else { distance });
        let signal = self.compute_analog_output_signal();
        if signal != self.output_signal {
            self.output_signal = signal;
            let block = world.block_state(self.pos).block();
            world.update_neighbour_for_output_signal(self.pos, block);
        }

        // 官方 `ticker-- >= 0`：先看旧值再减，旧值非负就返回，为负才做状态检查。
        let proceed = self.ticker < 0;
        self.ticker -= 1;
        if !proceed {
            return;
        }
        self.ticker = 20 + world.random().next_int(5);

        let state = world.block_state(self.pos);
        if !state.is_a(BlockAncestor::CreakingHeartBlock) {
            return;
        }
        let active = world.creaking_active(self.pos);
        let next = self.update_state(world, state);
        if state.get(CREAKING_HEART_STATE) != next {
            world.set_block_and_update(self.pos, state.with(CREAKING_HEART_STATE, next));
        }
        if next == CreakingHeartState::Uprooted {
            return;
        }
        if self.creaking.is_some() {
            if let Some((id, _, _)) = protector {
                let persistent =
                    world
                        .level()
                        .entities_table()
                        .public_at(id)
                        .is_some_and(|public| {
                            matches!(
                                &public.kind,
                                crate::entity::KindPublic::Mob(mob) if mob.persistence_required
                            )
                        });
                // 官方 `CreakingHeartBlockEntity.serverTick`：
                // 非激活且非持久 / 距心超过 34 格 / 玩家连续卡在碰撞盒内超过 4 次，
                // 三支都走 `removeProtector(null)` → 当场 `tearDown()`。
                //
                // Vanilla `CreakingHeartBlockEntity.serverTick`:
                // (!CREAKING_ACTIVE && !isPersistenceRequired) || distance > 34 ||
                // playerIsStuckInYou -> `removeProtector(null)` -> immediate `tearDown()`.
                let should_remove = (!active && !persistent)
                    || distance.is_some_and(|d| d > MAX_PROTECTOR_DISTANCE)
                    || {
                        let mut stuck = false;
                        if let Some(mut entity) = world.level_mut().take_entity(id) {
                            entity.with_mob(|me, mob| {
                                stuck = mob_creaking::player_is_stuck_in_you(me, mob, world);
                            });
                            world.level_mut().put_entity(entity);
                        }
                        stuck
                    };
                if should_remove {
                    self.remove_protector(world);
                }
            }
            return;
        }
        if next != CreakingHeartState::Awake {
            return;
        }
        let rules = world.block_game_rules();
        if !rules.spawn_mobs || !rules.spawn_monsters || world.difficulty_id() == 0 {
            return;
        }
        let heart = Vec3::new(
            f64::from(self.pos.x),
            f64::from(self.pos.y),
            f64::from(self.pos.z),
        );
        let player_near = world
            .player_views()
            .iter()
            .any(|player| player.position.distance_to_sqr(heart) <= PLAYER_RANGE_SQ);
        if !player_near {
            return;
        }
        if let Some((id, position, uuid)) = self.spawn_protector(world) {
            self.set_creaking_info(uuid_ints(&uuid), false);
            self.protector_distance = Some(
                position
                    .distance_to_sqr(Vec3::new(
                        f64::from(self.pos.x) + 0.5,
                        f64::from(self.pos.y),
                        f64::from(self.pos.z) + 0.5,
                    ))
                    .sqrt(),
            );
            world.play_sound(
                position,
                sounds::sound_event("minecraft:entity.creaking.spawn"),
                sounds::HOSTILE,
                1.0,
                1.0,
                false,
            );
            world.play_block_sound(
                self.pos,
                sounds::sound_event("minecraft:block.creaking_heart.spawn"),
                1.0,
                1.0,
            );
            // 官方广播 entityEvent 60；Bamboo 的实体事件表由游戏层同步。
            world.with_entity_mut(id, &mut |entity| {
                entity.with_mob(|_, mob| {
                    mob.events
                        .push(crate::entity::mob::MobEvent::EntityEvent { event: 60 });
                });
            });
        }
    }

    /// `spawnProtector`：`SpawnUtil.trySpawnMob` 的 5 次尝试和 16×8 取点。
    fn spawn_protector(&self, world: &mut World) -> Option<(i32, Vec3, [u8; 16])> {
        for _ in 0..5 {
            let dx = world.random().next_int_between_inclusive(-16, 16);
            let dz = world.random().next_int_between_inclusive(-16, 16);
            let mut at = self.pos.offset(dx, 8, dz);
            let mut landing = None;
            for _ in 0..=16 {
                at = at.below();
                let lower = world.block_state(at);
                let upper_pos = at.above();
                let upper = world.block_state(upper_pos);
                if can_spawn_on(world, at, lower, upper_pos, upper) {
                    landing = Some(upper_pos);
                    break;
                }
            }
            let Some(at) = landing else {
                continue;
            };
            if !can_hold_protector(world, at) {
                continue;
            }
            let position = Vec3::new(
                f64::from(at.x) + 0.5,
                f64::from(at.y),
                f64::from(at.z) + 0.5,
            );
            let mut entity = world.prepare_entity(Entity::by_mob_type(MobType::Creaking, position));
            spawn::place_and_finalize(
                world,
                MobType::Creaking,
                &mut entity,
                position,
                spawn::SpawnReason::Spawner,
            );
            entity.with_mob(|_, mob| mob_creaking::bind(mob, self.pos));
            let uuid = entity.uuid;
            let id = world
                .add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Summon);
            // `CreakingHeartBlockEntity.spawnProtector`：生成嘎枝后发 `ENTITY_PLACE`。
            // `CreakingHeartBlockEntity.spawnProtector`: emit `ENTITY_PLACE` from the spawned creaking.
            world.game_event_with_entity(
                crate::game_event::GameEvent::EntityPlace,
                position,
                Some(id),
                None,
            );
            return Some((id, position, uuid));
        }
        None
    }

    /// `preRemoveSideEffects` → `removeProtector(null)`：`tearDown()` 当场移除嘎枝。
    pub fn remove_protector(&mut self, world: &mut World) {
        if let Some((id, _, _)) = self.protector(world) {
            self.tear_down_now(world, id);
        }
        self.clear_creaking_info();
    }

    /// `playerWillDestroy` / `onExplosionHit` → `removeProtector(damageSource)`：
    /// `creakingDeathEffects`（归责、完整的 `die`、抽搐声），再置 `IS_TEARING_DOWN` 和 0 血，
    /// 由 `tickDeath` 走 45 刻拆解。玩家挖是 `playerAttack(player)`，爆炸是它的伤害来源。
    ///
    /// `playerWillDestroy` / `onExplosionHit` → `removeProtector(damageSource)`:
    /// `creakingDeathEffects` (blame, the full `die`, the twitch sound), then
    /// `IS_TEARING_DOWN` and zero health so `tickDeath` tears the protector down over 45
    /// ticks. Mining passes `playerAttack(player)`, an explosion its damage source.
    pub fn remove_protector_by(
        &mut self,
        world: &mut World,
        source: &crate::entity::mob::DamageSource,
    ) {
        if let Some((id, _, _)) = self.protector(world) {
            let victim = world.level().entity(id).map(|entity| {
                crate::enchantment::attack::Struck::at(entity.kind.entity_type(), entity.position)
            });
            let source = world.resolve_player_attacker(*source, victim.as_ref());
            world.run_on_mob(id, |me, mob, ctx| {
                mob_creaking::death_effects(me, mob, ctx, source);
            });
            self.tear_down_creaking(world, id);
        }
        self.clear_creaking_info();
    }

    /// `tearDown()`：碎屑粒子、死亡声，保留离场事件后 `remove(DISCARDED)` 当场从世界移除。
    ///
    /// `tearDown()`: crumble particles and the death sound, preserve departed mob events,
    /// then `remove(DISCARDED)` at once.
    fn tear_down_now(&mut self, world: &mut World, id: i32) {
        if let Some(mut entity) = world.level_mut().take_entity(id) {
            entity.with_mob(mob_creaking::tear_down_effects);
            entity.discard();
            world.depart_taken_entity(&entity);
            return;
        }
        // 丢弃当场离表：离场事件、骑乘关系、槽位都在表里一并处理。
        // The discard takes the row out at once, with its departing events and links.
        world.with_entity_mut(id, &mut |entity| {
            entity.with_mob(mob_creaking::tear_down_effects);
            entity.discard();
        });
    }

    fn tear_down_creaking(&self, world: &mut World, id: i32) {
        world.with_entity_mut(id, &mut |entity| {
            entity.with_mob(|_, mob| {
                mob.creaking.tearing_down = true;
                mob.health = 0.0;
                mob.dead = true;
                mob.death_time = 0;
                mob.creaking.tear_down_time = 0;
            });
        });
    }

    /// `creakingHurt`：不扣血，改放树脂团与心的连线效果。
    pub fn creaking_hurt(&mut self, world: &mut World, protector: &Entity) {
        if self.emitter > 0 {
            return;
        }
        // 受伤处理期间保护者可能暂离实体表，直接用命中时的碰撞箱。
        // The protector can be held out of the entity table during the hit.
        let bounds = protector.bounding_box();
        emit_particles(world, self.pos, bounds, 20, false);
        if world.block_state(self.pos).try_get(CREAKING_HEART_STATE)
            == Some(CreakingHeartState::Awake)
        {
            let count = world.random().next_int_between_inclusive(2, 3);
            for _ in 0..count {
                if let Some(at) = spread_resin(world, self.pos) {
                    world.play_block_sound(
                        at,
                        sounds::sound_event("minecraft:block.resin.place"),
                        1.0,
                        1.0,
                    );
                    // `CreakingHeartBlockEntity.lambda$creakingHurt$0`：`BLOCK_PLACE` 位置是树脂格，
                    // `affectedState` 是嘎枝之心自身的状态（`this.getBlockState()`）。
                    // `CreakingHeartBlockEntity.lambda$creakingHurt$0`: `BLOCK_PLACE` at the resin
                    // cell with the heart's own state (`this.getBlockState()`).
                    let heart_state = world.block_state(self.pos);
                    world.game_event_at_block(
                        crate::game_event::GameEvent::BlockPlace,
                        at,
                        None,
                        Some(heart_state),
                    );
                }
            }
        }
        self.emitter = 100;
        self.emitter_target = Some(bounds.center());
    }

    /// 前 50 刻双向发粒子，每 10 刻把音源从嘎枝移向心。
    /// Send trails both ways for 50 ticks and move the sound from protector to heart every ten.
    fn tick_emitter(&mut self, world: &mut World) {
        if self.emitter > 50 || self.emitter % 10 == 0 {
            let bounds = self
                .protector(world)
                .and_then(|(id, _, _)| world.level().entities_table().public_at(id))
                .map(|entity| entity.bounding_box());
            if let Some(bounds) = bounds {
                if self.emitter > 50 {
                    emit_particles(world, self.pos, bounds, 1, true);
                    emit_particles(world, self.pos, bounds, 1, false);
                }
                if self.emitter % 10 == 0 && self.emitter_target.is_some() {
                    self.emitter_target = Some(bounds.center());
                }
            }
        }
        if self.emitter % 10 == 0
            && let Some(target) = self.emitter_target
        {
            let fraction = 0.2 + 0.8 * (100 - self.emitter) as f32 / 100.0;
            let center = Vec3::new(
                f64::from(self.pos.x) + 0.5,
                f64::from(self.pos.y) + 0.5,
                f64::from(self.pos.z) + 0.5,
            );
            let at = center
                .subtract(target)
                .scale(f64::from(fraction))
                .add(target);
            let pos = BlockPos::containing(at);
            let volume = self.emitter as f32 / 200.0 + 0.5;
            world.play_block_sound(
                pos,
                sounds::sound_event("minecraft:block.creaking_heart.hurt"),
                volume,
                1.0,
            );
        }
        self.emitter = self.emitter.saturating_sub(1);
    }

    /// `saveAdditional`：`creaking` 只在有绑定时写。
    pub fn additional(&self) -> Vec<(String, Tag)> {
        match self.creaking {
            Some(uuid) => vec![("creaking".to_owned(), Tag::IntArray(uuid.to_vec()))],
            None => Vec::new(),
        }
    }
}

/// `SpawnUtil.Strategy.ON_TOP_OF_COLLIDER_NO_LEAVES`：上方无碰撞、脚下是完整顶面且不是树叶。
fn can_spawn_on(
    world: &World,
    lower_pos: BlockPos,
    lower: BlockState,
    upper_pos: BlockPos,
    upper: BlockState,
) -> bool {
    let upper_boxes = shape::block_collision_boxes(
        upper,
        upper_pos,
        CollisionContext::Empty,
        world.moving_piston_shape(upper_pos).as_deref(),
        world.shulker_box_shape(upper_pos),
    );
    if !upper_boxes.is_empty() || lower.is_tagged(block_tags::LEAVES) {
        return false;
    }
    let lower_boxes = shape::block_collision_boxes(
        lower,
        lower_pos,
        CollisionContext::Empty,
        world.moving_piston_shape(lower_pos).as_deref(),
        world.shulker_box_shape(lower_pos),
    );
    shape::is_face_full(&lower_boxes, Direction::Up)
}

/// 嘎枝落脚格的 AABB 不能与方块碰撞；简化为落脚格与上一格都是空气 / 无碰撞。
fn can_hold_protector(world: &World, at: BlockPos) -> bool {
    [at, at.above()].into_iter().all(|pos| {
        let state = world.block_state(pos);
        state.is_air()
            || shape::block_collision_boxes(
                state,
                pos,
                CollisionContext::Empty,
                world.moving_piston_shape(pos).as_deref(),
                world.shulker_box_shape(pos),
            )
            .is_empty()
    })
}

/// 无论拖尾方向，先在嘎枝碰撞箱取一点，再在心里取一点。
/// Sample the protector box first and the heart second in both directions.
fn emit_particles(
    world: &mut World,
    pos: BlockPos,
    bounds: crate::Aabb,
    count: i32,
    outward: bool,
) {
    for _ in 0..count {
        let random = world.random();
        let protector = Vec3::new(
            bounds.min_x + random.next_double() * (bounds.max_x - bounds.min_x),
            bounds.min_y + random.next_double() * (bounds.max_y - bounds.min_y),
            bounds.min_z + random.next_double() * (bounds.max_z - bounds.min_z),
        );
        let heart = Vec3::new(
            f64::from(pos.x) + random.next_double(),
            f64::from(pos.y) + random.next_double(),
            f64::from(pos.z) + random.next_double(),
        );
        let duration = random.next_int(40) + 10;
        let (position, target, color) = if outward {
            (heart, protector, 16_545_810)
        } else {
            (protector, heart, 6_250_335)
        };
        world.push_effect(crate::Effect::TrailParticle {
            position,
            target,
            color,
            duration,
            forced: true,
        });
    }
}

/// `spreadResin`：`BlockPos.breadthFirstTraversal(heart, 2, 64, ...)` 沿苍白橡木
/// 找能放树脂团的邻格。visitor 只处理原木：邻居是空气 / 水源 / 缺这个面的树脂团时
/// 补上 `opposite` 面并停下。
fn spread_resin(world: &mut World, heart: BlockPos) -> Option<BlockPos> {
    let mut frontier = vec![heart];
    for _ in 0..=2 {
        let mut next = Vec::new();
        for pos in frontier {
            // visitor(pos)：只有苍白橡木这一层会往邻格放树脂。
            if world.block_state(pos).is_tagged(block_tags::PALE_OAK_LOGS) {
                for side in world.random().shuffled_directions() {
                    let neighbor = pos.relative(side);
                    let opposite = side.opposite();
                    let state = world.block_state(neighbor);
                    let candidate = if state.is_air() {
                        Some(BlockState(blocks::RESIN_CLUMP))
                    } else if state.is(blocks::WATER) && world.fluid_state(neighbor).is_source() {
                        Some(BlockState(blocks::RESIN_CLUMP).with(WATERLOGGED, true))
                    } else if state.is(blocks::RESIN_CLUMP) {
                        Some(state)
                    } else {
                        None
                    };
                    if let Some(candidate) = candidate
                        && !candidate.get(pipe_property(opposite))
                    {
                        world.set_block_and_update(
                            neighbor,
                            candidate.with(pipe_property(opposite), true),
                        );
                        return Some(neighbor);
                    }
                }
            }
            // children(pos)：洗过的六个方向里，是苍白橡木的邻居。
            for side in world.random().shuffled_directions() {
                let neighbor = pos.relative(side);
                if world
                    .block_state(neighbor)
                    .is_tagged(block_tags::PALE_OAK_LOGS)
                {
                    next.push(neighbor);
                }
            }
        }
        frontier = next;
    }
    None
}

/// UUID 的四个 int 转成 Bamboo 的 `[u8; 16]`（大端，顺序与官方一致）。
fn uuid_bytes(uuid: Uuid) -> [u8; 16] {
    let mut out = [0; 16];
    for (index, value) in uuid.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&value.to_be_bytes());
    }
    out
}

/// Bamboo 的 `[u8; 16]` 转成官方 int-array UUID。
pub fn uuid_ints(uuid: &[u8; 16]) -> Uuid {
    let mut out = [0; 4];
    for (index, value) in (0..4)
        .map(|index| {
            let offset = index * 4;
            i32::from_be_bytes([
                uuid[offset],
                uuid[offset + 1],
                uuid[offset + 2],
                uuid[offset + 3],
            ])
        })
        .enumerate()
    {
        out[index] = value;
    }
    out
}

impl BlockEntity for CreakingHeartEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut World) {
        self.server_tick(world);
    }

    /// `preRemoveSideEffects` → `removeProtector(null)`。
    fn pre_remove_side_effects(&mut self, world: &mut World, _pos: BlockPos, _state: BlockState) {
        self.remove_protector(world);
    }

    /// 只存绑定的嘎枝，官方也只在换绑和解绑时 `setChanged`。
    /// Only the bound creaking is saved, as vanilla's `setChanged` calls have it.
    fn saved_stamp(&self) -> Option<u64> {
        use std::hash::BuildHasher;
        let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
        Some(hasher.hash_one(self.creaking))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>> {
        Ok(self.additional())
    }
}

/// `CreakingHeartBlock.newBlockEntity`：放置时挂一个空的心。
pub fn create_block_entity(pos: BlockPos) -> Box<dyn BlockEntity> {
    Box::new(CreakingHeartEntity::new(pos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        behaviour::misc::creaking_heart_entity as entity, testing::TestLevel, ticks::BlockTicks,
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    /// 一条 Y 轴、两头都是苍白橡木原木的心。
    fn heart() -> BlockState {
        BlockState(blocks::CREAKING_HEART)
            .with(AXIS, mc_bamboo_core::Axis::Y)
            .with(CREAKING_HEART_STATE, CreakingHeartState::Dormant)
    }

    fn level(state: BlockState, ticks: i64) -> (TestLevel, BlockTicks) {
        let mut level = TestLevel::new();
        level.clock_ticks = ticks;
        level.set(POS, state);
        let log = BlockState(blocks::PALE_OAK_LOG).with(AXIS, mc_bamboo_core::Axis::Y);
        level.set(POS.above(), log);
        level.set(POS.below(), log);
        // 33×33 石台：5 次 16 格取点都能找到落脚位置。
        for x in -16..=16 {
            for z in -16..=16 {
                level.set(BlockPos::new(x, 60, z), BlockState(blocks::STONE));
            }
        }
        (level, BlockTicks::new())
    }

    #[test]
    fn the_state_follows_the_day_timeline() {
        let (mut night, mut night_ticks) = level(heart(), 12600);
        {
            let mut world = World::new(&mut night, &mut night_ticks);
            world.set_block_entity(entity::create_block_entity(POS));
            for _ in 0..21 {
                world.with_block_entity::<CreakingHeartEntity, _>(POS, |be, world| be.tick(world));
            }
            assert_eq!(
                world.block_state(POS).get(CREAKING_HEART_STATE),
                CreakingHeartState::Awake
            );
        }
        let (mut day, mut day_ticks) = level(heart(), 1000);
        let mut world = World::new(&mut day, &mut day_ticks);
        world.set_block_entity(entity::create_block_entity(POS));
        for _ in 0..25 {
            world.with_block_entity::<CreakingHeartEntity, _>(POS, |be, world| be.tick(world));
        }
        assert_eq!(
            world.block_state(POS).get(CREAKING_HEART_STATE),
            CreakingHeartState::Dormant
        );
    }

    #[test]
    fn a_heart_without_its_logs_is_uprooted_but_a_bound_heart_is_not() {
        let (mut level, mut ticks) = level(heart(), 1000);
        level.set(POS.above(), BlockState::AIR);
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block_entity(entity::create_block_entity(POS));
        for _ in 0..21 {
            world.with_block_entity::<CreakingHeartEntity, _>(POS, |be, world| be.tick(world));
        }
        assert_eq!(
            world.block_state(POS).get(CREAKING_HEART_STATE),
            CreakingHeartState::Uprooted
        );

        let mut bound = CreakingHeartEntity::new(POS);
        bound.set_creaking_info([1, 2, 3, 4], true);
        assert_eq!(
            bound.update_state(&world, heart()),
            CreakingHeartState::Dormant
        );
    }

    #[test]
    fn creaking_uuid_and_comparator_signal_round_trip() {
        let uuid = [7, 11, 13, 17];
        let mut heart = CreakingHeartEntity::new(POS);
        heart.set_creaking_info(uuid, false);
        heart.set_protector_distance(Some(16.0));
        assert!(heart.is_protector(uuid));
        assert_eq!(heart.compute_analog_output_signal(), 8);
        let tag = Tag::Compound(heart.additional());
        let rebuilt = CreakingHeartEntity::read(POS, &tag);
        assert_eq!(rebuilt.creaking_uuid(), Some(uuid));
        assert!(rebuilt.loading);
        assert!(!rebuilt.is_protector(uuid));
        assert_eq!(
            CreakingHeartEntity::read(POS, &tag).additional(),
            heart.additional()
        );
        assert_eq!(uuid_ints(&uuid_bytes(uuid)), uuid);
    }

    #[test]
    fn creaking_protector_only_notifies_its_own_heart_on_player_credit() {
        for (own, player, emitter) in [(true, true, 100), (false, true, 0), (true, false, 0)] {
            let (mut level, mut ticks) = level(heart(), 12600);
            let mut world = World::new(&mut level, &mut ticks);
            let mut heart = CreakingHeartEntity::new(POS);
            let uuid = [1, 2, 3, 4];
            heart.set_creaking_info(if own { uuid } else { [0; 4] }, true);
            world.set_block_entity(Box::new(heart));
            let mut mob =
                crate::entity::Entity::by_mob_type(MobType::Creaking, Vec3::new(1.5, 61.0, 0.5));
            mob.set_uuid(uuid_bytes(uuid));
            mob.kind.mob_mut().unwrap().creaking.home_pos = Some(POS);
            let id = world.spawn_entity(mob);
            let mut hit = crate::entity::mob::DamageSource::player(1, Vec3::default(), false);
            if !player {
                hit.kind = crate::entity::mob::DamageKind::Arrow;
                hit.attacker_is_player = false;
            }
            assert!(world.hurt_mob(id, hit, 1.0));
            assert_eq!(
                world
                    .block_entity::<CreakingHeartEntity>(POS)
                    .unwrap()
                    .emitter,
                emitter
            );
        }
    }

    #[test]
    fn creaking_protector_requires_the_right_type_and_retries_for_thirty_ticks() {
        let (mut level, mut ticks) = level(heart(), 12600);
        let mut world = World::new(&mut level, &mut ticks);
        let uuid = [11, 12, 13, 14];
        let mut cow = crate::entity::Entity::cow(Vec3::new(1.5, 61.0, 0.5));
        cow.set_uuid(uuid_bytes(uuid));
        world.spawn_entity(cow);
        let mut heart = CreakingHeartEntity::new(POS);
        heart.set_creaking_info(uuid, true);
        for _ in 1..30 {
            heart.server_tick(&mut world);
            assert_eq!(heart.creaking_uuid(), Some(uuid));
            assert!(!heart.is_protector(uuid));
        }
        heart.server_tick(&mut world);
        assert_eq!(heart.creaking_uuid(), None);
    }

    #[test]
    fn creaking_protector_reconnects_after_the_live_entity_leaves() {
        let (mut level, mut ticks) = level(heart(), 12600);
        let mut world = World::new(&mut level, &mut ticks);
        let uuid = [21, 22, 23, 24];
        let spawn = |world: &mut World| {
            let mut mob =
                crate::entity::Entity::by_mob_type(MobType::Creaking, Vec3::new(1.5, 61.0, 0.5));
            mob.set_uuid(uuid_bytes(uuid));
            world.spawn_entity(mob)
        };
        let mut heart = CreakingHeartEntity::new(POS);
        heart.set_creaking_info(uuid, true);
        let id = spawn(&mut world);
        heart.server_tick(&mut world);
        assert!(heart.is_protector(uuid));
        world.remove_entity(id);
        heart.server_tick(&mut world);
        assert!(!heart.is_protector(uuid));
        assert_eq!(heart.creaking_uuid(), Some(uuid));
        spawn(&mut world);
        heart.server_tick(&mut world);
        assert!(heart.is_protector(uuid));
    }

    #[test]
    fn a_heart_spawns_and_saves_one_creaking_at_night() {
        let (mut level, mut ticks) = level(heart(), 12600);
        level.players.push(player_view(Vec3::new(0.5, 64.0, 0.5)));
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block_entity(entity::create_block_entity(POS));
        for _ in 0..21 {
            world.with_block_entity::<CreakingHeartEntity, _>(POS, |be, world| be.tick(world));
        }
        let uuid = world
            .block_entity::<CreakingHeartEntity>(POS)
            .and_then(CreakingHeartEntity::creaking_uuid);
        assert!(uuid.is_some(), "夜里 32 格内有玩家时心应刷出嘎枝");
        assert!(world.has_mob_uuid(&uuid_bytes(uuid.unwrap())));
    }

    fn player_view(position: Vec3) -> crate::entity::ctx::PlayerView {
        crate::entity::ctx::PlayerView {
            main_arm_right: true,
            fall_flying: false,
            uuid: None,
            uid: 1,
            yaw: 0.0,
            pitch: 0.0,
            position,
            delta: Vec3::default(),
            width: 0.6,
            height: 1.8,
            shoulder_left: None,
            shoulder_right: None,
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
            sprinting: false,
            swimming: false,
            invisible: false,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            team: None,
            combat: Default::default(),
            effects: Default::default(),
        }
    }
}
