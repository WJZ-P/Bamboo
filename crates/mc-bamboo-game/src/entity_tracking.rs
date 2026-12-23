//! 世界实体和玩家之间的同步。
//!
//! 对应官方的 `ChunkMap.TrackedEntity` 和 `ServerEntity`：按实体的跟踪范围配对，
//! 配对时发 `add_entity` 和元数据，之后按实体类型的更新间隔发位移、速度和元数据，
//! 实体没了就发 `remove_entities`。
//!
//! 生物走同一套流程：[`TrackedEntity::pairing_packets`] 和 [`TrackedEntity::step`]
//! 是官方 `ServerEntity.sendPairingData` / `sendChanges` 的发包部分。两个函数只产出
//! 「包 ID 的 VarInt + 包体」字节序列，游戏路径和逐刻对拍都调用它们，不另写一份。
//!
//! World entities and their viewers. [`TrackedEntity::pairing_packets`] and
//! [`TrackedEntity::step`] emit the same "VarInt packet id + body" bytes that
//! vanilla's `ServerEntity` does; the live path and the tick-by-tick oracle
//! both call these and no second implementation exists.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_blocks::{
    entity::{EntityPublic, KindPublic, PrimedTnt, mob::farm_variant},
    state::BlockState,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::{entity_types, is_client_syncable_attribute};
use mc_bamboo_protocol::{
    frame::packet_body,
    item::ItemStack,
    packet::ClientboundPacket,
    packet::play::{
        AddEntity, AddTransientBlock, AttributeModifier, AttributeOperation, AttributeSnapshot,
        BlockUpdate, BundleDelimiter, ENTITY_FLAG_INVISIBLE_BIT, EntityData, EntityPositionSync,
        MoveEntityPos, MoveEntityPosRot, MoveEntityRot, PositionDelta, PositionPath,
        ProjectilePower, RemoveEntities, RotateHead, SetEntityData, SetEntityMotion, SetPassengers,
        TakeItemEntity, UpdateAttributes, VecDelta, pack_degrees,
    },
};
use uuid::Uuid;

use crate::{
    inbound::PlayerId,
    links::{Links, Viewers, append_frames, encode_frames},
    player::Player,
    region::Region,
    workers::Workers,
};

/// 位移的平方小于这个数就不发位置，官方的 `7.6293945E-6F`，也就是 `2^-17`。
const POSITION_TOLERANCE: f64 = 1.0 / 131_072.0;
/// 速度的平方变化小于这个数就不发 `set_entity_motion`，官方的 `1.0E-7`。
const MOTION_TOLERANCE: f64 = 1.0e-7;
/// 静止的实体每隔这么多周期也发一次位置。
const FORCED_POS_UPDATE_PERIOD: i32 = 60;
/// 连续这么多次全量同步以后强制再来一次。
const FORCED_TELEPORT_PERIOD: u32 = 400;
/// 跟踪范围按区块算，一格区块 16 格。
const BLOCKS_PER_CHUNK: i32 = 16;

/// `update_attributes` 上一次发过的属性状态（ID、基础值、修饰符、脏代数）。
///
/// Last synced state for `update_attributes` (id, base, modifiers, dirty generation).
type AttributeState = (i32, f64, Vec<(String, f64, i32)>, u64);

/// 同步包写到哪：对拍要一条条「ID + 包体」，线上直接接成带帧长的字节。
///
/// Where sync packets go: the oracle wants "id + body" items, the live path
/// appends length-prefixed frames directly.
trait PacketOut {
    fn put<P: ClientboundPacket>(&mut self, packet: &P);
}

impl PacketOut for Vec<Vec<u8>> {
    fn put<P: ClientboundPacket>(&mut self, packet: &P) {
        self.push(packet_body(packet));
    }
}

/// 线上：帧直接接在缓冲后面，不为每个包另外分配。
///
/// Live path: frames are appended to the buffer without a per-packet allocation.
struct Framed<'b>(&'b mut Vec<u8>);

impl PacketOut for Framed<'_> {
    fn put<P: ClientboundPacket>(&mut self, packet: &P) {
        append_frames(self.0, packet);
    }
}

/// 属性修饰符的运算方式换成协议里的枚举。
fn attribute_operation(
    operation: mc_bamboo_blocks::entity::mob::attributes::Operation,
) -> AttributeOperation {
    use mc_bamboo_blocks::entity::mob::attributes::Operation;
    match operation {
        Operation::AddValue => AttributeOperation::AddValue,
        Operation::AddMultipliedBase => AttributeOperation::AddMultipliedBase,
        Operation::AddMultipliedTotal => AttributeOperation::AddMultipliedTotal,
    }
}

/// 属性修饰符的运算方式在 [`AttributeState`] 里记成的数字。
fn operation_code(operation: mc_bamboo_blocks::entity::mob::attributes::Operation) -> i32 {
    use mc_bamboo_blocks::entity::mob::attributes::Operation;
    match operation {
        Operation::AddValue => 0,
        Operation::AddMultipliedBase => 1,
        Operation::AddMultipliedTotal => 2,
    }
}

/// 一条属性和上次发过的状态逐项相等（和把它抄成 [`AttributeState`] 再比 `==` 一样）。
///
/// One attribute equals its last synced state item by item (the same as
/// copying it into an [`AttributeState`] and comparing with `==`).
fn attribute_unchanged(
    entry: &mc_bamboo_blocks::entity::mob::attributes::Attribute,
    previous: &AttributeState,
) -> bool {
    previous.0 == entry.id
        && previous.1 == entry.base
        && previous.3 == entry.sync_version
        && previous.2.len() == entry.modifiers.len()
        && previous
            .2
            .iter()
            .zip(&entry.modifiers)
            .all(|((id, amount, operation), modifier)| {
                *id == modifier.id
                    && *amount == modifier.amount
                    && *operation == operation_code(modifier.operation)
            })
}

/// 一个世界里全部被跟踪的实体。
#[derive(Debug, Default)]
pub struct EntityTracking {
    tracked: BTreeMap<i32, TrackedEntity>,
    /// 同步实体要用的缓冲，每段实体一份，每刻复用。只用当前线程时用第一份。
    ///
    /// The buffers syncing entities needs, one set per share of entities, reused every tick. A
    /// single thread uses the first.
    desks: Vec<Desk>,
    /// 上一刻配对时每名玩家的样子，按 `PlayerId` 升序。见 [`changed_viewers`]。
    ///
    /// How each player looked at last tick's pairing, ascending by `PlayerId`.
    /// See [`changed_viewers`].
    viewer_keys: Vec<(PlayerId, ViewerKey)>,
}

impl EntityTracking {
    /// 岛拆分（岛的实施计划 3.3「实体追踪的配对」）：配对按实体跟着走，`seen_by` 原样带走，
    /// 不清空重建（重建会重发生成包，玩家看得见）。`entities` 是搬走的实体的网络 ID。
    /// 实体已经没了、还等着下一刻发移除包的条目跟着它的观察者走。视野不跨岛
    /// （4.2），所以观察者和实体总在同一边（调试构建断言）。
    ///
    /// Island split: pairings follow their entity with `seen_by` intact (a
    /// rebuild would resend spawn packets). Entries whose entity is already
    /// gone follow their viewers. Viewers and entity are always on the same
    /// island (4.2), asserted in debug builds.
    pub(crate) fn split_off(
        &mut self,
        entities: &BTreeSet<i32>,
        players: &BTreeSet<PlayerId>,
    ) -> Self {
        self.split_off_with(entities, players, |_, seen_by, entity_moves| {
            entity_moves || (!seen_by.is_empty() && seen_by.is_subset(players))
        })
    }

    /// 命令可以在观察者重算前把活实体搬过切口。拆链路前解除跨边配对，追踪基准跟实体走。
    ///
    /// A command can move a live entity across the cut before pairing runs.
    /// Remove cross-cut viewers while both sides' links are available, keeping
    /// the sync baseline with the entity.
    pub(crate) fn split_off_after_command(
        &mut self,
        entities: &BTreeSet<i32>,
        players: &BTreeSet<PlayerId>,
        remaining: &mc_bamboo_blocks::entity::EntityStore,
        links: &mut Links,
    ) -> Self {
        let mut frames = Vec::new();
        self.split_off_with(entities, players, |id, seen_by, moves| {
            let aligned = if moves {
                seen_by.is_subset(players)
            } else {
                seen_by.is_disjoint(players)
            };
            if aligned {
                return moves;
            }
            if !moves && remaining.public_at(id).is_none() {
                return seen_by.is_subset(players);
            }
            frames.clear();
            append_frames(&mut frames, &RemoveEntities { entity_ids: &[id] });
            seen_by.retain(|viewer| {
                let stays_with_entity = players.contains(viewer) == moves;
                if !stays_with_entity {
                    links.send_frames(*viewer, &frames);
                }
                stays_with_entity
            });
            moves
        })
    }

    fn split_off_with(
        &mut self,
        entities: &BTreeSet<i32>,
        players: &BTreeSet<PlayerId>,
        mut assign: impl FnMut(i32, &mut BTreeSet<PlayerId>, bool) -> bool,
    ) -> Self {
        let mut out = Self::default();
        // 两边的玩家都变了：下一刻每个实体都和每名玩家重新判定一遍。
        // Both sides' players changed: next tick every pair is judged afresh.
        self.viewer_keys.clear();
        // 只扫键、挑出要走的再逐个取出，不重建整张表（配对只有玩家附近的实体，和岛的
        // 大小无关）。
        // Scan keys and take out the moving entries instead of rebuilding the
        // table (pairings exist only near players, independent of island size).
        let going: Vec<i32> = self
            .tracked
            .iter_mut()
            .filter_map(|(&id, entry)| {
                let moves = assign(id, &mut entry.seen_by, entities.contains(&id));
                debug_assert!(
                    if moves {
                        entry.seen_by.is_subset(players)
                    } else {
                        entry.seen_by.is_disjoint(players)
                    },
                    "实体 {id} 的观察者跨了两个岛"
                );
                moves.then_some(id)
            })
            .collect();
        for id in going {
            let entry = self.tracked.remove(&id).expect("刚看过");
            out.tracked.insert(id, entry);
        }
        out
    }

    /// 岛合并：配对并进来。网络 ID 全世界唯一，不会撞。
    ///
    /// Island merge: network ids are world-unique, so nothing collides.
    pub(crate) fn absorb(&mut self, other: Self) {
        // 并进来的实体还没和这边的玩家判定过：下一刻全部重新判定。
        // Absorbed entities were never judged against this side's players:
        // judge every pair afresh next tick.
        self.viewer_keys.clear();
        for (id, entry) in other.tracked {
            let previous = self.tracked.insert(id, entry);
            debug_assert!(previous.is_none(), "实体 {id} 在两个岛上都有配对");
        }
    }

    /// `/data` 改写了展示实体：下一次同步强制带上读档必定置脏的项（插值开始，物品展示实体
    /// 还有物品）。
    ///
    /// `/data` rewrote a display: the next sync forces the items a reload always
    /// dirties (the interpolation start, and an item display's item).
    pub fn force_reload_dirty(&mut self, id: i32, data: &mc_bamboo_blocks::entity::decor::Decor) {
        if let Some(tracked) = self.tracked.get_mut(&id) {
            tracked.force_reload_dirty(data);
        }
    }

    pub(crate) fn has_viewers(&self, id: i32) -> bool {
        self.tracked
            .get(&id)
            .is_some_and(|entry| !entry.seen_by.is_empty())
    }

    /// 当前跟踪实体的玩家。 / Players currently tracking this entity.
    pub(crate) fn tracking_players(&self, id: i32) -> impl Iterator<Item = PlayerId> + '_ {
        self.viewers(id).iter().copied()
    }

    /// `Level.broadcastEntityEvent` 的接收者：只有看得见这个实体的玩家。
    /// 还没有跟踪条目时返回空（例如实体刚生成、还没配对）。
    ///
    /// Recipients of `Level.broadcastEntityEvent`: only the players tracking
    /// this entity. Empty when the entity has no tracking entry yet.
    pub(crate) fn viewers(&self, id: i32) -> &BTreeSet<PlayerId> {
        static EMPTY: BTreeSet<PlayerId> = BTreeSet::new();
        self.tracked.get(&id).map_or(&EMPTY, |entry| &entry.seen_by)
    }

    /// 这名玩家还看着哪个实体（跨岛搬玩家之前要等它为假）。
    ///
    /// Whether this player still watches any entity (an island crossing waits
    /// until it is false).
    pub(crate) fn watched_by(&self, player: PlayerId) -> bool {
        self.tracked
            .values()
            .any(|entry| entry.seen_by.contains(&player))
    }

    /// 这名玩家看着的全部实体。 / Every entity this player watches.
    pub(crate) fn watched(&self, player: PlayerId) -> impl Iterator<Item = i32> + '_ {
        self.tracked
            .iter()
            .filter(move |(_, entry)| entry.seen_by.contains(&player))
            .map(|(&uid, _)| uid)
    }

    /// 有没有一个实体同时被 `players` 里和外的玩家看着（拆岛之前要等它为假）。
    ///
    /// Whether some entity is watched both by players in `players` and by
    /// players outside it (a split waits until it is false).
    pub(crate) fn straddles(&self, players: &std::collections::BTreeSet<PlayerId>) -> bool {
        self.tracked.values().any(|entry| {
            let inside = entry
                .seen_by
                .iter()
                .filter(|id| players.contains(id))
                .count();
            inside != 0 && inside != entry.seen_by.len()
        })
    }

    /// 只给改坏确认用：清掉一个实体的全部观察者，模拟「合并后追踪条目丢了」。
    ///
    /// Break-it checks only: clear an entity's watchers, simulating a lost
    /// tracking entry after a merge.
    #[cfg(test)]
    pub(crate) fn forget_watchers(&mut self, entity: i32) -> bool {
        match self.tracked.get_mut(&entity) {
            Some(entry) => {
                entry.seen_by.clear();
                true
            }
            None => false,
        }
    }

    /// 只给改坏确认用：整条丢掉一个实体的跟踪状态，模拟拆合时漏搬了它。
    ///
    /// Break-it checks only: drop an entity's whole tracking state, simulating
    /// a split that left it behind.
    #[cfg(test)]
    pub(crate) fn forget_entity(&mut self, entity: i32) -> bool {
        self.tracked.remove(&entity).is_some()
    }

    /// 当前看得见这个实体的玩家（`ServerBossEvent` 的观众集合）。
    ///
    /// Players currently seeing this entity (the `ServerBossEvent` audience).
    pub(crate) fn seen_by(&self, entity: i32) -> Vec<PlayerId> {
        self.tracked
            .get(&entity)
            .map(|entry| entry.seen_by.iter().copied().collect())
            .unwrap_or_default()
    }

    /// 测试核对拆合用：每个被跟踪的实体和看得见它的玩家。
    #[cfg(test)]
    pub(crate) fn pairs(&self) -> Vec<(i32, Vec<PlayerId>)> {
        self.tracked
            .iter()
            .map(|(&id, entry)| (id, entry.seen_by.iter().copied().collect()))
            .collect()
    }

    /// 逐刻对拍用：这个实体是不是已经有过同步状态。
    #[cfg(feature = "oracle-samples")]
    pub fn has_tracked_for_oracle(&self, id: i32) -> bool {
        self.tracked.contains_key(&id)
    }

    /// 逐刻对拍用：一头牛的同步状态。没有时按当时实体样子新建一个。
    ///
    /// The sync state of one entity for the tick-by-tick oracle. A fresh one is
    /// created from the entity's current appearance when absent.
    #[cfg(feature = "oracle-samples")]
    pub fn tracked_for_oracle(&mut self, snapshot: &Snapshot) -> &mut TrackedEntity {
        self.tracked
            .entry(snapshot.id)
            .or_insert_with(|| TrackedEntity::new(snapshot))
    }
}

/// 官方 `ServerEntity` 里同步要用的字段。
///
/// The fields of vanilla `ServerEntity` that matter for sync.
#[derive(Debug)]
pub struct TrackedEntity {
    /// `positionCodec` 的基准点，上次发给客户端的位置。
    base: Vec3,
    /// 上次发出去的速度，官方的 `ServerEntity.lastSentMovement`：实体刚进世界时记下
    /// `getDeltaMovement()`，之后每发一次 `set_entity_motion` 就换成发出去的那个值。配对包
    /// （`ClientboundAddEntityPacket` 取 `getLastSentMovement()`）用的也是它：刚生成就配对的
    /// 带生成时的速度，后来才看到它的玩家拿到的是最近发过的速度，不是生成时的。
    ///
    /// The last velocity sent, vanilla's `ServerEntity.lastSentMovement`: it starts as
    /// `getDeltaMovement()` when the entity joins the world and becomes whatever each
    /// `set_entity_motion` carried. The pairing packet uses it too
    /// (`ClientboundAddEntityPacket` reads `getLastSentMovement()`): a pairing at spawn
    /// carries the spawn velocity, and a player who sees the entity later gets the velocity
    /// last sent, not the one it spawned with.
    last_movement: Vec3,
    /// 上次发出去的打包角度（`yRot`、`xRot`、`yHeadRot`）。
    last_yaw: u8,
    last_pitch: u8,
    last_head: u8,
    /// 上次发出去的全部非默认元数据，配对时按原样再发一遍。
    last_data: Vec<EntityData>,
    /// `SynchedEntityData` 里还没发过的脏项。官方构造实体时就设过的字段
    /// （例如血量）是脏的，配对包发了全部非默认值，但第一次 `sendChanges`
    /// 仍会重发一遍脏项。
    ///
    /// Dirty metadata not yet sent. Vanilla sets some fields in the constructor
    /// (health), so the first `sendChanges` repeats them.
    pending_dirty: Vec<EntityData>,
    /// 上一次发过的可同步属性的状态；新实例化或改过的要发 `update_attributes`。
    last_attributes: Vec<AttributeState>,
    /// 距上次全量同步的周期数。
    teleport_delay: u32,
    /// `SteppedInterpolationTracker.ticksSinceLastStep`：每隔多少刻记一步。
    ticks_since_step: i32,
    /// `ServerEntity.tickCount`，每刻加一，周期判定和强制位置同步都用。
    tick_count: i32,
    was_on_ground: bool,
    was_riding: bool,
    /// 上次发出去的乘客名单。官方 `ServerEntity.lastPassengers`。
    ///
    /// The passenger list last sent, vanilla `ServerEntity.lastPassengers`.
    last_passengers: Vec<i32>,
    /// 上次判定配对时的样子；`None` 是还没判定过。
    ///
    /// How things stood when pairing was last judged; `None` before the first time.
    paired: Option<Paired>,
    /// 看得见这个实体的玩家。它们的客户端里有这个实体。
    seen_by: Viewers,
    /// 装饰实体上一次算元数据时的那份数据。指针没变就是数据没变（实体表拆合只复制引用，
    /// 改动都写时复制），这一刻不用重算非缺省值；拿着一份引用也保证地址不会被别的数据复用。
    ///
    /// The decor data metadata was last computed from. An unchanged pointer means
    /// unchanged data (rows only copy the reference and changes copy on write), so
    /// the non-default values are not recomputed; holding a reference also keeps
    /// the address from being reused.
    last_decor: Option<std::sync::Arc<mc_bamboo_blocks::entity::decor::Decor>>,
    /// 上一刻看到的 [`Snapshot::outside_sync`]。
    ///
    /// The [`Snapshot::outside_sync`] seen last tick.
    last_outside: mc_bamboo_blocks::entity::OutsideSync,
}

/// 判定配对时实体的样子，和它离「谁的结果会翻转」还有多远。
///
/// 实体常常只是在人群里走动，离所有人的可见边界都很远。记下上次和全部玩家判定时最近的那条
/// 边界有多远，在走完这段余量之前，它动了也不用重新和每个人判定。
///
/// How the entity stood when pairing was judged, and how far it is from flipping anybody's
/// result. An entity mostly wanders inside a crowd, far from everyone's visible edge; knowing
/// how far the nearest edge was at the last judgement against everybody, it need not be judged
/// against each player again until it has used that distance up.
#[derive(Debug, Clone, Copy)]
struct Paired {
    /// 上一刻的水平位置（x、z 的位）。 / Last tick's horizontal position, as bits.
    at: (u64, u64),
    chunk: ChunkPos,
    range: i32,
    /// 上次和全部玩家判定时的水平位置。
    /// The horizontal position at the last judgement against everybody.
    anchor: (f64, f64),
    /// 从那时到现在，每名收到了这个区块的玩家当时离自己的可见边界至少这么远（格）。
    /// Everyone who has this chunk was at least this far (blocks) from their visible edge when
    /// they were judged.
    clear: f64,
}

impl Paired {
    fn drift(&self, position: Vec3) -> f64 {
        let (dx, dz) = (position.x - self.anchor.0, position.z - self.anchor.1);
        (dx * dx + dz * dz).sqrt()
    }

    /// 只有「硬变」的玩家可能翻转：小挪的玩家判定时和现在都离锚点不到 [`VIEWER_SKIN`]，
    /// 两头加起来也用不完余量。
    ///
    /// Only hard-changed players can flip: a soft mover was within [`VIEWER_SKIN`] of the
    /// anchor both when judged and now, and the two together with the entity's own drift do
    /// not use up the clearance.
    fn holds(&self, position: Vec3) -> bool {
        self.drift(position) + 2.0 * VIEWER_SKIN + BAND_MARGIN <= self.clear
    }
}

impl TrackedEntity {
    /// 和 `ServerEntity` 的构造函数一样，记下实体现在的样子当作已经发过。
    fn new(snapshot: &Snapshot) -> Self {
        let last_data = pairing_metadata(snapshot);
        let mut pending_dirty = last_data.clone();
        // 官方 `SynchedEntityData.packDirty`：若某字段在出生前被改过又改回默认值
        // （如出巢蜜蜂先读入 `HasNectar=true` 再由 `dropOffNectar` 清回 0），
        // `getNonDefaultValues` 不含它，但首次 `packDirty` 仍会发出该脏项。
        // Vanilla `SynchedEntityData.packDirty`: a field modified before spawn and reset to its
        // default (e.g. a released bee loading `HasNectar=true` then cleared by `dropOffNectar`)
        // is omitted from `getNonDefaultValues` yet still emitted by the first `packDirty`.
        if let KindData::Mob(mob) = &snapshot.data
            && mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Bee
            && mob.bee_flags_dirty
            && mob.bee_flags == 0
        {
            pending_dirty.push(EntityData::BeeFlags(0));
        }
        // 展示实体每次读档都用 `set(…, true)` 写插值开始（index 8），第一次 `packDirty`
        // 总带着它，哪怕它是缺省值。
        // Every display load writes the interpolation start (index 8) with
        // `set(…, true)`, so the first `packDirty` always carries it, default or not.
        if let KindData::Mob(mob) = &snapshot.data
            && mob.mannequin.as_ref().is_some_and(|m| m.layers == 0)
        {
            pending_dirty.push(EntityData::ModelCustomisation(0));
            pending_dirty.sort_by_key(EntityData::index);
        }
        let last_decor = match snapshot.data {
            KindData::Decor(data) => {
                if let Some(forced) = decor::forced_interpolation_start(data)
                    && !pending_dirty
                        .iter()
                        .any(|item| item.index() == forced.index())
                {
                    pending_dirty.push(forced);
                }
                Some(std::sync::Arc::clone(data))
            }
            _ => None,
        };
        Self {
            base: snapshot.position,
            last_movement: snapshot.delta,
            last_yaw: pack_degrees(snapshot.yaw),
            last_pitch: snapshot.data.mob_x_rot().map_or(0, pack_degrees),
            last_head: snapshot.data.mob_head_rot().map_or(0, pack_degrees),
            last_data,
            pending_dirty,
            last_attributes: Vec::new(),
            teleport_delay: 0,
            ticks_since_step: -1,
            tick_count: 0,
            was_on_ground: snapshot.on_ground,
            was_riding: false,
            last_passengers: Vec::new(),
            paired: None,
            seen_by: Viewers::default(),
            last_decor,
            last_outside: snapshot.outside_sync,
        }
    }

    /// 比较并记住 [`Snapshot::outside_sync`]：两个计数各自变没变（官方 `needsSync` /
    /// `syncVelocity` 有没有被别人置过）。
    ///
    /// Compare and remember [`Snapshot::outside_sync`]: whether each counter moved (whether
    /// someone else set vanilla `needsSync` / `syncVelocity`).
    fn outside_changes(&mut self, snapshot: &Snapshot<'_>) -> (bool, bool) {
        let now = snapshot.outside_sync;
        let last = std::mem::replace(&mut self.last_outside, now);
        (now.pushed != last.pushed, now.hurt != last.hurt)
    }

    /// 比较并记住装饰实体的共享数据。静止时只比指针，数据换过才检查爆炸推动。
    ///
    /// Compare and remember the shared decor data. Idle entities only compare pointers.
    fn decor_changes(&mut self, snapshot: &Snapshot<'_>) -> (bool, bool) {
        let KindData::Decor(data) = snapshot.data else {
            return (true, false);
        };
        if let Some(last) = &self.last_decor {
            if std::sync::Arc::ptr_eq(last, data) {
                return (false, false);
            }
            let pushed = last.push_generation != data.push_generation;
            self.last_decor = Some(std::sync::Arc::clone(data));
            return (true, pushed);
        }
        self.last_decor = Some(std::sync::Arc::clone(data));
        (true, false)
    }

    /// 展示实体被 `/data` 改过以后：官方读档必定置脏的项（见 [`decor::forced_on_reload`]）。
    ///
    /// After `/data` rewrote a display: the items a reload always dirties (see
    /// [`decor::forced_on_reload`]).
    pub(crate) fn force_reload_dirty(&mut self, data: &mc_bamboo_blocks::entity::decor::Decor) {
        for forced in decor::forced_on_reload(data) {
            self.pending_dirty
                .retain(|item| item.index() != forced.index());
            self.pending_dirty.push(forced);
        }
    }

    fn send_to_viewers(&mut self, links: &mut Links, frames: &[u8]) {
        links.multicast(&mut self.seen_by, frames);
    }

    /// 官方 `ServerEntity.sendPairingData` 的包序列，按 bundle 里的顺序。
    /// 返回的是每个包「ID + 包体」的字节，不含帧长和 bundle 分隔符。这里不带载具
    /// 名单，乘客那一侧的 `set_passengers` 见 [`Self::pairing_packets_in`]。
    ///
    /// The packet sequence of vanilla `ServerEntity.sendPairingData`, in bundle
    /// order. Each item is one packet's "id + body" bytes, without the frame
    /// length prefix or the bundle delimiters. Without a vehicle index; see
    /// [`Self::pairing_packets_in`] for a passenger's `set_passengers`.
    pub fn pairing_packets(&self, snapshot: &Snapshot<'_>) -> Vec<Vec<u8>> {
        self.pairing_packets_in(snapshot, &PassengerIndex::default())
    }

