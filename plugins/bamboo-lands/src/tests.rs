use super::*;
use bamboo_plugin_test::{Click, Face, Output, Player, World};
use std::{fs, path::Path};
use tempfile::tempdir;

fn example() -> Claim {
    Claim {
        name: "house".into(),
        dimension: Dimension::Overworld,
        owner: [0, 1],
        owner_name: "A".into(),
        trusted: Vec::new(),
        min: [-2, -1, -2],
        max: [1, 3, 1],
    }
}

#[test]
fn inclusive_three_dimensional_claims_and_dimension_names_survive_reload() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    assert!(Store::open(dir.path()).is_err());
    let c = example();
    assert_eq!(bounds([1, -1, -2], [-2, 3, 1]), (c.min, c.max));
    assert!(c.contains(c.dimension, c.min));
    assert!(c.contains(c.dimension, c.max));
    assert!(!c.contains(Dimension::End, c.max));
    assert!(!c.contains(c.dimension, [0, 4, 0]));
    store.create(c.clone()).unwrap().unwrap();
    let claim = |name: &str, min, max| Claim {
        name: name.to_owned(),
        min,
        max,
        ..c.clone()
    };
    for denied in [
        claim("overlap", c.max, [10, 4, 10]),
        claim("House", [3, 4, 5], [6, 7, 8]),
        claim("invalid name", [3, 4, 5], [6, 7, 8]),
        claim("wide", [i32::MIN, 0, 0], [i32::MAX, 0, 0]),
    ] {
        assert!(store.create(denied).unwrap().is_err());
    }
    store
        .create(claim("roof", [-2, 4, -2], [1, 4, 1]))
        .unwrap()
        .unwrap();
    store
        .create(Claim {
            dimension: Dimension::Nether,
            ..c.clone()
        })
        .unwrap()
        .unwrap();
    drop(store);
    assert!(
        fs::read_to_string(dir.path().join("lands.json"))
            .unwrap()
            .contains("minecraft:the_nether")
    );
    let restored = Store::open(dir.path()).unwrap();
    assert_eq!(restored.read(|list| list.len()), 3);
    assert!(
        restored
            .remove(&Claim {
                owner: [0, 2],
                ..c.clone()
            })
            .unwrap()
            .is_err()
    );
    restored.remove(&c).unwrap().unwrap();
    drop(restored);
    assert_eq!(Store::open(dir.path()).unwrap().read(|list| list.len()), 2);
}

#[test]
fn corrupt_data_and_failed_replacements_do_not_reset_the_registry() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("lands.json");
    fs::write(&file, "{").unwrap();
    assert!(Store::open(dir.path()).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
    fs::remove_file(&file).unwrap();
    let store = Store::open(dir.path()).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(store.create(example()).is_err());
    assert_eq!(store.read(|list| list.len()), 0);
}

#[test]
fn competing_creates_can_only_claim_once() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| store.create(example()).unwrap()))
            .collect();
        assert_eq!(
            jobs.into_iter()
                .map(|t| t.join().unwrap())
                .filter(Result::is_ok)
                .count(),
            1
        );
    });
    drop(store);
    assert_eq!(Store::open(dir.path()).unwrap().read(|list| list.len()), 1);
}

#[test]
fn concurrent_grants_do_not_overwrite_each_other_or_allow_stale_deletion() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let c = example();
    store.create(c.clone()).unwrap().unwrap();
    let grant = |n| {
        store
            .membership(
                c.owner,
                c.dimension,
                "HOUSE",
                Membership::Trust(Builder {
                    uuid: [1, n],
                    name: format!("Builder{n}"),
                }),
            )
            .unwrap()
    };
    std::thread::scope(|scope| {
        for n in 0..16 {
            let grant = &grant;
            scope.spawn(move || grant(n).unwrap());
        }
    });
    assert!(grant(17).is_err());
    assert!(store.remove(&c).unwrap().is_err());
    assert!(
        store
            .membership(
                c.owner,
                Dimension::Nether,
                "house",
                Membership::Revoke("Builder0")
            )
            .unwrap()
            .is_err()
    );
    assert!(
        store
            .membership([1, 0], c.dimension, "house", Membership::Revoke("Builder0"))
            .unwrap()
            .is_err()
    );
    drop(store);
    let restored = Store::open(dir.path()).unwrap();
    restored.read(|claims| {
        assert_eq!(claims[0].trusted.len(), 16);
        assert!((0..16).all(|n| claims[0].allows([1, n])));
    });
    restored
        .membership(
            c.owner,
            c.dimension,
            "house",
            Membership::Revoke("builder0"),
        )
        .unwrap()
        .unwrap();
    drop(restored);
    Store::open(dir.path())
        .unwrap()
        .read(|claims| assert!(!claims[0].allows([1, 0])));
}

// The harness starts players with an empty inventory. Supply a stone for right clicks
// through a separate test-only plugin, without adding a backdoor to the shipped command.
mod kit {
    use super::*;
    struct Kit(Api);
    impl Plugin for Kit {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("kit", 0, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, p: abi::Handle, _: &str, _: u64) -> Result<(), Status> {
            let id = self.0.registry_id(abi::REGISTRY_ITEM, "minecraft:stone")?;
            self.0.set_inventory_slot(p, 0, abi::Item { id, count: 3 })
        }
    }
    export_plugin!(Kit, static_when = test);
}

