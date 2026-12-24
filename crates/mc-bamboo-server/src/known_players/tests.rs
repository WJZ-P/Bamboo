use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use mc_bamboo_game::management::roster::{Banned, Listed, Operator};
use serde_json::json;

use super::*;
use crate::timeline::{Event, LeaveReason};

fn banned(id: Uuid, reason: &str, expires_at_ms: Option<i64>) -> Banned {
    Banned {
        id,
        name: "Bad".into(),
        ban: Ban {
            reason: Some(reason.into()),
            expires_at_ms,
            source: "Server".into(),
        },
    }
}

struct Server {
    temp: tempfile::TempDir,
    rosters: Rosters,
    online: Vec<(Uuid, String)>,
    timeline: Option<Timeline>,
}

impl Server {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        for name in ["data", "stats", "advancements"] {
            fs::create_dir_all(temp.path().join("world/players").join(name)).unwrap();
        }
        Self {
            temp,
            rosters: Rosters::default(),
            online: Vec::new(),
            timeline: None,
        }
    }

    fn sources<T>(&self, look: impl FnOnce(Sources<'_>) -> T) -> T {
        look(Sources {
            server_dir: self.temp.path(),
            world_dir: &self.temp.path().join("world"),
            rosters: &self.rosters,
            online: &self.online,
            timeline: self.timeline.as_ref(),
        })
    }

    fn page(&self, query: &str, cursor: Option<&str>, limit: usize) -> KnownPage {
        self.sources(|sources| sources.page(query, cursor, limit).unwrap())
    }

    fn detail(&self, uuid: Uuid) -> PlayerDetail {
        self.sources(|sources| sources.detail(uuid).unwrap().unwrap())
    }

    fn file(&self, kind: &str, name: &str, bytes: &[u8], age: u64) -> PathBuf {
        let path = self.temp.path().join("world/players").join(kind).join(name);
        fs::write(&path, bytes).unwrap();
        let time = SystemTime::now() - Duration::from_secs(age);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
        path
    }

    /// 目录里每个文件的内容和时间。 / Every file with its content and time.
    fn everything(&self) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.temp.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let time = fs::metadata(&path).unwrap().modified().unwrap();
                    files.insert(path.clone(), (fs::read(&path).unwrap(), time));
                }
            }
        }
        files
    }
}

