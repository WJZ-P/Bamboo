use super::*;
use bamboo_plugin_test::{Mode, Output, Player, World};
mod cart;
mod tpa;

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
    // Keep long sequences below the normal player command-rate limit.
    world.tick(20);
    expect(world, p, command, expected);
}

fn expect(world: &mut World, p: Player, command: &str, expected: &str) {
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
        run(&mut w, b, "/home First", "没有这个名字的家");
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

mod named {
    use super::*;
    export_plugin!(Essentials, static_when = test);

    #[test]
    fn named_homes_are_personal_and_coexist_with_the_default() {
        for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
            let mut builder = World::builder().mode(mode);
            unsafe {
                builder.register(
                    "bamboo_essentials",
                    env!("CARGO_MANIFEST_DIR"),
                    bamboo_plugin_v1,
                );
            }
            let mut w = builder.build().unwrap();
            let a = w.join("First").unwrap();
            let b = w.join("Second").unwrap();
            let base = w.position(a).unwrap();
            let second = w.position(b).unwrap();
            let mine = [base[0] + 3.0, base[1], base[2]];
            run(&mut w, a, "/sethome", "已设置家");
            assert!(w.move_player(a, mine, true));
            w.tick(2);
            run(&mut w, a, "/sethome 矿洞", "/home 矿洞");
            run(&mut w, a, "/homes", "/home 矿洞 · 主世界");
            run(&mut w, b, "/homes", "还没有设置家");
            run(&mut w, b, "/home 矿洞", "没有这个名字的家");
            run(&mut w, b, "/sethome 矿洞", "已设置家");
            run(&mut w, a, "/home", "已到达");
            assert_eq!(w.position(a), Some(base));
            let head = [
                mine[0].floor() as i32,
                mine[1] as i32 + 1,
                mine[2].floor() as i32,
            ];
            assert!(w.set_block(head, "minecraft:stone"));
            run(&mut w, a, "/home 矿洞", "已取消");
            assert_eq!(w.position(a), Some(base));
            assert!(w.set_block(head, "minecraft:air"));
            run(&mut w, a, "/bamboo_essentials:home 矿洞", "已到达");
            assert_eq!(w.position(a), Some(mine));
            run(&mut w, a, "/delhome 矿洞", "已删除家");
            run(&mut w, a, "/home 矿洞", "没有这个名字的家");
            run(&mut w, b, "/home 矿洞", "你已经在这里了");
            assert_eq!(w.position(b), Some(second));
            run(&mut w, a, "/back", "已到达");
            assert_eq!(w.position(a), Some(base));
            run(&mut w, a, "/homes", "默认家");
        }
    }
}

mod limits {
    use super::*;
    export_plugin!(Essentials, static_when = test);

    #[test]
    fn validated_names_replacement_at_limit_and_freed_slots() {
        let mut builder = World::builder();
        unsafe {
            builder.register(
                "bamboo_essentials",
                env!("CARGO_MANIFEST_DIR"),
                bamboo_plugin_v1,
            );
        }
        let mut w = builder.build().unwrap();
        let p = w.join("Ranger").unwrap();
        run(&mut w, p, "/back mine", "不接受参数");
        run(&mut w, p, "/homes friend", "不接受参数");
        for invalid in [
            "mine 1",
            "@p",
            "../home",
            "home:name",
            "多字节名称超过二十四个字符不应该放行即使玩家继续输入",
        ] {
            run(&mut w, p, &format!("/sethome {invalid}"), "名字限");
        }
        for i in 1..=8 {
            run(&mut w, p, &format!("/sethome Mine_{i}-入口"), "已设置家");
        }
        run(&mut w, p, "/sethome ninth", "最多设置 8");
        run(&mut w, p, "/sethome", "已设置家");
        run(&mut w, p, "/homes", "命名家 8/8");
        let [x, y, z] = w.position(p).unwrap();
        let other = [x + 3.0, y, z];
        assert!(w.move_player(p, other, true));
        w.tick(2);
        run(&mut w, p, "/sethome MINE_1-入口", "已设置家");
        run(&mut w, p, "/home", "已到达");
        run(&mut w, p, "/delhome", "已删除家");
        run(&mut w, p, "/home mine_1-入口", "已到达");
        assert_eq!(w.position(p), Some(other));
        run(&mut w, p, "/delhome mInE_1-入口", "已删除家");
        run(&mut w, p, "/sethome ninth", "已设置家");
    }
}

