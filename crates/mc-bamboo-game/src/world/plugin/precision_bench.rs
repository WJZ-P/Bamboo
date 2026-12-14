//! 四岛实体回退的固定负载。整刻计时不含读取计数器和清空测试客户端。
//! Fixed four-island workload. Tick timing excludes sampling and draining test clients.
use super::super::{
    WorldConfig,
    entity_phase_bench::{process_counters, quantile_ms},
    tests::Harness,
};
use bamboo_plugin::{Event, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::Vec3;
use std::time::Instant;

struct Hurt;
impl Plugin for Hurt {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_HURT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, _: &mut Event<'_>, _: u64) -> Result<(), Status> {
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Hurt, static_when = test);

const ISLANDS: usize = 4;
const MOBS: usize = 256;

fn sample(mode: &str, warm: usize, ticks: usize) {
    let island_threads = crate::island::recommended_island_threads();
    let entity_threads = crate::world::recommended_entity_threads();
    assert!(island_threads > 0 && entity_threads > 1);
    let config = WorldConfig {
        view_distance: 4,
        islands: true,
        island_threads,
        entity_threads,
        enforce_secure_profile: false,
        max_entity_collisions: 8,
        mob_throttle_distance: 32,
        mob_sleep_distance: 64,
        mob_pathfinding_phase: true,
        mob_pathfinding_fail_cooldown: true,
        ..Default::default()
    };
    let mut h = Harness::from_config(config, true);
    assert!(
        h.world.plugins.is_none(),
        "run without an externally installed plugin"
    );
    match mode {
        "hurt" => super::install_fixture(&mut h, bamboo_plugin_v1),
        "noop" => h
            .world
            .install_plugins(mc_bamboo_plugin::parallel_noop(), false),
        "none" => {}
        _ => unreachable!(),
    }
    let clients: Vec<_> = (0..ISLANDS)
        .map(|i| {
            let c = h.join_and_settle(&format!("Bench{i}"));
            if i != 0 {
                h.move_to(&c, 8.5 + 512. * i as f64, 8.5);
                h.receive_all_chunks(&c);
            }
            c
        })
        .collect();
    for _ in 0..20 {
        h.tick();
    }
    let ids: std::collections::BTreeSet<_> = clients
        .iter()
        .map(|c| h.world.islands.island_of_player(c.id).unwrap())
        .collect();
    assert_eq!(ids.len(), ISLANDS);
    let mut groups = Vec::new();
    for (i, c) in clients.iter().enumerate() {
        let r = h.player_region(c);
        assert_eq!(r.hook_mask & (1 << abi::ENTITY_HURT) != 0, mode == "hurt");
        if mode == "hurt" {
            assert_eq!(r.hook_mask, 1 << abi::ENTITY_HURT);
        }
        r.entities.set_entity_seeds(1234 + i as i64);
        let pos = r.players[&c.id].position();
        let cows: Vec<_> = (0..MOBS)
            .map(|j| {
                let x = 2. * (j % 16) as f64 - 15.;
                let z = 2. * (j / 16) as f64 - 15.;
                r.entities.spawn(Entity::cow(pos.add(Vec3::new(x, 0., z))))
            })
            .collect();
        groups.push(cows);
    }
    for _ in 0..warm {
        h.tick_without_waiting_for_io();
        for c in &clients {
            c.discard_frames();
        }
    }
    let age = |h: &mut Harness| -> i64 {
        clients
            .iter()
            .zip(&groups)
            .map(|(c, group)| {
                let r = h.player_region(c);
                group
                    .iter()
                    .map(|&uid| i64::from(r.entities.get(uid).unwrap().tick_count))
                    .sum::<i64>()
            })
            .sum()
    };
    let hurt_calls = |h: &Harness| {
        h.world
            .plugins
            .as_ref()
            .map_or(0, |s| s.hooks.plugins()[0].timing().1)
    };
    let before_calls = hurt_calls(&h);
    let before = age(&mut h);
    let mut whole = Vec::with_capacity(ticks);
    let mut phase = Vec::with_capacity(ticks);
    let mut instructions = 0u64;
    for _ in 0..ticks {
        let prior = process_counters();
        let start = Instant::now();
        h.tick_without_waiting_for_io();
        let end = Instant::now();
        if let Some(((a, _), (b, _))) = prior.zip(process_counters()) {
            instructions += b - a;
        }
        whole.push((end - start).as_nanos() as u64);
        // 多个岛的实体阶段会重叠，按区间并集计算墙钟。
        // Take the union of island windows so overlapping work counts once.
        let mut windows = ids
            .iter()
            .map(|&id| {
                let island = h.world.islands.get(id).unwrap();
                assert_eq!(island.entity_threads, entity_threads);
                let (a, b, precise) = island.region.profiler.entity_window.unwrap();
                assert!(a >= start && b <= end);
                assert_eq!(precise, mode == "hurt");
                (a, b)
            })
            .collect::<Vec<_>>();
        windows.sort_unstable();
        let mut last = start;
        let mut nanos = 0;
        for (a, b) in windows {
            nanos += b.saturating_duration_since(last.max(a)).as_nanos() as u64;
            last = last.max(b);
        }
        phase.push(nanos);
        for c in &clients {
            c.discard_frames();
        }
    }
    if mode == "hurt" {
        assert_eq!(hurt_calls(&h), before_calls);
    }
    let updates = age(&mut h) - before;
    assert_eq!(updates, (ticks * ISLANDS * MOBS) as i64);
    whole.sort_unstable();
    phase.sort_unstable();
    println!(
        "mode={mode} islands={ISLANDS} mobs_per_island={MOBS} island_threads={island_threads} entity_threads={entity_threads} warm={warm} ticks={ticks} entity_ticks={updates} tick_ms={:.4}/{:.4} entity_ms={:.4}/{:.4} instructions={instructions} per_tick={}",
        quantile_ms(&whole, 0.50),
        quantile_ms(&whole, 0.99),
        quantile_ms(&phase, 0.50),
        quantile_ms(&phase, 0.99),
        instructions / ticks as u64
    );
    h.shut_down();
}

#[test]
#[ignore = "固定多岛负载，单独执行 / Run the fixed multi-island workload in isolation"]
fn plugin_precise_fallback() {
    for mode in ["none", "noop", "hurt"] {
        sample(mode, 80, 300);
    }
}
