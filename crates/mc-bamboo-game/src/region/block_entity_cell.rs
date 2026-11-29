//! 一格方块实体按存档编解码读写，`/data block`、`execute store|if data block` 和文本组件
//! `nbt` 的 `block` 来源都走这里。
//!
//! 读：和整柱存盘同一个 [`chunk_content::encode_block_entity`]，再和这一格原样保留的
//! 读盘条目合并，得到官方 `BlockEntity.saveWithFullMetadata` 那一份（存盘才有的
//! `keepPacked` 去掉）。写：官方 `BlockDataAccessor.setData` 是
//! `loadWithComponents` → `setChanged` → `sendBlockUpdated`；这里把整条标签交给和读盘
//! 同一个 [`chunk_content::decode_block_entity`]，按解码结果换掉这一格的活实例、游戏层
//! 四张表和红石记忆，再刷新发给客户端的 update tag、记下方块变化和存档脏标记。
//!
//! 官方 `loadAdditional` 只读自己认识的键，其余的键丢掉，命令仍然成功。Bamboo 的存档
//! 按 D9 原样保留它不认识的键，所以写回时：编解码建模的键、读盘条目里本来就有的键
//! （官方写出来的，认识）留下；这次命令新带进来、编解码又不认识的键丢掉。
//!
//! Single-cell block entity access through the save codec, used by `/data block`,
//! `execute store|if data block` and the `block` source of the `nbt` text component.
//!
//! Reads use the same [`chunk_content::encode_block_entity`] as whole-column saves,
//! merged with the preserved disk entry of this cell: vanilla
//! `BlockEntity.saveWithFullMetadata` without the save-only `keepPacked`. Writes follow
//! vanilla `BlockDataAccessor.setData` (`loadWithComponents`, `setChanged`,
//! `sendBlockUpdated`): the whole tag goes through the disk-load
//! [`chunk_content::decode_block_entity`], the decoded parts replace this cell's live
//! instance, game tables and redstone memory, and the client update tag, block change
//! and save dirty mark follow.
//!
//! Vanilla `loadAdditional` reads only the keys it knows and drops the rest while the
//! command still succeeds. Bamboo saves keep unknown keys under D9, so a write keeps
//! keys the codec models and keys the disk entry already had (written by vanilla, so
//! known), and drops keys this command introduced that the codec does not model.

use mc_bamboo_blocks::{BlockState, ChunkRedstone};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{ComponentPatch, archive::slots};
use mc_bamboo_storage::{
    chunk_content::merge_block_entities,
    chunk_nbt::{decode_sign_content, field},
};
use mc_bamboo_world::chunk::Chunk;

use super::{
    Region,
    chunk_content::{
        BlockEntityParts, DecodedBlockEntity, decode_block_entity, encode_block_entity,
    },
};
use crate::{
    command_block::CommandBlockData,
    container::{ContainerEntry, ContainerKind},
    lectern::Book,
};

/// 元数据键：官方 `saveMetadata` 写的坐标和类型，`loadWithComponents` 不读。
/// Metadata keys written by vanilla `saveMetadata`; `loadWithComponents` ignores them.
const METADATA: [&str; 4] = ["id", "x", "y", "z"];

/// 一格已加载方块实体的只读视图。借 region 的表，不克隆整柱。
/// A read-only view of one loaded cell, borrowing the region tables without cloning the column.
struct RegionCell<'a> {
    region: &'a Region,
    chunk: &'a Chunk,
    redstone: ChunkRedstone,
}

impl<'a> RegionCell<'a> {
    fn new(region: &'a Region, pos: BlockPos) -> Self {
        Self {
            region,
            chunk: region.chunks.chunk(pos.chunk()),
            redstone: region
                .redstone
                .snapshot_chunk(pos.chunk(), region.block_ticks.now()),
        }
    }
}

