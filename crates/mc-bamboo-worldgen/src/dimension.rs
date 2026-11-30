//! 原版的三个维度：`WorldPresets$Bootstrap` 怎么组装 `LevelStem`，以及
//! `DimensionTypes.bootstrap` 里每个维度的高度范围和光照开关。
//!
//! 生成器只关心三件事：用哪套 `NoiseGeneratorSettings`、哪个群系源、区块有多高。
//! 区块高度来自 `DimensionType`，和噪声设置里的 `noise.min_y` / `noise.height` 不是一回事：
//! 下界和末地的噪声只到 128 格，`ProtoChunk` 却有 256 格高，`doFill` 只填下半截。
//!
//! The three vanilla dimensions: how `WorldPresets$Bootstrap` assembles each
//! `LevelStem`, and the height range and light switches `DimensionTypes.bootstrap`
//! gives each dimension type. The generator only needs the noise settings, the biome
//! source and the chunk height. The chunk height comes from `DimensionType`, not from
//! the noise settings' `noise.min_y` / `noise.height`: the nether and end noise stops at
//! 128 blocks while their `ProtoChunk`s are 256 tall, so `doFill` only fills the lower
//! half.

/// 原版 `WorldPresets` 的三个 `LevelStem`。
///
/// The three `LevelStem`s of the vanilla `WorldPresets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Dimension {
    Overworld,
    Nether,
    End,
}

/// 群系源的种类：多噪声预设（主世界、下界）或 `TheEndBiomeSource`。
///
/// The kind of biome source: a multi-noise preset (overworld, nether) or
/// `TheEndBiomeSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiomeSourceKind {
    /// `MultiNoiseBiomeSource.createFromPreset`，参数是预设的注册名。
    ///
    /// `MultiNoiseBiomeSource.createFromPreset` with the preset's registry name.
    MultiNoise(&'static str),
    /// `TheEndBiomeSource.create`。
    TheEnd,
}

/// `DimensionType` 里生成用得到的那几项。
///
/// The `DimensionType` fields generation cares about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimensionType {
    pub has_fixed_time: bool,
    pub has_skylight: bool,
    pub has_ceiling: bool,
    pub has_ender_dragon_fight: bool,
    pub coordinate_scale: f64,
    /// 区块（`LevelHeightAccessor`）的最低方块。
    /// Lowest block of the chunk (`LevelHeightAccessor`).
    pub min_y: i32,
    /// 区块高度，16 的倍数。
    /// Chunk height, a multiple of 16.
    pub height: i32,
    pub logical_height: i32,
}

impl Dimension {
    /// 全部维度，按 `LevelStem` 的注册顺序。
    ///
    /// Every dimension, in `LevelStem` registration order.
    pub const ALL: [Self; 3] = [Self::Overworld, Self::Nether, Self::End];

    /// 解析命令行或存档里的名字：`overworld` / `nether` / `end`，
    /// 也认 `minecraft:the_nether`、`the_end` 这类维度键。
    ///
    /// Parse a command-line or save name: `overworld` / `nether` / `end`, plus
    /// dimension keys such as `minecraft:the_nether` and `the_end`.
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        match name {
            "overworld" => Some(Self::Overworld),
            "nether" | "the_nether" => Some(Self::Nether),
            "end" | "the_end" => Some(Self::End),
            _ => None,
        }
    }

    /// 命令行用的短名。
    ///
    /// The short command-line name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "nether",
            Self::End => "end",
        }
    }

    /// 维度键（`Level.OVERWORLD` / `NETHER` / `END` 的 identifier）。
    ///
    /// The dimension key (`Level.OVERWORLD` / `NETHER` / `END`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    /// `LevelStem` 生成器用的 `NoiseGeneratorSettings` 注册名。
    ///
    /// The `NoiseGeneratorSettings` registry name of the stem's generator.
    pub fn noise_settings(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:nether",
            Self::End => "minecraft:end",
        }
    }

    /// `LevelStem` 生成器用的群系源。
    ///
    /// The biome source of the stem's generator.
    pub fn biome_source(self) -> BiomeSourceKind {
        match self {
            Self::Overworld => BiomeSourceKind::MultiNoise("minecraft:overworld"),
            Self::Nether => BiomeSourceKind::MultiNoise("minecraft:nether"),
            Self::End => BiomeSourceKind::TheEnd,
        }
    }

    /// `DimensionTypes.bootstrap` 给这个维度注册的 `DimensionType`。
    ///
    /// The `DimensionType` `DimensionTypes.bootstrap` registers for this dimension.
    pub fn dimension_type(self) -> DimensionType {
        match self {
            Self::Overworld => DimensionType {
                has_fixed_time: false,
                has_skylight: true,
                has_ceiling: false,
                has_ender_dragon_fight: false,
                coordinate_scale: 1.0,
                min_y: -64,
                height: 384,
                logical_height: 384,
            },
            Self::Nether => DimensionType {
                has_fixed_time: true,
                has_skylight: false,
                has_ceiling: true,
                has_ender_dragon_fight: false,
                coordinate_scale: 8.0,
                min_y: 0,
                height: 256,
                logical_height: 128,
            },
            // 26.3 的末地有天空光（`hasSkyLight = true`），没有天花板。
            // The 26.3 end has sky light (`hasSkyLight = true`) and no ceiling.
            Self::End => DimensionType {
                has_fixed_time: true,
                has_skylight: true,
                has_ceiling: false,
                has_ender_dragon_fight: true,
                coordinate_scale: 1.0,
                min_y: 0,
                height: 256,
                logical_height: 256,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for dimension in Dimension::ALL {
            assert_eq!(Dimension::parse(dimension.name()), Some(dimension));
            assert_eq!(Dimension::parse(dimension.key()), Some(dimension));
        }
        assert_eq!(
            Dimension::parse("minecraft:nether"),
            Some(Dimension::Nether)
        );
        assert_eq!(Dimension::parse("the_end"), Some(Dimension::End));
        assert_eq!(Dimension::parse("overworld_caves"), None);
    }

    /// 噪声设置比区块矮：下界和末地只在区块下半截生成地形。
    /// The noise settings are shorter than the chunk: the nether and end only
    /// generate terrain in the lower half.
    #[test]
    fn noise_fits_inside_the_chunk() {
        let worldgen = crate::Worldgen::load().expect("worldgen data");
        for dimension in Dimension::ALL {
            let settings = worldgen
                .settings(dimension.noise_settings())
                .expect("noise settings");
            let kind = dimension.dimension_type();
            assert!(settings.min_y >= kind.min_y, "{dimension:?}");
            assert!(
                settings.min_y + settings.height <= kind.min_y + kind.height,
                "{dimension:?}"
            );
            assert_eq!(kind.height % 16, 0);
        }
        assert_eq!(
            worldgen.settings("minecraft:nether").map(|s| s.height),
            Some(128)
        );
        assert_eq!(Dimension::Nether.dimension_type().height, 256);
    }
}
