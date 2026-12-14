//! 单进程反复开关世界，独立测试进程避免混入其他测试的分配。
//! Reopen worlds in an isolated test process so no other test allocates during the measurement.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::{
        Arc,
        atomic::{AtomicIsize, Ordering::Relaxed},
    },
};

use mc_bamboo_game::{
    World, WorldConfig, WorldGenConfig, inbound_channel, world_options::LevelType,
    worldgen_structures,
};
use mc_bamboo_worldgen::Worldgen;

struct LiveBytes;
static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: 分配和释放用同一布局转给系统，统计只改一个不分配的计数器。
// SAFETY: Forward matching layouts to the system allocator. Accounting never allocates.
unsafe impl GlobalAlloc for LiveBytes {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: LiveBytes = LiveBytes;

fn open(config: &WorldGenConfig) -> World {
    let (_, receiver) = inbound_channel();
    World::new(
        WorldConfig {
            world_gen: config.clone(),
            view_distance: 2,
            chunk_worker_threads: 1,
            entity_threads: 1,
            island_threads: 1,
            ..WorldConfig::default()
        },
        receiver,
    )
}

fn cycle(seed: i64) {
    let config = WorldGenConfig {
        seed,
        level_type: LevelType::Normal,
        ..Default::default()
    };
    let world = open(&config);
    worldgen_structures::warm_up(&config).unwrap();
    assert!(!worldgen_structures::structure_names(&config).is_empty());
    worldgen_structures::reset_generator_biome_state(&config).unwrap();
    let loaded = Worldgen::shared()
        .unwrap()
        .shared_generator("minecraft:overworld", seed)
        .unwrap();
    let weak = Arc::downgrade(&loaded);
    drop(loaded);
    assert_ne!(weak.strong_count(), 0);
    drop(world);
    assert_eq!(weak.strong_count(), 0);
    assert!(worldgen_structures::structure_starts_if_ready(&config, 0, 0).is_none());
}

#[test]
fn lifetime_worlds_release_seeded_entries_and_live_bytes() {
    // 先装进程常驻表。各世界用自己的线程，退出时也回收通用的临时缓冲。
    // Warm process tables once. Each world has a fresh thread with its own temporary buffers.
    let run = |seed| {
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || cycle(seed))
            .unwrap()
            .join()
            .unwrap()
    };
    run(4101);
    let baseline = LIVE.load(Relaxed);
    let mut after = [0; 3];
    for (slot, seed) in after.iter_mut().zip([4102, 4103, 4104]) {
        run(seed);
        *slot = LIVE.load(Relaxed);
    }
    eprintln!("baseline {baseline}, closed {after:?}");
    assert_eq!(after, [baseline; 3]);
}
