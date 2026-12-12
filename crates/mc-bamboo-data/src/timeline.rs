//! 时间线（`minecraft:timeline`）里服务端要读的部分。
//!
//! 包改了时间线表或时间线标签时，加载器把整张表（包括沿用的核心定义）按官方 `Timeline.DIRECT_CODEC`
//! 解码，冻结到本世界的启动表里；服务端的昼夜、月相、村民日程等按这份表和维度的 `timelines`
//! 标签求值（`mc_bamboo_blocks::timeline`）。没有包碰时间线的世界读不到这份表，走核心的快路径。
//! 这里只留服务端会读的属性轨道；只给客户端看的轨道（天空颜色、雾……）只进配置帧。
//!
//! The parts of timelines (`minecraft:timeline`) the server reads.
//!
//! When packs change the timeline table or the timeline tags, the loader decodes the whole table
//! (core definitions included) with the official `Timeline.DIRECT_CODEC` and freezes it into the
//! world's startup tables; the server's day cycle, moon phases, villager schedules and so on are
//! evaluated from that table and the dimension's `timelines` tag (`mc_bamboo_blocks::timeline`).
//! A world whose packs leave timelines alone has no such table and takes the core fast path. Only
//! the attribute tracks the server reads are kept; client-only tracks (sky colours, fog...) only go
//! into the configuration frames.

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, AtomicI64, Ordering},
};

/// 服务端从时间线上读的环境属性。
///
/// The environment attributes the server reads from timelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribute {
    SkyLightLevel,
    MonstersBurn,
    BeesStayInHive,
    CreakingActive,
    EyeblossomOpen,
    CatWakingUpGiftChance,
    SurfaceSlimeSpawnChance,
    TurtleEggHatchChance,
    CanPillagerPatrolSpawn,
    MoonPhase,
    SunAngle,
    VillagerActivity,
    BabyVillagerActivity,
}

impl Attribute {
    /// 按 `EnvironmentAttributes` 的注册名找；服务端不读的属性是 `None`。
    ///
    /// Look up by `EnvironmentAttributes` name; `None` for attributes the server does not read.
    pub fn by_name(name: &str) -> Option<Self> {
        Some(match name {
            "minecraft:gameplay/sky_light_level" => Self::SkyLightLevel,
            "minecraft:gameplay/monsters_burn" => Self::MonstersBurn,
            "minecraft:gameplay/bees_stay_in_hive" => Self::BeesStayInHive,
            "minecraft:gameplay/creaking_active" => Self::CreakingActive,
            "minecraft:gameplay/eyeblossom_open" => Self::EyeblossomOpen,
            "minecraft:gameplay/cat_waking_up_gift_chance" => Self::CatWakingUpGiftChance,
            "minecraft:gameplay/surface_slime_spawn_chance" => Self::SurfaceSlimeSpawnChance,
            "minecraft:gameplay/turtle_egg_hatch_chance" => Self::TurtleEggHatchChance,
            "minecraft:gameplay/can_pillager_patrol_spawn" => Self::CanPillagerPatrolSpawn,
            "minecraft:visual/moon_phase" => Self::MoonPhase,
            "minecraft:visual/sun_angle" => Self::SunAngle,
            "minecraft:gameplay/villager_activity" => Self::VillagerActivity,
            "minecraft:gameplay/baby_villager_activity" => Self::BabyVillagerActivity,
            _ => return None,
        })
    }
}

/// 一个属性值或修饰参数。月相和活动存注册表里的下标。
///
/// One attribute value or modifier argument. Moon phases and activities store their index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Bool(bool),
    /// `TriState`：`None` 是 `DEFAULT`。 / `TriState`: `None` is `DEFAULT`.
    TriState(Option<bool>),
    Float(f32),
    /// `FloatWithAlpha`（`alpha_blend` 的参数）。 / `FloatWithAlpha` (the `alpha_blend` argument).
    FloatAlpha(f32, f32),
    /// [`MOON_PHASES`] 或 [`ACTIVITIES`] 里的下标。 / An index into [`MOON_PHASES`] or [`ACTIVITIES`].
    Index(u8),
}

/// `MoonPhase` 的序列化名，按 `index()` 排。
/// The serialized names of `MoonPhase`, by `index()`.
pub const MOON_PHASES: [&str; 8] = [
    "full_moon",
    "waning_gibbous",
    "third_quarter",
    "waning_crescent",
    "new_moon",
    "waxing_crescent",
    "first_quarter",
    "waxing_gibbous",
];

