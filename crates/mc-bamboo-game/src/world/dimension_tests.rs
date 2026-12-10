//! 多维度主控骨架（多维度设计稿 3.2、3.3、第 4、5、14 节）的测试。
//!
//! - 登录包列全三个维度；
//! - 三个维度都有宿主、下界和末地空着时，精确模式的一刻和只有主世界时逐字节相同，也不派空岛；
//! - 维度并行（`islands = false`、`island_threads ≥ 1`）没有跨维度交互时和精确模式逐字节相同；
//! - 精确模式里先跑全部维度的世界段，再跑全部维度的玩家段；
//! - 强制加载下界的区块：下界的宿主建出来、加载、tick、存进自己的目录，重启以后票和内容都在；
//! - 下界空了的岛被拆掉，主世界回到单岛的路径；
//! - `emptyTime` 到 300 的下界不再跑实体；
//! - 空维度开销的微基准（`--ignored`，release 手动跑）。
//!
//! 每个测试都带改坏确认（`DimBreak` 和测试专用的开关）。
//!
//! Tests for the multi-dimension master skeleton (dimension design 3.2,
//! 3.3, sections 4, 5 and 14), each with a break-it check.

use std::time::Instant;

use mc_bamboo_blocks::{BlockState, entity::Entity, random::LevelRandom};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};
use mc_bamboo_world::{director::TicketOp, ticket::TicketType};

use super::{
    dimensions::{DimBreak, EMPTY_TIME_LIMIT, NO_EMPTY_SKIP, SEGMENT_TRACE, Segment},
    tests::{Client, Frame, Harness, SPAWN_Y, frames_with_id},
};
use crate::{
    inbound::Inbound,
    island::{IslandDrive, home_of},
    region::Region,
};

/// 测试用的下界区块（离主世界的出生点远，两边同一个坐标也不会混）。
const NETHER_CHUNK: ChunkPos = ChunkPos::new(2, -1);

/// 下界、末地的测试模板（`HostSetup::template_other_dimensions`）地面比主世界超平坦高 64 格：
/// 同样的四层从维度最低的 0 层铺起。
///
/// The nether / end test template's ground sits 64 blocks above the overworld
/// superflat's: the same four layers start at the dimension's lowest layer, 0.
const LIFT: i32 = 64;

/// 下界的家岛编号。
fn nether() -> mc_bamboo_world::director::RegionId {
    home_of(DimId::Nether)
}

/// 在 `region` 里生成一个实体，返回编号。
fn spawn_in(region: &mut Region, entity: Entity) -> i32 {
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.spawn_entity(entity)
}

/// 下界的家岛的 `Region`（要已经有了）。
fn nether_region(server: &mut Harness) -> &mut Region {
    &mut server
        .world
        .islands
        .get_mut(nether())
        .expect("下界的岛在表里")
        .region
}

/// 推进到 `dim` 里 `pos` 的区块加载进某个岛为止。
fn tick_until_loaded(server: &mut Harness, dim: DimId, pos: ChunkPos) {
    for _ in 0..64 {
        if server.world.islands.island_of_chunk_in(dim, pos).is_some() {
            return;
        }
        server.tick();
    }
    panic!("{dim} 的区块 {pos:?} 没能加载");
}

/// 读一个 VarInt。
fn read_varint(bytes: &[u8], at: &mut usize) -> i32 {
    let mut value = 0i32;
    for shift in 0..5 {
        let byte = bytes[*at];
        *at += 1;
        value |= i32::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            break;
        }
    }
    value
}

/// 登录包里的维度表：实体编号（4 字节）、极限模式（1 字节）之后是 VarInt 个数和那么多个字符串。
fn login_dimensions(frame: &Frame) -> Vec<String> {
    let body = &frame.body;
    let mut at = 5;
    let count = read_varint(body, &mut at);
    (0..count)
        .map(|_| {
            let len = read_varint(body, &mut at) as usize;
            let text = String::from_utf8(body[at..at + len].to_vec()).expect("UTF-8");
            at += len;
            text
        })
        .collect()
}

/// 登录包照官方 `MinecraftServer.levelKeys()` 列全三个维度（主世界 → 下界 → 末地）。
///
/// The login packet lists all three dimensions like vanilla
/// `MinecraftServer.levelKeys()` (overworld → nether → end).
#[test]
fn login_lists_the_three_dimensions() {
    let mut server = Harness::new(2);
    let client = server.join("Kitten");
    server.tick();
    let frames = client.take_frames();
    let login = frames_with_id(&frames, clientbound::LOGIN);
    assert_eq!(login.len(), 1, "进服发一个登录包");
    assert_eq!(
        login_dimensions(login[0]),
        [
            "minecraft:overworld",
            "minecraft:the_nether",
            "minecraft:the_end"
        ]
    );
}

