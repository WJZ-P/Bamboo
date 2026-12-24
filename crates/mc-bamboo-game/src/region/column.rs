//! 一个区块位置上这一层知道的全部内容，见 `docs/world-model-design.md` 第 4.2 节。
//!
//! [`RegionColumn`] 是 region 之间搬运的唯一单位：方块和两层光照装在
//! [`mc_bamboo_world::column::ChunkColumn`] 里，其余带位置的状态各装一份按区块的盒子。
//! region 里只留可以重建的索引和随时能丢的缓存。
//!
//! 区块平面和多 region 是后面的步骤，现在还没有调用方，只有测试会用到这些接口。

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::OnceLock,
};

use mc_bamboo_blocks::{
    ChunkBlockEntities, ChunkRedstone, ChunkTicks,
    archive::block_entity::write_block_entity_additional,
    entity::{ChunkEntities, EntityRow},
};
use mc_bamboo_core::{BlockPos, ChunkPos, scope_profile::scope};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::ComponentPatch;
use mc_bamboo_world::{
    column::ChunkColumn, director::ChunkBundle, light::generate::GeneratedLight, poi::PoiColumn,
};

use super::{
    content_id::ContentId,
    content_snapshot::{BorrowedParts, TickSnapshot, UpperParts},
};
use crate::{
    chunk_codec::PackedChunk, command_block::CommandBlockData, container::ContainerEntry,
    lectern::Book, profiler::SubPhase, region::Region,
};

/// 剖析器用的全局计时开关：连接层没有 `Profiler`，`is_pristine` 在世界线程里
/// 逐段比模板，用一对原子计数器把耗时报进 `pristine_check` 子段。
static PRISTINE_NANOS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 现在不能搬区块束：光照没算完，或者某张表正在 tick 中途。
///
/// 调用方要等到 tick 边界再来，见 [`Region::ready_to_move_columns`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotReady;

impl fmt::Display for NotReady {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the region is not ready to move chunk columns")
    }
}

impl std::error::Error for NotReady {}

#[derive(Debug)]
struct PendingEntityReads {
    owners: Vec<usize>,
    text: Vec<usize>,
    anger: Vec<usize>,
    needs_world: bool,
    waiting: bool,
}

/// 先查当前维度，再查其余已加载维度；同批尚未发布的行查不到。
/// Search the current dimension first, then other loaded dimensions, before publishing this batch.
pub(crate) fn prepare_loaded_anger(
    world: &impl crate::command::command_world::Dims,
    row: &mut EntityRow,
) {
    use mc_bamboo_blocks::entity::{KindState, mob::neutral::LoadedTarget};
    let KindState::Mob(mob) = &mut row.state.kind else {
        return;
    };
    if !mob.needs_anger_read() {
        return;
    }
    let here = world.here();
    let found = mob.angry_at_to_resolve().and_then(|uuid| {
        let lookup = |region: &Region| {
            region
                .players
                .iter()
                .find(|(_, p)| p.uuid.as_bytes() == &uuid)
                .map(|(id, p)| LoadedTarget::player(p.view(*id)))
                .or_else(|| region.entities.loaded_anger_target(&uuid))
        };
        lookup(here).or_else(|| {
            world
                .shares()
                .filter(|r| r.dim != here.dim)
                .find_map(lookup)
        })
    });
    mob.prepare_loaded_anger(here.tick.game_time(), here.global.difficulty as i32, found);
}

/// 一个区块位置上这一层知道的全部内容。
///
/// 区块包缓存、待发的方块/光照变化、按玩家索引的菜单和链路都不在这里：前者可以随时丢，
/// 后者跟着玩家走。方块实体里的 `dead` 条目、开着的菜单指向的位置、告示牌的编辑者
/// 也不单独处理 —— `dead` 和 `recheck_at` 跟着容器条目进盒子，菜单和 `lecterns.views`
/// 留在 region 按玩家索引，告示牌内容（含 `editor`）本来就在 [`ChunkColumn`] 里。
/// 这样「玩家和他附近的区块总是一起搬」就成了本类型唯一需要的跨表不变量：
/// 只要满足它，菜单指向的容器、开合计数和 `dead` 标记放回后仍然对得上。
/// 跨区块双箱的两半各按自己的 `pos.chunk()` 装进不同盒子，所以一批要搬的区块还得是
/// 一整片互相相邻的区块，和下层 `sectionStates` 邻居段计数的要求一致。
#[derive(Debug)]
pub struct RegionColumn {
    /// 方块、高度图、方块实体类型、告示牌、`update tag` 和两层光照。
    column: Box<ChunkColumn>,
    /// 方块和流体的计划刻。`None` 表示这个区块没排着刻。
    ticks: Option<ChunkTicks>,
    /// 活塞、熔炉、漏斗这类会动的方块实体。
    block_entities: ChunkBlockEntities,
    /// 比较器输出、书架槽位、讲台页码、火把开关记录。
    redstone: ChunkRedstone,
    /// 容器表按区块切出来的那些条目。
    containers: BTreeMap<BlockPos, PackedContainer>,
    /// 方块实体从物品带来的组件。
    block_items: BTreeMap<BlockPos, ComponentPatch>,
    /// 命令方块里保存的命令。
    command_blocks: BTreeMap<BlockPos, CommandBlockData>,
    /// 讲台上的书。
    books: BTreeMap<BlockPos, Book>,
    /// 这个区块里的下落方块、点燃的 TNT 和掉落物。
    entities: ChunkEntities,
    /// 这一列按 y 分好组的 POI 段。和方块一起搬、单独存到 `poi/`；
    /// 改动不进 `ChunkRevision`，不触发区块包重发。
    poi: PoiColumn,
    /// 盘上的 POI `DataVersion` 不是当前版本：交付时按官方
    /// `PackedChunk.versionChanged` 给这一列标脏。
    poi_version_changed: bool,
    /// 盘上的方块调色板是以前 Bamboo 的 `{ Name, Properties }` 写法（官方 26.3 读不了）：
    /// 交付时给这一列标脏，下次存盘换成新写法。
    ///
    /// The on-disk block palette uses the old Bamboo `{ Name, Properties }` keys, which
    /// vanilla 26.3 cannot read: the column is marked dirty on delivery so the next save
    /// rewrites it.
    legacy_block_states: bool,
    /// 收回时实体那一份还欠一次存盘（实体改动只等实体存盘轮，不让区块变脏）：
    /// 这样的盒子不算原样，卸载一定写盘，否则盘上的旧实体会回来。
    ///
    /// At reclaim the entity file still owed a save (entity changes wait for
    /// the entity-save round instead of dirtying the chunk). Such a box is
    /// never pristine and its unload always writes, or the stale entities on
    /// disk would come back.
    entities_changed: bool,
    /// 方块和上层内容（不含实体）现在是哪一份，见 `content_id.rs`；`None` 是说不准，要写盘。
    /// The id of the blocks and upper content (entities apart), see `content_id.rs`; `None` is
    /// unknown and must be written.
    content: Option<ContentId>,
    /// 盘上已经有这个盒子的全部内容，实体也在内：没人要了就丢掉，下次从盘上读。
    /// The disk holds everything in this box, entities included: drop it when nobody wants it
    /// and read it back next time.
    on_disk: bool,
    pending_reads: Option<Box<PendingEntityReads>>,
    /// 计算池预编码好的网络区块包体（仅缓存提示，不进存档也不影响原样判定）。
    /// 交付装表后若 `rebind_area` 未补建光照段，直接按当前版本号放进 `chunk_cache`，
    /// 有没有观察者都放：区块多半先在视距外圈交付，玩家进视距后第一次发送就用它。
    ///
    /// Pre-encoded network chunk body computed on the compute pool (cache hint
    /// only; excluded from disk saves and pristine checks). Inserted into
    /// `chunk_cache` under the current revision on delivery if `rebind_area`
    /// left the column's light layers untouched, observed or not: most chunks
    /// are delivered in the ring outside every view and first sent from it once
    /// a player comes close.
    preencoded_body: Option<Box<[u8]>>,
}

