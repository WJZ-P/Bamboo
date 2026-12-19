use super::*;

export_plugin!(Essentials, static_when = test);

fn register(
    builder: &mut bamboo_plugin_test::WorldBuilder,
    entry: extern "C" fn() -> *const abi::PluginDescriptor,
) {
    // Each test has its own descriptor. Drop the world before reusing that descriptor.
    unsafe { builder.register("bamboo_essentials", env!("CARGO_MANIFEST_DIR"), entry) }
}

fn setup(mode: Mode) -> (World, Player, Player) {
    let mut builder = World::builder().mode(mode);
    register(&mut builder, bamboo_plugin_v1);
    let mut w = builder.build().unwrap();
    let guest = w.join("Guest").unwrap();
    let host = w.join("Host").unwrap();
    if mode == Mode::Lockstep {
        let [x, y, z] = w.position(host).unwrap();
        assert!(w.move_player(host, [x + 3., y, z], true));
        w.tick(2);
    } else {
        assert_ne!(w.island(guest), w.island(host));
    }
    (w, guest, host)
}

#[test]
fn only_the_recipient_can_approve_and_back_belongs_to_the_guest() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let (mut w, guest, host) = setup(mode);
        let unrelated = w.join("Other").unwrap();
        let a = w.position(guest).unwrap();
        let b = w.position(host).unwrap();
        assert_ne!(a, b);
        run(&mut w, guest, "/sethome", "已设置家");
        run(&mut w, guest, "/tpa @a", "不支持选择器");
        run(&mut w, guest, "/tpa Guest", "自己");
        run(&mut w, guest, "/bamboo_essentials:tpa Host", "申请已发送");
        expect(&mut w, host, "/tpa", "/tpaccept Guest");
        run(&mut w, unrelated, "/tpaccept Guest", "没有匹配");
        run(&mut w, host, "/tpaccept Other", "没有匹配");
        run(&mut w, unrelated, "/tpa Host", "待处理");
        run(&mut w, guest, "/tpa Host", "待处理");
        assert_eq!(w.position(guest), Some(a));
        assert_eq!(w.position(host), Some(b));
        run(&mut w, host, "/tpaccept Guest", "已同意");
        expect(&mut w, guest, "/tpaccept", "已到达");
        assert_eq!(w.position(guest), Some(b));
        assert_eq!(w.position(host), Some(b));
        run(&mut w, host, "/tpaccept Guest", "没有匹配");
        run(&mut w, host, "/back", "还没有返回点");
        run(&mut w, guest, "/back", "已到达");
        assert_eq!(w.position(guest), Some(a));
        run(&mut w, guest, "/home", "你已经在这里");

        drop(w);
        let (mut w, guest, host) = setup(mode);
        let before = w.position(guest);
        run(&mut w, guest, "/tpa Host", "申请已发送");
        run(&mut w, host, "/tpdeny Guest", "已拒绝");
        run(&mut w, host, "/tpaccept Guest", "没有匹配");
        run(&mut w, guest, "/tpa Host", "至少间隔");
        run(&mut w, host, "/tpa Guest", "申请已发送");
        run(&mut w, host, "/tpacancel", "已撤回");
        run(&mut w, guest, "/tpaccept Host", "没有匹配");
        assert_eq!(w.position(guest), before);
        run(&mut w, guest, "/back", "还没有返回点");

        drop(w);
        let (mut w, guest, host) = setup(mode);
        run(&mut w, guest, "/tpa Host", "申请已发送");
        assert!(w.leave(guest));
        w.tick(2);
        let rejoined = w.join("Guest").unwrap();
        let before = w.position(rejoined);
        run(&mut w, host, "/tpaccept Guest", "没有匹配");
        assert_eq!(w.position(rejoined), before);
    }
}

mod constraints {
    use super::*;
    export_plugin!(Essentials, static_when = test);

