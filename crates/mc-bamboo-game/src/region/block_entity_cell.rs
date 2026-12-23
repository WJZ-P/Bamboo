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
//! 写回后整条新标签（去掉 `keepPacked`）成为这一格原样保留的条目，和读盘一样按 D9
//! 合并：编解码建模的键由运行时状态覆盖，其余的键原样带着。Bamboo 编解码没建模的
//! 官方键（可疑沙子 `item` 之类）只靠原样保留落盘，按「编解码认不认识」筛键会把它们丢掉。代价：官方
//! `loadAdditional` 不读的垃圾键会留在 `/data get` 和存档里（官方丢掉）。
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
//! After a write the whole new tag (without `keepPacked`) becomes the preserved entry
//! of the cell and merges under D9 like a disk load: modeled keys are overridden by the
//! runtime state and every other key is carried as is. Official keys the codec does not
//! model (such as suspicious sand `item`) reach the save only through that
//! preservation, and filtering keys by whether the codec models them loses those. The cost: junk keys vanilla `loadAdditional` ignores
//! stay visible in `/data get` and the save (vanilla drops them).

use mc_bamboo_blocks::{BlockState, ChunkRedstone};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{components::ComponentPatch, item::ItemStack};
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
pub(crate) const METADATA: [&str; 4] = ["id", "x", "y", "z"];

/// 一格已加载方块实体的只读视图。借 region 的表，不克隆整柱。
/// A read-only view of one loaded cell, borrowing the region tables without cloning the column.
struct RegionCell<'a> {
    live: Option<&'a dyn mc_bamboo_blocks::BlockEntity>,
    container: Option<&'a ContainerEntry>,
    item: Option<&'a ComponentPatch>,
    command: Option<&'a CommandBlockData>,
    book: Option<&'a Book>,
    chunk: &'a Chunk,
    redstone: ChunkRedstone,
}

