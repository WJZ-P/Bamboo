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

mod preference {
    use super::*;

    // Preload markers before the real Join callback, including values the
    // current plugin must preserve instead of treating them as "not set".
    struct Fixture(Essentials);
    const FLAG: PersistentKey<i8> = PersistentKey::new("tpa_receiving");
    const TEXT: PersistentKey<String> = PersistentKey::new("tpa_receiving");

    impl Plugin for Fixture {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("savedflag", 0, 101)?;
            Ok(Self(Essentials::on_load(reg)?))
        }
        fn on_enable(&self) -> Status {
            self.0.on_enable()
        }
        fn on_disable(&self) -> Status {
            self.0.on_disable()
        }
        fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
            let api = self.0.api;
            let target = DataTarget::player(event.player);
            if matches!(event.data, bamboo_plugin::EventData::Join) {
                match api.player_name(event.player)?.as_str() {
                    "Host" => FLAG.set(api, target, &0)?,
                    "Future" => FLAG.set(api, target, &9)?,
                    "Bad" => TEXT.set(api, target, &"keep".to_owned())?,
                    _ => {}
                }
            }
            self.0.on_event(event, user)
        }
        fn on_command(&self, player: Handle, args: &str, user: u64) -> Result<(), Status> {
            if user != 101 {
                return self.0.on_command(player, args, user);
            }
            let api = self.0.api;
            let target = DataTarget::player(player);
            let flag = match FLAG.get(api, target) {
                Ok(Some(value)) => value.to_string(),
                Ok(None) => "missing".into(),
                Err(_) => TEXT.get(api, target)?.unwrap(),
            };
            api.message(player, &format!("saved={flag}"))
        }
    }
    export_plugin!(Fixture, static_when = test);

    #[test]
    fn preference_is_private_preserves_unknown_values_and_only_cancels_inbound_requests() {
        for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
            let mut builder = World::builder().mode(mode);
            register(&mut builder, bamboo_plugin_v1);
            let mut w = builder.build().unwrap();
            let guest = w.join("Guest").unwrap();
            let host = w.join("Host").unwrap();
            if mode != Mode::Lockstep {
                assert_ne!(w.island(guest), w.island(host));
            }
            run(&mut w, guest, "/tpatoggle", "已开启接收");
            run(&mut w, guest, "/savedflag", "saved=missing");
            run(&mut w, host, "/tpatoggle", "已关闭接收");
            run(&mut w, host, "/tpatoggle on Guest", "用法");
            for _ in 0..2 {
                run(&mut w, guest, "/tpa Host", "对方已关闭");
                assert!(w.take_output(host).is_empty());
            }
            run(
                &mut w,
                host,
                "/bamboo_essentials:tpatoggle on",
                "已开启接收",
            );
            run(&mut w, host, "/savedflag", "saved=1");
            run(&mut w, guest, "/tpa Host", "申请已发送");
            expect(&mut w, host, "/tpa", "Guest 想传送");
            run(&mut w, host, "/tpatoggle off", "已关闭接收");
            expect(&mut w, guest, "/tpatoggle off", "申请已取消");
            run(&mut w, host, "/savedflag", "saved=0");
            run(&mut w, host, "/tpaccept Guest", "没有匹配");
            run(&mut w, guest, "/tpacancel", "没有匹配");
            run(&mut w, host, "/tpa Guest", "申请已发送");
            run(&mut w, host, "/tpatoggle off", "已关闭接收");
            run(&mut w, guest, "/tpdeny Host", "已拒绝");
            for (name, expected) in [("Future", "saved=9"), ("Bad", "saved=keep")] {
                let p = w.join(name).unwrap();
                run(&mut w, p, "/tpatoggle on", "原数据未修改");
                run(&mut w, p, "/savedflag", expected);
                run(&mut w, guest, &format!("/tpa {name}"), "对方已关闭");
                assert!(w.take_output(p).is_empty());
            }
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
