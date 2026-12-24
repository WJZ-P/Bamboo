//! 没加载的区块里的下界传送门（多维度设计稿 7.3 的传送门索引）。
//!
//! 已加载区块的传送门直接查岛上的 POI；没加载的区块按「上次卸载时的样子」记在宿主上，从没加载过的
//! 区块第一次用到时读一次 `poi/r.X.Z.mca`（这一轮没加载过，就没有在途的写，盘上就是最新的），
//! 之后一直留着。
//!
//! Nether portals in unloaded chunks (the portal index of dimension design
//! 7.3). Loaded chunks are searched through the islands' POI; unloaded ones
//! are remembered on the host as of their last unload, and a chunk never
//! loaded this run is read once from `poi/r.X.Z.mca` (no write can be in
//! flight for it, so the disk is current) and kept.

use std::{
    collections::{HashMap, hash_map::Entry},
    path::Path,
};

use mc_bamboo_blocks::{portal_travel::FoundRectangle, world_border::BlockBox};
use mc_bamboo_core::{Axis, BlockPos, ChunkPos, DimId, PerDim};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile, RegionPos},
    world_dir::WorldDir,
};
use mc_bamboo_world::{
    LevelHeight,
    director::RegionId,
    light::SectionPos,
    poi::{PoiColumn, PoiStore, PoiType},
};

/// 读一格 POI 的上限（和区块 IO 一样）。
const READ_LIMIT: usize = mc_bamboo_nbt::MAX_DECOMPRESSED_BYTES as usize;

/// `nether_portal` 的 POI 类型。
pub(crate) fn portal_kind() -> Option<PoiType> {
    mc_bamboo_data::poi::poi_type_id("minecraft:nether_portal")
}

/// 一列 POI 里的传送门位置。
///
/// The portal positions of one POI column.
pub(crate) fn portals_in(column: &PoiColumn) -> Vec<BlockPos> {
    let Some(kind) = portal_kind() else {
        return Vec::new();
    };
    column
        .sections
        .values()
        .flat_map(|section| section.records())
        .filter(|record| record.kind == kind)
        .map(|record| record.pos)
        .collect()
}

/// 岛上已加载 POI 表里某一个区块的传送门位置（定期快照存盘时顺手取一份）。
///
/// The portal positions of one chunk in a loaded island's POI store (taken
/// along with a periodic snapshot save).
pub(crate) fn portals_in_store(poi: &PoiStore, chunk: ChunkPos) -> Vec<BlockPos> {
    let Some(kind) = portal_kind() else {
        return Vec::new();
    };
    poi.column_sections(chunk)
        .into_iter()
        .flat_map(|(_, section)| section.records())
        .filter(|record| record.kind == kind)
        .map(|record| record.pos)
        .collect()
}

/// 一个维度没加载的区块里的传送门：区块 → 位置。
///
/// The portals of one dimension's unloaded chunks: chunk → positions.
#[derive(Debug, Default)]
pub(crate) struct PortalIndex {
    chunks: HashMap<ChunkPos, Vec<BlockPos>>,
    /// 索引内容变化过的次数：未加载区块的传送门列表变动或岛被判死时递增，用来让链接缓存失效。
    ///
    /// Monotonic revision bumped whenever an indexed chunk's portal list
    /// changes or an island is lost, used to invalidate the portal link cache.
    version: u64,
}

impl PortalIndex {
    /// 当前版本号。
    ///
    /// Current index version.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// 强制递增版本号（例如岛被判死，丢掉了未落盘的改动）。
    ///
    /// Force-bump the version (e.g. when an island is lost with unsaved edits).
    pub(crate) fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// 记下区块 `chunk` 当前的传送门列表（定期快照或卸载回执时调用）；只有真实变化才递增版本号，
    /// 避免游走卸载空区块冲刷链接缓存。
    ///
    /// Record `chunk`'s current portal list (on periodic snapshot or unload
    /// return); bump the version only on a real change so unloading empty
    /// chunks does not churn the link cache.
    pub(crate) fn record_positions(&mut self, chunk: ChunkPos, portals: Vec<BlockPos>) {
        match self.chunks.get_mut(&chunk) {
            Some(existing) => {
                if *existing != portals {
                    *existing = portals;
                    self.version = self.version.wrapping_add(1);
                }
            }
            None => {
                if !portals.is_empty() {
                    self.version = self.version.wrapping_add(1);
                }
                self.chunks.insert(chunk, portals);
            }
        }
    }

    /// 区块卸载存盘时记下它的传送门（存的就是这一份，所以和盘上将要写成的一样）。
    ///
    /// Record a chunk's portals when it is unloaded and saved (the same data
    /// the disk is about to hold).
    pub(crate) fn record(&mut self, chunk: ChunkPos, column: &PoiColumn) {
        self.record_positions(chunk, portals_in(column));
    }

