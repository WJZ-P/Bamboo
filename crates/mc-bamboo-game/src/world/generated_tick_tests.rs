//! 生成期排下的计划刻真的让水和岩浆流起来。
//!
//! 每条测试先在一片手工地形上跑真的地物或结构件，把交回的 3×3 按正式的合并和组装做成区块束，
//! 放进世界再推若干刻，看流体走到哪。生成的结果和官方逐条相同由 `gen-world` 对拍，这里只看
//! 「放进世界以后」这一半：装进计划刻表、跨区块、存盘读回以后接着流。
//!
//! Ticks scheduled during generation really make water and lava flow.
//!
//! Each test runs a real feature or structure piece on hand-made terrain, turns the returned
//! 3×3 into columns through the production merge and assembly, puts them into a world, ticks,
//! and looks where the fluid went. `gen-world` compares the generated ticks with vanilla;
//! this covers what happens afterwards: into the tick table, across chunk borders, and on
//! after a save and reload.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{BlockState, state::FluidState};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_data::{blocks, registries::biome, state_cell};
use mc_bamboo_worldgen::{
    feature::{
        CENTER, FeatureChunks, FeatureResult, Heightmaps, geode, geode::GeodeFeature, spring,
        spring::SpringFeature, world::FeatureWorld,
    },
    random::{Algorithm, WorldgenRandom},
    structure::{
        pieces::{HDir, Piece},
        place_step::{StartInput, StartPieces, StepStructure, StructurePlacement},
        processor::ProcessorLists,
    },
};

use super::tests::Harness;
use crate::{
    chunk_codec::{ChunkCodec, InlineCodec},
    region::{RegionColumn, chunk_content::EncodeParts},
    worldgen::GeneratedChunk,
    worldgen_features::{FeatureWrites, merge_feature_writes},
};

const MIN_Y: i32 = -64;
const HEIGHT: i32 = 384;
const HOME: ChunkPos = ChunkPos::new(0, 0);

type Pos = (i32, i32, i32);

/// 以 (0, 0) 为中心的 3×3 地形；玩家站的那几层留空，免得闷在石头里。
///
/// A 3×3 of terrain around (0, 0), leaving the layers the player stands in empty.
fn terrain(block: impl Fn(Pos) -> u32) -> FeatureChunks {
    let cells = |index: usize| {
        let (cx, cz) = (index as i32 % 3 - 1, index as i32 / 3 - 1);
        (MIN_Y..MIN_Y + HEIGHT)
            .map(|y| {
                (0..256)
                    .map(|cell| {
                        state_cell(match y {
                            -60..-50 => blocks::AIR,
                            _ => block((cx * 16 + cell / 16, y, cz * 16 + cell % 16)),
                        })
                    })
                    .collect()
            })
            .collect()
    };
    FeatureChunks {
        center_x: 0,
        center_z: 0,
        min_y: MIN_Y,
        height: HEIGHT,
        blocks: std::array::from_fn(cells),
        biomes: std::array::from_fn(|_| {
            vec![vec![biome::PLAINS as u32; 64]; (HEIGHT / 16) as usize]
        }),
        heights: std::array::from_fn(|_| Heightmaps::new(MIN_Y)),
        post_processing: std::array::from_fn(|_| Vec::new()),
    }
}

/// 跑完的 3×3 按正式的合并和组装变成区块束。
///
/// Turn a finished 3×3 into columns through the production merge and assembly.
fn columns(result: FeatureResult) -> BTreeMap<ChunkPos, Box<RegionColumn>> {
    let mut out = BTreeMap::new();
    for (index, blocks) in result.blocks.into_iter().enumerate() {
        let pos = ChunkPos::new(index as i32 % 3 - 1, index as i32 / 3 - 1);
        let mut chunk = GeneratedChunk {
            dimension: DimId::Overworld,
            blocks,
            biomes: vec![vec![biome::PLAINS as u32; 64]; (HEIGHT / 16) as usize],
            heightmaps: Default::default(),
            post_processing: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        };
        let writes = FeatureWrites {
            slot: CENTER as u8,
            deltas: Vec::new(),
            marks: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: result
                .ticks
                .iter()
                .filter(|tick| (tick.pos.0 >> 4, tick.pos.2 >> 4) == (pos.x, pos.z))
                .copied()
                .collect(),
        };
        merge_feature_writes(&mut chunk, [writes]);
        out.insert(
            pos,
            crate::worldgen::build_region_column(&chunk).expect("组装"),
        );
    }
    out
}

