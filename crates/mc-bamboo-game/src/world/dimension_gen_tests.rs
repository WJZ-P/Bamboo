//! 下界、末地接上真生成器（多维度设计稿 11.2 的 S4）的端到端测试。
//!
//! 在游戏里给下界、末地挂票，经 Director 的 `Staged` 流水线和计算池交付的区块，和游戏同一份
//! 纯函数（`worldgen` 的群系、地形、地表、雕刻、结构、地物，生成期光照，生成期刷怪）算出来的
//! 逐格相同：方块、quart 群系、天空光 / 方块光、方块实体的位置、实体（含没建模、原样保留的
//! 末影水晶、潜影贝、炽足兽）。纯函数这一侧和官方逐方块相同由 `gen-world --dimension` 对拍。
//!
//! 坐标（种子 42，`mc-bamboo-vanilla dimension-starts`）：下界要塞的起点在 (0, 0)；末地的黑曜石
//! 柱 (42, 0) 在区块 (2, 0)、出生平台 (100, 49, 0) 在区块 (6, 0)，末地城的起点在 (-92, 6)。
//! 另有一条存盘再读回的测试（读盘按维度的高度和天空光解码）。每条都带改坏确认。
//!
//! End-to-end tests of the nether and end real generators (dimension design
//! 11.2, S4): chunks ticketed in the game and delivered through the Director's
//! `Staged` pipeline and compute pool equal, cell by cell, what the game's own
//! pure functions compute (biomes, terrain, surface, carvers, structures,
//! features, generation light and spawning): blocks, quart biomes, sky and
//! block light, block entity positions and entities (including verbatim end
//! crystals, shulkers and striders). `gen-world --dimension` checks the pure
//! side against vanilla. Coordinates are for seed 42: a nether fortress starts
//! at (0, 0); the end spike at (42, 0) is in chunk (2, 0), the spawn platform
//! (100, 49, 0) in chunk (6, 0), and an end city starts at (-92, 6). A save and
//! reload test covers per-dimension decoding. Each test has a break check.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId, LightLayer};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::{director::TicketOp, ticket::FULL_CHUNK_LEVEL, ticket::TicketType};

use super::dimensions::DimBreak;
use crate::{
    director_host::GenerationBreak,
    region::{RegionColumn, chunk_content::EncodeParts},
    world::{World, WorldConfig},
    world_options::{LevelType, WorldGenConfig},
};

/// 世界种子。 The world seed.
const SEED: i64 = 42;

/// 下界：要塞起点所在的区块和它旁边一格。
/// The nether: the fortress start chunk and its neighbour.
const NETHER_CHUNKS: [ChunkPos; 2] = [ChunkPos::new(0, 0), ChunkPos::new(0, 1)];

/// 末地：黑曜石柱、出生平台、末地城起点。
/// The end: an obsidian spike, the spawn platform and an end city start.
const END_CHUNKS: [ChunkPos; 3] = [
    ChunkPos::new(2, 0),
    ChunkPos::new(6, 0),
    ChunkPos::new(-92, 6),
];

/// 一步都没有进展时的停滞上限（机器忙时只要计算池还在回执就不算超时）。
/// Stall limit when nothing progresses (a busy pool that still replies is fine).
const STALL: Duration = Duration::from_secs(300);

/// 每个等待阶段的绝对上限。 Absolute limit per wait.
const WATCHDOG: Duration = Duration::from_secs(1500);

/// 种子 42 的 `normal` 世界，计算池 `threads` 条线程；`save` 给了就接存档。随机刻关掉，交付
/// 以后方块不再被随机刻改。
///
/// A seed-42 normal world with `threads` compute threads, saving to `save` if
/// given. Random ticks are off so delivered blocks stay as generated.
fn generation_world(
    threads: usize,
    save: Option<&std::path::Path>,
    breaks: Option<DimBreak>,
) -> (World, crate::inbound::InboundSender) {
    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        view_distance: 2,
        world_gen: WorldGenConfig {
            seed: SEED,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        },
        world_dir: save.map(std::path::Path::to_path_buf),
        chunk_worker_threads: threads,
        island_dead_timeout: Duration::from_secs(600),
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    world.master.dim_break = breaks;
    world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::RANDOM_TICK_SPEED, "0");
    world.master.global.publish(&mut world.islands.region);
    (world, inbox)
}

