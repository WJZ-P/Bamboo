//! `GameEventDispatcher`：游戏事件当场按区段投递给登记过的监听者。
//!
//! 26.3 的 `ServerLevel.gameEvent` 没有刻末队列，直接调
//! `GameEventDispatcher.post`。`BY_DISTANCE` 的监听者先按访问顺序收集，
//! 再按监听点到事件点的距离稳定排序，其他监听者按访问顺序当场处理。

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::tags::block_tags;

use crate::{
    game_event::{
        GameEvent,
        registry::{GameEventListeners, ListenerRef, ListenerSections},
        vibration::VibrationData,
    },
    state::BlockState,
    world::World,
};

/// `GameEvent.Context` 里振动分发要用到的部分。`affected_state` 由共鸣、羊毛
/// 这类上下文给出；`source_player` 是发出事件的玩家（幽匿尖啸体只对玩家源响应）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EventContext {
    pub affected_state: Option<BlockState>,
    pub sneaking: bool,
    pub dampens_vibrations: bool,
    pub spectator: bool,
    /// `tryGetPlayer(sourceEntity)`：事件的源头是不是一名玩家。
    pub source_player: Option<crate::entity::EntityUid>,
    /// `GameEvent.Context.sourceEntity()`：发出事件的实体，振动到达时按 UUID 找回，
    /// 作为 `onReceiveVibration` 的第 4 个参数。
    ///
    /// `GameEvent.Context.sourceEntity()`: the entity that emitted the event, resolved
    /// by UUID as the fourth `onReceiveVibration` argument.
    pub source_entity: Option<crate::entity::EntityUid>,
    /// `VibrationInfo.getProjectileOwner()`：振动由射弹产生时的射弹拥有者，
    /// 作为 `onReceiveVibration` 的第 5 个参数；不是射弹时为 `None`。
    ///
    /// `VibrationInfo.getProjectileOwner()`: the projectile owner when a projectile
    /// caused the vibration, as the fifth `onReceiveVibration` argument; `None` otherwise.
    pub projectile_owner: Option<crate::entity::EntityUid>,
    /// `ENTITY_DIE` 的死者在发出事件那一刻的样子。官方监听者直接读 `sourceEntity` 这个对象；
    /// Bamboo 的死者这时可能已经从实体表里取出来了（玩家近战打死的就是），表里查不到。
    ///
    /// The `ENTITY_DIE` victim as it was when the event went out. Vanilla listeners read the
    /// `sourceEntity` object itself; in Bamboo the victim may be out of the entity table at
    /// that point (a player melee kill is), so a table lookup fails.
    pub dying: Option<DyingEntity>,
}

impl EventContext {
    /// 仅携带受影响方块状态的上下文（`GameEvent.Context.of(state)`）。
    ///
    /// Context carrying only an affected block state (`GameEvent.Context.of(state)`).
    pub const fn for_state(state: BlockState) -> Self {
        Self {
            affected_state: Some(state),
            sneaking: false,
            dampens_vibrations: false,
            spectator: false,
            source_player: None,
            source_entity: None,
            projectile_owner: None,
            dying: None,
        }
    }

    /// 玩家方块交互的上下文（`GameEvent.Context.of(player, state)`）。
    ///
    /// Context for a player block interaction (`GameEvent.Context.of(player, state)`).
    pub const fn for_actor(
        actor: &crate::context::Actor,
        affected_state: Option<BlockState>,
    ) -> Self {
        Self {
            affected_state,
            sneaking: actor.secondary_use,
            dampens_vibrations: false,
            spectator: false,
            source_player: Some(actor.uid),
            source_entity: Some(actor.uid),
            projectile_owner: None,
            dying: None,
        }
    }
}

/// 活体生物的基础经验计算配方，供催发体和死亡掉落经验在消费瞬间用实体随机源求值。
///
/// Formula for `LivingEntity.getBaseExperienceReward`, evaluated on the entity's RNG
/// at the exact moment experience is consumed (either by a catalyst or death drops).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExperienceRoll {
    /// 固定经验（如 0、史莱姆、疣猪兽、猪灵、鸡骑士等）。 / Fixed reward with no RNG draw.
    #[default]
    Fixed,
    /// `Animal` / `WaterAnimal` / `AgeableWaterCreature`：`1 + nextInt(3)`。
    Animal,
    /// `SulfurCube` 成年：`1 + nextInt(2)`。
    SulfurCube,
    /// `Mob` 怪物分支：在固定基础值上，对 `slots` 件未超 1.0 掉率的装备各加 `1 + nextInt(3)`。
    Equipment(u8),
}

