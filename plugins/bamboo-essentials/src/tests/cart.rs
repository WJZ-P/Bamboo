//! 坐在矿车上 `/home`。 / `/home` from inside a minecart.

use super::*;
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_game::plugin_test::{PluginHarness, TestClient};
use mc_bamboo_protocol::packet::play::PlayRequest;
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

mod essentials {
    use super::super::*;
    export_plugin!(Essentials, static_when = test);
}

/// 在玩家旁边放一辆矿车。 / Places a minecart beside the player.
mod depot {
    use super::*;

    pub static CART: AtomicU64 = AtomicU64::new(0);
    struct Depot(Api);
    impl Plugin for Depot {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("cart", 0, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, player: Handle, _: &str, _: u64) -> Result<(), Status> {
            let kind = self
                .0
                .registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:minecart")?;
            let p = self.0.player(player)?;
            let beside = abi::Location {
                dimension: p.dimension,
                x: p.x,
                y: p.y,
                z: p.z + 1.0,
            };
            CART.store(self.0.spawn_entity(kind, beside)?, Relaxed);
            Ok(())
        }
    }
    export_plugin!(Depot, static_when = test);
}

fn tick(world: &mut PluginHarness, player: &TestClient, ticks: usize) {
    for _ in 0..ticks {
        world.tick();
        world.drain(player).for_each(drop);
    }
}

fn command(world: &mut PluginHarness, player: &TestClient, command: &str) {
    assert!(world.request(player, PlayRequest::unsigned_command(command)));
    tick(world, player, 20);
}

/// 坐着矿车回家：人下来、到家，矿车留在原地，之后也不会被它拉回去。
/// Going home from a minecart: the player gets off and arrives, the cart stays, and it does
/// not pull them back afterwards.
#[test]
fn going_home_leaves_the_minecart_behind() {
    for threads in [0, 2] {
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register(
                    "bamboo_essentials",
                    Path::new(env!("CARGO_MANIFEST_DIR")),
                    essentials::bamboo_plugin_v1(),
                )
                .unwrap();
            loader
                .register("depot", Path::new("."), depot::bamboo_plugin_v1())
                .unwrap();
        }
        let mut world = PluginHarness::with_island_threads(loader.freeze(), true, threads);
        let player = world.join("Rider", 0);
        while world.position(&player).is_none() {
            tick(&mut world, &player, 1);
        }
        tick(&mut world, &player, 2);
        let home = world.position(&player).unwrap();
        command(&mut world, &player, "sethome");
        let away = home.add(Vec3::new(4.0, 0.0, 0.0));
        assert!(world.request(
            &player,
            PlayRequest::MovePlayer {
                position: Some(away),
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            },
        ));
        command(&mut world, &player, "cart");
        assert_eq!(world.position(&player), Some(away));

        assert!(world.request(
            &player,
            PlayRequest::Interact {
                entity_id: (depot::CART.load(Relaxed) - 1) as i32,
                hand: Hand::Main,
                location: Vec3::default(),
                using_secondary_action: false,
            },
        ));
        tick(&mut world, &player, 2);
        let seat = world.position(&player).unwrap();
        assert_eq!(
            (seat.x, seat.z),
            (away.x, away.z + 1.0),
            "没坐上去 / not seated"
        );

        command(&mut world, &player, "home");
        assert_eq!(world.position(&player), Some(home), "threads {threads}");
        tick(&mut world, &player, 20);
        assert_eq!(world.position(&player), Some(home), "threads {threads}");
    }
}
