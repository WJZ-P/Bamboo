use mc_bamboo_blocks::behaviour::machines::{BrewingStandEntity, FurnaceEntity};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_nbt::{Accounter, Reader, Tag, UNCOMPRESSED_QUOTA};
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_world::chunk::HeightmapKind;

use super::*;
use crate::{
    container::{ContainerKind, kind_at},
    region::block_entity_cell::{self, CellError},
};

impl Call<'_, '_> {
    pub(super) fn dimension_region(&mut self, dim: Handle) -> Result<&mut Region, Status> {
        let dim = dimension(dim)?;
        match &mut self.access {
            Access::World(world) => world.region_mut(dim).ok_or(Status::NOT_OWNED),
            Access::Island(region) if region.dim == dim => Ok(region),
            Access::Island(_) | Access::Global(_) => Err(Status::NOT_OWNED),
            _ => Err(Status::UNAVAILABLE),
        }
    }

    pub(super) fn world_cell(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
    ) -> Result<(&mut Region, BlockPos), Status> {
        let pos = checked_pos(pos)?;
        let whole = matches!(self.access, Access::World(_));
        let region = self.dimension_region(dim)?;
        if !owns_chunk(region, pos.chunk(), whole) {
            return Err(Status::NOT_OWNED);
        }
        Ok((region, pos))
    }

    pub(super) fn read_block_entity(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
    ) -> Result<Vec<u8>, Status> {
        let (region, pos) = self.world_cell(dim, pos)?;
        let tag = block_entity_cell::read(region, pos).map_err(codec_status)?;
        let mut bytes = Vec::new();
        tag.write_network(&mut bytes);
        Ok(bytes)
    }

    pub(super) fn write_block_entity(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        bytes: &[u8],
    ) -> Result<(), Status> {
        let (region, pos) = self.world_cell(dim, pos)?;
        let mut reader = Reader::new(
            bytes,
            Accounter::with_depth(UNCOMPRESSED_QUOTA, mc_bamboo_plugin::fields::VALUE_DEPTH),
        );
        let tag = Tag::Compound(
            reader
                .compound()
                .map_err(|e| fail!(INVALID, "bad NBT: {e}"))?,
        );
        if reader.read() != bytes.len() {
            return Err(fail!(INVALID, "bytes left over after the NBT compound"));
        }
        block_entity_cell::set_data(region, pos, &tag).map_err(codec_status)
    }

    pub(super) fn container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        index: i32,
    ) -> Result<abi::Item, Status> {
        let item = self.copy_container_slot(dim, pos, index)?;
        Ok(if item.is_empty() {
            abi::Item::default()
        } else {
            abi::Item {
                id: item.item,
                count: item.count,
            }
        })
    }

    pub(super) fn copy_container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        index: i32,
    ) -> Result<ItemStack, Status> {
        let (region, pos) = self.world_cell(dim, pos)?;
        let (container, slot) = Container::at(region, pos, index)?;
        Ok(container.item(region, pos, slot))
    }

    pub(super) fn write_container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        index: i32,
        item: &ItemStack,
    ) -> Result<(), Status> {
        let (region, pos) = self.world_cell(dim, pos)?;
        let (container, slot) = Container::at(region, pos, index)?;
        if item.count > container.stack_limit() {
            return Err(Status::INVALID);
        }
        container.set(region, pos, slot, item.clone())
    }

    pub(super) fn set_container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        index: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        let (region, pos) = self.world_cell(dim, pos)?;
        let (container, slot) = Container::at(region, pos, index)?;
        if value.count < 0
            || !(0..mc_bamboo_data::items::ITEMS.len() as i32).contains(&value.id)
            || (value.id == mc_bamboo_data::items::AIR) != (value.count == 0)
        {
            return Err(Status::INVALID);
        }
        let current = container.item(region, pos, slot);
        let mut next = if current.item == value.id {
            current
        } else {
            ItemStack::new(value.id, value.count)
        };
        if value.count > next.max_stack_size().min(container.stack_limit()) {
            return Err(Status::INVALID);
        }
        next.count = value.count;
        container.set(region, pos, slot, next)
    }

    pub(super) fn biome(&mut self, dim: Handle, pos: abi::BlockPos) -> Result<u32, Status> {
        let whole = matches!(self.access, Access::World(_));
        let (region, pos) = self.world_cell(dim, pos)?;
        let zoom = crate::biome_lookup::zoom_seed(region.global.world_gen.seed);
        let (x, y, z) =
            mc_bamboo_worldgen::biome_manager::fiddled_corner(zoom, pos.x, pos.y, pos.z);
        if !owns_chunk(region, ChunkPos::new(x >> 2, z >> 2), whole) {
            return Err(Status::NOT_OWNED);
        }
        region.chunks.noise_biome(x, y, z).ok_or(Status::NOT_OWNED)
    }

    pub(super) fn heightmap(
        &mut self,
        dim: Handle,
        x: i32,
        z: i32,
        kind: u8,
    ) -> Result<i32, Status> {
        let (region, pos) = self.world_cell(dim, abi::BlockPos { x, y: 0, z })?;
        let kind = match kind {
            abi::HEIGHT_WORLD_SURFACE => HeightmapKind::WorldSurface,
            abi::HEIGHT_OCEAN_FLOOR => HeightmapKind::OceanFloor,
            abi::HEIGHT_MOTION_BLOCKING => HeightmapKind::MotionBlocking,
            abi::HEIGHT_MOTION_BLOCKING_NO_LEAVES => HeightmapKind::MotionBlockingNoLeaves,
            _ => return Err(fail!(INVALID, "there is no heightmap {kind}")),
        };
        Ok(region
            .chunks
            .chunk(pos.chunk())
            .heightmap_y(kind, (x & 15) as usize, (z & 15) as usize))
    }
}

