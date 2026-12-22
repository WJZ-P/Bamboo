//! 有物品栏的方块实体：箱子、木桶、末影箱、潜影盒、漏斗、发射器、投掷器、雕纹书架、唱片机、饰纹陶罐和合成器。
//!
//! Block entities with inventories: chests, barrels, ender chests, shulker boxes, hoppers,
//! dispensers, droppers, chiseled bookshelves, jukeboxes, decorated pots and crafters.
//!
//! 内容按方块位置存在 [`Region`] 里，只有世界线程碰它。这里还管官方的开合计数
//! （`ContainerOpenersCounter`）和方块事件的排队；事件本身、潜影盒的盖子和动画都在
//! `mc-bamboo-blocks` 的方块事件队列和方块实体里。菜单和点击在 [`crate::menu`]。

mod table;

pub(crate) use table::Containers;

use std::collections::BTreeSet;

use mc_bamboo_blocks::{
    BlockState, ShulkerBoxEntity, World,
    entity::mob::copper_golem,
    open_lid_box, play_lid_sound, signal_open_count,
    state::{CHEST_TYPE, ChestType, FACING, OPEN},
};
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::{
    BlockAncestor,
    registries::{block_entity_type, entity_type, menu},
    sounds::{self, sound_event},
    tags::block_tags,
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use mc_bamboo_world::store::ChunkStore;

use crate::{
    inbound::PlayerId,
    interaction,
    player::Player,
    region::{Region, RegionTick},
};

/// 官方的 `ContainerOpenersCounter.CHECK_TICK_DELAY`。
const RECHECK_DELAY: u64 = 5;
/// 官方 `stillValidBlockEntity` 和开合计数重查多给的格数。
pub(crate) const CONTAINER_BUFFER: f64 = 4.0;
/// `CopperGolem.getContainerInteractionRange`。
const COPPER_GOLEM_RANGE: f64 = 3.0;

/// 有物品栏的方块。种类决定槽位数、菜单类型和标题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Chest,
    Barrel,
    EnderChest,
    ShulkerBox,
    Hopper,
    Dispenser,
    Dropper,
    ChiseledBookshelf,
    Jukebox,
    DecoratedPot,
    Crafter,
    /// 架子。三格在容器表里，没有菜单。
    ///
    /// A shelf. Three slots live in the container table and it has no menu.
    Shelf,
}

impl ContainerKind {
    /// 方块实体里能放多少格。末影箱的格子在玩家身上。
    pub(crate) const fn slots(self) -> usize {
        match self {
            Self::Hopper => 5,
            Self::Dispenser | Self::Dropper | Self::Crafter => 9,
            Self::EnderChest => 0,
            Self::ChiseledBookshelf => 6,
            Self::Jukebox | Self::DecoratedPot => 1,
            Self::Chest | Self::Barrel | Self::ShulkerBox => 27,
            Self::Shelf => 3,
        }
    }

    /// 菜单注册表 ID。
    pub(crate) const fn menu_type(self) -> i32 {
        match self {
            Self::Chest | Self::Barrel | Self::EnderChest => menu::GENERIC_9X3,
            Self::ShulkerBox => menu::SHULKER_BOX,
            Self::Hopper => menu::HOPPER,
            Self::Dispenser | Self::Dropper => menu::GENERIC_3X3,
            // 这四种官方没有菜单，合成器用 `CrafterMenu`（在 `menu::station` 里打开）。
            //
            // These four have no vanilla menu. A crafter uses `CrafterMenu`, opened in
            // `menu::station`.
            Self::ChiseledBookshelf | Self::Jukebox | Self::DecoratedPot | Self::Shelf => {
                menu::GENERIC_9X1
            }
            Self::Crafter => menu::CRAFTER_3X3,
        }
    }

    /// 没有自定义名字时的标题，官方 `getDefaultName`。
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Chest => "container.chest",
            Self::Barrel => "container.barrel",
            Self::EnderChest => "container.enderchest",
            Self::ShulkerBox => "container.shulkerBox",
            Self::Hopper => "container.hopper",
            Self::Dispenser => "container.dispenser",
            Self::Dropper => "container.dropper",
            // 不会发给客户端：`menu_shape` 对这四种返回 `None`。
            //
            // Never sent: `menu_shape` returns `None` for these four.
            Self::ChiseledBookshelf => "container.chiseledBookshelf",
            Self::Jukebox => "container.jukebox",
            Self::DecoratedPot => "container.decoratedPot",
            Self::Crafter => "container.crafter",
            // 不会发给客户端：架子没有 `MenuProvider`。
            //
            // Never sent: a shelf has no `MenuProvider`.
            Self::Shelf => "container.shelf",
        }
    }
}