/// 精确模式（齐步、一个维度一个岛）的世界，带一名进服收完区块的玩家；`others` 为真时下界和
/// 末地的宿主也建出来（空着）。每刻收到的帧按刻记下来。
fn precise_world_recording(others: bool, ticks: usize, border_break: bool) -> Vec<Vec<Frame>> {
    let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
    server.world.master.global.shared_border = border_break;
    if others {
        assert!(server.world.ensure_host(DimId::Nether));
        assert!(server.world.ensure_host(DimId::End));
        // 下界的边界和主世界的不一样：快照按岛的维度投影时主世界的玩家看不到它。
        // The nether's border differs from the overworld's: projected by the
        // island's dimension, the overworld player never sees it.
        let _ = server
            .world
            .master
            .global
            .world_border_of_mut(DimId::Nether)
            .set_size(1000.0);
    }
    let client = server.join("Kitten");
    server.confirm_teleport(&client);
    server.load_player(&client);
    let mut per_tick = Vec::with_capacity(ticks);
    for _ in 0..ticks {
        server.tick();
        let frames = client.take_frames();
        for _ in 0..frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED).len() {
            server.acknowledge_batch(&client, 64.0);
        }
        per_tick.push(frames);
    }
    if others {
        // 下界、末地空着：宿主在推进（Director 的刻数和主世界一起走），但没有岛、不派空岛，
        // 主世界还是单岛的路径。
        // The nether and end are empty: their hosts step (the Director tick
        // moves with the overworld) but there is no island to dispatch and
        // the overworld stays on the single-island path.
        assert!(server.world.master.host.contains(DimId::Nether));
        assert!(server.world.master.host.contains(DimId::End));
        assert_eq!(server.world.islands.len(), 1, "空维度不建岛");
        assert!(!server.world.islands.several());
        assert!(
            server.world.master.global.empty_time[DimId::Nether] >= ticks as u32,
            "没有票的维度一直算空"
        );
    }
    per_tick
}

/// 三个空维度的精确一刻：下界和末地都有宿主、都空着（还带着一份不同的边界）时，主世界玩家
/// 每刻收到的字节和只有主世界时逐字节相同。改坏确认：边界不按维度分开时，主世界的玩家进服
/// 拿到的是下界那一份，字节就不同。
///
/// One exact tick with three empty dimensions: with nether and end hosts
/// built and empty (and the nether holding a different border) the
/// overworld player receives, tick by tick, exactly the bytes of an
/// overworld-only world. Break-it: with the border shared across dimensions
/// the joining player gets the nether's and the bytes differ.
#[test]
fn three_empty_dimensions_tick_like_the_overworld_alone() {
    let ticks = 12;
    let alone = precise_world_recording(false, ticks, false);
    let three = precise_world_recording(true, ticks, false);
    assert_eq!(alone.len(), three.len());
    for (tick, (a, b)) in alone.iter().zip(&three).enumerate() {
        assert_eq!(a, b, "第 {tick} 刻主世界玩家收到的字节不同");
    }
    assert!(
        alone
            .iter()
            .flatten()
            .any(|frame| frame.id == clientbound::INITIALIZE_BORDER),
        "比较的窗口里要有边界包"
    );
    // 改坏确认 / Break-it check.
    let broken = precise_world_recording(true, ticks, true);
    assert_ne!(alone, broken, "边界不按维度分开没有被抓到");
}

/// [`run_dimensions_with`] 的结果：主世界玩家每刻收到的帧、下界实体的位置、下界区块的方块。
type DimensionRun = (Vec<Vec<Frame>>, Vec<(i32, Vec3)>, Vec<Option<u32>>);

/// 一刻里各岛跑的段（[`SEGMENT_TRACE`] 记下的）。
type Trace = Vec<(u32, Segment)>;