/// 组装盒子之前攒齐的几张表。`ChunkBlockEntities` / `ChunkRedstone` 没有 `Default`，
/// 用 `Option` 占位，凑齐了才建 [`RegionColumn`]，不会造出又丢掉的空盒子。
#[derive(Default)]
struct Parts {
    column: Option<Box<ChunkColumn>>,
    ticks: Option<ChunkTicks>,
    block_entities: Option<ChunkBlockEntities>,
    redstone: Option<ChunkRedstone>,
    containers: BTreeMap<BlockPos, PackedContainer>,
    block_items: BTreeMap<BlockPos, ComponentPatch>,
    command_blocks: BTreeMap<BlockPos, CommandBlockData>,
    books: BTreeMap<BlockPos, Book>,
    entities: Option<ChunkEntities>,
    /// 默认空；`take_columns` 和存盘解码各自填值。
    poi: PoiColumn,
    poi_version_changed: bool,
    content: Option<ContentId>,
}

impl Parts {
    fn finish(self) -> Box<RegionColumn> {
        Box::new(RegionColumn {
            column: self.column.expect("区块柱已经取出"),
            ticks: self.ticks,
            block_entities: self.block_entities.expect("方块实体盒子已经取出"),
            redstone: self.redstone.expect("红石记忆盒子已经取出"),
            containers: self.containers,
            block_items: self.block_items,
            command_blocks: self.command_blocks,
            books: self.books,
            entities: self.entities.expect("实体盒子已经取出"),
            poi: self.poi,
            poi_version_changed: self.poi_version_changed,
            legacy_block_states: false,
            entities_changed: false,
            content: None,
            on_disk: false,
            pending_reads: None,
            preencoded_body: None,
        })
    }
}

/// 容器条目里 `recheck_at` 换成相对剩余刻数（绝对时刻在盒子里清掉），
/// 跨到时钟不同的 region 时保持剩余寿命。其余字段原样带走。
#[derive(Debug, Clone)]
pub struct PackedContainer {
    pub(crate) entry: ContainerEntry,
    pub(crate) recheck_in: Option<u64>,
}

impl PackedContainer {
    /// 存档解码用：官方不存开合计数和 `recheck_at`，按新建条目填默认值。
    pub fn new(entry: ContainerEntry) -> Self {
        Self {
            entry,
            recheck_in: None,
        }
    }

    /// 这一格的容器内容。
    pub fn entry(&self) -> &ContainerEntry {
        &self.entry
    }
}

/// 从存档组装一个区块束所需的部件。
#[derive(Debug)]
pub struct RegionColumnParts {
    pub column: Box<ChunkColumn>,
    pub ticks: Option<ChunkTicks>,
    pub block_entities: ChunkBlockEntities,
    pub redstone: ChunkRedstone,
    pub containers: BTreeMap<BlockPos, PackedContainer>,
    pub block_items: BTreeMap<BlockPos, ComponentPatch>,
    pub command_blocks: BTreeMap<BlockPos, CommandBlockData>,
    pub books: BTreeMap<BlockPos, Book>,
    pub entities: ChunkEntities,
    pub poi: PoiColumn,
    pub poi_version_changed: bool,
}

/// [`RegionColumn::parts`] 的只读视图。
pub struct RegionColumnView<'a> {
    pub column: &'a ChunkColumn,
    pub ticks: Option<&'a ChunkTicks>,
    pub block_entities: &'a ChunkBlockEntities,
    pub redstone: &'a ChunkRedstone,
    pub containers: &'a BTreeMap<BlockPos, PackedContainer>,
    pub block_items: &'a BTreeMap<BlockPos, ComponentPatch>,
    pub command_blocks: &'a BTreeMap<BlockPos, CommandBlockData>,
    pub books: &'a BTreeMap<BlockPos, Book>,
    pub entities: &'a ChunkEntities,
    pub poi: &'a PoiColumn,
    pub poi_version_changed: bool,
}

/// 下界、末地的全空气模板（下标是 `DimId::index() - 1`）。
static EMPTY_TEMPLATES: [OnceLock<ChunkColumn>; 2] = [OnceLock::new(), OnceLock::new()];
/// 下界、末地的测试用超平坦模板（下标是 `DimId::index() - 1`）。
static FLAT_TEMPLATES: [OnceLock<ChunkColumn>; 2] = [OnceLock::new(), OnceLock::new()];

/// 判断「原样」用的生成器输出盒子。全局缓存一份，构造时算一次模板光照。
static TEMPLATE_COLUMN: OnceLock<ChunkColumn> = OnceLock::new();

fn template_column() -> &'static ChunkColumn {
    TEMPLATE_COLUMN.get_or_init(ChunkColumn::from_template)
}

/// 模板「原样」比较用的内容，只读一次。调试构建复核每个原样盒子时用（关服收回几百个
/// 盒子，每次重读模板会把调试构建的关服拖慢一倍）。
///
/// The template's contents for the pristine comparison, read once. Used by
/// the debug-build cross-check of every pristine box (shutdown reclaims
/// hundreds of boxes, and re-reading the template each time doubled a debug
/// build's shutdown).
static TEMPLATE_PARTS: OnceLock<mc_bamboo_world::column::PristineParts> = OnceLock::new();

fn template_parts() -> &'static mc_bamboo_world::column::PristineParts {
    TEMPLATE_PARTS.get_or_init(|| template_column().pristine_parts())
}

impl ChunkBundle for Box<RegionColumn> {
    fn is_pristine(&self) -> bool {
        let started = std::time::Instant::now();
        let result = (**self).is_pristine();
        let elapsed = started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        PRISTINE_NANOS.fetch_add(elapsed, std::sync::atomic::Ordering::Relaxed);
        result
    }
}

/// `RegionColumn` 实现 `EncodeParts`，供卸载存盘走和只读快照同一条编码路径
/// （补 11）。字段都在这个模块里，所以实现放在这里而不是 `chunk_content`。
/// `RegionColumn` implements `EncodeParts` so unload saves share the same
/// encoder as the read-only snapshot (item 11). The impl lives here because
/// the fields are private to this module.
impl super::chunk_content::EncodeParts for RegionColumn {
    fn chunk_column(&self) -> &ChunkColumn {
        &self.column
    }

    fn ticks(&self) -> Option<&ChunkTicks> {
        self.ticks.as_ref()
    }

    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        let live = self
            .block_entities
            .entities()
            .iter()
            .find(|live| live.pos() == pos)?;
        Some(write_block_entity_additional(live.as_ref()).map_err(|e| e.0))
    }

    fn redstone(&self) -> &ChunkRedstone {
        &self.redstone
    }

    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        self.containers.get(&pos).map(|packed| packed.entry())
    }

    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch> {
        self.block_items.get(&pos)
    }

    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData> {
        self.command_blocks.get(&pos)
    }

    fn book(&self, pos: BlockPos) -> Option<&Book> {
        self.books.get(&pos)
    }

    fn entities(&self) -> &ChunkEntities {
        &self.entities
    }

    fn poi(&self) -> Option<&mc_bamboo_world::poi::PoiColumn> {
        Some(&self.poi)
    }
}

/// 取走并清零 `is_pristine` 累计的纳秒，给世界线程的剖析器用。
pub(crate) fn take_pristine_cost() -> u64 {
    PRISTINE_NANOS.swap(0, std::sync::atomic::Ordering::Relaxed)
}

