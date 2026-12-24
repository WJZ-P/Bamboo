use super::*;
use bamboo_plugin_test::{Click, Face, Output, Player, SignSide, World};
use std::{fs, path::Path};
use tempfile::tempdir;

fn example() -> Claim {
    Claim {
        name: "house".into(),
        dimension: Dimension::Overworld,
        owner: [0, 1],
        owner_name: "A".into(),
        trusted: Vec::new(),
        deny_guest_interaction: false,
        min: [-2, -1, -2],
        max: [1, 3, 1],
    }
}

#[test]
fn inclusive_three_dimensional_claims_and_dimension_names_survive_reload() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path(), Limits::default()).unwrap();
    assert!(Store::open(dir.path(), Limits::default()).is_err());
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
    let restored = Store::open(dir.path(), Limits::default()).unwrap();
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
    assert_eq!(
        Store::open(dir.path(), Limits::default())
            .unwrap()
            .read(|list| list.len()),
        2
    );
}

#[test]
fn legacy_claims_allow_clicks_and_invalid_interaction_settings_do_not_overwrite_the_file() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("lands.json");
    let original = r#"{"version":1,"claims":[{"name":"House","dimension":"minecraft:overworld","min":[-2,-1,-2],"max":[1,3,1],"owner":[0,1],"owner_name":"A","trusted":[{"uuid":[0,2],"name":"Friend"}]}]}"#;
    fs::write(&file, original).unwrap();
    let store = Store::open(dir.path(), Limits::default()).unwrap();
    let click = |dimension| {
        EventData::UseBlock(abi::UseBlock {
            dimension,
            pos: abi::BlockPos { x: 1, y: 3, z: 1 },
            ..Default::default()
        })
    };
    let old = store.read(|claims| {
        assert!(!denied(claims, &click(0), Some([0, 3])));
        assert!(!denied(claims, &click(0), None));
        claims[0].clone()
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    store
        .create(Claim {
            dimension: Dimension::End,
            ..old.clone()
        })
        .unwrap()
        .unwrap();
    store
        .edit_owned(
            old.owner,
            old.dimension,
            "house",
            ClaimEdit::DenyGuestInteraction(true),
        )
        .unwrap()
        .unwrap();
    assert!(store.remove(&old).unwrap().is_err());
    drop(store);
    Store::open(dir.path(), Limits::default())
        .unwrap()
        .read(|claims| {
            assert!(denied(claims, &click(0), Some([0, 3])));
            assert!(denied(claims, &click(0), None));
            assert!(!denied(claims, &click(0), Some([0, 1])));
            assert!(!denied(claims, &click(0), Some([0, 2])));
            assert!(!denied(claims, &click(2), Some([0, 3])));
            assert!(!denied(claims, &click(99), Some([0, 3])));
        });
    let mut invalid: serde_json::Value = serde_json::from_str(original).unwrap();
    invalid["claims"][0]["deny_guest_interaction"] = "false".into();
    let bytes = serde_json::to_vec(&invalid).unwrap();
    fs::write(&file, &bytes).unwrap();
    assert!(Store::open(dir.path(), Limits::default()).is_err());
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn corrupt_data_and_failed_replacements_do_not_reset_the_registry() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("lands.json");
    fs::write(&file, "{").unwrap();
    assert!(Store::open(dir.path(), Limits::default()).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
    fs::remove_file(&file).unwrap();
    let store = Store::open(dir.path(), Limits::default()).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(store.create(example()).is_err());
    assert_eq!(store.read(|list| list.len()), 0);
}

#[test]
fn competing_creates_can_only_claim_once() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path(), Limits::default()).unwrap();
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
    assert_eq!(
        Store::open(dir.path(), Limits::default())
            .unwrap()
            .read(|list| list.len()),
        1
    );
}