    /// 同 [`Self::pairing_packets`]，但用这一 tick 的全表索引补上官方最后那句
    /// 「自己在骑就发载具的 `set_passengers`」。
    ///
    /// Like [`Self::pairing_packets`], but with this tick's whole-table index for
    /// vanilla's trailing `set_passengers(vehicle)` when this entity is a passenger.
    pub fn pairing_packets_in(
        &self,
        snapshot: &Snapshot<'_>,
        index: &PassengerIndex,
    ) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let vehicle = snapshot
            .vehicle
            .and_then(|vehicle| index.list(vehicle).map(|list| (vehicle, list)));
        self.pairing_into(snapshot, vehicle, &mut out);
        out
    }

    /// 配对包写进 `out`。`vehicle` 是自己骑着的载具和它那一侧的完整乘客名单（载具不在
    /// 表里时是 `None`）。
    ///
    /// Write the pairing packets into `out`. `vehicle` is the ridden vehicle with
    /// its complete passenger list (`None` when the vehicle is not in the table).
    fn pairing_into<O: PacketOut>(
        &self,
        snapshot: &Snapshot<'_>,
        vehicle: Option<(i32, &[i32])>,
        out: &mut O,
    ) {
        out.put(&AddEntity {
            entity_id: snapshot.id,
            uuid: Uuid::from_bytes(*snapshot.uuid),
            entity_type: snapshot.entity_type,
            position: snapshot.data.add_entity_position().unwrap_or(self.base),
            movement: self.last_movement,
            pitch: self.last_pitch,
            yaw: self.last_yaw,
            head_yaw: self.last_head,
            data: snapshot.add_data(),
        });
        // 官方 `trackedDataValues` 为空（全默认值）时不发 `set_entity_data`；其它旧类型保留现有空表包行为。
        // Vanilla skips empty metadata in `sendPairingData`; keep existing empty-packet behaviour for legacy kinds.
        if !matches!(
            snapshot.data,
            KindData::Boat(_)
                | KindData::Arrow(_)
                | KindData::LlamaSpit(_)
                | KindData::Painting(_)
                | KindData::ItemFrame(_)
                | KindData::Decor(_)
                | KindData::Cushion(_)
        ) || !self.last_data.is_empty()
        {
            out.put(&SetEntityData {
                entity_id: snapshot.id,
                items: &self.last_data,
            });
        }
        // `LivingEntity` 的可同步属性，属性表里哪些是同步的由数据层给出。
        // 官方 `AttributeSnapshot` 带 `getModifiers()` 的全部修饰符，临时的（效果、装备、
        // 细雪减速）也在里面。
        // Syncable `LivingEntity` attributes; the data layer says which ones.
        if let KindData::Mob(mob) = &snapshot.data {
            let mut snapshots = Vec::new();
            let mut modifiers: Vec<Vec<AttributeModifier<'_>>> = Vec::new();
            for entry in &mob.attributes.entries {
                if !entry.instantiated || !is_client_syncable_attribute(entry.id) {
                    continue;
                }
                modifiers.push(
                    entry
                        .modifiers
                        .iter()
                        .map(|modifier| AttributeModifier {
                            id: &modifier.id,
                            amount: modifier.amount,
                            operation: attribute_operation(modifier.operation),
                        })
                        .collect(),
                );
                snapshots.push((entry.id, entry.base));
            }
            let attributes: Vec<AttributeSnapshot<'_>> = snapshots
                .iter()
                .zip(&modifiers)
                .map(|(&(id, base), list)| AttributeSnapshot {
                    attribute: id,
                    base,
                    modifiers: list,
                })
                .collect();
            if !attributes.is_empty() {
                out.put(&UpdateAttributes {
                    entity_id: snapshot.id,
                    attributes: &attributes,
                });
            }
            // `sendPairingData`：非空的装备槽一个 `set_equipment`。
            let slots: Vec<_> = mob
                .equipment
                .iter()
                .map(|(slot, stack)| (*slot, stack))
                .collect();
            if let Some(packet) =
                mc_bamboo_protocol::packet::play::SetEquipment::new(snapshot.id, &slots)
            {
                out.put(&packet);
            }
        }
        let holder = match &snapshot.data {
            KindData::Mob(mob) => mob.leash_holder,
            KindData::Boat(boat) => boat.leash_holder,
            _ => None,
        };
        if let Some(dest_id) = holder {
            out.put(&mc_bamboo_protocol::packet::play::SetEntityLink {
                source_id: snapshot.id,
                dest_id,
            });
        }
        // 官方 `sendPairingData` 最后两句：自己有乘客就发自己的名单，自己在骑就发
        // 载具的名单（乘客那一侧客户端才知道自己挂在谁身上）。
        if !snapshot.passengers.is_empty() {
            out.put(&SetPassengers {
                vehicle: snapshot.id,
                passengers: snapshot.passengers,
            });
        }
        if let Some((vehicle, list)) = vehicle {
            out.put(&SetPassengers {
                vehicle,
                passengers: list,
            });
        }
    }

    /// 官方 `ServerEntity.sendChanges` 这一刻的全部包，按发出顺序。
    /// 返回每个包「ID + 包体」的字节。`needs_sync` 是 `Entity.needsSync`，
    /// `sync_velocity` 是 `Entity.syncVelocity`（`hurtMarked`）。
    ///
    /// All packets of vanilla `ServerEntity.sendChanges` for one tick, in send
    /// order, as "id + body" bytes. `needs_sync` is `Entity.needsSync` and
    /// `sync_velocity` is `Entity.syncVelocity` (`hurtMarked`).
    pub fn step(
        &mut self,
        snapshot: &Snapshot<'_>,
        needs_sync: bool,
        sync_velocity: bool,
    ) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        self.step_into(snapshot, needs_sync, sync_velocity, &mut packets);
        packets
    }

    /// [`Self::step`] 的本体，包写进 `out`。
    ///
    /// The body of [`Self::step`], writing the packets into `out`.
    fn step_into<O: PacketOut>(
        &mut self,
        snapshot: &Snapshot<'_>,
        needs_sync: bool,
        sync_velocity: bool,
        out: &mut O,
    ) {
        // 这一刻的非默认元数据，一刻只算一遍；大多数刻和上一刻相同，直接丢掉。
        // This tick's non-default metadata, computed once; on most ticks it
        // equals the last one and is simply dropped.
        // 装饰实体的数据没换过就不重算：几千个全息字静止时这一步接近零开销。
        // Unchanged decor data is not recomputed, keeping thousands of idle
        // holograms close to free.
        let (recompute_data, pushed) = self.decor_changes(snapshot);
        let (outside_push, outside_hurt) = self.outside_changes(snapshot);
        let needs_sync = needs_sync || pushed || outside_push;
        let sync_velocity = sync_velocity || outside_hurt;
        let recompute_data = recompute_data
            && (snapshot.base_name.is_some()
                || snapshot.shared_burning
                || snapshot.ticks_frozen != 0
                || !snapshot.data.pairing_values_unchanged(&self.last_data));
        let data = recompute_data.then(|| pairing_metadata(snapshot));
        let changed = data.as_ref().is_some_and(|data| *data != self.last_data);
        // 官方 `ServerEntity.sendChanges` 开头：`ItemFrame` 每 10 刻（含第 0 刻）先发一次
        // 脏元数据（`sendDirtyEntityData`），再进入移动/朝向判定分支。
        // Vanilla `ServerEntity.sendChanges`: for `ItemFrame`, every 10 ticks (including tick 0)
        // flush dirty entity data before the movement/rotation branch.
        if matches!(snapshot.data, KindData::ItemFrame(_)) && self.tick_count % 10 == 0 {
            let mut items = match &data {
                Some(data) if changed => self.dirty_items(snapshot, data),
                _ => Vec::new(),
            };
            for item in std::mem::take(&mut self.pending_dirty) {
                if !items
                    .iter()
                    .any(|other| EntityData::index(other) == EntityData::index(&item))
                {
                    items.push(item);
                }
            }
            items.sort_by_key(EntityData::index);
            if let Some(data) = &data {
                self.last_data.clone_from(data);
            }
            if !items.is_empty() {
                out.put(&SetEntityData {
                    entity_id: snapshot.id,
                    items: &items,
                });
            }
        }
        // `SteppedInterpolationTracker.updateTracking` 每刻都加一，`getPositionPath`
        // 在发位置包时把攒下的刻数记成一步，然后清空。
        if !snapshot.data.has_linear_path() {
            self.ticks_since_step += 1;
        }
        if snapshot.sync_position {
            self.ticks_since_step = 0;
        }
        let interval = update_interval(snapshot.entity_type);
        // `syncPosition` 时先把 tickCount 对齐到下一个周期，官方在周期判定之前做。
        // Vanilla aligns tickCount to the next interval before testing it.
        if let (true, Some(period)) = (snapshot.sync_position, interval) {
            self.tick_count = self.tick_count / period * period + period;
        }
        let due = interval.is_some_and(|period| self.tick_count % period == 0);
        // 官方 `ServerEntity.sendChanges` 只要 `entityData.isDirty()` 为真就会发，
        // 含构造阶段记进 `pending_dirty` 的初始脏项（例如 `updateInterval = Integer.MAX_VALUE` 的画和展示框）。
        // Vanilla `ServerEntity.sendChanges` triggers whenever `entityData.isDirty()`,
        // including constructor-time `pending_dirty` items (e.g. paintings/frames with max interval).
        let dirty = changed || !self.pending_dirty.is_empty();
        if needs_sync || due || dirty {
            let yaw = pack_degrees(snapshot.yaw);
            let pitch = snapshot.data.mob_x_rot().map_or(0, pack_degrees);
            let rotation_changed = yaw != self.last_yaw || pitch != self.last_pitch;
            // 乘客只发转向，位置基准随座位更新。下车后第一次常规同步强制发绝对位置。
            // A rider only turns. Follow its seat for the base and force an absolute sync after dismount.
            let riding = snapshot.vehicle.is_some();
            let movement = if riding {
                self.base = snapshot.position;
                rotation_changed.then_some(Movement::Rotation)
            } else {
                self.teleport_delay += 1;
                self.choose_movement(snapshot, rotation_changed)
            };
            self.was_riding = riding;
            // `trackDelta` 为真、或者生物在滑翔、或者 needsSync 时都查速度。
            // Vanilla checks velocity for trackDelta, fall-flying mobs, or needsSync.
            // 官方：`!needsSync && !trackDelta && !fallFlying` 时才跳过速度检查。
            // Vanilla skips the velocity check only for `!needsSync && !trackDelta && !fallFlying`.
            if !riding && (needs_sync || snapshot.track_deltas() || snapshot.fall_flying) {
                let diff = snapshot.delta.distance_to_sqr(self.last_movement);
                if diff > MOTION_TOLERANCE || (diff > 0.0 && snapshot.delta.length_sqr() == 0.0) {
                    self.last_movement = snapshot.delta;
                    let motion = SetEntityMotion {
                        entity_id: snapshot.id,
                        movement: snapshot.delta,
                    };
                    if let Some(acceleration_power) = snapshot.data.acceleration_power() {
                        out.put(&BundleDelimiter);
                        out.put(&motion);
                        out.put(&ProjectilePower {
                            entity_id: snapshot.id,
                            acceleration_power,
                        });
                        out.put(&BundleDelimiter);
                    } else {
                        out.put(&motion);
                    }
                }
            }
            if let Some(movement) = movement {
                self.put_movement(snapshot, movement, yaw, pitch, out);
                if movement.has_position() {
                    self.base = snapshot.position;
                }
                if movement.has_rotation() {
                    self.last_yaw = yaw;
                    self.last_pitch = pitch;
                }
            }
            // `sendDirtyEntityData` 排在移动包后面；没有移动包时也照样发。
            // `sendDirtyEntityData` follows the movement packet, or stands alone.
            let mut items = match &data {
                Some(data) if dirty => self.dirty_items(snapshot, data),
                _ => Vec::new(),
            };
            for item in std::mem::take(&mut self.pending_dirty) {
                if !items
                    .iter()
                    .any(|other| EntityData::index(other) == EntityData::index(&item))
                {
                    items.push(item);
                }
            }
            // `packDirty` 按 ID 顺序遍历，补进来的脏项也要排进去。
            // `packDirty` walks the IDs in order, including the forced items.
            items.sort_by_key(EntityData::index);
            if let Some(data) = data {
                self.last_data = data;
            }
            if !items.is_empty() {
                out.put(&SetEntityData {
                    entity_id: snapshot.id,
                    items: &items,
                });
            }
            // `sendDirtyEntityData` 里紧接着发 `update_attributes`。
            self.put_attributes(snapshot, out);
            // 官方每个周期都 `interpolationTracker.clear()`，把攒下的刻数清零。
            self.ticks_since_step = 0;
        }
        // 官方只在周期分支里查头部朝向；`Math.abs(byte差)` 等于打包字节不等。
        // Vanilla checks head rotation only inside the cycle branch.
        let head = snapshot.data.mob_head_rot().map_or(0, pack_degrees);
        if (needs_sync || due || dirty) && head != self.last_head {
            self.last_head = head;
            out.put(&RotateHead {
                entity_id: snapshot.id,
                head_yaw: head,
            });
        }
        self.tick_count += 1;
        if sync_velocity {
            // `syncVelocity`（`markHurt`）这一支只发包，不动 `lastSentMovement`：下一次常规速度
            // 检查仍和上次常规发出的速度比，配对包也带那个速度。
            // The `syncVelocity` (`markHurt`) branch only sends; `lastSentMovement` stays, so
            // the next regular velocity check still compares with the last regular send, and
            // pairing packets carry that value too.
            out.put(&SetEntityMotion {
                entity_id: snapshot.id,
                movement: snapshot.delta,
            });
        }
    }

    /// 只发变了的元数据；`last_data` 是上一刻发出去的非默认值。
    /// 官方 `packDirty` 的关键是：从「非默认」变回「默认」也要发一条默认值
    /// （例如小牛长大时 index 16 发 `false`），所以按 index 做并集比较。
    ///
    /// Only changed metadata is sent. Crucially, vanilla's `packDirty` also
    /// sends the default value when an item goes from non-default back to
    /// default (e.g. a baby growing up sends `false` at index 16), so this is
    /// an index-based union diff rather than a diff of non-default lists.
    fn dirty_items(&self, snapshot: &Snapshot<'_>, current: &[EntityData]) -> Vec<EntityData> {
        let mut indices: Vec<u8> = current
            .iter()
            .chain(&self.last_data)
            .map(EntityData::index)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        let mut out = Vec::new();
        for index in indices {
            let now = current.iter().find(|item| EntityData::index(item) == index);
            let before = self
                .last_data
                .iter()
                .find(|item| EntityData::index(item) == index);
            let item = match now {
                Some(item) if Some(item) != before => item.clone(),
                None if matches!(before, Some(EntityData::CustomName(_))) => {
                    EntityData::NoCustomName
                }
                None if before.is_some() => {
                    let Some(item) = default_entity_data(&snapshot.data, index) else {
                        continue;
                    };
                    item
                }
                _ => continue,
            };
            out.push(item);
        }
        out
    }

    /// 把选中的移动包写进 `out`。
    fn put_movement<O: PacketOut>(
        &self,
        snapshot: &Snapshot<'_>,
        movement: Movement,
        yaw: u8,
        pitch: u8,
        out: &mut O,
    ) {
        match movement {
            Movement::Sync => out.put(&EntityPositionSync {
                entity_id: snapshot.id,
                path: self.position_path(snapshot.position),
                yaw: snapshot.yaw,
                pitch: snapshot.data.mob_x_rot().unwrap_or(0.0),
                on_ground: snapshot.on_ground,
            }),
            Movement::Position(delta) => out.put(&MoveEntityPos {
                entity_id: snapshot.id,
                delta: self.vec_delta(delta),
                on_ground: snapshot.on_ground,
            }),
            Movement::PositionRotation(delta) => out.put(&MoveEntityPosRot {
                entity_id: snapshot.id,
                delta: self.vec_delta(delta),
                yaw,
                pitch,
                on_ground: snapshot.on_ground,
            }),
            Movement::Rotation => out.put(&MoveEntityRot {
                entity_id: snapshot.id,
                yaw,
                pitch,
                on_ground: snapshot.on_ground,
            }),
        }
    }

    /// `sendDirtyEntityData` 里的 `getAttributesToSync`：把变了的可同步属性
    /// 合成一个 `update_attributes` 包。属性和上次发过的一样时（绝大多数周期）
    /// 原地比完就走，不抄修饰符。
    ///
    /// `getAttributesToSync` inside `sendDirtyEntityData`: changed syncable
    /// attributes go out in one `update_attributes`. When nothing changed
    /// (almost every cycle) the comparison runs in place without copying.
    fn put_attributes<O: PacketOut>(&mut self, snapshot: &Snapshot<'_>, out: &mut O) {
        let KindData::Mob(mob) = &snapshot.data else {
            return;
        };
        let syncable = || {
            mob.attributes
                .entries
                .iter()
                .filter(|entry| entry.instantiated && is_client_syncable_attribute(entry.id))
        };
        // 和下面 `current == self.last_attributes` 同一个比较（浮点用 `==`，NaN 照样算变了）。
        // The same comparison as `current == self.last_attributes` below
        // (floats use `==`, so NaN still counts as changed).
        if syncable().count() == self.last_attributes.len()
            && syncable()
                .zip(&self.last_attributes)
                .all(|(entry, previous)| attribute_unchanged(entry, previous))
        {
            return;
        }
        let current: Vec<AttributeState> = syncable()
            .map(|entry| {
                let modifiers = entry
                    .modifiers
                    .iter()
                    .map(|modifier| {
                        (
                            modifier.id.clone(),
                            modifier.amount,
                            operation_code(modifier.operation),
                        )
                    })
                    .collect();
                (entry.id, entry.base, modifiers, entry.sync_version)
            })
            .collect();
        let changed: Vec<i32> = current
            .iter()
            .filter(|entry| {
                !self.last_attributes.iter().any(|previous| {
                    previous.0 == entry.0
                        && previous.1 == entry.1
                        && previous.2 == entry.2
                        && previous.3 == entry.3
                })
            })
            .map(|entry| entry.0)
            .collect();
        self.last_attributes = current;
        if changed.is_empty() {
            return;
        }
        let mut snapshots = Vec::new();
        let mut modifiers: Vec<Vec<AttributeModifier<'_>>> = Vec::new();
        for (id, base, list, _) in &self.last_attributes {
            if !changed.contains(id) {
                continue;
            }
            modifiers.push(
                list.iter()
                    .map(|(id, amount, operation)| AttributeModifier {
                        id,
                        amount: *amount,
                        operation: match operation {
                            0 => AttributeOperation::AddValue,
                            1 => AttributeOperation::AddMultipliedBase,
                            _ => AttributeOperation::AddMultipliedTotal,
                        },
                    })
                    .collect(),
            );
            snapshots.push((*id, *base));
        }
        let attributes: Vec<AttributeSnapshot<'_>> = snapshots
            .iter()
            .zip(&modifiers)
            .map(|(&(id, base), list)| AttributeSnapshot {
                attribute: id,
                base,
                modifiers: list,
            })
            .collect();
        out.put(&UpdateAttributes {
            entity_id: snapshot.id,
            attributes: &attributes,
        });
    }

    fn vec_delta(&self, delta: PositionDelta) -> VecDelta {
        if self.ticks_since_step > 0 {
            VecDelta::Stepped {
                ticks: self.ticks_since_step,
                delta,
            }
        } else {
            VecDelta::Linear(delta)
        }
    }

    fn position_path(&self, position: Vec3) -> PositionPath {
        if self.ticks_since_step > 0 {
            PositionPath::Stepped {
                position,
                ticks: self.ticks_since_step,
            }
        } else {
            PositionPath::Linear(position)
        }
    }

    /// `ServerEntity.createMovePacket`。
    fn choose_movement(&mut self, snapshot: &Snapshot, rotation_changed: bool) -> Option<Movement> {
        if snapshot.precise
            || self.teleport_delay > FORCED_TELEPORT_PERIOD
            || self.was_riding
            || self.was_on_ground != snapshot.on_ground
        {
            self.was_on_ground = snapshot.on_ground;
            self.teleport_delay = 0;
            return Some(Movement::Sync);
        }
        let arrow = matches!(snapshot.data, KindData::Arrow(_));
        let rotation_changed = arrow || rotation_changed;
        let send_position = arrow
            || has_moved(self.base, snapshot.position)
            || self.tick_count % FORCED_POS_UPDATE_PERIOD == 0;
        if !send_position {
            return rotation_changed.then_some(Movement::Rotation);
        }
        Some(match PositionDelta::between(self.base, snapshot.position) {
            Some(delta) if rotation_changed => Movement::PositionRotation(delta),
            Some(delta) => Movement::Position(delta),
            None => Movement::Sync,
        })
    }
}

/// 这一 tick 里实体的样子：直接借实体表里的公开数据，不抄。逐刻对拍也用它来喂
/// [`TrackedEntity::step`]。
///
/// One tick's view of an entity, borrowed straight from the table's public
/// data. The oracle feeds the same snapshot to [`TrackedEntity::step`].
#[derive(Debug, Clone)]
pub struct Snapshot<'a> {
    base_name: Option<&'a mc_bamboo_nbt::Tag>,
    uuid: &'a [u8; 16],
    id: i32,
    entity_type: i32,
    position: Vec3,
    delta: Vec3,
    on_ground: bool,
    /// `Entity.getRequiresPrecisePosition()`：撞到过东西，这一刻必须发全量同步。
    pub precise: bool,
    /// `yRot`。物品构造时取一次，下落方块和 TNT 一直是 0。
    ///
    /// `yRot`. An item draws it once. Falling blocks and TNT stay at 0.
    yaw: f32,
    chunk: ChunkPos,
    data: KindData<'a>,
    /// `Entity.needsSync`：这一刻被推过或传送过。逐刻对拍从官方一侧传进来。
    ///
    /// `Entity.needsSync`: pushed or teleported this tick. The oracle passes the
    /// official value in.
    pub needs_sync: bool,
    /// `Entity.syncVelocity`（`markHurt`）：速度包要发给观察者加自己。
    ///
    /// `Entity.syncVelocity` (`markHurt`): a velocity packet to viewers and self.
    pub sync_velocity: bool,
    /// `Entity.syncPosition`：这一刻周期对齐过。
    pub sync_position: bool,
    /// 实体自己的 tick 之外记下的 `push` / `markHurt` 计数（爆炸推动和伤害）；和追踪器上次
    /// 看到的值不同就并进 `needs_sync` / `sync_velocity`。
    ///
    /// Counters of `push` / `markHurt` raised outside the entity's own tick (blast pushes
    /// and hurts); a change from the tracker's last view folds into `needs_sync` /
    /// `sync_velocity`.
    pub outside_sync: mc_bamboo_blocks::entity::OutsideSync,

    /// 最近一次 baseTick 发布的着火标志。
    /// Burning flag published by the latest base tick.
    pub shared_burning: bool,
    ticks_frozen: i32,
    /// `LivingEntity.isFallFlying()`：为真时即使 `trackDelta` 为假也查速度。
    pub fall_flying: bool,
    /// 骑在上面的玩家，官方的 `Entity.getPassengers()`。
    ///
    /// The players riding this entity, vanilla `Entity.getPassengers()`.
    pub passengers: &'a [i32],
    /// 骑着的载具，官方的 `Entity.getVehicle()`；配对时乘客也要发载具的名单。
    ///
    /// The ridden vehicle, vanilla `Entity.getVehicle()`; pairing a passenger
    /// also sends the vehicle's passenger list.
    pub vehicle: Option<i32>,
}

