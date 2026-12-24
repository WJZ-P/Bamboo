//! 打开、改、关掉不在线的人的存档，和他进服、离服撞在一起时。
//! Opening, editing and closing the saves of offline players, and meeting them on their way in and
//! out.
use super::{
    super::{
        datapack_tests::WorldDir,
        tests::{Client, Harness},
    },
    region_tests::{At, JOBS, Job, Seen, Stage, turn},
    *,
};
use bamboo_plugin::{Api, DataTarget, PersistentKey, Status, abi};
use mc_bamboo_data::items::{DIAMOND, STONE};
use mc_bamboo_storage::{player_data::PlayerData, world_dir as files};
use std::sync::mpsc::{Receiver, channel};
use uuid::Uuid;

const COINS: PersistentKey<i32> = PersistentKey::new("coins");
const OPENED: u64 = 1;

struct Files {
    s: Stage,
    dir: WorldDir,
}

impl std::ops::Deref for Files {
    type Target = Stage;
    fn deref(&self) -> &Stage {
        &self.s
    }
}
impl std::ops::DerefMut for Files {
    fn deref_mut(&mut self) -> &mut Stage {
        &mut self.s
    }
}

fn start(name: &str, threads: usize) -> Files {
    let dir = WorldDir::new(&format!("player-files-{name}-{threads}"));
    let h = Harness::new_islands_with_save(2, dir.root(), threads);
    let s = Stage::on(h, turn());
    Files { s, dir }
}

fn id(uuid: Uuid) -> abi::Uuid {
    let (high, low) = uuid.as_u64_pair();
    abi::Uuid { high, low }
}

/// 打开以后做 `then`。 / Do `then` once it is open.
fn once_open<T: Send + 'static>(then: impl FnOnce(Api, u64) -> T + Send + 'static) -> Receiver<T> {
    let (send, receive) = channel();
    let job: Job = Box::new(move |api, file| drop(send.send(then(api, file))));
    JOBS.lock().unwrap().insert(OPENED, job);
    receive
}

impl Files {
    /// 照连接任务那样先读好存档再进服。 / Join with the saves read first, as a connection task does.
    fn join(&mut self, name: &str, uuid: Uuid) -> Client {
        let saves = self.s.h.inbox.load_player(self.dir.root(), uuid.as_bytes());
        self.s.h.join_with_saves(name, uuid, saves)
    }

    fn settle(&mut self, client: &Client) {
        self.h.confirm_teleport(client);
        self.h.load_player(client);
        self.h.receive_all_chunks(client);
    }

    /// 来过一趟，留下等级和一组石头。 / Someone who came once, leaving a level and some stone.
    fn visit(&mut self, uuid: Uuid, level: i32) {
        let client = self.join("Bob", uuid);
        self.settle(&client);
        let player = self.h.player_region(&client).players.get_mut(&client.id);
        let player = player.unwrap();
        player.experience.level = level;
        player.inventory.slots[36] = mc_bamboo_protocol::item::ItemStack::new(STONE, 5);
        self.h.leave(&client);
        self.ticks(1);
    }

    fn open<T: Send + 'static>(
        &mut self,
        uuid: Uuid,
        then: impl FnOnce(Api, u64) -> T + Send + 'static,
    ) -> T {
        let opened = once_open(then);
        let asked = self.ask(At::Here, move |api, _| api.open_player(id(uuid), OPENED));
        assert_eq!(asked, Ok(()));
        self.wait(opened)
    }

    fn wait<T>(&mut self, answer: Receiver<T>) -> T {
        let mut got = None;
        self.until("回调", |_| {
            got = got.take().or_else(|| answer.try_recv().ok());
            got.is_some()
        });
        got.unwrap()
    }

    fn on_disk(&mut self, uuid: Uuid) -> Option<PlayerData> {
        assert!(self.h.world.master.host.flush_io());
        self.stored(uuid)
    }

    fn stored(&self, uuid: Uuid) -> Option<PlayerData> {
        let dir = files::WorldDir::new(self.dir.root());
        files::read_player_data(&dir, &files::player_uuid_string(uuid.as_bytes()))
    }
}

fn diamonds(api: Api, file: u64) -> i32 {
    let sample = api.new_item(DIAMOND, 1).unwrap();
    api.count_items(DataTarget::player_file(file), sample)
        .unwrap()
        .0
}

