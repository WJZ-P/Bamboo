//! 玩家互相可见：配对、持续同步、元数据和装备。
//!
//! 同步状态每名玩家一份，所有观察者共用。新观察者从上次发出去的状态开始，
//! 下一个位移才接得上，同一个包也只要编码一次。

use std::{collections::BTreeSet, mem};

use mc_bamboo_core::{Hand, Vec3, mth};
use mc_bamboo_data::registries::entity_type;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{
        ABILITY_FLAG_FLYING, AddEntity, BundleDelimiter, ClientInformation,
        ENTITY_FLAG_FALL_FLYING, ENTITY_FLAG_SHIFT_KEY_DOWN, ENTITY_FLAG_SPRINTING,
        EffectParticle, EntityData, EntityPositionSync, EquipmentSlot,
        GameMode, HumanoidArm, INPUT_FLAG_SHIFT, MoveEntityPos, MoveEntityPosRot, MoveEntityRot,
        PlayerCommandKind, Pose, PositionDelta, PositionPath, RemoveEntities, RotateHead,
        SetEntityData, SetEntityMotion, SetEquipment, SwingAnimation, SwingAnimationType, VecDelta,
        pack_degrees,
    },
};

use crate::{
    inbound::PlayerId,
    links::{Links, Viewers, encode_frames},
    player::Player,
    region::Region,
};

/// 玩家的 `updateInterval`：每 2 tick 一个周期。
const UPDATE_INTERVAL: u64 = 2;
/// 静止的玩家也每隔这么多 tick 发一次位置。
const FORCED_POSITION_PERIOD: u64 = 60;
/// 超过这么多个周期没有全量同步时发一次。
const FORCED_SYNC_CYCLES: u32 = 400;
/// 2⁻¹⁷。和位移的平方比较，所以实际阈值约 0.00276 格。
const POSITION_TOLERANCE: f64 = 1.0 / 131_072.0;
/// 玩家的 `clientTrackingRange` 是 32 区块。
const MAX_TRACKING_RANGE: i32 = 512;
const BLOCKS_PER_CHUNK: i32 = 16;
/// 官方 `LivingEntity.DATA_HEALTH_ID` 的默认值是 1，玩家构造函数才设成 20。
const DEFAULT_HEALTH_ON_PAIRING: f32 = 20.0;

pub(crate) use mc_bamboo_blocks::entity::mob::equipment::SLOTS as EQUIPMENT_SLOTS;

/// 上次发出去的装备。官方 `LivingEntity.equipmentHasChanged` 用 `ItemStack.matches` 比，
/// 所以物品、数量和组件任何一样变了都要重发。
const NO_EQUIPMENT: ItemStack = ItemStack::empty();

/// 玩家元数据里服务端维护的部分。其余 index 一直是默认值，不用发。
#[derive(Debug, Clone, PartialEq)]
struct Metadata {
    shared_flags: u8,
    pose: Pose,
    ticks_frozen: i32,
    health: f32,
    weapon_use_flags: u8,
    main_hand: HumanoidArm,
    model_customisation: u8,
    /// `Player.DATA_PLAYER_ABSORPTION_ID`。
    absorption: f32,
    /// `Player.DATA_SCORE_ID`。
    score: i32,
    /// `LivingEntity.DATA_EFFECT_PARTICLES` 的粒子列表。
    effect_particles: Vec<EffectParticle>,
    /// `LivingEntity.DATA_EFFECT_AMBIENCE_ID`。
    effect_ambience: bool,
    arrows: i32,
    stingers: i32,
    /// `Player.DATA_SHOULDER_PARROT_LEFT` / `RIGHT`：肩膀上鹦鹉的品种 ID。
    shoulder_left: Option<i32>,
    shoulder_right: Option<i32>,
}

impl Metadata {
    /// 官方定义的默认值。血量的默认值是 1，玩家的构造函数才设成 20，所以配对时总要发。
    const DEFAULT: Self = Self {
        shared_flags: 0,
        pose: Pose::Standing,
        ticks_frozen: 0,
        health: 1.0,
        weapon_use_flags: 0,
        main_hand: HumanoidArm::Right,
        model_customisation: 0,
        absorption: 0.0,
        score: 0,
        effect_particles: Vec::new(),
        effect_ambience: false,
        arrows: 0,
        stingers: 0,
        shoulder_left: None,
        shoulder_right: None,
    };

    fn of(player: &Player) -> Self {
        Self {
            shared_flags: player.sync.shared_flags,
            pose: player.sync.pose(player.motion.is_fall_flying_pose()),
            ticks_frozen: player.environment.ticks_frozen,
            health: player.health.health,
            // `DATA_LIVING_ENTITY_FLAGS`：使用物品位（0/1）加自旋攻击位（4）。武器、盾牌和
            // 吃喝、山羊角一样都走 `startUsingItem`，两种使用状态不会同时存在。
            // `DATA_LIVING_ENTITY_FLAGS`: the using-item bits (0/1) plus the
            // auto-spin-attack bit (4). Weapons, shields, food and goat horns all go
            // through `startUsingItem`; the two use states never coexist.
            weapon_use_flags: player
                .weapon_use
                .as_ref()
                .map(|active| active.hand)
                .or_else(|| player.use_item.as_ref().map(|using| using.hand))
                .map_or(0, |hand| 1 | (u8::from(hand == Hand::Off) << 1))
                | crate::player_auto_spin::living_flag(player),
            main_hand: player.client.main_hand,
            model_customisation: player.client.model_customisation,
            absorption: player.health.absorption,
            score: player.score,
            effect_particles: player.effects.particles(),
            effect_ambience: player.effects.all_ambient(),
            arrows: player.arrows.count,
            stingers: player.stingers.count,
            shoulder_left: player.shoulder.left_variant(),
            shoulder_right: player.shoulder.right_variant(),
        }
    }

