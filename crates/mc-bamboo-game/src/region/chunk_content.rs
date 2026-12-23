//! `RegionColumn` ⇄ 「区块 NBT + 实体 NBT」的组装，见 `docs/m3-storage.md` 5.4 / 5.5。
//!
//! 方块层写自己拥有的键（`mc-bamboo-blocks::archive`），这一层写自己四张表的键
//! （容器、`block_items`、命令方块、讲台），`mc-bamboo-storage::chunk_content` 把两边
//! 按位置合并并原样保留不认识的键。不读写世界目录，也不接进加载 / 卸载流程。
//! 输入都当成不可信数据：所有分支返回 [`Error`] 或把坏条目记进问题清单，不 panic。

use std::collections::BTreeMap;

use mc_bamboo_blocks::state::TRIGGERED;
use mc_bamboo_blocks::{
    BlockState, ChunkBlockEntities, ChunkRedstone, ChunkTicks,
    archive::{
        block_entity::{create_block_entity, items_tag},
        default_additional,
        entity::{read_entity_tree_with_data, write_entity_tree_with_data},
        redstone::{RedstoneFacts, read_redstone, write_redstone},
        ticks::{decode_chunk_ticks, encode_chunk_ticks},
    },
    entity::{ChunkEntities, EntityRow, EntityUid, FIRST_ENTITY_ID},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction};
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry,
        archive::{components, slots, text},
    },
    item::ItemStack,
};
use mc_bamboo_storage::{
    chunk_content::{
        BoundKeys, ChunkContentError, EntityFile, ModeledBlockEntity, merge_block_entities,
        merge_tick_lists,
    },
    chunk_nbt::{self, ChunkEncodeExtra, DecodedChunk as DecodedColumn, field},
};
use mc_bamboo_world::{column::ChunkColumn, ticket::ChunkStatus};

use super::column::{PackedContainer, RegionColumn, RegionColumnParts};
use crate::{
    command_block::{ArchiveCommandBlock, CommandBlockData},
    container::{ContainerEntry, ContainerKind},
    lectern::Book,
};

/// 组装失败的原因。
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 区块容器或计算任务本身出错。
    /// The chunk envelope or its decode job failed.
    #[error("{0}")]
    Decode(String),
    /// `folder` 里的那一份是别的版本存的。数据没坏，只是读不了，不能盖掉。
    ///
    /// The part in `folder` was saved by another version: intact but not readable, so it must
    /// not be overwritten.
    #[error("its {folder} data was saved by another Minecraft version (DataVersion {saved})")]
    OtherVersion { folder: &'static str, saved: i32 },
    #[error("chunk NBT: {0}")]
    Column(#[from] chunk_nbt::ChunkNbtError),
    #[error("blocks archive: {0}")]
    Blocks(String),
    #[error("chunk content: {0}")]
    Content(#[from] ChunkContentError),
}

/// 解码跳过的条目等，交给调用方记日志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub at: String,
    pub message: String,
}

/// 一个区块写出的两份 NBT。`entities` 为 `None` 表示没有实体，不写实体那一条。
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedChunk {
    pub chunk: Tag,
    pub entities: Option<Tag>,
}

/// 读回来的区块束和问题清单。`persisted_status` 是盘上 `Status` 对应的生成阶段，
/// 非 `full` 时 Director 要从这个阶段接着跑生成流水线（官方
/// `SerializableChunkData.read` + `ChunkStep.apply`）。
///
/// Decoded bundle, problems and the on-disk generation stage. A stage below
/// `full` tells the Director where to resume generation (vanilla
/// `SerializableChunkData.read` + `ChunkStep.apply`).
#[derive(Debug)]
pub struct DecodedChunk {
    pub column: Box<RegionColumn>,
    pub problems: Vec<Problem>,
    pub persisted_status: ChunkStatus,
    /// 实体那一份读不懂，当成了空的。 / The entity part made no sense and counts as empty.
    pub entities_unreadable: bool,
}

/// 旧档 `Owner`。长字符串直接解析 UUID，短名先查档案，只有离线服能按名字算 UUID。
/// Legacy owners use a UUID string or a cached profile. Only offline worlds derive an ID from a name.
pub fn resolve_legacy_owner(
    mob: &mut mc_bamboo_blocks::entity::mob::Mob,
    online: bool,
    lookup: impl FnOnce(&str) -> Option<uuid::Uuid>,
) {
    use mc_bamboo_blocks::entity::mob::tame;
    use md5::{Digest, Md5};

    let Some(index) = mob
        .passthrough
        .iter()
        .position(|(key, tag)| key == "Owner" && matches!(tag, Tag::String(_)))
    else {
        return;
    };
    let (_, Tag::String(name)) = mob.passthrough.remove(index) else {
        return;
    };
    let owner = if name.is_empty() || name.encode_utf16().take(17).count() > 16 {
        (name.len() == 36)
            .then(|| uuid::Uuid::parse_str(&name).ok())
            .flatten()
    } else {
        lookup(&name).or_else(|| {
            (!online).then(|| {
                let digest = Md5::digest(format!("OfflinePlayer:{name}"));
                uuid::Builder::from_md5_bytes(digest.into()).into_uuid()
            })
        })
    };
    mob.tame.owner = owner.map(uuid::Uuid::into_bytes);
    tame::set_tame(mob, owner.is_some(), owner.is_none());
}

/// 存档编码需要的只读部件。`RegionColumn`（卸载存盘）和 `BorrowedParts`
/// （已加载区块的只读快照，不移动盒子，见 `region::content_snapshot`）都实现它，
/// 共用 [`encode_parts`] 这一条编码路径（补 11）。
/// Read-only parts needed to encode a save. Both `RegionColumn` (unload save)
/// and `BorrowedParts` (read-only snapshot of a still-loaded column, item 11)
/// implement it and share the single `encode_parts` path.
pub(crate) trait EncodeParts {
    fn chunk_column(&self) -> &ChunkColumn;
    fn ticks(&self) -> Option<&ChunkTicks>;
    /// 活方块实体按世界坐标给出的 `saveAdditional` 键。卸载盒子从自己那份
    /// `ChunkBlockEntities` 里查；只读快照从 region 的借用状态里查，都不需要
    /// 拥有 `Box<dyn BlockEntity>`。
    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>>;
    fn redstone(&self) -> &ChunkRedstone;
    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry>;
    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch>;
    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData>;
    fn book(&self, pos: BlockPos) -> Option<&Book>;
    fn entities(&self) -> &ChunkEntities;
    /// 这一列的 POI 段；`None` 表示没有 POI 数据（不写 `poi/` 那一格）。
    fn poi(&self) -> Option<&mc_bamboo_world::poi::PoiColumn>;
}

/// 编一个方块实体条目需要的只读部件，[`EncodeParts`] 的子集。整柱存盘和
/// `/data block` 的单格读写共用 [`encode_block_entity`]，所以单格视图只要实现这几项。
///
/// The read-only parts needed to encode one block entity entry, a subset of
/// [`EncodeParts`]. Whole-column saves and the single-cell `/data block` access share
/// [`encode_block_entity`], so a single-cell view only implements these.
pub(crate) trait BlockEntityParts {
    fn chunk(&self) -> &mc_bamboo_world::chunk::Chunk;
    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>>;
    fn redstone(&self) -> &ChunkRedstone;
    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry>;
    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch>;
    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData>;
    fn book(&self, pos: BlockPos) -> Option<&Book>;
}

impl<T: EncodeParts> BlockEntityParts for T {
    fn chunk(&self) -> &mc_bamboo_world::chunk::Chunk {
        self.chunk_column().chunk()
    }
    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        EncodeParts::live_additional(self, pos)
    }
    fn redstone(&self) -> &ChunkRedstone {
        EncodeParts::redstone(self)
    }
    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        EncodeParts::container(self, pos)
    }
    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch> {
        EncodeParts::block_item(self, pos)
    }
    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData> {
        EncodeParts::command_block(self, pos)
    }
    fn book(&self, pos: BlockPos) -> Option<&Book> {
        EncodeParts::book(self, pos)
    }
}

