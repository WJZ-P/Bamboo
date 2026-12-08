//! 「整张实体表找几个实体」那几处的固定工作量基准：潮涌核心挑目标、画和展示框放置时的
//! 共存检查、拴绳结 / 拴绳的几处查询。每一项在同一张背景实体表上反复做同一件事，量每次的
//! 墙钟和分配次数；改动前后的二进制交替跑同一个用例。
//!
//! 手工跑：
//! `cargo test --release -p mc-bamboo-blocks --lib scan_bench -- --ignored --nocapture --test-threads 1`
//!
//! 环境变量：`BENCH_SCAN_ENTITIES`（背景实体数，缺省 2000）、`BENCH_SCAN_ROUNDS`（每项做几次，
//! 缺省 200）、`BENCH_SCAN_ONLY`（只跑名字里含这一段的项）。整个进程的指令数用
//! `/usr/bin/time -l` 套测试程序量，`BENCH_SCAN_ROUNDS=0` 只搭场景，用来扣掉搭场景的部分。
//!
//! Fixed-workload benchmark for the places that look for a few entities in the
//! whole entity table: the conduit's target pick, the coexistence check when placing
//! paintings and item frames, and the leash knot / lead lookups. Each item repeats one
//! operation over the same background table and reports wall time and allocations per
//! operation. Run the before and after binaries alternately on the same item.

use std::time::Instant;

use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::item::ItemStack;

use super::{
    Entity, EntityKind, EntityUid, hanging, leash_knot,
    mob::{MobType, interact::MobInteractRequest, leash},
};
use crate::{
    BlockTicks, World, alloc_count, behaviour::misc::conduit_entity::ConduitBlockEntity,
    state::BlockState, testing::TestLevel,
};

/// 背景实体铺的范围：`-SPREAD..SPREAD`，两个方向都是。
const SPREAD: f64 = 128.0;
/// 拿拴绳的假玩家。
const PLAYER: EntityUid = 900_000;
const PLAYER_UUID: [u8; 16] = [7; 16];

fn number_from_env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(default)
}

/// 在 `-SPREAD..SPREAD` 的方块里按网格摆 `count` 头背景生物，几种轮流。
///
/// Lay `count` background mobs on a grid over `-SPREAD..SPREAD`, cycling a few kinds.
fn background(world: &mut World, count: usize) {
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
        let position = Vec3::new(
            -SPREAD + (gx as f64 + 0.5) * step,
            64.0,
            -SPREAD + (gz as f64 + 0.5) * step,
        );
        world.spawn_entity(Entity::by_mob_type(kinds[index % kinds.len()], position));
    }
}

/// 一项的结果：每次的墙钟（纳秒）和分配次数。
#[derive(Default)]
struct Samples {
    nanos: Vec<u64>,
    allocs: u64,
}

impl Samples {
    /// 量一次 `f`。
    fn measure<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let (value, allocs) = alloc_count::allocations(f);
        self.nanos.push(start.elapsed().as_nanos() as u64);
        self.allocs += allocs;
        value
    }

    fn report(mut self, name: &str, entities: usize) {
        if self.nanos.is_empty() {
            println!("SCAN-BENCH op={name} entities={entities} rounds=0");
            return;
        }
        let rounds = self.nanos.len();
        let mean = self.nanos.iter().sum::<u64>() as f64 / rounds as f64;
        self.nanos.sort_unstable();
        println!(
            "SCAN-BENCH op={name} entities={entities} rounds={rounds} \
             ns/op mean={mean:.0} p50={} min={} allocs/op={:.1}",
            self.nanos[rounds / 2],
            self.nanos[0],
            self.allocs as f64 / rounds as f64,
        );
    }
}