    /// 和 `previous` 不同的项，index 升序。
    fn changes_since(&self, previous: &Self, frozen_dirty: bool) -> Vec<EntityData> {
        let flags = self.shared_flags != previous.shared_flags;
        let pose = self.pose != previous.pose;
        let health = self.health != previous.health;
        let main_hand = self.main_hand != previous.main_hand;
        let model = self.model_customisation != previous.model_customisation;
        let particles = self.effect_particles != previous.effect_particles;
        let ambience = self.effect_ambience != previous.effect_ambience;
        let shoulder_left = self.shoulder_left != previous.shoulder_left;
        let shoulder_right = self.shoulder_right != previous.shoulder_right;
        [
            flags.then_some(EntityData::SharedFlags(self.shared_flags)),
            pose.then_some(EntityData::Pose(self.pose)),
            (frozen_dirty || self.ticks_frozen != previous.ticks_frozen)
                .then_some(EntityData::TicksFrozen(self.ticks_frozen)),
            (self.weapon_use_flags != previous.weapon_use_flags)
                .then_some(EntityData::LivingFlags(self.weapon_use_flags)),
            health.then_some(EntityData::Health(self.health)),
            main_hand.then_some(EntityData::MainHand(self.main_hand)),
            model.then_some(EntityData::ModelCustomisation(self.model_customisation)),
            (self.absorption != previous.absorption)
                .then_some(EntityData::PlayerAbsorption(self.absorption)),
            (self.score != previous.score).then_some(EntityData::PlayerScore(self.score)),
            particles.then_some(EntityData::EffectParticles(self.effect_particles.clone())),
            ambience.then_some(EntityData::EffectAmbience(self.effect_ambience)),
            (self.arrows != previous.arrows).then_some(EntityData::ArrowCount(self.arrows)),
            (self.stingers != previous.stingers).then_some(EntityData::StingerCount(self.stingers)),
            shoulder_left.then_some(EntityData::ShoulderParrotLeft(self.shoulder_left)),
            shoulder_right.then_some(EntityData::ShoulderParrotRight(self.shoulder_right)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// 一名玩家的同步状态。`entities.md` 7.1。
#[derive(Debug)]
pub(crate) struct EntitySync {
    /// `ServerPlayer.isSleeping()`：睡在床上时元数据里的姿势是 `SLEEPING`。
    ///
    /// `ServerPlayer.isSleeping()`: while in bed the metadata pose is `SLEEPING`.
    pub(crate) sleeping: bool,
    /// 元数据 index 0 的标志字节。`entities.md` 第 10 节。
    pub(crate) shared_flags: u8,
    /// 跳跃、击退等要求在本刻检查速度变化。 / A jump or impulse requests a velocity check this tick.
    pub(crate) needs_sync: bool,
    /// markHurt 要求同步给自己和旁观者，近战主目标可提前消费。
    /// markHurt requests motion for self and viewers unless melee already consumed it.
    pub(crate) sync_velocity: bool,
    /// 实体刻前的追踪结果。 / Motion sampled before entities tick.
    pending_motion: Option<TrackedMotion>,
    /// 观察者上次收到的速度。 / The last velocity sent to observers.
    last_sent_movement: Vec3,
    /// 元数据变了：这一 tick 进入周期，把变化发给观察者和玩家自己。
    pub(crate) metadata_dirty: bool,
    /// 冻结值在两次同步之间变了又变回去时，`packDirty` 仍然带上这项。
    /// `packDirty` includes the frozen value even after it changes back between syncs.
    frozen_ticks_dirty: bool,
    /// 0 号标志字节在 `SynchedEntityData` 里被强制标脏：值没变也要在下一个周期发出。
    /// 官方 `stopFallFlying` 先设再清这一位，`packDirty` 只看 `DataItem.isDirty()`。
    pub(crate) force_shared_flags: bool,
    /// 按着潜行键。来自 `player_input`。
    pub(crate) shift_key_down: bool,
    /// 最近一次 `player_input` 的完整按键位，供 `ServerPlayer.getLastClientMoveIntent` 用。
    ///
    /// Last `player_input` bitmask for `ServerPlayer.getLastClientMoveIntent`.
    pub(crate) last_input_flags: u8,
    /// 正在飞行。来自 `player_abilities`。
    pub(crate) flying: bool,
    /// 上次发出去的位置，客户端按它解码位移。
    base: Vec3,
    /// 上次发出去的角度，都是 [`pack_degrees`] 的结果。
    last_yaw: u8,
    last_pitch: u8,
    last_head: u8,
    was_on_ground: bool,
    tick_count: u64,
    /// 距上次全量同步的周期数。
    teleport_delay: u32,
    /// 距上个周期的 tick 数。从 -1 开始，所以第一个周期是 0。
    ticks_since_cycle: i32,
    /// 上次发出去的元数据。
    sent_metadata: Metadata,
    /// 上次比较时的装备，和 [`EQUIPMENT_SLOTS`] 一一对应。
    sent_equipment: [ItemStack; EQUIPMENT_SLOTS.len()],
    /// 上次同步出去的可同步属性状态（脏属性同步用；进服时为空表示还没发过）。
    ///
    /// Last-synced syncable-attribute states, for dirty attribute sync. Empty
    /// until the first sync after joining / respawning.
    pub(crate) sent_attributes: Vec<crate::player_attributes::AttributeState>,
    /// 看得见这名玩家的人。它们的客户端里有这个实体。
    seen_by: Viewers,
    /// 配对以外改过 `seen_by`（离开、换维度）或者进了岛的次数：变了的话这名玩家的配对下一刻
    /// 整个重判（[`pairing`]）。
    ///
    /// How many times `seen_by` changed outside pairing (leaving, changing
    /// dimension) or the player entered the region; a change makes the next
    /// pairing judge all of this player's pairs ([`pairing`]).
    pairing_epoch: u32,
}

impl EntitySync {
    /// 反弹的 syncPosition 只让追踪器进入下个更新周期，不单独请求速度包。
    /// Bounce sets syncPosition, advancing to the next tracking interval without forcing velocity.
    pub(crate) fn sync_position(&mut self) {
        self.tick_count += UPDATE_INTERVAL - self.tick_count % UPDATE_INTERVAL;
    }

    /// 看得见这名玩家的人。
    ///
    /// The players who can see this player.
    pub(crate) fn seen_by(&self) -> &BTreeSet<PlayerId> {
        &self.seen_by
    }

    /// 测试用：直接摆观察者，不走配对。
    ///
    /// Test only: set the observers directly, without pairing.
    #[cfg(test)]
    pub(crate) fn seen_by_mut(&mut self) -> &mut BTreeSet<PlayerId> {
        &mut self.seen_by
    }

    /// 玩家进入世界时调用，这时朝向是 0，人不在地上。
    ///
    /// 进服第 6 步把 `client` 里的皮肤外层和主手发给了玩家自己，所以这两项算已经发过。
    pub(crate) fn new(position: Vec3, client: &ClientInformation) -> Self {
        Self {
            sleeping: false,
            shared_flags: 0,
            needs_sync: false,
            sync_velocity: false,
            pending_motion: None,
            last_sent_movement: Vec3::default(),
            metadata_dirty: false,
            frozen_ticks_dirty: false,
            force_shared_flags: false,
            shift_key_down: false,
            last_input_flags: 0,
            flying: false,
            base: position,
            last_yaw: 0,
            last_pitch: 0,
            last_head: 0,
            was_on_ground: false,
            tick_count: 0,
            teleport_delay: 0,
            ticks_since_cycle: -1,
            sent_metadata: Metadata {
                health: DEFAULT_HEALTH_ON_PAIRING,
                main_hand: client.main_hand,
                model_customisation: client.model_customisation,
                ..Metadata::DEFAULT
            },
            sent_equipment: [const { NO_EQUIPMENT }; EQUIPMENT_SLOTS.len()],
            sent_attributes: Vec::new(),
            seen_by: Viewers::default(),
            pairing_epoch: 0,
        }
    }

    /// 这名玩家的配对下一刻要整个重判：配对以外改了 `seen_by`，或者刚进这个岛。
    ///
    /// Make the next pairing judge all of this player's pairs: `seen_by`
    /// changed outside pairing, or the player just entered the region.
    pub(crate) fn invalidate_pairing(&mut self) {
        self.pairing_epoch = self.pairing_epoch.wrapping_add(1);
    }

    /// 蹲着：按着潜行键并且没在飞。创造模式飞行时按潜行键是下降，姿势不变。
    /// 放置方块时用它决定眼高和碰撞盒。
    pub(crate) fn is_crouching(&self) -> bool {
        self.shift_key_down && !self.flying && !self.is_fall_flying()
    }

    /// `isSprinting()`：共享标志里的疾跑位。
    ///
    /// `isSprinting()`: the sprinting bit of the shared flags.
    pub(crate) fn is_sprinting(&self) -> bool {
        self.shared_flags & ENTITY_FLAG_SPRINTING != 0
    }

    /// 共享标志里的滑翔位。
    /// The fall-flying bit in the shared flags.
    pub(crate) fn is_fall_flying(&self) -> bool {
        self.shared_flags & ENTITY_FLAG_FALL_FLYING != 0
    }

    /// 设置滑翔标志。
    /// Set the fall-flying flag.
    pub(crate) fn set_fall_flying(&mut self, enabled: bool) {
        self.set_shared_flag(ENTITY_FLAG_FALL_FLYING, enabled);
    }

    /// 其他玩家的姿势完全由 index 6 决定，客户端不会根据潜行位自己推算。
    pub(crate) fn pose(&self, fall_flying: bool) -> Pose {
        if self.sleeping {
            Pose::Sleeping
        } else if fall_flying {
            Pose::FallFlying
        } else if self.is_crouching() {
            Pose::Crouching
        } else {
            Pose::Standing
        }
    }

    fn set_shared_flag(&mut self, flag: u8, enabled: bool) {
        if enabled {
            self.shared_flags |= flag;
        } else {
            self.shared_flags &= !flag;
        }
    }

    /// 将 `DATA_TICKS_FROZEN` 标脏。 / Marks `DATA_TICKS_FROZEN` dirty.
    pub(crate) fn mark_frozen_ticks_dirty(&mut self) {
        self.frozen_ticks_dirty = true;
        self.metadata_dirty = true;
    }

    /// 把同一份字节发给每个观察者。
    pub(crate) fn send_to_viewers(&mut self, links: &mut Links, frames: &[u8]) {
        links.multicast(&mut self.seen_by, frames);
    }
}

/// tick 第 3 阶段：`head_yaw`、姿势、元数据脏标记。`entities.md` 第 13 节。
/// `Entity` 的共享标志位：着火 0、潜行 1、隐身 2、发光 6。
const ENTITY_FLAG_ON_FIRE: u8 = 0x01;
const ENTITY_FLAG_INVISIBLE: u8 = 0x04;
const ENTITY_FLAG_GLOWING: u8 = 0x40;

pub(crate) fn update_derived_state(region: &mut Region) {
    let blocks = crate::player_move::PlayerBlocks::new(&region.chunks, &region.block_entities);
    for player in region.players.values_mut() {
        if player.sync.is_fall_flying() || player.motion.is_fall_flying_pose() {
            crate::player_move::update_body(player, &blocks);
        }
        player.head_yaw = player.yaw;
        // `Entity.setSharedFlag(0, isOnFire())`。
        if crate::player_environment::is_on_fire(player) {
            player.sync.shared_flags |= ENTITY_FLAG_ON_FIRE;
        } else {
            player.sync.shared_flags &= !ENTITY_FLAG_ON_FIRE;
        }
        // `LivingEntity.updateInvisibilityStatus` / `updateGlowingStatus`：
        // 效果表有隐身 / 发光时置位，效果消失时清位。
        for (flag, effect) in [
            (
                ENTITY_FLAG_INVISIBLE,
                mc_bamboo_data::registries::mob_effect::INVISIBILITY,
            ),
            (
                ENTITY_FLAG_GLOWING,
                mc_bamboo_data::registries::mob_effect::GLOWING,
            ),
        ] {
            if player.effects.has(effect) {
                player.sync.shared_flags |= flag;
            } else {
                player.sync.shared_flags &= !flag;
            }
        }
        player.sync.metadata_dirty |= Metadata::of(player) != player.sync.sent_metadata;
    }
}

/// tick 第 6 阶段：`visible` 配对和解除，然后每名玩家 `send_changes`。
/// `entities.md` 第 4 到 7 节。
///
/// `viewer` 的客户端应该有 `target` 这个实体，当且仅当（[`pairing`] 的 `judge`）：不是同一人；
/// 旁观照官方 `ServerPlayer.broadcastToPlayer`（旁观的观察者只看得见镜头在自己身上的玩家，
/// 不旁观的观察者看不见旁观者）；水平距离不超过观察者的可见距离；观察者已经收到目标所在的
/// 区块。没有滞后区间，条件一不成立就移除；范围看观察者的视距，所以不对称。配对只重判输入
/// 可能变了的对，见 [`pairing`]。
///
/// `viewer` should have `target` exactly when (`judge` in [`pairing`]): they
/// differ; spectators follow official `ServerPlayer.broadcastToPlayer`; the
/// horizontal distance is within the viewer's range; and the viewer already has
/// the target's chunk. No hysteresis; the range is the viewer's, so it is
/// asymmetric. Only pairs whose inputs may have changed are judged.
pub(crate) fn sync_entities(region: &mut Region) {
    use crate::profiler::SubPhase;
    region.profiler.start_sub(SubPhase::PlayerPairing);
    pairing::update_pairings(region);
    region.profiler.end_sub();
    region.profiler.start_sub(SubPhase::PlayerSync);
    for player in region.players.values_mut() {
        send_changes(player, &mut region.links);
    }
    region.profiler.end_sub();
}

/// 一名玩家这一 tick 的观察者变化。
struct ViewerChanges {
    target: PlayerId,
    gained: Vec<PlayerId>,
    lost: Vec<PlayerId>,
}

/// 观察者看得见玩家的水平距离，单位是格。
fn visible_range(view_distance: i32, entity_range: i32) -> f64 {
    f64::from((view_distance * BLOCKS_PER_CHUNK).min(entity_range))
}

fn apply_viewer_changes(region: &mut Region, change: ViewerChanges) {
    let Some(target) = region.players.get_mut(&change.target) else {
        return;
    };
    if !change.lost.is_empty() {
        let frames = encode_frames(&RemoveEntities {
            entity_ids: &[target.id.0],
        });
        for viewer in change.lost {
            target.sync.seen_by.remove(&viewer);
            region.links.send_frames(viewer, &frames);
        }
    }
    if !change.gained.is_empty() {
        let frames = pairing_frames(target);
        // 全量可同步属性单独发（不在配对 bundle 里，官方 D5）：新观察者的客户端
        // 这时才拿到目标的属性基础值和修饰符。
        //
        // Full syncable attributes go separately, outside the pairing bundle
        // (vanilla D5), so a new observer learns the target's attribute state.
        let attributes = crate::player_attributes::full_frames(target);
        for viewer in change.gained {
            target.sync.seen_by.insert(viewer);
            region.links.send_frames(viewer, &frames);
            if let Some(attributes) = &attributes {
                region.links.send_frames(viewer, attributes);
            }
        }
    }
}

/// 把一名玩家介绍给新观察者的 bundle。`entities.md` 第 5 节。
///
/// 位置、角度和元数据都取上次发出去的状态，还没发的变化下一个周期会发给包括它在内的所有观察者。
/// 属性配对时发全量（可同步属性），逐刻的增量由 `player_attributes::sync_dirty` 发。
/// 两个分隔符要和内容一起写进同一条队列，漏掉第二个的话后面的包都会被客户端吞掉，
/// 所以这里返回一整段字节。
fn pairing_frames(player: &Player) -> Vec<u8> {
    let sync = &player.sync;
    let mut frames = encode_frames(&BundleDelimiter);
    frames.extend(encode_frames(&AddEntity {
        entity_id: player.id.0,
        uuid: player.uuid,
        entity_type: entity_type::PLAYER,
        position: sync.base,
        movement: sync.last_sent_movement,
        pitch: sync.last_pitch,
        yaw: sync.last_yaw,
        head_yaw: sync.last_head,
        data: 0,
    }));
    let mut metadata = sync.sent_metadata.changes_since(&Metadata::DEFAULT, false);
    if let Some(bed) = player.sleep {
        metadata.push(EntityData::SleepingPos(Some(bed.pos)));
    }
    frames.extend(encode_frames(&SetEntityData {
        entity_id: player.id.0,
        items: &metadata,
    }));
    let equipment = worn_equipment(player);
    if let Some(packet) = SetEquipment::new(player.id.0, &equipment) {
        frames.extend(encode_frames(&packet));
    }
    // `update_attributes` 配对时不发（D5）：属性的全量 / 增量都由
    // `player_attributes::sync_dirty` 在配对之后的同步阶段发给观察者。
    //
    // `update_attributes` is not part of the pairing bundle (D5); full/dirty
    // attribute packets go to observers via `player_attributes::sync_dirty`.
    frames.extend(encode_frames(&BundleDelimiter));
    frames
}

/// 全部非空的装备槽。
fn worn_equipment(player: &Player) -> Vec<(EquipmentSlot, &ItemStack)> {
    EQUIPMENT_SLOTS
        .into_iter()
        .filter_map(|slot| Some((slot, player.inventory.equipment(slot)?)))
        .filter(|(_, stack)| !stack.is_empty())
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct TrackedMotion {
    movement: Vec3,
    needs_sync: bool,
    sync_velocity: bool,
}

/// 追踪在实体刻之前。保留当时的速度，投射物等在实体刻中的击退留到下一刻同步。
/// Tracking precedes entity ticks. Preserve that velocity and leave projectile hits for the next tick.
pub(crate) fn before_entity_ticks(region: &mut Region) {
    for player in region.players.values_mut() {
        if player.sync.needs_sync || player.sync.sync_velocity {
            let (movement, _) = crate::player_move::melee_motion(&region.chunks, player);
            player.sync.pending_motion = Some(TrackedMotion {
                movement,
                needs_sync: mem::take(&mut player.sync.needs_sync),
                sync_velocity: mem::take(&mut player.sync.sync_velocity),
            });
        }
        // ServerPlayer.tick 递减伤害冷却，受伤动画要到连接的 doTick 才递减。
        // ServerPlayer.tick advances damage cooldown. Hurt animation advances later in doTick.
        player.health.tick_damage_cooldown();
    }
}

/// 每名玩家每 tick 调用一次。 / Once per player per tick.
fn send_changes(player: &mut Player, links: &mut Links) {
    let pending = player.sync.pending_motion.take();
    let forced = pending.filter(|motion| motion.needs_sync);
    player.sync.ticks_since_cycle += 1;
    if player.sync.tick_count.is_multiple_of(UPDATE_INTERVAL)
        || forced.is_some()
        || player.sync.metadata_dirty
        || player.sync.force_shared_flags
    {
        run_cycle(player, links, forced);
    }
    player.sync.tick_count += 1;
    if let Some(motion) = pending.filter(|motion| motion.sync_velocity) {
        let frames = encode_frames(&SetEntityMotion {
            entity_id: player.id.0,
            movement: motion.movement,
        });
        player.sync.send_to_viewers(links, &frames);
        links.send_frames(player.id, &frames);
    }
}

/// 一个周期里包的顺序是固定的：移动包、`set_entity_data`、`rotate_head`。
fn run_cycle(player: &mut Player, links: &mut Links, forced: Option<TrackedMotion>) {
    let yaw = pack_degrees(player.yaw);
    let pitch = pack_degrees(player.pitch);
    let ticks = mem::take(&mut player.sync.ticks_since_cycle);
    player.sync.teleport_delay += 1;

    let movement = choose_movement(player, yaw, pitch);
    let mut frames = Vec::new();
    if !player.riding.is_passenger() && (forced.is_some() || player.sync.is_fall_flying()) {
        let velocity = forced.map_or(player.motion.delta, |motion| motion.movement);
        let difference = velocity.distance_to_sqr(player.sync.last_sent_movement);
        if difference > 1.0e-7 || difference > 0.0 && velocity.length_sqr() == 0.0 {
            player.sync.last_sent_movement = velocity;
            frames.extend(encode_frames(&SetEntityMotion {
                entity_id: player.id.0,
                movement: velocity,
            }));
        }
    }
    if let Some(movement) = movement {
        frames.extend(movement.frames(player, ticks, yaw, pitch));
    }
    let metadata = take_metadata_frames(player);
    frames.extend_from_slice(&metadata);

    if let Some(movement) = movement {
        if movement.has_position() {
            player.sync.base = player.position();
        }
        if movement.has_rotation() {
            player.sync.last_yaw = yaw;
            player.sync.last_pitch = pitch;
        }
    }

    let head_yaw = pack_degrees(player.head_yaw);
    if head_yaw != player.sync.last_head {
        player.sync.last_head = head_yaw;
        frames.extend(encode_frames(&RotateHead {
            entity_id: player.id.0,
            head_yaw,
        }));
    }

    player.sync.send_to_viewers(links, &frames);
    // 皮肤外层和主手在客户端只由这个包写入，所以玩家自己也要收到。
    links.send_frames(player.id, &metadata);
}

/// 这个周期要发的移动包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Movement {
    /// `entity_position_sync`。
    Sync,
    /// `move_entity_pos`。
    Position(PositionDelta),
    /// `move_entity_pos_rot`。
    PositionRotation(PositionDelta),
    /// `move_entity_rot`。
    Rotation,
}

impl Movement {
    fn has_position(self) -> bool {
        !matches!(self, Self::Rotation)
    }

    fn has_rotation(self) -> bool {
        !matches!(self, Self::Position(_))
    }

    /// `ticks` 是距上个周期的 tick 数。`yaw` 和 `pitch` 是打包后的角度。
    fn frames(self, player: &Player, ticks: i32, yaw: u8, pitch: u8) -> Vec<u8> {
        let entity_id = player.id.0;
        let on_ground = player.on_ground;
        match self {
            Self::Sync => encode_frames(&EntityPositionSync {
                entity_id,
                path: position_path(player.position(), ticks),
                yaw: player.yaw,
                pitch: player.pitch,
                on_ground,
            }),
            Self::Position(delta) => encode_frames(&MoveEntityPos {
                entity_id,
                delta: vec_delta(delta, ticks),
                on_ground,
            }),
            Self::PositionRotation(delta) => encode_frames(&MoveEntityPosRot {
                entity_id,
                delta: vec_delta(delta, ticks),
                yaw,
                pitch,
                on_ground,
            }),
            Self::Rotation => encode_frames(&MoveEntityRot {
                entity_id,
                yaw,
                pitch,
                on_ground,
            }),
        }
    }
}

/// 官方的服务端玩家用 `SteppedInterpolationTracker`，所以除了第一个周期都是 1 步的 Stepped。
fn vec_delta(delta: PositionDelta, ticks: i32) -> VecDelta {
    if ticks > 0 {
        VecDelta::Stepped { ticks, delta }
    } else {
        VecDelta::Linear(delta)
    }
}

fn position_path(position: Vec3, ticks: i32) -> PositionPath {
    if ticks > 0 {
        PositionPath::Stepped { position, ticks }
    } else {
        PositionPath::Linear(position)
    }
}

fn choose_movement(player: &mut Player, yaw: u8, pitch: u8) -> Option<Movement> {
    let position = player.position();
    let sync = &mut player.sync;
    if sync.teleport_delay > FORCED_SYNC_CYCLES || sync.was_on_ground != player.on_ground {
        sync.was_on_ground = player.on_ground;
        sync.teleport_delay = 0;
        return Some(Movement::Sync);
    }

    let send_rotation = yaw != sync.last_yaw || pitch != sync.last_pitch;
    let send_position =
        has_moved(sync.base, position) || sync.tick_count.is_multiple_of(FORCED_POSITION_PERIOD);
    if !send_position {
        return send_rotation.then_some(Movement::Rotation);
    }
    // 位移放不进 Short 时也是全量同步，但和上面不同，这里不重置 `teleport_delay`。
    Some(match PositionDelta::between(sync.base, position) {
        None => Movement::Sync,
        Some(delta) if send_rotation => Movement::PositionRotation(delta),
        Some(delta) => Movement::Position(delta),
    })
}

fn has_moved(base: Vec3, position: Vec3) -> bool {
    let dx = position.x - base.x;
    let dy = position.y - base.y;
    let dz = position.z - base.z;
    dx * dx + dy * dy + dz * dz >= POSITION_TOLERANCE
}

/// 取走这个周期要发的元数据：`changes_since` 的变化项，加上被强制标脏的 0 号。
/// 官方 `packDirty` 按 `itemsById` 遍历，所以 index 0 排在最前，和值变没变无关。
fn take_metadata_frames(player: &mut Player) -> Vec<u8> {
    let changed = mem::take(&mut player.sync.metadata_dirty);
    let forced = mem::take(&mut player.sync.force_shared_flags);
    if !changed && !forced {
        return Vec::new();
    }
    let current = Metadata::of(player);
    let frozen_dirty = mem::take(&mut player.sync.frozen_ticks_dirty);
    let mut items = current.changes_since(&player.sync.sent_metadata, frozen_dirty);
    player.sync.sent_metadata = current;
    if forced && !items.first().is_some_and(|item| item.index() == 0) {
        items.insert(0, EntityData::SharedFlags(player.sync.shared_flags));
    }
    if items.is_empty() {
        return Vec::new();
    }
    encode_frames(&SetEntityData {
        entity_id: player.id.0,
        items: &items,
    })
}

/// tick 第 7 阶段：比较装备，发 `set_equipment`。`entities.md` 第 11 节。
pub(crate) fn send_equipment_changes(region: &mut Region) {
    for player in region.players.values_mut() {
        if region
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::PLAYER_ARMOR_CHANGE)
        {
            notify_armor(&mut region.plugins, region.global.time.0, player);
        }
        send_equipment_change(player, &mut region.links);
    }
}

/// 开始使用物品时立即把这只手发给观察者，不改常规装备差量的基准。
/// Send the active hand immediately without changing the regular equipment baseline.
pub(crate) fn send_using_hand(region: &mut Region, id: PlayerId, hand: Hand, stack: &ItemStack) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.sync.seen_by.is_empty() {
        return;
    }
    let slot = match hand {
        Hand::Main => EquipmentSlot::MainHand,
        Hand::Off => EquipmentSlot::OffHand,
    };
    let equipment = [(slot, stack)];
    if let Some(packet) = SetEquipment::new(id.0, &equipment) {
        player
            .sync
            .send_to_viewers(&mut region.links, &encode_frames(&packet));
    }
}

#[cold]
fn notify_armor(
    plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
    player: &Player,
) {
    let item = |stack: &ItemStack| if stack.is_empty() { -1 } else { stack.item };
    for (slot, old) in EQUIPMENT_SLOTS.into_iter().zip(&player.sync.sent_equipment) {
        if matches!(
            slot,
            EquipmentSlot::Feet | EquipmentSlot::Legs | EquipmentSlot::Chest | EquipmentSlot::Head
        ) && let Some(current) = player.inventory.equipment(slot)
            && !old.matches(current)
        {
            crate::plugin::armor_changed(plugins, now, player, slot, item(old), item(current));
        }
    }
}

/// 只发变了的槽，只发给观察者：玩家自己的物品栏是客户端说了算。
fn send_equipment_change(player: &mut Player, links: &mut Links) {
    let mut changed = Vec::new();
    for (slot, sent) in EQUIPMENT_SLOTS
        .into_iter()
        .zip(&mut player.sync.sent_equipment)
    {
        let Some(stack) = player.inventory.equipment(slot) else {
            continue;
        };
        if !sent.matches(stack) {
            *sent = stack.clone();
            changed.push((slot, stack));
        }
    }
    if let Some(packet) = SetEquipment::new(player.id.0, &changed) {
        player.sync.send_to_viewers(links, &encode_frames(&packet));
    }
}

/// 离开第 3、4 步：给这名玩家的 `seen_by` 发 `remove_entities`，再把它从所有人的
/// `seen_by` 里删掉。这时玩家还在 `region.players` 里。`coverage.md` 4.2，`entities.md` 第 6 节。
pub(crate) fn on_leave(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        let frames = encode_frames(&RemoveEntities {
            entity_ids: &[id.0],
        });
        player.sync.send_to_viewers(&mut region.links, &frames);
        player.sync.invalidate_pairing();
    }
    for player in region.players.values_mut() {
        player.sync.seen_by.remove(&id);
    }
}

/// 玩家换维度（官方 `removePlayerImmediately(CHANGED_DIMENSION)` 里 `TrackedEntity.broadcastRemoved`）：
/// 看得见他的人收到 `remove_entities`，两个方向的配对都清掉；他自己不收任何移除包（客户端
/// 收到重生包时已经丢了旧维度的全部实体）。
///
/// A player changing dimension (vanilla `removePlayerImmediately(CHANGED_DIMENSION)`,
/// `TrackedEntity.broadcastRemoved`): viewers get `remove_entities` and both
/// directions of pairing are cleared; the player gets no removal packets (the
/// client dropped every old entity on the respawn packet).
pub(crate) fn on_change_dimension(region: &mut Region, id: PlayerId) {
    on_leave(region, id);
    if let Some(player) = region.players.get_mut(&id) {
        player.sync.seen_by.clear();
    }
}

/// 给看得见这名玩家的人发一次 `swing_animation`，不发给玩家自己。`entities.md` 第 9 节。
/// 右键方块成功时 `interaction` 也调用它。
pub(crate) fn broadcast_swing(region: &mut Region, id: PlayerId, hand: Hand) {
    broadcast_swing_with(region, id, hand, SwingAnimationType::Whack, 6);
}

/// `broadcast_swing` 的带自定义动画版本：武器 `attack_animation` 组件给的
/// 动画类型和时长（长矛是刺击）。`SwingAnimation.DEFAULT` 是 `whack` 时长 6。
///
/// `broadcast_swing` with a custom animation, taken from a weapon's
/// `attack_animation` component (a spear stabs). `SwingAnimation.DEFAULT` is
/// `whack` with duration 6.
pub(crate) fn broadcast_swing_with(
    region: &mut Region,
    id: PlayerId,
    hand: Hand,
    animation: SwingAnimationType,
    duration: i32,
) {
    send_swing(
        region,
        SwingAnimation {
            entity_id: id.0,
            hand,
            animation,
            duration,
        },
        false,
    );
}

/// 客户端没有预测的挥手，也就是 `SwingSource.SERVER_ONLY`：玩家自己也要收到。
pub(crate) fn broadcast_swing_with_self(region: &mut Region, id: PlayerId, hand: Hand) {
    send_swing(region, SwingAnimation::default_swing(id.0, hand), true);
}

/// 状态效果只改重启间隔，出站包始终带原始动画时长。
/// Effects only affect restart timing. The packet carries the original animation duration.
pub(crate) fn send_swing(region: &mut Region, packet: SwingAnimation, include_self: bool) {
    let id = PlayerId(packet.entity_id);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if !player
        .swing
        .start_if_able(player.entity_ticks, packet.duration, &player.effects)
    {
        return;
    }
    let frames = encode_frames(&packet);
    player.sync.send_to_viewers(&mut region.links, &frames);
    if include_self {
        region.links.send_frames(id, &frames);
    }
}

/// `punch`：给观察者发 `swing_animation`，并按官方 `handlePunch` 重置攻击冷却。
/// `entities.md` 第 9 节。
///
/// `punch`: broadcast `swing_animation` and reset the attack cooldown as
/// `ServerGamePacketListenerImpl.handlePunch` does.
pub(crate) fn on_punch(region: &mut Region, id: PlayerId) {
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_ANIMATION) != 0
        && crate::plugin::player_animation(region, id)
    {
        return;
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let (animation, duration) =
        mc_bamboo_blocks::entity::mob::swing::attack_swing(player.inventory.held(Hand::Main));
    broadcast_swing_with(region, id, Hand::Main, animation, duration);
    crate::player_attack::on_punch(region, id);
}

/// 官方 `net.minecraft.world.entity.player.Input` 的方向按键位。
const INPUT_FLAG_FORWARD: u8 = 0x01;
const INPUT_FLAG_BACKWARD: u8 = 0x02;
const INPUT_FLAG_LEFT: u8 = 0x04;
const INPUT_FLAG_RIGHT: u8 = 0x08;

/// 官方 `ServerPlayer.getLastClientMoveIntent()` + `Entity.getInputVector(vec, 1.0f, yRot)`。
///
/// Vanilla `ServerPlayer.getLastClientMoveIntent()` + `Entity.getInputVector(vec, 1.0f, yRot)`.
pub(crate) fn last_client_move_intent(flags: u8, y_rot: f32) -> Vec3 {
    let left = flags & INPUT_FLAG_LEFT != 0;
    let right = flags & INPUT_FLAG_RIGHT != 0;
    let forward = flags & INPUT_FLAG_FORWARD != 0;
    let backward = flags & INPUT_FLAG_BACKWARD != 0;
    let xxa: f32 = if left == right {
        0.0
    } else if left {
        1.0
    } else {
        -1.0
    };
    let zza: f32 = if forward == backward {
        0.0
    } else if forward {
        1.0
    } else {
        -1.0
    };
    let raw = Vec3::new(f64::from(xxa), 0.0, f64::from(zza));
    let len_sqr = raw.length_sqr();
    if len_sqr < 1.0e-7 {
        return Vec3::default();
    }
    let scaled = if len_sqr > 1.0 { raw.normalize() } else { raw };
    let rad = f64::from(y_rot * (std::f32::consts::PI / 180.0));
    let sin = f64::from(mth::sin(rad));
    let cos = f64::from(mth::cos(rad));
    Vec3::new(
        scaled.x * cos - scaled.z * sin,
        scaled.y,
        scaled.z * cos + scaled.x * sin,
    )
}

/// `player_input`：潜行与方向按键。姿势由派生状态算出来，和标志位落在同一个 `set_entity_data` 里。
/// `entities.md` 第 10 节。
pub(crate) fn on_player_input(region: &mut Region, id: PlayerId, flags: u8) {
    let shift = flags & INPUT_FLAG_SHIFT != 0;
    let refused = refuses_toggle(region, id, mc_bamboo_plugin::abi::TOGGLE_SNEAK, shift);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::PLAYER_INPUT)
    {
        crate::plugin::player_input(&mut region.plugins, region.global.time.0, player, flags);
    }
    player.sync.last_input_flags = flags;
    if !refused {
        set_shift_key_down(player, shift);
    }
}

