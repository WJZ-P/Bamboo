//! 带存档的世界：全新区块紧挨着盘上的半成品区块时，交付的内容不能随任务时机变。
//!
//! `staged_tests.rs` 的逐字节对照都是没有存档的新世界。这里在盘上放一个 `Status`
//! 是 `features` 的半成品区块（方块已经过了地物，还带一个纯函数重算不出来的光源），
//! 旁边的区块从头生成，然后换线程数、换两个区块的到达先后、给每个计算任务插延迟，
//! 比较两个区块交付的方块、两层光照和写盘 NBT。
//!
//! A world with a save: a fresh chunk next to a half-generated chunk on disk must
//! be delivered with the same content whatever the task timing. The byte
//! comparisons in `staged_tests.rs` all use new worlds without a save. Here the
//! disk holds one chunk whose `Status` is `features` (blocks past features, plus
//! a light source that pure regeneration cannot reproduce), its neighbor is
//! generated from scratch, and thread count, arrival order and injected compute
//! delays vary while delivered blocks, both light layers and the saved NBT are
//! compared.

use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use mc_bamboo_nbt::Tag;
use mc_bamboo_world::ticket::ChunkStatus;

use super::*;
use crate::{
    chunk_generator::{CenterSnapshot, ChunkGenerator, NeighborView, NoiseGenerator},
    region::RegionColumn,
    worldgen_features::GenerateOutput,
};

/// 只在这个文件里用的种子，不和别的测试共用世界生成缓存键。
/// A seed private to this file: no worldgen cache keys shared with other tests.
const SEED: i64 = 0x0d15_c0de;

/// 这个文件里的测试一次只跑一条。每条都要先后起好几个世界、各带一个计算池；和别的
/// 测试一起并行跑时，机器一忙就会撞上 `staged_tests` 里「180 秒没有回执」的看门狗。
///
/// The tests in this file run one at a time. Each starts several worlds in turn,
/// every one with its own compute pool; run in parallel with the rest on a busy
/// machine they push the suite into the "no reply for 180 s" watchdog of
/// `staged_tests`.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 盘上的半成品区块，和它东边从头生成的邻居。
/// The half-generated chunk on disk and its fresh neighbor to the east.
fn half_built() -> ChunkPos {
    ChunkPos::new(4, 4)
}

fn fresh() -> ChunkPos {
    ChunkPos::new(5, 4)
}

/// 半成品区块东边缘、高空里的一格：盘上是荧石，纯函数重算出来是空气。
/// A cell high in the air on the half-generated chunk's east edge: glowstone on
/// disk, air when regenerated purely.
fn marker() -> BlockPos {
    BlockPos::new(half_built().x * 16 + 15, 250, half_built().z * 16 + 8)
}

/// 每次调用生成阶段函数之前先跑一段测试给的代码（等信号或者睡一会儿）。
/// Runs test-supplied code (wait for a signal, or sleep) before every stage call.
struct HookedGenerator {
    inner: NoiseGenerator,
    hook: Box<dyn Fn(ChunkStatus, ChunkPos) + Send + Sync>,
}

impl ChunkGenerator for HookedGenerator {
    fn generate(
        &self,
        stage: ChunkStatus,
        pos: ChunkPos,
        center: Option<Box<RegionColumn>>,
        center_snapshot: CenterSnapshot,
        neighbors: NeighborView<'_>,
        generation_time: crate::worldgen_finalize::GenerationTime,
    ) -> GenerateOutput {
        (self.hook)(stage, pos);
        self.inner.generate(
            stage,
            pos,
            center,
            center_snapshot,
            neighbors,
            generation_time,
        )
    }
}

/// 把半成品区块完整生成一遍、放上荧石，再把写盘 NBT 的 `Status` 改成 `features`。
/// 官方世界边缘的 ProtoChunk 就是这个样子：方块过了地物，状态还没到 `full`。
///
/// Generate the chunk fully, place the glowstone and relabel the saved NBT as
/// `Status = features`. A ProtoChunk on the edge of a vanilla world looks like
/// this: blocks past features, status below `full`.
fn half_built_chunk_bytes(with_marker: bool) -> &'static [u8] {
    static WITH_MARKER: OnceLock<Vec<u8>> = OnceLock::new();
    static NATURAL: OnceLock<Vec<u8>> = OnceLock::new();
    let cell = if with_marker { &WITH_MARKER } else { &NATURAL };
    cell.get_or_init(|| {
        let (mut world, _inbox) = staged_world(SEED, 4);
        load_full_batch(&mut world, 4, &[half_built()]);
        if with_marker {
            let region = &mut world.islands.region;
            assert_eq!(region.chunks.block(marker()), Some(blocks::AIR));
            assert!(region.chunks.set_block(marker(), blocks::GLOWSTONE));
            region.touch(marker());
            region.chunks.finish_light_updates();
        }
        let Tag::Compound(mut entries) = world
            .chunk_nbt_unpaced(half_built())
            .expect("the chunk is loaded")
            .expect("the chunk encodes")
        else {
            panic!("chunk NBT is not a compound");
        };
        let status = entries
            .iter_mut()
            .find(|(key, _)| key == "Status")
            .expect("chunk NBT has a Status");
        status.1 = Tag::String("minecraft:features".to_owned());
        let mut bytes = Vec::new();
        Tag::Compound(entries).write_named("", &mut bytes);
        bytes
    })
}

