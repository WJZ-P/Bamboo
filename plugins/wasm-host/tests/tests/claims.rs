//! 原生领地保护示例的三个用例，原样跑在组件版的 `claims` 上：爆炸、活塞和岩浆点火。
//! The three cases of the native land claims example, run unchanged against the component
//! build of `claims`: explosions, pistons and lava ignition.

use bamboo_plugin::abi;
use bamboo_plugin_test::{EventOutcome, Mode, World};
use bamboo_wasm_host_tests::{Plugins, one_world};

/// 超平坦的地表下一格是草方块，测试方块放在地表这一层。
/// Test blocks sit on the superflat surface layer.
const Y: i32 = -60;

/// 和原生用例一样用示例自带的配置：保护主世界 X/Z 0 到 15。
/// The example's own configuration, as in the native cases: overworld X/Z 0–15.
const CONFIG: &str =
    include_str!("../../../../tools/mc-bamboo-plugin-example/examples/claims/config.toml");

struct Claimed {
    world: World,
    // 世界先于目录和锁释放。 / The world drops before the directory and the turn.
    _plugins: Plugins,
    _turn: std::sync::MutexGuard<'static, ()>,
}

fn claims_world() -> Claimed {
    let turn = one_world();
    let plugins = Plugins::new();
    plugins.guest("claims", Some(CONFIG));
    let mut world = plugins.world(Mode::Lockstep);
    world.join("Owner").unwrap();
    world.take_events();
    Claimed {
        world,
        _plugins: plugins,
        _turn: turn,
    }
}

fn name(world: &World, at: [i32; 3]) -> &'static str {
    world.block(at).map_or("unloaded", |state| state.name)
}

#[test]
fn explosions_spare_the_claim() {
    let mut claimed = claims_world();
    let world = &mut claimed.world;
    for x in -3..=3 {
        assert!(world.set_block([x, Y, 12], "minecraft:dirt"));
    }
    assert!(world.explode([0.0, f64::from(Y) + 0.5, 12.5], 4.0, false));
    for x in 0..=3 {
        assert_eq!(name(world, [x, Y, 12]), "minecraft:dirt", "claimed x = {x}");
        assert_eq!(name(world, [x, Y - 1, 12]), "minecraft:grass_block");
    }
    assert!((-3..0).any(|x| name(world, [x, Y, 12]) == "minecraft:air"));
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
    let mut claimed = claims_world();
    let world = &mut claimed.world;
    // 领地外朝北的活塞要把石头推进 z = 15。 / An outside piston would push stone into z = 15.
    assert!(world.set_block([2, Y, 17], "minecraft:piston"));
    assert!(world.set_block([2, Y, 16], "minecraft:stone"));
    // 领地里的活塞照常工作。 / A piston inside the claim still works.
    assert!(world.set_block([12, Y, 5], "minecraft:piston"));
    assert!(world.set_block([12, Y, 4], "minecraft:stone"));
    assert!(world.power([2, Y, 18], true));
    assert!(world.power([12, Y, 6], true));
    world.tick(3);
    assert_eq!(name(world, [2, Y, 16]), "minecraft:stone");
    assert_eq!(name(world, [2, Y, 15]), "minecraft:air");
    assert_eq!(name(world, [12, Y, 3]), "minecraft:stone");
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
    let mut claimed = claims_world();
    let world = &mut claimed.world;
    assert!(ignite(world, -12, 12) > 0);
    let outside = world.take_events();
    assert!(!outside.is_empty());
    assert!(
        outside
            .iter()
            .all(|e| e.kind == abi::FIRE_SPREAD && !e.cancelled)
    );

    assert_eq!(ignite(world, 12, 12), 0);
    let inside = world.take_events();
    assert!(!inside.is_empty());
    assert!(
        inside
            .iter()
            .all(|e| e.kind == abi::FIRE_SPREAD && e.cancelled)
    );
}