/// 插件事件 `PlayerToggle`（Paper 的 `PlayerToggleSneakEvent` / `PlayerToggleSprintEvent` /
/// `PlayerToggleFlightEvent`）：有人听、状态又真的要变时才问，返回真表示拒绝。
/// 没人听时只测一位。
///
/// The `PlayerToggle` plugin event: asked only when someone listens and the state really
/// changes; true refuses. Unheard it costs one bit test.
fn refuses_toggle(region: &mut Region, id: PlayerId, toggle: u8, state: bool) -> bool {
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_TOGGLE) == 0 {
        return false;
    }
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let current = match toggle {
        mc_bamboo_plugin::abi::TOGGLE_SNEAK => player.sync.shift_key_down,
        mc_bamboo_plugin::abi::TOGGLE_SPRINT => player.sync.is_sprinting(),
        _ => player.sync.flying,
    };
    current != state
        && crate::plugin::toggle(
            &mut region.plugins,
            region.global.time.0,
            player,
            toggle,
            state,
        )
}

/// `Entity.setShiftKeyDown`：潜行键和共享标志位一起改。`handlePlayerInput` 和
/// `handleInteract`（`usingSecondaryAction`）都调它。
///
/// `Entity.setShiftKeyDown`: the sneak key and its shared flag together. Both
/// `handlePlayerInput` and `handleInteract` (`usingSecondaryAction`) call it.
pub(crate) fn set_shift_key_down(player: &mut Player, shift: bool) {
    player.sync.shift_key_down = shift;
    player
        .sync
        .set_shared_flag(ENTITY_FLAG_SHIFT_KEY_DOWN, shift);
}

