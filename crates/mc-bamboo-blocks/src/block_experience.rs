//! 方块破坏后的经验掉落配置：覆盖 `DropExperienceBlock`、`RedStoneOreBlock`、
//! `SculkCatalystBlock`、`SculkSensorBlock`、`SculkShriekerBlock`（走
//! `Block.tryDropExperience`，受工具附魔影响）以及 `SpawnerBlock`（直接走
//! `Block.popExperience`，`15 + nextInt(15) + nextInt(15)`）。
//!
//! Block-break experience configuration: covers `DropExperienceBlock`,
//! `RedStoneOreBlock`, `SculkCatalystBlock`, `SculkSensorBlock` and
//! `SculkShriekerBlock` (via `Block.tryDropExperience`, modified by tool
//! enchantments) as well as `SpawnerBlock` (`15 + nextInt(15) + nextInt(15)`
//! straight to `Block.popExperience`).

use std::sync::OnceLock;

use mc_bamboo_data::{block_id_of_state, blocks};

/// 方块在 `spawnAfterBreak(..., dropExperience = true)` 里的经验规格。
///
/// Experience specification for `spawnAfterBreak(..., dropExperience = true)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExperienceSpec {
    /// `Block.tryDropExperience` 使用的闭区间 `[min, max]`；常数区间写成 `(v, v)`。
    ///
    /// Inclusive `[min, max]` range passed to `Block.tryDropExperience`; a constant
    /// provider is `(v, v)`.
    Range(i32, i32),
    /// `SpawnerBlock.spawnAfterBreak`：`15 + nextInt(15) + nextInt(15)`，不经过附魔修改。
    ///
    /// `SpawnerBlock.spawnAfterBreak`: `15 + nextInt(15) + nextInt(15)`, bypassing
    /// enchantment modification.
    Spawner,
}

fn table() -> &'static [Option<ExperienceSpec>] {
    static SPECS: OnceLock<Vec<Option<ExperienceSpec>>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let mut out = vec![None; blocks::BLOCKS.len()];
        let mut put = |state: u32, spec: ExperienceSpec| {
            if let Some(id) = block_id_of_state(state)
                && let Some(slot) = out.get_mut(id)
            {
                *slot = Some(spec);
            }
        };
        // 官方 `Blocks` 静态初始化：煤矿 0..2，下界金矿 0..1，
        // 青金石 / 下界石英 2..5，钻石 / 绿宝石 3..7，
        // 金 / 铁 / 铜矿 ConstantInt.of(0)，幽匿块 ConstantInt.of(1)。
        for state in [blocks::COAL_ORE, blocks::DEEPSLATE_COAL_ORE] {
            put(state, ExperienceSpec::Range(0, 2));
        }
        put(blocks::NETHER_GOLD_ORE, ExperienceSpec::Range(0, 1));
        for state in [blocks::LAPIS_ORE, blocks::DEEPSLATE_LAPIS_ORE] {
            put(state, ExperienceSpec::Range(2, 5));
        }
        for state in [blocks::DIAMOND_ORE, blocks::DEEPSLATE_DIAMOND_ORE] {
            put(state, ExperienceSpec::Range(3, 7));
        }
        for state in [blocks::EMERALD_ORE, blocks::DEEPSLATE_EMERALD_ORE] {
            put(state, ExperienceSpec::Range(3, 7));
        }
        put(blocks::NETHER_QUARTZ_ORE, ExperienceSpec::Range(2, 5));
        put(blocks::SCULK, ExperienceSpec::Range(1, 1));
        // 26.3 里金、铁、铜矿是 `ConstantInt.of(0)`：仍然调 `sample`
        // （不取随机数），也不会生成球。
        for state in [
            blocks::GOLD_ORE,
            blocks::DEEPSLATE_GOLD_ORE,
            blocks::IRON_ORE,
            blocks::DEEPSLATE_IRON_ORE,
            blocks::COPPER_ORE,
            blocks::DEEPSLATE_COPPER_ORE,
        ] {
            put(state, ExperienceSpec::Range(0, 0));
        }
        // `RedStoneOreBlock.spawnAfterBreak`：`UniformInt.of(1, 5)`。
        for state in [blocks::REDSTONE_ORE, blocks::DEEPSLATE_REDSTONE_ORE] {
            put(state, ExperienceSpec::Range(1, 5));
        }
        // `SculkCatalystBlock` / `SculkSensorBlock` / `CalibratedSculkSensorBlock` /
        // `SculkShriekerBlock`：`ConstantInt.of(5)`。
        for state in [
            blocks::SCULK_CATALYST,
            blocks::SCULK_SENSOR,
            blocks::CALIBRATED_SCULK_SENSOR,
            blocks::SCULK_SHRIEKER,
        ] {
            put(state, ExperienceSpec::Range(5, 5));
        }
        // `SpawnerBlock.spawnAfterBreak`：`15 + nextInt(15) + nextInt(15)`。
        put(blocks::SPAWNER, ExperienceSpec::Spawner);
        out
    })
}