/// 一个容器方块的内容和开合状态。没有内容的容器不留条目。
///
/// 自定义名和锁不在这里，它们是方块实体从物品上带来的组件，见 [`crate::block_items`]。
/// `loot_table` / `loot_table_seed` 是官方 `RandomizableContainerBlockEntity` 的字段，
/// 解包之前和容器内容一起走。
#[derive(Debug, Clone)]
pub struct ContainerEntry {
    pub(crate) kind: ContainerKind,
    pub(crate) slots: Vec<ItemStack>,
    /// 官方 `lootTable`。`None` 表示这张表已经解包过了。
    pub(crate) loot_table: Option<String>,
    /// 官方 `lootTableSeed`。0 表示按表的 `random_sequence` 取随机流。
    pub(crate) loot_table_seed: i64,
    /// 官方 `ContainerOpenersCounter.openCount`。潜影盒也用它算盖子开合。
    pub(crate) open_count: i32,
    pub(crate) max_range: f64,
    /// 下一次重查开合人数的 tick，官方 `scheduleRecheck` 的计划刻。
    pub(crate) recheck_at: Option<RegionTick>,
    /// 方块已经没了，等打开的菜单关掉后丢弃。
    pub(crate) dead: bool,
}

impl ContainerEntry {
    /// 从带槽位物品的存档列表还原一格，给测试和只读快照用。
    ///
    /// Rebuild an entry from a slotted item list in save format, for tests and
    /// read-only snapshots.
    pub fn with_items(kind: ContainerKind, items: &mc_bamboo_nbt::Tag, size: usize) -> Self {
        let mut entry = Self::new(kind);
        let decoded = mc_bamboo_protocol::components::archive::slots::decode_list(items, size);
        for item in decoded.items {
            if let Some(slot) = entry.slots.get_mut(item.slot as usize) {
                *slot = item.stack;
            }
        }
        entry
    }

    /// 从容器种类建一个空条目。存档解码用；运行时路径仍走 `entry_in`。
    pub fn new(kind: ContainerKind) -> Self {
        let slots = kind.slots();
        Self {
            kind,
            slots: vec![ItemStack::empty(); slots],
            loot_table: None,
            loot_table_seed: 0,
            open_count: 0,
            max_range: 0.0,
            recheck_at: None,
            dead: false,
        }
    }

    /// 清掉开合状态，内容不动。人数不进存档，复制出来的方块实体也不带它。
    ///
    /// Clear the opener state and keep the contents. The count is never saved, and a copied
    /// block entity does not carry it.
    pub(crate) fn close(&mut self) {
        self.open_count = 0;
        self.max_range = 0.0;
        self.recheck_at = None;
    }
}

/// 每名玩家自己的末影箱，官方 `PlayerEnderChestContainer`。
#[derive(Debug)]
pub(crate) struct EnderChest {
    pub(crate) slots: Vec<ItemStack>,
    /// 官方 `activeChest`：这名玩家正在看的末影箱方块。没有菜单时是 `None`。
    pub(crate) active: Option<BlockPos>,
}

impl Default for EnderChest {
    fn default() -> Self {
        Self {
            slots: vec![ItemStack::empty(); 27],
            active: None,
        }
    }
}

/// 方块属于哪种容器，不是容器时返回 `None`。
///
/// 顺序有讲究：投掷器也是发射器的子类，末影箱不是箱子。
pub(crate) fn kind_of(state: BlockState) -> Option<ContainerKind> {
    [
        (BlockAncestor::EnderChestBlock, ContainerKind::EnderChest),
        (BlockAncestor::ShulkerBoxBlock, ContainerKind::ShulkerBox),
        (BlockAncestor::BarrelBlock, ContainerKind::Barrel),
        (BlockAncestor::HopperBlock, ContainerKind::Hopper),
        (BlockAncestor::DropperBlock, ContainerKind::Dropper),
        (BlockAncestor::DispenserBlock, ContainerKind::Dispenser),
        (BlockAncestor::ChestBlock, ContainerKind::Chest),
        (
            BlockAncestor::ChiseledBookShelfBlock,
            ContainerKind::ChiseledBookshelf,
        ),
        (BlockAncestor::JukeboxBlock, ContainerKind::Jukebox),
        (
            BlockAncestor::DecoratedPotBlock,
            ContainerKind::DecoratedPot,
        ),
        (BlockAncestor::CrafterBlock, ContainerKind::Crafter),
        (BlockAncestor::ShelfBlock, ContainerKind::Shelf),
    ]
    .into_iter()
    .find(|(ancestor, _)| state.is_a(*ancestor))
    .map(|(_, kind)| kind)
}

/// 这个位置现在是什么容器。
pub(crate) fn kind_in(chunks: &ChunkStore, pos: BlockPos) -> Option<ContainerKind> {
    chunks
        .block(pos)
        .and_then(|state| kind_of(BlockState(state)))
}

/// 见 [`kind_in`]，从区域里取区块。
pub(crate) fn kind_at(region: &Region, pos: BlockPos) -> Option<ContainerKind> {
    kind_in(&region.chunks, pos)
}

