//! 官方 `Level.updateSkyBrightness`：把昼夜、天气和维度的 `SKY_LIGHT_LEVEL` 合成
//! `getSkyDarken()` 的整数值。
//!
//! 世界线程按官方 `ServerLevel.tick` 的节奏（天气推进之后、方块刻之前）算一次，
//! 通过 [`Level::sky_darken`](crate::Level::sky_darken) 和并行只读视图的
//! [`ViewFacts`](crate::entity::view::ViewFacts) 把同一份值发给方块逻辑和实体逻辑。
//!
//! Official `Level.updateSkyBrightness`: fold the day/night timeline, weather and the
//! dimension's `SKY_LIGHT_LEVEL` into the integer `getSkyDarken()` value.
//!
//! The world thread computes it once per tick at vanilla's `ServerLevel.tick` point
//! (after the weather step, before block ticks) and publishes the same value through
//! [`Level::sky_darken`](crate::Level::sky_darken) and the parallel read-only view.

use mc_bamboo_data::{
    dimension::{DimId, DimensionFacts},
    timeline::{ACTIVITIES, Attribute, Value},
};

use crate::timeline;

/// `Level.MAX_BRIGHTNESS`，也是 `SKY_LIGHT_LEVEL` 的缺省值和上限。
///
/// `Level.MAX_BRIGHTNESS`: the default and upper bound of `SKY_LIGHT_LEVEL`.
pub const MAX_SKY_LIGHT: f32 = 15.0;

/// 这个维度的 `timelines` 里有没有 `minecraft:day`、`minecraft:moon` 和 `minecraft:early_game`。
///
/// 官方 `EnvironmentAttributeSystem.addDynamicLayers` 把 `DimensionType.timelines()` 里的每条
/// 时间线叠上去。三个原版维度里只有主世界的 `#in_overworld` 带这三条；`#in_nether` 和
/// `#in_end` 都只有 `#universal`（村民日程，绑的仍是主世界时钟）。所以下界和末地的
/// `sky_light_level`、`monsters_burn`、`bees_stay_in_hive`、`creaking_active`、月相、
/// 地表史莱姆概率都停在属性的维度层值上。
///
/// Whether this dimension's `timelines` include `minecraft:day`, `minecraft:moon` and
/// `minecraft:early_game`. Of the three vanilla dimensions only the overworld's
/// `#in_overworld` does; `#in_nether` and `#in_end` hold just `#universal` (the villager
/// schedule, still bound to the overworld clock).
pub const fn has_day_timeline(dimension: &DimensionFacts) -> bool {
    matches!(dimension.dim, DimId::Overworld)
}

/// 维度的内置时间线和测试环境追加的层。四条时间线共用主世界时钟，
/// 村民日程在所有维度都存在。重复叠加只有天光的乘法会改变服务端结果。
///
/// Built-in timelines and layers appended by the test environment. All four use the
/// overworld clock. Every dimension has the villager schedule. Of the server-side
/// tracks only sky light multiplication changes when applied more than once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Timelines {
    days: u32,
    moon: bool,
    early_game: bool,
    /// 包改了时间线的世界里测试环境追加的层：本世界时间线表的下标，按追加顺序。
    ///
    /// The layers a test environment appends in a world whose packs changed timelines: indexes
    /// into the world's timeline table, in order.
    extra: &'static [u16],
}

/// 追加层的下标表按内容去重后常驻，[`Timelines`] 因此还是 `Copy`。条数以不同的测试环境为限。
///
/// Index lists of appended layers are deduplicated by content and kept for the process, so
/// [`Timelines`] stays `Copy`. Their number is bounded by the distinct test environments.
fn intern(list: Vec<u16>) -> &'static [u16] {
    static LISTS: std::sync::Mutex<Vec<&'static [u16]>> = std::sync::Mutex::new(Vec::new());
    if list.is_empty() {
        return &[];
    }
    let mut lists = LISTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(known) = lists.iter().find(|known| ***known == list[..]) {
        return known;
    }
    let kept: &'static [u16] = Box::leak(list.into_boxed_slice());
    lists.push(kept);
    kept
}

impl Timelines {
    /// 维度标签展开后的默认层。 / The dimension's default layers after tag expansion.
    pub const fn of(dimension: &DimensionFacts) -> Self {
        let overworld = has_day_timeline(dimension);
        Self {
            days: overworld as u32,
            moon: overworld,
            early_game: overworld,
            extra: &[],
        }
    }

    /// `TestEnvironmentDefinition.Timelines` 从默认层重新构造，再依次追加。包改了时间线的世界里
    /// 追加的是本世界时间线表里的条目（调用线程要绑着这个世界），否则只有三条内置时间线有服务端
    /// 效果。
    ///
    /// Start with default layers for each definition, then append its timelines in order. In a
    /// world whose packs changed timelines the appended layers are entries of the world's
    /// timeline table (the calling thread must be bound to that world); otherwise only the three
    /// built-in timelines have server-side effects.
    pub fn for_test(dimension: &DimensionFacts, names: &[String]) -> Self {
        let mut layers = Self::of(dimension);
        if let Some(world) = mc_bamboo_data::timeline::active()
            && let Some(set) = world.timelines.as_deref()
        {
            layers.extra = intern(
                names
                    .iter()
                    .filter_map(|name| {
                        let index = set.timelines.iter().position(|line| line.key == *name)?;
                        u16::try_from(index).ok()
                    })
                    .collect(),
            );
        }
        for name in names {
            match name.as_str() {
                "minecraft:day" => layers.days = layers.days.saturating_add(1),
                "minecraft:moon" => layers.moon = true,
                "minecraft:early_game" => layers.early_game = true,
                _ => {}
            }
        }
        layers
    }

    /// 是否有昼夜轨道。 / Whether day tracks are active.
    pub const fn has_day(self) -> bool {
        self.days != 0
    }

    /// 巡逻队生成的时间线条件，和群系条件取交集。
    /// The timeline gate for patrols is combined with the biome gate using AND.
    pub const fn allows_patrol(self, clock: i64, biome: i32) -> bool {
        use crate::entity::mob::patrol;
        patrol::can_patrol_spawn_at(
            if self.early_game {
                clock
            } else {
                patrol::EARLY_GAME_END
            },
            biome,
        )
    }

    /// 在群系条件之外单独判断时间线。 / Evaluate the timeline separately from the biome gate.
    pub const fn patrol_time_allows(self, clock: i64) -> bool {
        !self.early_game || clock >= crate::entity::mob::patrol::EARLY_GAME_END
    }

    /// `CAN_PILLAGER_PATROL_SPAWN`：`biome_allows` 是群系层之后的值（蘑菇岛关掉）。
    /// `CAN_PILLAGER_PATROL_SPAWN`; `biome_allows` is the value after the biome layer (mushroom
    /// fields turn it off).
    pub fn can_patrol_spawn_in(
        self,
        dimension: &DimensionFacts,
        clock: i64,
        biome_allows: bool,
    ) -> bool {
        self.pack_bool(
            Attribute::CanPillagerPatrolSpawn,
            dimension,
            biome_allows,
            clock,
        )
        .unwrap_or_else(|| self.patrol_time_allows(clock) && biome_allows)
    }

    /// 包改了时间线时这个属性的值，含测试环境追加的层；没改时是 `None`。
    /// The attribute's value with pack timelines, test layers included; `None` without them.
    pub fn value_in(
        self,
        attribute: Attribute,
        dimension: &DimensionFacts,
        base: Value,
        clock: i64,
    ) -> Option<Value> {
        timeline::layered(attribute, dimension, base, clock, self.extra)
    }