/// 查方块注册表 ID 对应的经验规格；普通方块一次切片索引直接返回 `None`。
///
/// Look up the experience spec for a block registry id; plain blocks return `None`
/// in a single slice lookup.
#[inline]
pub fn spec(block: u32) -> Option<ExperienceSpec> {
    usize::try_from(block)
        .ok()
        .and_then(|index| table().get(index))
        .copied()
        .flatten()
}

impl ExperienceSpec {
    /// 从世界随机源抽一次经验量：`IntProvider.sample`（常数区间不取数），刷怪笼是
    /// `15 + nextInt(15) + nextInt(15)`。
    ///
    /// Draws the experience amount from the level random: `IntProvider.sample` (constants
    /// draw nothing), or `15 + nextInt(15) + nextInt(15)` for a spawner.
    pub fn sample<R: crate::random::RandomSource + ?Sized>(self, random: &R) -> i32 {
        match self {
            Self::Range(min, max) if min == max => min,
            Self::Range(min, max) => min + random.next_int(max.wrapping_sub(min).wrapping_add(1)),
            Self::Spawner => {
                let first = random.next_int(15);
                let second = random.next_int(15);
                15 + first + second
            }
        }
    }

    /// 抽样之后过不过 `EnchantmentHelper.processBlockExperience`（精准采集清零）：
    /// `tryDropExperience` 过，刷怪笼的 `popExperience` 不过。
    ///
    /// Whether the sampled amount goes through `EnchantmentHelper.processBlockExperience`
    /// (silk touch zeroes it): `tryDropExperience` does, a spawner's `popExperience` does not.
    pub const fn uses_tool_enchantments(self) -> bool {
        matches!(self, Self::Range(_, _))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(state: u32) -> Option<ExperienceSpec> {
        spec(block_id_of_state(state).unwrap() as u32)
    }

    #[test]
    fn the_official_ore_ranges_are_present() {
        use ExperienceSpec::{Range, Spawner};
        assert_eq!(of(blocks::COAL_ORE), Some(Range(0, 2)));
        assert_eq!(of(blocks::DIAMOND_ORE), Some(Range(3, 7)));
        assert_eq!(of(blocks::NETHER_QUARTZ_ORE), Some(Range(2, 5)));
        assert_eq!(of(blocks::IRON_ORE), Some(Range(0, 0)));
        assert_eq!(of(blocks::SCULK), Some(Range(1, 1)));
        assert_eq!(of(blocks::REDSTONE_ORE), Some(Range(1, 5)));
        assert_eq!(of(blocks::DEEPSLATE_REDSTONE_ORE), Some(Range(1, 5)));
        assert_eq!(of(blocks::SCULK_CATALYST), Some(Range(5, 5)));
        assert_eq!(of(blocks::SCULK_SENSOR), Some(Range(5, 5)));
        assert_eq!(of(blocks::CALIBRATED_SCULK_SENSOR), Some(Range(5, 5)));
        assert_eq!(of(blocks::SCULK_SHRIEKER), Some(Range(5, 5)));
        assert_eq!(of(blocks::SPAWNER), Some(Spawner));
        assert_eq!(of(blocks::STONE), None);
        // 刷怪笼的经验不受精准采集影响，矿石受。
        // A spawner's experience ignores silk touch; an ore's does not.
        assert!(!Spawner.uses_tool_enchantments());
        assert!(Range(1, 5).uses_tool_enchantments());
    }

    /// `ConstantInt` 不取随机数，`UniformInt` 取一次 `nextInt(max - min + 1)`，
    /// 刷怪笼取两次 `nextInt(15)`。
    ///
    /// `ConstantInt` draws nothing, `UniformInt` one `nextInt(max - min + 1)` and a spawner
    /// two `nextInt(15)` draws.
    #[test]
    fn sampling_draws_what_the_official_providers_draw() {
        use crate::random::LegacyRandom;
        let random = LegacyRandom::new(42);
        let before = random.seed();
        assert_eq!(ExperienceSpec::Range(5, 5).sample(&random), 5);
        assert_eq!(random.seed(), before, "a constant provider draws nothing");
        let expected = 1 + LegacyRandom::new(42).next_int(5);
        let random = LegacyRandom::new(42);
        assert_eq!(ExperienceSpec::Range(1, 5).sample(&random), expected);
        let reference = LegacyRandom::new(7);
        let expected = 15 + reference.next_int(15) + reference.next_int(15);
        let random = LegacyRandom::new(7);
        assert_eq!(ExperienceSpec::Spawner.sample(&random), expected);
    }
}