mod legacy_and_timeout {
    use super::*;

    // The harness has no player-data import or chunk delivery toggle. Run
    // these fixture commands inside the same SDK namespace as the plugin.
    struct Fixture(Essentials);
    impl Plugin for Fixture {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("legacy", 0, 100)?;
            reg.command("unloaded", 0, 101)?;
            Ok(Self(Essentials::on_load(reg)?))
        }
        fn on_enable(&self) -> Status {
            self.0.on_enable()
        }
        fn on_disable(&self) -> Status {
            self.0.on_disable()
        }
        fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
            self.0.on_event(event, user)
        }
        fn on_task(&self, player: Handle, user: u64) -> Result<(), Status> {
            self.0.on_task(player, user)
        }
        fn on_retired(&self, user: u64) -> Result<(), Status> {
            self.0.on_retired(user)
        }
        fn on_command(&self, who: Handle, args: &str, action: u64) -> Result<(), Status> {
            let api = self.0.api;
            let player = api.player(who)?;
            let here = Place::here(player).unwrap();
            match action {
                100 => {
                    for (key, dx) in [("home", 1), ("back", 2)] {
                        PersistentKey::<Compound>::new(key).set(
                            api,
                            DataTarget::player(who),
                            &vec![
                                ("world".into(), Tag::String("minecraft:overworld".into())),
                                ("x".into(), Tag::Int(here.x + dx)),
                                ("y".into(), Tag::Int(here.y)),
                                ("z".into(), Tag::Int(here.z)),
                            ],
                        )?;
                    }
                    api.message(who, "seeded")
                }
                101 => {
                    // Keep a real ticket local while scheduling the probe far
                    // outside any player's loaded area. It must actually retire.
                    let ticket =
                        api.acquire_chunk_ticket(here.dimension, here.x >> 4, here.z >> 4)?;
                    self.0.schedule(
                        who,
                        Trip {
                            owner: player.uuid,
                            visit: None,
                            ticket,
                            to: Place { x: 800000, ..here },
                            stage: Stage::Check { tries: 0 },
                        },
                    )
                }
                _ => self.0.on_command(who, args, action),
            }
        }
    }

    export_plugin!(Fixture, static_when = test);

    #[test]
    fn legacy_home_and_back_survive_named_changes_and_timeout() {
        let mut builder = World::builder();
        unsafe {
            builder.register(
                "bamboo_essentials",
                env!("CARGO_MANIFEST_DIR"),
                bamboo_plugin_v1,
            );
        }
        let mut w = builder.build().unwrap();
        let p = w.join("OldPlayer").unwrap();
        let [x, y, z] = w.position(p).unwrap();
        run(&mut w, p, "/legacy", "seeded");
        run(&mut w, p, "/sethome back", "已设置家");
        run(&mut w, p, "/sethome home", "已设置家");
        run(&mut w, p, "/delhome back", "已删除家");
        run(&mut w, p, "/delhome home", "已删除家");
        assert!(w.command(p, "/unloaded"));
        w.tick(5);
        run(&mut w, p, "/home", "还没结束");
        w.tick(120);
        expect(&mut w, p, "/unloaded", "原返回点不变");
        assert_eq!(w.position(p), Some([x, y, z]));
        run(&mut w, p, "/back", "已到达");
        assert_eq!(w.position(p), Some([x + 2., y, z]));
        run(&mut w, p, "/home", "已到达");
        assert_eq!(w.position(p), Some([x + 1., y, z]));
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

    pub(super) struct DenyOnce(AtomicBool);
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
