//! 有序受伤裁决的固定工作量。 / Fixed workload for ordered damage decisions.
use super::super::{
    PlayRequest, WorldConfig,
    entity_phase_bench::{process_counters, quantile_ms},
    tests::{Client, Harness},
};
use crate::interaction::damage_study::{self, FORWARDED, MODE, READ_NS};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{
    Entity,
    mob::{DamageKind, MobType},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode},
};
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};

static STATS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
struct Listen;
impl Plugin for Listen {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for k in [abi::ENTITY_HURT, abi::ENTITY_DEATH] {
            reg.event(k, abi::NORMAL, false, 0)?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let (which, uid, id) = match e.data {
            EventData::EntityHurt(s) => (0, s.subject.entity, s.damage_type),
            EventData::EntityDeath(s) => (1, s.subject.entity, s.damage_type),
            _ => unreachable!(),
        };
        STATS[which].fetch_add(1, Relaxed);
        if damage_study::check_order(uid) {
            STATS[which + 2].fetch_add(1, Relaxed);
        }
        if which == 0 {
            let src = [
                DamageKind::Fall,
                DamageKind::Arrow,
                DamageKind::PlayerAttack,
                DamageKind::Explosion,
                DamageKind::PlayerExplosion,
            ];
            let i = src
                .iter()
                .position(|s| mc_bamboo_data::damage_type_id(s.name()) == Some(id))
                .unwrap_or(5);
            STATS[4 + i].fetch_add(1, Relaxed);
            if MODE.load(Relaxed) == 4 {
                assert_eq!(e.set_cancelled(true), Status::OK);
            }
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listen, static_when = test);

fn still(kind: MobType, at: Vec3) -> Entity {
    let mut e = Entity::by_mob_type(kind, at);
    e.with_mob(|_, m| {
        m.no_ai = true;
        m.persistence_required = true;
    });
    e
}

fn setup(h: &mut Harness, client: &Client) {
    let p = h.player(client).position();
    for dx in 3..=21 {
        for dz in -22..=-6 {
            h.set_block(
                BlockPos::containing(p.add(Vec3::new(f64::from(dx), -1., f64::from(dz)))),
                blocks::OBSIDIAN,
            );
        }
    }
    let r = h.player_region(client);
    for i in 0..8 {
        let at = p.add(Vec3::new(12., 0., f64::from(2 * i) - 4.));
        let mut target = still(MobType::IronGolem, at.add(Vec3::new(6., 0., 0.)));
        target.with_mob(|_, m| m.health = 1000.);
        let target = r.entities.spawn(target);
        let mut e = Entity::by_mob_type(MobType::Skeleton, at);
        e.on_ground = true;
        e.with_mob(|_, m| {
            m.target = Some(target);
            m.persistence_required = true;
            m.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::BOW, 1));
        });
        r.entities.spawn(e);
    }
}

fn wave(h: &mut Harness, client: &Client, t: usize) {
    let r = h.player_region(client);
    let p = r.players[&client.id].position();
    // 仅补入刷怪塔落地前的最后一段。 / Start tower victims on the final drop.
    for j in 0..4 {
        let mut e = Entity::by_mob_type(
            MobType::Husk,
            p.add(Vec3::new(7. + (j % 2) as f64, 0.15, 12. + (j / 2) as f64)),
        );
        e.fall_distance = 40.;
        e.delta.y = -1.;
        e.on_ground = false;
        r.entities.spawn(e);
    }
    if t.is_multiple_of(20) {
        let at = p.add(Vec3::new(12., 0., -14.));
        for j in 0..6 {
            let dx = 2. * (j % 3) as f64 - 2.;
            r.entities.spawn(still(
                MobType::Cow,
                at.add(Vec3::new(dx, 0., if j < 3 { 1.5 } else { -1.5 })),
            ));
        }
        let mut e = still(MobType::Creeper, at);
        e.with_mob(|_, m| {
            m.creeper.ignited = true;
            m.creeper.swell = m.creeper.max_swell - 1;
        });
        r.entities.spawn(e);
    }
    if t.is_multiple_of(4) {
        let mut e = still(MobType::Husk, p.add(Vec3::new(0., 0., 2.)));
        e.with_mob(|_, m| m.health = 0.1);
        let entity_id = r.entities.spawn(e);
        r.players
            .get_mut(&client.id)
            .unwrap()
            .attack_strength_ticker = 100;
        h.request(client, PlayRequest::Attack { entity_id });
    }
}

