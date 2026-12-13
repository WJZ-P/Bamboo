//! 把世界层的区块转换成网络格式。
//!
//! `mc-bamboo-world` 不知道网络，`mc-bamboo-protocol` 不知道世界，两者在这里对接。
//! 没改过的区块共用模板的包体，改过的区块按版本号缓存包体，见 [`ChunkCache`]。
//! 发给客户端的是按（区块坐标，版本号）缓存的完整帧：包头里有坐标，所以每个位置的帧都不同。

mod cache;

use std::{borrow::Cow, sync::Arc};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, sign::SignContent};
use mc_bamboo_data::{block_of_state, heightmaps, registries::block_entity_type};
use mc_bamboo_protocol::frame::{FrameError, append_frame};
use mc_bamboo_protocol::packet::{
    chunk::{
        BlockEntityInfo, Heightmap, LightData, Palette, encode_chunk_body,
        write_paletted_container, write_section_header,
    },
    play::LevelChunkWithLight,
};
use mc_bamboo_world::{
    MAX_LIGHT_SECTION_COUNT,
    chunk::{Chunk, HeightmapKind, Section},
    column::ChunkColumn,
    light::{LevelLight, SectionPos},
    palette::{PaletteView, PalettedContainer},
    store::ChunkStore,
};

pub(crate) use cache::ChunkCache;

use crate::{outgoing::SharedFrames, profiler::Profiler, sign};

/// 方块和光照都没改过的区块共用模板的编码，随便取一个还没改过的位置编出来就行。
const TEMPLATE_POS: ChunkPos = ChunkPos::new(0, 0);
/// 光照段全选：区块包带上这个世界的全部光照段（主世界 26 段）。只选世界里有的段，
/// 多出来的位在 [`LightSections::collect`] 里按世界高度截掉。
const ALL_SECTIONS: u32 = (1 << MAX_LIGHT_SECTION_COUNT) - 1;

/// 一个区块此刻的内容。没改过的区块共用 `template_body`，改过的从 `cache` 拿。
pub(crate) fn chunk_body<'a>(
    cache: &'a mut ChunkCache,
    store: &ChunkStore,
    template_body: &'a [u8],
    pos: ChunkPos,
) -> Cow<'a, [u8]> {
    if store.is_template(pos) {
        Cow::Borrowed(template_body)
    } else {
        cache.body(store, pos)
    }
}

/// 区块帧编不出来的原因。
#[derive(Debug)]
pub(crate) enum ChunkFrameError {
    /// 已加载模式下这个位置没有区块：绝不静默编出一个全是虚空空气的区块包。
    NotLoaded {
        x: i32,
        z: i32,
    },
    Frame(FrameError),
}