/// `player_abilities`：飞行状态。`entities.md` 第 10 节。
pub(crate) fn on_player_abilities(region: &mut Region, id: PlayerId, flags: u8) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let flying = flags & ABILITY_FLAG_FLYING != 0 && may_fly(player.game_mode);
    if refuses_toggle(region, id, mc_bamboo_plugin::abi::TOGGLE_FLIGHT, flying) {
        // 拒绝时把服务端的能力发回去，客户端回到原来的飞行状态（Paper 的 `onUpdateAbilities`）。
        // A refusal resends the server's abilities so the client returns to its flight state.
        if let Some(player) = region.players.get(&id) {
            let abilities =
                crate::region::abilities_for_player(player.game_mode, player.sync.flying);
            region.links.send(id, &abilities);
        }
        return;
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.sync.flying = flying;
    }
}

/// 官方 `Abilities.mayfly` 的取值。
fn may_fly(game_mode: GameMode) -> bool {
    matches!(game_mode, GameMode::Creative | GameMode::Spectator)
}

/// `player_command`：冲刺、开始滑翔、起跳，以及骑乘时开坐骑物品栏。`entities.md` 第 10 节。
///
/// `player_command`: sprinting, starting to glide, the riding jump and opening
/// the mount inventory. `entities.md` section 10.
pub(crate) fn on_player_command(
    region: &mut Region,
    id: PlayerId,
    action: PlayerCommandKind,
    data: i32,
) {
    match action {
        PlayerCommandKind::StartSprinting | PlayerCommandKind::StopSprinting => {
            let sprinting = action == PlayerCommandKind::StartSprinting;
            if !refuses_toggle(region, id, mc_bamboo_plugin::abi::TOGGLE_SPRINT, sprinting) {
                set_sprinting(region, id, sprinting);
            }
        }
        PlayerCommandKind::StartFallFlying => {
            if region
                .players
                .get(&id)
                .is_some_and(|player| player.motion.client_loaded())
                && !crate::player_glide::try_start(region, id)
            {
                refuse_fall_flying(region, id);
            }
        }
        PlayerCommandKind::StopSleeping => crate::sleep::stop_sleeping(region, id),
        PlayerCommandKind::StartRidingJump => start_riding_jump(region, id, data),
        PlayerCommandKind::StopRidingJump => stop_riding_jump(region, id),
        PlayerCommandKind::OpenInventory => crate::riding::open_vehicle_inventory(region, id),
    }
}