    mod helper {
        use super::*;
        struct Actions(Api);
        impl Plugin for Actions {
            fn on_load(reg: &Registrar) -> Result<Self, Status> {
                reg.command("fixture", 0, 0)?;
                Ok(Self(reg.api()))
            }
            fn on_enable(&self) -> Status {
                Status::OK
            }
            fn on_disable(&self) -> Status {
                Status::OK
            }
            fn on_command(&self, who: Handle, args: &str, _: u64) -> Result<(), Status> {
                match args {
                    "spectator" => self.0.set_game_mode(who, 3),
                    "death" => self.0.set_health(who, 0.0),
                    _ => unreachable!(),
                }
            }
        }
        export_plugin!(Actions, static_when = test);
    }

    #[test]
    fn unsafe_target_or_invalidated_session_does_not_move_the_guest() {
        for action in [
            "blocked",
            "spectator",
            "death",
            "quit",
            "guest-quit",
            "moved",
        ] {
            let mut builder = World::builder().mode(Mode::ParallelIslands(2));
            register(&mut builder, bamboo_plugin_v1);
            unsafe {
                builder.register(
                    "actions",
                    env!("CARGO_MANIFEST_DIR"),
                    helper::bamboo_plugin_v1,
                )
            };
            let mut w = builder.build().unwrap();
            let guest = w.join("Guest").unwrap();
            let host = w.join("Host").unwrap();
            let before = w.position(guest);
            run(&mut w, guest, "/tpa Host", "申请已发送");
            if action == "blocked" {
                let [x, y, z] = w.position(host).unwrap();
                assert!(w.set_block(
                    [x.floor() as i32, y as i32 - 1, z.floor() as i32],
                    "minecraft:magma_block"
                ));
                run(&mut w, host, "/tpaccept Guest", "不适合落脚");
            } else if matches!(action, "quit" | "guest-quit" | "moved") {
                assert!(w.command(host, "/tpaccept Guest"));
                w.tick(1);
                expect(&mut w, host, "/tpaccept", "已同意");
                if action == "moved" {
                    let [x, y, z] = w.position(host).unwrap();
                    assert!(w.move_player(host, [x + 1.0, y, z], true));
                } else {
                    assert!(w.leave(if action == "quit" { host } else { guest }));
                }
                w.tick(20);
                if action == "guest-quit" {
                    assert!(w.position(guest).is_none());
                    run(&mut w, host, "/back", "还没有返回点");
                    continue;
                }
            } else {
                assert!(w.command(host, "/tpaccept Guest"));
                assert!(w.command(host, &format!("/fixture {action}")));
                w.tick(20);
            }
            assert_eq!(w.position(guest), before, "{action}");
            run(&mut w, guest, "/back", "还没有返回点");
        }
    }
}

mod veto {
    use super::*;
    export_plugin!(Essentials, static_when = test);
    mod guard {
        bamboo_plugin::export_plugin!(super::super::super::cancelled::DenyOnce, static_when = test);
    }

    #[test]
    fn repeated_accept_does_not_bypass_a_veto_or_replace_the_return_point() {
        let mut builder = World::builder().mode(Mode::ParallelIslands(2));
        register(&mut builder, bamboo_plugin_v1);
        unsafe { builder.register("guard", env!("CARGO_MANIFEST_DIR"), guard::bamboo_plugin_v1) };
        let mut w = builder.build().unwrap();
        let guest = w.join("Ada").unwrap();
        let host = w.join("Bob").unwrap();
        let home = w.position(guest).unwrap();
        run(&mut w, guest, "/sethome", "已设置家");
        run(&mut w, guest, "/tpa Bob", "申请已发送");
        w.take_events();
        assert!(w.command(host, "/tpaccept Ada"));
        assert!(w.command(host, "/tpaccept Ada"));
        w.tick(20);
        expect(&mut w, host, "/tpaccept", "正在传送");
        expect(&mut w, guest, "/tpa", "原返回点不变");
        let events = w.take_events();
        let mut teleports = events
            .iter()
            .filter(|event| event.kind == abi::PLAYER_TELEPORT);
        assert!(teleports.next().unwrap().cancelled);
        assert!(teleports.next().is_none());
        assert_eq!(w.position(guest), Some(home));
        run(&mut w, guest, "/back", "还没有返回点");
        assert!(w.move_player(guest, [home[0] + 2., home[1], home[2]], true));
        w.tick(2);
        run(&mut w, guest, "/home", "已到达");
        assert_eq!(w.position(guest), Some(home));
    }
}
