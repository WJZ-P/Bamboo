//! 世界高度参数化和没有天空光的维度：0..256 高的区块、区块表、光照和区块束（下界、末地）。
//!
//! World height parameterisation and dimensions without sky light: 0..256 chunks,
//! chunk stores, light and columns (the nether and the end).

use std::collections::BTreeMap;

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};
use mc_bamboo_data::{
    blocks,
    dimension::{END, NETHER, OVERWORLD},
};

use super::ChunkStore;
use crate::{
    LevelHeight, MIN_Y,
    chunk::{Chunk, HeightmapKind},
    column::{ChunkColumn, ChunkColumnParts, ColumnPartsError},
    light::{SectionPos, generate::generate_light_in},
    poi::PoiStore,
};

/// 下界和末地的高度。
const LOW: LevelHeight = LevelHeight::new(0, 256);

/// 一个只有空气的无限世界，高度 `height`。
fn air_world(height: LevelHeight, has_skylight: bool) -> ChunkStore {
    ChunkStore::new_in(Chunk::empty_in(height, 0), has_skylight)
}

/// 场景：一块 20×20 的石头屋顶（中间留一个洞）、屋顶下的一块地板、地板上一个萤石、
/// 屋顶上一个火把。`base` 是这个世界里「相对高度 0」的那一层。
fn build_scene(store: &mut ChunkStore, base: i32) {
    for x in -4..16 {
        for z in -4..16 {
            if (x, z) != (6, 6) {
                store.set_block(BlockPos::new(x, base + 120, z), blocks::STONE);
            }
            store.set_block(BlockPos::new(x, base + 100, z), blocks::NETHERRACK);
        }
    }
    store.set_block(BlockPos::new(2, base + 101, 3), blocks::GLOWSTONE);
    store.set_block(BlockPos::new(10, base + 121, 10), blocks::TORCH);
    store.finish_light_updates();
}

/// 场景附近每一格的光照，按相对高度排。
fn scene_light(store: &ChunkStore, base: i32, layer: LightLayer) -> Vec<u8> {
    let mut out = Vec::new();
    for rel in 90..140 {
        for x in -10..24 {
            for z in -10..24 {
                out.push(store.light_value(layer, BlockPos::new(x, base + rel, z)));
            }
        }
    }
    out
}

/// 事实表里三个维度的高度换算成段号，和官方 `LevelHeightAccessor` / `LevelLightEngine` 一致。
#[test]
fn the_fact_table_heights_give_vanilla_section_numbers() {
    assert_eq!(LevelHeight::of(&OVERWORLD), LevelHeight::OVERWORLD);
    assert_eq!(LevelHeight::of(&NETHER), LOW);
    assert_eq!(LevelHeight::of(&END), LOW);

    let overworld = LevelHeight::OVERWORLD;
    assert_eq!(
        (overworld.min_y(), overworld.max_y(), overworld.height()),
        (-64, 319, 384)
    );
    assert_eq!(
        (overworld.min_section_y(), overworld.max_section_y()),
        (-4, 19)
    );
    assert_eq!(
        (overworld.section_count(), overworld.light_section_count()),
        (24, 26)
    );
    assert_eq!(overworld.min_light_section(), -5);

    assert_eq!((LOW.min_y(), LOW.max_y(), LOW.height()), (0, 255, 256));
    assert_eq!((LOW.min_section_y(), LOW.max_section_y()), (0, 15));
    assert_eq!((LOW.section_count(), LOW.light_section_count()), (16, 18));
    assert_eq!(LOW.min_light_section(), -1);
    assert_eq!(LOW.section_index(0), Some(0));
    assert_eq!(LOW.section_index(15), Some(15));
    assert_eq!(LOW.section_index(16), None);
    assert_eq!(LOW.section_index(-1), None);
    assert!(LOW.contains(0) && LOW.contains(255));
    assert!(!LOW.contains(-1) && !LOW.contains(256));
}