/// `minecraft:activity` 注册表的条目，按协议 ID 排。
/// The `minecraft:activity` registry entries, by protocol id.
pub const ACTIVITIES: [&str; 26] = [
    "minecraft:core",
    "minecraft:idle",
    "minecraft:work",
    "minecraft:play",
    "minecraft:rest",
    "minecraft:meet",
    "minecraft:panic",
    "minecraft:raid",
    "minecraft:pre_raid",
    "minecraft:hide",
    "minecraft:fight",
    "minecraft:celebrate",
    "minecraft:admire_item",
    "minecraft:avoid",
    "minecraft:ride",
    "minecraft:play_dead",
    "minecraft:long_jump",
    "minecraft:ram",
    "minecraft:tongue",
    "minecraft:swim",
    "minecraft:lay_spawn",
    "minecraft:sniff",
    "minecraft:investigate",
    "minecraft:roar",
    "minecraft:emerge",
    "minecraft:dig",
];

/// `AttributeModifier.OperationId`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Override,
    And,
    Nand,
    Or,
    Nor,
    Xor,
    Xnor,
    AlphaBlend,
    Add,
    Subtract,
    Multiply,
    Minimum,
    Maximum,
    /// `blend_to_gray`、`overlay`、`append` 等服务端读的属性用不上的修饰。
    /// Modifiers the server-read attributes cannot carry (`blend_to_gray`, `overlay`, `append`).
    Other,
}

impl Modifier {
    /// 按 `OperationId` 的序列化名找。 / Look up by the serialized `OperationId` name.
    pub fn by_name(name: &str) -> Option<Self> {
        Some(match name {
            "override" => Self::Override,
            "and" => Self::And,
            "nand" => Self::Nand,
            "or" => Self::Or,
            "nor" => Self::Nor,
            "xor" => Self::Xor,
            "xnor" => Self::Xnor,
            "alpha_blend" => Self::AlphaBlend,
            "add" => Self::Add,
            "subtract" => Self::Subtract,
            "multiply" => Self::Multiply,
            "minimum" => Self::Minimum,
            "maximum" => Self::Maximum,
            "blend_to_gray" | "overlay" | "append" => Self::Other,
            _ => return None,
        })
    }
}

/// `EasingType`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Constant,
    Linear,
    /// [`EASE_NAMES`] 里的下标。 / An index into [`EASE_NAMES`].
    Named(u8),
    /// `cubic_bezier [x1, y1, x2, y2]`。
    Bezier([f32; 4]),
}

/// `EasingType` 里 `Ease` 的那些名字，按注册顺序。
/// The `Ease`-backed `EasingType` names in registration order.
pub const EASE_NAMES: [&str; 30] = [
    "in_back",
    "in_bounce",
    "in_circ",
    "in_cubic",
    "in_elastic",
    "in_expo",
    "in_quad",
    "in_quart",
    "in_quint",
    "in_sine",
    "in_out_back",
    "in_out_bounce",
    "in_out_circ",
    "in_out_cubic",
    "in_out_elastic",
    "in_out_expo",
    "in_out_quad",
    "in_out_quart",
    "in_out_quint",
    "in_out_sine",
    "out_back",
    "out_bounce",
    "out_circ",
    "out_cubic",
    "out_elastic",
    "out_expo",
    "out_quad",
    "out_quart",
    "out_quint",
    "out_sine",
];

/// 一条属性轨道（`AttributeTrack`）。关键帧按刻排好，同一刻最多两个。
///
/// One attribute track (`AttributeTrack`). Keyframes are ordered by tick, at most two per tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub attribute: Attribute,
    pub modifier: Modifier,
    pub ease: Ease,
    pub keyframes: Vec<(i32, Value)>,
}

/// 一个时间标记（`Timeline.TimeMarkerInfo`）。
/// One time marker (`Timeline.TimeMarkerInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub key: String,
    pub ticks: i32,
    pub show_in_commands: bool,
}

/// 一条时间线里服务端读的部分。
/// The part of one timeline the server reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub key: String,
    /// 时钟（`minecraft:world_clock` 的键）。 / The clock (a `minecraft:world_clock` key).
    pub clock: String,
    pub period: Option<i32>,
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
}

impl Timeline {
    /// 这条时间线上某个属性的轨道。 / This timeline's track for an attribute.
    pub fn track(&self, attribute: Attribute) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|track| track.attribute == attribute)
    }
}

/// 一个世界的时间线：整张表（下标是本世界 ID），以及每种维度类型叠哪几条（官方
/// `DimensionType.timelines()` 在开世界时按标签展开，之后 `/reload` 不再变）。
///
/// One world's timelines: the whole table (indexed by world id) and which ones each dimension
/// type layers (official `DimensionType.timelines()`, expanded from its tag when the world opens
/// and fixed across `/reload`).
#[derive(Debug)]
pub struct TimelineSet {
    pub timelines: Vec<Timeline>,
    /// （维度类型键，按标签顺序的时间线下标）。 / (Dimension type key, timeline indexes in tag order).
    pub dimensions: Vec<(String, Vec<usize>)>,
    // 非主世界时钟的读数只在主控推进或跳时后发布。岛不需要接触可写的时钟实例。
    // Publish other clock readings after ticks and jumps. Islands never access writable clocks.
    readings: BTreeMap<String, AtomicI64>,
}

