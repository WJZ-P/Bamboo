//! 把已加载区块交给生成器，再把改动应用到实时世界。
//!
//! Give generation code the loaded chunks and commit its changes to the live level.

use mc_bamboo_blocks::{
    BlockState, World,
    world::{UPDATE_CLIENTS, UPDATE_KNOWN_SHAPE},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{blocks, registries, state_cell};
use mc_bamboo_world::chunk::HeightmapKind;
use mc_bamboo_worldgen::{
    feature::{FeatureChunks, FeatureResult, Heightmaps, world::FeatureWorld},
    random::{Random, WorldgenRandom},
};

use crate::{inbound::PlayerId, interaction, plugin::block_log::COMMAND, region::Region};

/// 取中心和 8 个相邻区块的当前方块、群系与高度图（按这个岛所在维度的世界高度）。
///
/// Snapshot live blocks, biomes and heightmaps of a chunk and its eight
/// neighbours, at the height of the island's dimension.
pub(super) fn read(region: &Region, center: ChunkPos) -> FeatureChunks {
    let level = region.chunks.height();
    let mut heights = [Heightmaps::new(level.min_y()); 9];
    let mut biomes = std::array::from_fn(|_| Vec::new());
    let blocks = std::array::from_fn(|index| {
        let chunk = chunk_at(center, index);
        if !region.chunks.is_loaded(chunk) {
            return vec![vec![state_cell(blocks::AIR); 256]; level.height() as usize];
        }
        let chunk = region.chunks.chunk(chunk);
        for x in 0..16 {
            for z in 0..16 {
                let cell = x * 16 + z;
                let height = |kind| chunk.heightmap_y(kind, x, z) - 1;
                let column = &mut heights[index];
                column.world_surface[cell] = height(HeightmapKind::WorldSurface);
                column.ocean_floor[cell] = height(HeightmapKind::OceanFloor);
                column.motion_blocking[cell] = height(HeightmapKind::MotionBlocking);
                column.motion_blocking_no_leaves[cell] =
                    height(HeightmapKind::MotionBlockingNoLeaves);
                column.world_surface_wg[cell] = column.world_surface[cell];
                column.ocean_floor_wg[cell] = column.ocean_floor[cell];
            }
        }
        biomes[index] = chunk
            .sections()
            .iter()
            .map(|section| (0..64).map(|index| section.biomes().get(index)).collect())
            .collect();
        (level.min_y()..level.top_y())
            .map(|y| {
                (0..16)
                    .flat_map(|x| (0..16).map(move |z| state_cell(chunk.block(x, y, z))))
                    .collect()
            })
            .collect()
    });
    FeatureChunks {
        center_x: center.x,
        center_z: center.z,
        min_y: level.min_y(),
        height: level.height(),
        blocks,
        biomes,
        heights,
        post_processing: std::array::from_fn(|_| Vec::new()),
    }
}

/// 向实时区块查询放置快照之外的高度。
///
/// Read the height from a live chunk outside the placement snapshot.
fn height(
    region: &Region,
    kind: mc_bamboo_worldgen::feature::world::HeightmapKind,
    x: i32,
    z: i32,
) -> i32 {
    use mc_bamboo_worldgen::feature::world::HeightmapKind as Source;
    let kind = match kind {
        Source::WorldSurface | Source::WorldSurfaceWg => HeightmapKind::WorldSurface,
        Source::OceanFloor | Source::OceanFloorWg => HeightmapKind::OceanFloor,
        Source::MotionBlocking => HeightmapKind::MotionBlocking,
        Source::MotionBlockingNoLeaves => HeightmapKind::MotionBlockingNoLeaves,
    };
    region
        .chunks
        .column_height(kind, x, z)
        .unwrap_or(region.chunks.height().min_y())
}

/// 以当前区块的方块和高度图补全生成视图。
/// Back the generation view with live block and height reads.
pub(super) fn with_live_chunks<'a, T>(
    region: &Region,
    world: FeatureWorld<'a>,
    place: impl FnOnce(FeatureWorld<'_>) -> T,
) -> T {
    let height = |kind, x, z| height(region, kind, x, z);
    let block = |x, y, z| region.chunks.block(BlockPos::new(x, y, z));
    place(world.with_live_chunks(&height, &block))
}

fn chunk_at(center: ChunkPos, index: usize) -> ChunkPos {
    ChunkPos::new(
        center.x + (index % 3) as i32 - 1,
        center.z + (index / 3) as i32 - 1,
    )
}

/// 将生成器写入的状态、方块实体和计划更新交给实时区块。
///
/// Commit the generated states, block entities and updates to live chunks.
pub(super) fn apply(
    region: &mut Region,
    id: PlayerId,
    input: &FeatureChunks,
    result: FeatureResult,
) {
    let center = ChunkPos::new(input.center_x, input.center_z);
    let min_y = input.min_y;
    let outer = region.block_changes.blame(COMMAND);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for (index, (old, new)) in input.blocks.iter().zip(&result.blocks).enumerate() {
            let chunk = chunk_at(center, index);
            let x0 = chunk.x << 4;
            let z0 = chunk.z << 4;
            if !world.is_loaded(BlockPos::new(x0, min_y, z0)) {
                continue;
            }
            for (y, (old, new)) in old.iter().zip(new).enumerate() {
                for (xz, (&old, &new)) in old.iter().zip(new).enumerate() {
                    if old != new {
                        let pos = BlockPos::new(
                            x0 + (xz / 16) as i32,
                            min_y + y as i32,
                            z0 + (xz % 16) as i32,
                        );
                        world.set_block(
                            pos,
                            BlockState(u32::from(new)),
                            UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE,
                        );
                    }
                }
            }
        }
        for (x, y, z, state) in result.extra_blocks {
            let pos = BlockPos::new(x, y, z);
            world.set_block(pos, BlockState(state), UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE);
        }
        for (x, y, z) in result.post_processing {
            let pos = BlockPos::new(x, y, z);
            let state = world.block_state(pos);
            let fluid = mc_bamboo_data::state_fluid(state.0).fluid;
            if fluid != registries::fluid::EMPTY {
                world.schedule_fluid_tick(pos, fluid);
            }
        }
        world.into_effects()
    };
    region.block_changes.blame(outer);
    interaction::send_effects(region, Some(id), &effects);
    for ((x, y, z), nbt) in result.block_entities {
        let pos = BlockPos::new(x, y, z);
        if let Err(error) = crate::region::block_entity_cell::write(region, pos, &nbt) {
            tracing::debug!(?pos, ?error, "could not install generated block entity");
        }
    }
    for entity in result.template_entities {
        super::template::spawn_entity(region, entity, true);
    }
    for descriptor in result.entities {
        let Some(kind) =
            mc_bamboo_blocks::entity::mob::MobType::by_entity_type(descriptor.entity_type)
        else {
            continue;
        };
        let (x, y, z) = descriptor.pos;
        let chunk = BlockPos::new(x, y, z).chunk();
        if region.chunks.is_loaded(chunk) {
            let position = Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
            let mut entity = mc_bamboo_blocks::entity::Entity::by_mob_type(kind, position);
            entity.with_mob(|_, mob| mob.persistence_required = descriptor.persistence_required);
            region.entities.spawn(entity);
            region.dirty.mark(chunk);
        }
    }
}

/// 从运行时随机源复制工作状态，放置结束后写回。
///
/// Copy the live random's state for placement and restore its advanced state afterwards.
pub(super) fn random(region: &Region) -> WorldgenRandom {
    WorldgenRandom::new(Random::Legacy(region.random.source().clone()))
}

/// 写回放置已经消耗过的随机源状态。
///
/// Commit the random state advanced by placement.
pub(super) fn restore_random(region: &Region, random: &WorldgenRandom) {
    if let Random::Legacy(random) = random.source() {
        region.random.source().set_seed_raw(random.seed());
    }
}