fn give(api: Api, file: u64, count: i32) {
    let item = api.new_item(DIAMOND, 1).unwrap();
    let left = api.give_item(DataTarget::player_file(file), item, count, 0);
    assert_eq!(left, Ok(0));
}

/// 刚走、还没写完就打开，读到的是最新的；改完关掉马上重进，拿到的是改过的。
/// Opened right after they left, before the write lands, it is the latest; closed and rejoined at
/// once, they get what was edited.
#[test]
fn a_save_is_read_edited_and_picked_up_by_the_next_join() {
    for threads in [0, 2] {
        let mut s = start("edit", threads);
        let bob = Uuid::from_u128(0xb0b);
        s.visit(bob, 3);
        s.visit(bob, 7);
        let file = s.open(bob, |api, file| {
            let me = DataTarget::player_file(file);
            let level = |api: Api| {
                let data = api.capture_player(file, abi::PART_EXPERIENCE).unwrap();
                let quota = mc_bamboo_nbt::Accounter::with_depth(1 << 24, 512);
                let tag = mc_bamboo_nbt::Reader::new(&data, quota).tag().unwrap();
                PlayerData::decode(&tag).unwrap().xp_level
            };
            assert_eq!(level(api), 7);
            assert_eq!(api.copy_slot(me, 0).unwrap().info(api).unwrap().id, STONE);
            give(api, file, 70);
            assert_eq!(diamonds(api, file), 70);
            let sample = api.new_item(DIAMOND, 1).unwrap();
            assert_eq!(api.take_items(me, sample, 6, 0), Ok(6));
            let gem = api.new_item(DIAMOND, 1).unwrap();
            for slot in [0, 39, 40, 203] {
                api.write_slot(me, slot, gem).unwrap();
                assert_eq!(api.copy_slot(me, slot).unwrap().info(api).unwrap().count, 1);
            }
            assert_eq!(api.write_slot(me, 41, gem), Err(Status::INVALID));
            assert_eq!(COINS.get(api, me), Ok(None));
            COINS.set(api, me, &12).unwrap();

            // 位置，和按部分写回。 / The location, and writing parts back.
            let to = abi::Location {
                dimension: 0,
                x: 100.5,
                y: 70.0,
                z: -20.5,
            };
            api.teleport(me, to, 90.0, 10.0, 0, 50).unwrap();
            let safe = api.teleport(me, to, 0.0, 0.0, abi::TELEPORT_SAFE, 51);
            assert_eq!(safe, Err(Status::INVALID));
            let far = abi::Location { x: 4e7, ..to };
            assert_eq!(api.teleport(me, far, 0.0, 0.0, 0, 51), Err(Status::INVALID));
            let old = api.capture_player(file, abi::PART_EXPERIENCE).unwrap();
            api.restore_player(file, &old, abi::PART_EXPERIENCE, 52)
                .unwrap();
            let missing = api.restore_player(file, &old, abi::PART_LOCATION, 53);
            assert_eq!(missing, Err(Status::INVALID));
            // 只有在线的人才有的，存档里没有。 / A save has nothing only online players have.
            assert_eq!(api.fire_ticks(me), Err(Status::INVALID));
            file
        });
        s.until_seen(Seen::Task(50));
        s.until_seen(Seen::Task(52));
        assert_eq!(s.on_disk(bob).unwrap().xp_level, 7);
        assert_eq!(s.on_disk(bob).unwrap().inventory.len(), 1, "没关就没写");
        let closed = s.ask(At::Here, move |api, _| {
            let me = DataTarget::player_file(file);
            [
                api.close_player(file, true),
                api.close_player(file, true),
                COINS.set(api, me, &1),
            ]
        });
        assert_eq!(
            closed,
            [Ok(()), Err(Status::NOT_FOUND), Err(Status::NOT_FOUND)]
        );
        let client = s.join("Bob", bob);
        s.settle(&client);
        let player = &s.h.player_region(&client).players[&client.id];
        assert_eq!(player.experience.level, 7);
        let count = |slot: usize| player.inventory.slots[slot].count;
        assert_eq!([count(36), count(5), count(45)], [1, 1, 1]);
        let held: i32 = player
            .inventory
            .slots
            .iter()
            .filter(|s| s.item == DIAMOND)
            .map(|s| s.count)
            .sum();
        assert_eq!(held, 64 + 3);
        assert_eq!(player.ender_chest.slots[3].item, DIAMOND);
        let at = player.position();
        assert_eq!([at.x, at.y, at.z], [100.5, 70.0, -20.5]);
        assert_eq!([player.yaw, player.pitch], [90.0, 10.0]);
        let handle = crate::plugin::handle(client.id);
        let coins = s.ask(At::Chunk(6, -2), move |api, _| {
            COINS.get(api, DataTarget::player(handle))
        });
        assert_eq!(coins, Ok(Some(12)));
        s.s.h.shut_down();
    }
}

