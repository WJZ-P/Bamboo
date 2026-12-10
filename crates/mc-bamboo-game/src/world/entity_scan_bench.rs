//! 游戏层「整张实体表找几个实体」的固定工作量基准：凋灵血条、末影珍珠票、地图展示框、
//! 横扫攻击、重锤猛击击退、末影龙战水晶查询、视线实体查找、命令选择器（范围与类型）。
//!
//! 手工跑：
//! `cargo test --release -p mc-bamboo-game --lib entity_scan_bench -- --ignored --nocapture --test-threads 1`
//!
//! 环境变量：`BENCH_SCAN_ENTITIES`（背景实体数，缺省 2000）、`BENCH_SCAN_ROUNDS`（每项做几次，
//! 缺省 200）、`BENCH_SCAN_ONLY`（只跑名字里含这一段的项）。
//!
//! Fixed-workload benchmark for the game-layer whole-table entity scans: wither
//! boss bars, ender pearl tickets, framed maps, sweep and mace attacks, dragon
//! fight crystal scans, looking-at raycasts, and entity selectors.

use std::time::Instant;

use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_command::{StringReader, argument::entity::parse_entity};
use mc_bamboo_core::{Aabb, Hand, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientInformation, GameMode},
};

use crate::{
    alloc_count,
    command::{looking_at, select},
    dragon_fight::{FightLevel, region_level::RegionFightLevel},
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
    map::{self, MapItemSavedData},
    player::Player,
    player_attack,
    region::Region,
    wither_boss,
};

const SPREAD: f64 = 128.0;

fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(default)
}

#[derive(Default)]
struct Samples {
    nanos: Vec<u64>,
    allocs: u64,
}

impl Samples {
    fn measure<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let (value, allocs) = alloc_count::allocations(f);
        self.nanos.push(start.elapsed().as_nanos() as u64);
        self.allocs += allocs;
        value
    }

    fn report(mut self, name: &str, entities: usize) {
        if self.nanos.is_empty() {
            println!("GAME-SCAN-BENCH op={name} entities={entities} rounds=0");
            return;
        }
        let rounds = self.nanos.len();
        let mean = self.nanos.iter().sum::<u64>() as f64 / rounds as f64;
        self.nanos.sort_unstable();
        println!(
            "GAME-SCAN-BENCH op={name} entities={entities} rounds={rounds} \
             ns/op mean={mean:.0} p50={} min={} allocs/op={:.1}",
            self.nanos[rounds / 2],
            self.nanos[0],
            self.allocs as f64 / rounds as f64,
        );
    }
}

/// 搭一张含 `count` 头背景生物和 1 名玩家的区域。
fn build_region(count: usize) -> (Global, Region, PlayerId) {
    let global = Global::default();
    let mut region = Region::new(8, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Bench".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, 64.0, 0.5),
    );
    player.permission_level = mc_bamboo_command::permission::GAMEMASTERS;
    player.on_ground = true;
    region.insert_player(player);
    let kinds = [
        MobType::Cow,
        MobType::Zombie,
        MobType::Sheep,
        MobType::Skeleton,
        MobType::Pig,
        MobType::Chicken,
    ];
    let side = (count as f64).sqrt().ceil().max(1.0) as usize;
    let step = 2.0 * SPREAD / side as f64;
    for index in 0..count {
        let (gx, gz) = (index % side, index / side);
        let pos = Vec3::new(
            -SPREAD + (gx as f64 + 0.5) * step,
            64.0,
            -SPREAD + (gz as f64 + 0.5) * step,
        );
        region
            .entities
            .spawn(Entity::by_mob_type(kinds[index % kinds.len()], pos));
    }
    (global, region, id)
}

fn wither_boss_tick(entities: usize, rounds: usize) {
    let (_, mut region, _) = build_region(entities);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| wither_boss::tick(&mut region));
    }
    samples.report("wither_boss_tick", entities);
}

fn ender_pearl_live(entities: usize, rounds: usize) {
    let (_, mut region, _) = build_region(entities);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let out = samples.measure(|| std::mem::take(&mut region.entities.pearl_events));
        let _ = std::hint::black_box(out);
    }
    samples.report("ender_pearl_live", entities);
}

fn map_tick(entities: usize, rounds: usize) {
    let (mut global, mut region, _) = build_region(entities);
    let id = global.maps_mut().next_map_id();
    global.maps_mut().insert(
        id,
        MapItemSavedData::create_for_client(0, false, "minecraft:overworld"),
    );
    global.publish_maps(&mut region);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| {
            let mut port = GlobalPort::Direct(&mut global);
            map::tick(&mut port, &mut region);
        });
    }
    samples.report("map_tick", entities);
}

