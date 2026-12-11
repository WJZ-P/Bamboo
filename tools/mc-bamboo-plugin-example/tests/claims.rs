//! 用测试夹具驱动领地保护示例：爆炸、活塞和岩浆点火。示例配置保护主世界 X/Z 0 到 15。
//! Drive the land claims example through the test fixture; its config guards overworld X/Z 0–15.

use bamboo_plugin::abi;
use bamboo_plugin_test::{EventOutcome, World};
use std::sync::{Mutex, MutexGuard};

/// 超平坦的地表下一格是草方块，测试方块放在地表这一层。
/// Test blocks sit on the superflat surface layer.
const Y: i32 = -60;

/// 同一个静态描述符同一时间只能属于一个世界，测试逐个拿锁。
/// A static descriptor belongs to one live world at a time, so tests take turns.
static ONE_WORLD: Mutex<()> = Mutex::new(());

fn claims_world() -> (MutexGuard<'static, ()>, World) {
    let turn = ONE_WORLD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut builder = World::builder();
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/claims");
    unsafe { builder.register("claims", directory, guard::claims::bamboo_plugin_v1) };
    let mut world = builder.build().unwrap();
    world.join("Owner").unwrap();
    world.take_events();
    (turn, world)
}

fn name(world: &World, at: [i32; 3]) -> &'static str {
    world.block(at).map_or("unloaded", |state| state.name)
}

#[test]
fn explosions_spare_the_claim() {
    let (_turn, mut world) = claims_world();
    for x in -3..=3 {
        assert!(world.set_block([x, Y, 12], "minecraft:dirt"));
    }
    assert!(world.explode([0.0, f64::from(Y) + 0.5, 12.5], 4.0, false));
    for x in 0..=3 {
        assert_eq!(
            name(&world, [x, Y, 12]),
            "minecraft:dirt",
            "claimed x = {x}"
        );
        assert_eq!(name(&world, [x, Y - 1, 12]), "minecraft:grass_block");
    }
    assert!((-3..0).any(|x| name(&world, [x, Y, 12]) == "minecraft:air"));
    // 只收窄列表，事件本身没被取消。 / The list is narrowed; the event is not cancelled.
    assert_eq!(
        world.take_events(),
        [EventOutcome {
            kind: abi::BLOCK_EXPLODE,
            cancelled: false
        }]
    );
}

#[test]
fn outside_pistons_cannot_push_into_the_claim() {
    let (_turn, mut world) = claims_world();
    // 领地外朝北的活塞要把石头推进 z = 15。 / An outside piston would push stone into z = 15.
    assert!(world.set_block([2, Y, 17], "minecraft:piston"));
    assert!(world.set_block([2, Y, 16], "minecraft:stone"));
    // 领地里的活塞照常工作。 / A piston inside the claim still works.
    assert!(world.set_block([12, Y, 5], "minecraft:piston"));
    assert!(world.set_block([12, Y, 4], "minecraft:stone"));
    assert!(world.power([2, Y, 18], true));
    assert!(world.power([12, Y, 6], true));
    world.tick(3);
    assert_eq!(name(&world, [2, Y, 16]), "minecraft:stone");
    assert_eq!(name(&world, [2, Y, 15]), "minecraft:air");
    assert_eq!(name(&world, [12, Y, 3]), "minecraft:stone");
    assert_eq!(
        world.take_events(),
        [
            EventOutcome {
                kind: abi::PISTON_MOVE,
                cancelled: true
            },
            EventOutcome {
                kind: abi::PISTON_MOVE,
                cancelled: false
            },
        ]
    );
}

/// 一格岩浆四周铺满木板，强制它随机刻若干次，数岩浆上方点着的火。
/// Lava ringed by planks gets forced random ticks; count the fires lit above it.
fn ignite(world: &mut World, x: i32, z: i32) -> usize {
    for dx in -1..=1 {
        for dz in -1..=1 {
            let block = if dx == 0 && dz == 0 {
                "minecraft:lava"
            } else {
                "minecraft:oak_planks"
            };
            assert!(world.set_block([x + dx, Y, z + dz], block));
        }
    }
    for _ in 0..40 {
        assert!(world.random_tick([x, Y, z]));
    }
    let mut fires = 0;
    for dx in -1..=1 {
        for dz in -1..=1 {
            for y in Y..=Y + 2 {
                fires += usize::from(name(world, [x + dx, y, z + dz]) == "minecraft:fire");
            }
        }
    }
    fires
}

#[test]
fn lava_cannot_light_fires_in_the_claim() {
    let (_turn, mut world) = claims_world();
    assert!(ignite(&mut world, -12, 12) > 0);
    let outside = world.take_events();
    assert!(!outside.is_empty());
    assert!(
        outside
            .iter()
            .all(|e| e.kind == abi::FIRE_SPREAD && !e.cancelled)
    );

    assert_eq!(ignite(&mut world, 12, 12), 0);
    let inside = world.take_events();
    assert!(!inside.is_empty());
    assert!(
        inside
            .iter()
            .all(|e| e.kind == abi::FIRE_SPREAD && e.cancelled)
    );
}