/// 给 `dim` 的这些区块挂 FULL 档的票（不进方块 tick：交付时的生成期后处理不跑），推到全部交付、
/// 这个维度的计算任务排空。
///
/// Ticket `dim`'s chunks at the FULL level (not block ticking, so delivery's
/// post-processing never runs) and tick until all are delivered and the
/// dimension's compute work drains.
fn load_full(world: &mut World, dim: DimId, positions: &[ChunkPos]) {
    world.apply_ticket_ops_in(
        dim,
        positions.iter().map(|&pos| TicketOp::Add {
            ty: TicketType::PlayerLoading,
            pos,
            level: FULL_CHUNK_LEVEL,
        }),
    );
    let started = Instant::now();
    let mut progress = Instant::now();
    let mut quiet = 0;
    loop {
        let _ = world.tick();
        assert!(started.elapsed() < WATCHDOG, "{dim}: generation watchdog");
        let loaded = positions
            .iter()
            .all(|&pos| world.islands.island_of_chunk_in(dim, pos).is_some());
        let host = world.master.host.get_mut(dim).expect("挂票时建好了宿主");
        if loaded && host.compute_in_flight() == 0 {
            quiet += 1;
            if quiet >= 4 {
                return;
            }
            continue;
        }
        quiet = 0;
        if host.compute_in_pool() > 0 {
            if host.wait_for_compute_reply(Duration::from_millis(100)) {
                progress = Instant::now();
            }
            assert!(progress.elapsed() < STALL, "{dim}: no generation progress");
        } else {
            if host.io().is_some_and(|io| io.in_flight_requests() > 0) {
                host.flush_io();
            }
            progress = Instant::now();
        }
    }
}

/// 关服（存盘、停线程）。 Shut the world down (save, stop threads).
fn shut_down(world: &mut World, inbox: &crate::inbound::InboundSender) {
    inbox
        .send(crate::inbound::Inbound::Shutdown)
        .expect("世界还在收信");
    assert!(world.tick().is_break(), "关服要结束世界循环");
}

/// 一个区块要比的全部内容。 Everything compared for one chunk.
#[derive(Debug, PartialEq)]
struct Cells {
    blocks: Vec<u32>,
    biomes: Vec<u32>,
    sky: Vec<u8>,
    block: Vec<u8>,
    light_on: bool,
    block_entities: Vec<(usize, i32, usize, i32)>,
    entities: Vec<String>,
    /// 排着的计划刻，见 [`tick_summary`]。 Pending scheduled ticks, see [`tick_summary`].
    ticks: Vec<String>,
}

/// 一条计划刻的摘要。区块都没到方块 tick 的档，生成期排下的刻原样等着。
///
/// A scheduled tick's summary. None of these chunks tick blocks, so the ticks scheduled
/// during generation just wait.
fn tick_summary(kind: &str, pos: BlockPos) -> String {
    format!("{kind} {} {} {}", pos.x, pos.y, pos.z)
}

/// 实体行的摘要：种类和位置（`UUID`、编号不比：生成期的 `UUID` 本来就不可逐位复现）。
///
/// A row's summary: kind and position (UUIDs and ids are not compared).
fn row_summary(public: &mc_bamboo_blocks::entity::store::EntityPublic) -> String {
    let kind = format!("{:?}", public.kind);
    let kind = kind.split(['(', ' ', '{']).next().unwrap_or("?").to_owned();
    format!(
        "{kind} {} {} {}",
        public.position.x, public.position.y, public.position.z
    )
}

