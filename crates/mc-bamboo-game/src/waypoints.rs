//! 定位栏：官方 `ServerWaypointManager` 和 `WaypointTransmitter` 的三种连接。
//!
//! 每名玩家既是发射方（经验条上让别人看到的那个点）也是接收方。官方在每次 `setPosRaw`
//! 时更新这名玩家作为发射方的全部连接（`updateWaypoint`）和作为接收方的全部连接
//! （`updatePlayer`）。Bamboo 把它拆成两半：
//!
//! - **发射方的状态**（[`Beacon`]）：岛每刻在玩家段算一次本岛每名玩家的，和上次报给主控的比。
//!   变了就记进岛的报告，交回时主控并进 `Global` 上的 [`WaypointBoard`]，随全局快照发给所有岛。
//!   接收方一律读板，所以发射方的变化下一刻才到，同不同岛都一样：多岛和单岛发出的包逐字节相同。
//! - **接收方的连接**（[`WaypointState`]）：跟着玩家走（换岛、拆合都不用管），只由玩家所在的
//!   岛改、只写给这名玩家自己的出站缓冲。每刻只看自己处理过以后变了的发射方
//!   （[`WaypointBoard`] 的版本号）；自己动了（位置、视图、接收距离、维度）才和全部发射方
//!   重算一遍。没人动的时候每个岛每刻只是逐个比一下玩家的几项状态。
//!
//! 变化分两种。**响亮**的（维度、位置、发射距离、发不发射、图标、从就绪变回没就绪）对应官方
//! 会调 `updateWaypoint` / `trackWaypoint` / `untrackWaypoint` / `remakeConnections` 的那些事；
//! **安静**的（切旁观、`firstTick` 过去）官方不触发任何更新，要等下一次有人移动才生效，这里也
//! 只记下、不评估。
//!
//! The locator bar: official `ServerWaypointManager` and the three connection
//! kinds of `WaypointTransmitter`. Every player is both a transmitter and a
//! receiver. Vanilla updates on every `setPosRaw`; Bamboo splits it in two. The
//! transmitter's state ([`Beacon`]) is computed by the island each tick for its
//! players and, when it changed, reported to the master, which folds it into the
//! [`WaypointBoard`] on `Global` and publishes it with the global snapshot.
//! Receivers always read the board, so a change arrives one tick later whether
//! or not the two share an island, and several islands send exactly the bytes
//! one island would. The receiver's connections ([`WaypointState`]) travel with
//! the player, are changed
//! only by the island holding the player and written only to the player's own
//! buffer. Each tick a receiver looks only at transmitters that changed since it
//! last looked, and re-evaluates against all of them only when it moved itself.
//! Loud changes match the events that make vanilla update connections; quiet
//! ones (spectator, the end of `firstTick`) trigger nothing, as in vanilla.

mod registration;

pub(crate) use registration::transmitters;
use registration::{Foreign, Label, Name};

use std::{collections::BTreeMap, sync::Arc};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{gamerules, registries::attribute};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::{
    GameMode, TrackedWaypoint, WaypointIcon, WaypointId, WaypointOperation, WaypointShape,
};
use uuid::Uuid;

use crate::{
    chunk_tracking::ChunkView,
    inbound::PlayerId,
    links::{Links, Outlet},
    player::Player,
    region::Region,
    scoreboard::Scoreboard,
    workers::Workers,
};

/// 官方 `WaypointTransmitter.REALLY_FAR_DISTANCE`：超过这么远（`distanceTo`，f32）只发方位角。
///
/// Official `WaypointTransmitter.REALLY_FAR_DISTANCE`: beyond this distance only
/// the azimuth is sent.
pub(crate) const REALLY_FAR_DISTANCE: f32 = 332.0;

/// 官方 `EntityAzimuthConnection.update`：角度变化超过半度才发。
///
/// Official `EntityAzimuthConnection.update`: send only when the angle moved by
/// more than half a degree.
const AZIMUTH_STEP: f32 = 0.008_726_646;

/// 离开的玩家在板上留多久的墓碑（主控刻）。比它落后更多的接收方靠全量重算时的兜底清掉。
///
/// How long a departed player's tombstone stays on the board, in master ticks.
/// Receivers lagging further behind drop the connection in their next full pass.
const TOMBSTONE_TICKS: u64 = 1200;

/// 官方 `Waypoint.Icon`：样式（`None` 是 `minecraft:default`）和颜色。发射方的图标已经按
/// `cloneAndAssignStyle` 补上了队伍颜色。
///
/// Official `Waypoint.Icon`: the style (`None` is `minecraft:default`) and the
/// colour. A beacon's icon already carries the team colour of `cloneAndAssignStyle`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Icon {
    pub(crate) style: Option<Arc<str>>,
    pub(crate) color: Option<i32>,
}

impl Icon {
    /// 官方只保存有自定义样式或颜色的图标。
    ///
    /// Save an icon only when it has a custom style or color.
    pub(crate) fn save(&self) -> Option<Tag> {
        if self.color.is_none() && self.style.is_none() {
            return None;
        }
        let mut fields = Vec::new();
        if let Some(color) = self.color {
            fields.push(("color".to_owned(), Tag::Int(color)));
        }
        fields.push((
            "style".to_owned(),
            Tag::String(self.packet().style.to_owned()),
        ));
        Some(Tag::Compound(fields))
    }

    fn packet(&self) -> WaypointIcon<'_> {
        WaypointIcon {
            style: self.style.as_deref().unwrap_or(WaypointIcon::DEFAULT_STYLE),
            color: self.color,
        }
    }
}

/// 官方 `LivingEntity.readAdditionalSaveData` 的 `locator_bar_icon`（`Waypoint.Icon.CODEC`）：
/// `style` 必须是合法的资源名，`color` 可以没有，有就是整数或三个 0–1 的浮点
/// （`ExtraCodecs.RGB_COLOR_CODEC`）。读不出来就是缺省图标（`orElseGet(Icon::new)`）。
///
/// The `locator_bar_icon` of official `LivingEntity.readAdditionalSaveData`
/// (`Waypoint.Icon.CODEC`): `style` must be a valid resource name; `color` may be
/// absent, else an int or three 0–1 floats (`ExtraCodecs.RGB_COLOR_CODEC`).
/// Anything unreadable gives the default icon.
pub(crate) fn read_icon(tag: &Tag) -> Icon {
    read_icon_strict(tag).unwrap_or_default()
}

fn read_icon_strict(tag: &Tag) -> Option<Icon> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let field = |name: &str| {
        entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    let Some(Tag::String(style)) = field("style") else {
        return None;
    };
    let style = mc_bamboo_protocol::components::cursor::parse_identifier(style).ok()?;
    let color = match field("color") {
        None => None,
        Some(tag) => Some(rgb_color(tag)?),
    };
    Some(Icon {
        style: (style != WaypointIcon::DEFAULT_STYLE).then(|| Arc::from(style.as_str())),
        color,
    })
}

/// `ExtraCodecs.RGB_COLOR_CODEC`：整数原样，或三个 float 组成 alpha=255 的颜色。
///
/// `ExtraCodecs.RGB_COLOR_CODEC`: an int as is, or three floats as an opaque colour.
fn rgb_color(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Byte(value) => Some(i32::from(*value)),
        Tag::Short(value) => Some(i32::from(*value)),
        Tag::Int(value) => Some(*value),
        Tag::List(values) if values.len() == 3 => {
            let mut rgb = 0;
            for (index, value) in values.iter().enumerate() {
                let value = match value {
                    Tag::Float(value) => *value,
                    Tag::Double(value) => *value as f32,
                    _ => return None,
                };
                let channel = (value * 255.0).floor() as i32;
                rgb |= (channel & 0xff) << (16 - index * 8);
            }
            Some(0xff00_0000_u32 as i32 | rgb)
        }
        _ => None,
    }
}

/// `Waypoint.Icon.cloneAndAssignStyle` 里的队伍颜色：黑队换成 `-13619152`（0x303030），
/// 别的是 `TeamColor.rgb()`。
///
/// The team colour of `Waypoint.Icon.cloneAndAssignStyle`: the black team becomes
/// `-13619152` (0x303030), the rest are `TeamColor.rgb()`.
pub(crate) fn team_rgb(color: u8) -> i32 {
    match color {
        0 => -13_619_152,
        1 => 0x00_00aa,
        2 => 0x00_aa00,
        3 => 0x00_aaaa,
        4 => 0xaa_0000,
        5 => 0xaa_00aa,
        6 => 0xff_aa00,
        7 => 0xaa_aaaa,
        8 => 0x55_5555,
        9 => 0x55_55ff,
        10 => 0x55_ff55,
        11 => 0x55_ffff,
        12 => 0xff_5555,
        13 => 0xff_55ff,
        14 => 0xff_ff55,
        _ => 0xff_ffff,
    }
}

/// 一名玩家作为发射方要被别人读的全部状态。
///
/// Everything others read about a player as a transmitter.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Beacon {
    pub(crate) uuid: Uuid,
    pub(crate) dim: DimId,
    pub(crate) position: Vec3,
    /// `WAYPOINT_TRANSMIT_RANGE` 的当前值。
    pub(crate) transmit_range: f64,
    /// 已在本维度登记。 / Registered in the native level manager.
    pub(crate) transmitting: bool,
    visibility: Visibility,
    /// 官方 `firstTick` 已经过去（`makeWaypointConnectionWith` 在第一刻之前一律不连）。
    ///
    /// Vanilla `firstTick` is over (`makeWaypointConnectionWith` refuses before
    /// the first tick).
    pub(crate) ready: bool,
    pub(crate) icon: Icon,
}

#[derive(Debug, Clone, PartialEq)]
enum Visibility {
    Normal,
    Spectator,
    /// 插件把他的身体隐掉了，旁观者也看不见。 / A plugin hides his body, from spectators too.
    Veiled,
    Passengers(Arc<[i32]>),
}

impl Visibility {
    fn for_mob(entities: &mc_bamboo_blocks::entity::EntityStore, passengers: &[i32]) -> Self {
        if passengers.is_empty() {
            return Self::Normal;
        }
        let mut pending = passengers.to_vec();
        let mut visited = std::collections::BTreeSet::new();
        let mut players = Vec::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            if id < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
                players.push(id);
            } else if let Some(public) = entities.public_at(id) {
                pending.extend_from_slice(&public.passengers);
            }
        }
        if players.is_empty() {
            Self::Normal
        } else {
            Self::Passengers(players.into())
        }
    }
}

impl Beacon {
    fn block(&self) -> BlockPos {
        BlockPos::containing(self.position)
    }

    fn chunk(&self) -> ChunkPos {
        self.block().chunk()
    }
}

/// 发射方变化的分量。
///
/// How loud a transmitter's change is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    None,
    Quiet,
    Loud,
}

fn classify(old: Option<&Beacon>, new: &Beacon) -> Change {
    let Some(old) = old else {
        return Change::Loud;
    };
    if old == new {
        return Change::None;
    }
    let loud = old.dim != new.dim
        || old.position != new.position
        || old.transmit_range.to_bits() != new.transmit_range.to_bits()
        || old.transmitting != new.transmitting
        || old.icon != new.icon
        || (old.ready && !new.ready)
        || old.uuid != new.uuid;
    if loud { Change::Loud } else { Change::Quiet }
}

/// 岛交给主控的一条：这名玩家作为发射方的新状态。
///
/// One entry an island hands the master: a player's new transmitter state.
#[derive(Debug, Clone)]
pub(crate) struct Report {
    id: i32,
    beacon: Option<Beacon>,
    loud: bool,
    registration: Option<bool>,
    label: Option<Box<Label>>,
}