/// 0..256 的区块：两头都能读写，高度图、表面、群系、段哈希都从 0 算起。
#[test]
fn a_low_chunk_reads_and_writes_its_whole_height() {
    let mut chunk = Chunk::empty_in(LOW, 0);
    assert_eq!(chunk.sections().len(), 16);
    assert_eq!(chunk.height(), LOW);

    chunk.set_block(1, 0, 2, blocks::STONE);
    chunk.set_block(3, 255, 4, blocks::STONE);
    chunk.set_block(5, 17, 6, blocks::WHEAT);
    assert_eq!(chunk.block(1, 0, 2), blocks::STONE);
    assert_eq!(chunk.block(3, 255, 4), blocks::STONE);
    assert_eq!(chunk.block_or_air(1, -1, 2), blocks::AIR);
    assert_eq!(chunk.block_or_air(3, 256, 4), blocks::AIR);

    // 高度图存的是相对世界底部的高度，读出来是世界高度。
    assert_eq!(chunk.heightmap_y(HeightmapKind::WorldSurface, 1, 2), 1);
    assert_eq!(chunk.heightmap_y(HeightmapKind::WorldSurface, 3, 4), 256);
    assert_eq!(chunk.heightmap_y(HeightmapKind::WorldSurface, 0, 0), 0);
    assert_eq!(chunk.surface_y(3, 4), 256);
    assert_eq!(chunk.surface_y(0, 0), 0);
    // 拆掉最高的方块，往下找到的是世界底部。
    chunk.set_block(3, 255, 4, blocks::AIR);
    assert_eq!(chunk.heightmap_y(HeightmapKind::WorldSurface, 3, 4), 0);

    // 第 i 位是从世界底部数起的第 i 段：y = 17 在第 1 段。
    assert_eq!(chunk.randomly_ticking_sections(), 1 << 1);
    assert!(chunk.section_hash(15).is_some());
    assert!(chunk.section_hash(16).is_none());
    assert!(chunk.section_hash(-1).is_none());
    // quart y 夹进 0..256。
    assert_eq!(chunk.noise_biome(0, -10, 0), chunk.noise_biome(0, 0, 0));
    assert_eq!(chunk.noise_biome(0, 1000, 0), chunk.noise_biome(0, 63, 0));
}

#[test]
#[should_panic(expected = "超出了世界范围")]
fn a_low_chunk_rejects_heights_below_zero() {
    Chunk::empty_in(LOW, 0).block(0, -1, 0);
}

#[test]
#[should_panic(expected = "超出了世界范围")]
fn a_low_chunk_rejects_heights_above_its_top() {
    Chunk::empty_in(LOW, 0).block(0, 256, 0);
}

/// 区块表的读写入口都按自己的高度查界：世界外读成 `None`、写不生效。
#[test]
fn a_low_store_checks_its_own_height() {
    let mut store = air_world(LOW, true);
    assert_eq!(store.height(), LOW);
    assert_eq!(store.block(BlockPos::new(0, 0, 0)), Some(blocks::AIR));
    assert_eq!(store.block(BlockPos::new(0, 255, 0)), Some(blocks::AIR));
    assert_eq!(store.block(BlockPos::new(0, -1, 0)), None);
    assert_eq!(store.block(BlockPos::new(0, 256, 0)), None);
    // 主世界里合法的高度在这里是世界外。
    assert_eq!(store.block(BlockPos::new(0, MIN_Y, 0)), None);
    assert!(!store.set_block(BlockPos::new(0, -1, 0), blocks::STONE));
    assert!(store.set_block(BlockPos::new(0, 0, 0), blocks::STONE));
    assert_eq!(store.block(BlockPos::new(0, 0, 0)), Some(blocks::STONE));
    assert!(!store.is_randomly_ticking_section(ChunkPos::new(0, 0), 0));
    assert_eq!(store.biome_at(BlockPos::new(0, -1, 0)), None);
}

/// 光照引擎换了高度以后结果不变：同一个摆设放在主世界和 0..256 的世界里，离上下边界都远，
/// 两层光照逐格相同（只差一个平移）。有天空光（末地）和没有天空光（下界）各比一遍：
/// 没有天空光时方块光照样相同，天空光处处是 0。
#[test]
fn light_in_a_low_world_matches_the_overworld_moved_up() {
    let mut overworld = air_world(LevelHeight::OVERWORLD, true);
    build_scene(&mut overworld, MIN_Y);
    let mut end = air_world(LOW, true);
    build_scene(&mut end, 0);
    let mut nether = air_world(LOW, false);
    build_scene(&mut nether, 0);

    for layer in [LightLayer::Sky, LightLayer::Block] {
        let reference = scene_light(&overworld, MIN_Y, layer);
        assert!(reference.iter().any(|&level| level != 0 && level != 15));
        assert_eq!(scene_light(&end, 0, layer), reference, "{layer:?}");
    }
    assert_eq!(
        scene_light(&nether, 0, LightLayer::Block),
        scene_light(&overworld, MIN_Y, LightLayer::Block)
    );
    assert!(
        scene_light(&nether, 0, LightLayer::Sky)
            .iter()
            .all(|&level| level == 0)
    );
}

