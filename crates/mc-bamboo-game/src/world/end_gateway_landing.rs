//! 主控等折跃门所需的区块交付，落在出口岛。
//!
//! The master waits for the chunks a gateway needs and resolves its landing island.

use mc_bamboo_blocks::{
    BlockState, World as BlockWorld,
    behaviour::{
        machines::{PistonMoving, ShulkerBoxEntity},
        misc::end_gateway::EndGatewayBlockEntity,
    },
    shape,
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{BlockClass, blocks};
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    store::ChunkStore,
    ticket::TicketType,
};
use mc_bamboo_worldgen::feature::end_gateway::for_each_block as gateway_blocks;

use super::{World, portal_landing::PortalExit};
use crate::{end_gateway, region::Region};

fn highest_section_top(chunks: &ChunkStore, pos: ChunkPos) -> Option<i32> {
    let chunk = chunks.chunk(pos);
    let section = chunk
        .sections()
        .iter()
        .rposition(|section| !section.is_empty())?;
    Some(chunk.height().min_y() + (section as i32 + 1) * 16 - 1)
}

fn state_at(chunks: &ChunkStore, pos: BlockPos) -> BlockState {
    BlockState(chunks.block(pos).unwrap_or(blocks::VOID_AIR))
}

fn full_collision(region: &Region, pos: BlockPos, state: BlockState) -> bool {
    if state.block().dynamic_shape {
        match state.class() {
            BlockClass::MovingPistonBlock => {
                return region
                    .block_entities
                    .get::<PistonMoving>(pos)
                    .is_some_and(|piston| shape::is_full_block(&piston.collision_shape()));
            }
            BlockClass::ShulkerBoxBlock => {
                return region
                    .block_entities
                    .get::<ShulkerBoxEntity>(pos)
                    .is_none_or(|box_entity| {
                        shape::is_unit_cube(&[box_entity.bounding_box(state)])
                    });
            }
            _ => {}
        }
    }
    state.is_collision_shape_full_block()
}

fn tallest_block(region: &Region, origin: BlockPos, radius: i32, force: bool) -> BlockPos {
    let min_y = region.chunks.chunk(origin.chunk()).height().min_y();
    end_gateway::tallest_block(
        origin,
        radius,
        force,
        min_y,
        |x, z| {
            region
                .chunks
                .world_surface_y(BlockPos::new(x, 0, z))
                .unwrap_or(min_y)
        },
        |pos| state_at(&region.chunks, pos),
        |pos, state| full_collision(region, pos, state),
    )
}

impl World {
    fn gateway_chunk_ready(&self, dim: DimId, chunk: ChunkPos) -> Option<RegionId> {
        let id = self.islands.island_of_chunk_in(dim, chunk)?;
        (self.islands.is_parked(id) && self.islands.acks_handed_back(id)).then_some(id)
    }

    /// 搜索票只要求 full。等落点决定后才挂半径 3 的传送门票。
    ///
    /// The search needs full chunks. The portal ticket at radius three is for the landing.
    fn gateway_search_ticket(pos: ChunkPos) -> TicketOp {
        TicketOp::WithRadius {
            ty: TicketType::Portal,
            pos,
            radius: 0,
            add: true,
        }
    }