/// 潮涌核心周围 5×5×5 的水、42 格海晶灯框架和核心本身。
fn conduit_scene(level: &mut TestLevel, pos: BlockPos) {
    for i in -2..=2 {
        for j in -2..=2 {
            for k in -2..=2 {
                level.set(pos.offset(i, j, k), BlockState::WATER);
            }
        }
    }
    level.set(pos, BlockState(blocks::CONDUIT));
    for (i, j, k) in crate::behaviour::misc::conduit_entity::frame_offsets() {
        level.set(pos.offset(i, j, k), BlockState(blocks::SEA_LANTERN));
    }
}

/// 潮涌核心每刻跑一次，周围没有能打的目标：每 40 刻重扫一次，量每刻的平均。
///
/// The conduit runs every tick with nothing to hunt nearby, so it rescans every
/// 40 ticks; report the per-tick average.
fn conduit_ticks(entities: usize, rounds: usize) {
    let pos = BlockPos::new(3, 64, 5);
    let mut level = TestLevel::new();
    conduit_scene(&mut level, pos);
    let mut ticks = BlockTicks::new();
    background(&mut World::new(&mut level, &mut ticks), entities);
    let mut conduit = ConduitBlockEntity::new(pos);
    let mut samples = Samples::default();
    for tick in 0..rounds * 40 {
        ticks.set_time(tick as i64);
        let mut world = World::new(&mut level, &mut ticks);
        samples.measure(|| conduit.server_tick(&mut world));
        let _ = world.drain_effects();
    }
    assert!(conduit.is_hunting());
    samples.report("conduit_ticks", entities);
}

/// 只量潮涌核心的重扫刻：范围里有三只泡在水里的僵尸，每次先清掉目标，逼它重新挑。
///
/// Only the conduit's refresh ticks: three zombies soak in range, and the target is
/// cleared before every round so it picks again.
fn conduit_refresh(entities: usize, rounds: usize) {
    let pos = BlockPos::new(3, 64, 5);
    let mut level = TestLevel::new();
    conduit_scene(&mut level, pos);
    let mut ticks = BlockTicks::new();
    let zombies: Vec<EntityUid> = {
        let mut world = World::new(&mut level, &mut ticks);
        background(&mut world, entities);
        [(1.5, -2.5), (17.5, 9.5), (-3.5, 18.5)]
            .into_iter()
            .map(|(dx, dz)| {
                let mut zombie = Entity::zombie(Vec3::new(f64::from(pos.x) + dx, 64.0, dz));
                zombie.in_water = true;
                world.spawn_entity(zombie)
            })
            .collect()
    };
    let mut conduit = ConduitBlockEntity::new(pos);
    let mut samples = Samples::default();
    for round in 0..rounds {
        ticks.set_time(round as i64 * 40);
        let mut world = World::new(&mut level, &mut ticks);
        conduit.set_target(None);
        for &uid in &zombies {
            world.with_entity_mut(uid, &mut |zombie| {
                if let Some(mob) = zombie.kind.mob_mut() {
                    mob.health = 20.0;
                }
            });
        }
        samples.measure(|| conduit.server_tick(&mut world));
        assert!(conduit.target().is_some());
        let _ = world.drain_effects();
    }
    samples.report("conduit_refresh", entities);
}

fn wall(level: &mut TestLevel, x0: i32, x1: i32, y0: i32, y1: i32, z: i32) {
    for y in y0..=y1 {
        for x in x0..=x1 {
            level.set(BlockPos::new(x, y, z), BlockState(blocks::STONE));
        }
    }
}

/// 在一面大墙上放画：每种能放的变体都做一次共存检查。
///
/// Place a painting on a large wall: one coexistence check per placeable variant.
fn painting_place(entities: usize, rounds: usize) {
    let mut level = TestLevel::new();
    wall(&mut level, -8, 8, 60, 76, 0);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let placed = samples.measure(|| {
            hanging::create_painting(&mut world, BlockPos::new(0, 66, 1), Direction::South)
        });
        assert!(placed.is_some());
    }
    samples.report("painting_place", entities);
}