/// 开着没关他就进服了：连接任务早就读过旧的，也用改过的；句柄从此指着他本人。
/// Joining while the save is still open: even with an old copy read long before, they get the edited
/// one, and the handle stands for the player from then on.
#[test]
fn someone_joining_takes_over_the_open_save() {
    for threads in [0, 2] {
        let mut s = start("join", threads);
        let bob = Uuid::from_u128(0xb0b2);
        s.visit(bob, 3);
        let early = s.s.h.inbox.load_player(s.dir.root(), bob.as_bytes());
        let file = s.open(bob, |api, file| {
            give(api, file, 9);
            file
        });
        let client = s.s.h.join_with_saves("Bob", bob, early);
        s.settle(&client);
        // 进到一半走掉也不丢：选存档那时就写了。 / Written while settling the join, so nothing
        // is lost if they give up halfway.
        let slots = s.on_disk(bob).unwrap().inventory.len();
        assert_eq!(slots, 2);
        let seen = s.ask(At::Here, move |api, _| {
            let me = DataTarget::player_file(file);
            give(api, file, 1);
            COINS.set(api, me, &4).unwrap();
            let sample = api.new_item(DIAMOND, 1).unwrap();
            let info = api.player_by_uuid(id(bob)).unwrap();
            assert_eq!(
                api.count_items(DataTarget::player(info.player), sample),
                api.count_items(me, sample)
            );
            assert_eq!(api.fire_ticks(me), Err(Status::INVALID));
            assert!(api.capture_player(file, abi::PART_INVENTORY).is_ok());
            diamonds(api, file)
        });
        assert_eq!(seen, 10);
        s.h.leave(&client);
        s.ticks(2);
        assert_eq!(s.on_disk(bob).unwrap().inventory[1].stack.count, 10);
        let gone = s.ask(At::Here, move |api, _| {
            let me = DataTarget::player_file(file);
            let used = COINS.get(api, me).map(|_| ());
            (used, api.close_player(file, false))
        });
        assert_eq!(gone, (Err(Status::GONE), Ok(())));
        s.s.h.shut_down();
    }
}

/// 打开和进服撞在一起，差几刻都行：回调一定来，给的那一颗恰好一颗。
/// Opening meets joining, a few ticks apart either way: the callback always comes, and the one
/// diamond given is there exactly once.
#[test]
fn opening_while_they_join_never_loses_or_doubles() {
    for threads in [0, 2] {
        for apart in 0..6 {
            let mut s = start(&format!("race-{apart}"), threads);
            let bob = Uuid::from_u128(0xb0b3);
            s.visit(bob, 3);
            let saves = s.s.h.inbox.load_player(s.dir.root(), bob.as_bytes());
            let opened = once_open(|api, file| {
                give(api, file, 1);
                api.close_player(file, true).unwrap();
            });
            let job: Job = Box::new(move |api, _| api.open_player(id(bob), OPENED).unwrap());
            JOBS.lock().unwrap().insert(8, job);
            let line = PlayRequest::unsigned_command("job 8 here");
            s.h.request(&s.alice, line);
            s.ticks(apart);
            let client = s.s.h.join_with_saves("Bob", bob, saves);
            s.settle(&client);
            s.wait(opened);
            s.ticks(3);
            let player = &s.h.player_region(&client).players[&client.id];
            let slots = player.inventory.slots.iter();
            let held: i32 = slots.filter(|s| s.item == DIAMOND).map(|s| s.count).sum();
            assert_eq!(held, 1, "差 {apart} 刻");
            s.s.h.shut_down();
        }
    }
}

