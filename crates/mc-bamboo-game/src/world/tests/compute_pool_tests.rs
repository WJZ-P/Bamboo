//! 区块计算池：内联执行器和多线程池跑同一个场景，最终的世界内容逐字节相同。
//!
//! 池子的结果在下一刻开头才收回，哪个结果落在哪一刻取决于线程调度，所以两边
//! **交付给世界的时刻可以不同**；场景里每一步都先等区块平面安定下来（池子空、
//! 信箱空）再改方块，改动落在同一份内容上，最后盘上的字节必须完全一样。
//!
//! Inline executor vs. compute pool on the same scenario: delivery ticks may
//! differ (pool results arrive on a later tick, depending on scheduling), but
//! once each step settles the final on-disk bytes must be identical.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile},
    world_dir::WorldDir,
};
use mc_bamboo_world::director::TicketOp;

use crate::{chunk_generator::FlatGenerator, island::IslandDrive, world::tests::Harness};

struct TempWorld(std::path::PathBuf);

impl TempWorld {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "bamboo-pool-{tag}-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("临时世界目录");
        Self(path)
    }
}

impl Drop for TempWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 跑刻直到池子里没有在途任务、信箱也空了，再多跑几刻让后续效果落地。
/// 池子有在途任务时阻塞等一条回执再推进，避免空转抢 CPU。`director` 开着时
/// 每刻之间的等待窗口手动 `lend_director` / `recall_director` 借给 Director
/// 线程（回执由它收，世界线程只睡一小段），给「计算池 + Director 线程」对拍用。
///
/// Tick until the pool and mailboxes are empty, then run a few more ticks to
/// settle follow-up effects. Waits on a pool reply while jobs are in flight so
/// busy-spinning does not starve worker threads. With `director` on, the wait
/// between ticks is wrapped in a manual `lend_director` / `recall_director`
/// (the Director thread collects replies, the world thread only sleeps), for
/// the "pool + Director thread" parity check.
fn settle(server: &mut Harness, director: bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        server.tick();
        let (deliveries, reclaims, _) = server.director_mail();
        if server.world.master.host.compute_in_flight() == 0 && deliveries == 0 && reclaims == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "区块平面 60 秒内没有安定下来");
        if director {
            // 排空判定在收回之后做，看到的是真宿主的在途任务数。
            // The drain check runs after recall, on the real host.
            server.world.lend_director();
            std::thread::sleep(Duration::from_millis(1));
            server.world.recall_director();
        } else if server.world.master.host.compute_in_pool() > 0 {
            server
                .world
                .master
                .host
                .wait_for_compute_reply(Duration::from_millis(50));
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for _ in 0..3 {
        server.tick();
    }
}

fn force(server: &mut Harness, positions: &[ChunkPos], forced: bool) {
    for &pos in positions {
        server.apply_ticket_for_test(TicketOp::Forced { pos, forced });
    }
}

#[test]
fn catch_up_recalls_the_director_before_landing_each_owed_tick() {
    use mc_bamboo_world::director::HOME_REGION;

    for threaded in [false, true] {
        let tmp = TempWorld::new("catch-up");
        let mut server = Harness::new_islands_hybrid_with_save(2, &tmp.0, 1, 1, threaded);
        server.tick();
        let world = &mut server.world;
        let _bound = world.bind_data();
        world.master.director_recall_waits.clear();

        assert!(world.catch_up().is_continue());
        assert!(world.master.director_recall_waits.is_empty());

        world.islands.slot_mut(HOME_REGION).unwrap().debt = 2;
        assert!(world.catch_up().is_continue());
        assert!(world.islands.all_parked());
        assert_eq!(world.islands.debt(HOME_REGION), 0);
        assert_eq!(world.master.host.compute_in_flight(), 0);
        assert_eq!(
            world.master.director_recall_waits.len(),
            if threaded { 2 } else { 0 }
        );
    }
}

/// 刻间由 Director 线程做好的区块，下一刻就交付到岛上，不多等一刻。
///
/// A chunk the Director thread finishes between ticks is on its island at the
/// very next tick, not one later.
#[test]
fn a_chunk_finished_between_ticks_is_delivered_at_the_next_tick() {
    let tmp = TempWorld::new("ledger-first");
    let mut server = Harness::new_islands_hybrid_with_save(2, &tmp.0, 1, 1, true);
    server.tick();
    let pos = ChunkPos::new(0, 0);
    force(&mut server, &[pos], true);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !server.world.master.host.ledger_delivers(pos) {
        assert!(Instant::now() < deadline, "the chunk was never finished");
        server.world.lend_director();
        std::thread::sleep(Duration::from_millis(1));
        server.world.recall_director();
    }

    server.tick();

    assert!(
        server
            .world
            .islands
            .parked()
            .any(|island| island.region.chunks.is_loaded(pos))
    );
}