#[test]
fn concurrent_grants_and_interaction_edits_do_not_overwrite_each_other_or_allow_stale_deletion() {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path(), Limits::default()).unwrap();
    let c = example();
    store.create(c.clone()).unwrap().unwrap();
    let grant = |n| {
        store
            .edit_owned(
                c.owner,
                c.dimension,
                "HOUSE",
                ClaimEdit::Trust(Builder {
                    uuid: [1, n],
                    name: format!("Builder{n}"),
                }),
            )
            .unwrap()
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            store
                .edit_owned(
                    c.owner,
                    c.dimension,
                    "house",
                    ClaimEdit::DenyGuestInteraction(true),
                )
                .unwrap()
                .unwrap()
        });
        for n in 0..16 {
            let grant = &grant;
            scope.spawn(move || grant(n).unwrap());
        }
    });
    assert!(grant(17).is_err());
    assert!(store.remove(&c).unwrap().is_err());
    assert!(
        store
            .edit_owned(
                c.owner,
                Dimension::Nether,
                "house",
                ClaimEdit::Revoke("Builder0")
            )
            .unwrap()
            .is_err()
    );
    assert!(
        store
            .edit_owned([1, 0], c.dimension, "house", ClaimEdit::Revoke("Builder0"))
            .unwrap()
            .is_err()
    );
    drop(store);
    let restored = Store::open(dir.path(), Limits::default()).unwrap();
    restored.read(|claims| {
        assert_eq!(claims[0].trusted.len(), 16);
        assert!(claims[0].deny_guest_interaction);
        assert!((0..16).all(|n| claims[0].allows([1, n])));
    });
    restored
        .edit_owned(c.owner, c.dimension, "house", ClaimEdit::Revoke("builder0"))
        .unwrap()
        .unwrap();
    drop(restored);
    Store::open(dir.path(), Limits::default())
        .unwrap()
        .read(|claims| assert!(!claims[0].allows([1, 0])));
}

// The harness starts players with an empty inventory. Supply items for right clicks
// through a separate test-only plugin, without adding a backdoor to the shipped command.
mod kit {
    use super::*;
    pub static SIGN_NBT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    struct Kit(Api);
    impl Plugin for Kit {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("kit", 0, 0)?;
            reg.monitor(abi::CONTAINER_OPEN, false, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, p: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
            let (name, count) = match args.trim() {
                "snapshot" => {
                    let [x, y, z] = SIGN;
                    let bytes = self.0.read_block_entity(0, abi::BlockPos { x, y, z })?;
                    *SIGN_NBT.lock().unwrap() = bytes;
                    return Ok(());
                }
                "water" => ("minecraft:water_bucket", 1),
                "empty" => ("minecraft:bucket", 1),
                "snow" => ("minecraft:powder_snow_bucket", 1),
                _ => ("minecraft:stone", 3),
            };
            let id = self.0.registry_id(abi::REGISTRY_ITEM, name)?;
            self.0.set_inventory_slot(p, 0, abi::Item { id, count })
        }
    }
    export_plugin!(Kit, static_when = test);
}

const SIGN: Point = [9, -60, 8];

fn sign_nbt(w: &mut World, player: Player) -> Vec<u8> {
    // Use the actual saved block-entity codec, not a second model of sign state.
    assert!(w.command(player, "kit snapshot"));
    w.tick(2);
    let bytes = std::mem::take(&mut *kit::SIGN_NBT.lock().unwrap());
    assert!(!bytes.is_empty());
    bytes
}

#[test]
fn sign_updates_use_the_real_editor_and_do_not_overwrite_denied_text() {
    let _fixture = WORLD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    Store::open(dir.path(), Limits::default())
        .unwrap()
        .create(Claim {
            min: SIGN,
            max: SIGN,
            ..example()
        })
        .unwrap()
        .unwrap();
    let mut w = world(dir.path());
    let owner = w.join("Owner").unwrap();
    let stranger = w.join("Visitor").unwrap();
    let friend = w.join("Friend").unwrap();
    command(&mut w, owner, "/res trust house Friend", "已授权");
    assert!(w.set_block(SIGN, "minecraft:oak_sign"));
    let snapshot = sign_nbt(&mut w, owner);
    w.take_events();
    // Even the owner needs to open the editor through a normal block interaction.
    assert!(w.submit_sign(owner, SIGN, SignSide::Front, ["no editor"; 4]));
    w.tick(2);
    assert!(
        !w.take_events()
            .iter()
            .any(|event| event.kind == abi::SIGN_EDIT)
    );
    assert_eq!(sign_nbt(&mut w, owner), snapshot);

    let mut previous = snapshot;
    for (actor, side, text, deny) in [
        (owner, SignSide::Front, "Welcome", false),
        (stranger, SignSide::Front, "Spoiled", true),
        (friend, SignSide::Back, "Posted", false),
        (stranger, SignSide::Back, "Removed", true),
    ] {
        assert!(w.click_block(actor, SIGN, Face::Up, Click::Right));
        w.tick(2);
        w.take_events();
        assert!(w.submit_sign(actor, SIGN, side, [text, "", "", ""]));
        w.tick(2);
        let events = w.take_events();
        assert!(
            events
                .iter()
                .any(|e| e.kind == abi::SIGN_EDIT && e.cancelled == deny),
            "{text}: {events:?}"
        );
        let updated = sign_nbt(&mut w, owner);
        if deny {
            assert_eq!(updated, previous);
        } else {
            assert!(updated.windows(text.len()).any(|s| s == text.as_bytes()));
        }
        assert!(updated.windows(7).any(|s| s == b"Welcome"));
        previous = updated;
    }
}