/// 一个区块交付之后的全部内容。
/// Everything delivered for one chunk.
struct Delivered {
    cells: ChunkCells,
    /// 写盘 NBT，去掉随刻数变的部分，见 [`drop_clock`]。
    /// The saved NBT without its tick-dependent parts, see [`drop_clock`].
    nbt: Vec<u8>,
    /// 实体文件里这一格的实体个数。
    /// Number of entities in this chunk's entity file entry.
    entities: usize,
}

/// 去掉存盘内容里随刻数变的部分：`LastUpdate`、`InhabitedTime`，和计划刻的剩余时间
/// （区块没到 tick 的档，生成期排下的刻一直等着，剩余时间就是负的等待刻数）。
///
/// Drop what depends on the clock: `LastUpdate`, `InhabitedTime` and the remaining delay of
/// scheduled ticks (these chunks do not tick, so the ticks scheduled during generation wait
/// and their delay is minus the ticks waited).
fn drop_clock(entries: &mut Vec<(String, Tag)>) {
    entries.retain(|(key, _)| key != "LastUpdate" && key != "InhabitedTime");
    for (key, value) in entries {
        if key != "block_ticks" && key != "fluid_ticks" {
            continue;
        }
        let Tag::List(ticks) = value else { continue };
        for tick in ticks {
            if let Tag::Compound(fields) = tick {
                fields.retain(|(field, _)| field != "t");
            }
        }
    }
}

fn delivered(world: &mut World, pos: ChunkPos) -> Delivered {
    let cells = collect_generated_cells(world, [pos].into_iter())
        .remove(&pos)
        .expect("cells were collected");
    let packed = world
        .islands
        .region
        .encode_loaded_column(pos)
        .expect("the chunk is loaded")
        .expect("the chunk encodes");
    let entities = packed.entities.as_deref().map_or(0, |bytes| {
        let (_, entries) =
            mc_bamboo_nbt::read_named(bytes, mc_bamboo_nbt::Accounter::uncompressed_quota())
                .expect("entity NBT reads back");
        entries
            .iter()
            .find(|(key, _)| key == "Entities")
            .map_or(0, |(_, value)| match value {
                Tag::List(list) => list.len(),
                _ => 0,
            })
    });
    let Tag::Compound(mut entries) = world
        .chunk_nbt_unpaced(pos)
        .expect("the chunk is loaded")
        .expect("the chunk encodes")
    else {
        panic!("chunk NBT is not a compound");
    };
    drop_clock(&mut entries);
    let mut nbt = Vec::new();
    Tag::Compound(entries).write_named("", &mut nbt);
    Delivered {
        cells,
        nbt,
        entities,
    }
}

/// 两个区块什么时候被要求加载。
/// When the two chunks are requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrival {
    /// 全新区块先交付，半成品区块之后才加载。
    /// The fresh chunk is delivered before the half-generated one is requested.
    FreshFirst,
    /// 半成品区块先交付。
    /// The half-generated chunk is delivered first.
    HalfBuiltFirst,
    /// 同时要求，谁先谁后由线程调度和插进去的延迟决定。
    /// Requested together; scheduling and injected delays decide the order.
    Together,
    /// 半成品区块在全新区块算光照的那一刻刚好已经读回、还没完工。
    /// The half-generated chunk is decoded but unfinished at the very moment the
    /// fresh chunk's light is dispatched.
    HalfBuiltUnfinishedAtLight,
}

#[derive(Default)]
struct Gates {
    fresh_at_initialize_light: AtomicBool,
    release_fresh: AtomicBool,
    fresh_light_started: AtomicBool,
    timed_out: AtomicBool,
}