impl std::fmt::Display for ChunkFrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLoaded { x, z } => write!(f, "chunk ({x}, {z}) is not loaded"),
            Self::Frame(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ChunkFrameError {}

impl From<FrameError> for ChunkFrameError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

/// 这个区块此刻要发出的完整帧。同一个（坐标，版本号）只做一次，多个玩家共用同一份。
///
/// 包体按老的缓存规则取：没改过的区块共用模板的包体，改过的按版本号缓存。
/// 帧本身按坐标缓存，包头里的坐标不同就另做一份；没人看的区块由
/// tick 末尾的清理连同包体一起丢掉没人跟踪的区块。
///
/// 已加载模式下没加载的位置直接报错，调用方不会把一个空世界发给客户端。
pub(crate) fn chunk_frame(
    cache: &mut ChunkCache,
    store: &ChunkStore,
    template_body: &[u8],
    pos: ChunkPos,
    profiler: &mut Profiler,
) -> Result<Arc<SharedFrames>, ChunkFrameError> {
    if !store.is_loaded(pos) {
        return Err(ChunkFrameError::NotLoaded { x: pos.x, z: pos.z });
    }
    if let Some(frames) = cache.frame(store, pos) {
        return Ok(frames);
    }
    profiler.start_sub(crate::profiler::SubPhase::EncodeBody);
    let body = chunk_body(cache, store, template_body, pos);
    profiler.end_sub();
    let packet = LevelChunkWithLight {
        x: pos.x,
        z: pos.z,
        body: &body,
    };
    let mut raw = Vec::new();
    profiler.start_sub(crate::profiler::SubPhase::MakeFrame);
    // 失败时既不缓存空帧也不返回它：调用方按和 `Links::send` 一样的理由踢掉请求者。
    let framed = append_frame(&mut raw, &packet);
    let result = framed.map(|()| cache.insert_frame(store, pos, raw));
    profiler.end_sub();
    Ok(result?)
}

/// 用调用方已经编好的包体直接组帧并放进帧缓存（并行编码超出包体缓存上限时的溢出路径）。
///
/// Build and cache a frame directly from an already-encoded body (overflow path
/// when parallel encoding exceeds the body cache byte limit).
pub(crate) fn chunk_frame_with_body(
    cache: &mut ChunkCache,
    store: &ChunkStore,
    pos: ChunkPos,
    body: &[u8],
    profiler: &mut Profiler,
) -> Result<Arc<SharedFrames>, ChunkFrameError> {
    if !store.is_loaded(pos) {
        return Err(ChunkFrameError::NotLoaded { x: pos.x, z: pos.z });
    }
    if let Some(frames) = cache.frame(store, pos) {
        return Ok(frames);
    }
    let packet = LevelChunkWithLight {
        x: pos.x,
        z: pos.z,
        body,
    };
    let mut raw = Vec::new();
    profiler.start_sub(crate::profiler::SubPhase::MakeFrame);
    let framed = append_frame(&mut raw, &packet);
    let result = framed.map(|()| cache.insert_frame(store, pos, raw));
    profiler.end_sub();
    Ok(result?)
}

/// 模板区块的编码，世界刚建好时调用。
pub(crate) fn encode_template(store: &ChunkStore) -> Vec<u8> {
    encode_chunk(store, TEMPLATE_POS)
}

/// 编码区块包里坐标之后的全部内容。
///
/// 只读 `store` 里这个区块和它那一列光照，[`ChunkCache`] 靠 [`ChunkStore::revision`] 判断它们变没变。
/// 以后要从别处读数据写进区块包，那里的修改也得让版本号变，不然缓存会发旧内容。
pub(crate) fn encode_chunk(store: &ChunkStore, pos: ChunkPos) -> Vec<u8> {
    let chunk = store.chunk(pos);
    let sky = LightSections::collect(store.light(), LightLayer::Sky, pos, ALL_SECTIONS);
    let block = LightSections::collect(store.light(), LightLayer::Block, pos, ALL_SECTIONS);
    encode_chunk_with_light(chunk, &sky, &block)
}

/// 直接从尚未装表的 [`ChunkColumn`] 编码区块包体（计算池预编码用）。
/// 与装表后且 `rebind_area` 未补建光照段时的 [`encode_chunk`] 逐字节相同。
///
/// Encode a chunk body directly from a detached [`ChunkColumn`] (for compute-pool
/// pre-encoding). Byte-identical to [`encode_chunk`] after insertion when
/// `rebind_area` does not create a new light layer on this column.
pub(crate) fn encode_chunk_column(column: &ChunkColumn) -> Vec<u8> {
    let chunk = column.chunk();
    let sky = LightSections::collect_column(column, LightLayer::Sky);
    let block = LightSections::collect_column(column, LightLayer::Block);
    encode_chunk_with_light(chunk, &sky, &block)
}

fn is_sign_state(state: u32) -> bool {
    matches!(
        block_of_state(state).and_then(|block| block.block_entity_type),
        Some(block_entity_type::SIGN | block_entity_type::HANGING_SIGN)
    )
}

fn encode_chunk_with_light(
    chunk: &Chunk,
    sky: &LightSections<'_>,
    block: &LightSections<'_>,
) -> Vec<u8> {
    let mut sections = Vec::new();
    for section in chunk.sections() {
        write_section(&mut sections, section);
    }

    let heightmap_data = client_heightmaps(chunk);
    let heightmaps: Vec<Heightmap> = heightmap_data
        .iter()
        .map(|(kind, data)| Heightmap { kind: *kind, data })
        .collect();

    // 告示牌的文字、旗帜的图案这些不放在区块的方块里，要编成官方的 `getUpdateTag` 一起发。
    let block_entities: Vec<(BlockEntityInfo, Option<Vec<u8>>)> = chunk
        .block_entities()
        .map(|entity| {
            let (x, y, z) = (entity.x, entity.y, entity.z);
            let local = BlockPos::new(entity.x as i32, y, entity.z as i32);
            let data = match chunk.sign(x, y, z) {
                Some(content) => Some(sign::update_tag(content)),
                None if is_sign_state(chunk.block(x, y, z)) => {
                    Some(sign::update_tag(&SignContent::default()))
                }
                None => crate::structure_editor::update_bytes(chunk, local, entity.kind)
                    .or_else(|| chunk.update_tag(x, y, z).map(<[u8]>::to_vec)),
            };
            (
                BlockEntityInfo {
                    pos: local,
                    kind: entity.kind,
                    data: None,
                },
                data,
            )
        })
        .collect();
    let block_entities: Vec<BlockEntityInfo> = block_entities
        .iter()
        .map(|(entity, data)| BlockEntityInfo {
            data: data.as_deref(),
            ..*entity
        })
        .collect();

    with_light_data(sky, block, |light| {
        encode_chunk_body(&heightmaps, &sections, &block_entities, light)
    })
}

/// 区块包里要带的高度图：官方 `Types.sendToClient` 的那几种，键用官方的 `id`。
fn client_heightmaps(chunk: &Chunk) -> Vec<(i32, Vec<u64>)> {
    heightmaps::TYPES
        .iter()
        .filter(|heightmap| heightmap.send_to_client)
        .map(|heightmap| {
            let kind = HeightmapKind::of_type(heightmap).expect("发给客户端的高度图在区块里都留着");
            (heightmap.id, chunk.heightmap(kind))
        })
        .collect()
}

/// 一层光照里选中的段，官方 `ClientboundLightUpdatePacketData.prepareSectionData` 的结果。
pub(crate) struct LightSections<'a> {
    mask: u64,
    empty_mask: u64,
    updates: Vec<Cow<'a, [u8]>>,
}

