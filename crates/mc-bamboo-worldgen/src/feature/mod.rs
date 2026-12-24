//! `ChunkStatus.FEATURES`：`ChunkGenerator.applyBiomeDecoration` 的纯计算部分。
//!
//! 官方这一步按 `GenerationStep.Decoration` 的顺序放置配置好的地物，读写中心区块加周围
//! 8 个区块（3×3）。这里把 3×3 的方块当成输入，输出 9 个区块跑完地物之后的样子和给
//! 8 个邻居的写增量；函数不碰世界状态，随机数只从世界种子和区块坐标派生。
//!
//! 数据来自 `mc-bamboo-data::worldgen::WORLDGEN` 里的 `feature`、`placed_feature`、
//! `biome_features` 和 `features_per_step` 四个键，见 `docs/worldgen-features-plan.md`。

pub mod bamboo;
pub mod block_blob;
pub mod block_column;
pub mod block_pile;
pub mod block_predicate;
pub mod blue_ice;
pub mod chorus_plant;
pub mod composition;
pub mod coral;
pub mod delta;
pub mod disk;
pub mod dispatch;
#[cfg(test)]
pub mod dripstone_probe;
pub mod dripstone_utils;
pub mod end_gateway;
pub mod end_island;
pub mod end_platform;
pub mod end_spike;
pub mod flat;
pub mod fossil;
pub mod freeze_top_layer;
pub mod geode;
pub mod heightmap;
pub mod huge_fungus;
pub mod huge_mushroom;
pub mod iceberg;
pub mod java_long_set;
pub mod java_set;
pub mod lake;
pub mod large_dripstone;
pub mod live;
pub mod monster_room;
pub mod mossy_carpet;
pub mod multiface;
pub mod noise_state;
pub mod ores;
pub mod patchy_square;
pub mod placement;
pub mod provider;
pub mod random_neighbor_spread;
pub mod registry;
pub mod replace_blobs;
pub mod root_system;
pub mod rule_test;
pub mod run;
pub mod sculk_patch;
pub mod shape_update;
pub mod simple_block;
pub mod single_block_pillar;
pub mod speleothem;
pub mod speleothem_cluster;
pub mod spike;
pub mod spring;
pub mod state;
pub mod state_provider;
pub mod stepped_column_cluster;
pub mod survival;
pub mod template_feature;
pub mod ticks;
pub mod tree;
pub mod underwater_magma;
pub mod vegetation_patch;
pub mod vines;
pub mod world;

/// `GenerationStep.Decoration` 的枚举项个数（26.3 是 11 个）。
///
/// 官方 `applyBiomeDecoration` 的循环上界是
/// `max(featuresPerStep.size(), Decoration.values().length)`；导出的表恰好是 11 步。
pub const DECORATION_STEPS: usize = 11;

/// 3×3 视图里中心区块的下标：`(dx, dz)` 各从 -1 到 1，dz 在外、dx 在内。
pub const CENTER: usize = 4;

/// 一个区块到 `features` 之前的方块，按 `height` 层、每层 `x*16 + z` 排列。
pub type ChunkBlocks = Vec<Vec<u16>>;

/// 一个区块的可写方块视图：没改过的层直接读输入，第一次写某层时才复制那一层。
///
/// 一次 `features` 只改 3×3 里很少几层，整份复制 9 个区块（约 1.8 MB）大多是白做。
///
/// A writable view of one chunk's blocks: untouched layers read the input directly and a
/// layer is copied on its first write. One `features` run changes only a few layers of its
/// 3×3, so copying all nine chunks (about 1.8 MB) was mostly wasted.
#[derive(Debug)]
pub struct ChunkLayers<'a>(Vec<Layer<'a>>);

#[derive(Debug)]
enum Layer<'a> {
    Input(&'a [u16; 256]),
    Own(Box<[u16; 256]>),
}

impl Layer<'_> {
    #[inline]
    fn cells(&self) -> &[u16; 256] {
        match self {
            Self::Input(cells) => cells,
            Self::Own(cells) => cells,
        }
    }
}

impl<'a> ChunkLayers<'a> {
    /// 从一份方块开始，什么都不复制。 / Start from a chunk's blocks without copying.
    pub fn new(blocks: &'a ChunkBlocks) -> Self {
        let layer =
            |layer: &'a Vec<u16>| Layer::Input(layer.as_slice().try_into().expect("一层 256 格"));
        Self(blocks.iter().map(layer).collect())
    }

    /// 层数。 / The number of layers.
    pub fn height(&self) -> usize {
        self.0.len()
    }

