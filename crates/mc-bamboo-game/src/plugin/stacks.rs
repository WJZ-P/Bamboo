//! 物品、窗口和事件里的物品（1.4）。窗口本身在 [`crate::menu::window`]。
//!
//! Items, windows and the items of events (1.4). The windows live in [`crate::menu::window`].
use super::*;
use crate::{
    command::{select::Target, slots::BlockContainer},
    container::ContainerKind,
    inventory::{Inventory, OFF_HAND, menu_slot},
    menu::window,
};
use mc_bamboo_data::BlockAncestor;
use mc_bamboo_plugin::{StacksContext, Trade, Window, WindowCell, abi::DataTarget};
use mc_bamboo_protocol::item::ItemStack;

/// `GIVE_DROP_REST` 一次最多掉这么多堆，再多的留在返回值里。
/// At most this many stacks are dropped by one `GIVE_DROP_REST`; the rest stays in the result.
const DROPS: i32 = 1024;

/// 事件里能读、能换的物品。方块那边的列表在 `BlockAccess` 里。
/// Items an event lets listeners read or replace. Block events keep theirs in `BlockAccess`.
pub(super) enum EventStacks<'a> {
    /// 只读，下标就是 `event_item_copy` 的下标。 / Read only, indexed as `event_item_copy`.
    Read(&'a [ItemStack]),
    /// 成品预览和取成品：材料格，和现在的成品。 / The ingredient cells and the current result.
    Result {
        grid: &'a [ItemStack],
        result: &'a mut ItemStack,
        pending: Option<ItemStack>,
    },
}

fn dead(r: &Region, id: PlayerId) -> bool {
    r.players
        .get(&id)
        .is_none_or(|p| p.health.is_dead_or_dying())
}

/// 玩家收物品的格子，按菜单槽位；副手只叠，不占空格。
/// The slots a player receives items in, as menu slots; the off hand only stacks.
fn pockets() -> impl Iterator<Item = usize> {
    (0..36).map(menu_slot).chain([OFF_HAND])
}

fn copies(sample: &ItemStack, count: i32) -> ItemStack {
    let mut stack = sample.clone();
    stack.count = count;
    stack
}

/// 一格还能放几件。 / How many more fit into one slot.
fn space(current: &ItemStack, sample: &ItemStack, limit: i32, merge_only: bool) -> i32 {
    if current.is_empty() {
        if merge_only { 0 } else { limit }
    } else if current.is_same_item_same_components(sample) && !sample.is_damaged() {
        (limit - current.count).max(0)
    } else {
        0
    }
}

fn clamp(count: i64) -> i32 {
    count.clamp(0, i64::from(i32::MAX)) as i32
}

/// 放东西的地方：一个玩家，或者一个方块容器（双箱是两格方块）。
/// Where items go: a player, or one block container (two blocks for a double chest).
enum Holder {
    Player(PlayerId),
    Blocks(Vec<(BlockPos, BlockContainer)>),
}

/// 容器里的一格。 / One container slot.
type Cell = (BlockPos, BlockContainer, i32);

fn cells(blocks: &[(BlockPos, BlockContainer)]) -> impl Iterator<Item = Cell> + '_ {
    blocks
        .iter()
        .flat_map(|&(pos, kind)| (0..kind.slots() as i32).map(move |slot| (pos, kind, slot)))
}

fn cell_limit(kind: BlockContainer, sample: &ItemStack) -> i32 {
    let limit = match kind {
        BlockContainer::Stored(ContainerKind::ChiseledBookshelf | ContainerKind::Jukebox) => 1,
        _ => mc_bamboo_blocks::container::CONTAINER_STACK_LIMIT,
    };
    limit.min(sample.max_stack_size())
}