/// 存档正在后台读，他进来改了东西又走了，都在主控看结果之前：给插件的是他走时存下的，不是先读到的。
/// While a save is being read they join, change and leave, all before the master looks at the
/// result: the plugin gets what was saved as they left, not what was read earlier.
#[test]
fn a_visit_while_the_save_is_read_voids_what_was_read() {
    for threads in [0, 2] {
        let mut s = start("visit", threads);
        let bob = Uuid::from_u128(0xb0b6);
        s.visit(bob, 3);
        assert_eq!(s.on_disk(bob).unwrap().xp_level, 3);
        let saves = s.s.h.inbox.load_player(s.dir.root(), bob.as_bytes());
        let opened = once_open(|api, file| {
            let data = api.capture_player(file, abi::PART_EXPERIENCE).unwrap();
            give(api, file, 1);
            api.close_player(file, true).unwrap();
            let quota = mc_bamboo_nbt::Accounter::with_depth(1 << 24, 512);
            let tag = mc_bamboo_nbt::Reader::new(&data, quota).tag().unwrap();
            PlayerData::decode(&tag).unwrap().xp_level
        });
        let asked = s.ask(At::Here, move |api, _| api.open_player(id(bob), OPENED));
        assert_eq!(asked, Ok(()));
        // 读到了旧的，主控还没看。 / The old one has been read and the master has not looked.
        s.until("开始读", |h| !h.world.plugin_tickets.files.0.is_empty());
        let reading = &mut s.h.world.plugin_tickets.files.0[0].reading;
        let old = reading.take().expect("在读").recv().unwrap();
        assert_eq!(old.as_ref().unwrap().xp_level, 3);
        let (again, read) = channel();
        again.send(old).unwrap();
        *reading = Some(read);
        let client = s.s.h.join_with_saves("Bob", bob, saves);
        let line = "experience set Bob 9 levels".to_owned();
        s.s.h.inbox.send(Inbound::ConsoleCommand(line)).unwrap();
        s.h.leave(&client);
        assert_eq!(s.wait(opened), 9);
        s.ticks(3);
        let data = s.on_disk(bob).unwrap();
        assert_eq!((data.xp_level, data.inventory.len()), (9, 2));
        s.s.h.shut_down();
    }
}

/// 关服时岛卡住回不来：离线的人的存档不在岛上，插件改过的照样写盘。
/// Stopping without a stuck island: saves of offline players are not on it, so what plugins edited
/// is still written.
#[test]
fn edited_saves_are_written_when_stopping_without_an_island() {
    let mut s = start("stuck", 0);
    let bobs = [0xb0b7, 0xb0b8].map(Uuid::from_u128);
    for bob in bobs {
        s.visit(bob, 3);
    }
    let files = bobs.map(|bob| {
        s.open(bob, |api, file| {
            give(api, file, 5);
            file
        })
    });
    let [closed, _open] = files;
    s.ask(At::Here, move |api, _| api.close_player(closed, true))
        .unwrap();
    assert!(s.s.h.world.shut_down_without_island().is_break());
    for bob in bobs {
        assert_eq!(s.stored(bob).unwrap().inventory.len(), 2);
    }
}

/// 存档里没有游戏模式和 UUID：写回去补的是进服时会用的，不是生存模式和一串零。
/// A save without a game mode or UUID gets what a join would use, not survival and zeros.
#[test]
fn fields_that_did_not_read_are_written_as_a_join_would_use_them() {
    let mut s = start("unread", 0);
    let bob = Uuid::from_u128(0xb0b9);
    s.visit(bob, 3);
    let mut data = s.on_disk(bob).unwrap();
    let mc_bamboo_nbt::Tag::Compound(mut keys) = data.encode() else {
        unreachable!()
    };
    keys.retain(|(key, _)| !["playerGameType", "UUID"].contains(&key.as_str()));
    let bytes = mc_bamboo_nbt::write_compressed(
        "",
        &mc_bamboo_nbt::Tag::Compound(keys),
        mc_bamboo_nbt::Compression::Gzip,
    );
    let dir = files::WorldDir::new(s.dir.root());
    let path = dir.player_dat(&files::player_uuid_string(bob.as_bytes()));
    std::fs::write(path, bytes.unwrap()).unwrap();
    s.open(bob, |api, file| {
        give(api, file, 5);
        api.close_player(file, true).unwrap();
    });
    s.ticks(2);
    data = s.on_disk(bob).unwrap();
    let mode = s.h.world.master.global.view().default_game_mode;
    assert_eq!(data.game_type, mode as i32);
    assert_ne!(mode, GameMode::Survival, "不然看不出来");
    assert_eq!(data.uuid, [0, 0, 0, 0xb0b9]);
}