/// 配对和同步时要发的、按实体类型不同的元数据。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KindData<'a> {
    FallingBlock {
        state: BlockState,
        start: BlockPos,
    },
    Tnt {
        fuse: i32,
    },
    /// 掉落物：同步的物品堆和 `DATA_SILENT`。
    ///
    /// A dropped item: its synced stack and `DATA_SILENT`.
    Item {
        stack: &'a ItemStack,
        silent: bool,
    },
    /// `ExperienceOrb.DATA_VALUE`：非默认的经验值。
    ExperienceOrb {
        value: i32,
    },
    Mob(&'a mc_bamboo_blocks::entity::mob::MobPublic),
    Arrow(&'a mc_bamboo_blocks::entity::arrow::ArrowPublic),
    /// 闪电没有可同步的元数据；客户端从生成包拿类型，闪光种子走实体位置上的种子字段。
    ///
    /// A lightning bolt has no synced metadata; the client reads the seed from the entity.
    LightningBolt,
    /// 不祥物品生成器的 `DATA_ITEM`：index 8 的 ITEM_STACK。
    ///
    /// The ominous item spawner's `DATA_ITEM`: an ITEM_STACK at index 8.
    OminousItemSpawner(&'a ItemStack),
    /// 风弹：`add_entity` 的 data 用主人 ID。
    WindCharge(&'a mc_bamboo_blocks::entity::wind_charge::WindChargePublic),
    /// 凋灵之首：`add_entity` 的 data 用主人 ID；`DATA_DANGEROUS` 是布尔元数据。
    ///
    /// A wither skull: `add_entity` data uses the owner id; `DATA_DANGEROUS` is a
    /// boolean synced value.
    WitherSkull(&'a mc_bamboo_blocks::entity::wither_skull::WitherSkullPublic),
    /// 龙息弹：`add_entity` 的 data 用主人 ID，没有自己的元数据。
    ///
    /// A dragon fireball: `add_entity` data uses the owner id; no synced data.
    DragonFireball(&'a mc_bamboo_blocks::entity::dragon_fireball::DragonFireballPublic),
    /// 潜影弹：`add_entity` 的 data 用主人 ID，没有自己的元数据。
    ///
    /// A shulker bullet: `add_entity` data uses the owner id; no synced data of its own.
    ShulkerBullet(&'a mc_bamboo_blocks::entity::shulker_bullet::ShulkerBulletPublic),
    /// 船：乘客名单和同步数据（受伤、桨、气泡时间）；元数据项在协议步骤补齐。
    ///
    /// A boat: the passenger list and synced data (hurt, paddles, bubble time);
    /// its metadata entries are filled in with the protocol step.
    Boat(&'a mc_bamboo_blocks::entity::boat::BoatPublic),
    /// 烟花火箭：`add_entity` 的 data 用主人 ID，元数据带物品堆、附着目标和斜射标志。
    FireworkRocket(&'a mc_bamboo_blocks::entity::firework_rocket::FireworkRocketPublic),
    /// 钓鱼浮漂：`add_entity` 的 data 用主人 ID（无主人时用自身 ID），元数据带被钩实体与咬钩标记。
    FishingHook(&'a mc_bamboo_blocks::entity::fishing_hook::FishingHookPublic),
    /// 末影之眼：同步 UUID 与 `DATA_ITEM_STACK`（index 8）。
    ///
    /// An eye of ender: synced UUID and `DATA_ITEM_STACK` at index 8.
    EyeOfEnder(&'a mc_bamboo_blocks::entity::eye_of_ender::EyeOfEnderPublic),
    /// 末影水晶：`DATA_BEAM_TARGET`（index 8）和 `DATA_SHOW_BOTTOM`（index 9）。
    ///
    /// An end crystal: beam target (index 8) and show-bottom (index 9).
    EndCrystal(&'a mc_bamboo_blocks::entity::end_crystal::EndCrystalPublic),
    /// 羊驼口水：没有自己的元数据。
    ///
    /// Llama spit, with no metadata of its own.
    LlamaSpit(&'a mc_bamboo_blocks::entity::spit::LlamaSpitPublic),
    /// 拴绳结：没有自己的元数据。
    ///
    /// A fence leash knot, with no metadata of its own.
    LeashKnot,
    /// 画：`add_entity` 发 `pos` 与朝向，`DATA_DIRECTION` 与 `DATA_PAINTING_VARIANT_ID`。
    ///
    /// A painting: `add_entity` sends `pos` and facing; metadata holds direction and variant.
    Painting(&'a mc_bamboo_blocks::entity::hanging::PaintingPublic),
    /// 物品展示框 / 荧光物品展示框：`add_entity` 发 `pos` 与朝向，元数据带隐身、朝向、物品和旋转。
    ///
    /// An item frame or glow item frame.
    ItemFrame(&'a mc_bamboo_blocks::entity::hanging::ItemFramePublic),
    Egg(&'a mc_bamboo_blocks::entity::thrown_egg::EggPublic),
    SplashPotion(&'a mc_bamboo_blocks::entity::splash_potion::SplashPotionPublic),
    /// 区域效果云：半径、等待标志和粒子三项元数据。
    ///
    /// An area effect cloud: radius, waiting flag and particle metadata.
    AreaEffectCloud(&'a mc_bamboo_blocks::entity::area_effect_cloud::AreaEffectCloudPublic),
    /// 小火球：`add_entity` 的 data 用主人 ID，元数据带着火标志和 `DATA_ITEM_STACK`。
    ///
    /// A small fireball: `add_entity` data uses the owner id; metadata carries the burning flag
    /// and `DATA_ITEM_STACK`.
    SmallFireball(&'a mc_bamboo_blocks::entity::small_fireball::SmallFireballPublic),
    /// 大火球：和小火球一样同步。
    ///
    /// A large fireball, synced like the small one.
    LargeFireball(&'a mc_bamboo_blocks::entity::small_fireball::SmallFireballPublic),
    /// 唤魔者尖牙：没有自己的元数据。
    ///
    /// Evoker fangs, with no metadata of its own.
    EvokerFangs,
    /// 矿车：乘客名单和同步数据（受伤、展示方块、燃料）。
    ///
    /// A minecart: the passenger list and synced data (hurt, display block, fuel).
    Minecart(&'a mc_bamboo_blocks::entity::minecart::MinecartPublic),
    /// 展示实体、交互实体和标记：同步数据整份在 `Arc` 里。
    ///
    /// Displays, interactions and markers, their synced data in one `Arc`.
    Decor(&'a std::sync::Arc<mc_bamboo_blocks::entity::decor::Decor>),
    /// 坐垫：颜色、乘客和公共字段。
    ///
    /// A cushion: colour, passengers and the common fields.
    Cushion(&'a mc_bamboo_blocks::entity::cushion::CushionPublic),
}

/// 这一 tick 全表的载具名单。配对乘客时官方发的是载具那一侧的完整名单，而乘客
/// 自己的快照里只有载具 ID。
///
/// A whole-tick index of vehicle passenger lists. Pairing a passenger sends the
/// vehicle's complete list, which the passenger's own snapshot cannot see.
#[derive(Debug, Clone, Default)]
pub struct PassengerIndex {
    lists: std::collections::BTreeMap<i32, Vec<i32>>,
}

impl PassengerIndex {
    pub fn of(snapshots: &[Snapshot<'_>]) -> Self {
        Self {
            lists: snapshots
                .iter()
                .map(|snapshot| (snapshot.id, snapshot.passengers.to_vec()))
                .collect(),
        }
    }

    pub(crate) fn list(&self, vehicle: i32) -> Option<&[i32]> {
        self.lists.get(&vehicle).map(Vec::as_slice)
    }
}

impl<'a> Snapshot<'a> {
    /// 借公开数据。字段和 [`Entity::split`](mc_bamboo_blocks::entity::Entity::split)
    /// 的 public 半边一一对应，什么都不克隆。
    ///
    /// Borrow the public half; nothing is cloned.
    pub fn of(public: &'a EntityPublic) -> Self {
        Self {
            base_name: public.base_name.as_deref(),
            id: public.uid,
            uuid: &public.uuid,
            entity_type: public.kind.entity_type(),
            position: public.position,
            delta: public.delta,
            on_ground: public.on_ground,
            precise: public.precise,
            yaw: public.yaw,
            chunk: public.chunk_position(),
            data: KindData::of(&public.kind),
            needs_sync: match &public.kind {
                KindPublic::Arrow(arrow) => arrow.needs_sync,
                KindPublic::Mob(mob) => mob.needs_sync,
                KindPublic::LlamaSpit(spit) => spit.needs_sync,
                KindPublic::ShulkerBullet(bullet) => bullet.needs_sync,
                KindPublic::Egg(egg) => egg.needs_sync,
                KindPublic::SplashPotion(potion) => potion.needs_sync,
                KindPublic::SmallFireball(fireball) | KindPublic::LargeFireball(fireball) => {
                    fireball.needs_sync
                }
                KindPublic::WindCharge(charge) => charge.needs_sync,
                KindPublic::DragonFireball(ball) => ball.needs_sync,
                KindPublic::WitherSkull(skull) => skull.needs_sync,
                KindPublic::FireworkRocket(firework) => firework.needs_sync,
                KindPublic::FishingHook(hook) => hook.needs_sync,
                KindPublic::Painting(painting) => painting.needs_sync,
                KindPublic::ItemFrame(frame) => frame.needs_sync,
                KindPublic::Cushion(cushion) => cushion.needs_sync,
                _ => false,
            },
            sync_velocity: match &public.kind {
                KindPublic::Arrow(arrow) => arrow.sync_velocity,
                KindPublic::Egg(egg) => egg.sync_velocity,
                KindPublic::SplashPotion(potion) => potion.sync_velocity,
                KindPublic::SmallFireball(fireball) | KindPublic::LargeFireball(fireball) => {
                    fireball.sync_velocity
                }
                KindPublic::WindCharge(charge) => charge.sync_velocity,
                KindPublic::DragonFireball(ball) => ball.sync_velocity,
                KindPublic::WitherSkull(skull) => skull.sync_velocity,
                KindPublic::FireworkRocket(firework) => firework.sync_velocity,
                KindPublic::FishingHook(hook) => hook.sync_velocity,
                _ => false,
            },
            sync_position: public.sync_position,
            outside_sync: public.outside_sync,
            shared_burning: public.shared_burning,
            ticks_frozen: public.ticks_frozen,
            fall_flying: false,
            passengers: &public.passengers[..],
            vehicle: public.vehicle,
        }
    }

    /// `getAddEntityPacket` 的 `data`：下落的方块是它的方块状态，TNT 和物品是 0。
    fn add_data(&self) -> i32 {
        match &self.data {
            KindData::FallingBlock { state, .. } => state.0 as i32,
            KindData::Arrow(arrow) => arrow.owner.unwrap_or(0),
            KindData::LlamaSpit(spit) => spit.owner.unwrap_or(0),
            KindData::Egg(egg) => egg.owner.unwrap_or(0),
            KindData::SplashPotion(potion) => potion.owner.unwrap_or(0),
            KindData::SmallFireball(fireball) | KindData::LargeFireball(fireball) => {
                fireball.owner.unwrap_or(0)
            }
            KindData::WindCharge(charge) => charge.owner.unwrap_or(0),
            KindData::WitherSkull(skull) => skull.owner.unwrap_or(0),
            KindData::DragonFireball(fireball) => fireball.owner.unwrap_or(0),
            KindData::ShulkerBullet(bullet) => bullet.owner.unwrap_or(0),
            KindData::FireworkRocket(firework) => firework.owner.unwrap_or(0),
            KindData::FishingHook(hook) => hook.owner.unwrap_or(self.id),
            KindData::Painting(painting) => painting.direction.id(),
            KindData::ItemFrame(frame) => frame.direction.id(),
            KindData::Tnt { .. }
            | KindData::Item { .. }
            | KindData::ExperienceOrb { .. }
            | KindData::Mob(_)
            | KindData::LightningBolt
            | KindData::OminousItemSpawner(_)
            | KindData::Boat(_)
            | KindData::LeashKnot
            | KindData::EvokerFangs
            | KindData::Minecart(_)
            | KindData::AreaEffectCloud(_)
            | KindData::EyeOfEnder(_)
            | KindData::EndCrystal(_)
            | KindData::Decor(_)
            | KindData::Cushion(_) => 0,
        }
    }

    fn track_deltas(&self) -> bool {
        entity_types::FACTS[self.entity_type as usize].track_deltas
    }
}

/// 传送包与跟踪包使用相同的朝向。
/// Use the tracked rotation for teleport packets too.
pub(crate) fn entity_rotation(public: &EntityPublic) -> (f32, f32) {
    (
        public.yaw,
        KindData::of(&public.kind).mob_x_rot().unwrap_or(0.0),
    )
}

impl<'a> KindData<'a> {
    fn of(kind: &'a KindPublic) -> Self {
        match kind {
            KindPublic::FallingBlock { state, start_pos } => Self::FallingBlock {
                state: *state,
                start: *start_pos,
            },
            KindPublic::Tnt { fuse } => Self::Tnt { fuse: *fuse },
            KindPublic::Item { stack, silent, .. } => Self::Item {
                stack,
                silent: *silent,
            },
            KindPublic::ExperienceOrb { value } => Self::ExperienceOrb { value: *value },
            KindPublic::Mob(mob) => Self::Mob(mob),
            KindPublic::Arrow(arrow) => Self::Arrow(arrow),
            KindPublic::LlamaSpit(spit) => Self::LlamaSpit(spit),
            KindPublic::Egg(egg) => Self::Egg(egg),
            KindPublic::SplashPotion(potion) => Self::SplashPotion(potion),
            KindPublic::AreaEffectCloud(cloud) => Self::AreaEffectCloud(cloud),
            KindPublic::SmallFireball(fireball) => Self::SmallFireball(fireball),
            KindPublic::LargeFireball(fireball) => Self::LargeFireball(fireball),
            KindPublic::LightningBolt(_) => Self::LightningBolt,
            KindPublic::OminousItemSpawner(stack) => Self::OminousItemSpawner(stack),
            KindPublic::WindCharge(charge) => Self::WindCharge(charge),
            KindPublic::WitherSkull(skull) => Self::WitherSkull(skull),
            KindPublic::DragonFireball(fireball) => Self::DragonFireball(fireball),
            KindPublic::ShulkerBullet(bullet) => Self::ShulkerBullet(bullet),
            KindPublic::Boat(boat) => Self::Boat(boat),
            KindPublic::FireworkRocket(firework) => Self::FireworkRocket(firework),
            KindPublic::FishingHook(hook) => Self::FishingHook(hook),
            KindPublic::EyeOfEnder(eye) => Self::EyeOfEnder(eye),
            KindPublic::EndCrystal(crystal) => Self::EndCrystal(crystal),
            KindPublic::LeashKnot { .. } => Self::LeashKnot,
            KindPublic::EvokerFangs => Self::EvokerFangs,
            KindPublic::Painting(painting) => Self::Painting(painting),
            KindPublic::ItemFrame(frame) => Self::ItemFrame(frame),
            KindPublic::Minecart(cart) => Self::Minecart(cart),
            KindPublic::Decor(data) => Self::Decor(data),
            KindPublic::Cushion(cushion) => Self::Cushion(cushion),
        }
    }

    /// 官方 `Painting.getAddEntityPacket` / `ItemFrame.getAddEntityPacket` 传的是贴附方块角点 `pos`。
    ///
    /// `Painting` and `ItemFrame` send the attachment `BlockPos` corner in `AddEntity`.
    fn add_entity_position(&self) -> Option<Vec3> {
        match self {
            Self::Painting(painting) => Some(painting.pos.corner()),
            Self::ItemFrame(frame) => Some(frame.pos.corner()),
            _ => None,
        }
    }

    fn acceleration_power(&self) -> Option<f64> {
        match self {
            Self::SmallFireball(ball) | Self::LargeFireball(ball) => Some(ball.acceleration_power),
            Self::WindCharge(charge) => Some(charge.acceleration_power),
            Self::WitherSkull(skull) => Some(skull.acceleration_power),
            Self::DragonFireball(ball) => Some(ball.acceleration_power),
            _ => None,
        }
    }

    /// 沿用 `Entity.createInterpolationHandler` 的实体发线性路径，不累计插值步数。
    /// Entities using the default no-op handler send linear paths without accumulating steps.
    fn has_linear_path(&self) -> bool {
        matches!(
            self,
            Self::FallingBlock { .. }
                | Self::Item { .. }
                | Self::Tnt { .. }
                | Self::Arrow(_)
                | Self::Egg(_)
                | Self::LlamaSpit(_)
                | Self::SplashPotion(_)
                | Self::SmallFireball(_)
                | Self::LargeFireball(_)
                | Self::WindCharge(_)
                | Self::WitherSkull(_)
                | Self::DragonFireball(_)
                | Self::ShulkerBullet(_)
                | Self::FireworkRocket(_)
        )
    }

    /// `getXRot()`。只有生物有俯仰角。
    fn mob_x_rot(&self) -> Option<f32> {
        match self {
            Self::Mob(mob) => Some(mob.x_rot),
            Self::Minecart(cart) => Some(cart.pitch),
            Self::Arrow(arrow) => Some(arrow.pitch),
            Self::LlamaSpit(spit) => Some(spit.pitch),
            Self::Egg(egg) => Some(egg.x_rot),
            Self::SplashPotion(potion) => Some(potion.x_rot),
            Self::SmallFireball(fireball) | Self::LargeFireball(fireball) => Some(fireball.pitch),
            Self::WindCharge(charge) => Some(charge.pitch),
            Self::WitherSkull(skull) => Some(skull.pitch),
            Self::DragonFireball(fireball) => Some(fireball.pitch),
            Self::ShulkerBullet(bullet) => Some(bullet.pitch),
            Self::FireworkRocket(firework) => Some(firework.pitch),
            Self::FishingHook(hook) => Some(hook.pitch),
            Self::ItemFrame(frame) => Some(frame.x_rot),
            Self::Decor(data) => Some(data.x_rot),
            _ => None,
        }
    }

    /// `getYHeadRot()`。只有生物有独立的头部朝向。
    fn mob_head_rot(&self) -> Option<f32> {
        match self {
            Self::Mob(mob) => Some(mob.y_head_rot),
            _ => None,
        }
    }

    /// 能按配对顺序借读全部非默认值才比较，额外的旧项也算变化。
    /// Compare borrowed non-default values in pairing order, including any leftover old entries.
    fn pairing_values_unchanged(&self, last: &[EntityData]) -> bool {
        match (self, last) {
            (
                Self::Item {
                    stack,
                    silent: false,
                },
                [],
            ) => stack.is_empty(),
            (
                Self::Item {
                    stack,
                    silent: false,
                },
                [EntityData::Item(before)],
            ) => !stack.is_empty() && before == *stack,
            (Self::ItemFrame(frame), last) => {
                let mut old = last.iter();
                (!frame.invisible
                    || matches!(
                        old.next(),
                        Some(EntityData::SharedFlags(ENTITY_FLAG_INVISIBLE_BIT))
                    ))
                    && frame.custom_name.as_ref().is_none_or(|name| {
                        matches!(old.next(), Some(EntityData::CustomName(before)) if before == name)
                    })
                    && (frame.direction == Direction::South
                        || matches!(
                            old.next(),
                            Some(EntityData::HangingDirection(before)) if *before == frame.direction
                        ))
                    && (frame.item.is_empty()
                        || matches!(
                            old.next(),
                            Some(EntityData::ItemFrameItem(before)) if *before == frame.item
                        ))
                    && (frame.rotation == 0
                        || matches!(
                            old.next(),
                            Some(EntityData::ItemFrameRotation(before)) if *before == frame.rotation
                        ))
                    && old.next().is_none()
            }
            (Self::ExperienceOrb { value }, []) => *value == 0,
            (Self::ExperienceOrb { value }, [EntityData::ExperienceValue(before)]) => {
                *value != 0 && before == value
            }
            (Self::FallingBlock { start, .. }, [EntityData::FallingBlockStart(before)]) => {
                before == start
            }
            (Self::Tnt { fuse }, []) => *fuse == PrimedTnt::DEFAULT_FUSE,
            (Self::Tnt { fuse }, [EntityData::TntFuse(before)]) => {
                *fuse != PrimedTnt::DEFAULT_FUSE && before == fuse
            }
            (Self::Mob(mob), last) => SameAs::check(last, |out| mob_values_into(mob, out)),
            (Self::Minecart(cart), last) => {
                SameAs::check(last, |out| minecart_values_into(cart, out))
            }
            _ => false,
        }
    }

    /// 配对时发全部非默认值。下落的方块的起点永远不是默认值；TNT 的引信只在
    /// 被缩短过时不是。物品堆不是空的就要发。
    ///
    /// Pairing sends every non-default value. A non-empty item stack is not the default.
    fn pairing_values(&self) -> Vec<EntityData> {
        match self {
            Self::FallingBlock { start, .. } => vec![EntityData::FallingBlockStart(*start)],
            Self::Tnt { fuse } if *fuse != PrimedTnt::DEFAULT_FUSE => {
                vec![EntityData::TntFuse(*fuse)]
            }
            Self::Tnt { .. } => Vec::new(),
            // `DATA_SILENT`（index 4）排在物品（index 8）前面。
            // `DATA_SILENT` (index 4) comes before the item (index 8).
            Self::Item { stack, silent } => {
                let mut data = Vec::new();
                if *silent {
                    data.push(EntityData::Silent(true));
                }
                if !stack.is_empty() {
                    data.push(EntityData::Item((*stack).clone()));
                }
                data
            }
            Self::ExperienceOrb { value } if *value != 0 => {
                vec![EntityData::ExperienceValue(*value)]
            }
            Self::ExperienceOrb { .. }
            | Self::LlamaSpit(_)
            | Self::LightningBolt
            | Self::LeashKnot
            | Self::EvokerFangs
            | Self::ShulkerBullet(_)
            | Self::WindCharge(_)
            | Self::DragonFireball(_) => Vec::new(),
            // `WitherSkull.DATA_DANGEROUS`：蓝色危险头同步 index 8 的 BOOLEAN true，
            // 普通头不脏、不发这一项。
            // `WitherSkull.DATA_DANGEROUS`: a dangerous (blue) skull syncs
            // BOOLEAN true at index 8; a normal skull stays clean.
            Self::WitherSkull(skull) => {
                if skull.dangerous {
                    vec![EntityData::WitherSkullDangerous(true)]
                } else {
                    Vec::new()
                }
            }
            // `AreaEffectCloud`：半径不是 3、在等待时才发；粒子每次 `updateParticle` 都是
            // 新的 `ColorParticleOption`（没有 `equals`），所以总算非默认值。
            // `AreaEffectCloud`: the radius unless 3 and the waiting flag when set; the
            // particle is a fresh `ColorParticleOption` (no `equals`) after every
            // `updateParticle`, so it always counts as non-default.
            // `Fireball.DATA_ITEM_STACK`：`setItem` 每次放进新的 `ItemStack`（没有 `equals`），
            // 总算非默认值。
            // `Fireball.DATA_ITEM_STACK`: `setItem` always stores a fresh `ItemStack` (no
            // `equals`), so it always counts as non-default.
            Self::SmallFireball(fireball) | Self::LargeFireball(fireball) => {
                let mut data = Vec::new();
                if fireball.on_fire {
                    data.push(EntityData::SharedFlags(1));
                }
                data.push(EntityData::Item(fireball.item.clone()));
                data
            }
            Self::AreaEffectCloud(cloud) => {
                let mut data = Vec::new();
                if cloud.radius != mc_bamboo_blocks::entity::area_effect_cloud::DEFAULT_RADIUS {
                    data.push(EntityData::CloudRadius(cloud.radius));
                }
                if cloud.waiting {
                    data.push(EntityData::CloudWaiting(true));
                }
                data.push(EntityData::CloudParticle(cloud_particle_bytes(cloud)));
                data
            }
            Self::Painting(painting) => {
                let mut data = Vec::new();
                if let Some(name) = &painting.custom_name {
                    data.push(EntityData::CustomName(name.clone()));
                }
                if painting.direction != Direction::South {
                    data.push(EntityData::HangingDirection(painting.direction));
                }
                if painting.variant != mc_bamboo_data::painting::DEFAULT_VARIANT {
                    data.push(EntityData::PaintingVariant(painting.variant));
                }
                data
            }
            Self::ItemFrame(frame) => {
                let mut data = Vec::new();
                if frame.invisible {
                    data.push(EntityData::SharedFlags(ENTITY_FLAG_INVISIBLE_BIT));
                }
                if let Some(name) = &frame.custom_name {
                    data.push(EntityData::CustomName(name.clone()));
                }
                if frame.direction != Direction::South {
                    data.push(EntityData::HangingDirection(frame.direction));
                }
                if !frame.item.is_empty() {
                    data.push(EntityData::ItemFrameItem(frame.item.clone()));
                }
                if frame.rotation != 0 {
                    data.push(EntityData::ItemFrameRotation(frame.rotation));
                }
                data
            }
            Self::OminousItemSpawner(stack) if !stack.is_empty() => {
                vec![EntityData::Item((*stack).clone())]
            }
            Self::OminousItemSpawner(_) => Vec::new(),
            Self::Boat(boat) => {
                // `VehicleEntity` / `AbstractBoat.defineSynchedData` 的默认值：
                // HURT=0、HURTDIR=1、DAMAGE=0、左右桨=false、BUBBLE_TIME=0。
                let mut data =
                    vehicle_name_data(boat.custom_name.as_ref(), boat.custom_name_visible);
                if boat.silent {
                    data.push(EntityData::Silent(true));
                }
                if boat.hurt_time != 0 {
                    data.push(EntityData::BoatHurtTime(boat.hurt_time));
                }
                if boat.hurt_dir != 1 {
                    data.push(EntityData::BoatHurtDir(boat.hurt_dir));
                }
                if boat.damage != 0.0 {
                    data.push(EntityData::BoatDamage(boat.damage));
                }
                if boat.paddle_left {
                    data.push(EntityData::BoatPaddleLeft(true));
                }
                if boat.paddle_right {
                    data.push(EntityData::BoatPaddleRight(true));
                }
                if boat.bubble_time != 0 {
                    data.push(EntityData::BoatBubbleTime(boat.bubble_time));
                }
                data
            }
            Self::EyeOfEnder(eye) if !eye.item.is_empty() => {
                vec![EntityData::Item(eye.item.clone())]
            }
            Self::EyeOfEnder(_) => Vec::new(),
            // `EndCrystal`：光束目标缺省空，底座缺省显示。
            // `EndCrystal`: no beam target and a shown base by default.
            Self::EndCrystal(crystal) => {
                let mut data = Vec::new();
                if crystal.beam_target.is_some() {
                    data.push(EntityData::CrystalBeamTarget(crystal.beam_target));
                }
                if !crystal.show_bottom {
                    data.push(EntityData::CrystalShowBottom(false));
                }
                data
            }
            Self::FireworkRocket(firework) => {
                let mut data = Vec::new();
                if firework.silent {
                    data.push(EntityData::Silent(true));
                }
                if !firework.item.is_empty() {
                    data.push(EntityData::Item(firework.item.clone()));
                }
                if let Some(attached) = firework.attached_to_target {
                    data.push(EntityData::FireworksAttached(Some(attached)));
                }
                if firework.shot_at_angle {
                    data.push(EntityData::FireworksShotAtAngle(true));
                }
                data
            }
            Self::FishingHook(hook) => {
                let mut data = Vec::new();
                if hook.hooked_entity_data != 0 {
                    data.push(EntityData::FishingHookedEntity(hook.hooked_entity_data));
                }
                if hook.biting {
                    data.push(EntityData::FishingBiting(true));
                }
                data
            }
            Self::Arrow(arrow) => {
                let mut data = Vec::new();
                if arrow.on_fire {
                    data.push(EntityData::SharedFlags(1));
                }
                if arrow.silent {
                    data.push(EntityData::Silent(true));
                }
                if arrow.no_gravity {
                    data.push(EntityData::NoGravity(true));
                }
                // `AbstractArrow.ID_FLAGS`：crit 是 bit 0，noPhysics 是 bit 1
                // （`setNoPhysics` 用 setFlag(2, ...)）。忠诚返回时两者都要同步。
                // `AbstractArrow.ID_FLAGS`: crit is bit 0, noPhysics is bit 1
                // (`setNoPhysics` uses setFlag(2, ...)); both must be synced
                // while a loyal trident returns.
                let flags = u8::from(arrow.critical) | (u8::from(arrow.no_physics) << 1);
                if flags != 0 {
                    data.push(EntityData::ArrowFlags(flags));
                }
                if arrow.pierce != 0 {
                    data.push(EntityData::ArrowPierce(arrow.pierce));
                }
                if arrow.in_ground {
                    data.push(EntityData::ArrowInGround(true));
                }
                if matches!(
                    arrow.variant,
                    mc_bamboo_blocks::entity::arrow::ArrowVariant::Trident
                ) {
                    // `ThrownTrident` 的 11/12 是忠诚和附魔光效，不是药水箭的颜色。
                    // A trident's 11/12 are loyalty and foil, not the tipped-arrow colour.
                    if arrow.loyalty != 0 {
                        data.push(EntityData::TridentLoyalty(arrow.loyalty));
                    }
                    if arrow.foil {
                        data.push(EntityData::TridentFoil(true));
                    }
                } else if arrow.color != -1 {
                    data.push(EntityData::ArrowColor(arrow.color));
                }
                data
            }
            Self::Mob(mob) => {
                let mut data = Vec::new();
                mob_values_into(mob, &mut data);
                data
            }
            Self::Egg(egg) => {
                let mut data = Vec::new();
                if egg.on_fire {
                    data.push(EntityData::SharedFlags(1));
                }
                if egg.no_gravity {
                    data.push(EntityData::NoGravity(true));
                }
                data.push(EntityData::Item(egg.item.clone()));
                data
            }
            Self::SplashPotion(potion) => {
                let mut data = Vec::new();
                if potion.on_fire {
                    data.push(EntityData::SharedFlags(1));
                }
                if potion.no_gravity {
                    data.push(EntityData::NoGravity(true));
                }
                data.push(EntityData::Item(potion.item.clone()));
                data
            }
            Self::Decor(data) => decor::decor_values(data),
            Self::Cushion(cushion) => decor::cushion_values(cushion),
            Self::Minecart(cart) => {
                let mut data = Vec::new();
                minecart_values_into(cart, &mut data);
                data
            }
        }
    }
}

/// 非默认元数据的去处：建一张新表，或者和上次发过的那张逐项比较。
///
/// Where non-default metadata goes: into a new list, or compared item by item
/// with the list last sent.
trait DataOut {
    fn push(&mut self, item: EntityData);

    /// 自定义名。比较时借着比，不克隆。 / A custom name, compared without cloning.
    fn push_name(&mut self, name: &mc_bamboo_nbt::Tag) {
        self.push(EntityData::CustomName(name.clone()));
    }

    fn push_all(&mut self, items: Vec<EntityData>) {
        for item in items {
            self.push(item);
        }
    }
}

impl DataOut for Vec<EntityData> {
    fn push(&mut self, item: EntityData) {
        Vec::push(self, item);
    }

    fn push_all(&mut self, items: Vec<EntityData>) {
        Extend::extend(self, items);
    }
}

/// 一边生成一边和上次的表比较，不建新表；生成的项数和每一项都相同才算没变。
///
/// Compare with the last list while generating, without building a new one;
/// unchanged only when every item and the count match.
struct SameAs<'a> {
    rest: std::slice::Iter<'a, EntityData>,
    same: bool,
}

impl<'a> SameAs<'a> {
    fn check(last: &'a [EntityData], fill: impl FnOnce(&mut Self)) -> bool {
        let mut out = Self {
            rest: last.iter(),
            same: true,
        };
        fill(&mut out);
        out.same && out.rest.next().is_none()
    }
}

impl DataOut for SameAs<'_> {
    fn push(&mut self, item: EntityData) {
        self.same = self.same && self.rest.next() == Some(&item);
    }

    fn push_name(&mut self, name: &mc_bamboo_nbt::Tag) {
        self.same = self.same
            && matches!(self.rest.next(), Some(EntityData::CustomName(before)) if before == name);
    }
}

/// 生物的非默认元数据，按配对顺序写进 `out`。
///
/// A mob's non-default metadata, written to `out` in pairing order.
fn mob_values_into(mob: &mc_bamboo_blocks::entity::mob::MobPublic, out: &mut impl DataOut) {
    // 箭数（12）和蜂针（13）排在各支的数据后面，补进来以后按 ID 重排（`packDirty` /
    // `getNonDefaultValues` 都按 ID 升序）；两样都没有时直接写进 `out`，不建临时表。
    // Arrows (12) and stingers (13) come after each branch's data; once added,
    // re-sort by ID (`packDirty` / `getNonDefaultValues` walk IDs in order). Without
    // either, write straight into `out` with no temporary list.
    if mob.arrow_count <= 0 && mob.stinger_count <= 0 {
        mob_branch_values_into(mob, out);
        return;
    }
    let mut data = Vec::new();
    mob_branch_values_into(mob, &mut data);
    if mob.arrow_count > 0 {
        data.push(EntityData::ArrowCount(mob.arrow_count));
    }
    if mob.stinger_count > 0 {
        data.push(EntityData::StingerCount(mob.stinger_count));
    }
    data.sort_by_key(EntityData::index);
    out.push_all(data);
}

fn mob_branch_values_into(mob: &mc_bamboo_blocks::entity::mob::MobPublic, out: &mut impl DataOut) {
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Creaking {
        creaking_non_default_data_into(mob, out);
    } else if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Shulker {
        shulker_non_default_data_into(mob, out);
    } else if mob.mob_type.is_monster() {
        monster_non_default_data_into(mob, out);
    } else {
        mob_non_default_data_into(mob, out);
    }
}

/// 矿车的非默认元数据，按配对顺序写进 `out`。
///
/// A minecart's non-default metadata, written to `out` in pairing order.
fn minecart_values_into(
    cart: &mc_bamboo_blocks::entity::minecart::MinecartPublic,
    out: &mut impl DataOut,
) {
    // `VehicleEntity` 的 8/9/10 和船共用同一组变体；11/12/13 是
    // `AbstractMinecart` 与 `MinecartFurnace` 自己的字段。
    // Indices 8/9/10 are the shared `VehicleEntity` fields (same
    // variants as boats); 11/12/13 belong to `AbstractMinecart`
    // and `MinecartFurnace`.
    if let Some(name) = &cart.custom_name {
        out.push_name(name);
    }
    if cart.custom_name_visible {
        out.push(EntityData::CustomNameVisible(true));
    }
    if cart.silent {
        out.push(EntityData::Silent(true));
    }
    if cart.hurt_time != 0 {
        out.push(EntityData::BoatHurtTime(cart.hurt_time));
    }
    if cart.hurt_dir != 1 {
        out.push(EntityData::BoatHurtDir(cart.hurt_dir));
    }
    if cart.damage != 0.0 {
        out.push(EntityData::BoatDamage(cart.damage));
    }
    if let Some(state) = cart.custom_display_block {
        out.push(EntityData::MinecartDisplayBlock(Some(state)));
    }
    let default_offset =
        mc_bamboo_blocks::entity::minecart::MinecartKind::from_entity_type(cart.entity_type)
            .map_or(6, |kind| kind.default_display_offset());
    if cart.display_offset != default_offset {
        out.push(EntityData::MinecartDisplayOffset(cart.display_offset));
    }
    if cart.has_fuel {
        out.push(EntityData::MinecartFuel(true));
    }
    if !cart.command.is_empty() {
        out.push(EntityData::MinecartCommand(cart.command.clone()));
    }
    if let Some(output) = &cart.command_output {
        out.push(EntityData::MinecartCommandOutput(output.clone()));
    }
}

/// `DATA_PARTICLE` 的 `ParticleTypes.STREAM_CODEC` 字节：自定义粒子编得出来就用它，
/// 否则是药水颜色的 `entity_effect`。
///
/// The `ParticleTypes.STREAM_CODEC` bytes of `DATA_PARTICLE`: the custom particle when it
/// encodes, else `entity_effect` in the potion colour.
fn cloud_particle_bytes(
    cloud: &mc_bamboo_blocks::entity::area_effect_cloud::AreaEffectCloudPublic,
) -> Vec<u8> {
    use mc_bamboo_blocks::entity::area_effect_cloud::CloudParticle;

    let color = match &cloud.particle {
        CloudParticle::Custom(tag) => {
            if let Some(bytes) = mc_bamboo_command::argument::particle::encode_particle_tag(tag) {
                return bytes;
            }
            cloud.color
        }
        CloudParticle::Effect(color) => *color,
    };
    let mut out = Vec::new();
    mc_bamboo_protocol::codec::write_varint(
        &mut out,
        mc_bamboo_data::registries::particle_type::ENTITY_EFFECT,
    );
    out.extend_from_slice(&color.to_be_bytes());
    out
}

fn vehicle_name_data(name: Option<&mc_bamboo_nbt::Tag>, visible: bool) -> Vec<EntityData> {
    let mut data = Vec::new();
    if let Some(name) = name {
        data.push(EntityData::CustomName(name.clone()));
    }
    if visible {
        data.push(EntityData::CustomNameVisible(true));
    }
    data
}

/// 对拍工具用：配对时发的全部非默认元数据，和 [`TrackedEntity::pairing_packets`] 里的那份相同。
///
/// For the oracle: every non-default metadata item sent on pairing, the same list
/// [`TrackedEntity::pairing_packets`] sends.
#[doc(hidden)]
pub fn pairing_metadata(snapshot: &Snapshot<'_>) -> Vec<EntityData> {
    let mut data = snapshot.data.pairing_values();
    if let Some(name) = snapshot.base_name {
        let index = data.partition_point(|item| item.index() < 2);
        data.insert(index, EntityData::CustomName(name.clone()));
    }
    if snapshot.shared_burning {
        if let Some(EntityData::SharedFlags(flags)) = data.first_mut() {
            *flags |= 1;
        } else {
            data.insert(0, EntityData::SharedFlags(1));
        }
    }
    if snapshot.ticks_frozen != 0 {
        let index = data
            .iter()
            .position(|item| item.index() > 7)
            .unwrap_or(data.len());
        data.insert(index, EntityData::TicksFrozen(snapshot.ticks_frozen));
    }
    data
}

/// 对拍工具用：第 `index` 项元数据从非默认回到默认时发的值；`None` 表示不发。
///
/// For the oracle: the value sent when metadata slot `index` returns to its
/// default; `None` means nothing is sent.
#[doc(hidden)]
pub fn metadata_reset(snapshot: &Snapshot<'_>, index: u8) -> Option<EntityData> {
    default_entity_data(&snapshot.data, index)
}

/// 实体某一项元数据从非默认变回默认时要发的值，穷举每一种 [`KindData`]，
/// 避免落到无关实体的默认项而发出不匹配的序列化器（客户端 `SynchedEntityData.assignValue`
/// 会直接抛出 `IllegalStateException`）。
///
/// Default value to emit when a metadata slot returns from non-default to default,
/// matched exhaustively across every [`KindData`] variant so an entity never falls
/// through to another type's serializer (which throws `IllegalStateException` in
/// vanilla `SynchedEntityData.assignValue`).
fn default_entity_data(data: &KindData<'_>, index: u8) -> Option<EntityData> {
    match index {
        0 => return Some(EntityData::SharedFlags(0)),
        7 => return Some(EntityData::TicksFrozen(0)),
        _ => {}
    }
    match data {
        KindData::FallingBlock { .. } => match index {
            8 => Some(EntityData::FallingBlockStart(BlockPos::new(0, 0, 0))),
            _ => None,
        },
        KindData::Tnt { .. } => match index {
            8 => Some(EntityData::TntFuse(PrimedTnt::DEFAULT_FUSE)),
            _ => None,
        },
        KindData::Item { .. } => match index {
            4 => Some(EntityData::Silent(false)),
            8 => Some(EntityData::Item(ItemStack::empty())),
            _ => None,
        },
        KindData::OminousItemSpawner(_) => match index {
            8 => Some(EntityData::Item(ItemStack::empty())),
            _ => None,
        },
        // 末影之眼、烟花、火球、雪球一类投掷物的物品官方缺省是自己的物品（不是空），
        // 而 `setItem` 每次放进新的 `ItemStack`（没有 `equals`），所以总算非默认值、
        // 配对时总发，不会有「回到默认」。
        // Eyes of ender, fireworks, fireballs and thrown items default to their own
        // item (not empty), and `setItem` always stores a fresh `ItemStack` (no
        // `equals`), so the item is always non-default, always paired and never reset.
        KindData::EyeOfEnder(_) => None,
        KindData::ExperienceOrb { .. } => match index {
            8 => Some(EntityData::ExperienceValue(0)),
            _ => None,
        },
        KindData::WitherSkull(_) => match index {
            8 => Some(EntityData::WitherSkullDangerous(false)),
            _ => None,
        },
        KindData::FireworkRocket(_) => match index {
            4 => Some(EntityData::Silent(false)),
            9 => Some(EntityData::FireworksAttached(None)),
            10 => Some(EntityData::FireworksShotAtAngle(false)),
            _ => None,
        },
        KindData::SmallFireball(_) | KindData::LargeFireball(_) => match index {
            0 => Some(EntityData::SharedFlags(0)),
            _ => None,
        },
        KindData::Egg(_) | KindData::SplashPotion(_) => match index {
            0 => Some(EntityData::SharedFlags(0)),
            5 => Some(EntityData::NoGravity(false)),
            _ => None,
        },
        KindData::Arrow(arrow) => {
            use mc_bamboo_blocks::entity::arrow::ArrowVariant;
            let trident = matches!(arrow.variant, ArrowVariant::Trident);
            // 只有普通箭（药水箭）有 `Arrow.ID_EFFECT_COLOR`；光灵箭到 10 号为止。
            // Only the plain (tipped) arrow has `Arrow.ID_EFFECT_COLOR`; a spectral
            // arrow ends at index 10.
            let tipped = matches!(arrow.variant, ArrowVariant::Normal);
            match index {
                0 => Some(EntityData::SharedFlags(0)),
                5 => Some(EntityData::NoGravity(false)),
                entity_types::ARROW_FLAGS => Some(EntityData::ArrowFlags(0)),
                entity_types::ARROW_PIERCE => Some(EntityData::ArrowPierce(0)),
                entity_types::ARROW_IN_GROUND => Some(EntityData::ArrowInGround(false)),
                entity_types::TRIDENT_LOYALTY if trident => Some(EntityData::TridentLoyalty(0)),
                entity_types::TRIDENT_FOIL if trident => Some(EntityData::TridentFoil(false)),
                entity_types::ARROW_COLOR if tipped => Some(EntityData::ArrowColor(-1)),
                _ => None,
            }
        }
        KindData::Painting(_) => match index {
            2 => Some(EntityData::NoCustomName),
            8 => Some(EntityData::HangingDirection(Direction::South)),
            9 => Some(EntityData::PaintingVariant(
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            )),
            _ => None,
        },
        KindData::ItemFrame(_) => match index {
            0 => Some(EntityData::SharedFlags(0)),
            2 => Some(EntityData::NoCustomName),
            8 => Some(EntityData::HangingDirection(Direction::South)),
            9 => Some(EntityData::ItemFrameItem(ItemStack::empty())),
            10 => Some(EntityData::ItemFrameRotation(0)),
            _ => None,
        },
        KindData::AreaEffectCloud(_) => match index {
            8 => Some(EntityData::CloudRadius(
                mc_bamboo_blocks::entity::area_effect_cloud::DEFAULT_RADIUS,
            )),
            9 => Some(EntityData::CloudWaiting(false)),
            _ => None,
        },
        KindData::EndCrystal(_) => match index {
            8 => Some(EntityData::CrystalBeamTarget(None)),
            9 => Some(EntityData::CrystalShowBottom(true)),
            _ => None,
        },
        KindData::FishingHook(_) => match index {
            8 => Some(EntityData::FishingHookedEntity(0)),
            9 => Some(EntityData::FishingBiting(false)),
            _ => None,
        },
        KindData::Boat(_) => boat_default_data(index),
        KindData::Minecart(cart) => minecart_default_data(index, cart),
        KindData::Decor(data) => decor::decor_default(data, index),
        KindData::Cushion(_) => decor::cushion_default(index),
        KindData::Mob(mob) => default_data_for_type(index, mob.mob_type),
        KindData::LightningBolt
        | KindData::WindCharge(_)
        | KindData::DragonFireball(_)
        | KindData::ShulkerBullet(_)
        | KindData::LlamaSpit(_)
        | KindData::LeashKnot
        | KindData::EvokerFangs => None,
    }
}

/// 船某一项元数据从非默认变回默认时要发的值（官方 `defineSynchedData` 的默认值）。
///
/// The default to send when a boat metadata entry returns to its default.
fn boat_default_data(index: u8) -> Option<EntityData> {
    Some(match index {
        2 => EntityData::NoCustomName,
        3 => EntityData::CustomNameVisible(false),
        4 => EntityData::Silent(false),
        8 => EntityData::BoatHurtTime(0),
        9 => EntityData::BoatHurtDir(1),
        10 => EntityData::BoatDamage(0.0),
        11 => EntityData::BoatPaddleLeft(false),
        12 => EntityData::BoatPaddleRight(false),
        13 => EntityData::BoatBubbleTime(0),
        _ => return None,
    })
}

/// 矿车某一项元数据从非默认变回默认时要发的值（`defineSynchedData` 的默认值）。
///
/// The default to send when a minecart metadata entry returns to its default.
fn minecart_default_data(
    index: u8,
    cart: &mc_bamboo_blocks::entity::minecart::MinecartPublic,
) -> Option<EntityData> {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    let kind = MinecartKind::from_entity_type(cart.entity_type);
    let default_offset = kind.map_or(6, MinecartKind::default_display_offset);
    // 13、14 只有命令方块矿车（命令、输出）和动力矿车（13 号燃料）有。
    // Only command block minecarts (command, output) and furnace minecarts (13, fuel)
    // have indices 13 and 14.
    let command = cart.success_count.is_some() || kind == Some(MinecartKind::CommandBlock);
    Some(match index {
        2 => EntityData::NoCustomName,
        3 => EntityData::CustomNameVisible(false),
        4 => EntityData::Silent(false),
        8 => EntityData::BoatHurtTime(0),
        9 => EntityData::BoatHurtDir(1),
        10 => EntityData::BoatDamage(0.0),
        11 => EntityData::MinecartDisplayBlock(None),
        12 => EntityData::MinecartDisplayOffset(default_offset),
        13 if command => EntityData::MinecartCommand(String::new()),
        13 if kind == Some(MinecartKind::Furnace) => EntityData::MinecartFuel(false),
        14 if command => {
            EntityData::MinecartCommandOutput(mc_bamboo_nbt::Tag::String(String::new()))
        }
        _ => return None,
    })
}

/// 某个元数据 index 的默认值，用于「从非默认变回默认」时发一条。
///
/// The default value of a mob metadata index, sent when an item returns to its
/// default.
fn default_data_for_type(
    index: u8,
    kind: mc_bamboo_blocks::entity::mob::MobType,
) -> Option<EntityData> {
    use mc_bamboo_data::entity_types as facts;
    if kind == mc_bamboo_blocks::entity::mob::MobType::Mannequin {
        match index {
            15 => {
                return Some(EntityData::MainHand(
                    mc_bamboo_protocol::packet::play::HumanoidArm::Right,
                ));
            }
            16 => return Some(EntityData::ModelCustomisation(0)),
            17 => {
                return Some(EntityData::MannequinProfile(Box::new(
                    mc_bamboo_protocol::components::value::ResolvableProfile::empty(),
                )));
            }
            18 => return Some(EntityData::MannequinImmovable(false)),
            19 => {
                return Some(EntityData::MannequinDescription(Some(
                    mc_bamboo_blocks::entity::mob::mannequin::Mannequin::label().clone(),
                )));
            }
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::ArmorStand {
        use mc_bamboo_blocks::entity::mob::armor_stand as stand;
        let rot = |r: stand::Rotations| [r.x, r.y, r.z];
        match index {
            15 => return Some(EntityData::ArmorStandFlags(0)),
            16 => {
                return Some(EntityData::ArmorStandHeadPose(rot(
                    stand::DEFAULT_HEAD_POSE,
                )));
            }
            17 => {
                return Some(EntityData::ArmorStandBodyPose(rot(
                    stand::DEFAULT_BODY_POSE,
                )));
            }
            18 => {
                return Some(EntityData::ArmorStandLeftArmPose(rot(
                    stand::DEFAULT_LEFT_ARM_POSE,
                )));
            }
            19 => {
                return Some(EntityData::ArmorStandRightArmPose(rot(
                    stand::DEFAULT_RIGHT_ARM_POSE,
                )));
            }
            20 => {
                return Some(EntityData::ArmorStandLeftLegPose(rot(
                    stand::DEFAULT_LEFT_LEG_POSE,
                )));
            }
            21 => {
                return Some(EntityData::ArmorStandRightLegPose(rot(
                    stand::DEFAULT_RIGHT_LEG_POSE,
                )));
            }
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
        use mc_bamboo_protocol::packet::play::{HAPPY_GHAST_LEASH_HOLDER, HAPPY_GHAST_STAYS_STILL};
        match index {
            HAPPY_GHAST_LEASH_HOLDER => return Some(EntityData::HappyGhastLeashHolder(false)),
            HAPPY_GHAST_STAYS_STILL => return Some(EntityData::HappyGhastStaysStill(false)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Shulker {
        use mc_bamboo_protocol::packet::play::{SHULKER_ATTACH_FACE, SHULKER_COLOR, SHULKER_PEEK};
        match index {
            SHULKER_ATTACH_FACE => {
                return Some(EntityData::ShulkerAttachFace(
                    mc_bamboo_core::Direction::Down,
                ));
            }
            SHULKER_PEEK => return Some(EntityData::ShulkerPeek(0)),
            SHULKER_COLOR => {
                return Some(EntityData::ShulkerColor(
                    mc_bamboo_blocks::entity::mob::shulker::NO_COLOR,
                ));
            }
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Creaking {
        match index {
            facts::CREAKING_CAN_MOVE => return Some(EntityData::CreakingCanMove(true)),
            facts::CREAKING_IS_ACTIVE => return Some(EntityData::CreakingActive(false)),
            facts::CREAKING_IS_TEARING_DOWN => {
                return Some(EntityData::CreakingTearingDown(false));
            }
            facts::CREAKING_HOME_POS => return Some(EntityData::CreakingHomePos(None)),
            _ => {}
        }
    }
    // `Warden.CLIENT_ANGER_LEVEL` 占 index 16 的 INT（不是 `AgeableMob.Baby` 的 BOOL）。
    // `Warden.CLIENT_ANGER_LEVEL` is the INT at index 16 (not `AgeableMob.Baby`'s BOOL).
    if kind == mc_bamboo_blocks::entity::mob::MobType::Warden && index == 16 {
        return Some(EntityData::ClientAngerLevel(0));
    }
    // 猪灵一系的 16 和猪灵自己的 17–19 都是缺省假的布尔；猪灵蛮兵到 16 为止。
    // The piglin family's 16 and the piglin's own 17–19 are booleans defaulting to
    // false; a piglin brute ends at 16.
    if mc_bamboo_blocks::entity::mob::piglin::is_piglin(kind) && index >= 16 {
        return (index == 16 || (kind == MobType::Piglin && index <= 19)).then_some(
            EntityData::PiglinFlag {
                index,
                value: false,
            },
        );
    }
    // 这几种 `Monster` 后面没有 16 号布尔：16 起要么不存在，要么是别的类型（恼鬼的标志
    // 字节、凋灵的目标 INT）。Bamboo 不同步这些项，回默认也就什么都不发。
    // These monsters have no boolean at 16: from 16 on the slots either do not exist
    // or hold another type (the vex flags byte, the wither target INTs). Bamboo does
    // not sync them, so nothing is reset either.
    if index >= 16
        && matches!(
            kind,
            MobType::Breeze
                | MobType::Endermite
                | MobType::Giant
                | MobType::Parched
                | MobType::Silverfish
                | MobType::Stray
                | MobType::WitherSkeleton
                | MobType::Vex
                | MobType::Wither
        )
    {
        return None;
    }
    // `Allay.DATA_DANCING` 缺省假、`DATA_CAN_DUPLICATE` 缺省真。
    if kind == mc_bamboo_blocks::entity::mob::MobType::Allay {
        match index {
            16 => return Some(EntityData::AllayDancing(false)),
            17 => return Some(EntityData::AllayCanDuplicate(true)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::ZombieVillager {
        use mc_bamboo_data::villager;
        match index {
            villager::ZOMBIE_VILLAGER_CONVERTING_INDEX => {
                return Some(EntityData::ZombieVillagerConverting(false));
            }
            // 官方初始值每个实例随机（`initializeZombieVillagerData`），配对时总发，不回默认。
            // The official initial value is random per instance
            // (`initializeZombieVillagerData`); it is always paired and never reset.
            villager::ZOMBIE_VILLAGER_DATA_INDEX => return None,
            villager::ZOMBIE_VILLAGER_DATA_FINALIZED_INDEX => {
                return Some(EntityData::ZombieVillagerDataFinalized(false));
            }
            _ => {}
        }
    }
    // `AbstractVillager.DATA_UNHAPPY_COUNTER` 也定义在流浪商人身上，index 相同。
    // `AbstractVillager.DATA_UNHAPPY_COUNTER` also belongs to the wandering trader.
    if matches!(
        kind,
        mc_bamboo_blocks::entity::mob::MobType::Villager
            | mc_bamboo_blocks::entity::mob::MobType::WanderingTrader
    ) {
        use mc_bamboo_data::villager;
        match index {
            villager::UNHAPPY_COUNTER_INDEX => return Some(EntityData::VillagerUnhappy(0)),
            villager::VILLAGER_DATA_INDEX
                if kind == mc_bamboo_blocks::entity::mob::MobType::Villager =>
            {
                return Some(EntityData::VillagerData {
                    kind: villager::type_id(villager::DEFAULT_TYPE).unwrap_or(0),
                    profession: villager::profession_id(villager::NONE_PROFESSION).unwrap_or(0),
                    level: villager::MIN_VILLAGER_LEVEL,
                });
            }
            villager::VILLAGER_DATA_FINALIZED_INDEX
                if kind == mc_bamboo_blocks::entity::mob::MobType::Villager =>
            {
                return Some(EntityData::VillagerDataFinalized(false));
            }
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Bee {
        match index {
            facts::BEE_FLAGS => return Some(EntityData::BeeFlags(0)),
            facts::BEE_ANGER_END_TIME => return Some(EntityData::BeeAngerEndTime(-1)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Wolf
        && let Some(data) = wolf_default_data(index)
    {
        return Some(data);
    }
    if kind.is_equine() && index >= mc_bamboo_data::entity_types::HORSE_FLAGS {
        return equine_default_data(index, kind);
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Armadillo
        && index == mc_bamboo_data::entity_types::ARMADILLO_STATE
    {
        return Some(EntityData::ArmadilloState(0));
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::CopperGolem {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::COPPER_GOLEM_WEATHER_STATE => {
                return Some(EntityData::CopperGolemWeatherState(0));
            }
            facts::COPPER_GOLEM_STATE => return Some(EntityData::CopperGolemState(0)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Frog {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::FROG_VARIANT => {
                let variant = mc_bamboo_blocks::entity::mob::frog::default_variant();
                return Some(EntityData::FrogVariant(variant));
            }
            facts::FROG_TONGUE_TARGET => return Some(EntityData::FrogTongueTarget(None)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Hoglin
        && index == mc_bamboo_protocol::packet::play::HOGLIN_IMMUNE_TO_ZOMBIFICATION
    {
        return Some(EntityData::HoglinImmuneToZombification(false));
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Goat {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::GOAT_SCREAMING => return Some(EntityData::GoatScreaming(false)),
            facts::GOAT_LEFT_HORN => return Some(EntityData::GoatLeftHorn(true)),
            facts::GOAT_RIGHT_HORN => return Some(EntityData::GoatRightHorn(true)),
            _ => {}
        }
    }
    if mc_bamboo_blocks::entity::mob::guardian::is_guardian(kind) {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::GUARDIAN_MOVING => return Some(EntityData::GuardianMoving(false)),
            facts::GUARDIAN_ATTACK_TARGET => return Some(EntityData::GuardianAttackTarget(0)),
            _ => {}
        }
    }
    if matches!(
        kind,
        mc_bamboo_blocks::entity::mob::MobType::IronGolem
            | mc_bamboo_blocks::entity::mob::MobType::SnowGolem
    ) {
        use mc_bamboo_data::entity_types as facts;
        let default = if kind == mc_bamboo_blocks::entity::mob::MobType::SnowGolem {
            16_u8
        } else {
            0
        };
        if index == facts::IRON_GOLEM_FLAGS {
            return Some(EntityData::GolemFlags(default));
        }
    }
    if let Some(data) = farm_default_data(index, kind) {
        return Some(data);
    }
    if mc_bamboo_blocks::entity::mob::nautilus::is_nautilus(kind) {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::NAUTILUS_DASH => return Some(EntityData::NautilusDash(false)),
            facts::ZOMBIE_NAUTILUS_VARIANT if kind == MobType::ZombieNautilus => {
                return Some(EntityData::ZombieNautilusVariant(0));
            }
            facts::TAME_FLAGS => return Some(EntityData::TameFlags(0)),
            facts::TAME_OWNER => return Some(EntityData::TameOwner(None)),
            _ => {}
        }
    }
    if let Some(data) = fish_default_data(index, kind) {
        return Some(data);
    }
    // 海豚 / 美西螈的 18、19、20 是它们自己的元数据，不是牛的花色和叫声。
    // A dolphin / axolotl's 18, 19, 20 are their own accessors, not cow variants.
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_data::entity_types as water_facts;
    match (kind, index) {
        (MobType::Dolphin, water_facts::DOLPHIN_GOT_FISH) => {
            return Some(EntityData::DolphinGotFish(false));
        }
        (MobType::Dolphin, water_facts::DOLPHIN_MOISTNESS) => {
            return Some(EntityData::DolphinMoistness(2400));
        }
        (MobType::Axolotl, water_facts::AXOLOTL_VARIANT) => {
            return Some(EntityData::AxolotlVariant(0));
        }
        (MobType::Axolotl, water_facts::AXOLOTL_PLAYING_DEAD) => {
            return Some(EntityData::AxolotlPlayingDead(false));
        }
        (MobType::Axolotl, water_facts::AXOLOTL_FROM_BUCKET) => {
            return Some(EntityData::AxolotlFromBucket(false));
        }
        _ => {}
    }
    // 嗅探兽的 18、19 是 `DATA_STATE`（缺省 IDLING=0）和 `DATA_DROP_SEED_AT_TICK`
    // （缺省 0）；从非默认变回默认时发这两条。
    // A sniffer's 18 and 19 are `DATA_STATE` (default IDLING=0) and
    // `DATA_DROP_SEED_AT_TICK` (default 0); send these when they flip back.
    if kind == mc_bamboo_blocks::entity::mob::MobType::Sniffer {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::SNIFFER_STATE => return Some(EntityData::SnifferState(0)),
            facts::SNIFFER_DROP_SEED_AT_TICK => {
                return Some(EntityData::SnifferDropSeedAtTick(0));
            }
            _ => {}
        }
    }
    // 海龟的 18、19 是「有蛋」「正在产卵」两个布尔，不是牛的花色和叫声；
    // 从 true 变回 false 时要发这两条默认值。
    // A turtle's 18 and 19 are the has-egg / laying-egg booleans, not the cow
    // variants; send these defaults when either flips back to false.
    if kind == mc_bamboo_blocks::entity::mob::MobType::Turtle {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::TURTLE_HAS_EGG => return Some(EntityData::TurtleHasEgg(false)),
            facts::TURTLE_LAYING_EGG => return Some(EntityData::TurtleLayingEgg(false)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Strider {
        use mc_bamboo_protocol::packet::play::{STRIDER_BOOST_TIME, STRIDER_SUFFOCATING};
        match index {
            STRIDER_BOOST_TIME => return Some(EntityData::StriderBoostTime(0)),
            STRIDER_SUFFOCATING => return Some(EntityData::StriderSuffocating(false)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Pig {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::PIG_BOOST_TIME => return Some(EntityData::PigBoostTime(0)),
            facts::PIG_VARIANT => {
                return Some(EntityData::PigVariant(farm_variant::default_coat(kind)));
            }
            facts::PIG_SOUND_VARIANT => {
                return Some(EntityData::PigSoundVariant(farm_variant::default_sound(
                    kind,
                )));
            }
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Enderman {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::ENDERMAN_CARRY_STATE => return Some(EntityData::EndermanCarried(None)),
            facts::ENDERMAN_CREEPY => return Some(EntityData::EndermanCreepy(false)),
            facts::ENDERMAN_STARED_AT => return Some(EntityData::EndermanStaredAt(false)),
            _ => {}
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Creeper {
        use mc_bamboo_data::entity_types as facts;
        match index {
            facts::CREEPER_SWELL_DIR => return Some(EntityData::CreeperSwellDir(-1)),
            facts::CREEPER_POWERED => return Some(EntityData::CreeperPowered(false)),
            facts::CREEPER_IGNITED => return Some(EntityData::CreeperIgnited(false)),
            _ => {}
        }
    }
    if kind.climbs_walls() {
        use mc_bamboo_data::entity_types as facts;
        if index == facts::SPIDER_FLAGS {
            return Some(EntityData::SpiderFlags(0));
        }
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Blaze
        && index == mc_bamboo_protocol::packet::play::BLAZE_FLAGS
    {
        return Some(EntityData::BlazeFlags(0));
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::EnderDragon && index == 16 {
        return Some(EntityData::DragonPhase(
            mc_bamboo_blocks::entity::mob::ender_dragon::HOVERING,
        ));
    }
    if kind == mc_bamboo_blocks::entity::mob::MobType::Ghast
        && index == mc_bamboo_protocol::packet::play::GHAST_IS_CHARGING
    {
        return Some(EntityData::GhastCharging(false));
    }
    // 女巫的 index 17 是 `DATA_USING_ITEM`（BOOLEAN），掠夺者的 index 17 是
    // `IS_CHARGING_CROSSBOW`（同为 BOOLEAN）。
    // Witch index 17 is `DATA_USING_ITEM` (BOOLEAN); pillager index 17 is
    // `IS_CHARGING_CROSSBOW` (also BOOLEAN).
    if matches!(kind, MobType::Witch | MobType::Pillager) && index == 17 {
        return Some(EntityData::WitchUsingItem(false));
    }
    Some(match (index, kind.uses_baby_metadata()) {
        (16, true) => EntityData::Baby(false),
        // 疣猪兽只有 16 号的幼年，17、18 是僵尸自己的。
        // A zoglin only has the baby flag at 16; 17 and 18 belong to zombies.
        (17, true) if kind.is_zombie() => EntityData::SpecialType(0),
        (18, true) if kind.is_zombie() => EntityData::DrownedConverting(false),
        _ => match index {
            0 => EntityData::SharedFlags(0),
            1 => EntityData::AirSupply(kind.max_air_supply()),
            2 => EntityData::NoCustomName,
            3 => EntityData::CustomNameVisible(false),
            4 => EntityData::Silent(false),
            5 => EntityData::NoGravity(false),
            6 => EntityData::Pose(mc_bamboo_protocol::packet::play::Pose::Standing),
            7 => EntityData::TicksFrozen(0),
            8 => EntityData::LivingFlags(0),
            9 => EntityData::Health(1.0),
            10 => EntityData::EffectParticles(Vec::new()),
            11 => EntityData::EffectAmbience(false),
            12 => EntityData::ArrowCount(0),
            13 => EntityData::StingerCount(0),
            14 => EntityData::SleepingPos(None),
            15 => EntityData::MobFlags(0),
            16 => EntityData::Baby(false),
            // `AgeableMob.AGE_LOCKED` 只在可长大的生物上；怪物的 17 号是别的东西。
            // `AgeableMob.AGE_LOCKED` exists on ageable mobs only; a monster's 17 is
            // something else.
            17 if kind.is_ageable() => EntityData::AgeLocked(false),
            entity_types::RABBIT_VARIANT if kind == MobType::Rabbit => EntityData::RabbitVariant(0),
            entity_types::FOX_TYPE if kind == MobType::Fox => EntityData::FoxType(0),
            entity_types::FOX_FLAGS if kind == MobType::Fox => EntityData::FoxFlags(0),
            entity_types::FOX_TRUSTED_0 | entity_types::FOX_TRUSTED_1 if kind == MobType::Fox => {
                EntityData::FoxTrusted(index, None)
            }
            18 if kind == MobType::Cow => EntityData::CowVariant(farm_variant::default_coat(kind)),
            19 if kind == MobType::Cow => {
                EntityData::CowSoundVariant(farm_variant::default_sound(kind))
            }
            _ => return None,
        },
    })
}

/// 牛的全部非默认元数据，按 index 升序。官方 `SynchedEntityData.getNonDefaultValues`
/// 就是这个顺序；index 0 的标志字节、血量、幼年、花色、叫声都在里面。
///
/// Every non-default metadata item of a cow, in ascending index order. This is
/// vanilla `SynchedEntityData.getNonDefaultValues`, including shared flags,
/// health, the baby flag, variant and sound variant.
/// 僵尸/尸壳的元数据。官方 `ClassTreeIdRegistry` 按类树导出：
/// 16 `ZombieBaby`(BOOL)、17 `SpecialType`(INT)、18 `DrownedConverting`(BOOL)，
/// 和牛的 `AgeableMob.Baby`(16) 不是同一个字段。
/// `LivingEntity.DATA_EFFECT_PARTICLES` / `DATA_EFFECT_AMBIENCE_ID`：可见效果的粒子列表和
/// 是否全是环境效果。只发有内容的项。
///
/// `LivingEntity.DATA_EFFECT_PARTICLES` / `DATA_EFFECT_AMBIENCE_ID`: the visible effects'
/// particles and whether they are all ambient. Only non-empty values are sent.
fn effect_data(mob: &mc_bamboo_blocks::entity::mob::MobPublic, out: &mut impl DataOut) {
    let particles = mob.status_effects.particles();
    if !particles.is_empty() {
        out.push(EntityData::EffectParticles(particles));
    }
    if mob.status_effects.all_ambient() {
        out.push(EntityData::EffectAmbience(true));
    }
}

/// `Creaking` 四项元数据中偏离官方缺省值的部分。
/// 潜影贝：`Mob` 那几项（和怪物一样的取法）再加贴面、开合、颜色三项。
///
/// The shulker: the `Mob` items (taken like a monster's) plus face, lid and colour.
fn shulker_non_default_data_into(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) {
    monster_non_default_data_into(mob, out);
    let state = &mob.shulker;
    if state.attach_face != mc_bamboo_core::Direction::Down {
        out.push(EntityData::ShulkerAttachFace(state.attach_face));
    }
    if state.peek != 0 {
        out.push(EntityData::ShulkerPeek(state.peek));
    }
    if state.color != mc_bamboo_blocks::entity::mob::shulker::NO_COLOR {
        out.push(EntityData::ShulkerColor(state.color));
    }
}

fn creaking_non_default_data_into(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) {
    let state = &mob.creaking;
    if !state.can_move {
        out.push(EntityData::CreakingCanMove(false));
    }
    if state.active {
        out.push(EntityData::CreakingActive(true));
    }
    if state.tearing_down {
        out.push(EntityData::CreakingTearingDown(true));
    }
    if state.home_pos.is_some() {
        out.push(EntityData::CreakingHomePos(state.home_pos));
    }
}

fn monster_non_default_data_into(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) {
    use mc_bamboo_protocol::packet::play::Pose;
    let mut flags = 0u8;
    if mob.on_fire {
        flags |= 1;
    }
    if mob.glowing {
        flags |= 1 << 6;
    }
    if mob.invisible {
        flags |= mc_bamboo_protocol::packet::play::ENTITY_FLAG_INVISIBLE;
    }
    // `Entity.FLAG_SWIMMING` = 1<<4。
    // `Entity.FLAG_SWIMMING` is 1<<4.
    if mob.swimming {
        flags |= 1 << 4;
    }
    if flags != 0 {
        out.push(EntityData::SharedFlags(flags));
    }
    if mob.dying {
        out.push(EntityData::Pose(Pose::Dying));
    }
    // `Entity.defineSynchedData` 的初始氧气是 `getMaxAirSupply()`：海豚 4800、美西螈 6000。
    // The initial air in `Entity.defineSynchedData` is `getMaxAirSupply()`: 4800 for
    // dolphins and 6000 for axolotls.
    if mob.air_supply != mob.mob_type.max_air_supply() {
        out.push(EntityData::AirSupply(mob.air_supply));
    }
    if let Some(name) = &mob.custom_name {
        out.push_name(name);
    }
    if mob.custom_name_visible {
        out.push(EntityData::CustomNameVisible(true));
    }
    if mob.silent {
        out.push(EntityData::Silent(true));
    }
    if mob.no_gravity {
        out.push(EntityData::NoGravity(true));
    }
    if mob.ticks_frozen != 0 {
        out.push(EntityData::TicksFrozen(mob.ticks_frozen));
    }
    out.push(EntityData::Health(mob.health));
    effect_data(mob, out);
    if mob.using_item_flags != 0 {
        out.push(EntityData::LivingFlags(mob.using_item_flags));
    }
    if mob.sleeping_pos.is_some() {
        out.push(EntityData::SleepingPos(mob.sleeping_pos));
    }
    let mut mob_flags = 0u8;
    if mob.no_ai {
        mob_flags |= 1;
    }
    if mob.left_handed {
        mob_flags |= 2;
    }
    if mob.aggressive {
        mob_flags |= 4;
    }
    if mob_flags != 0 {
        out.push(EntityData::MobFlags(mob_flags));
    }
    // `Warden.CLIENT_ANGER_LEVEL`：非缺省值发 INT（缺省 0 走 default_data_for_type）。
    // `Warden.CLIENT_ANGER_LEVEL`: send the INT when non-default (0 goes to defaults).
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Warden && mob.client_anger_level != 0
    {
        out.push(EntityData::ClientAngerLevel(mob.client_anger_level));
    }
    // `AbstractPiglin.DATA_IMMUNE_TO_ZOMBIFICATION`(16)，猪灵再加 `DATA_BABY_ID`(17)、
    // `DATA_IS_CHARGING_CROSSBOW`(18)、`DATA_IS_DANCING`(19)。
    // `AbstractPiglin.DATA_IMMUNE_TO_ZOMBIFICATION` (16), plus the piglin's
    // `DATA_BABY_ID` (17), `DATA_IS_CHARGING_CROSSBOW` (18) and `DATA_IS_DANCING` (19).
    if mc_bamboo_blocks::entity::mob::piglin::is_piglin(mob.mob_type) {
        let piglin = mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Piglin;
        for (index, value) in [
            (16, mob.piglin.immune_to_zombification),
            (17, piglin && mob.zombie_baby),
            (18, piglin && mob.pillager_charging),
            (19, piglin && mob.piglin.dancing),
        ] {
            if value {
                out.push(EntityData::PiglinFlag { index, value });
            }
        }
        return;
    }
    // 骷髅的 `DATA_STRAY_CONVERSION_ID` 和沼骸的 `DATA_SHEARED` 都是 index 16 的 BOOLEAN，
    // 和这里的 `Baby` 字节完全相同；变回假时走 `default_data_for_type` 的 16 号缺省。
    // `Skeleton.DATA_STRAY_CONVERSION_ID` and `Bogged.DATA_SHEARED` are index-16 booleans,
    // byte-identical to `Baby`; the reset goes through `default_data_for_type`.
    if mob.zombie_baby || mob.skeleton_flag {
        out.push(EntityData::Baby(true));
    }
    if mob.zombie_special_type != 0 {
        out.push(EntityData::SpecialType(mob.zombie_special_type));
    }
    if mob.drowned_converting {
        out.push(EntityData::DrownedConverting(true));
    }
    // `Pillager.IS_CHARGING_CROSSBOW` 也是 index 17 的 BOOLEAN，和女巫那一项字节相同。
    // `Pillager.IS_CHARGING_CROSSBOW` is an index-17 boolean too, byte-identical to the
    // witch's item.
    if mob.witch_using_item || mob.pillager_charging {
        out.push(EntityData::WitchUsingItem(true));
    }
    if let Some(carried) = mob.enderman_carried {
        out.push(EntityData::EndermanCarried(Some(carried.0 as i32)));
    }
    if mob.enderman_creepy {
        out.push(EntityData::EndermanCreepy(true));
    }
    if mob.enderman_stared_at {
        out.push(EntityData::EndermanStaredAt(true));
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::ZombieNautilus {
        if mob.nautilus_variant != 0 {
            out.push(EntityData::ZombieNautilusVariant(mob.nautilus_variant));
        }
        if mob.nautilus_dashing {
            out.push(EntityData::NautilusDash(true));
        }
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Creeper {
        // `Creeper.defineSynchedData`：膨胀方向缺省 -1，带电和点燃缺省 false。
        // `Creeper.defineSynchedData`: swell direction defaults to -1, the flags to false.
        if mob.creeper_swell_dir != -1 {
            out.push(EntityData::CreeperSwellDir(mob.creeper_swell_dir));
        }
        if mob.creeper_powered {
            out.push(EntityData::CreeperPowered(true));
        }
        if mob.creeper_ignited {
            out.push(EntityData::CreeperIgnited(true));
        }
    }
    if mob.mob_type.climbs_walls() && mob.spider_flags != 0 {
        // `Spider.DATA_FLAGS_ID`：缺省 0，攀爬位是第 0 位。
        // `Spider.DATA_FLAGS_ID`: default 0, bit 0 is climbing.
        out.push(EntityData::SpiderFlags(mob.spider_flags));
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Blaze && mob.blaze_flags != 0 {
        // `Blaze.DATA_FLAGS_ID`：缺省 0，蓄力位是第 0 位，客户端按它显示着火。
        // `Blaze.DATA_FLAGS_ID`: default 0; bit 0 is the charge the client renders as fire.
        out.push(EntityData::BlazeFlags(mob.blaze_flags));
    }
}

/// 狐狸自己的四项元数据，按 index 升序：品种 18、标志 19、两个信任格 20 和 21。
///
/// The four fox items in index order: variant, flags and two trusted slots.
fn fox_non_default_data(mob: &mc_bamboo_blocks::entity::mob::MobPublic) -> Vec<EntityData> {
    let mut out = Vec::new();
    if mob.fox_variant != 0 {
        out.push(EntityData::FoxType(mob.fox_variant));
    }
    if mob.fox_flags != 0 {
        out.push(EntityData::FoxFlags(mob.fox_flags));
    }
    for (index, trusted) in [entity_types::FOX_TRUSTED_0, entity_types::FOX_TRUSTED_1]
        .into_iter()
        .zip(mob.fox_trusted)
    {
        if trusted.is_some() {
            out.push(EntityData::FoxTrusted(index, trusted));
        }
    }
    out
}

/// 马科自己那几项的默认值：标志 0、花色 0、没箱子、力量 0。
///
/// Defaults of the equine items: no flags, variant 0, no chest, strength 0.
fn equine_default_data(
    index: u8,
    kind: mc_bamboo_blocks::entity::mob::MobType,
) -> Option<EntityData> {
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_data::entity_types::{HORSE_FLAGS, LLAMA_STRENGTH, LLAMA_VARIANT};
    Some(match index {
        HORSE_FLAGS => EntityData::HorseFlags(0),
        LLAMA_STRENGTH if matches!(kind, MobType::Llama | MobType::TraderLlama) => {
            EntityData::LlamaStrength(0)
        }
        LLAMA_VARIANT if matches!(kind, MobType::Llama | MobType::TraderLlama) => {
            EntityData::LlamaVariant(0)
        }
        19 if kind == MobType::Horse => EntityData::HorseVariant(0),
        19 if matches!(
            kind,
            MobType::Donkey | MobType::Mule | MobType::Llama | MobType::TraderLlama
        ) =>
        {
            EntityData::HorseChest(false)
        }
        _ => return None,
    })
}

/// 马科在 `AgeableMob` 之后的元数据，按 index 升序：`AbstractHorse` 的标志，
/// 然后马的花色，或者箱子马的箱子、羊驼的力量和毛色。
///
/// Equine metadata after `AgeableMob`, by ascending index: the `AbstractHorse`
/// flags, then the horse variant, or the chest, llama strength and variant.
fn equine_non_default_data(
    kind: mc_bamboo_blocks::entity::mob::MobType,
    equine: &mc_bamboo_blocks::entity::mob::equine::EquinePublic,
) -> Vec<EntityData> {
    use mc_bamboo_blocks::entity::mob::MobType;
    let mut out = Vec::new();
    if equine.flags != 0 {
        out.push(EntityData::HorseFlags(equine.flags));
    }
    if kind == MobType::Horse {
        if equine.variant != 0 {
            out.push(EntityData::HorseVariant(equine.variant));
        }
        return out;
    }
    if equine.chested {
        out.push(EntityData::HorseChest(true));
    }
    if matches!(kind, MobType::Llama | MobType::TraderLlama) {
        if equine.strength != 0 {
            out.push(EntityData::LlamaStrength(equine.strength));
        }
        if equine.variant != 0 {
            out.push(EntityData::LlamaVariant(equine.variant));
        }
    }
    out
}

/// 狼（含 `TamableAnimal`）各项元数据的默认值：标志 0、没有主人、不歪头、红项圈、
/// 没有仇恨、苍白狼、经典叫声。
///
/// Wolf defaults, including the two `TamableAnimal` items.
fn wolf_default_data(index: u8) -> Option<EntityData> {
    use mc_bamboo_blocks::entity::mob::wolf;
    Some(match index {
        entity_types::TAME_FLAGS => EntityData::TameFlags(0),
        entity_types::TAME_OWNER => EntityData::TameOwner(None),
        entity_types::WOLF_INTERESTED => EntityData::WolfInterested(false),
        entity_types::WOLF_COLLAR => EntityData::WolfCollar(WOLF_DEFAULT_COLLAR),
        entity_types::WOLF_ANGER_END_TIME => EntityData::WolfAngerEndTime(-1),
        entity_types::WOLF_VARIANT => EntityData::WolfVariant(wolf::default_variant()),
        entity_types::WOLF_SOUND_VARIANT => {
            EntityData::WolfSoundVariant(wolf::default_sound_variant())
        }
        _ => return None,
    })
}

/// `Wolf.DEFAULT_COLLAR_COLOR`：`DyeColor.RED` 的 ID。
const WOLF_DEFAULT_COLLAR: i32 = 14;

/// 狼的非默认元数据，按 index 升序（18 到 24）。
///
/// The non-default wolf items in index order (18 to 24).
fn wolf_non_default_data(mob: &mc_bamboo_blocks::entity::mob::MobPublic) -> Vec<EntityData> {
    use mc_bamboo_blocks::entity::mob::wolf;
    let mut out = Vec::new();
    if mob.tame_flags != 0 {
        out.push(EntityData::TameFlags(mob.tame_flags));
    }
    if mob.owner.is_some() {
        out.push(EntityData::TameOwner(mob.owner));
    }
    if mob.wolf_interested {
        out.push(EntityData::WolfInterested(true));
    }
    if mob.wolf_collar != WOLF_DEFAULT_COLLAR {
        out.push(EntityData::WolfCollar(mob.wolf_collar));
    }
    if mob.wolf_anger_end_time != -1 {
        out.push(EntityData::WolfAngerEndTime(mob.wolf_anger_end_time));
    }
    if mob.wolf_variant != wolf::default_variant() {
        out.push(EntityData::WolfVariant(mob.wolf_variant));
    }
    if mob.wolf_sound_variant != wolf::default_sound_variant() {
        out.push(EntityData::WolfSoundVariant(mob.wolf_sound_variant));
    }
    out
}

fn mob_non_default_data_into(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) {
    use mc_bamboo_protocol::packet::play::{
        ENTITY_FLAG_FALL_FLYING, ENTITY_FLAG_INVISIBLE, ENTITY_FLAG_SHIFT_KEY_DOWN,
        ENTITY_FLAG_SPRINTING,
    };
    let mut flags = 0u8;
    // `FLAG_ONFIRE` = 1<<0，`FLAG_GLOWING` = 1<<6。死亡时官方把 `Pose` 设成
    // `DYING`（元数据 index 6），不是 SharedFlags 的滑翔位。
    // `FLAG_ONFIRE` is 1<<0 and `FLAG_GLOWING` is 1<<6. On death vanilla sets
    // the `Pose` metadata (index 6) to `DYING`, not the shared-flags bit.
    if mob.on_fire {
        flags |= 1;
    }
    if mob.sprinting {
        flags |= ENTITY_FLAG_SPRINTING;
    }
    if mob.glowing {
        flags |= 1 << 6;
    }
    if mob.invisible {
        flags |= ENTITY_FLAG_INVISIBLE;
    }
    let _ = (ENTITY_FLAG_FALL_FLYING, ENTITY_FLAG_SHIFT_KEY_DOWN);
    if flags != 0 {
        out.push(EntityData::SharedFlags(flags));
    }
    if mob.dying {
        out.push(EntityData::Pose(
            mc_bamboo_protocol::packet::play::Pose::Dying,
        ));
    } else if let Some(mannequin) = &mob.mannequin {
        if mannequin.pose != mc_bamboo_protocol::packet::play::Pose::Standing {
            out.push(EntityData::Pose(mannequin.pose));
        }
    } else if mob.sleeping_pos.is_some() {
        out.push(EntityData::Pose(
            mc_bamboo_protocol::packet::play::Pose::Sleeping,
        ));
    } else if mob.goat.long_jumping {
        out.push(EntityData::Pose(
            mc_bamboo_protocol::packet::play::Pose::LongJumping,
        ));
    } else if mob.ocelot_crouching || mob.cat.crouching {
        out.push(EntityData::Pose(
            mc_bamboo_protocol::packet::play::Pose::Crouching,
        ));
    } else if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Frog {
        use mc_bamboo_blocks::entity::mob::frog::Pose as FrogPose;
        use mc_bamboo_protocol::packet::play::Pose;
        match mob.frog.pose {
            FrogPose::Standing => {}
            FrogPose::Croaking => out.push(EntityData::Pose(Pose::Croaking)),
            FrogPose::LongJumping => out.push(EntityData::Pose(Pose::LongJumping)),
            FrogPose::UsingTongue => out.push(EntityData::Pose(Pose::UsingTongue)),
        }
    }
    // `Entity.defineSynchedData` 的初始氧气是 `getMaxAirSupply()`：海豚 4800、美西螈 6000。
    // The initial air in `Entity.defineSynchedData` is `getMaxAirSupply()`: 4800 for
    // dolphins and 6000 for axolotls.
    if mob.air_supply != mob.mob_type.max_air_supply() {
        out.push(EntityData::AirSupply(mob.air_supply));
    }
    if let Some(name) = &mob.custom_name {
        out.push_name(name);
    }
    if mob.custom_name_visible {
        out.push(EntityData::CustomNameVisible(true));
    }
    if mob.silent {
        out.push(EntityData::Silent(true));
    }
    if mob.no_gravity {
        out.push(EntityData::NoGravity(true));
    }
    if mob.ticks_frozen != 0 {
        out.push(EntityData::TicksFrozen(mob.ticks_frozen));
    }
    // `LivingEntity` 的 `DATA_LIVING_ENTITY_FLAGS` 恒为 0，`DATA_HEALTH_ID` 默认 1。
    // The living flags are always 0 and health defaults to 1.
    out.push(EntityData::Health(mob.health));
    // `Guardian.DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET`：只在偏离默认时发。
    // `Guardian.DATA_ID_MOVING` / `DATA_ID_ATTACK_TARGET`: sent only when non-default.
    if mc_bamboo_blocks::entity::mob::guardian::is_guardian(mob.mob_type) {
        if mob.guardian_moving {
            out.push(EntityData::GuardianMoving(true));
        }
        if mob.guardian_attack_target != 0 {
            out.push(EntityData::GuardianAttackTarget(mob.guardian_attack_target));
        }
    }
    effect_data(mob, out);
    if mob.using_item_flags != 0 {
        out.push(EntityData::LivingFlags(mob.using_item_flags));
    }
    if mob.sleeping_pos.is_some() {
        out.push(EntityData::SleepingPos(mob.sleeping_pos));
    }
    // 盔甲架不是 `Mob`：索引 15 起是客户端标志和姿势，没有 Mob 层的三个标志。
    // An armour stand is not a `Mob`: index 15 onward holds its flags and poses.
    if let Some(mannequin) = &mob.mannequin {
        if mannequin.left_hand {
            out.push(EntityData::MainHand(
                mc_bamboo_protocol::packet::play::HumanoidArm::Left,
            ));
        }
        if mannequin.layers != 0 {
            out.push(EntityData::ModelCustomisation(mannequin.layers));
        }
        if mannequin.profile != mc_bamboo_protocol::components::value::ResolvableProfile::empty() {
            out.push(EntityData::MannequinProfile(Box::new(
                mannequin.profile.clone(),
            )));
        }
        if mannequin.immovable {
            out.push(EntityData::MannequinImmovable(true));
        }
        if mannequin.description.as_ref()
            != Some(mc_bamboo_blocks::entity::mob::mannequin::Mannequin::label())
        {
            out.push(EntityData::MannequinDescription(
                mannequin.description.clone(),
            ));
        }
    } else if mob.mob_type != mc_bamboo_blocks::entity::mob::MobType::ArmorStand {
        let mut mob_flags = 0u8;
        if mob.no_ai {
            mob_flags |= 1;
        }
        if mob.left_handed {
            mob_flags |= 2;
        }
        // `Mob.setAggressive` 也写这一位，官方对所有生物都同步（狼、狐狸用近战目标时置位）。
        // `Mob.setAggressive` writes this bit too, for every mob (set while a wolf or fox
        // melee goal runs).
        if mob.aggressive {
            mob_flags |= 4;
        }
        if mob_flags != 0 {
            out.push(EntityData::MobFlags(mob_flags));
        }
        if mob.baby {
            out.push(EntityData::Baby(true));
        }
        if mob.age_locked {
            out.push(EntityData::AgeLocked(true));
        }
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::EnderDragon
        && mob.dragon_phase != mc_bamboo_blocks::entity::mob::ender_dragon::HOVERING
    {
        // `EnderDragon.DATA_PHASE`：缺省 `HOVERING`，龙战生成的龙是 `HOLDING_PATTERN`。
        // `EnderDragon.DATA_PHASE`: `HOVERING` by default; the fight's dragon holds.
        out.push(EntityData::DragonPhase(mob.dragon_phase));
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::ArmorStand {
        use mc_bamboo_blocks::entity::mob::armor_stand as stand;
        let s = mob.armor_stand;
        if s.client_flags != 0 {
            out.push(EntityData::ArmorStandFlags(s.client_flags));
        }
        if s.head_pose != stand::DEFAULT_HEAD_POSE {
            out.push(EntityData::ArmorStandHeadPose([
                s.head_pose.x,
                s.head_pose.y,
                s.head_pose.z,
            ]));
        }
        if s.body_pose != stand::DEFAULT_BODY_POSE {
            out.push(EntityData::ArmorStandBodyPose([
                s.body_pose.x,
                s.body_pose.y,
                s.body_pose.z,
            ]));
        }
        if s.left_arm_pose != stand::DEFAULT_LEFT_ARM_POSE {
            out.push(EntityData::ArmorStandLeftArmPose([
                s.left_arm_pose.x,
                s.left_arm_pose.y,
                s.left_arm_pose.z,
            ]));
        }
        if s.right_arm_pose != stand::DEFAULT_RIGHT_ARM_POSE {
            out.push(EntityData::ArmorStandRightArmPose([
                s.right_arm_pose.x,
                s.right_arm_pose.y,
                s.right_arm_pose.z,
            ]));
        }
        if s.left_leg_pose != stand::DEFAULT_LEFT_LEG_POSE {
            out.push(EntityData::ArmorStandLeftLegPose([
                s.left_leg_pose.x,
                s.left_leg_pose.y,
                s.left_leg_pose.z,
            ]));
        }
        if s.right_leg_pose != stand::DEFAULT_RIGHT_LEG_POSE {
            out.push(EntityData::ArmorStandRightLegPose([
                s.right_leg_pose.x,
                s.right_leg_pose.y,
                s.right_leg_pose.z,
            ]));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Allay {
        // `Allay` 的 16 / 17 两项是布尔元数据，缺省假 / 真。
        if mob.allay_dancing {
            out.push(EntityData::AllayDancing(true));
        }
        if !mob.allay_can_duplicate {
            out.push(EntityData::AllayCanDuplicate(false));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Bee {
        if mob.bee_flags != 0 {
            out.push(EntityData::BeeFlags(mob.bee_flags));
        }
        if mob.bee_anger_end_time != -1 {
            out.push(EntityData::BeeAngerEndTime(mob.bee_anger_end_time));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Nautilus {
        if mob.nautilus_dashing {
            out.push(EntityData::NautilusDash(true));
        }
        out.push_all(wolf_non_default_data(mob));
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Wolf {
        // 狼的 18、19 是驯服标志和主人，不是牛的花色和叫声。
        // A wolf's 18 and 19 are the taming items, not the cow variants.
        out.push_all(wolf_non_default_data(mob));
        return;
    }
    if let Some(equine) = &mob.equine {
        out.push_all(equine_non_default_data(mob.mob_type, equine));
        return;
    }
    // 注册表默认的是 temperate / classic。
    // The registry defaults are temperate / classic.
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Rabbit && mob.rabbit_variant != 0 {
        out.push(EntityData::RabbitVariant(mob.rabbit_variant));
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Fox {
        out.push_all(fox_non_default_data(mob));
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Armadillo {
        // 犰狳只有 `ARMADILLO_STATE` 一项，缺省 `IDLE`（0）。
        // Armadillos only add `ARMADILLO_STATE`, `IDLE` (0) by default.
        if mob.armadillo_state != 0 {
            out.push(EntityData::ArmadilloState(mob.armadillo_state));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::CopperGolem {
        // 铜傀儡自有两项：氧化等级（缺省 UNAFFECTED=0）和交互动画状态（缺省 IDLE=0）。
        // A copper golem adds two: the oxidation stage (UNAFFECTED=0) and the interaction
        // state (IDLE=0).
        if mob.copper_golem_weather_state != 0 {
            out.push(EntityData::CopperGolemWeatherState(
                mob.copper_golem_weather_state,
            ));
        }
        if mob.copper_golem_state != 0 {
            out.push(EntityData::CopperGolemState(mob.copper_golem_state));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Frog {
        // 青蛙多两项：品种（缺省温带）和舌头目标（缺省空）。
        // Frogs add two: the variant (temperate by default) and the tongue target (empty
        // by default).
        if mob.frog.variant != mc_bamboo_blocks::entity::mob::frog::default_variant() {
            out.push(EntityData::FrogVariant(mob.frog.variant));
        }
        if mob.frog.tongue_target.is_some() {
            out.push(EntityData::FrogTongueTarget(mob.frog.tongue_target));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Sniffer {
        // 嗅探兽的 18、19 是状态和掉种子时刻，缺省 IDLING（0）和 0。
        // A sniffer's 18 and 19 are the state and the drop-seed tick, defaults IDLING (0)
        // and 0.
        let state = mob.sniffer_state.id();
        if state != 0 {
            out.push(EntityData::SnifferState(state));
        }
        if mob.sniffer_drop_seed_at_tick != 0 {
            out.push(EntityData::SnifferDropSeedAtTick(
                mob.sniffer_drop_seed_at_tick,
            ));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Tadpole {
        // 蝌蚪只有鱼的 `FROM_BUCKET`（从来不写）和自己的 `AGE_LOCKED`（上面已经放了）。
        // Tadpoles only have the fish `FROM_BUCKET` (never written) and their own
        // `AGE_LOCKED`, pushed above.
        return;
    }
    if matches!(
        mob.mob_type,
        mc_bamboo_blocks::entity::mob::MobType::IronGolem
            | mc_bamboo_blocks::entity::mob::MobType::SnowGolem
    ) {
        let default = if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::SnowGolem {
            16
        } else {
            0
        };
        if mob.golem_flags != default {
            out.push(EntityData::GolemFlags(mob.golem_flags));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Hoglin {
        // 疣猪兽的 18 是免疫僵尸化，缺省假。
        // A hoglin's 18 is the zombification immunity, false by default.
        if mob.hoglin_immune_to_zombification {
            out.push(EntityData::HoglinImmuneToZombification(true));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Goat {
        // 山羊的 18、19、20 是尖叫和两只角，缺省假、真、真。
        // A goat's 18, 19 and 20 are screaming and the two horns: false, true, true.
        if mob.goat.screaming {
            out.push(EntityData::GoatScreaming(true));
        }
        if !mob.goat.left_horn {
            out.push(EntityData::GoatLeftHorn(false));
        }
        if !mob.goat.right_horn {
            out.push(EntityData::GoatRightHorn(false));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::ZombieVillager {
        if mob.zombie_villager_converting {
            out.push(EntityData::ZombieVillagerConverting(true));
        }
        // 官方初始值每个实例随机（`initializeZombieVillagerData`），客户端新建的僵尸村民
        // 职业也随机，不发这一项客户端就会显示别的职业，所以总发。
        // The official initial value is random per instance
        // (`initializeZombieVillagerData`), and so is the client's fresh zombie villager;
        // leaving the item out would show some other profession, so it is always sent.
        out.push(EntityData::ZombieVillagerData {
            kind: mob.villager_kind,
            profession: mob.villager_profession,
            level: mob.villager_level,
        });
        if mob.villager_finalized {
            out.push(EntityData::ZombieVillagerDataFinalized(true));
        }
        return;
    }
    if matches!(
        mob.mob_type,
        mc_bamboo_blocks::entity::mob::MobType::Villager
            | mc_bamboo_blocks::entity::mob::MobType::WanderingTrader
    ) {
        use mc_bamboo_data::villager;
        // 按 index 升序：18 不高兴计数、19 `VillagerData`、20 finalized（仅村民）。
        // Ascending indices: 18 unhappy, 19 `VillagerData`, 20 finalized (villagers only).
        if mob.villager_unhappy != 0 {
            out.push(EntityData::VillagerUnhappy(mob.villager_unhappy));
        }
        if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::WanderingTrader {
            return;
        }
        let default_kind = villager::type_id(villager::DEFAULT_TYPE).unwrap_or(0);
        let default_profession = villager::profession_id(villager::NONE_PROFESSION).unwrap_or(0);
        if mob.villager_kind != default_kind
            || mob.villager_profession != default_profession
            || mob.villager_level != villager::MIN_VILLAGER_LEVEL
        {
            out.push(EntityData::VillagerData {
                kind: mob.villager_kind,
                profession: mob.villager_profession,
                level: mob.villager_level,
            });
        }
        if mob.villager_finalized {
            out.push(EntityData::VillagerDataFinalized(true));
        }
        return;
    }
    if fish_non_default_data(mob, out) {
        return;
    }
    if farm_non_default_data(mob, out) {
        return;
    }
    if water_mob_non_default_data(mob, out) {
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Ghast {
        // `Ghast` 不是 `AgeableMob`：`Mob` 之后只有 16 号的 `DATA_IS_CHARGING`。
        // `Ghast` is no `AgeableMob`: after `Mob` there is only 16, `DATA_IS_CHARGING`.
        if mob.ghast_charging {
            out.push(EntityData::GhastCharging(true));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::HappyGhast {
        // `HappyGhast` 的 18、19 是两项 BOOLEAN，不是牛的花色和叫声。
        // A happy ghast's 18 and 19 are two BOOLEANs, not cow variants.
        if mob.happy_ghast_is_leash_holder {
            out.push(EntityData::HappyGhastLeashHolder(true));
        }
        if mob.happy_ghast_stays_still {
            out.push(EntityData::HappyGhastStaysStill(true));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Strider {
        // `Strider` 的 18、19 是 `DATA_BOOST_TIME` 和 `DATA_SUFFOCATING`，不是牛的花色和叫声。
        // A strider's 18 and 19 are `DATA_BOOST_TIME` and `DATA_SUFFOCATING`, not cow variants.
        if mob.pig_boost_time != 0 {
            out.push(EntityData::StriderBoostTime(mob.pig_boost_time));
        }
        if mob.strider_suffocating {
            out.push(EntityData::StriderSuffocating(true));
        }
        return;
    }
    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Pig {
        let kind = mob.mob_type;
        if mob.variant != farm_variant::default_coat(kind) {
            out.push(EntityData::PigVariant(mob.variant));
        }
        if mob.pig_sound_variant != farm_variant::default_sound(kind) {
            out.push(EntityData::PigSoundVariant(mob.pig_sound_variant));
        }
        if mob.pig_boost_time != 0 {
            out.push(EntityData::PigBoostTime(mob.pig_boost_time));
        }
    } else if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Cow {
        let kind = mob.mob_type;
        if mob.variant != farm_variant::default_coat(kind) {
            out.push(EntityData::CowVariant(mob.variant));
        }
        if mob.sound_variant != farm_variant::default_sound(kind) {
            out.push(EntityData::CowSoundVariant(mob.sound_variant));
        }
    }
}

/// 测试用：建表的版本。 / For tests: the list-building version.
#[cfg(test)]
fn mob_non_default_data(mob: &mc_bamboo_blocks::entity::mob::MobPublic) -> Vec<EntityData> {
    let mut out = Vec::new();
    mob_non_default_data_into(mob, &mut out);
    out
}

/// 玩家音源的音效包（挤奶、染色、剪毛）。
///
/// A player-category sound packet (milking, dyeing, shearing).
fn player_sound(sound: &str, position: mc_bamboo_core::Vec3, seed: i64) -> EventPacket {
    EventPacket::Sound(mc_bamboo_protocol::packet::play::Sound {
        sound: i32::from(mc_bamboo_data::sounds::sound_event(sound)),
        inline: None,
        source: mc_bamboo_data::sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume: 1.0,
        pitch: 1.0,
        seed,
    })
}

/// 羊和鸡的默认实体数据：羊毛 0，鸡 temperate / classic。
///
/// Sheep and chicken defaults: wool 0, chicken temperate / classic.
fn farm_default_data(
    index: u8,
    kind: mc_bamboo_blocks::entity::mob::MobType,
) -> Option<EntityData> {
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_data::entity_types as facts;
    match (kind, index) {
        (MobType::Sheep, facts::SHEEP_WOOL) => Some(EntityData::SheepWool(0)),
        (MobType::Slime | MobType::MagmaCube, facts::CUBE_MOB_SIZE) => {
            Some(EntityData::CubeMobSize(1))
        }
        // `AbstractCubeMob.ID_SIZE` 也是硫磺方块怪的 index 18，默认是 1。
        (MobType::SulfurCube, facts::CUBE_MOB_SIZE) => Some(EntityData::CubeMobSize(1)),
        (MobType::SulfurCube, facts::SULFUR_CUBE_MAX_FUSE) => {
            Some(EntityData::SulfurCubeMaxFuse(-1))
        }
        (MobType::SulfurCube, facts::SULFUR_CUBE_FROM_BUCKET) => {
            Some(EntityData::SulfurCubeFromBucket(false))
        }
        (MobType::Mooshroom, facts::MOOSHROOM_TYPE) => Some(EntityData::MooshroomType(0)),
        (MobType::PolarBear, facts::POLAR_BEAR_STANDING) => {
            Some(EntityData::PolarBearStanding(false))
        }
        (MobType::Panda, facts::PANDA_UNHAPPY) => Some(EntityData::PandaUnhappy(0)),
        (MobType::Panda, facts::PANDA_SNEEZE) => Some(EntityData::PandaSneeze(0)),
        (MobType::Panda, facts::PANDA_EAT) => Some(EntityData::PandaEat(0)),
        (MobType::Panda, facts::PANDA_MAIN_GENE) => Some(EntityData::PandaMainGene(0)),
        (MobType::Panda, facts::PANDA_HIDDEN_GENE) => Some(EntityData::PandaHiddenGene(0)),
        (MobType::Panda, facts::PANDA_FLAGS) => Some(EntityData::PandaFlags(0)),
        (MobType::Ocelot, facts::OCELOT_TRUSTING) => Some(EntityData::OcelotTrusting(false)),
        (MobType::IronGolem, facts::IRON_GOLEM_FLAGS) => Some(EntityData::GolemFlags(0)),
        (MobType::SnowGolem, facts::SNOW_GOLEM_PUMPKIN) => Some(EntityData::GolemFlags(16)),
        (MobType::Cat, facts::TAME_FLAGS) => Some(EntityData::TameFlags(0)),
        (MobType::Cat, facts::TAME_OWNER) => Some(EntityData::TameOwner(None)),
        (MobType::Cat, facts::CAT_VARIANT) => Some(EntityData::CatVariant(
            mc_bamboo_blocks::entity::mob::cat::default_variant(),
        )),
        (MobType::Cat, facts::CAT_IS_LYING) => Some(EntityData::CatIsLying(false)),
        (MobType::Cat, facts::CAT_RELAX_STATE_ONE) => Some(EntityData::CatRelaxStateOne(false)),
        (MobType::Cat, facts::CAT_COLLAR) => Some(EntityData::CatCollar(
            mc_bamboo_blocks::entity::mob::cat::DEFAULT_COLLAR,
        )),
        (MobType::Cat, facts::CAT_SOUND_VARIANT) => Some(EntityData::CatSoundVariant(
            mc_bamboo_blocks::entity::mob::cat::default_sound_variant(),
        )),
        (MobType::Parrot, facts::PARROT_VARIANT) => Some(EntityData::ParrotVariant(
            mc_bamboo_blocks::entity::mob::parrot::DEFAULT_VARIANT,
        )),
        (MobType::GlowSquid, facts::GLOW_SQUID_DARK_TICKS) => {
            Some(EntityData::GlowSquidDarkTicks(0))
        }
        (MobType::Bat, facts::BAT_FLAGS) => Some(EntityData::BatFlags(0)),
        (MobType::Phantom, facts::PHANTOM_SIZE) => Some(EntityData::PhantomSize(0)),
        (MobType::Chicken, facts::CHICKEN_VARIANT) => Some(EntityData::ChickenVariant(
            farm_variant::default_coat(MobType::Chicken),
        )),
        (MobType::Chicken, facts::CHICKEN_SOUND_VARIANT) => Some(EntityData::ChickenSoundVariant(
            farm_variant::default_sound(MobType::Chicken),
        )),
        _ => None,
    }
}

/// 鱼的默认实体数据：不在桶里、鲑鱼 medium、热带鱼 KOB 白/白、河豚不鼓。
///
/// Fish defaults: not from a bucket, salmon medium, tropical KOB white/white,
/// pufferfish deflated.
fn fish_default_data(
    index: u8,
    kind: mc_bamboo_blocks::entity::mob::MobType,
) -> Option<EntityData> {
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_data::entity_types as facts;
    match (kind, index) {
        (
            MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish,
            facts::FISH_FROM_BUCKET,
        ) => Some(EntityData::FishFromBucket(false)),
        (MobType::Salmon, facts::SALMON_VARIANT) => Some(EntityData::SalmonVariant(1)),
        (MobType::TropicalFish, facts::TROPICAL_FISH_VARIANT) => {
            Some(EntityData::TropicalFishVariant(0))
        }
        (MobType::Pufferfish, facts::PUFFERFISH_PUFF_STATE) => {
            Some(EntityData::PufferfishPuffState(0))
        }
        _ => None,
    }
}

/// 海豚 / 美西螈偏离默认值的实体数据；不是这两种时返回假。
///
/// Dolphin / axolotl data that differs from the defaults; false for other kinds.
fn water_mob_non_default_data(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) -> bool {
    use mc_bamboo_blocks::entity::mob::MobType;
    match mob.mob_type {
        MobType::Dolphin => {
            if mob.dolphin_got_fish {
                out.push(EntityData::DolphinGotFish(true));
            }
            // `MOISTNESS_LEVEL` 的默认 2400；只有偏离时才发。
            // `MOISTNESS_LEVEL` defaults to 2400; only a deviation is sent.
            if mob.dolphin_moistness != 2400 {
                out.push(EntityData::DolphinMoistness(mob.dolphin_moistness));
            }
            true
        }
        MobType::Axolotl => {
            // `DATA_VARIANT` 默认 0（lucy）。
            // `DATA_VARIANT` defaults to 0 (lucy).
            if mob.axolotl_variant != 0 {
                out.push(EntityData::AxolotlVariant(mob.axolotl_variant));
            }
            if mob.axolotl_playing_dead {
                out.push(EntityData::AxolotlPlayingDead(true));
            }
            if mob.axolotl_from_bucket {
                out.push(EntityData::AxolotlFromBucket(true));
            }
            true
        }
        _ => false,
    }
}

/// 鱼偏离默认的实体数据。
///
/// Fish data that differs from the defaults.
fn fish_non_default_data(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) -> bool {
    use mc_bamboo_blocks::entity::mob::MobType;
    if !matches!(
        mob.mob_type,
        MobType::Cod | MobType::Salmon | MobType::TropicalFish | MobType::Pufferfish
    ) {
        return false;
    }
    if mob.fish_from_bucket {
        out.push(EntityData::FishFromBucket(true));
    }
    match mob.mob_type {
        MobType::Salmon if mob.fish_variant != 1 => {
            out.push(EntityData::SalmonVariant(mob.fish_variant));
        }
        MobType::TropicalFish if mob.fish_variant != 0 => {
            out.push(EntityData::TropicalFishVariant(mob.fish_variant));
        }
        MobType::Pufferfish if mob.puff_state != 0 => {
            out.push(EntityData::PufferfishPuffState(mob.puff_state));
        }
        _ => {}
    }
    true
}

/// 羊和鸡偏离默认的实体数据；不是这两种时返回假。
///
/// Sheep and chicken data that differs from the defaults; false for other kinds.
fn farm_non_default_data(
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
    out: &mut impl DataOut,
) -> bool {
    use mc_bamboo_blocks::entity::mob::MobType;
    match mob.mob_type {
        MobType::Sheep => {
            if mob.wool != 0 {
                out.push(EntityData::SheepWool(mob.wool));
            }
            true
        }
        // `AbstractCubeMob.ID_SIZE` 缺省是 1。
        // `AbstractCubeMob.ID_SIZE` defaults to 1.
        MobType::Slime | MobType::MagmaCube => {
            if mob.cube_size != 1 {
                out.push(EntityData::CubeMobSize(mob.cube_size));
            }
            true
        }
        // 硫磺方块怪：`ID_SIZE`、`MAX_FUSE`、`FROM_BUCKET` 三项元数据。
        MobType::SulfurCube => {
            if mob.cube_size != 1 {
                out.push(EntityData::CubeMobSize(mob.cube_size));
            }
            if mob.sulfur_cube_max_fuse != -1 {
                out.push(EntityData::SulfurCubeMaxFuse(mob.sulfur_cube_max_fuse));
            }
            if mob.sulfur_cube_from_bucket {
                out.push(EntityData::SulfurCubeFromBucket(true));
            }
            true
        }
        MobType::Mooshroom => {
            if mob.mooshroom_brown {
                out.push(EntityData::MooshroomType(1));
            }
            true
        }
        MobType::PolarBear => {
            if mob.polar_bear_standing {
                out.push(EntityData::PolarBearStanding(true));
            }
            true
        }
        MobType::Panda => {
            let panda = &mob.panda;
            if panda.unhappy_counter != 0 {
                out.push(EntityData::PandaUnhappy(panda.unhappy_counter));
            }
            if panda.sneeze_counter != 0 {
                out.push(EntityData::PandaSneeze(panda.sneeze_counter));
            }
            if panda.eat_counter != 0 {
                out.push(EntityData::PandaEat(panda.eat_counter));
            }
            if panda.main_gene != 0 {
                out.push(EntityData::PandaMainGene(panda.main_gene));
            }
            if panda.hidden_gene != 0 {
                out.push(EntityData::PandaHiddenGene(panda.hidden_gene));
            }
            if panda.flags != 0 {
                out.push(EntityData::PandaFlags(panda.flags));
            }
            true
        }
        MobType::Ocelot => {
            if mob.ocelot_trusting {
                out.push(EntityData::OcelotTrusting(true));
            }
            true
        }
        MobType::Cat => {
            use mc_bamboo_blocks::entity::mob::cat;
            if mob.tame_flags != 0 {
                out.push(EntityData::TameFlags(mob.tame_flags));
            }
            if mob.owner.is_some() {
                out.push(EntityData::TameOwner(mob.owner));
            }
            if mob.cat.variant != cat::default_variant() {
                out.push(EntityData::CatVariant(mob.cat.variant));
            }
            if mob.cat.lying {
                out.push(EntityData::CatIsLying(true));
            }
            if mob.cat.relax_state_one {
                out.push(EntityData::CatRelaxStateOne(true));
            }
            if mob.cat.collar != cat::DEFAULT_COLLAR {
                out.push(EntityData::CatCollar(mob.cat.collar));
            }
            if mob.cat.sound_variant != cat::default_sound_variant() {
                out.push(EntityData::CatSoundVariant(mob.cat.sound_variant));
            }
            true
        }
        MobType::Parrot => {
            use mc_bamboo_blocks::entity::mob::parrot;
            if mob.tame_flags != 0 {
                out.push(EntityData::TameFlags(mob.tame_flags));
            }
            if mob.owner.is_some() {
                out.push(EntityData::TameOwner(mob.owner));
            }
            if mob.parrot.variant != parrot::DEFAULT_VARIANT {
                out.push(EntityData::ParrotVariant(mob.parrot.variant));
            }
            true
        }
        MobType::Nautilus => {
            if mob.tame_flags != 0 {
                out.push(EntityData::TameFlags(mob.tame_flags));
            }
            if mob.owner.is_some() {
                out.push(EntityData::TameOwner(mob.owner));
            }
            if mob.nautilus_dashing {
                out.push(EntityData::NautilusDash(true));
            }
            true
        }
        MobType::Chicken => {
            if mob.variant != farm_variant::default_coat(MobType::Chicken) {
                out.push(EntityData::ChickenVariant(mob.variant));
            }
            if mob.chicken_sound_variant != farm_variant::default_sound(MobType::Chicken) {
                out.push(EntityData::ChickenSoundVariant(mob.chicken_sound_variant));
            }
            true
        }
        // 鱿鱼没有花色；发光鱿鱼多一项变暗计时。
        // Squid have no variant; glow squid add the dark countdown.
        MobType::Squid | MobType::GlowSquid => {
            if mob.dark_ticks != 0 {
                out.push(EntityData::GlowSquidDarkTicks(mob.dark_ticks));
            }
            true
        }
        // 蝙蝠只多一项标志字节，缺省 0（飞行）。
        // Bats add one flag byte, 0 (flying) by default.
        MobType::Bat => {
            if mob.bat_flags != 0 {
                out.push(EntityData::BatFlags(mob.bat_flags));
            }
            true
        }
        // 幻翼只多一项大小，缺省 0。
        // Phantoms add one size item, 0 by default.
        MobType::Phantom => {
            if mob.phantom_size != 0 {
                out.push(EntityData::PhantomSize(mob.phantom_size));
            }
            true
        }
        MobType::Turtle => {
            if mob.turtle_has_egg {
                out.push(EntityData::TurtleHasEgg(true));
            }
            if mob.turtle_laying_egg {
                out.push(EntityData::TurtleLayingEgg(true));
            }
            true
        }
        _ => false,
    }
}

/// 这个粒子的参数是不是 `BlockParticleOption`（只跟一个方块状态 ID）。26.3 的
/// `ParticleTypes` 里只有这五个：`block`、`block_marker`、`falling_dust`、
/// `dust_pillar`、`block_crumble`；别的带参数粒子都是 `ItemParticleOption`。
///
/// Whether this particle's argument is a `BlockParticleOption` (a lone block-state id).
/// 26.3's `ParticleTypes` has exactly five: `block`, `block_marker`, `falling_dust`,
/// `dust_pillar` and `block_crumble`; every other argument-carrying particle here is an
/// `ItemParticleOption`.
const fn particle_carries_block_state(particle: i32) -> bool {
    use mc_bamboo_data::registries::particle_type;
    matches!(
        particle,
        particle_type::BLOCK
            | particle_type::BLOCK_MARKER
            | particle_type::FALLING_DUST
            | particle_type::DUST_PILLAR
            | particle_type::BLOCK_CRUMBLE
    )
}

/// 把这一刻的生物事件换成「包 ID + 包体」字节，按事件发生顺序。
/// 游戏路径直接把结果交给 `Links`，逐刻对拍也调这个函数，不另写一份。
/// 音效的种子由 `sound_seed` 回调给出（游戏里是 `Region.sound_seed_generator`）。
///
/// Turn this tick's mob events into "id + body" bytes in event order. The live
/// path hands these straight to `Links`; the tick oracle calls the same function.
/// `sound_seed` supplies the seed (the region's generator in the live game).
pub fn event_packets(
    events: &[(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>)],
    mut sound_seed: impl FnMut() -> i64,
) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (id, mob_events) in events {
        for event in mob_events {
            out.extend(event_packet(*id, event, &mut sound_seed).body());
        }
    }
    out
}

/// 一次生物事件的包；种类决定发给谁。
///
/// One mob event's packet; its kind decides who receives it.
enum EventPacket {
    /// `broadcastEntityEvent` / `broadcastDamageEvent`：官方
    /// `ServerChunkCache.sendToTrackingPlayersAndSelf`，发给正在跟踪这个实体的玩家。
    ///
    /// Sent to the players tracking the entity (vanilla
    /// `sendToTrackingPlayersAndSelf`).
    Tracking(Vec<u8>),
    /// `playSeededSound`：官方 `PlayerList.broadcast`，发给音效范围内的玩家。
    ///
    /// Sent to the players within the sound's range (vanilla `PlayerList.broadcast`).
    Sound(mc_bamboo_protocol::packet::play::Sound),
    /// 同上，内联音效带着自己的固定范围。 / As above; an inline sound with its fixed range.
    InlineSound(mc_bamboo_protocol::packet::play::Sound, Option<f32>),
    EntitySound(mc_bamboo_blocks::level::EntitySound, i64),
    /// `ServerLevel.sendParticles`：发给所在方块中心离粒子不到 32 格的玩家。
    ///
    /// `ServerLevel.sendParticles`: sent to the players whose block centre is within 32
    /// blocks of the particle.
    Particles {
        body: Vec<u8>,
        position: mc_bamboo_core::Vec3,
    },
    /// 没有包（`set_equipment` 至少要一个槽）。
    Nothing,
}

impl EventPacket {
    fn body(&self) -> Option<Vec<u8>> {
        match self {
            Self::Tracking(body) => Some(body.clone()),
            Self::Sound(sound) => Some(packet_body(sound)),
            Self::InlineSound(sound, range) => Some(packet_body(&sound.at_range(*range))),
            Self::EntitySound(event, seed) => Some(packet_body(
                &crate::interaction::entity_sound_packet(*event, *seed),
            )),
            Self::Particles { body, .. } => Some(body.clone()),
            Self::Nothing => None,
        }
    }
}

/// 一次生物事件的包。音效的种子由 `sound_seed` 当场取一个。
///
/// One mob event's packet; a sound takes its seed from `sound_seed` on the spot.
fn event_packet(
    id: i32,
    event: &mc_bamboo_blocks::entity::mob::MobEvent,
    sound_seed: &mut impl FnMut() -> i64,
) -> EventPacket {
    use mc_bamboo_blocks::entity::mob::MobEvent;
    use mc_bamboo_protocol::packet::play::{DamageEvent, EntityEvent, Sound};

    match event {
        MobEvent::Death => EventPacket::Tracking(packet_body(&EntityEvent {
            entity_id: id,
            event: 3,
        })),
        MobEvent::Poof => EventPacket::Tracking(packet_body(&EntityEvent {
            entity_id: id,
            event: 60,
        })),
        MobEvent::Hearts => EventPacket::Tracking(packet_body(&EntityEvent {
            entity_id: id,
            event: 18,
        })),
        // 驯服事件不是网络包；在 `send_mob_events` 里按 UUID 触发进度。
        MobEvent::OwnerDeathMessage(_)
        | MobEvent::Tamed { .. }
        | MobEvent::CuredZombieVillager { .. }
        | MobEvent::MerchantOffersChanged { .. } => EventPacket::Nothing,
        MobEvent::Swing {
            hand,
            animation,
            duration,
        } => EventPacket::Tracking(packet_body(
            &mc_bamboo_protocol::packet::play::SwingAnimation {
                entity_id: id,
                hand: *hand,
                animation: *animation,
                duration: *duration,
            },
        )),
        MobEvent::EntityEvent { event } => EventPacket::Tracking(packet_body(&EntityEvent {
            entity_id: id,
            event: *event,
        })),
        MobEvent::Equipment(changes) => {
            let slots: Vec<_> = changes.iter().map(|(slot, stack)| (*slot, stack)).collect();
            match mc_bamboo_protocol::packet::play::SetEquipment::new(id, &slots) {
                Some(packet) => EventPacket::Tracking(packet_body(&packet)),
                None => EventPacket::Nothing,
            }
        }
        MobEvent::LeashLink { holder } => EventPacket::Tracking(packet_body(
            &mc_bamboo_protocol::packet::play::SetEntityLink {
                source_id: id,
                dest_id: holder.unwrap_or(0),
            },
        )),
        MobEvent::EntitySound(event) => EventPacket::EntitySound(*event, sound_seed()),
        MobEvent::MilkSound { position } => {
            player_sound("minecraft:entity.cow.milk", *position, sound_seed())
        }
        MobEvent::PlayerSound { sound, position } => player_sound(sound, *position, sound_seed()),
        MobEvent::PlayerSoundAt {
            sound,
            position,
            volume,
        } => {
            let mut packet = player_sound(sound, *position, sound_seed());
            if let EventPacket::Sound(sound) = &mut packet {
                sound.volume = *volume;
            }
            packet
        }
        MobEvent::Particles {
            particle,
            item,
            position,
            offset,
            speed,
            count,
        } => {
            // 简单粒子只有类型 ID。`ItemParticleOption` 再按
            // `ItemStackTemplate.STREAM_CODEC` 追加物品 ID、数量 1、空组件补丁；
            // `BlockParticleOption` 只追加一个方块状态 ID。
            // A simple particle carries just the type id. `ItemParticleOption`
            // appends the item id, count 1 and an empty patch; `BlockParticleOption`
            // appends only a block-state id.
            let mut options = Vec::new();
            mc_bamboo_protocol::codec::write_varint(&mut options, *particle);
            if let Some(argument) = *item {
                mc_bamboo_protocol::codec::write_varint(&mut options, argument);
                if !particle_carries_block_state(*particle) {
                    mc_bamboo_protocol::codec::write_varint(&mut options, 1);
                    mc_bamboo_protocol::codec::write_varint(&mut options, 0);
                    mc_bamboo_protocol::codec::write_varint(&mut options, 0);
                }
            }
            EventPacket::Particles {
                body: packet_body(&mc_bamboo_protocol::packet::play::LevelParticles {
                    options: &options,
                    override_limiter: false,
                    always_show: false,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: offset.x as f32,
                    y_dist: offset.y as f32,
                    z_dist: offset.z as f32,
                    max_speed: [*speed; 3],
                    count: *count,
                    randomization: mc_bamboo_protocol::packet::play::Randomization::Default,
                }),
                position: *position,
            }
        }
        MobEvent::AlternativeParticles {
            particle,
            spell,
            position,
            offset,
            speed,
            count,
        } => {
            // `SpellParticleOption.STREAM_CODEC`：颜色 `INT`、强度 `FLOAT`。
            // `SpellParticleOption.STREAM_CODEC`: colour `INT`, power `FLOAT`.
            let mut options = Vec::new();
            mc_bamboo_protocol::codec::write_varint(&mut options, *particle);
            if let Some((color, power)) = *spell {
                options.extend_from_slice(&color.to_be_bytes());
                options.extend_from_slice(&power.to_be_bytes());
            }
            EventPacket::Particles {
                body: packet_body(&mc_bamboo_protocol::packet::play::LevelParticles {
                    options: &options,
                    override_limiter: false,
                    always_show: false,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    x_dist: offset.x as f32,
                    y_dist: offset.y as f32,
                    z_dist: offset.z as f32,
                    max_speed: *speed,
                    count: *count,
                    randomization:
                        mc_bamboo_protocol::packet::play::Randomization::AlternativeWithSpeed,
                }),
                position: *position,
            }
        }
        MobEvent::Snowflake(flake) => EventPacket::Particles {
            body: snowflake_body(flake),
            position: flake.position,
        },
        MobEvent::Damage {
            kind,
            attacker,
            direct,
        } => {
            let damage_type = kind.registry_id().unwrap_or(0);
            EventPacket::Tracking(packet_body(&DamageEvent {
                entity_id: id,
                damage_type,
                source_cause: *attacker,
                source_direct: direct.or(*attacker),
                position: None,
            }))
        }
        MobEvent::Sound {
            sound,
            volume,
            pitch,
            position,
            hostile,
            seed,
        } => EventPacket::Sound(Sound {
            sound: i32::from(mc_bamboo_data::sounds::sound_event(sound)),
            inline: None,
            source: if *hostile {
                mc_bamboo_data::sounds::HOSTILE
            } else {
                mc_bamboo_data::sounds::NEUTRAL
            },
            x: position.x,
            y: position.y,
            z: position.z,
            volume: *volume,
            pitch: *pitch,
            seed: seed.unwrap_or_else(sound_seed),
        }),
        MobEvent::InlineSound {
            location,
            fixed_range,
            volume,
            pitch,
            position,
            hostile,
        } => EventPacket::InlineSound(
            Sound {
                sound: 0,
                inline: Some(location.clone()),
                source: if *hostile {
                    mc_bamboo_data::sounds::HOSTILE
                } else {
                    mc_bamboo_data::sounds::NEUTRAL
                },
                x: position.x,
                y: position.y,
                z: position.z,
                volume: *volume,
                pitch: *pitch,
                seed: sound_seed(),
            },
            *fixed_range,
        ),
    }
}

/// 把这一刻的生物事件按官方的收件人发出去：实体事件和伤害事件给正在跟踪这个实体的
/// 玩家（跟踪关系是上一刻同步阶段定的，和官方实体 tick 时的 `seenBy` 一样），音效给
/// 范围内的玩家（`interaction::send_sound`，和方块音效同一条路）。事件按发生顺序，
/// 每名玩家收到的先后不变。以前发给岛上的全体玩家：远处的人也收得到，多岛时收件人
/// 还和岛的划分有关。
///
/// Send this tick's mob events to vanilla's recipients: entity and damage
/// events to the players tracking the entity (pairings from last tick's sync,
/// like vanilla's `seenBy` during entity ticks), sounds to the players in range
/// (`interaction::send_sound`, the block-sound path). Events keep their order.
/// They used to reach every player on the island, so distant players got them
/// and, with several islands, the recipients depended on the partition.
pub(crate) fn send_mob_events(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut Region,
    events: &[(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>)],
) {
    for (id, mob_events) in events {
        for event in mob_events {
            if let mc_bamboo_blocks::entity::mob::MobEvent::OwnerDeathMessage(death) = event {
                if region
                    .global
                    .rules
                    .bool(mc_bamboo_data::gamerules::SHOW_DEATH_MESSAGES)
                {
                    let content = crate::player_death::owned_death_message(region, death);
                    if let Some((&owner, _)) = region
                        .players
                        .iter()
                        .find(|(_, player)| player.uuid.as_bytes() == &death.owner)
                    {
                        crate::chat::send_system_message(region, owner, &content, false);
                    } else {
                        port.submit(
                            region,
                            crate::global_port::GlobalEffect::OwnerDeathMessage {
                                owner: uuid::Uuid::from_bytes(death.owner),
                                content,
                            },
                        );
                    }
                }
                continue;
            }
            if let mc_bamboo_blocks::entity::mob::MobEvent::CuredZombieVillager { player } = event {
                let players: Vec<crate::inbound::PlayerId> = region
                    .players
                    .iter()
                    .filter(|(_, candidate)| candidate.uuid.as_bytes() == player)
                    .map(|(id, _)| *id)
                    .collect();
                for player_id in players {
                    crate::advancement_triggers::record(
                        region,
                        player_id,
                        "minecraft:cured_zombie_villager",
                        serde_json::json!({
                            "zombie": {"type": "minecraft:zombie_villager"},
                            "villager": {"type": "minecraft:villager"}
                        }),
                    );
                }
                continue;
            }
            if let mc_bamboo_blocks::entity::mob::MobEvent::MerchantOffersChanged { player } = event
            {
                crate::merchant::refresh_trading_screen(
                    region,
                    crate::inbound::PlayerId(*player),
                    *id,
                );
                continue;
            }
            if let mc_bamboo_blocks::entity::mob::MobEvent::Tamed { player } = event {
                let kind = region
                    .entities
                    .public_at(*id)
                    .and_then(|public| match &public.kind {
                        mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.mob_type.name()),
                        _ => None,
                    })
                    .unwrap_or("");
                let players: Vec<crate::inbound::PlayerId> = region
                    .players
                    .iter()
                    .filter(|(_, candidate)| candidate.uuid.as_bytes() == player)
                    .map(|(id, _)| *id)
                    .collect();
                for player_id in players {
                    crate::advancement_triggers::record(
                        region,
                        player_id,
                        "minecraft:tame_animal",
                        serde_json::json!({"entity": {"type": kind}}),
                    );
                }
                continue;
            }
            if let mc_bamboo_blocks::entity::mob::MobEvent::Snowflake(flake) = event {
                send_snowflake(region, flake);
                continue;
            }
            let packet = event_packet(*id, event, &mut || {
                region.sound_seed_generator.source().next_long()
            });
            match packet {
                EventPacket::Tracking(body) => {
                    let Some(tracked) = region.entity_tracking.tracked.get(id) else {
                        continue;
                    };
                    let frames = frame_from_body(&body);
                    for &player in tracked.seen_by.iter() {
                        region.links.send_frames(player, &frames);
                    }
                }
                EventPacket::Sound(sound) => crate::interaction::send_sound(region, None, &sound),
                EventPacket::InlineSound(sound, range) => crate::interaction::send_ranged_sound(
                    &region.players,
                    &mut region.links,
                    None,
                    &sound,
                    range,
                ),
                EventPacket::EntitySound(event, seed) => {
                    crate::interaction::send_entity_sound(region, event, seed)
                }
                EventPacket::Particles { body, position } => {
                    send_particles(region, &body, position)
                }
                EventPacket::Nothing => {}
            }
        }
    }
}

/// 细雪雪花粒子的包体：`sendParticles(SNOWFLAKE, x, y, z, 1, 0, 0, 0, x速度, 0.05, z速度,
/// ALTERNATIVE)`，不放宽限制、不强制显示。
///
/// The body of a powder snow snowflake: `sendParticles(SNOWFLAKE, x, y, z, 1, 0, 0, 0,
/// x speed, 0.05, z speed, ALTERNATIVE)`, neither overriding the limiter nor always shown.
pub fn snowflake_body(flake: &mc_bamboo_blocks::entity::powder_snow::Snowflake) -> Vec<u8> {
    let mut options = Vec::new();
    mc_bamboo_protocol::codec::write_varint(
        &mut options,
        mc_bamboo_data::registries::particle_type::SNOWFLAKE,
    );
    packet_body(&mc_bamboo_protocol::packet::play::LevelParticles {
        options: &options,
        override_limiter: false,
        always_show: false,
        x: flake.position.x,
        y: flake.position.y,
        z: flake.position.z,
        x_dist: 0.0,
        y_dist: 0.0,
        z_dist: 0.0,
        max_speed: [
            flake.x_speed,
            mc_bamboo_blocks::entity::powder_snow::SNOWFLAKE_Y_SPEED,
            flake.z_speed,
        ],
        count: 1,
        randomization: mc_bamboo_protocol::packet::play::Randomization::Alternative,
    })
}

/// 发一个雪花粒子：所在方块中心离粒子不到 32 格的玩家才收到。
///
/// Send one snowflake to the players whose block centre is within 32 blocks.
pub(crate) fn send_snowflake(
    region: &mut Region,
    flake: &mc_bamboo_blocks::entity::powder_snow::Snowflake,
) {
    #[cfg(any(test, feature = "oracle-samples"))]
    region.snowflakes.push(*flake);
    send_particles(region, &snowflake_body(flake), flake.position);
}

/// `ServerLevel.sendParticles(player, false, x, y, z, packet)`：玩家所在方块的中心离粒子
/// 不到 32 格才发（`BlockPos.closerToCenterThan`）。
///
/// `ServerLevel.sendParticles(player, false, x, y, z, packet)`: only players whose block
/// centre is within 32 blocks get the packet (`BlockPos.closerToCenterThan`).
/// 方块实体发出的振动粒子包，距离判定和普通粒子包一样。
pub(crate) fn send_vibration_particle(
    region: &mut Region,
    body: &[u8],
    position: mc_bamboo_core::Vec3,
) {
    send_particles(region, body, position);
}

/// `LivingEntity.checkFallDamage` 产生的方块粒子。
/// Block particles emitted by `LivingEntity.checkFallDamage`.
pub(crate) fn send_landing_particles(
    region: &mut Region,
    position: mc_bamboo_core::Vec3,
    state: mc_bamboo_blocks::BlockState,
    count: i32,
) {
    let event = mc_bamboo_blocks::entity::mob::MobEvent::Particles {
        particle: mc_bamboo_data::registries::particle_type::BLOCK,
        item: Some(state.0 as i32),
        position,
        offset: mc_bamboo_core::Vec3::default(),
        speed: 0.15,
        count,
    };
    if let EventPacket::Particles { body, position } = event_packet(0, &event, &mut || 0) {
        send_particles(region, &body, position);
    }
}

fn send_particles(region: &mut Region, body: &[u8], position: mc_bamboo_core::Vec3) {
    send_particle_frames(region, &frame_from_body(body), position);
}

/// `ServerLevel.sendParticles` 用玩家所在方块中心判定普通粒子的 32 格范围。
/// Ordinary particles reach viewers whose block center lies within 32 blocks.
pub(crate) fn send_particle_frames(
    region: &mut Region,
    frames: &[u8],
    position: mc_bamboo_core::Vec3,
) {
    send_particle_frames_in_range(region, frames, position, 32.0);
}

/// 距离以接收者所在方块的中心为准，边界本身不算。
/// Compare against the center of the recipient's block, excluding the boundary.
pub(crate) fn send_particle_frames_in_range(
    region: &mut Region,
    frames: &[u8],
    position: mc_bamboo_core::Vec3,
    radius: f64,
) {
    let few = region.links.few(&region.players, None, None);
    for player in region.players.values() {
        if few.as_ref().is_some_and(|few| !few.contains(&player.id)) {
            continue;
        }
        let block = mc_bamboo_core::BlockPos::containing(player.position());
        let center = mc_bamboo_core::Vec3::new(
            f64::from(block.x) + 0.5,
            f64::from(block.y) + 0.5,
            f64::from(block.z) + 0.5,
        );
        if center.distance_to_sqr(position) < radius * radius {
            region.links.send_frames(player.id, frames);
        }
    }
}

fn flush_mob_events(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    for effect in std::mem::take(&mut region.riding_global_effects) {
        port.submit(region, effect);
    }
    let events = region.entities.take_mob_events();
    send_mob_events(port, region, &events);
}

/// 每刻同步前的准备：生物事件、消失的实体、新实体的跟踪状态。做完以后每个在表里的实体
/// 都有跟踪状态，主循环顺着实体表和跟踪表一起往下走，不再逐个查表。
///
/// Pre-sync work: mob events, departed entities and spawn-time tracking state.
/// Afterwards every entity in the table has tracking state, so the main loop
/// walks the entity table and the tracking table side by side.
fn prepare_sync(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    // 生物事件（受伤、死亡、音效）先发，再发这一刻的配对和同步包。
    // Mob events go out before this tick's pairing and sync packets.
    flush_mob_events(port, region);
    // 新实体的 `TrackedEntity` 用生成那一刻的样子建：官方在实体进世界时建 `ServerEntity`
    // 并当场配对，这时配对包带的是生成时的速度，这一刻的同步再发后来变了的速度。
    // New entities get their `TrackedEntity` from the spawn-time snapshot: vanilla builds
    // the `ServerEntity` and pairs as the entity joins the world, so that pairing packet
    // carries the spawn velocity and this tick's sync then sends what it changed to.
    for public in region.entities.take_spawn_snapshots() {
        let tracked = &mut region.entity_tracking.tracked;
        if let std::collections::btree_map::Entry::Vacant(entry) = tracked.entry(public.uid) {
            let snapshot = Snapshot::of(&public);
            entry.insert(TrackedEntity::new(&snapshot));
        }
    }
    // 同刻生成又被丢弃的快照也在这里清掉，不能把跟踪状态带到下一刻。
    // Also retire snapshots for entities that spawned and departed in this tick.
    remove_missing(region);
    // 没有生成快照的实体（读盘、交付带来的）按现在的样子建。同步期间实体表不变，所以和
    // 走到它时再建是同一个样子。
    // Entities without a spawn snapshot (loaded or delivered) start from how
    // they look now; the table does not change during sync, so this equals
    // building it when the loop reaches them.
    let mut missing = Vec::new();
    {
        let mut keys = region.entity_tracking.tracked.keys().copied().peekable();
        region.entities.publish_tracking_changes(|public| {
            while keys.next_if(|&id| id < public.uid).is_some() {}
            if keys.peek() != Some(&public.uid) {
                missing.push((public.uid, TrackedEntity::new(&Snapshot::of(public))));
            }
        });
    }
    region.entity_tracking.tracked.extend(missing);
}

/// tick 第 6 阶段：世界实体的配对、同步和移除。对应 `ChunkMap.tick`。
/// 展示框内地图每 10 刻的广播经 [`GlobalPort`](crate::global_port::GlobalPort) 交给主控。
///
/// Tick phase 6: entity pairing, sync, and removal (`ChunkMap.tick`). Framed-map
/// 10-tick broadcasts are submitted through `GlobalPort`.
pub(crate) fn sync_with_port(
    port: &mut crate::global_port::GlobalPort<'_>,
    region: &mut Region,
    workers: Workers<'_>,
) {
    // 外层仍是全表按 uid 升序：每个实体都要推进同步基准，消失的也要发移除包。快照直接借
    // 实体表里的公开数据，不抄；配对直接查「区块 → 观察者」索引。
    //
    // The outer loop still walks the whole table in uid order: every entity
    // advances its sync baseline and departed ones send removals. Snapshots
    // borrow the table's public data; pairing looks up `chunk_observers`.
    prepare_sync(port, region);
    let changed = changed_viewers(region);
    let hard: Vec<PlayerId> = changed
        .iter()
        .filter(|change| change.soft.is_none())
        .map(|change| change.id)
        .collect();
    let mut after = None;
    // 攒到交回时才做的岛不用停：把这一刻的展示框记在一条请求里，走完再交。
    // An island that hands its changes back need not stop: it notes this
    // tick's frames in one request and submits it at the end.
    let mut framed = (matches!(port, crate::global_port::GlobalPort::Queued(_))
        && !region.players.is_empty())
    .then(|| crate::map::FramedMapTickEffect::new(&region.players, region.tick.game_time()));
    // 当场做的展示框地图广播要整个 `Region`：停下来交给端口，再从下一个实体接着走。
    // A framed-map broadcast done on the spot needs the whole `Region`: stop, hand it to the
    // port, then resume from the next entity.
    while let Some((uid, effect)) =
        sync_entities(region, after, (&changed, &hard), workers, framed.as_mut())
    {
        port.submit(
            region,
            crate::global_port::GlobalEffect::FramedMapTick(effect),
        );
        let public = region.entities.public_at(uid).expect("同步期间实体表不变");
        let tracking = &mut region.entity_tracking;
        let tracked = tracking.tracked.get_mut(&uid).expect("准备阶段建好了");
        send_changes(
            &Snapshot::of(public),
            tracked,
            &mut region.links,
            &mut tracking.desks[0].frames,
        );
        after = Some(uid);
    }
    if let Some(effect) = framed.filter(|effect| !effect.frames.is_empty()) {
        port.submit(
            region,
            crate::global_port::GlobalEffect::FramedMapTick(effect),
        );
    }
}

/// 有这么多实体才把同步分给工作池。
///
/// How many entities make sharing their sync among the workers worthwhile.
const SHARED_ENTITIES: usize = 256;

/// 从 `after` 之后的实体（`None` 是从头）按 uid 升序做配对和同步。碰到要给端口交展示框
/// 地图广播的实体就停下，配对做完、同步包还没发，交回它和那条广播；给了 `framed` 时把广播
/// 记进去，不停。
///
/// 一个实体的配对和同步只读实体表和玩家，只写它自己的跟踪状态，所以实体多时切成几段同时
/// 做：每段先把包攒在自己的 [`Post`] 里，都做完再按实体的先后交给链路，每名玩家收到的字节
/// 和一个接一个做完全一样。
///
/// Pair and sync the entities after `after` (`None`: from the start) in uid
/// order. Stops at an entity whose framed-map broadcast must go through the
/// port, with its pairing done and its sync not yet sent, returning both;
/// with `framed` it notes the broadcast there and goes on.
///
/// Pairing and syncing an entity reads the entity table and the players and writes only its own
/// tracking state, so many entities are cut into shares done at once: each share gathers its
/// packets in its own [`Post`], and once all are done they go to the links in entity order, so
/// every player receives the same bytes as one entity after another.
fn sync_entities(
    region: &mut Region,
    after: Option<i32>,
    (changed, hard): (&[ViewerChange], &[PlayerId]),
    workers: Workers<'_>,
    mut framed: Option<&mut crate::map::FramedMapTickEffect>,
) -> Option<(i32, crate::map::FramedMapTickEffect)> {
    let game_time = region.tick.game_time();
    let entities = &region.entities;
    let players = &region.players;
    let links = &mut region.links;
    let EntityTracking { tracked, desks, .. } = &mut region.entity_tracking;
    let pass = SyncPass {
        entities,
        observers: &region.chunk_observers,
        properties: &region.global.properties,
        viewers: viewer_table(players, region.view_distance),
        changed,
        hard,
    };
    let start = after.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
    let mut states = tracked.range_mut((start, std::ops::Bound::Unbounded));
    let resumed = entities
        .iter_public()
        .filter(|public| after.is_none_or(|after| public.uid > after));
    let mut batch = Vec::with_capacity(entities.len());
    let mut stopped = None;
    for public in resumed {
        let (&id, tracked) = states.next().expect("准备阶段给每个实体都建了跟踪状态");
        debug_assert_eq!(id, public.uid);
        // 标记：`EntityType.MARKER` 的追踪范围是 0，`ChunkMap.addEntity` 根本不建
        // `TrackedEntity`（`Marker.getAddEntityPacket` 直接抛异常），从不配对也从不同步。
        // A marker: its tracking range is 0, so `ChunkMap.addEntity` never tracks it
        // (`Marker.getAddEntityPacket` throws); it is never paired nor synced.
        if let KindData::Decor(data) = KindData::of(&public.kind)
            && data.is_marker()
        {
            continue;
        }
        // 官方 `ServerEntity.sendChanges` 开头：`ItemFrame` 在自身 `tickCount % 10 == 0`
        // 时（含刚追踪的第 0 刻）先对维度内玩家广播框内地图，再冲脏元数据并 `tickCount++`。
        // Vanilla `ServerEntity.sendChanges`: when an `ItemFrame`'s own `tickCount % 10 == 0`
        // (including tick 0 on creation), broadcast its framed map to dimension players before
        // flushing dirty entity data and incrementing `tickCount`.
        if let KindPublic::ItemFrame(frame) = &public.kind
            && tracked.tick_count % 10 == 0
        {
            if let Some(framed) = framed.as_deref_mut() {
                framed.frames.extend(crate::map::FramedMap::of(id, frame));
            } else if let Some(effect) =
                crate::map::build_framed_map_tick(players, id, frame, game_time)
            {
                stopped = Some((public, tracked, effect));
                break;
            }
        }
        batch.push((public, tracked));
    }
    let parts = workers.parts(batch.len(), SHARED_ENTITIES);
    if desks.len() < parts {
        desks.resize_with(parts, Desk::default);
    }
    if parts == 1 {
        let desk = &mut desks[0];
        for (public, tracked) in batch {
            let snapshot = Snapshot::of(public);
            pass.pair(&snapshot, tracked, &mut desk.judged, links);
            send_changes(&snapshot, tracked, links, &mut desk.frames);
        }
    } else {
        let share = batch.len().div_ceil(parts);
        let mut shares: Vec<_> = batch.chunks_mut(share).zip(&mut *desks).collect();
        workers.share(&mut shares, 2, |shares| {
            for (batch, desk) in shares {
                let Desk {
                    judged,
                    frames,
                    post,
                } = &mut **desk;
                for (index, (public, tracked)) in batch.iter_mut().enumerate() {
                    post.entity = index;
                    let snapshot = Snapshot::of(public);
                    pass.pair(&snapshot, tracked, judged, post);
                    send_changes(&snapshot, tracked, post, frames);
                }
            }
        });
        for (batch, desk) in shares {
            desk.post.deliver(links, batch);
        }
    }
    let (public, tracked, effect) = stopped?;
    pass.pair(&Snapshot::of(public), tracked, &mut desks[0].judged, links);
    Some((public.uid, effect))
}

/// 一段实体的同步要用的缓冲。 / The buffers syncing one share of entities needs.
#[derive(Debug, Default)]
struct Desk {
    /// 这个实体要重判的玩家。 / The players to judge again for the entity at hand.
    judged: Vec<PlayerId>,
    /// 这个实体这一刻的同步帧。 / The entity's sync frames of this tick.
    frames: Vec<u8>,
    post: Post,
}

/// 同步一个实体时包往哪写：直接写进链路，或者先攒在 [`Post`] 里。
///
/// Where an entity's sync writes its packets: straight to the links, or into a [`Post`] first.
trait Mailing {
    /// 见 [`Links::send_frames`]。 / See [`Links::send_frames`].
    fn send_frames(&mut self, to: PlayerId, frames: &[u8]);

    /// 见 [`Links::multicast`]。 / See [`Links::multicast`].
    fn multicast(&mut self, to: &mut Viewers, frames: &[u8]);
}

impl Mailing for Links {
    fn send_frames(&mut self, to: PlayerId, frames: &[u8]) {
        Links::send_frames(self, to, frames);
    }

    fn multicast(&mut self, to: &mut Viewers, frames: &[u8]) {
        Links::multicast(self, to, frames);
    }
}

/// 一段实体这一刻要发的包，按发出的先后。
///
/// The packets a share of entities sends this tick, in sending order.
#[derive(Debug, Default)]
struct Post {
    bytes: Vec<u8>,
    /// 收件人和这一封在 `bytes` 里的末尾；上一封的末尾就是它的开头。
    /// The receivers and where the letter ends in `bytes`; it starts where the previous ended.
    letters: Vec<(Receivers, usize)>,
    /// 正在同步这一段的第几个实体。 / Which entity of the share is being synced.
    entity: usize,
}

#[derive(Debug, Clone, Copy)]
enum Receivers {
    One(PlayerId),
    /// 这一段第几个实体的全部观察者。发出以后这一刻他们不会再变：一个实体先配对再同步。
    /// Everyone who sees the share's entity at this index. They do not change any more this
    /// tick once written: an entity pairs first and syncs afterwards.
    ViewersOf(usize),
}

impl Post {
    fn write(&mut self, to: Receivers, frames: &[u8]) {
        if !frames.is_empty() {
            self.bytes.extend_from_slice(frames);
            self.letters.push((to, self.bytes.len()));
        }
    }

    /// 按先后交给链路，清空自己。`share` 是同步的那一段实体。
    ///
    /// Hand everything to the links in order and empty itself. `share` is the entities synced.
    fn deliver(&mut self, links: &mut Links, share: &mut [(&EntityPublic, &mut TrackedEntity)]) {
        let mut start = 0;
        for (to, end) in self.letters.drain(..) {
            let frames = &self.bytes[start..end];
            start = end;
            match to {
                Receivers::One(player) => links.send_frames(player, frames),
                Receivers::ViewersOf(entity) => {
                    links.multicast(&mut share[entity].1.seen_by, frames);
                }
            }
        }
        self.bytes.clear();
    }
}

impl Mailing for Post {
    fn send_frames(&mut self, to: PlayerId, frames: &[u8]) {
        self.write(Receivers::One(to), frames);
    }

    fn multicast(&mut self, _: &mut Viewers, frames: &[u8]) {
        self.write(Receivers::ViewersOf(self.entity), frames);
    }
}

/// 一次同步里每个实体都要看的共同数据，只读。
///
/// What every entity of one sync pass looks at, read only.
struct SyncPass<'r> {
    entities: &'r mc_bamboo_blocks::entity::EntityStore,
    observers: &'r crate::chunk_tracking::ChunkObservers,
    properties: &'r crate::server_properties::ServerProperties,
    viewers: Vec<Viewer<'r>>,
    /// 上次同步以后变了的玩家；`hard` 是其中硬变的。
    /// The players who changed since the last sync; `hard` holds the hard-changed ones.
    changed: &'r [ViewerChange],
    hard: &'r [PlayerId],
}

impl SyncPass<'_> {
    /// 配对一个实体：该看见它的人开始跟踪，看不见的停止。
    ///
    /// Pair one entity: those who should see it start tracking, the others stop.
    fn pair(
        &self,
        snapshot: &Snapshot<'_>,
        tracked: &mut TrackedEntity,
        judged: &mut Vec<PlayerId>,
        links: &mut impl Mailing,
    ) {
        let range = self
            .properties
            .scaled_tracking_range(passenger_tracking_range(snapshot, self.entities));
        // 能只和变了的玩家重判就不和全部玩家判：离所有人的可见边界都还远时，只有「硬变」的
        // 玩家可能翻转（[`Paired::holds`]）；实体没动时再加上锚点落在可见边界附近的「小挪」
        // 玩家（[`ViewerChange::may_flip`]）。其余玩家的结果都和上次判定时相同。
        // Judge only the changed players when possible: far from everybody's visible edge only
        // hard-changed ones can flip ([`Paired::holds`]); with the entity unmoved, softly moved
        // ones whose anchor lies near the edge can too ([`ViewerChange::may_flip`]). Everybody
        // else's result equals the last judgement.
        let position = snapshot.position;
        let at = (position.x.to_bits(), position.z.to_bits());
        let before = tracked
            .paired
            .filter(|paired| paired.chunk == snapshot.chunk && paired.range == range);
        judged.clear();
        let partial = match &before {
            Some(paired) if paired.holds(position) => {
                judged.extend_from_slice(self.hard);
                true
            }
            Some(paired) if paired.at == at => {
                judged.extend(
                    self.changed
                        .iter()
                        .filter(|change| change.may_flip(position, range))
                        .map(|change| change.id),
                );
                true
            }
            _ => false,
        };
        let mut paired = before;
        if !partial || !judged.is_empty() {
            let nearby = self.observers.viewers(snapshot.chunk);
            let only = (partial && judged.len() * 4 < tracked.seen_by.len() + nearby.len())
                .then_some(judged.as_slice());
            let clear = update_pairings(
                &self.viewers,
                nearby,
                only,
                links,
                (snapshot, range),
                tracked,
                self.entities,
            );
            match &mut paired {
                // 刚判过的这几个是按现在的位置量的，换算回锚点要减去漂移。
                // The ones just judged were measured from here; subtract the drift to express
                // it from the anchor.
                Some(paired) if only.is_some() => {
                    paired.clear = paired.clear.min(clear - paired.drift(position));
                }
                _ => {
                    paired = Some(Paired {
                        at,
                        chunk: snapshot.chunk,
                        range,
                        anchor: (position.x, position.z),
                        clear,
                    });
                }
            }
        }
        tracked.paired = paired.map(|paired| Paired { at, ..paired });
    }
}

/// 配对判定要用的玩家数据，按 `PlayerId` 升序，一刻建一次。
///
/// The player data pairing needs, in ascending `PlayerId` order, built once per tick.
struct Viewer<'p> {
    id: PlayerId,
    x: f64,
    z: f64,
    /// `getPlayerViewDistance` 换成格。
    range: i32,
    player: &'p Player,
}

fn viewer_table(players: &crate::player::PlayerMap, view_distance: i32) -> Vec<Viewer<'_>> {
    players
        .values()
        .map(|player| Viewer {
            id: player.id,
            x: player.position().x,
            z: player.position().z,
            range: player.view_distance(view_distance) * BLOCKS_PER_CHUNK,
            player,
        })
        .collect()
}

/// 在按 `PlayerId` 升序的表里找 `id`。同一轮里查的 ID 也是升序，游标只往前走。
///
/// Find `id` in the ascending table; queries in one pass ascend too, so the
/// cursor only moves forward.
fn find_viewer<'v, 'p>(
    viewers: &'v [Viewer<'p>],
    cursor: &mut usize,
    id: PlayerId,
) -> Option<&'v Viewer<'p>> {
    while viewers.get(*cursor).is_some_and(|viewer| viewer.id < id) {
        *cursor += 1;
    }
    viewers.get(*cursor).filter(|viewer| viewer.id == id)
}

/// 已经不在世界里的实体：给看得见它的玩家发 `remove_entities`。跟踪表和实体表都按 uid
/// 升序，并排走一遍就找齐，不建集合。
///
/// Entities no longer in the world send `remove_entities` to their viewers.
/// Both tables ascend by uid, so one side-by-side walk finds them without
/// building a set.
fn remove_missing(region: &mut Region) {
    let mut stale = Vec::new();
    {
        let mut live = region
            .entities
            .iter_public()
            .map(|public| public.uid)
            .peekable();
        for &id in region.entity_tracking.tracked.keys() {
            while live.next_if(|&uid| uid < id).is_some() {}
            if live.peek() != Some(&id) {
                stale.push(id);
            }
        }
    }
    for id in stale {
        remove_tracked(region, id);
    }
}

/// 声音可能早于本刻的首次配对。只提前配对声源，保留正常的可见性和生成快照。
/// Pair only a new sound source early, using normal visibility and its spawn snapshot.
pub(crate) fn pair_sound_source(region: &mut Region, id: i32) {
    let std::collections::btree_map::Entry::Vacant(entry) =
        region.entity_tracking.tracked.entry(id)
    else {
        return;
    };
    let entities = &region.entities;
    let Some(public) = entities.spawn_snapshot(id) else {
        return;
    };
    if entities.public_at(id).is_none() {
        return;
    }
    let snapshot = Snapshot::of(public);
    let range = region
        .global
        .properties
        .scaled_tracking_range(passenger_tracking_range(&snapshot, entities));
    let tracked = entry.insert(TrackedEntity::new(&snapshot));
    update_pairings(
        &viewer_table(&region.players, region.view_distance),
        region.chunk_observers.viewers(snapshot.chunk),
        None,
        &mut region.links,
        (&snapshot, range),
        tracked,
        entities,
    );
}

/// 变为不可见先结束跟踪。只给仍有观察者的行排序，存档的乘客树顺序不受影响。
/// End tracking at the hidden transition. Sort only watched rows, leaving save order intact.
pub(crate) fn hide_chunks(region: &mut Region, chunks: &BTreeSet<ChunkPos>) {
    use mc_bamboo_blocks::entity::store::home_section_key;

    let tracking = &mut region.entity_tracking;
    if tracking.tracked.is_empty() {
        return;
    }
    let mut visible = Vec::new();
    for &chunk in chunks {
        for uid in region.entities.chunk_members(chunk) {
            if tracking.has_viewers(uid) {
                if let Some(row) = region.entities.public_at(uid) {
                    visible.push((
                        home_section_key(row.position),
                        region.entities.section_order(uid),
                        uid,
                    ));
                }
            } else {
                tracking.tracked.remove(&uid);
            }
        }
        visible.sort_unstable();
        for (_, _, uid) in visible.drain(..) {
            tracking.remove(uid, &mut region.links);
        }
    }
}

pub(crate) fn remove_tracked(region: &mut Region, id: i32) {
    region.entity_tracking.remove(id, &mut region.links);
}

impl EntityTracking {
    pub(crate) fn remove(&mut self, id: i32, links: &mut Links) {
        self.remove_with_landing(id, links, None);
    }

    /// 落地的移除早于 onLand 的事件。离表时再来解除配对，记录已经取走。
    /// Remove before onLand events. The later departure finds no pairing left to remove.
    pub(crate) fn remove_with_landing(
        &mut self,
        id: i32,
        links: &mut Links,
        landing: Option<BlockUpdate>,
    ) {
        if let Some(mut tracked) = self.tracked.remove(&id)
            && !tracked.seen_by.is_empty()
        {
            let mut frames = Vec::new();
            if let Some(update) = landing {
                append_frames(&mut frames, &update);
                append_frames(&mut frames, &AddTransientBlock(update));
            }
            append_frames(&mut frames, &RemoveEntities { entity_ids: &[id] });
            tracked.send_to_viewers(links, &frames);
        }
    }
}

/// 这一 tick 哪些玩家应该看得到这个实体。官方只在实体的区块变了、或者玩家换了区块时
/// 才重新算；这里每 tick 都算一遍，结果一样，只是多花几次比较。
///
/// 「停止追踪」直接遍历 `seen_by`：一名玩家是否还看得见，和它在不在候选集里无关，
/// 传送走或视距变小照样会算到。「开始追踪」直接查「区块 → 观察者」索引：`is_visible`
/// 要求区块在玩家视野内。两个名单和玩家表都按 `PlayerId` 升序，并排走，不查表；
/// 常见一刻两者为空，不分配堆。
///
/// Stop-tracking walks `seen_by`: visibility does not depend on the candidate
/// set, so teleports and smaller view distances are still caught.
/// Start-tracking walks `chunk_observers`: `is_visible` requires the chunk to
/// be inside the viewer's view. Both lists and the player table ascend by
/// `PlayerId` and are walked side by side; the common tick allocates nothing.
///
/// 返回判过的玩家里离自己的可见边界最近的那个有多远（格），见 [`Paired::clear`]。
/// Returns how far (blocks) the judged player closest to their visible edge is from it, see
/// [`Paired::clear`].
fn update_pairings(
    viewers: &[Viewer<'_>],
    nearby: &[PlayerId],
    only: Option<&[PlayerId]>,
    links: &mut impl Mailing,
    (snapshot, entity_range): (&Snapshot<'_>, i32),
    tracked: &mut TrackedEntity,
    entities: &mc_bamboo_blocks::entity::EntityStore,
) -> f64 {
    let mut clear = f64::INFINITY;
    let mut visible = |viewer: Option<&Viewer<'_>>| {
        viewer.is_some_and(|viewer| {
            let (sees, margin) = viewer_sees(viewer, entity_range, snapshot);
            clear = clear.min(margin);
            sees
        })
    };
    // `only` 是这一刻变了的玩家（升序）：实体没动时别的玩家的结果不会变，只判这些，
    // 名单和顺序与把全部玩家走一遍相同。
    // `only` lists this tick's changed players (ascending): with the entity
    // unmoved nobody else's result can change, so judging just these gives the
    // same lists in the same order as walking everyone.
    let mut lost: Vec<PlayerId> = Vec::new();
    let mut cursor = 0;
    match only {
        None => {
            for &id in tracked.seen_by.iter() {
                if !visible(find_viewer(viewers, &mut cursor, id)) {
                    lost.push(id);
                }
            }
        }
        Some(only) => {
            for &id in only {
                if tracked.seen_by.contains(&id) && !visible(find_viewer(viewers, &mut cursor, id))
                {
                    lost.push(id);
                }
            }
        }
    }
    if !lost.is_empty() {
        let frames = encode_frames(&RemoveEntities {
            entity_ids: &[snapshot.id],
        });
        for viewer in lost {
            tracked.seen_by.remove(&viewer);
            links.send_frames(viewer, &frames);
        }
    }

    let mut gained: Vec<PlayerId> = Vec::new();
    let mut cursor = 0;
    match only {
        None => {
            let mut seen = tracked.seen_by.iter().peekable();
            for &id in nearby {
                while seen.next_if(|&&watcher| watcher < id).is_some() {}
                if seen.peek() == Some(&&id) {
                    continue;
                }
                if visible(find_viewer(viewers, &mut cursor, id)) {
                    gained.push(id);
                }
            }
        }
        Some(only) => {
            for &id in only {
                if nearby.binary_search(&id).is_ok()
                    && !tracked.seen_by.contains(&id)
                    && visible(find_viewer(viewers, &mut cursor, id))
                {
                    gained.push(id);
                }
            }
        }
    }
    if !gained.is_empty() {
        // 官方配对包最后那句「自己在骑就发载具的名单」：名单在载具那一侧。
        // Vanilla's trailing "send the vehicle's list when riding": the list
        // lives on the vehicle.
        let vehicle = snapshot.vehicle.and_then(|vehicle| {
            entities
                .public_at(vehicle)
                .map(|public| (vehicle, &public.passengers[..]))
        });
        let frames = pairing_frames(snapshot, tracked, vehicle);
        for viewer in gained {
            tracked.seen_by.insert(viewer);
            links.send_frames(viewer, &frames);
        }
    }
    clear
}

/// 玩家只在锚点这么近的范围里挪动（格）时算「小挪」：没动的实体只需和锚点落在可见边界
/// 附近的小挪玩家重判。
///
/// How far (blocks) a player may drift from their anchor and still count as
/// a soft move: an unmoved entity re-judges a softly moving player only when
/// the anchor lies near the visible edge.
const VIEWER_SKIN: f64 = 4.0;

/// 边界带两边各多留的余量，盖住浮点误差。
///
/// Extra width on both sides of the edge band, covering rounding.
const BAND_MARGIN: f64 = 1.0 / 64.0;

/// 配对判定要看的玩家一侧的全部输入：水平位置（位）、可见距离、视图和已发区块的变动计数；
/// 外加锚点：上次「硬变」（新来、可见距离或区块变了、离锚点超过 [`VIEWER_SKIN`]）时的位置。
///
/// Every player-side input of the pairing test: horizontal position (bits),
/// visible range, the view and the change count of the sent chunks; plus the
/// anchor, the position at the last hard change (new, range or chunks
/// changed, or more than [`VIEWER_SKIN`] from the anchor).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ViewerKey {
    visibility: u64,
    x: u64,
    z: u64,
    range: i32,
    chunks: (Option<crate::chunk_tracking::ChunkView>, u64),
    anchor: (f64, f64),
}

/// 和上一刻配对时相比变了的一名玩家。`soft` 是只挪了位置、还在锚点 [`VIEWER_SKIN`] 以内时的
/// （锚点 x，锚点 z，玩家的可见距离）；`None` 是硬变（新来、走了、可见距离或区块变了、
/// 离开了锚点）。
///
/// One player changed since last tick's pairing. `soft` is (anchor x, anchor
/// z, the player's visible range) when only the position moved and stayed
/// within [`VIEWER_SKIN`] of the anchor; `None` for a hard change (new, gone,
/// range or chunks changed, or left the anchor).
#[derive(Debug, Clone, Copy)]
struct ViewerChange {
    id: PlayerId,
    soft: Option<(f64, f64, i32)>,
}

impl ViewerChange {
    /// 和一个没动的实体（位置 `at`、追踪距离 `entity_range`）的判定结果会不会变。硬变的
    /// 都可能变；小挪的玩家离锚点不到 [`VIEWER_SKIN`]，所以锚点离实体比可见距离近出（或
    /// 远出）[`VIEWER_SKIN`] 加余量以上时，现在的位置也一定在里面（外面），区块和可见
    /// 距离又都没变，结果和上次判定时相同。
    ///
    /// Whether the result against an unmoved entity (at `at`, tracking range
    /// `entity_range`) can change. Hard changes always can. A soft mover is
    /// within [`VIEWER_SKIN`] of the anchor, so when the anchor is more than
    /// [`VIEWER_SKIN`] plus the margin inside (or outside) the visible range,
    /// the current position is too, and with chunks and range unchanged the
    /// result equals the last judgement.
    fn may_flip(&self, at: Vec3, entity_range: i32) -> bool {
        let Some((ax, az, viewer_range)) = self.soft else {
            return true;
        };
        let range = f64::from(entity_range.min(viewer_range));
        let inner = (range - VIEWER_SKIN - BAND_MARGIN).max(0.0);
        let outer = range + VIEWER_SKIN + BAND_MARGIN;
        let dx = ax - at.x;
        let dz = az - at.z;
        let distance = dx * dx + dz * dz;
        inner * inner <= distance && distance <= outer * outer
    }
}

/// 和上一刻配对时相比变了的玩家，按 `PlayerId` 升序：新来的、走了的、配对输入（位置、
/// 可见距离、视图、已发区块）变了的；只挪了位置、还在锚点附近的记成小挪。顺手把这一刻的
/// 样子记下来。
///
/// Players changed since last tick's pairing, ascending by `PlayerId`: new
/// ones, departed ones, and those whose pairing inputs (position, range,
/// view, sent chunks) changed, with position-only moves near the anchor
/// marked soft. Records this tick's state on the way.
fn changed_viewers(region: &mut Region) -> Vec<ViewerChange> {
    let view_distance = region.view_distance;
    let mut changed = Vec::new();
    let mut next = Vec::with_capacity(region.players.len());
    {
        let mut previous = region.entity_tracking.viewer_keys.iter().peekable();
        for player in region.players.values() {
            let position = player.position();
            let mut key = ViewerKey {
                visibility: player.hidden.epoch(),
                x: position.x.to_bits(),
                z: position.z.to_bits(),
                range: player.view_distance(view_distance) * BLOCKS_PER_CHUNK,
                chunks: player.chunks.pairing_state(),
                anchor: (position.x, position.z),
            };
            while let Some((gone, _)) = previous.next_if(|(id, _)| *id < player.id) {
                changed.push(ViewerChange {
                    id: *gone,
                    soft: None,
                });
            }
            let before = previous
                .next_if(|(id, _)| *id == player.id)
                .map(|(_, key)| key);
            match before {
                Some(before)
                    if before.range == key.range
                        && before.chunks == key.chunks
                        && before.visibility == key.visibility =>
                {
                    let (ax, az) = before.anchor;
                    let (dx, dz) = (position.x - ax, position.z - az);
                    if dx * dx + dz * dz <= VIEWER_SKIN * VIEWER_SKIN {
                        key.anchor = before.anchor;
                        if (before.x, before.z) != (key.x, key.z) {
                            changed.push(ViewerChange {
                                id: player.id,
                                soft: Some((ax, az, key.range)),
                            });
                        }
                    } else {
                        changed.push(ViewerChange {
                            id: player.id,
                            soft: None,
                        });
                    }
                }
                _ => changed.push(ViewerChange {
                    id: player.id,
                    soft: None,
                }),
            }
            next.push((player.id, key));
        }
        changed.extend(previous.map(|(gone, _)| ViewerChange {
            id: *gone,
            soft: None,
        }));
    }
    region.entity_tracking.viewer_keys = next;
    changed
}

/// `is_visible` 的同一个判定，玩家那一侧的数据预先取好；连同他离可见边界多远（格）。区块
/// 没发给他、或者对他隐藏时，只有「硬变」能改变结果，算无限远。
///
/// The same test as [`is_visible`], with the player's side precomputed, plus how far (blocks)
/// they are from the visible edge: infinitely when the chunk was not sent to them or the entity
/// is hidden from them, as only a hard change can then alter the result.
fn viewer_sees(viewer: &Viewer<'_>, entity_range: i32, snapshot: &Snapshot<'_>) -> (bool, f64) {
    if !viewer.player.chunks.is_chunk_tracked(snapshot.chunk)
        || viewer.player.hidden.has(snapshot.uuid)
    {
        return (false, f64::INFINITY);
    }
    let range = f64::from(entity_range.min(viewer.range));
    let dx = viewer.x - snapshot.position.x;
    let dz = viewer.z - snapshot.position.z;
    let distance = dx * dx + dz * dz;
    (distance <= range * range, (distance.sqrt() - range).abs())
}

/// 单元测试与对拍重放用的无端口入口：用 `region.global.maps` 建临时 `Global` 当场执行。
///
/// Port-free entry point for unit tests and oracle replays, running against a
/// temporary `Global` backed by `region.global.maps`.
pub(crate) fn sync(region: &mut Region) {
    sync_on(region, Workers::NONE);
}

/// 同 [`sync`]，实体多时分给 `workers`。 / As [`sync`], sharing many entities among `workers`.
fn sync_on(region: &mut Region, workers: Workers<'_>) {
    let mut global = crate::global::Global::default();
    global.set_maps((*region.global.maps).clone());
    let mut port = crate::global_port::GlobalPort::Direct(&mut global);
    sync_with_port(&mut port, region, workers);
    region.global.maps = std::sync::Arc::new(global.maps().clone());
}

/// 对拍专用：只发这一刻攒下的生物事件，不跑配对和同步包。
/// 玩家受伤对拍里的 `damage_event` 走的就是正式的事件分发路径。
///
/// Oracle-only: sends this tick's mob events without pairing or sync packets.
#[cfg(feature = "oracle-samples")]
pub(crate) fn drain_events_for_oracle(region: &mut Region, viewer: crate::inbound::PlayerId) {
    // 对拍假世界没有区块加载流程，`seen_by` 是空的。这里用同一份
    // `event_packets` 编码器直接把事件包写给观察者，不复制编码逻辑。
    let events = region.entities.take_mob_events();
    let sound_seed = region.sound_seed_generator.source().seed();
    let source = mc_bamboo_blocks::LegacyRandom::new(sound_seed);
    for body in event_packets(&events, &mut || source.next_long()) {
        let frames = frame_from_body(&body);
        region.links.send_frames(viewer, &frames);
    }
}

/// `ChunkMap.TrackedEntity.updatePlayer` 的可见性判断：跟踪范围和玩家的视距取小的那个，
/// 按水平距离比较。
///
/// 这两种实体对谁都可见，旁观模式也还没做，所以 `broadcastToPlayer` 总是真。
/// 正式路径用 [`viewer_sees`]（同一个判定，玩家一侧预先取好），这一份留给测试当参照。
///
/// The live path uses [`viewer_sees`] (the same test with the player's side
/// precomputed); this copy is the reference for tests.
#[cfg(test)]
fn is_visible(player: &Player, snapshot: &Snapshot, view_distance: i32, entity_range: i32) -> bool {
    let player_range = player.view_distance(view_distance) * BLOCKS_PER_CHUNK;
    let range = f64::from(entity_range.min(player_range));
    let dx = player.position().x - snapshot.position.x;
    let dz = player.position().z - snapshot.position.z;
    // 区块还没发到时不配对：`add_entity` 到达时区块要已经加载了。
    dx * dx + dz * dz <= range * range
        && player.chunks.is_chunk_tracked(snapshot.chunk)
        && !player.hidden.has(snapshot.uuid)
}

/// 乘客也要随载具可见；骑乘链可能来自存档。
///
/// Include indirect passengers in the range, including trees restored from disk.
fn passenger_tracking_range(
    snapshot: &Snapshot<'_>,
    entities: &mc_bamboo_blocks::entity::EntityStore,
) -> i32 {
    let mut range = entity_tracking_range(snapshot.entity_type);
    if snapshot.passengers.is_empty() {
        return range;
    }
    let mut nested = Vec::new();
    let mut seen = BTreeSet::new();
    let mut passengers = snapshot.passengers.iter().copied();
    while let Some(id) = passengers.next().or_else(|| nested.pop()) {
        if id < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            return range.max(entity_tracking_range(
                mc_bamboo_data::registries::entity_type::PLAYER,
            ));
        }
        if let Some(public) = entities.public_at(id) {
            range = range.max(entity_tracking_range(public.kind.entity_type()));
            let children = &public.passengers[..];
            if !children.is_empty() && seen.insert(id) {
                nested.extend_from_slice(children);
            }
        }
    }
    range
}

/// 实体类型在 `clientTrackingRange` 里写的区块数换成格。
fn entity_tracking_range(entity_type: i32) -> i32 {
    entity_types::FACTS[entity_type as usize].client_tracking_range * BLOCKS_PER_CHUNK
}

/// 把实体介绍给新观察者的 bundle。位置和速度都取上次发出去的状态，
/// 下一个包才接得上。`vehicle` 见 [`TrackedEntity::pairing_into`]。
fn pairing_frames(
    snapshot: &Snapshot<'_>,
    tracked: &TrackedEntity,
    vehicle: Option<(i32, &[i32])>,
) -> Vec<u8> {
    let mut frames = encode_frames(&BundleDelimiter);
    tracked.pairing_into(snapshot, vehicle, &mut Framed(&mut frames));
    append_frames(&mut frames, &BundleDelimiter);
    frames
}

/// 把「ID + 包体」加上帧长前缀；对拍比的是前者，线上帧是后者。
///
/// Add the frame length prefix to an "id + body" sequence; the oracle compares
/// the former, the wire carries the latter.
fn frame_from_body(body: &[u8]) -> Vec<u8> {
    let mut frames = Vec::with_capacity(body.len() + 3);
    let header = mc_bamboo_protocol::codec::encode_varint(body.len() as i32);
    frames.extend_from_slice(&header.0[..header.1]);
    frames.extend_from_slice(body);
    frames
}

/// 每 tick 调用一次。对应 `ServerEntity.sendChanges`：核心逻辑全在
/// [`TrackedEntity::step`]，这里只把包直接写成帧、发给观察者。`frames` 是复用的缓冲。
///
/// Once per tick, vanilla `ServerEntity.sendChanges`. All decisions live in
/// [`TrackedEntity::step`]; this wrapper writes the frames straight into the
/// reused buffer `frames` and sends them.
fn send_changes(
    snapshot: &Snapshot<'_>,
    tracked: &mut TrackedEntity,
    links: &mut impl Mailing,
    frames: &mut Vec<u8>,
) {
    // 官方 `ServerEntity.sendChanges` 先比乘客名单，再发位置和元数据。
    // Vanilla `ServerEntity.sendChanges` compares the passengers first, then position and metadata.
    if snapshot.passengers != tracked.last_passengers.as_slice() {
        let passengers = encode_frames(&SetPassengers {
            vehicle: snapshot.id,
            passengers: snapshot.passengers,
        });
        links.multicast(&mut tracked.seen_by, &passengers);
        tracked.last_passengers.clear();
        tracked
            .last_passengers
            .extend_from_slice(snapshot.passengers);
    }
    frames.clear();
    tracked.step_into(
        snapshot,
        snapshot.needs_sync,
        snapshot.sync_velocity,
        &mut Framed(frames),
    );
    links.multicast(&mut tracked.seen_by, frames);
}

/// `UpdateInterval.periodic`。`update_interval` 是 -1 时表示 `NEVER`。
fn update_interval(entity_type: i32) -> Option<i32> {
    let interval = entity_types::FACTS[entity_type as usize].update_interval;
    (interval > 0).then_some(interval)
}

/// `positionCodec.delta(position).lengthSqr() >= 7.6293945E-6F`。
fn has_moved(base: Vec3, position: Vec3) -> bool {
    position.distance_to_sqr(base) >= POSITION_TOLERANCE
}

/// 这一周期要发的移动包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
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
}

/// 捡起动画，官方 `LivingEntity.take` 的 `sendToTrackingPlayers(被捡的实体, 包)`：只发给
/// 已经和被捡实体配对过的玩家（`seen_by`），捡起者本人没配对就不发。
///
/// 配对在第 6 阶段才做，比官方 `ChunkMap.addEntity` 当场配对晚：这一刻刚生成或刚从别的维度
/// 到达、还没配对就被捡走的实体，谁也收不到 `add_entity`，也就不该收到捡起包，否则客户端
/// 会先看到一个它不认识的实体编号（探针里就是出口门平台掉的火把穿过末地出口门、落在主世界
/// 出生点的玩家身上，下一刻还没配对就被捡走）。官方客户端在这种时序下多看到的只是一帧的
/// 实体和拾取的音效、粒子。
///
/// The pickup animation, vanilla `LivingEntity.take`'s
/// `sendToTrackingPlayers(taken entity, packet)`: only players already paired
/// with the taken entity (`seen_by`) get it, the taker included only when
/// paired. Pairing happens in phase 6, later than vanilla's on-the-spot
/// `ChunkMap.addEntity`: an entity spawned or arrived from another dimension
/// this tick and taken before pairing reached nobody with `add_entity`, so it
/// must not reach anybody with the pickup either, or the client sees an
/// entity id it never met (in the probe: torches dropped by the exit podium
/// fall through the end exit portal onto a player at the overworld spawn and
/// are taken the next tick, before pairing). A vanilla client would only see
/// the entity for a frame plus the pickup sound and particles.
pub(crate) fn broadcast_take(region: &mut Region, item_id: i32, player: PlayerId, amount: i32) {
    let Some(tracked) = region.entity_tracking.tracked.get(&item_id) else {
        return;
    };
    if tracked.seen_by.is_empty() {
        return;
    }
    let frames = encode_frames(&TakeItemEntity {
        item_id,
        player_id: player.0,
        amount,
    });
    let few = region.links.few(&region.players, Some(player), None);
    for &viewer in tracked.seen_by.iter() {
        // 客户端不认得捡的人时会当成自己捡的。 / A client that does not know the taker shows itself taking it.
        if few.as_ref().is_none_or(|few| few.contains(&viewer)) {
            region.links.send_frames(viewer, &frames);
        }
    }
}

/// 离开世界：把玩家从所有实体的观察者名单里删掉。这时链路已经关了，不用发包。
pub(crate) fn on_leave(region: &mut Region, id: PlayerId) {
    for tracked in region.entity_tracking.tracked.values_mut() {
        tracked.seen_by.remove(&id);
    }
}

mod decor;
#[cfg(any(test, feature = "oracle-samples"))]
pub mod merge;
#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod armour_stand_tests {
    use super::*;
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobPublic, MobType, armor_stand},
    };
    use mc_bamboo_core::Vec3;

    #[test]
    fn metadata_uses_client_flags_and_poses_not_mob_flags() {
        let mut entity = Entity::by_mob_type(MobType::ArmorStand, Vec3::default());
        entity.with_mob(|_, mob| {
            mob.armor_stand.set_small(true);
            mob.armor_stand.head_pose = armor_stand::Rotations::new(1.0, 2.0, 3.0);
        });
        let public = MobPublic::of(entity.kind.mob().expect("a mob"), false, &entity.passengers);
        let data = mob_non_default_data(&public);
        assert!(data.contains(&EntityData::ArmorStandFlags(1)));
        assert!(data.contains(&EntityData::ArmorStandHeadPose([1.0, 2.0, 3.0])));
        assert!(!data.iter().any(|d| matches!(d, EntityData::MobFlags(_))));
        assert!(!data.iter().any(|d| matches!(d, EntityData::Baby(_))));
        assert_eq!(
            default_data_for_type(15, MobType::ArmorStand),
            Some(EntityData::ArmorStandFlags(0))
        );
        assert_eq!(
            default_data_for_type(18, MobType::ArmorStand),
            Some(EntityData::ArmorStandLeftArmPose([-10.0, 0.0, -10.0]))
        );
        assert_eq!(
            default_data_for_type(21, MobType::ArmorStand),
            Some(EntityData::ArmorStandRightLegPose([1.0, 0.0, 1.0]))
        );
    }

    /// 生物和矿车借读比较的结果，和重建元数据表再整表比较的结果逐对相同：多出、少了、
    /// 换了名字、换了一项都算变了。
    ///
    /// The borrowed comparison for mobs and minecarts agrees with rebuilding the
    /// metadata and comparing whole lists for every pair: an extra item, a missing
    /// one, a renamed one or a changed one all count as changes.
    #[test]
    fn borrowed_comparison_matches_rebuilding_the_metadata() {
        use mc_bamboo_blocks::entity::{
            KindPublic,
            minecart::{Minecart, MinecartKind},
        };
        let name = |text: &str| Some(mc_bamboo_nbt::Tag::String(text.to_owned()));
        let mob = |kind: MobType, edit: &dyn Fn(&mut mc_bamboo_blocks::entity::mob::Mob)| {
            let mut entity = Entity::by_mob_type(kind, Vec3::default());
            entity.with_mob(|_, mob| edit(mob));
            MobPublic::of(entity.kind.mob().expect("a mob"), false, &entity.passengers)
        };
        let mobs = [
            mob(MobType::ArmorStand, &|_| {}),
            mob(MobType::ArmorStand, &|mob| {
                mob.custom_name = name("Stand 1")
            }),
            mob(MobType::ArmorStand, &|mob| {
                mob.custom_name = name("Stand 2")
            }),
            mob(MobType::ArmorStand, &|mob| {
                mob.custom_name = name("Stand 1");
                mob.custom_name_visible = true;
            }),
            mob(MobType::ArmorStand, &|mob| mob.custom_name_visible = true),
            mob(MobType::ArmorStand, &|mob| mob.armor_stand.set_small(true)),
            mob(MobType::ArmorStand, &|mob| {
                mob.armor_stand.head_pose = armor_stand::Rotations::new(1.0, 2.0, 3.0);
            }),
            mob(MobType::Villager, &|_| {}),
            mob(MobType::Villager, &|mob| mob.custom_name = name("Stand 1")),
            mob(MobType::Zombie, &|mob| mob.custom_name = name("Stand 1")),
            mob(MobType::Shulker, &|_| {}),
            mob(MobType::Creaking, &|_| {}),
            mob(MobType::Bee, &|mob| mob.stingers.count = 2),
        ];
        let cart = |kind: MinecartKind, edit: &dyn Fn(&mut Entity)| {
            let mut entity = Entity::minecart(kind, Vec3::default());
            edit(&mut entity);
            entity.split().public
        };
        let carts = [
            cart(MinecartKind::Rideable, &|_| {}),
            cart(MinecartKind::Rideable, &|cart| {
                cart.set_custom_name(name("Cart 1"));
            }),
            cart(MinecartKind::Rideable, &|cart| {
                cart.set_custom_name(name("Cart 2"));
            }),
            cart(MinecartKind::Chest, &|cart| {
                if let mc_bamboo_blocks::entity::EntityKind::Minecart(state) = &mut cart.kind {
                    let state: &mut Minecart = state;
                    state.hurt_time = 3;
                }
            }),
            cart(MinecartKind::Hopper, &|_| {}),
        ];
        let mut kinds: Vec<KindData<'_>> = mobs.iter().map(KindData::Mob).collect();
        kinds.extend(carts.iter().map(|public| match &public.kind {
            KindPublic::Minecart(cart) => KindData::Minecart(cart),
            _ => unreachable!("a minecart"),
        }));
        let mut changes = 0;
        for before in &kinds {
            let last = before.pairing_values();
            for now in &kinds {
                let rebuilt = now.pairing_values() == last;
                assert_eq!(
                    now.pairing_values_unchanged(&last),
                    rebuilt,
                    "{last:?} -> {:?}",
                    now.pairing_values()
                );
                changes += usize::from(!rebuilt);
            }
        }
        assert!(changes > kinds.len() * kinds.len() / 2, "{changes}");
    }

    #[test]
    fn an_invisible_stand_syncs_the_shared_invisible_flag() {
        let mut entity = Entity::by_mob_type(MobType::ArmorStand, Vec3::default());
        entity.with_mob(|_, mob| mob.armor_stand.invisible = true);
        let public = MobPublic::of(entity.kind.mob().expect("a mob"), false, &entity.passengers);
        assert!(public.invisible);
        let data = mob_non_default_data(&public);
        assert!(data.contains(&EntityData::SharedFlags(
            mc_bamboo_protocol::packet::play::ENTITY_FLAG_INVISIBLE
        )));
    }

    /// 插着箭和蜂针的生物：配对数据里带 12 号箭数和 13 号蜂针数，整张表按 ID 升序；箭掉光后
    /// 12 号的默认值是 0。
    ///
    /// A mob with stuck arrows and stingers: the pairing data carries the arrow count (12) and
    /// stinger count (13), and the whole list is in ascending ID order; the default for 12 is
    /// 0 once the arrows are gone.
    #[test]
    fn stuck_arrows_pair_in_id_order() {
        let mut entity = mc_bamboo_blocks::entity::Entity::by_mob_type(
            MobType::Zombie,
            Vec3::new(0.0, 64.0, 0.0),
        );
        entity.with_mob(|_, mob| {
            mob.arrows.add();
            mob.arrows.add();
            mob.stingers.add();
            mob.left_handed = true;
        });
        let public = MobPublic::of(entity.kind.mob().expect("a mob"), false, &entity.passengers);
        let data = KindData::Mob(&public).pairing_values();
        let indices: Vec<u8> = data.iter().map(EntityData::index).collect();
        let mut sorted = indices.clone();
        sorted.sort_unstable();
        assert_eq!(indices, sorted);
        assert!(data.contains(&EntityData::ArrowCount(2)));
        assert!(data.contains(&EntityData::StingerCount(1)));
        assert_eq!(
            default_data_for_type(12, MobType::Zombie),
            Some(EntityData::ArrowCount(0))
        );
    }

    /// 内联音效的生物事件变成带标识符的 `sound` 包，固定范围随包带着，类别看生物。
    ///
    /// An inline-sound mob event becomes a `sound` packet carrying the identifier, with its
    /// fixed range alongside and the category from the mob.
    #[test]
    fn inline_mob_sounds_keep_their_identifier_and_range() {
        let event = mc_bamboo_blocks::entity::mob::MobEvent::InlineSound {
            location: "custom:chime".to_owned(),
            fixed_range: Some(8.0),
            volume: 0.5,
            pitch: 1.25,
            position: Vec3::new(1.5, 64.5, -2.5),
            hostile: true,
        };
        let mut seed = || 42_i64;
        let EventPacket::InlineSound(sound, range) = event_packet(7, &event, &mut seed) else {
            panic!("an inline sound");
        };
        assert_eq!(range, Some(8.0));
        assert_eq!(sound.inline.as_deref(), Some("custom:chime"));
        assert_eq!(sound.source, mc_bamboo_data::sounds::HOSTILE);
        assert_eq!((sound.x, sound.y, sound.z), (1.5, 64.5, -2.5));
        assert_eq!((sound.volume, sound.pitch, sound.seed), (0.5, 1.25, 42));
    }

    /// `LivingEntity.swing(hand, animation, false)` 给跟踪者发 `swing_animation`：
    /// 实体 ID、手（副手 1）、动画类型（刺 2）、时长。
    ///
    /// `LivingEntity.swing` broadcasts `swing_animation`: the entity id, the hand (off
    /// hand 1), the animation type (stab 2) and the duration.
    #[test]
    fn a_mob_swing_becomes_a_swing_animation_packet() {
        let event = mc_bamboo_blocks::entity::mob::MobEvent::Swing {
            hand: mc_bamboo_core::Hand::Off,
            animation: mc_bamboo_protocol::packet::play::SwingAnimationType::Stab,
            duration: 19,
        };
        let EventPacket::Tracking(body) = event_packet(7, &event, &mut || 0) else {
            panic!("a tracking packet");
        };
        let mut expected = Vec::new();
        mc_bamboo_protocol::codec::write_varint(
            &mut expected,
            mc_bamboo_data::packets::play::clientbound::SWING_ANIMATION,
        );
        expected.extend([7, 1, 2, 19]);
        assert_eq!(body, expected);
    }

    #[test]
    fn breaking_particles_encode_the_oak_planks_block_state() {
        use mc_bamboo_protocol::codec::write_varint;
        let oak = mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::OAK_PLANKS)
            .default_state()
            .0 as i32;
        let event = mc_bamboo_blocks::entity::mob::MobEvent::Particles {
            particle: mc_bamboo_data::registries::particle_type::BLOCK,
            item: Some(oak),
            position: Vec3::default(),
            offset: Vec3::default(),
            speed: 0.05,
            count: 10,
        };
        let mut seed = || 0_i64;
        let packet = event_packet(7, &event, &mut seed);
        let EventPacket::Particles { body, .. } = packet else {
            panic!("a particles packet");
        };
        let mut expected = Vec::new();
        write_varint(
            &mut expected,
            mc_bamboo_data::packets::play::clientbound::LEVEL_PARTICLES,
        );
        write_varint(
            &mut expected,
            mc_bamboo_data::registries::particle_type::BLOCK,
        );
        write_varint(&mut expected, oak);
        assert!(
            body.starts_with(&expected),
            "BLOCK particle options are the type id followed by the state id"
        );
    }

    /// 五种 `BlockParticleOption` 粒子都只跟一个方块状态 ID，不跟物品堆的数量和组件补丁；
    /// `ItemParticleOption` 才跟那三个额外变长整数。嘎吱拆除用的 `block_crumble` 以前走的是
    /// 物品分支，客户端读到多出来的三个字节会断线。
    ///
    /// All five `BlockParticleOption` particles carry a lone block-state id, not an item
    /// stack's count and component patch; only `ItemParticleOption` carries those three extra
    /// varints. `block_crumble`, used when a creaking tears down, took the item branch before,
    /// and the extra three bytes disconnect the client.
    #[test]
    fn every_block_particle_option_encodes_only_the_block_state() {
        use mc_bamboo_data::registries::particle_type;
        use mc_bamboo_protocol::codec::write_varint;
        let state = mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::PALE_OAK_WOOD)
            .default_state()
            .0 as i32;
        let body_of = |particle: i32| {
            let event = mc_bamboo_blocks::entity::mob::MobEvent::Particles {
                particle,
                item: Some(state),
                position: Vec3::default(),
                offset: Vec3::default(),
                speed: 0.0,
                count: 100,
            };
            let mut seed = || 0_i64;
            let EventPacket::Particles { body, .. } = event_packet(7, &event, &mut seed) else {
                panic!("a particles packet");
            };
            body
        };
        let with_item_stack = body_of(particle_type::ITEM).len();
        for particle in [
            particle_type::BLOCK,
            particle_type::BLOCK_MARKER,
            particle_type::FALLING_DUST,
            particle_type::DUST_PILLAR,
            particle_type::BLOCK_CRUMBLE,
        ] {
            let body = body_of(particle);
            let mut expected = Vec::new();
            write_varint(
                &mut expected,
                mc_bamboo_data::packets::play::clientbound::LEVEL_PARTICLES,
            );
            write_varint(&mut expected, particle);
            write_varint(&mut expected, state);
            assert!(
                body.starts_with(&expected),
                "particle {particle} writes the type id and the state id"
            );
            assert_eq!(
                body.len() + 3,
                with_item_stack,
                "particle {particle} must not write the item stack's count and patch"
            );
        }
    }
}
