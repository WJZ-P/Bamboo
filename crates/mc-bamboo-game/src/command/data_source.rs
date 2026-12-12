//! `/data` 和 `/execute store/if data` 共用的 NBT 数据源。
//!
//! 实体读写走 `mc-bamboo-blocks::archive::entity`（`Entity.saveWithoutId` / `load`），
//! 方块实体走区块存档的单格编解码（`region::block_entity_cell`），
//! storage 是全服一份的 `CommandStorage`：权威副本在 `Global`，按命名空间写进
//! `data/<ns>/command_storage.dat`，开服读回（见 `SaveSession`）。
//!
//! NBT sources shared by `/data` and `/execute store/if data`. Entities use the
//! archive codec, block entities use the single-cell chunk save codec
//! (`region::block_entity_cell`), and command storage lives in `Global` and is persisted per
//! namespace by `SaveSession`.

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_blocks::{
    archive::{read_entity, write_entity, write_entity_tree},
    entity::EntityRow,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;

use crate::{
    command::select::Target,
    global::Global,
    region::{Region, block_entity_cell},
};

/// 三种数据源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Block,
    Entity,
    Storage,
}

/// 一次读写的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub kind: Kind,
    pub block: Option<BlockPos>,
    pub entity: Option<Target>,
    pub storage: Option<String>,
}

/// 官方 `CommandStorage`：按命名空间分文件，每个文件存该命名空间下所有路径的
/// 复合标签。每个命名空间单独标脏，存盘时只写改过的文件。
///
/// Official `CommandStorage`: one saved-data file per namespace, holding every
/// path's compound. Each namespace is dirtied separately and only dirty files
/// are written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandStorage {
    /// 写时复制：发布全局快照只是多一个引用，写的时候才复制（用户决定 2026-11-28 第 3 条）。
    ///
    /// Copy on write: publishing the global snapshot only adds a reference, and a write
    /// copies (user decision 2026-11-28, item 3).
    tags: std::sync::Arc<BTreeMap<String, Tag>>,
    dirty: std::sync::Arc<BTreeSet<String>>,
}

impl CommandStorage {
    /// 两份是不是同一份数据（没有被写过）。
    ///
    /// Whether two copies still share the same data (neither was written).
    pub(crate) fn shares(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.tags, &other.tags)
            && std::sync::Arc::ptr_eq(&self.dirty, &other.dirty)
    }

    pub fn get(&self, id: &str) -> Tag {
        self.tags
            .get(id)
            .cloned()
            .unwrap_or_else(|| Tag::Compound(Vec::new()))
    }

    pub fn set(&mut self, id: &str, tag: Tag) {
        let namespace = id
            .split_once(':')
            .map_or("minecraft", |(ns, _)| ns)
            .to_owned();
        let tags = std::sync::Arc::make_mut(&mut self.tags);
        if matches!(&tag, Tag::Compound(entries) if entries.is_empty()) {
            tags.remove(id);
        } else {
            tags.insert(id.to_owned(), tag);
        }
        std::sync::Arc::make_mut(&mut self.dirty).insert(namespace);
    }

    /// 官方 `SavedDataStorage.readSavedData`：从磁盘读回来的 `contents` 套进运行时表。
    /// 整份坏数据作废（官方 `resultOrPartial` 返回空），不静默丢单条。
    pub fn load_namespace(&mut self, namespace: &str, tag: &Tag) {
        let Tag::Compound(entries) = tag else {
            return;
        };
        let Some((_, Tag::Compound(contents))) = entries.iter().find(|(k, _)| k == "contents")
        else {
            return;
        };
        for (path, value) in contents {
            if !matches!(value, Tag::Compound(_)) || path.contains('/') || path.contains('.') {
                return;
            }
        }
        let tags = std::sync::Arc::make_mut(&mut self.tags);
        for (path, value) in contents {
            tags.insert(format!("{namespace}:{path}"), value.clone());
        }
    }

    /// 没有任何内容的命名空间：官方删掉空 container 的键，文件里留一份空
    /// `contents`；Bamboo 显式写空文件，重启读回来仍是空。
    pub fn namespaces(&self) -> Vec<String> {
        let mut out: BTreeSet<String> = self
            .tags
            .keys()
            .map(|id| {
                id.split_once(':')
                    .map_or("minecraft", |(ns, _)| ns)
                    .to_owned()
            })
            .collect();
        out.extend(self.dirty.iter().cloned());
        out.into_iter().collect()
    }

    pub fn namespace_tag(&self, namespace: &str) -> Tag {
        let entries: Vec<_> = self
            .tags
            .iter()
            .filter(|(id, _)| id.split_once(':').map_or("minecraft", |(ns, _)| ns) == namespace)
            .map(|(id, tag)| {
                let path = id.split_once(':').map_or(id.as_str(), |(_, p)| p);
                (path.to_owned(), tag.clone())
            })
            .collect();
        Tag::Compound(vec![("contents".to_owned(), Tag::Compound(entries))])
    }
}