/// 官方各容器的 `canPlaceItem` 和菜单格的 `mayPlace`。
/// `canPlaceItem` of each container and `mayPlace` of its menu slots.
fn cell_accepts(r: &Region, (pos, kind, slot): Cell, sample: &ItemStack) -> bool {
    use mc_bamboo_blocks::behaviour::machines::{BrewingStandEntity, FurnaceEntity};
    use mc_bamboo_protocol::components::defaults;
    let at = slot as usize;
    match kind {
        BlockContainer::Furnace => r
            .block_entities
            .get::<FurnaceEntity>(pos)
            .is_some_and(|e| e.can_place_item(at, sample)),
        BlockContainer::BrewingStand => r
            .block_entities
            .get::<BrewingStandEntity>(pos)
            .is_some_and(|e| e.can_place_item(at, sample)),
        BlockContainer::Stored(ContainerKind::ShulkerBox) => {
            !crate::menu::is_shulker_box_item(sample)
        }
        BlockContainer::Stored(ContainerKind::ChiseledBookshelf) => {
            mc_bamboo_blocks::state::item_is_tagged(
                sample.item,
                mc_bamboo_data::tags::item_tags::BOOKSHELF_BOOKS,
            )
        }
        BlockContainer::Stored(ContainerKind::Jukebox) => defaults::resolve_in_world(
            sample.item,
            &sample.patch(),
            mc_bamboo_data::registries::data_component_type::JUKEBOX_PLAYABLE,
        )
        .is_some(),
        BlockContainer::Stored(ContainerKind::Crafter) => {
            r.redstone.crafter_disabled(pos) & 1 << at == 0
        }
        BlockContainer::Stored(_) => true,
    }
}

impl Holder {
    /// 每一格有几件、还放得下几件。 / What each slot holds and has room for.
    fn tally(&self, r: &Region, sample: &ItemStack) -> (i32, i32) {
        let (mut held, mut free) = (0i64, 0i64);
        let mut add = |current: &ItemStack, limit, merge_only| {
            if current.is_same_item_same_components(sample) {
                held += i64::from(current.count.max(0));
            }
            free += i64::from(space(current, sample, limit, merge_only));
        };
        match self {
            Self::Player(id) => {
                let (held, free) = tally_pockets(&r.players[id].inventory, sample);
                return (held, if dead(r, *id) { 0 } else { free });
            }
            Self::Blocks(blocks) => {
                for cell @ (pos, kind, slot) in cells(blocks) {
                    let accepts = cell_accepts(r, cell, sample);
                    let limit = if accepts { cell_limit(kind, sample) } else { 0 };
                    add(&kind.item(r, pos, slot), limit, !accepts);
                }
            }
        }
        (clamp(held), clamp(free))
    }

    /// 返回放不下的。 / Returns what did not fit.
    fn put(&self, r: &mut Region, sample: &ItemStack, count: i32) -> i32 {
        let mut left = count;
        match self {
            Self::Player(id) => {
                let Some(p) = r.players.get_mut(id) else {
                    return left;
                };
                let before = counts(p);
                left = fill_pockets(&mut p.inventory, sample, left);
                sync(p, &mut r.links, &before);
            }
            Self::Blocks(blocks) => {
                for merging in [true, false] {
                    for cell @ (pos, kind, slot) in cells(blocks) {
                        if left <= 0 {
                            return 0;
                        }
                        let current = kind.item(r, pos, slot);
                        if current.is_empty() == merging || !cell_accepts(r, cell, sample) {
                            continue;
                        }
                        let part = space(&current, sample, cell_limit(kind, sample), merging);
                        let part = part.min(left);
                        let held = if merging { current.count } else { 0 };
                        if part > 0 && write(r, cell, copies(sample, held + part)) {
                            left -= part;
                        }
                    }
                }
            }
        }
        left
    }

    /// 返回拿到的。 / Returns what was taken.
    fn take(&self, r: &mut Region, sample: &ItemStack, count: i32) -> i32 {
        let mut left = count;
        match self {
            Self::Player(id) => {
                let Some(p) = r.players.get_mut(id) else {
                    return 0;
                };
                let before = counts(p);
                left -= empty_pockets(&mut p.inventory, sample, left);
                sync(p, &mut r.links, &before);
            }
            Self::Blocks(blocks) => {
                for cell @ (pos, kind, slot) in cells(blocks) {
                    let current = kind.item(r, pos, slot);
                    if left <= 0 {
                        break;
                    }
                    if current.is_empty() || !current.is_same_item_same_components(sample) {
                        continue;
                    }
                    let mut rest = left;
                    let next = split(&current, &mut rest);
                    if write(r, cell, next) {
                        left = rest;
                    }
                }
            }
        }
        count - left
    }
}

/// 拿走最多 `left` 件，返回这一格剩下的。 / Take up to `left`, returning what stays in the slot.
fn split(current: &ItemStack, left: &mut i32) -> ItemStack {
    let part = (*left).min(current.count);
    *left -= part;
    if part == current.count {
        ItemStack::empty()
    } else {
        copies(current, current.count - part)
    }
}

