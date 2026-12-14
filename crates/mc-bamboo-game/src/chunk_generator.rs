//! 生成阶段函数的接口：`(阶段, 位置, 中心半成品, 邻居只读视图) → 中心的新内容`
//! （设计稿 5.3）。
//!
//! 两个实现：[`FlatGenerator`] 把超平坦的十个阶段合成一步、产物是模板；
//! [`NoiseGenerator`] 把 `worldgen` 的纯函数接进 `Staged` 多阶段流水线（主世界的噪声世界、
//! 下界、末地都是它，维度由配置决定）。
//! 接口按多阶段写好：Director 每个阶段派一个 `Task::Generate`，宿主把它交给
//! 内联执行器或计算池，计算池的线程上调用这里的 [`ChunkGenerator::generate`]。
//! 实现必须是纯函数：结果只由阶段、位置、种子和输入的区块决定，与哪条线程算、
//! 什么时候算无关。`features` 阶段读半径 1 的邻居只读快照、产出写邻居的增量，
//! 由世界线程按 `TaskId` 顺序合进各自的 `Arc` 快照（设计稿 5.3.1）。
//!
//! Generation stage functions (design 5.3). Two implementations: [`FlatGenerator`]
//! folds superflat's ten stages into one template-producing step;
//! [`NoiseGenerator`] wires `worldgen`'s pure functions into the `Staged`
//! pipeline. Implementations must be pure: the result depends only on the stage,
//! position, seed and inputs, never on the thread or timing. The `features`
//! stage reads radius-1 neighbor snapshots and emits neighbor deltas that the
//! world thread merges into `Arc` snapshots in `TaskId` order (design 5.3.1).

use std::{sync::Arc, time::Duration};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{
    LevelHeight,
    column::{ChunkColumn, ChunkColumnParts, SectionParts},
    ticket::ChunkStatus,
};
use tracing::error;

use crate::{
    region::RegionColumn,
    world_options::WorldGenConfig,
    worldgen::GeneratedChunk,
    worldgen_features::{
        GenerateOutput, SnapshotView, generate_features_stage, generate_terrain_stage,
        passthrough_stage,
    },
    worldgen_light::generate_light_stage,
};

/// 邻居只读视图：`(位置, 不可变的 CARVERS 快照)`。`None` 表示计算线程现算。
///
/// Read-only neighbor view: `(pos, immutable CARVERS snapshot)`. `None` means
/// the compute thread regenerates it purely.
pub(crate) type NeighborView<'a> = SnapshotView<'a>;

/// 中心半成品的纯数据快照（CARVERS 地形），供 `features` 阶段拼 3×3 视图。
/// Clean CARVERS snapshot of the center, for the `features` 3×3 view.
pub(crate) type CenterSnapshot = Option<Arc<GeneratedChunk>>;

/// 一个生成器。实现要能在多条线程上同时调用。
pub(crate) trait ChunkGenerator: Send + Sync {
    /// 把中心推进到 `stage`。`center` 为 `None` 表示还没有半成品，从空区块开始。
    fn generate(
        &self,
        stage: ChunkStatus,
        pos: ChunkPos,
        center: Option<Box<RegionColumn>>,
        center_snapshot: CenterSnapshot,
        neighbors: NeighborView<'_>,
        generation_time: crate::worldgen_finalize::GenerationTime,
    ) -> GenerateOutput;
}

/// 超平坦：任何位置都是同一份模板，光照已经算好。
///
/// `delay` 只给压测用（`BAMBOO_FAKE_GEN_DELAY_US`）：每个区块额外睡这么久，
/// 模拟一个慢的真生成器，看计算池能不能把它移出世界线程。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FlatGenerator {
    pub(crate) delay: Duration,
    /// 模板是哪个维度的：主世界是超平坦模板；下界、末地（只有测试钩子会让它们走超平坦流水线）
    /// 是本维度高度的超平坦模板。
    ///
    /// Whose template: the superflat template in the overworld; in the nether
    /// and end (only the test hook puts them on the flat pipeline) a superflat
    /// template of their own height.
    pub(crate) dim: mc_bamboo_core::DimId,
}