/// 取条目，没有就建一个空的。方块换成另一种容器时重建。
pub(crate) fn entry_in(
    containers: &mut Containers,
    pos: BlockPos,
    kind: ContainerKind,
) -> &mut ContainerEntry {
    let entry = containers.get_or_insert_with(pos, || ContainerEntry::new(kind));
    if entry.kind != kind {
        *entry = ContainerEntry::new(kind);
    }
    entry
}

/// 见 [`entry_in`]，从区域里取容器表。
pub(crate) fn entry_at(
    region: &mut Region,
    pos: BlockPos,
    kind: ContainerKind,
) -> &mut ContainerEntry {
    entry_in(&mut region.containers, pos, kind)
}

/// 上面一格是红石导体时开不了：末影箱的 `useWithoutItem`、箱子的 `isBlockedChestByBlock`
/// （箱子另看坐着的猫，见 [`cat_sitting_on`]）。
///
/// Blocked by a redstone conductor above: the ender chest's `useWithoutItem` and the
/// chest's `isBlockedChestByBlock` (a chest also checks for a sitting cat, see
/// [`cat_sitting_on`]).
pub(crate) fn blocked(chunks: &ChunkStore, pos: BlockPos) -> bool {
    let above = pos.above();
    chunks
        .block(above)
        .is_some_and(|state| BlockState(state).is_redstone_conductor())
}

/// `ChestBlock.isCatSittingOnChest`：箱子上方 `(x, y+1, z)–(x+1, y+2, z+1)` 盒里有摆着坐姿的猫。
///
/// `ChestBlock.isCatSittingOnChest`: a cat in the sitting pose inside the box
/// `(x, y+1, z)–(x+1, y+2, z+1)` above the chest.
pub(crate) fn cat_sitting_on(entities: &mc_bamboo_blocks::entity::Entities, pos: BlockPos) -> bool {
    let area = Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y + 1),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 2),
        f64::from(pos.z + 1),
    );
    // 找到一只就够了。 One is enough.
    let mut found = false;
    entities.for_each_in_limited(area, 1, &mut |public| {
        let sitting = !public.removed
            && matches!(&public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(mob)
                if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Cat
                    && mob.tame_flags & mc_bamboo_blocks::entity::mob::tame::FLAG_SITTING != 0);
        found |= sitting;
        sitting
    });
    found
}

/// 双箱里另一半的方向，官方 `ChestBlock.getConnectedDirection`。
pub(crate) fn connected_direction(state: BlockState) -> Direction {
    let facing = state.get(FACING);
    if state.get(CHEST_TYPE) == ChestType::Left {
        facing.clockwise()
    } else {
        facing.counter_clockwise()
    }
}

/// 一个双箱的两半和标题。`first` 是主箱，官方 `DoubleBlockCombiner` 的 FIRST（`RIGHT` 那一半）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DoubleChest {
    pub(crate) first: BlockPos,
    pub(crate) second: BlockPos,
}

/// 这个箱子能不能开，能开的话告诉调用方是单箱还是双箱。官方 `ChestBlock.combine`。
///
/// 返回 `Ok(None)` 表示是单箱，`Ok(Some(..))` 是双箱，`Err(())` 表示开不了。
/// 方块在这一刻已经确认是箱子。两半各自按 `isChestBlockedAt` 查上方的红石导体和坐着的猫。
pub(crate) fn chest_shape(
    chunks: &ChunkStore,
    entities: &mc_bamboo_blocks::entity::Entities,
    pos: BlockPos,
) -> Result<Option<DoubleChest>, ()> {
    chest_shape_by(chunks, pos, &|at| {
        blocked(chunks, at) || cat_sitting_on(entities, at)
    })
}

/// 见 [`chest_shape`]。`ignore_blocked` 是官方的 `ignoreBeingBlocked`：漏斗取物品时是 `true`，
/// 比较器读信号时是 `false`；要查是否被挡的调用方走 [`chest_shape`]，这里只看方块。
pub(crate) fn chest_shape_with(
    chunks: &ChunkStore,
    pos: BlockPos,
    ignore_blocked: bool,
) -> Result<Option<DoubleChest>, ()> {
    chest_shape_by(chunks, pos, &|at| !ignore_blocked && blocked(chunks, at))
}

fn chest_shape_by(
    chunks: &ChunkStore,
    pos: BlockPos,
    blocked: &dyn Fn(BlockPos) -> bool,
) -> Result<Option<DoubleChest>, ()> {
    // 方块实体不存在或者上方被压住时官方返回 NONE。
    if blocked(pos) {
        return Err(());
    }
    let Some(state) = chunks.block(pos).map(BlockState) else {
        return Ok(None);
    };
    let chest_type = state.get(CHEST_TYPE);
    if chest_type == ChestType::Single {
        return Ok(None);
    }

    let first_is_here = chest_type == ChestType::Right;
    let neighbour = pos.relative(connected_direction(state));
    if !neighbour_combines(chunks, neighbour, state) {
        return Ok(None);
    }
    if blocked(neighbour) {
        return Err(());
    }
    let (first, second) = if first_is_here {
        (pos, neighbour)
    } else {
        (neighbour, pos)
    };
    Ok(Some(DoubleChest { first, second }))
}

