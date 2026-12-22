//! 并行驱动每刻固定开销的手工计时（`#[ignore]`，只在 `cfg(test)` 下编译）。
//!
//! 一个岛里放 `BENCH_SIDE²` 个超平坦模板区块、`BENCH_CONTAINERS` 个装满的箱子、
//! `BENCH_MOBS` 头牛，用 [`super::parallel_entity_ticks`]（1 条线程）跑实体阶段，报每刻
//! 毫秒数。实体很少，量到的主要是算阶段开头的准备。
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

/// 铜傀儡找箱子的开销：`BENCH_GOLEMS` 只手里拿着石头的铜傀儡站在 `BENCH_CONTAINERS` 个
/// 装着圆石的箱子中间（都放不进去，傀儡一直在找下一个），另有 `BENCH_FAR` 个箱子在搜索
/// 范围外。`BENCH_THREADS=0` 是精确驱动，其余是并行。报实体阶段每刻毫秒数和单次搜索微秒数。
///
/// The cost of copper golems looking for chests: `BENCH_GOLEMS` golems holding stone among
/// `BENCH_CONTAINERS` chests of cobblestone (none fits, so they keep looking), with
/// `BENCH_FAR` more chests out of range. `BENCH_THREADS=0` is the precise driver. Reports the
/// entity phase per tick and one search.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn copper_golem_chest_search_cost() {
    use mc_bamboo_blocks::entity::{Entity, ctx::BlockView, mob::MobType};
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    let golems = number_from_env("BENCH_GOLEMS", 20) as i32;
    let containers = number_from_env("BENCH_CONTAINERS", 400) as i32;
    let far = number_from_env("BENCH_FAR", 0) as i32;
    let threads = number_from_env("BENCH_THREADS", 1);
    let ticks = number_from_env("BENCH_TICKS", 4000);
    let searches = number_from_env("BENCH_SEARCHES", 2000);
    let mut store = ChunkStore::loaded();
    let template = ChunkColumn::from_template();
    for x in -8..24 {
        for z in -8..8 {
            store.load(ChunkPos::new(x, z), Box::new(template.clone()));
        }
    }
    let mut region = Region::new(2, 20, false);
    region.chunks = store;
    region.tick_levels.disable();
    // 地板抬到 -49，搜索范围跨两层区块段。 / A floor at -49, so a search spans two sections.
    for x in -48..48 {
        for z in -48..48 {
            region
                .chunks
                .set_block(BlockPos::new(x, -49, z), blocks::STONE);
        }
    }
    let cobble = vec![ItemStack::new(items::COBBLESTONE, 64); 27];
    let hall = (0..containers).map(|index| (index % 20 * 3 - 30, index / 20 * 3 - 30));
    let away = (0..far).map(|index| (index % 100 * 2 + 140, index / 100 * 2 - 60));
    for (x, z) in hall.chain(away) {
        let pos = BlockPos::new(x, -48, z);
        region.chunks.set_block(pos, blocks::CHEST);
        let mut entry =
            crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest);
        entry.slots.clone_from(&cobble);
        region.containers.insert(pos, entry);
    }
    region.chunks.finish_light_updates();
    let feet: Vec<_> = (0..golems)
        .map(|index| BlockPos::new(index % 5 * 9 - 20, -48, index / 5 * 9 - 20))
        .collect();
    for at in &feet {
        let position = Vec3::new(f64::from(at.x) + 0.5, -48.0, f64::from(at.z) + 0.5);
        let mut golem = Entity::by_mob_type(MobType::CopperGolem, position);
        golem.with_mob(|_, mob| {
            mob.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::STONE, 16));
        });
        region.entities.spawn(golem);
    }
    let started = Instant::now();
    for _ in 0..ticks {
        region.tick = region.tick.plus(1);
        let _ = super::run_entity_ticks(threads, &mut region, None);
    }
    let phase = started.elapsed().as_nanos() as f64 / ticks.max(1) as f64 / 1e6;
    let mut found = 0;
    let started = Instant::now();
    if threads == 0 {
        let (mut level, now) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, now);
        for index in 0..searches {
            let at = feet[index % feet.len()];
            found += BlockView::chest_positions_in(&world, at, 32, 8).len();
        }
    } else {
        super::with_entity_view(&mut region, |view, _| {
            for index in 0..searches {
                let at = feet[index % feet.len()];
                found += BlockView::chest_positions_in(view, at, 32, 8).len();
            }
        });
    }
    let search = started.elapsed().as_nanos() as f64 / searches.max(1) as f64 / 1e3;
    println!(
        "threads={threads} golems={golems} containers={containers}+{far}: phase {phase:.4} ms/tick, search {search:.3} us, {:.1} found each",
        found as f64 / searches.max(1) as f64
    );
}
