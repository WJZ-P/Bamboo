//! 8 条工作线程生成 64×64 柱，全部交付后再逐项释放，单位为字节。
//! Generate and retain a 64×64 region on eight workers before measuring releases in bytes.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed},
        mpsc::sync_channel,
    },
    thread,
};

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_game::{
    pipeline_bench::{LoadedColumns, assembled_column},
    world_options::{LevelType, WorldGenConfig},
    worldgen, worldgen_features, worldgen_structures,
};

const WORKERS: usize = 8;
const SIDE: usize = 64;

struct Meter;

static ENABLED: AtomicBool = AtomicBool::new(false);
static RELEASED: AtomicIsize = AtomicIsize::new(0);

fn account(bytes: isize) {
    if ENABLED.load(Relaxed) {
        RELEASED.fetch_add(bytes, Relaxed);
    }
}

// SAFETY: 原样转交分配器。只在生成结束后统计净释放量，计数不分配。
// SAFETY: Forward every request unchanged. Net release accounting after generation never allocates.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            account(-(layout.size() as isize));
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            account(-(layout.size() as isize));
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        account(layout.size() as isize);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let ptr = unsafe { System.realloc(ptr, layout, size) };
        if !ptr.is_null() {
            account(layout.size() as isize - size as isize);
        }
        ptr
    }
}

#[global_allocator]
static ALLOCATOR: Meter = Meter;

fn released(f: impl FnOnce()) -> isize {
    let before = RELEASED.load(Relaxed);
    f();
    RELEASED.load(Relaxed) - before
}

#[cfg(target_os = "macos")]
fn rss(label: &str) {
    // SAFETY: 两个结构按对应的版本和长度传给内核，成功后才读取。
    // SAFETY: The buffers match the requested versions and are read only after successful calls.
    let (peak, resident, footprint) = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, &raw mut usage), 0);
        assert_eq!(
            libc::proc_pid_rusage(
                std::process::id() as libc::c_int,
                libc::RUSAGE_INFO_V4,
                (&raw mut info).cast(),
            ),
            0
        );
        (
            usage.ru_maxrss,
            info.ri_resident_size,
            info.ri_phys_footprint,
        )
    };
    println!("{label} peak={peak} rss={resident} footprint={footprint}");
}

#[cfg(target_os = "linux")]
fn rss(label: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let bytes = |key| {
        let kb = status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap();
        kb.split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            * 1024
    };
    println!("{label} peak={} rss={}", bytes("VmHWM:"), bytes("VmRSS:"));
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn rss(label: &str) {
    println!("{label} peak=NA rss=NA");
}

fn workspaces() -> [isize; 4] {
    [
        released(mc_bamboo_world::light::generate::release_light_workspace),
        released(worldgen_features::release_feature_workspace),
        released(mc_bamboo_worldgen::sampler::release_density_workspace),
        released(mc_bamboo_worldgen::feature::ores::release_ore_workspace),
    ]
}

fn position(i: usize) -> ChunkPos {
    let half = (SIDE / 2) as i32;
    ChunkPos::new((i % SIDE) as i32 - half, (i / SIDE) as i32 - half)
}

fn main() {
    let config = WorldGenConfig {
        seed: 20261116,
        dimension: DimId::Overworld,
        level_type: LevelType::Normal,
        generate_structures: true,
        ..Default::default()
    };
    let mut loaded = LoadedColumns::default();
    rss("start");
    let mut workers = Vec::new();
    for id in 0..WORKERS {
        let config = config.clone();
        let (send, jobs) = sync_channel(0);
        let (reply, receive) = sync_channel(0);
        let handle = thread::Builder::new()
            .name(format!("column-{id}"))
            .stack_size(8 << 20)
            .spawn(move || {
                for pos in jobs {
                    let column = assembled_column(&config, pos).expect("区块生成");
                    reply.send((pos, column)).expect("交付区块");
                }
                workspaces()
            })
            .unwrap();
        workers.push((send, receive, handle));
    }

    // 一轮每个线程一柱，交付顺序和区块分配与调度无关。结束时线程仍活着。
    // One column per worker per round fixes ownership and delivery order. Keep all workers alive.
    for base in (0..SIDE * SIDE).step_by(WORKERS) {
        for (id, (send, _, _)) in workers.iter().enumerate() {
            send.send(position(base + id)).unwrap();
        }
        for (id, (_, receive, _)) in workers.iter().enumerate() {
            let (pos, column) = receive.recv().unwrap();
            assert_eq!(pos, position(base + id));
            loaded.deliver(&config, pos, column);
        }
    }
    assert_eq!(loaded.count(), SIDE * SIDE);
    rss("loaded");
    let terrain = worldgen::terrain_cache_stats();
    let (entries, bytes) = worldgen_features::feature_cache_usage();
    println!(
        "columns={} terrain_entries={} terrain_bytes={} terrain_peak={} feature_entries={entries} feature_bytes={bytes}",
        loaded.count(),
        terrain.entries + terrain.cold_entries,
        terrain.bytes,
        terrain.peak_bytes,
    );

    // 停工后才计数。逐条线程结束，其他线程都在等任务，不会混入另一条线程的释放。
    // Start counting after quiescence. Join one worker at a time while the rest wait for jobs.
    ENABLED.store(true, Relaxed);
    let mut workspace_sum = 0;
    let mut worker_sum = 0;
    for (id, (send, receive, handle)) in workers.into_iter().enumerate() {
        let mut values = [0; 4];
        let total = released(|| {
            drop(send);
            values = handle.join().unwrap();
            drop(receive);
        });
        let [light, features, density, ore] = values;
        let sum = values.iter().sum::<isize>();
        workspace_sum += sum;
        worker_sum += total;
        println!(
            "worker={id} light={light} features={features} density={density} ore={ore} scratch={sum} total={total}"
        );
    }
    println!("scratch={workspace_sum} workers={worker_sum}");
    rss("joined");
    let features = released(worldgen_features::clear_feature_cache);
    let terrain = released(worldgen::clear_terrain_cache);
    let structures = released(worldgen_structures::clear_structure_cache);
    println!("released features_and_views={features} terrain={terrain} structures={structures}");
    rss("cleared");
    assert_eq!(loaded.count(), SIDE * SIDE);
    println!("released columns={}", released(|| drop(loaded)));
    rss("empty");
}

#[test]
fn fixed_batches_cover_the_square_once() {
    assert_eq!(SIDE % WORKERS, 0);
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..SIDE * SIDE {
        let pos = position(i);
        assert!((-32..32).contains(&pos.x) && (-32..32).contains(&pos.z));
        assert!(seen.insert(pos));
    }
    assert_eq!(seen.len(), 4096);
}