/// `chestCanConnectTo`：普通箱子只和同一种箱子合并，铜箱子不管氧化程度和涂蜡。
fn can_connect_to(state: BlockState, other: BlockState) -> bool {
    if state.is_a(BlockAncestor::CopperChestBlock) {
        other.is_tagged(block_tags::COPPER_CHESTS) && other.has(CHEST_TYPE)
    } else {
        other.is_same_block(state)
    }
}

/// `DoubleBlockCombiner` 对邻居的全部要求：能合并、不是单箱、类型不同、朝向相同。
fn neighbour_combines(chunks: &ChunkStore, pos: BlockPos, state: BlockState) -> bool {
    let Some(other) = chunks.block(pos).map(BlockState) else {
        return false;
    };
    if !can_connect_to(state, other) {
        return false;
    }
    let (Some(other_type), Some(other_facing)) = (other.try_get(CHEST_TYPE), other.try_get(FACING))
    else {
        return false;
    };
    other_type != ChestType::Single
        && other_type != state.get(CHEST_TYPE)
        && other_facing == state.get(FACING)
}

/// 以 `center` 为中心、横向 `horizontal` 格、上下 `vertical` 格以内的全部箱子，顺序照
/// `TransportItemsBetweenContainers.getTransportTarget` 逐个区块走。查的是区块自己的方块实体
/// 表：从没放过东西的箱子没有容器条目，但方块实体在；这里也不给它们补条目。
///
/// Every chest within `horizontal` blocks sideways and `vertical` up or down of `center`, chunk
/// by chunk like `TransportItemsBetweenContainers.getTransportTarget`. Read from each chunk's own
/// block-entity list: a chest that never held anything has no container entry but is there, and
/// gets no entry from being found.
pub(crate) fn chest_positions_in(
    chunks: &ChunkStore,
    center: BlockPos,
    horizontal: i32,
    vertical: i32,
) -> Vec<BlockPos> {
    let first = center.offset(-horizontal, 0, -horizontal).chunk();
    let last = center.offset(horizontal, 0, horizontal).chunk();
    let mut found = Vec::new();
    for z in first.z..=last.z {
        for x in first.x..=last.x {
            let at = ChunkPos::new(x, z);
            if !chunks.is_loaded(at) {
                continue;
            }
            let entities = chunks
                .chunk(at)
                .block_entities_between(center.y - vertical, center.y + vertical);
            for entity in entities {
                if !matches!(
                    entity.kind,
                    block_entity_type::CHEST | block_entity_type::TRAPPED_CHEST
                ) {
                    continue;
                }
                let pos =
                    BlockPos::new(x * 16 + entity.x as i32, entity.y, z * 16 + entity.z as i32);
                if (pos.x - center.x).abs() <= horizontal && (pos.z - center.z).abs() <= horizontal
                {
                    found.push(pos);
                }
            }
        }
    }
    found
}

/// 这一格的开盖人数。方块已经没了的条目不算。
///
/// How many have this cell open. An entry whose block is gone does not count.
pub(crate) fn open_count(containers: &Containers, pos: BlockPos) -> i32 {
    containers
        .get(&pos)
        .filter(|entry| !entry.dead)
        .map_or(0, |entry| entry.open_count)
}

/// 菜单构造时调用的 `Container.startOpen`。观察者不计数，由调用方筛掉。
pub(crate) fn start_open(region: &mut Region, id: PlayerId, pos: BlockPos, kind: ContainerKind) {
    match kind {
        ContainerKind::ShulkerBox => start_open_shulker(region, id, pos),
        ContainerKind::Chest | ContainerKind::Barrel | ContainerKind::EnderChest => {
            increment_openers(region, id, pos, kind)
        }
        // 漏斗、发射器、投掷器和这四种容器用 `Container` 的默认 `startOpen`，什么也不做。
        //
        // Hoppers, dispensers, droppers and these four containers use `Container`'s default
        // `startOpen`, which does nothing.
        ContainerKind::Hopper
        | ContainerKind::Dispenser
        | ContainerKind::Dropper
        | ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => {}
    }
}

/// 菜单消失时调用的 `Container.stopOpen`。
///
/// 开着的那个方块实体已经没了时（官方 `this.remove`）什么也不做：人数随它清掉了，见
/// [`forget_openers_if_replaced`]。同一格上新放的箱子不能替它减。
///
/// Nothing happens once the block entity that was open is gone (vanilla `this.remove`): its
/// count went with it, and a chest newly placed in the same cell must not pay for it.
pub(crate) fn stop_open(region: &mut Region, id: PlayerId, pos: BlockPos, kind: ContainerKind) {
    let counted = region
        .containers
        .get(&pos)
        .is_some_and(|entry| !entry.dead && entry.open_count > 0);
    if !counted {
        return;
    }
    match kind {
        ContainerKind::ShulkerBox => stop_open_shulker(region, id, pos),
        ContainerKind::Chest | ContainerKind::Barrel | ContainerKind::EnderChest => {
            decrement_openers(region, id, pos, kind)
        }
        ContainerKind::Hopper
        | ContainerKind::Dispenser
        | ContainerKind::Dropper
        | ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => {}
    }
}