    fn pack_float(
        self,
        attribute: Attribute,
        dimension: &DimensionFacts,
        base: f32,
        clock: i64,
    ) -> Option<f32> {
        match self.value_in(attribute, dimension, Value::Float(base), clock)? {
            Value::Float(value) => Some(value),
            _ => Some(base),
        }
    }

    fn pack_bool(
        self,
        attribute: Attribute,
        dimension: &DimensionFacts,
        base: bool,
        clock: i64,
    ) -> Option<bool> {
        match self.value_in(attribute, dimension, Value::Bool(base), clock)? {
            Value::Bool(value) => Some(value),
            _ => Some(base),
        }
    }

    /// 先求默认时间线，再依次施加雨、雷和测试时间线，最后才转成整数。
    /// Apply default timelines, rain, thunder and finally test timelines before truncation.
    pub fn sky_darken(
        self,
        dimension: &DimensionFacts,
        clock: i64,
        rain: f32,
        thunder: f32,
    ) -> i32 {
        (MAX_SKY_LIGHT - self.sky_light_level(dimension, clock, rain, thunder)) as i32
    }

    /// `EnvironmentAttributes.SKY_LIGHT_LEVEL` 叠完各层、裁到取值范围后的值。
    /// `EnvironmentAttributes.SKY_LIGHT_LEVEL` after every layer, clamped into its range.
    pub fn sky_light_level(
        self,
        dimension: &DimensionFacts,
        clock: i64,
        rain: f32,
        thunder: f32,
    ) -> f32 {
        let mut value = dimension.attributes.sky_light_level;
        let factor = if self.has_day() {
            day_sky_light_factor(clock)
        } else {
            1.0
        };
        let default_day = has_day_timeline(dimension);
        let pack = pack_float(Attribute::SkyLightLevel, dimension, value, clock);
        if let Some(pack) = pack {
            value = pack;
        } else if default_day {
            value *= factor;
        }
        if dimension.can_have_weather() {
            value = sky_light_level_with_weather(value, rain, thunder);
        }
        if pack.is_some() {
            // 包时间线的世界里追加的层按本世界的表采样，不走下面内置关键帧的快路径。
            // With pack timelines the appended layers are sampled from the world's table instead
            // of the built-in keyframe fast path below.
            if let Value::Float(layered) = timeline::appended(
                self.extra,
                Attribute::SkyLightLevel,
                Value::Float(value),
                clock,
            ) {
                value = layered;
            }
            return value.clamp(0.0, MAX_SKY_LIGHT);
        }
        for _ in u32::from(default_day)..self.days {
            let previous = value;
            value *= factor;
            if value == previous {
                break;
            }
        }
        value.clamp(0.0, MAX_SKY_LIGHT)
    }

    /// 无月相轨道时取满月。 / Without a moon phase track the default is full moon.
    pub fn moon_brightness(self, clock: i64) -> f32 {
        if self.moon {
            moon_brightness(clock)
        } else {
            MOON_BRIGHTNESS_PER_PHASE[0]
        }
    }

    /// 地表史莱姆的月相概率。 / Moon track for surface slime spawns.
    pub fn surface_slime_spawn_chance(self, clock: i64) -> f32 {
        if self.moon {
            surface_slime_spawn_chance(clock)
        } else {
            0.0
        }
    }

    /// 海龟蛋在昼夜轨道的指定时段将缺省概率提升到 1。
    /// The day track raises the base turtle egg hatch chance to one during its hatch window.
    pub fn turtle_egg_hatch_chance(self, clock: i64) -> f32 {
        if self.has_day() && (21_062..21_905).contains(&clock.rem_euclid(DAY_PERIOD)) {
            1.0
        } else {
            0.002
        }
    }

    /// 猫在主人醒来时的礼物概率。 / Gift probability when a cat's owner wakes.
    pub fn cat_waking_up_gift_chance(self, clock: i64) -> f32 {
        if self.has_day() && !(CAT_GIFT_OFF..CAT_GIFT_ON).contains(&clock.rem_euclid(DAY_PERIOD)) {
            CAT_GIFT_CHANCE
        } else {
            0.0
        }
    }

    /// 日光探测器读取的太阳角度。 / The sun angle read by daylight detectors.
    pub fn sun_angle(self, clock: i64) -> f32 {
        if self.has_day() {
            sun_angle(clock)
        } else {
            0.0
        }
    }
}

/// 本世界的属性值：包改了时间线时按本世界的时间线表采样（[`crate::timeline`]），否则按这些层
/// 走原版关键帧的快路径。玩法代码读这一组；上面不带维度的那一组只是快路径本身。
///
/// The world's attribute values: sampled from the world's timeline table when packs changed
/// timelines ([`crate::timeline`]), otherwise the vanilla keyframe fast path of these layers.
/// Gameplay reads this group; the dimension-less group above is only the fast path itself.
impl Timelines {
    /// `EnvironmentAttributes.MONSTERS_BURN`：只有 `day` 时间线会把它设成真。
    /// `EnvironmentAttributes.MONSTERS_BURN`: only the `day` timeline sets it.
    pub fn monsters_burn_in(self, dimension: &DimensionFacts, clock: i64) -> bool {
        self.pack_bool(Attribute::MonstersBurn, dimension, false, clock)
            .unwrap_or_else(|| self.has_day() && monsters_burn(clock))
    }

    /// `EnvironmentAttributes.CREAKING_ACTIVE`：没有时间线改它时恒假。
    /// `EnvironmentAttributes.CREAKING_ACTIVE`: false unless a timeline changes it.
    pub fn creaking_active_in(self, dimension: &DimensionFacts, clock: i64) -> bool {
        self.pack_bool(Attribute::CreakingActive, dimension, false, clock)
            .unwrap_or_else(|| self.has_day() && creaking_active(clock))
    }

    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN`（`TriState`）：没有时间线改它时停在 `DEFAULT`，
    /// 是 `None`，眼眸花不动。
    ///
    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN` (a `TriState`): without a timeline changing it
    /// the value stays at `DEFAULT`, `None`, and eyeblossoms keep their state.
    pub fn eyeblossom_open_in(self, dimension: &DimensionFacts, clock: i64) -> Option<bool> {
        match self.value_in(
            Attribute::EyeblossomOpen,
            dimension,
            Value::TriState(None),
            clock,
        ) {
            Some(Value::TriState(state)) => state,
            _ => self.has_day().then(|| eyeblossom_open(clock)),
        }
    }

    /// `BEES_STAY_IN_HIVE` 的时间线部分；天气层由调用方另加。
    /// The timeline part of `BEES_STAY_IN_HIVE`; callers add the weather layers.
    pub fn bees_stay_in_hive_in(self, dimension: &DimensionFacts, clock: i64) -> bool {
        self.pack_bool(Attribute::BeesStayInHive, dimension, false, clock)
            .unwrap_or_else(|| self.has_day() && bees_stay_in_hive(clock))
    }

    /// `ServerLevel.getMoonBrightness`：没有 `moon` 时间线时停在 `MOON_PHASE` 的缺省值满月。
    /// `ServerLevel.getMoonBrightness`: a full moon, the `MOON_PHASE` default, without the
    /// `moon` timeline.
    pub fn moon_brightness_in(self, dimension: &DimensionFacts, clock: i64) -> f32 {
        if let Some(Value::Index(phase)) =
            self.value_in(Attribute::MoonPhase, dimension, Value::Index(0), clock)
        {
            return MOON_BRIGHTNESS_PER_PHASE[usize::from(phase) % MOON_BRIGHTNESS_PER_PHASE.len()];
        }
        self.moon_brightness(clock)
    }