/// 背包里有几件、还放得下几件。 / What the inventory holds and has room for.
fn tally_pockets(inventory: &Inventory, sample: &ItemStack) -> (i32, i32) {
    let limit = sample.max_stack_size();
    let (mut held, mut free) = (0i64, 0i64);
    for slot in pockets() {
        let current = &inventory.slots[slot];
        if current.is_same_item_same_components(sample) {
            held += i64::from(current.count.max(0));
        }
        free += i64::from(space(current, sample, limit, slot == OFF_HAND));
    }
    (clamp(held), clamp(free))
}

/// 返回放不下的。 / Returns what did not fit.
fn fill_pockets(inventory: &mut Inventory, sample: &ItemStack, mut left: i32) -> i32 {
    let whole = sample.max_stack_size();
    while left > 0 {
        let part = left.min(whole);
        let rest = inventory.receive(copies(sample, part), false).count.max(0);
        left -= part - rest;
        if rest > 0 {
            break;
        }
    }
    left
}

/// 返回拿到的。 / Returns what was taken.
fn empty_pockets(inventory: &mut Inventory, sample: &ItemStack, count: i32) -> i32 {
    let mut left = count;
    for slot in pockets() {
        let current = &mut inventory.slots[slot];
        if left > 0 && !current.is_empty() && current.is_same_item_same_components(sample) {
            *current = split(current, &mut left);
        }
    }
    count - left
}

fn write(r: &mut Region, (pos, _, slot): Cell, stack: ItemStack) -> bool {
    crate::command::slots::set_block_slot(r, pos, slot, stack, false)
}

/// 给和拿只改件数或换掉空格，所以比这两样就知道哪几格变了。
/// Giving and taking only change counts or fill empty slots, so these two tell what changed.
fn counts(p: &Player) -> Vec<(i32, i32)> {
    p.inventory
        .slots
        .iter()
        .map(|stack| (stack.item, stack.count))
        .collect()
}

fn sync(p: &mut Player, links: &mut crate::links::Links, before: &[(i32, i32)]) {
    for (slot, &was) in before.iter().enumerate() {
        let now = &p.inventory.slots[slot];
        if (now.item, now.count) != was {
            crate::inventory::send_slot(p, links, slot);
        }
    }
}

/// 掉在脚边或容器上方，返回还剩下的件数。
/// Drop at the feet or on top of the container, returning what is still left.
fn drop_rest(r: &mut Region, holder: &Holder, sample: &ItemStack, mut left: i32) -> i32 {
    let whole = sample.max_stack_size();
    for _ in 0..DROPS {
        if left <= 0 {
            break;
        }
        let part = left.min(whole);
        let stack = copies(sample, part);
        match holder {
            Holder::Player(id) => {
                let Some(p) = r.players.get_mut(id) else {
                    break;
                };
                let drop = crate::drops::GivenDrop {
                    toss: crate::drops::toss(p),
                    stack,
                    fake: false,
                };
                if p.dim == r.dim {
                    let owner = *p.uuid.as_bytes();
                    drop.spawn(r, owner);
                } else {
                    // 命令把别的维度的人借进来时，等他回到自己的岛再生成。
                    // Lent in from another dimension by a command: spawn on his own island.
                    p.pending_given_drops.push(drop);
                }
            }
            Holder::Blocks(blocks) => {
                let pos = blocks[0].0;
                let at = mc_bamboo_core::Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 1.0,
                    f64::from(pos.z) + 0.5,
                );
                entity_api::block_world(r, |w| {
                    w.spawn_entity(mc_bamboo_blocks::entity::Entity::ground_item(at, stack))
                });
            }
        }
        left -= part;
    }
    left
}