impl ChunkBundle for RegionColumn {
    /// 盒子还能不能丢掉、下次用模板重新生成。
    ///
    /// 下层盒子按「从生成器出来之后有没有被写过」判断（放进 `ChunkStore` 时
    /// 记下版本号，取出来时看版本号变没变），方块和光照的任何一次写都会换版本号：
    /// 邻居的光照进来、补建数据层、方块改了又改回去，都算写过。
    /// 上层这一层的内容本来就都是些空表，直接问空不空。
    ///
    /// 盘上已经有全部内容的盒子也一样能丢，下次从盘上读。
    /// So can a box whose content is all on disk; it is read back next time.
    fn is_pristine(&self) -> bool {
        if self.on_disk && !self.entities_changed {
            return true;
        }
        let upper_empty = self.ticks.is_none()
            && self.block_entities.is_empty()
            && self.redstone.is_empty()
            && self.containers.is_empty()
            && self.block_items.is_empty()
            && self.command_blocks.is_empty()
            && self.books.is_empty()
            && self.entities.is_empty()
            && self.poi.is_empty()
            && !self.poi_version_changed
            && !self.entities_changed;
        let result = upper_empty && self.column.untouched();
        // 调试构建里用逐项比较复核：哪条写路径没换版本号，测试会立刻炸出来。
        debug_assert!(
            !result || self.column.matches_pristine(template_parts()),
            "版本号说是原样，逐项比较却不认为原样：有写路径没换版本号"
        );
        result
    }
}

// 区块束要被 move 到别的线程（设计稿 4.4）。
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<RegionColumn>();
    assert_send::<Box<RegionColumn>>();
    assert_send::<NotReady>();
};

impl RegionColumn {
    /// 维度 `facts` 的全空气区块束（主世界以外的维度里半成品的起点），上层的盒子都是空的。
    ///
    /// An all-air column of dimension `facts` (where half-built boxes start
    /// outside the overworld), with every upper box empty.
    pub(crate) fn empty_for(facts: &mc_bamboo_data::dimension::DimensionFacts) -> Self {
        Self::layered_template(facts.dim, &[], &EMPTY_TEMPLATES)
    }

    /// 维度 `dim` 的超平坦模板：维度最底下四层是主世界超平坦那四层（基岩、两层泥土、草方块），
    /// 上面全是空气。只有内部测试钩子（`HostSetup::template_other_dimensions`）让下界、末地的
    /// 宿主交付它；主世界的就是 [`Self::from_template`]。
    ///
    /// The superflat template of dimension `dim`: the overworld superflat's
    /// four layers (bedrock, two dirt, grass) at the bottom of the dimension,
    /// air above. Only the internal test hook
    /// (`HostSetup::template_other_dimensions`) has nether / end hosts deliver
    /// it; the overworld's is [`Self::from_template`].
    pub(crate) fn flat_template_in(dim: mc_bamboo_core::DimId) -> Self {
        if dim == mc_bamboo_core::DimId::Overworld {
            return Self::from_template();
        }
        Self::layered_template(
            dim,
            &[
                mc_bamboo_data::blocks::BEDROCK,
                mc_bamboo_data::blocks::DIRT,
                mc_bamboo_data::blocks::DIRT,
                mc_bamboo_data::blocks::GRASS_BLOCK,
            ],
            &FLAT_TEMPLATES,
        )
    }

    /// 下界或末地的一个模板：最底下几层铺 `layers`，上面全是空气，平原群系。每个维度只组装一次，
    /// 之后克隆缓存的那份。
    ///
    /// A nether or end template: `layers` at the bottom, air above, plains.
    /// Assembled once per dimension and cloned afterwards.
    fn layered_template(
        dim: mc_bamboo_core::DimId,
        layers: &[u32],
        cache: &'static [OnceLock<ChunkColumn>; 2],
    ) -> Self {
        debug_assert_ne!(dim, mc_bamboo_core::DimId::Overworld, "主世界用超平坦模板");
        let column = cache[dim.index().saturating_sub(1).min(1)].get_or_init(|| {
            use mc_bamboo_data::state_cell;
            let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
            let height = mc_bamboo_world::LevelHeight::of(facts);
            let mut blocks =
                vec![vec![state_cell(mc_bamboo_data::blocks::AIR); 256]; height.height() as usize];
            for (layer, &state) in blocks.iter_mut().zip(layers) {
                layer.fill(state_cell(state));
            }
            let chunk = crate::worldgen::GeneratedChunk {
                dimension: dim,
                blocks,
                biomes: vec![
                    vec![mc_bamboo_data::registries::biome::PLAINS as u32; 64];
                    height.section_count()
                ],
                heightmaps: Default::default(),
                post_processing: Vec::new(),
                block_entities: Vec::new(),
                entities: Vec::new(),
                entity_tags: Vec::new(),
                ticks: Vec::new(),
            };
            let column = crate::worldgen::build_region_column(&chunk).expect("模板总能组装");
            (*column.column).clone()
        });
        Self {
            column: Box::new(column.clone()),
            ..Self::from_template()
        }
    }

    /// 从生成器模板造一个空的区块束：上层的所有盒子都是空的。
    /// 已加载模式用它加载一个从没来过的位置。
    pub(crate) fn from_template() -> Self {
        Self::from_terrain(Box::new(ChunkColumn::from_template()))
    }

    /// 没有上层内容的生成期区块。 / A generation column with no upper-layer content.
    pub(crate) fn from_terrain(column: Box<ChunkColumn>) -> Self {
        Self {
            column,
            ticks: None,
            block_entities: ChunkBlockEntities::default(),
            redstone: ChunkRedstone::default(),
            containers: BTreeMap::new(),
            block_items: BTreeMap::new(),
            command_blocks: BTreeMap::new(),
            books: BTreeMap::new(),
            entities: ChunkEntities::default(),
            poi: PoiColumn::default(),
            poi_version_changed: false,
            legacy_block_states: false,
            entities_changed: false,
            content: None,
            on_disk: false,
            pending_reads: None,
            preencoded_body: None,
        }
    }

    /// 从部件造一个区块束。存档解码和 Director 的加载流水线用；字段仍保持私有。
    pub fn from_parts(parts: RegionColumnParts) -> Box<Self> {
        Box::new(Self {
            column: parts.column,
            ticks: parts.ticks,
            block_entities: parts.block_entities,
            redstone: parts.redstone,
            containers: parts.containers,
            block_items: parts.block_items,
            command_blocks: parts.command_blocks,
            books: parts.books,
            entities: parts.entities,
            poi: parts.poi,
            poi_version_changed: parts.poi_version_changed,
            legacy_block_states: false,
            entities_changed: false,
            content: None,
            on_disk: false,
            pending_reads: None,
            preencoded_body: None,
        })
    }

    /// 在计算池里预先编码网络区块包体，供交付时直接装进岛的 `chunk_cache`。
    ///
    /// Pre-encode the network chunk body on the compute pool so delivery can
    /// install it straight into the island's `chunk_cache`.
    pub(crate) fn preencode_body(&mut self) {
        self.preencoded_body =
            Some(crate::chunk_encoding::encode_chunk_column(&self.column).into_boxed_slice());
    }

    /// 这一柱的方块、光照和挂在方块旁的读盘状态。
    pub fn chunk_column(&self) -> &ChunkColumn {
        &self.column
    }