impl BlockEntityParts for RegionCell<'_> {
    fn chunk(&self) -> &Chunk {
        self.chunk
    }

    fn live_additional(&self, pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        let live = self.region.block_entities.find_dyn(pos)?;
        Some(
            mc_bamboo_blocks::archive::write_block_entity_additional(live).map_err(|error| error.0),
        )
    }

    fn redstone(&self) -> &ChunkRedstone {
        &self.redstone
    }

    fn container(&self, pos: BlockPos) -> Option<&ContainerEntry> {
        self.region.containers.get(&pos)
    }

    fn block_item(&self, pos: BlockPos) -> Option<&ComponentPatch> {
        self.region.block_items.get(&pos)
    }

    fn command_block(&self, pos: BlockPos) -> Option<&CommandBlockData> {
        self.region.command_blocks.get(&pos)
    }

    fn book(&self, pos: BlockPos) -> Option<&Book> {
        self.region.lecterns.books.get(&pos)
    }
}

/// 读写失败：这一格没有方块实体（`commands.data.block.invalid`），或者编解码出错。
/// A failed access: no block entity here, or the codec failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellError {
    NotABlockEntity,
    Codec(String),
}

/// 这一格的方块实体类型名，没有方块实体（或区块没加载）时是 `None`。
/// The block entity type name of this cell, `None` without one or when unloaded.
pub(crate) fn type_name(region: &Region, pos: BlockPos) -> Option<&'static str> {
    let state = region.chunks.block(pos)?;
    BlockState(state)
        .block()
        .block_entity_type
        .and_then(kinds::name_of)
}

/// 官方 `BlockDataAccessor.getData`：`saveWithFullMetadata`。
/// Vanilla `BlockDataAccessor.getData`: `saveWithFullMetadata`.
pub(crate) fn read(region: &Region, pos: BlockPos) -> Result<Tag, CellError> {
    let name = type_name(region, pos).ok_or(CellError::NotABlockEntity)?;
    let cell = RegionCell::new(region, pos);
    let mut problems = Vec::new();
    let entry = encode_block_entity(&cell, pos.chunk(), pos, name, &mut problems)
        .map_err(|error| CellError::Codec(error.to_string()))?;
    let raw: Vec<Tag> = preserved(region, pos).into_iter().cloned().collect();
    let merged = merge_block_entities(vec![entry], &raw, &[name])
        .map_err(|error| CellError::Codec(error.to_string()))?;
    let Some(Tag::Compound(mut entries)) = merged.into_iter().next() else {
        return Err(CellError::Codec("merge produced no entry".to_owned()));
    };
    // `keepPacked` 是区块存盘时才写的键，`saveWithFullMetadata` 没有。
    // `keepPacked` belongs to chunk saves only; `saveWithFullMetadata` has none.
    entries.retain(|(key, _)| key != "keepPacked");
    Ok(Tag::Compound(entries))
}

/// 官方 `BlockDataAccessor.setData`：整条标签按读盘规则解回运行时状态。
/// Vanilla `BlockDataAccessor.setData`: decode the whole tag into runtime state with
/// the disk-load rules.
pub(crate) fn write(region: &mut Region, pos: BlockPos, tag: &Tag) -> Result<(), CellError> {
    let name = type_name(region, pos).ok_or(CellError::NotABlockEntity)?;
    let Tag::Compound(entries) = tag else {
        return Err(CellError::Codec(
            "block entity data must be a compound".to_owned(),
        ));
    };
    let state = BlockState(region.chunks.block(pos).unwrap_or(0));
    let incoming = with_metadata(entries, name, pos);
    let old_keys: Vec<String> = preserved(region, pos)
        .and_then(|tag| match tag {
            Tag::Compound(entries) => Some(entries.iter().map(|(key, _)| key.clone()).collect()),
            _ => None,
        })
        .unwrap_or_default();
    let mut problems = Vec::new();
    let decoded = decode_block_entity(name, pos, state, &incoming, &mut problems);
    install(region, pos, name, &incoming, decoded);
    // 编解码现在建模的键：从刚装好的状态编一遍得到。
    // The keys the codec models now, from encoding the freshly installed state.
    let modeled = {
        let cell = RegionCell::new(region, pos);
        let entry = encode_block_entity(&cell, pos.chunk(), pos, name, &mut problems)
            .map_err(|error| CellError::Codec(error.to_string()))?;
        let mut keys: Vec<String> = entry.fields.into_iter().map(|(key, _)| key).collect();
        keys.extend(entry.omit);
        keys
    };
    let kept = keep_known_keys(&incoming, &modeled, &old_keys);
    region.chunks.set_preserved_block_entity(pos, kept);
    refresh_client(region, pos, name);
    region.dirty.mark(pos.chunk());
    Ok(())
}