    /// 第 `y` 层（从 0 数）`x*16 + z` 处的方块。
    /// The block at `x*16 + z` in layer `y`, counted from 0.
    #[inline]
    pub fn get(&self, y: usize, column: usize) -> u32 {
        u32::from(self.0[y].cells()[column])
    }

    pub fn set(&mut self, y: usize, column: usize, state: u32) {
        let layer = &mut self.0[y];
        if let Layer::Input(cells) = layer {
            *layer = Layer::Own(Box::new(**cells));
        }
        if let Layer::Own(cells) = layer {
            cells[column] = mc_bamboo_data::state_cell(state);
        }
    }

    /// 写过的层，从低到高；写的可能和原来一样。
    /// Layers that were written, bottom up; the written states may equal the old ones.
    pub fn written(&self) -> impl Iterator<Item = (usize, &[u16; 256])> {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(y, layer)| match layer {
                Layer::Input(_) => None,
                Layer::Own(cells) => Some((y, &**cells)),
            })
    }

    /// 整份复制出来。 / Copy everything out.
    pub fn to_blocks(&self) -> ChunkBlocks {
        self.0.iter().map(|layer| layer.cells().to_vec()).collect()
    }
}

/// 中心区块加周围 8 个区块，各自是 `terrain` 状态跑完的结果。
///
/// 下标顺序固定为 `for dz in -1..=1 { for dx in -1..=1 { ... } }`，中心在
/// [`CENTER`]。输入只读；写入都落在 [`FeatureResult`] 里。
#[derive(Debug)]
pub struct FeatureChunks {
    pub center_x: i32,
    pub center_z: i32,
    pub min_y: i32,
    pub height: i32,
    /// 9 个区块的方块。
    pub blocks: [ChunkBlocks; 9],
    /// 9 个区块的 quart 群系格（BIOMES 阶段的结果），每段 64 个群系注册表 ID。
    pub biomes: [Vec<Vec<u32>>; 9],
    /// 9 个区块的 6 张 primed heightmap，每张 256 个高度（`ChunkAccess.getHeight` 的值）。
    pub heights: [Heightmaps; 9],
    /// 9 个区块从 `doFill` 带来的 `PostProcessing` 位置，按世界坐标。
    /// `PostProcessing` positions from `doFill`, per chunk, in world coordinates.
    pub post_processing: [Vec<(i32, i32, i32)>; 9],
}

/// `heightmaps::TYPES` 的六种，按官方声明顺序。
///
/// 初值是 `minY - 1`：官方 `Heightmap` 的空柱从这个值开始。
#[derive(Debug, Clone, Copy)]
pub struct Heightmaps {
    pub world_surface_wg: [i32; 256],
    pub world_surface: [i32; 256],
    pub ocean_floor_wg: [i32; 256],
    pub ocean_floor: [i32; 256],
    pub motion_blocking: [i32; 256],
    pub motion_blocking_no_leaves: [i32; 256],
}

impl Heightmaps {
    pub fn new(min_y: i32) -> Self {
        let empty = [min_y - 1; 256];
        Self {
            world_surface_wg: empty,
            world_surface: empty,
            ocean_floor_wg: empty,
            ocean_floor: empty,
            motion_blocking: empty,
            motion_blocking_no_leaves: empty,
        }
    }
}