/// 没有天空光的维度（官方 `hasSkyLight = false`）：天空光引擎不建，一段天空光都不存、
/// 不记变化，读出来处处是 0（包括没加载的位置）；搬出来的区块束也没有天空光。
#[test]
fn without_sky_light_nothing_of_it_is_stored_or_sent() {
    let mut store = air_world(LOW, false);
    assert!(!store.has_skylight());
    assert!(!store.light().has_skylight());
    store.set_block(BlockPos::new(3, 64, 3), blocks::GLOWSTONE);
    store.set_block(BlockPos::new(3, 63, 3), blocks::NETHERRACK);
    store.finish_light_updates();

    let changes = store.take_light_changes();
    assert!(!changes.is_empty());
    assert!(changes.values().all(|change| change.sky == 0));
    assert!(changes.values().any(|change| change.block != 0));
    // 变化的位只落在这个世界的 18 个光照段（再加顶上一段）里。
    assert!(
        changes
            .values()
            .all(|change| change.block >> (LOW.light_section_count() + 1) == 0)
    );

    for section_y in -1..=16 {
        assert_eq!(
            store
                .light()
                .section(LightLayer::Sky, SectionPos::new(0, section_y, 0)),
            None
        );
    }
    assert!(
        store
            .light()
            .section(LightLayer::Block, SectionPos::new(0, 4, 0))
            .is_some()
    );
    assert_eq!(
        store.light_value(LightLayer::Block, BlockPos::new(3, 64, 3)),
        15
    );
    assert_eq!(
        store.light_value(LightLayer::Block, BlockPos::new(3, 67, 3)),
        12
    );
    for y in [0, 64, 200, 255] {
        assert_eq!(
            store.light_value(LightLayer::Sky, BlockPos::new(3, y, 3)),
            0
        );
    }

    let column = store.take_column(ChunkPos::new(0, 0)).expect("光照已算完");
    assert!(!column.has_skylight());
    assert!(column.light_on());
    assert_eq!(
        column.light_value(LightLayer::Sky, BlockPos::new(3, 200, 3)),
        0
    );
    assert_eq!(
        column.light_value(LightLayer::Block, BlockPos::new(3, 64, 3)),
        15
    );
    let parts = ChunkColumnParts::read_from(&column);
    assert_eq!(parts.height, LOW);
    assert!(!parts.has_skylight);
    assert_eq!(parts.sections.len(), 16);
    assert_eq!(parts.light[0].len(), 18);
    assert!(parts.light[0].iter().all(Option::is_none));
    assert!(parts.light[1].iter().any(Option::is_some));

    // 已加载模式下没加载的位置：没有天空光的维度天空光也是 0。
    let loaded = ChunkStore::loaded_for(&NETHER);
    assert_eq!(loaded.height(), LOW);
    assert_eq!(
        loaded.light_value(LightLayer::Sky, BlockPos::new(0, 10, 0)),
        0
    );
    let end = ChunkStore::loaded_for(&END);
    assert_eq!(
        end.light_value(LightLayer::Sky, BlockPos::new(0, 10, 0)),
        15
    );
}

/// 区块束经过磁盘部件往返（存档走的就是这条路）：0..256 的方块、高度图和光照原样回来，
/// 放进另一张同样高度的已加载区块表以后读到的也一样。
#[test]
fn low_columns_round_trip_through_their_parts() {
    for has_skylight in [true, false] {
        let mut world = air_world(LOW, has_skylight);
        build_scene(&mut world, 0);
        let pos = ChunkPos::new(0, 0);
        let column = world.take_column(pos).expect("光照已算完");
        let parts = ChunkColumnParts::read_from(&column);
        let rebuilt = ChunkColumn::from_parts(parts.clone()).expect("部件合法");
        let again = ChunkColumnParts::read_from(&rebuilt);
        assert_eq!(again.sections, parts.sections);
        assert_eq!(again.heightmaps, parts.heightmaps);
        assert_eq!(again.light, parts.light);
        assert_eq!(again.light_on, parts.light_on);

        let mut loaded = ChunkStore::loaded_in(LOW, has_skylight);
        loaded.load(pos, Box::new(rebuilt));
        for y in [0, 99, 100, 101, 120, 121, 255] {
            for (x, z) in [(2, 3), (6, 6), (10, 10), (15, 0)] {
                let at = BlockPos::new(x, y, z);
                assert_eq!(
                    loaded.block(at),
                    Some(column.chunk().block(x as usize, y, z as usize))
                );
                for layer in [LightLayer::Sky, LightLayer::Block] {
                    assert_eq!(
                        loaded.light_value(layer, at),
                        column.light_value(layer, at),
                        "{layer:?} at {at:?}, sky light {has_skylight}"
                    );
                }
            }
        }
    }
}