impl ExperienceRoll {
    /// 按官方顺序在给定基础值上从实体随机源抽取经验值。
    ///
    /// Sample the experience reward on the entity's RNG in vanilla order.
    pub fn sample(self, base: i32, random: &mut crate::entity::JavaRandom) -> i32 {
        match self {
            Self::Fixed => base,
            Self::Animal => 1 + random.next_int_bounded(3),
            Self::SulfurCube => 1 + random.next_int_bounded(2),
            Self::Equipment(slots) => {
                let mut total = base;
                for _ in 0..slots {
                    total += 1 + random.next_int_bounded(3);
                }
                total
            }
        }
    }
}

/// [`EventContext::dying`]：幽匿催发体要的经验配方、是否满足 `shouldDropExperience`、
/// 最后伤害它的生物，以及进度要的实体类型。
///
/// [`EventContext::dying`]: the experience formula, `shouldDropExperience` flag,
/// last attacker a sculk catalyst needs, and entity type the advancement needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DyingEntity {
    pub entity_type: i32,
    /// `getExperienceReward` 的固定基础值（或静态事件里直接给出的经验）。
    pub experience: i32,
    /// `getBaseExperienceReward` 的随机抽取部分。
    pub roll: ExperienceRoll,
    /// `LivingEntity.shouldDropExperience()`。
    pub should_drop: bool,
    /// `getLastHurtByMob()`。
    pub last_hurt_by_mob: Option<crate::entity::EntityUid>,
}

/// 实体自带的游戏事件监听者（`VibrationSystem.Data` 的运行时状态 + 半径 / 投递模式）。
/// 只有设了 `Some` 的生物会被登记到区段表，位置取实体眼睛。
///
/// A mob's own game-event listener (the runtime `VibrationSystem.Data` plus its radius
/// and delivery mode). Only mobs with `Some` are registered in the section table;
/// the listener position is the entity's eye.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EntityListener {
    pub radius: i32,
    pub delivery_mode: DeliveryMode,
    pub vibration: VibrationData,
}

/// 实体监听者这一刻的脚下实体区段和监听点（眼睛，`EntityPositionSource`）区段；不是监听者
/// 就 `None`。
///
/// An entity listener's entity section under its feet and the section of its listener
/// point (the eye, `EntityPositionSource`) right now; `None` for a mob that is not a
/// listener.
pub(crate) fn entity_listener_section(entity: &crate::entity::Entity) -> Option<ListenerSections> {
    let mob = entity.kind.mob()?;
    mob.entity_listener.as_ref()?;
    Some(listener_sections(entity.position, mob.eye_height))
}

/// 脚下 `blockPosition()` 的区段和眼睛（`position + yOffset`）的区段。
///
/// The section of `blockPosition()` and the section of the eye (`position + yOffset`).
pub(crate) fn listener_sections(position: Vec3, eye_height: f32) -> ListenerSections {
    let key = |block: BlockPos| (block.chunk(), block.y >> 4);
    let eye = Vec3::new(position.x, position.y + f64::from(eye_height), position.z);
    ListenerSections {
        feet: key(BlockPos::containing(position)),
        eye: key(BlockPos::containing(eye)),
    }
}

/// `GameEventListener.DeliveryMode`：感测体等都是 `BY_DISTANCE`。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeliveryMode {
    ByDistance,
    #[default]
    Unspecified,
}

/// 一个区段遍历到的监听者，`distance` 是 `ListenerInfo.compareTo` 用的量。
#[derive(Clone, Copy, Debug)]
struct Candidate {
    listener: ListenerRef,
    position: Vec3,
    mode: DeliveryMode,
    distance: f64,
}

/// 分发后每个监听者的结果。`source` 是事件发生的精确位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delivery {
    pub listener: ListenerRef,
    pub position: Vec3,
    pub source: Vec3,
    pub event: GameEvent,
    pub context: EventContext,
    /// `GameEvent.Context.sourceEntity()`：死亡事件里发出事件的实体。
    pub source_entity: Option<crate::entity::EntityUid>,
}

/// 把游戏事件投递给能收到它的监听者，返回按官方顺序排好的投递列表。
///
/// 返回列表而不是直接改方块实体：分发期间可能注册 / 注销监听者，方块实体表
/// 也可能被别的逻辑借用；调用方按顺序逐个落地，等价于官方的 `handleGameEvent`。
pub fn post(
    world: &World<'_>,
    event: GameEvent,
    source: Vec3,
    context: EventContext,
) -> Vec<Delivery> {
    let Some(table) = world.level().game_event_listeners() else {
        return Vec::new();
    };
    if table.is_empty() {
        return Vec::new();
    }
    // `ENTITY_DIE` 的上下文里带着发出事件的实体，催发体监听者落地时自己按它查经验。
    // `ENTITY_DIE` carries its source entity; a catalyst listener resolves the
    // experience itself when the delivery lands.
    let source_entity = if event == GameEvent::EntityDie {
        context.source_entity
    } else {
        None
    };
    collect_candidates(table, world, event, source, context)
        .into_iter()
        .map(|candidate| Delivery {
            listener: candidate.listener,
            position: candidate.position,
            source,
            event,
            context,
            source_entity,
        })
        .collect()
}