/// 官方 `DataAccessor.getData()`：整条复合标签。
#[cfg(test)]
pub(crate) fn read(global: &Global, region: &Region, source: &Source) -> Result<Tag, &'static str> {
    read_with(&global.command_storage, region, source)
}

/// 实体在拿着它的那一份里读（命令看得到几个维度时）。
///
/// Read an entity from the share holding it (when a command sees
/// several dimensions).
pub(crate) fn read_in(
    global: &Global,
    world: &impl crate::command::command_world::Dims,
    source: &Source,
) -> Result<Tag, &'static str> {
    read_with(&global.command_storage, world, source)
}

/// 同 [`read_view`]，实体在拿着它的那一份里读。
///
/// Like [`read_view`], reading an entity from the share holding it.
pub(crate) fn read_view_in(
    world: &impl crate::command::command_world::Dims,
    source: &Source,
) -> Result<Tag, &'static str> {
    read_with(&world.here().global.command_storage, world, source)
}

/// 同 [`write`]，实体写进拿着它的那一份。
///
/// Like [`write`], writing an entity into the share holding it.
pub(crate) fn write_in(
    global: &mut Global,
    world: &mut impl crate::command::command_world::Dims,
    source: &Source,
    tag: &Tag,
) -> Result<(), &'static str> {
    write(global, world, source, tag)
}

/// 读写这个来源的那一份：实体看拿着它的，方块看当前维度。
///
/// The share a source reads from: the holder for an entity, the current one for a block.
fn holder<'a>(world: &'a impl crate::command::command_world::Dims, source: &Source) -> &'a Region {
    match source.entity {
        Some(entity) if source.kind == Kind::Entity => world.holder(entity),
        _ => world.here(),
    }
}

/// 只有 `GlobalView` 的来源（`/execute if data` 在岛上跑）用这一份只读快照。
pub(crate) fn read_view(
    view: &crate::global::GlobalView,
    region: &Region,
    source: &Source,
) -> Result<Tag, &'static str> {
    read_with(&view.command_storage, region, source)
}

/// 两种读法共用：命令存储从给定的那一份读（权威的或者快照里的），方块和实体从岛上读。
/// 以前权威那一路为了读存储要先建一整份全局快照。
///
/// Shared by both readers: the command storage comes from the given copy (authoritative
/// or the snapshot's), blocks and entities from the island. The authoritative path used
/// to build a whole global snapshot just to read the storage.
fn read_with(
    storage: &CommandStorage,
    world: &impl crate::command::command_world::Dims,
    source: &Source,
) -> Result<Tag, &'static str> {
    let region = holder(world, source);
    match source.kind {
        Kind::Storage => Ok(storage.get(source.storage.as_deref().unwrap_or(""))),
        Kind::Entity => {
            let target = source.entity.ok_or("command.failed")?;
            match target {
                // 官方玩家也能 `get`（`NbtPredicate.getEntityTagToCompare`），写回才报错。
                // Vanilla can `get` a player (`NbtPredicate.getEntityTagToCompare`); only
                // writing back is an error.
                Target::Player(id) => region
                    .players
                    .get(&id)
                    .map(|p| {
                        let mut data = crate::player_save::runtime_player_data(p);
                        data.ender_pearls = world
                            .shares()
                            .flat_map(|region| crate::ender_pearl::local_tags(region, p))
                            .collect();
                        crate::player_save::comparison_tag(p, data)
                    })
                    .ok_or("argument.entity.notfound.entity"),
                Target::World(uid) => {
                    let root = entity_row(region, uid).ok_or("argument.entity.notfound.entity")?;
                    entity_tree(region, &root)
                }
            }
        }
        Kind::Block => {
            let pos = source.block.ok_or("command.failed")?;
            block_entity_tag(region, pos)
        }
    }
}