/// 一次 `features` 阶段的结果。
#[derive(Debug)]
pub struct FeatureResult {
    /// 9 个区块跑完 `features` 之后的方块。中心的最终内容由 Director 直接换进
    /// `ProtoChunk`；邻居只按 [`Self::deltas`] 合并。
    pub blocks: [ChunkBlocks; 9],
    /// 8 个邻居（不含中心）相对输入的写增量，只记真正被 `setBlock` 改过的格子。
    /// 下标和输入的 9 宫格一致，`[CENTER]` 恒为空。
    pub deltas: [Vec<(i32, i32, i32, u32)>; 9],
    /// 写进去的方块实体 nbt，`(世界坐标, nbt)`，同一位置后写覆盖前写。
    /// 现在只有结构件放置会填（`set_block_entity`）。
    ///
    /// Block-entity nbt written into the world as `(world position, nbt)`; a later write to
    /// the same position replaces the earlier one. Only structure placement fills it today.
    pub block_entities: Vec<((i32, i32, i32), mc_bamboo_nbt::Tag)>,
    /// 官方 `PostProcessing` 的世界坐标列表，按 `markPosForPostProcessing` 调用顺序。
    /// Official `PostProcessing` positions in `markPosForPostProcessing` call order.
    pub post_processing: Vec<(i32, i32, i32)>,
    /// 生成期排下的计划刻，按先后，见 [`ticks`]。
    ///
    /// Ticks scheduled during generation, in call order, see [`ticks`].
    pub ticks: Vec<ticks::GeneratedTick>,
    /// 结构件在世界生成期放进区块的实体（`addFreshEntityWithPassengers`），按调用顺序。
    ///
    /// Entities placed into chunks by structure pieces during world generation
    /// (`addFreshEntityWithPassengers`), in call order.
    pub entities: Vec<GeneratedEntity>,
    /// 实时拼图放置产生的模板实体。
    /// Template entities placed by live jigsaw placement.
    pub template_entities: Vec<crate::structure::jigsaw::place::PlacedEntity>,
    /// 生成期放进区块的非生物实体（末地城船上的物品展示框、黑曜石柱顶的末影水晶），
    /// 按 `addFreshEntity` 调用顺序。
    ///
    /// Non-mob entities added during generation (the end city ship's item frame, the
    /// end crystals on the obsidian spikes), in `addFreshEntity` call order.
    pub object_entities: Vec<GeneratedObjectEntity>,
    /// 命令对 3×3 之外已加载区块的改动。
    /// Command updates to loaded chunks outside the 3×3 area.
    pub extra_blocks: Vec<(i32, i32, i32, u32)>,
    /// 本区块涉及了未移植的地物 / 修饰器 / 谓词，对拍时不参与逐方块比较。
    pub unsupported: bool,
}

/// 结构生成实体的一行：注册名、格中心位置、是否持久、是否满血。构造时的 UUID 和
/// 朝向来自官方 `RandomSource.create()` 的无种子随机源，逐位不可复现，这里只保留
/// 可比的字段。满血由调用方按实体类型的 `MAX_HEALTH` 补齐。
///
/// One structure-generated entity: registry name, block-centre position, persistence and
/// full-health flag. The constructor's UUID and yaw come from vanilla's unseeded
/// `RandomSource.create()` and cannot be replayed bit-for-bit, so only comparable
/// fields are kept. The caller fills full health from the type's `MAX_HEALTH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeneratedEntity {
    pub entity_type: i32,
    pub pos: (i32, i32, i32),
    pub persistence_required: bool,
    pub full_health: bool,
}

/// 生成期放进区块的非生物实体。生物（守卫者、潜影贝……）仍走 [`GeneratedEntity`]；
/// 这几种的状态不止「类型 + 位置」，所以单独描述。
///
/// A non-mob entity added during generation. Mobs (guardians, shulkers, ...) still use
/// [`GeneratedEntity`]; these carry more state than type and position.
#[derive(Debug, Clone, PartialEq)]
pub enum GeneratedObjectEntity {
    /// `new ItemFrame(level, pos, direction)` 再 `setItem(stack, false)`：挂在 `pos`、
    /// 朝 `facing`（`south` / `west` / `north` / `east`），物品是 `item`。
    ///
    /// `new ItemFrame(level, pos, direction)` then `setItem(stack, false)`: hung at
    /// `pos` facing `facing`, holding `item`.
    ItemFrame {
        pos: (i32, i32, i32),
        facing: &'static str,
        item: &'static str,
    },
    /// `EndCrystal`：`setBeamTarget`、`setPermanentlyInvulnerable`，再
    /// `snapTo(x, y, z, yRot, 0)`。
    ///
    /// `EndCrystal`: `setBeamTarget`, `setPermanentlyInvulnerable`, then
    /// `snapTo(x, y, z, yRot, 0)`.
    EndCrystal {
        x: f64,
        y: f64,
        z: f64,
        y_rot: f32,
        beam_target: Option<(i32, i32, i32)>,
        invulnerable: bool,
    },
}

impl GeneratedObjectEntity {
    /// `WorldGenRegion.addFreshEntity` 按实体的方块坐标归属区块：这里给出那个方块坐标。
    ///
    /// `WorldGenRegion.addFreshEntity` files the entity under the chunk of its block
    /// position; this is that block position.
    pub fn block_pos(&self) -> (i32, i32, i32) {
        match self {
            Self::ItemFrame { pos, .. } => *pos,
            Self::EndCrystal { x, y, z, .. } => {
                (x.floor() as i32, y.floor() as i32, z.floor() as i32)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_chunks_are_indexed_by_dz_then_dx() {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let index = ((dz + 1) * 3 + dx + 1) as usize;
                assert!(index < 9);
            }
        }
        assert_eq!(CENTER, 4);
    }
}
