//! 维度事实表：一个维度的全部只读参数，由 `mc-bamboo-vanilla` 从官方注册表导出。
//!
//! 数据来自 `minecraft:normal` 世界预设里三个 `LevelStem` 的 `DimensionType`（`dimension_type/*.json`）
//! 和生成器设置。环境属性只取维度这一层：属性的缺省值叠上 `DimensionType.attributes()`，
//! 也就是官方 `EnvironmentAttributeSystem` 里群系层、时间线层、天气层之前的那个值。
//! 群系层和时间线层不在这里（群系层是 `Biome.getAttributes()`，时间线在 `environment` 模块）。
//!
//! The dimension fact table: every read-only parameter of a dimension, exported by
//! `mc-bamboo-vanilla` from the vanilla registries (the three `LevelStem`s of the
//! `minecraft:normal` world preset). Environment attributes are the dimension layer
//! only: each attribute's default overlaid with `DimensionType.attributes()`, before
//! the biome, timeline and weather layers of `EnvironmentAttributeSystem`.

pub use mc_bamboo_core::DimId;

#[cfg(test)]
use crate::registries::world_clock;

pub use crate::generated::dimensions::{END, NETHER, OVERWORLD};

/// 一个维度的只读参数。字段名照官方 `DimensionType` 的记录字段和 JSON 键。
///
/// A dimension's read-only parameters, named after vanilla `DimensionType`.
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionFacts {
    pub dim: DimId,
    /// 维度的资源键（`Level.dimension()`），同时是 `LevelStem` 的键。
    pub key: &'static str,
    /// `LevelStem.type()` 在 `minecraft:dimension_type` 注册表里的名字。
    pub type_key: &'static str,
    /// 同一个名字在同步注册表里的编号：登录包、重生包的 `dimension_type` 字段。
    pub type_id: i32,
    /// `hasFixedTime`：固定时间，`Level.isBrightOutside` 等按它短路。
    pub has_fixed_time: bool,
    /// `hasSkyLight`：有没有天空光。
    pub has_skylight: bool,
    /// `hasCeiling`：有没有基岩顶。
    pub has_ceiling: bool,
    /// `hasEnderDragonFight`：`ServerLevel` 会不会建龙战。
    pub has_ender_dragon_fight: bool,
    /// `coordinateScale`：过门和 `/execute in` 换维度时的坐标缩放。
    pub coordinate_scale: f64,
    /// `minY`：世界最低的一层。
    pub min_y: i32,
    /// `height`：世界的层数。
    pub height: i32,
    /// `logicalHeight`：建门和紫颂果传送能用的高度。
    pub logical_height: i32,
    /// `infiniburn`：方块标签名（不带 `#`），火在这些方块上不灭。
    pub infiniburn: &'static str,
    /// `ambientLight`。
    pub ambient_light: f32,
    /// `MonsterSettings.monsterSpawnLightTest`：怪物刷新时和亮度比的那个数。
    pub monster_spawn_light: LightTest,
    /// `MonsterSettings.monsterSpawnBlockLightLimit`：方块光超过它就不刷怪。
    pub monster_spawn_block_light_limit: i32,
    /// `skybox` 的序列化名（`none` / `overworld` / `end`），只有客户端用。
    pub skybox: &'static str,
    /// `cardinalLightType` 的序列化名（`default` / `nether`），只有客户端用。
    pub cardinal_light: &'static str,
    /// `timelines`：时间线标签名（不带 `#`）。
    pub timelines: &'static str,
    /// `defaultClock`：世界时钟的注册名，下界没有。
    pub default_clock: Option<&'static str>,
    /// 这个维度在 `minecraft:normal` 预设里的生成器的 `getSeaLevel()`。
    /// 超平坦等别的预设由生成器自己决定，不在这里。
    ///
    /// `getSeaLevel()` of this dimension's generator in the `minecraft:normal` preset.
    pub sea_level: i32,
    /// 维度层的环境属性。
    pub attributes: DimensionAttributes,
}

impl DimensionFacts {
    /// 按维度取事实表。
    pub const fn of(dim: DimId) -> &'static Self {
        match dim {
            DimId::Overworld => &OVERWORLD,
            DimId::Nether => &NETHER,
            DimId::End => &END,
        }
    }

    /// 世界最高的一层（含），`LevelHeightAccessor.getMaxY()`。
    pub const fn max_y(&self) -> i32 {
        self.min_y + self.height - 1
    }

    /// 缺省时钟在 `minecraft:world_clock` 注册表里的编号。
    pub fn default_clock_id(&self) -> Option<i32> {
        self.default_clock
            .and_then(|name| crate::keyed::id(crate::keyed::WORLD_CLOCK, name))
    }

    /// 官方 `Level.canHaveWeather()`：有天空光、没有顶、而且不是末地。
    pub const fn can_have_weather(&self) -> bool {
        self.has_skylight && !self.has_ceiling && !matches!(self.dim, DimId::End)
    }

    /// 官方 `MinecraftServer.createLevels` 只给主世界的 `ServerLevel` 传自定义刷怪器
    /// （幻翼、巡逻队、猫、村庄围攻、流浪商人），也只有主世界 `tickTime = true`；
    /// 别的维度传空表。
    ///
    /// `MinecraftServer.createLevels` passes the custom spawners only to the
    /// overworld `ServerLevel`; the other dimensions get an empty list.
    pub const fn has_custom_spawners(&self) -> bool {
        matches!(self.dim, DimId::Overworld)
    }

    /// 全部三个维度，主世界 → 下界 → 末地。
    pub fn all() -> impl Iterator<Item = &'static Self> {
        DimId::iter().map(Self::of)
    }

    /// 按资源键取事实表，不认识的键返回 `None`。
    pub fn by_key(key: &str) -> Option<&'static Self> {
        DimId::from_key(key).map(Self::of)
    }
}