impl Call<'_, '_> {
    /// 认出目标，战利品表先解开。 / Resolve the target, rolling a pending loot table first.
    fn holder(&mut self, target: DataTarget) -> Result<(&mut Region, Holder), Status> {
        match target.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(target.owner)?;
                Ok((r, Holder::Player(id)))
            }
            abi::DATA_BLOCK_ENTITY => {
                let whole = matches!(self.access, Access::World(_));
                let (r, pos) = self.world_cell(target.owner, target.pos)?;
                let kind = BlockContainer::at(r, pos)
                    .ok_or_else(|| fail!(NOT_FOUND, "there is no container at {pos:?}"))?;
                let mut blocks = vec![(pos, kind)];
                let chest = r
                    .chunks
                    .block(pos)
                    .is_some_and(|state| BlockState(state).is_a(BlockAncestor::ChestBlock));
                if chest
                    && let Ok(Some(double)) =
                        crate::container::chest_shape_with(&r.chunks, pos, true)
                {
                    blocks = vec![(double.first, kind), (double.second, kind)];
                    if !blocks
                        .iter()
                        .all(|(pos, _)| world_api::owns_chunk(r, pos.chunk(), whole))
                    {
                        return Err(fail!(
                            NOT_OWNED,
                            "the other half of the chest is not on this island"
                        ));
                    }
                }
                for &(pos, _) in &blocks {
                    crate::container_loot::unpack_at(r, pos);
                }
                Ok((r, Holder::Blocks(blocks)))
            }
            kind => Err(fail!(INVALID, "target kind {kind} holds no items")),
        }
    }
}

impl<'a> Call<'a, '_> {
    fn edited(&mut self) -> Result<&mut EventStacks<'a>, Status> {
        self.stacks.as_mut().ok_or_else(no_items)
    }
}

#[cold]
fn no_items() -> Status {
    fail!(UNAVAILABLE, "this event has no such items")
}

fn cooldown_key(group: &str) -> Result<String, Status> {
    mc_bamboo_protocol::components::cursor::parse_identifier(group)
        .map_err(|_| fail!(INVALID, "{group:?} is no cooldown group"))
}