    /// 从另一个盒子搬上层内容（方块实体、计划刻、红石、四张表和实体），
    /// 方块 / 光照仍用当前盒子。读盘的非 full 区块续跑时，阶段纯函数会
    /// 用新生成的盒子替换方块层，这里把盘上带回来的上层内容装回去：
    /// 官方 `ChunkStep.apply` 始终把同一个 ChunkAccess 往后传，不会丢掉
    /// pendingBlockEntities / pendingTicks / 上层表。
    ///
    /// Move upper-layer content from another box while keeping this box's
    /// blocks/light. A non-full disk chunk keeps its pending entities/ticks
    /// across the resumed stages, just like vanilla's shared ChunkAccess.
    ///
    /// 盘上的区块还没跑到 `features` 时没有方块实体，续跑的 `features` 刚放下的
    /// （箱子的战利品表、刷怪笼）留在当前盒子里；盘上有方块实体内容时整组用盘上的。
    /// A disk chunk saved before `features` has no block entities, so the ones
    /// the resumed `features` just placed stay; when the disk has any, the disk's
    /// whole group is used.
    ///
    /// 计划刻两边都要：盘上的在前，续跑的 `features` 刚排下的接在后面，每格每种留先到的
    /// 一条（官方续跑时往同一个 `ProtoChunkTicks` 里追加）。
    /// Ticks are kept from both: the disk's first, then those the resumed `features` just
    /// scheduled, one per position and kind (vanilla appends to the same `ProtoChunkTicks`).
    pub fn adopt_upper_content(&mut self, source: RegionColumn) {
        self.ticks = match (source.ticks, self.ticks.take()) {
            (Some(mut disk), Some(generated)) => {
                disk.append(generated);
                Some(disk)
            }
            (disk, generated) => disk.or(generated),
        };
        let source_has_block_entities = !source.block_entities.entities().is_empty()
            || !source.containers.is_empty()
            || !source.block_items.is_empty()
            || !source.command_blocks.is_empty()
            || !source.books.is_empty()
            || source
                .column
                .chunk()
                .preserved_block_entities()
                .next()
                .is_some();
        if source_has_block_entities {
            self.block_entities = source.block_entities;
            self.redstone = source.redstone;
            self.containers = source.containers;
            self.block_items = source.block_items;
            self.command_blocks = source.command_blocks;
            self.books = source.books;
        }
        self.entities = source.entities;
        self.pending_reads = source.pending_reads;
        // POI 是盘上的第三份数据；和 pendingBlockEntities 一样，续跑阶段换方块层时
        // 必须原样带回，否则读盘后村庄判定会丢掉所有已登记的 POI。
        self.poi = source.poi;
        self.poi_version_changed = source.poi_version_changed;
        self.legacy_block_states = source.legacy_block_states;
        self.entities_changed = source.entities_changed;
        self.content = None;
        self.on_disk = false;
    }

    /// 方块和上层内容现在是哪一份。 / The id of the blocks and upper content.
    pub(crate) fn content(&self) -> Option<ContentId> {
        self.content
    }

    /// 刚从盘上读出来，盘上就是这一份。旧写法、别的版本的 POI 要改写的不算。
    /// Just read from the disk, which holds exactly this. Not so for old block keys or POI of
    /// another version, which are due to be rewritten.
    pub(crate) fn mark_read_from_disk(&mut self) {
        if !self.legacy_block_states && !self.poi_version_changed {
            self.content = Some(ContentId::ON_DISK);
            self.on_disk = true;
        }
    }

    /// 核实过方块和上层内容盘上已经有了；`all` 是实体也不用写。
    /// The blocks and upper content were found to be on disk; `all` when entities need no write
    /// either.
    pub(crate) fn mark_on_disk(&mut self, all: bool) {
        self.content = Some(ContentId::ON_DISK);
        self.on_disk = all;
    }

    /// 实体那一份要不要写：官方有实体就写，空的只在上次不空时写一次（`EntityStorage.emptyChunks`）。
    /// Whether the entity file must be written: vanilla always writes entities, and an empty
    /// list only once after a non-empty one (`EntityStorage.emptyChunks`).
    pub(crate) fn owes_entities(&self) -> bool {
        self.entities_changed || !self.entities.is_empty()
    }

    /// 方块坏了、重新生成的区块接回 `entities/` 里完好的实体（官方两份分开读，方块坏了实体还在）。
    ///
    /// A chunk regenerated because its blocks were damaged takes back the intact entities of
    /// `entities/`; vanilla reads the two separately, so they outlive the blocks.
    pub(crate) fn adopt_saved_entities(&mut self, source: RegionColumn) {
        self.entities.adopt_saved(source.entities);
        self.pending_reads = source.pending_reads;
    }

    /// 生成期刷怪的结果放进这个盒子（官方 `ProtoChunk.addEntity`）。和读盘的行一样，
    /// 放进岛时重新取号、取种子；已有的实体和保留条目原样保留。
    ///
    /// Add world-generation spawns to this box (vanilla `ProtoChunk.addEntity`). Like
    /// rows read from disk, they take fresh ids and seeds when the box joins an island;
    /// existing entities and preserved entries stay.
    pub fn add_generated_entities(&mut self, rows: Vec<EntityRow>) {
        self.entities.append_generated(rows);
    }

    /// 保存解码期记录的实体行号。
    /// Keep the affected row indices collected during decoding.
    pub(super) fn mark_entity_reads(
        &mut self,
        text: Vec<usize>,
        anger: Vec<usize>,
        lookup: bool,
        owners: Vec<usize>,
    ) {
        if !text.is_empty() || !anger.is_empty() || !owners.is_empty() {
            self.pending_reads = Some(Box::new(PendingEntityReads {
                needs_world: !text.is_empty() || lookup || !owners.is_empty(),
                owners,
                text,
                anger,
                waiting: false,
            }));
        }
    }

    /// 本柱的文字或仇恨目标是否需要借整个世界。
    /// Whether the column still needs world context.
    pub(crate) fn has_pending_reads(&self) -> bool {
        self.pending_reads
            .as_ref()
            .is_some_and(|read| read.needs_world)
    }

    /// 收回尚未交付的柱时放弃这一代的借岛请求。
    /// Release the borrow request for a reclaimed delivery.
    pub(crate) fn cancel_read_borrow(&mut self) {
        if let Some(pending) = &mut self.pending_reads {
            pending.waiting = false;
        }
    }

    /// 同一次等待只向主控排一个请求。
    /// Request a master rendezvous once per wait.
    pub(crate) fn request_read_borrow(&mut self) -> bool {
        self.pending_reads
            .as_mut()
            .is_some_and(|pending| !std::mem::replace(&mut pending.waiting, true))
    }

    /// 在实体第一次入表之前，用本柱方块和借来的世界展开文字。
    /// Resolve against local column blocks and the borrowed world before publishing any rows.
    pub(crate) fn resolve_entity_reads(
        &mut self,
        world: &impl crate::command::command_world::Dims,
        pos: ChunkPos,
    ) {
        let Some(pending) = self.pending_reads.take() else {
            return;
        };
        let mut entities = std::mem::take(&mut self.entities);
        for index in pending.owners {
            use mc_bamboo_blocks::entity::{KindPublic, KindState};
            let row = &mut entities.rows_mut()[index];
            if let (KindState::Mob(mob), KindPublic::Mob(public)) =
                (&mut row.state.kind, &mut row.public.kind)
            {
                super::chunk_content::resolve_legacy_owner(mob, world.here().online_mode, |name| {
                    world.shares().find_map(|region| {
                        region
                            .players
                            .values()
                            .find(|p| p.name.eq_ignore_ascii_case(name))
                            .map(|p| p.uuid)
                    })
                });
                public.refresh_from(mob, row.state.in_water, &row.public.passengers);
            }
        }
        for index in pending.anger {
            prepare_loaded_anger(world, &mut entities.rows_mut()[index]);
        }
        for index in pending.text {
            let row = &mut entities.rows_mut()[index];
            crate::command::text::display::resolve(
                world,
                row,
                Tag::String(String::new()),
                world.here_dim(),
                |block| {
                    if block.chunk() != pos {
                        return super::block_entity_cell::read(world.here(), block).ok();
                    }
                    let chunk = self.column.chunk();
                    if !chunk.height().contains(block.y) {
                        return None;
                    }
                    let state = chunk.block(
                        block.x.rem_euclid(16) as usize,
                        block.y,
                        block.z.rem_euclid(16) as usize,
                    );
                    let name = mc_bamboo_blocks::BlockState(state)
                        .block()
                        .block_entity_type
                        .and_then(mc_bamboo_data::registries::block_entity_type::name_of)?;
                    super::block_entity_cell::read_parts(self, block, name).ok()
                },
            );
        }
        self.entities = entities;
        self.entities_changed = true;
    }

