//! 并行驱动每刻固定开销的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 一个岛里放 `BENCH_SIDE²` 个超平坦模板区块、`BENCH_CONTAINERS` 个装满的箱子、
//! `BENCH_MOBS` 头牛，用 [`super::parallel_entity_ticks`]（1 条线程）跑实体阶段，报每刻
//! 毫秒数。实体很少，量到的主要是算阶段开头的准备（漏斗位置、容器快照……）。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib parallel_entity_phase_fixed_cost -- --ignored --nocapture
//! ```
//!
//! Manual timing of the parallel driver's per-tick fixed cost (`#[ignore]`,
//! `cfg(test)` only): `BENCH_SIDE²` superflat template chunks,
//! `BENCH_CONTAINERS` full chests and `BENCH_MOBS` cows in one island, the
//! entity phase run through [`super::parallel_entity_ticks`] on one thread.
//! With few entities this mostly measures the compute phase's set-up.

use std::time::Instant;

use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};

use crate::region::Region;

fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(default)
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn parallel_entity_phase_fixed_cost() {
    let side = number_from_env("BENCH_SIDE", 94) as i32;
    let containers = number_from_env("BENCH_CONTAINERS", 2000);
    let mobs = number_from_env("BENCH_MOBS", 20);
    let rounds = number_from_env("BENCH_ROUNDS", 5);
    let ticks = number_from_env("BENCH_TICKS", 100);
    let mut store = ChunkStore::loaded();
    let template = ChunkColumn::from_template();
    for x in 0..side {
        for z in 0..side {
            store.load(
                ChunkPos::new(x - side / 2, z - side / 2),
                Box::new(template.clone()),
            );
        }
    }
    let mut region = Region::new(2, 20, false);
    region.chunks = store;
    region.chunks.finish_light_updates();
    region.tick_levels.disable();
    let full = vec![mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STONE, 64); 27];
    for index in 0..containers as i32 {
        let pos = BlockPos::new(index % 400 - 200, -59, index / 400 * 2);
        let mut entry =
            crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest);
        entry.slots.clone_from(&full);
        region.containers.insert(pos, entry);
    }
    for index in 0..mobs {
        region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
                index as f64 * 3.0,
                -60.0,
                0.5,
            )));
    }
    let mut samples = Vec::new();
    for _ in 0..rounds {
        let started = Instant::now();
        for _ in 0..ticks {
            region.tick = region.tick.plus(1);
            let _ = super::parallel_entity_ticks(1, &mut region, None);
        }
        samples.push(started.elapsed().as_nanos() as f64 / ticks as f64 / 1e6);
    }
    let mut sorted = samples.clone();
    sorted.sort_by(f64::total_cmp);
    println!(
        "chunks={} containers={containers} mobs={mobs}: ms/tick {samples:?}, median {:.3}",
        region.chunks.loaded_positions().len(),
        sorted[sorted.len() / 2]
    );
}
