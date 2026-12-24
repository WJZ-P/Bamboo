//! 区块 NBT 的解析和序列化，放在一个以后能挪进计算池的接口后面。
//!
//! 现在用 [`InlineCodec`] 在世界线程上内联跑（设计稿 5.3 的「先用内联执行器」），
//! 调用方用剖析器量耗时。压缩/解压不在这里，在 IO 线程的区域文件里做。
//!
//! `Director` 只搬运不透明的 `Vec<u8>`，所以区块 NBT、实体 NBT 和 POI NBT
//! 三份字节要用 [`PackedChunk`] 装成一个容器；这是 Bamboo **进程内**的传输格式
//! （IO 线程 ↔ 岛、计算池 ↔ 世界线程），不写进任何磁盘缓存，磁盘上仍是官方的三份文件。
//!
//! Chunk NBT parsing and serialization behind an interface that can later move to
//! a compute pool. [`InlineCodec`] runs inline on the world thread (design 5.3),
//! timed by the profiler. Compression lives on the IO thread, not here. The
//! `Director` only carries opaque bytes, so chunk + entity + POI NBT are bundled
//! with [`PackedChunk`]; on disk they remain three official files.

use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_nbt::{Accounter, Tag, read_named, write_named};
use mc_bamboo_storage::poi_nbt::{self, PoiChunk};
use mc_bamboo_world::{
    LevelHeight,
    poi::{PoiColumn, PoiSection},
    ticket::ChunkStatus,
};
use tracing::warn;

use crate::region::{RegionColumn, chunk_content, chunk_content::EncodeParts};

/// 容器版本号，读的时候校验。加了 `poi` 第三格之后从 1 升到 2。
const MAGIC: u8 = 2;

/// 一个区块的三份未压缩 NBT 字节。`chunk` 为 `None` 表示盘上没有这个区块；
/// `poi` 为 `None` 表示 `poi/` 里没有这一格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedChunk {
    pub chunk: Option<Vec<u8>>,
    pub entities: Option<Vec<u8>>,
    pub poi: Option<Vec<u8>>,
}

impl PackedChunk {
    /// 有一份是别的版本存的时，是哪个目录里的、哪个版本。
    ///
    /// When another version saved one of the parts, the folder it is in and that version.
    pub(crate) fn other_version(&self) -> Option<(&'static str, i32)> {
        PackedView::from(self).other_version()
    }

    /// 装进一个自描述的字节容器，交给 `Director` 搬运。
    pub fn pack(&self) -> Vec<u8> {
        let payload: usize = [&self.chunk, &self.entities, &self.poi]
            .into_iter()
            .flatten()
            .map(Vec::len)
            .sum();
        let mut out = Vec::with_capacity(1 + 3 * 4 + payload);
        out.push(MAGIC);
        push_blob(&mut out, self.chunk.as_deref());
        push_blob(&mut out, self.entities.as_deref());
        push_blob(&mut out, self.poi.as_deref());
        out
    }

    /// 从字节容器拆出来。坏数据一律返回 `Err`，不 panic。
    pub fn unpack(bytes: &[u8]) -> Result<Self, String> {
        let view = PackedView::parse(bytes)?;
        Ok(Self {
            chunk: view.chunk.map(<[u8]>::to_vec),
            entities: view.entities.map(<[u8]>::to_vec),
            poi: view.poi.map(<[u8]>::to_vec),
        })
    }
}

// 读盘交付还要带回原字节，解析时直接借用容器里的三段。
// Delivery needs the original bytes as well. Borrow all three payloads while decoding.
struct PackedView<'a> {
    chunk: Option<&'a [u8]>,
    entities: Option<&'a [u8]>,
    poi: Option<&'a [u8]>,
}

impl<'a> From<&'a PackedChunk> for PackedView<'a> {
    fn from(packed: &'a PackedChunk) -> Self {
        Self {
            chunk: packed.chunk.as_deref(),
            entities: packed.entities.as_deref(),
            poi: packed.poi.as_deref(),
        }
    }
}

