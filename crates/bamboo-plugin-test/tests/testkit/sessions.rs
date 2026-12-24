//! 进服、离开、重进、登录检查、服务器列表、重启。
//! Joining, leaving, coming back, login checks, the server list and restarts.
use crate::{probe, probed};
use bamboo_plugin_test::{Dimension, World};

#[test]
fn the_same_name_is_the_same_person() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        // 官方离线模式：MD5("OfflinePlayer:Alice")，版本 3。
        // Vanilla offline mode: MD5 of "OfflinePlayer:Alice", version 3.
        assert_eq!(
            world.uuid(alice).to_string(),
            "10920508-d5d8-3eed-93d2-92f193afe7d7"
        );
        let [x, y, z] = world.position(alice).unwrap();
        world.give(alice, "emerald", 3);
        assert!(world.walk(alice, [x, y, z + 2.0]));
        assert_eq!(
            world.join("Alice").unwrap_err(),
            "Alice could not join: already in this world; `leave` first"
        );
        assert!(world.leave(alice));
        world.tick(2);
        let again = world.join("Alice").unwrap();
        assert_eq!(world.inventory_slot(again, 0).unwrap().count, 3);
        assert_eq!(world.position(again), Some([x, y, z + 2.0]));
        assert!(world.position(alice).is_none(), "the old handle stays dead");
        let id = bamboo_uuid();
        let other = world.join_with("Other", |join| join.uuid(id)).unwrap();
        assert_eq!(world.uuid(other), id);
    });
}

fn bamboo_uuid() -> uuid::Uuid {
    "11111111-2222-3333-4444-555555555555".parse().unwrap()
}

#[test]
fn join_options_reach_the_plugin_and_the_world() {
    probed(|world| {
        let first = world.join("First").unwrap();
        let near = world.join_with("Near", |join| join.beside(first)).unwrap();
        assert_eq!(world.island(first), world.island(near));
        let nether = |join: bamboo_plugin_test::Join| {
            join.inside(Dimension::Nether, [8.5, 5.0, 8.5])
                .op(3)
                .locale("zh_cn")
                .host("a.example")
        };
        let far = world.join_with("Deep", nether).unwrap();
        let state = world.state(far);
        assert_eq!(
            (state.dimension, state.permission_level),
            (Dimension::Nether, 3)
        );
        let alone = world.join("Alone").unwrap();
        let apart = world.island(alone) != world.island(first);
        assert_eq!(apart, world.position(alone) != world.position(first));
        assert_eq!(
            world.join("bad name").unwrap_err(),
            "a player name must be 1–16 visible ASCII characters"
        );
    });
}

#[test]
fn logins_are_checked_by_vanilla_and_plugins() {
    probed(|world| {
        assert_eq!(world.try_login("Alice"), Ok(()));
        assert_eq!(world.try_login("Mallory"), Err("not you".into()));
        let from = |join: bamboo_plugin_test::Join| join.address("10.0.0.7");
        assert_eq!(
            world.try_login_with("Alice", from),
            Err("not from there".into())
        );
        assert_eq!(
            world.join("Mallory").unwrap_err(),
            "Mallory could not join: not you"
        );
        assert!(world.listed_nobody());
        let bob = world.join("Bob").unwrap();
        world.console("ban Bob too loud");
        world.tick(1);
        let reason = world.kicked(bob).unwrap().plain();
        assert!(reason.contains("banned"), "{reason}");
        assert!(world.try_login("Bob").unwrap_err().contains("too loud"));
    });
}

trait Nobody {
    fn listed_nobody(&mut self) -> bool;
}
impl Nobody for World {
    /// 被拒绝的人没有进来过。 / A refused player never came in.
    fn listed_nobody(&mut self) -> bool {
        self.ping().unwrap().sample.is_empty()
    }
}

#[test]
fn the_server_list_shows_what_plugins_made_of_it() {
    probed(|world| {
        world.join("Alice").unwrap();
        world.join("Bob").unwrap();
        let listing = world.ping().unwrap();
        assert_eq!(listing.motd.plain(), "A Minecraft Server for 2");
        assert_eq!((listing.online, listing.max), (2, 77));
        assert_eq!(listing.sample, ["Alice", "Bob"]);
        assert_eq!(listing.version, "26.3");
    });
}

#[test]
fn a_restart_keeps_the_world_the_players_and_the_operators() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.op(alice, 4);
        world.give(alice, "emerald", 2);
        let [x, y, z] = world.position(alice).unwrap();
        let gold = [x.floor() as i32 - 4, -55, 3];
        world.set_block(gold, "gold_block");
        let cow = world.spawn("cow", [x, y, z + 4.0]);
        let kept = world.directory("probe").join("kept.txt");
        std::fs::write(&kept, "yes").unwrap();
        world.tick(2);
        world.restart();
        assert!(world.position(alice).is_none());
        let alice = world.join("Alice").unwrap();
        assert_eq!(world.state(alice).permission_level, 4);
        assert_eq!(world.inventory_slot(alice, 0).unwrap().count, 2);
        assert_eq!(world.block(gold).unwrap().name, "minecraft:gold_block");
        world.wait_until("the cow is loaded again", 100, |world| {
            world.entity(&cow).is_some()
        });
        assert!(world.directory("probe").join("kept.txt").exists());
        assert_eq!(world.run(alice, "probe:do say up"), ["up"]);
    });
}

#[test]
fn files_and_directories_are_in_place_before_loading() {
    let own = tempfile::tempdir().unwrap();
    let world = World::builder()
        .plugin("probe", probe::bamboo_plugin_v1)
        .file("lang/en.toml", "hi = 1")
        .build()
        .unwrap();
    let written = world.directory("probe").join("lang/en.toml");
    assert_eq!(std::fs::read_to_string(&written).unwrap(), "hi = 1");
    drop(world);
    assert!(!written.exists(), "the temporary directory is cleaned up");
    let world = World::builder()
        .plugin("probe", probe::bamboo_plugin_v1)
        .directory(own.path())
        .build()
        .unwrap();
    assert_eq!(world.directory("probe"), own.path());
}