#[derive(Debug, Clone)]
struct Entry {
    id: i32,
    /// 最后一次响亮变化时板的戳。
    ///
    /// The board stamp of the last loud change.
    version: u64,
    refreshed: u64,
    /// `None` 是墓碑：这名玩家离开了。
    ///
    /// `None` is a tombstone: the player left.
    beacon: Option<Beacon>,
    /// 活条目是登记次序，墓碑是离开的主控刻。
    /// Registration order while live, or the departure tick for a tombstone.
    registered_or_gone: u64,
}

/// 全服的发射方表（官方每个 `ServerLevel` 一份 `ServerWaypointManager`；这里一张表，
/// 条目带维度）。权威的一份在 `Global` 上，岛读快照里的那一份（写时复制）。
///
/// The server's transmitter table (vanilla keeps one `ServerWaypointManager` per
/// `ServerLevel`; here one table whose entries carry the dimension). The
/// authoritative copy lives on `Global`; islands read the snapshot's (copy on write).
#[derive(Debug, Clone, Default)]
pub(crate) struct WaypointBoard {
    /// 每有一批响亮的变化加一。
    ///
    /// Bumped once per batch with a loud change.
    stamp: u64,
    /// 按玩家编号升序。
    ///
    /// Sorted by player id.
    entries: Vec<Entry>,
    foreign: Option<Arc<BTreeMap<(i32, DimId), Foreign>>>,
    registrations: u64,
    sizes: [usize; DimId::COUNT],
    capacity: [usize; DimId::COUNT],
}

impl WaypointBoard {
    fn find(&self, id: i32) -> Result<usize, usize> {
        self.entries.binary_search_by_key(&id, |entry| entry.id)
    }

    fn next_registration(&mut self, dim: DimId) -> u64 {
        let size = &mut self.sizes[dim.index()];
        *size += 1;
        let capacity = &mut self.capacity[dim.index()];
        *capacity = (*capacity).max(16);
        if *size > *capacity - *capacity / 4 {
            *capacity *= 2;
        }
        self.registrations += 1;
        self.registrations
    }

    fn reorder(&mut self, id: i32) {
        if let Ok(index) = self.find(id) {
            self.registrations += 1;
            self.entries[index].registered_or_gone = self.registrations;
        }
    }

    fn list_key(&self, dim: DimId, id: i32, count: usize) -> (usize, u64) {
        let cap = self.capacity[dim.index()]
            .max(16)
            .max((count + count.div_ceil(3)).next_power_of_two());
        let hash = id as u32;
        let bucket = ((hash ^ (hash >> 16)) as usize) & (cap - 1);
        let order = self
            .foreign(dim, id)
            .map(|row| row.order)
            .or_else(|| {
                self.find(id)
                    .ok()
                    .map(|i| self.entries[i].registered_or_gone)
            })
            .unwrap_or(u64::MAX);
        (bucket, order)
    }

    /// 主控收下一个岛的报告（交回时）。`now` 是主控刻，用来清旧墓碑。
    ///
    /// The master takes an island's report at hand-back. `now` is the master
    /// tick, used to clear old tombstones.
    pub(crate) fn apply(&mut self, reports: Vec<Report>, now: u64) {
        // 新来的（或者从墓碑回来的）一律算响亮。
        // A newcomer (or one back from a tombstone) is always loud.
        let live = |board: &Self, id: i32| {
            board
                .find(id)
                .is_ok_and(|index| board.entries[index].beacon.is_some())
        };
        if reports
            .iter()
            .any(|report| report.loud || !live(self, report.id))
        {
            self.stamp += 1;
        }
        for report in reports {
            if let Some(label) = report.label {
                self.apply_label(report.id, *label);
            }
            if report.registration == Some(false)
                && let Some(beacon) = &report.beacon
            {
                self.take_foreign(beacon.dim, report.id);
            }
            let version = self.stamp;
            let found = self.find(report.id);
            let previous = found.ok().and_then(|i| self.entries[i].beacon.as_ref());
            let level = |b: &Beacon| b.transmitting.then_some(b.dim);
            let old = previous.and_then(level);
            let new = report.beacon.as_ref().and_then(level);
            if self.foreign.is_some()
                && let Some(previous) = previous
                && (report.beacon.is_none()
                    || report
                        .beacon
                        .as_ref()
                        .is_some_and(|b| b.dim != previous.dim || b.uuid != previous.uuid))
            {
                let previous = previous.clone();
                self.take_foreign(previous.dim, report.id);
                if report
                    .beacon
                    .as_ref()
                    .is_none_or(|b| b.uuid != previous.uuid)
                {
                    self.detach(report.id, &previous);
                }
            }
            let mut registered = None;
            if old != new {
                if let Some(dim) = old {
                    self.sizes[dim.index()] -= 1;
                }
                registered = new.map(|dim| {
                    let foreign = self.take_foreign(dim, report.id);
                    let order = self.next_registration(dim);
                    foreign.map_or(order, |r| r.order)
                });
            }
            match found {
                Ok(index) => {
                    let entry = &mut self.entries[index];
                    if report.loud || entry.beacon.is_none() {
                        entry.version = version;
                    }
                    if report.registration == Some(true) {
                        entry.refreshed = version;
                    }
                    entry.beacon = report.beacon;
                    if entry.beacon.is_none() {
                        entry.registered_or_gone = now;
                    } else if let Some(order) = registered {
                        entry.registered_or_gone = order;
                    }
                }
                Err(index) => self.entries.insert(
                    index,
                    Entry {
                        id: report.id,
                        version,
                        refreshed: if report.registration == Some(true) {
                            version
                        } else {
                            0
                        },
                        beacon: report.beacon,
                        registered_or_gone: registered.unwrap_or(now),
                    },
                ),
            }
        }
        self.purge(now);
    }

    /// 玩家离开了（下线、去看片尾）：条目变墓碑，接收方据此断开。
    ///
    /// A player left (disconnected, went to the credits): the entry becomes a
    /// tombstone and receivers disconnect from it.
    pub(crate) fn remove(&mut self, id: i32, now: u64) {
        if let Ok(index) = self.find(id)
            && self.entries[index].beacon.is_some()
        {
            self.stamp += 1;
            if self.foreign.is_some()
                && let Some(beacon) = self.entries[index].beacon.clone()
            {
                self.take_foreign(beacon.dim, id);
                self.detach(id, &beacon);
            }
            let entry = &mut self.entries[index];
            entry.version = self.stamp;
            if let Some(beacon) = entry.beacon.take()
                && beacon.transmitting
            {
                self.sizes[beacon.dim.index()] -= 1;
            }
            entry.registered_or_gone = now;
        }
        self.purge(now);
    }

    fn purge(&mut self, now: u64) {
        self.entries.retain(|entry| {
            entry.beacon.is_some() || now.saturating_sub(entry.registered_or_gone) < TOMBSTONE_TICKS
        });
    }

    /// 这名玩家现在的发射方状态（墓碑和不在表里都是 `None`）。
    ///
    /// This player's current transmitter state (`None` for a tombstone or absence).
    #[cfg(test)]
    fn beacon(&self, id: i32) -> Option<&Beacon> {
        self.find(id)
            .ok()
            .and_then(|index| self.entries[index].beacon.as_ref())
    }
}

/// 一条连接：官方 `EntityBlockConnection` / `EntityChunkConnection` /
/// `EntityAzimuthConnection`，连同建立时的图标和发射方的 UUID（断开时要用）。
///
/// One connection: official `EntityBlockConnection`, `EntityChunkConnection` or
/// `EntityAzimuthConnection`, with the icon it was made with and the
/// transmitter's UUID (needed to disconnect).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Connection {
    uuid: Uuid,
    icon: Icon,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Block(BlockPos),
    Chunk(ChunkPos),
    Azimuth(f32),
}

impl Connection {
    fn shape(&self) -> WaypointShape {
        match self.kind {
            Kind::Block(pos) => WaypointShape::Vec3i {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
            Kind::Chunk(pos) => WaypointShape::Chunk { x: pos.x, z: pos.z },
            Kind::Azimuth(angle) => WaypointShape::Azimuth(angle),
        }
    }

    fn packet(&self, operation: WaypointOperation) -> TrackedWaypoint<'_> {
        TrackedWaypoint {
            operation,
            id: WaypointId::Uuid(self.uuid),
            icon: self.icon.packet(),
            shape: self.shape(),
        }
    }
}

/// 接收方这一刻的活数据（只在他所在的岛上有）。
///
/// The receiver's live state this tick (only on the island holding them).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Receiver {
    id: PlayerId,
    dim: DimId,
    position: Vec3,
    view: Option<ChunkView>,
    receive_range: f64,
    spectator: bool,
    sees_hidden: bool,
}

impl Receiver {
    fn of(player: &Player) -> Self {
        Self::with_range(
            player,
            player.attributes.value(attribute::WAYPOINT_RECEIVE_RANGE),
        )
    }

    fn with_range(player: &Player, receive_range: f64) -> Self {
        Self {
            id: player.id,
            dim: player.dim,
            position: player.position(),
            view: player.chunks.view(),
            receive_range,
            spectator: player.game_mode == GameMode::Spectator,
            sees_hidden: player.sees_hidden(),
        }
    }

    /// 官方 `ServerPlayer.isReceivingWaypoints`。
    fn receiving(&self) -> bool {
        self.receive_range > 0.0
    }

    /// 官方 `WaypointTransmitter.isChunkVisible`：`ChunkTrackingView.isInViewDistance`，
    /// 还没有视图时（`ChunkTrackingView.EMPTY`）一律看不见。
    ///
    /// Official `WaypointTransmitter.isChunkVisible`; with no view yet
    /// (`ChunkTrackingView.EMPTY`) nothing is visible.
    fn sees_chunk(&self, chunk: ChunkPos) -> bool {
        self.view
            .is_some_and(|view| view.is_in_view_distance(chunk))
    }