/// 多岛 + 混合驱动 + 计算池的排空：等池子空、各岛邮筒都投完。`settle` 只看家岛
/// 的信箱计数器，多岛下交付会投到别的岛的 `posts`，必须一起看。
///
/// Drain for multi-island + hybrid drive + compute pool: wait until the pool is
/// empty and every island's postbox is delivered. `settle` only reads the home
/// island's mailbox counters; with several islands deliveries go to other
/// islands' `posts`, so those must be checked too.
fn settle_multi(server: &mut Harness, director: bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        server.tick();
        let (_, _, (queued, _)) = server.director_mail();
        let done = server.world.master.host.compute_in_flight() == 0
            && server.world.master.host.posted_len() == 0
            && queued == 0;
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "多岛场景 60 秒内没有安定下来");
        if director {
            server.world.lend_director();
            std::thread::sleep(Duration::from_millis(1));
            server.world.recall_director();
        } else if server.world.master.host.compute_in_pool() > 0 {
            server
                .world
                .master
                .host
                .wait_for_compute_reply(Duration::from_millis(50));
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for _ in 0..3 {
        server.tick();
    }
}

fn edit(server: &mut Harness, pos: BlockPos, state: u32) {
    assert!(
        server.world.islands.region.chunks.is_loaded(pos.chunk()),
        "改方块之前区块要已经交付：{pos:?}"
    );
    server.set_block(pos, state);
    server.world.islands.region.touch(pos);
}

/// 盘上每个区块的两份 NBT（解压后的字节），按 (目录, 位置) 排好。
fn disk_contents(root: &std::path::Path) -> BTreeMap<(String, i32, i32), Vec<u8>> {
    let dir = WorldDir::new(root);
    let mut out = BTreeMap::new();
    for (name, folder) in [
        ("region", dir.region_dir(mc_bamboo_core::DimId::Overworld)),
        (
            "entities",
            dir.entities_dir(mc_bamboo_core::DimId::Overworld),
        ),
    ] {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let parts: Vec<&str> = file_name.split('.').collect();
            let [_, rx, rz, "mca"] = parts.as_slice() else {
                continue;
            };
            let (Ok(rx), Ok(rz)) = (rx.parse::<i32>(), rz.parse::<i32>()) else {
                continue;
            };
            let mut file = RegionFile::open(entry.path(), &folder, RegionCompression::Zlib)
                .expect("区域文件能打开");
            for dx in 0..32 {
                for dz in 0..32 {
                    let pos = ChunkPos::new(rx * 32 + dx, rz * 32 + dz);
                    if let Some(bytes) = file.read(pos, 32 << 20).expect("区块能读") {
                        out.insert((name.to_owned(), pos.x, pos.z), bytes);
                    }
                }
            }
        }
    }
    out
}

/// 一个覆盖生成、解析、序列化、停放、重新加载的场景，返回关服后盘上的内容。
/// `assemble_in_pool` 仅供测试比较池内组装和内联组装：磁盘字节必须和内联逐字节相同。
///
/// A scenario covering generation, decode, encode, parking and reload; returns
/// the on-disk content after shutdown. `assemble_in_pool` compares the two paths.
/// The disk bytes must be byte-identical to the inline path.
fn run_scenario(
    threads: usize,
    drive: IslandDrive,
    assemble_in_pool: bool,
    director_thread: bool,
) -> BTreeMap<(String, i32, i32), Vec<u8>> {
    run_scenario_reloading(
        threads,
        drive,
        assemble_in_pool,
        director_thread,
        Reload::WhenSettled,
    )
}

/// 第 3 步把卸掉的区块请回来时，卸载写盘进行到哪了。序列化回来的那一刻快照才交给
/// IO 线程，写盘回执到之前盒子留在停放表里；所以请回来的区块走停放表还是走盘上字节，
/// 取决于回执到没到 —— 平时差一两刻总是到了，池子和 IO 线程被饿住时就不一定。
///
/// How far the unload writes have got when step 3 asks the chunks back. A snapshot
/// goes to the IO thread on the tick its encoding returns, and the box stays parked
/// until the write is acknowledged, so whether a returning chunk comes from the
/// parking table or from the disk bytes depends on whether that acknowledgement has
/// arrived: normally it has within a tick or two, but not always when the pool and
/// the IO thread are starved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reload {
    /// 安定下来就请回来（原场景）：走哪条路由刻数决定。
    /// As soon as the plane settles (the original scenario): the path is whatever
    /// the tick count makes it.
    WhenSettled,
    /// 改过的区块都还停放着时请回来：全走停放表。
    /// While every modified chunk is still parked: all through the parking table.
    WhileParked,
    /// 等停放表空了再请回来：全走盘上字节。
    /// After the parking table has emptied: all through the disk bytes.
    AfterWritten,
}