    /// `SURFACE_SLIME_SPAWN_CHANCE`：没有 `moon` 时间线时是缺省值 0。
    /// `SURFACE_SLIME_SPAWN_CHANCE`: the default 0 without the `moon` timeline.
    pub fn surface_slime_spawn_chance_in(self, dimension: &DimensionFacts, clock: i64) -> f32 {
        match self.pack_float(Attribute::SurfaceSlimeSpawnChance, dimension, 0.0, clock) {
            Some(chance) => chance.clamp(0.0, 1.0),
            None => self.surface_slime_spawn_chance(clock),
        }
    }

    /// `CAT_WAKING_UP_GIFT_CHANCE`：没有 `day` 时间线时是缺省 0。
    /// `CAT_WAKING_UP_GIFT_CHANCE`: the 0 default without the `day` timeline.
    pub fn cat_waking_up_gift_chance_in(self, dimension: &DimensionFacts, clock: i64) -> f32 {
        match self.pack_float(Attribute::CatWakingUpGiftChance, dimension, 0.0, clock) {
            Some(chance) => chance.clamp(0.0, 1.0),
            None => self.cat_waking_up_gift_chance(clock),
        }
    }

    /// `TURTLE_EGG_HATCH_CHANCE`：缺省 0.002，`day` 时间线在黎明前升到 1。
    /// `TURTLE_EGG_HATCH_CHANCE`: 0.002 by default, raised to 1 before dawn by the `day`
    /// timeline.
    pub fn turtle_egg_hatch_chance_in(self, dimension: &DimensionFacts, clock: i64) -> f32 {
        self.pack_float(Attribute::TurtleEggHatchChance, dimension, 0.002, clock)
            .map(|chance| chance.clamp(0.0, 1.0))
            .unwrap_or_else(|| self.turtle_egg_hatch_chance(clock))
    }

    /// `SUN_ANGLE`：没有 `day` 时间线时停在缺省值 0。
    /// `SUN_ANGLE`: 0 (the default) without the `day` timeline.
    pub fn sun_angle_in(self, dimension: &DimensionFacts, clock: i64) -> f32 {
        self.pack_float(Attribute::SunAngle, dimension, 0.0, clock)
            .unwrap_or_else(|| self.sun_angle(clock))
    }
}

/// 按维度求 `Level.updateSkyBrightness()`：有 `day` 时间线的维度就是 [`sky_darken`]；
/// 别的维度用维度层的 `sky_light_level`（下界 4、末地 15），天气层只有
/// `Level.canHaveWeather()` 的维度才叠（`EnvironmentAttributeSystem.addDynamicLayers`）。
///
/// `Level.updateSkyBrightness()` per dimension: [`sky_darken`] where the `day` timeline
/// applies, otherwise the dimension layer's `sky_light_level` (4 in the Nether, 15 in the
/// End). Weather layers only exist where `Level.canHaveWeather()` holds.
pub fn sky_darken_in(dimension: &DimensionFacts, total_ticks: i64, rain: f32, thunder: f32) -> i32 {
    Timelines::of(dimension).sky_darken(dimension, total_ticks, rain, thunder)
}

/// 按维度求 `EnvironmentAttributes.MONSTERS_BURN`：只有 `day` 时间线会把它设成真。
///
/// `EnvironmentAttributes.MONSTERS_BURN` per dimension: only the `day` timeline sets it.
pub fn monsters_burn_in(dimension: &DimensionFacts, total_ticks: i64) -> bool {
    Timelines::of(dimension).monsters_burn_in(dimension, total_ticks)
}

/// 按维度求 `EnvironmentAttributes.CREAKING_ACTIVE`：没有时间线改它时恒假；原版只有 `day`
/// 时间线改它。
///
/// `EnvironmentAttributes.CREAKING_ACTIVE` per dimension: false unless a timeline changes it;
/// in vanilla only the `day` timeline does.
pub fn creaking_active_in(dimension: &DimensionFacts, total_ticks: i64) -> bool {
    Timelines::of(dimension).creaking_active_in(dimension, total_ticks)
}

/// 按维度求 `EnvironmentAttributes.EYEBLOSSOM_OPEN`（`TriState`）：有 `day` 时间线的维度按
/// [`eyeblossom_open`] 给出真或假；别的维度停在缺省值 `DEFAULT`，是 `None`，眼眸花不动。
///
/// `EnvironmentAttributes.EYEBLOSSOM_OPEN` (a `TriState`) per dimension: where the `day`
/// timeline applies it is [`eyeblossom_open`]; elsewhere it stays at the `DEFAULT` default,
/// `None`, and eyeblossoms keep their state.
pub fn eyeblossom_open_in(dimension: &DimensionFacts, total_ticks: i64) -> Option<bool> {
    Timelines::of(dimension).eyeblossom_open_in(dimension, total_ticks)
}

/// 按维度求 `ServerLevel.getMoonBrightness`：没有 `moon` 时间线的维度停在
/// `MOON_PHASE` 的缺省值满月，亮度 1。
///
/// `ServerLevel.getMoonBrightness` per dimension: without the `moon` timeline the phase
/// stays at the `MOON_PHASE` default, a full moon (brightness 1).
pub fn moon_brightness_in(dimension: &DimensionFacts, total_ticks: i64) -> f32 {
    Timelines::of(dimension).moon_brightness_in(dimension, total_ticks)
}

/// 按维度求 `SURFACE_SLIME_SPAWN_CHANCE`：没有 `moon` 时间线时是缺省值 0。
///
/// `SURFACE_SLIME_SPAWN_CHANCE` per dimension: the default 0 without the `moon` timeline.
pub fn surface_slime_spawn_chance_in(dimension: &DimensionFacts, total_ticks: i64) -> f32 {
    Timelines::of(dimension).surface_slime_spawn_chance_in(dimension, total_ticks)
}

/// 按维度求 `BEES_STAY_IN_HIVE` 的时间线部分；天气层由调用方另加。
///
/// The timeline part of `BEES_STAY_IN_HIVE` per dimension; callers add the weather layers.
pub fn bees_stay_in_hive_in(dimension: &DimensionFacts, total_ticks: i64) -> bool {
    Timelines::of(dimension).bees_stay_in_hive_in(dimension, total_ticks)
}

/// `minecraft:gameplay/cat_waking_up_gift_chance` 在 `day` 时间线上的两个关键帧
/// （`constant` 步进）：362 刻起 0，23667 刻起 0.7。属性缺省 0，`maximum` 叠上去。
///
/// The two `constant` keyframes of `minecraft:gameplay/cat_waking_up_gift_chance` on the
/// `day` timeline: 0 from tick 362, 0.7 from tick 23667, `maximum`-ed over the 0 default.
const CAT_GIFT_OFF: i64 = 362;
const CAT_GIFT_ON: i64 = 23_667;
const CAT_GIFT_CHANCE: f32 = 0.7;

/// 按维度求 `EnvironmentAttributes.CAT_WAKING_UP_GIFT_CHANCE`：没有 `day` 时间线时是缺省 0。
///
/// `EnvironmentAttributes.CAT_WAKING_UP_GIFT_CHANCE` per dimension: the 0 default
/// without the `day` timeline.
pub fn cat_waking_up_gift_chance_in(dimension: &DimensionFacts, total_ticks: i64) -> f32 {
    Timelines::of(dimension).cat_waking_up_gift_chance_in(dimension, total_ticks)
}

/// 按维度求 `TURTLE_EGG_HATCH_CHANCE`：缺省 0.002，主世界 `day` 时间线在黎明前升到 1。
///
/// `TURTLE_EGG_HATCH_CHANCE` per dimension: 0.002 by default, raised to 1 before dawn by the
/// overworld `day` timeline.
pub fn turtle_egg_hatch_chance_in(dimension: &DimensionFacts, total_ticks: i64) -> f32 {
    Timelines::of(dimension).turtle_egg_hatch_chance_in(dimension, total_ticks)
}

