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
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// 一个世界时钟的状态，官方 `ServerClockInstance`；字段和
/// `ClockState.CODEC`（`world_clocks.dat`）一一对应。
///
/// 26.x 起主世界和末地各有一个。两者都用 [`Clock::default`] 的官方初值
/// （0 刻、流速 1、不暂停）；老存档由 `world_clocks.dat` 覆盖。
///
/// Since 26.x the overworld and the End each have one. Both use the official
/// [`Clock::default`] (tick 0, rate 1, running); a saved `world_clocks.dat`
/// overwrites them at startup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// 整刻数。 / Whole ticks.
    pub total_ticks: i64,
    /// 不足一整刻的部分。流速不是整数时靠它攒出下一整刻。
    ///
    /// The fraction of a tick. A non-integer rate accumulates the next whole tick here.
    pub partial_tick: f32,
    /// 每刻推进的量。 / Ticks advanced per tick.
    pub rate: f32,
    /// 是否暂停。 / Whether the clock is paused.
    pub paused: bool,
}

/// 官方 `ServerClockInstance` 的构造器：四个字段都是 Java 的缺省值。
///
/// The official `ServerClockInstance` constructor: all four fields are Java's defaults.
impl Default for Clock {
    fn default() -> Self {
        Self {
            total_ticks: 0,
            partial_tick: 0.0,
            rate: 1.0,
            paused: false,
        }
    }
}

impl Clock {
    /// 官方 `ServerClockInstance.tick`。暂停时什么都不做。
    ///
    /// Official `ServerClockInstance.tick`. A paused clock does nothing.
    pub fn tick(&mut self) {
        if self.paused {
            return;
        }
        self.partial_tick += self.rate;
        let full = self.partial_tick.floor() as i32;
        self.partial_tick -= full as f32;
        self.total_ticks = self.total_ticks.wrapping_add(i64::from(full));
    }

    /// 官方 `setTotalTicks`：不足一整刻的部分清零。
    ///
    /// Official `setTotalTicks`: the partial tick is cleared.
    pub fn set_total_ticks(&mut self, ticks: i64) {
        self.total_ticks = ticks;
        self.partial_tick = 0.0;
    }

    /// 官方 `addTicks`：加上这些刻，结果不低于 0，不足一整刻的部分保留。
    ///
    /// Official `addTicks`: add this many ticks, clamp at 0, and keep the partial tick.
    pub fn add_ticks(&mut self, ticks: i64) {
        self.total_ticks = self.total_ticks.wrapping_add(ticks).max(0);
    }

    /// 发给客户端的流速。官方 `packNetworkState` 在时钟暂停或
    /// `advance_time` 规则为假时发 0，客户端才不会自己把时间往前推。
    ///
    /// The rate sent to the client. Official `packNetworkState` sends 0 while
    /// the clock is paused or `advance_time` is false, so the client does not
    /// advance time on its own.
    pub fn network_rate(&self, advance_time: bool) -> f32 {
        if self.paused || !advance_time {
            0.0
        } else {
            self.rate
        }
    }

    /// 官方 `setPaused`。
    ///
    /// Official `setPaused`.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// 官方 `setRate`。
    ///
    /// Official `setRate`.
    pub fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
    }
}

/// 岛每刻持有的末地和包时钟读数。与主世界时钟在同一次发布时冻结。
/// End and pack clocks frozen together with the overworld clock for one island tick.
#[derive(Clone, Debug, Default)]
pub struct ClockSnapshot {
    /// 末地时钟的整刻数。 / Whole ticks on the End clock.
    pub end: i64,
    /// 按注册顺序跳过主世界、末地后的时钟页。 / Extra clocks in registry order.
    pub extra: Option<Arc<[Clock]>>,
}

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
    BedRule,
    StrawBedRule,
    RespawnAnchorWorks,
    WaterEvaporates,
    IncreasedFireBurnout,
    NaturalMobSpawns,
}

