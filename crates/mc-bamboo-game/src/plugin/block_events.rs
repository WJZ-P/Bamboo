//! 世界发起的方块事件：在持岛线程的串行落地处分发，回调只读方块。
//! World-driven block events, dispatched where the owning island writes serially; read-only.
use super::*;
use mc_bamboo_blocks::block_hooks::BlockChange;

/// 方块事件回调能看到的世界：只读方块；爆炸、骨粉和海绵事件带着可收窄的格列表。
/// The world a block event callback sees: read-only blocks, plus the event's cell list for
/// explosions, bone meal and sponges.
pub(super) struct BlockAccess<'a, 'w> {
    pub(super) world: &'a BlockWorld<'w>,
    pub(super) dim: DimId,
    pub(super) list: Option<Listed<'a>>,
    pub(super) amount: Option<Amount<'a>>,
    pub(super) items: Option<Items<'a>>,
}

/// 事件的物品列表、原长度和本监听器尚未提交的修改。
/// The event's item list, its original length and this listener's pending edit.
pub(super) struct Items<'a> {
    stacks: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    limit: usize,
    pending: Option<Vec<mc_bamboo_protocol::item::ItemStack>>,
}

impl<'a> Items<'a> {
    pub(super) fn new(stacks: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>) -> Self {
        Self {
            limit: stacks.len(),
            stacks,
            pending: None,
        }
    }
    pub(super) fn current(&self) -> &[mc_bamboo_protocol::item::ItemStack] {
        self.pending.as_deref().unwrap_or(self.stacks)
    }
    /// 整串换掉，可以比原来长。 / Replace the whole list, which may grow.
    pub(super) fn replace(&mut self, next: Vec<mc_bamboo_protocol::item::ItemStack>) {
        self.pending = Some(next);
    }
    pub(super) fn finish(&mut self, accept: bool) {
        if let Some(next) = self.pending.take()
            && accept
        {
            *self.stacks = next;
        }
    }
}

/// 事件的可改数值（方块经验、燃烧时间）、允许的范围和本监听器尚未提交的修改。
/// The event's editable amount, its allowed range and this listener's pending edit.
pub(super) struct Amount<'a> {
    value: &'a mut i32,
    range: std::ops::RangeInclusive<i32>,
    pending: Option<i32>,
}

impl<'a> Amount<'a> {
    pub(super) fn new(value: &'a mut i32, range: std::ops::RangeInclusive<i32>) -> Self {
        Self {
            value,
            range,
            pending: None,
        }
    }
    pub(super) fn get(&self) -> i32 {
        self.pending.unwrap_or(*self.value)
    }
    pub(super) fn set(&mut self, value: i32) -> Status {
        if !self.range.contains(&value) {
            return fail!(
                INVALID,
                "{value} is not {} to {}",
                self.range.start(),
                self.range.end()
            );
        }
        self.pending = Some(value);
        Status::OK
    }
    pub(super) fn finish(&mut self, accept: bool) {
        if let Some(value) = self.pending.take()
            && accept
        {
            *self.value = value;
        }
    }
}

/// 方块事件可改的附带数据：格列表、数值或物品列表，至多一种。
/// The editable extras of a block event: a cell list, an amount or an item list.
#[derive(Default)]
struct Extras<'a> {
    list: Option<Listed<'a>>,
    amount: Option<Amount<'a>>,
    items: Option<Items<'a>>,
}

/// 事件的格列表和本监听器尚未提交的修改。
/// The event's cells and this listener's pending edit.
pub(super) struct Listed<'a> {
    cells: &'a mut Vec<BlockPos>,
    pending: Option<Vec<BlockPos>>,
}

impl<'a> Listed<'a> {
    fn new(cells: &'a mut Vec<BlockPos>) -> Self {
        Self {
            cells,
            pending: None,
        }
    }
}

impl Listed<'_> {
    fn current(&self) -> &[BlockPos] {
        self.pending.as_deref().unwrap_or(self.cells)
    }
}