/// 展示框放置前的 `survives()`。
fn item_frame_survives(entities: usize, rounds: usize) {
    let mut level = TestLevel::new();
    wall(&mut level, -2, 2, 62, 66, 0);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let frame = world.prepare_entity(Entity::item_frame(
        BlockPos::new(0, 64, 1),
        Direction::South,
        false,
    ));
    let EntityKind::ItemFrame(data) = &frame.kind else {
        unreachable!("刚造的展示框");
    };
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let alive = samples.measure(|| hanging::item_frame_survives(&world, &frame, data));
        assert!(alive);
    }
    samples.report("item_frame_survives", entities);
}

/// 一头拴在 `holder` 上的牛。
fn leashed_cow(
    world: &mut World,
    holder: EntityUid,
    attachment: leash::LeashDelayed,
    position: Vec3,
) -> EntityUid {
    let uid = world.spawn_entity(Entity::by_mob_type(MobType::Cow, position));
    relead(world, uid, holder, attachment);
    uid
}

fn relead(world: &mut World, uid: EntityUid, holder: EntityUid, attachment: leash::LeashDelayed) {
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_leashable(|_, mob| {
            leash::set_leashed_to(mob, holder, attachment.clone());
        });
    });
}

/// 拴绳场景：一根栅栏、站在旁边的玩家、三头牛。
struct LeashScene {
    level: TestLevel,
    ticks: BlockTicks,
    fence: BlockPos,
    cows: Vec<EntityUid>,
}

impl LeashScene {
    fn new(entities: usize) -> Self {
        let fence = BlockPos::new(-5, 64, 9);
        let mut level = TestLevel::new();
        level.set(fence, BlockState(blocks::OAK_FENCE));
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                PLAYER,
                Vec3::new(-3.5, 64.0, 9.5),
            ));
        let mut ticks = BlockTicks::new();
        let cows = {
            let mut world = World::new(&mut level, &mut ticks);
            background(&mut world, entities);
            (0..3)
                .map(|i| {
                    leashed_cow(
                        &mut world,
                        PLAYER,
                        leash::LeashDelayed::Entity(PLAYER_UUID),
                        Vec3::new(-7.5 + f64::from(i), 64.0, 11.5),
                    )
                })
                .collect()
        };
        Self {
            level,
            ticks,
            fence,
            cows,
        }
    }

    fn world(&mut self) -> World<'_> {
        World::new(&mut self.level, &mut self.ticks)
    }
}

/// `LeashFenceKnotEntity.getKnot`：栅栏上已经有结。
fn knot_get(entities: usize, rounds: usize) {
    let mut scene = LeashScene::new(entities);
    let fence = scene.fence;
    let mut world = scene.world();
    let knot = leash_knot::create(&mut world, fence);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let found = samples.measure(|| leash_knot::get(&world, fence));
        assert_eq!(found, Some(knot));
    }
    samples.report("knot_get", entities);
}

/// `LeadItem.bindPlayerMobs`：玩家牵着的三头牛拴到栅栏上（新建结）。每次之后把牛还给
/// 玩家、拆掉结，这部分不计时。
///
/// `LeadItem.bindPlayerMobs`: tie the player's three cows to the fence (a new knot).
/// The cows go back to the player and the knot is removed after each round, untimed.
fn lead_bind(entities: usize, rounds: usize) {
    let mut scene = LeashScene::new(entities);
    let (fence, cows) = (scene.fence, scene.cows.clone());
    let mut world = scene.world();
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let result = samples.measure(|| leash_knot::bind_player_mobs(&mut world, PLAYER, fence));
        assert!(result.consumes_action());
        let knot = leash_knot::get(&world, fence).expect("刚拴上的结");
        for &cow in &cows {
            relead(
                &mut world,
                cow,
                PLAYER,
                leash::LeashDelayed::Entity(PLAYER_UUID),
            );
        }
        world.remove_entity(knot);
    }
    samples.report("lead_bind", entities);
}