/// 一个已加载模式的世界，玩家在 (0, 0)，3×3 换成给定的区块束。
///
/// A loaded-mode world with a player at (0, 0) and the 3×3 replaced by the given columns.
fn world_with(columns: BTreeMap<ChunkPos, Box<RegionColumn>>) -> Harness {
    let mut server = Harness::new_loaded(3);
    let _client = server.join_and_settle("Kitten");
    for (pos, column) in columns {
        take(&mut server, pos);
        put(&mut server, pos, column);
    }
    server
}

fn take(server: &mut Harness, pos: ChunkPos) -> Box<RegionColumn> {
    let region = server.region();
    region.chunks.finish_light_updates();
    let column = region
        .take_columns(&[pos].into())
        .expect("前提满足")
        .remove(&pos)
        .expect("区块在");
    region.chunks.unload(pos).expect("光照已算完");
    column
}

fn put(server: &mut Harness, pos: ChunkPos, column: Box<RegionColumn>) {
    let region = server.region();
    region.chunks.load(
        pos,
        Box::new(mc_bamboo_world::column::ChunkColumn::from_template()),
    );
    region.insert_column(pos, column).expect("前提满足");
}

fn fluid(server: &mut Harness, (x, y, z): Pos) -> FluidState {
    let state = server.region().chunks.block(BlockPos::new(x, y, z));
    BlockState(state.expect("已加载")).fluid()
}

fn is_water(server: &mut Harness, at: Pos) -> bool {
    mc_bamboo_blocks::fluid::Fluid::of(fluid(server, at))
        == Some(mc_bamboo_blocks::fluid::Fluid::Water)
}

fn run(server: &mut Harness, ticks: usize) {
    for _ in 0..ticks {
        server.tick();
    }
}

/// 官方 `spring_water` 的配置。
/// Vanilla's `spring_water` configuration.
fn water_spring() -> SpringFeature {
    let root: serde_json::Value =
        serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).expect("worldgen json");
    SpringFeature::parse(&root["feature"]["minecraft:spring_water"]).expect("泉水配置")
}

/// 石头里一个跨区块的洞（x 10..=22、y 0..=8、z 4..=12），`at` 处放一眼泉水。
///
/// A cave in stone across a chunk border (x 10..=22, y 0..=8, z 4..=12) with a spring at `at`.
fn cave_with_spring(at: Pos) -> FeatureResult {
    let input = terrain(|(x, y, z)| {
        if (10..=22).contains(&x) && (0..=8).contains(&y) && (4..=12).contains(&z) {
            blocks::AIR
        } else {
            blocks::STONE
        }
    });
    let mut world = FeatureWorld::new(&input, 63, 0).expect("3×3");
    assert!(
        spring::place(&water_spring(), &mut world, at),
        "泉水放在岩壁里"
    );
    world.finish(false)
}

/// 泉水从岩壁落到洞底，再流过区块边界；生成时洞里只有一格源头。
///
/// A spring falls from the wall to the cave floor and flows across the chunk border;
/// generation leaves only the source.
#[test]
fn a_generated_spring_flows_to_the_floor_and_across_the_border() {
    let result = cave_with_spring((9, 5, 8));
    assert_eq!(result.ticks.len(), 1);
    let mut server = world_with(columns(result));
    assert!(fluid(&mut server, (9, 5, 8)).is_source());
    assert!(!is_water(&mut server, (10, 5, 8)), "生成时还没流");

    run(&mut server, 90);
    for y in 0..=5 {
        assert!(is_water(&mut server, (10, y, 8)), "水帘在 y={y} 断了");
    }
    assert!(is_water(&mut server, (16, 0, 8)), "流过区块边界");
    assert!(fluid(&mut server, (9, 5, 8)).is_source(), "源头还在岩壁里");
}