    fn gateway_area(&mut self, dim: DimId, center: BlockPos, radius: i32) -> Option<RegionId> {
        let min = center.offset(-radius, 0, -radius).chunk();
        let max = center.offset(radius, 0, radius).chunk();
        let owner = self.gateway_chunk_ready(dim, center.chunk());
        let mut ready = owner.is_some();
        let mut tickets = Vec::new();
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                let chunk = ChunkPos::new(x, z);
                let holder = self.gateway_chunk_ready(dim, chunk);
                ready &= holder.is_some() && holder == owner;
                if holder.is_none() {
                    tickets.push(Self::gateway_search_ticket(chunk));
                }
            }
        }
        if !tickets.is_empty() {
            self.apply_ticket_ops_in(dim, tickets);
        }
        if ready { owner } else { None }
    }

    /// 读取现有出口，或者在末地按需生成返回折跃门。
    ///
    /// Use the configured exit or generate a return gateway on demand in the End.
    pub(super) fn resolve_end_gateway(&mut self, dim: DimId, entry: BlockPos) -> PortalExit {
        let Some(source) = self.gateway_area(dim, entry, 0) else {
            return PortalExit::Wait;
        };
        let Some(gateway) = self.islands.get(source).and_then(|island| {
            island
                .region
                .block_entities
                .get::<EndGatewayBlockEntity>(entry)
        }) else {
            return PortalExit::Fail;
        };
        let (exit, exact) = gateway.exit();
        let exit = match exit {
            Some(exit) => exit,
            None if dim == DimId::End => {
                let Some(created) = self.create_gateway_exit(entry, exact) else {
                    return PortalExit::Wait;
                };
                created
            }
            None => return PortalExit::Fail,
        };

        let landing = if exact {
            exit
        } else {
            let origin = exit.offset(0, 2, 0);
            let Some(id) = self.gateway_area(dim, origin, 5) else {
                return PortalExit::Wait;
            };
            let region = &self.islands.get(id).expect("出口区块已交付").region;
            tallest_block(region, origin, 5, false).above()
        };

        self.portal_ticket(dim, landing.chunk());
        let Some(island) = self.gateway_chunk_ready(dim, landing.chunk()) else {
            return PortalExit::Wait;
        };
        PortalExit::Ready {
            island,
            pos: Vec3::new(
                f64::from(landing.x) + 0.5,
                f64::from(landing.y),
                f64::from(landing.z) + 0.5,
            ),
            yaw: 0.0,
        }
    }

    fn create_gateway_exit(&mut self, entry: BlockPos, exact: bool) -> Option<BlockPos> {
        let dim = DimId::End;
        let point = end_gateway::tentative_exit(entry, |chunk| {
            let id = self.gateway_area(dim, BlockPos::new(chunk.x * 16, 0, chunk.z * 16), 0)?;
            let region = &self.islands.get(id).expect("探查区块已交付").region;
            Some(highest_section_top(&region.chunks, chunk).is_none())
        })?;
        let candidate = ChunkPos::containing(point.x, point.z);
        let id = self.gateway_area(dim, BlockPos::new(candidate.x * 16, 0, candidate.z * 16), 0)?;
        let region = &self.islands.get(id).expect("候选区块已交付").region;
        let spawn = highest_section_top(&region.chunks, candidate).and_then(|top| {
            end_gateway::valid_spawn(
                candidate,
                top,
                |pos| state_at(&region.chunks, pos),
                |pos, state| full_collision(region, pos, state),
            )
        });
        let origin = spawn.unwrap_or_else(|| end_gateway::fallback_island(point));
        // 半径 16 搜索的边缘也可能放门，额外留出一格给基岩框。
        // The tallest block can be at the edge of the radius; include the bedrock frame.
        let target = self.gateway_area(dim, origin, 17)?;
        let source = self.gateway_chunk_ready(dim, entry.chunk())?;
        let region = &mut self.islands.get_mut(target).expect("目标区块已交付").region;
        if spawn.is_none() {
            place_blocks(region, |write| end_gateway::island_blocks(origin, write));
        }
        let exit = tallest_block(region, origin, 16, true).offset(0, 10, 0);
        place_blocks(region, |write| {
            gateway_blocks((exit.x, exit.y, exit.z), write)
        });
        set_exit(region, exit, entry, false);
        let region = &mut self.islands.get_mut(source).expect("入口区块已交付").region;
        set_exit(region, entry, exit, exact);
        Some(exit)
    }
}

fn place_blocks(region: &mut Region, feature: impl FnOnce(&mut dyn FnMut((i32, i32, i32), u32))) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = BlockWorld::new(&mut level, ticks);
        feature(&mut |(x, y, z), state| {
            world.set_block_and_update(BlockPos::new(x, y, z), BlockState(state));
        });
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

fn set_exit(region: &mut Region, gate: BlockPos, exit: BlockPos, exact: bool) {
    if let Some(gateway) = region.block_entities.get_mut::<EndGatewayBlockEntity>(gate) {
        gateway.set_exit(exit, exact);
        region.touch(gate);
    }
}