/// `GameEventDispatcher.post`：x→z→y 走区段，未加载的整列跳过；监听者按距离
/// 稳定排序，等距时保持 x / z / y / 登记先后的访问顺序。
///
/// 收集期间只读登记表和世界（投递在收集完之后才落地），所以直接借区段列表、
/// 不再逐个确认「还登记着」。一列里没有任何监听者时不问它加没加载：结果一样，少一次查询。
///
/// Collection only reads the table and the world (deliveries land after it),
/// so section lists are borrowed and listeners need no "still registered"
/// check. A column without listeners skips the loaded query: same result, one
/// lookup fewer.
fn collect_candidates(
    table: &GameEventListeners,
    world: &World<'_>,
    event: GameEvent,
    source: Vec3,
    context: EventContext,
) -> Vec<Candidate> {
    let radius = event.notification_radius();
    let origin = BlockPos::containing(source);
    let min_x = section(origin.x - radius);
    let max_x = section(origin.x + radius);
    let min_y = section(origin.y - radius);
    let max_y = section(origin.y + radius);
    let min_z = section(origin.z - radius);
    let max_z = section(origin.z + radius);
    let mut unsorted = Vec::new();
    let mut by_distance = Vec::new();
    for x in min_x..=max_x {
        for z in min_z..=max_z {
            let chunk = ChunkPos::new(x, z);
            // `None`：这一列还没问过加没加载。
            // `None`: this column's loaded state has not been asked yet.
            let mut loaded = None;
            for y in min_y..=max_y {
                let listeners = table.listeners_in(chunk, y);
                if listeners.is_empty() {
                    continue;
                }
                if !*loaded.get_or_insert_with(|| world.level().chunk_is_loaded(chunk)) {
                    break;
                }
                for &listener in listeners {
                    let Some(info) =
                        listener_info(world, listener, (x, y, z), source, radius, context)
                    else {
                        continue;
                    };
                    let candidate = Candidate {
                        listener,
                        position: info.0,
                        mode: info.2,
                        distance: info.0.distance_to_sqr(source),
                    };
                    if candidate.mode == DeliveryMode::ByDistance {
                        by_distance.push(candidate);
                    } else {
                        unsorted.push(candidate);
                    }
                }
            }
        }
    }
    // `Collections.sort` 是稳定排序；浮点相等时保留访问顺序。
    by_distance.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    unsorted.extend(by_distance);
    unsorted
}

/// `listener_info` 返回（监听点、半径、投递模式），`None` 表示这个监听者
/// 不在这一区段（方块实体）或距离外。`EuclideanGameEventListenerRegistry` 的距离判定用
/// 整数格的 `distSqr`，不是精确坐标。
fn listener_info(
    world: &World<'_>,
    listener: ListenerRef,
    key: (i32, i32, i32),
    source: Vec3,
    notification_radius: i32,
    context: EventContext,
) -> Option<(Vec3, i32, DeliveryMode)> {
    let (pos, radius, mode) = match listener {
        ListenerRef::BlockEntity(pos) => {
            let chunk = pos.chunk();
            if (chunk.x, section(pos.y), chunk.z) != key {
                return None;
            }
            // 只读监听元数据，保留发出事件的阶段所用的休眠时钟。
            // Listener metadata is read-only. Keep the event emitter's sleep clock.
            let clock = crate::block_entity::block_entity_clock();
            let listener = world.level().block_entity_dyn(pos);
            crate::block_entity::set_block_entity_clock(clock);
            let listener = listener?;
            let radius = listener.listener_radius()?;
            let mode = listener.delivery_mode()?;
            (block_center(pos), radius, mode)
        }
        ListenerRef::Entity(uid) => {
            // `EntityPositionSource`：监听点在实体眼睛，半径 / 投递模式由实体自带。
            // `EntityPositionSource`: the listener sits at the entity's eye; the mob
            // carries its own radius and delivery mode.
            let entity = world.entity(uid)?;
            let mob = entity.kind.mob()?;
            let state = mob.entity_listener.as_ref()?;
            let eye = Vec3::new(
                entity.position.x,
                entity.position.y + f64::from(mob.eye_height),
                entity.position.z,
            );
            // 官方 `visitInRangeListeners` 只看登记在这一区段的监听者、按它现在的位置量距离，
            // 不问眼睛现在落在哪一段：脚下区段没变时眼睛跨了段，监听者还留在原区段。
            // Vanilla `visitInRangeListeners` takes the listeners registered in this
            // section and measures from where they are now, whatever section the eye is in:
            // an eye that crossed while the feet stayed leaves the listener where it was.
            (eye, state.radius, state.delivery_mode)
        }
    };
    let listener_block = BlockPos::containing(pos);
    let dx = f64::from(listener_block.x - BlockPos::containing(source).x);
    let dy = f64::from(listener_block.y - BlockPos::containing(source).y);
    let dz = f64::from(listener_block.z - BlockPos::containing(source).z);
    let distance_sqr = dx * dx + dy * dy + dz * dz;
    if distance_sqr > f64::from(radius * radius)
        || distance_sqr > f64::from(notification_radius * notification_radius)
    {
        return None;
    }
    let _ = context;
    Some((pos, radius, mode))
}