    /// 没加载的区块 `chunk` 里的传送门；没记过就从世界目录读一次。没有世界目录（测试）、
    /// 文件不在、读坏了都当成没有。
    ///
    /// The portals of the unloaded chunk `chunk`; read once from the world
    /// directory when not recorded yet. No directory (tests), a missing file
    /// or a bad read count as none.
    pub(crate) fn portals(
        &mut self,
        root: Option<&Path>,
        dim: DimId,
        height: LevelHeight,
        chunk: ChunkPos,
    ) -> &[BlockPos] {
        match self.chunks.entry(chunk) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let found = root
                    .and_then(|root| read_column(root, dim, height, chunk))
                    .map(|column| portals_in(&column))
                    .unwrap_or_default();
                entry.insert(found)
            }
        }
    }

    /// 已记在内存里的传送门列表（不触发读盘，测试用）。
    #[cfg(test)]
    pub(crate) fn recorded(&self, chunk: ChunkPos) -> Option<&[BlockPos]> {
        self.chunks.get(&chunk).map(Vec::as_slice)
    }

    /// 记着的区块数（测试用）。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.chunks.len()
    }
}

/// 单个目标维度在链接缓存里最多保留的段条目数，防止长局无限增长。
const MAX_LINK_ENTRIES_PER_DIM: usize = 4096;

/// 链接缓存的键：`(源维度, 目标点所在的区块段, 目标维度传送门索引版本号)`（设计稿 7.3 第二层）。
///
/// Cache key: `(source dimension, target chunk section, destination portal
/// index version)` (dimension design 7.3 layer 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LinkKey {
    pub(crate) from: DimId,
    pub(crate) section: SectionPos,
    pub(crate) version: u64,
}

/// 搜索范围内的一格候选传送门：在已加载的岛上，或在未加载的区块里。
///
/// One candidate portal block in search range: on a loaded island, or in an
/// unloaded chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CandidatePortal {
    Loaded(RegionId, BlockPos),
    Unloaded(BlockPos),
}

impl CandidatePortal {
    pub(crate) fn pos(self) -> BlockPos {
        match self {
            Self::Loaded(_, pos) | Self::Unloaded(pos) => pos,
        }
    }
}

/// 一个区块段缓存下来的出口解析结果（精确等价于不缓存重搜一遍）。
///
/// The cached resolution for one target chunk section, strictly equivalent to
/// an uncached search.
#[derive(Debug, Clone)]
pub(crate) enum CachedLink {
    /// 整个区块段的搜索范围内都没有传送门。
    /// No portal exists anywhere in search range of this section.
    Empty,
    /// 整个区块段里每个目标点都必然选中同一座单区块、四周无同状态邻接的矩形传送门：
    /// 命中时直接拿出口矩形和轴，跳过 POI 扫描和 `largest_rectangle_around`。
    /// Every target in this section is guaranteed to pick the same single-chunk
    /// isolated portal rectangle: hits skip both POI scanning and
    /// `largest_rectangle_around`.
    Unique {
        island: RegionId,
        pos: BlockPos,
        rect: FoundRectangle,
        exit_axis: Axis,
    },
    /// 范围内有多个竞争门、门在搜索半径边缘、门跨区块或包含未加载候选门：
    /// 保留按原顺序排好的候选列表，命中时只扫这几个候选。
    /// Competing portals, edge-of-radius portals, multi-chunk portals, or
    /// unloaded candidates: keep the ordered candidates so hits only scan
    /// those few blocks.
    Candidates(Vec<CandidatePortal>),
}

#[derive(Debug, Default)]
struct DimLinkCache {
    version: u64,
    border: Option<BlockBox>,
    entries: HashMap<LinkKey, CachedLink>,
}

/// 传送门链接缓存（设计稿 7.3 第二层），放在主控上，按目标维度分桶。
/// 任一维度传送门索引版本号或世界边界变化时整桶立刻失效。
///
/// Portal link cache (dimension design 7.3 layer 2), held on the master and
/// bucketed by destination dimension. Invalidates its bucket immediately when
/// the destination's portal version or world border changes.
#[derive(Debug, Default)]
pub(crate) struct PortalLinkCache {
    by_target: PerDim<DimLinkCache>,
}