impl Attribute {
    /// 按 `EnvironmentAttributes` 的注册名找；服务端不读的属性是 `None`。
    ///
    /// Look up by `EnvironmentAttributes` name; `None` for attributes the server does not read.
    pub fn by_name(name: &str) -> Option<Self> {
        Some(match name {
            "minecraft:gameplay/natural_mob_spawns" => Self::NaturalMobSpawns,
            "minecraft:gameplay/bed_rule" => Self::BedRule,
            "minecraft:gameplay/straw_bed_rule" => Self::StrawBedRule,
            "minecraft:gameplay/respawn_anchor_works" => Self::RespawnAnchorWorks,
            "minecraft:gameplay/water_evaporates" => Self::WaterEvaporates,
            "minecraft:gameplay/increased_fire_burnout" => Self::IncreasedFireBurnout,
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
    /// 本条时间线中的床规则下标。 / Bed rule index within this timeline.
    Bed(u32),
    /// 本条时间线的刷怪帧下标。 / Spawn frame index in this timeline.
    Spawns(u32),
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
    /// 按属性处理的修饰。 / Type-specific modifiers such as spawn overlays.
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

/// 床规则与可选的提示文本。文本在加载时编码，读时借用。
/// Bed rule with optional message encoded at load time and borrowed by readers.
#[derive(Debug, Clone, PartialEq)]
pub struct BedFrame {
    pub rule: crate::dimension::BedRule,
    pub message: Option<Arc<[u8]>>,
}

/// 自然刷怪的一帧。叠加时未指定的类别继承下层，指定的空表清空该类别。
/// A spawn overlay inherits absent categories and clears explicitly empty ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpawnFrame {
    /// 按生物分类下标排列。 / Indexed by mob category.
    pub spawns: [Option<Box<[crate::spawning::MobSpawnerDef]>>; 8],
    /// 按实体类型覆盖的代价。 / Costs replaced by entity type.
    pub costs: Vec<crate::spawning::MobSpawnCostDef>,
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
    pub beds: Vec<BedFrame>,
    /// 关键帧借用的刷怪表。 / Spawn tables referenced by keyframes.
    pub spawns: Vec<SpawnFrame>,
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
#[derive(Debug, PartialEq)]
pub struct TimelineSet {
    pub timelines: Vec<Timeline>,
    /// （维度类型键，按标签顺序的时间线下标）。 / (Dimension type key, timeline indexes in tag order).
    pub dimensions: Vec<(String, Vec<usize>)>,
    // 只记录包时钟在只读页里的位置。定义跨刻共用，读数随岛的快照走。
    // Share slot indices across ticks, but keep readings in the island snapshot.
    slots: BTreeMap<String, usize>,
}

impl TimelineSet {
    /// 绑定各维度的轨道。
    /// Bind tracks for each dimension.
    pub fn new(timelines: Vec<Timeline>, dimensions: Vec<(String, Vec<usize>)>) -> Self {
        Self {
            timelines,
            dimensions,
            slots: BTreeMap::new(),
        }
    }

    /// 时钟页的顺序与世界注册表一致，两个内置时钟另存。
    /// Pack clock pages follow registry order with both built-in clocks stored separately.
    pub fn with_clocks(mut self, keys: &[String]) -> Self {
        self.slots = keys
            .iter()
            .filter(|key| !matches!(key.as_str(), "minecraft:overworld" | "minecraft:the_end"))
            .enumerate()
            .map(|(index, key)| (key.clone(), index))
            .collect();
        self
    }

    /// 取轨道选中的时钟。主世界时钟来自调用方的快照。
    /// Read the track's clock. The caller supplies the overworld snapshot.
    pub fn ticks(&self, clock: &str, overworld: i64) -> i64 {
        if clock == "minecraft:overworld" {
            return overworld;
        }
        crate::world_data::clock_ticks(clock, self.slots.get(clock).copied())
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
