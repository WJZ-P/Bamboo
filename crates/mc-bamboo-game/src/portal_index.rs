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

use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile, RegionPos},
    world_dir::WorldDir,
};
use mc_bamboo_world::{
    LevelHeight,
    poi::{PoiColumn, PoiType},
};

/// 读一格 POI 的上限（和区块 IO 一样）。
const READ_LIMIT: usize = 1 << 24;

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

/// 一个维度没加载的区块里的传送门：区块 → 位置。
///
/// The portals of one dimension's unloaded chunks: chunk → positions.
#[derive(Debug, Default)]
pub(crate) struct PortalIndex {
    chunks: HashMap<ChunkPos, Vec<BlockPos>>,
}

impl PortalIndex {
    /// 区块卸载存盘时记下它的传送门（存的就是这一份，所以和盘上将要写成的一样）。
    ///
    /// Record a chunk's portals when it is unloaded and saved (the same data
    /// the disk is about to hold).
    pub(crate) fn record(&mut self, chunk: ChunkPos, column: &PoiColumn) {
        self.chunks.insert(chunk, portals_in(column));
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

    /// 记着的区块数（测试用）。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.chunks.len()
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
        index.record(other, &column_with_portal(other, moved));
        assert_eq!(
            index.portals(None, DimId::Overworld, height, other),
            [moved]
        );
    }
}