// One static descriptor can only be registered by one test world at a time.
static WORLD_LOCK: Mutex<()> = Mutex::new(());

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
    let _fixture = WORLD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

#[test]
fn only_the_owner_can_toggle_visitor_clicks_on_the_target_claim() {
    let _fixture = WORLD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let base = [9, -61, 8];
    let other = [9, -61, 9];
    let mut w = world(dir.path());
    let owner = w.join("Owner").unwrap();
    let visitor = w.join("Visitor").unwrap();
    let friend = w.join("Friend").unwrap();
    for (name, pos) in [("Base", base), ("Other", other)] {
        assert!(w.move_player(owner, [9.5, -60.0, f64::from(pos[2]) + 0.5], true));
        w.tick(2);
        command(&mut w, owner, "/res pos1", "已选第 1 点");
        command(&mut w, owner, "/res pos2", "已选第 2 点");
        command(&mut w, owner, &format!("/res create {name}"), "已创建领地");
    }
    command(&mut w, visitor, "/res info Base", "访客右键：允许");
    command(&mut w, visitor, "/res interact Base deny", "没有属于你的");
    command(&mut w, owner, "/res interact Base on", "deny|allow");
    command(&mut w, owner, "/res trust Base Friend", "已授权");
    let click = |w: &mut World, p, pos, cancel| {
        w.take_events();
        assert!(w.click_block(p, pos, Face::Up, Click::Right));
        w.tick(2);
        let events = w.take_events();
        assert!(
            events
                .iter()
                .any(|e| e.kind == abi::USE_BLOCK && e.cancelled == cancel),
            "{p:?}, {pos:?}: {events:?}"
        );
        events
            .iter()
            .any(|e| e.kind == abi::CONTAINER_OPEN && !e.cancelled)
    };
    let toggle = |w: &mut World, p, pos, block, cancel| {
        assert!(w.set_block(pos, block));
        let before = w.block(pos).unwrap();
        click(w, p, pos, cancel);
        let after = w.block(pos).unwrap();
        assert_eq!(after.name, before.name);
        assert_eq!(after == before, cancel, "{block} by {p:?}");
    };
    toggle(&mut w, visitor, base, "minecraft:stone_button", false);
    command(&mut w, owner, "/res interact bASe deny", "访客右键：禁止");
    command(&mut w, friend, "/res interact Base allow", "没有属于你的");
    command(&mut w, visitor, "/res info Base", "访客右键：禁止");
    command(&mut w, visitor, "/res info Other", "访客右键：允许");
    toggle(&mut w, visitor, other, "minecraft:stone_button", false);
    for block in ["minecraft:stone_button", "minecraft:oak_door"] {
        toggle(&mut w, visitor, base, block, true);
        toggle(&mut w, owner, base, block, false);
        toggle(&mut w, friend, base, block, false);
    }
    assert!(w.set_block(base, "minecraft:chest"));
    assert!(!click(&mut w, visitor, base, true));
    assert!(click(&mut w, friend, base, false));
    drop(w);
    let mut w = world(dir.path());
    let owner = w.join("Owner").unwrap();
    let visitor = w.join("Visitor").unwrap();
    command(&mut w, owner, "/res info Base", "访客右键：禁止");
    assert!(w.set_block(base, "minecraft:chest"));
    assert!(!click(&mut w, visitor, base, true));
    command(&mut w, owner, "/res interact Base allow", "访客右键：允许");
    assert!(click(&mut w, visitor, base, false));
}