/// 这一格原样保留的读盘条目，类型不符的不算。
/// The preserved disk entry of this cell, ignoring one with another type.
fn preserved(region: &Region, pos: BlockPos) -> Option<&Tag> {
    let chunk = region.chunks.chunk(pos.chunk());
    let tag = chunk.preserved_block_entity(
        pos.x.rem_euclid(16) as usize,
        pos.y,
        pos.z.rem_euclid(16) as usize,
    )?;
    matches!(field(tag, "id"), Some(Tag::String(id)) if id == type_name(region, pos).unwrap_or(""))
        .then_some(tag)
}

/// 元数据按这一格的真实类型和坐标重写：官方 `loadWithComponents` 不读它们，
/// `saveMetadata` 总是写真实值。`keepPacked` 只属于存盘，也不留。
/// Rewrite the metadata with this cell's real type and position: vanilla
/// `loadWithComponents` ignores them and `saveMetadata` always writes the real values.
/// The save-only `keepPacked` is dropped too.
fn with_metadata(entries: &[(String, Tag)], name: &str, pos: BlockPos) -> Tag {
    let mut out: Vec<(String, Tag)> = entries
        .iter()
        .filter(|(key, _)| !METADATA.contains(&key.as_str()) && key != "keepPacked")
        .cloned()
        .collect();
    out.push(("id".to_owned(), Tag::String(name.to_owned())));
    out.push(("x".to_owned(), Tag::Int(pos.x)));
    out.push(("y".to_owned(), Tag::Int(pos.y)));
    out.push(("z".to_owned(), Tag::Int(pos.z)));
    Tag::Compound(out)
}

/// 写回存盘要合并的那一份：编解码建模的键、元数据、`components` 和读盘条目原有的键留下，
/// 这次新带进来又没人认识的键丢掉（官方 `loadAdditional` 不读它们）。
/// The entry merged on save: modeled keys, metadata, `components` and keys the disk
/// entry already had stay; keys this write introduced that nobody models are dropped.
fn keep_known_keys(incoming: &Tag, modeled: &[String], old_keys: &[String]) -> Tag {
    let Tag::Compound(entries) = incoming else {
        return incoming.clone();
    };
    Tag::Compound(
        entries
            .iter()
            .filter(|(key, _)| {
                METADATA.contains(&key.as_str())
                    || key == "components"
                    || modeled.contains(key)
                    || old_keys.contains(key)
            })
            .cloned()
            .collect(),
    )
}

/// 用解码结果换掉这一格的运行时状态，和区块读盘后的样子一致。
/// Replace this cell's runtime state with the decoded parts, as after a disk load.
fn install(
    region: &mut Region,
    pos: BlockPos,
    name: &str,
    incoming: &Tag,
    decoded: DecodedBlockEntity,
) {
    match decoded.live {
        Some(live) => region.block_entities.insert(live),
        None => {
            region.block_entities.remove(pos);
        }
    }
    install_container(region, pos, name, incoming, decoded.container);
    match decoded.command_block {
        Some(data) => {
            region.command_blocks.insert(pos, data);
        }
        None => {
            region.command_blocks.remove(&pos);
        }
    }
    match decoded.book {
        Some(book) => {
            region.lecterns.books.insert(pos, book);
        }
        None => {
            region.lecterns.books.remove(&pos);
        }
    }
    match decoded.patch {
        Some(patch) => {
            region.block_items.insert(pos, patch);
        }
        None => {
            region.block_items.remove(&pos);
        }
    }
    region.redstone.forget_block_entity(pos);
    let mut memory = ChunkRedstone::default();
    for entry in decoded.redstone {
        memory.push_archive_entry(entry);
    }
    let now = region.block_ticks.now();
    region.redstone.insert_chunk(memory, now);
    if matches!(name, "minecraft:sign" | "minecraft:hanging_sign") {
        region.chunks.set_sign(pos, decode_sign_content(incoming));
    }
}