/// `LeashFenceKnotEntity.interact`（空手、不潜行）：结上的三头牛转回玩家，结随后消失。
/// 每次之后重建结、把牛拴回去，不计时。
///
/// `LeashFenceKnotEntity.interact` (empty hand, not sneaking): the knot's three cows go
/// back to the player and the knot vanishes. Rebuilt after each round, untimed.
fn knot_interact(entities: usize, rounds: usize) {
    let mut scene = LeashScene::new(entities);
    let (fence, cows) = (scene.fence, scene.cows.clone());
    let mut world = scene.world();
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let knot = leash_knot::create(&mut world, fence);
        for &cow in &cows {
            relead(&mut world, cow, knot, leash::LeashDelayed::Knot(fence));
        }
        let result = samples.measure(|| {
            world.interact_knot(
                knot,
                PLAYER,
                PLAYER_UUID,
                &ItemStack::empty(),
                Hand::Main,
                false,
            )
        });
        assert!(result.consumes_action());
        assert!(world.entity(knot).is_none(), "牛都解走后结消失");
    }
    samples.report("knot_interact", entities);
}

/// `notifyLeasheeRemoved`：结上还拴着牛，结留下。
fn knot_notify(entities: usize, rounds: usize) {
    let mut scene = LeashScene::new(entities);
    let (fence, cows) = (scene.fence, scene.cows.clone());
    let mut world = scene.world();
    let knot = leash_knot::create(&mut world, fence);
    for &cow in &cows {
        relead(&mut world, cow, knot, leash::LeashDelayed::Knot(fence));
    }
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| leash_knot::notify_leashee_removed(&mut world, knot));
        assert!(world.entity(knot).is_some());
    }
    samples.report("knot_notify", entities);
}

/// `Entity.interact` 的潜行分支：玩家牵着的三头牛转拴到被点的那头牛身上。每次之后
/// 还给玩家，不计时。
///
/// The sneaking branch of `Entity.interact`: the player's three cows move onto the
/// clicked cow. They go back to the player after each round, untimed.
fn mob_lead_transfer(entities: usize, rounds: usize) {
    let mut scene = LeashScene::new(entities);
    let cows = scene.cows.clone();
    let mut world = scene.world();
    let target = world.spawn_entity(Entity::by_mob_type(
        MobType::Cow,
        Vec3::new(-4.5, 64.0, 12.5),
    ));
    let request = MobInteractRequest {
        player_uid: PLAYER,
        player_uuid: PLAYER_UUID,
        hand: Hand::Main,
        held: ItemStack::empty(),
        other_item: mc_bamboo_data::items::AIR,
        creative: false,
        position: Vec3::new(-3.5, 64.0, 9.5),
        player_height: 1.8,
        sneaking: true,
        difficulty: 2,
        hit_pos: None,
        spectator: false,
    };
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let outcome = samples.measure(|| world.interact_mob(target, &request));
        assert!(outcome.result.consumes_action());
        for &cow in &cows {
            relead(
                &mut world,
                cow,
                PLAYER,
                leash::LeashDelayed::Entity(PLAYER_UUID),
            );
        }
    }
    samples.report("mob_lead_transfer", entities);
}

/// 一项：背景实体数、次数。
type Item = fn(usize, usize);

#[test]
#[ignore = "基准，用 release 手动跑"]
fn live_entity_scans() {
    let entities = number_from_env("BENCH_SCAN_ENTITIES", 2000);
    let rounds = number_from_env("BENCH_SCAN_ROUNDS", 200);
    let only = std::env::var("BENCH_SCAN_ONLY").ok();
    let items: [(&str, Item); 9] = [
        ("conduit_ticks", conduit_ticks),
        ("conduit_refresh", conduit_refresh),
        ("painting_place", painting_place),
        ("item_frame_survives", item_frame_survives),
        ("knot_get", knot_get),
        ("lead_bind", lead_bind),
        ("knot_interact", knot_interact),
        ("knot_notify", knot_notify),
        ("mob_lead_transfer", mob_lead_transfer),
    ];
    for (name, run) in items {
        if only.as_deref().is_none_or(|only| name.contains(only)) {
            run(entities, rounds);
        }
    }
}