impl StacksContext for Call<'_, '_> {
    fn give_item(
        &mut self,
        mut target: DataTarget,
        item: &ItemStack,
        count: i32,
        all: bool,
        drop: bool,
    ) -> Result<i32, Status> {
        if let Some(session) = self.saved_player(&mut target)? {
            // 放不下的没有地方掉，留在返回值里。
            // What does not fit has nowhere to drop and stays in the result.
            return session.files.edit(target.owner, |data| {
                if player_files::dead(data) {
                    return Err(fail!(REFUSED, "the player is dead"));
                }
                let mut inventory = player_files::inventory(data);
                if all && tally_pockets(&inventory, item).1 < count {
                    return Ok(count);
                }
                let left = fill_pockets(&mut inventory, item, count);
                player_files::store_inventory(data, &inventory);
                Ok(left)
            });
        }
        let (r, holder) = self.holder(target)?;
        if let Holder::Player(id) = holder
            && dead(r, id)
        {
            // 这时放进背包的东西重生时会一起清掉。 / Respawning would wipe it with the inventory.
            return Err(fail!(REFUSED, "the player is dead"));
        }
        let left = if all && holder.tally(r, item).1 < count {
            count
        } else {
            holder.put(r, item, count)
        };
        Ok(if drop && left > 0 {
            drop_rest(r, &holder, item, left)
        } else {
            left
        })
    }
    fn take_items(
        &mut self,
        mut target: DataTarget,
        sample: &ItemStack,
        count: i32,
        all: bool,
    ) -> Result<i32, Status> {
        if let Some(session) = self.saved_player(&mut target)? {
            return session.files.edit(target.owner, |data| {
                let mut inventory = player_files::inventory(data);
                if all && tally_pockets(&inventory, sample).0 < count {
                    return Ok(0);
                }
                let taken = empty_pockets(&mut inventory, sample, count);
                player_files::store_inventory(data, &inventory);
                Ok(taken)
            });
        }
        let (r, holder) = self.holder(target)?;
        if all && holder.tally(r, sample).0 < count {
            return Ok(0);
        }
        Ok(holder.take(r, sample, count))
    }
    fn count_items(
        &mut self,
        mut target: DataTarget,
        sample: &ItemStack,
    ) -> Result<(i32, i32), Status> {
        if let Some(session) = self.saved_player(&mut target)? {
            return session.files.read(target.owner, |data| {
                let (held, free) = tally_pockets(&player_files::inventory(data), sample);
                Ok((held, if player_files::dead(data) { 0 } else { free }))
            });
        }
        let (r, holder) = self.holder(target)?;
        Ok(holder.tally(r, sample))
    }
    fn drop_item(
        &mut self,
        at: abi::Location,
        item: &ItemStack,
        velocity: Option<abi::Velocity>,
        owner: Option<abi::Uuid>,
    ) -> Result<Handle, Status> {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        // 和 `set_entity_velocity` 同一个范围，再快的话移动一刻要扫的方块多到卡住世界。
        // The range of `set_entity_velocity`: anything faster sweeps so many blocks in one tick
        // that the world stalls.
        if velocity.is_some_and(|v| [v.x, v.y, v.z].iter().any(|axis| axis.abs() > 10.0)) {
            return Err(fail!(INVALID, "a speed is at most 10 along each axis"));
        }
        let whole = matches!(self.access, Access::World(_));
        let r = self.dimension_region(at.dimension)?;
        let pos = entity_api::valid_position(r, at, whole)?;
        let mut entity = match velocity {
            Some(v) => Entity::ground_item_with_delta(
                pos,
                item.clone(),
                mc_bamboo_core::Vec3::new(v.x, v.y, v.z),
            ),
            None => Entity::ground_item(pos, item.clone()),
        };
        if let EntityKind::Item(ground) = &mut entity.kind {
            ground.set_default_pickup_delay();
            ground.target = owner.map(|id| *uuid::Uuid::from_u64_pair(id.high, id.low).as_bytes());
        }
        entity_api::block_world(r, |w| {
            let uid = w.spawn_entity(entity);
            w.entity(uid)
                .is_some()
                .then(|| handle(PlayerId(uid)))
                .ok_or_else(|| fail!(REFUSED, "a listener refused the item"))
        })
    }
    fn set_cooldown(&mut self, player: Handle, group: &str, ticks: i32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        let group = cooldown_key(group)?;
        let p = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        // 组名是物品名时和那件物品共用一格。 / An item name shares the timer of that item.
        if ticks > 0 {
            p.cooldowns.add(0, Some(&group), ticks);
        } else if !p.cooldowns.remove(0, Some(&group)) {
            return Ok(());
        }
        r.links.send(
            id,
            &mc_bamboo_protocol::packet::play::Cooldown {
                group,
                duration: ticks,
            },
        );
        Ok(())
    }
    fn cooldown(&mut self, player: Handle, group: &str) -> Result<i32, Status> {
        let (r, id) = self.owned_region(player)?;
        Ok(r.players[&id]
            .cooldowns
            .remaining(0, Some(&cooldown_key(group)?)))
    }
    fn give_experience(&mut self, player: Handle, points: i32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        crate::experience::Change::AddPoints(points)
            .on_player(r, id)
            .then_some(())
            .ok_or_else(|| fail!(REFUSED, "the player is dead or a listener refused"))
    }
    fn damage_item(&mut self, player: Handle, slot: i32, amount: i32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        let index = player_slot(&r.players[&id], slot)?;
        let stack = r.players[&id]
            .inventory
            .slots
            .get(index)
            .ok_or_else(|| fail!(INVALID, "there is no slot {slot}"))?;
        if stack.is_empty() {
            return Err(fail!(NOT_FOUND, "slot {slot} is empty"));
        }
        mc_bamboo_blocks::durability::damage_of(stack)
            .ok_or_else(|| fail!(INVALID, "the item in slot {slot} does not wear"))?;
        if amount > 0 {
            crate::durability::hurt_slot(r, id, index, amount);
        }
        Ok(())
    }
    fn roll_loot(
        &mut self,
        table: &str,
        at: abi::Location,
        killer: Handle,
        tool: Option<&ItemStack>,
        seed: u64,
    ) -> Result<Vec<ItemStack>, Status> {
        use mc_bamboo_loot::{LootError, LootParams, Position};
        let whole = matches!(self.access, Access::World(_));
        let by = match killer {
            0 => None,
            _ => match self.owned_region(killer) {
                Ok((_, id)) => Some(Target::Player(id)),
                Err(_) => Some(Target::World(self.entity_owner(killer)?.1)),
            },
        };
        let r = self.dimension_region(at.dimension)?;
        let pos = entity_api::valid_position(r, at, whole)?;
        let r = &*r;
        let table = r
            .global
            .data
            .loot
            .table(table)
            .map_err(|error| match error {
                LootError::UnknownTable(_) => fail!(NOT_FOUND, "there is no loot table {table}"),
                error => fail!(INVALID, "loot table {table}: {error:?}"),
            })?;
        let view = |by| crate::command::predicate_view::entity_view(r, by, 0);
        let luck = match by {
            Some(Target::Player(id)) => r.players.get(&id).map_or(0.0, |p| {
                p.attributes
                    .value(mc_bamboo_data::registries::attribute::LUCK) as f32
            }),
            _ => 0.0,
        };
        let level = crate::block_drops::ChunkLevel::new(&r.chunks, &r.global, r.facts)
            .with_entities(&r.players, &r.entities);
        let mut params = LootParams::new(luck).with_origin(Position::new(pos.x, pos.y, pos.z));
        params.level = Some(&level);
        params.tool = tool.map(crate::loot_stacks::from_item);
        if let Some(by) = by {
            params.attacking_entity = view(by);
            params.direct_attacking_entity = view(by);
            if matches!(by, Target::Player(_)) {
                params.last_damage_player = view(by);
            }
            // 箱子、钓鱼这些表的「本人」是开的人；生物表的本人是死掉的那只，这里没有。
            // Chest and fishing tables take the opener as "this"; an entity table means the
            // victim, which is not known here.
            if table.param_set() != Some("minecraft:entity") {
                params.this_entity = view(by);
            }
        }
        let rolled = table
            .get_random_items_with_seed(
                &params,
                seed as i64,
                Some(&r.loot_sequences),
                r.random.source(),
            )
            .map_err(|error| fail!(INVALID, "the table does not roll here: {error:?}"))?;
        Ok(rolled
            .iter()
            .map(crate::loot_stacks::loot_stack)
            .filter(|stack| !stack.is_empty())
            .collect())
    }
    fn event_item_copy(&mut self, index: u32) -> Result<ItemStack, Status> {
        let index = index as usize;
        if let Access::Blocks(b) = &self.access {
            return b.event_stack(index);
        }
        let stack = match self.edited()? {
            EventStacks::Read(stacks) => stacks.get(index),
            EventStacks::Result {
                result, pending, ..
            } => (index == 0).then(|| pending.as_ref().unwrap_or(result)),
        };
        stack
            .filter(|stack| !stack.is_empty())
            .cloned()
            .ok_or(Status::NOT_FOUND)
    }
    fn set_event_item_copies(&mut self, items: Vec<ItemStack>) -> Result<(), Status> {
        if let Access::Blocks(b) = &mut self.access {
            return b.replace_items(items);
        }
        Err(no_items())
    }
    fn event_grid(&mut self, index: u32) -> Result<ItemStack, Status> {
        match self.edited()? {
            EventStacks::Result { grid, .. } => grid
                .get(index as usize)
                .filter(|stack| !stack.is_empty())
                .cloned()
                .ok_or(Status::NOT_FOUND),
            _ => Err(no_items()),
        }
    }
    fn set_event_result(&mut self, item: Option<ItemStack>) -> Result<(), Status> {
        match self.edited()? {
            EventStacks::Result { pending, .. } => {
                *pending = Some(item.unwrap_or_else(ItemStack::empty));
                Ok(())
            }
            _ => Err(no_items()),
        }
    }
    fn open_window(
        &mut self,
        plugin: usize,
        player: Handle,
        window: Window,
    ) -> Result<i32, Status> {
        let (r, id) = self.owned_region(player)?;
        window::open(r, id, plugin, window)
    }
    fn window_item(
        &mut self,
        plugin: usize,
        player: Handle,
        window: i32,
        slot: i32,
    ) -> Result<ItemStack, Status> {
        let (r, id) = self.owned_region(player)?;
        window::item(r, id, plugin, window, slot)
    }
    fn set_window_slots(
        &mut self,
        plugin: usize,
        player: Handle,
        window: i32,
        edits: Vec<(i32, WindowCell)>,
    ) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        window::edit(r, id, plugin, window, edits)
    }
    fn window_text(
        &mut self,
        plugin: usize,
        player: Handle,
        window: i32,
    ) -> Result<String, Status> {
        let (r, id) = self.owned_region(player)?;
        window::text(r, id, plugin, window)
    }
    fn close_window(
        &mut self,
        _plugin: usize,
        player: Handle,
        window: Option<i32>,
    ) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        window::close(r, id, window)
    }
    fn open_merchant(
        &mut self,
        plugin: usize,
        player: Handle,
        title: Component,
        offers: Vec<Trade>,
        user: u64,
    ) -> Result<i32, Status> {
        let (r, id) = self.owned_region(player)?;
        window::open_merchant(r, id, plugin, title, offers, user)
    }
    fn finish_item_edits(&mut self, kind: u16, accept: bool) {
        if kind == abi::WINDOW_CLOSE {
            if let Access::Island(r) = &mut self.access {
                window::settle(r, accept);
            }
            return;
        }
        match &mut self.stacks {
            Some(EventStacks::Result {
                result, pending, ..
            }) => {
                if let Some(next) = pending.take()
                    && accept
                {
                    **result = next;
                }
            }
            Some(EventStacks::Read(_)) | None => {}
        }
    }
}