impl<'a> LightSections<'a> {
    /// `selected` 的第 n 位选中从这个世界最低的光照段数起的第 n 段，只看世界的光照段范围
    /// （官方 `getMinLightSection` 起 `getLightSectionCount` 段）。不存光照的段两个掩码里都没有，
    /// 空数据只标在空掩码里。没有天空光的维度天空光一段都不存，两个掩码都是空的。
    pub(crate) fn collect(
        light: &'a LevelLight,
        layer: LightLayer,
        pos: ChunkPos,
        selected: u32,
    ) -> Self {
        let mut sections = Self {
            mask: 0,
            empty_mask: 0,
            updates: Vec::new(),
        };
        let height = light.height();
        for index in 0..height.light_section_count() {
            if selected & 1 << index == 0 {
                continue;
            }
            let section = SectionPos::new(pos.x, height.min_light_section() + index as i32, pos.z);
            match light.section(layer, section) {
                None => {}
                Some(data) if data.is_empty() => sections.empty_mask |= 1 << index,
                Some(data) => {
                    sections.mask |= 1 << index;
                    sections.updates.push(data.bytes());
                }
            }
        }
        sections
    }

    /// 从尚未装表的 [`ChunkColumn`] 收集全部光照段，与 [`Self::collect`] 用 `ALL_SECTIONS`
    /// 时的掩码和字节逐位相同。
    ///
    /// Collect all light sections from a detached [`ChunkColumn`], matching
    /// [`Self::collect`] with `ALL_SECTIONS` bit for bit.
    pub(crate) fn collect_column(column: &'a ChunkColumn, layer: LightLayer) -> Self {
        let mut sections = Self {
            mask: 0,
            empty_mask: 0,
            updates: Vec::new(),
        };
        if layer == LightLayer::Sky && !column.has_skylight() {
            return sections;
        }
        let height = column.chunk().height();
        for index in 0..height.light_section_count() {
            let section = SectionPos::new(0, height.min_light_section() + index as i32, 0);
            match column.section(layer, section) {
                None => {}
                Some(data) if data.is_empty() => sections.empty_mask |= 1 << index,
                Some(data) => {
                    sections.mask |= 1 << index;
                    sections.updates.push(data.bytes());
                }
            }
        }
        sections
    }