/// 空表每种只建一次，之后照抄：前一份用过、改过，后一份照样是空的，光照和从头建的一样。
///
/// Each kind of empty store is built once and copied: using and editing one copy leaves the
/// next one empty, with the light a store built from scratch has.
#[test]
fn an_empty_loaded_store_is_never_affected_by_an_earlier_one() {
    for has_skylight in [true, false] {
        let mut source = air_world(LOW, has_skylight);
        build_scene(&mut source, 0);
        let pos = ChunkPos::new(0, 0);
        let mut used = ChunkStore::loaded_in(LOW, has_skylight);
        used.load(pos, source.take_column(pos).expect("光照已算完"));
        used.set_block(BlockPos::new(5, 140, 5), blocks::GLOWSTONE);
        used.finish_light_updates();

        let next = ChunkStore::loaded_in(LOW, has_skylight);
        let fresh = ChunkStore::into_loaded(air_world(LOW, has_skylight));
        assert_eq!(next.loaded_count(), Some(0));
        assert_eq!(next.height(), LOW);
        assert_eq!(next.has_skylight(), has_skylight);
        assert_eq!(next.edited_chunks().count(), 0);
        for y in [0, 100, 140, 255] {
            for layer in [LightLayer::Sky, LightLayer::Block] {
                let at = BlockPos::new(5, y, 5);
                assert_eq!(next.light_value(layer, at), fresh.light_value(layer, at));
            }
        }
    }
}

/// 区块束搬进另一张同样高度的区块表以后，段状态按目标表重算（`rebind_area`）：一整片搬过去，
/// 中间那一柱的段状态和原来一样；搬完再改方块，光照和没搬过的世界一样。0..256 的段在光照柱
/// 的段号框里从第 5 项（方块段）开始，算错了这里就对不上。
#[test]
fn moving_low_columns_keeps_section_states_and_later_light() {
    for has_skylight in [true, false] {
        let mut source = air_world(LOW, has_skylight);
        build_scene(&mut source, 0);
        let mut reference = air_world(LOW, has_skylight);
        build_scene(&mut reference, 0);
        let center = ChunkPos::new(0, 0);
        let expected = source.light().section_states(center);
        assert!(expected.iter().any(|&state| state != 0));

        let mut moved = ChunkStore::loaded_in(LOW, has_skylight);
        for x in -2..=2 {
            for z in -2..=2 {
                let pos = ChunkPos::new(x, z);
                let column = source.take_column(pos).expect("光照已算完");
                moved.load(pos, column);
            }
        }
        assert_eq!(moved.light().section_states(center), expected);

        // 搬完以后在两边同样改几格：屋顶下的萤石拿掉、地板上开一个洞、高处放一个萤石。
        for store in [&mut moved, &mut reference] {
            store.set_block(BlockPos::new(2, 101, 3), blocks::AIR);
            store.set_block(BlockPos::new(9, 100, 9), blocks::AIR);
            store.set_block(BlockPos::new(5, 140, 5), blocks::GLOWSTONE);
            store.finish_light_updates();
        }
        for y in 80..160 {
            for x in 0..16 {
                for z in 0..16 {
                    let at = BlockPos::new(x, y, z);
                    for layer in [LightLayer::Sky, LightLayer::Block] {
                        assert_eq!(
                            moved.light_value(layer, at),
                            reference.light_value(layer, at),
                            "{layer:?} at {at:?}, sky light {has_skylight}"
                        );
                    }
                }
            }
        }
    }
}