fn increment_openers(region: &mut Region, id: PlayerId, pos: BlockPos, kind: ContainerKind) {
    let opener_range = region.players.get(&id).map_or(
        mc_bamboo_data::registries::attribute_defaults::BLOCK_INTERACTION_RANGE,
        |player| {
            player
                .attributes
                .value(mc_bamboo_data::registries::attribute::BLOCK_INTERACTION_RANGE)
        },
    );
    let previous = {
        let entry = entry_at(region, pos, kind);
        let previous = entry.open_count;
        entry.open_count += 1;
        previous
    };
    if previous == 0 {
        on_open(region, pos, kind);
        // `incrementOpeners`：`onOpen` 之后 `level.gameEvent(entity, CONTAINER_OPEN, pos)`。
        container_event(
            region,
            Some(id),
            pos,
            mc_bamboo_blocks::game_event::GameEvent::ContainerOpen,
        );
        region.touch(pos);
        if let Some(entry) = region.containers.get_mut(&pos) {
            let at = region.tick.plus(RECHECK_DELAY);
            entry.recheck_at.get_or_insert(at);
        }
    }
    opener_count_changed(region, pos, kind, previous);
    let range = region
        .containers
        .get(&pos)
        .map_or(0.0, |entry| entry.max_range);
    region.touch(pos);
    if let Some(entry) = region.containers.get_mut(&pos) {
        entry.max_range = range.max(opener_range);
    }
}

fn decrement_openers(region: &mut Region, id: PlayerId, pos: BlockPos, kind: ContainerKind) {
    let previous = {
        let entry = entry_at(region, pos, kind);
        let previous = entry.open_count;
        entry.open_count -= 1;
        previous
    };
    let current = region
        .containers
        .get(&pos)
        .map_or(0, |entry| entry.open_count);
    if current == 0 {
        on_close(region, pos, kind);
        // `decrementOpeners`：`onClose` 之后 `level.gameEvent(entity, CONTAINER_CLOSE, pos)`。
        container_event(
            region,
            Some(id),
            pos,
            mc_bamboo_blocks::game_event::GameEvent::ContainerClose,
        );
        region.touch(pos);
        if let Some(entry) = region.containers.get_mut(&pos) {
            entry.max_range = 0.0;
        }
    }
    opener_count_changed(region, pos, kind, previous);
}

/// 铜傀儡开合一格箱子时的计数，`incrementOpeners` / `decrementOpeners`。声音和通知由方块层做。
///
/// The count when a copper golem opens or closes one chest cell. The block layer does the
/// sound and the notifications.
pub(crate) fn change_openers_by_mob(
    containers: &mut Containers,
    pos: BlockPos,
    delta: i32,
    now: RegionTick,
) {
    let entry = entry_in(containers, pos, ContainerKind::Chest);
    let previous = entry.open_count;
    entry.open_count = (previous + delta).max(0);
    if entry.open_count == 0 {
        entry.max_range = 0.0;
        return;
    }
    if previous == 0 {
        entry.recheck_at.get_or_insert(now.plus(RECHECK_DELAY));
    }
    entry.max_range = entry.max_range.max(COPPER_GOLEM_RANGE);
}

/// 官方 `LevelChunk.setBlockState`：换成别的方块时旧的方块实体就没了，开合人数也跟着没了。
/// 铜箱子氧化、打蜡时方块实体留着，人数也留着。
///
/// The old block entity goes when the block changes, and its opener count with it. A copper
/// chest that weathers or is waxed keeps both.
pub(crate) fn forget_openers_if_replaced(
    containers: &mut Containers,
    pos: BlockPos,
    previous: Option<BlockState>,
    state: BlockState,
) {
    let replaced = previous.is_some_and(|previous| {
        let still_copper = previous.is_tagged(block_tags::COPPER_CHESTS)
            && state.is_tagged(block_tags::COPPER_CHESTS);
        previous.has_block_entity() && !previous.is_same_block(state) && !still_copper
    });
    if replaced && let Some(entry) = containers.get_mut(&pos) {
        entry.close();
    }
}