/// 把一个区块束整个写成官方的两份 NBT。
///
/// 盒子里的计划刻已经是相对延迟，不需要当前时刻；`last_update` / `inhabited_time`
/// 读盘时挂在 `ChunkColumn` 里，没有就用 0。
/// 把一个已经从 region 收回的盒子编码成两份 NBT（卸载存盘路径）。
/// Encode a box taken out of the region (unload-save path).
pub fn encode(column: &RegionColumn, pos: ChunkPos) -> Result<EncodedChunk, Error> {
    encode_parts(column, pos)
}

/// 从只读部件编码两份 NBT。卸载存盘和已加载区块的只读快照都走这里，
/// 只是前者传 `RegionColumn`、后者传 `BorrowedParts`（补 11）。
/// Encode from read-only parts: unload saves pass a `RegionColumn`, loaded-chunk
/// snapshots pass `BorrowedParts` (item 11); the NBT is byte-identical.
pub(crate) fn encode_parts(parts: &impl EncodeParts, pos: ChunkPos) -> Result<EncodedChunk, Error> {
    let column = parts.chunk_column();
    let mut problems = Vec::new();
    let mut modeled_ids: Vec<&str> = Vec::new();

    // 1. 按位置把每种方块实体建模的键攒起来。
    let mut modeled = Vec::new();
    for entity in column.chunk().block_entities() {
        let name = kinds::name_of(entity.kind).unwrap_or("minecraft:unknown");
        modeled_ids.push(name);
        let world_pos = BlockPos::new(
            pos.x * 16 + entity.x as i32,
            entity.y,
            pos.z * 16 + entity.z as i32,
        );
        modeled.push(encode_block_entity(
            parts,
            pos,
            world_pos,
            name,
            &mut problems,
        )?);
    }
    // 原始条目挂在 ChunkColumn 里，按位置跟类型表走。
    // 官方读盘时把坐标和方块状态不符的条目留在 pendingBlockEntities，
    // 写盘时仍整条列出；下面的合并规则会原样带回这些条目。
    // 不认识的 id、以及官方 pending 的孤立条目要整条原样写回；
    // 只有当前确实建模的 id 才参与「方块没了就丢」的规则。
    let raw: Vec<Tag> = decode_raw_block_entities(column, pos)
        .into_iter()
        .filter(|tag| {
            column.chunk().block_entities().any(|entity| {
                let x = pos.x * 16 + entity.x as i32;
                let z = pos.z * 16 + entity.z as i32;
                Some((x, entity.y, z)) == tag_position_of(tag)
            }) || !modeled_ids.contains(&id_of_raw(tag).unwrap_or(""))
        })
        .collect();
    let merged = merge_block_entities(modeled, &raw, &modeled_ids)?;

    // 2. 计划刻：两条列表混进 ChunkEncodeExtra。
    let mut extra = ChunkEncodeExtra {
        chunk_pos: pos,
        status: Some(column.chunk().archive().status),
        ..Default::default()
    };
    let archive = column.chunk().archive();
    extra.last_update = archive.last_update;
    extra.inhabited_time = archive.inhabited_time;
    let empty_ticks = ChunkTicks::empty();
    let lists = encode_chunk_ticks(parts.ticks().unwrap_or(&empty_ticks))
        .map_err(|e| Error::Blocks(e.0))?;
    problems.extend((0..lists.clamped).map(|_| Problem {
        at: "ticks".to_owned(),
        message: "delay was clamped to i32".to_owned(),
    }));
    merge_tick_lists(lists.blocks, lists.fluids, &[], &[], &mut extra);
    extra.raw_block_entities = Some(merged);
    let chunk = chunk_nbt::encode(column, &extra)?;

    // 3. 实体文件。
    let entities = encode_entity_file(pos, parts.entities(), &mut problems);
    Ok(EncodedChunk { chunk, entities })
}

/// 编实体那一份（`entities/` 里的一格）：三种建模实体 + 不认识的类型整条原样保留。
/// 整柱存盘和只存实体的快照共用这一段。没有实体时是 `None`（官方 `STORE_EMPTY`）。
///
/// Encode the entity file (one `entities/` cell): the modeled entities plus
/// unknown types preserved verbatim. Whole-chunk saves and entity-only
/// snapshots share this. `None` when there are no entities (vanilla
/// `STORE_EMPTY`).
pub(crate) fn encode_entity_file(
    pos: ChunkPos,
    entities: &ChunkEntities,
    problems: &mut Vec<Problem>,
) -> Option<Tag> {
    //    乘客嵌在载具的 `Passengers` 里（官方 `Entity.save`），不单独成行。
    let rows = entities.rows();
    let mut file = EntityFile::empty(pos);
    let by_uid: BTreeMap<EntityUid, EntityRow> = rows
        .iter()
        .map(|row| (row.public.uid, row.clone()))
        .collect();
    // 和 `write_entity_tree` 用同一份乘客名单：它把谁嵌进 `Passengers`，这里就不再把谁
    // 单独写一行。只认生物载具的话，船上的乘客会嵌一次、单独再写一次，读回来多一只。
    // The same passenger list `write_entity_tree` nests from: whoever it puts under
    // `Passengers` is not written as a row again. Looking at mob vehicles only wrote a
    // boat passenger twice, nested and on its own, and it came back doubled.
    let written_under_vehicle = |row: &EntityRow| {
        row.public.vehicle.is_some_and(|vehicle| {
            by_uid
                .get(&vehicle)
                .is_some_and(|parent| parent.public.passengers.contains(&row.public.uid))
        })
    };
    for row in rows {
        // 官方 `Entity.shouldBeSaved`：已经移除的实体不存；整棵树里恰好一名玩家的根载具
        // 也不存，它连同别的乘客写在那名玩家存档的 `RootVehicle` 里，区块里再存一份
        // 就是两份。
        // Vanilla `Entity.shouldBeSaved`: a removed entity is not saved, and neither is
        // a root whose tree holds exactly one player. That root and its other
        // passengers live in the player file's `RootVehicle`; a chunk copy would be a
        // second one.
        if row.public.removed || players_in_tree(row, &by_uid, 0) == 1 {
            continue;
        }
        if written_under_vehicle(row)
            || matches!(
                row.public.kind,
                mc_bamboo_blocks::entity::KindPublic::LightningBolt(_)
                    | mc_bamboo_blocks::entity::KindPublic::FishingHook(_)
            )
        {
            continue;
        }
        let tag = write_entity_tree_with_data(
            row,
            &|uid| by_uid.get(&uid).cloned(),
            entities.persistent_data(),
        );
        match tag {
            Ok(tag) => file.entities.push(tag),
            Err(error) => problems.push(Problem {
                at: format!("entity {}", row.public.uid),
                message: error.0,
            }),
        }
    }
    file.preserved_entities
        .extend(entities.preserved().iter().cloned());
    file.encode()
}