#[test]
fn players_can_only_use_buckets_in_their_own_or_trusted_claims() {
    let _fixture = WORLD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let mut w = world(dir.path());
    let owner = w.join("Owner").unwrap();
    let guest = w.join("Visitor").unwrap();
    let friend = w.join("Friend").unwrap();
    command(&mut w, owner, "/res pos1", "已选第 1 点");
    assert!(w.move_player(owner, [10.5, -60.0, 8.5], true));
    w.tick(2);
    command(&mut w, owner, "/res pos2", "已选第 2 点");
    command(&mut w, owner, "/res create Base", "已创建领地");
    command(&mut w, owner, "/res trust Base Friend", "已授权");
    let pos = [9, -61, 8];
    assert!(w.set_block(pos, "minecraft:cauldron"));
    for (p, item, event, cancel, result) in [
        (
            guest,
            "water",
            abi::BUCKET_EMPTY,
            true,
            "minecraft:cauldron",
        ),
        (
            owner,
            "water",
            abi::BUCKET_EMPTY,
            false,
            "minecraft:water_cauldron",
        ),
        (
            guest,
            "empty",
            abi::BUCKET_FILL,
            true,
            "minecraft:water_cauldron",
        ),
        (
            friend,
            "empty",
            abi::BUCKET_FILL,
            false,
            "minecraft:cauldron",
        ),
    ] {
        assert!(w.command(p, &format!("kit {item}")));
        w.tick(2);
        let before = w.inventory_slot(p, 0).unwrap();
        w.take_events();
        assert!(w.click_block(p, pos, Face::Up, Click::Right));
        w.tick(2);
        let events = w.take_events();
        assert!(
            events
                .iter()
                .any(|e| e.kind == event && e.cancelled == cancel),
            "{item} {p:?}: {events:?}"
        );
        assert_eq!(w.block(pos).unwrap().name, result);
        if cancel {
            assert_eq!(w.inventory_slot(p, 0), Some(before));
        }
    }
    // The floor belongs to Base, but the cell above it does not.
    assert!(w.set_block(pos, "minecraft:stone"));
    assert!(w.command(guest, "kit snow"));
    w.tick(2);
    let before = w.inventory_slot(guest, 0).unwrap();
    command(&mut w, owner, "/res interact Base deny", "访客右键：禁止");
    w.take_events();
    assert!(w.click_block(guest, pos, Face::Up, Click::Right));
    w.tick(2);
    let events = w.take_events();
    assert!(
        events
            .iter()
            .any(|e| e.kind == abi::USE_BLOCK && e.cancelled)
    );
    assert!(!events.iter().any(|e| e.kind == abi::BUCKET_EMPTY));
    assert_eq!(w.inventory_slot(guest, 0), Some(before));
    assert_eq!(w.block([9, -60, 8]).unwrap().name, "minecraft:air");
    command(&mut w, owner, "/res interact Base allow", "访客右键：允许");
    assert!(w.click_block(guest, pos, Face::Up, Click::Right));
    w.tick(2);
    assert_eq!(w.block([9, -60, 8]).unwrap().name, "minecraft:powder_snow");
    assert!(
        w.take_events()
            .iter()
            .any(|e| e.kind == abi::BUCKET_EMPTY && !e.cancelled)
    );
}

#[test]
fn sign_text_checks_both_sides_at_the_actual_position_and_dimension() {
    let mut claim = example();
    claim.trusted.push(Builder {
        uuid: [0, 2],
        name: "Builder".into(),
    });
    let claims = [claim];
    let pos = abi::BlockPos { x: 0, y: 3, z: 0 };
    for side in [0, 1] {
        for dimension in [0, 1, 2] {
            let data = EventData::SignEdit(dimension, pos, side, ["line", "", "", ""]);
            assert_eq!(denied(&claims, &data, Some([0, 3])), dimension == 0);
            assert!(!denied(&claims, &data, Some([0, 1])));
            assert!(!denied(&claims, &data, Some([0, 2])));
        }
    }
    let adjacent = EventData::SignEdit(0, abi::BlockPos { y: 4, ..pos }, 0, ["", "", "", ""]);
    assert!(!denied(&claims, &adjacent, Some([0, 3])));
    assert!(protected_cell(&EventData::ContainerOpen(abi::ContainerOpen::default())).is_none());
}