/// `level.gameEvent(entity, CONTAINER_OPEN / CONTAINER_CLOSE, pos)`：方块中心，没有受影响状态。
/// 重查人数时来源是 null。
///
/// `level.gameEvent(entity, CONTAINER_OPEN / CONTAINER_CLOSE, pos)` at the block centre with no
/// affected state. Rechecks pass a null source.
fn container_event(
    region: &mut Region,
    source: Option<PlayerId>,
    pos: BlockPos,
    event: mc_bamboo_blocks::game_event::GameEvent,
) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if !world.has_game_event_observers() {
            return;
        }
        world.game_event_at_block(event, pos, source.map(|id| id.0), None);
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// 从 0 变成有人开。音效在改方块之前，官方 `onOpen` 的顺序。
fn on_open(region: &mut Region, pos: BlockPos, kind: ContainerKind) {
    match kind {
        ContainerKind::Chest => play_chest(region, pos, true),
        ContainerKind::EnderChest => play_center(region, pos, ender_chest_sound(true)),
        ContainerKind::Barrel => {
            play_barrel(region, pos, true);
            set_open(region, pos, true);
        }
        ContainerKind::ShulkerBox
        | ContainerKind::Hopper
        | ContainerKind::Dispenser
        | ContainerKind::Dropper
        | ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => {}
    }
}

fn on_close(region: &mut Region, pos: BlockPos, kind: ContainerKind) {
    match kind {
        ContainerKind::Chest => play_chest(region, pos, false),
        ContainerKind::EnderChest => play_center(region, pos, ender_chest_sound(false)),
        ContainerKind::Barrel => {
            play_barrel(region, pos, false);
            set_open(region, pos, false);
        }
        ContainerKind::ShulkerBox
        | ContainerKind::Hopper
        | ContainerKind::Dispenser
        | ContainerKind::Dropper
        | ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => {}
    }
}

/// `ChestBlockEntity.playSound`，和铜傀儡开箱同一份，见 [`play_lid_sound`]。
fn play_chest(region: &mut Region, pos: BlockPos, open: bool) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        play_lid_sound(&mut world, pos, open);
        world.into_effects()
    };
    interaction::send_effects(region, None, &effects);
}

fn ender_chest_sound(open: bool) -> u16 {
    sound_event(if open {
        "minecraft:block.ender_chest.open"
    } else {
        "minecraft:block.ender_chest.close"
    })
}

/// `BarrelBlockEntity.playSound`：沿朝向偏出半格。
fn play_barrel(region: &mut Region, pos: BlockPos, open: bool) {
    let Some(state) = region.chunks.block(pos).map(BlockState) else {
        return;
    };
    if !state.has(FACING) {
        return;
    }
    let (step_x, step_y, step_z) = state.get(FACING).normal();
    let (x, y, z) = block_center(pos);
    let name = if open {
        "minecraft:block.barrel.open"
    } else {
        "minecraft:block.barrel.close"
    };
    play_hinge(
        region,
        x + f64::from(step_x) / 2.0,
        y + f64::from(step_y) / 2.0,
        z + f64::from(step_z) / 2.0,
        sound_event(name),
    );
}

fn play_center(region: &mut Region, pos: BlockPos, sound: u16) {
    let (x, y, z) = block_center(pos);
    play_hinge(region, x, y, z, sound);
}

fn block_center(pos: BlockPos) -> (f64, f64, f64) {
    (
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}

/// 开合音效：音量 0.5，音高 `nextFloat * 0.1 + 0.9`，不排除玩家。
fn play_hinge(region: &mut Region, x: f64, y: f64, z: f64, sound: u16) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        // 分开乘加，对齐 Java `nextFloat() * 0.1F + 0.9F`。
        let pitch = world.random().next_float() * 0.1 + 0.9;
        world.play_sound(Vec3 { x, y, z }, sound, sounds::BLOCKS, 0.5, pitch, false);
        world.into_effects()
    };
    interaction::send_effects(region, None, &effects);
}

/// 木桶的 `OPEN` 状态，官方 `BarrelBlockEntity.updateBlockState` 的 `setBlockAndUpdate`。
///
/// 走完整的写方块路径：邻居和形状都更新，侦测器、比较器能看到；改动也由 `RegionLevel` 记下，
/// 广播阶段发出去。
fn set_open(region: &mut Region, pos: BlockPos, open: bool) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let state = world.block_state(pos);
        if !state.has(OPEN) || state.get(OPEN) == open {
            return;
        }
        world.set_block_and_update(pos, state.with(OPEN, open));
        world.into_effects()
    };
    interaction::send_effects(region, None, &effects);
}

/// `openerCountChanged`：箱子和末影箱把人数排进方块事件队列，客户端靠它开盖子；人数变了的
/// 陷阱箱再通知周围的红石，见 [`signal_open_count`]。
///
/// 官方不管人数有没有变都排，队列里重复的事件由集合去掉。
fn opener_count_changed(region: &mut Region, pos: BlockPos, kind: ContainerKind, previous: i32) {
    if !matches!(kind, ContainerKind::Chest | ContainerKind::EnderChest)
        || region.chunks.block(pos).is_none()
    {
        return;
    }
    let current = region
        .containers
        .get(&pos)
        .map_or(0, |entry| entry.open_count);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        signal_open_count(&mut world, pos, previous, current);
        world.into_effects()
    };
    interaction::send_effects(region, None, &effects);
}