/// 在线的人：到他的岛上回调，不管他在哪座岛；谁都能再打开一次。
/// Someone online: the callback runs on their island, wherever that is, and anyone may open again.
#[test]
fn an_online_player_is_opened_on_their_island() {
    for threads in [0, 2] {
        let mut s = start("online", threads);
        let bob = s.far("Bob", 408.5);
        let uuid = bob.uuid;
        for _ in 0..2 {
            let here = s.open(uuid, move |api, file| {
                let bob = api.player_by_uuid(id(uuid)).unwrap();
                give(api, file, 2);
                api.player(bob.player).map(|_| ())
            });
            assert_eq!(here, Ok(()));
        }
        let away = s.open(uuid, |_, file| file);
        let refused = s.ask(At::Here, move |api, _| {
            COINS.get(api, DataTarget::player_file(away))
        });
        assert_eq!(refused, Err(Status::NOT_OWNED), "Alice 的岛上没有他");
        s.s.h.shut_down();
    }
}

/// 拿着别人打开的存档句柄，读、写、关每条路都试一遍。
/// Tries the handle of a save someone else opened: every way to read, write and close it.
struct Snoop(Api);
static SNOOPED: std::sync::Mutex<Vec<Vec<Status>>> = std::sync::Mutex::new(Vec::new());