    pub(crate) fn unload_entities(&mut self) {
        self.entities.release_on_unload();
    }

    /// 盒子里的实体。
    ///
    /// The box's entities.
    pub(crate) fn entities(&self) -> &ChunkEntities {
        &self.entities
    }

    /// 存档编码用的只读部件视图。
    pub fn parts(&self) -> RegionColumnView<'_> {
        RegionColumnView {
            column: &self.column,
            ticks: self.ticks.as_ref(),
            block_entities: &self.block_entities,
            redstone: &self.redstone,
            containers: &self.containers,
            block_items: &self.block_items,
            command_blocks: &self.command_blocks,
            books: &self.books,
            entities: &self.entities,
            poi: &self.poi,
            poi_version_changed: self.poi_version_changed,
        }
    }

    /// 盘上的 POI `DataVersion` 变了：交付时按 `PackedChunk.versionChanged` 标脏。
    pub fn set_poi_version_changed(&mut self, changed: bool) {
        self.poi_version_changed = changed;
    }

    /// `Region` 放进区块时读这个标志，按区块标脏。
    pub fn poi_version_changed(&self) -> bool {
        self.poi_version_changed
    }

    /// 读盘时调色板是旧写法：交付时标脏，下次存盘重写。
    ///
    /// The disk palette used the old keys: mark dirty on delivery so the next save rewrites it.
    pub fn set_legacy_block_states(&mut self, legacy: bool) {
        self.legacy_block_states = legacy;
    }

    /// 读盘解码把这一列的 POI 段装进盒子（同 `adopt_upper_content` 的路径）。
    pub fn set_poi(&mut self, poi: PoiColumn) {
        self.poi = poi;
    }

    /// 这一列的 POI 段（只读）。
    pub fn poi(&self) -> &PoiColumn {
        &self.poi
    }

    /// 把生成期算好的天空光 / 方块光装进这一柱，并标记 `isLightOn=true`。
    ///
    /// 方块、高度图、告示牌等都不动，只用 [`ChunkColumn::set_light_layers`] 换掉两层
    /// 光照；光照柱按和读盘解码相同的规则建，`None` 段按官方规则处理。生成列总是
    /// 合法的，正常不会失败；万一失败就保持原样。
    ///
    /// Install generation-time sky/block light into this column and set
    /// `isLightOn=true`. Blocks, heightmaps, signs, etc. stay as they are; only
    /// the two light layers are replaced through `ChunkColumn::set_light_layers`,
    /// which builds the light columns by the same rules as disk decode.
    /// Generated columns are always valid; on failure the column is unchanged.
    pub fn set_generated_light(&mut self, light: GeneratedLight) {
        if self
            .column
            .set_light_layers([light.sky, light.block], true)
            .is_ok()
        {
            self.preencoded_body = None;
        }
    }

    /// 更新这一柱的读盘元数据（例如生成阶段推进后的 `Status`）。
    ///
    /// Update the column's archive metadata (e.g. the generation `Status`).
    pub fn set_archive(&mut self, archive: mc_bamboo_world::chunk::ChunkArchiveMeta) {
        self.column.chunk_mut().set_archive(archive);
    }

    /// 只改这一柱存档里的生成阶段，见 `Chunk::set_persisted_status`。
    ///
    /// Set only the column's persisted generation stage, see
    /// `Chunk::set_persisted_status`.
    pub(crate) fn set_persisted_status(&mut self, status: mc_bamboo_world::ticket::ChunkStatus) {
        self.column.chunk_mut().set_persisted_status(status);
    }

    /// 组装时把生成期算好的 `structures` 顶层标签装进这一柱，下一次写盘原样带回。
    ///
    /// Install the generated `structures` tag at assembly; the next save writes it
    /// back verbatim.
    pub(crate) fn set_structures(&mut self, tag: mc_bamboo_nbt::Tag) {
        let mut archive = self.column.chunk().archive().clone();
        archive.structures = Some(tag);
        self.column.chunk_mut().set_archive(archive);
    }

    /// 这个区块里的方块和光照，给测试和以后组装区块包用。
    #[cfg(test)]
    pub(crate) fn column(&self) -> &ChunkColumn {
        &self.column
    }

    /// 测试用：改盒子里的读盘元数据（例如模拟半成品区块的 `Status`）。
    #[cfg(test)]
    pub(crate) fn column_mut(&mut self) -> &mut ChunkColumn {
        &mut self.column
    }

    /// 有没有排着计划刻，给测试用。
    #[cfg(test)]
    pub(crate) fn has_ticks(&self) -> bool {
        self.ticks.is_some()
    }

    /// 盒子里按方块位置索引的几张表，给测试用。
    #[cfg(test)]
    pub(crate) fn containers(&self) -> &BTreeMap<BlockPos, PackedContainer> {
        &self.containers
    }

    /// 盒子里这一格的容器条目，给测试用。
    #[cfg(test)]
    pub(crate) fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        self.containers.get(&pos).map(|packed| &packed.entry)
    }

    #[cfg(test)]
    pub(crate) fn block_items(&self) -> &BTreeMap<BlockPos, ComponentPatch> {
        &self.block_items
    }

    #[cfg(test)]
    pub(crate) fn command_blocks(&self) -> &BTreeMap<BlockPos, CommandBlockData> {
        &self.command_blocks
    }

    #[cfg(test)]
    pub(crate) fn books(&self) -> &BTreeMap<BlockPos, Book> {
        &self.books
    }
}

/// 红石火把的开关记录带世界时间，取放时按 `BlockTicks::now()` 换算相对年龄。
/// 等模拟时间和世界时间分开（设计稿 6.3）时这里要改成区块自己的时间。
impl Region {
    /// 现在能不能搬区块束：在 tick 边界、光照已经全部算完、各张表都不在 tick 中途。
    ///
    /// 只是只读地问一声，不会偷偷把光照跑完。一次要搬几张表的调用方可以先问，
    /// 好让任何一个前提不满足时整批都不动。
    #[allow(dead_code)] // 区块平面接上之前没有调用方
    pub(crate) fn ready_to_move_columns(&self) -> bool {
        self.chunks.ready_to_move_columns()
            && self.block_ticks.ready_to_move_chunks()
            && self.block_entities.ready_to_move_chunks()
            && self.entities.ready_to_move_chunks()
    }

    /// 能不能做岛的整批拆合：和 [`Self::ready_to_move_columns`] 一样要各表都不在 tick
    /// 中途，但光照只要求没有算到一半的轮次——排着还没开始算的光照任务跟着区块走
    /// （计划 4.5「光照」）。
    ///
    /// Whether an island split or merge may happen: every table outside a
    /// tick like [`Self::ready_to_move_columns`], but light only needs no
    /// round running; light tasks queued but not started travel with their
    /// chunks (plan 4.5).
    pub(crate) fn ready_to_split_island(&self) -> bool {
        self.chunks.ready_to_split()
            && self.block_ticks.ready_to_move_chunks()
            && self.block_entities.ready_to_move_chunks()
            && self.entities.ready_to_move_chunks()
    }