/// 官方 `DataAccessor.setData()`：把整条复合标签写回去。
pub(crate) fn write(
    global: &mut Global,
    world: &mut impl crate::command::command_world::Dims,
    source: &Source,
    tag: &Tag,
) -> Result<(), &'static str> {
    let Tag::Compound(_) = tag else {
        return Err("command.failed");
    };
    match source.kind {
        Kind::Storage => {
            global
                .command_storage
                .set(source.storage.as_deref().unwrap_or(""), tag.clone());
            Ok(())
        }
        Kind::Entity => match source.entity.ok_or("command.failed")? {
            // 官方 `EntityDataAccessor.setData` 对玩家抛 `commands.data.entity.invalid`。
            Target::Player(_) => Err("commands.data.entity.invalid"),
            Target::World(uid) => {
                let target = Target::World(uid);
                let region = world.holder(target);
                let row = entity_row(region, uid).ok_or("argument.entity.notfound.entity")?;
                let tag = keep_identity(tag, &row);
                let previous = super::text::display::text(&row);
                let mut rebuilt = read_entity(&tag, uid)
                    .map_err(|_| "command.failed")?
                    .unwrap_or_else(|| row.clone());
                if let Some(previous) = previous {
                    let input = mc_bamboo_blocks::archive::field(&tag, "text");
                    if input
                        .and_then(mc_bamboo_protocol::components::text::checked_component)
                        .is_none()
                    {
                        super::text::display::swap_text(&mut rebuilt, previous.clone());
                    } else if super::text::display::needs_resolution(&rebuilt) {
                        super::text::display::resolve(
                            world,
                            &mut rebuilt,
                            previous.clone(),
                            region.dim,
                            |pos| block_entity_tag(region, pos).ok(),
                        );
                    }
                }
                let region = world.holder_mut(target);
                crate::ender_pearl::reload_owner(region, &row, &mut rebuilt);
                let mut rebuilt = rebuilt.into_entity();
                rebuilt.id = uid;
                let position = rebuilt.position;
                let mut splash = false;
                region.entities.with_mut(uid, |live| {
                    // 官方 `Entity.load` 不碰骑乘关系：载具、乘客（含坐着的玩家）和上下车
                    // 冷却都原样留着，存档里的 `Passengers` 也不读。
                    // Vanilla `Entity.load` leaves riding alone: the vehicle, the
                    // passengers (seated players included) and the boarding cooldown
                    // stay, and the saved `Passengers` is not read.
                    let vehicle = live.vehicle;
                    let cooldown = live.boarding_cooldown;
                    let passengers = std::mem::take(&mut live.passengers);
                    if let mc_bamboo_blocks::entity::EntityKind::Decor(before) = &live.kind
                        && let Some(after) = rebuilt.decor_mut()
                    {
                        after.push_generation = before.push_generation;
                    }
                    splash = mc_bamboo_blocks::entity::mob::slime::restore_live_resize(
                        live,
                        &mut rebuilt,
                    );
                    *live = rebuilt;
                    live.vehicle = vehicle;
                    live.boarding_cooldown = cooldown;
                    live.passengers = passengers;
                });
                if splash {
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    world.game_event_with_entity(
                        mc_bamboo_blocks::game_event::GameEvent::Splash,
                        position,
                        Some(uid),
                        None,
                    );
                    let effects = world.into_effects();
                    crate::interaction::send_effects(region, None, &effects);
                }
                if position != row.public.position {
                    let old_chunk = row.public.chunk_position();
                    let chunk = BlockPos::containing(position).chunk();
                    region.dirty.mark_entities(old_chunk);
                    region.dirty.mark_entities(chunk);
                    if chunk != old_chunk && !region.chunks.is_loaded(chunk) {
                        region.entity_data_moves.insert(uid);
                    }
                }
                // 展示实体：官方 `readAdditionalSaveData` 每次都强制把插值开始置脏。
                // Displays: vanilla `readAdditionalSaveData` always forces the
                // interpolation start dirty.
                if let Some(mc_bamboo_blocks::entity::KindPublic::Decor(data)) = region
                    .entities
                    .public_at(uid)
                    .map(|public| public.kind.clone())
                {
                    region.entity_tracking.force_reload_dirty(uid, &data);
                }
                Ok(())
            }
        },
        Kind::Block => {
            let pos = source.block.ok_or("command.failed")?;
            block_entity_cell::set_data(world.here_mut(), pos, tag).map_err(cell_error)
        }
    }
}