impl PortalLinkCache {
    /// 查 `(from, section, version)` 在目标维度 `to` 的缓存；版本或边界变化时清空旧桶。
    ///
    /// Look up `(from, section, version)` for destination `to`, clearing stale
    /// entries whenever the version or border changed.
    pub(crate) fn get(
        &mut self,
        to: DimId,
        key: LinkKey,
        border: Option<BlockBox>,
    ) -> Option<&CachedLink> {
        let bucket = &mut self.by_target[to];
        if bucket.version != key.version || bucket.border != border {
            bucket.entries.clear();
            bucket.version = key.version;
            bucket.border = border;
            return None;
        }
        bucket.entries.get(&key)
    }

    /// 写入一条缓存条目；超出上限时整桶清空重来。
    ///
    /// Insert a cached entry, clearing the bucket if it reaches the cap.
    pub(crate) fn insert(
        &mut self,
        to: DimId,
        key: LinkKey,
        border: Option<BlockBox>,
        link: CachedLink,
    ) {
        let bucket = &mut self.by_target[to];
        if bucket.version != key.version
            || bucket.border != border
            || bucket.entries.len() >= MAX_LINK_ENTRIES_PER_DIM
        {
            bucket.entries.clear();
            bucket.version = key.version;
            bucket.border = border;
        }
        bucket.entries.insert(key, link);
    }

    /// 当前目标维度桶里的缓存条目数（测试用）。
    #[cfg(test)]
    pub(crate) fn len_for(&self, to: DimId) -> usize {
        self.by_target[to].entries.len()
    }
}

/// 从 `poi/` 读一列。
fn read_column(root: &Path, dim: DimId, height: LevelHeight, chunk: ChunkPos) -> Option<PoiColumn> {
    let directory = WorldDir::new(root).poi_dir(dim);
    let path = directory.join(RegionPos::of(chunk).file_name());
    if !path.exists() {
        return None;
    }
    let mut region = RegionFile::open(&path, &directory, RegionCompression::Zlib).ok()?;
    if !region.has_chunk(chunk) {
        return None;
    }
    let bytes = region.read(chunk, READ_LIMIT).ok()??;
    crate::chunk_codec::decode_poi_bytes(&bytes, height)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_world::poi::PoiStore;

    use super::*;

    fn column_with_portal(chunk: ChunkPos, pos: BlockPos) -> PoiColumn {
        let mut store = PoiStore::new();
        store.install_chunk(chunk, None);
        assert!(store.add(pos, portal_kind().expect("有这个类型")));
        store.add(
            pos.offset(0, 1, 0),
            mc_bamboo_data::poi::poi_type_id("minecraft:home").expect("有"),
        );
        store.take_column(chunk)
    }

    /// 卸载时记下的直接用；没记过的从 `poi/` 读一次，之后不再读盘；只留传送门类型。
    ///
    /// Recorded columns are used as is; others are read once from `poi/` and
    /// kept; only the portal type is kept.
    #[test]
    fn the_index_records_unloads_and_reads_the_disk_once() {
        let tmp = crate::world::tests::D6TempDir::new("portal-index");
        let chunk = ChunkPos::new(3, -2);
        let portal = BlockPos::new(50, 70, -20);
        let directory = WorldDir::new(&tmp.0).poi_dir(DimId::Overworld);
        std::fs::create_dir_all(&directory).expect("建目录");
        let bytes = crate::chunk_codec::encode_poi(Some(&column_with_portal(chunk, portal)))
            .expect("有 POI");
        let path = directory.join(RegionPos::of(chunk).file_name());
        RegionFile::open(&path, &directory, RegionCompression::Zlib)
            .and_then(|mut region| region.write(chunk, Some(&bytes), 0))
            .expect("写盘");
        let height = LevelHeight::of(mc_bamboo_data::dimension::DimensionFacts::of(
            DimId::Overworld,
        ));
        let mut index = PortalIndex::default();
        assert_eq!(
            index.portals(Some(&tmp.0), DimId::Overworld, height, chunk),
            [portal]
        );
        assert_eq!(index.len(), 1);
        std::fs::remove_file(&path).expect("删掉");
        assert_eq!(
            index.portals(Some(&tmp.0), DimId::Overworld, height, chunk),
            [portal],
            "读过一次就不再读盘"
        );
        let other = ChunkPos::new(0, 0);
        assert!(
            index
                .portals(Some(&tmp.0), DimId::Overworld, height, other)
                .is_empty()
        );
        let moved = BlockPos::new(1, 64, 2);
        let before = index.version();
        index.record(other, &column_with_portal(other, moved));
        assert!(index.version() > before, "记入新门递增版本号");
        let after = index.version();
        index.record(other, &column_with_portal(other, moved));
        assert_eq!(index.version(), after, "相同内容不递增版本号");
        assert_eq!(
            index.portals(None, DimId::Overworld, height, other),
            [moved]
        );
    }
}