/// 泉眼在旁边那个区块里：这个中心的地物写进邻居，计划刻也记在邻居名下，水照样流过来。
///
/// The spring sits in the neighbouring chunk: the write and its tick both belong to the
/// neighbour, and the water still flows over.
#[test]
fn a_spring_written_into_the_neighbour_chunk_flows_back() {
    let result = cave_with_spring((23, 5, 8));
    let ticks: Vec<_> = result.ticks.iter().map(|tick| tick.pos).collect();
    assert_eq!(ticks, [(23, 5, 8)]);
    let columns = columns(result);
    assert!(columns[&HOME].ticks().is_none());
    assert_eq!(
        columns[&ChunkPos::new(1, 0)]
            .ticks()
            .map(|ticks| ticks.fluid_ticks().count()),
        Some(1)
    );
    let mut server = world_with(columns);
    run(&mut server, 90);
    assert!(is_water(&mut server, (22, 0, 8)));
    assert!(is_water(&mut server, (15, 0, 8)), "流回中心区块");
}

/// 还没流完就卸载存盘，读回来接着流到底。
///
/// Unloaded and saved midway, the water goes on to the floor after the reload.
#[test]
fn a_spring_keeps_flowing_after_a_save_and_reload() {
    let mut server = world_with(columns(cave_with_spring((9, 5, 8))));
    run(&mut server, 12);
    assert!(is_water(&mut server, (10, 5, 8)), "已经开始流");
    assert!(!is_water(&mut server, (10, 0, 8)), "还没到底");

    let column = take(&mut server, HOME);
    assert!(column.ticks().is_some(), "流到一半的刻跟着区块走");
    let packed = InlineCodec.encode(HOME, &column).expect("编码");
    let back = InlineCodec.decode(HOME, &packed).expect("解码");
    put(&mut server, HOME, back.column);
    run(&mut server, 90);
    assert!(is_water(&mut server, (10, 0, 8)), "读回以后流到底");
    assert!(is_water(&mut server, (16, 0, 8)), "也流过区块边界");
}

/// 还没开始流（区块从没到过方块 tick 的档）就存盘读回：生成期的刻要原样写进
/// `fluid_ticks`，延迟 0。
///
/// Saved before the chunk ever ticked: the generation tick goes to `fluid_ticks` as it is,
/// with a delay of 0.
#[test]
fn an_unused_generation_tick_survives_a_save_and_reload() {
    let mut columns = columns(cave_with_spring((9, 5, 8)));
    let packed = InlineCodec.encode(HOME, &columns[&HOME]).expect("编码");
    let back = InlineCodec.decode(HOME, &packed).expect("解码").column;
    let ticks: Vec<_> = back.ticks().expect("有刻").fluid_ticks().collect();
    assert_eq!(ticks.len(), 1);
    assert_eq!(ticks[0].0, BlockPos::new(9, 5, 8));
    assert_eq!(ticks[0].3, 0);
    columns.insert(HOME, back);
    let mut server = world_with(columns);
    run(&mut server, 90);
    assert!(is_water(&mut server, (10, 0, 8)));
}

/// 下界要塞入口中间的岩浆源往下流成一根岩浆柱。
///
/// The lava source in the middle of a fortress entrance flows down into a lava pillar.
#[test]
fn the_fortress_entrance_lava_becomes_a_pillar() {
    let input = terrain(|_| blocks::NETHERRACK);
    let mut world = FeatureWorld::new(&input, 32, 0).expect("3×3");
    let starts = [StartInput {
        structure: "minecraft:fortress".into(),
        type_id: "minecraft:fortress".into(),
        source_x: 0,
        source_z: 0,
        pieces: StartPieces::Layout(vec![Piece::oriented(
            "minecraft:nece",
            [1, 20, 1, 13, 33, 13],
            0,
            HDir::South,
        )]),
    }];
    let lists = ProcessorLists::parse(&serde_json::json!({})).expect("空的处理器表");
    let step = StepStructure {
        structure: "minecraft:fortress",
        step: 0,
        starts: &starts,
    };
    StructurePlacement::new(vec![step], lists, 0)
        .place(&mut world, &input, 0, None)
        .expect("放得下");
    let result = world.finish(false);
    let mut server = world_with(columns(result));
    assert!(fluid(&mut server, (7, 25, 7)).is_source(), "入口的岩浆源");
    for y in 21..=24 {
        assert!(fluid(&mut server, (7, y, 7)).is_empty(), "生成时下面是空的");
    }
    run(&mut server, 160);
    for y in 21..=24 {
        assert!(
            !fluid(&mut server, (7, y, 7)).is_empty(),
            "岩浆柱在 y={y} 断了"
        );
    }
}