/// 部件要和维度对得上：段数按高度，没有天空光的维度不收天空光。
#[test]
fn parts_must_match_the_dimension_shape() {
    let mut world = air_world(LOW, true);
    build_scene(&mut world, 0);
    let column = world.take_column(ChunkPos::new(0, 0)).expect("光照已算完");
    let parts = ChunkColumnParts::read_from(&column);
    assert!(parts.light[0].iter().any(Option::is_some), "末地有天空光");

    let mut no_sky = parts.clone();
    no_sky.has_skylight = false;
    assert_eq!(
        ChunkColumn::from_parts(no_sky).err(),
        Some(ColumnPartsError::UnexpectedSkyLight)
    );
    let mut overworld = parts.clone();
    overworld.height = LevelHeight::OVERWORLD;
    assert_eq!(
        ChunkColumn::from_parts(overworld).err(),
        Some(ColumnPartsError::WrongSectionCount {
            expected: 24,
            actual: 16
        })
    );
    let mut short_light = parts;
    short_light.light[1].pop();
    assert_eq!(
        ChunkColumn::from_parts(short_light).err(),
        Some(ColumnPartsError::WrongLightSectionCount {
            expected: 18,
            actual: 17
        })
    );
}

/// 区块束只能放进同一种维度的区块表。
#[test]
#[should_panic(expected = "不是同一种维度")]
fn a_column_does_not_fit_a_store_of_another_dimension() {
    let mut nether = air_world(LOW, false);
    let column = nether.take_column(ChunkPos::new(0, 0)).expect("光照已算完");
    let mut end = ChunkStore::loaded_in(LOW, true);
    end.load(ChunkPos::new(0, 0), column);
}

/// 生成期光照（从零算）和运行时一格格改出来的光照在 0..256 上相同，有没有天空光都一样；
/// 没有天空光时生成期一段天空光都不存。
#[test]
fn generation_light_in_a_low_world_matches_the_runtime_engine() {
    for has_skylight in [true, false] {
        let mut runtime = air_world(LOW, has_skylight);
        build_scene(&mut runtime, 0);
        let mut chunks = BTreeMap::new();
        for x in -1..=1 {
            for z in -1..=1 {
                let pos = ChunkPos::new(x, z);
                let mut chunk = runtime.chunk(pos).clone();
                chunk.initialize_light_sources();
                chunks.insert(pos, chunk);
            }
        }
        let center = ChunkPos::new(0, 0);
        let generated = generate_light_in(center, &chunks, LOW, has_skylight).expect("高度一致");
        assert_eq!(generated.sky.len(), 18);
        assert_eq!(generated.block.len(), 18);
        if !has_skylight {
            assert!(generated.sky.iter().all(Option::is_none));
        }
        let mut parts = ChunkColumnParts::read_from(
            &runtime.column_clone(center).expect("无限模式每个位置都在"),
        );
        parts.light = [generated.sky, generated.block];
        let column = ChunkColumn::from_parts(parts).expect("部件合法");
        for y in 0..256 {
            for x in 0..16 {
                for z in 0..16 {
                    let at = BlockPos::new(x, y, z);
                    for layer in [LightLayer::Sky, LightLayer::Block] {
                        assert_eq!(
                            column.light_value(layer, at),
                            runtime.light_value(layer, at),
                            "{layer:?} at {at:?}, sky light {has_skylight}"
                        );
                    }
                }
            }
        }
    }
    // 高度对不上的区块不算。
    let mut chunks = BTreeMap::new();
    chunks.insert(ChunkPos::new(0, 0), Chunk::empty(0));
    assert!(generate_light_in(ChunkPos::new(0, 0), &chunks, LOW, true).is_err());
}

/// POI 表只认自己高度里的段。
#[test]
fn a_low_poi_store_only_has_sections_inside_its_height() {
    let mut poi = PoiStore::with_height(LOW);
    assert_eq!(poi.height(), LOW);
    assert!(poi.get_or_create(SectionPos::new(0, 0, 0)).is_some());
    assert!(poi.get_or_create(SectionPos::new(0, 15, 0)).is_some());
    assert!(poi.get_or_create(SectionPos::new(0, 16, 0)).is_none());
    assert!(poi.get_or_create(SectionPos::new(0, -1, 0)).is_none());
    let split = poi.split_off(&[ChunkPos::new(0, 0)].into_iter().collect());
    assert_eq!(split.height(), LOW);
    assert_eq!(split.loaded_section_count(), 2);
}
