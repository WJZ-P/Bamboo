//! 在实际岛和区块上重放单区块刷怪和门的随机刻。
//!
//! Replay single-chunk spawning and portal random ticks on real island and chunk state.

use mc_bamboo_blocks::{
    LevelRandom, World,
    entity::{Entity, mob::MobType, mob::natural},
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::{blocks, registries::biome, spawning::MobCategory};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use mc_bamboo_world::light::{DataLayer, generate::GeneratedLight};
use mc_bamboo_worldgen::structure::{
    pipeline::{StartPieces, WorldStructureStart, WorldStructureStarts},
    start::{BoundingBox, StructurePiece, chunk_pos_pack},
};
use uuid::Uuid;

use crate::{
    inbound::PlayerId, player::Player, region::Region, region::RegionColumn,
    world_state::Difficulty,
};

/// 单群系地形夹具、可选结构件和已有的末影人。
///
/// A single-biome terrain fixture, with optional structure pieces and an existing enderman.
pub struct DimensionSpawnScene {
    pub dim: DimId,
    pub biome: u32,
    pub chunk: ChunkPos,
    pub floor: u32,
    pub floors: Vec<i32>,
    pub roof: Option<i32>,
    /// 覆盖表所属结构。 Structure whose override is queried.
    pub structure: Option<String>,
    /// 结构件包围盒。 Structure piece bounds.
    pub pieces: Vec<[i32; 6]>,
    /// 地面到顶棚之间灌水。 Flood the space between floor and roof.
    pub underwater: bool,
    pub charged: bool,
    pub category: MobCategory,
    pub seed: i64,
    pub steps: usize,
}

/// 单列传送门的随机刻夹具。
///
/// Random-tick fixture for a column of portal blocks.
pub struct PortalSpawnScene {
    pub dim: DimId,
    pub seed: i64,
    pub difficulty: Difficulty,
    pub spawn_mobs: bool,
    pub spawn_monsters: bool,
    pub nearby: bool,
    pub floor: u32,
    pub chicken: bool,
}

/// 实体种类、实际落点、传送门冷却，掠夺者另比队长标记、旗帜判定和主手。
///
/// Type, position, portal cooldown and pillager leader flag, captain check and main hand.
pub type SpawnedMob = (i32, [f64; 3], i32, Option<(bool, bool, i32)>);

/// RNG 末态、类别计数，以及顺序排列的实体种类、位置和传送门冷却。
///
/// Final RNG state, category count, and ordered entity types, positions and cooldowns.
#[derive(Debug, PartialEq)]
pub struct NaturalSpawnSample {
    pub random: i64,
    pub count: i32,
    pub spawned: Vec<SpawnedMob>,
}

fn region(dim: DimId, seed: i64) -> Region {
    let mut region = Region::with_keys(2, 20, false, false, crate::secure_chat::empty_keys());
    crate::island::into_dimension(&mut region, dim);
    region.global.world_gen = region.global.world_gen.for_dimension(dim);
    region.tick_levels.disable();
    region.random = LevelRandom::new(seed);
    region.spawn_per_player_cap = true;
    region
}

fn add_player(region: &mut Region, position: Vec3) {
    let mut player = Player::new(
        PlayerId(1),
        Uuid::from_u128(1),
        "Spawn".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        position,
    );
    player.dim = region.dim;
    region.insert_player(player);
}

fn entity_sample(entity: Entity) -> SpawnedMob {
    let mob = entity.kind.mob().expect("spawn fixture produces mobs");
    let Vec3 { x, y, z } = entity.position;
    let patrol = (mob.mob_type == MobType::Pillager).then(|| {
        (
            mob.raider.patrol_leader,
            mc_bamboo_blocks::entity::mob::raider::is_captain(mob),
            mob.equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
                .item,
        )
    });
    (
        mob.mob_type.entity_type(),
        [x, y, z],
        mob.portal_cooldown,
        patrol,
    )
}

fn load_column(
    region: &mut Region,
    chunk: ChunkPos,
    biome: u32,
    structures: Option<mc_bamboo_nbt::Tag>,
) {
    let mut column = Box::new(if region.dim == DimId::Overworld {
        RegionColumn::from_template()
    } else {
        RegionColumn::empty_for(region.facts)
    });
    if let Some(tag) = structures {
        column.set_structures(tag);
    }
    if region.dim == DimId::End {
        let sections = region.chunks.height().light_section_count();
        column.set_generated_light(GeneratedLight {
            sky: vec![Some(DataLayer::Filled(15)); sections],
            block: vec![None; sections],
        });
    }
    assert!(region.deliver_column(chunk, column).is_ok());
    region.chunks.resolve_biomes(chunk, |_, _| biome);
}

/// 逐刻重建刷怪状态，并在指定区块走正式刷怪路径。
///
/// Rebuild spawn state per tick and call the production spawner on the selected chunk.
pub fn replay_dimension_spawns(
    scene: &DimensionSpawnScene,
) -> Result<Vec<NaturalSpawnSample>, String> {
    let mut region = region(scene.dim, scene.seed);
    if scene.dim == DimId::Overworld {
        // 水域场景从空柱铺水，海平面为 63。门的单格场景仍用超平坦模板。
        // Water scenes start with empty columns at sea level 63. The portal keeps its flat template.
        region.global.world_gen.level_type = crate::world_options::LevelType::Normal;
    }
    region.global.difficulty = Difficulty::Normal;
    let chunk = scene.chunk;
    let x0 = chunk.x * 16;
    let z0 = chunk.z * 16;
    let first_floor = *scene.floors.first().ok_or("spawn scene has no floor")?;
    let mut starts = WorldStructureStarts::default();
    let mut references = mc_bamboo_worldgen::structure::References::new();
    if let Some(structure) = &scene.structure {
        starts.insert(WorldStructureStart {
            structure: structure.clone(),
            chunk_x: chunk.x,
            chunk_z: chunk.z,
            references: 0,
            pieces: StartPieces::Sparse(
                scene
                    .pieces
                    .iter()
                    .map(|&[x1, y1, z1, x2, y2, z2]| StructurePiece {
                        piece_type: "minecraft:nebcr".to_owned(),
                        bounding_box: BoundingBox {
                            min_x: x1,
                            min_y: y1,
                            min_z: z1,
                            max_x: x2,
                            max_y: y2,
                            max_z: z2,
                        },
                        orientation: -1,
                        ground_level_delta: 0,
                    })
                    .collect(),
            ),
            terrain_adaptation: false,
        });
        references.insert(structure.clone(), vec![chunk_pos_pack(chunk.x, chunk.z)]);
    }
    let empty = WorldStructureStarts::default();
    for cx in chunk.x - 2..=chunk.x + 2 {
        for cz in chunk.z - 2..=chunk.z + 2 {
            let pos = ChunkPos::new(cx, cz);
            let tag = if references.is_empty() {
                None
            } else {
                Some(crate::worldgen_structures::encode_structures(
                    &region.global.world_gen,
                    if chunk == pos { &starts } else { &empty },
                    &references,
                )?)
            };
            load_column(&mut region, pos, scene.biome, tag);
        }
    }
    for x in x0 - 32..x0 + 48 {
        for z in z0 - 32..z0 + 48 {
            if scene.dim == DimId::Overworld {
                // 去掉超平坦模板地表以下的方块，随后只铺场景指定的生成面。
                // Clear the flat template below its surface before laying the fixture floors.
                let surface = region
                    .chunks
                    .world_surface_y(BlockPos::new(x, 0, z))
                    .unwrap();
                for y in region.chunks.height().min_y()..surface {
                    region.chunks.set_block(BlockPos::new(x, y, z), blocks::AIR);
                }
            }
            for &y in &scene.floors {
                region.chunks.set_block(BlockPos::new(x, y, z), scene.floor);
            }
            if let Some(roof) = scene.roof {
                if scene.underwater {
                    for y in first_floor + 1..roof {
                        region
                            .chunks
                            .set_block(BlockPos::new(x, y, z), blocks::WATER);
                    }
                }
                region
                    .chunks
                    .set_block(BlockPos::new(x, roof, z), blocks::BEDROCK);
            }
        }
    }
    region.chunks.finish_light_updates();
    let y = f64::from(first_floor + 1);
    add_player(
        &mut region,
        Vec3::new(f64::from(x0) - 32.0, y, f64::from(z0) + 8.5),
    );
    // 主世界把出生点移出刷怪区，另外两维仍验证同坐标不同维度。
    // Keep spawn clear in the overworld and test coincident coordinates in other dimensions.
    let offset = if scene.dim == DimId::Overworld {
        256
    } else {
        8
    };
    region.global.spawn.pos = BlockPos::new(x0 + offset, first_floor + 1, z0 + 8);
    if scene.charged {
        let (mut level, ticks) = region.block_level();
        World::new(&mut level, ticks).spawn_entity(Entity::by_mob_type(
            MobType::Enderman,
            Vec3::new(f64::from(x0) + 8.5, y, f64::from(z0) + 8.5),
        ));
    }
    let params = super::spawn_params(&region, super::spawn_candidate_count(&region) as i32);
    let mut samples = Vec::with_capacity(scene.steps);
    for _ in 0..scene.steps {
        let present = region.entities.len();
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let mut state = natural::SpawnState::create(&world, params.spawnable_chunk_count);
        let mut categories = state.filtered_categories(params.spawn_enemies, true);
        categories.retain(|&category| category == scene.category);
        natural::spawn_for_chunk(&mut world, chunk, &mut state, &params, &categories);
        samples.push(NaturalSpawnSample {
            random: world.random().seed(),
            count: state.count(scene.category),
            spawned: region
                .entities
                .iter()
                .skip(present)
                .map(entity_sample)
                .collect(),
        });
    }
    Ok(samples)
}

/// 在竹林里分别检查熊猫的放置和自然生成规则。
/// Check panda placement and natural spawn rules in a bamboo jungle.
pub fn replay_panda_spawn_checks(grass: bool, water: bool) -> [bool; 2] {
    let mut region = region(DimId::Overworld, 42);
    load_column(
        &mut region,
        ChunkPos::new(0, 0),
        biome::BAMBOO_JUNGLE as u32,
        None,
    );
    let pos = BlockPos::new(8, 64, 8);
    let floor = if grass {
        blocks::GRASS_BLOCK
    } else {
        blocks::AIR
    };
    region.chunks.set_block(pos.below(), floor);
    region
        .chunks
        .set_block(pos, if water { blocks::WATER } else { blocks::AIR });
    let (mut level, ticks) = region.block_level();
    natural::sample_spawn_checks(&World::new(&mut level, ticks), MobType::Panda, pos, 63)
}

/// 经方块行为分派重放传送门随机刻。
///
/// Replay a portal random tick through block behaviour dispatch.
pub fn replay_portal_spawn(scene: &PortalSpawnScene) -> NaturalSpawnSample {
    let mut region = region(scene.dim, scene.seed);
    region.global.difficulty = scene.difficulty;
    region.global.block_rules.spawn_mobs = scene.spawn_mobs;
    region.global.block_rules.spawn_monsters = scene.spawn_monsters;
    load_column(&mut region, ChunkPos::new(0, 0), biome::PLAINS as u32, None);
    region
        .chunks
        .set_block(BlockPos::new(1, 63, 1), scene.floor);
    for y in 64..=66 {
        region
            .chunks
            .set_block(BlockPos::new(1, y, 1), blocks::NETHER_PORTAL);
    }
    let x = if scene.nearby { 0.0 } else { 160.0 };
    add_player(&mut region, Vec3::new(x, 64.0, 0.0));
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    if scene.chicken {
        world.spawn_entity(Entity::by_mob_type(
            MobType::Chicken,
            Vec3::new(1.5, 64.0, 4.5),
        ));
    }
    let pos = BlockPos::new(1, 66, 1);
    let portal = world.block_state(pos);
    if portal.is_randomly_ticking() {
        portal.random_tick(&mut world, pos);
    }
    let random = world.random().seed();
    let spawned: Vec<_> = region.entities.iter().map(entity_sample).collect();
    NaturalSpawnSample {
        random,
        count: spawned.len() as i32 - i32::from(scene.chicken),
        spawned,
    }
}

/// 在相邻帧之间保留玩家距离追踪器。 / Keep the player distance tracker across frames.
#[derive(Default)]
pub struct SpawnOrderReplay(super::SpawnOrder);

impl SpawnOrderReplay {
    /// 按玩家编号更新位置，重排已筛选的区块，返回筛选前的候选数。
    /// Update players by index, order filtered chunks and return the unfiltered count.
    pub fn order(&mut self, centers: &[[i32; 2]], chunks: &mut Vec<ChunkPos>) -> usize {
        let count = self.0.sync(
            centers
                .iter()
                .enumerate()
                .map(|(id, &[x, z])| (PlayerId(id as i32), ChunkPos::new(x, z))),
        );
        self.0.reorder(chunks);
        count
    }
}