/// 主世界 `minecraft:day` 时间线的周期。
///
/// The period of the overworld `minecraft:day` timeline.
pub const DAY_PERIOD: i64 = 24_000;

/// 官方 `Mth.lerp(alpha, from, to)`：`from + alpha * (to - from)`。
///
/// 每一步都是单独的 f32 运算，和 JVM 的 fsub / fmul / fadd 一致；不能用
/// `mul_add`，那会把两步合成一步，舍入不同。
///
/// Official `Mth.lerp(alpha, from, to)`: `from + alpha * (to - from)`.
/// Each step is a separate f32 operation, matching the JVM's fsub / fmul / fadd;
/// `mul_add` would fuse them and round differently.
pub fn lerp(alpha: f32, from: f32, to: f32) -> f32 {
    from + alpha * (to - from)
}

/// `minecraft:gameplay/sky_light_level` 的关键帧（`data/minecraft/timeline/day.json`）。
///
/// 官方 `KeyframeTrackSampler.bakeSegments` 在周期轨道前后各补一段：最后一项
/// `22330 - 24000 = -1670` 接第一项 `133`，以及最后一项 `22330` 接
/// `133 + 24000 = 24133`。破晓和黎明因此是渐变的，不是突跳。
///
/// Keyframes of `minecraft:gameplay/sky_light_level`
/// (`data/minecraft/timeline/day.json`). Vanilla's
/// `KeyframeTrackSampler.bakeSegments` prepends and appends wrap segments
/// (`22330 - 24000 = -1670` → `133`, and `22330` → `133 + 24000 = 24133`),
/// so dawn and sunrise are gradual.
const SKY_LIGHT_LEVEL_SEGMENTS: [(i64, f32, i64, f32); 5] = [
    (-1_670, 0.266_666_68, 133, 1.0),
    (133, 1.0, 11_867, 1.0),
    (11_867, 1.0, 13_670, 0.266_666_68),
    (13_670, 0.266_666_68, 22_330, 0.266_666_68),
    (22_330, 0.266_666_68, 24_133, 1.0),
];

/// `WeatherAttributes.RAIN` 对 `SKY_LIGHT_LEVEL` 的 `ALPHA_BLEND(4.0, 0.3125)`。
const WEATHER_VALUE: f32 = 4.0;
const RAIN_ALPHA: f32 = 0.3125;
/// `WeatherAttributes.THUNDER` 的 `ALPHA_BLEND(4.0, 0.52734375)`。
const THUNDER_ALPHA: f32 = 0.527_343_75;

/// 一整个昼夜循环里 `SKY_LIGHT_LEVEL` 的时间线系数。
///
/// 段内是官方 `LerpFunction.ofFloat()`（`Mth.lerp`）的线性插值，周期用
/// `Math.floorMod(totalTicks, 24000)` 折回。`totalTicks` 是主世界时钟的整数刻。
///
/// The timeline's `SKY_LIGHT_LEVEL` factor at a clock tick. Segments use vanilla's
/// `LerpFunction.ofFloat()` (`Mth.lerp`); `Math.floorMod(totalTicks, 24000)` wraps
/// the period. `totalTicks` is the overworld clock's whole ticks.
pub fn day_sky_light_factor(total_ticks: i64) -> f32 {
    // `Math.floorMod(J, I)` 返回 int，Rust 这边用 rem_euclid 对同一个周期。
    //
    // `Math.floorMod(J, I)` returns an int; Rust's rem_euclid matches it.
    let ticks = total_ticks.rem_euclid(DAY_PERIOD);
    for &(from_ticks, from_value, to_ticks, to_value) in &SKY_LIGHT_LEVEL_SEGMENTS {
        if ticks < to_ticks {
            if ticks <= from_ticks {
                return from_value;
            }
            let alpha = (ticks - from_ticks) as f32 / (to_ticks - from_ticks) as f32;
            return lerp(alpha, from_value, to_value);
        }
    }
    SKY_LIGHT_LEVEL_SEGMENTS[4].3
}

/// `minecraft:gameplay/monsters_burn` 在 `minecraft:day` 时间线上的两个关键帧：
/// 12542 刻起为假，23460 刻起为真（布尔轨道是步进的，不插值）。
const MONSTERS_BURN_OFF: i64 = mc_bamboo_data::environment::BEES_STAY_IN_HIVE_START_TICK;
const MONSTERS_BURN_ON: i64 = mc_bamboo_data::environment::BEES_STAY_IN_HIVE_END_TICK;

/// 主世界的 `EnvironmentAttributes.MONSTERS_BURN`：属性缺省值假，`day` 时间线用
/// `or` 叠上去，所以就是时间线在这个时钟刻的值。
///
/// The overworld `MONSTERS_BURN`: the attribute defaults to false and the `day`
/// timeline is applied with `or`, so the value is the timeline's step at this tick.
pub fn monsters_burn(total_ticks: i64) -> bool {
    let ticks = total_ticks.rem_euclid(DAY_PERIOD);
    !(MONSTERS_BURN_OFF..MONSTERS_BURN_ON).contains(&ticks)
}

/// 主世界的 `EnvironmentAttributes.BEES_STAY_IN_HIVE`：`day` 时间线用 `or`
/// 叠在缺省值假上，所以取值就是这两条关键帧之间的那一段。
///
/// The overworld `BEES_STAY_IN_HIVE`: the `day` timeline is applied with `or`
/// on top of the false default, so it is true between these two keyframes.
pub fn bees_stay_in_hive(total_ticks: i64) -> bool {
    let ticks = total_ticks.rem_euclid(mc_bamboo_data::environment::DAY_PERIOD_TICKS);
    (mc_bamboo_data::environment::BEES_STAY_IN_HIVE_START_TICK
        ..mc_bamboo_data::environment::BEES_STAY_IN_HIVE_END_TICK)
        .contains(&ticks)
}

/// 主世界的 `EnvironmentAttributes.CREAKING_ACTIVE`：`day` 时间线用 `or`
/// 叠在缺省值假上，取值就是两条关键帧之间的那一段（夜里）。
///
/// The overworld `CREAKING_ACTIVE`: true between the two `day` keyframes.
pub fn creaking_active(total_ticks: i64) -> bool {
    let ticks = total_ticks.rem_euclid(mc_bamboo_data::environment::DAY_PERIOD_TICKS);
    (mc_bamboo_data::environment::CREAKING_ACTIVE_START_TICK
        ..mc_bamboo_data::environment::CREAKING_ACTIVE_END_TICK)
        .contains(&ticks)
}

/// 主世界的 `EnvironmentAttributes.EYEBLOSSOM_OPEN`：`day` 时间线直接覆盖缺省值，
/// 两条关键帧之间（夜里）是真，其余时间（首帧之前绕回末帧）是假。
///
/// The overworld `EYEBLOSSOM_OPEN`: the `day` timeline overrides the default, true
/// between the two keyframes (at night) and false otherwise.
pub fn eyeblossom_open(total_ticks: i64) -> bool {
    let ticks = total_ticks.rem_euclid(mc_bamboo_data::environment::DAY_PERIOD_TICKS);
    (mc_bamboo_data::environment::EYEBLOSSOM_OPEN_START_TICK
        ..mc_bamboo_data::environment::EYEBLOSSOM_OPEN_END_TICK)
        .contains(&ticks)
}

/// `minecraft:visual/sun_angle` 的关键帧（`data/minecraft/timeline/day.json`）：6000 刻两帧，
/// 先 360 后 0，`KeyframeTrackSampler.bakeSegments` 补上前后两段绕回，中间那段长度是 0。
/// 每段的 `(起点刻, 起点值, 终点刻, 终点值)`。
///
/// Keyframes of `minecraft:visual/sun_angle`: two frames at tick 6000 (360 then 0); the
/// baked wrap segments surround a zero-length middle one.
const SUN_ANGLE_SEGMENTS: [(i64, f32, i64, f32); 3] = [
    (6_000 - DAY_PERIOD, 0.0, 6_000, 360.0),
    (6_000, 360.0, 6_000, 0.0),
    (6_000, 0.0, 6_000 + DAY_PERIOD, 360.0),
];