/// 构造一枚带 1 颗烟花之星的烟花物品堆，用来触发 `FireworkRocketEntity.dealExplosionDamage`。
fn star_firework_stack() -> ItemStack {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};
    use mc_bamboo_protocol::components::{
        ComponentPatch, ComponentValue, PatchEntry, value::FireworkExplosion,
    };
    let mut patch = ComponentPatch::default();
    patch.put(
        kinds::FIREWORKS,
        PatchEntry::Set(ComponentValue::Fireworks {
            flight_duration: 1,
            explosions: vec![FireworkExplosion {
                shape: 0,
                colors: vec![0xFF0000],
                fade_colors: Vec::new(),
                has_trail: false,
                has_twinkle: false,
            }],
        }),
    );
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item: items::FIREWORK_ROCKET,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 一次完整的爆炸（覆盖生物、龙分体、掉落物、悬挂物、末影水晶五处实体查询）。
///
/// One full explosion pass covering living entities, dragon parts, items,
/// hanging entities and end crystals.
fn explosion_blast(entities: usize, rounds: usize) {
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let center = Vec3::new(0.5, 96.0, 0.5);
    let cow = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.5, 96.0, 0.5)));
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| world.explode_respawn_crystal(None, center));
        let _ = world.drain_effects();
        world.with_entity_mut(cow, &mut |entity| {
            entity.position = Vec3::new(2.5, 96.0, 0.5);
            entity.delta = Vec3::default();
            if let Some(mob) = entity.kind.mob_mut() {
                mob.health = 10.0;
                mob.hurt_time = 0;
                mob.invulnerable_time = 0;
            }
        });
    }
    samples.report("explosion_blast", entities);
}

/// 密集爆炸：TNT 农场、刷怪塔那样，中心 7.3–7.9 格一圈 120 个实体（牛、掉落物、经验球各 40，
/// 挨了伤都活着），每次一颗半径 4 的 TNT 炸一下，再把位置、速度、血量摆回去。这三种改前改后都要
/// 处理，比的是合成一遍之后的开销。
///
/// A dense blast like a TNT farm or a mob grinder: a ring of 120 entities 7.3 to 7.9 blocks out
/// (40 cows, 40 dropped items and 40 experience orbs, all surviving their damage), one radius-4
/// TNT blast per round, then positions, velocities and health are put back. All three kinds are
/// handled before and after the merge, so this measures the cost of the single pass.
fn explosion_dense(entities: usize, rounds: usize) {
    const RING: usize = 120;
    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let center = Vec3::new(0.5, 96.0 + f64::from(0.98_f32) * 0.0625, 0.5);
    let mut ring = Vec::with_capacity(RING);
    for index in 0..RING {
        let angle = index as f64 * std::f64::consts::TAU / RING as f64;
        let distance = 7.3 + (index % 7) as f64 * 0.1;
        let position = Vec3::new(
            center.x + distance * angle.cos(),
            96.0,
            center.z + distance * angle.sin(),
        );
        let entity = match index % 3 {
            0 => Entity::by_mob_type(MobType::Cow, position),
            1 => Entity::ground_item_with_delta(
                position,
                ItemStack::new(mc_bamboo_data::items::STONE, 1),
                Vec3::default(),
            ),
            _ => Entity::experience_orb(position, 1),
        };
        ring.push((world.spawn_entity(entity), position));
    }
    let source = Entity::primed_tnt(Vec3::new(center.x, 96.0, center.z), 0.0)
        .split()
        .public;
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| world.explode_tnt(center, 4.0, Box::new(source.clone()), None));
        let _ = world.drain_effects();
        let _ = world.level_mut().entities_table_mut().take_mob_events();
        for &(uid, position) in &ring {
            world.with_entity_mut(uid, &mut |entity| {
                entity.position = position;
                entity.delta = Vec3::default();
                match &mut entity.kind {
                    EntityKind::Item(item) => item.health = 5,
                    EntityKind::ExperienceOrb(orb) => orb.health = 5,
                    _ => {}
                }
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.health = 10.0;
                    mob.hurt_time = 0;
                    mob.invulnerable_time = 0;
                }
            });
        }
    }
    assert!(ring.iter().all(|&(uid, _)| world.entity(uid).is_some()));
    samples.report("explosion_dense", entities);
}