fn id(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

fn names(page: &KnownPage) -> Vec<&str> {
    page.players.iter().map(|player| &*player.name).collect()
}

fn save() -> Vec<u8> {
    let data = PlayerData {
        position: [1.5, 64.0, -2.5],
        dimension: "minecraft:the_nether".to_owned(),
        respawn: Some(mc_bamboo_storage::player_data::RespawnConfig {
            dimension: "minecraft:overworld".to_owned(),
            pos: [7, 70, 8],
            yaw: 0.0,
            pitch: 0.0,
            forced: false,
        }),
        ..PlayerData::default()
    };
    data.to_gzip().unwrap()
}

#[test]
fn everyone_with_a_save_is_listed_latest_first_and_pages_fit_together() {
    let mut server = Server::new();
    assert_eq!(server.page("", None, 50).total, 0);
    let mut cache = Vec::new();
    for number in 1..=9 {
        // 9 走得最早。 / 9 left first.
        server.file(
            "data",
            &format!("{}.dat", id(number)),
            b"x",
            number as u64 * 100,
        );
        cache.push(json!({ "uuid": id(number).to_string(), "name": format!("Player{number}") }));
    }
    // 不算人的、只剩旧份的、重名的两个文件。
    // Not a player, only an old copy left, and two files of one player.
    server.file(
        "data",
        &format!("{}_corrupted_2026-01-01.dat", id(1)),
        b"x",
        0,
    );
    server.file("data", "ABCDEF00-0000-0000-0000-000000000001.dat", b"x", 0);
    server.file("data", "notes.dat", b"x", 0);
    server.file("data", &format!("{}.dat_old", id(1)), b"x", 5000);
    server.file("data", &format!("{}.dat_old", id(10)), b"x", 5000);
    fs::write(
        server.temp.path().join(USER_CACHE_FILE),
        serde_json::to_vec(&cache).unwrap(),
    )
    .unwrap();
    server.online = vec![
        (id(5), "Player5".to_owned()),
        (id(42), "Newcomer".to_owned()),
    ];
    server.rosters = Rosters {
        operators: vec![Operator {
            id: id(2),
            name: "Player2".into(),
            level: 3,
        }],
        whitelist: [(3, "Player3"), (77, "Never")]
            .map(|(number, name)| Listed {
                id: id(number),
                name: name.into(),
            })
            .into(),
        bans: vec![banned(id(10), "x", None)],
        ..Rosters::default()
    };

    let all = server.page("", None, 50);
    assert_eq!((all.total, &all.next), (11, &None));
    assert_eq!(
        names(&all),
        [
            "Player5", "Newcomer", "Player1", "Player2", "Player3", "Player4", "Player6",
            "Player7", "Player8", "Player9", "Bad"
        ]
    );
    let [five, _, one, two, three, .., bad] = &all.players[..] else {
        panic!()
    };
    assert!(five.online && !one.online && five.last_seen_ms > one.last_seen_ms);
    assert_eq!((one.op_level, two.op_level), (0, 3));
    assert!(three.whitelisted && !two.whitelisted && bad.banned && !three.banned);

    let mut cursor = None;
    let mut paged = Vec::new();
    loop {
        let page = server.page("", cursor.as_deref(), 3);
        assert_eq!(page.total, 11);
        paged.extend(page.players.iter().map(|player| player.uuid));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(
        paged
            .iter()
            .eq(all.players.iter().map(|player| &player.uuid))
    );
    let found = server.page(" pLAYER1 ", None, 50);
    assert_eq!((names(&found), found.total), (vec!["Player1"], 1));
    assert_eq!(server.page(&id(4).to_string(), None, 50).total, 1);
    assert_eq!(server.page("", Some("乱写的"), 0).players.len(), 1);
}

#[test]
fn a_detail_reads_the_files_and_damaged_ones_are_left_alone() {
    let mut server = Server::new();
    let (good, bad) = (id(1), id(2));
    server.file("data", &format!("{good}.dat"), &save(), 60);
    server.file(
        "stats",
        &format!("{good}.json"),
        br#"{"stats":{"minecraft:custom":{"minecraft:play_time":1200,"minecraft:deaths":3,"minecraft:mob_kills":4}},"DataVersion":1}"#,
        60,
    );
    server.file(
        "advancements",
        &format!("{good}.json"),
        br#"{"minecraft:story/root":{"criteria":{},"done":true},
            "minecraft:story/mine_stone":{"criteria":{},"done":false},
            "minecraft:recipes/misc/coal":{"criteria":{},"done":true},
            "pack:own":{"criteria":{},"done":true},"DataVersion":1}"#,
        60,
    );
    server.file("data", &format!("{bad}.dat"), b"not gzip", 30);
    server.file("stats", &format!("{bad}.json"), b"{\"stats\":", 30);
    server.file("advancements", &format!("{bad}.json"), b"\xff\xfe", 30);
    server.rosters = Rosters {
        bans: vec![banned(bad, "grief", Some(5))],
        ..Rosters::default()
    };
    let before = server.everything();

    let detail = server.detail(good);
    assert_eq!((detail.played_ms, detail.deaths), (60_000, 3));
    assert_eq!((detail.mob_kills, detail.player_kills), (4, 0));
    let advancements = detail.advancements.unwrap();
    assert_eq!(advancements.done, 1);
    assert!((100..300).contains(&advancements.total), "{advancements:?}");
    let last = detail.last_place.unwrap();
    assert_eq!(
        (&*last.dim, last.x, last.z),
        ("minecraft:the_nether", 1.5, -2.5)
    );
    assert_eq!(detail.respawn.unwrap().x, 7.0);
    assert_eq!(detail.ban, None);

    let empty = server.detail(bad);
    assert_eq!((empty.played_ms, empty.advancements), (0, None));
    assert_eq!((empty.last_place, empty.respawn), (None, None));
    assert_eq!(
        serde_json::to_value(empty.ban).unwrap(),
        json!({ "reason": "grief", "expiresAtMs": 5, "source": "Server" })
    );
    // 主文件坏了还有上一份。 / The previous copy stands in for a damaged file.
    let old = server.file("data", &format!("{bad}.dat_old"), &save(), 90);
    assert!(server.detail(bad).last_place.is_some());
    fs::remove_file(old).unwrap();
    assert!(
        server
            .sources(|sources| sources.detail(id(9)).unwrap())
            .is_none()
    );
    assert_eq!(server.everything(), before, "什么都没写、没改名");
}

#[test]
fn the_timeline_tells_first_visits_names_and_what_happened() {
    let mut server = Server::new();
    let (uuid, other) = (id(1), id(2));
    let timeline = Timeline::open(server.temp.path());
    let joined = |uuid: Uuid, name: &str, first| Event::Joined {
        uuid: uuid.to_string(),
        name: name.to_owned(),
        first,
    };
    timeline.record(&joined(uuid, "Old", true));
    for _ in 0..12 {
        timeline.record(&joined(other, "Other", false));
    }
    timeline.record(&joined(uuid, "Renamed", false));
    timeline.record(&Event::Left {
        uuid: uuid.to_string(),
        name: "Renamed".to_owned(),
        stayed_ms: 1,
        reason: LeaveReason::Quit,
        detail: None,
    });
    server.file("data", &format!("{uuid}.dat"), b"x", 0);
    let written = 5000;
    server.file("data", &format!("{other}.dat"), b"x", written);
    server.timeline = Some(timeline);

    let detail = server.detail(uuid);
    let kinds: Vec<_> = detail.recent.iter().map(|event| &event["kind"]).collect();
    assert_eq!(kinds, ["left", "joined", "joined"]);
    assert_eq!(detail.player.name, "Renamed");
    assert_eq!(
        detail.player.first_seen_ms,
        detail.recent[2]["atMs"].as_i64()
    );
    assert_eq!(
        detail.player.last_seen_ms,
        detail.recent[0]["atMs"].as_i64()
    );
    let detail = server.detail(other);
    assert_eq!(
        (detail.recent.len(), detail.player.first_seen_ms),
        (RECENT, None)
    );
    // 没有好好离开过，用存档的时刻。 / No clean exit, so the time of the save counts.
    let age = crate::timeline::now_ms() as i64 - detail.player.last_seen_ms.unwrap();
    assert!((4_990_000..5_060_000).contains(&age), "{age}");
}

/// 名字带 `-` 的线程不许没绑编号表就读物品，和界面真的用的线程一样。
/// Run on a thread that must not read items without tables, like the ones the panel really uses.
fn on_a_worker<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().name("panel-worker".into());
        worker.spawn_scoped(scope, work).unwrap().join().unwrap()
    })
}