impl<'a> RegionCell<'a> {
    fn new(region: &'a Region, pos: BlockPos) -> Self {
        Self {
            live: region.block_entities.find_dyn(pos),
            container: region.containers.get(&pos),
            item: region.block_items.get(&pos),
            command: region.command_blocks.get(&pos),
            book: region.lecterns.books.get(&pos),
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

    fn live_additional(&self, _pos: BlockPos) -> Option<Result<Vec<(String, Tag)>, String>> {
        let live = self.live?;
        Some(
            mc_bamboo_blocks::archive::write_block_entity_additional(live).map_err(|error| error.0),
        )
    }

    fn redstone(&self) -> &ChunkRedstone {
        &self.redstone
    }

    fn container(&self, _pos: BlockPos) -> Option<&ContainerEntry> {
        self.container
    }

    fn block_item(&self, _pos: BlockPos) -> Option<&ComponentPatch> {
        self.item
    }

    fn command_block(&self, _pos: BlockPos) -> Option<&CommandBlockData> {
        self.command
    }

    fn book(&self, _pos: BlockPos) -> Option<&Book> {
        self.book
    }
}

/// 工作站执行时，自己的活实例暂时不在位置表里。
/// While ticking, the machine is temporarily absent from the position map.
pub(crate) fn read_during_tick(
    level: &crate::interaction::level::RegionLevel<'_>,
    machine: &dyn mc_bamboo_blocks::BlockEntity,
    pos: BlockPos,
) -> Option<Tag> {
    let state = BlockState(level.chunks.block(pos)?);
    let name = state.block().block_entity_type.and_then(kinds::name_of)?;
    let live = if machine.pos() == pos {
        Some(machine)
    } else {
        level.block_entities.find_dyn(pos)
    };
    let cell = RegionCell {
        live,
        container: level.containers.get(&pos),
        item: level.block_items.get(&pos),
        command: level.command_blocks.get(&pos),
        book: level.lecterns.books.get(&pos),
        chunk: level.chunks.chunk(pos.chunk()),
        redstone: level
            .redstone
            .snapshot_chunk(pos.chunk(), level.loot_global.time.0),
    };
    read_parts(&cell, pos, name).ok()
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
    read_parts(&cell, pos, name)
}

/// 方块逻辑已分借岛的表时，用同一个存档编码器取得战利品来源。
/// Use the same archive encoder while block logic holds the split island tables.
pub(crate) fn read_for_drops(
    level: &crate::interaction::level::RegionLevel<'_>,
    state: BlockState,
    pos: BlockPos,
) -> Option<Tag> {
    let name = kinds::name_of(state.block().block_entity_type?)?;
    level.chunks.block(pos)?;
    let cell = RegionCell {
        live: level.block_entities.find_dyn(pos),
        container: level.containers.get(&pos),
        item: level.block_items.get(&pos),
        command: level.command_blocks.get(&pos),
        book: level.lecterns.books.get(&pos),
        chunk: level.chunks.chunk(pos.chunk()),
        redstone: level
            .redstone
            .snapshot_chunk(pos.chunk(), level.loot_global.time.0),
    };
    read_parts(&cell, pos, name).ok()
}

/// 只有饰纹陶罐既能被投射物击碎，又有方块实体。它不使用红石记忆和讲台书。
/// Only decorated pots both break on impact and have a block entity. They need no redstone memory or lectern book.
pub(crate) fn projectile_pot(
    level: &crate::interaction::level::RegionLevel<'_>,
    pos: BlockPos,
) -> Option<Tag> {
    if !BlockState(level.chunks.block(pos)?).is(mc_bamboo_data::blocks::DECORATED_POT) {
        return None;
    }
    let cell = RegionCell {
        live: level.block_entities.find_dyn(pos),
        container: level.containers.get(&pos),
        item: level.block_items.get(&pos),
        command: None,
        book: None,
        chunk: level.chunks.chunk(pos.chunk()),
        redstone: ChunkRedstone::default(),
    };
    read_parts(&cell, pos, "minecraft:decorated_pot").ok()
}

/// 从尚未交付的柱或活区块读出同一份带元数据的标签。
///
/// Read identical full metadata from a pending column or a live region.
pub(super) fn read_parts(
    cell: &impl BlockEntityParts,
    pos: BlockPos,
    name: &str,
) -> Result<Tag, CellError> {
    let mut problems = Vec::new();
    let entry = encode_block_entity(cell, pos.chunk(), pos, name, &mut problems)
        .map_err(|error| CellError::Codec(error.to_string()))?;
    let raw = preserved(cell.chunk(), pos, name)
        .map(std::slice::from_ref)
        .unwrap_or_default();
    let merged = merge_block_entities(vec![entry], raw, &[name])
        .map_err(|error| CellError::Codec(error.to_string()))?;
    let Some(Tag::Compound(mut entries)) = merged.into_iter().next() else {
        return Err(CellError::Codec("merge produced no entry".to_owned()));
    };
    // `keepPacked` 是区块存盘时才写的键，`saveWithFullMetadata` 没有。
    // `keepPacked` belongs to chunk saves only; `saveWithFullMetadata` has none.
    entries.retain(|(key, _)| key != "keepPacked");
    Ok(Tag::Compound(entries))
}

/// 官方 `BlockDataAccessor.setData`：`loadWithComponents`（[`write`]）→ `setChanged`
/// （存档脏标记，再给比较器发 `updateNeighbourForOutputSignal`）→ `sendBlockUpdated`
/// （[`write`] 已经记下这一格的方块变化）。所有方块实体都走这一条，不只命令方块。
///
/// Vanilla `BlockDataAccessor.setData`: `loadWithComponents` ([`write`]) → `setChanged`
/// (save dirty mark, then `updateNeighbourForOutputSignal` for comparators) →
/// `sendBlockUpdated` ([`write`] already recorded the block change). Every block entity
/// takes this path, not just command blocks.
pub(crate) fn set_data(region: &mut Region, pos: BlockPos, tag: &Tag) -> Result<(), CellError> {
    write(region, pos, tag)?;
    set_changed(region, pos);
    Ok(())
}

/// 整条标签按读盘规则解回运行时状态（官方 `loadWithComponents`），并刷新发给客户端的
/// update tag。不 `setChanged`：`/place` 的模板和结构只 `loadWithComponents`，
/// `/data` 用 [`set_data`]。
///
/// Decode the whole tag into runtime state with the disk-load rules (vanilla
/// `loadWithComponents`) and refresh the client update tag. No `setChanged`: `/place`
/// templates and structures only `loadWithComponents`; `/data` uses [`set_data`].
pub(crate) fn write(region: &mut Region, pos: BlockPos, tag: &Tag) -> Result<(), CellError> {
    let name = type_name(region, pos).ok_or(CellError::NotABlockEntity)?;
    let Tag::Compound(entries) = tag else {
        return Err(CellError::Codec(
            "block entity data must be a compound".to_owned(),
        ));
    };
    let state = BlockState(region.chunks.block(pos).unwrap_or(0));
    let mut incoming = with_metadata(entries, name, pos);
    if name == "minecraft:structure_block" {
        let mode = crate::structure_editor::normalize(&mut incoming, state);
        crate::structure_editor::sync_mode(region, pos, &mode);
    }
    // Bamboo 的读盘工厂遇到坏值整条报错（官方 `loadAdditional` 多数只丢那一项）。
    // 这时不动这一格：换上「没有活实例」会让熔炉之类连物品一起消失，存盘再写成默认值。
    // Bamboo's disk factory fails the whole entry on a bad value where vanilla
    // `loadAdditional` mostly drops that one field. Leave the cell untouched then:
    // installing "no live entity" would lose a furnace's items and save the defaults.
    if let Err(error) = mc_bamboo_blocks::archive::create_block_entity(name, pos, state, &incoming)
    {
        return Err(CellError::Codec(error.0));
    }
    let mut problems = Vec::new();
    let decoded = decode_block_entity(name, pos, state, &incoming, &mut problems);
    let was_automatic = crate::command_block::automatic_at(region, pos);
    install(region, pos, name, &incoming, decoded);
    // 命令方块的 `loadAdditional` 在世界里还会 `setAutomatic`，见 `command_block::after_load`。
    // A command block's `loadAdditional` also runs `setAutomatic` in a world, see
    // `command_block::after_load`.
    crate::command_block::after_load(region, pos, was_automatic);
    // 整条新标签成为原样保留的条目：存盘和下一次读按 D9 合并，建模的键由运行时状态覆盖。
    // The whole new tag becomes the preserved entry; saves and later reads merge it
    // under D9, with modeled keys overridden by the runtime state.
    region.chunks.set_preserved_block_entity(pos, incoming);
    refresh_client(region, pos, name);
    region.dirty.mark(pos.chunk());
    Ok(())
}

/// 官方带 `UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS` 换掉方块时 `removeBlockEntity` 的那一半：
/// 不掉东西，这一格在游戏层几张表里的内容全部扔掉，还开着它的菜单关掉（官方的 `stillValid`
/// 认的是那个方块实体对象，同一格再放一个同种的也不算）。活实例、告示牌、update tag 和红石记忆
/// 随后由写方块的一方去掉，存档脏标记也由它记。
///
/// The `removeBlockEntity` half of vanilla replacing a block with
/// `UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`: nothing drops, everything this cell holds in the game
/// tables goes away, and menus still open on it close (vanilla's `stillValid` checks that very
/// block entity object, so another of the same kind in the cell does not count). The block write
/// that follows removes the live instance, sign, update tag and redstone memory, and marks the
/// chunk dirty.
pub(crate) fn discard(region: &mut Region, pos: BlockPos) {
    region.containers.remove(&pos);
    region.block_items.remove(&pos);
    region.command_blocks.remove(&pos);
    region.lecterns.books.remove(&pos);
    crate::menu::block_entity_removed(region, pos);
    crate::lectern::block_entity_removed(region, pos);
}

/// 官方 `FallingBlockEntity.tick` 落地放好方块之后的那一段：这一格方块实体
/// `saveWithoutMetadata`，`blockData` 的每个顶层键拷贝过去覆盖（`CompoundTag.put`，
/// 不深合并），再整条 `loadWithComponents`，最后 `setChanged`（存档脏标记，再给
/// 比较器发 `updateNeighbourForOutputSignal`）。这一格没有方块实体时什么也不做；
/// 解码失败时官方只记日志，这一格保持原样，`setChanged` 照走。
///
/// The part of vanilla `FallingBlockEntity.tick` after the block is placed: the cell's
/// `saveWithoutMetadata`, every top-level key of `blockData` copied over it
/// (`CompoundTag.put`, no deep merge), the whole tag through `loadWithComponents`, then
/// `setChanged` (save dirty mark and `updateNeighbourForOutputSignal` for comparators).
/// Nothing happens without a block entity; on a decode failure vanilla only logs, the
/// cell stays as it was and `setChanged` still runs.
pub(crate) fn merge_falling_block_data(region: &mut Region, pos: BlockPos, data: &Tag) {
    let Tag::Compound(incoming) = data else {
        return;
    };
    let Ok(Tag::Compound(mut entries)) = read(region, pos) else {
        return;
    };
    // `saveWithoutMetadata`：不带 `id` 和坐标。
    // `saveWithoutMetadata`: without `id` and the coordinates.
    entries.retain(|(key, _)| !METADATA.contains(&key.as_str()));
    for (key, value) in incoming {
        match entries.iter_mut().find(|(existing, _)| existing == key) {
            Some(entry) => entry.1 = value.clone(),
            None => entries.push((key.clone(), value.clone())),
        }
    }
    let _ = write(region, pos, &Tag::Compound(entries));
    set_changed(region, pos);
}

/// 官方 `BlockEntity.setChanged(level, pos, state)`：`blockEntityChanged`（存档脏标记），
/// 方块不是空气时 `updateNeighbourForOutputSignal`。
///
/// Vanilla `BlockEntity.setChanged(level, pos, state)`: `blockEntityChanged` (save dirty
/// mark), then `updateNeighbourForOutputSignal` unless the block is air.
pub(crate) fn set_changed(region: &mut Region, pos: BlockPos) {
    region.dirty.mark(pos.chunk());
    let state = BlockState(region.chunks.block(pos).unwrap_or(0));
    // 只有旁边真有比较器时才通知：比较器读容器会先解包战利品表，没有比较器时官方
    // 不读，`LootTable` 要原样留着。
    // Notify only when a comparator is really there: its read unpacks the loot table,
    // and without one vanilla reads nothing, so `LootTable` stays as it is.
    if !state.is_air() && comparator_watches(region, pos) {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.update_neighbour_for_output_signal(pos, state.block());
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// `updateNeighbourForOutputSignal` 会通知到的比较器：水平四个方向紧挨着的，或者隔着
/// 一格红石导体的。
///
/// The comparators `updateNeighbourForOutputSignal` reaches: directly beside in the four
/// horizontal directions, or one block further behind a redstone conductor.
fn comparator_watches(region: &Region, pos: BlockPos) -> bool {
    use mc_bamboo_core::Direction;
    let at = |pos: BlockPos| BlockState(region.chunks.block(pos).unwrap_or(0));
    Direction::HORIZONTAL.into_iter().any(|direction| {
        let next = pos.relative(direction);
        let state = at(next);
        state.is(mc_bamboo_data::blocks::COMPARATOR)
            || (state.is_redstone_conductor()
                && at(next.relative(direction)).is(mc_bamboo_data::blocks::COMPARATOR))
    })
}

/// 这一格原样保留的读盘条目，类型不符的不算。
/// The preserved disk entry of this cell, ignoring one with another type.
pub(crate) fn preserved<'a>(chunk: &'a Chunk, pos: BlockPos, name: &str) -> Option<&'a Tag> {
    let tag = chunk.preserved_block_entity(
        pos.x.rem_euclid(16) as usize,
        pos.y,
        pos.z.rem_euclid(16) as usize,
    )?;
    matches!(field(tag, "id"), Some(Tag::String(id)) if id == name).then_some(tag)
}

/// 元数据按这一格的真实类型和坐标重写：官方 `loadWithComponents` 不读它们，
/// `saveMetadata` 总是写真实值。`keepPacked` 只属于存盘，也不留。
/// Rewrite the metadata with this cell's real type and position: vanilla
/// `loadWithComponents` ignores them and `saveMetadata` always writes the real values.
/// The save-only `keepPacked` is dropped too.
pub(crate) fn with_metadata(entries: &[(String, Tag)], name: &str, pos: BlockPos) -> Tag {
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

/// 用解码结果换掉这一格的运行时状态，和区块读盘后的样子一致。
/// Replace this cell's runtime state with the decoded parts, as after a disk load.
fn install(
    region: &mut Region,
    pos: BlockPos,
    name: &str,
    incoming: &Tag,
    decoded: DecodedBlockEntity,
) {
    // 官方 `setData` 在原来的方块实体上重读，监听者身份和登记先后都不变；这里换掉活实例，
    // 监听表按新实例对齐：已经登记的监听者原地留着，不是监听者的注销。
    // Vanilla `setData` reloads the existing block entity, so its listener
    // status and registration order stay; here the live instance is swapped, so
    // the table follows it: a registered listener keeps its place, a
    // non-listener is unregistered.
    match decoded.live {
        Some(live) => {
            if mc_bamboo_blocks::game_event::registry::is_listener(&*live) {
                region.game_event_listeners.add_block_entity(&*live);
            } else {
                region.game_event_listeners.remove_block_entity(pos);
            }
            region.block_entities.insert(live);
        }
        None => {
            region.game_event_listeners.remove_block_entity(pos);
            region.block_entities.remove(pos);
        }
    }
    install_container(region, pos, decoded.container);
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
        // 这一格已经在世界里，官方 `loadAdditional` 这时会展开 `allow_op_features` 告示牌的行。
        // The cell is in the world, so vanilla `loadAdditional` resolves an
        // `allow_op_features` sign's lines now.
        crate::sign::resolve_op_lines(region, pos);
    }
}

/// 容器表：解码出条目时原地换掉槽位和战利品表，保留开合人数这些运行时字段。
/// 没解出条目（空的唱片机 / 陶罐、清空的容器）就去掉这一格的条目：存盘把没有条目
/// 当成空容器写。有人开着的只清内容，人数留着。
/// Container table: a decoded entry replaces slots and loot table in place, keeping
/// runtime fields such as the open count. No decoded entry (an empty jukebox or pot, a
/// cleared container) removes the cell's entry; saves write a missing entry as empty. One that
/// someone has open is only emptied and keeps its count.
fn install_container(region: &mut Region, pos: BlockPos, decoded: Option<ContainerEntry>) {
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
        None => match region.containers.get_mut(&pos) {
            Some(live) if live.kind == ContainerKind::EnderChest => {}
            Some(live) if live.open_count > 0 => {
                live.slots.fill(ItemStack::empty());
                live.loot_table = None;
                live.loot_table_seed = 0;
            }
            _ => {
                region.containers.remove(&pos);
            }
        },
    }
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

/// 供 `entity-oracle` 对拍：在只有一层石头的小世界里用 `/summon` 生成一个下落方块
/// （`nbt` 是命令里的 NBT 原文），一刻一刻跑实体阶段直到它没了，返回 `land` 那一格的
/// 方块状态和方块实体 `saveWithFullMetadata`（没有方块实体时是 `None`），以及下落方块
/// 是否已经消失。
///
/// For the `entity-oracle` comparison: summon a falling block with `/summon` (`nbt` is
/// the command's NBT text) above a single stone layer, run the entity phase tick by tick
/// until it is gone, and return the block state at `land`, its block entity's
/// `saveWithFullMetadata` (`None` without one), and whether the falling block is gone.
#[cfg(feature = "oracle-samples")]
pub fn replay_falling_block_data(
    nbt: &str,
    blocks: &[[i32; 4]],
    land: [i32; 3],
) -> (u32, Option<Tag>, bool) {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

    use crate::{
        global::{GameTime, Global},
        inbound::PlayerId,
        player::Player,
    };

    let mut region = Region::new(2, 20, false);
    let mut global = Global::default();
    global.publish(&mut region);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Witness".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(8.5, 64.0, 8.5),
    );
    player.permission_level = mc_bamboo_command::permission::GAMEMASTERS;
    region.insert_player(player);
    region
        .links
        .add(id, Box::new(crate::boat_facts::Capture::default()));
    for &[x, y, z, state] in blocks {
        region
            .chunks
            .set_block(BlockPos::new(x, y, z), state as u32);
    }
    crate::command::on_command_public(
        &mut global,
        &mut region,
        id,
        &format!("summon minecraft:falling_block 0.5 70 0.5 {nbt}"),
    );
    region.links.flush();
    let falling = |region: &Region| {
        region.entities.ids().into_iter().any(|uid| {
            region.entities.public_at(uid).is_some_and(|public| {
                matches!(
                    public.kind,
                    mc_bamboo_blocks::entity::KindPublic::FallingBlock { .. }
                )
            })
        })
    };
    for tick in 1..=40 {
        if !falling(&region) {
            break;
        }
        region.start_clock(GameTime(tick));
        crate::interaction::run_entity_ticks(0, &mut region, None);
        region.links.flush();
    }
    let pos = BlockPos::new(land[0], land[1], land[2]);
    let state = region.chunks.block(pos).unwrap_or(0);
    (state, read(&region, pos).ok(), !falling(&region))
}