/// 容器表：解码出条目时原地换掉槽位和战利品表，保留开合人数这些运行时字段。
/// 读盘不建条目的潜影盒 / 唱片机 / 陶罐，运行中已经有条目时按它们自己的存档键
/// （`Items` / `RecordItem` / `item`）写回那一份，不让玩家看到的物品和存档分家。
/// Container table: a decoded entry replaces slots and loot table in place, keeping
/// runtime fields such as the open count. Shulker boxes, jukeboxes and decorated pots
/// have no entry after a disk load; when one exists at run time it is refilled from
/// their own archive keys so the visible items never diverge from the save.
fn install_container(
    region: &mut Region,
    pos: BlockPos,
    name: &str,
    incoming: &Tag,
    decoded: Option<ContainerEntry>,
) {
    let decoded = decoded.or_else(|| {
        let existing = region.containers.get(&pos)?.kind;
        runtime_only_entry(existing, name, incoming)
    });
    match decoded {
        Some(entry) => match region.containers.get_mut(&pos) {
            Some(live) if live.kind == entry.kind => {
                live.slots = entry.slots;
                live.loot_table = entry.loot_table;
                live.loot_table_seed = entry.loot_table_seed;
            }
            _ => {
                region.containers.insert(pos, entry);
            }
        },
        None => {
            if region
                .containers
                .get(&pos)
                .is_some_and(|live| live.kind != ContainerKind::EnderChest)
            {
                region.containers.remove(&pos);
            }
        }
    }
}

/// 见 [`install_container`]：潜影盒 / 唱片机 / 陶罐的运行时条目按存档键重建。
/// See [`install_container`]: rebuild a run-time entry from the archive keys.
fn runtime_only_entry(kind: ContainerKind, name: &str, tag: &Tag) -> Option<ContainerEntry> {
    let mut entry = ContainerEntry::new(kind);
    let item_key = match (kind, name) {
        (ContainerKind::ShulkerBox, "minecraft:shulker_box") => "Items",
        (ContainerKind::Jukebox, "minecraft:jukebox") => "RecordItem",
        (ContainerKind::DecoratedPot, "minecraft:decorated_pot") => "item",
        _ => return None,
    };
    if kind != ContainerKind::Jukebox
        && let Some(Tag::String(table)) = field(tag, "LootTable")
    {
        entry.loot_table = Some(table.clone());
        entry.loot_table_seed = match field(tag, "LootTableSeed") {
            Some(Tag::Long(seed)) => *seed,
            Some(Tag::Int(seed)) => i64::from(*seed),
            _ => 0,
        };
        return Some(entry);
    }
    match field(tag, item_key) {
        Some(list @ Tag::List(_)) => {
            for item in slots::decode_list(list, kind.slots()).items {
                if let Some(slot) = entry.slots.get_mut(item.slot as usize) {
                    *slot = item.stack;
                }
            }
        }
        Some(item @ Tag::Compound(_)) => {
            if let (Ok(stack), Some(slot)) = (slots::decode_item(item), entry.slots.first_mut()) {
                *slot = stack;
            }
        }
        _ => {}
    }
    Some(entry)
}

/// 官方 `sendBlockUpdated`：重算发给客户端的 update tag，再让广播发方块更新和
/// `block_entity_data`。
/// Vanilla `sendBlockUpdated`: recompute the client update tag, then let the broadcast
/// send the block update and `block_entity_data`.
fn refresh_client(region: &mut Region, pos: BlockPos, name: &str) {
    match name {
        // 营火自己写 update tag 并记方块变化。
        // The campfire writes its own update tag and records the block change.
        "minecraft:campfire" => crate::campfire::write_update_tag(region, pos),
        // 告示牌的 update tag 由广播从告示牌表现编。
        // The sign update tag is encoded by the broadcast from the sign table.
        "minecraft:sign" | "minecraft:hanging_sign" => region.block_changes.changed.push(pos),
        _ => {
            crate::block_items::refresh_update_tag(region, pos);
            region.block_changes.changed.push(pos);
        }
    }
}