#[test]
fn an_offline_inventory_comes_from_the_newest_readable_save_and_writes_nothing() {
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::components::archive::slots::SlottedItem;
    use mc_bamboo_protocol::item::ItemStack;

    let save = |count| {
        let mut data = PlayerData::from_gzip(&save()).unwrap();
        data.equipment.head = ItemStack::new(items::DIAMOND_HELMET, 1);
        data.inventory = vec![SlottedItem {
            slot: 4,
            stack: ItemStack::new(items::BAMBOO, count),
        }];
        data.to_gzip().unwrap()
    };
    let server = Server::new();
    let world = server.temp.path().join("world");
    let look = |uuid| on_a_worker(|| PlayerInventory::saved(&world, uuid, None));
    let uuid = id(1);
    assert_eq!(look(uuid), None);

    let main = server.file("data", &format!("{uuid}.dat"), &save(5), 60);
    server.file("data", &format!("{uuid}.dat_old"), &save(3), 6000);
    let before = server.everything();
    let new = look(uuid).unwrap();
    assert_eq!(
        (new.belongings.items[0].item.count, new.damaged),
        (5, false)
    );
    assert!(new.belongings.equipment.head.is_some());
    assert!(on_a_worker(|| server.detail(uuid)).last_place.is_some());
    assert_eq!(server.everything(), before);

    fs::write(&main, b"not gzip").unwrap();
    let old = look(uuid).unwrap();
    assert_eq!((old.belongings.items[0].item.count, old.damaged), (3, true));
    assert!(old.at_ms < new.at_ms);

    fs::remove_file(world.join(format!("players/data/{uuid}.dat_old"))).unwrap();
    let none = serde_json::to_value(look(uuid).unwrap()).unwrap();
    assert_eq!(
        none,
        json!({
            "uuid": uuid.to_string(), "source": "save", "atMs": null, "selected": 0,
            "equipment": { "head": null, "chest": null, "legs": null, "feet": null, "offhand": null },
            "items": [], "enderChest": [], "unreadable": 0, "damaged": true
        })
    );
}