fn run_scenario_reloading(
    threads: usize,
    drive: IslandDrive,
    assemble_in_pool: bool,
    director_thread: bool,
    reload: Reload,
) -> BTreeMap<(String, i32, i32), Vec<u8>> {
    let tmp = TempWorld::new(&format!(
        "scenario-{threads}-{drive:?}-{assemble_in_pool}-{director_thread}-{reload:?}"
    ));
    let mut server = if director_thread {
        Harness::new_loaded_with_save_threads_drive_and_director(2, &tmp.0, threads, drive)
    } else {
        Harness::new_loaded_with_save_threads_and_drive(2, &tmp.0, threads, drive)
    };
    server
        .world
        .master
        .host
        .set_assemble_in_pool(assemble_in_pool || director_thread);
    server.set_reclaim_delay(1);
    assert_eq!(
        server.world.master.host.compute_in_flight(),
        0,
        "刚开局没有在途任务"
    );

    // 1. 生成：相隔很远的两块 3×3，改其中几格。强制票的等级会向外传两圈
    //    （33 仍是完工档），两块离得远，卸掉一块不会被另一块的票留住。
    let first: Vec<ChunkPos> = [-12, 12]
        .into_iter()
        .flat_map(|cx| (cx - 1..=cx + 1).flat_map(|x| (-1..=1).map(move |z| ChunkPos::new(x, z))))
        .collect();
    force(&mut server, &first, true);
    settle(&mut server, director_thread);
    // 从改动起就按住：已经存好的区块卸载时不再写，也就不停放。
    // Held from the edits on: a chunk already saved is not written at unload, nor parked.
    server
        .world
        .master
        .host
        .hold_paced_writes(reload == Reload::WhileParked);
    for (index, pos) in first.iter().enumerate() {
        if index % 3 == 0 {
            let block = BlockPos::new(pos.x * 16 + 3, -60, pos.z * 16 + 5);
            edit(&mut server, block, blocks::GLOWSTONE);
        }
    }
    server.world.islands.region.chunks.finish_light_updates();
    settle(&mut server, director_thread);

    // 2. 卸载左边那块：序列化在池子里做，改过的写盘、原样的丢掉。
    let (gone, kept): (Vec<ChunkPos>, Vec<ChunkPos>) =
        first.iter().copied().partition(|pos| pos.x < 0);
    force(&mut server, &gone, false);
    settle(&mut server, director_thread);
    for pos in &gone {
        assert!(
            !server.world.islands.region.chunks.is_loaded(*pos),
            "没票的区块要被收回：{pos:?}"
        );
    }
    match reload {
        Reload::WhenSettled => {}
        Reload::WhileParked => {
            for (index, pos) in first.iter().enumerate() {
                assert!(
                    pos.x > 0 || index % 3 != 0 || server.world.master.host.is_parked(*pos),
                    "按住写盘时改过的区块要还停放着：{pos:?}"
                );
            }
        }
        Reload::AfterWritten => {
            let deadline = Instant::now() + Duration::from_secs(60);
            while server.world.master.host.parked_count() > 0 {
                assert!(Instant::now() < deadline, "停放表 60 秒内没有写空");
                server.tick();
            }
        }
    }

    // 3. 再加载回来：走停放表或盘上字节（解析在池子里做），再改一轮。
    force(&mut server, &gone, true);
    settle(&mut server, director_thread);
    server.world.master.host.hold_paced_writes(false);
    for pos in &gone {
        let block = BlockPos::new(pos.x * 16 + 7, -59, pos.z * 16 + 7);
        edit(&mut server, block, blocks::DIAMOND_BLOCK);
    }
    for pos in &kept {
        let block = BlockPos::new(pos.x * 16 + 1, -59, pos.z * 16 + 1);
        edit(&mut server, block, blocks::GOLD_BLOCK);
    }
    server.world.islands.region.chunks.finish_light_updates();
    settle(&mut server, director_thread);

    // 4. 关服：等池子清空，全部写盘。
    server.shut_down();
    let [decoded, generated, saved] = server.world.master.host.pooled_kinds;
    if threads > 0 && reload == Reload::WhileParked {
        // 全走停放表：没有一个区块是从盘上字节解析回来的。
        // All through the parking table: no chunk was decoded from disk bytes.
        assert!(
            decoded == 0 && generated > 0 && saved > 0,
            "请回来的区块都要走停放表：{decoded} / {generated} / {saved}"
        );
    } else if threads > 0 {
        assert!(
            decoded > 0 && generated > 0 && saved > 0,
            "池子要真的跑过解析、生成、序列化：{decoded} / {generated} / {saved}"
        );
    } else {
        assert_eq!(
            server.world.master.host.pooled_kinds, [0; 3],
            "内联执行器不经过池子"
        );
    }
    assert_eq!(
        server.world.master.host.compute_in_flight(),
        0,
        "关服时池子已排空"
    );
    drop(server);
    disk_contents(&tmp.0)
}