/// 官方 `IntProvider` 里维度类型实际用到的两种。
///
/// The two `IntProvider`s the vanilla dimension types use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightTest {
    /// `ConstantInt`。
    Constant(i32),
    /// `UniformInt`，两端都含。
    Uniform { min: i32, max: i32 },
}

/// 维度层的游戏性环境属性（`EnvironmentAttributes` 里 `gameplay/` 开头的那些服务端会读的）。
/// 值是属性缺省值叠上 `DimensionType.attributes()`；群系层可以再改其中带位置的属性
/// （比如 `snow_golem_melts`、`increased_fire_burnout`），时间线可以改 `sky_light_level`。
///
/// The dimension layer of the gameplay environment attributes the server reads:
/// the attribute default overlaid with `DimensionType.attributes()`. Biomes and
/// timelines may change some of them further.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimensionAttributes {
    /// `gameplay/bed_rule`。
    pub bed_rule: BedRule,
    /// `gameplay/straw_bed_rule`。
    pub straw_bed_rule: BedRule,
    /// `gameplay/respawn_anchor_works`。
    pub respawn_anchor_works: bool,
    /// `gameplay/water_evaporates`：放水、冰化、湿海绵、滴水石锥。
    pub water_evaporates: bool,
    /// `gameplay/fast_lava`：岩浆流得快、流得远。
    pub fast_lava: bool,
    /// `gameplay/piglins_zombify`。
    pub piglins_zombify: bool,
    /// `gameplay/can_start_raid`。
    pub can_start_raid: bool,
    /// `gameplay/snow_golem_melts`。
    pub snow_golem_melts: bool,
    /// `gameplay/nether_portal_spawns_piglin`。
    pub nether_portal_spawns_piglin: bool,
    /// `gameplay/increased_fire_burnout`。
    pub increased_fire_burnout: bool,
    /// `gameplay/sky_light_level`：主世界的时间线还会改它。
    pub sky_light_level: f32,
}

/// 官方 `BedRule`：能不能睡、能不能设重生点、用了会不会炸、离开会不会毁。
///
/// Vanilla `BedRule`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BedRule {
    pub can_sleep: BedRuleTest,
    pub can_set_spawn: BedRuleTest,
    /// `destroyOnUse`：右键就爆炸。
    pub destroy_on_use: bool,
    /// `destroyOnLeave`：起床后床消失（草垫）。
    pub destroy_on_leave: bool,
    /// `errorMessage`：睡不了时的提示，官方数据里只有不带参数的翻译键。
    pub error_message: Option<&'static str>,
}

/// 官方 `BedRule.Rule`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedRuleTest {
    Always,
    WhenDark,
    Never,
}

impl BedRuleTest {
    /// 序列化名（`always` / `when_dark` / `never`）。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::WhenDark => "when_dark",
            Self::Never => "never",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registries::dimension_type;

    #[test]
    fn every_dimension_has_its_own_facts() {
        for dim in DimId::iter() {
            let facts = DimensionFacts::of(dim);
            assert_eq!(facts.dim, dim);
            assert_eq!(facts.key, dim.key());
            assert_eq!(DimensionFacts::by_key(dim.key()), Some(facts));
            assert_eq!(dimension_type::by_name(facts.type_key), Some(facts.type_id));
        }
        assert_eq!(DimensionFacts::all().count(), DimId::COUNT);
    }

    #[test]
    fn overworld_matches_the_constants_in_use() {
        let facts = DimensionFacts::of(DimId::Overworld);
        assert_eq!(facts.type_id, dimension_type::OVERWORLD);
        assert_eq!(facts.default_clock_id(), Some(world_clock::OVERWORLD));
        assert_eq!((facts.min_y, facts.height, facts.max_y()), (-64, 384, 319));
        assert_eq!(facts.sea_level, 63);
        assert!(!facts.has_fixed_time && facts.has_skylight && !facts.has_ceiling);
        assert!(facts.can_have_weather() && facts.has_custom_spawners());
        assert_eq!(
            facts.monster_spawn_light,
            LightTest::Uniform { min: 0, max: 7 }
        );
        assert_eq!(facts.monster_spawn_block_light_limit, 0);
        assert_eq!(facts.infiniburn, "minecraft:infiniburn_overworld");
        assert_eq!(facts.attributes.bed_rule.can_sleep, BedRuleTest::WhenDark);
        assert!(!facts.attributes.respawn_anchor_works);
        assert!(!facts.attributes.water_evaporates && !facts.attributes.fast_lava);
    }

    #[test]
    fn nether_and_end_differ_where_vanilla_does() {
        let nether = DimensionFacts::of(DimId::Nether);
        assert_eq!(nether.type_id, dimension_type::THE_NETHER);
        assert_eq!(nether.default_clock, None);
        assert_eq!(nether.coordinate_scale, 8.0);
        assert!(nether.has_ceiling && !nether.can_have_weather());
        assert!(nether.attributes.water_evaporates && nether.attributes.fast_lava);
        assert!(nether.attributes.respawn_anchor_works);
        let end = DimensionFacts::of(DimId::End);
        assert_eq!(end.type_id, dimension_type::THE_END);
        assert_eq!(end.default_clock_id(), Some(world_clock::THE_END));
        assert!(end.has_ender_dragon_fight && end.has_skylight && !end.can_have_weather());
        assert!(!end.has_custom_spawners());
    }
}