/// 这条轨迹的 `ease`：`cubic_bezier [x1, y1, x2, y2]`。
const SUN_ANGLE_EASE: [f32; 4] = [0.362, 0.241, 0.638, 0.759];

/// `EasingType.CubicBezier.CubicCurve`：`((a t + b) t + c) t`。
#[derive(Clone, Copy)]
struct CubicCurve {
    a: f32,
    b: f32,
    c: f32,
}

impl CubicCurve {
    /// `curveFromControls(p1, p2)`。
    fn from_controls(p1: f32, p2: f32) -> Self {
        Self {
            a: 3.0 * p1 - 3.0 * p2 + 1.0,
            b: -6.0 * p1 + 3.0 * p2,
            c: 3.0 * p1,
        }
    }

    /// `sample`。
    fn sample(self, t: f32) -> f32 {
        ((self.a * t + self.b) * t + self.c) * t
    }

    /// `sampleGradient`。
    fn gradient(self, t: f32) -> f32 {
        (3.0 * self.a * t + 2.0 * self.b) * t + self.c
    }
}

/// `EasingType.CubicBezier.NEWTON_RAPHSON_ITERATIONS`。
const NEWTON_ITERATIONS: usize = 4;
/// 牛顿法和二分法共用的误差门限，也是梯度太小的门限。
const BEZIER_EPSILON: f32 = 1.0e-5;
/// 牛顿法每步最多走多远（`MAX_STEP`）。
const BEZIER_MAX_STEP: f32 = 0.25;
/// 二分最多走的步数。官方是 `while (low < high)`，`f32` 上几十步就收敛；这里加个上限防死循环。
const BISECT_LIMIT: usize = 256;

/// `EasingType.CubicBezier.apply`：先用牛顿法（不行再二分）从 `x` 曲线反解参数 `t`，再取
/// `y` 曲线的值。每一步都是单独的 `f32` 运算，和 JVM 一样。
///
/// `EasingType.CubicBezier.apply`: solve `t` on the x curve with Newton's method, falling
/// back to bisection, then sample the y curve, in separate `f32` steps like the JVM.
pub(crate) fn cubic_bezier(controls: [f32; 4], x: f32) -> f32 {
    let [x1, y1, x2, y2] = controls;
    let x_curve = CubicCurve::from_controls(x1, x2);
    let y_curve = CubicCurve::from_controls(y1, y2);
    let mut t = x;
    let mut solved = None;
    for _ in 0..NEWTON_ITERATIONS {
        let error = x_curve.sample(t) - x;
        if error.abs() < BEZIER_EPSILON {
            solved = Some(t);
            break;
        }
        let gradient = x_curve.gradient(t);
        if gradient < BEZIER_EPSILON {
            break;
        }
        let step = error / gradient;
        // `Mth.clamp(float, float, float)`。
        let step = if step < -BEZIER_MAX_STEP {
            -BEZIER_MAX_STEP
        } else {
            step.min(BEZIER_MAX_STEP)
        };
        t -= step;
    }
    let t = solved.unwrap_or_else(|| {
        // `solveTBisect(x, guess)`。
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        let mut guess = t;
        for _ in 0..BISECT_LIMIT {
            if low >= high {
                break;
            }
            let error = x_curve.sample(guess) - x;
            if error.abs() < BEZIER_EPSILON {
                break;
            }
            if error < 0.0 {
                low = guess;
            } else {
                high = guess;
            }
            guess = (high + low) / 2.0;
        }
        guess
    });
    y_curve.sample(t)
}

/// 主世界的 `EnvironmentAttributes.SUN_ANGLE`（度）：`day` 时间线覆盖缺省值 0，段内先过
/// 三次贝塞尔缓动再 `Mth.lerp`（`ANGLE_DEGREES` 的 `keyframeLerp` 是 `ofFloat`）。正午 0、
/// 午夜 180。
///
/// The overworld `SUN_ANGLE` in degrees: the `day` timeline overrides the 0 default; each
/// segment eases through the cubic bezier, then `Mth.lerp`s. Noon is 0, midnight 180.
pub fn sun_angle(total_ticks: i64) -> f32 {
    let ticks = total_ticks.rem_euclid(DAY_PERIOD);
    for &(from_ticks, from_value, to_ticks, to_value) in &SUN_ANGLE_SEGMENTS {
        if ticks < to_ticks {
            if ticks <= from_ticks {
                return from_value;
            }
            let alpha = (ticks - from_ticks) as f32 / (to_ticks - from_ticks) as f32;
            return lerp(cubic_bezier(SUN_ANGLE_EASE, alpha), from_value, to_value);
        }
    }
    SUN_ANGLE_SEGMENTS[2].3
}

/// 按维度求 `SUN_ANGLE`：没有 `day` 时间线的维度停在缺省值 0。
///
/// `SUN_ANGLE` per dimension: 0 (the default) without the `day` timeline.
pub fn sun_angle_in(dimension: &DimensionFacts, total_ticks: i64) -> f32 {
    Timelines::of(dimension).sun_angle_in(dimension, total_ticks)
}

/// 按周期关键帧表（官方 `KeyframeTrackSampler` + `LerpFunction.ofConstant()`）查当前活动：
/// `[from, to)` 取 `from` 的值，首帧之前（`0..first`）绕回最后一帧的值。
///
/// Evaluates a periodic step-function activity track (`KeyframeTrackSampler` with
/// `LerpFunction.ofConstant()`): `[from, to)` yields `from`'s value, and ticks before the
/// first keyframe wrap around to the last keyframe's value.
fn activity_on_track(
    total_ticks: i64,
    period: i64,
    keyframes: &[(i64, &str)],
) -> crate::entity::mob::brain::Activity {
    use crate::entity::mob::brain::Activity;
    let ticks = total_ticks.rem_euclid(period);
    let name = keyframes
        .iter()
        .rev()
        .find(|&&(at, _)| ticks >= at)
        .or_else(|| keyframes.last())
        .map_or("idle", |&(_, name)| name);
    Activity::by_name(name).unwrap_or(Activity::Idle)
}

/// 按维度求 `EnvironmentAttributes.VILLAGER_ACTIVITY`：原版三个维度都叠 `#universal` 的村民日程。
///
/// `EnvironmentAttributes.VILLAGER_ACTIVITY` per dimension: every vanilla dimension layers the
/// `#universal` villager schedule.
pub fn villager_activity_in(
    dimension: &DimensionFacts,
    total_ticks: i64,
) -> crate::entity::mob::brain::Activity {
    pack_activity(Attribute::VillagerActivity, dimension, total_ticks)
        .unwrap_or_else(|| villager_activity(total_ticks))
}

/// 按维度求 `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`。
/// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY` per dimension.
pub fn baby_villager_activity_in(
    dimension: &DimensionFacts,
    total_ticks: i64,
) -> crate::entity::mob::brain::Activity {
    pack_activity(Attribute::BabyVillagerActivity, dimension, total_ticks)
        .unwrap_or_else(|| baby_villager_activity(total_ticks))
}

/// 包改了时间线时按通用采样器求一个数值属性。
/// A float attribute from the generic sampler when packs changed timelines.
fn pack_float(
    attribute: Attribute,
    dimension: &DimensionFacts,
    base: f32,
    total_ticks: i64,
) -> Option<f32> {
    match timeline::value(attribute, dimension, Value::Float(base), total_ticks)? {
        Value::Float(value) => Some(value),
        _ => Some(base),
    }
}

