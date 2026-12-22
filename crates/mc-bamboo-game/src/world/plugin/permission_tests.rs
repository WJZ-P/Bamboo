use super::{
    super::tests::{Client, Harness},
    *,
};
use bamboo_plugin::{
    Api, ArgumentKind, Arguments, CommandNode, CommandScope, Event, EventData, PermissionPlayer,
    Plugin, Registrar, Status, abi,
};
use mc_bamboo_data::packets::play::clientbound::{COMMANDS, SYSTEM_CHAT};
use std::sync::atomic::{AtomicU64, Ordering};

struct Gate {
    api: Api,
    bob: AtomicU64,
}

impl Plugin for Gate {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.permission_node("guard.bypass", 2)?;
        registrar.permission_node("guard.open", 0)?;
        registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        registrar.command("permquery", 0, 0)?;
        let nodes = [
            CommandNode {
                parent: None,
                name: "gated",
                kind: ArgumentKind::Literal,
                level: 0,
                execute: Some(0),
                suggest: None,
            },
            CommandNode {
                parent: Some(0),
                name: "oponly",
                kind: ArgumentKind::Literal,
                level: 3,
                execute: Some(1),
                suggest: None,
            },
        ];
        assert_eq!(
            registrar.command_tree_with_permissions(CommandScope::Sender, &nodes, &[None]),
            Err(Status::INVALID)
        );
        registrar.command_tree_with_permissions(
            CommandScope::Sender,
            &nodes,
            &[Some("guard.bypass"), None],
        )?;
        Ok(Self {
            api: registrar.api(),
            bob: AtomicU64::new(0),
        })
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if matches!(event.data, EventData::Join) && self.api.player_name(event.player)? == "Bob" {
            self.bob.store(event.player, Ordering::Relaxed);
        }
        Ok(())
    }

    fn on_parsed_command(
        &self,
        player: abi::Handle,
        _: Arguments<'_>,
        _: u64,
    ) -> Result<(), Status> {
        self.api.message(player, "gated callback ran")
    }

    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let target = if args.trim() == "bob" {
            self.bob.load(Ordering::Relaxed)
        } else {
            player
        };
        assert_eq!(
            self.api.has_permission(target, "bad node"),
            Err(Status::INVALID)
        );
        let known = self.api.has_permission(target, "guard.bypass")?;
        let open = self.api.has_permission(target, "guard.open")?;
        let foreign = self.api.has_permission(target, "foreign.unregistered")?;
        self.api
            .message(player, &format!("permissions {known} {open} {foreign}"))
    }
}

struct Provider<const SECOND: bool>;

impl<const SECOND: bool> Plugin for Provider<SECOND> {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        assert_eq!(
            registrar.permission_provider(7),
            if SECOND { Err(Status::REFUSED) } else { Ok(()) }
        );
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_permission(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        cookie: u64,
    ) -> Result<bool, Status> {
        assert_eq!(cookie, 7);
        assert_ne!(player.player, 0);
        assert_ne!((player.uuid.high, player.uuid.low), (0, 0));
        Ok(SECOND
            || player.name == "Alice" && matches!(node, "guard.bypass" | "foreign.unregistered"))
    }
}

mod gate {
    use super::Gate;
    bamboo_plugin::export_plugin!(Gate, static_when = test);
}
mod first {
    use super::Provider;
    bamboo_plugin::export_plugin!(Provider<false>, static_when = test);
}
mod second {
    use super::Provider;
    bamboo_plugin::export_plugin!(Provider<true>, static_when = test);
}

fn frames_mention_command(client: &Client, name: &str) -> bool {
    client
        .take_frames()
        .iter()
        .any(|f| f.id == COMMANDS && f.body.windows(name.len()).any(|n| n == name.as_bytes()))
}

fn command_says(h: &mut Harness, client: &Client, line: &str, text: &str) -> bool {
    client.take_frames();
    h.request(client, PlayRequest::unsigned_command(line));
    h.tick();
    client
        .take_frames()
        .iter()
        .any(|f| f.id == SYSTEM_CHAT && f.body.windows(text.len()).any(|n| n == text.as_bytes()))
}

#[test]
fn named_permissions_gate_queries_and_command_trees_in_both_drivers() {
    for threads in [0, 2] {
        for provider in [false, true] {
            let dir = super::super::datapack_tests::WorldDir::new("permission-plugin");
            let mut h = Harness::new_islands(2, threads);
            if let Some(session) = h.world.plugins.take() {
                session.hooks.disable();
                h.world.master.global.plugin_timers = Default::default();
            }
            let mut loader = mc_bamboo_plugin::Loader::default();
            unsafe {
                loader
                    .register("gate", dir.root(), gate::bamboo_plugin_v1())
                    .unwrap();
                if provider {
                    loader
                        .register("first", dir.root(), first::bamboo_plugin_v1())
                        .unwrap();
                    loader
                        .register("second", dir.root(), second::bamboo_plugin_v1())
                        .unwrap();
                }
            }
            h.world.install_plugins(loader.freeze().unwrap(), true);
            let alice = h.join("Alice");
            h.tick();
            assert_eq!(frames_mention_command(&alice, "gate:gated"), provider);
            // 等级相同、插件给的决定不同：不能拿到 Alice 那一份。
            // Same level, different decisions: must not get Alice's copy.
            let carol = h.join("Carol");
            h.tick();
            assert!(!frames_mention_command(&carol, "gate:gated"));
            h.confirm_teleport(&alice);
            h.load_player(&alice);
            h.receive_all_chunks(&alice);
            let bob = h.join_and_settle("Bob");
            h.move_to(&bob, 640.5, 8.5);
            h.receive_all_chunks(&bob);
            assert_ne!(
                h.world.islands.island_of_player(alice.id),
                h.world.islands.island_of_player(bob.id)
            );

            h.world.master.global.properties.op_permission_level = 2;
            h.player_region(&alice)
                .players
                .get_mut(&alice.id)
                .unwrap()
                .permission_level = 4;
            h.request(&alice, PlayRequest::unsigned_command("op Bob"));
            h.tick();
            assert_eq!(frames_mention_command(&bob, "gate:gated"), !provider);
            h.player_region(&alice)
                .players
                .get_mut(&alice.id)
                .unwrap()
                .permission_level = 0;
            assert_eq!(h.player(&bob).permission_level, 2);

            assert!(command_says(
                &mut h,
                &alice,
                "permquery",
                if provider {
                    "permissions true false true"
                } else {
                    "permissions false true false"
                }
            ));
            assert!(command_says(
                &mut h,
                &alice,
                "permquery bob",
                if provider {
                    "permissions false false false"
                } else {
                    "permissions true true false"
                }
            ));
            assert_eq!(
                command_says(&mut h, &alice, "gated", "gated callback ran"),
                provider
            );
            assert_eq!(
                command_says(&mut h, &bob, "gate:gated", "gated callback ran"),
                !provider
            );
            assert!(!command_says(
                &mut h,
                if provider { &alice } else { &bob },
                "gated oponly",
                "gated callback ran"
            ));
            h.world.plugins.as_ref().unwrap().hooks.disable();
        }
    }
}