    fn updates(&self) -> Vec<&[u8]> {
        self.updates.iter().map(AsRef::as_ref).collect()
    }
}

/// 把两层光照合成网络上的光照数据，交给 `write`。
pub(crate) fn with_light_data<R>(
    sky: &LightSections<'_>,
    block: &LightSections<'_>,
    write: impl FnOnce(&LightData<'_>) -> R,
) -> R {
    let sky_updates = sky.updates();
    let block_updates = block.updates();
    write(&LightData {
        sky_mask: sky.mask,
        block_mask: block.mask,
        empty_sky_mask: sky.empty_mask,
        empty_block_mask: block.empty_mask,
        sky_updates: &sky_updates,
        block_updates: &block_updates,
    })
}

/// 编码 `chunks_biomes` 中一整列的群系容器。
///
/// Encode a column's biome containers for `chunks_biomes`.
pub(crate) fn encode_biomes(chunk: &Chunk) -> Vec<u8> {
    let mut out = Vec::new();
    for section in chunk.sections() {
        write_container(&mut out, section.biomes());
    }
    out
}

fn write_section(out: &mut Vec<u8>, section: &Section) {
    write_section_header(out, section.block_count(), section.fluid_count());
    write_container(out, section.blocks());
    write_container(out, section.biomes());
}

fn write_container(out: &mut Vec<u8>, container: &PalettedContainer) {
    let palette = match container.palette() {
        PaletteView::Single(value) => Palette::Single(value),
        PaletteView::Indirect(values) => Palette::Indirect(values),
        PaletteView::Global => Palette::Global,
    };
    write_paletted_container(out, container.bits(), palette, container.data());
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::sign::SignContent;
    use mc_bamboo_data::blocks;

    use super::*;

    /// `blocks-inventory.md` 第 11 章的实测字节：区块内 (3, -60, 5) 的箱子。
    const CHEST_ENTRY: [u8; 5] = [0x35, 0xff, 0xc4, 0x01, 0x00];

    /// 区块内 (3, -60, 5) 的告示牌：类型 ID 之后是 NBT 根 Compound，网络格式的根没有名字，
    /// 所以接着就是第一个条目 `front_text` 的类型和名字。
    const SIGN_ENTRY: [u8; 8] = [0x35, 0xff, 0xc4, 0x07, 0x0a, 0x0a, 0x00, 0x0a];

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|part| part == needle)
    }

    #[test]
    fn untouched_chunks_share_the_template_bytes() {
        let store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();

        let body = chunk_body(&mut cache, &store, &template_body, ChunkPos::new(3, -9));

        assert!(matches!(body, Cow::Borrowed(_)));
        assert_eq!(*body, *template_body);
    }

    #[test]
    fn edited_chunks_are_encoded_with_their_current_content() {
        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        let pos = BlockPos::new(1, -60, 1);

        store.set_block(pos, blocks::STONE);
        let edited = chunk_body(&mut cache, &store, &template_body, pos.chunk());
        assert_ne!(*edited, *template_body);
        assert_eq!(*edited, *encode_chunk(&store, pos.chunk()));
    }

    #[test]
    fn chunks_lit_from_a_neighbor_are_encoded_on_their_own() {
        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();

        store.set_block(BlockPos::new(15, -60, 3), blocks::GLOWSTONE);
        store.finish_light_updates();

        // 方块在 (0, 0)，光照进了 (1, 0)。
        let neighbor = ChunkPos::new(1, 0);
        let lit = chunk_body(&mut cache, &store, &template_body, neighbor);
        assert_ne!(*lit, *template_body);
        assert_eq!(*lit, *encode_chunk(&store, neighbor));
    }

    #[test]
    fn flat_chunk_light_matches_the_official_layout() {
        let store = ChunkStore::flat();
        let sky =
            LightSections::collect(store.light(), LightLayer::Sky, TEMPLATE_POS, ALL_SECTIONS);
        let block =
            LightSections::collect(store.light(), LightLayer::Block, TEMPLATE_POS, ALL_SECTIONS);

        // 世界下面那段空着，地面那段和它上面那段有数据，再往上不存。方块光三段都是空的。
        assert_eq!((sky.mask, sky.empty_mask), (0b110, 0b001));
        assert_eq!((block.mask, block.empty_mask), (0, 0b111));
        assert_eq!(sky.updates.len(), 2);
    }

    /// 下界和末地的区块包：光照段按这个维度的 18 段（-1 到 16）收，掩码不会越出这个范围；
    /// 下界没有天空光，天空光两个掩码都是空的、不带数据（官方 `ClientboundLightUpdatePacketData`
    /// 读到的天空光数据全是 null），末地照常带。
    #[test]
    fn low_dimension_chunks_send_their_own_light_sections() {
        use mc_bamboo_data::dimension::{END, NETHER};
        use mc_bamboo_world::{LevelHeight, chunk::Chunk};

        for facts in [&NETHER, &END] {
            let height = LevelHeight::of(facts);
            let mut store = ChunkStore::new_in(Chunk::empty_in(height, 0), facts.has_skylight);
            for x in 0..16 {
                for z in 0..16 {
                    store.set_block(BlockPos::new(x, 255, z), blocks::BEDROCK);
                }
            }
            store.set_block(BlockPos::new(3, 63, 3), blocks::NETHERRACK);
            store.set_block(BlockPos::new(3, 64, 3), blocks::GLOWSTONE);
            store.finish_light_updates();
            let pos = ChunkPos::new(0, 0);
            assert_eq!(store.chunk(pos).sections().len(), 16);
            let sky = LightSections::collect(store.light(), LightLayer::Sky, pos, ALL_SECTIONS);
            let block = LightSections::collect(store.light(), LightLayer::Block, pos, ALL_SECTIONS);
            let outside = |mask: u64| mask >> height.light_section_count();
            // 萤石在第 4 段（光照段第 5 位），光照得到它和下面一段（地板那一层）；再往上下
            // 一段离得超过 15 格，存着但全是 0。
            assert_eq!(block.mask, 0b11 << 4, "{}", facts.key);
            assert_ne!(block.empty_mask & 1 << 6, 0);
            assert_eq!(outside(block.empty_mask), 0);
            if facts.has_skylight {
                assert_ne!(sky.mask | sky.empty_mask, 0);
                assert_eq!(outside(sky.mask | sky.empty_mask), 0);
                // 顶上的基岩段（第 15 段，第 16 位）和它上面一段（第 17 位）都存着天空光。
                assert_ne!(sky.mask & 1 << 17, 0);
            } else {
                assert_eq!((sky.mask, sky.empty_mask), (0, 0));
                assert!(sky.updates.is_empty());
            }
            // 区块包照常编得出来，和缓存里的一样。
            let body = encode_chunk(&store, pos);
            let mut cache = ChunkCache::default();
            assert_eq!(*cache.body(&store, pos), *body);
        }
    }

    #[test]
    fn block_entities_are_written_with_positions_inside_the_chunk() {
        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        // 这个箱子在 (1, -1) 区块，世界坐标不是区块内坐标。
        let pos = BlockPos::new(19, -60, -11);

        store.set_block(pos, blocks::CHEST);

        let body = chunk_body(&mut cache, &store, &template_body, pos.chunk());
        assert!(contains(&body, &CHEST_ENTRY));
    }

    #[test]
    fn flat_chunk_has_no_block_entities() {
        let body = encode_template(&ChunkStore::flat());
        assert!(!contains(&body, &CHEST_ENTRY));
    }

    #[test]
    fn blank_signs_are_written_with_an_empty_tag() {
        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        let pos = BlockPos::new(19, -60, -11);

        store.set_block(pos, blocks::OAK_SIGN);

        let body = chunk_body(&mut cache, &store, &template_body, pos.chunk());
        assert!(contains(&body, &SIGN_ENTRY));
    }

    #[test]
    fn written_signs_carry_their_text_in_the_chunk() {
        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        let pos = BlockPos::new(19, -60, -11);
        let mut content = SignContent::default();
        content.front.messages[0] = mc_bamboo_nbt::Tag::String("hello".to_owned());

        store.set_block(pos, blocks::OAK_SIGN);
        store.set_sign(pos, content);

        let body = chunk_body(&mut cache, &store, &template_body, pos.chunk());
        assert!(contains(&body, &SIGN_ENTRY));
        // `messages` 列表里的第一行，字符串标签的长度前缀是两字节。
        assert!(contains(&body, b"\x00\x05hello"));
    }

    #[test]
    fn two_players_get_the_same_frame_and_an_edit_makes_a_new_one() {
        use mc_bamboo_protocol::{codec::Reader, frame::find_frame, packet::ClientboundPacket};

        let mut store = ChunkStore::flat();
        let template_body = encode_template(&store);
        let mut cache = ChunkCache::default();
        let mut profiler = Profiler::default();
        let pos = ChunkPos::new(3, -9);

        let first = chunk_frame(&mut cache, &store, &template_body, pos, &mut profiler).unwrap();
        // 第二名玩家看同一个区块，拿到的是同一份 Arc，不重新编帧。
        let second = chunk_frame(&mut cache, &store, &template_body, pos, &mut profiler).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        // 另一个坐标的帧包头里坐标不同。
        let other_pos = ChunkPos::new(4, -9);
        let other =
            chunk_frame(&mut cache, &store, &template_body, other_pos, &mut profiler).unwrap();
        assert!(!Arc::ptr_eq(&first, &other));
        assert_ne!(first.raw(), other.raw());

        let bounds = find_frame(first.raw(), mc_bamboo_protocol::frame::MAX_FRAME_LEN)
            .unwrap()
            .expect("共享帧是完整的一帧");
        let mut reader = Reader::new(&first.raw()[bounds.header_len..]);
        assert_eq!(reader.varint().unwrap(), LevelChunkWithLight::ID);
        assert_eq!(reader.i32().unwrap(), pos.x);
        assert_eq!(reader.i32().unwrap(), pos.z);
        assert_eq!(reader.rest(), template_body);

        store.set_block(BlockPos::new(3 * 16 + 1, -60, -9 * 16 + 1), blocks::STONE);
        let edited = chunk_frame(&mut cache, &store, &template_body, pos, &mut profiler).unwrap();
        assert!(!Arc::ptr_eq(&first, &edited));
        assert_ne!(first.raw(), edited.raw());
        // 没改的邻居还是原来那份。
        assert!(Arc::ptr_eq(
            &other,
            &chunk_frame(&mut cache, &store, &template_body, other_pos, &mut profiler).unwrap()
        ));
    }

    #[test]
    fn encode_chunk_column_matches_encode_chunk_on_edited_and_low_dimensions() {
        use mc_bamboo_data::dimension::{END, NETHER};
        use mc_bamboo_world::{LevelHeight, chunk::Chunk};

        let mut store = ChunkStore::flat();
        let pos = ChunkPos::new(1, -2);
        let base_x = pos.x * 16;
        let base_z = pos.z * 16;
        store.set_block(BlockPos::new(base_x + 2, -60, base_z + 3), blocks::STONE);
        store.set_block(
            BlockPos::new(base_x + 4, -59, base_z + 5),
            blocks::GLOWSTONE,
        );
        store.set_block(BlockPos::new(base_x + 6, -60, base_z + 7), blocks::CHEST);
        let blank_sign = BlockPos::new(base_x + 8, -60, base_z + 8);
        store.set_block(blank_sign, blocks::OAK_SIGN);
        let written_sign = BlockPos::new(base_x + 9, -60, base_z + 8);
        store.set_block(written_sign, blocks::OAK_SIGN);
        let mut content = SignContent::default();
        content.front.messages[0] = mc_bamboo_nbt::Tag::String("preencode".to_owned());
        store.set_sign(written_sign, content);
        store.finish_light_updates();

        let expected = encode_chunk(&store, pos);
        let column = store.take_column(pos).expect("光照已算完");
        assert_eq!(encode_chunk_column(&column), expected);

        for facts in [&NETHER, &END] {
            let height = LevelHeight::of(facts);
            let mut store = ChunkStore::new_in(Chunk::empty_in(height, 0), facts.has_skylight);
            store.set_block(BlockPos::new(3, 64, 3), blocks::GLOWSTONE);
            store.finish_light_updates();
            let p = ChunkPos::new(0, 0);
            let expected = encode_chunk(&store, p);
            let column = store.take_column(p).expect("光照已算完");
            assert_eq!(encode_chunk_column(&column), expected, "{}", facts.key);
        }
    }
}