/// 只借玩家的分发，带上可读或可换的物品。返回有没有被拦下。
/// Dispatch with only the player borrowed, carrying the items; returns whether it was vetoed.
fn dispatch_with_stacks<E: Event>(
    local: &IslandPlugins,
    now: i64,
    player: &Player,
    mut event: E,
    stacks: EventStacks<'_>,
) -> bool {
    let mut call = Call {
        local: Some(&local.bridge),
        access: Access::Subject(player, None),
        now,
        chat: None,
        damage: None,
        server: None,
        stacks: Some(stacks),
        effects: Vec::new(),
    };
    unsafe {
        local
            .session
            .hooks
            .dispatch(&mut event, &mut call, local.lease.as_deref())
    };
    local.bridge.append(call.effects);
    event.header().flags & abi::CANCELLED != 0
}

/// 成品预览：监听器可以换掉 `result`。返回真是拦下。
/// A result preview whose listeners may replace `result`; true is a veto.
#[cold]
#[inline(never)]
pub(crate) fn prepare_result(
    local: &Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    mut event: abi::PrepareResult,
    grid: &[ItemStack],
    result: &mut ItemStack,
) -> bool {
    let Some(local) = local else { return false };
    event.header = header::<abi::PrepareResult>();
    event.player = handle(p.id);
    let stacks = EventStacks::Result {
        grid,
        result,
        pending: None,
    };
    dispatch_with_stacks(local, now, p, event, stacks)
}