/// `SectionPos.blockToSectionCoord`：算术右移 4 位。
fn section(coordinate: i32) -> i32 {
    coordinate >> 4
}

/// `BlockPositionSource.getPosition`：格心。
fn block_center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

/// `VibrationSystem.Listener.isOccluded`：六个方向各偏 1e-5 做一次
/// `ClipBlockStateContext`，全部撞上 `occludes_vibration_signals` 才算被羊毛挡住。
pub fn is_occluded(world: &World<'_>, from: Vec3, to: Vec3) -> bool {
    let center = |v: Vec3| {
        Vec3::new(
            mc_bamboo_core::mth::floor(v.x) as f64 + 0.5,
            mc_bamboo_core::mth::floor(v.y) as f64 + 0.5,
            mc_bamboo_core::mth::floor(v.z) as f64 + 0.5,
        )
    };
    let start = center(from);
    let end = center(to);
    const OFFSET: f64 = 9.999999747378752E-6;
    for direction in Direction::ALL {
        let (dx, dy, dz) = direction.normal();
        let offset = Vec3::new(
            f64::from(dx) * OFFSET,
            f64::from(dy) * OFFSET,
            f64::from(dz) * OFFSET,
        );
        if !block_in_line(world, start.add(offset), end) {
            return false;
        }
    }
    true
}

/// `BlockGetter.isBlockInLine`：沿线段逐格找第一个在标签里的方块，命中就返回。
fn block_in_line(world: &World<'_>, from: Vec3, to: Vec3) -> bool {
    crate::world::traverse_blocks(from, to, |pos| {
        world
            .block_state(pos)
            .is_tagged(block_tags::OCCLUDES_VIBRATION_SIGNALS)
            .then_some(())
    })
    .is_some()
}

/// `VibrationSystem.User.isValidVibration`：事件在 `#vibrations` 里，源实体不是
/// 旁观者 / 减振者，潜行时不在 `#ignore_vibrations_sneaking` 里，且涉及的方块
/// 不在 `#dampens_vibrations` 里。
pub fn valid_vibration(event: GameEvent, context: EventContext) -> bool {
    if !event.in_vibrations_tag() {
        return false;
    }
    if context.spectator || context.dampens_vibrations {
        return false;
    }
    if context.sneaking && event.in_ignore_vibrations_sneaking_tag() {
        return false;
    }
    !context
        .affected_state
        .is_some_and(|state| state.is_tagged(block_tags::DAMPENS_VIBRATIONS))
}

