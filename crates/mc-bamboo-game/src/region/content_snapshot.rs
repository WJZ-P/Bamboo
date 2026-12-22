//! 已加载区块的「只读存档快照」部件（补 11）。
//!
//! `BorrowedParts` 从 `&Region` 借用/克隆出一柱存档编码需要的部件：不搬盒子、
//! 不算完光照、不发任何包，写出的 NBT 和卸载存盘逐字节一致（共用
//! `chunk_content::encode_parts`）。「方块没变但箱子里的东西变了」由 `Region::dirty` 记。
//!
//! Read-only save-snapshot parts (item 11). `BorrowedParts` borrows/clones from
//! `&Region` without moving the box, settling light or sending packets; the NBT is
//! byte-identical to an unload save (shared `encode_parts`). Content-only edits are
//! tracked by `Region::dirty`.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{
    ChunkRedstone, ChunkTicks, archive::block_entity::write_block_entity_additional,
    entity::ChunkEntities,
};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::ComponentPatch;
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};

use super::{Region, chunk_content::EncodeParts, column::PackedContainer};
use crate::{
    command_block::CommandBlockData, container::ContainerEntry, lectern::Book, pos_map::PosMap,
};

/// 一柱已加载区块的只读存档部件。全部是拥有值，生命周期和 region 无关。
/// Owned read-only save parts for one loaded column; independent of `&Region`'s lifetime.
pub(crate) struct BorrowedParts {
    column: ChunkColumn,
    upper: UpperParts,
}

/// 方块和光照以外的部件，从 region 的各张表取。这些表只能在它自己的线程上读，方块和光照
/// （拷贝大头）则可以由别的线程从 [`ChunkStore`] 克隆。
///
/// Everything but the blocks and light, taken from the region's tables. Those
/// can only be read on its own thread, while the blocks and light (most of the
/// copying) may be cloned from the [`ChunkStore`] on another one.
pub(crate) struct UpperParts {
    ticks: Option<ChunkTicks>,
    live_additional: BTreeMap<BlockPos, Vec<(String, Tag)>>,
    redstone: ChunkRedstone,
    containers: BTreeMap<BlockPos, PackedContainer>,
    block_items: BTreeMap<BlockPos, ComponentPatch>,
    command_blocks: BTreeMap<BlockPos, CommandBlockData>,
    books: BTreeMap<BlockPos, Book>,
    entities: ChunkEntities,
    poi: mc_bamboo_world::poi::PoiColumn,
}

impl BorrowedParts {
    /// 只读地组装一柱。任何表在 tick 中途（有在途刻/实体）就返回 `None`，
    /// 调用方下一刻重试；绝不改 region、绝不提前算完光照、绝不动区块包缓存。
    /// 每张表只看这一个区块，耗时和岛有多大无关；`ticks` 是这一批区块一起拍好的计划刻。
    ///
    /// Assemble a column read-only. If any table is mid-tick, return `None`
    /// (retry next tick). Never mutates the region, settles light or touches
    /// the chunk-packet cache. Each table is only read for this chunk, so the
    /// cost does not grow with the island; `ticks` were snapshot for the whole
    /// batch at once.
    pub(crate) fn build(region: &Region, pos: ChunkPos, ticks: &TickSnapshot) -> Option<Self> {
        UpperParts::build(region, pos, ticks)?.with_column(&region.chunks, pos)
    }
}

impl UpperParts {
    /// 见 [`BorrowedParts::build`]。 / See [`BorrowedParts::build`].
    pub(crate) fn build(region: &Region, pos: ChunkPos, ticks: &TickSnapshot) -> Option<Self> {
        let ticks = ticks.of(pos);
        let entities = region.entities.snapshot_chunk(pos)?;

        // 活方块实体的 `saveAdditional` 键，按世界坐标收集；不拥有 Box<dyn>。
        let mut live_additional = BTreeMap::new();
        region.block_entities.visit_chunk(pos, |at, entity| {
            if let Ok(fields) = write_block_entity_additional(entity) {
                live_additional.insert(at, fields);
            }
        });

        let redstone = region
            .redstone
            .snapshot_chunk(pos, region.block_ticks.now());
        let containers = region
            .containers
            .in_chunk(pos)
            .map(|(at, entry)| (at, PackedContainer::new(entry.clone())))
            .collect();
        let block_items = clone_in_chunk(&region.block_items, pos);
        let command_blocks = clone_in_chunk(&region.command_blocks, pos);
        let books = clone_in_chunk(&region.lecterns.books, pos);
        let poi = region.poi.column_snapshot(pos);

        Some(Self {
            ticks,
            live_additional,
            redstone,
            containers,
            block_items,
            command_blocks,
            books,
            entities,
            poi,
        })
    }

    /// 补上这一柱的方块和光照；没加载时返回 `None`。
    /// Add the column's blocks and light; `None` when it is not loaded.
    pub(crate) fn with_column(self, chunks: &ChunkStore, pos: ChunkPos) -> Option<BorrowedParts> {
        Some(BorrowedParts {
            column: chunks.column_clone(pos)?,
            upper: self,
        })
    }
}

fn clone_in_chunk<T: Clone>(table: &PosMap<T>, pos: ChunkPos) -> BTreeMap<BlockPos, T> {
    table
        .in_chunk(pos)
        .map(|(at, value)| (at, value.clone()))
        .collect()
}

/// 一批要存盘的区块的计划刻，扫一遍队列一起拍下。tick 中途是空的。
/// The scheduled ticks of one batch of chunks to save, taken in one scan of
/// the queues. Empty mid-tick.
pub(crate) struct TickSnapshot(Option<BTreeMap<ChunkPos, ChunkTicks>>);

impl TickSnapshot {
    pub(crate) fn of_chunks(region: &Region, chunks: &[ChunkPos]) -> Self {
        Self(
            region
                .block_ticks
                .snapshot_chunks(&chunks.iter().copied().collect()),
        )
    }

    fn of(&self, pos: ChunkPos) -> Option<ChunkTicks> {
        let boxes = self.0.as_ref()?;
        Some(boxes.get(&pos).cloned().unwrap_or_default())
    }
}

impl EncodeParts for BorrowedParts {
    fn chunk_column(&self) -> &ChunkColumn {
        &self.column
    }

    fn ticks(&self) -> Option<&ChunkTicks> {
        self.upper.ticks.as_ref()
    }

    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        self.upper.live_additional.get(&pos).cloned().map(Ok)
    }

    fn redstone(&self) -> &ChunkRedstone {
        &self.upper.redstone
    }

    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        self.upper.containers.get(&pos).map(|packed| packed.entry())
    }

    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch> {
        self.upper.block_items.get(&pos)
    }

    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData> {
        self.upper.command_blocks.get(&pos)
    }

    fn book(&self, pos: BlockPos) -> Option<&Book> {
        self.upper.books.get(&pos)
    }

    fn entities(&self) -> &ChunkEntities {
        &self.upper.entities
    }

    fn poi(&self) -> Option<&mc_bamboo_world::poi::PoiColumn> {
        Some(&self.upper.poi)
    }
}