/// 编一个方块实体条目建模的键（还没和读盘原样保留的条目合并）。整柱存盘和
/// `/data block` 的单格读写都走这里，所以 `/data get block` 看到的就是存盘会写的键。
///
/// Encode the modeled keys of one block entity entry, before merging with the
/// preserved disk entry. Whole-column saves and single-cell `/data block` access
/// both use this, so `/data get block` shows exactly the keys a save writes.
pub(crate) fn encode_block_entity(
    parts: &impl BlockEntityParts,
    chunk: ChunkPos,
    world_pos: BlockPos,
    name: &str,
    problems: &mut Vec<Problem>,
) -> Result<ModeledBlockEntity, Error> {
    let (x, y, z) = local_of(chunk, world_pos);
    let mut entry = ModeledBlockEntity::new(name, world_pos.x, world_pos.y, world_pos.z);
    // 只保留存档态的方块实体：按官方 `loadStatic → saveAdditional` 的规则把读盘
    // 条目往返一遍。没有读盘条目时补构造器默认值；调用方后面写的游戏表 / 活实例
    // 键优先，不用读盘旧值盖掉运行时改过的内容。
    let raw = parts.chunk().preserved_block_entity(x, y, z);
    let state = BlockState(parts.chunk().block(x, y, z));
    let live = parts.live_additional(world_pos);
    // 活试炼刷怪笼已解析两份配置，存档时只需清理已省略的旧键。
    // Live trial spawners already resolved both holders. Only remove stale keys on save.
    let saved = if name == "minecraft:trial_spawner" && live.is_some() {
        let keys = mc_bamboo_blocks::behaviour::trial_spawner::TRIAL_SPAWNER_KEYS;
        entry.omit.extend(keys.iter().copied().map(str::to_owned));
        None
    } else {
        crate::structure_editor::additional(name, state, raw)
    };
    if name == "minecraft:brushable_block" {
        entry
            .omit
            .extend(["LootTable", "LootTableSeed", "item", "hit_direction"].map(str::to_owned));
    }
    if let Some(saved) = &saved {
        for key in &saved.omit {
            entry.omit.push((*key).to_owned());
        }
    }
    // 会动的方块实体自己的键。有活实例时由活实例全权负责，避免读盘旧值盖掉已清空的可选键；
    // 没有活实例时才回落到 `resave_additional` 或官方默认值。
    match live {
        Some(Ok(additional)) => {
            for (key, value) in additional {
                entry.put(&key, value);
            }
        }
        Some(Err(error)) => return Err(Error::Blocks(error)),
        None => {
            if let Some(saved) = &saved {
                for (key, value) in &saved.fields {
                    entry.put(key, value.clone());
                }
            } else if let Some(fields) = default_additional(name) {
                for (key, value) in fields {
                    entry.put(&key, value);
                }
            } else {
                write_default_block_entity_fields(&mut entry, name);
            }
        }
    }
    // 告示牌的文字在 `ChunkColumn::signs` 里，是运行时内容；按官方
    // `SignBlockEntity.saveAdditional` 重新编码，覆盖 `resave_additional` 的读盘旧值。
    if matches!(name, "minecraft:sign" | "minecraft:hanging_sign") {
        let content = parts
            .chunk()
            .sign(x, y, z)
            .cloned()
            .unwrap_or(mc_bamboo_core::sign::SignContent::BLANK);
        write_sign_text(&mut entry, &content);
    }
    // 游戏层拥有的键（容器、组件补丁、命令方块、讲台）覆盖 `resave_additional` 的静态值。
    write_game_fields(&mut entry, problems, name, world_pos, parts);
    // 红石记忆里属于这一格的那几项。
    for (key, value) in write_redstone(
        world_pos,
        name,
        &parts.redstone().archive_entries(),
        redstone_facts(name, world_pos, parts, chunk),
    )
    .map_err(|e| Error::Blocks(e.0))?
    {
        entry.put(&key, value);
    }
    // 唱片机不在放（放完了、或者唱片放不出歌）时 `saveAdditional` 不写计时，读盘带来的旧值也去掉。
    // A jukebox that is not playing (song over, or a disc without a song) writes no timer in
    // `saveAdditional`; drop the stale disk value too.
    if name == "minecraft:jukebox"
        && !parts
            .redstone()
            .archive_entries()
            .jukebox_playing
            .iter()
            .any(|(at, _)| *at == world_pos)
    {
        drop_key(&mut entry, "ticks_since_song_started");
    }
    Ok(entry)
}

/// 世界坐标换成区块内坐标。
/// World position to chunk-local coordinates.
fn local_of(chunk: ChunkPos, pos: BlockPos) -> (usize, i32, usize) {
    (
        (pos.x - chunk.x * 16) as usize,
        pos.y,
        (pos.z - chunk.z * 16) as usize,
    )
}

/// 这棵骑乘树里的玩家数，官方 `Entity.countPlayerPassengers`（连间接乘客一起数）。
/// 玩家不在实体表里，名单上小于 [`FIRST_ENTITY_ID`] 的就是玩家。只看同一份存档里的行。
///
/// Players in this riding tree, vanilla `Entity.countPlayerPassengers` (indirect
/// passengers included). Players are not entity rows; ids below [`FIRST_ENTITY_ID`] in
/// a passenger list are players. Only rows of the same save are followed.
fn players_in_tree(
    row: &EntityRow,
    by_uid: &BTreeMap<EntityUid, EntityRow>,
    depth: usize,
) -> usize {
    /// 和 `write_entity_tree` 的嵌套上限一样，坏数据成环也会停。
    ///
    /// The nesting limit of `write_entity_tree`, so a corrupt cycle still ends.
    const MAX_DEPTH: usize = 64;
    row.public
        .passengers
        .iter()
        .map(|&uid| {
            if uid < FIRST_ENTITY_ID {
                1
            } else if depth < MAX_DEPTH {
                by_uid
                    .get(&uid)
                    .filter(|child| child.public.vehicle == Some(row.public.uid))
                    .map_or(0, |child| players_in_tree(child, by_uid, depth + 1))
            } else {
                0
            }
        })
        .sum()
}

/// 从两份 NBT 组装主世界的区块束。`entities` 为 `None` 表示没有实体文件。
pub fn decode(pos: ChunkPos, chunk: &Tag, entities: Option<&Tag>) -> Result<DecodedChunk, Error> {
    decode_in(
        pos,
        chunk,
        entities,
        mc_bamboo_world::LevelHeight::OVERWORLD,
        true,
    )
}

