//! 掉落物和经验球集中生成、移除时的并行岛实体阶段。
//! Parallel island entity-store load during bursts of item and orb creation and removal.

use std::{collections::BTreeSet, hint::black_box, sync::Barrier, thread, time::Instant};

use mc_bamboo_blocks::{
    EntityPublic, EntityRow, EntityState, EntityStore, KindPublic, entity::Entity,
};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::item::ItemStack;

const BATCH: usize = 256;

fn main() {
    // 岛数缺省 4；设成 1 可以量不带跨线程争用的单岛开销。
    // Four islands by default; one island measures the cost without cross-thread contention.
    let islands_wanted = std::env::var("CHURN_ISLANDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|&count: &usize| count >= 1)
        .unwrap_or(4);
    // 采样剖析时把刻数调大。 / Raise the tick count when sampling a profile.
    let ticks = std::env::var("CHURN_TICKS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1000_usize);
    let mut home = EntityStore::new();
    let mut islands = Vec::new();
    for island in 1..islands_wanted {
        islands.push(home.split_off(&BTreeSet::new(), island as i64).unwrap());
    }
    islands.push(home);
    let start = Barrier::new(islands_wanted);
    let mut samples = thread::scope(|scope| {
        let jobs: Vec<_> = islands
            .into_iter()
            .enumerate()
            .map(|(island, mut store)| {
                let start = &start;
                scope.spawn(move || {
                    let _bound = mc_bamboo_data::world_data::bind_built_in();
                    let mut ids = Vec::with_capacity(BATCH);
                    let mut samples = Vec::with_capacity(ticks);
                    start.wait();
                    for tick in 0..ticks + 50 {
                        let before = Instant::now();
                        store.begin_tick();
                        for n in 0..BATCH {
                            let at =
                                Vec3::new((island * 1024 + n % 16) as f64, 64.0, (n / 16) as f64);
                            let entity = if n % 2 == 0 {
                                Entity::ground_item(at, ItemStack::new(1, 1))
                            } else {
                                Entity::experience_orb(at, 1)
                            };
                            ids.push(store.spawn(entity));
                        }
                        store.end_tick();
                        black_box(store.take_spawn_snapshots());
                        for uid in ids.drain(..) {
                            store.remove(uid);
                        }
                        if tick >= 50 {
                            samples.push(before.elapsed().as_nanos());
                        }
                    }
                    samples
                })
            })
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    samples.sort_unstable();
    // 行布局：表里每个槽是 `Option<EntityRow>`。 / Row layout; every table slot is an `Option<EntityRow>`.
    println!(
        "row_bytes={} slot_bytes={} public_bytes={} state_bytes={} kind_public_bytes={} entity_bytes={}",
        std::mem::size_of::<EntityRow>(),
        std::mem::size_of::<Option<EntityRow>>(),
        std::mem::size_of::<EntityPublic>(),
        std::mem::size_of::<EntityState>(),
        std::mem::size_of::<KindPublic>(),
        std::mem::size_of::<Entity>()
    );
    println!(
        "islands={islands_wanted} ticks={ticks} pairs_per_island_tick={BATCH} p50_us={} p95_us={}",
        samples[samples.len() / 2] / 1000,
        samples[samples.len() * 95 / 100] / 1000
    );
}