/// 命令能造出套几百层的物品。界面读存档的线程栈只有 2 MB，爆掉的话整个服务器跟着没。
/// Commands can make items nested hundreds of levels deep. The panel reads saves on threads with
/// 2 MB of stack, and running out of it would take the whole server down.
#[test]
fn deeply_nested_items_do_not_exhaust_the_stack() {
    use mc_bamboo_nbt::{Compression, Tag, write_compressed};

    let compound = |fields: Vec<(&str, Tag)>| {
        let fields = fields.into_iter().map(|(name, tag)| (name.into(), tag));
        Tag::Compound(fields.collect())
    };
    let text = |text: &str| Tag::String(text.into());
    let nest = |inner: Tag, times: usize, wrap: &dyn Fn(Tag) -> Tag| {
        (0..times).fold(inner, |inner, _| wrap(inner))
    };
    let item = |components| {
        compound(vec![
            ("id", text("minecraft:bundle")),
            ("count", Tag::Int(1)),
            ("components", components),
        ])
    };
    let data = nest(compound(vec![]), 500, &|inner| compound(vec![("a", inner)]));
    let name = nest(compound(vec![("text", text("x"))]), 250, &|inner| {
        compound(vec![("text", text("a")), ("extra", Tag::List(vec![inner]))])
    });
    let hover = nest(compound(vec![("text", text("x"))]), 160, &|inner| {
        let event = vec![("action", text("show_text")), ("value", inner)];
        compound(vec![("text", text("a")), ("hover_event", compound(event))])
    });
    let bundle = nest(item(compound(vec![])), 160, &|inner| {
        item(compound(vec![(
            "minecraft:bundle_contents",
            Tag::List(vec![inner]),
        )]))
    });
    let shulker = nest(item(compound(vec![])), 120, &|inner| {
        let slot = compound(vec![("slot", Tag::Int(0)), ("item", inner)]);
        item(compound(vec![(
            "minecraft:container",
            Tag::List(vec![slot]),
        )]))
    });
    let items = [
        item(compound(vec![("minecraft:custom_data", data)])),
        item(compound(vec![("minecraft:custom_name", name)])),
        item(compound(vec![("minecraft:custom_name", hover)])),
        bundle,
        shulker,
    ];
    let count = items.len();
    let items = items.into_iter().zip(0..).map(|(item, slot)| {
        let Tag::Compound(mut fields) = item else {
            unreachable!()
        };
        fields.push(("Slot".into(), Tag::Byte(slot)));
        Tag::Compound(fields)
    });
    let Tag::Compound(mut fields) = PlayerData::from_gzip(&save()).unwrap().encode() else {
        unreachable!()
    };
    fields.retain(|(name, _)| name != "Inventory");
    fields.push(("Inventory".into(), Tag::List(items.collect())));
    let bytes = write_compressed("", &Tag::Compound(fields), Compression::Gzip).unwrap();

    let server = Server::new();
    server.file("data", &format!("{}.dat", id(1)), &bytes, 60);
    let world = server.temp.path().join("world");
    let found = on_a_worker(|| PlayerInventory::saved(&world, id(1), None).unwrap());
    assert!(!found.damaged);
    let listed = found.belongings.items.len();
    assert_eq!(listed + found.belongings.unreadable, count);
    assert!(listed >= 3, "{found:?}");
    assert!(on_a_worker(|| server.detail(id(1))).last_place.is_some());
}