/// 潜影盒的 `startOpen`：不重查人数，直接加一并立刻排事件。
fn start_open_shulker(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let count = {
        let entry = entry_at(region, pos, ContainerKind::ShulkerBox);
        entry.open_count = entry.open_count.max(0) + 1;
        entry.open_count
    };
    queue_block_event(region, pos, 1, count);
    // `ShulkerBoxBlockEntity.startOpen`：人数变成 1 才发 `CONTAINER_OPEN`、再响，在方块事件之后。
    if count == 1 {
        container_event(
            region,
            Some(id),
            pos,
            mc_bamboo_blocks::game_event::GameEvent::ContainerOpen,
        );
        play_center(region, pos, sound_event("minecraft:block.shulker_box.open"));
    }
}

fn stop_open_shulker(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let count = {
        let entry = entry_at(region, pos, ContainerKind::ShulkerBox);
        entry.open_count -= 1;
        entry.open_count
    };
    queue_block_event(region, pos, 1, count);
    if count <= 0 {
        container_event(
            region,
            Some(id),
            pos,
            mc_bamboo_blocks::game_event::GameEvent::ContainerClose,
        );
        play_center(
            region,
            pos,
            sound_event("minecraft:block.shulker_box.close"),
        );
    }
}

/// `level.blockEvent(pos, block, 1, count)`：排进这一 tick 的方块事件队列。
///
/// 方块已经没了就不排，官方 `ServerLevel.blockEvent` 也不看。队列由 `run_scheduled_ticks`
/// 在随机刻之后统一处理，和官方 `ServerLevel.tick` 的顺序一样。
fn queue_block_event(region: &mut Region, pos: BlockPos, param_a: i32, param_b: i32) {
    let Some(state) = region.chunks.block(pos).map(BlockState) else {
        return;
    };
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    world.block_event(pos, state.block(), param_a, param_b);
}

/// tick 里容器相关的部分：到期的开合人数重查，再丢掉没人用的条目。
///
/// 方块事件和潜影盒动画已经交给 `mc-bamboo-blocks` 的方块事件队列和方块实体 ticker。
pub(crate) fn tick(region: &mut Region) {
    if !region.containers.has_candidates() {
        return;
    }
    if region.global.ticking.runs_normally {
        run_rechecks(region);
    }
    forget_unused(region);
}

/// 到期的开合人数重查，官方 `ChestBlock.tick` 里的 `recheckOpen`。
fn run_rechecks(region: &mut Region) {
    let now = region.tick;
    let due: Vec<BlockPos> = region
        .containers
        .candidates()
        .filter(|(_, entry)| entry.recheck_at.is_some_and(|at| now.reached(at)))
        .map(|(pos, _)| pos)
        .collect();
    for pos in due {
        recheck_openers(region, pos);
    }
}

/// 重新数一遍附近还开着这个容器的玩家和铜傀儡。官方 `ContainerOpenersCounter.recheckOpeners`。
fn recheck_openers(region: &mut Region, pos: BlockPos) {
    let Some(kind) = kind_at(region, pos) else {
        return;
    };
    region.touch(pos);
    let old_range = match region.containers.get_mut(&pos) {
        Some(entry) => {
            entry.recheck_at = None;
            entry.max_range
        }
        None => return,
    };

    let search = Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x) + 1.0,
        f64::from(pos.y) + 1.0,
        f64::from(pos.z) + 1.0,
    )
    .inflated(old_range + CONTAINER_BUFFER);
    let users: Vec<PlayerId> = region
        .players
        .values()
        .filter(|player| {
            player.game_mode != GameMode::Spectator
                && search.intersects(player.bounding_box())
                && has_container_open(region, player, pos, kind)
        })
        .map(|player| player.id)
        .collect();
    let golems = golems_with_container_open(region, pos, search);

    region.touch(pos);
    if let Some(entry) = region.containers.get_mut(&pos) {
        entry.max_range = 0.0;
    }
    // 官方取每个打开者自己的 `getContainerInteractionRange`（即 `BLOCK_INTERACTION_RANGE`）最大值。
    // Vanilla takes the max `getContainerInteractionRange` (`BLOCK_INTERACTION_RANGE`) across openers.
    let golem_range = if golems == 0 { 0.0 } else { COPPER_GOLEM_RANGE };
    let range = users.iter().fold(golem_range, |best, uid| {
        region.players.get(uid).map_or(best, |player| {
            best.max(
                player
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::BLOCK_INTERACTION_RANGE),
            )
        })
    });

    let previous = region
        .containers
        .get(&pos)
        .map_or(0, |entry| entry.open_count);
    let current = (users.len() + golems) as i32;
    if previous != current {
        if current != 0 && previous == 0 {
            on_open(region, pos, kind);
            container_event(
                region,
                None,
                pos,
                mc_bamboo_blocks::game_event::GameEvent::ContainerOpen,
            );
        } else if current == 0 {
            on_close(region, pos, kind);
            container_event(
                region,
                None,
                pos,
                mc_bamboo_blocks::game_event::GameEvent::ContainerClose,
            );
        }
        region.touch(pos);
        if let Some(entry) = region.containers.get_mut(&pos) {
            entry.open_count = current;
        }
    }
    opener_count_changed(region, pos, kind, previous);
    region.touch(pos);
    if let Some(entry) = region.containers.get_mut(&pos) {
        entry.max_range = range;
        if current == 0 {
            entry.recheck_at = None;
        } else {
            entry.recheck_at = Some(region.tick.plus(RECHECK_DELAY));
        }
    }
}