impl<'a> PackedView<'a> {
    fn other_version(&self) -> Option<(&'static str, i32)> {
        [
            ("region", self.chunk),
            ("entities", self.entities),
            ("poi", self.poi),
        ]
        .into_iter()
        .find_map(|(folder, bytes)| {
            Some((
                folder,
                mc_bamboo_storage::data_versions::other_version(bytes?)?,
            ))
        })
    }

    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.first() != Some(&MAGIC) {
            return Err("bad chunk container magic".to_owned());
        }
        let mut rest = &bytes[1..];
        let chunk = take_blob(&mut rest)?;
        let entities = take_blob(&mut rest)?;
        let poi = take_blob(&mut rest)?;
        if !rest.is_empty() {
            return Err("trailing bytes in chunk container".to_owned());
        }
        Ok(Self {
            chunk,
            entities,
            poi,
        })
    }
}

fn push_blob(out: &mut Vec<u8>, blob: Option<&[u8]>) {
    match blob {
        Some(bytes) => {
            out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            out.extend_from_slice(bytes);
        }
        None => out.extend_from_slice(&0_u32.to_be_bytes()),
    }
}

fn take_blob<'a>(rest: &mut &'a [u8]) -> Result<Option<&'a [u8]>, String> {
    let header = rest
        .get(..4)
        .ok_or_else(|| "truncated chunk container".to_owned())?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    *rest = &rest[4..];
    if len == 0 {
        return Ok(None);
    }
    let bytes = rest
        .get(..len)
        .ok_or_else(|| "truncated chunk payload".to_owned())?;
    *rest = &rest[len..];
    Ok(Some(bytes))
}

/// 解码出来的盒子连同盘上的生成阶段。`full` 直接交付，其余阶段要续跑流水线。
///
/// A decoded box and its on-disk generation stage. `full` is delivered as is;
/// earlier stages resume generation.
#[derive(Debug)]
pub struct DecodedColumn {
    pub column: Box<RegionColumn>,
    pub persisted_status: ChunkStatus,
    /// `entities/` 里那一份读不懂，当成了空的，下次存盘就会盖掉。
    /// The `entities/` part made no sense; it counts as empty and the next save replaces it.
    pub entities_unreadable: bool,
    /// 三份都读得出，没有跳过任何一项。 / All three parts were readable and nothing was skipped.
    pub(crate) intact: bool,
}

/// 解析/序列化接口。以后可以换成把工作丢进计算池的实现。
pub trait ChunkCodec: Send {
    /// 把一个已经从 region 收回的盒子编码成三份 NBT 字节。
    fn encode(&self, pos: ChunkPos, column: &RegionColumn) -> Result<PackedChunk, String>;
    /// 把三份 NBT 字节解码成盒子 + 盘上的 `Status`。
    fn decode(&self, pos: ChunkPos, packed: &PackedChunk) -> Result<DecodedColumn, String>;
}

/// 把只读部件（`RegionColumn` 或 `BorrowedParts`）编成三份 NBT 字节。
/// 卸载存盘和已加载区块的只读快照共用这一条路径（补 11）。
/// `poi` 为 `None` 表示这一列没有 POI 数据，盘上那一格要删掉。
/// Encode read-only parts (`RegionColumn` or `BorrowedParts`) into three NBT
/// blobs; unload saves and loaded-chunk snapshots share this path (item 11).
pub(crate) fn encode_parts(pos: ChunkPos, parts: &impl EncodeParts) -> Result<PackedChunk, String> {
    let encoded = chunk_content::encode_parts(parts, pos).map_err(|e| e.to_string())?;
    Ok(PackedChunk {
        chunk: Some(named_bytes(&encoded.chunk)),
        entities: encoded.entities.as_ref().map(named_bytes),
        poi: encode_poi(parts.poi()),
    })
}

/// 只编实体那一份（`entities/` 里的一格）的字节；没有实体时是 `None`（删掉这一格）。
/// 和整柱编码的实体那一份逐字节相同。
///
/// Encode only the entity file (one `entities/` cell); `None` when there are
/// no entities (delete the cell). Byte-identical to the entity part of a
/// whole-chunk encode.
pub(crate) fn encode_entities(
    pos: ChunkPos,
    entities: &mc_bamboo_blocks::entity::ChunkEntities,
) -> Option<Vec<u8>> {
    let mut problems = Vec::new();
    chunk_content::encode_entity_file(pos, entities, &mut problems)
        .as_ref()
        .map(named_bytes)
}

/// 编卸载的盒子：整柱，或者只编实体（盘上的方块还是现在这一份）。
/// Encode an unloaded box: whole, or entities only when the blocks on disk are current.
pub(crate) fn encode_unloaded(
    pos: ChunkPos,
    column: &RegionColumn,
    entities_only: bool,
) -> Result<PackedChunk, String> {
    if entities_only {
        return Ok(PackedChunk {
            chunk: None,
            entities: encode_entities(pos, column.entities()),
            poi: None,
        });
    }
    crate::chunk_jobs::encode_column(pos, column)
}