/// 原样保留的实体条目的摘要：`id` 和 `Pos`。
/// A verbatim entry's summary: `id` and `Pos`.
fn tag_summary(tag: &Tag) -> String {
    let Tag::Compound(fields) = tag else {
        return "?".to_owned();
    };
    let id = fields
        .iter()
        .find_map(|(key, value)| match (key.as_str(), value) {
            ("id", Tag::String(id)) => Some(id.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let pos = fields
        .iter()
        .find_map(|(key, value)| match (key.as_str(), value) {
            ("Pos", Tag::List(items)) => Some(format!("{items:?}")),
            _ => None,
        })
        .unwrap_or_default();
    format!("{id} {pos}")
}

/// 位置在区块 `pos` 里的实体条目。 Whether an entry's position is in chunk `pos`.
fn tag_in(tag: &Tag, pos: ChunkPos) -> bool {
    crate::worldgen_entities::tag_chunk(tag) == Some(pos)
}

/// 交付进 `dim` 的岛里的区块 `pos`。
/// Chunk `pos` as delivered into `dim`'s island.
fn delivered(world: &World, dim: DimId, pos: ChunkPos) -> Cells {
    let island = world.islands.island_of_chunk_in(dim, pos).expect("已交付");
    let region = &world.islands.get(island).expect("在表里").region;
    let column = region.chunks.column_clone(pos).expect("已加载");
    let height = column.chunk().height();
    let mut cells = Cells {
        blocks: Vec::new(),
        biomes: Vec::new(),
        sky: Vec::new(),
        block: Vec::new(),
        light_on: column.light_on(),
        block_entities: column
            .chunk()
            .block_entities()
            .map(|entity| (entity.x, entity.y, entity.z, entity.kind))
            .collect(),
        entities: Vec::new(),
        ticks: Vec::new(),
    };
    for y in height.min_y()..height.top_y() {
        for x in 0..16 {
            for z in 0..16 {
                let at = BlockPos::new(pos.x * 16 + x, y, pos.z * 16 + z);
                cells
                    .blocks
                    .push(region.chunks.block(at).unwrap_or(blocks::AIR));
                cells
                    .sky
                    .push(region.chunks.light_value(LightLayer::Sky, at));
                cells
                    .block
                    .push(region.chunks.light_value(LightLayer::Block, at));
                if x % 4 == 0 && y % 4 == 0 && z % 4 == 0 {
                    cells
                        .biomes
                        .push(column.chunk().biome_at(x as usize, y, z as usize));
                }
            }
        }
    }
    cells.entities = region
        .entities
        .iter_public()
        .filter(|public| BlockPos::containing(public.position).chunk() == pos)
        .map(row_summary)
        .chain(
            region
                .entities
                .preserved()
                .iter()
                .filter(|tag| tag_in(tag, pos))
                .map(tag_summary),
        )
        .collect();
    cells.entities.sort();
    let blocks = region
        .block_ticks
        .pending()
        .filter(|tick| tick.pos.chunk() == pos)
        .map(|tick| tick_summary(blocks::BLOCKS[tick.block].name, tick.pos));
    let fluids = region
        .block_ticks
        .pending_fluids()
        .filter(|tick| tick.pos.chunk() == pos)
        .map(|tick| tick_summary(fluid_name(tick.fluid), tick.pos));
    cells.ticks = blocks.chain(fluids).collect();
    cells
}

fn fluid_name(fluid: i32) -> &'static str {
    mc_bamboo_data::registries::fluid::name_of(fluid).expect("流体注册过")
}

/// 纯函数一侧：和宿主完工组装同一个先后（地形 + 按来源合并的地物写 → 生成期光照 → 生成期刷怪）。
///
/// The pure side, in the host's assembly order (terrain + source-merged
/// feature writes → generation light → spawning).
fn pure(config: &WorldGenConfig, pos: ChunkPos) -> Cells {
    let terrain =
        crate::worldgen_features::cached_generate_chunk_with_structures(config, pos.x, pos.z)
            .expect("地形");
    let mut chunk = (*terrain).clone();
    crate::worldgen_features::merge_feature_writes(
        &mut chunk,
        crate::worldgen_features::feature_writes_into(config, pos.x, pos.z).expect("地物"),
    );
    let mut column: Box<RegionColumn> = crate::worldgen::build_region_column(&chunk).expect("组装");
    let light =
        crate::worldgen_light::generate_light_stage(config, pos.x, pos.z, None, &[]).expect("光照");
    column.set_generated_light(light);
    crate::worldgen_mobs::spawn_original_mobs(config, pos, &mut column, true);
    let parts = column.chunk_column();
    let height = parts.chunk().height();
    let mut cells = Cells {
        blocks: Vec::new(),
        biomes: Vec::new(),
        sky: Vec::new(),
        block: Vec::new(),
        light_on: parts.light_on(),
        block_entities: parts
            .chunk()
            .block_entities()
            .map(|entity| (entity.x, entity.y, entity.z, entity.kind))
            .collect(),
        entities: Vec::new(),
        ticks: Vec::new(),
    };
    for y in height.min_y()..height.top_y() {
        for x in 0..16 {
            for z in 0..16 {
                let at = BlockPos::new(pos.x * 16 + x, y, pos.z * 16 + z);
                cells
                    .blocks
                    .push(parts.chunk().block(x as usize, y, z as usize));
                cells.sky.push(parts.light_value(LightLayer::Sky, at));
                cells.block.push(parts.light_value(LightLayer::Block, at));
                if x % 4 == 0 && y % 4 == 0 && z % 4 == 0 {
                    cells
                        .biomes
                        .push(parts.chunk().biome_at(x as usize, y, z as usize));
                }
            }
        }
    }
    let entities = column.entities();
    cells.entities = entities
        .rows()
        .iter()
        .map(|row| row_summary(&row.public))
        .chain(entities.preserved().iter().map(tag_summary))
        .collect();
    cells.entities.sort();
    if let Some(ticks) = column.ticks() {
        let blocks = ticks
            .block_ticks()
            .map(|(pos, block, ..)| tick_summary(blocks::BLOCKS[block].name, pos));
        let fluids = ticks
            .fluid_ticks()
            .map(|(pos, fluid, ..)| tick_summary(fluid_name(fluid), pos));
        cells.ticks = blocks.chain(fluids).collect();
    }
    cells
}

/// 一个维度的区块和纯函数比，返回不一样的区块和交付的内容。
///
/// Compare a dimension's chunks with the pure functions; returns the
/// differing chunks and what was delivered.
fn compare(
    world: &World,
    dim: DimId,
    positions: &[ChunkPos],
) -> (Differences, BTreeMap<ChunkPos, Cells>) {
    let config = world.master.host_setup.world_gen.for_dimension(dim);
    let mut differing = Vec::new();
    let mut out = BTreeMap::new();
    for &pos in positions {
        let got = delivered(world, dim, pos);
        let want = pure(&config, pos);
        let checks: [(&'static str, bool); 8] = [
            ("blocks", got.blocks == want.blocks),
            ("biomes", got.biomes == want.biomes),
            ("sky light", got.sky == want.sky),
            ("block light", got.block == want.block),
            ("light on", got.light_on == want.light_on),
            ("block entities", got.block_entities == want.block_entities),
            ("entities", got.entities == want.entities),
            ("ticks", got.ticks == want.ticks),
        ];
        differing.extend(
            checks
                .into_iter()
                .filter(|(_, same)| !same)
                .map(|(what, _)| (pos, what)),
        );
        out.insert(pos, got);
    }
    (differing, out)
}

/// 不一样的区块和哪一项不一样。 Differing chunks and what differs.
type Differences = Vec<(ChunkPos, &'static str)>;

/// 下界、末地都生成以后和纯函数比。
/// Generate the nether and the end and compare with the pure functions.
fn generate_and_compare(
    threads: usize,
    breaks: Option<DimBreak>,
    host_break: Option<GenerationBreak>,
) -> (Differences, BTreeMap<(DimId, ChunkPos), Cells>) {
    let (mut world, inbox) = generation_world(threads, None, breaks);
    let mut differing = Vec::new();
    let mut cells = BTreeMap::new();
    for (dim, positions) in [
        (DimId::Nether, &NETHER_CHUNKS[..]),
        (DimId::End, &END_CHUNKS[..]),
    ] {
        assert!(world.ensure_host(dim));
        world
            .master
            .host
            .get_mut(dim)
            .expect("刚建好")
            .generation_break = host_break;
        load_full(&mut world, dim, positions);
        let (diffs, got) = compare(&world, dim, positions);
        differing.extend(diffs);
        cells.extend(got.into_iter().map(|(pos, cells)| ((dim, pos), cells)));
    }
    shut_down(&mut world, &inbox);
    (differing, cells)
}

/// 下界的要塞、末地的黑曜石柱 / 出生平台 / 末地城经流水线交付，和纯函数逐格相同；
/// 下界没有天空光，末影水晶随区块交付（龙战第 1 期起是活的实体行）。改坏确认：宿主的配置没带上
/// `generate-structures`（要塞和末地城不见了）、组装时丢了实体条目，都会报出来。
///
/// Nether fortress chunks and end spike / platform / city chunks come out of
/// the pipeline identical to the pure functions; the nether has no sky light
/// and end crystals arrive with their chunk (live rows since dragon fight
/// phase 1). Break
/// checks: a host config without structures and dropped entity entries are
/// both reported.
#[test]
fn nether_and_end_chunks_match_the_pure_generators() {
    let (differing, cells) = generate_and_compare(2, None, None);
    assert_eq!(differing, [], "经流水线交付的区块和纯函数不一样");

    // 这批坐标确实覆盖了要测的东西。 The coordinates really cover what is tested.
    let count = |dim: DimId, pos: ChunkPos, name: &str| {
        cells[&(dim, pos)]
            .blocks
            .iter()
            .filter(|&&state| mc_bamboo_data::block_of_state(state).is_some_and(|b| b.name == name))
            .count()
    };
    assert!(
        count(DimId::Nether, NETHER_CHUNKS[0], "minecraft:nether_bricks") > 0,
        "下界要塞的砖"
    );
    assert!(
        NETHER_CHUNKS.iter().any(|&pos| {
            cells[&(DimId::Nether, pos)]
                .ticks
                .iter()
                .any(|tick| tick.starts_with("minecraft:lava "))
        }),
        "岩浆泉的流体刻随区块交付"
    );
    assert!(
        cells[&(DimId::Nether, NETHER_CHUNKS[0])]
            .sky
            .iter()
            .all(|&light| light == 0),
        "下界没有天空光"
    );
    assert!(
        count(DimId::End, END_CHUNKS[1], "minecraft:obsidian") > 0,
        "末地出生平台"
    );
    assert!(
        count(DimId::End, END_CHUNKS[0], "minecraft:obsidian") > 0,
        "黑曜石柱"
    );
    assert!(
        cells[&(DimId::End, END_CHUNKS[0])]
            .entities
            .iter()
            .any(|entity| entity.starts_with("EndCrystal ")),
        "柱顶的末影水晶随区块交付（建模以后是活的实体行）"
    );
    assert!(
        count(DimId::End, END_CHUNKS[2], "minecraft:purpur_block") > 0,
        "末地城"
    );

    // 改坏确认 / Break checks.
    let (broken, _) = generate_and_compare(2, Some(DimBreak::NoStructures), None);
    assert!(
        broken.contains(&(NETHER_CHUNKS[0], "blocks"))
            && broken.contains(&(END_CHUNKS[2], "blocks")),
        "宿主不生成结构没有被抓到：{broken:?}"
    );
    let (broken, _) = generate_and_compare(2, None, Some(GenerationBreak::DropEntityTags));
    assert!(
        broken.contains(&(END_CHUNKS[0], "entities")),
        "丢掉实体条目没有被抓到：{broken:?}"
    );
}

/// 下界的真区块存盘再读回：读盘按下界的高度（0..256）和没有天空光解码，方块、群系、光照、
/// 方块实体、实体都在。
///
/// Real nether chunks saved and read back decode at the nether's height
/// (0..256) without sky light, keeping blocks, biomes, light, block entities
/// and entities.
fn nether_round_trip(tag: &str, host_break: Option<GenerationBreak>) -> (Cells, Cells) {
    let root =
        std::env::temp_dir().join(format!("bamboo-nether-reload-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let positions = [NETHER_CHUNKS[0]];
    let before = {
        let (mut world, inbox) = generation_world(1, Some(&root), None);
        assert!(world.ensure_host(DimId::Nether));
        load_full(&mut world, DimId::Nether, &positions);
        let cells = delivered(&world, DimId::Nether, positions[0]);
        shut_down(&mut world, &inbox);
        cells
    };
    let after = {
        let (mut world, inbox) = generation_world(1, Some(&root), None);
        assert!(world.ensure_host(DimId::Nether));
        world
            .master
            .host
            .get_mut(DimId::Nether)
            .expect("刚建好")
            .generation_break = host_break;
        load_full(&mut world, DimId::Nether, &positions);
        let cells = delivered(&world, DimId::Nether, positions[0]);
        shut_down(&mut world, &inbox);
        cells
    };
    let _ = std::fs::remove_dir_all(&root);
    (before, after)
}

#[test]
fn nether_chunks_survive_a_save_and_reload() {
    let (before, after) = nether_round_trip("clean", None);
    assert!(before == after, "下界区块存盘读回以后变了");
}

/// 改坏确认：读盘按主世界的高度和天空光解码时，读回来的区块束放不进下界的区块表，当场报错
/// （不会悄悄读出一块错位的地形）。
///
/// Break check: decoding at the overworld's height and sky light gives a
/// column that does not fit the nether's chunk table and fails loudly
/// instead of silently loading shifted terrain.
#[test]
#[should_panic(expected = "区块束和区块表不是同一种维度")]
fn decoding_nether_chunks_as_overworld_is_caught() {
    let _ = nether_round_trip("broken", Some(GenerationBreak::DecodeAsOverworld));
}