/// 和 [`decode`] 一样，区块束是 `height` 高、`has_skylight` 指定有没有天空光的维度里的
/// （见 [`chunk_nbt::decode_in`]）。
///
/// Like [`decode`] for a dimension of the given height and sky light (see
/// [`chunk_nbt::decode_in`]).
pub fn decode_in(
    pos: ChunkPos,
    chunk: &Tag,
    entities: Option<&Tag>,
    height: mc_bamboo_world::LevelHeight,
    has_skylight: bool,
) -> Result<DecodedChunk, Error> {
    let mut problems = Vec::new();
    let decoded: DecodedColumn = chunk_nbt::decode_in(chunk, height, has_skylight)?;
    let mut parts = RegionColumnParts {
        column: decoded.column,
        ticks: None,
        block_entities: ChunkBlockEntities::default(),
        redstone: ChunkRedstone::default(),
        containers: BTreeMap::new(),
        block_items: BTreeMap::new(),
        command_blocks: BTreeMap::new(),
        books: BTreeMap::new(),
        entities: ChunkEntities::default(),
        poi: Default::default(),
        poi_version_changed: false,
    };

    // 1. 计划刻。
    let (ticks, tick_problems) = decode_chunk_ticks(
        &Tag::List(decoded.block_ticks),
        &Tag::List(decoded.fluid_ticks),
    )
    .map_err(|e| Error::Blocks(e.0))?;
    problems.extend(tick_problems.into_iter().map(|message| Problem {
        at: "ticks".to_owned(),
        message,
    }));
    parts.ticks = Some(ticks);

    // 2. 方块实体条目：按 id 建具体类型，游戏层四张表各取自己那部分键。
    install_block_entities(&mut parts, pos, &decoded.block_entities, &mut problems);

    // 3. 实体文件：认识的三种交给 blocks 解码，不认识的原样保留。
    let mut rows: Vec<EntityRow> = Vec::new();
    let mut preserved_entities = Vec::new();
    let mut persistent_data = BTreeMap::new();
    // 官方 `EntityStorage.loadEntities`：实体文件读不出来只报告、按空区块处理，
    // 不影响区块本体。这里同样只记一条问题，方块、方块实体和计划刻照常交回。
    // Official `EntityStorage.loadEntities`: an unreadable entity file is
    // reported and treated as empty without touching the chunk. Likewise only a
    // problem is recorded here; blocks, block entities and ticks still load.
    let file = entities.and_then(|root| match EntityFile::decode(root, pos) {
        Ok(file) => Some(file),
        Err(error) => {
            problems.push(Problem {
                at: "entities".to_owned(),
                message: format!("{error}; loading the chunk without entities"),
            });
            None
        }
    });
    let entities_unreadable = entities.is_some() && file.is_none();
    let mut pending_text = Vec::new();
    let mut pending_anger = Vec::new();
    let mut pending_owners = Vec::new();
    let mut lookup_anger = false;
    if let Some(file) = file {
        problems.extend(file.problems.into_iter().map(|message| Problem {
            at: "entities".to_owned(),
            message,
        }));
        // 每一条都交给 blocks 试着读：读得出来的进实体表，`id` 不认识的整条原样保留。
        // 以前这里先按一张写死的名单筛，名单外的（村民、马、船、矿车……）即使读得出来
        // 也只当原始数据留着，区块一重新加载它们就从世界里消失了。读坏的也原样保留，
        // 不丢数据。
        // Offer every entry to the blocks decoder: what it reads becomes a live entity
        // and an unknown `id` is preserved verbatim. A fixed allowlist used to filter
        // first, so everything outside it (villagers, horses, boats, minecarts, ...)
        // stayed raw even though it could be read, and vanished from the world when
        // its chunk reloaded. Entries that fail to decode are preserved too.
        let mut next_uid = FIRST_UID;
        // `EntityFile` 已经按那张名单把条目分成两堆，两堆都要试。
        // `EntityFile` already split the entries by that list; both halves are tried.
        let entries = file.entities.into_iter().chain(file.preserved_entities);
        for (index, tag) in entries.enumerate() {
            match read_entity_tree_with_data(&tag, &mut next_uid, &mut persistent_data) {
                Ok(Some(tree)) => {
                    for row in tree {
                        if crate::command::text::display::needs_resolution(&row) {
                            pending_text.push(rows.len());
                        }
                        if let mc_bamboo_blocks::entity::KindState::Mob(mob) = &row.state.kind {
                            if mob.needs_anger_read() {
                                pending_anger.push(rows.len());
                                lookup_anger |= mob.angry_at_to_resolve().is_some();
                            }
                            if mob.passthrough.iter().any(|(key, _)| key == "Owner") {
                                pending_owners.push(rows.len());
                            }
                        }
                        rows.push(row);
                    }
                }
                Ok(None) => preserved_entities.push(tag),
                Err(error) => {
                    problems.push(Problem {
                        at: format!("entities[{index}]"),
                        message: error.0,
                    });
                    preserved_entities.push(tag);
                }
            }
        }
    }
    // read_entity_tree 按占位号递增交回父子行。
    // read_entity_tree emits parents and children in increasing placeholder id order.
    debug_assert!(
        rows.windows(2)
            .all(|pair| pair[0].public.uid < pair[1].public.uid)
    );
    parts.entities =
        ChunkEntities::from_parts(rows, preserved_entities).with_persistent_data(persistent_data);

    let mut column = RegionColumn::from_parts(parts);
    column.mark_entity_reads(pending_text, pending_anger, lookup_anger, pending_owners);
    column.set_legacy_block_states(decoded.legacy_block_states);
    Ok(DecodedChunk {
        column,
        problems,
        persisted_status: decoded.persisted_status,
        entities_unreadable,
    })
}

/// 把一组完整的方块实体条目（带 `id` 和 `x`/`y`/`z`）装进区块部件：按 id 建具体
/// 类型，游戏层四张表（容器、命令方块、讲台、组件补丁）和红石记忆各取自己那部分键。
/// 读盘和世界生成交付共用这一条，生成的箱子和读回的箱子走同一套规则。
///
/// Install complete block entity entries (with `id` and `x`/`y`/`z`) into the
/// column parts: build the concrete kinds and let the game tables and redstone
/// memory take their keys. Disk loads and generated chunks share this path.
pub(crate) fn install_block_entities(
    parts: &mut RegionColumnParts,
    pos: ChunkPos,
    tags: &[Tag],
    problems: &mut Vec<Problem>,
) {
    let mut live = Vec::new();
    let mut redstone_entries = Vec::new();
    for tag in tags {
        let Some((x, y, z)) = tag_position(tag) else {
            problems.push(Problem {
                at: "block_entities".to_owned(),
                message: "entry has no position".to_owned(),
            });
            continue;
        };
        let world_pos = BlockPos::new(x, y, z);
        let Some(id) = id_of(tag) else {
            problems.push(Problem {
                at: format!("{world_pos:?}"),
                message: "entry has no id".to_owned(),
            });
            continue;
        };
        let local_x = x - pos.x * 16;
        let local_z = z - pos.z * 16;
        let state = if (0..16).contains(&local_x)
            && (0..16).contains(&local_z)
            && parts.column.chunk().height().contains(y)
        {
            BlockState(
                parts
                    .column
                    .chunk()
                    .block(local_x as usize, y, local_z as usize),
            )
        } else {
            BlockState::AIR
        };
        if id == "minecraft:structure_block" && state.is(mc_bamboo_data::blocks::STRUCTURE_BLOCK) {
            let mut raw = tag.clone();
            crate::structure_editor::normalize(&mut raw, state);
            let _ = parts.column.chunk_mut().put_preserved_block_entity(
                local_x as usize,
                y,
                local_z as usize,
                kinds::STRUCTURE_BLOCK,
                raw,
            );
        }
        let decoded = decode_block_entity(id, world_pos, state, tag, problems);
        if let Some(brushable) = decoded.live.as_ref().and_then(|live| {
            live.as_any()
                .downcast_ref::<mc_bamboo_blocks::brush::BrushableBlockEntity>()
        }) {
            let mut bytes = Vec::new();
            brushable.update_tag().write_network(&mut bytes);
            parts.column.chunk_mut().set_update_tag(
                local_x as usize,
                y,
                local_z as usize,
                Some(bytes),
            );
        }
        live.extend(decoded.live);
        if let Some(entry) = decoded.container {
            parts
                .containers
                .insert(world_pos, PackedContainer::new(entry));
        }
        if let Some(data) = decoded.command_block {
            parts.command_blocks.insert(world_pos, data);
        }
        if let Some(book) = decoded.book {
            parts.books.insert(world_pos, book);
        }
        if let Some(patch) = decoded.patch {
            parts.block_items.insert(world_pos, patch);
        }
        redstone_entries.extend(decoded.redstone);
    }
    parts.block_entities = ChunkBlockEntities::from_entities(live);
    for entry in redstone_entries {
        parts.redstone.push_archive_entry(entry);
    }
}