fn codec_status(error: CellError) -> Status {
    match error {
        CellError::NotABlockEntity => Status::NOT_FOUND,
        CellError::Codec(e) => fail!(INVALID, "the block entity cannot be read: {e:?}"),
    }
}

pub(super) fn owns_chunk(region: &Region, pos: ChunkPos, whole: bool) -> bool {
    region.chunks.is_loaded(pos)
        && (whole
            || region
                .plugins
                .as_ref()
                .and_then(|plugin| plugin.owner.as_ref())
                .and_then(|owner| owner.chunks.as_ref())
                .is_none_or(|chunks| chunks.contains(&pos)))
}

enum Container {
    Stored(ContainerKind),
    Furnace,
    BrewingStand,
}

impl Container {
    fn at(region: &Region, pos: BlockPos, slot: i32) -> Result<(Self, usize), Status> {
        let (container, len) = if let Some(entity) = region.block_entities.get::<FurnaceEntity>(pos)
        {
            (Self::Furnace, entity.items().len())
        } else if let Some(entity) = region.block_entities.get::<BrewingStandEntity>(pos) {
            (Self::BrewingStand, entity.items().len())
        } else {
            let kind = kind_at(region, pos)
                .filter(|kind| *kind != ContainerKind::EnderChest)
                .ok_or(Status::NOT_FOUND)?;
            (Self::Stored(kind), kind.slots())
        };
        let slot = usize::try_from(slot).map_err(|_| Status::INVALID)?;
        if slot >= len {
            return Err(fail!(
                INVALID,
                "slot {slot} is not 0 to {}",
                len.saturating_sub(1)
            ));
        }
        Ok((container, slot))
    }

    fn stack_limit(&self) -> i32 {
        match self {
            Self::Stored(ContainerKind::ChiseledBookshelf | ContainerKind::Jukebox) => 1,
            _ => mc_bamboo_blocks::container::CONTAINER_STACK_LIMIT,
        }
    }

    fn item(&self, region: &mut Region, pos: BlockPos, slot: usize) -> ItemStack {
        match self {
            Self::Stored(_) => {
                crate::container_loot::unpack_at(region, pos);
                region
                    .containers
                    .get(&pos)
                    .and_then(|entry| entry.slots.get(slot))
            }
            Self::Furnace => region
                .block_entities
                .get::<FurnaceEntity>(pos)
                .and_then(|e| e.items().get(slot)),
            Self::BrewingStand => region
                .block_entities
                .get::<BrewingStandEntity>(pos)
                .and_then(|e| e.items().get(slot)),
        }
        .cloned()
        .unwrap_or_else(ItemStack::empty)
    }

    fn set(
        self,
        region: &mut Region,
        pos: BlockPos,
        slot: usize,
        stack: ItemStack,
    ) -> Result<(), Status> {
        if matches!(self, Self::Stored(_)) {
            let check_placement = !stack.is_empty();
            let written = crate::command::slots::set_block_slot(
                region,
                pos,
                slot as i32,
                stack,
                check_placement,
            );
            return if written {
                Ok(())
            } else {
                Err(Status::REFUSED)
            };
        }
        let (mut level, ticks) = region.block_level();
        let mut world = BlockWorld::new(&mut level, ticks);
        let written = match self {
            Self::Stored(_) => unreachable!("容器表已处理"),
            Self::Furnace => {
                world.with_block_entity::<FurnaceEntity, _>(pos, |e, _| e.set_item(slot, stack))
            }
            Self::BrewingStand => world
                .with_block_entity::<BrewingStandEntity, _>(pos, |e, _| e.set_item(slot, stack)),
        };
        let effects = world.into_effects();
        crate::plugin::hiding::send_openly(region, &effects);
        written.ok_or(Status::REFUSED)?;
        block_entity_cell::set_changed(region, pos);
        Ok(())
    }
}