/// 一个维度一个岛的世界（`islands = false`），`drive` 决定齐步（精确）还是分离（维度并行）。
/// 玩家在主世界收完区块，下界强制加载一个区块，各放几头牛和一个下落的沙子；返回之后
/// `ticks` 刻主世界玩家每刻收到的字节，和最后下界里实体的位置、下界区块里的方块。
fn run_dimensions_with(drive: IslandDrive, ticks: usize, breaks: Option<DimBreak>) -> DimensionRun {
    let mut server = Harness::new_loaded_with_drive(2, drive);
    server.world.master.dim_break = breaks;
    // 两边跑一样多的刻（`join_and_settle` 在分离驱动下多跑一刻，周期时间同步就错开了）。
    // Both run the same number of ticks (`join_and_settle` runs one more
    // under the detached drive, which shifts the periodic time sync).
    let client = server.join("Kitten");
    server.confirm_teleport(&client);
    server.load_player(&client);
    for _ in 0..10 {
        server.tick();
        let frames = client.take_frames();
        for _ in 0..frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED).len() {
            server.acknowledge_batch(&client, 64.0);
        }
    }
    server
        .world
        .force_chunk_in(DimId::Nether, NETHER_CHUNK, true);
    // 齐步当刻交付、分离晚一刻：给两边一样多的刻数，都够加载完。
    // Lockstep delivers at once and detached a tick later: both get the
    // same number of ticks, enough for either.
    for _ in 0..8 {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
    }
    let _ = client.take_frames();
    assert!(
        server
            .world
            .islands
            .island_of_chunk_in(DimId::Nether, NETHER_CHUNK)
            .is_some(),
        "下界的区块加载进了下界的岛"
    );
    // 岛的随机源按建岛的那一刻派生，齐步和分离建岛差一刻：两边都固定成同一个种子。
    // An island's random sources derive from its creation tick, which
    // differs by one between the drives: pin both to one seed.
    let region = nether_region(&mut server);
    region.random = LevelRandom::new(7);
    region.sound_seed_generator = LevelRandom::new(7);
    for index in 0..3 {
        let x = 36.5 + f64::from(index) * 3.0;
        spawn_in(
            region,
            Entity::cow(Vec3::new(x, SPAWN_Y + f64::from(LIFT), -8.5)),
        );
    }
    spawn_in(
        region,
        Entity::falling_block(
            BlockPos::new(40, -40 + LIFT, -4),
            BlockState(mc_bamboo_data::blocks::SAND),
        ),
    );
    server.spawn_entity(Entity::cow(Vec3::new(10.5, SPAWN_Y, 10.5)));
    let mut per_tick = Vec::with_capacity(ticks);
    for _ in 0..ticks {
        server.acknowledge_batch(&client, 64.0);
        server.tick();
        per_tick.push(client.take_frames());
    }
    let region = nether_region(&mut server);
    let mut entities: Vec<(i32, Vec3)> = region
        .entities
        .iter_public()
        .map(|entity| (entity.uid, entity.position))
        .collect();
    entities.sort_by_key(|(uid, _)| *uid);
    let blocks = (-61 + LIFT..-38 + LIFT)
        .flat_map(|y| (32..48).map(move |x| BlockPos::new(x, y, -4)))
        .map(|pos| region.chunks.block(pos))
        .collect();
    (per_tick, entities, blocks)
}

/// 维度并行（`islands = false`、`island_threads ≥ 1`：主世界和下界各一个岛，同时派给 tick
/// 线程）没有跨维度交互时和精确模式逐字节相同：主世界玩家每刻收到的字节、下界实体的位置、
/// 下界区块的方块。改坏确认：分离驱动下不按下界宿主的信建岛时，下界的区块根本加载不进来。
///
/// Dimension-parallel (`islands = false`, `island_threads ≥ 1`: one island
/// per dimension, dispatched to tick threads together) equals the exact
/// mode byte for byte when nothing crosses dimensions: the overworld
/// player's bytes per tick, the nether entities' positions and the nether
/// chunk's blocks. Break-it: if the detached drive does not create islands
/// from the nether host's mail, the nether chunk never loads.
#[test]
fn dimension_parallel_matches_the_exact_mode() {
    let ticks = 60;
    let (exact_frames, exact_entities, exact_blocks) =
        run_dimensions_with(IslandDrive::Lockstep, ticks, None);
    let (parallel_frames, parallel_entities, parallel_blocks) =
        run_dimensions_with(IslandDrive::Detached, ticks, None);
    for (tick, (a, b)) in exact_frames.iter().zip(&parallel_frames).enumerate() {
        assert_eq!(a, b, "第 {tick} 刻主世界玩家收到的字节不同");
    }
    assert_eq!(exact_entities.len(), 3, "三头牛还在、沙子落地变成了方块");
    assert_eq!(exact_entities, parallel_entities, "下界实体的位置不同");
    assert_eq!(exact_blocks, parallel_blocks, "下界区块的方块不同");
    assert!(
        exact_blocks.contains(&Some(mc_bamboo_data::blocks::SAND)),
        "下界的沙子落下来了（下界在 tick）"
    );
    // 改坏确认 / Break-it check.
    let caught = std::panic::catch_unwind(|| {
        run_dimensions_with(
            IslandDrive::Detached,
            ticks,
            Some(DimBreak::NoIslandsForOtherMail),
        )
    });
    let payload = caught.expect_err("不建下界的岛没有被抓到");
    let text = crate::diagnostics::panic_text(payload.as_ref());
    assert!(
        text.contains("下界的区块加载进了下界的岛"),
        "失败的原因不对：{text}"
    );
}