/// 晶洞的裂缝挨着水：水流进裂缝。
///
/// A geode crack next to water: the water flows in.
#[test]
fn water_flows_into_a_geode_crack() {
    let root: serde_json::Value =
        serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).expect("worldgen json");
    let config = GeodeFeature::parse(&root["feature"]["minecraft:amethyst_geode"]).expect("晶洞");
    // 晶洞外面全是水：采样点离原点 4 到 6 格，那里还是石头，晶洞照样长出来。
    // Water all around: the distribution points are 4 to 6 cells from the origin, still
    // stone, so the geode places.
    let origin = (2, 0, 2);
    let input = terrain(|(x, y, z)| {
        let (dx, dy, dz) = (x - 7, y - 5, z - 7);
        if dx * dx + dy * dy + dz * dz > 40 {
            blocks::WATER
        } else {
            blocks::STONE
        }
    });
    let (result, open) = (0..200)
        .find_map(|seed| {
            let mut world = FeatureWorld::new(&input, 63, 0).expect("3×3");
            let random = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(seed));
            if !geode::place(&config, &mut world, &random, origin) {
                return None;
            }
            // 水旁边（下面或四周）的空格，都在裂缝里。
            // Air below or beside a ticked water cell, all inside the crack.
            let result = world.finish(false);
            let block = |(x, y, z): Pos| {
                let chunk = (((z >> 4) + 1) * 3 + (x >> 4) + 1) as usize;
                let layer = &result.blocks[chunk][(y - MIN_Y) as usize];
                u32::from(layer[((x & 15) * 16 + (z & 15)) as usize])
            };
            let open: Vec<Pos> = result
                .ticks
                .iter()
                .flat_map(|tick| {
                    let (x, y, z) = tick.pos;
                    [
                        (x, y - 1, z),
                        (x - 1, y, z),
                        (x + 1, y, z),
                        (x, y, z - 1),
                        (x, y, z + 1),
                    ]
                })
                .filter(|&at| block(at) == blocks::AIR)
                .collect();
            (!open.is_empty()).then_some((result, open))
        })
        .expect("有一个种子的裂缝开向水");
    let mut server = world_with(columns(result));
    assert!(!is_water(&mut server, open[0]));
    run(&mut server, 30);
    for at in open {
        assert!(is_water(&mut server, at), "水没有流进裂缝的 {at:?}");
    }
}

/// 读盘续跑：盘上的刻在前，重跑 `features` 排下的接在后面，同一格同一种只留盘上那条。
///
/// Resuming from disk: the disk's ticks come first, then those the rerun `features`
/// scheduled, and a position keeps only the disk's tick of a kind.
#[test]
fn resumed_generation_keeps_both_disk_and_new_ticks() {
    use mc_bamboo_worldgen::feature::ticks::{GeneratedTick, TickKind};

    let column = |at: &[Pos]| {
        let mut chunk = GeneratedChunk {
            dimension: DimId::Overworld,
            blocks: vec![vec![state_cell(blocks::STONE); 256]; HEIGHT as usize],
            biomes: vec![vec![biome::PLAINS as u32; 64]; (HEIGHT / 16) as usize],
            heightmaps: Default::default(),
            post_processing: Vec::new(),
            block_entities: Vec::new(),
            entities: Vec::new(),
            entity_tags: Vec::new(),
            ticks: Vec::new(),
        };
        chunk.ticks.extend(at.iter().map(|&pos| GeneratedTick {
            pos,
            kind: TickKind::Fluid(mc_bamboo_data::registries::fluid::WATER),
        }));
        *crate::worldgen::build_region_column(&chunk).expect("组装")
    };
    let order = |column: &RegionColumn| -> Vec<Pos> {
        let ticks = column.ticks().expect("有刻");
        ticks
            .fluid_ticks()
            .map(|(pos, ..)| (pos.x, pos.y, pos.z))
            .collect()
    };
    let (a, b, c) = ((1, 0, 1), (2, 0, 2), (3, 0, 3));
    let mut generated = column(&[a, b]);
    generated.adopt_upper_content(column(&[b, c]));
    assert_eq!(order(&generated), [b, c, a]);

    let mut generated = column(&[a]);
    generated.adopt_upper_content(column(&[]));
    assert_eq!(order(&generated), [a], "盘上没有刻时留下新排的");
}