impl bamboo_plugin::Plugin for Snoop {
    fn on_load(reg: &bamboo_plugin::Registrar) -> Result<Self, Status> {
        reg.command("snoop", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_command(&self, _: u64, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let file = args.parse().map_err(|_| Status::INVALID)?;
        let save = DataTarget::player_file(file);
        let item = || api.new_item(DIAMOND, 1).unwrap();
        let away = abi::Location::default();
        let answers = vec![
            api.persistent_keys(save).err(),
            COINS.set(api, save, &9).err(),
            api.count_items(save, item()).err(),
            api.give_item(save, item(), 1, 0).err(),
            api.take_items(save, item(), 1, 0).err(),
            api.copy_slot(save, 0).err(),
            api.write_slot(save, 0, item()).err(),
            api.capture_player(file, abi::PART_ALL).err(),
            api.teleport(save, away, 0., 0., 0, 9).err(),
            api.close_player(file, false).err(),
        ];
        let answers = answers.into_iter().map(|error| error.unwrap_or(Status::OK));
        SNOOPED.lock().unwrap().push(answers.collect());
        Ok(())
    }
}
mod snoop {
    use super::Snoop;
    bamboo_plugin::export_plugin!(Snoop, static_when = test);
}

/// 存档只有打开它的插件能用，他在线时也一样。
/// A save is only for the plugin that opened it, also while its owner is online.
#[test]
fn a_save_another_plugin_opened_is_out_of_reach() {
    for threads in [0, 2] {
        let mut s = start("snoop", threads);
        super::region_tests::with_script_and(&mut s.h, "snoop", snoop::bamboo_plugin_v1);
        let bob = Uuid::from_u128(0xb0b9);
        s.visit(bob, 3);
        let mine = s.open(bob, |api, file| {
            give(api, file, 5);
            file
        });
        let alice = s.h.player(&s.alice).uuid;
        let online = s.open(alice, |_, file| file);
        SNOOPED.lock().unwrap().clear();
        for file in [mine, online] {
            let line = format!("snoop {file}");
            let ask = PlayRequest::unsigned_command(&line);
            s.s.h.request(&s.s.alice, ask);
            s.ticks(2);
            let answers = SNOOPED.lock().unwrap().pop().expect("问过了");
            assert_eq!(answers, vec![Status::NOT_FOUND; answers.len()]);
        }
        // 自己的照常。 / Its own keeps working.
        let left = s.ask(At::Here, move |api, _| {
            let left = diamonds(api, mine);
            api.close_player(mine, true).unwrap();
            api.close_player(online, true).unwrap();
            left
        });
        assert_eq!(left, 5);
        s.s.h.shut_down();
    }
}

#[test]
fn only_one_copy_per_person_and_only_people_who_played() {
    let mut s = start("one", 0);
    let bob = Uuid::from_u128(0xb0b4);
    s.visit(bob, 3);
    let file = s.open(bob, |_, file| file);
    let answers = s.ask(At::Here, move |api, _| {
        [
            api.open_player(id(bob), 60),
            api.open_player(id(Uuid::from_u128(0xdead)), 61),
            api.close_player(file + 1, true),
            api.close_player(0, true),
        ]
    });
    let unknown = Err(Status::NOT_FOUND);
    assert_eq!(answers, [Err(Status::BUSY), Ok(()), unknown, unknown]);
    s.until_seen(Seen::Retired(61, abi::RETIRED_GONE));
    // 关了、还没写完又要：等上一份写好再给。 / Asked for again before the closed one is written.
    let opened = once_open(diamonds);
    let asked = s.ask(At::Here, move |api, _| {
        give(api, file, 5);
        api.close_player(file, true).unwrap();
        api.open_player(id(bob), OPENED)
    });
    assert_eq!(asked, Ok(()));
    assert_eq!(s.wait(opened), 5);

    let last = s.ask(At::Here, |api, _| {
        let ask = |n: u32| api.open_player(id(Uuid::from_u128(0x5000 + u128::from(n))), 70);
        (0..256).map(ask).filter(|answer| answer.is_err()).count()
    });
    assert_eq!(last, 1, "已经开着一份，再开 255 份就满了");
    s.s.h.shut_down();
}

/// 不关：插件停用、关服时替它存；说了不存就不存。
/// Never closed: saved when the plugin is disabled or the server stops, but not when closed without
/// saving.
#[test]
fn a_save_left_open_is_written_when_the_plugin_or_server_stops() {
    for (how, kept) in [("discard", false), ("disable", true), ("stop", true)] {
        let mut s = start(how, 0);
        let bob = Uuid::from_u128(0xb0b5);
        s.visit(bob, 3);
        let file = s.open(bob, |api, file| {
            give(api, file, 5);
            file
        });
        match how {
            "discard" => s
                .ask(At::Here, move |api, _| api.close_player(file, false))
                .unwrap(),
            "disable" => {
                // 下一份还在打开就停用：不回调，也不留下什么。
                // Disabled while another is being opened: no callback and nothing left behind.
                let job: Job = Box::new(move |api, _| {
                    api.open_player(id(Uuid::from_u128(1)), 62).unwrap();
                    panic!("on purpose");
                });
                JOBS.lock().unwrap().insert(9, job);
                let line = PlayRequest::unsigned_command("job 9 here");
                s.h.request(&s.alice, line);
            }
            _ => {}
        }
        s.ticks(5);
        assert_eq!(s.take(), []);
        if how == "disable" {
            assert_eq!(s.on_disk(bob).unwrap().inventory.len(), 2);
        }
        s.s.h.shut_down();
        assert_eq!(
            s.stored(bob).unwrap().inventory.len(),
            1 + usize::from(kept)
        );
    }
}

/// 骑着马下线的人，挪了位置马也跟着，进服时不会又被带回原处。
/// Someone who logged off on a mount is moved together with it, not brought back by it.
#[test]
fn moving_a_save_moves_what_it_rides() {
    use mc_bamboo_nbt::Tag;
    let at = |v: [f64; 3]| Tag::List(v.map(Tag::Double).into());
    let compound = |keys: Vec<(&str, Tag)>| {
        let keys = keys.into_iter().map(|(key, tag)| (key.to_owned(), tag));
        Tag::Compound(keys.collect())
    };
    let boat = |pos| {
        let rider = compound(vec![("Pos", at(pos)), ("id", Tag::Int(1))]);
        let keys = vec![("Pos", at(pos)), ("Passengers", Tag::List(vec![rider]))];
        compound(vec![("Attach", Tag::Int(3)), ("Entity", compound(keys))])
    };
    let mut data = PlayerData {
        root_vehicle: Some(boat([1.0, 2.0, 3.0])),
        sleeping_pos: Some([1, 2, 3]),
        fall_distance: 90.0,
        ..PlayerData::default()
    };
    let to = [9.5, 80.0, -4.5];
    crate::plugin::player_files::move_to(&mut data, DimId::Nether, to, [45.0, 5.0]);
    assert_eq!(data.root_vehicle, Some(boat(to)));
    assert_eq!((data.position, data.rotation), (to, [45.0, 5.0]));
    assert_eq!(data.dimension, "minecraft:the_nether");
    assert_eq!((data.sleeping_pos, data.fall_distance), (None, 0.0));
}