/// 调试开关：每个超平坦区块额外花多少微秒。只在压测里用，不进配置文件。
const FAKE_DELAY_ENV: &str = "BAMBOO_FAKE_GEN_DELAY_US";
/// 调试开关的上限，防止手误让每个区块睡上几分钟。
const MAX_FAKE_DELAY_US: u64 = 1_000_000;

impl FlatGenerator {
    /// 读调试环境变量；没设或值不合法时不加延迟。
    pub(crate) fn from_env() -> Self {
        let micros = std::env::var(FAKE_DELAY_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(0)
            .min(MAX_FAKE_DELAY_US);
        Self {
            delay: Duration::from_micros(micros),
            dim: mc_bamboo_core::DimId::Overworld,
        }
    }
}

impl ChunkGenerator for FlatGenerator {
    fn generate(
        &self,
        _stage: ChunkStatus,
        _pos: ChunkPos,
        center: Option<Box<RegionColumn>>,
        _center_snapshot: CenterSnapshot,
        _neighbors: NeighborView<'_>,
        _generation_time: crate::worldgen_finalize::GenerationTime,
    ) -> GenerateOutput {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        if center.is_none() && self.dim != mc_bamboo_core::DimId::Overworld {
            return passthrough_stage(Some(Box::new(RegionColumn::flat_template_in(self.dim))));
        }
        passthrough_stage(center)
    }
}

/// `PalettedContainerFactory` 给还没生成群系的段填入本世界的平原。
/// The palette factory fills sections awaiting biome generation with this world's plains.
pub(crate) fn initial_column(config: &WorldGenConfig) -> Result<ChunkColumn, String> {
    let facts = config.facts();
    let plains = match config.biomes() {
        Some(table) => table
            .id("minecraft:plains")
            .ok_or("missing minecraft:plains")?,
        None => mc_bamboo_data::registries::biome::PLAINS as u32,
    };
    let height = LevelHeight::of(facts);
    let mut parts = ChunkColumnParts::empty_in(height, facts.has_skylight);
    parts.sections = vec![
        SectionParts {
            block_palette: vec![mc_bamboo_data::blocks::AIR],
            block_data: Vec::new(),
            biome_palette: vec![plains],
            biome_data: Vec::new(),
        };
        height.section_count()
    ];
    parts.archive.status = ChunkStatus::Empty;
    ChunkColumn::from_parts_with_biome_count(parts, config.biome_count())
        .map_err(|error| error.to_string())
}

/// 噪声世界的多阶段生成器：把 `worldgen` 的纯函数接进 Director 的 `Staged` 流水线。
/// 主世界（三种噪声预设）、下界、末地共用，`WorldGenConfig::dimension` 决定照哪个
/// `LevelStem` 生成。
///
/// `structure_starts` / `structure_references` 走纯函数重算并把 `structures` 标签
/// 交回世界线程；`biomes` 仍透传。`terrain`
/// 一步同时算出 quart 群系和跑到 CARVERS 的方块；`features` 读半径 1 的邻居
/// 快照、跑 `Generator::features()`，中心内容和写邻居的增量交回世界线程；
/// `light` 读同一份 3×3 邻居视图、算中心柱的生成期光照（天空光 + 方块光）交回；
/// `initialize_light` / `spawn` / `full` 原样透传。每一步都是
/// `(阶段, 位置, 配置, 输入) → 盒子 + 增量 + 光照` 的纯函数。
///
/// Noise staged generator for the overworld presets, the nether and the end
/// (`WorldGenConfig::dimension` picks the `LevelStem`). The two structure stages recompute starts and
/// references and return the `structures` tag. Terrain computes quart biomes
/// and CARVERS blocks. Features reads radius-1 neighbor snapshots, runs
/// `Generator::features()` and returns the center content plus neighbor deltas.
/// Light reads the same 3x3 view and computes the center column generation-time
/// sky and block light. The initialize_light, spawn and full stages pass through.
/// Each step is pure.
#[derive(Debug, Clone)]
pub(crate) struct NoiseGenerator {
    config: WorldGenConfig,
    initial: Option<Box<ChunkColumn>>,
}

impl NoiseGenerator {
    pub(crate) fn new(config: WorldGenConfig) -> Self {
        // 群系表在构造时已校验平原键，模板不能跨世界共享。
        // The registry validates the plains key at construction. The template is world-local.
        let initial = config
            .biomes()
            .map(|_| Box::new(initial_column(&config).expect("validated biome table")));
        Self { config, initial }
    }