/// 一条方块实体条目解出来的运行时部件：活实例、游戏层四张表各自的那一项和红石记忆。
/// 告示牌文字和原样保留的条目由 `mc-bamboo-storage::chunk_nbt` 那一层负责。
///
/// The runtime parts decoded from one block entity entry: the live instance, one
/// entry per game table and the redstone memory. Sign text and the preserved entry
/// belong to `mc-bamboo-storage::chunk_nbt`.
pub(crate) struct DecodedBlockEntity {
    pub(crate) live: Option<Box<dyn mc_bamboo_blocks::BlockEntity>>,
    pub(crate) container: Option<ContainerEntry>,
    pub(crate) command_block: Option<CommandBlockData>,
    pub(crate) book: Option<Book>,
    pub(crate) patch: Option<ComponentPatch>,
    pub(crate) redstone: Vec<mc_bamboo_blocks::RedstoneEntry>,
}

/// 官方 `BlockEntity.loadStatic` 读一条条目的 Bamboo 版：读盘、世界生成交付和
/// `/data block` 的写回共用。坏数据记进 `problems`，不 panic。
///
/// Bamboo's `BlockEntity.loadStatic` for one entry, shared by disk loads, generated
/// chunks and `/data block` writes. Bad data goes into `problems`; never panics.
pub(crate) fn decode_block_entity(
    id: &str,
    world_pos: BlockPos,
    state: BlockState,
    tag: &Tag,
    problems: &mut Vec<Problem>,
) -> DecodedBlockEntity {
    let live = match create_block_entity(id, world_pos, state, tag) {
        Ok(entity) => entity,
        Err(error) => {
            problems.push(Problem {
                at: format!("{world_pos:?} {id}"),
                message: error.0,
            });
            None
        }
    };
    let mut decoded = DecodedBlockEntity {
        live,
        container: None,
        command_block: None,
        book: None,
        patch: None,
        redstone: Vec::new(),
    };
    read_game_fields(&mut decoded, problems, id, world_pos, tag, state);
    decoded.redstone = read_redstone(world_pos, id, tag);
    decoded
}

/// 读盘时给实体重新分配的第一号 ID，和 `EntityStore` 的默认一致。
const FIRST_UID: i32 = 1 << 24;

fn id_of_raw(tag: &Tag) -> Option<&str> {
    match field(tag, "id") {
        Some(Tag::String(value)) => Some(value),
        _ => None,
    }
}

fn tag_position_of(tag: &Tag) -> Option<(i32, i32, i32)> {
    let x = match field(tag, "x")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    let y = match field(tag, "y")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    let z = match field(tag, "z")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    Some((x, y, z))
}

fn decode_raw_block_entities(column: &ChunkColumn, pos: ChunkPos) -> Vec<Tag> {
    let _ = pos;
    column
        .chunk()
        .preserved_block_entities()
        .map(|(_, _, _, _, tag)| tag.clone())
        .collect()
}

fn write_game_fields(
    entry: &mut ModeledBlockEntity,
    problems: &mut Vec<Problem>,
    id: &str,
    pos: BlockPos,
    parts: &impl BlockEntityParts,
) {
    // 容器表里这一格的内容，按各类型官方 `saveAdditional` 的键写。
    // The container table's content for this block, under the keys each type's
    // vanilla `saveAdditional` uses.
    // 表里没有条目就是空容器（`container::forget_unused` 每刻丢掉空的闲条目）：
    // 照空容器写，不能让读盘时的旧物品键留下来，否则抽空的容器重读后东西又回来了。
    // No table entry means an empty container (`container::forget_unused` drops idle
    // empty entries every tick): write it as empty so the item keys read from disk do
    // not survive, or a container emptied after a load gets its old items back.
    let empty = container_kind(id)
        .filter(|_| parts.container(pos).is_none())
        .map(ContainerEntry::new);
    if let Some(game) = parts.container(pos).or(empty.as_ref()) {
        match game.kind {
            // 末影箱的物品在玩家身上，没有自己的存档键。
            // An ender chest keeps its items on the player and saves no keys.
            ContainerKind::EnderChest => {}
            // `JukeboxBlockEntity`：有唱片才写 `RecordItem`。
            ContainerKind::Jukebox => write_single_item(entry, problems, pos, "RecordItem", game),
            // `DecoratedPotBlockEntity`：`trySaveLootTable` 为假且有物品才写 `item`。
            ContainerKind::DecoratedPot => {
                if game.loot_table.is_none() {
                    write_single_item(entry, problems, pos, "item", game);
                } else {
                    drop_key(entry, "item");
                }
                write_loot_table(entry, game);
            }
            _ => {
                write_item_list(entry, problems, pos, game);
                write_loot_table(entry, game);
            }
        }
    }
    // 方块实体从物品带来的组件：CustomName / lock / 旗帜 / 头颅 / 陶罐。
    if let Some(patch) = parts.block_item(pos) {
        write_component_fields(entry, problems, id, pos, patch);
    }
    // 命令方块。没有记录的（`/setblock`、`/fill` 放下以后没碰过）就是 `newBlockEntity`
    // 新建的那个实体。
    // Command blocks. One without a record (placed by `/setblock` or `/fill` and never
    // touched since) is the entity `newBlockEntity` creates.
    if id == "minecraft:command_block" {
        let fresh;
        let data = match parts.command_block(pos) {
            Some(data) => data,
            None => {
                let (x, z) = (pos.x.rem_euclid(16) as usize, pos.z.rem_euclid(16) as usize);
                fresh = CommandBlockData::fresh(BlockState(parts.chunk().block(x, pos.y, z)));
                &fresh
            }
        };
        let data = data.archive();
        put_string(entry, "Command", data.command.clone());
        put_int(entry, "SuccessCount", data.success_count);
        put_bool(entry, "TrackOutput", data.track_output);
        put_bool(entry, "UpdateLastExecution", data.update_last_execution);
        put_bool(entry, "powered", data.powered);
        put_bool(entry, "conditionMet", data.condition_met);
        put_bool(entry, "auto", data.automatic);
        // `BaseCommandBlock.save` 按 `TrackOutput` / `UpdateLastExecution` 决定写不写这两个键。
        // `BaseCommandBlock.save` writes these two keys depending on `TrackOutput` /
        // `UpdateLastExecution`.
        match data.saved_last_output() {
            Some(output) => entry.put("LastOutput", output.tag().clone()),
            None => drop_key(entry, "LastOutput"),
        }
        match data.saved_last_execution() {
            Some(last) => entry.put("LastExecution", Tag::Long(last)),
            None => drop_key(entry, "LastExecution"),
        }
    }
    // 讲台上的书。
    if id == "minecraft:lectern" {
        if let Some(book) = parts.book(pos) {
            let (stack, page) = book.archive();
            if !stack.is_empty() {
                match slots::encode_item(stack) {
                    Ok(tag) => {
                        entry.put("Book", tag);
                        put_int(entry, "Page", page);
                    }
                    Err(error) => problems.push(Problem {
                        at: format!("{pos:?} Book"),
                        message: error.to_string(),
                    }),
                }
            }
        }
        entry.omit.push("Book".to_owned());
        entry.omit.push("Page".to_owned());
        // Book 变了之后 Page 不该沿用旧值。
        entry.invalidate.push(BoundKeys {
            watch: "Book".to_owned(),
            bound: vec!["Page".to_owned()],
        });
    }
}