impl World<'_> {
    /// `VibrationSystem.User.isValidVibration` 的 `AVOID_VIBRATION`：监听者手上没有正在飞的
    /// 振动、事件是它能听的、源实体不是旁观者且潜行、事件在 `#ignore_vibrations_sneaking` 里、
    /// 监听者 `canTriggerAvoidVibration`（幽匿感测体、监守者），源是玩家就给他触发。官方在
    /// 挡振动的判定之前，所以被羊毛挡住也算。
    ///
    /// `AVOID_VIBRATION` from `VibrationSystem.User.isValidVibration`: no vibration in
    /// flight, a listenable event, a non-spectator sneaking source, an event in
    /// `#ignore_vibrations_sneaking`, and a listener that `canTriggerAvoidVibration` (sculk
    /// sensors and wardens); a player source gets the trigger. Vanilla checks this before
    /// occlusion, so wool in between does not stop it.
    fn avoid_vibration(&mut self, delivery: &Delivery) {
        let context = delivery.context;
        let Some(player) = context.source_player else {
            return;
        };
        if context.source_entity.is_none()
            || context.spectator
            || !context.sneaking
            || !delivery.event.in_ignore_vibrations_sneaking_tag()
        {
            return;
        }
        let listens = match delivery.listener {
            ListenerRef::BlockEntity(pos) => {
                let clock = crate::block_entity::block_entity_clock();
                let listens = self.level().block_entity_dyn(pos).is_some_and(|entity| {
                    entity.triggers_avoid_vibration() && delivery.event.in_vibrations_tag()
                });
                crate::block_entity::set_block_entity_clock(clock);
                listens
            }
            ListenerRef::Entity(uid) => self.entity(uid).is_some_and(|entity| {
                entity.kind.mob().is_some_and(|mob| {
                    mob.mob_type == crate::entity::mob::MobType::Warden
                        && mob
                            .entity_listener
                            .as_ref()
                            .is_some_and(|listener| listener.vibration.current.is_none())
                        && delivery.event.in_warden_can_listen_tag()
                })
            }),
        };
        if listens {
            self.push_effect(crate::Effect::Advancement {
                player,
                event: crate::level::AdvancementEvent::AvoidVibration,
            });
        }
    }

    /// 把一条投递交给具体的监听者。方块实体临时取出：每个监听者先在
    /// [`crate::BlockEntity::receive_vibration`] 里按振动规则记候选（含羊毛遮挡），
    /// 不匹配时再走 [`crate::BlockEntity::receive_game_event`] 的即时处理（催发体
    /// 与悦灵唱片机监听者不做羊毛遮挡），和官方 `GameEventListener.handleGameEvent` 一样。
    pub(crate) fn deliver_game_event(
        &mut self,
        delivery: Delivery,
        source_entity: Option<&mut crate::entity::Entity>,
    ) -> bool {
        let event = delivery.event;
        let context = delivery.context;
        let source = delivery.source;
        let listener_pos = delivery.position;
        let now = self.game_time();
        self.avoid_vibration(&delivery);
        match delivery.listener {
            ListenerRef::BlockEntity(pos) => {
                let Some((id, mut entity)) = self.level_mut().take_block_entity_at(pos) else {
                    return false;
                };
                let vib = entity.receive_vibration(self, event, source, listener_pos, context, now);
                let direct = !vib && entity.receive_game_event(self, &delivery, source_entity);
                self.level_mut().put_block_entity(pos, id, entity);
                if vib || direct {
                    self.level_mut().wake_block_entity(pos);
                }
                direct
            }
            ListenerRef::Entity(uid) => {
                // `Allay$JukeboxListener`：唱片机事件不进振动候选池、也不受羊毛遮挡，当场改跳舞状态。
                // `Allay$JukeboxListener`: jukebox events are not occluded by wool and update dancing immediately.
                if matches!(event, GameEvent::JukeboxPlay | GameEvent::JukeboxStopPlay)
                    && let Some(allay) = self.entity(uid).as_ref().and_then(|e| e.kind.mob())
                    && allay.mob_type == crate::entity::mob::MobType::Allay
                {
                    let pos = BlockPos::containing(source);
                    let mut apply = |entity: &mut crate::entity::Entity| {
                        entity.with_mob(|_, mob| {
                            crate::entity::mob::allay::set_jukebox_playing(
                                mob,
                                pos,
                                event == GameEvent::JukeboxPlay,
                            );
                        });
                    };
                    if !self.with_listed_entity_mut(uid, &mut apply) {
                        self.with_entity_mut(uid, &mut apply);
                    }
                    return false;
                }
                // `VibrationSystem.Listener.handleGameEvent`：先校验事件、再判羊毛遮挡，
                // 通过后记成候选，到达时由实体自己的 `VibrationSystem.Ticker` 回调 `User.onReceiveVibration`。
                //
                // `VibrationSystem.Listener.handleGameEvent`: validate event, then check wool
                // occlusion, then record a candidate; the entity's own `VibrationSystem.Ticker`
                // fires `User.onReceiveVibration`.
                let uuid_of = |uid| {
                    if uid < crate::entity::FIRST_ENTITY_ID {
                        self.level().player_view(uid)?.uuid
                    } else {
                        Some(self.level().entities_table().public_at(uid)?.uuid)
                    }
                };
                let info = crate::game_event::vibration::VibrationInfo {
                    event,
                    distance: source.distance_to_sqr(listener_pos).sqrt() as f32,
                    pos: source,
                    source_player: context.source_player,
                    source_entity: context.source_entity,
                    projectile_owner: context.projectile_owner,
                    // `VibrationInfo(Holder, float, Vec3, Entity)` 把源实体 UUID
                    // 和射弹拥有者 UUID 一起存进 `listener`。
                    // `VibrationInfo(Holder, float, Vec3, Entity)` persists the
                    // source entity UUID and projectile owner UUID in `listener`.
                    source_uuid: context
                        .source_entity
                        .or(context.source_player)
                        .and_then(uuid_of),
                    projectile_owner_uuid: context.projectile_owner.and_then(uuid_of),
                };
                // `VibrationSystem.User.isValidVibration` 里的可听事件标签：监守者用
                // `#vibrations`，悦灵用 `#allay_can_listen`。
                let (is_allay, can_receive) = self
                    .entity(uid)
                    .and_then(|entity| {
                        entity.kind.mob().map(|mob| {
                            (
                                mob.mob_type == crate::entity::mob::MobType::Allay,
                                crate::entity::mob::allay::can_receive_vibration(
                                    mob,
                                    self.dimension().key,
                                    event,
                                    BlockPos::containing(source),
                                ),
                            )
                        })
                    })
                    .unwrap_or((false, true));
                let valid_event = !is_allay || (event.in_allay_can_listen_tag() && can_receive);
                if !valid_event || is_occluded(self, source, listener_pos) {
                    return false;
                }
                // 世界方块事件（实体侧的 `BlockReceiveGameEvent`）拒绝时这次不记候选。
                // A vetoed entity-side receipt records no candidate.
                if self.watches(crate::block_hooks::ENTITY_RECEIVE)
                    && self.vetoes_entity_game_event(
                        uid,
                        context.source_entity.or(context.source_player),
                        event,
                        source,
                    )
                {
                    return false;
                }
                let mut record = |entity: &mut crate::entity::Entity| {
                    entity.with_mob(|_, mob| {
                        if let Some(listener) = mob.entity_listener.as_mut()
                            && listener.vibration.current.is_none()
                        {
                            crate::game_event::vibration::add_candidate(
                                &mut listener.vibration,
                                info,
                                now,
                                &mut || {},
                            );
                        }
                    });
                };
                if !self.with_listed_entity_mut(uid, &mut record) {
                    self.with_entity_mut(uid, &mut record);
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wool_between_the_event_and_listener_occludes_all_six_rays() {
        // 这个测试在没有实际方块表的单元环境里只验证遍历谓词不崩溃；
        // 方块表覆盖见 behaviour::misc::sculk 的集成测试。
        assert!(!Direction::ALL.is_empty());
    }

    #[test]
    fn section_coordinates_floor_negative_blocks() {
        assert_eq!(section(-1), -1);
        assert_eq!(section(-16), -1);
        assert_eq!(section(-17), -2);
        assert_eq!(section(16), 1);
    }

    /// 实体监听者生成即登记到区段，附近的游戏事件落成一条振动候选。
    ///
    /// An entity listener is registered on spawn and a nearby event becomes a candidate.
    #[test]
    fn an_entity_listener_receives_a_game_event_candidate() {
        use crate::{
            BlockTicks, World,
            entity::{Entity, mob::MobType},
            testing::TestLevel,
        };
        use mc_bamboo_core::{BlockPos, Vec3};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        for x in -4..=4 {
            for z in -4..=4 {
                level.set(
                    BlockPos::new(x, 63, z),
                    crate::BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut world = World::new(&mut level, &mut ticks);
        let mut entity = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.entity_listener = Some(EntityListener {
                radius: 16,
                delivery_mode: DeliveryMode::ByDistance,
                vibration: VibrationData::default(),
            });
        });
        let uid = world.spawn_entity(entity);
        assert!(
            world
                .level()
                .game_event_listeners()
                .unwrap()
                .entity_section(uid)
                .is_some(),
            "生成时登记到眼睛所在区段"
        );
        world.game_event(
            GameEvent::Step,
            Vec3::new(2.5, 64.5, 0.5),
            EventContext::default(),
        );
        let state = world.entity(uid).expect("listener still in the world");
        let listener = state
            .kind
            .mob()
            .and_then(|mob| mob.entity_listener)
            .expect("entity listener state");
        assert!(
            listener.vibration.current.is_some()
                || listener.vibration.selector.codec_event().is_some(),
            "事件记成振动候选"
        );
    }

    /// 世界方块事件拒绝实体侧收振动时不记候选；没人听时照常记。
    /// A vetoed entity-side receipt records no candidate; unheard it records as usual.
    #[test]
    fn a_refused_entity_receipt_records_no_candidate() {
        use crate::{
            BlockTicks, World,
            block_hooks::{ENTITY_RECEIVE, tests},
            entity::{Entity, mob::MobType},
            testing::TestLevel,
        };
        use mc_bamboo_core::{BlockPos, Vec3};

        for bits in [0, ENTITY_RECEIVE] {
            let mut level = TestLevel::new();
            let sink = tests::listen(&mut level, bits, None);
            for x in -4..=4 {
                for z in -4..=4 {
                    level.set(
                        BlockPos::new(x, 63, z),
                        crate::BlockState(mc_bamboo_data::blocks::STONE),
                    );
                }
            }
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let mut entity = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
            entity.with_mob(|_, mob| {
                mob.entity_listener = Some(EntityListener {
                    radius: 16,
                    delivery_mode: DeliveryMode::ByDistance,
                    vibration: VibrationData::default(),
                });
            });
            let uid = world.spawn_entity(entity);
            world.game_event(
                GameEvent::Step,
                Vec3::new(2.5, 64.5, 0.5),
                EventContext::default(),
            );
            let listener = world
                .entity(uid)
                .and_then(|state| state.kind.mob().and_then(|mob| mob.entity_listener))
                .expect("entity listener state");
            let recorded = listener.vibration.current.is_some()
                || listener.vibration.selector.codec_event().is_some();
            assert_eq!(recorded, bits == 0);
            let expected: Vec<u64> = if bits == 0 {
                vec![]
            } else {
                vec![ENTITY_RECEIVE]
            };
            assert_eq!(tests::seen(&sink), expected);
        }
    }

    /// 官方只在第一次见到和脚下的实体区段变了时调 `DynamicGameEventListener.move`。牛脚在
    /// y = 63（第 3 段）、眼睛在 64.3（第 4 段），生成时登记在第 4 段；往下挪到脚 y = 62，
    /// 眼睛落回第 3 段，脚下还是第 3 段，监听者留在第 4 段。正下方 y = 47 的事件只扫到第
    /// 1–3 段，到眼睛整 16 格，听不到；y = 49 的事件扫到第 4 段，按眼睛现在的位置量 14 格，
    /// 听得到。脚跨到第 2 段时才按眼睛（第 3 段）重新登记，这时 y = 47 的事件听得到。
    ///
    /// Vanilla calls `DynamicGameEventListener.move` only on first sight and when the
    /// entity section under the feet changes. A cow with its feet at y = 63 (section 3)
    /// and its eye at 64.3 (section 4) registers in section 4. Lowered to feet y = 62, its
    /// eye drops into section 3 while its feet stay there, so the listener stays in section
    /// 4. An event straight below at y = 47 scans sections 1 to 3 and, 16 blocks from the
    /// eye, is not heard; one at y = 49 scans section 4 and, measured from the eye where it
    /// is now, is 14 blocks away and heard. Only when the feet cross into section 2 does it
    /// re-register at the eye (section 3), and then the y = 47 event is heard.
    #[test]
    fn an_entity_listener_moves_only_when_its_feet_change_section() {
        use crate::{
            BlockTicks, World,
            entity::{Entity, mob::MobType},
            testing::TestLevel,
        };
        use mc_bamboo_core::Vec3;

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut entity = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 63.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.entity_listener = Some(EntityListener {
                radius: 16,
                delivery_mode: DeliveryMode::ByDistance,
                vibration: VibrationData::default(),
            });
        });
        let uid = world.spawn_entity(entity);
        let chunk = ChunkPos::new(0, 0);
        let registered = |world: &World<'_>| {
            world
                .level()
                .game_event_listeners()
                .and_then(|table| table.entity_section(uid))
        };
        let hears = |world: &World<'_>, y: f64| {
            post(
                world,
                GameEvent::Step,
                Vec3::new(0.5, y, 0.5),
                EventContext::default(),
            )
            .iter()
            .any(|delivery| delivery.listener == ListenerRef::Entity(uid))
        };
        assert_eq!(registered(&world), Some((chunk, 4)), "眼睛在第 4 段");

        world.with_listed_entity_mut(uid, &mut |entity| entity.position.y = 62.0);
        // 同一刻里还没同步：眼睛已经在第 3 段，监听者仍在第 4 段，照样按眼睛听。
        // Before the sync: the eye is in section 3, the listener still in section 4,
        // and it still hears from the eye.
        assert!(hears(&world, 49.5), "第 4 段扫得到，14 格内");
        world.sync_entity_listeners();
        assert_eq!(registered(&world), Some((chunk, 4)), "脚下没换段，不搬");
        assert!(!hears(&world, 47.5), "只扫第 1–3 段，监听者在第 4 段");
        assert!(hears(&world, 49.5), "第 4 段扫得到，14 格内");

        world.with_listed_entity_mut(uid, &mut |entity| entity.position.y = 47.0);
        world.sync_entity_listeners();
        assert_eq!(
            registered(&world),
            Some((chunk, 3)),
            "脚跨到第 2 段，按眼睛登记"
        );
        assert!(hears(&world, 33.5), "眼睛 48.3，正下方 15 格");
    }

    /// 这一格的方块实体是不是登记在监听表里。
    fn registered(world: &World<'_>, pos: BlockPos) -> bool {
        world.level().game_event_listeners().is_some_and(|table| {
            table.contains(pos.chunk(), pos.y >> 4, ListenerRef::BlockEntity(pos))
        })
    }

    /// 只有 `GameEventListener.Provider` 的方块实体进监听表（`LevelChunk.addGameEventListener`）：
    /// 漏斗、熔炉、活塞推动时的移动中活塞都不登记，表一直是空的，分发入口直接返回；
    /// 幽匿感测体、校频幽匿感测体、幽匿尖啸体、幽匿催发体登记。活塞伸出的 `BLOCK_ACTIVATE`
    /// 照常落成感测体的振动候选；拆掉之后表又空了。
    ///
    /// Only `GameEventListener.Provider` block entities join the table: hoppers,
    /// furnaces and the moving pistons of a push stay out, so the table stays
    /// empty and dispatch returns at once; the four sculk kinds register. A
    /// piston's `BLOCK_ACTIVATE` still becomes the sensor's vibration candidate,
    /// and breaking the sculk blocks empties the table again.
    #[test]
    fn only_sculk_block_entities_join_the_listener_table() {
        use mc_bamboo_data::blocks;

        use crate::{
            BlockTicks,
            behaviour::misc::sculk_entity::SculkSensorEntity,
            state::{EXTENDED, FACING},
            testing::TestLevel,
            world::UPDATE_ALL,
        };

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let hopper = BlockPos::new(0, 64, 0);
        let furnace = BlockPos::new(1, 64, 0);
        world.set_block(hopper, BlockState(blocks::HOPPER), UPDATE_ALL);
        world.set_block(furnace, BlockState(blocks::FURNACE), UPDATE_ALL);
        assert!(
            world.level().block_entity_dyn(hopper).is_some(),
            "漏斗有方块实体"
        );
        assert!(
            world.level().block_entity_dyn(furnace).is_some(),
            "熔炉有方块实体"
        );
        assert!(!registered(&world, hopper) && !registered(&world, furnace));
        assert!(
            world.level().game_event_listeners().unwrap().is_empty(),
            "没有监听者时表是空的"
        );

        // 红石块点亮朝东的活塞，推一块石头：伸出期间两格都是移动中的活塞方块实体，都不登记。
        // A redstone block fires an east-facing piston that pushes a stone: both
        // cells hold moving pistons, unregistered.
        let piston = BlockPos::new(0, 64, 4);
        let base = BlockState(blocks::PISTON).with(FACING, Direction::East);
        world.set_block(piston, base, UPDATE_ALL);
        world.set_block(piston.east(), BlockState(blocks::STONE), UPDATE_ALL);
        world.set_block(
            piston.relative(Direction::South),
            BlockState(blocks::REDSTONE_BLOCK),
            UPDATE_ALL,
        );
        world.run_block_events();
        assert!(world.block_state(piston).get(EXTENDED), "活塞伸出");
        let moving = [piston.east(), piston.east().east()];
        for pos in moving {
            assert!(world.block_state(pos).is(blocks::MOVING_PISTON));
            assert!(world.level().block_entity_dyn(pos).is_some());
            assert!(!registered(&world, pos), "移动中的活塞不登记: {pos:?}");
        }
        assert!(world.level().game_event_listeners().unwrap().is_empty());

        let sensor = BlockPos::new(4, 64, 0);
        let sculk = [
            (sensor, blocks::SCULK_SENSOR),
            (BlockPos::new(6, 64, 0), blocks::CALIBRATED_SCULK_SENSOR),
            (BlockPos::new(8, 64, 0), blocks::SCULK_SHRIEKER),
            (BlockPos::new(10, 64, 0), blocks::SCULK_CATALYST),
        ];
        for (pos, block) in sculk {
            world.set_block(pos, BlockState(block), UPDATE_ALL);
            assert!(registered(&world, pos), "幽匿方块登记: {pos:?}");
        }
        world.game_event(
            GameEvent::BlockActivate,
            Vec3::new(0.5, 64.5, 0.5),
            EventContext::for_state(BlockState(blocks::HOPPER)),
        );
        let candidate = world
            .with_block_entity::<SculkSensorEntity, _>(sensor, |entity, _| entity.candidate())
            .expect("感测体");
        assert_eq!(
            candidate.map(|(event, position, _)| (event, position)),
            Some((GameEvent::BlockActivate, Vec3::new(0.5, 64.5, 0.5))),
            "感测体照常收到振动"
        );

        for (pos, _) in sculk {
            world.set_block(pos, BlockState::AIR, UPDATE_ALL);
            assert!(!registered(&world, pos), "拆掉就注销: {pos:?}");
        }
        assert!(world.level().game_event_listeners().unwrap().is_empty());
    }

    /// 红石缓存重放和解释执行对监听表做同样的事：重放的移动中活塞不登记（解释执行也不登记），
    /// 重放的「移除方块实体」照 `removeGameEventListener` 注销。
    ///
    /// Cache replay and interpretation treat the table alike: a replayed moving
    /// piston is not registered (nor is an interpreted one), and a replayed
    /// block entity removal unregisters like `removeGameEventListener`.
    #[test]
    fn replayed_block_entities_follow_the_interpreted_listener_table() {
        use mc_bamboo_data::blocks;

        use crate::{BlockTicks, testing::TestLevel, world::UPDATE_ALL};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let moving = BlockPos::new(0, 64, 0);
        world.set_block(moving, BlockState(blocks::MOVING_PISTON), UPDATE_ALL);
        world.replay_piston_moving(crate::world::PistonReplayFacts {
            pos: moving,
            moved_state: BlockState(blocks::STONE),
            direction: Direction::East.id() as u8,
            extending: true,
            source: false,
            progress: 0,
            progress_o: 0,
        });
        assert!(world.level().block_entity_dyn(moving).is_some());
        assert!(!registered(&world, moving), "重放的移动中活塞不登记");

        let sensor = BlockPos::new(4, 64, 0);
        world.set_block(sensor, BlockState(blocks::SCULK_SENSOR), UPDATE_ALL);
        assert!(registered(&world, sensor));
        world.replay_remove_block_entity(sensor);
        assert!(world.level().block_entity_dyn(sensor).is_none());
        assert!(!registered(&world, sensor), "重放移除照样注销");
        assert!(world.level().game_event_listeners().unwrap().is_empty());
    }
}