/// 取成品之前，同 [`prepare_result`]。 / Before a result is taken, as [`prepare_result`].
#[cold]
#[inline(never)]
pub(crate) fn craft_result(
    local: &Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    mut event: abi::CraftResult,
    grid: &[ItemStack],
    result: &mut ItemStack,
) -> bool {
    let Some(local) = local else { return false };
    event.header = header::<abi::CraftResult>();
    event.player = handle(p.id);
    let stacks = EventStacks::Result {
        grid,
        result,
        pending: None,
    };
    dispatch_with_stacks(local, now, p, event, stacks)
}

/// 容器里变了的一格，点击已经写完、窗口还开着，回调里什么都能做。
/// One changed container slot, after the click is written and with the window still open.
#[cold]
#[inline(never)]
pub(crate) fn container_change(
    r: &mut Region,
    id: PlayerId,
    container: i32,
    place: Place,
    slot: usize,
    stacks: [ItemStack; 2],
) {
    let info = |stack: &ItemStack| {
        if stack.is_empty() {
            abi::Item::default()
        } else {
            abi::Item {
                id: stack.item,
                count: stack.count,
            }
        }
    };
    let mut event = abi::ContainerChange {
        header: header::<abi::ContainerChange>(),
        player: handle(id),
        container,
        dimension: r.dim.index() as u64,
        pos: place.pos(),
        entity: place.entity(),
        slot: slot as i32,
        before: info(&stacks[0]),
        after: info(&stacks[1]),
        ..Default::default()
    };
    let stacks = Some(EventStacks::Read(&stacks));
    scoped_with(r, None, stacks, |session, call, lease| unsafe {
        session.hooks.dispatch(&mut event, call, lease)
    });
}

/// 只发给开窗的那个插件。返回有没有被拦下。 / For the opening plugin alone; true when vetoed.
#[cold]
#[inline(never)]
pub(crate) fn window_click(r: &mut Region, owner: usize, mut event: abi::WindowClick) -> bool {
    event.header = header::<abi::WindowClick>();
    scoped(r, |session, call, lease| unsafe {
        session
            .hooks
            .dispatch_to(|plugin, _| plugin == owner, &mut event, call, lease)
    });
    event.header.flags & abi::CANCELLED != 0
}

/// 只发给开窗的那个插件。 / For the opening plugin alone.
#[cold]
#[inline(never)]
pub(crate) fn window_close(r: &mut Region, owner: usize, mut event: abi::WindowClose) {
    event.header = header::<abi::WindowClose>();
    scoped(r, |session, call, lease| unsafe {
        session
            .hooks
            .dispatch_to(|plugin, _| plugin == owner, &mut event, call, lease)
    });
}