/// 精确模式下一刻的岛段先后：主世界和下界都有岛时先跑两个世界段、再跑两个玩家段（官方
/// 玩家的 `doTick` 在所有维度 tick 完以后）；只有主世界时一个岛跑完整刻，和以前相同。
/// 改坏确认：不拆段时主世界的玩家段排在下界的世界段前面。
///
/// The order of island segments in one exact tick: with overworld and
/// nether islands both world segments run before both player segments
/// (vanilla's player `doTick` comes after every dimension); with the
/// overworld alone its island runs whole as before. Break-it: unsplit, the
/// overworld's player segment comes before the nether's world segment.
#[test]
fn world_segments_of_every_dimension_run_before_player_segments() {
    fn trace(breaks: Option<DimBreak>) -> (Trace, Trace) {
        let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
        server.world.master.dim_break = breaks;
        let _client = server.join_and_settle("Kitten");
        let record = |server: &mut Harness| {
            SEGMENT_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
            server.tick();
            SEGMENT_TRACE.with(|trace| trace.borrow_mut().take().expect("开着"))
        };
        let alone = record(&mut server);
        server
            .world
            .force_chunk_in(DimId::Nether, NETHER_CHUNK, true);
        tick_until_loaded(&mut server, DimId::Nether, NETHER_CHUNK);
        (alone, record(&mut server))
    }
    let (alone, both) = trace(None);
    assert_eq!(alone, [(0, Segment::World), (0, Segment::Players)]);
    assert_eq!(
        both,
        [
            (0, Segment::World),
            (nether(), Segment::World),
            (0, Segment::Players),
            (nether(), Segment::Players),
        ]
    );
    // 改坏确认 / Break-it check.
    let (_, unsplit) = trace(Some(DimBreak::UnsplitSegments));
    assert_ne!(unsplit, both, "不拆世界段 / 玩家段没有被抓到");
    assert_eq!(unsplit[1], (0, Segment::Players));
}