fn sample(scene: &str, mode: u8, warm: usize, ticks: usize) {
    let islands = if scene == "four" { 4 } else { 1 };
    let mix = scene == "combat";
    assert!((1..=4).contains(&mode));
    MODE.store(mode, Relaxed);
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

    if mode != 1 {
        super::install_fixture(&mut h, bamboo_plugin_v1);
    }
    h.world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .set_total_ticks(18000);
    h.world.publish_global();
    let clients: Vec<_> = (0..islands)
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
    assert_eq!(ids.len(), islands);

    for (i, c) in clients.iter().enumerate() {
        let r = h.player_region(c);
        r.entities.set_entity_seeds(1234 + i as i64);
        let player = r.players.get_mut(&c.id).unwrap();
        player.game_mode = GameMode::Creative;
        let p = player.position();
        let width = if islands == 4 { 16 } else { 32 };
        let spacing = if islands == 4 { 2. } else { 1. };
        for j in 0..if mix { 480 } else { 1024 / islands } {
            let (x, z) = if mix {
                (-28. + (j % 24) as f64, -10. + (j / 24) as f64)
            } else {
                (
                    ((j % width) as f64 - (width - 1) as f64 / 2.) * spacing,
                    ((j / width) as f64 - (width - 1) as f64 / 2.) * spacing,
                )
            };
            r.entities.spawn(Entity::cow(p.add(Vec3::new(x, 0., z))));
        }
    }
    if mix {
        setup(&mut h, &clients[0]);
    }
    for tick in 0..warm {
        if mix {
            wave(&mut h, &clients[0], tick);
        }
        h.tick_without_waiting_for_io();
        for c in &clients {
            c.discard_frames();
        }
    }
    READ_NS.store(0, Relaxed);
    FORWARDED.store(0, Relaxed);
    for s in &STATS {
        s.store(0, Relaxed);
    }
    let mut whole = Vec::new();
    let mut phase = Vec::new();
    let mut island_ns = 0_u64;
    let mut instructions = 0_u64;
    for tick in 0..ticks {
        if mix {
            wave(&mut h, &clients[0], tick + warm);
        }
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
                assert_eq!(precise, mode == 2);
                island_ns += (b - a).as_nanos() as u64;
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

    whole.sort_unstable();
    phase.sort_unstable();
    let stats = STATS.each_ref().map(|s| s.load(Relaxed));
    let [
        hurt,
        death,
        local_h,
        local_d,
        fall,
        arrow,
        player,
        explosion,
        pex,
        other,
    ] = stats;
    let read = READ_NS.load(Relaxed);
    let forwarded = FORWARDED.load(Relaxed);
    println!(
        "scene={scene} mode={mode} islands={islands} workers={entity_threads} warm={warm} ticks={ticks} hurt={hurt} death={death} local_h={local_h} local_d={local_d} fall={fall} arrow={arrow} player={player} explosion={} other={other} forwarded={forwarded} tick50={:.4} tick99={:.4} entity50={:.4} entity99={:.4} read_pct={:.2} read_ns={read} sum_ns={island_ns} ins={}",
        explosion + pex,
        quantile_ms(&whole, 0.5),
        quantile_ms(&whole, 0.99),
        quantile_ms(&phase, 0.5),
        quantile_ms(&phase, 0.99),
        100. * read as f64 / island_ns as f64,
        instructions / ticks as u64
    );
    if mix && mode > 1 {
        assert!(fall >= (4 * ticks) as u64 && player > 0 && explosion + pex > 0);
        if ticks >= 100 {
            assert!(arrow > 0);
        }
        if mode == 4 {
            assert_eq!(death, 0);
        } else {
            assert!(death > 0);
        }
        if mode >= 3 {
            assert!(local_h >= (ticks * 4) as u64);
            assert_eq!(local_d, if mode == 4 { 0 } else { (ticks * 4) as u64 });
        }
    } else {
        assert_eq!((hurt, death), (0, 0));
    }
    h.shut_down();
    MODE.store(0, Relaxed);
}

#[test]
#[ignore = "单独测量有序裁决 / Isolated ordered dispatch measurement"]
fn ordered_damage_benchmark() {
    // 1 无插件，2 精确，3 有序，4 有序且全部拒绝。 / Baseline, precise, ordered, then veto all.
    let short = std::env::var_os("QUICK").is_some();
    let (warm, ticks) = if short { (10, 40) } else { (80, 300) };
    let jobs = std::env::var("RUNS").unwrap_or_else(|_| {
        "single1 single2 single3 combat1 combat2 combat3 four1 four2 four3".to_owned()
    });
    for job in jobs.split_ascii_whitespace() {
        let (scene, mode) = job.split_at(job.len() - 1);
        sample(scene, mode.parse().unwrap(), warm, ticks);
    }
}