impl Call<'_, '_> {
    /// Only ordinary storage slots can be written without invoking gameplay
    /// between edits. Resolve every conflict before even creating an empty chest.
    pub(super) fn compare_and_set(
        &mut self,
        mut target: abi::DataTarget,
        edits: &[mc_bamboo_plugin::SlotChange],
    ) -> Result<i32, Status> {
        fn conflict(current: &ItemStack, expected: &ItemStack) -> bool {
            current != expected || current.bundle_selected != expected.bundle_selected
        }
        let indexes = || {
            let index = |e: &mc_bamboo_plugin::SlotChange| match e.slot {
                0..36 => inventory_index(e.slot),
                _ => Err(Status::INVALID),
            };
            edits.iter().map(index).collect::<Result<Vec<_>, _>>()
        };
        if let Some(session) = self.saved_player(&mut target)? {
            let slots = indexes()?;
            let mut clash = None;
            let done = session.files.edit(target.owner, |data| {
                let mut inventory = player_files::inventory(data);
                for (&slot, e) in slots.iter().zip(edits) {
                    if conflict(&inventory.slots[slot], &e.expected) {
                        clash = Some(e.slot);
                        return Err(Status::REFUSED);
                    }
                }
                for (&slot, e) in slots.iter().zip(edits) {
                    inventory.slots[slot].clone_from(&e.replacement);
                }
                player_files::store_inventory(data, &inventory);
                Ok(-1)
            });
            return clash.map_or(done, Ok);
        }
        match target.kind {
            abi::DATA_PLAYER => {
                let (region, id) = self.owned_region(target.owner)?;
                let p = region.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
                let slots = indexes()?;
                for (&slot, e) in slots.iter().zip(edits) {
                    if conflict(&p.inventory.slots[slot], &e.expected) {
                        return Ok(e.slot);
                    }
                }
                for (&slot, e) in slots.iter().zip(edits) {
                    p.inventory.slots[slot] = e.replacement.clone();
                }
                for slot in slots {
                    crate::inventory::send_slot(p, &mut region.links, slot);
                }
            }
            abi::DATA_BLOCK_ENTITY => {
                let (r, pos) = self.world_cell(target.owner, target.pos)?;
                let kind = kind_at(r, pos).ok_or(Status::NOT_FOUND)?;
                if !matches!(kind, ContainerKind::Chest | ContainerKind::Barrel) {
                    return Err(Status::REFUSED);
                }
                let entry = r.containers.get(&pos);
                if entry.is_some_and(|c| {
                    c.loot_table.is_some() || c.kind != kind || c.slots.len() != kind.slots()
                }) {
                    return Err(Status::REFUSED);
                }
                if edits.iter().any(|e| {
                    e.slot < 0
                        || e.slot as usize >= kind.slots()
                        || e.replacement.count > mc_bamboo_blocks::container::CONTAINER_STACK_LIMIT
                }) {
                    return Err(Status::INVALID);
                }
                let empty = ItemStack::empty();
                for e in edits {
                    let old = entry.map_or(&empty, |c| &c.slots[e.slot as usize]);
                    if conflict(old, &e.expected) {
                        return Ok(e.slot);
                    }
                }
                let chest = crate::container::entry_at(r, pos, kind);
                for e in edits {
                    chest.slots[e.slot as usize] = e.replacement.clone();
                }
                block_entity_cell::set_changed(r, pos);
            }
            _ => return Err(Status::INVALID),
        }
        Ok(-1)
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    use crate::world::tests::Harness;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_plugin::SlotChange;

    #[test]
    fn batch_commit_never_opens_loot_or_partially_writes_a_chest() {
        let mut server = Harness::new(2);
        let _client = server.join_and_settle("Shopper");
        let r = server.region();
        let pos = BlockPos::new(8, -60, 8);
        assert!(r.chunks.is_loaded(pos.chunk()));
        assert!(r.chunks.set_block(pos, blocks::CHEST));
        let target = abi::DataTarget::block_entity(r.dim.index() as u64, position(pos));
        let commit = |r: &mut Region, edits: &[SlotChange]| {
            Call {
                local: None,
                access: Access::Island(r),
                now: 0,
                chat: None,
                server: None,
                damage: None,
                stacks: None,
                effects: Vec::new(),
            }
            .compare_and_set(target, edits)
        };
        let mut edits = [0, 26].map(|slot| SlotChange {
            slot,
            expected: ItemStack::empty(),
            replacement: ItemStack::new(items::DIAMOND, 3),
        });
        let entry = crate::container::entry_at(r, pos, ContainerKind::Chest);
        entry.loot_table = Some("minecraft:chests/simple_dungeon".to_owned());
        assert_eq!(commit(r, &edits), Err(Status::REFUSED));
        let entry = crate::container::entry_at(r, pos, ContainerKind::Chest);
        assert_eq!(
            entry.loot_table.take().as_deref(),
            Some("minecraft:chests/simple_dungeon")
        );
        entry.slots[26] = ItemStack::new(items::DIAMOND, 1);
        assert_eq!(commit(r, &edits), Ok(26));
        assert!(r.containers.get(&pos).unwrap().slots[0].is_empty());
        edits[1].expected = ItemStack::new(items::DIAMOND, 1);
        assert_eq!(commit(r, &edits), Ok(-1));
        let chest = r.containers.get(&pos).unwrap();
        assert_eq!(chest.slots[0].count, 3);
        assert_eq!(chest.slots[26].count, 3);
        assert_eq!(commit(r, &edits), Ok(0));
    }
}