    /// 一次取出一批区块。任何一个前提不满足时整批都不动。
    ///
    /// 四张按方块位置索引的表（`containers`、`block_items`、`command_blocks`、讲台上的书）
    /// 仍按整张 `BTreeMap` 存，这里按 `BlockPos` 的 x 带（`Ord` 以 x 为第一关键字）
    /// 用 `range` 把扫描限制在要搬的区块那 16 格宽的 x 带里，再按区块坐标过滤；
    /// **表本身和遍历顺序都不变**，所以发包顺序不变。扫描开销和 x 带里的条目数成正比，
    /// 和 [`mc_bamboo_blocks::BlockTicks::take_chunks`] 一样要求调用方把一次要搬的区块
    /// 攒成一批，每刻最多调一次。
    ///
    /// 取出后这些坐标在 `ChunkStore` 里读成模板；`block_ticks` / `block_entities` / `redstone`
    /// 里属于它们的条目、区块包缓存和还没发出去的光照/方块变化一并丢掉。别的区块不受影响。
    /// 发区块包、`forget_level_chunk` 和重算视图都是调用方的事，这里不通知客户端。
    ///
    /// 计划刻按相对延迟装盒，容器条目的 `recheck_at` 按相对剩余刻数装盒，
    /// 所以放进一个模拟时间不同的 region 也能保持剩余寿命。
    /// 只在 tick 边界调用：红石记忆里「这次右键要放上的书」是一次交互内部的瞬时量，
    /// 边界上一定是 `None`，它不跟着区块走。
    #[allow(dead_code)] // 区块平面接上之前没有调用方
    pub(crate) fn take_columns(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
    ) -> Result<BTreeMap<ChunkPos, Box<RegionColumn>>, NotReady> {
        self.pack_columns(chunks, false)
    }

    fn pack_columns(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        unload: bool,
    ) -> Result<BTreeMap<ChunkPos, Box<RegionColumn>>, NotReady> {
        if !self.ready_to_move_columns() {
            return Err(NotReady);
        }
        if chunks.is_empty() {
            return Ok(BTreeMap::new());
        }

        // 前提全部检查完，从这里开始每一步都不会失败。
        if unload {
            crate::entity_tracking::hide_chunks(self, chunks);
        }
        let now = self.block_ticks.now();
        self.profiler.start_sub(SubPhase::ReclaimStorage);
        let storage_scope = scope("reclaim.storage");
        let mut parts: BTreeMap<ChunkPos, Parts> = chunks
            .iter()
            .map(|&pos| {
                // 各表还没搬空、版本号还没换新，先问现在是哪一份内容。
                // Ask for the content id before the tables are emptied and the revision moves.
                let content = self.unload_content(pos);
                let column = self
                    .chunks
                    .take_column(pos)
                    .unwrap_or_else(|_| unreachable!("前提已经检查过"));
                (
                    pos,
                    Parts {
                        column: Some(column),
                        content: Some(content),
                        ..Parts::default()
                    },
                )
            })
            .collect();
        drop(storage_scope);
        self.profiler.end_sub();

        // 四张按位置的表：按 x 带扫，抽出的条目按区块分给各自的盒子。
        self.profiler.start_sub(SubPhase::ReclaimTables);
        let tables_scope = scope("reclaim.position_tables");
        for (pos, mut entry) in self.containers.take_chunks(chunks) {
            let recheck_in = entry.recheck_at.take().map(|at| self.tick.remaining(at));
            let packed = PackedContainer { recheck_in, entry };
            parts
                .get_mut(&pos.chunk())
                .unwrap()
                .containers
                .insert(pos, packed);
        }
        take_positions(&mut self.block_items, chunks, |pos, patch| {
            parts
                .get_mut(&pos.chunk())
                .unwrap()
                .block_items
                .insert(pos, patch);
        });
        take_positions(&mut self.command_blocks, chunks, |pos, data| {
            parts
                .get_mut(&pos.chunk())
                .unwrap()
                .command_blocks
                .insert(pos, data);
        });
        take_positions(&mut self.lecterns.books, chunks, |pos, book| {
            parts.get_mut(&pos.chunk()).unwrap().books.insert(pos, book);
        });
        drop(tables_scope);

        self.profiler.end_sub();

        // 计划刻、方块实体和红石记忆各自用下层的按区块接口。各张表互不依赖，
        // 分几次按坐标有序地走同样的位置集合，测量时才能把各表的耗时分开。
        self.profiler.start_sub(SubPhase::ReclaimTicks);
        let ticks_scope = scope("reclaim.block_ticks");
        let mut tick_boxes = self
            .block_ticks
            .take_chunks(chunks)
            .unwrap_or_else(|_| unreachable!("前提已经检查过"));
        for (&pos, part) in &mut parts {
            part.ticks = tick_boxes.remove(&pos);
        }
        drop(ticks_scope);
        self.profiler.end_sub();
        self.profiler.start_sub(SubPhase::ReclaimBlockEntities);
        let block_entities_scope = scope("reclaim.block_entities");
        for (&pos, part) in &mut parts {
            part.block_entities = Some(
                self.block_entities
                    .take_chunk(pos)
                    .unwrap_or_else(|_| unreachable!("前提已经检查过")),
            );
        }
        // 官方卸载时整个 `LevelChunk` 连同区段监听表一起丢掉；这些区块的行一并删掉，
        // 交付回来时再按方块实体重新登记。
        // Vanilla drops the whole `LevelChunk` with its section listener
        // registries on unload; drop these chunks' rows too, and re-register from
        // the block entities when the boxes come back.
        self.game_event_listeners.remove_chunks(chunks);
        drop(block_entities_scope);
        self.profiler.end_sub();
        self.profiler.start_sub(SubPhase::ReclaimTables);
        let redstone_scope = scope("reclaim.redstone");
        for (&pos, part) in &mut parts {
            part.redstone = Some(self.redstone.take_chunk(pos, now));
        }
        drop(redstone_scope);
        self.profiler.end_sub();
        self.profiler.start_sub(SubPhase::ReclaimEntities);
        let entities_scope = scope("reclaim.entities");
        for (&pos, part) in &mut parts {
            part.entities = Some(
                self.entities
                    .take_chunk(pos)
                    .unwrap_or_else(|_| unreachable!("前提已经检查过")),
            );
        }
        drop(entities_scope);
        self.profiler.end_sub();

        // POI 段和方块同批搬；取走之后这些列的段不再属于本岛。整批离开的村庄源段
        // 只刷新一次距离表。
        self.profiler.start_sub(SubPhase::ReclaimTables);
        let poi_scope = scope("reclaim.poi");
        let taken = self.poi.take_columns(parts.keys().copied());
        for ((&pos, part), (taken_pos, poi)) in parts.iter_mut().zip(taken) {
            debug_assert_eq!(pos, taken_pos, "POI 列按同一顺序取出");
            part.poi = poi;
            part.poi_version_changed = false;
        }
        drop(poi_scope);
        self.profiler.end_sub();

        // 丢掉属于这些区块的、还没发出去的变化和区块包的缓存。
        self.profiler.start_sub(SubPhase::ReclaimTables);
        let caches_scope = scope("reclaim.caches");
        for &pos in chunks {
            self.light_changes.remove(&pos);
        }
        self.block_changes
            .changed
            .retain(|pos| !chunks.contains(&pos.chunk()));
        self.chunk_cache.forget(chunks);
        drop(caches_scope);
        self.profiler.end_sub();

        let _scope = scope("reclaim.finish_boxes");
        Ok(parts
            .into_iter()
            .map(|(pos, part)| {
                let content = part.content;
                let mut column = part.finish();
                column.content = content;
                // 空的只在上次存下的不空时才欠一次：来过又走了的不算。
                // An empty list is owed only if the last one saved held something, not when
                // entities merely passed through.
                let emptied = self.dirty.entity_file_holds_any(pos);
                let marked = self.dirty.forget_unloaded(pos);
                let owed = if column.entities.is_empty() {
                    emptied
                } else {
                    marked
                };
                column.entities_changed =
                    owed && !self.dirty.misses(super::content_id::miss::ENTITIES);
                (pos, column)
            })
            .collect())
    }