impl Gates {
    fn wait(&self, flag: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !flag.load(Ordering::SeqCst) {
            if Instant::now() > deadline {
                self.timed_out.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// splitmix64 的收尾混合。
/// The splitmix64 finalizer.
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// 谁在刻与刻之间推进流水线。
/// Who drives the pipeline between ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drive {
    /// `director_mode = tick`：世界线程自己收回执。
    /// `director_mode = tick`: the world thread collects replies itself.
    Tick,
    /// `director_mode = thread`：刻间把宿主借给 Director 线程，完工组装进计算池。
    /// `director_mode = thread`: the host is lent to the Director thread between
    /// ticks and final assembly runs in the pool.
    DirectorThread,
}

/// 同 `staged_world`，但开着 Director 线程（服务端缺省的 `director_mode = thread`）。
/// Like `staged_world`, with the Director thread on (the server default
/// `director_mode = thread`).
fn director_world(threads: usize) -> (World, crate::inbound::InboundSender) {
    assert!(threads >= 1, "the Director thread needs a compute pool");
    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        view_distance: 3,
        world_gen: WorldGenConfig {
            seed: SEED,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        },
        chunk_worker_threads: threads,
        island_dead_timeout: Duration::from_secs(300),
        director_mode: crate::world::DirectorMode::Thread,
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    assert!(
        world.directors[mc_bamboo_core::DimId::Overworld].is_some(),
        "the Director thread did not start"
    );
    disable_random_ticks(&mut world);
    (world, inbox)
}

/// 刻与刻之间的一段空档：`Tick` 等一条计算回执，`DirectorThread` 把宿主借给
/// Director 线程一小会儿（回执由它收、后续任务由它派）再收回。
///
/// One gap between ticks: `Tick` waits for a compute reply; `DirectorThread`
/// lends the host to the Director thread for a moment (it collects replies and
/// dispatches follow-up tasks) and recalls it.
fn between_ticks(world: &mut World, drive: Drive) {
    match drive {
        Drive::Tick => {
            world.master.host.flush_io();
            if !world
                .master
                .host
                .wait_for_compute_reply(Duration::from_millis(20))
            {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Drive::DirectorThread => {
            world.lend_director();
            std::thread::sleep(Duration::from_millis(2));
            world.recall_director();
        }
    }
}

fn tick_until_on(
    world: &mut World,
    drive: Drive,
    context: &str,
    mut done: impl FnMut(&World) -> bool,
) {
    let deadline = Instant::now() + PIPELINE_WATCHDOG;
    loop {
        let _ = world.tick();
        if done(world) {
            return;
        }
        check_pipeline_deadline(deadline, context);
        between_ticks(world, drive);
    }
}

/// 等一批区块全部交付、计算池排空，再多跑几刻。`Tick` 用 `staged_tests` 的
/// `wait_full_batch`；`DirectorThread` 在刻间借出宿主。
///
/// Wait until a batch is delivered and the pool is idle, then a few more ticks.
/// `Tick` uses `staged_tests`' `wait_full_batch`; `DirectorThread` lends the host
/// between ticks.
fn wait_batch_on(world: &mut World, drive: Drive, threads: usize, positions: &[ChunkPos]) {
    if drive == Drive::Tick {
        wait_full_batch(world, threads, positions);
        return;
    }
    let mut quiet = 0;
    tick_until_on(
        world,
        drive,
        "generation with the Director thread",
        |world| {
            let done = positions
                .iter()
                .all(|pos| world.islands.region.chunks.is_loaded(*pos))
                && world.master.host.compute_in_flight() == 0;
            quiet = if done { quiet + 1 } else { 0 };
            quiet >= 4
        },
    );
}

fn load_batch_on(world: &mut World, drive: Drive, threads: usize, positions: &[ChunkPos]) {
    world.load_chunks_unpaced(positions, FULL_CHUNK_LEVEL);
    wait_batch_on(world, drive, threads, positions);
}

/// 跑一局：盘上只有半成品区块，按 `arrival` 加载两个区块，交回 `[全新, 半成品]`。
/// `threads` 为 0 是内联执行器；`delay_seed` 给每个生成任务插一段伪随机延迟。
///
/// One run: the disk holds only the half-generated chunk, both chunks are loaded
/// per `arrival`, and `[fresh, half-generated]` come back. `threads == 0` is the
/// inline executor; `delay_seed` injects a pseudo-random delay before every
/// generation task.
fn run(
    threads: usize,
    arrival: Arrival,
    delay_seed: Option<u64>,
    with_marker: bool,
) -> [Delivered; 2] {
    run_with(threads, arrival, delay_seed, with_marker, false)
}

/// 同 [`run`]；`old_light` 打开改坏开关：读盘恢复的半成品快照照旧交给邻居的 `light`。
/// Like [`run`]; `old_light` turns the break switch on, handing disk-restored
/// half-built snapshots to a neighbor's `light` as before.
fn run_with(
    threads: usize,
    arrival: Arrival,
    delay_seed: Option<u64>,
    with_marker: bool,
    old_light: bool,
) -> [Delivered; 2] {
    run_on(
        Drive::Tick,
        threads,
        arrival,
        delay_seed,
        with_marker,
        old_light,
    )
}

/// 同 [`run_with`]，`drive` 选 `tick` 还是 Director 线程推进。
/// Like [`run_with`], with `drive` choosing `tick` or the Director thread.
fn run_on(
    drive: Drive,
    threads: usize,
    arrival: Arrival,
    delay_seed: Option<u64>,
    with_marker: bool,
    old_light: bool,
) -> [Delivered; 2] {
    let bytes = half_built_chunk_bytes(with_marker);
    let temp = super::super::tests::D6TempDir::new("staged-resume");
    let dir = WorldDir::new(&temp.0);
    dir.create_layout().unwrap();
    let mut file = RegionFile::open(
        dir.region_dir(mc_bamboo_core::DimId::Overworld)
            .join("r.0.0.mca"),
        dir.region_dir(mc_bamboo_core::DimId::Overworld),
        RegionCompression::Zlib,
    )
    .unwrap();
    file.write(half_built(), Some(bytes), 1).unwrap();
    file.sync().unwrap();
    drop(file);

    let (mut world, _inbox) = match drive {
        Drive::Tick => staged_world(SEED, threads.max(1)),
        Drive::DirectorThread => director_world(threads),
    };
    if threads == 0 {
        world.master.host.set_compute_threads(0);
    }
    let io = ChunkIo::open(&dir).unwrap();
    assert!(io.has_chunk(half_built()));
    assert!(!io.has_chunk(fresh()));
    world.master.host.set_io(io);
    world.master.host.light_reads_disk_neighbors = old_light;

    let gates = Arc::new(Gates::default());
    let hook: Box<dyn Fn(ChunkStatus, ChunkPos) + Send + Sync> =
        if arrival == Arrival::HalfBuiltUnfinishedAtLight {
            let gates = Arc::clone(&gates);
            Box::new(move |stage, pos| {
                if pos == fresh() && stage == ChunkStatus::InitializeLight {
                    gates
                        .fresh_at_initialize_light
                        .store(true, Ordering::SeqCst);
                    gates.wait(&gates.release_fresh);
                } else if pos == fresh() && stage == ChunkStatus::Light {
                    gates.fresh_light_started.store(true, Ordering::SeqCst);
                } else if pos == half_built() && stage == ChunkStatus::InitializeLight {
                    gates.wait(&gates.fresh_light_started);
                }
            })
        } else if let Some(seed) = delay_seed {
            Box::new(move |stage, pos| {
                let key = mix(seed)
                    ^ mix(stage as u64 + 1).rotate_left(17)
                    ^ mix(pos.x as u64).rotate_left(31)
                    ^ mix(pos.z as u64).rotate_left(47);
                std::thread::sleep(Duration::from_micros(mix(key) % 40_000));
            })
        } else {
            Box::new(|_, _| {})
        };
    let config = WorldGenConfig {
        seed: SEED,
        level_type: LevelType::Normal,
        ..WorldGenConfig::default()
    };
    world.master.host.set_generator(Arc::new(HookedGenerator {
        inner: NoiseGenerator::new(config),
        hook,
    }));

    let label = threads.max(1);
    match arrival {
        Arrival::FreshFirst => {
            load_batch_on(&mut world, drive, label, &[fresh()]);
            load_batch_on(&mut world, drive, label, &[half_built()]);
        }
        Arrival::HalfBuiltFirst => {
            load_batch_on(&mut world, drive, label, &[half_built()]);
            load_batch_on(&mut world, drive, label, &[fresh()]);
        }
        Arrival::Together => load_batch_on(&mut world, drive, label, &[fresh(), half_built()]),
        Arrival::HalfBuiltUnfinishedAtLight => {
            assert!(threads >= 2, "the gates hold two pool jobs at once");
            world.load_chunks_unpaced(&[fresh()], FULL_CHUNK_LEVEL);
            tick_until_on(
                &mut world,
                drive,
                "fresh chunk reaching initialize_light",
                |_| gates.fresh_at_initialize_light.load(Ordering::SeqCst),
            );
            world.load_chunks_unpaced(&[half_built()], FULL_CHUNK_LEVEL);
            tick_until_on(
                &mut world,
                drive,
                "half-generated chunk being decoded",
                |world| world.master.host.generation_leftovers()[0].contains(&half_built()),
            );
            gates.release_fresh.store(true, Ordering::SeqCst);
            wait_batch_on(&mut world, drive, label, &[fresh(), half_built()]);
        }
    }
    assert!(
        !gates.timed_out.load(Ordering::SeqCst),
        "a gate timed out: the intended interleaving did not happen"
    );
    let out = [
        delivered(&mut world, fresh()),
        delivered(&mut world, half_built()),
    ];
    drop(world);
    drop(temp);
    out
}

/// 全新区块里紧挨着荧石的那一格的下标（`collect_generated_cells` 的 y、x、z 顺序）。
/// Index of the fresh chunk's cell next to the glowstone, in the y, x, z order of
/// `collect_generated_cells`.
fn fresh_cell_next_to_marker() -> usize {
    (marker().y - MIN_Y) as usize * 256 + 8
}

/// 两次运行的差别，逐区块列出来；空字符串表示完全相同。
/// The differences between two runs per chunk; empty when identical.
fn differences(want: &[Delivered; 2], have: &[Delivered; 2]) -> String {
    difference_list(&[
        ("fresh", &want[0], &have[0]),
        ("half-generated", &want[1], &have[1]),
    ])
}

fn difference_list(pairs: &[(&str, &Delivered, &Delivered)]) -> String {
    let mut out = String::new();
    for &(name, want, have) in pairs {
        let count = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a != b).count();
        let blocks = want
            .cells
            .blocks
            .iter()
            .zip(&have.cells.blocks)
            .filter(|(a, b)| a != b)
            .count();
        let sky = count(&want.cells.sky, &have.cells.sky);
        let block = count(&want.cells.block, &have.cells.block);
        let nbt = want.nbt != have.nbt;
        let lit = want.cells.light_on != have.cells.light_on;
        let entities = want.entities != have.entities;
        if blocks + sky + block > 0 || nbt || lit || entities {
            out.push_str(&format!(
                "{name}: {blocks} blocks, {sky} sky light cells, {block} block light cells, \
                 NBT differs: {nbt} ({} vs {} bytes), isLightOn differs: {lit}, \
                 entities {} vs {}; ",
                want.nbt.len(),
                have.nbt.len(),
                want.entities,
                have.entities
            ));
        }
    }
    out
}

/// 到达先后不改交付内容：半成品区块先到、后到、刚好读回还没完工时全新区块算光照，
/// 两个区块的方块、光照和 NBT 都和「全新区块单独先生成」逐字节相同。
///
/// Arrival order does not change delivered content: whether the half-generated
/// chunk arrives first, later, or is decoded but unfinished exactly when the
/// fresh chunk's light is dispatched, both chunks' blocks, light and NBT are
/// byte-identical to "the fresh chunk generated alone first".
#[test]
fn a_fresh_chunk_next_to_a_half_built_disk_chunk_ignores_arrival_order() {
    let _serial = one_at_a_time();
    for with_marker in [true, false] {
        let want = run(4, Arrival::FreshFirst, None, with_marker);
        assert!(want[0].cells.light_on && want[1].cells.light_on);
        if with_marker {
            let cell = (marker().y - MIN_Y) as usize * 256 + 15 * 16 + 8;
            assert_eq!(want[1].cells.blocks[cell], blocks::GLOWSTONE);
            assert_eq!(
                want[1].cells.block[cell], 15,
                "the resumed chunk's own light must see its on-disk blocks"
            );
        }
        let mut failures = Vec::new();
        for arrival in [
            Arrival::HalfBuiltFirst,
            Arrival::HalfBuiltUnfinishedAtLight,
            Arrival::Together,
        ] {
            let have = run(4, arrival, None, with_marker);
            let diff = differences(&want, &have);
            println!(
                "marker={with_marker} {arrival:?}: fresh edge block light {} (alone: {}), {}",
                have[0].cells.block[fresh_cell_next_to_marker()],
                want[0].cells.block[fresh_cell_next_to_marker()],
                if diff.is_empty() { "identical" } else { &diff }
            );
            if !diff.is_empty() {
                failures.push(format!("marker={with_marker} {arrival:?}: {diff}"));
            }
        }
        assert!(
            failures.is_empty(),
            "delivered content depends on arrival order: {failures:#?}"
        );
    }
}

/// 两个区块同时要求时，线程数（含内联执行器）和每个任务的延迟不改交付内容。
///
/// With both chunks requested together, neither the thread count (inline
/// executor included) nor per-task delays change delivered content.
#[test]
fn a_fresh_chunk_next_to_a_half_built_disk_chunk_ignores_threads_and_delays() {
    let _serial = one_at_a_time();
    let want = run(4, Arrival::FreshFirst, None, true);
    let mut failures = Vec::new();
    let mut edge_light = BTreeMap::new();
    for threads in [0, 1, 2, 4, 8] {
        for delay_seed in [None, Some(1), Some(2)] {
            let have = run(threads, Arrival::Together, delay_seed, true);
            let diff = differences(&want, &have);
            let edge = have[0].cells.block[fresh_cell_next_to_marker()];
            *edge_light.entry((threads, edge)).or_insert(0_u32) += 1;
            println!(
                "threads={threads} delays={delay_seed:?}: fresh edge block light {edge}, {}",
                if diff.is_empty() { "identical" } else { &diff }
            );
            if !diff.is_empty() {
                failures.push(format!("threads={threads} delays={delay_seed:?}: {diff}"));
            }
        }
    }
    println!("(threads, fresh edge block light) -> runs: {edge_light:?}");
    assert!(
        failures.is_empty(),
        "delivered content depends on thread count or task timing: {failures:#?}"
    );
}

/// Director 线程开着（服务端缺省 `director_mode = thread`）：回执由 Director 线程在
/// 刻间收、后续任务由它派，完工组装进计算池。四种到达先后，以及同时要求时的
/// 1 / 2 / 4 / 8 线程 × 两组延迟，交付内容都和 `tick` 下全新区块先单独生成的那一局
/// 逐字节相同。
///
/// With the Director thread on (the server default `director_mode = thread`):
/// it collects replies and dispatches follow-up tasks between ticks, and final
/// assembly runs in the pool. All four arrival orders, and 1 / 2 / 4 / 8 threads
/// × two delay seeds with both chunks requested together, deliver content
/// byte-identical to the `tick` run where the fresh chunk is generated alone
/// first.
#[test]
fn a_fresh_chunk_next_to_a_half_built_disk_chunk_ignores_the_director_thread() {
    let _serial = one_at_a_time();
    let want = run(4, Arrival::FreshFirst, None, true);
    let mut cases = vec![
        (4, Arrival::FreshFirst, None),
        (4, Arrival::HalfBuiltFirst, None),
        (4, Arrival::Together, None),
        (4, Arrival::HalfBuiltUnfinishedAtLight, None),
    ];
    for threads in [1, 2, 4, 8] {
        for delay_seed in [Some(1), Some(2)] {
            cases.push((threads, Arrival::Together, delay_seed));
        }
    }
    let mut failures = Vec::new();
    for (threads, arrival, delay_seed) in cases {
        let have = run_on(
            Drive::DirectorThread,
            threads,
            arrival,
            delay_seed,
            true,
            false,
        );
        let diff = differences(&want, &have);
        println!(
            "director thread, threads={threads} {arrival:?} delays={delay_seed:?}: {}",
            if diff.is_empty() { "identical" } else { &diff }
        );
        if !diff.is_empty() {
            failures.push(format!(
                "threads={threads} {arrival:?} delays={delay_seed:?}: {diff}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "delivered content depends on the Director thread's timing: {failures:#?}"
    );
}

/// 改坏确认：把读盘恢复的半成品快照照旧交给邻居的 `light`，上面的对照就必须报出
/// 差别——全新区块紧挨荧石的那一格方块光从 0 变成 14。
///
/// Break confirmation: with disk-restored half-built snapshots handed to a
/// neighbor's `light` again, the comparison above must report a difference: the
/// fresh chunk's block light next to the glowstone goes from 0 to 14.
#[test]
fn the_arrival_order_comparison_catches_light_reading_a_disk_neighbor() {
    let _serial = one_at_a_time();
    let want = run(4, Arrival::FreshFirst, None, true);
    let cell = fresh_cell_next_to_marker();
    assert_eq!(want[0].cells.block[cell], 0);
    for drive in [Drive::Tick, Drive::DirectorThread] {
        let have = run_on(
            drive,
            4,
            Arrival::HalfBuiltUnfinishedAtLight,
            None,
            true,
            true,
        );
        assert_eq!(have[0].cells.block[cell], 14, "{drive:?}");
        let diff = differences(&want, &have);
        println!("break confirmation ({drive:?}): {diff}");
        assert!(diff.starts_with("fresh:"), "unexpected difference: {diff}");
        assert!(
            !diff.contains("half-generated:"),
            "the half-generated chunk itself must not change: {diff}"
        );
    }
}

/// 测量（默认不跑）：改坏开关打开、两个区块同时要求时，全新区块的光照有多少次读到了
/// 盘上的半成品快照。用来比较调度改动前后这个窗口的宽窄，不做断言。
///
/// Measurement (ignored by default): with the break switch on and both chunks
/// requested together, how often the fresh chunk's light read the on-disk
/// half-built snapshot. Compares how wide that window is before and after a
/// scheduling change; asserts nothing.
#[test]
#[ignore = "measurement: prints how often light would read a disk neighbor"]
fn survey_how_often_light_would_read_a_disk_neighbor() {
    let _serial = one_at_a_time();
    let cell = fresh_cell_next_to_marker();
    // 没有荧石、只是把一个自然生成的完工区块标成 `features` 时差多少。
    // The difference when the disk chunk is a naturally generated one relabeled
    // as `features`, without the glowstone.
    let natural = differences(
        &run(4, Arrival::FreshFirst, None, false),
        &run_with(4, Arrival::HalfBuiltUnfinishedAtLight, None, false, true),
    );
    println!(
        "natural half-generated chunk, old light: {}",
        if natural.is_empty() {
            "identical"
        } else {
            &natural
        }
    );
    let mut tally = BTreeMap::new();
    for threads in [0, 1, 2, 4, 8] {
        for delay_seed in [None].into_iter().chain((1..=11).map(Some)) {
            let have = run_with(threads, Arrival::Together, delay_seed, true, true);
            let read_disk = have[0].cells.block[cell] == 14;
            let entry = tally.entry(threads).or_insert((0_u32, 0_u32));
            if read_disk {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
            println!("threads={threads} delays={delay_seed:?}: read disk snapshot = {read_disk}");
        }
    }
    println!("threads -> (runs that read the disk snapshot, runs that regenerated): {tally:?}");
}

/// 种子 42 的海底神殿里有一只远古守卫者落在这个区块（结构件在 `features` 里放的实体）。
/// A chunk of seed 42's ocean monument that holds an elder guardian (an entity a
/// structure piece places during `features`).
fn elder_chunk() -> ChunkPos {
    ChunkPos::new(ELDER_CHUNK.0, ELDER_CHUNK.1)
}

const ELDER_CHUNK: (i32, i32) = (48, -13);

fn structure_config() -> WorldGenConfig {
    WorldGenConfig {
        seed: 42,
        level_type: LevelType::Normal,
        generate_structures: true,
        ..WorldGenConfig::default()
    }
}

fn structure_world(
    drive: Drive,
    hook: Box<dyn Fn(ChunkStatus, ChunkPos) + Send + Sync>,
) -> (World, crate::inbound::InboundSender) {
    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        view_distance: 3,
        world_gen: structure_config(),
        chunk_worker_threads: 4,
        island_dead_timeout: Duration::from_secs(300),
        director_mode: match drive {
            Drive::Tick => crate::world::DirectorMode::Tick,
            Drive::DirectorThread => crate::world::DirectorMode::Thread,
        },
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    assert_eq!(
        world.directors[mc_bamboo_core::DimId::Overworld].is_some(),
        drive == Drive::DirectorThread
    );
    disable_random_ticks(&mut world);
    world.master.host.set_generator(Arc::new(HookedGenerator {
        inner: NoiseGenerator::new(structure_config()),
        hook,
    }));
    (world, inbox)
}

/// 撤票再马上要回来：`Light` 任务还在计算池里跑的时候撤掉票，几刻之后票回来，
/// 区块从头再生成一遍；被取消的那个任务随后才把它的半成品盒子交回来。
/// 返回交付之后的世界。
///
/// Drop the ticket while the `Light` task is still running in the pool and bring
/// it back a few ticks later: the chunk regenerates from scratch, and only then
/// does the cancelled task hand its half-built box back. Returns the world after
/// delivery.
fn request_again_after_features(
    drive: Drive,
    pos: ChunkPos,
    dir: Option<&WorldDir>,
) -> (World, crate::inbound::InboundSender) {
    let gates = Arc::new(Gates::default());
    let hook = {
        let gates = Arc::clone(&gates);
        Box::new(move |stage, at| {
            if at == pos && stage == ChunkStatus::Light {
                gates.fresh_light_started.store(true, Ordering::SeqCst);
                gates.wait(&gates.release_fresh);
            }
        })
    };
    let (mut world, inbox) = structure_world(drive, hook);
    if let Some(dir) = dir {
        world.master.host.set_io(ChunkIo::open(dir).unwrap());
    }
    // 票在收回延迟之内回来，Director 还没忘掉这个位置。
    // The ticket returns within the reclaim delay, before the Director forgets the chunk.
    world.master.host.set_reclaim_delay(1_000_000);
    world.load_chunks_unpaced(&[pos], FULL_CHUNK_LEVEL);
    tick_until_on(
        &mut world,
        drive,
        "features reaching the world thread",
        |world| {
            gates.fresh_light_started.load(Ordering::SeqCst)
                && world.master.host.generation_leftovers()[1].contains(&pos)
        },
    );
    world.apply_ticket(TicketOp::Remove {
        ty: TicketType::PlayerLoading,
        pos,
        level: FULL_CHUNK_LEVEL,
    });
    for _ in 0..3 {
        let _ = world.tick();
        world.master.host.flush_io();
    }
    assert!(!world.is_chunk_loaded(pos));
    world.load_chunks_unpaced(&[pos], FULL_CHUNK_LEVEL);
    for _ in 0..3 {
        let _ = world.tick();
        world.master.host.flush_io();
    }
    gates.release_fresh.store(true, Ordering::SeqCst);
    wait_batch_on(&mut world, drive, 4, &[pos]);
    assert!(!gates.timed_out.load(Ordering::SeqCst));
    (world, inbox)
}

fn uninterrupted(pos: ChunkPos) -> Delivered {
    let (mut world, _inbox) = structure_world(Drive::Tick, Box::new(|_, _| {}));
    load_full_batch(&mut world, 4, &[pos]);
    delivered(&mut world, pos)
}

/// 地物已经交回世界线程、区块还没组装时撤票再马上要回来：区块从头再生成一遍，
/// 交付的内容必须和没被打断时一样（结构实体、`PostProcessing` 标记都不能翻倍）。
///
/// Dropping the ticket after `features` reached the world thread but before
/// assembly, then asking for the chunk again at once: the chunk regenerates from
/// scratch and must be delivered exactly like an uninterrupted one (structure
/// entities and `PostProcessing` marks must not double).
#[test]
fn a_chunk_requested_again_after_its_features_is_delivered_once() {
    let _serial = one_at_a_time();
    let pos = elder_chunk();
    let want = uninterrupted(pos);
    assert!(
        want.entities > 0,
        "the sample chunk must hold a structure entity"
    );
    // 两种推进方式都要对：Director 线程下完工组装进计算池，地物写在派组装时取走。
    // Both drives must hold: with the Director thread, assembly runs in the pool
    // and takes the feature writes at dispatch.
    for drive in [Drive::Tick, Drive::DirectorThread] {
        let (mut world, _inbox) = request_again_after_features(drive, pos, None);
        let have = delivered(&mut world, pos);
        let diff = difference_list(&[("requested again", &want, &have)]);
        assert!(
            diff.is_empty(),
            "a chunk requested again differs from an uninterrupted one ({drive:?}): {diff}"
        );
    }
}

/// 被取消的任务晚回来的半成品盒子会被停放在一个已经重新生成并交付的位置上（要到
/// 这个区块下一次存盘才清掉）。这时关服，盘上留下的必须是交付的那个完工区块，不是
/// 停放的半成品。
///
/// The half-built box a cancelled task returns late is parked for a position that
/// was regenerated and delivered meanwhile (it stays until that chunk's next
/// save). A shutdown at that point must leave the delivered, finished chunk on
/// disk, not the parked half-built one.
#[test]
fn a_cancelled_tasks_late_box_does_not_replace_the_delivered_chunk_on_disk() {
    let _serial = one_at_a_time();
    let pos = elder_chunk();
    let temp = super::super::tests::D6TempDir::new("staged-late-box");
    let dir = WorldDir::new(&temp.0);
    dir.create_layout().unwrap();
    let (mut world, _inbox) = request_again_after_features(Drive::Tick, pos, Some(&dir));
    let want = delivered(&mut world, pos);
    let parked = world.master.host.parked_count();
    world.master.host.shutdown(&mut world.islands);
    world.master.host.flush_io();
    drop(world);

    let region = dir.region_dir(mc_bamboo_core::DimId::Overworld);
    let name = format!("r.{}.{}.mca", pos.x >> 5, pos.z >> 5);
    let mut file = RegionFile::open(region.join(name), &region, RegionCompression::Zlib).unwrap();
    let bytes = file
        .read(pos, 64 << 20)
        .unwrap()
        .expect("the delivered chunk was saved");
    let (_, mut entries) =
        mc_bamboo_nbt::read_named(&bytes, mc_bamboo_nbt::Accounter::uncompressed_quota()).unwrap();
    drop_clock(&mut entries);
    let mut on_disk = Vec::new();
    Tag::Compound(entries).write_named("", &mut on_disk);
    let status = |bytes: &[u8]| {
        mc_bamboo_nbt::read_named(bytes, mc_bamboo_nbt::Accounter::uncompressed_quota())
            .ok()
            .and_then(|(_, entries)| {
                entries.into_iter().find_map(|(key, value)| match value {
                    Tag::String(status) if key == "Status" => Some(status),
                    _ => None,
                })
            })
    };
    println!(
        "boxes parked while the chunk was loaded: {parked}; Status delivered {:?}, on disk {:?}",
        status(&want.nbt),
        status(&on_disk)
    );
    assert!(
        on_disk == want.nbt,
        "the chunk on disk is not the delivered chunk ({} vs {} bytes, {parked} parked)",
        on_disk.len(),
        want.nbt.len()
    );
    assert_eq!(
        status(&on_disk).as_deref(),
        Some("minecraft:full"),
        "the chunk on disk must be the finished one"
    );
}