    /// 接收方的哪些变化要和全部发射方重算（官方 `updatePlayer` 的触发点：位置、
    /// `ServerChunkCache.move` 之后的视图、接收距离、换维度）。
    ///
    /// The receiver changes that re-evaluate every transmitter (vanilla's
    /// `updatePlayer` triggers: position, the view after `ServerChunkCache.move`,
    /// the receive range, a dimension change).
    fn key(&self) -> ReceiverKey {
        ReceiverKey {
            dim: self.dim,
            position: self.position,
            view: self.view,
            receive_range: self.receive_range,
            sees_hidden: self.sees_hidden,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ReceiverKey {
    dim: DimId,
    position: Vec3,
    view: Option<ChunkView>,
    receive_range: f64,
    sees_hidden: bool,
}

/// 官方 `Entity.distanceTo`：三轴差先转 f32 再开方。
///
/// Official `Entity.distanceTo`: each axis delta narrowed to f32, then the root.
fn distance(source: Vec3, receiver: Vec3) -> f32 {
    let dx = (source.x - receiver.x) as f32;
    let dy = (source.y - receiver.y) as f32;
    let dz = (source.z - receiver.z) as f32;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// 官方 `WaypointTransmitter.doesSourceIgnoreReceiver`。玩家不能骑在玩家身上，
/// `hasIndirectPassenger` 恒假。
///
/// Official `WaypointTransmitter.doesSourceIgnoreReceiver`. A player cannot ride a
/// player, so `hasIndirectPassenger` is always false.
fn ignores(source: &Beacon, receiver: &Receiver) -> bool {
    if source.visibility == Visibility::Veiled && !receiver.sees_hidden {
        return true;
    }
    if receiver.spectator {
        return false;
    }
    if match &source.visibility {
        Visibility::Normal | Visibility::Veiled => false,
        Visibility::Spectator => true,
        Visibility::Passengers(players) => players.contains(&receiver.id.0),
    } {
        return true;
    }
    let range = source.transmit_range.min(receiver.receive_range);
    f64::from(distance(source.position, receiver.position)) >= range
}

/// 官方 `WaypointTransmitter.isReallyFar`。
fn really_far(source: &Beacon, receiver: &Receiver) -> bool {
    distance(source.position, receiver.position) > REALLY_FAR_DISTANCE
}

/// 官方 `EntityAzimuthConnection` 的角度：`(receiver - source).rotateClockwise90()` 的
/// `Mth.atan2(z, x)`，转 float。`rotateClockwise90` 是 `(-z, y, x)`。
///
/// The angle of official `EntityAzimuthConnection`: `Mth.atan2(z, x)` of
/// `(receiver - source).rotateClockwise90()`, as a float; the rotation is `(-z, y, x)`.
fn azimuth(source: &Beacon, receiver: &Receiver) -> f32 {
    let dx = receiver.position.x - source.position.x;
    let dz = receiver.position.z - source.position.z;
    mc_bamboo_core::mth::atan2(dx, -dz) as f32
}

/// 官方 `LivingEntity.makeWaypointConnectionWith`（就绪、不是自己已经在调用方查过）。
///
/// Official `LivingEntity.makeWaypointConnectionWith` (readiness and self were
/// checked by the caller).
fn make(source: &Beacon, receiver: &Receiver) -> Option<Connection> {
    if ignores(source, receiver) {
        return None;
    }
    let kind = if really_far(source, receiver) {
        Kind::Azimuth(azimuth(source, receiver))
    } else if !receiver.sees_chunk(source.chunk()) {
        Kind::Chunk(source.chunk())
    } else {
        Kind::Block(source.block())
    };
    Some(Connection {
        uuid: source.uuid,
        icon: source.icon.clone(),
        kind,
    })
}

fn manhattan(a: BlockPos, b: BlockPos) -> i64 {
    (i64::from(a.x) - i64::from(b.x)).abs()
        + (i64::from(a.y) - i64::from(b.y)).abs()
        + (i64::from(a.z) - i64::from(b.z)).abs()
}

fn chessboard(a: ChunkPos, b: ChunkPos) -> i64 {
    (i64::from(a.x) - i64::from(b.x))
        .abs()
        .max((i64::from(a.z) - i64::from(b.z)).abs())
}

/// 三种连接的 `isBroken`。
///
/// The three connections' `isBroken`.
fn is_broken(connection: &Connection, source: &Beacon, receiver: &Receiver) -> bool {
    match connection.kind {
        Kind::Block(last) => manhattan(last, source.block()) > 1 || ignores(source, receiver),
        Kind::Chunk(last) => {
            chessboard(last, source.chunk()) > 1
                || ignores(source, receiver)
                || receiver.sees_chunk(last)
        }
        Kind::Azimuth(_) => {
            ignores(source, receiver)
                || receiver.sees_chunk(source.chunk())
                || !really_far(source, receiver)
        }
    }
}

/// 三种连接的 `update`：要发 UPDATE 时返回新的状态。
///
/// The three connections' `update`: the new state when an UPDATE is due.
fn updated(connection: &Connection, source: &Beacon, receiver: &Receiver) -> Option<Kind> {
    match connection.kind {
        Kind::Block(last) => {
            let now = source.block();
            (manhattan(now, last) > 0).then_some(Kind::Block(now))
        }
        Kind::Chunk(last) => {
            let now = source.chunk();
            (chessboard(now, last) > 0).then_some(Kind::Chunk(now))
        }
        Kind::Azimuth(last) => {
            let now = azimuth(source, receiver);
            ((now - last).abs() > AZIMUTH_STEP).then_some(Kind::Azimuth(now))
        }
    }
}

/// 一对（接收方，发射方）评估之后要做的事。
///
/// What evaluating one (receiver, transmitter) pair asks for.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Keep,
    /// `connect()`：发 TRACK，记下新连接。
    Track(Connection),
    /// `update()`：发 UPDATE，连接换成新状态。
    Update(Connection),
    /// `disconnect()`：发 UNTRACK，删掉连接。
    Untrack,
}

/// 官方 `createConnection` / `updateConnection`，加上「发射方不在集合里、换了维度、走了、
/// 没就绪，接收方不收」时的 `untrackWaypoint` / `removePlayer`。规则开关由调用方管。
///
/// Official `createConnection` / `updateConnection`, plus the `untrackWaypoint` /
/// `removePlayer` cases (transmitter not in the set, other dimension, gone, not
/// ready; receiver not receiving). The game rule is the caller's business.
fn step(existing: Option<&Connection>, source: Option<&Beacon>, receiver: &Receiver) -> Step {
    connection_step(existing, source, receiver, true)
}

fn connection_step(
    existing: Option<&Connection>,
    source: Option<&Beacon>,
    receiver: &Receiver,
    remake_icon: bool,
) -> Step {
    let eligible = source.filter(|source| {
        source.transmitting && source.ready && source.dim == receiver.dim && receiver.receiving()
    });
    let Some(source) = eligible else {
        return if existing.is_some() {
            Step::Untrack
        } else {
            Step::Keep
        };
    };
    match existing {
        // `remakeConnections`：队伍颜色变了，图标跟着变，重连。
        // `remakeConnections`: the team colour changed the icon, so reconnect.
        Some(connection)
            if (!remake_icon || connection.icon == source.icon)
                && !is_broken(connection, source, receiver) =>
        {
            match updated(connection, source, receiver) {
                Some(kind) => Step::Update(Connection {
                    kind,
                    ..connection.clone()
                }),
                None => Step::Keep,
            }
        }
        Some(_) => match make(source, receiver) {
            Some(connection) => Step::Track(connection),
            None => Step::Untrack,
        },
        None => match make(source, receiver) {
            Some(connection) => Step::Track(connection),
            None => Step::Keep,
        },
    }
}

/// 一名玩家的定位栏状态，跟着玩家在岛之间搬。
///
/// A player's locator bar state; it moves with the player between islands.
#[derive(Debug, Default)]
pub(crate) struct WaypointState {
    /// 读档时的 `locator_bar_icon`（没有队伍颜色）。
    ///
    /// The `locator_bar_icon` loaded from the save (without the team colour).
    pub(crate) icon: Icon,
    /// 作为发射方最后一次报给主控的状态。
    ///
    /// The transmitter state last reported to the master.
    reported: Option<Beacon>,
    registered: bool,
    ranges: Option<(Range, Range)>,
    refresh_receiver: bool,
    /// 作为接收方的连接，按发射方编号。
    ///
    /// The receiver's connections, by transmitter.
    connections: BTreeMap<i32, Connection>,
    /// 上次全量重算时的接收方状态。
    ///
    /// The receiver state at the last full pass.
    last: Option<ReceiverKey>,
    /// 处理到的板的戳。
    ///
    /// The board stamp processed up to.
    seen: u64,
    /// 上次看到的 `locator_bar` 规则。
    ///
    /// The `locator_bar` rule as last seen.
    enabled: bool,
    /// 这一刻刚重生（就绪从真变假）：官方旧的 `ServerPlayer` 被 `removePlayer`、新的被
    /// `addPlayer`，所以全部断开再重连。
    ///
    /// Respawned this tick (ready went from true to false): vanilla runs
    /// `removePlayer` on the old `ServerPlayer` and `addPlayer` on the new one,
    /// so everything disconnects and reconnects.
    respawned: bool,
}

impl WaypointState {
    /// 断开这名玩家作为接收方的全部连接，每条发一个 UNTRACK（官方 `breakAllConnections` /
    /// `removePlayer` 的那一行）。
    ///
    /// Disconnect every connection of this receiver with one UNTRACK each (a
    /// row of vanilla `breakAllConnections` / `removePlayer`).
    fn disconnect_all(&mut self, exit: &mut Exit<'_>, id: PlayerId) {
        for (_, connection) in std::mem::take(&mut self.connections) {
            exit.send(id, &TrackedWaypoint::untrack(connection.uuid));
        }
    }

    /// 玩家离开所在的维度去看片尾（官方 `removePlayer`）：自己的连接全部断开；作为发射方由
    /// 主控从板上拿掉，所以回来时重报一次、和全部发射方重算。
    ///
    /// The player leaves the level for the credits (vanilla `removePlayer`):
    /// every own connection is dropped; the master takes the transmitter off the
    /// board, so on return it is reported again and every transmitter re-evaluated.
    pub(crate) fn leave(&mut self, links: &mut Links, id: PlayerId) {
        self.disconnect_all(&mut Exit::Table(links), id);
        self.reported = None;
        self.ranges = None;
        self.registered = false;
        self.refresh_receiver = false;
        self.last = None;
    }

    /// 测试用：这名玩家作为接收方连着哪些发射方。
    #[cfg(test)]
    pub(crate) fn connected(&self) -> Vec<PlayerId> {
        self.connections.keys().copied().map(PlayerId).collect()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Range {
    value: f64,
    version: u64,
}

impl Range {
    fn of(attributes: &mc_bamboo_blocks::entity::mob::attributes::Attributes, id: i32) -> Self {
        attributes.get(id).map_or_else(Self::default, |a| Self {
            value: a.value(),
            version: a.sync_version,
        })
    }
}

fn player_ranges(player: &Player) -> (Range, Range) {
    (
        Range::of(&player.attributes, attribute::WAYPOINT_TRANSMIT_RANGE),
        Range::of(&player.attributes, attribute::WAYPOINT_RECEIVE_RANGE),
    )
}

impl WaypointState {
    fn observe_ranges(&mut self, tx: Range, rx: Range) -> Option<bool> {
        let Some((old_tx, old_rx)) = self.ranges.replace((tx, rx)) else {
            self.registered = tx.value > 0.0 && rx.value > 0.0;
            return None;
        };
        let mut registration = None;
        if rx != old_rx {
            self.refresh_receiver = rx.value > 0.0;
            if rx.value <= 0.0 || tx.value > 0.0 {
                self.registered = rx.value > 0.0;
                registration = Some(self.registered);
            }
        }
        if tx != old_tx {
            self.registered = tx.value > 0.0;
            registration = Some(self.registered);
        }
        registration
    }
}

fn beacon_of(player: &Player, scoreboard: &Scoreboard, teams: bool, transmit_range: f64) -> Beacon {
    let base = &player.waypoints.icon;
    let color = base.color.or_else(|| {
        if teams {
            scoreboard.team_color_of(&player.name).map(team_rgb)
        } else {
            None
        }
    });
    Beacon {
        uuid: player.uuid,
        dim: player.dim,
        position: player.position(),
        transmit_range,
        transmitting: player.waypoints.registered,
        visibility: if player.quiet() {
            Visibility::Veiled
        } else if player.game_mode == GameMode::Spectator {
            Visibility::Spectator
        } else {
            Visibility::Normal
        },
        // 官方 `firstTick` 在实体第一次 tick 完才清；进服那一刻玩家段已经数过一次。
        // Vanilla clears `firstTick` after the entity's first tick; the join
        // tick's player segment has already counted one.
        ready: player.entity_ticks >= 2,
        icon: Icon {
            style: base.style.clone(),
            color,
        },
    }
}

/// 队伍变更后重建在线成员的定位栏连接，包括图标未变的连接。
/// Remake online members' locator connections on team changes, even with the same icon.
pub(crate) fn remake_team_member(region: &mut Region, scoreboard: &Scoreboard, name: &str) {
    if region.links.muted() || !region.global.rules.bool(gamerules::LOCATOR_BAR) {
        return;
    }
    let Some(player) = region
        .players
        .values_mut()
        .find(|player| player.name.eq_ignore_ascii_case(name))
    else {
        return;
    };
    let id = player.id;
    let beacon = beacon_of(
        player,
        scoreboard,
        scoreboard.team_count() != 0,
        player_ranges(player).0.value,
    );
    player.waypoints.reported = Some(beacon.clone());
    region.team_waypoints.push(Report {
        id: id.0,
        beacon: Some(beacon.clone()),
        loud: true,
        registration: None,
        label: None,
    });
    remake_member_connections(region, id, &beacon);
    region
        .links
        .fan_out_ordered(|| Arc::new(move |r| remake_member_connections(r, id, &beacon)));
}

fn remake_member_connections(region: &mut Region, id: PlayerId, beacon: &Beacon) {
    let mut out = Out::new(&mut region.links);
    for player in region
        .players
        .values_mut()
        .filter(|p| p.id != id && p.dim == beacon.dim)
    {
        let receiver = Receiver::of(player);
        let connection = (beacon.ready && receiver.receiving())
            .then(|| make(beacon, &receiver))
            .flatten();
        let step = connection.map_or(Step::Untrack, Step::Track);
        apply(
            &mut player.waypoints.connections,
            &mut out,
            player.id,
            id.0,
            step,
        );
    }
}

fn mob_icon(mob: &mc_bamboo_blocks::entity::mob::Mob) -> Icon {
    mob.passthrough
        .iter()
        .find(|(k, _)| k == "locator_bar_icon")
        .map(|(_, tag)| read_icon(tag))
        .unwrap_or_default()
}

/// 已显式修改的生物发射方及其上次刷新时的属性版本。
/// A modified mob transmitter and the attribute version at its last refresh.
#[derive(Debug)]
pub(crate) struct MobRegistration {
    foreign: bool,
    beacon: Beacon,
    version: u64,
}

/// 属性命令首次启用生物发射方时，保存刷新前的范围。 / Save the old range before enabling a mob transmitter.
pub(crate) fn observe_mob_range(region: &mut Region, uid: i32) {
    if let std::collections::btree_map::Entry::Vacant(entry) = region.mob_waypoints.entry(uid)
        && let Some(row) = mob_beacon(&region.entities, uid, region.dim, &region.global.scoreboard)
    {
        entry.insert(row);
    }
}

fn mob_beacon(
    entities: &mc_bamboo_blocks::entity::EntityStore,
    uid: i32,
    dim: DimId,
    scoreboard: &Scoreboard,
) -> Option<MobRegistration> {
    use mc_bamboo_blocks::entity::KindState;
    let row = entities.row_at(entities.row_of(uid)?)?;
    let KindState::Mob(mob) = &row.state.kind else {
        return None;
    };
    if row.public.removed {
        return None;
    }
    let uuid = Uuid::from_bytes(row.public.uuid);
    let mut icon = mob_icon(mob);
    if icon.color.is_none() && scoreboard.team_count() != 0 {
        icon.color = scoreboard.team_color_of(&uuid.to_string()).map(team_rgb);
    }
    let range = Range::of(&mob.attributes, attribute::WAYPOINT_TRANSMIT_RANGE);
    Some(MobRegistration {
        foreign: false,
        version: range.version,
        beacon: Beacon {
            uuid,
            dim,
            position: row.public.position,
            transmit_range: range.value,
            transmitting: range.value > 0.0,
            visibility: Visibility::for_mob(entities, &row.public.passengers),
            ready: !row.state.first_tick,
            icon,
        },
    })
}

/// 在所借的岛上撤销连接、修改图标，再立即建立连接。
///
/// Disconnect, change the icon, and reconnect while the affected islands are lent.
pub(crate) fn modify(
    global: &mut crate::global::Global,
    world: &mut crate::command::CommandWorld<'_>,
    target: crate::command::source::Entity,
    change: impl FnOnce(&mut Icon),
) -> bool {
    use crate::command::source::Entity;
    let uid = match target {
        Entity::Player(id) => id.0,
        Entity::World(uid) => uid,
    };
    let owner = world.region_of(target);
    if matches!(target, Entity::World(_))
        && owner
            .entities
            .public_at(uid)
            .and_then(|p| p.kind.mob_type())
            .is_none()
    {
        return false;
    }
    let level = world.dim;
    {
        let region = &mut **world;
        let mut out = Out::new(&mut region.links);
        for p in region.players.values_mut().filter(|p| p.dim == level) {
            apply(
                &mut p.waypoints.connections,
                &mut out,
                p.id,
                uid,
                Step::Untrack,
            );
        }
    }
    let owner = world.region_of(target);
    let (beacon, color) = match target {
        Entity::Player(id) => {
            let Some(player) = owner.players.get_mut(&id) else {
                return false;
            };
            change(&mut player.waypoints.icon);
            let (tx, rx) = player_ranges(player);
            if player.waypoints.ranges.is_none() {
                player.waypoints.observe_ranges(tx, rx);
            }
            if player.dim == level {
                player.waypoints.registered = true;
            }
            let beacon = beacon_of(
                player,
                &owner.global.scoreboard,
                owner.global.scoreboard.team_count() > 0,
                tx.value,
            );
            player.waypoints.reported = Some(beacon.clone());
            (beacon, player.waypoints.icon.color)
        }
        Entity::World(uid) => {
            let color = owner
                .entities
                .with_mut(uid, |entity| {
                    let mob = entity.kind.mob_mut()?;
                    let mut icon = mob_icon(mob);
                    change(&mut icon);
                    mob.passthrough.retain(|(k, _)| k != "locator_bar_icon");
                    if let Some(tag) = icon.save() {
                        mob.passthrough.push(("locator_bar_icon".to_owned(), tag));
                    }
                    icon.color
                })
                .flatten();
            let Some(mut row) =
                mob_beacon(&owner.entities, uid, owner.dim, &owner.global.scoreboard)
            else {
                return false;
            };
            if let Some(old) = owner.mob_waypoints.get(&uid) {
                row.foreign = old.foreign;
                row.version = old.version;
                row.beacon.transmitting = old.beacon.transmitting;
            }
            row.foreign |= owner.dim != level;
            row.beacon.transmitting |= owner.dim == level;
            let beacon = row.beacon.clone();
            owner.mob_waypoints.insert(uid, row);
            (beacon, color)
        }
    };
    let local = beacon.dim == level;
    global.apply_waypoints(vec![Report {
        id: uid,
        beacon: Some(beacon.clone()),
        loud: local,
        registration: None,
        label: None,
    }]);
    let board = global.waypoint_board_mut();
    board.refresh_labels(uid, owner, target, &beacon, color);
    if local {
        board.reorder(uid);
    } else if let Some(name) = Name::of(owner, target) {
        board.register_foreign(level, uid, &beacon, name, color);
    }
    let beacon = Beacon {
        dim: level,
        transmitting: true,
        ..beacon
    };
    let snapshot = global.waypoint_board();
    for dim in DimId::ALL {
        if let Some(region) = world.region_mut(dim) {
            region.global.waypoints = Arc::clone(&snapshot);
        }
    }
    let region = &mut **world;
    if region.global.rules.bool(gamerules::LOCATOR_BAR) {
        let mut out = Out::new(&mut region.links);
        for p in region.players.values_mut().filter(|p| p.dim == level) {
            let receiver = Receiver::of(p);
            evaluate(
                &mut p.waypoints.connections,
                &mut out,
                &receiver,
                uid,
                Some(&beacon),
            );
        }
    }
    true
}

/// 定位栏的包写去哪里。 / Where the locator bar's packets go.
enum Exit<'a> {
    Table(&'a mut Links),
    /// 并行更新时这条线程正在处理的那名接收方自己的出口；没有链路时是 `None`。
    /// The outlet of the receiver this thread is updating; `None` without a link.
    Own(Option<Outlet<'a>>),
}

impl Exit<'_> {
    fn send(&mut self, to: PlayerId, packet: &TrackedWaypoint<'_>) {
        match self {
            Self::Table(links) => links.send(to, packet),
            Self::Own(Some(outlet)) if outlet.id() == to => outlet.send(packet),
            Self::Own(_) => {}
        }
    }

    fn send_encoded(&mut self, to: PlayerId, frames: &[u8]) {
        match self {
            Self::Table(links) => links.send_encoded(to, frames),
            Self::Own(Some(outlet)) if outlet.id() == to => outlet.send_encoded(frames),
            Self::Own(_) => {}
        }
    }
}

/// 定位栏的发包出口。方块、区块两种连接的 TRACK / UPDATE 和 UNTRACK 只由发射方决定，
/// 一刻里同一个发射方动了，许多接收方收到的是同一个包：第一次编码成完整的帧记下来，之后
/// 原样照抄这些字节（投递规则和 [`Links::send`] 相同）。方位角的包每名接收方各不相同，
/// 直接编码。只活一刻（或一条命令），不跨刻保留。
///
/// The locator bar's packet outlet. TRACK / UPDATE of block and chunk
/// connections and UNTRACK depend only on the transmitter, so when one moves,
/// many receivers get the same packet in the same tick: the first encoding is
/// kept as a whole frame and later sends copy those bytes (with the delivery
/// rules of [`Links::send`]). Azimuth packets differ per receiver and are
/// encoded directly. Lives for one tick (or one command).
pub(crate) struct Out<'a> {
    exit: Exit<'a>,
    frames: Vec<u8>,
    /// 按 UUID 升序。 / Sorted by UUID.
    memo: Vec<Encoded>,
    /// 攒着、还没交给链路的帧和它们的接收方。 / Gathered frames and their receiver.
    pending: Vec<u8>,
    pending_to: Option<PlayerId>,
}

/// 编码过的一个包：决定字节的全部内容，和它在 [`Out::frames`] 里的位置。
///
/// One encoded packet: everything its bytes depend on, and where it sits in
/// [`Out::frames`].
struct Encoded {
    uuid: Uuid,
    operation: WaypointOperation,
    /// UNTRACK 是 `None`（缺省图标、空形状）。 / `None` for UNTRACK.
    shape: Option<(Kind, Icon)>,
    start: usize,
    end: usize,
}

impl<'a> Out<'a> {
    pub(crate) fn new(links: &'a mut Links) -> Self {
        Self::with_exit(Exit::Table(links))
    }

    fn with_exit(exit: Exit<'a>) -> Self {
        Self {
            exit,
            frames: Vec::new(),
            memo: Vec::new(),
            pending: Vec::new(),
            pending_to: None,
        }
    }

    /// 把攒着的帧交给链路。 / Hand the gathered frames to the links.
    fn flush(&mut self) {
        if let Some(to) = self.pending_to.take()
            && !self.pending.is_empty()
        {
            self.exit.send_encoded(to, &self.pending);
        }
        self.pending.clear();
    }

    /// 接下来的接收方用自己的出口；前一名的先交出去。
    /// Switch to the next receiver's own outlet, handing over the previous one's frames.
    fn switch(&mut self, outlet: Option<Outlet<'a>>) {
        self.flush();
        self.exit = Exit::Own(outlet);
    }

    /// 接下来写给 `to`：换人时先交出前一名接收方的。 / Next frames go to `to`.
    fn target(&mut self, to: PlayerId) {
        if self.pending_to != Some(to) {
            self.flush();
            self.pending_to = Some(to);
        }
    }

    /// 编码不出来的包照原路走（`Links::send` 踢掉这名玩家），在它之前攒着的先交出去。
    ///
    /// A packet that cannot be encoded takes the usual path (`Links::send`
    /// kicks the player), after the frames gathered before it.
    fn send_directly(&mut self, to: PlayerId, packet: &TrackedWaypoint<'_>) {
        self.flush();
        self.exit.send(to, packet);
    }

    fn connection(&mut self, to: PlayerId, connection: &Connection, operation: WaypointOperation) {
        if matches!(connection.kind, Kind::Azimuth(_)) {
            self.target(to);
            let packet = connection.packet(operation);
            let start = self.pending.len();
            if mc_bamboo_protocol::frame::append_frame(&mut self.pending, &packet).is_err() {
                self.pending.truncate(start);
                self.send_directly(to, &packet);
            }
            return;
        }
        let shape = (connection.kind, connection.icon.clone());
        self.send(to, connection.uuid, operation, Some(shape), || {
            connection.packet(operation)
        });
    }

    fn untrack(&mut self, to: PlayerId, uuid: Uuid) {
        self.send(to, uuid, WaypointOperation::Untrack, None, || {
            TrackedWaypoint::untrack(uuid)
        });
    }

    fn send<'p>(
        &mut self,
        to: PlayerId,
        uuid: Uuid,
        operation: WaypointOperation,
        shape: Option<(Kind, Icon)>,
        packet: impl FnOnce() -> TrackedWaypoint<'p>,
    ) {
        let at = self.memo.partition_point(|encoded| encoded.uuid < uuid);
        let found = self.memo[at..]
            .iter()
            .take_while(|encoded| encoded.uuid == uuid)
            .find(|encoded| encoded.operation == operation && encoded.shape == shape);
        if let Some(encoded) = found {
            let (start, end) = (encoded.start, encoded.end);
            self.target(to);
            self.pending.extend_from_slice(&self.frames[start..end]);
            return;
        }
        let packet = packet();
        let start = self.frames.len();
        if mc_bamboo_protocol::frame::append_frame(&mut self.frames, &packet).is_err() {
            self.frames.truncate(start);
            self.send_directly(to, &packet);
            return;
        }
        let end = self.frames.len();
        self.memo.insert(
            at,
            Encoded {
                uuid,
                operation,
                shape,
                start,
                end,
            },
        );
        self.target(to);
        self.pending.extend_from_slice(&self.frames[start..end]);
    }
}

impl Drop for Out<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

fn apply(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: PlayerId,
    transmitter: i32,
    step: Step,
) {
    match step {
        Step::Keep => {}
        Step::Track(connection) => {
            out.connection(receiver, &connection, WaypointOperation::Track);
            connections.insert(transmitter, connection);
        }
        Step::Update(connection) => {
            out.connection(receiver, &connection, WaypointOperation::Update);
            connections.insert(transmitter, connection);
        }
        Step::Untrack => {
            if let Some(connection) = connections.remove(&transmitter) {
                out.untrack(receiver, connection.uuid);
            }
        }
    }
}

fn evaluate(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: &Receiver,
    transmitter: i32,
    source: Option<&Beacon>,
) {
    if transmitter == receiver.id.0 {
        return;
    }
    // 连着的那条就地更新，不再为 UPDATE 查第二遍。
    // An existing connection is updated in place, without a second lookup.
    if let Some(existing) = connections.get_mut(&transmitter) {
        match step(Some(existing), source, receiver) {
            Step::Keep => {}
            Step::Update(connection) => {
                out.connection(receiver.id, &connection, WaypointOperation::Update);
                *existing = connection;
            }
            decided => apply(connections, out, receiver.id, transmitter, decided),
        }
        return;
    }
    let decided = step(None, source, receiver);
    apply(connections, out, receiver.id, transmitter, decided);
}

fn reconnect(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: &Receiver,
    id: i32,
    beacon: Option<&Beacon>,
) {
    if id != receiver.id.0 {
        let decided = match step(None, beacon, receiver) {
            Step::Track(connection) => Step::Track(connection),
            _ => Step::Untrack,
        };
        apply(connections, out, receiver.id, id, decided);
    }
}

fn evaluate_entry(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: &Receiver,
    entry: &Entry,
    board: &WaypointBoard,
    seen: u64,
    refresh_receiver: bool,
) {
    if let Some(rows) = &board.foreign {
        if rows.contains_key(&(entry.id, receiver.dim)) {
            return;
        }
        if !refresh_receiver
            && entry.refreshed <= seen
            && let Some(beacon) = &entry.beacon
            && let Some(connection) = connections.get(&entry.id)
            && connection.icon != beacon.icon
            && rows
                .range((entry.id, DimId::Overworld)..=(entry.id, DimId::End))
                .any(|(_, row)| row.matches_live_icon(beacon))
        {
            let decided = connection_step(Some(connection), Some(beacon), receiver, false);
            apply(connections, out, receiver.id, entry.id, decided);
            return;
        }
    }
    if refresh_receiver || entry.refreshed > seen {
        reconnect(connections, out, receiver, entry.id, entry.beacon.as_ref());
        return;
    }
    evaluate(connections, out, receiver, entry.id, entry.beacon.as_ref());
}

/// 岛每刻在玩家段跑一次：算本岛玩家的发射方状态、把变化记进 `reports`（交回时主控并进板），
/// 再按板更新本岛每名接收方的连接。
///
/// 发射方一律从板上读，本岛的也一样：发射方的变化下一刻才到接收方，不论两人在不在同一个岛上，
/// 所以多岛和单岛发出的包逐字节相同（玩家感觉不到这一刻）。
///
/// Runs once per island tick in the player segment: compute the island's
/// transmitter states, record the changes in `reports` (folded into the board
/// at hand-back), then update every local receiver against the board.
/// Transmitters are always read from the board, the island's own included: a
/// transmitter's change reaches receivers next tick whether or not they share an
/// island, so several islands send exactly the bytes one island would (a tick
/// nobody can notice).
///
/// 接收方多时分给 `workers`：每名接收方只读板，只改自己的连接、只写自己的缓冲。
/// With many receivers they are shared among `workers`: each only reads the board, changes its
/// own connections and writes its own buffer.
pub(crate) fn tick_with(region: &mut Region, reports: &mut Vec<Report>, workers: Workers<'_>) {
    if !region.mob_waypoints.is_empty() {
        region.mob_waypoints.retain(|&uid, previous| {
            let label = if previous.foreign {
                region
                    .global
                    .waypoints
                    .changed_mob_label(&region.entities, uid)
            } else {
                None
            };
            let Some(mut row) =
                mob_beacon(&region.entities, uid, region.dim, &region.global.scoreboard)
            else {
                reports.push(Report {
                    id: uid,
                    beacon: None,
                    loud: true,
                    registration: None,
                    label,
                });
                return false;
            };
            let dirty = row.version != previous.version
                || row.beacon.transmit_range != previous.beacon.transmit_range;
            if !dirty {
                row.beacon.transmitting = previous.beacon.transmitting;
            }
            let change = classify(Some(&previous.beacon), &row.beacon);
            if change != Change::None || dirty || label.is_some() {
                row.foreign = previous.foreign;
                reports.push(Report {
                    id: uid,
                    beacon: Some(row.beacon.clone()),
                    loud: change == Change::Loud || dirty,
                    registration: dirty.then_some(row.beacon.transmitting),
                    label,
                });
                *previous = row;
            }
            true
        });
    }
    let Region {
        players,
        links,
        global,
        ..
    } = region;
    let enabled = global.rules.bool(gamerules::LOCATOR_BAR);
    let board = &global.waypoints;
    let scoreboard = &global.scoreboard;
    let teams = scoreboard.team_count() > 0;
    // 第一遍：发射方的变化，和接收方这一刻有没有事。
    // First pass: transmitter changes, and whether any receiver has work.
    let mut busy = false;
    for player in players.values_mut() {
        let (tx, rx) = player_ranges(player);
        if player
            .waypoints
            .reported
            .as_ref()
            .is_some_and(|b| b.dim != player.dim || (b.ready && player.entity_ticks < 2))
        {
            player.waypoints.ranges = None;
        }
        let registration = player.waypoints.observe_ranges(tx, rx);
        let beacon = beacon_of(player, scoreboard, teams, tx.value);
        let change = classify(player.waypoints.reported.as_ref(), &beacon);
        if change != Change::None || registration.is_some() {
            player.waypoints.respawned |= player
                .waypoints
                .reported
                .as_ref()
                .is_some_and(|old| old.ready && !beacon.ready);
            reports.push(Report {
                id: player.id.0,
                beacon: Some(beacon.clone()),
                loud: change == Change::Loud || registration.is_some(),
                registration,
                label: None,
            });
            player.waypoints.reported = Some(beacon);
        }
        let state = &player.waypoints;
        busy |= state.enabled != enabled
            || (enabled
                && (board.stamp > state.seen
                    || state.respawned
                    || state.refresh_receiver
                    || state.last != Some(Receiver::with_range(player, rx.value).key())));
    }
    if !busy {
        return;
    }
    let since = players
        .values()
        .map(|player| player.waypoints.seen)
        .min()
        .unwrap_or(board.stamp);
    let changed: Vec<&Entry> = if board.stamp > since {
        board
            .entries
            .iter()
            .filter(|entry| entry.version > since)
            .collect()
    } else {
        Vec::new()
    };
    // 第二遍：每名接收方。
    // Second pass: every receiver.
    if players.len() >= SHARED_RECEIVERS
        && let Some(outlets) = links.outlets()
    {
        let mut outlets = outlets.peekable();
        let mut receivers: Vec<(&mut Player, Option<Outlet<'_>>)> = players
            .values_mut()
            .map(|player| {
                while outlets.next_if(|outlet| outlet.id() < player.id).is_some() {}
                let own = outlets.next_if(|outlet| outlet.id() == player.id);
                (player.as_mut(), own)
            })
            .collect();
        workers.share(&mut receivers, SHARED_RECEIVERS, |receivers| {
            let mut out = Out::with_exit(Exit::Own(None));
            for (player, outlet) in receivers {
                out.switch(outlet.take());
                receive(player, &mut out, board, enabled, &changed);
            }
        });
        return;
    }
    let mut out = Out::new(links);
    for player in players.values_mut() {
        receive(player, &mut out, board, enabled, &changed);
    }
}

/// 接收方有这么多才分给工作池：一名接收方要看板上每一个发射方，人少时总共也只有几微秒。
///
/// How many receivers make sharing worthwhile: each looks at every transmitter on the board,
/// which with few players is only microseconds in total.
const SHARED_RECEIVERS: usize = 64;

/// 更新一名接收方的连接。`changed` 是板上有响亮变化、最落后的接收方还没看过的条目。
///
/// Update one receiver's connections. `changed` holds the entries with a loud change the
/// furthest-behind receiver has not seen.
fn receive(
    player: &mut Player,
    out: &mut Out<'_>,
    board: &WaypointBoard,
    enabled: bool,
    changed: &[&Entry],
) {
    let receiver = Receiver::with_range(
        player,
        player.waypoints.ranges.map_or(0.0, |(_, rx)| rx.value),
    );
    let state = &mut player.waypoints;
    if !enabled {
        state.respawned = false;
        // 官方 `breakAllConnections`：规则关掉的那一刻全部断开。
        // Vanilla `breakAllConnections`: everything disconnects when the rule goes off.
        if state.enabled {
            out.flush();
            state.disconnect_all(&mut out.exit, receiver.id);
            state.enabled = false;
        }
        state.seen = board.stamp;
        return;
    }
    let key = receiver.key();
    if std::mem::take(&mut state.respawned) {
        out.flush();
        state.disconnect_all(&mut out.exit, receiver.id);
        state.last = None;
    }
    // 规则刚打开（官方对每名玩家 `updatePlayer`）、刚重生（`addPlayer`）或者自己动了：
    // 和全部发射方重算。
    // The rule just came on (vanilla runs `updatePlayer` for everyone), the
    // receiver respawned (`addPlayer`) or moved: re-evaluate every transmitter.
    let refresh_receiver = std::mem::take(&mut state.refresh_receiver);
    let full = refresh_receiver || !state.enabled || state.last != Some(key);
    state.enabled = true;
    state.last = Some(key);
    if full {
        if board.foreign.is_none() && !refresh_receiver {
            full_pass_alongside(&mut state.connections, out, &receiver, board, state.seen);
        } else {
            full_pass(
                &mut state.connections,
                out,
                &receiver,
                board,
                state.seen,
                refresh_receiver,
            );
        }
    } else {
        for entry in changed {
            if entry.version > state.seen {
                evaluate_entry(
                    &mut state.connections,
                    out,
                    &receiver,
                    entry,
                    board,
                    state.seen,
                    false,
                );
            }
        }
    }
    state.seen = board.stamp;
}

/// 没有别处登记的发射方时的 [`full_pass`]：连接和板上的条目都按编号升序，并排走一遍，连着的
/// 就地更新，不为每个发射方各查一遍连接表。结果和发包先后跟 [`full_pass`] 完全一样。
///
/// [`full_pass`] without foreign registrations: connections and board entries are both sorted by
/// id, so walk them side by side and update connections in place instead of searching the
/// connection table for every transmitter. Outcome and packet order equal [`full_pass`].
fn full_pass_alongside(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: &Receiver,
    board: &WaypointBoard,
    seen: u64,
) {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    // 连着、板上却没有的发射方最后才断开，和 `full_pass` 的先后一致。
    // Connected transmitters missing from the board disconnect last, as in `full_pass`.
    let mut stale = Vec::new();
    let mut connected = connections.iter_mut().peekable();
    for entry in &board.entries {
        while let Some((&id, _)) = connected.next_if(|(id, _)| **id < entry.id) {
            stale.push(id);
        }
        let existing = connected
            .next_if(|(id, _)| **id == entry.id)
            .map(|(_, connection)| connection);
        if entry.id == receiver.id.0 {
            continue;
        }
        let source = entry.beacon.as_ref();
        let decided = if entry.refreshed > seen {
            match step(None, source, receiver) {
                Step::Track(connection) => Step::Track(connection),
                _ => Step::Untrack,
            }
        } else {
            step(existing.as_deref(), source, receiver)
        };
        match decided {
            Step::Keep => {}
            Step::Track(connection) => {
                out.connection(receiver.id, &connection, WaypointOperation::Track);
                match existing {
                    Some(existing) => *existing = connection,
                    None => added.push((entry.id, connection)),
                }
            }
            Step::Update(connection) => {
                out.connection(receiver.id, &connection, WaypointOperation::Update);
                match existing {
                    Some(existing) => *existing = connection,
                    None => added.push((entry.id, connection)),
                }
            }
            Step::Untrack => {
                if let Some(existing) = existing {
                    out.untrack(receiver.id, existing.uuid);
                    removed.push(entry.id);
                }
            }
        }
    }
    stale.extend(connected.map(|(&id, _)| id));
    for id in removed {
        connections.remove(&id);
    }
    connections.extend(added);
    for id in stale {
        evaluate(connections, out, receiver, id, None);
    }
}

/// 只用当前线程的 [`tick_with`]。 / [`tick_with`] on the current thread only.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn tick(region: &mut Region, reports: &mut Vec<Report>) {
    tick_with(region, reports, Workers::NONE);
}

/// 官方 `updatePlayer`：接收方和板上全部发射方重算一遍；连着、板上却已经没有的发射方（墓碑
/// 已经清掉）也断开。
///
/// Vanilla `updatePlayer`: the receiver against every transmitter on the board;
/// a connected transmitter no longer on it (its tombstone already cleared) is
/// disconnected too.
fn full_pass(
    connections: &mut BTreeMap<i32, Connection>,
    out: &mut Out<'_>,
    receiver: &Receiver,
    board: &WaypointBoard,
    seen: u64,
    refresh_receiver: bool,
) {
    for entry in &board.entries {
        evaluate_entry(
            connections,
            out,
            receiver,
            entry,
            board,
            seen,
            refresh_receiver,
        );
    }
    if let Some(rows) = &board.foreign {
        for (&(id, dim), row) in rows.iter() {
            if receiver.dim == dim && id != receiver.id.0 {
                let current = board
                    .find(id)
                    .ok()
                    .and_then(|i| board.entries[i].beacon.as_ref());
                let mut beacon = row.beacon(current).clone();
                beacon.dim = dim;
                beacon.transmitting = true;
                if refresh_receiver {
                    reconnect(connections, out, receiver, id, Some(&beacon));
                    continue;
                }
                let decided = connection_step(connections.get(&id), Some(&beacon), receiver, false);
                apply(connections, out, receiver.id, id, decided);
            }
        }
    }
    // 连着、板上却没有的发射方：连接和板上的条目都按编号升序，并排走一遍，不逐个二分查找；
    // 一个都没有时不分配。
    // Connected transmitters no longer on the board: connections and entries
    // are both sorted by id, so walk them side by side instead of a binary
    // search each; nothing is allocated when there are none.
    let mut stale = Vec::new();
    let mut entries = board.entries.iter().map(|entry| entry.id).peekable();
    for &id in connections.keys() {
        while entries.next_if(|&entry| entry < id).is_some() {}
        if entries.peek() != Some(&id) && board.foreign(receiver.dim, id).is_none() {
            stale.push(id);
        }
    }
    for id in stale {
        evaluate(connections, out, receiver, id, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECEIVER: PlayerId = PlayerId(1);

    fn beacon(x: f64, y: f64, z: f64) -> Beacon {
        Beacon {
            uuid: Uuid::from_u128(7),
            dim: DimId::Overworld,
            position: Vec3::new(x, y, z),
            transmit_range: 6.0e7,
            transmitting: true,
            visibility: Visibility::Normal,
            ready: true,
            icon: Icon::default(),
        }
    }

    fn receiver_at(x: f64, z: f64, view_distance: i32) -> Receiver {
        let position = Vec3::new(x, 64.0, z);
        Receiver {
            id: RECEIVER,
            dim: DimId::Overworld,
            position,
            view: Some(ChunkView {
                center: BlockPos::containing(position).chunk(),
                view_distance,
            }),
            receive_range: 6.0e7,
            spectator: false,
            sees_hidden: false,
        }
    }

    fn connected(step: Step) -> Connection {
        match step {
            Step::Track(connection) | Step::Update(connection) => connection,
            other => panic!("expected a connection, got {other:?}"),
        }
    }

    /// 记下每批字节的假连接。 / A fake connection recording every byte.
    #[derive(Clone, Default)]
    struct Recording(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl crate::inbound::PlayerSink for Recording {
        fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    /// [`Out`] 先编码再照抄，和每次直接 `Links::send` 逐字节相同：同一发射方的不同操作、
    /// 不同形状、不同图标不会串用；方位角和 UNTRACK 也一样。
    ///
    /// [`Out`] encoding once and copying matches a direct `Links::send` every
    /// time, byte for byte: different operations, shapes and icons of one
    /// transmitter never share bytes; azimuths and UNTRACK too.
    #[test]
    fn memoized_frames_match_direct_encoding() {
        let receivers: Vec<PlayerId> = (1..=4).map(PlayerId).collect();
        let red = Icon {
            style: Some(Arc::from("minecraft:bowtie")),
            color: Some(0xff_0000),
        };
        let connection = |uuid: u128, icon: &Icon, kind: Kind| Connection {
            uuid: Uuid::from_u128(uuid),
            icon: icon.clone(),
            kind,
        };
        let block = Kind::Block(BlockPos::new(3, 64, -9));
        let other_block = Kind::Block(BlockPos::new(3, 65, -9));
        let chunk = Kind::Chunk(ChunkPos::new(-2, 5));
        let sends: Vec<(Option<Connection>, WaypointOperation, u128)> = vec![
            (
                Some(connection(7, &Icon::default(), block)),
                WaypointOperation::Update,
                7,
            ),
            (
                Some(connection(7, &Icon::default(), block)),
                WaypointOperation::Track,
                7,
            ),
            (
                Some(connection(7, &red, block)),
                WaypointOperation::Update,
                7,
            ),
            (
                Some(connection(7, &Icon::default(), other_block)),
                WaypointOperation::Update,
                7,
            ),
            (
                Some(connection(7, &Icon::default(), chunk)),
                WaypointOperation::Update,
                7,
            ),
            (
                Some(connection(9, &Icon::default(), block)),
                WaypointOperation::Update,
                9,
            ),
            (
                Some(connection(9, &red, Kind::Azimuth(1.25))),
                WaypointOperation::Track,
                9,
            ),
            (
                Some(connection(9, &red, Kind::Azimuth(-0.5))),
                WaypointOperation::Update,
                9,
            ),
            (None, WaypointOperation::Untrack, 7),
            (None, WaypointOperation::Untrack, 9),
            (
                Some(connection(1, &red, chunk)),
                WaypointOperation::Track,
                1,
            ),
        ];
        let record = |memoized: bool| {
            let mut links = Links::default();
            let sinks: Vec<Recording> = receivers.iter().map(|_| Recording::default()).collect();
            for (&id, sink) in receivers.iter().zip(&sinks) {
                links.add(id, Box::new(sink.clone()));
            }
            {
                let mut out = Out::new(&mut links);
                for &to in &receivers {
                    for (connection, operation, uuid) in &sends {
                        match (connection, memoized) {
                            (Some(connection), true) => out.connection(to, connection, *operation),
                            (Some(connection), false) => {
                                out.exit.send(to, &connection.packet(*operation));
                            }
                            (None, true) => out.untrack(to, Uuid::from_u128(*uuid)),
                            (None, false) => out
                                .exit
                                .send(to, &TrackedWaypoint::untrack(Uuid::from_u128(*uuid))),
                        }
                    }
                }
                if memoized {
                    // 九个不同的非方位角包，每个只编码一次。
                    // Nine distinct non-azimuth packets, each encoded once.
                    assert_eq!(out.memo.len(), 9);
                }
            }
            links.flush();
            sinks
                .iter()
                .map(|sink| sink.0.lock().unwrap().clone())
                .collect::<Vec<_>>()
        };
        let direct = record(false);
        assert!(direct.iter().all(|bytes| !bytes.is_empty()));
        assert_eq!(record(true), direct);
    }

    /// 全量重算时，连着、板上却已经没有的发射方（墓碑已经清掉）按编号顺序各发一个 UNTRACK
    /// 断开；板上还有的照常评估。
    ///
    /// A full pass drops, in id order with one UNTRACK each, connected
    /// transmitters no longer on the board; those still on it are evaluated
    /// as usual.
    #[test]
    fn a_full_pass_drops_connections_missing_from_the_board_in_order() {
        let receiver = receiver_at(0.5, 0.5, 8);
        let beacon_of = |id: i32| Beacon {
            uuid: Uuid::from_u128(id as u128),
            ..beacon(f64::from(id) + 0.5, 64.0, 0.5)
        };
        let mut board = WaypointBoard::default();
        board.apply(
            [4, 8]
                .into_iter()
                .map(|id| Report {
                    id,
                    beacon: Some(beacon_of(id)),
                    loud: true,
                    registration: None,
                    label: None,
                })
                .collect(),
            0,
        );
        let mut connections = BTreeMap::new();
        for id in [3, 4, 6, 8, 9] {
            connections.insert(id, connected(step(None, Some(&beacon_of(id)), &receiver)));
        }
        let sink = Recording::default();
        let mut links = Links::default();
        links.add(RECEIVER, Box::new(sink.clone()));
        {
            let mut out = Out::new(&mut links);
            full_pass(&mut connections, &mut out, &receiver, &board, 0, false);
        }
        links.flush();
        assert_eq!(connections.keys().copied().collect::<Vec<_>>(), [4, 8]);
        let expected: Vec<u8> = [3, 6, 9]
            .into_iter()
            .flat_map(|id| {
                crate::links::encode_frames(&TrackedWaypoint::untrack(Uuid::from_u128(id)))
            })
            .collect();
        assert_eq!(*sink.0.lock().unwrap(), expected);
    }

    #[test]
    fn the_shape_follows_view_and_distance() {
        let receiver = receiver_at(0.5, 0.5, 4);
        // 视野里：方块坐标。
        let near = connected(step(None, Some(&beacon(20.7, 64.0, -3.2)), &receiver));
        assert_eq!(near.kind, Kind::Block(BlockPos::new(20, 64, -4)));
        // 视野外、332 格以内：区块。
        let middle = connected(step(None, Some(&beacon(200.0, 64.0, 0.0)), &receiver));
        assert_eq!(middle.kind, Kind::Chunk(ChunkPos::new(12, 0)));
        // 332 格以外：方位角，(receiver - source) 转 90 度后的 atan2。
        let far = connected(step(None, Some(&beacon(0.5, 64.0, 400.5)), &receiver));
        let Kind::Azimuth(angle) = far.kind else {
            panic!("expected an azimuth, got {:?}", far.kind);
        };
        // receiver - source = (0, 0, -400)，转 90 度是 (400, 0, 0)，atan2(0, 400) = 0。
        assert_eq!(angle, 0.0);
        let east = connected(step(None, Some(&beacon(400.5, 64.0, 0.5)), &receiver));
        // (-400, 0, 0) 转 90 度是 (0, 0, -400)：atan2(-400, 0) = -π/2。
        assert_eq!(
            east.kind,
            Kind::Azimuth(mc_bamboo_core::mth::atan2(-400.0, -0.0) as f32)
        );
        // 332 正好不算远（`> 332.0f`）。
        let edge = connected(step(None, Some(&beacon(332.5, 64.0, 0.5)), &receiver));
        assert!(matches!(edge.kind, Kind::Chunk(_)));
    }

    #[test]
    fn block_connections_update_and_break_like_vanilla() {
        let receiver = receiver_at(0.5, 0.5, 8);
        let source = beacon(5.5, 64.0, 5.5);
        let connection = connected(step(None, Some(&source), &receiver));
        // 没动：什么都不发。
        assert_eq!(
            step(Some(&connection), Some(&source), &receiver),
            Step::Keep
        );
        // 走一格：UPDATE。
        let moved = beacon(6.5, 64.0, 5.5);
        assert_eq!(
            step(Some(&connection), Some(&moved), &receiver),
            Step::Update(Connection {
                kind: Kind::Block(BlockPos::new(6, 64, 5)),
                ..connection.clone()
            })
        );
        // 一刻里斜着走（曼哈顿距离 2）：连接坏掉，重建成新的 TRACK。
        let jumped = beacon(6.5, 64.0, 6.5);
        assert!(matches!(
            step(Some(&connection), Some(&jumped), &receiver),
            Step::Track(_)
        ));
        // 已经是方块连接的，慢慢走出视野也不换形态（只看曼哈顿距离）。
        let far_slow = beacon(300.5, 64.0, 0.5);
        let walking = Connection {
            kind: Kind::Block(BlockPos::new(299, 64, 0)),
            ..connection.clone()
        };
        assert!(matches!(
            step(Some(&walking), Some(&far_slow), &receiver),
            Step::Update(Connection {
                kind: Kind::Block(_),
                ..
            })
        ));
    }

    #[test]
    fn chunk_and_azimuth_connections_rebuild_when_they_should() {
        let receiver = receiver_at(0.5, 0.5, 4);
        let chunk = connected(step(None, Some(&beacon(200.0, 64.0, 0.0)), &receiver));
        // 走进视野：区块连接坏掉，重建成方块连接。
        let close = receiver_at(150.0, 0.5, 4);
        let rebuilt = connected(step(Some(&chunk), Some(&beacon(200.0, 64.0, 0.0)), &close));
        assert!(matches!(rebuilt.kind, Kind::Block(_)));
        // 发射方跨一个区块：UPDATE。
        assert!(matches!(
            step(Some(&chunk), Some(&beacon(216.0, 64.0, 0.0)), &receiver),
            Step::Update(Connection {
                kind: Kind::Chunk(ChunkPos { x: 13, z: 0 }),
                ..
            })
        ));
        // 方位角：角度变化不到半度不发，超过才发。
        let far = connected(step(None, Some(&beacon(0.5, 64.0, 1000.5)), &receiver));
        assert_eq!(
            step(Some(&far), Some(&beacon(1.5, 64.0, 1000.5)), &receiver),
            Step::Keep
        );
        assert!(matches!(
            step(Some(&far), Some(&beacon(20.5, 64.0, 1000.5)), &receiver),
            Step::Update(_)
        ));
        // 走回 332 格以内：方位角连接坏掉，重建成区块连接。
        assert!(matches!(
            step(Some(&far), Some(&beacon(0.5, 64.0, 300.5)), &receiver),
            Step::Track(Connection {
                kind: Kind::Chunk(_),
                ..
            })
        ));
    }

    #[test]
    fn hiding_ranges_spectators_and_dimensions_disconnect() {
        let receiver = receiver_at(0.5, 0.5, 8);
        let source = beacon(5.5, 64.0, 5.5);
        let connection = connected(step(None, Some(&source), &receiver));
        // 潜行 / 隐身：发射距离 0，不在集合里，UNTRACK。
        let hidden = Beacon {
            transmit_range: 0.0,
            transmitting: false,
            ..source.clone()
        };
        assert_eq!(
            step(Some(&connection), Some(&hidden), &receiver),
            Step::Untrack
        );
        assert_eq!(step(None, Some(&hidden), &receiver), Step::Keep);
        // 距离超过两边的较小值：断开。
        let short = Beacon {
            transmit_range: 5.0,
            ..source.clone()
        };
        assert_eq!(
            step(Some(&connection), Some(&short), &receiver),
            Step::Untrack
        );
        // 发射方是旁观者：看不见；接收方是旁观者：谁都看得见，距离也不管。
        let spectating = Beacon {
            visibility: Visibility::Spectator,
            ..source.clone()
        };
        assert_eq!(step(None, Some(&spectating), &receiver), Step::Keep);
        let watcher = Receiver {
            spectator: true,
            sees_hidden: false,
            ..receiver
        };
        assert!(matches!(
            step(None, Some(&spectating), &watcher),
            Step::Track(_)
        ));
        assert!(matches!(step(None, Some(&short), &watcher), Step::Track(_)));
        let vehicle = Beacon {
            visibility: Visibility::Passengers(Arc::from([receiver.id.0])),
            ..source.clone()
        };
        assert_eq!(
            step(Some(&connection), Some(&vehicle), &receiver),
            Step::Untrack
        );
        assert!(matches!(
            step(None, Some(&vehicle), &watcher),
            Step::Track(_)
        ));
        // 别的维度、没就绪、走了：断开。
        let nether = Beacon {
            dim: DimId::Nether,
            ..source.clone()
        };
        assert_eq!(
            step(Some(&connection), Some(&nether), &receiver),
            Step::Untrack
        );
        let fresh = Beacon {
            ready: false,
            ..source.clone()
        };
        assert_eq!(step(None, Some(&fresh), &receiver), Step::Keep);
        assert_eq!(step(Some(&connection), None, &receiver), Step::Untrack);
        // 接收方不收：断开。
        let deaf = Receiver {
            receive_range: 0.0,
            ..receiver
        };
        assert_eq!(step(Some(&connection), Some(&source), &deaf), Step::Untrack);
    }

    #[test]
    fn indirect_riders_are_hidden_from_their_living_vehicle() {
        use mc_bamboo_blocks::entity::{Entity, EntityStore, mob::MobType};
        let mut entities = EntityStore::new();
        let mut carrier = Entity::by_mob_type(MobType::Cow, Vec3::default());
        carrier.passengers.push(RECEIVER.0);
        let middle = entities.spawn(carrier);
        let hidden = Visibility::for_mob(&entities, &[middle]);
        assert_eq!(hidden, Visibility::Passengers(Arc::from([RECEIVER.0])));
        let source = Beacon {
            visibility: hidden,
            ..beacon(8.0, 64.0, 8.0)
        };
        let receiver = receiver_at(0.0, 0.0, 8);
        assert_eq!(step(None, Some(&source), &receiver), Step::Keep);
        let watcher = Receiver {
            spectator: true,
            sees_hidden: false,
            ..receiver
        };
        assert!(matches!(
            step(None, Some(&source), &watcher),
            Step::Track(_)
        ));
    }

    #[test]
    fn a_new_team_colour_reconnects_with_the_new_icon() {
        let receiver = receiver_at(0.5, 0.5, 8);
        let source = beacon(5.5, 64.0, 5.5);
        let connection = connected(step(None, Some(&source), &receiver));
        let red = Beacon {
            icon: Icon {
                style: None,
                color: Some(team_rgb(12)),
            },
            ..source
        };
        let remade = connected(step(Some(&connection), Some(&red), &receiver));
        assert_eq!(remade.icon.color, Some(0xff_5555));
        assert_eq!(team_rgb(0), 0xff30_3030_u32 as i32);
    }

    #[test]
    fn spectator_and_first_tick_are_quiet_changes() {
        let source = beacon(5.5, 64.0, 5.5);
        assert_eq!(classify(None, &source), Change::Loud);
        assert_eq!(classify(Some(&source), &source), Change::None);
        let spectating = Beacon {
            visibility: Visibility::Spectator,
            ..source.clone()
        };
        assert_eq!(classify(Some(&source), &spectating), Change::Quiet);
        let fresh = Beacon {
            ready: false,
            ..source.clone()
        };
        assert_eq!(classify(Some(&fresh), &source), Change::Quiet);
        assert_eq!(classify(Some(&source), &fresh), Change::Loud);
        let moved = beacon(5.5, 65.0, 5.5);
        assert_eq!(classify(Some(&source), &moved), Change::Loud);
    }

    #[test]
    fn the_board_versions_loud_changes_and_keeps_tombstones_for_a_while() {
        let mut board = WaypointBoard::default();
        let id = 9;
        board.apply(
            vec![Report {
                id,
                beacon: Some(beacon(0.0, 0.0, 0.0)),
                loud: true,
                registration: None,
                label: None,
            }],
            10,
        );
        assert_eq!(board.stamp, 1);
        // 安静的变化不加戳，也不改版本。
        board.apply(
            vec![Report {
                id,
                beacon: Some(Beacon {
                    visibility: Visibility::Spectator,
                    ..beacon(0.0, 0.0, 0.0)
                }),
                loud: false,
                registration: None,
                label: None,
            }],
            11,
        );
        assert_eq!(board.stamp, 1);
        assert_eq!(board.entries[0].version, 1);
        assert!(
            board
                .beacon(id)
                .is_some_and(|beacon| beacon.visibility == Visibility::Spectator)
        );
        board.remove(id, 12);
        assert_eq!(board.stamp, 2);
        assert!(board.beacon(id).is_none());
        assert_eq!(board.entries.len(), 1);
        board.apply(Vec::new(), 12 + TOMBSTONE_TICKS);
        assert!(board.entries.is_empty());
    }

    #[test]
    fn saved_icons_read_like_the_official_codec() {
        let compound = |entries: Vec<(&str, Tag)>| {
            Tag::Compound(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        };
        let icon = read_icon(&compound(vec![
            ("style", Tag::String("bowtie".to_owned())),
            ("color", Tag::Int(0x12_3456)),
        ]));
        assert_eq!(icon.style.as_deref(), Some("minecraft:bowtie"));
        assert_eq!(icon.color, Some(0x12_3456));
        let floats = read_icon(&compound(vec![
            ("style", Tag::String("minecraft:default".to_owned())),
            (
                "color",
                Tag::List(vec![Tag::Float(1.0), Tag::Float(0.0), Tag::Float(0.5)]),
            ),
        ]));
        assert_eq!(floats.style, None);
        assert_eq!(floats.color, Some(0xffff_007f_u32 as i32));
        // 没有 style 或者颜色读不出来：整份读失败，缺省图标。
        assert_eq!(
            read_icon(&compound(vec![("color", Tag::Int(1))])),
            Icon::default()
        );
        assert_eq!(
            read_icon(&compound(vec![
                ("style", Tag::String("minecraft:default".to_owned())),
                ("color", Tag::String("red".to_owned())),
            ])),
            Icon::default()
        );
    }

    /// 只数字节的假连接。 / A fake connection that only counts bytes.
    struct Counting(std::sync::Arc<std::sync::atomic::AtomicU64>);

    impl crate::inbound::PlayerSink for Counting {
        fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
            self.0.fetch_add(
                frames.to_raw_bytes().len() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            true
        }

        fn close(&mut self) {}
    }

    /// 接收方分给几条线程、连接和板并排走，跟在一条线程上逐个查连接表相比，每名玩家收到的
    /// 字节和留下的连接完全一样。走动、瞬移、旁观、重生、换图标、进出、断线、规则开关都有；
    /// 板上还有别的维度的发射方。对照的那份板带一张空的别处登记表，走的就是逐个查的老路。
    ///
    /// Sharing receivers among threads and walking connections beside the board gives every
    /// player the same bytes and leaves the same connections as looking each connection up on
    /// one thread. Covers walking, teleports, spectators, respawns, icon changes, joining,
    /// leaving, dead links and the rule toggling, with transmitters of another dimension on the
    /// board. The reference board carries an empty foreign table, which selects the lookup path.
    #[test]
    fn shared_receivers_match_one_lookup_at_a_time() {
        struct Side {
            region: Region,
            board: WaypointBoard,
            sinks: BTreeMap<PlayerId, Recording>,
        }
        fn join(side: &mut Side, id: PlayerId, at: Vec3) {
            let mut player = Player::new(
                id,
                Uuid::from_u128(id.0 as u128 * 7919 % 1009),
                format!("P{}", id.0),
                GameMode::Creative,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                at,
            );
            player.entity_ticks = 1;
            side.region.insert_player(player);
            // 有几名玩家没有链路。 / A few players have no link.
            if id.0 % 31 != 0 {
                let sink = Recording::default();
                side.region.links.add(id, Box::new(sink.clone()));
                side.sinks.insert(id, sink);
            }
        }
        let new_side = || Side {
            region: Region::new(8, 200, false),
            board: WaypointBoard::default(),
            sinks: BTreeMap::new(),
        };
        let mut sides = [new_side(), new_side()];
        sides[0].board.foreign = Some(Arc::new(BTreeMap::new()));
        let pool = mc_bamboo_blocks::entity::parallel::WorkerPool::new("waypoints", 4).unwrap();
        let random = mc_bamboo_blocks::random::LegacyRandom::new(26_1222);
        let spot = |spread: f64| {
            Vec3::new(
                (random.next_double() - 0.5) * spread,
                64.0 + random.next_double() * 4.0,
                (random.next_double() - 0.5) * spread,
            )
        };
        for id in (1..=100).map(PlayerId) {
            let at = spot(if id.0 % 9 == 0 { 2000.0 } else { 60.0 });
            for side in &mut sides {
                join(side, id, at);
            }
        }
        let mut packets = 0;
        for now in 1..=160_u64 {
            for id in (1..=130).map(PlayerId) {
                let present = sides[0].region.players.contains_key(&id);
                let dice = random.next_int(400);
                let at = spot(if dice % 2 == 0 { 40.0 } else { 1500.0 });
                let step = spot(1.2);
                for side in &mut sides {
                    if !present {
                        if dice < 12 {
                            join(side, id, at);
                        }
                        continue;
                    }
                    if dice == 0 {
                        side.region.remove_player(id);
                        side.region.links.remove(id);
                        if id.0 % 2 == 0 {
                            side.board.remove(id.0, now);
                        } else {
                            // 墓碑也已经清掉：还连着的人只能靠对照板上的条目断开。
                            // The tombstone is gone as well: those still connected can only
                            // tell from the entries on the board.
                            side.board.entries.retain(|entry| entry.id != id.0);
                        }
                        continue;
                    }
                    if dice == 1 && now > 40 {
                        side.region
                            .links
                            .kick(id, &mc_bamboo_protocol::text::Component::text("bye"));
                    }
                    let Region {
                        players,
                        player_grid,
                        ..
                    } = &mut side.region;
                    let player = players.get_mut(&id).unwrap();
                    player.entity_ticks = player.entity_ticks.saturating_add(1);
                    if now == 150 && id.0 == 50 {
                        // 编码不出来的图标：该收到它的人被踢。
                        // An icon that cannot be encoded kicks everyone due to receive it.
                        player.waypoints.icon.style = Some("x".repeat(9 << 20).into());
                    }
                    match dice {
                        2..=4 => player.set_position(player_grid, at),
                        5 => {
                            player.game_mode = if player.game_mode == GameMode::Spectator {
                                GameMode::Creative
                            } else {
                                GameMode::Spectator
                            }
                        }
                        6 => player.entity_ticks = 0,
                        7..=9 => player.waypoints.icon.color = Some(dice),
                        10..=99 => {}
                        _ => {
                            let from = player.position();
                            player.set_position(
                                player_grid,
                                Vec3::new(from.x + step.x, step.y, from.z + step.z),
                            );
                        }
                    }
                }
            }
            for (index, side) in sides.iter_mut().enumerate() {
                if now % 37 == 0 {
                    let rules = Arc::make_mut(&mut side.region.global.rules);
                    let on = rules.bool(gamerules::LOCATOR_BAR);
                    rules.set_saved(gamerules::LOCATOR_BAR, crate::gamerules::Stored::Bool(!on));
                }
                crate::chunk_tracking::update_views(&mut side.region);
                side.region.global.waypoints = Arc::new(side.board.clone());
                let mut reports = Vec::new();
                let workers = Workers::new((index == 1).then_some(&pool), 0);
                tick_with(&mut side.region, &mut reports, workers);
                if now % 5 == 0 {
                    let mut away = beacon(now as f64, 64.0, 0.0);
                    away.dim = DimId::Nether;
                    away.uuid = Uuid::from_u128(5000);
                    reports.push(Report {
                        id: 60 + (now % 90) as i32 * 1000,
                        beacon: Some(away),
                        loud: true,
                        registration: Some(true),
                        label: None,
                    });
                }
                side.board.apply(reports, now);
                side.region.links.flush();
            }
            let [lookup, shared] = &sides;
            for (id, sink) in &lookup.sinks {
                let expected = std::mem::take(&mut *sink.0.lock().unwrap());
                let actual = std::mem::take(&mut *shared.sinks[id].0.lock().unwrap());
                packets += usize::from(!expected.is_empty());
                assert!(
                    expected == actual,
                    "tick {now}: player {} got other bytes",
                    id.0
                );
            }
            for (id, player) in &lookup.region.players {
                let other = &shared.region.players[id].waypoints;
                assert_eq!(player.waypoints.connections, other.connections);
                assert_eq!(
                    lookup.region.links.is_open(*id),
                    shared.region.links.is_open(*id)
                );
            }
        }
        assert!(packets > 5_000, "only {packets} batches");
    }

    /// 定位栏的计时：`BENCH_PLAYERS` 名玩家（缺省 80）在 (8.5, 8.5) 半径 8 格里游走（和压测
    /// wander 一样每刻 0.215 格、方向慢慢偏），每刻照正式顺序跑一次 `tick`，报告并进板、换上
    /// 新的快照。`BENCH_ENTITY_THREADS` 条线程（缺省 0，只用当前线程）；`BENCH_ROUNDS` 轮（缺省 3）× `BENCH_TICKS` 刻（缺省 400），打印每刻 `tick` 的
    /// 平均耗时和发出的字节（改前改后应当相同）。
    ///
    /// Locator bar timing: players wander like the load test's wander pattern;
    /// each tick runs `tick` in the real order, folds the reports into the board
    /// and swaps in the new snapshot. Prints the mean `tick` time and the bytes
    /// sent (equal before and after a change).
    #[test]
    #[ignore = "基准，用 release 手动跑"]
    fn waypoint_bench_wander() {
        let number = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|text| text.trim().parse().ok())
                .unwrap_or(default)
        };
        let players = number("BENCH_PLAYERS", 80);
        let rounds = number("BENCH_ROUNDS", 3);
        let ticks = number("BENCH_TICKS", 400);
        let threads = number("BENCH_ENTITY_THREADS", 0);
        let mut region = Region::new(8, 100, false);
        let bytes = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut angles = Vec::new();
        for index in 0..players {
            let id = PlayerId(index as i32 + 1);
            region
                .links
                .add(id, Box::new(Counting(std::sync::Arc::clone(&bytes))));
            let mut player = Player::new(
                id,
                Uuid::from_u128(index as u128 + 1),
                format!("P{index}"),
                GameMode::Creative,
                mc_bamboo_protocol::packet::play::ClientInformation::default(),
                Vec3::new(8.5, -60.0, 8.5),
            );
            player.entity_ticks = 2;
            region.insert_player(player);
            angles.push(std::f64::consts::TAU * index as f64 / players as f64);
        }
        let mut board = WaypointBoard::default();
        let mut seed = 99_u64;
        let mut unit = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as f64 / (1_u64 << 31) as f64
        };
        let mut now = 0_u64;
        for round in 0..=rounds {
            let mut nanos = 0_u128;
            let before = bytes.load(std::sync::atomic::Ordering::Relaxed);
            for _ in 0..ticks {
                now += 1;
                let ids: Vec<PlayerId> = region.players.keys().copied().collect();
                for (index, id) in ids.into_iter().enumerate() {
                    let mut player = region.players.remove(&id).expect("玩家在场");
                    let at = player.position();
                    angles[index] += (unit() - 0.5) * 0.5;
                    let (dx, dz) = (at.x - 8.5, at.z - 8.5);
                    if (dx * dx + dz * dz).sqrt() > 8.0 {
                        angles[index] = (-dz).atan2(-dx) + (unit() - 0.5) * 0.5;
                    }
                    let step = 4.3 / 20.0;
                    let to = Vec3::new(
                        at.x + angles[index].cos() * step,
                        at.y,
                        at.z + angles[index].sin() * step,
                    );
                    player.set_position(&mut region.player_grid, to);
                    region.players.insert(id, player);
                }
                crate::chunk_tracking::update_views(&mut region);
                region.global.waypoints = Arc::new(board.clone());
                let mut reports = Vec::new();
                let start = std::time::Instant::now();
                tick_with(&mut region, &mut reports, Workers::new(None, threads));
                nanos += start.elapsed().as_nanos();
                board.apply(reports, now);
                region.links.flush();
            }
            // 第 0 轮是预热（连接都在这一轮建好）。 / Round 0 warms up.
            if round > 0 {
                let sent = bytes.load(std::sync::atomic::Ordering::Relaxed) - before;
                println!(
                    "WAYPOINT-BENCH round={round} players={players} ticks={ticks} tick={:.3}us bytes_per_tick={:.1}",
                    nanos as f64 / ticks as f64 / 1000.0,
                    sent as f64 / ticks as f64,
                );
            }
        }
    }
}