    /// 放入一个区块束。失败时把盒子原样还回来，region 一点没变。
    ///
    /// 前提和 [`Self::take_columns`] 一样；调用方保证目标位置原本没有这个区块的内容
    /// （先 [`Self::take_columns`]，或者这是个新 region）。
    /// 计划刻按这张表自己的 `now` 从相对延迟算回绝对时刻，容器条目的 `recheck_at`
    /// 按 region 自己的 `tick` 算回绝对时刻，所以两边模拟时间不同也能对上。
    /// 放入不产生发给客户端的方块/光照变化，也不发区块包；区块包缓存里这个坐标的条目
    /// 一并丢掉，下层会用目标 store 自己的版本号重新编码。
    #[allow(dead_code)] // 区块平面接上之前没有调用方
    pub(crate) fn insert_column(
        &mut self,
        pos: ChunkPos,
        column: Box<RegionColumn>,
    ) -> Result<(), (NotReady, Box<RegionColumn>)> {
        if !self.ready_to_move_columns() {
            return Err((NotReady, column));
        }
        self.insert_column_unchecked(pos, column);
        Ok(())
    }

    /// 不检查前提地放入一个区块束，前提由调用方保证。
    fn insert_column_unchecked(&mut self, pos: ChunkPos, mut column: Box<RegionColumn>) {
        let text_scope = scope("deliver.text");
        column.resolve_entity_reads(self, pos);
        drop(text_scope);
        let now = self.block_ticks.now();
        let RegionColumn {
            column: world,
            ticks,
            block_entities,
            redstone,
            containers,
            block_items,
            command_blocks,
            books,
            entities,
            poi,
            poi_version_changed,
            legacy_block_states,
            entities_changed,
            content,
            on_disk: _,
            pending_reads: _,
            preencoded_body,
        } = *column;
        #[cfg(feature = "pipeline-bench")]
        let storage_measure =
            crate::pipeline_bench::enter(crate::pipeline_bench::Phase::DeliverStorage);
        self.profiler.start_sub(SubPhase::DeliverStorage);
        let store_scope = scope("deliver.store");
        let rebind_untouched = self
            .chunks
            .insert_column_with_rebind_check(pos, world)
            .unwrap_or_else(|_| unreachable!("前提已经检查过"));
        drop(store_scope);
        let poi_scope = scope("deliver.poi");
        self.poi.install_column(pos, poi);
        if poi_version_changed {
            self.poi.mark_dirty(pos);
        }
        // 旧写法的调色板读得出来但官方读不了：标脏，下次存盘换成 `{ id, properties }`。
        // Old palette keys read fine but not in vanilla: mark dirty so the next save
        // writes `{ id, properties }`.
        if legacy_block_states {
            self.dirty.mark(pos);
        }
        // 收回时还欠实体存盘、盒子又没写盘就回来了：照样欠着。
        // The box came back before its owed entity save was written: still owed.
        if entities_changed {
            self.dirty.mark_entities(pos);
        }
        // 邻居促使它补建了光照段时内容已经不是盘上那一份，不记。
        // If a neighbour made it allocate light sections it no longer matches the disk.
        if rebind_untouched && let Some(content) = content {
            self.dirty
                .set_content(pos, self.chunks.revision(pos), content);
        }
        // 还欠着的，盘上那份里可能有。 / While a save is owed, the file may still hold some.
        self.dirty
            .note_entity_file(pos, entities_changed || !entities.is_empty());
        drop(poi_scope);
        self.profiler.end_sub();

        #[cfg(feature = "pipeline-bench")]
        drop(storage_measure);
        self.profiler.start_sub(SubPhase::DeliverTables);
        let tables_scope = scope("deliver.position_tables");
        for (block_pos, mut packed) in containers {
            packed.entry.recheck_at = packed.recheck_in.map(|remaining| self.tick.plus(remaining));
            self.containers.insert(block_pos, packed.entry);
        }
        self.block_items.extend(block_items);
        self.command_blocks.extend(command_blocks);
        self.lecterns.books.extend(books);
        drop(tables_scope);
        let ticks_scope = scope("deliver.block_ticks");
        if let Some(ticks) = ticks {
            self.block_ticks.insert_chunk(ticks);
        }
        drop(ticks_scope);
        let block_entities_scope = scope("deliver.block_entities");
        // 官方区块进世界时 `registerAllBlockEntitiesAfterLevelLoad` 把方块实体里的监听者
        // 登进区段表（读盘的待建条目在 `promotePendingBlockEntity` 时登记）；只有幽匿感测体
        // 一族是监听者，别的方块实体只多一次判断。
        // Vanilla registers the listeners among a chunk's block entities when it
        // enters the level (`registerAllBlockEntitiesAfterLevelLoad`; pending disk
        // entries register on `promotePendingBlockEntity`). Only the sculk family
        // listens; any other block entity costs one check.
        for entity in block_entities.entities() {
            self.game_event_listeners.add_block_entity(&**entity);
        }
        self.block_entities.insert_chunk(block_entities);
        drop(block_entities_scope);
        let redstone_scope = scope("deliver.redstone");
        self.redstone.insert_chunk(redstone, now);
        // 装进各表不算改过。 / Filling the tables is no change.
        self.take_touched(pos);
        drop(redstone_scope);
        let entities_scope = scope("deliver.entities");
        // 读盘回来的袭击者按 `RaidId` 登记回自己的袭击（官方
        // `Raider.readAdditionalSaveData`）。
        // Raiders read from disk rejoin their raid by `RaidId` (vanilla
        // `Raider.readAdditionalSaveData`).
        let with_data = entities.arrives_with_data();
        for raider in self.entities.insert_chunk(entities) {
            crate::raid::rejoin_loaded_raider(self, raider);
        }
        if with_data {
            crate::plugin::entities::note_loaded(self, pos);
        }
        drop(entities_scope);

        let _scope = scope("deliver.caches");
        self.light_changes.remove(&pos);
        self.block_changes
            .changed
            .retain(|changed| changed.chunk() != pos);
        self.chunk_cache.remove_pos(pos);
        if rebind_untouched && let Some(body) = preencoded_body {
            debug_assert_eq!(
                &*body,
                &*crate::chunk_encoding::encode_chunk(&self.chunks, pos),
                "预编码区块包体与现场编码不一致"
            );
            let revision = self.chunks.revision(pos);
            let _ = self.chunk_cache.insert_body(pos, revision, body);
        }
        self.profiler.end_sub();
        crate::plugin::regions::chunk_arrived(self, pos);
    }

    /// Director 交付一个完整的区块束到 `pos`（已加载模式）。
    ///
    /// 把世界层和上层内容装进 region（按目标世界的方块重算段状态），
    /// 再把这个位置登记为已加载。交付末尾照官方
    /// `PoiManager.checkConsistencyWithBlocks` 校验每个无效段：按方块重建并保留票数。
    ///
    /// 交付只往各张表里**插入**，不需要「没有实体被借出去」这个取出才有的前提；
    /// [`Self::take_columns`] 仍用完整的 `ready_to_move_columns`。
    pub(crate) fn deliver_column(
        &mut self,
        pos: ChunkPos,
        column: Box<RegionColumn>,
    ) -> Result<(), (NotReady, Box<RegionColumn>)> {
        #[cfg(feature = "pipeline-bench")]
        let _measure = crate::pipeline_bench::enter(crate::pipeline_bench::Phase::Deliver);
        let ready = self.chunks.ready_to_move_columns()
            && self.block_ticks.ready_to_move_chunks()
            && self.block_entities.ready_to_move_chunks();
        if !ready {
            return Err((NotReady, column));
        }
        // 先登记已加载，再插盒子：`insert_column` 里的 `rebind_area`
        // 按「这一柱已经在了」把 3×3 段状态一次算对，`mark_loaded` 不再重算第二遍。
        let mark_scope = scope("deliver.mark_loaded");
        self.chunks.mark_loaded(pos);
        drop(mark_scope);
        self.insert_column_unchecked(pos, column);
        let _scope = scope("deliver.poi_check");
        let chunks = &self.chunks;
        self.poi.check_loaded_column(
            |y| chunks.section_may_have_poi(pos, y),
            |at| chunks.block(at),
            pos,
        );
        Ok(())
    }