/// 带烟花之星的烟花爆炸伤害扫描（`FireworkRocketEntity.dealExplosionDamage`）。
///
/// Star firework explosion damage scan (`FireworkRocketEntity.dealExplosionDamage`).
fn firework_explode(entities: usize, rounds: usize) {
    use super::firework_rocket::{self, FireworkShot};

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let center = Vec3::new(0.5, 96.0, 0.5);
    let cow = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.5, 96.0, 0.5)));
    let stack = star_firework_stack();
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let mut rocket = Entity::firework_rocket(&FireworkShot {
            position: center,
            owner: None,
            owner_uuid: None,
            item: stack.clone(),
            attached_to_target: None,
            shot_at_angle: false,
            shoot: None,
        });
        samples.measure(|| firework_rocket::explode(&mut rocket, &mut world, None));
        let _ = world.drain_effects();
        world.with_entity_mut(cow, &mut |entity| {
            entity.position = Vec3::new(2.5, 96.0, 0.5);
            entity.delta = Vec3::default();
            if let Some(mob) = entity.kind.mob_mut() {
                mob.health = 10.0;
                mob.hurt_time = 0;
                mob.invulnerable_time = 0;
            }
        });
    }
    samples.report("firework_explode", entities);
}

/// 玩家激怒附近猪灵（`PiglinAi.angerNearbyPiglins`）。
///
/// Angering nearby piglins (`PiglinAi.angerNearbyPiglins`).
fn piglin_anger(entities: usize, rounds: usize) {
    use super::mob::piglin_ai;

    let mut level = TestLevel::new();
    let mut player = super::mob::throttle::test_player(PLAYER, Vec3::new(-3.5, 64.0, 9.5));
    player.uuid = Some(PLAYER_UUID);
    level.players.push(player);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let piglins: Vec<EntityUid> = [(-2.5, 9.5), (-4.5, 11.5), (-1.5, 8.5)]
        .into_iter()
        .map(|(x, z)| {
            world.spawn_entity(Entity::by_mob_type(MobType::Piglin, Vec3::new(x, 64.0, z)))
        })
        .collect();
    let mut samples = Samples::default();
    for _ in 0..rounds {
        samples.measure(|| piglin_ai::anger_nearby_piglins(&mut world, PLAYER, false));
        for &uid in &piglins {
            world.with_entity_mut(uid, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut()
                    && let Some(brain) = mob.brain.as_mut()
                {
                    brain
                        .memories
                        .erase(super::mob::brain::memory::MemoryType::AngryAt);
                    brain
                        .memories
                        .erase(super::mob::brain::memory::MemoryType::AttackTarget);
                }
            });
        }
    }
    samples.report("piglin_anger", entities);
}

/// 末影龙栖息吐息结束丢弃龙息云（`DragonSittingFlamingPhase.end`）。
///
/// Discarding the dragon's sitting flame cloud (`DragonSittingFlamingPhase.end`).
fn dragon_flame_discard(entities: usize, rounds: usize) {
    use super::area_effect_cloud;

    let mut level = TestLevel::new();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let dragon = 999_001;
    let dragon_uuid = [9; 16];
    let mut samples = Samples::default();
    for _ in 0..rounds {
        area_effect_cloud::spawn_dragon_flame(
            &mut world,
            dragon,
            dragon_uuid,
            Vec3::new(0.5, 96.0, 0.5),
        );
        samples.measure(|| area_effect_cloud::discard_dragon_flame(&mut world, dragon));
    }
    samples.report("dragon_flame_discard", entities);
}