fn world(dir: &Path) -> World {
    let mut builder = World::builder();
    // SAFETY: the two static SDK descriptors are used by one live world at a time.
    unsafe {
        builder.register("bamboo_lands", dir, bamboo_plugin_v1);
        builder.register("kit", dir, kit::bamboo_plugin_v1);
    }
    builder.build().unwrap()
}

fn command(w: &mut World, p: Player, cmd: &str, reply: &str) {
    w.take_output(p);
    assert!(w.command(p, cmd));
    w.tick(2);
    let out = w.take_output(p);
    let found = out.iter().any(|msg| {
        matches!(msg, Output::SystemMessage { text, .. } if text.literal().is_some_and(|s| s.contains(reply)))
    });
    assert!(found, "{cmd}: {out:?}");
}

#[test]
fn real_commands_block_strangers_and_require_owner_confirmation() {
    let manifest: toml::Table = toml::from_str(include_str!("../plugin.toml")).unwrap();
    assert_eq!(manifest["id"].as_str(), Some("bamboo_lands"));
    assert_eq!(
        manifest["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        manifest["abi"].as_integer(),
        Some(i64::from(abi::ABI_MAJOR))
    );
    let dir = tempdir().unwrap();
    let mut w = world(dir.path());
    let a = w.join("Alice").unwrap();
    let b = w.join("Bob").unwrap();
    command(&mut w, a, "/res pos1", "已选第 1 点");
    let [x, y, z] = w.position(a).unwrap();
    assert!(w.move_player(a, [x + 2.0, y, z], true));
    w.tick(2);
    command(&mut w, a, "/bamboo_lands:res pos2", "已选第 2 点");
    command(&mut w, a, "/res create 小屋", "已创建领地");
    command(&mut w, b, "/res info", "领主 Alice");
    command(&mut w, b, "/res remove 小屋", "没有属于你的");
    command(&mut w, b, "/res confirm", "没有待确认");
    command(&mut w, a, "/res list", "小屋");
    let target = [9, -61, 8];
    assert!(w.set_block(target, "minecraft:stone"));
    w.take_events();
    assert!(w.click_block(b, target, Face::Up, Click::Left));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && e.cancelled)
    );
    assert_eq!(w.block(target).unwrap().name, "minecraft:stone");
    assert!(w.click_block(a, target, Face::Up, Click::Left));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && !e.cancelled)
    );
    assert_eq!(w.block(target).unwrap().name, "minecraft:air");
    assert!(w.command(b, "kit"));
    w.tick(2);
    assert!(w.click_block(b, [9, -62, 8], Face::Up, Click::Right));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_PLACE && e.cancelled)
    );
    assert_eq!(w.block(target).unwrap().name, "minecraft:air");
    command(&mut w, a, "/res trust 小屋 B", "找不到这位在线玩家");
    command(&mut w, a, "/res trust 小屋 Alice", "领主自己");
    command(&mut w, a, "/res trust 小屋 bOB", "已授权 Bob");
    command(&mut w, b, "/res info 小屋", "你可以建造");
    command(&mut w, b, "/res untrust 小屋 Bob", "没有属于你的");
    command(&mut w, b, "/res trust 小屋 Alice", "没有属于你的");
    command(&mut w, b, "/res remove 小屋", "没有属于你的");
    assert!(w.click_block(b, [9, -62, 8], Face::Up, Click::Right));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_PLACE && !e.cancelled)
    );
    assert_eq!(w.block(target).unwrap().name, "minecraft:stone");
    drop(w);
    let mut w = world(dir.path());
    // Test fixture assigns UUIDs by join order. Same UUID, different display name.
    let renamed = w.join("Alice2").unwrap();
    let friend = w.join("Bob2").unwrap();
    let stranger = w.join("Bob").unwrap();
    command(&mut w, renamed, "/res info 小屋", "登记名）：Bob");
    command(&mut w, renamed, "/res trust 小屋 Bob", "同名玩家");
    command(&mut w, renamed, "/res trust 小屋 Bob2", "已经有建造权限");
    assert!(w.click_block(stranger, target, Face::Up, Click::Left));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && e.cancelled)
    );
    assert!(w.click_block(friend, target, Face::Up, Click::Left));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && !e.cancelled)
    );
    drop(w);
    let mut w = world(dir.path());
    let renamed = w.join("Alice2").unwrap();
    command(&mut w, renamed, "/res untrust 小屋 bOb", "已撤销");
    let friend = w.join("Bob2").unwrap();
    assert!(w.click_block(friend, target, Face::Up, Click::Left));
    w.tick(2);
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && e.cancelled)
    );
    command(&mut w, renamed, "/res list", "小屋");
    command(&mut w, renamed, "/res remove 小屋", "30 秒");
    command(&mut w, renamed, "/res confirm", "已删除领地");
    command(&mut w, renamed, "/res list", "还没有领地");
}