/// 包改了时间线时按通用采样器求一个活动属性（缺省 `idle`）；本端没建模的活动当 `idle`。
/// An activity attribute from the generic sampler (default `idle`); unmodelled activities read as
/// `idle`.
fn pack_activity(
    attribute: Attribute,
    dimension: &DimensionFacts,
    total_ticks: i64,
) -> Option<crate::entity::mob::brain::Activity> {
    use crate::entity::mob::brain::Activity;
    const IDLE: u8 = 1;
    let value = timeline::value(attribute, dimension, Value::Index(IDLE), total_ticks)?;
    let name = match value {
        Value::Index(index) => ACTIVITIES.get(usize::from(index)).copied(),
        _ => None,
    };
    Some(name.and_then(Activity::by_name).unwrap_or(Activity::Idle))
}

/// 主世界的 `EnvironmentAttributes.VILLAGER_ACTIVITY`（`villager_schedule.json`）。
///
/// The overworld `EnvironmentAttributes.VILLAGER_ACTIVITY` (`villager_schedule.json`).
pub fn villager_activity(total_ticks: i64) -> crate::entity::mob::brain::Activity {
    activity_on_track(
        total_ticks,
        mc_bamboo_data::villager::VILLAGER_SCHEDULE_PERIOD_TICKS,
        mc_bamboo_data::villager::VILLAGER_ACTIVITY_KEYFRAMES,
    )
}

/// 主世界的 `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`（`villager_schedule.json`）。
///
/// The overworld `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY` (`villager_schedule.json`).
pub fn baby_villager_activity(total_ticks: i64) -> crate::entity::mob::brain::Activity {
    activity_on_track(
        total_ticks,
        mc_bamboo_data::villager::VILLAGER_SCHEDULE_PERIOD_TICKS,
        mc_bamboo_data::villager::BABY_VILLAGER_ACTIVITY_KEYFRAMES,
    )
}

/// `minecraft:moon` 时间线的周期：八个月相各一天。
pub const MOON_PERIOD: i64 = 192_000;

/// `DimensionType.MOON_BRIGHTNESS_PER_PHASE`，按 `MoonPhase.index()` 排。
const MOON_BRIGHTNESS_PER_PHASE: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

/// `ServerLevel.getMoonBrightness(pos)`：`minecraft:visual/moon_phase` 轨道每 24000 刻
/// 换一个月相（常数缓动），再查每个月相的亮度。
///
/// `ServerLevel.getMoonBrightness`: the moon phase track steps every 24000 ticks.
pub fn moon_brightness(total_ticks: i64) -> f32 {
    let phase = total_ticks.rem_euclid(MOON_PERIOD) / DAY_PERIOD;
    MOON_BRIGHTNESS_PER_PHASE[phase as usize]
}

/// `EnvironmentAttributes.SURFACE_SLIME_SPAWN_CHANCE` 在主世界的值：缺省 0，`minecraft:moon`
/// 时间线用 `maximum` 叠上「月亮亮度 × 0.5」（常数缓动，每个月相一档）。
///
/// The overworld value of `EnvironmentAttributes.SURFACE_SLIME_SPAWN_CHANCE`: default 0,
/// raised by the `minecraft:moon` timeline (`maximum` modifier, constant easing) to half the
/// moon brightness of the current phase.
pub fn surface_slime_spawn_chance(total_ticks: i64) -> f32 {
    moon_brightness(total_ticks) * 0.5
}

/// `DifficultyInstance.calculateDifficulty`：区域难度。`difficulty` 是难度 ID，
/// `clock_ticks` 是主世界时钟，`inhabited` 是区块的 `InhabitedTime`。
/// 每一步都是 f32 运算，和官方一致。
///
/// `DifficultyInstance.calculateDifficulty`, step by step in f32.
pub fn effective_difficulty(
    difficulty: i32,
    clock_ticks: i64,
    inhabited: i64,
    moon_brightness: f32,
) -> f32 {
    if difficulty == 0 {
        return 0.0;
    }
    let hard = difficulty == 3;
    let mut scale = 0.75_f32;
    let day = ((clock_ticks as f32 + -72_000.0) / 1_440_000.0).clamp(0.0, 1.0) * 0.25;
    scale += day;
    let mut local = 0.0_f32;
    local += (inhabited as f32 / 3_600_000.0).clamp(0.0, 1.0) * if hard { 1.0 } else { 0.75 };
    local += (moon_brightness * 0.25).clamp(0.0, day);
    if difficulty == 1 {
        local *= 0.5;
    }
    scale += local;
    difficulty as f32 * scale
}

/// 官方 `WeatherAttributes.addBuiltinLayers` 的雨 / 雷暴层。
///
/// `rain` 是 `Level.getRainLevel(1)`，`thunder` 是 `Level.getThunderLevel(1)`，
/// 两者都由调用方从 `oRainLevel` / `oThunderLevel` 按 `Mth.lerp(1, o, now)` 算好。
/// 先按「雨但不打雷」的强度把值混向 4.0，再按雷暴强度混一次，
/// 最后 `EnvironmentAttribute.sanitizeValue` 裁到 [0,15]。
///
/// Vanilla's `WeatherAttributes.addBuiltinLayers` rain / thunder layers.
/// `rain` is `Level.getRainLevel(1)` and `thunder` is `Level.getThunderLevel(1)`,
/// both computed by the caller with `Mth.lerp(1, o, now)`. The rain-only strength
/// blends towards 4.0 first, then the thunder strength blends again; finally
/// `EnvironmentAttribute.sanitizeValue` clamps into [0, 15].
pub fn sky_light_level_with_weather(level: f32, rain: f32, thunder: f32) -> f32 {
    let rain_only = rain - thunder;
    let mut value = level;
    if rain_only > 0.0 {
        // `FloatModifier.ALPHA_BLEND`：先从当前值混向 4.0，再按雨强做状态变化插值。
        let modified = lerp(RAIN_ALPHA, value, WEATHER_VALUE);
        value = lerp(rain_only, value, modified);
    }
    if thunder > 0.0 {
        let modified = lerp(THUNDER_ALPHA, value, WEATHER_VALUE);
        value = lerp(thunder, value, modified);
    }
    value.clamp(0.0, MAX_SKY_LIGHT)
}

/// `Level.updateSkyBrightness()` 的结果：`(15.0 - SKY_LIGHT_LEVEL) as i32`。
///
/// Java 的 `f2i` 对非负数截断；这里的值被裁到 [0,15]，所以直接截断。
///
/// The result of `Level.updateSkyBrightness()`: `(15.0 - SKY_LIGHT_LEVEL) as i32`.
/// Java's `f2i` truncates non-negative values; the value is clamped into [0, 15].
pub fn sky_darken(total_ticks: i64, rain: f32, thunder: f32) -> i32 {
    let day = day_sky_light_factor(total_ticks);
    let level = sky_light_level_with_weather(MAX_SKY_LIGHT * day, rain, thunder);
    (MAX_SKY_LIGHT - level) as i32
}