/// 强制加载下界的一个区块（`drive` 决定驱动，`islands` 决定多岛开不开）：下界的宿主建出来、
/// 加载、tick（下落的沙子落地）、存进 `dimensions/minecraft/the_nether/`；三个维度各写自己的
/// `data/minecraft/` 三份；重启以后下界的票、边界和方块都回来了。
fn forceload_nether_round_trip(threads: usize, islands: bool, breaks: Option<DimBreak>) {
    let root = std::env::temp_dir().join(format!(
        "bamboo-dim-d3-forceload-{}-{threads}-{islands}-{}",
        std::process::id(),
        breaks.is_some()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let open = |root: &std::path::Path| {
        if islands {
            Harness::new_islands_with_save(2, root, threads)
        } else {
            let drive = if threads == 0 {
                IslandDrive::Lockstep
            } else {
                IslandDrive::Detached
            };
            Harness::new_loaded_with_save_threads_and_drive(2, root, 0, drive)
        }
    };
    let stone = BlockPos::new(37, -50 + LIFT, -9);
    let sand = BlockPos::new(40, -45 + LIFT, -4);
    {
        let mut server = open(&root);
        server.world.master.dim_break = breaks;
        assert!(
            !server.world.master.host.contains(DimId::Nether),
            "开服时下界没有宿主"
        );
        server
            .world
            .force_chunk_in(DimId::Nether, NETHER_CHUNK, true);
        assert!(
            server.world.master.host.contains(DimId::Nether),
            "第一次有票时建出宿主"
        );
        tick_until_loaded(&mut server, DimId::Nether, NETHER_CHUNK);
        let island = server
            .world
            .islands
            .island_of_chunk_in(DimId::Nether, NETHER_CHUNK)
            .expect("刚加载");
        assert_eq!(crate::island::dim_of(island), DimId::Nether);
        let region = &mut server.world.islands.get_mut(island).expect("在表里").region;
        assert_eq!(region.dim, DimId::Nether, "下界的岛的 `Region` 是下界的");
        region
            .chunks
            .set_block(stone, mc_bamboo_data::blocks::STONE);
        spawn_in(
            region,
            Entity::falling_block(sand, BlockState(mc_bamboo_data::blocks::SAND)),
        );
        let _ = server
            .world
            .master
            .global
            .world_border_of_mut(DimId::Nether)
            .set_size(2000.0);
        for _ in 0..40 {
            server.tick();
        }
        let region = &server.world.islands.get(island).expect("在表里").region;
        assert_eq!(
            region.chunks.block(BlockPos::new(40, -60 + LIFT, -4)),
            Some(mc_bamboo_data::blocks::SAND),
            "下界在 tick：沙子落到了地面"
        );
        assert_eq!(
            region.tick.game_time(),
            server.world.master.global.time().0,
            "下界的岛的时钟跟着全局时间走"
        );
        server
            .inbox_sender()
            .send(Inbound::ConsoleCommand("save-all".to_owned()))
            .expect("世界还在");
        server.tick();
        server.tick();
        server.shut_down();
    }
    let dir = WorldDir::new(&root);
    let file = mc_bamboo_storage::anvil::RegionPos::of(NETHER_CHUNK).file_name();
    assert!(
        dir.region_dir(DimId::Nether).join(&file).exists(),
        "下界的区块写进 the_nether/region"
    );
    assert!(
        ChunkIo::open_in(&dir, DimId::Nether)
            .expect("能开")
            .has_chunk(NETHER_CHUNK)
    );
    assert!(
        !ChunkIo::open(&dir).expect("能开").has_chunk(NETHER_CHUNK),
        "主世界的目录里没有下界的区块"
    );
    for dim in DimId::ALL {
        for path in [
            dir.world_border_dat(dim),
            dir.raids_dat(dim),
            dir.chunk_tickets(dim),
        ] {
            assert!(path.exists(), "{dim} 的 {} 写了", path.display());
        }
        for path in [dir.region_dir(dim), dir.entities_dir(dim), dir.poi_dir(dim)] {
            assert!(path.is_dir(), "{} 建了", path.display());
        }
    }
    let tickets = |dim| {
        mc_bamboo_storage::world_dir::read_saved_data_at(&dir.chunk_tickets(dim))
            .map(|tag| crate::save_data::parse_chunk_tickets(&tag))
            .expect("读得回来")
    };
    assert_eq!(tickets(DimId::Nether), [NETHER_CHUNK]);
    assert!(tickets(DimId::Overworld).is_empty());
    assert!(tickets(DimId::End).is_empty());
    {
        let mut server = open(&root);
        assert_eq!(
            server.world.master.global.forced_in(DimId::Nether),
            &std::collections::BTreeSet::from([NETHER_CHUNK])
        );
        assert_eq!(
            server
                .world
                .master
                .global
                .world_border_of(DimId::Nether)
                .size(),
            2000.0,
            "下界的边界读回来了"
        );
        assert_eq!(
            server.world.master.global.world_border().size(),
            mc_bamboo_blocks::world_border::WorldBorder::default().size(),
            "主世界的边界没被下界那份盖掉"
        );
        server.tick();
        let host = server
            .world
            .master
            .host
            .get(DimId::Nether)
            .expect("重启时建出宿主");
        assert_eq!(host.director().tickets().forced_chunks(), [NETHER_CHUNK]);
        tick_until_loaded(&mut server, DimId::Nether, NETHER_CHUNK);
        let island = server
            .world
            .islands
            .island_of_chunk_in(DimId::Nether, NETHER_CHUNK)
            .expect("刚加载");
        let region = &server.world.islands.get(island).expect("在表里").region;
        assert_eq!(
            region.chunks.block(stone),
            Some(mc_bamboo_data::blocks::STONE)
        );
        assert_eq!(
            region.chunks.block(BlockPos::new(40, -60 + LIFT, -4)),
            Some(mc_bamboo_data::blocks::SAND)
        );
        server.shut_down();
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// 精确模式（齐步、一个维度一个岛）下强制加载下界的区块：加载、tick、存盘、重启都对。
///
/// Force-loading a nether chunk in the exact mode: it loads, ticks, saves
/// and comes back after a restart.
#[test]
fn a_forceloaded_nether_chunk_loads_ticks_and_saves_in_the_exact_mode() {
    forceload_nether_round_trip(0, false, None);
}

/// 维度并行（分离、一个维度一个岛）下同上。
///
/// The same under dimension-parallel (detached, one island per dimension).
#[test]
fn a_forceloaded_nether_chunk_loads_ticks_and_saves_in_parallel() {
    forceload_nether_round_trip(2, false, None);
}

/// 缺省的多岛混合驱动下同上。
///
/// The same under the default multi-island hybrid drive.
#[test]
fn a_forceloaded_nether_chunk_loads_ticks_and_saves_with_islands() {
    forceload_nether_round_trip(2, true, None);
}

/// 改坏确认：下界的 IO 线程开在主世界的目录上时，下界的区块写进了主世界的目录，测试报出来。
///
/// Break-it check: with the nether's IO thread on the overworld's
/// directories the nether chunk lands there and the test reports it.
#[test]
fn a_nether_io_thread_on_overworld_directories_is_caught() {
    let caught = std::panic::catch_unwind(|| {
        forceload_nether_round_trip(0, false, Some(DimBreak::OverworldIo))
    });
    let payload = caught.expect_err("IO 目录错了没有被抓到");
    let text = crate::diagnostics::panic_text(payload.as_ref());
    assert!(
        text.contains("下界的区块写进 the_nether/region"),
        "失败的原因不对：{text}"
    );
}

/// 下界的强制加载撤掉以后，空了的下界岛被拆掉，主世界回到单岛的路径（精确模式下这条路径和
/// 以前逐字节相同）。改坏确认：空岛不拆时一直是两个岛。
///
/// Once the nether force-load is removed the empty nether island is
/// dropped and the overworld is back on the single-island path. Break-it:
/// without dropping, two islands remain.
#[test]
fn an_emptied_nether_island_is_dropped() {
    fn run(breaks: Option<DimBreak>) -> usize {
        let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
        server.world.master.dim_break = breaks;
        let _client = server.join_and_settle("Kitten");
        server
            .world
            .force_chunk_in(DimId::Nether, NETHER_CHUNK, true);
        tick_until_loaded(&mut server, DimId::Nether, NETHER_CHUNK);
        assert_eq!(server.world.islands.len(), 2);
        server
            .world
            .force_chunk_in(DimId::Nether, NETHER_CHUNK, false);
        for _ in 0..200 {
            server.tick();
            if server.world.islands.len() == 1 {
                break;
            }
        }
        server.world.islands.len()
    }
    assert_eq!(run(None), 1, "空了的下界岛拆掉了");
    assert_eq!(
        run(Some(DimBreak::KeepEmptyIslands)),
        2,
        "不拆空岛没有被抓到"
    );
}

/// 下界一个区块只有不让维度保持活动的票（龙票）时，`emptyTime` 到 300 以后下界不再跑实体，
/// 下落的沙子停在半空；挂上强制加载（让维度保持活动）以后 `emptyTime` 清零，沙子接着落。
/// 主世界照旧一直跑（文档化的差异）。改坏确认：不看 `emptyTime` 时沙子当场就落。
///
/// A nether chunk held only by a ticket that does not keep the dimension
/// active (the dragon ticket): from `emptyTime` 300 the nether runs no
/// entities and the falling sand hangs; a force-load (which keeps the
/// dimension active) resets `emptyTime` and the sand falls on. The
/// overworld keeps running as before (a documented difference). Break-it:
/// ignoring `emptyTime`, the sand falls at once.
#[test]
fn an_idle_dimension_stops_ticking_entities_after_300_empty_ticks() {
    fn run(dim: DimId, ignore_empty_time: bool) -> (f64, f64) {
        NO_EMPTY_SKIP.with(|flag| flag.set(ignore_empty_time));
        let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
        let pos = NETHER_CHUNK;
        server.world.apply_ticket_ops_in(
            dim,
            [TicketOp::Add {
                ty: TicketType::Dragon,
                pos,
                level: 31,
            }],
        );
        tick_until_loaded(&mut server, dim, pos);
        let island = server
            .world
            .islands
            .island_of_chunk_in(dim, pos)
            .expect("刚加载");
        let region = &mut server.world.islands.get_mut(island).expect("在表里").region;
        let sand = spawn_in(
            region,
            Entity::falling_block(
                BlockPos::new(
                    40,
                    if dim == DimId::Overworld {
                        -20
                    } else {
                        -20 + LIFT
                    },
                    -4,
                ),
                BlockState(mc_bamboo_data::blocks::SAND),
            ),
        );
        server.world.master.global.empty_time[dim] = EMPTY_TIME_LIMIT - 1;
        let height = |server: &Harness| {
            server
                .world
                .islands
                .get(island)
                .and_then(|island| island.region.entities.get(sand))
                .map_or(f64::NAN, |entity| entity.position.y)
        };
        let start = height(&server);
        for _ in 0..5 {
            server.tick();
        }
        let idle = height(&server);
        server.world.force_chunk_in(dim, pos, true);
        for _ in 0..5 {
            server.tick();
        }
        let active = height(&server);
        NO_EMPTY_SKIP.with(|flag| flag.set(false));
        assert!(active < start, "{dim} 有强制加载以后沙子在落");
        (start - idle, start - active)
    }
    let (idle_fall, _) = run(DimId::Nether, false);
    assert_eq!(idle_fall, 0.0, "空了 300 刻的下界不跑实体");
    let (overworld_fall, _) = run(DimId::Overworld, false);
    assert!(overworld_fall > 0.0, "主世界照旧一直跑");
    // 改坏确认 / Break-it check.
    let (broken_fall, _) = run(DimId::Nether, true);
    assert!(broken_fall > 0.0, "不看 emptyTime 没有被抓到");
}

/// 空维度开销的微基准：精确模式、一名玩家，只有主世界 vs 下界和末地的宿主都建了但空着，
/// 各跑若干刻取每刻耗时的中位数。手工跑：
/// `cargo test -p mc-bamboo-game --release --lib empty_dimension_overhead -- --ignored --nocapture --test-threads 1`
///
/// Micro-benchmark of empty dimensions: exact mode, one player, overworld
/// alone vs nether and end hosts built but empty; the median per-tick time
/// over a number of ticks each. Run by hand in release.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn empty_dimension_overhead() {
    let ticks: usize = std::env::var("BENCH_TICKS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(2000);
    let rounds: usize = std::env::var("BENCH_ROUNDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(5);
    let measure = |others: bool| -> (u128, u128) {
        let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
        if others {
            assert!(server.world.ensure_host(DimId::Nether));
            assert!(server.world.ensure_host(DimId::End));
        }
        let client: Client = server.join_and_settle("Kitten");
        for _ in 0..100 {
            server.tick();
            let _ = client.take_frames();
        }
        let mut samples: Vec<u128> = Vec::with_capacity(ticks);
        let started = Instant::now();
        for _ in 0..ticks {
            let tick = Instant::now();
            server.tick();
            samples.push(tick.elapsed().as_nanos());
            let _ = client.take_frames();
        }
        let total = started.elapsed().as_nanos() / ticks as u128;
        samples.sort_unstable();
        (samples[samples.len() / 2], total)
    };
    let mut alone = Vec::new();
    let mut three = Vec::new();
    for _ in 0..rounds {
        alone.push(measure(false));
        three.push(measure(true));
    }
    let median = |values: &mut Vec<(u128, u128)>| {
        values.sort_unstable();
        values[values.len() / 2]
    };
    let (alone_p50, alone_mean) = median(&mut alone);
    let (three_p50, three_mean) = median(&mut three);
    println!(
        "empty dimension overhead over {ticks} ticks x {rounds} rounds: \
         overworld alone p50 {:.2} us mean {:.2} us; with empty nether and end hosts \
         p50 {:.2} us mean {:.2} us; difference p50 {:+.2} us mean {:+.2} us",
        alone_p50 as f64 / 1e3,
        alone_mean as f64 / 1e3,
        three_p50 as f64 / 1e3,
        three_mean as f64 / 1e3,
        (three_p50 as f64 - alone_p50 as f64) / 1e3,
        (three_mean as f64 - alone_mean as f64) / 1e3,
    );
}

/// 在途表：登记玩家换维度（同一名玩家以新的为准）、收下离境实体、玩家下线作废；目标维度
/// 建不出来（无限超平坦）时离境实体刻尾原样留着，等到超时。
///
/// The transit table: registering a player's dimension change (a newer
/// request for the same player wins), taking departures and voiding on
/// leave; while the target dimension cannot be built (infinite flat) a
/// departure stays at the tick tail until it times out.
#[test]
fn the_transit_table_records_and_voids_requests() {
    use super::transits::Departure;
    use crate::dimension_change::TransitTarget;
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    let master = &mut server.world.master;
    master.request_player_transit(client.id, DimId::Nether, TransitTarget::EndPlatform, false);
    master.request_player_transit(
        client.id,
        DimId::End,
        TransitTarget::Exact(crate::dimension_change::DimensionTransition::absolute(
            Vec3::new(0.5, 64.0, 0.5),
            0.0,
            0.0,
        )),
        false,
    );
    master.accept_departures([Departure {
        persistent_data: Default::default(),
        from: 0,
        rows: Vec::new(),
        players: Vec::new(),
        to: DimId::End,
        target: TransitTarget::Exact(crate::dimension_change::DimensionTransition::absolute(
            Vec3::new(100.5, 50.0, 0.5),
            0.0,
            0.0,
        )),
        since: 0,
    }]);
    assert_eq!(
        master.dim_transits.players.len(),
        1,
        "同一名玩家只留最新的一条"
    );
    assert_eq!(master.dim_transits.players[0].to, DimId::End);
    assert_ne!(TransitTarget::EndReturn, TransitTarget::EndPlatform);
    server.tick();
    assert_eq!(
        server.world.master.dim_transits.departures.len(),
        1,
        "目标维度建不出来时刻尾还不落地"
    );
    server.leave(&client);
    server.tick();
    assert!(
        server.world.master.dim_transits.players.is_empty(),
        "下线的玩家的在途作废"
    );
}

#[test]
fn frozen_dimension_hosts_only_age_simulation_tickets_during_steps() {
    let mut server = Harness::new_loaded_with_drive(2, IslandDrive::Lockstep);
    for dim in DimId::iter() {
        server.world.apply_ticket_ops_in(
            dim,
            [TicketOp::Add {
                ty: TicketType::Portal,
                pos: NETHER_CHUNK,
                level: 31,
            }],
        );
    }
    let ages = |server: &Harness| {
        DimId::iter()
            .map(|dim| {
                server
                    .world
                    .master
                    .host
                    .get(dim)
                    .unwrap()
                    .director()
                    .tickets()
                    .tickets_at(NETHER_CHUNK)
                    .into_iter()
                    .find(|t| t.ty == TicketType::Portal)
                    .unwrap()
                    .ticks_left
            })
            .collect::<Vec<_>>()
    };
    let initial = ages(&server);
    server.world.master.global.tick_rate.snapshot.state.frozen = true;
    for _ in 0..3 {
        server.tick();
    }
    assert_eq!(ages(&server), initial);
    server.world.master.global.tick_rate.snapshot.step.0 = 2;
    for _ in 0..4 {
        server.tick();
    }
    assert_eq!(
        ages(&server),
        initial.iter().map(|left| left - 2).collect::<Vec<_>>()
    );
}

fn impostor_and_rider(region: &mut Region, uuid: uuid::Uuid, at: Vec3) -> (i32, i32) {
    use mc_bamboo_blocks::entity::{EntityKind, end_crystal::EndCrystal, minecart::MinecartKind};
    let mut cart = Entity::minecart(MinecartKind::Chest, at);
    if let EntityKind::Minecart(data) = &mut cart.kind {
        data.items[0] =
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIAMOND, 17);
    }
    cart.set_uuid(*uuid.as_bytes());
    let vehicle = region.entities.spawn(cart);
    let mut crystal = Entity::new(EntityKind::EndCrystal(Box::new(EndCrystal::new())), at);
    crystal.vehicle = Some(vehicle);
    let rider = region.entities.spawn(crystal);
    region
        .entities
        .with_mut(vehicle, |e| e.passengers.push(rider));
    (vehicle, rider)
}

fn assert_player_replaced_cart(region: &Region, client: &Client, ids: (i32, i32), at: Vec3) {
    assert_eq!(region.players[&client.id].uuid, client.uuid);
    assert!(region.entities.public_at(ids.0).is_none());
    let rider = region.entities.public_at(ids.1).expect("乘客仍在原地");
    assert_eq!(rider.position, at);
    assert_eq!(rider.vehicle, None);
    assert!(
        region
            .entities
            .uid_by_uuid(client.uuid.as_bytes())
            .is_none()
    );
    assert!(region.entities.has_mob_uuid(client.uuid.as_bytes()));
    assert_eq!(
        region
            .entities
            .uids_of_type(mc_bamboo_data::registries::entity_type::ITEM)
            .count(),
        0
    );
    assert!(
        region
            .entity_tracking
            .pairs()
            .iter()
            .all(|(uid, _)| *uid != ids.0)
    );
}

#[test]
fn arriving_player_replaces_a_nonplayer_uuid_at_login() {
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        let mut server = Harness::new_loaded_with_drive(2, drive);
        let uuid = uuid::Uuid::from_u128(701);
        let at = Vec3::new(0.5, SPAWN_Y, 0.5);
        let ids = impostor_and_rider(server.region(), uuid, at);
        let client = server.join_uuid("Traveler", uuid);
        server.tick();
        assert_player_replaced_cart(server.region(), &client, ids, at);
    }
}

#[test]
fn arriving_player_replaces_a_nonplayer_uuid_in_another_dimension() {
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        let mut server = Harness::new_loaded_with_drive(2, drive);
        let client = server.join_uuid("Traveler", uuid::Uuid::from_u128(702));
        server.tick();
        assert!(server.world.ensure_host(DimId::Nether));
        let at = Vec3::new(0.5, 64.0, 0.5);
        let chunk = ChunkPos::new(0, 0);
        let region = &mut server
            .world
            .islands
            .ensure(nether(), crate::island_partition::SectionPos::of(chunk))
            .region;
        let ids = impostor_and_rider(region, client.uuid, at);
        let from = server
            .world
            .islands
            .island_of_player(client.id)
            .expect("玩家已登录");
        assert!(matches!(
            server.world.move_player_to(
                from,
                client.id,
                DimId::Nether,
                crate::dimension_change::DimensionTransition::absolute(at, 0.0, 0.0)
            ),
            super::transits::Landing::Done
        ));
        let to = server
            .world
            .islands
            .island_of_player(client.id)
            .expect("玩家已到达");
        assert_eq!(crate::island::dim_of(to), DimId::Nether);
        assert_player_replaced_cart(
            &server.world.islands.get(to).unwrap().region,
            &client,
            ids,
            at,
        );
        assert!(
            !server
                .region()
                .entities
                .has_mob_uuid(client.uuid.as_bytes())
        );
    }
}