#[test]
fn configuration_round_trip_and_invalid_policy_do_not_rewrite_files() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    assert_eq!(
        Limits::load(dir.path()).unwrap(),
        (Limits::default(), Vec::new())
    );
    assert!(path.is_file());
    fs::write(&path, "max_width = 9").unwrap();
    assert_eq!(
        Limits::load(dir.path()).unwrap().0,
        Limits {
            max_width: 9,
            ..Default::default()
        }
    );
    for invalid in [
        "max_width=0",
        "max_depth=-1",
        "max_height=1025",
        "max_claims=4097",
        "max_claims_per_player=129",
        "max_claims = 'bad'",
    ] {
        fs::write(&path, invalid).unwrap();
        assert!(Limits::load(dir.path()).is_err(), "{invalid}");
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }
    // 写错名字的只提醒，别的照样生效。 / A misspelt name is only reported; the rest still counts.
    fs::write(&path, "max_width = 9\nmax_dept = 3").unwrap();
    let (limits, notes) = Limits::load(dir.path()).unwrap();
    assert_eq!((limits.max_width, limits.max_depth), (9, 128));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("config.toml:2 "), "{notes:?}");
    assert!(notes[0].contains("max_depth"), "{notes:?}");
}

#[test]
fn only_new_claims_obey_count_and_axis_limits() {
    let dir = tempdir().unwrap();
    let limits = Limits {
        max_width: 4,
        max_height: 5,
        max_depth: 4,
        max_claims_per_player: 1,
        max_claims: 2,
    };
    let store = Store::open(dir.path(), limits).unwrap();
    for axis in 0..3 {
        let mut claim = example();
        claim.max[axis] += 1;
        assert!(
            store
                .create(claim)
                .unwrap()
                .unwrap_err()
                .contains("尺寸上限")
        );
    }
    store.create(example()).unwrap().unwrap();
    let mut second = Claim {
        dimension: Dimension::End,
        ..example()
    };
    assert!(
        store
            .create(second.clone())
            .unwrap()
            .unwrap_err()
            .contains("你的领地数量")
    );
    second.owner = [0, 2];
    store.create(second).unwrap().unwrap();
    let third = Claim {
        dimension: Dimension::Nether,
        owner: [0, 3],
        ..example()
    };
    assert!(
        store
            .create(third)
            .unwrap()
            .unwrap_err()
            .contains("本服领地数量")
    );
}

#[test]
fn stricter_and_invalid_configuration_preserve_all_historical_claims() {
    let _fixture = WORLD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "max_width=200").unwrap();
    let store = Store::open(dir.path(), Limits::load(dir.path()).unwrap().0).unwrap();
    let old = Claim {
        min: [9, -61, 8],
        max: [208, -61, 8],
        ..example()
    };
    store.create(old.clone()).unwrap().unwrap();
    store
        .create(Claim {
            dimension: Dimension::End,
            ..old
        })
        .unwrap()
        .unwrap();
    drop(store);
    let snapshot = dir.path().join("lands.json");
    let saved = fs::read(&snapshot).unwrap();
    for config in [
        "max_width=1\nmax_claims=1\nmax_claims_per_player=1",
        "max_width=0",
    ] {
        fs::write(&path, config).unwrap();
        let mut w = world(dir.path());
        w.join("Owner").unwrap();
        let visitor = w.join("Visitor").unwrap();
        command(&mut w, visitor, "/res info house", "领主 A");
        command(
            &mut w,
            visitor,
            "/res",
            if config.ends_with('0') {
                "全服 1024 块"
            } else {
                "全服 1 块"
            },
        );
        let target = [9, -61, 8];
        assert!(w.set_block(target, "minecraft:stone"));
        assert!(w.click_block(visitor, target, Face::Up, Click::Left));
        w.tick(2);
        assert_eq!(w.block(target).unwrap().name, "minecraft:stone");
        assert!(
            w.take_events()
                .iter()
                .any(|e| e.kind == abi::BLOCK_BREAK && e.cancelled)
        );
        drop(w);
        assert_eq!(fs::read(&snapshot).unwrap(), saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
    }
}