/// 官方 `EntityDataAccessor.setData`：`Entity.load` 不读 `id`，读完再 `setUUID` 换回原来的
/// UUID。这里把合并后的标签里这两项换成实体现在的值再读，种类和 UUID 都改不掉。
///
/// Vanilla `EntityDataAccessor.setData`: `Entity.load` ignores `id` and the UUID is
/// restored with `setUUID` afterwards. Put the entity's current values of both
/// into the merged tag before reading, so neither the type nor the UUID changes.
fn keep_identity(tag: &Tag, row: &EntityRow) -> Tag {
    let (Tag::Compound(entries), Ok(original)) = (tag, write_entity(row)) else {
        return tag.clone();
    };
    let mut entries = entries.clone();
    for key in ["id", "UUID"] {
        entries.retain(|(name, _)| name != key);
        if let Some(value) = mc_bamboo_blocks::archive::field(&original, key) {
            entries.push((key.to_owned(), value.clone()));
        }
    }
    Tag::Compound(entries)
}

/// 用执行期的实体编解码预测字面量写入的落点区块。
/// Predict the landing chunk for a literal write using the execution-time entity codec.
pub(super) fn position_after_edit(
    region: &Region,
    uid: i32,
    edit: &super::data::LiteralEntityEdit<'_>,
) -> Option<mc_bamboo_core::ChunkPos> {
    let row = entity_row(region, uid)?;
    let mut tag = entity_tree(region, &row).ok()?;
    if !edit.apply(&mut tag) {
        return None;
    }
    let rebuilt = read_entity(&keep_identity(&tag, &row), uid).ok()??;
    Some(rebuilt.public.chunk_position())
}

/// 载具和乘客使用同一棵存档树。Save the root and its passengers together.
pub(super) fn entity_tree(region: &Region, row: &EntityRow) -> Result<Tag, &'static str> {
    write_entity_tree(row, &|uid| entity_row(region, uid)).map_err(|_| "command.failed")
}

/// 选择器的根不带类型 ID，嵌套的乘客仍带 ID。
/// The selector root omits its type id; passengers retain theirs.
pub(super) fn selector_entity_tag(region: &Region, row: &EntityRow) -> Option<Tag> {
    let mut tag = entity_tree(region, row).ok()?;
    if let Tag::Compound(entries) = &mut tag {
        entries.retain(|(name, _)| name != "id");
    }
    Some(tag)
}

fn entity_row(region: &Region, uid: i32) -> Option<EntityRow> {
    let row = region.entities.row_of(uid)?;
    region.entities.row_at(row).cloned()
}

/// 官方 `BlockDataAccessor.getData`：这一格方块实体按存档编码读出来的整条标签。
/// 文本组件 `nbt` 的 `block` 来源也读这一份。
///
/// Vanilla `BlockDataAccessor.getData`: the whole tag of this cell's block entity,
/// encoded by the save codec. The `block` source of the `nbt` text component reads it too.
pub(crate) fn block_entity_tag(region: &Region, pos: BlockPos) -> Result<Tag, &'static str> {
    block_entity_cell::read(region, pos).map_err(cell_error)
}

fn cell_error(error: block_entity_cell::CellError) -> &'static str {
    match error {
        block_entity_cell::CellError::NotABlockEntity => "commands.data.block.invalid",
        block_entity_cell::CellError::Codec(_) => "command.failed",
    }
}

/// 给 `Region` 里放一个能存数据的容器，供测试和 `/data` 的方块目标使用。
#[cfg(test)]
pub(crate) fn put_test_chest(region: &mut Region, pos: BlockPos) {
    region.chunks.set_block(pos, mc_bamboo_data::blocks::CHEST);
    region.containers.insert(
        pos,
        crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest),
    );
}