/// 这个键这一次不写：既从读盘的旧条目里删掉，也从已经攒好的建模键里删掉
/// （没有活实例时，前面已经把读盘旧值放了进去）。
///
/// Leave a key out of this save: drop it from the entry read from disk and from
/// the modeled keys collected so far (without a live block entity the old disk
/// value was already put there).
fn drop_key(entry: &mut ModeledBlockEntity, key: &str) {
    entry.fields.retain(|(existing, _)| existing != key);
    entry.omit.push(key.to_owned());
}

/// `ContainerHelper.saveAllItems`：有战利品表时不写物品。潜影盒用
/// `alwaysPutTag=false`，空列表不写键；其它容器空的也写 `Items:[]`。
///
/// `ContainerHelper.saveAllItems`: nothing while a loot table is pending. A
/// shulker box passes `alwaysPutTag=false` and omits an empty list; every other
/// container writes `Items:[]` even when empty.
fn write_item_list(
    entry: &mut ModeledBlockEntity,
    problems: &mut Vec<Problem>,
    pos: BlockPos,
    game: &ContainerEntry,
) {
    // 战利品表还没展开时官方 `saveAdditional` 只写 `LootTable`：原样保留的条目里的
    // `Items`（比如和 `LootTable` 一起写进来的那份）也不能带出去。
    // While a loot table is pending vanilla `saveAdditional` writes only `LootTable`:
    // an `Items` in the preserved entry (say, written together with it) must not leak.
    if game.loot_table.is_some() {
        drop_key(entry, "Items");
        return;
    }
    let slots: Vec<_> = game
        .slots
        .iter()
        .enumerate()
        .map(|(slot, stack)| slots::SlottedItem {
            slot: slot as i32,
            stack: stack.clone(),
        })
        .collect();
    let empty = game.slots.iter().all(ItemStack::is_empty);
    if game.kind == ContainerKind::ShulkerBox && empty {
        drop_key(entry, "Items");
        return;
    }
    match slots::encode_list(&slots) {
        Ok(items) => entry.put("Items", items),
        Err(error) => problems.push(Problem {
            at: format!("{pos:?} Items"),
            message: error.to_string(),
        }),
    }
}

/// 只有一格的容器（唱片机的唱片、陶罐的物品）：非空才写 `key`，空了就不写。
///
/// A one-slot container (a jukebox's disc, a pot's item): `key` is written only
/// while the slot holds something.
fn write_single_item(
    entry: &mut ModeledBlockEntity,
    problems: &mut Vec<Problem>,
    pos: BlockPos,
    key: &str,
    game: &ContainerEntry,
) {
    let Some(stack) = game.slots.first().filter(|stack| !stack.is_empty()) else {
        drop_key(entry, key);
        return;
    };
    match slots::encode_item(stack) {
        Ok(tag) => entry.put(key, tag),
        Err(error) => problems.push(Problem {
            at: format!("{pos:?} {key}"),
            message: error.to_string(),
        }),
    }
}

/// `RandomizableContainer.trySaveLootTable`：有表才写 `LootTable`，种子非 0 才写。
///
/// `RandomizableContainer.trySaveLootTable`: `LootTable` only while one is
/// pending, and its seed only when not zero.
fn write_loot_table(entry: &mut ModeledBlockEntity, game: &ContainerEntry) {
    let Some(table) = &game.loot_table else {
        drop_key(entry, "LootTable");
        drop_key(entry, "LootTableSeed");
        return;
    };
    entry.put("LootTable", Tag::String(table.clone()));
    if game.loot_table_seed != 0 {
        entry.put("LootTableSeed", Tag::Long(game.loot_table_seed));
    } else {
        drop_key(entry, "LootTableSeed");
    }
}

fn write_component_fields(
    entry: &mut ModeledBlockEntity,
    problems: &mut Vec<Problem>,
    id: &str,
    pos: BlockPos,
    patch: &ComponentPatch,
) {
    let Some(entity_kind) = kinds::by_name(id) else {
        return;
    };
    entry.put(
        "components",
        crate::block_items::extra_components(entity_kind, patch),
    );
    for (kind, value) in patch.entries() {
        let PatchEntry::Set(value) = value else {
            continue;
        };
        if !crate::block_items::consumes(entity_kind, *kind) {
            continue;
        }
        let result: Option<(&str, Tag)> = match (id, *kind, value) {
            (
                "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "minecraft:shulker_box"
                | "minecraft:hopper"
                | "minecraft:dispenser"
                | "minecraft:dropper"
                | "minecraft:crafter"
                | "minecraft:furnace"
                | "minecraft:smoker"
                | "minecraft:blast_furnace"
                | "minecraft:brewing_stand"
                | "minecraft:beacon"
                | "minecraft:enchanting_table"
                | "minecraft:banner"
                | "minecraft:command_block",
                mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
                ComponentValue::CustomName(component),
            ) => text::encode(component, 0)
                .ok()
                .map(|v| ("CustomName", v.to_tag())),
            // `SkullBlockEntity.saveAdditional` 用小写的 `custom_name`。
            // `SkullBlockEntity.saveAdditional` uses a lower-case `custom_name`.
            (
                "minecraft:skull",
                mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
                ComponentValue::CustomName(component),
            ) => text::encode(component, 0)
                .ok()
                .map(|v| ("custom_name", v.to_tag())),
            // `BannerBlockEntity.saveAdditional`：没有图案时不写 `patterns`。
            // `BannerBlockEntity.saveAdditional` leaves `patterns` out when there are none.
            (
                _,
                mc_bamboo_data::registries::data_component_type::BANNER_PATTERNS,
                ComponentValue::BannerPatterns(layers),
            ) if layers.is_empty() => {
                drop_key(entry, "patterns");
                continue;
            }
            // `DecoratedPotBlockEntity.saveAdditional`：四面都没有陶片（`PotDecorations.EMPTY`）
            // 时不写 `sherds`。
            // `DecoratedPotBlockEntity.saveAdditional` leaves `sherds` out when no side has a
            // sherd (`PotDecorations.EMPTY`).
            (
                _,
                mc_bamboo_data::registries::data_component_type::POT_DECORATIONS,
                ComponentValue::PotDecorations {
                    back: None,
                    left: None,
                    right: None,
                    front: None,
                },
            ) => {
                drop_key(entry, "sherds");
                continue;
            }
            (
                _,
                mc_bamboo_data::registries::data_component_type::LOCK,
                ComponentValue::Lock(tag),
            ) => {
                if matches!(tag, Tag::Compound(entries) if entries.is_empty()) {
                    continue;
                }
                Some(("lock", tag.clone()))
            }
            (_, mc_bamboo_data::registries::data_component_type::BANNER_PATTERNS, _) => {
                components::encode_value(value, 0)
                    .ok()
                    .map(|v| ("patterns", v.to_tag()))
            }
            (_, mc_bamboo_data::registries::data_component_type::PROFILE, _) => {
                components::encode_value(value, 0)
                    .ok()
                    .map(|v| ("profile", v.to_tag()))
            }
            (_, mc_bamboo_data::registries::data_component_type::NOTE_BLOCK_SOUND, _) => {
                components::encode_value(value, 0)
                    .ok()
                    .map(|v| ("note_block_sound", v.to_tag()))
            }
            (_, mc_bamboo_data::registries::data_component_type::POT_DECORATIONS, _) => {
                components::encode_value(value, 0)
                    .ok()
                    .map(|v| ("sherds", v.to_tag()))
            }
            _ => None,
        };
        match result {
            Some((key, tag)) => entry.put(key, tag),
            None => problems.push(Problem {
                at: format!("{pos:?} component {kind}"),
                message: "component has no archive field".to_owned(),
            }),
        }
    }
}