impl PartialEq for TimelineSet {
    fn eq(&self, other: &Self) -> bool {
        self.timelines == other.timelines && self.dimensions == other.dimensions
    }
}

impl TimelineSet {
    /// 绑定维度的轨道，并为它们使用的其他时钟保留读数。
    /// Bind dimension tracks and keep readings for the other clocks they use.
    pub fn new(timelines: Vec<Timeline>, dimensions: Vec<(String, Vec<usize>)>) -> Self {
        let readings = timelines
            .iter()
            .filter(|timeline| timeline.clock != "minecraft:overworld")
            .map(|timeline| (timeline.clock.clone(), AtomicI64::new(0)))
            .collect();
        Self {
            timelines,
            dimensions,
            readings,
        }
    }

    /// 主控在发布岛的快照前更新非主世界时钟。
    /// Update non-overworld clocks before publishing island snapshots.
    pub fn publish_clocks<'a>(&self, clocks: impl Iterator<Item = (&'a str, i64)>) {
        if !self.readings.is_empty() {
            for (key, ticks) in clocks {
                if let Some(reading) = self.readings.get(key) {
                    reading.store(ticks, Ordering::Relaxed);
                }
            }
        }
    }

    /// 取轨道选中的时钟。主世界时钟来自调用方的快照。
    /// Read the track's clock. The caller supplies the overworld snapshot.
    pub fn ticks(&self, clock: &str, overworld: i64) -> i64 {
        if clock == "minecraft:overworld" {
            overworld
        } else {
            self.readings
                .get(clock)
                .map_or(0, |reading| reading.load(Ordering::Relaxed))
        }
    }

    /// 按时钟和标记名取标记的刻和周期。隐藏标记也参与游戏逻辑。
    /// Look up ticks and period by clock and marker, including hidden markers.
    pub fn marker(&self, clock: &str, name: &str) -> Option<(i64, Option<i64>)> {
        self.timelines
            .iter()
            .filter(|timeline| timeline.clock == clock)
            .find_map(|timeline| {
                let marker = timeline.markers.iter().find(|marker| marker.key == name)?;
                Some((i64::from(marker.ticks), timeline.period.map(i64::from)))
            })
    }

    /// 某种维度类型叠的时间线，按叠加顺序。 / The timelines a dimension type layers, in order.
    pub fn for_dimension<'a>(&'a self, type_key: &str) -> impl Iterator<Item = &'a Timeline> + 'a {
        self.dimensions
            .iter()
            .find(|(key, _)| key == type_key)
            .map(|(_, list)| list.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter_map(|&index| self.timelines.get(index))
    }

    /// 按键找一条时间线。 / Find one timeline by key.
    pub fn get(&self, key: &str) -> Option<&Timeline> {
        self.timelines.iter().find(|timeline| timeline.key == key)
    }
}

/// 进程里有没有过包改了时间线的世界。没有时读者不碰线程局部。
/// Whether any world in the process had packs change timelines. Without one readers never touch
/// the thread-local.
static PACK_TIMELINES: AtomicBool = AtomicBool::new(false);

pub(crate) fn note_pack_tables() {
    PACK_TIMELINES.store(true, Ordering::Release);
}

/// 当前世界的时间线表（下标是本世界 ID）；没有包碰时间线时是 `None`，读者走核心快路径。
///
/// The bound world's timeline table (indexed by world id); `None` when no pack touched
/// timelines, and readers take the core fast path.
#[inline]
pub fn active() -> Option<crate::world_data::ActiveRegistries> {
    if !PACK_TIMELINES.load(Ordering::Acquire) {
        return None;
    }
    crate::world_registries::active().filter(|world| world.timelines.is_some())
}

/// 官方 `ClockTimeMarker.occursAt`：没有周期时比总刻数，有周期时比周期内的刻。
///
/// Official `ClockTimeMarker.occursAt`: the total ticks without a period, the ticks within the
/// period otherwise.
pub fn occurs_at(total: i64, ticks: i64, period: Option<i64>) -> bool {
    match period {
        Some(period) => total.checked_rem(period) == Some(ticks),
        None => ticks == total,
    }
}

/// 官方 `ClockTimeMarker.resolveTimeToMoveTo`：没有周期时直接跳到标记的刻；有周期时往前走到
/// 下一次出现（`durationToNext`）。
///
/// Official `ClockTimeMarker.resolveTimeToMoveTo`: straight to the marker's ticks without a
/// period, else forward to its next occurrence (`durationToNext`).
pub fn resolve_marker(total: i64, ticks: i64, period: Option<i64>) -> i64 {
    let Some(period) = period else {
        return ticks;
    };
    let from = total.checked_rem(period).unwrap_or(0);
    let duration = ticks - from;
    let step = if duration > 0 {
        duration
    } else {
        period + duration
    };
    total.wrapping_add(step)
}