fn attack_sweep(entities: usize, rounds: usize) {
    let (_, mut region, id) = build_region(entities);
    let slot = region.players[&id].inventory.hand_slot(Hand::Main);
    region.players.get_mut(&id).expect("player").inventory.slots[slot] =
        ItemStack::new(items::DIAMOND_SWORD, 1);
    let target = region
        .entities
        .spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 2.0)));
    let mut samples = Samples::default();
    for _ in 0..rounds {
        {
            let p = region.players.get_mut(&id).expect("player");
            p.attack_strength_ticker = 100;
            p.on_ground = true;
        }
        samples.measure(|| player_attack::on_attack(&mut region, id, target));
        region.entities.with_mut(target, |entity| {
            entity.position = Vec3::new(0.5, 64.0, 2.0);
            entity.delta = Vec3::default();
            if let Some(mob) = entity.kind.mob_mut() {
                mob.health = 10.0;
                mob.hurt_time = 0;
                mob.invulnerable_time = 0;
            }
        });
    }
    samples.report("attack_sweep", entities);
}

fn attack_mace(entities: usize, rounds: usize) {
    let (_, mut region, id) = build_region(entities);
    let slot = region.players[&id].inventory.hand_slot(Hand::Main);
    region.players.get_mut(&id).expect("player").inventory.slots[slot] =
        ItemStack::new(items::MACE, 1);
    let target = region
        .entities
        .spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 2.0)));
    let mut samples = Samples::default();
    for _ in 0..rounds {
        {
            let p = region.players.get_mut(&id).expect("player");
            p.attack_strength_ticker = 100;
            p.on_ground = false;
            p.motion.fall_distance = 5.0;
        }
        samples.measure(|| player_attack::on_attack(&mut region, id, target));
        region.entities.with_mut(target, |entity| {
            entity.position = Vec3::new(0.5, 64.0, 2.0);
            entity.delta = Vec3::default();
            if let Some(mob) = entity.kind.mob_mut() {
                mob.health = 100.0;
                mob.hurt_time = 0;
                mob.invulnerable_time = 0;
            }
        });
    }
    samples.report("attack_mace", entities);
}

fn dragon_crystals(entities: usize, rounds: usize) {
    let (_, mut region, _) = build_region(entities);
    let boxes: Vec<Aabb> = (0..10)
        .map(|i| {
            let x = (i as f64 - 5.0) * 16.0;
            Aabb::new(x - 10.0, 70.0, -10.0, x + 10.0, 110.0, 10.0)
        })
        .collect();
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let total = samples.measure(|| {
            let level = RegionFightLevel::new(&mut region);
            let mut sum = 0;
            for &area in &boxes {
                sum += level.crystals_in(area);
            }
            sum + level.dragons().len() as i32
        });
        std::hint::black_box(total);
    }
    samples.report("dragon_crystals", entities);
}

fn command_looking_at(entities: usize, rounds: usize) {
    let (_, region, id) = build_region(entities);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let hit = samples.measure(|| looking_at::target(&region, id));
        std::hint::black_box(hit);
    }
    samples.report("command_looking_at", entities);
}

fn command_select_box(entities: usize, rounds: usize) {
    let (_, region, id) = build_region(entities);
    let parsed =
        parse_entity(&mut StringReader::new("@e[dx=8,dy=8,dz=8]"), false, false).expect("selector");
    let selector = parsed.as_entity().expect("entity selector");
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let out = samples.measure(|| select::targets(&region, id, 2, selector));
        let _ = std::hint::black_box(out);
    }
    samples.report("command_select_box", entities);
}

fn command_select_type(entities: usize, rounds: usize) {
    let (_, region, id) = build_region(entities);
    let parsed = parse_entity(
        &mut StringReader::new("@e[type=minecraft:wither]"),
        false,
        false,
    )
    .expect("selector");
    let selector = parsed.as_entity().expect("entity selector");
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let out = samples.measure(|| select::targets(&region, id, 2, selector));
        let _ = std::hint::black_box(out);
    }
    samples.report("command_select_type", entities);
}

type Item = fn(usize, usize);

#[test]
#[ignore = "基准，用 release 手动跑"]
fn game_entity_scans() {
    let entities = number_from_env("BENCH_SCAN_ENTITIES", 2000);
    let rounds = number_from_env("BENCH_SCAN_ROUNDS", 200);
    let only = std::env::var("BENCH_SCAN_ONLY").ok();
    let items: [(&str, Item); 9] = [
        ("wither_boss_tick", wither_boss_tick),
        ("ender_pearl_live", ender_pearl_live),
        ("map_tick", map_tick),
        ("attack_sweep", attack_sweep),
        ("attack_mace", attack_mace),
        ("dragon_crystals", dragon_crystals),
        ("command_looking_at", command_looking_at),
        ("command_select_box", command_select_box),
        ("command_select_type", command_select_type),
    ];
    for (name, run) in items {
        if only.as_deref().is_none_or(|only| name.contains(only)) {
            run(entities, rounds);
        }
    }
}