/// 用运行时告示牌内容覆盖读盘条目里的 `allow_op_features` / `front_text` / `back_text` /
/// `is_waxed`。
///
/// Overwrite the loaded entry's `allow_op_features`, `front_text`, `back_text` and `is_waxed`
/// with the runtime sign content.
fn write_sign_text(entry: &mut ModeledBlockEntity, content: &mc_bamboo_core::sign::SignContent) {
    use mc_bamboo_storage::chunk_nbt::sign_text_tag;
    if content.allow_op_features {
        entry.put("allow_op_features", Tag::Byte(1));
    } else {
        entry.omit.push("allow_op_features".to_owned());
    }
    entry.put("front_text", sign_text_tag(&content.front));
    entry.put("back_text", sign_text_tag(&content.back));
    entry.put("is_waxed", Tag::Byte(i8::from(content.waxed)));
}

fn write_default_block_entity_fields(entry: &mut ModeledBlockEntity, id: &str) {
    match id {
        "minecraft:hopper" => put_int(entry, "TransferCooldown", -1),
        "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker" => {
            put_int(entry, "cooking_time_spent", 0);
            put_int(entry, "cooking_total_time", 0);
            put_int(entry, "lit_time_remaining", 0);
            put_int(entry, "lit_total_time", 0);
            entry.put("speed_multiplier", Tag::Float(1.0));
            entry.put("Items", items(&[]));
            entry.put("RecipesUsed", Tag::Compound(Vec::new()));
        }
        "minecraft:brewing_stand" => {
            put_int(entry, "BrewTime", 0);
            put_int(entry, "total_brew_time", 400);
            put_int(entry, "Fuel", 0);
            put_int(entry, "total_fuel", 20);
            entry.put("speed_multiplier", Tag::Float(1.0));
            entry.put("Items", items(&[]));
        }
        "minecraft:campfire" => {
            entry.put("Items", items(&[]));
            entry.put("CookingTimes", Tag::IntArray(vec![0; 4]));
            entry.put("CookingTotalTimes", Tag::IntArray(vec![0; 4]));
        }
        "minecraft:piston" => {
            entry.put("blockState", Tag::String("minecraft:air".to_owned()));
            entry.put("facing", Tag::Byte(0));
            entry.put("progress", Tag::Float(0.0));
            put_bool(entry, "extending", false);
            put_bool(entry, "source", false);
        }
        _ => {}
    }
}

fn items(slots: &[ItemStack]) -> Tag {
    items_tag(slots).unwrap_or(Tag::List(Vec::new()))
}

fn redstone_facts(
    id: &str,
    pos: BlockPos,
    parts: &impl BlockEntityParts,
    chunk: ChunkPos,
) -> RedstoneFacts {
    let (x, y, z) = local_of(chunk, pos);
    let state = BlockState(parts.chunk().block(x, y, z));
    let has_record = parts
        .container(pos)
        .and_then(|game| game.slots.first())
        .is_some_and(|stack| !stack.is_empty());
    RedstoneFacts {
        jukebox_has_record: id == "minecraft:jukebox" && has_record,
        crafter_triggered: id == "minecraft:crafter" && state.try_get(TRIGGERED) == Some(true),
    }
}

