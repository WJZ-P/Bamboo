//! 掉落物和经验球集中生成、移除时的并行岛实体阶段。
//! Parallel island entity-store load during bursts of item and orb creation and removal.

use std::{collections::BTreeSet, hint::black_box, sync::Barrier, thread, time::Instant};

use mc_bamboo_blocks::{EntityStore, entity::Entity};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::item::ItemStack;

const ISLANDS: usize = 4;
const BATCH: usize = 256;
const TICKS: usize = 1000;

fn main() {
    let mut home = EntityStore::new();
    let mut islands = Vec::new();
    for island in 1..ISLANDS {
        islands.push(home.split_off(&BTreeSet::new(), island as i64).unwrap());
    }
    islands.push(home);
    let start = Barrier::new(ISLANDS);
    let mut samples = thread::scope(|scope| {
        let jobs: Vec<_> = islands
            .into_iter()
            .enumerate()
            .map(|(island, mut store)| {
                let start = &start;
                scope.spawn(move || {
                    let mut ids = Vec::with_capacity(BATCH);
                    let mut samples = Vec::with_capacity(TICKS);
                    start.wait();
                    for tick in 0..TICKS + 50 {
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
    println!(
        "islands={ISLANDS} ticks={TICKS} pairs_per_island_tick={BATCH} p50_us={} p95_us={}",
        samples[samples.len() / 2] / 1000,
        samples[samples.len() * 95 / 100] / 1000
    );
}