/// `Level.getRainLevel(1)` / `getThunderLevel(1)` 的当前渐变强度。
///
/// `getThunderLevel(1)` 还乘了 `getRainLevel(1)`，和官方的两步 f32 运算一致。
///
/// The current smoothed `Level.getRainLevel(1)` / `getThunderLevel(1)` values.
/// `getThunderLevel(1)` also multiplies by `getRainLevel(1)`, matching
/// vanilla's two f32 operations.
pub fn weather_levels(o_rain: f32, rain: f32, o_thunder: f32, thunder: f32) -> (f32, f32) {
    let rain_now = lerp(1.0, o_rain, rain);
    let thunder_now = lerp(1.0, o_thunder, thunder) * rain_now;
    (rain_now, thunder_now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turtle_egg_hatch_chance_only_peaks_in_the_overworld_before_dawn() {
        for (ticks, chance) in [
            (21_061, 0.002),
            (21_062, 1.0),
            (21_904, 1.0),
            (21_905, 0.002),
            (21_500 + DAY_PERIOD, 1.0),
        ] {
            for dim in [DimId::Overworld, DimId::Nether, DimId::End] {
                let expected = if dim == DimId::Overworld {
                    chance
                } else {
                    0.002
                };
                assert_eq!(
                    turtle_egg_hatch_chance_in(DimensionFacts::of(dim), ticks),
                    expected,
                    "{dim:?} at {ticks}"
                );
            }
        }
    }

    #[test]
    fn timeline_layers_append_after_weather_and_keep_repeated_multipliers() {
        use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};
        let day = ["minecraft:day".to_owned()];
        let overworld = Timelines::for_test(&OVERWORLD, &day);
        let nether = Timelines::for_test(&NETHER, &day);
        let end = Timelines::for_test(&END, &day);
        // 午夜 day 乘 4/15。主世界默认层先把 15 变成 4，天气混向 4，再乘一次。
        // At midnight day multiplies by 4/15. Weather blends towards 4 before the second day layer.
        assert_eq!(overworld.sky_darken(&OVERWORLD, 18_000, 1.0, 1.0), 13);
        assert_eq!(nether.sky_darken(&NETHER, 18_000, 1.0, 1.0), 13);
        assert_eq!(end.sky_darken(&END, 18_000, 1.0, 1.0), 11);
        let twice = Timelines::for_test(
            &OVERWORLD,
            &["minecraft:day".into(), "minecraft:day".into()],
        );
        assert_eq!(twice.sky_darken(&OVERWORLD, 18_000, 1.0, 1.0), 14);
        assert_eq!(end.sun_angle(18_000), 180.0);
        assert_eq!(end.cat_waking_up_gift_chance(23_667), 0.7);
        assert_eq!(end.turtle_egg_hatch_chance(21_062), 1.0);
        assert_eq!(end.turtle_egg_hatch_chance(21_905), 0.002);
        assert_eq!(Timelines::of(&END).turtle_egg_hatch_chance(21_062), 0.002);
        assert_eq!(end.moon_brightness(96_000), 1.0);
    }

    #[test]
    fn timeline_moon_and_early_game_keep_the_biome_and_dimension_layers() {
        use mc_bamboo_data::{dimension::NETHER, registries::biome};
        let layers = Timelines::for_test(
            &NETHER,
            &["minecraft:moon".into(), "minecraft:early_game".into()],
        );
        assert!(!layers.has_day());
        assert_eq!(layers.moon_brightness(96_000), 0.0);
        assert_eq!(layers.surface_slime_spawn_chance(24_000), 0.375);
        assert!(!layers.allows_patrol(119_999, biome::PLAINS));
        assert!(layers.allows_patrol(120_000, biome::PLAINS));
        assert!(!layers.allows_patrol(120_000, biome::MUSHROOM_FIELDS));
        assert!(Timelines::of(&NETHER).allows_patrol(0, biome::PLAINS));
    }

    #[test]
    fn the_cat_gift_chance_follows_the_day_timeline_steps() {
        let overworld = DimensionFacts::of(DimId::Overworld);
        let nether = DimensionFacts::of(DimId::Nether);
        for (ticks, chance) in [
            (0, 0.7),
            (361, 0.7),
            (362, 0.0),
            (18_000, 0.0),
            (23_666, 0.0),
            (23_667, 0.7),
            (24_000 * 3 + 100, 0.7),
            (-1, 0.7),
        ] {
            assert_eq!(
                cat_waking_up_gift_chance_in(overworld, ticks),
                chance,
                "{ticks}"
            );
        }
        assert_eq!(cat_waking_up_gift_chance_in(nether, 0), 0.0);
    }

    #[test]
    fn keyframes_and_period_match_the_official_timeline() {
        assert_eq!(day_sky_light_factor(133), 1.0);
        assert_eq!(day_sky_light_factor(6000), 1.0);
        assert_eq!(day_sky_light_factor(11_867), 1.0);
        assert_eq!(day_sky_light_factor(13_670), 0.266_666_68);
        assert_eq!(day_sky_light_factor(18_000), 0.266_666_68);
        assert_eq!(day_sky_light_factor(22_330), 0.266_666_68);
        // 周期轨道从 22330 绕回 133 + 24000，两端值不同，所以 0 刻正在日出。
        assert!(day_sky_light_factor(0) > 0.9);
        assert_eq!(day_sky_light_factor(24_000), day_sky_light_factor(0));
        assert_eq!(day_sky_light_factor(-1), day_sky_light_factor(23_999));
        // 11867 → 13670 的中点按官方 `Mth.lerp` 线性插值。
        let middle = (11_867 + 13_670) / 2;
        assert!((day_sky_light_factor(middle) - 0.633_536_7).abs() < 1e-6);
    }

    #[test]
    fn bees_stay_in_hive_follows_the_day_timeline() {
        use mc_bamboo_data::environment as env;
        assert!(!bees_stay_in_hive(0));
        assert!(!bees_stay_in_hive(env::BEES_STAY_IN_HIVE_START_TICK - 1));
        assert!(bees_stay_in_hive(env::BEES_STAY_IN_HIVE_START_TICK));
        assert!(bees_stay_in_hive(env::BEES_STAY_IN_HIVE_END_TICK - 1));
        assert!(!bees_stay_in_hive(env::BEES_STAY_IN_HIVE_END_TICK));
        // 时间线按 24000 刻循环。
        assert!(bees_stay_in_hive(
            env::BEES_STAY_IN_HIVE_START_TICK + DAY_PERIOD
        ));
    }

    /// 官方 `EasingType.CubicBezier` + `Mth.lerp` 算出的一整天（0..24000 刻）的太阳角度：
    /// 几个刻的原始位，和全部位按 `h = 31 h + bits`（初值 1125899906842597）折出的哈希。
    ///
    /// The whole day of sun angles from vanilla's `EasingType.CubicBezier` and `Mth.lerp`:
    /// a few raw bit patterns and a `31 h + bits` hash of all of them.
    #[test]
    fn sun_angle_matches_the_vanilla_bezier_bit_for_bit() {
        let samples: [(i64, u32); 13] = [
            (0, 1_133_326_314),
            (1, 1_133_326_825),
            (100, 1_133_377_153),
            (3000, 1_134_736_228),
            (5999, 1_135_869_597),
            (6000, 0),
            (6001, 1_009_889_640),
            (9000, 1_107_977_454),
            (12_000, 1_117_470_807),
            (13_000, 1_119_554_284),
            (18_000, 1_127_481_344),
            (23_000, 1_132_805_445),
            (23_999, 1_133_325_805),
        ];
        for (ticks, bits) in samples {
            assert_eq!(sun_angle(ticks).to_bits(), bits, "tick {ticks}");
            assert_eq!(
                sun_angle(ticks + DAY_PERIOD).to_bits(),
                bits,
                "tick {ticks}"
            );
        }
        let mut hash: i64 = 1_125_899_906_842_597;
        for ticks in 0..DAY_PERIOD {
            let bits = i64::from(sun_angle(ticks).to_bits() as i32);
            hash = hash.wrapping_mul(31).wrapping_add(bits);
        }
        assert_eq!(hash, -6_263_443_853_214_023_851);
        assert_eq!(
            sun_angle_in(&mc_bamboo_data::dimension::NETHER, 18_000),
            0.0
        );
        assert_eq!(
            sun_angle_in(&mc_bamboo_data::dimension::OVERWORLD, 18_000),
            180.0
        );
    }

    #[test]
    fn eyeblossoms_open_on_the_overworld_night_only() {
        use mc_bamboo_data::{dimension, environment as env};
        let overworld = &dimension::OVERWORLD;
        assert_eq!(eyeblossom_open_in(overworld, 0), Some(false));
        assert_eq!(eyeblossom_open_in(overworld, 6000), Some(false));
        assert_eq!(
            eyeblossom_open_in(overworld, env::EYEBLOSSOM_OPEN_START_TICK - 1),
            Some(false)
        );
        assert_eq!(
            eyeblossom_open_in(overworld, env::EYEBLOSSOM_OPEN_START_TICK),
            Some(true)
        );
        assert_eq!(eyeblossom_open_in(overworld, 18_000), Some(true));
        assert_eq!(
            eyeblossom_open_in(overworld, env::EYEBLOSSOM_OPEN_END_TICK),
            Some(false)
        );
        assert_eq!(
            eyeblossom_open_in(overworld, 18_000 + DAY_PERIOD),
            Some(true)
        );
        // 下界和末地没有 `day` 时间线，属性停在 `DEFAULT`。
        assert_eq!(eyeblossom_open_in(&dimension::NETHER, 18_000), None);
        assert_eq!(eyeblossom_open_in(&dimension::END, 6000), None);
    }

    #[test]
    fn monsters_burn_follows_the_day_timeline() {
        assert!(monsters_burn(0));
        assert!(monsters_burn(12_541));
        assert!(!monsters_burn(12_542));
        assert!(!monsters_burn(23_459));
        assert!(monsters_burn(23_460));
        assert!(!monsters_burn(24_000 + 18_000));
        assert!(!monsters_burn(-6_000));
    }

    #[test]
    fn moon_and_regional_difficulty() {
        assert_eq!(moon_brightness(0), 1.0);
        assert_eq!(moon_brightness(24_000 * 4), 0.0);
        assert_eq!(moon_brightness(192_000 + 24_000), 0.75);
        // 新世界第一天：普通难度 2 × 0.75。
        assert_eq!(effective_difficulty(2, 0, 0, 1.0), 1.5);
        assert_eq!(effective_difficulty(0, 9_000_000, 9_000_000, 1.0), 0.0);
        // 时钟和人气都封顶时困难难度到 3 × (1 + 1 + 0.25) = 6.75。
        assert_eq!(effective_difficulty(3, 9_000_000, 9_000_000, 1.0), 6.75);
    }

    #[test]
    fn clear_weather_darkens_by_eleven_at_night() {
        // 夜里 15 * 0.26666668 = 4.0000002，15 - 4.0000002 截断成 10 或 11
        // 取决于 f32 舍入；对拍给出官方值，这里只检查范围。
        let night = sky_darken(18_000, 0.0, 0.0);
        assert!((10..=11).contains(&night), "{night}");
        assert_eq!(sky_darken(6000, 0.0, 0.0), 0);
    }

    /// 下界的 `sky_light_level` 是 4、末地 15，都没有 `day` 时间线和天气层；
    /// 主世界走原来的公式。
    ///
    /// The Nether sits at sky light 4 and the End at 15, with neither the `day` timeline
    /// nor weather; the overworld keeps the full formula.
    #[test]
    fn sky_darkening_per_dimension() {
        use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};
        for ticks in [0, 6000, 18_000] {
            assert_eq!(sky_darken_in(&NETHER, ticks, 1.0, 1.0), 11);
            assert_eq!(sky_darken_in(&END, ticks, 1.0, 1.0), 0);
            assert_eq!(
                sky_darken_in(&OVERWORLD, ticks, 1.0, 1.0),
                sky_darken(ticks, 1.0, 1.0)
            );
        }
        assert!(monsters_burn_in(&OVERWORLD, 0));
        assert!(!monsters_burn_in(&NETHER, 0) && !monsters_burn_in(&END, 0));
        // 没有月相时间线：满月。
        assert_eq!(moon_brightness_in(&END, DAY_PERIOD * 4), 1.0);
        assert_eq!(moon_brightness_in(&OVERWORLD, DAY_PERIOD * 4), 0.0);
        assert_eq!(surface_slime_spawn_chance_in(&NETHER, 0), 0.0);
        assert!(!bees_stay_in_hive_in(&NETHER, 13_000));
    }

    #[test]
    fn rain_and_thunder_blend_towards_four() {
        // 晴天正午 15 → `lerp(0.3125, 15, 4)` = 11.5625，再按雨强 1 保持不变。
        let rainy = sky_light_level_with_weather(15.0, 1.0, 0.0);
        assert!((rainy - 11.5625).abs() < 1e-5, "{rainy}");
        // 雷暴时先把 15 混向 4，再按 0.52734375 混一次。
        let stormy = sky_light_level_with_weather(15.0, 1.0, 1.0);
        assert!((stormy - 9.199_219).abs() < 1e-5, "{stormy}");
        assert_eq!(sky_darken(6000, 1.0, 0.0), 3);
        assert_eq!(sky_darken(6000, 1.0, 1.0), 5);
    }

    #[test]
    fn weather_levels_match_mth_lerp() {
        assert_eq!(weather_levels(0.0, 1.0, 0.0, 1.0), (1.0, 1.0));
        assert_eq!(weather_levels(0.5, 0.5, 0.25, 0.25), (0.5, 0.125));
    }

    #[test]
    fn villager_schedules_follow_official_keyframes_and_wrap() {
        use crate::entity::mob::brain::Activity;

        // 成年村民：0..10 Rest, 10..2000 Idle, 2000..9000 Work, 9000..11000 Meet,
        // 11000..12000 Idle, 12000..24000 Rest。
        assert_eq!(villager_activity(0), Activity::Rest);
        assert_eq!(villager_activity(9), Activity::Rest);
        assert_eq!(villager_activity(10), Activity::Idle);
        assert_eq!(villager_activity(1999), Activity::Idle);
        assert_eq!(villager_activity(2000), Activity::Work);
        assert_eq!(villager_activity(8999), Activity::Work);
        assert_eq!(villager_activity(9000), Activity::Meet);
        assert_eq!(villager_activity(10_999), Activity::Meet);
        assert_eq!(villager_activity(11_000), Activity::Idle);
        assert_eq!(villager_activity(11_999), Activity::Idle);
        assert_eq!(villager_activity(12_000), Activity::Rest);
        assert_eq!(villager_activity(23_999), Activity::Rest);
        assert_eq!(villager_activity(24_000), Activity::Rest);
        assert_eq!(villager_activity(24_010), Activity::Idle);
        assert_eq!(villager_activity(-1), Activity::Rest);

        // 幼年村民：0..10 Rest, 10..3000 Idle, 3000..6000 Play, 6000..10000 Idle,
        // 10000..12000 Play, 12000..24000 Rest。
        assert_eq!(baby_villager_activity(0), Activity::Rest);
        assert_eq!(baby_villager_activity(9), Activity::Rest);
        assert_eq!(baby_villager_activity(10), Activity::Idle);
        assert_eq!(baby_villager_activity(2999), Activity::Idle);
        assert_eq!(baby_villager_activity(3000), Activity::Play);
        assert_eq!(baby_villager_activity(5999), Activity::Play);
        assert_eq!(baby_villager_activity(6000), Activity::Idle);
        assert_eq!(baby_villager_activity(9999), Activity::Idle);
        assert_eq!(baby_villager_activity(10_000), Activity::Play);
        assert_eq!(baby_villager_activity(11_999), Activity::Play);
        assert_eq!(baby_villager_activity(12_000), Activity::Rest);
        assert_eq!(baby_villager_activity(23_999), Activity::Rest);
        assert_eq!(baby_villager_activity(24_010), Activity::Idle);
    }
}