fn read_game_fields(
    parts: &mut DecodedBlockEntity,
    problems: &mut Vec<Problem>,
    id: &str,
    pos: BlockPos,
    tag: &Tag,
    state: BlockState,
) {
    // 容器：有 Items 或 LootTable 就建条目，其它字段按新建默认。末影箱没有自己的
    // 存档键；唱片机和陶罐只有一格，官方用 `RecordItem` / `item`，有内容才建条目
    // （空的不建，存盘时也就不多写键）。
    // Containers: an entry is built from Items or LootTable. An ender chest saves
    // no keys. A jukebox and a decorated pot hold one stack under `RecordItem` /
    // `item` and get an entry only when they hold something.
    let single_key = match id {
        "minecraft:jukebox" => Some("RecordItem"),
        "minecraft:decorated_pot" => Some("item"),
        _ => None,
    };
    if let (Some(key), Some(kind)) = (single_key, container_kind(id)) {
        read_single_item(parts, problems, pos, tag, key, kind);
    }
    let is_container =
        container_kind(id).is_some() && single_key.is_none() && id != "minecraft:ender_chest";
    if is_container {
        let kind = container_kind(id).unwrap_or(ContainerKind::Chest);
        let mut entry = ContainerEntry::new(kind);
        if !read_loot_table(&mut entry, tag)
            && let Some(items @ Tag::List(_)) = field(tag, "Items")
        {
            let decoded = slots::decode_list(items, kind.slots());
            for item in decoded.items {
                if let Some(slot) = entry.slots.get_mut(item.slot as usize) {
                    *slot = item.stack;
                }
            }
            problems.extend(decoded.problems.into_iter().map(|problem| Problem {
                at: format!("{pos:?} Items"),
                message: problem.message,
            }));
        }
        parts.container = Some(entry);
    }
    // 命令方块。
    if id == "minecraft:command_block" {
        parts.command_block = Some(crate::command_block::CommandBlockData::from_archive(
            ArchiveCommandBlock {
                command: string(tag, "Command"),
                track_output: boolean(tag, "TrackOutput", true),
                automatic: boolean(tag, "auto", false),
                success_count: integer(tag, "SuccessCount", 0),
                powered: boolean(tag, "powered", false),
                condition_met: boolean(tag, "conditionMet", false),
                update_last_execution: boolean(tag, "UpdateLastExecution", true),
                last_output: field(tag, "LastOutput")
                    .and_then(mc_bamboo_protocol::components::text::checked_component),
                last_execution: mc_bamboo_blocks::archive::tag::long_or(tag, "LastExecution", -1),
            },
        ));
    }
    // 讲台：Book + Page，页数和是否有内容从书重算。
    if id == "minecraft:lectern"
        && let Some(book) = field(tag, "Book")
    {
        match slots::decode_item(book) {
            Ok(stack) => {
                let page = integer(tag, "Page", 0);
                let facing = state
                    .try_get(mc_bamboo_blocks::state::FACING)
                    .unwrap_or(Direction::North);
                parts.book = Some(crate::lectern::Book::from_archive(stack, page, facing));
            }
            Err(error) => problems.push(Problem {
                at: format!("{pos:?} Book"),
                message: error.to_string(),
            }),
        }
    }
    // 旗帜 / 头颅 / 陶罐 / 容器的名字和锁：还原成 block_items 的组件补丁，
    // 之后 update tag 用放置方块时的同一条路径重新生成。
    let mut patch = ComponentPatch::new();
    if let Some(raw) = field(tag, "components")
        && let Ok(remaining) = mc_bamboo_protocol::components::archive::stack::decode_patch(raw, 0)
        && let Some(kind) = kinds::by_name(id)
    {
        for (component, entry) in remaining.entries() {
            if !crate::block_items::consumes(kind, *component)
                && matches!(entry, PatchEntry::Set(_))
            {
                patch.put(*component, entry.clone());
            }
        }
    }
    // 头颅的名字键是小写的 `custom_name`（`SkullBlockEntity.loadAdditional`），其余是 `CustomName`。
    // A head's name key is the lower-case `custom_name` (`SkullBlockEntity.loadAdditional`);
    // every other block entity uses `CustomName`.
    let name_key = if id == "minecraft:skull" {
        "custom_name"
    } else {
        "CustomName"
    };
    for (key, kind) in [
        (
            name_key,
            mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
        ),
        (
            "lock",
            mc_bamboo_data::registries::data_component_type::LOCK,
        ),
        (
            "patterns",
            mc_bamboo_data::registries::data_component_type::BANNER_PATTERNS,
        ),
        (
            "profile",
            mc_bamboo_data::registries::data_component_type::PROFILE,
        ),
        (
            "note_block_sound",
            mc_bamboo_data::registries::data_component_type::NOTE_BLOCK_SOUND,
        ),
        (
            "sherds",
            mc_bamboo_data::registries::data_component_type::POT_DECORATIONS,
        ),
    ] {
        if let Some(value) = field(tag, key) {
            if key == "lock" && matches!(value, Tag::Compound(entries) if entries.is_empty()) {
                continue;
            }
            let decoded = if key == name_key {
                text::decode(value).map(ComponentValue::CustomName)
            } else {
                components::decode_value(kind, value, 0)
            };
            match decoded {
                Ok(value) => patch.put(kind, PatchEntry::Set(value)),
                Err(error) => problems.push(Problem {
                    at: format!("{pos:?} {key}"),
                    message: error.to_string(),
                }),
            }
        }
    }
    if !patch.entries().is_empty() {
        parts.patch = Some(patch);
    }
}

/// `tryLoadLootTable` 用资源键读取表名，种子按各数值标签的 longValue 转换。
/// `tryLoadLootTable` reads a resource key and converts the seed with the numeric tag's longValue.
fn read_loot_table(entry: &mut ContainerEntry, tag: &Tag) -> bool {
    let Some(Tag::String(raw)) = field(tag, "LootTable") else {
        return false;
    };
    let Ok(name) = mc_bamboo_protocol::components::cursor::parse_identifier(raw) else {
        return false;
    };
    entry.loot_table = Some(name);
    entry.loot_table_seed = match field(tag, "LootTableSeed") {
        Some(Tag::Double(value)) => value.floor() as i64,
        value => value
            .and_then(|tag| mc_bamboo_blocks::archive::tag::java_i64(tag).ok())
            .unwrap_or(0),
    };
    true
}

/// 读一格的容器（唱片机、陶罐）：陶罐可以带战利品表，否则读 `key` 下的那一个物品。
/// 什么都没有时不建条目。
///
/// Read a one-slot container (jukebox, decorated pot): a pot may carry a loot
/// table, otherwise the single stack under `key`. Nothing present means no entry.
fn read_single_item(
    parts: &mut DecodedBlockEntity,
    problems: &mut Vec<Problem>,
    pos: BlockPos,
    tag: &Tag,
    key: &str,
    kind: ContainerKind,
) {
    let mut entry = ContainerEntry::new(kind);
    if kind != ContainerKind::DecoratedPot || !read_loot_table(&mut entry, tag) {
        let Some(item) = field(tag, key) else {
            return;
        };
        match slots::decode_item(item) {
            Ok(stack) if !stack.is_empty() => {
                if let Some(slot) = entry.slots.first_mut() {
                    *slot = stack;
                }
            }
            Ok(_) => return,
            Err(error) => {
                problems.push(Problem {
                    at: format!("{pos:?} {key}"),
                    message: error.to_string(),
                });
                return;
            }
        }
    }
    parts.container = Some(entry);
}

fn container_kind(id: &str) -> Option<ContainerKind> {
    Some(match id {
        "minecraft:chest" | "minecraft:trapped_chest" => ContainerKind::Chest,
        "minecraft:barrel" => ContainerKind::Barrel,
        "minecraft:ender_chest" => ContainerKind::EnderChest,
        "minecraft:shulker_box" => ContainerKind::ShulkerBox,
        "minecraft:hopper" => ContainerKind::Hopper,
        "minecraft:dispenser" => ContainerKind::Dispenser,
        "minecraft:dropper" => ContainerKind::Dropper,
        "minecraft:chiseled_bookshelf" => ContainerKind::ChiseledBookshelf,
        "minecraft:jukebox" => ContainerKind::Jukebox,
        "minecraft:decorated_pot" => ContainerKind::DecoratedPot,
        "minecraft:crafter" => ContainerKind::Crafter,
        "minecraft:shelf" => ContainerKind::Shelf,
        _ => return None,
    })
}

fn put_string(entry: &mut ModeledBlockEntity, key: &str, value: String) {
    entry.put(key, Tag::String(value));
}
fn put_int(entry: &mut ModeledBlockEntity, key: &str, value: i32) {
    entry.put(key, Tag::Int(value));
}
fn put_bool(entry: &mut ModeledBlockEntity, key: &str, value: bool) {
    entry.put(key, Tag::Byte(i8::from(value)));
}
fn string(tag: &Tag, key: &str) -> String {
    match field(tag, key) {
        Some(Tag::String(value)) => value.clone(),
        _ => String::new(),
    }
}
fn integer(tag: &Tag, key: &str, default: i32) -> i32 {
    match field(tag, key) {
        Some(Tag::Int(value)) => *value,
        _ => default,
    }
}
fn boolean(tag: &Tag, key: &str, default: bool) -> bool {
    match field(tag, key) {
        Some(Tag::Byte(value)) => *value != 0,
        _ => default,
    }
}
fn tag_position(tag: &Tag) -> Option<(i32, i32, i32)> {
    let x = match field(tag, "x")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    let y = match field(tag, "y")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    let z = match field(tag, "z")? {
        Tag::Int(v) => *v,
        _ => return None,
    };
    Some((x, y, z))
}
fn id_of(tag: &Tag) -> Option<&str> {
    match field(tag, "id") {
        Some(Tag::String(value)) => Some(value),
        _ => None,
    }
}