    /// Director 收回一批区块（已加载模式）。返回盒子与各自的代数。
    pub(crate) fn reclaim_columns(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
    ) -> Result<BTreeMap<ChunkPos, Box<RegionColumn>>, NotReady> {
        let boxes = self.pack_columns(chunks, true)?;
        if !self.raids.raids.is_empty() {
            for row in boxes.values().flat_map(|column| column.entities().rows()) {
                crate::raid::remember_unloaded_raider(&mut self.raids, row);
            }
        }
        let editors_scope = scope("reclaim.editors");
        self.global.templates.editors.unload(self.dim, chunks);
        drop(editors_scope);
        self.profiler.start_sub(SubPhase::ReclaimStorage);
        let _scope = scope("reclaim.finish_unload");
        for &pos in chunks {
            let _ = self.chunks.finish_unload(pos);
        }
        self.profiler.end_sub();
        Ok(boxes)
    }

    /// 给一个仍加载的区块拍存档快照，**不卸载、不移动盒子、不改任何状态**（补 11）：
    /// 从借用的状态只读地组装 `BorrowedParts`，走和卸载存盘同一条
    /// `chunk_content::encode_parts` 编码路径，写出的 NBT 与卸载逐字节一致。
    /// 不会提前算完待算光照、不发任何包、不动光照/方块变化与区块包缓存。
    /// `None` 表示区块没加载、或表正忙（稍后重试）；区块是否原样由调用方的
    /// 脏判定（补 9）决定，这里不重复判断。
    ///
    /// Snapshot a still-loaded chunk read-only (item 11): build `BorrowedParts`
    /// from borrowed state and run the same `encode_parts` as an unload save,
    /// byte-identical NBT. No light settling, no packets, no cache mutation.
    pub(crate) fn encode_loaded_column(
        &self,
        pos: ChunkPos,
    ) -> Option<Result<PackedChunk, String>> {
        self.encode_loaded_columns(&[pos]).pop()?
    }

    /// 给一批仍加载的区块拍快照（见 [`Self::encode_loaded_column`]），结果和 `positions`
    /// 一一对应。一批里的计划刻只扫一遍队列。批很大时（`/save-all`、在线备份：世界停着
    /// 等它）这条线程只取上层部件，方块和光照的拷贝、编码分给几条临时线程，编出的字节和
    /// 逐个编一样。
    ///
    /// Snapshot a batch of still-loaded chunks (see
    /// [`Self::encode_loaded_column`]); results match `positions` one to one.
    /// The batch scans the tick queues once. For a large batch (`/save-all`, an
    /// online backup: the world stands still for it) this thread only gathers
    /// the upper parts; a few temporary threads copy the blocks and light and
    /// encode, with the same bytes as one by one.
    pub(crate) fn encode_loaded_columns(
        &self,
        positions: &[ChunkPos],
    ) -> Vec<Option<Result<PackedChunk, String>>> {
        /// 每条编码线程至少分到这么多区块才值得起。
        const CHUNKS_PER_THREAD: usize = 32;
        if positions.is_empty() {
            return Vec::new();
        }
        // 只读快照从「已发布」的光照层克隆，和卸载存盘用的是同一份；哪怕
        // 引擎里还有在算的轮次，字节也和卸载一致，不必推迟快照（复查「中 6」）。
        // Read-only snapshots clone the published light layers, the same bytes
        // an unload save writes, so pending work never changes the snapshot.
        let ticks = TickSnapshot::of_chunks(self, positions);
        let threads = (positions.len() / CHUNKS_PER_THREAD)
            .min(std::thread::available_parallelism().map_or(1, std::num::NonZero::get));
        if threads <= 1 {
            return positions
                .iter()
                .map(|&pos| {
                    let parts = BorrowedParts::build(self, pos, &ticks)?;
                    Some(crate::chunk_codec::encode_parts(pos, &parts))
                })
                .collect();
        }
        let mut results = Vec::new();
        results.resize_with(positions.len(), || None);
        let world = mc_bamboo_data::world_data::carry();
        let chunks = &self.chunks;
        let (jobs, queue) = std::sync::mpsc::sync_channel::<(usize, UpperParts)>(threads * 4);
        // 接收端只归编码线程：它们都崩了时发送会失败，不会一直等下去。
        // Only the encoding threads own the receiver, so sending fails instead of waiting
        // forever once they have all died.
        let queue = std::sync::Arc::new(std::sync::Mutex::new(queue));
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    let queue = std::sync::Arc::clone(&queue);
                    let world = &world;
                    scope.spawn(move || {
                        let _bound = world.bind();
                        let mut done = Vec::new();
                        loop {
                            let job = queue.lock().unwrap_or_else(|e| e.into_inner()).recv();
                            let Ok((index, upper)) = job else {
                                break done;
                            };
                            let pos = positions[index];
                            if let Some(parts) = upper.with_column(chunks, pos) {
                                done.push((index, crate::chunk_codec::encode_parts(pos, &parts)));
                            }
                        }
                    })
                })
                .collect();
            drop(queue);
            for (index, &pos) in positions.iter().enumerate() {
                if let Some(upper) = UpperParts::build(self, pos, &ticks)
                    && jobs.send((index, upper)).is_err()
                {
                    // 下面收线程时把它们的 panic 原样抛出去。
                    // Joining below raises their panic.
                    break;
                }
            }
            drop(jobs);
            for worker in workers {
                let done = worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                for (index, result) in done {
                    results[index] = Some(result);
                }
            }
        });
        results
    }

    /// 只给一个仍加载的区块的实体那一份拍快照（实体存盘轮），不碰方块、不改状态。
    /// 外层 `None` 表示区块没加载；内层 `None` 表示没有实体（删掉 `entities/` 那一格）。
    /// 字节和整柱快照里的实体那一份相同。
    ///
    /// Snapshot only the entity file of a still-loaded chunk (entity-save
    /// round), touching neither blocks nor state. The outer `None` means not
    /// loaded; the inner `None` means no entities (delete the `entities/`
    /// cell). Same bytes as the entity part of a whole-chunk snapshot.
    pub(crate) fn encode_loaded_entities(&self, pos: ChunkPos) -> Option<Option<Vec<u8>>> {
        if !self.chunks.is_loaded(pos) {
            return None;
        }
        let entities = self.entities.snapshot_chunk(pos)?;
        Some(crate::chunk_codec::encode_entities(pos, &entities))
    }
}

/// 把 `table` 里位置落在 `chunks` 里的条目移出来，逐个交给 `emit`（按区块升序、区块里按
/// 位置升序）。走表的按区块索引，不扫整张表，条目也不复制。
fn take_positions<T>(
    table: &mut crate::pos_map::PosMap<T>,
    chunks: &BTreeSet<ChunkPos>,
    mut emit: impl FnMut(BlockPos, T),
) {
    for (pos, value) in table.take_chunks(chunks) {
        emit(pos, value);
    }
}