/// 附近有几只铜傀儡正开着这个位置上的箱子。
fn golems_with_container_open(region: &Region, pos: BlockPos, search: Aabb) -> usize {
    let entities = &region.entities;
    entities
        .uids_of_type(entity_type::COPPER_GOLEM)
        .filter(|&uid| {
            entities
                .public_at(uid)
                .is_some_and(|golem| !golem.removed && search.intersects(golem.bounding_box()))
        })
        .filter_map(|uid| entities.get(uid)?.kind.mob()?.copper_golem.opened_chest_pos)
        .filter(|&opened| {
            region.chunks.block(opened).is_some_and(|state| {
                copper_golem::has_container_open(opened, BlockState(state), pos)
            })
        })
        .count()
}

/// 玩家是不是正开着这个位置上的容器。
fn has_container_open(
    region: &Region,
    player: &Player,
    pos: BlockPos,
    kind: ContainerKind,
) -> bool {
    if kind == ContainerKind::EnderChest {
        return player.ender_chest.active == Some(pos);
    }
    region
        .menus
        .get(&player.id)
        .is_some_and(|menu| menu.target.contains(pos))
}

/// 丢掉没人用的空条目。被菜单引用着的、还有东西的都留着。盖子动画在方块实体里，不归这里。
fn forget_unused(region: &mut Region) {
    if !region.containers.has_candidates() {
        return;
    }
    let targeted: BTreeSet<BlockPos> = region
        .menus
        .values()
        .flat_map(|menu| menu.target.positions())
        .collect();
    region.containers.forget_unused(&targeted);
}

/// 方块被破坏。方块实体已经按 `dropContents` 掉过物品，这里清掉打开着的菜单留下的记录。
pub(crate) fn on_block_destroyed(region: &mut Region, pos: BlockPos) {
    crate::block_items::forget(region, pos);
    // 官方 `dropContents` 之前已经解包，这里顺手把还挂着的表也清掉。
    // Vanilla unpacks before `dropContents`; clear any table left on this cell.
    region.touch(pos);
    if let Some(entry) = region.containers.get_mut(&pos) {
        entry.loot_table = None;
        entry.loot_table_seed = 0;
    }
    let targeted = region.menus.values().any(|menu| menu.target.contains(pos));
    if !targeted {
        region.touch(pos);
        region.containers.remove(&pos);
        return;
    }
    region.touch(pos);
    if let Some(entry) = region.containers.get_mut(&pos) {
        entry.dead = true;
    }
}

/// 潜影盒能不能开：盖子要抬进的那半格空间没有碰撞。官方 `ShulkerBoxBlock.canOpen`。
pub(crate) fn can_open_shulker(region: &mut Region, pos: BlockPos) -> bool {
    let (mut level, ticks) = region.block_level();
    let world = World::new(&mut level, ticks);
    // 方块实体不存在时盖子就是关着的，仍要检查上方空间。
    if world
        .block_entity::<ShulkerBoxEntity>(pos)
        .is_some_and(|entity| !entity.is_closed())
    {
        return true;
    }
    let state = world.block_state(pos);
    let lid = open_lid_box(pos, state.get(FACING));
    no_collision(&world, lid)
}

/// `CollisionGetter.noCollision` 里和方块有关的那部分。
fn no_collision(world: &World, box_: Aabb) -> bool {
    let x0 = box_.min_x.floor() as i32;
    let x1 = box_.max_x.floor() as i32;
    let y0 = box_.min_y.floor() as i32;
    let y1 = box_.max_y.floor() as i32;
    let z0 = box_.min_z.floor() as i32;
    let z1 = box_.max_z.floor() as i32;
    let query = [box_];
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let state = world.block_state(pos);
                let shapes =
                    state.collision_boxes(world, pos, mc_bamboo_blocks::CollisionContext::Empty);
                if shapes.is_empty() {
                    continue;
                }
                let moved: Vec<Aabb> = shapes.iter().map(|shape| shape.at(pos)).collect();
                if mc_bamboo_blocks::shape::join_is_not_empty(
                    &moved,
                    &query,
                    mc_bamboo_blocks::shape::BooleanOp::And,
                ) {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod empty_chest_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trapped_chest_tests;