impl BlockAccess<'_, '_> {
    pub(super) fn event_block_count(&self) -> Result<usize, Status> {
        self.list
            .as_ref()
            .map(|b| b.current().len())
            .ok_or(Status::UNAVAILABLE)
    }
    pub(super) fn event_block(&self, index: usize) -> Option<abi::BlockPos> {
        self.list
            .as_ref()
            .and_then(|b| b.current().get(index))
            .map(|&p| position(p))
    }
    /// 只允许收窄：每格都在当前列表里且不重复。 / Only narrowing: listed and unique cells.
    pub(super) fn set_event_blocks(&mut self, kept: &[abi::BlockPos]) -> Status {
        let Some(list) = &mut self.list else {
            return Status::UNAVAILABLE;
        };
        let current = list.current();
        let mut taken = vec![false; current.len()];
        let mut next = Vec::with_capacity(kept.len());
        for cell in kept {
            let pos = BlockPos::new(cell.x, cell.y, cell.z);
            let Some(index) = current.iter().position(|&p| p == pos) else {
                return fail!(INVALID, "cell {pos:?} was not in the event");
            };
            if std::mem::replace(&mut taken[index], true) {
                return fail!(INVALID, "cell {pos:?} is listed twice");
            }
            next.push(pos);
        }
        list.pending = Some(next);
        Status::OK
    }
    pub(super) fn event_item_count(&self) -> Result<usize, Status> {
        self.items
            .as_ref()
            .map(|i| i.current().len())
            .ok_or(Status::UNAVAILABLE)
    }
    pub(super) fn event_item(&self, index: usize) -> Option<abi::Item> {
        self.items
            .as_ref()
            .and_then(|i| i.current().get(index))
            .map(|stack| abi::Item {
                id: stack.item,
                count: stack.count,
            })
    }
    pub(super) fn event_stack(
        &self,
        index: usize,
    ) -> Result<mc_bamboo_protocol::item::ItemStack, Status> {
        let items = self.items.as_ref().ok_or(Status::UNAVAILABLE)?;
        items.current().get(index).cloned().ok_or(Status::NOT_FOUND)
    }
    pub(super) fn replace_items(
        &mut self,
        next: Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> Result<(), Status> {
        let items = self.items.as_mut().ok_or(Status::UNAVAILABLE)?;
        items.replace(next);
        Ok(())
    }
    /// 不超过原长度；编号有效、数量 1–99。和已提交列表同位同编号的项保留组件。
    /// No longer than the original; valid ids and counts 1–99. Entries matching the committed
    /// entry's id at the same index keep its components.
    pub(super) fn set_event_items(&mut self, next: &[abi::Item]) -> Status {
        let Some(items) = &mut self.items else {
            return Status::UNAVAILABLE;
        };
        if next.len() > items.limit {
            return Status::INVALID;
        }
        let mut built = Vec::with_capacity(next.len());
        for (index, item) in next.iter().enumerate() {
            let known = (0..mc_bamboo_data::items::ITEMS.len() as i32).contains(&item.id);
            if !known || item.id == mc_bamboo_data::items::AIR || !(1..=99).contains(&item.count) {
                return Status::INVALID;
            }
            let stack = match items.stacks.get(index) {
                Some(old) if old.item == item.id => {
                    let mut kept = old.clone();
                    kept.count = item.count;
                    kept
                }
                _ => mc_bamboo_protocol::item::ItemStack::new(item.id, item.count),
            };
            built.push(stack);
        }
        items.pending = Some(built);
        Status::OK
    }
    pub(super) fn event_amount(&self) -> Result<i32, Status> {
        self.amount
            .as_ref()
            .map(Amount::get)
            .ok_or(Status::UNAVAILABLE)
    }
    pub(super) fn set_event_amount(&mut self, value: i32) -> Status {
        match &mut self.amount {
            None => Status::UNAVAILABLE,
            Some(a) => a.set(value),
        }
    }
    pub(super) fn finish_listener(&mut self, accept: bool) {
        if let Some(list) = &mut self.list
            && let Some(kept) = list.pending.take()
            && accept
        {
            *list.cells = kept;
        }
        if let Some(amount) = &mut self.amount {
            amount.finish(accept);
        }
        if let Some(items) = &mut self.items {
            items.finish(accept);
        }
    }
    pub(super) fn read_block(&self, dim: Handle, pos: BlockPos) -> Option<Handle> {
        (self.dim.index() as u64 == dim
            && self.world.level().chunk_is_loaded(pos.chunk())
            && self.world.is_inside_build_height(pos.y))
        .then(|| u64::from(self.world.block_state(pos).0))
    }
}

fn state(state: BlockState) -> Handle {
    u64::from(state.0)
}

/// 实体和玩家共用一套运行时编号。 / Entities and players share runtime ids.
/// 宝库状态的 `VAULT_*` 编号。 / The `VAULT_*` number of a vault state.
fn vault_state(state: mc_bamboo_blocks::state::VaultState) -> u8 {
    use mc_bamboo_blocks::state::VaultState;
    match state {
        VaultState::Inactive => abi::VAULT_INACTIVE,
        VaultState::Active => abi::VAULT_ACTIVE,
        VaultState::Unlocking => abi::VAULT_UNLOCKING,
        VaultState::Ejecting => abi::VAULT_EJECTING,
    }
}

fn entity_handle(uid: i32) -> Handle {
    handle(PlayerId(uid))
}

fn cells(cells: &[BlockPos]) -> Vec<abi::BlockPos> {
    cells.iter().map(|&p| position(p)).collect()
}

fn bytes(cells: &[abi::BlockPos]) -> abi::Bytes {
    abi::Bytes {
        ptr: cells.as_ptr().cast(),
        len: size_of_val(cells),
    }
}

impl EntityBridge {
    /// 把一次方块变化交给 `owner` 所在岛的监听器，返回是否拒绝。
    /// Hand one block change to `owner`'s listeners; returns whether it is vetoed.
    pub(super) fn block_change(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        change: BlockChange<'_>,
    ) -> bool {
        let d = dim.index() as u64;
        match change {
            BlockChange::Explode {
                center,
                power,
                source,
                source_type,
                blocks,
            } => {
                let e = abi::BlockExplode {
                    header: header::<abi::BlockExplode>(),
                    location: abi::Location {
                        dimension: d,
                        x: center.x,
                        y: center.y,
                        z: center.z,
                    },
                    power,
                    source_type: source_type.unwrap_or(-1),
                    source: source.map_or(0, entity_handle),
                };
                self.listed(owner, world, dim, blocks, e)
            }
            BlockChange::Piston {
                pos,
                direction,
                extending,
                moved,
                destroyed,
            } => {
                let (moved, destroyed) = (cells(moved), cells(destroyed));
                self.event(
                    owner,
                    world,
                    dim,
                    abi::PistonMove {
                        header: header::<abi::PistonMove>(),
                        dimension: d,
                        pos: position(pos),
                        direction: direction.id() as u8,
                        extending: u8::from(extending),
                        moved: bytes(&moved),
                        destroyed: bytes(&destroyed),
                    },
                )
            }
            BlockChange::Flow {
                from,
                to,
                direction,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::FluidFlow {
                    header: header::<abi::FluidFlow>(),
                    dimension: d,
                    from: position(from),
                    to: position(to),
                    direction: direction.id() as u8,
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Burn {
                fire,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockBurn {
                    header: header::<abi::BlockBurn>(),
                    dimension: d,
                    fire: position(fire),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Ignite {
                fire,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::FireSpread {
                    header: header::<abi::FireSpread>(),
                    dimension: d,
                    fire: position(fire),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Grow {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockGrow {
                    header: header::<abi::BlockGrow>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Spread {
                source,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockSpread {
                    header: header::<abi::BlockSpread>(),
                    dimension: d,
                    source: position(source),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Decay { pos, state: leaves } => self.event(
                owner,
                world,
                dim,
                abi::LeavesDecay {
                    header: header::<abi::LeavesDecay>(),
                    dimension: d,
                    pos: position(pos),
                    state: state(leaves),
                },
            ),
            BlockChange::Form {
                pos,
                previous,
                proposed,
                entity,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockForm {
                    header: header::<abi::BlockForm>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                    entity: entity.map_or(0, entity_handle),
                },
            ),
            BlockChange::Fade {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockFade {
                    header: header::<abi::BlockFade>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::EntityChange {
                entity,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::EntityChangeBlock {
                    header: header::<abi::EntityChangeBlock>(),
                    entity: entity_handle(entity),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Leash {
                player,
                entity,
                holder,
                attach: true,
                ..
            } => self.event(
                owner,
                world,
                dim,
                abi::PlayerLeashEntity {
                    header: header::<abi::PlayerLeashEntity>(),
                    player: entity_handle(player),
                    entity: entity_handle(entity),
                    holder: entity_handle(holder),
                    dimension: d,
                },
            ),
            BlockChange::Leash {
                player,
                entity,
                holder,
                attach: false,
                ..
            } => self.event(
                owner,
                world,
                dim,
                abi::PlayerUnleashEntity {
                    header: header::<abi::PlayerUnleashEntity>(),
                    player: entity_handle(player),
                    entity: entity_handle(entity),
                    holder: entity_handle(holder),
                    dimension: d,
                },
            ),
            BlockChange::Trigger {
                entity,
                pos,
                state: block,
            } => self.event(
                owner,
                world,
                dim,
                abi::EntityInteract {
                    header: header::<abi::EntityInteract>(),
                    entity: entity_handle(entity),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                },
            ),
            BlockChange::Frame {
                player,
                frame,
                item_id,
                action,
                ..
            } => {
                use mc_bamboo_blocks::block_hooks::FrameAction;
                self.event(
                    owner,
                    world,
                    dim,
                    abi::PlayerItemFrameChange {
                        header: header::<abi::PlayerItemFrameChange>(),
                        player: entity_handle(player),
                        frame: entity_handle(frame),
                        item_id,
                        action: match action {
                            FrameAction::Insert => abi::FRAME_INSERT,
                            FrameAction::Rotate => abi::FRAME_ROTATE,
                            FrameAction::Remove => abi::FRAME_REMOVE,
                        },
                    },
                )
            }
            BlockChange::Name {
                player,
                entity,
                name,
                ..
            } => self.event(
                owner,
                world,
                dim,
                abi::PlayerNameEntity {
                    header: header::<abi::PlayerNameEntity>(),
                    player: entity_handle(player),
                    entity: entity_handle(entity),
                    name: abi::Str::borrowed(&name.to_snbt()),
                },
            ),
            BlockChange::PlaceEntity {
                player,
                at,
                entity_type,
            } => self.event(
                owner,
                world,
                dim,
                abi::EntityPlace {
                    header: header::<abi::EntityPlace>(),
                    player: entity_handle(player),
                    location: abi::Location {
                        dimension: d,
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                    entity_type,
                },
            ),
            BlockChange::OpenSign { player, pos, front } => self.event(
                owner,
                world,
                dim,
                abi::PlayerOpenSign {
                    header: header::<abi::PlayerOpenSign>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    side: u8::from(front),
                },
            ),
            BlockChange::Fertilize { player, pos, cells } => {
                let e = abi::BlockFertilize {
                    header: header::<abi::BlockFertilize>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                };
                self.listed(owner, world, dim, cells, e)
            }
            BlockChange::Structure {
                bone_meal,
                pos,
                previous,
                cells,
            } => {
                let e = abi::StructureGrow {
                    header: header::<abi::StructureGrow>(),
                    player: bone_meal.flatten().map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    bonemeal: u8::from(bone_meal.is_some()),
                };
                self.listed(owner, world, dim, cells, e)
            }
            BlockChange::Level {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::FluidLevelChange {
                    header: header::<abi::FluidLevelChange>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Moisture {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::MoistureChange {
                    header: header::<abi::MoistureChange>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Sponge { pos, cells } => {
                let e = abi::SpongeAbsorb {
                    header: header::<abi::SpongeAbsorb>(),
                    dimension: d,
                    pos: position(pos),
                };
                self.listed(owner, world, dim, cells, e)
            }
            BlockChange::Cauldron {
                entity,
                pos,
                previous,
                proposed,
                reason,
            } => self.event(
                owner,
                world,
                dim,
                abi::CauldronLevelChange {
                    header: header::<abi::CauldronLevelChange>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                    reason: reason as u8,
                },
            ),
            BlockChange::IgniteBy {
                entity,
                pos,
                previous,
                proposed,
                cause,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockIgnite {
                    header: header::<abi::BlockIgnite>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                    cause: cause as u8,
                },
            ),
            BlockChange::Prime { entity, pos, cause } => self.event(
                owner,
                world,
                dim,
                abi::TntPrime {
                    header: header::<abi::TntPrime>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    cause: cause as u8,
                },
            ),
            BlockChange::NotePlay {
                player,
                pos,
                instrument,
                note,
            } => self.event(
                owner,
                world,
                dim,
                abi::NotePlay {
                    header: header::<abi::NotePlay>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    instrument,
                    note,
                },
            ),
            BlockChange::BellRing {
                entity,
                pos,
                direction,
            } => self.event(
                owner,
                world,
                dim,
                abi::BellRing {
                    header: header::<abi::BellRing>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    direction: direction.id() as u8,
                },
            ),
            BlockChange::GameEvent {
                entity,
                pos,
                event,
                source,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockReceiveGameEvent {
                    header: header::<abi::BlockReceiveGameEvent>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    x: source.x,
                    y: source.y,
                    z: source.z,
                    game_event: event.id(),
                },
            ),
            BlockChange::EntityGameEvent {
                entity,
                source_entity,
                event,
                source,
            } => self.event(
                owner,
                world,
                dim,
                abi::EntityReceiveGameEvent {
                    header: header::<abi::EntityReceiveGameEvent>(),
                    entity: entity_handle(entity),
                    dimension: d,
                    source_entity: source_entity.map_or(0, entity_handle),
                    event: event.id(),
                    location: abi::Location {
                        dimension: d,
                        x: source.x,
                        y: source.y,
                        z: source.z,
                    },
                },
            ),
            BlockChange::Exp {
                pos,
                state: block,
                experience,
            } => {
                let e = abi::BlockExp {
                    header: header::<abi::BlockExp>(),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    experience: *experience,
                };
                self.amount(owner, world, dim, (experience, 0..=i32::MAX), e)
            }
            BlockChange::Drop {
                player,
                entity,
                pos,
                state: block,
                cause,
                items,
            } => {
                let e = abi::BlockDropItem {
                    header: header::<abi::BlockDropItem>(),
                    player: player.map_or(0, entity_handle),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    cause: cause as u8,
                };
                self.items(owner, world, dim, items, e)
            }
            BlockChange::Portal {
                entity,
                min,
                max,
                reason,
            } => self.event(
                owner,
                world,
                dim,
                abi::PortalCreate {
                    header: header::<abi::PortalCreate>(),
                    entity: entity.map_or(0, entity_handle),
                    dimension: d,
                    min: position(min),
                    max: position(max),
                    reason: reason as u8,
                },
            ),
            BlockChange::Teleport {
                from,
                to,
                state: block,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockTeleport {
                    header: header::<abi::BlockTeleport>(),
                    dimension: d,
                    from: position(from),
                    to: position(to),
                    state: state(block),
                },
            ),
            BlockChange::Dispense {
                pos,
                slot,
                item,
                count,
                direction,
                dropper,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockDispense {
                    header: header::<abi::BlockDispense>(),
                    dimension: d,
                    pos: position(pos),
                    item,
                    count,
                    slot,
                    direction: direction.id() as u8,
                    dropper: u8::from(dropper),
                },
            ),
            BlockChange::CookStart {
                pos,
                station,
                item,
                total,
            } => {
                let e = abi::CookStart {
                    header: header::<abi::CookStart>(),
                    dimension: d,
                    pos: position(pos),
                    station: station as u8,
                    item,
                    total: *total,
                };
                // 容器数据包把进度当短整数发，上限 32767。 / Container data is a short.
                self.amount(owner, world, dim, (total, 1..=i32::from(i16::MAX)), e)
            }
            BlockChange::Extract {
                player,
                pos,
                station,
                experience,
            } => {
                let e = abi::FurnaceExtract {
                    header: header::<abi::FurnaceExtract>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    station: station as u8,
                    experience: *experience,
                };
                self.amount(owner, world, dim, (experience, 0..=i32::MAX), e)
            }
            BlockChange::Pickup {
                pos,
                cart,
                item_entity,
                item,
                count,
            } => self.event(
                owner,
                world,
                dim,
                abi::InventoryPickupItem {
                    header: header::<abi::InventoryPickupItem>(),
                    dimension: d,
                    pos: position(pos),
                    cart: cart.map_or(0, entity_handle),
                    item_entity: entity_handle(item_entity),
                    item,
                    count,
                },
            ),
            BlockChange::Equip {
                pos,
                entity,
                item,
                slot,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockDispenseArmor {
                    header: header::<abi::BlockDispenseArmor>(),
                    dimension: d,
                    pos: position(pos),
                    entity: entity_handle(entity),
                    item,
                    slot,
                },
            ),
            BlockChange::Shear {
                pos,
                entity,
                tool,
                drops,
            } => {
                let e = abi::BlockShearEntity {
                    header: header::<abi::BlockShearEntity>(),
                    dimension: d,
                    pos: position(pos),
                    entity: entity_handle(entity),
                    tool,
                };
                self.items(owner, world, dim, drops, e)
            }
            BlockChange::PlayerShear {
                player,
                entity,
                tool,
                hand,
                drops,
                ..
            } => {
                let e = abi::PlayerShearEntity {
                    header: header::<abi::PlayerShearEntity>(),
                    player: entity_handle(player),
                    entity: entity_handle(entity),
                    dimension: d,
                    tool,
                    hand: hand as u8,
                };
                self.items(owner, world, dim, drops, e)
            }
            BlockChange::Craft { pos, result } => {
                let (item, count) = result
                    .first()
                    .map_or((0, 0), |stack| (stack.item, stack.count));
                let e = abi::CrafterCraft {
                    header: header::<abi::CrafterCraft>(),
                    dimension: d,
                    pos: position(pos),
                    item,
                    count,
                };
                self.items(owner, world, dim, result, e)
            }
            BlockChange::SpawnerSpawn {
                pos,
                entity,
                entity_type,
                at,
                trial,
            } => self.event(
                owner,
                world,
                dim,
                abi::SpawnerSpawn {
                    header: header::<abi::SpawnerSpawn>(),
                    dimension: d,
                    pos: position(pos),
                    entity: entity_handle(entity),
                    entity_type,
                    location: abi::Location {
                        dimension: d,
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                    trial: u8::from(trial),
                },
            ),
            BlockChange::BeaconEffect {
                player,
                pos,
                effect,
                amplifier,
                duration,
                primary,
            } => self.event(
                owner,
                world,
                dim,
                abi::BeaconEffect {
                    header: header::<abi::BeaconEffect>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    effect,
                    amplifier,
                    duration,
                    primary: u8::from(primary),
                },
            ),
            BlockChange::ItemDamage {
                player,
                item,
                hand,
                original,
                damage,
                ..
            } => {
                let e = abi::PlayerItemDamage {
                    header: header::<abi::PlayerItemDamage>(),
                    player: entity_handle(player),
                    item,
                    hand: hand as u8,
                    original,
                };
                self.amount(owner, world, dim, (damage, 0..=i32::MAX), e)
            }
            BlockChange::ItemBreak {
                player, item, hand, ..
            } => self.event(
                owner,
                world,
                dim,
                abi::PlayerItemBreak {
                    header: header::<abi::PlayerItemBreak>(),
                    player: entity_handle(player),
                    item,
                    hand: hand as u8,
                },
            ),
            BlockChange::EntityPortal {
                entity,
                entity_type,
                at,
                to,
                portal,
            } => self.event(
                owner,
                world,
                dim,
                abi::EntityPortal {
                    header: header::<abi::EntityPortal>(),
                    entity: entity_handle(entity),
                    entity_type,
                    location: abi::Location {
                        dimension: d,
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                    to: u64::from(to),
                    portal,
                },
            ),
            BlockChange::ExplosionPrime {
                source,
                source_type,
                center,
                power,
                fire,
            } => self.event(
                owner,
                world,
                dim,
                abi::ExplosionPrime {
                    header: header::<abi::ExplosionPrime>(),
                    source: entity_handle(source),
                    source_type,
                    location: abi::Location {
                        dimension: d,
                        x: center.x,
                        y: center.y,
                        z: center.z,
                    },
                    power,
                    fire: u8::from(fire),
                },
            ),
            BlockChange::BedEnter {
                player,
                pos,
                problem,
                sleeps,
            } => {
                use mc_bamboo_blocks::level::BedProblem;
                let result = match problem {
                    None => abi::BED_OK,
                    Some(BedProblem::NotPossibleNow) => abi::BED_NOT_POSSIBLE_NOW,
                    Some(BedProblem::NotSafe) => abi::BED_NOT_SAFE,
                    Some(BedProblem::TooFarAway) => abi::BED_TOO_FAR_AWAY,
                    Some(BedProblem::Obstructed) => abi::BED_OBSTRUCTED,
                    Some(BedProblem::OtherProblem) => abi::BED_OTHER_PROBLEM,
                };
                let e = abi::PlayerBedEnter {
                    header: header::<abi::PlayerBedEnter>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    result,
                };
                self.amount(owner, world, dim, (sleeps, 0..=1), e)
            }
            BlockChange::BedLeave {
                player,
                pos,
                forced,
            } => self.event(
                owner,
                world,
                dim,
                abi::PlayerBedLeave {
                    header: header::<abi::PlayerBedLeave>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    forced: u8::from(forced),
                },
            ),
            BlockChange::Fish {
                player,
                hook,
                caught,
                state: fish,
                hand,
                items,
                ..
            } => {
                let e = abi::PlayerFish {
                    header: header::<abi::PlayerFish>(),
                    player: entity_handle(player),
                    hook: hook.map_or(0, entity_handle),
                    caught: caught.map_or(0, entity_handle),
                    dimension: d,
                    state: fish as u8,
                    hand: hand as u8,
                };
                if fish == mc_bamboo_blocks::block_hooks::FishState::CaughtFish {
                    self.items(owner, world, dim, items, e)
                } else {
                    self.event(owner, world, dim, e)
                }
            }
            BlockChange::Damage {
                player,
                pos,
                state: block,
                face,
                item,
                insta_break,
            } => {
                let e = abi::BlockDamage {
                    header: header::<abi::BlockDamage>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    face: face.id() as u8,
                    item,
                    insta_break: u8::from(*insta_break != 0),
                };
                self.amount(owner, world, dim, (insta_break, 0..=1), e)
            }
            BlockChange::CanBuild {
                player,
                pos,
                state: block,
                buildable,
            } => {
                let e = abi::BlockCanBuild {
                    header: header::<abi::BlockCanBuild>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    buildable: u8::from(*buildable != 0),
                };
                self.amount(owner, world, dim, (buildable, 0..=1), e)
            }
            BlockChange::Harvest {
                player,
                pos,
                state: block,
                hand,
                items,
            } => {
                let e = abi::PlayerHarvestBlock {
                    header: header::<abi::PlayerHarvestBlock>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    hand: hand as u8,
                };
                self.items(owner, world, dim, items, e)
            }
            BlockChange::DamageAbort {
                player,
                pos,
                state: block,
                item,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockDamageAbort {
                    header: header::<abi::BlockDamageAbort>(),
                    player: entity_handle(player),
                    dimension: d,
                    pos: position(pos),
                    state: state(block),
                    item,
                },
            ),
            BlockChange::DeathDrops {
                subject,
                source,
                stacks,
                experience,
            } => {
                let mut e = abi::EntityDrops {
                    header: header::<abi::EntityDrops>(),
                    subject: entity_events::subject(dim, subject),
                    attacker: source.attacker.map_or(0, entity_handle),
                    attacker_uuid: self.session().attacker_uuid(source),
                };
                let extras = Extras {
                    amount: Some(Amount::new(experience, 0..=entities::DROP_EXPERIENCE)),
                    items: Some(Items::new(stacks)),
                    ..Extras::default()
                };
                self.run(owner, world, dim, extras, |hooks, ctx, lease| unsafe {
                    hooks.dispatch_listed(&mut e, ctx, lease);
                    0
                })
            }
            BlockChange::Loot {
                player,
                pos,
                trial,
                items,
            } => {
                let e = abi::BlockDispenseLoot {
                    header: header::<abi::BlockDispenseLoot>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    trial: u8::from(trial),
                };
                self.items(owner, world, dim, items, e)
            }
            BlockChange::Vault {
                player,
                pos,
                from,
                to,
            } => self.event(
                owner,
                world,
                dim,
                abi::VaultChangeState {
                    header: header::<abi::VaultChangeState>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    from: vault_state(from),
                    to: vault_state(to),
                },
            ),
            BlockChange::Compost {
                player,
                pos,
                item,
                layers,
            } => {
                let e = abi::CompostItem {
                    header: header::<abi::CompostItem>(),
                    player: player.map_or(0, entity_handle),
                    dimension: d,
                    pos: position(pos),
                    item,
                    layers: *layers,
                };
                self.amount(owner, world, dim, (layers, 0..=7), e)
            }
            BlockChange::BrewFuel { pos, fuel, uses } => {
                let e = abi::BrewingFuel {
                    header: header::<abi::BrewingFuel>(),
                    dimension: d,
                    pos: position(pos),
                    fuel,
                    uses: *uses,
                };
                self.amount(owner, world, dim, (uses, 1..=i32::from(i16::MAX)), e)
            }
            BlockChange::FurnaceBurn {
                pos,
                fuel,
                burn_time,
                station,
            } => {
                let e = abi::FurnaceBurn {
                    header: header::<abi::FurnaceBurn>(),
                    dimension: d,
                    pos: position(pos),
                    fuel,
                    burn_time: *burn_time,
                    station: station as u8,
                };
                self.amount(owner, world, dim, (burn_time, 0..=i32::MAX), e)
            }
            BlockChange::Cook {
                pos,
                source,
                result,
                count,
                station,
                slot,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockCook {
                    header: header::<abi::BlockCook>(),
                    dimension: d,
                    pos: position(pos),
                    source,
                    result,
                    count,
                    station: station as u8,
                    slot,
                },
            ),
            BlockChange::Brew {
                pos,
                ingredient,
                fuel,
            } => self.event(
                owner,
                world,
                dim,
                abi::Brew {
                    header: header::<abi::Brew>(),
                    dimension: d,
                    pos: position(pos),
                    ingredient,
                    fuel,
                },
            ),
            BlockChange::Search {
                origin,
                target,
                cart,
                container,
                found,
                pull,
                dropper,
            } => self.event(
                owner,
                world,
                dim,
                abi::InventorySearch {
                    header: header::<abi::InventorySearch>(),
                    dimension: d,
                    origin: position(origin),
                    target: position(target),
                    cart: cart.map_or(0, entity_handle),
                    container: container.map_or(0, entity_handle),
                    found: u8::from(found),
                    pull: u8::from(pull),
                    dropper: u8::from(dropper),
                },
            ),
            BlockChange::Move(moved) => self.event(
                owner,
                world,
                dim,
                abi::InventoryMoveItem {
                    header: header::<abi::InventoryMoveItem>(),
                    dimension: d,
                    from: position(moved.from),
                    to: position(moved.to),
                    from_entity: moved.from_entity.map_or(0, entity_handle),
                    to_entity: moved.to_entity.map_or(0, entity_handle),
                    item: moved.item,
                    count: moved.count,
                    source_initiated: u8::from(moved.source_initiated),
                },
            ),
        }
    }

    /// 带格列表的事件：监听器可以收窄 `cells`。 / An event whose listeners may narrow `cells`.
    fn listed<E: Event>(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        cells: &mut Vec<BlockPos>,
        mut e: E,
    ) -> bool {
        let extras = Extras {
            list: Some(Listed::new(cells)),
            ..Extras::default()
        };
        self.run(owner, world, dim, extras, |hooks, ctx, lease| unsafe {
            hooks.dispatch_listed(&mut e, ctx, lease);
            e.header().flags
        })
    }

    /// 带可改数值的事件：监听器可以在 `range` 里改 `value`。
    /// An event whose listeners may replace `value` within `range`.
    fn amount<E: Event>(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        (value, range): (&mut i32, std::ops::RangeInclusive<i32>),
        mut e: E,
    ) -> bool {
        let extras = Extras {
            amount: Some(Amount::new(value, range)),
            ..Extras::default()
        };
        self.run(owner, world, dim, extras, |hooks, ctx, lease| unsafe {
            hooks.dispatch_listed(&mut e, ctx, lease);
            e.header().flags
        })
    }

    fn event<E: Event>(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        mut e: E,
    ) -> bool {
        self.run(
            owner,
            world,
            dim,
            Extras::default(),
            |hooks, ctx, lease| unsafe {
                hooks.dispatch(&mut e, ctx, lease);
                e.header().flags
            },
        )
    }

    /// 带物品列表的事件：监听器可以改写或清空 `stacks`。
    /// An event whose listeners may rewrite or clear `stacks`.
    fn items<E: Event>(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        stacks: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
        mut e: E,
    ) -> bool {
        let extras = Extras {
            items: Some(Items::new(stacks)),
            ..Extras::default()
        };
        self.run(owner, world, dim, extras, |hooks, ctx, lease| unsafe {
            hooks.dispatch_listed(&mut e, ctx, lease);
            e.header().flags
        })
    }

    fn run(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        extras: Extras<'_>,
        dispatch: impl FnOnce(&HookTable, &mut Call<'_, '_>, Option<&Lease>) -> u16,
    ) -> bool {
        let lease = owner.lease();
        let mut ctx = Call {
            local: Some(owner),
            access: Access::Blocks(BlockAccess {
                world,
                dim,
                list: extras.list,
                amount: extras.amount,
                items: extras.items,
            }),
            now: owner.now(),
            chat: None,
            server: None,
            damage: None,
            stacks: None,
            effects: Vec::new(),
        };
        let flags = dispatch(&self.session().hooks, &mut ctx, lease.as_deref());
        self.append(ctx.effects);
        flags & abi::CANCELLED != 0
    }
}