/// 自然刷怪建表（`NaturalSpawner.createState`）。
///
/// Natural spawning state build (`NaturalSpawner.createState`).
fn natural_spawn_state(entities: usize, rounds: usize) {
    use super::mob::natural::SpawnState;

    let mut level = TestLevel::new();
    let mut player = super::mob::throttle::test_player(PLAYER, Vec3::new(0.5, 64.0, 0.5));
    player.uuid = Some(PLAYER_UUID);
    level.players.push(player);
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    background(&mut world, entities);
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let state = samples.measure(|| SpawnState::create(&world, 289));
        std::hint::black_box(state);
    }
    samples.report("natural_spawn_state", entities);
}

/// 放盔甲架、坐垫、末影水晶时的碰撞箱占位检查（`item_use` 三处）。
///
/// Placement entity-overlap checks for armour stand, cushion and end crystal.
fn item_use_place(entities: usize, rounds: usize, item: i32, support: u32, name: &str) {
    use crate::context::BlockHit;

    let mut level = TestLevel::new();
    let base = BlockPos::new(0, 95, 0);
    level.set(base, BlockState(support).default_state());
    let mut ticks = BlockTicks::new();
    {
        let mut world = World::new(&mut level, &mut ticks);
        background(&mut world, entities);
    }
    let mut actor = crate::testing::actor_holding(item);
    actor.uid = PLAYER;
    actor.position = Vec3::new(4.5, 96.0, 0.5);
    let hit = BlockHit {
        pos: base,
        face: Direction::Up,
        location: Vec3::new(0.5, 96.0, 0.5),
        inside: false,
    };
    let mut samples = Samples::default();
    for _ in 0..rounds {
        let before = level.entities().ids().into_iter().last();
        let outcome = samples.measure(|| {
            crate::interact::use_item_on(&mut level, &mut ticks, &actor, Hand::Main, &hit)
        });
        assert!(outcome.result.consumes_action());
        let after = level.entities().ids().into_iter().last();
        if let Some(uid) = after
            && Some(uid) != before
        {
            World::new(&mut level, &mut ticks).remove_entity(uid);
        }
    }
    samples.report(name, entities);
}

fn place_armor_stand(entities: usize, rounds: usize) {
    item_use_place(
        entities,
        rounds,
        mc_bamboo_data::items::ARMOR_STAND,
        blocks::STONE,
        "place_armor_stand",
    );
}

fn place_cushion(entities: usize, rounds: usize) {
    item_use_place(
        entities,
        rounds,
        mc_bamboo_data::items::RED_CUSHION,
        blocks::STONE,
        "place_cushion",
    );
}

fn place_end_crystal(entities: usize, rounds: usize) {
    item_use_place(
        entities,
        rounds,
        mc_bamboo_data::items::END_CRYSTAL,
        blocks::OBSIDIAN,
        "place_end_crystal",
    );
}

#[test]
#[ignore = "基准，用 release 手动跑"]
fn entity_id_scans() {
    let entities = number_from_env("BENCH_SCAN_ENTITIES", 2000);
    let rounds = number_from_env("BENCH_SCAN_ROUNDS", 200);
    let only = std::env::var("BENCH_SCAN_ONLY").ok();
    let items: [(&str, Item); 9] = [
        ("explosion_blast", explosion_blast),
        ("explosion_dense", explosion_dense),
        ("firework_explode", firework_explode),
        ("piglin_anger", piglin_anger),
        ("dragon_flame_discard", dragon_flame_discard),
        ("natural_spawn_state", natural_spawn_state),
        ("place_armor_stand", place_armor_stand),
        ("place_cushion", place_cushion),
        ("place_end_crystal", place_end_crystal),
    ];
    for (name, run) in items {
        if only.as_deref().is_none_or(|only| name.contains(only)) {
            run(entities, rounds);
        }
    }
}