/// POI 段编成 `SectionStorage.writeChunk` 的根标签字节。空列返回 `None`。
///
/// 段按 y 升序写。列里只有世界高度里的段（`PoiStore` 按世界高度取列，读盘时也按世界高度
/// 筛过），所以直接按表里的顺序写，不用再知道世界高度。
///
/// Sections are written by ascending y. A column only holds sections inside
/// the world (`PoiStore` takes columns by world height and decoding filters by
/// it), so the map order is enough without knowing the height.
pub(crate) fn encode_poi(poi: Option<&PoiColumn>) -> Option<Vec<u8>> {
    let poi = poi?;
    if poi.is_empty() {
        return None;
    }
    let sections: Vec<(i32, &PoiSection)> = poi
        .sections
        .iter()
        .map(|(&y, section)| (y, section))
        .collect();
    Some(named_bytes(&poi_nbt::encode(&sections)))
}

/// 内联执行器：直接在调用它的线程上跑完编码/解码。主世界。
pub struct InlineCodec;

/// 一个维度的内联执行器：解码按这个维度的世界高度和天空光（官方 `SerializableChunkData.parse`
/// 拿 `LevelHeightAccessor`、`read` 看 `hasSkyLight`）。编码和 [`InlineCodec`] 相同：
/// 区块束自己带着世界高度。
///
/// The inline codec for one dimension: decoding follows its world height and
/// sky light. Encoding equals [`InlineCodec`]; a column carries its height.
pub struct DimensionCodec(pub &'static DimensionFacts);

impl ChunkCodec for InlineCodec {
    fn encode(&self, pos: ChunkPos, column: &RegionColumn) -> Result<PackedChunk, String> {
        encode_parts(pos, column)
    }

    fn decode(&self, pos: ChunkPos, packed: &PackedChunk) -> Result<DecodedColumn, String> {
        decode_packed(pos, packed.into(), LevelHeight::OVERWORLD, true)
            .map_err(|error| error.to_string())
    }
}

impl ChunkCodec for DimensionCodec {
    fn encode(&self, pos: ChunkPos, column: &RegionColumn) -> Result<PackedChunk, String> {
        encode_parts(pos, column)
    }

    fn decode(&self, pos: ChunkPos, packed: &PackedChunk) -> Result<DecodedColumn, String> {
        self.decode_view(pos, packed.into())
            .map_err(|error| error.to_string())
    }
}

impl DimensionCodec {
    pub(crate) fn decode_for_load(
        &self,
        pos: ChunkPos,
        bytes: &[u8],
    ) -> Result<DecodedColumn, chunk_content::Error> {
        let packed = PackedView::parse(bytes).map_err(chunk_content::Error::Decode)?;
        self.decode_view(pos, packed)
    }

    fn decode_view(
        &self,
        pos: ChunkPos,
        packed: PackedView<'_>,
    ) -> Result<DecodedColumn, chunk_content::Error> {
        decode_packed(pos, packed, LevelHeight::of(self.0), self.0.has_skylight)
    }
}

/// 两种执行器共用的解码：区块、实体、POI 三份 NBT 字节按世界高度和天空光读成盒子。
fn decode_packed(
    pos: ChunkPos,
    packed: PackedView<'_>,
    height: LevelHeight,
    has_skylight: bool,
) -> Result<DecodedColumn, chunk_content::Error> {
    // 先看三份都是哪个版本存的：有一份不是，整个区块就不能动。实体和 POI 读不了时本来会当成
    // 空的，下次存盘就把旧的盖掉。
    // First see which version saved each of the three parts: if any differs, the whole chunk is
    // left alone. Unreadable entities and POI would otherwise count as empty, and the next save
    // would replace the old ones.
    if let Some((folder, saved)) = packed.other_version() {
        return Err(chunk_content::Error::OtherVersion { folder, saved });
    }
    let chunk_bytes = packed
        .chunk
        .ok_or_else(|| chunk_content::Error::Decode("missing chunk NBT".to_owned()))?;
    // `chunk_content::decode` → `chunk_nbt::decode` 会检查 DataVersion；
    // 非 full 的 ProtoChunk 也按盘上的方块 / 群系 / 高度图 / 光照读回来，
    // `persisted_status` 交给 Director 决定从哪一步续跑。
    // Vanilla parses every non-full ProtoChunk and resumes from its status.
    let chunk_tag = parse_named(chunk_bytes).map_err(chunk_content::Error::Decode)?;
    // 官方 `EntityStorage.loadEntities` 读坏了只报告、当成空，区块本体照常加载。
    // 实体 NBT 坏了不能让整个区块解码失败：那会从头生成、盖掉盘上的方块。
    // Official `EntityStorage.loadEntities` reports a bad read and loads
    // nothing; the chunk itself still loads. Broken entity NBT must not fail
    // the whole decode, which would regenerate over the blocks on disk.
    let entities_tag = packed.entities.and_then(|bytes| {
        parse_named(bytes)
            .inspect_err(|error| {
                warn!(x = pos.x, z = pos.z, %error, "bad entity NBT; loading the chunk without entities");
            })
            .ok()
    });
    let mut decoded =
        chunk_content::decode_in(pos, &chunk_tag, entities_tag.as_ref(), height, has_skylight)?;
    let entities_unreadable =
        decoded.entities_unreadable || packed.entities.is_some() && entities_tag.is_none();
    let intact = decoded.problems.is_empty() && !entities_unreadable;
    for problem in &decoded.problems {
        warn!(chunk = ?pos, at = %problem.at, message = %problem.message, "chunk decode problem");
    }
    if let Some(bytes) = packed.poi {
        // 官方 `SectionStorage` 读坏了记错误、当成没有数据；`decode_poi` 对
        // 解不出来的标签同样返回空列并标记重写。
        // Official `SectionStorage` logs a bad read and continues with no
        // data; `decode_poi` likewise returns an empty column marked for rewrite.
        let (poi, version_changed) = match parse_named(bytes) {
            Ok(poi_tag) => decode_poi(&poi_tag, height),
            Err(error) => {
                warn!(x = pos.x, z = pos.z, %error, "bad POI NBT; rebuilding POI for the chunk");
                (PoiColumn::default(), true)
            }
        };
        // 官方 `PackedChunk.versionChanged` 会给读到的每个段 `setDirty`；
        // 这里按区块标脏，让这次读盘后的第一份快照把新版本写回去。
        if version_changed {
            decoded.column.set_poi_version_changed(true);
        }
        decoded.column.set_poi(poi);
    }
    Ok(DecodedColumn {
        column: decoded.column,
        persisted_status: decoded.persisted_status,
        entities_unreadable,
        intact,
    })
}

/// 只读 `entities/` 那一份：区块本体坏了要重新生成，实体还在。读不懂时是 `None`。交回的盒子只有
/// 实体有用。
///
/// Read just the `entities/` part of a chunk whose blocks are damaged and get regenerated.
/// `None` when it makes no sense; only the entities of the returned box matter.
pub(crate) fn decode_saved_entities(
    pos: ChunkPos,
    entities: &[u8],
    facts: &DimensionFacts,
) -> Option<Box<RegionColumn>> {
    let entry = |name: &str, tag| (name.to_owned(), tag);
    let blank = Tag::Compound(vec![
        entry(
            "DataVersion",
            Tag::Int(mc_bamboo_data::version::DATA_VERSION),
        ),
        entry("Status", Tag::String(ChunkStatus::Empty.disk_name())),
        entry("xPos", Tag::Int(pos.x)),
        entry("zPos", Tag::Int(pos.z)),
        entry("LastUpdate", Tag::Long(0)),
        entry("InhabitedTime", Tag::Long(0)),
        entry("sections", Tag::List(Vec::new())),
    ]);
    let tag = parse_named(entities).ok()?;
    let height = LevelHeight::of(facts);
    chunk_content::decode_in(pos, &blank, Some(&tag), height, facts.has_skylight)
        .ok()
        .filter(|decoded| !decoded.entities_unreadable)
        .map(|decoded| decoded.column)
}

/// 一格 `poi/` 的字节解成一列（传送门索引读盘用）；解不开是 `None`。
///
/// Decode one `poi/` cell's bytes into a column (for the portal index); `None`
/// when it does not parse.
pub(crate) fn decode_poi_bytes(bytes: &[u8], height: LevelHeight) -> Option<PoiColumn> {
    let tag = parse_named(bytes).ok()?;
    Some(decode_poi(&tag, height).0)
}

/// 读回 `poi/` 的根标签。坏数据按官方 `PackedChunk.parse` 处理：读不出来的
/// 段就当不存在（`Optional.empty()`），随后 `checkConsistencyWithBlocks` 重建。
fn decode_poi(tag: &Tag, height: LevelHeight) -> (PoiColumn, bool) {
    let Ok(PoiChunk {
        sections,
        version_changed,
    }) = poi_nbt::decode_in(tag, height)
    else {
        return (PoiColumn::default(), true);
    };
    (
        PoiColumn {
            sections: sections.into_iter().collect(),
        },
        version_changed,
    )
}

fn named_bytes(tag: &Tag) -> Vec<u8> {
    let mut out = Vec::new();
    write_named("", tag, &mut out);
    out
}

fn parse_named(bytes: &[u8]) -> Result<Tag, String> {
    let (name, entries) = read_named(bytes, Accounter::saved()).map_err(|e| e.to_string())?;
    if !name.is_empty() {
        return Err(format!("chunk NBT root name is {name:?}, expected empty"));
    }
    Ok(Tag::Compound(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_view_borrows_each_cell_and_rejects_partial_headers_and_payloads() {
        let input = PackedChunk {
            chunk: Some(vec![1, 2, 3]),
            entities: Some(vec![4]),
            poi: Some(vec![5, 6]),
        };
        let bytes = input.pack();
        assert_eq!(PackedChunk::unpack(&bytes).unwrap(), input);
        let view = PackedView::parse(&bytes).unwrap();
        assert!(std::ptr::eq(view.chunk.unwrap(), &bytes[5..8]));
        assert!(std::ptr::eq(view.entities.unwrap(), &bytes[12..13]));
        assert!(std::ptr::eq(view.poi.unwrap(), &bytes[17..19]));
        for end in 0..bytes.len() {
            assert!(PackedView::parse(&bytes[..end]).is_err());
        }
    }

    #[test]
    fn a_template_column_round_trips() {
        let codec = InlineCodec;
        let pos = ChunkPos::new(0, 0);
        let column = RegionColumn::from_template();
        let packed = codec.encode(pos, &column).unwrap();
        assert!(packed.chunk.is_some());
        assert!(packed.entities.is_none());
        let wire = packed.pack();
        let decoded = PackedChunk::unpack(&wire).unwrap();
        assert_eq!(decoded, packed);
        let back = codec.decode(pos, &decoded).unwrap();
        // 从盘组装的盒子 `untouched` 为 false，所以比方块层内容而不是 pristine。
        // A box rebuilt from disk is not "untouched", so compare block content.
        assert_eq!(back.persisted_status, ChunkStatus::Full);
        assert_eq!(
            column.column().chunk().block(0, -60, 0),
            back.column.column().chunk().block(0, -60, 0)
        );
    }

    /// 按维度的执行器：下界的区块束（0..256、没有天空光）编出来再按下界读回，方块、光照、
    /// POI 都在；POI 只留世界高度里的段（官方 `SectionStorage` 按段范围取）。
    #[test]
    fn a_nether_column_round_trips_through_the_dimension_codec() {
        use mc_bamboo_core::{BlockPos, LightLayer};
        use mc_bamboo_data::{blocks, dimension::NETHER};
        use mc_bamboo_world::{chunk::Chunk, store::ChunkStore};

        let height = LevelHeight::of(&NETHER);
        let mut store = ChunkStore::new_in(Chunk::empty_in(height, 0), false);
        for x in 0..16 {
            for z in 0..16 {
                store.set_block(BlockPos::new(x, 0, z), blocks::BEDROCK);
                store.set_block(BlockPos::new(x, 30, z), blocks::NETHERRACK);
            }
        }
        store.set_block(BlockPos::new(4, 31, 4), blocks::GLOWSTONE);
        store.finish_light_updates();
        let pos = ChunkPos::new(0, 0);
        let mut column = RegionColumn::from_parts(crate::region::RegionColumnParts {
            column: store.take_column(pos).expect("光照算完了"),
            ticks: None,
            block_entities: Default::default(),
            redstone: Default::default(),
            containers: Default::default(),
            block_items: Default::default(),
            command_blocks: Default::default(),
            books: Default::default(),
            entities: Default::default(),
            poi: PoiColumn::default(),
            poi_version_changed: false,
        });
        let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
        let mut sections = std::collections::BTreeMap::new();
        for y in [1, 20] {
            let mut section = PoiSection::empty();
            section.add(BlockPos::new(3, y * 16 + 2, 5), home);
            sections.insert(y, section);
        }
        column.set_poi(PoiColumn { sections });

        let codec = DimensionCodec(&NETHER);
        let packed = codec.encode(pos, &column).unwrap();
        let back = codec.decode(pos, &packed).unwrap().column;
        let back = back.chunk_column();
        assert_eq!(back.chunk().height(), height);
        assert!(!back.has_skylight());
        for (x, y, z) in [(0, 0, 0), (4, 31, 4), (4, 30, 4), (9, 200, 9)] {
            let at = BlockPos::new(x, y, z);
            let original = column.chunk_column();
            assert_eq!(
                back.chunk().block(x as usize, y, z as usize),
                original.chunk().block(x as usize, y, z as usize)
            );
            assert_eq!(
                back.light_value(LightLayer::Block, at),
                original.light_value(LightLayer::Block, at)
            );
            assert_eq!(back.light_value(LightLayer::Sky, at), 0);
        }
        let poi = codec.decode(pos, &packed).unwrap().column;
        let kept: Vec<i32> = poi.poi().sections.keys().copied().collect();
        assert_eq!(kept, [1]);
    }

    /// POI 是 `PackedChunk` 的第三格：编出来能读回，票数 / 类型 / 位置不丢；
    /// 坏 / 旧 `DataVersion` 的 POI 标签不 panic，并让盒子记下要重写。
    #[test]
    fn poi_travels_in_the_third_blob_and_round_trips() {
        let pos = ChunkPos::new(0, 0);
        let mut column = RegionColumn::from_template();
        let mut section = mc_bamboo_world::poi::PoiSection::empty();
        let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
        let at = mc_bamboo_core::BlockPos::new(3, -60, 5);
        section.add(at, home);
        assert!(section.get_mut(at).unwrap().acquire_ticket());
        let mut sections = std::collections::BTreeMap::new();
        sections.insert(-4, section);
        column.set_poi(PoiColumn { sections });

        let codec = InlineCodec;
        let packed = codec.encode(pos, &column).unwrap();
        assert!(packed.poi.is_some());
        let wire = packed.pack();
        let back = codec
            .decode(pos, &PackedChunk::unpack(&wire).unwrap())
            .unwrap();
        assert!(!back.column.poi_version_changed());
        let section = &back.column.poi().sections[&-4];
        assert_eq!(section.get(at).unwrap().kind, home);
        assert_eq!(section.get(at).unwrap().free_tickets, 0, "扣掉的票要带回");
    }

    /// 三份里有一份是别的版本存的，整个区块都读不出来，说清是哪一份、哪个版本；不能把那一份当成
    /// 空的，下次存盘会盖掉它。
    ///
    /// When another version saved one of the three parts, the chunk as a whole fails to decode and
    /// says which part and version. Taking that part as empty would let the next save replace it.
    #[test]
    fn a_part_of_another_version_fails_the_whole_chunk() {
        use mc_bamboo_data::version::DATA_VERSION;

        let pos = ChunkPos::new(0, 0);
        let good = InlineCodec
            .encode(pos, &RegionColumn::from_template())
            .unwrap();
        for saved in [3465, DATA_VERSION - 1, DATA_VERSION + 1] {
            let other = Some(named_bytes(&Tag::Compound(vec![(
                "DataVersion".to_owned(),
                Tag::Int(saved),
            )])));
            for (at, name) in ["region", "entities", "poi"].into_iter().enumerate() {
                let mut packed = good.clone();
                *[&mut packed.chunk, &mut packed.entities, &mut packed.poi][at] = other.clone();
                let error = DimensionCodec(&mc_bamboo_data::dimension::OVERWORLD)
                    .decode_for_load(pos, &packed.pack())
                    .map(|_| ())
                    .unwrap_err();
                assert!(
                    matches!(error, chunk_content::Error::OtherVersion { folder, saved: found } if folder == name && found == saved),
                    "{name} {saved}: {error}"
                );
            }
        }
    }

    /// 官方把实体（`EntityStorage`）和 POI（`SectionStorage`）分开读：读坏了只
    /// 报告、当成空，区块本体照常加载。实体或 POI 的 NBT 坏了不能让整个区块
    /// 解码失败——那会从头生成，把盘上的方块盖掉。
    ///
    /// Vanilla loads entities (`EntityStorage`) and POI (`SectionStorage`)
    /// separately: a bad read is reported and treated as empty while the chunk
    /// still loads. Broken entity or POI NBT must not fail the whole decode,
    /// which would regenerate the chunk over the blocks on disk.
    #[test]
    fn broken_entity_or_poi_nbt_keeps_the_chunk_blocks() {
        use mc_bamboo_data::blocks;

        let pos = ChunkPos::new(0, 0);
        let mut column = RegionColumn::from_template();
        column
            .column_mut()
            .chunk_mut()
            .set_block(4, -60, 7, blocks::DIAMOND_BLOCK);
        let good = InlineCodec.encode(pos, &column).unwrap();
        type Blob = Option<Vec<u8>>;
        let cases: [(&str, Blob, Blob); 2] = [
            ("garbage entity bytes", Some(vec![0xff; 16]), None),
            ("garbage POI bytes", None, Some(vec![0xff; 16])),
        ];
        for (name, entities, poi) in cases {
            let packed = PackedChunk {
                chunk: good.chunk.clone(),
                entities,
                poi,
            };
            let decoded = InlineCodec
                .decode(pos, &packed)
                .unwrap_or_else(|error| panic!("{name}: the chunk must still load: {error}"));
            assert_eq!(decoded.persisted_status, ChunkStatus::Full, "{name}");
            assert_eq!(
                decoded.column.column().chunk().block(4, -60, 7),
                blocks::DIAMOND_BLOCK,
                "{name}"
            );
        }
    }

    /// 读盘的区块改了方块再存：`Heightmaps` 要写当前的高度图，不能把读盘时的旧值
    /// 原样写回。官方 `SerializableChunkData.copyOf` 每次都从活的 `Heightmap` 取
    /// `getRawData()`。
    ///
    /// A chunk read from disk, changed and saved again must write its current
    /// heightmaps, not the values it was loaded with. Vanilla
    /// `SerializableChunkData.copyOf` always takes `getRawData()` from the live
    /// heightmaps.
    #[test]
    fn a_reloaded_chunk_saves_its_current_heightmaps() {
        use mc_bamboo_data::blocks;
        use mc_bamboo_world::chunk::HeightmapKind;

        let pos = ChunkPos::new(0, 0);
        let first = InlineCodec
            .encode(pos, &RegionColumn::from_template())
            .unwrap();
        let mut loaded = InlineCodec.decode(pos, &first).unwrap().column;
        loaded
            .column_mut()
            .chunk_mut()
            .set_block(4, 100, 7, blocks::STONE);
        let live = loaded
            .column()
            .chunk()
            .heightmap_y(HeightmapKind::MotionBlocking, 4, 7);
        assert_eq!(live, 101, "the live heightmap sees the new block");

        let second = InlineCodec.encode(pos, &loaded).unwrap();
        let again = InlineCodec.decode(pos, &second).unwrap().column;
        assert_eq!(
            again
                .column()
                .chunk()
                .heightmap_y(HeightmapKind::MotionBlocking, 4, 7),
            101,
            "the saved heightmap must follow the block change"
        );
    }

    /// 官方区块里 Bamboo 不解释的顶层键（`blending_data`、`UpgradeData`、
    /// 半成品区块的 `carving_mask` 等）读进来再存要原样带回。
    ///
    /// Top-level keys Bamboo does not interpret (`blending_data`, `UpgradeData`,
    /// a proto chunk's `carving_mask`, ...) must survive a load and save.
    #[test]
    fn uninterpreted_top_level_keys_survive_a_resave() {
        let pos = ChunkPos::new(0, 0);
        let first = InlineCodec
            .encode(pos, &RegionColumn::from_template())
            .unwrap();
        let (_, mut entries) = read_named(
            first.chunk.as_deref().unwrap(),
            Accounter::uncompressed_quota(),
        )
        .unwrap();
        let blending = Tag::Compound(vec![
            ("min_section".to_owned(), Tag::Int(-4)),
            ("max_section".to_owned(), Tag::Int(20)),
        ]);
        entries.push(("blending_data".to_owned(), blending.clone()));
        entries.push(("carving_mask".to_owned(), Tag::LongArray(vec![7, 9])));
        let edited = PackedChunk {
            chunk: Some(named_bytes(&Tag::Compound(entries))),
            entities: None,
            poi: None,
        };
        let loaded = InlineCodec.decode(pos, &edited).unwrap().column;
        let second = InlineCodec.encode(pos, &loaded).unwrap();
        let (_, written) = read_named(
            second.chunk.as_deref().unwrap(),
            Accounter::uncompressed_quota(),
        )
        .unwrap();
        let find = |key: &str| {
            written
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(find("blending_data"), Some(blending));
        assert_eq!(find("carving_mask"), Some(Tag::LongArray(vec![7, 9])));
    }

    #[test]
    fn a_bad_container_is_rejected_without_panicking() {
        assert!(PackedChunk::unpack(&[]).is_err());
        assert!(PackedChunk::unpack(&[9, 0, 0, 0, 0]).is_err());
        assert!(PackedChunk::unpack(&[MAGIC, 0, 0, 0, 2, b'x']).is_err());
        assert!(PackedChunk::unpack(&[MAGIC, 0, 0, 0, 0, 0, 0, 0, 0, 7]).is_err());
    }

    /// 官方 `SerializableChunkData.parse` 把非 full 的 Status 读成 ProtoChunk，
    /// 从原阶段接着跑到 Full。读盘必须把阶段交给 Director，也不能把没写出的
    /// 方块层换成超平坦模板；下一次写盘仍写盘上的真实阶段。
    ///
    /// Vanilla parses a non-full Status into a ProtoChunk and resumes from it.
    /// Decoding must hand the stage to the Director and keep the on-disk
    /// sections; the next save writes the real (not full) status again.
    #[test]
    fn a_non_full_chunk_keeps_its_status_and_blocks() {
        let pos = ChunkPos::new(0, 0);
        let mut column = RegionColumn::from_template();
        // 模拟一个还没跑 terrain 的 ProtoChunk：状态是 structure_starts。
        // Model a ProtoChunk still before terrain: status structure_starts.
        let mut archive = column.chunk_column().chunk().archive().clone();
        archive.status = ChunkStatus::StructureStarts;
        column.column_mut().chunk_mut().set_archive(archive);
        let packed = InlineCodec.encode(pos, &column).unwrap();
        let (_, entries) = read_named(
            packed.chunk.as_deref().unwrap(),
            Accounter::uncompressed_quota(),
        )
        .unwrap();
        assert_eq!(
            entries
                .iter()
                .find(|(key, _)| key == "Status")
                .map(|(_, value)| value.clone()),
            Some(Tag::String("minecraft:structure_starts".to_owned())),
            "半成品区块写盘要写真实 Status"
        );

        let decoded = InlineCodec
            .decode(pos, &packed)
            .expect("非 full 的 ProtoChunk 要能读回并继续生成");
        assert_eq!(decoded.persisted_status, ChunkStatus::StructureStarts);
        assert_eq!(
            decoded.column.column().chunk().block(3, -61, 5),
            column.column().chunk().block(3, -61, 5),
            "读回时不能把盘上的方块换成模板"
        );
        // 读回后再写盘，Status 仍是原阶段；只有走完流水线才写 full。
        let written = InlineCodec.encode(pos, &decoded.column).unwrap();
        let (_, written_entries) = read_named(
            written.chunk.as_deref().unwrap(),
            Accounter::uncompressed_quota(),
        )
        .unwrap();
        assert_eq!(
            written_entries
                .iter()
                .find(|(key, _)| key == "Status")
                .map(|(_, value)| value.clone()),
            Some(Tag::String("minecraft:structure_starts".to_owned()))
        );
        assert!(
            written_entries.iter().any(|(key, _)| key == "sections"),
            "半成品区块仍要写回 sections"
        );
        // Bamboo 写出 → Bamboo 读回：盘上的阶段和方块层都不丢，下一次写盘
        // 仍写同一阶段（官方 `ChunkMap.save` 对 ProtoChunk 的行为）。
        let again = InlineCodec.decode(pos, &written).unwrap();
        assert_eq!(again.persisted_status, ChunkStatus::StructureStarts);
        assert_eq!(
            again.column.column().chunk().block(3, -61, 5),
            column.column().chunk().block(3, -61, 5),
        );
        let again_written = InlineCodec.encode(pos, &again.column).unwrap();
        let (_, again_entries) = read_named(
            again_written.chunk.as_deref().unwrap(),
            Accounter::uncompressed_quota(),
        )
        .unwrap();
        assert_eq!(
            again_entries
                .iter()
                .find(|(key, _)| key == "Status")
                .map(|(_, value)| value.clone()),
            Some(Tag::String("minecraft:structure_starts".to_owned()))
        );
    }
}