/// 两份区块字节不同时的现场：长度、不同的字节数、第一处不同的偏移和两边的上下文，
/// 并把两份原样写进临时目录（偶发失败只出现一次，没有现场就无从查起）。
///
/// What differs between two chunk blobs: lengths, number of differing bytes, the
/// first differing offset with context from both sides; both blobs are also
/// written to the temp directory (a flaky failure shows up once, and without the
/// bytes there is nothing to investigate).
fn describe_difference(key: &(String, i32, i32), expected: &[u8], actual: Option<&[u8]>) -> String {
    let Some(actual) = actual else {
        return "missing".to_owned();
    };
    let differing = expected.iter().zip(actual).filter(|(a, b)| a != b).count();
    let first = expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a != b)
        .unwrap_or(expected.len().min(actual.len()));
    let context = |bytes: &[u8]| {
        let to = (first + 16).min(bytes.len());
        format!("{:02x?}", &bytes[first.saturating_sub(48).min(to)..to])
    };
    let dir = std::env::temp_dir().join(format!("bamboo-pool-diff-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let stem = format!("{}.{}.{}", key.0, key.1, key.2);
    let _ = std::fs::write(dir.join(format!("{stem}.expected.nbt")), expected);
    let _ = std::fs::write(dir.join(format!("{stem}.actual.nbt")), actual);
    format!(
        "len {} vs {}, {differing} differing bytes, first at {first}; expected {} actual {}; \
         dumped to {}",
        expected.len(),
        actual.len(),
        context(expected),
        context(actual),
        dir.display()
    )
}

/// 核心验收：内联执行器、4 线程池、「4 线程池 + `assemble_in_pool`」、以及
/// 「4 线程池 + Director 线程」各跑一遍同样的场景，盘上内容逐字节相同。
/// 交付时刻可以不同（见模块文档），内容不能不同。齐步和分离两种驱动各跑一遍，
/// 两种驱动之间也必须逐字节相同（分离只是交付晚一刻）。Director 线程那档测试里
/// 手动 `lend_director` / `recall_director` 包住每刻之间的等待。
///
/// Core parity: inline executor, a 4-thread pool, the same pool with
/// `assemble_in_pool`, and the same pool with the Director thread all run the
/// same scenario; on-disk bytes must match. Delivery ticks may differ (see
/// module docs), content may not. Both the lockstep and detached drives are
/// covered and must match each other too (detached only delivers one tick
/// later). The Director-thread tier manually wraps each inter-tick wait in
/// `lend_director` / `recall_director`.
#[test]
fn inline_and_pool_produce_identical_worlds() {
    let mut worlds = Vec::new();
    for drive in [IslandDrive::Lockstep, IslandDrive::Detached] {
        for (threads, assemble_in_pool, director_thread) in [
            (0, false, false),
            (4, false, false),
            (4, true, false),
            (4, true, true),
        ] {
            worlds.push((
                (drive, threads, assemble_in_pool, director_thread),
                run_scenario(threads, drive, assemble_in_pool, director_thread),
            ));
        }
    }
    let (_, reference) = &worlds[0];
    assert!(!reference.is_empty(), "场景要写出区块");
    for ((drive, threads, assemble_in_pool, director_thread), world) in &worlds[1..] {
        assert_eq!(
            reference.keys().collect::<Vec<_>>(),
            world.keys().collect::<Vec<_>>(),
            "{drive:?} / {threads} 线程 / assemble_in_pool={assemble_in_pool} / \
             director_thread={director_thread}：盘上的区块集合要和齐步内联相同"
        );
        for (key, bytes) in reference {
            assert!(
                world.get(key) == Some(bytes),
                "{drive:?} / {threads} 线程 / assemble_in_pool={assemble_in_pool} / \
                 director_thread={director_thread}：区块 {key:?} 的字节和齐步内联不同：{}",
                describe_difference(key, bytes, world.get(key).map(Vec::as_slice))
            );
        }
    }
}

/// 回归：请回来的区块走停放表和走盘上字节，最后盘上的内容必须逐字节相同。原场景里
/// 走哪条路取决于卸载和请回之间隔了几刻（池子回执的快慢），曾经因此偶发一次字节差异。
///
/// Regression: a chunk asked back through the parking table and one read back from
/// the disk bytes must end up byte-identical on disk. In the original scenario the
/// path depends on how many ticks pass between the unload and the return (how fast
/// pool replies arrive), which once showed up as a rare byte difference.
#[test]
fn reloading_from_parking_and_from_disk_saves_identical_bytes() {
    for threads in [0, 4] {
        let parked = run_scenario_reloading(
            threads,
            IslandDrive::Lockstep,
            false,
            false,
            Reload::WhileParked,
        );
        let written = run_scenario_reloading(
            threads,
            IslandDrive::Lockstep,
            false,
            false,
            Reload::AfterWritten,
        );
        assert!(!parked.is_empty(), "场景要写出区块");
        assert_eq!(
            parked.keys().collect::<Vec<_>>(),
            written.keys().collect::<Vec<_>>(),
            "{threads} 线程：两条请回路径写出的区块集合要相同"
        );
        for (key, bytes) in &parked {
            assert!(
                written.get(key) == Some(bytes),
                "{threads} 线程：区块 {key:?} 走停放表和走盘上字节写出的内容不同：{}",
                describe_difference(key, bytes, written.get(key).map(Vec::as_slice))
            );
        }
    }
}

/// 测试用带闸生成器：统计生成落在世界线程还是后台线程，并可在闸门关闭时阻塞
/// 后台线程，用来在不依赖墙钟快慢的前提下证明「世界线程不会在 tick 内等生成完成」。
///
/// Gated test generator: counts calls on the world thread vs. background pool
/// threads, and blocks pool threads while the gate is closed so tests can prove
/// the world thread does not wait for generation without relying on wall-clock timing.
struct GatedGenerator {
    inner: FlatGenerator,
    world_thread: std::thread::ThreadId,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    on_world_thread: Arc<std::sync::atomic::AtomicUsize>,
    off_thread_started: Arc<std::sync::atomic::AtomicUsize>,
    off_thread_finished: Arc<std::sync::atomic::AtomicUsize>,
    gate_timed_out: Arc<std::sync::atomic::AtomicBool>,
}

impl GatedGenerator {
    fn new(world_thread: std::thread::ThreadId, initially_open: bool) -> (Arc<Self>, GateHandle) {
        let gate = Arc::new((
            std::sync::Mutex::new(initially_open),
            std::sync::Condvar::new(),
        ));
        let on_world_thread = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let off_thread_started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let off_thread_finished = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gate_timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let generator = Arc::new(Self {
            inner: FlatGenerator::default(),
            world_thread,
            gate: Arc::clone(&gate),
            on_world_thread: Arc::clone(&on_world_thread),
            off_thread_started: Arc::clone(&off_thread_started),
            off_thread_finished: Arc::clone(&off_thread_finished),
            gate_timed_out: Arc::clone(&gate_timed_out),
        });
        let handle = GateHandle {
            gate,
            on_world_thread,
            off_thread_started,
            off_thread_finished,
            gate_timed_out,
        };
        (generator, handle)
    }
}

struct GateHandle {
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    on_world_thread: Arc<std::sync::atomic::AtomicUsize>,
    off_thread_started: Arc<std::sync::atomic::AtomicUsize>,
    off_thread_finished: Arc<std::sync::atomic::AtomicUsize>,
    gate_timed_out: Arc<std::sync::atomic::AtomicBool>,
}

impl GateHandle {
    fn open(&self) {
        let (lock, cvar) = &*self.gate;
        let mut open = lock.lock().unwrap_or_else(|e| e.into_inner());
        *open = true;
        cvar.notify_all();
    }
}

impl Drop for GateHandle {
    fn drop(&mut self) {
        // 哪怕测试提前 panic 也要开闸，免得计算池线程在析构 join 时卡死。
        // Always open the gate on unwind so pool drop/join never hangs.
        self.open();
    }
}

impl crate::chunk_generator::ChunkGenerator for GatedGenerator {
    fn generate(
        &self,
        stage: mc_bamboo_world::ticket::ChunkStatus,
        pos: ChunkPos,
        center: Option<Box<crate::region::RegionColumn>>,
        center_snapshot: crate::chunk_generator::CenterSnapshot,
        neighbors: crate::chunk_generator::NeighborView<'_>,
        generation_time: crate::worldgen_finalize::GenerationTime,
    ) -> crate::worldgen_features::GenerateOutput {
        use std::sync::atomic::Ordering;
        if std::thread::current().id() == self.world_thread {
            self.on_world_thread.fetch_add(1, Ordering::SeqCst);
            // 不卡死世界线程，立刻返回让断言直接报出在世界线程上跑了。
            // Never deadlock the world thread; return so assertions fail immediately.
            return self.inner.generate(
                stage,
                pos,
                center,
                center_snapshot,
                neighbors,
                generation_time,
            );
        }
        self.off_thread_started.fetch_add(1, Ordering::SeqCst);
        let (lock, cvar) = &*self.gate;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (_guard, wait) = cvar
            .wait_timeout_while(guard, Duration::from_secs(60), |open| !*open)
            .unwrap_or_else(|e| e.into_inner());
        if wait.timed_out() {
            self.gate_timed_out.store(true, Ordering::SeqCst);
        }
        drop(_guard);
        self.off_thread_finished.fetch_add(1, Ordering::SeqCst);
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

/// 慢生成不阻塞世界线程：内联时生成都在世界线程上同步完成；用池子时生成全在后台线程
/// 上做，而且 `server.tick()` 在后台生成被闸门挡住、尚未完成时就能直接返回。
///
/// A slow generator runs off the world thread: inline finishes every generation
/// synchronously on the world thread during `tick()`; with a pool, generation
/// runs only on worker threads and `tick()` returns while the workers are still
/// blocked behind a closed gate.
#[test]
fn a_slow_generator_runs_off_the_world_thread() {
    use std::sync::atomic::Ordering;

    let positions: Vec<ChunkPos> = (10..15)
        .flat_map(|x| (10..15).map(move |z| ChunkPos::new(x, z)))
        .collect();
    let world_thread = std::thread::current().id();

    // 1. 内联执行器：所有生成同步跑在世界线程上。
    // 1. Inline executor: all generation runs synchronously on the world thread.
    {
        let mut server = Harness::new_loaded_with_threads(2, 0);
        let (generator, handle) = GatedGenerator::new(world_thread, true);
        server.world.master.host.set_generator(generator);
        force(&mut server, &positions, true);
        server.tick();
        assert!(
            handle.on_world_thread.load(Ordering::SeqCst) >= positions.len(),
            "内联执行器应在世界线程这一刻里做完全部生成"
        );
        assert_eq!(
            handle.off_thread_started.load(Ordering::SeqCst),
            0,
            "内联执行器不该切到后台线程"
        );
        settle(&mut server, false);
        for pos in &positions {
            assert!(
                server.world.islands.region.chunks.is_loaded(*pos),
                "内联执行器：区块最终都要交付"
            );
        }
    }

    // 2. 计算池：闸门关着时 `tick()` 照常返回，生成只在后台线程开始并在开闸后完成。
    // 2. Compute pool: `tick()` returns while the gate is closed; generation only
    //    starts on worker threads and completes once the gate opens.
    {
        let mut server = Harness::new_loaded_with_threads(2, 4);
        let (generator, handle) = GatedGenerator::new(world_thread, false);
        server.world.master.host.set_generator(generator);
        force(&mut server, &positions, true);
        server.tick();

        assert_eq!(
            handle.on_world_thread.load(Ordering::SeqCst),
            0,
            "用池子时不该在世界线程上跑生成"
        );
        assert!(
            !handle.gate_timed_out.load(Ordering::SeqCst),
            "世界线程这一刻不该阻塞等待后台生成完成"
        );
        assert_eq!(
            handle.off_thread_finished.load(Ordering::SeqCst),
            0,
            "闸门还没开，后台生成不该已经完成"
        );
        assert!(
            server.world.master.host.compute_in_flight() > 0,
            "生成任务应在池子里在途"
        );

        // 等至少一条池子线程真的进到生成器里，证明后台正在独立跑生成。
        // Wait until at least one worker actually enters `generate` off-thread.
        let deadline = Instant::now() + Duration::from_secs(60);
        while handle.off_thread_started.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < deadline,
                "计算池线程 60 秒内没有开始跑生成任务"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            handle.on_world_thread.load(Ordering::SeqCst),
            0,
            "后台开跑期间世界线程仍未执行任何生成"
        );

        handle.open();
        settle(&mut server, false);
        assert_eq!(handle.on_world_thread.load(Ordering::SeqCst), 0);
        assert!(!handle.gate_timed_out.load(Ordering::SeqCst));
        assert!(
            handle.off_thread_finished.load(Ordering::SeqCst) >= positions.len(),
            "开闸后全部生成都应在后台线程上完成"
        );
        for pos in &positions {
            assert!(
                server.world.islands.region.chunks.is_loaded(*pos),
                "计算池：区块最终都要交付"
            );
        }
    }
}

/// 池子里同时最多放 `线程数 × POOL_JOBS_PER_THREAD` 个任务，其余留在宿主的待办里；
/// 撤票时待办里的任务直接丢掉，不会在池子里排着。
///
/// The pool holds at most `threads * POOL_JOBS_PER_THREAD` jobs while the rest
/// stay in the host backlog; dropping tickets cancels the backlog immediately.
#[test]
fn the_pool_holds_a_bounded_number_of_jobs_and_cancels_the_backlog() {
    use std::sync::atomic::Ordering;

    use crate::director_host::POOL_JOBS_PER_THREAD;

    let threads = 2;
    let cap = threads * POOL_JOBS_PER_THREAD;
    let mut server = Harness::new_loaded_with_threads(2, threads);
    // 用闸门卡住进池子的任务，不靠固定睡眠，确保撤票前任务不会跑完。
    // Block pooled jobs behind a gate instead of a fixed sleep so nothing races
    // ticket cancellation.
    let (generator, handle) = GatedGenerator::new(std::thread::current().id(), false);
    server.world.master.host.set_generator(generator);
    let positions: Vec<ChunkPos> = (40..46)
        .flat_map(|x| (40..46).map(move |z| ChunkPos::new(x, z)))
        .collect();
    force(&mut server, &positions, true);
    server.tick();
    assert!(
        server.world.master.host.compute_in_pool() <= cap,
        "池子里最多 {cap} 个：{}",
        server.world.master.host.compute_in_pool()
    );
    let queued = server.world.master.host.compute_backlog();
    assert!(queued > 0, "超出上限的任务留在待办里");

    // 撤掉全部票：待办里的任务当场取消，只剩池子里那几个在跑。
    force(&mut server, &positions, false);
    assert_eq!(
        server.world.master.host.compute_backlog(),
        0,
        "撤票后待办清空"
    );
    handle.open();
    settle(&mut server, false);
    assert_eq!(server.world.master.host.compute_in_flight(), 0);
    let ran = handle.off_thread_finished.load(Ordering::SeqCst);
    assert!(
        ran <= cap * 2,
        "撤票后待办里的 {queued} 个生成不该再跑：实际跑了 {ran} 个"
    );
}

/// Director 线程拿着宿主、还有待写盘的改动时关服：`stop_director` 先收回并 join，
/// 之后原样排空计算池 + 全量写盘，盘上字节与内联执行器逐字节相同。
///
/// Shutdown while the Director thread holds the host with pending chunk work:
/// `stop_director` recalls and joins first, then drains the pool and full-saves
/// as before; on-disk bytes match the inline executor.
#[test]
fn director_thread_shutdown_while_lent_saves_every_chunk() {
    let positions: Vec<ChunkPos> = (0..3)
        .flat_map(|cx| (0..3).map(move |cz| ChunkPos::new(cx, cz)))
        .collect();

    let inline_tmp = TempWorld::new("dt-lent-shutdown-inline");
    let mut inline =
        Harness::new_loaded_with_save_threads_and_drive(2, &inline_tmp.0, 0, IslandDrive::Lockstep);
    force(&mut inline, &positions, true);
    settle(&mut inline, false);
    for (i, pos) in positions.iter().enumerate() {
        if i % 2 == 0 {
            edit(
                &mut inline,
                BlockPos::new(pos.x * 16 + 3, -60, pos.z * 16 + 5),
                blocks::DIAMOND_BLOCK,
            );
        }
    }
    inline.shut_down();
    let reference = disk_contents(&inline_tmp.0);

    let dir_tmp = TempWorld::new("dt-lent-shutdown-director");
    let mut server = Harness::new_loaded_with_save_threads_drive_and_director(
        2,
        &dir_tmp.0,
        4,
        IslandDrive::Lockstep,
    );
    force(&mut server, &positions, true);
    settle(&mut server, true);
    for (i, pos) in positions.iter().enumerate() {
        if i % 2 == 0 {
            edit(
                &mut server,
                BlockPos::new(pos.x * 16 + 3, -60, pos.z * 16 + 5),
                blocks::DIAMOND_BLOCK,
            );
        }
    }
    // 借出宿主：Director 线程拿着它。正常路径在 W1/W2 窗口收回之后才进 tick，
    // 这里直接走关服，覆盖 stop_director 从借出态收回、join 的收尾路径。
    // Lend: the Director thread holds the host. The normal path recalls before
    // tick; shutting down directly covers stop_director recalling from the
    // lent state and joining.
    server.world.lend_director();
    std::thread::sleep(Duration::from_millis(10));
    assert!(
        server.world.shut_down().is_break(),
        "shutdown ends the world loop"
    );
    assert_eq!(
        reference,
        disk_contents(&dir_tmp.0),
        "on-disk bytes match the inline executor"
    );
}

/// Director 线程 panic（测试注入）→ 世界线程在刻开头和 `compute_failed` 同一处
/// 按 R12 走关服，不挂死。
///
/// A Director-thread panic (test injection) makes the world thread shut down
/// via R12 at tick start (the same place as `compute_failed`), without hanging.
#[test]
fn a_director_thread_panic_shuts_the_world_down() {
    let tmp = TempWorld::new("dt-panic");
    let mut server = Harness::new_loaded_with_save_threads_drive_and_director(
        2,
        &tmp.0,
        4,
        IslandDrive::Lockstep,
    );
    // 在真宿主上注入 panic；借出后 Director 线程的 async_pump 会 panic。
    // Inject the panic on the real host; after lending, the Director thread's
    // async_pump panics.
    server.world.master.host.set_director_panic_inject();
    server.world.lend_director();
    // 等失败标志，不抢在 Director 线程跑到 async_pump 之前置收回标志。
    // Wait for the failed flag; do not set recall before the Director thread
    // reaches async_pump.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server.world.director_failed() {
        assert!(
            Instant::now() < deadline,
            "the Director thread did not panic in time"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    // 宿主已放回交接槽；收回后世界线程在刻开头发现失败并关服。
    // The host is back in the slot; recall, then the world thread finds the
    // failure at tick start and shuts down.
    server.world.recall_director();
    assert!(
        server.world.tick().is_break(),
        "a Director-thread panic must end the world loop"
    );
}

/// panic 发生在刻内的等岛窗口（W2）后，这一刻收尾、`World::run` 在刻间（W1）
/// 又借出一次：失败检查在下一刻开头，若 `lend` 不看失败标志，真宿主会进
/// `Offered` 却没有线程来取，`recall` 在 `Condvar` 上等不到 `Returned` 永久卡死。
/// 修复后线程已退出时 `lend` 不借、`recall` 直接取回，宿主还是真的、关服照常。
///
/// After a panic in the in-tick island-wait window (W2), the world thread
/// lends again between ticks (W1) before the next tick checks `failed()`. If
/// `lend` ignored the dead thread, the real host would sit in `Offered` with
/// no taker and `recall` would wait forever on the `Condvar`. Fixed: a failed
/// / finished thread is not lent to, and `recall` takes an offered host back
/// directly; the real host stays in place and shutdown still works.
#[test]
fn a_second_lend_after_a_director_panic_returns_the_real_host() {
    let tmp = TempWorld::new("dt-panic-relend");
    let mut server = Harness::new_loaded_with_save_threads_drive_and_director(
        2,
        &tmp.0,
        4,
        IslandDrive::Lockstep,
    );
    // W2 式：借出 → 注入的 panic → 收回（这次能收回，宿主已归还）。
    // W2: lend -> injected panic -> recall (works; the thread returned the host).
    server.world.master.host.set_director_panic_inject();
    server.world.lend_director();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server.world.director_failed() {
        assert!(
            Instant::now() < deadline,
            "the Director thread did not panic in time"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    server.world.recall_director();
    assert!(
        !server.world.master.host.is_placeholder(),
        "the W2 recall must hand back the real host"
    );

    // W1 式刻间再借：线程已经退出。修复前这一步把真宿主换走放进 Offered，
    // 随后的 recall 会在 Condvar 上永久卡死；修复后 lend 不借、recall 是空操作。
    // W1 relend: the thread has already exited. Before the fix this swapped
    // the real host away into Offered and the recall hung forever on the
    // Condvar; after the fix lend does nothing and recall is a no-op.
    server.world.lend_director();
    assert!(
        !server.world.master.host.is_placeholder(),
        "a dead Director thread must not be lent the host (recall would deadlock)"
    );
    server.world.recall_director();
    assert!(
        !server.world.master.host.is_placeholder(),
        "the real host is still in place after the second lend/recall"
    );
    assert!(
        server.world.tick().is_break(),
        "the world still shuts down via R12 after the panic"
    );
}

/// 多岛 + 混合驱动 + 计算池：同一场景开 / 关 `director_thread`，收尾后
/// 全部不变量成立、盘上每个区块的内容逐字节相同（交付时刻可以不同，
/// 不比逐刻字节）。参考 `island_hybrid_tests.rs` 的 on-time 对照写法，但用
/// 带存档的盘上字节做最终内容对照：`settle_pair` 是给内联执行器写的，
/// 异步计算池下会提前收工。
///
/// Multi-island + hybrid drive + compute pool: the same scene with the
/// `director_thread` switch off / on. After settling, all invariants hold and
/// every on-disk chunk is byte-identical (delivery ticks may differ; no
/// per-tick byte comparison). Follows the on-time comparison in
/// `island_hybrid_tests.rs`, but compares final on-disk bytes: `settle_pair`
/// there is written for the inline executor and would finish early with an
/// async compute pool.
#[test]
fn multi_island_hybrid_director_thread_on_off_match_on_disk() {
    // 三片隔得很远的 3×3：强制加载让分区器拆成多个岛、走混合驱动。
    // Three far-apart 3x3 clusters: forced tickets split them into several
    // islands and exercise the hybrid drive.
    let positions: Vec<ChunkPos> = [-30, 0, 30]
        .into_iter()
        .flat_map(|base| {
            (-1..=1).flat_map(move |dx| (-1..=1).map(move |dz| ChunkPos::new(base + dx, base + dz)))
        })
        .collect();

    let run = |director_thread: bool, tag: &str| {
        let tmp = TempWorld::new(tag);
        let mut server = Harness::new_islands_hybrid_with_save(2, &tmp.0, 4, 4, director_thread);
        force(&mut server, &positions, true);
        settle_multi(&mut server, director_thread);
        // 把每个岛里已加载的那一格改脏：原样的盒子关服时直接丢，不写盘。
        // Dirty one loaded block in each island: pristine boxes are dropped
        // at shutdown and never written to disk.
        for island in server.world.islands.iter_mut() {
            for &pos in &positions {
                if island.region.chunks.is_loaded(pos) {
                    let block = BlockPos::new(pos.x * 16 + 3, -60, pos.z * 16 + 5);
                    island.region.chunks.set_block(block, blocks::GLOWSTONE);
                    island.region.touch(block);
                }
            }
            island.region.chunks.finish_light_updates();
        }
        settle_multi(&mut server, director_thread);
        // 收尾后的不变量：所有岛落地、池子排空、没有未照做的拆合。
        // Invariants after settling: all islands parked, pool drained, no
        // pending topology ops.
        assert!(
            server.world.islands.all_parked(),
            "所有岛都落地（director_thread={director_thread}）"
        );
        assert_eq!(
            server.world.master.host.compute_in_flight(),
            0,
            "池子已排空（director_thread={director_thread}）"
        );
        assert!(
            !server.world.master.host.has_topology(),
            "拆合都已照做（director_thread={director_thread}）"
        );
        assert!(
            server.world.islands.len() >= 2,
            "分区器把相隔很远的区块拆成了多个岛（director_thread={director_thread}）"
        );
        server.shut_down();
        let bytes = disk_contents(&tmp.0);
        drop(server);
        bytes
    };

    let off = run(false, "mi-hybrid-dt-off");
    let on = run(true, "mi-hybrid-dt-on");
    assert!(!off.is_empty(), "场景要写出区块");
    assert_eq!(
        off.keys().collect::<Vec<_>>(),
        on.keys().collect::<Vec<_>>(),
        "盘上的区块集合相同"
    );
    for (key, bytes) in &off {
        assert!(
            on.get(key) == Some(bytes),
            "区块 {key:?} 的内容和关 Director 线程时逐字节相同"
        );
    }
}

/// 单岛分离驱动 + Director 线程：收回等待要记进**打报告的**剖析器（这种驱动下是家岛
/// 那份），`BAMBOO_PROFILE` 的报告里才有 `director_recall_wait_us` 这一行。
///
/// One island under the detached drive with the Director thread: recall waits
/// must reach the **reporting** profiler (the home island's under this drive),
/// or the `BAMBOO_PROFILE` report has no `director_recall_wait_us` line.
#[test]
fn recall_waits_reach_the_reporting_profiler_under_the_detached_drive() {
    use crate::profiler::{Metric, Series};

    let tmp = TempWorld::new("recall-report");
    let mut server = Harness::new_loaded_with_save_threads_drive_and_director(
        2,
        &tmp.0,
        4,
        IslandDrive::Detached,
    );
    force(
        &mut server,
        &[ChunkPos::new(0, 0), ChunkPos::new(6, 6)],
        true,
    );
    settle(&mut server, true);
    let recalls = server
        .world
        .profiler()
        .histogram(Series::Metric(Metric::DirectorRecallWaitUs))
        .count();
    assert!(
        recalls > 0,
        "the reporting profiler saw no recall wait although the host was lent every tick"
    );
    server.shut_down();
}