/// `START_RIDING_JUMP`：只对「这名玩家正在控制的载具」生效，官方看
/// `getControlledVehicle()`、`canJump()` 和正数刻度。
///
/// `START_RIDING_JUMP`: only the vehicle this player controls reacts, matching
/// vanilla's `getControlledVehicle()`, `canJump()` and the positive scale.
fn start_riding_jump(region: &mut Region, id: PlayerId, scale: i32) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let Some(vehicle) = player.riding.vehicle else {
        return;
    };
    let time = region.tick.game_time();
    let mut emit_action = None;
    use mc_bamboo_blocks::entity::hooks::{self, EntityEvent, Subject};
    let jump =
        (region.entities.hooks.mask & hooks::JUMP != 0).then(|| region.entities.hooks.clone());
    region.entities.with_mut(vehicle, |entity| {
        entity.with_mob(|me, mob| {
            if let Some(hooks) = &jump
                && scale > 0
                && mob.mob_type.is_equine()
                && !mob.mob_type.is_camel()
                && !mob.equipment.get(EquipmentSlot::Saddle).is_empty()
                && hooks.notify(
                    Subject::of(me, mob.mob_type.entity_type()),
                    EntityEvent::Jump(id.0, scale),
                )
            {
                return;
            }
            if mc_bamboo_blocks::entity::mob::start_riding_jump(me, mob, scale, time)
                == mc_bamboo_blocks::entity::mob::RidingJump::Dashed
            {
                emit_action = Some(me.position);
            }
        })
    });
    // `Camel.handleStartJump` / `AbstractNautilus.handleStartJump` 以载具为源发 `ENTITY_ACTION`。
    // `Camel.handleStartJump` / `AbstractNautilus.handleStartJump` emit `ENTITY_ACTION` from
    // the vehicle.
    if let Some(position) = emit_action
        && region.has_game_event_observers()
    {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.game_event_with_entity(
                mc_bamboo_blocks::game_event::GameEvent::EntityAction,
                position,
                Some(vehicle),
                None,
            );
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// `STOP_RIDING_JUMP`：官方 `handleStopJump` 是空的，这里只确认载具还在。
///
/// `STOP_RIDING_JUMP`: vanilla `handleStopJump` is empty; this only makes sure the
/// vehicle still exists.
fn stop_riding_jump(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let Some(vehicle) = player.riding.vehicle else {
        return;
    };
    let _ = region.entities.public_at(vehicle);
}

pub(crate) fn set_sprinting(region: &mut Region, id: PlayerId, sprinting: bool) {
    if let Some(player) = region.players.get_mut(&id) {
        player
            .sync
            .set_shared_flag(ENTITY_FLAG_SPRINTING, sprinting);
    }
}

/// `stopFallFlying` 把 0 号标志位先设再清，`SynchedEntityData` 里这一项因此标脏：
/// 即使值没变，下一个 `sendDirtyEntityData` 也会把它发给观察者和本人。
/// The set-then-clear in `stopFallFlying` leaves data item 0 dirty, so the next
/// `sendDirtyEntityData` broadcasts it to trackers and self even when unchanged.
fn refuse_fall_flying(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.sync.set_fall_flying(false);
    player.sync.force_shared_flags = true;
}

mod pairing;
#[cfg(test)]
pub(crate) mod reference;
#[cfg(test)]
mod tests;

pub(crate) use pairing::PlayerPairing;
