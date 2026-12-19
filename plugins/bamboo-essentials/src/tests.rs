use super::*;
use bamboo_plugin_test::{Mode, Output, Player, World};

#[test]
fn only_persist_dimension_keys_and_valid_block_positions() {
    for dim in 0..=2 {
        let place = Place::checked(dim, -31, 65, 80).unwrap();
        let mut data = place.encode();
        data.reverse();
        assert_eq!(Place::decode(&data), Some(place));
        data.pop();
        assert!(Place::decode(&data).is_none());
    }
    assert!(Place::checked(3, 0, 0, 0).is_none());
    assert!(Place::checked(0, -30_000_000, 0, 0).is_none());
    assert!(Place::checked(0, 0, 319, 0).is_none());
    assert!(Place::checked(1, 0, -1, 0).is_none());
    assert!(
        Place::here(abi::PlayerInfo {
            x: f64::NAN,
            ..Default::default()
        })
        .is_none()
    );
    let p = Place::here(abi::PlayerInfo {
        x: -0.05,
        y: 65.2,
        z: -16.7,
        ..Default::default()
    })
    .unwrap();
    assert_eq!((p.x, p.z), (-1, -17));
    assert_eq!(p.destination().x, -0.5);
}

fn run(world: &mut World, p: Player, command: &str, expected: &str) {
    world.take_output(p);
    assert!(world.command(p, command));
    world.tick(10);
    let output = world.take_output(p);
    assert!(
        output
            .iter()
            .any(|line| matches!(line, Output::SystemMessage { text, .. }
        if text.literal().is_some_and(|s|s.contains(expected)))),
        "{command}: {output:?}"
    );
}

#[test]
fn personal_round_trip_and_blocked_landing() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut builder = World::builder().mode(mode);
        unsafe {
            builder.register(
                "bamboo_essentials",
                env!("CARGO_MANIFEST_DIR"),
                bamboo_plugin_v1,
            )
        };
        let mut w = builder.build().unwrap();
        let a = w.join("First").unwrap();
        let b = w.join("Second").unwrap();
        let home = w.position(a).unwrap();
        run(&mut w, a, "/back", "还没有返回点");
        run(&mut w, a, "/sethome", "已设置家");
        run(&mut w, b, "/home", "请先");
        run(&mut w, b, "/delhome", "没有设置");
        run(&mut w, b, "/home First", "不接受参数");
        let away = [home[0] + 4.0, home[1], home[2]];
        assert!(w.move_player(a, away, true));
        w.tick(2);
        assert_eq!(w.position(a), Some(away));
        run(&mut w, a, "/bamboo_essentials:home", "已到达");
        assert_eq!(w.position(a), Some(home));
        run(&mut w, a, "/back", "已到达");
        assert_eq!(w.position(a), Some(away));
        let head = [
            home[0].floor() as i32,
            home[1] as i32 + 1,
            home[2].floor() as i32,
        ];
        assert!(w.set_block(head, "minecraft:stone"));
        run(&mut w, a, "/home", "已取消");
        assert_eq!(w.position(a), Some(away));
        assert!(w.set_block(head, "minecraft:air"));
        run(&mut w, a, "/back", "已到达");
        assert_eq!(w.position(a), Some(home));
        run(&mut w, a, "/delhome", "已删除");
        run(&mut w, a, "/home", "请先");
    }
}

// Each test needs its own static descriptor so the worlds can run in parallel.
mod unsafe_origin {
    use super::*;
    export_plugin!(Essentials, static_when = test);

    #[test]
    fn returning_home_from_magma_keeps_previous_safe_back_point() {
        let mut builder = World::builder();
        unsafe {
            builder.register(
                "bamboo_essentials",
                env!("CARGO_MANIFEST_DIR"),
                bamboo_plugin_v1,
            );
        }
        let mut w = builder.build().unwrap();
        let player = w.join("Miner").unwrap();
        let home = w.position(player).unwrap();
        run(&mut w, player, "/sethome", "已设置家");

        let safe = [home[0] + 3.0, home[1], home[2]];
        assert!(w.move_player(player, safe, true));
        w.tick(2);
        run(&mut w, player, "/home", "输入 /back");
        assert_eq!(w.position(player), Some(home));

        let magma = [home[0], home[1], home[2] + 4.0];
        let floor = [
            magma[0].floor() as i32,
            magma[1] as i32 - 1,
            magma[2].floor() as i32,
        ];
        assert!(w.set_block(floor, "minecraft:magma_block"));
        assert!(w.move_player(player, magma, true));
        w.tick(2);
        assert_eq!(w.position(player), Some(magma));
        run(&mut w, player, "/home", "已保留原返回点");
        assert_eq!(w.position(player), Some(home));
        run(&mut w, player, "/back", "已到达");
        assert_eq!(w.position(player), Some(safe));
    }
}

mod cancelled {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct DenyOnce(AtomicBool);
    impl Plugin for DenyOnce {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.event(abi::PLAYER_TELEPORT, abi::NORMAL, false, 0)?;
            Ok(Self(AtomicBool::new(true)))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            if self.0.swap(false, Ordering::Relaxed) {
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
            Ok(())
        }
    }
    export_plugin!(DenyOnce, static_when = test);
    mod essentials {
        bamboo_plugin::export_plugin!(super::Essentials, static_when = test);
    }

    #[test]
    fn veto_retires_request_without_writing_back_or_blocking_retry() {
        let mut builder = World::builder();
        unsafe {
            builder.register("deny_once", env!("CARGO_MANIFEST_DIR"), bamboo_plugin_v1);
            builder.register(
                "bamboo_essentials",
                env!("CARGO_MANIFEST_DIR"),
                essentials::bamboo_plugin_v1,
            );
        }
        let mut w = builder.build().unwrap();
        let player = w.join("Traveller").unwrap();
        let home = w.position(player).unwrap();
        run(&mut w, player, "/sethome", "已设置家");
        let away = [home[0] + 3.0, home[1], home[2]];
        assert!(w.move_player(player, away, true));
        w.tick(2);
        run(&mut w, player, "/home", "原返回点不变");
        assert_eq!(w.position(player), Some(away));
        run(&mut w, player, "/back", "还没有返回点");
        run(&mut w, player, "/home", "已到达");
        assert_eq!(w.position(player), Some(home));
    }
}