    /// 还没有半成品时用本维度的模板，保证取消后停放和写盘的区块高度及群系正确。
    /// Start with this dimension's template so parked columns have the right height and biomes.
    fn passthrough(&self, center: Option<Box<RegionColumn>>) -> GenerateOutput {
        if center.is_none() {
            if let Some(initial) = &self.initial {
                return passthrough_stage(Some(Box::new(RegionColumn::from_terrain(
                    initial.clone(),
                ))));
            }
            if self.config.dimension != mc_bamboo_core::DimId::Overworld {
                return passthrough_stage(Some(Box::new(RegionColumn::empty_for(
                    self.config.facts(),
                ))));
            }
        }
        passthrough_stage(center)
    }
}

impl ChunkGenerator for NoiseGenerator {
    fn generate(
        &self,
        stage: ChunkStatus,
        pos: ChunkPos,
        center: Option<Box<RegionColumn>>,
        center_snapshot: CenterSnapshot,
        neighbors: NeighborView<'_>,
        generation_time: crate::worldgen_finalize::GenerationTime,
    ) -> GenerateOutput {
        // `ChunkStatus.LIGHT`：把官方 `initializeLight` + `light` 合成一步纯函数，
        // 读 3×3 邻居视图算出中心柱的天空光 + 方块光，装进 `GenerateOutput.light`
        // 交回世界线程（完工组装时落进交付盒子）。中心盒子仍是透传，组装时重建。
        // `ChunkStatus.LIGHT`: fold vanilla `initializeLight` + `light` into one
        // pure step; compute the center's sky + block light from the 3×3 view and
        // put it in `GenerateOutput.light`. The center box is still a pass-through,
        // rebuilt at final assembly.
        if stage == ChunkStatus::Light {
            let light =
                generate_light_stage(&self.config, pos.x, pos.z, center_snapshot, neighbors);
            let mut output = self.passthrough(center);
            let _ = &mut output;
            match light {
                Ok(light) => output.light = Some(light),
                Err(error) => {
                    error!(%error, x = pos.x, z = pos.z, ?stage, "generation light failed; keeping column without baked light");
                }
            }
            return output;
        }
        // 生成阶段失败时要保留输入盒子：只在结构阶段 `take()`，失败分支还能取回。
        // Keep the input box for the failure path: only the structure stage `take()`s
        // it, so the error branch can still recover it.
        let mut center = center;
        let result = match stage {
            // `ChunkStatus.STRUCTURE_STARTS` / `STRUCTURE_REFERENCES` 本身只透传：
            // 起点与引用由后面的 `terrain`（Beardifier）和 `features`（放置、存档）
            // 阶段按需以纯函数重算，带线程本地缓存。这样 Director 的任务数与到达
            // 顺序和官方一致，结构结果又完全由种子和坐标决定。
            // The two structure stages pass through: starts/references are
            // recomputed purely (thread-local cached) by terrain (Beardifier) and
            // features (placement + save), keeping the Director's task schedule.
            ChunkStatus::StructureStarts | ChunkStatus::StructureReferences => {
                Ok(self.passthrough(center.take()))
            }
            // `ChunkStatus.TERRAIN`：算 quart 群系 + doFill → buildSurface →
            // generateCarvers 的方块，并把 CARVERS 纯数据作为邻居快照交回。
            // `ChunkStatus.TERRAIN`: quart biomes + blocks through doFill →
            // buildSurface → generateCarvers, plus the clean CARVERS data.
            ChunkStatus::Terrain => generate_terrain_stage(&self.config, pos.x, pos.z),
            // `ChunkStatus.FEATURES`：3×3 视图 + `Generator::features()`。
            // `ChunkStatus.FEATURES`: 3×3 view + `Generator::features()`.
            ChunkStatus::Features => generate_features_stage(
                &self.config,
                pos.x,
                pos.z,
                center_snapshot,
                neighbors,
                generation_time,
            ),
            _ => return self.passthrough(center),
        };
        match result {
            Ok(output) => output,
            Err(error) => {
                error!(%error, x = pos.x, z = pos.z, ?stage, "world generation failed; keeping previous column");
                self.passthrough(center)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries;
    use mc_bamboo_world::{MIN_Y, ticket::ChunkStatus};

    use super::*;
    use crate::world_options::LevelType;

    /// 按 `Staged` 流水线的十个阶段跑一遍 `NoiseGenerator`（透传阶段带空
    /// 邻居视图），确认最后交回的盒子是真正的噪声地形而不是超平坦模板。
    ///
    /// Run `NoiseGenerator` through all ten `Staged` stages (pass-through
    /// stages get an empty neighbor view) and check the final box is real noise
    /// terrain, not the superflat template.
    #[test]
    fn staged_pipeline_produces_terrain_instead_of_the_flat_template() {
        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let generator = NoiseGenerator::new(config);
        let pos = ChunkPos::new(2, -3);
        let mut column: Option<Box<RegionColumn>> = None;
        for stage in ChunkStatus::ALL {
            let output = generator.generate(stage, pos, column, None, &[], Default::default());
            column = Some(output.column);
        }
        let column = column.expect("pipeline produced a final column");
        let world = column.parts().column.chunk();
        let non_empty = world
            .sections()
            .iter()
            .filter(|section| !section.is_empty())
            .count();
        assert!(
            non_empty > 1,
            "expected many filled sections, got {non_empty}"
        );
        let biome = world.biome_at(0, MIN_Y, 0);
        assert!(biome < registries::biome::TOTAL);
        assert!(!column.parts().column.untouched());
    }

    /// `terrain` 和 `features` 交回的中心盒子只有 CARVERS 地形（地物写另外交回，
    /// 完工组装时才合进去）。这个盒子在任务被取消时会被停放、关服时写盘，票回来时
    /// 从停放表读回：它的存档阶段必须如实是 `Terrain`。标成 `Full` 的话，读回时会
    /// 被当成完工区块直接交付，写盘时写成 `minecraft:full`，区块永远没有地物和光照。
    ///
    /// The center box returned by `terrain` and `features` holds CARVERS terrain
    /// only (feature writes travel separately and are merged at assembly). When
    /// its task is cancelled the box is parked, written at shutdown, and read
    /// back when a ticket returns, so its persisted stage must truthfully be
    /// `Terrain`. Marked `Full`, it is delivered as a finished chunk and saved
    /// as `minecraft:full`, leaving the chunk without features or light forever.
    #[test]
    fn unfinished_stage_columns_do_not_claim_to_be_full() {
        let config = WorldGenConfig {
            seed: 1234,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        };
        let generator = NoiseGenerator::new(config);
        let pos = ChunkPos::new(2, -3);
        let mut column: Option<Box<RegionColumn>> = None;
        for stage in ChunkStatus::ALL {
            let output = generator.generate(stage, pos, column, None, &[], Default::default());
            let status = output.column.chunk_column().chunk().archive().status;
            if stage.is_after_terrain() && stage != ChunkStatus::Full {
                assert_eq!(
                    status,
                    ChunkStatus::Terrain,
                    "the box handed back by {stage:?} is CARVERS terrain"
                );
                let packed = crate::chunk_jobs::encode_column(pos, &output.column).unwrap();
                let decoded = crate::chunk_jobs::decode_packed(
                    pos,
                    &packed.pack(),
                    &mc_bamboo_data::dimension::OVERWORLD,
                )
                .unwrap();
                assert_eq!(decoded.persisted_status, ChunkStatus::Terrain, "{stage:?}");
            }
            column = Some(output.column);
        }
    }
}
