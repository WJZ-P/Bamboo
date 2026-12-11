use mc_bamboo_blocks::behaviour::machines::{BrewingStandEntity, FurnaceEntity};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_nbt::{Accounter, Reader, Tag};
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

    fn world_cell(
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
        let mut reader = Reader::new(bytes, Accounter::uncompressed_quota());
        let tag = Tag::Compound(reader.compound().map_err(|_| Status::INVALID)?);
        if reader.read() != bytes.len() {
            return Err(Status::INVALID);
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
            _ => return Err(Status::INVALID),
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
        CellError::Codec(_) => Status::INVALID,
    }
}

fn owns_chunk(region: &Region, pos: ChunkPos, whole: bool) -> bool {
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
            return Err(Status::INVALID);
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
        crate::interaction::send_effects(region, None, &effects);
        written.ok_or(Status::REFUSED)?;
        block_entity_cell::set_changed(region, pos);
        Ok(())
    }
}
