//! 1.4 的玩家函数，照插件的用法从 SDK 调。 / The 1.4 player functions, called through the SDK.
use super::super::tests::{Client, Frame, Harness};
use super::*;
use bamboo_plugin::{
    Api, Event, EventData, Plugin, Registrar, ResourcePack, Status, TitleTimes, abi,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{items, packets::play::clientbound, registries::mob_effect};
use mc_bamboo_protocol::{
    codec::Reader,
    item::ItemStack,
    packet::play::{ABILITY_FLAG_FLYING, GameMode},
};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

type Work = Box<dyn FnOnce(Api, u64) + Send>;
/// 等着在插件里跑的闭包，按号取。 / Closures waiting to run inside the plugin, by number.
static WORK: Mutex<BTreeMap<u64, Work>> = Mutex::new(BTreeMap::new());
/// 回执：号和是不是办成了。 / Receipts: the number and whether it succeeded.
static RECEIPTS: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
/// 玩家的 UUID 对应的事件记录。 / Events seen, by player UUID.
static EVENTS: Mutex<Vec<(String, &str)>> = Mutex::new(Vec::new());
static SERIAL: AtomicU64 = AtomicU64::new(1);
/// 静态登记的插件整个进程只有一份，用它的测试一个一个来。
/// A statically registered plugin exists once per process, so tests using it take turns.
static TURN: Mutex<()> = Mutex::new(());

/// 名字里带这几个字的人，对应的事都拦下。 / Players with these in their name get that vetoed.
fn guards(api: Api, event: &mut Event<'_>) -> Result<(), Status> {
    let (player, kind, word) = match &event.data {
        // 进服时已经在名单里，下线时还在。 / Listed by the join event and still by the quit event.
        EventData::Join | EventData::Quit => {
            let online = api.online_players()?;
            assert!(online.iter().any(|seat| seat.player == event.player));
            let joining = matches!(event.data, EventData::Join);
            (event.player, if joining { "join" } else { "quit" }, "-")
        }
        EventData::PlayerToggle(e) => (e.player, "toggle", "Ground"),
        EventData::ChangeGameMode(e) => (e.player, "mode", "Modal"),
        EventData::HeldSlotChange(e) => {
            // 只借到主体的回调里也读得到样子。 / The view works with only the subject borrowed.
            assert_eq!(api.player_view(e.player)?.selected_slot, e.previous as i32);
            assert_eq!(api.capture_player(e.player, 1), Err(Status::UNAVAILABLE));
            (e.player, "slot", "Slotted")
        }
        EventData::PlayerSetSpawn(e) => {
            assert_eq!(e.forced, 1);
            (e.player, "spawn", "Homeless")
        }
        EventData::PlayerTeleport(e) => (e.player, "teleport", "Rooted"),
        EventData::Place(..) => {
            let view = api.player_view(event.player)?;
            assert_eq!((view.selected_slot, view.pitch), (0, 90.));
            (event.player, "place", "Placeless")
        }
        EventData::ContainerClose(e) => {
            // 关窗只借到主体，监听器弄不死人，也就打断不了还东西。
            // Only the subject is borrowed on closing, so a listener cannot kill them mid-restore.
            assert_eq!(api.set_health(e.player, 0.), Err(Status::UNAVAILABLE));
            (e.player, "close", "-")
        }
        _ => return Ok(()),
    };
    let name = api.player_name(player)?;
    if name.contains(word) {
        assert_eq!(event.set_cancelled(true), Status::OK);
    }
    EVENTS.lock().unwrap().push((name, kind));
    Ok(())
}

macro_rules! fixture {
    ($module:ident, $command:literal, $listens:expr) => {
        mod $module {
            use super::*;
            pub(super) struct Fixture(Api);
            impl Plugin for Fixture {
                fn on_load(reg: &Registrar) -> Result<Self, Status> {
                    reg.command($command, 0, 0)?;
                    for kind in $listens {
                        reg.event(kind, abi::NORMAL, false, 0)?;
                    }
                    Ok(Self(reg.api()))
                }
                fn on_enable(&self) -> Status {
                    Status::OK
                }
                fn on_disable(&self) -> Status {
                    Status::OK
                }
                fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
                    guards(self.0, event)
                }
                fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
                    let (place, cookie) = args.trim().split_once(' ').ok_or(Status::INVALID)?;
                    let cookie = cookie.parse().map_err(|_| Status::INVALID)?;
                    match place {
                        "island" => self.0.run_on_player(self.0.player(p)?.uuid, 1, cookie),
                        "global" => self.0.run_global(1, cookie),
                        _ => self.0.run_async(cookie),
                    }
                }
                fn on_task(&self, p: u64, cookie: u64) -> Result<(), Status> {
                    let work = WORK.lock().unwrap().remove(&cookie);
                    match work {
                        Some(work) => work(self.0, p),
                        None => RECEIPTS.lock().unwrap().push((cookie, true)),
                    }
                    Ok(())
                }
                fn on_retired(&self, cookie: u64) -> Result<(), Status> {
                    RECEIPTS.lock().unwrap().push((cookie, false));
                    Ok(())
                }
            }
            bamboo_plugin::export_plugin!(Fixture, static_when = test);
        }
    };
}
fixture!(
    first,
    "first",
    [
        abi::PLAYER_JOIN,
        abi::PLAYER_QUIT,
        abi::PLAYER_TOGGLE,
        abi::CHANGE_GAME_MODE,
        abi::HELD_SLOT_CHANGE,
        abi::PLAYER_SET_SPAWN,
        abi::PLAYER_TELEPORT,
        abi::BLOCK_PLACE,
        abi::CONTAINER_CLOSE,
    ]
);
fixture!(second, "second", [0u16; 0]);

fn world(threads: Option<usize>) -> Harness {
    let mut h = match threads {
        Some(threads) => Harness::new_islands(2, threads),
        None => Harness::new_loaded(2),
    };
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
        h.world.master.global.plugin_session = None;
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    let path = std::path::Path::new(".");
    unsafe {
        loader
            .register("first", path, first::bamboo_plugin_v1())
            .unwrap();
        loader
            .register("second", path, second::bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    EVENTS.lock().unwrap().clear();
    RECEIPTS.lock().unwrap().clear();
    h
}
const WORLDS: [Option<usize>; 3] = [None, Some(0), Some(2)];

fn ask_from<T: Send + 'static>(
    h: &mut Harness,
    (plugin, place): (&str, &str),
    sender: &Client,
    work: impl FnOnce(Api, u64) -> T + Send + 'static,
) -> T {
    let cookie = SERIAL.fetch_add(1, Ordering::Relaxed);
    let (send, receive) = std::sync::mpsc::channel();
    let work = Box::new(move |api: Api, p| {
        let _ = send.send(work(api, p));
    });
    WORK.lock().unwrap().insert(cookie, work);
    let command = format!("{plugin} {place} {cookie}");
    // 命令发得密，别让刷屏检查踢了人。 / Commands come fast here; keep the spam check out of it.
    if let Some(p) = h.player_region(sender).players.get_mut(&sender.id) {
        p.spam = Default::default();
    }
    h.request(sender, PlayRequest::unsigned_command(&command));
    for _ in 0..6 {
        h.tick();
        if place == "async" {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    receive.try_recv().expect("插件里的断言没过")
}
/// 在这名玩家的岛上跑。 / Runs on this player's island.
fn ask<T: Send + 'static>(
    h: &mut Harness,
    sender: &Client,
    work: impl FnOnce(Api, u64) -> T + Send + 'static,
) -> T {
    ask_from(h, ("first", "island"), sender, work)
}
fn handle(c: &Client) -> u64 {
    crate::plugin::handle(c.id)
}
fn player<'a>(h: &'a mut Harness, c: &Client) -> &'a mut crate::player::Player {
    h.player_region(c).players.get_mut(&c.id).unwrap()
}
fn receipts(cookie: u64) -> Vec<bool> {
    let mut all = RECEIPTS.lock().unwrap();
    let found = all.iter().filter(|r| r.0 == cookie).map(|r| r.1).collect();
    all.retain(|r| r.0 != cookie);
    found
}
fn events(name: &str) -> Vec<&'static str> {
    let all = EVENTS.lock().unwrap();
    all.iter().filter(|e| e.0 == name).map(|e| e.1).collect()
}
fn bodies(frames: &[Frame], id: i32) -> Vec<&[u8]> {
    let found = frames.iter().filter(|f| f.id == id);
    found.map(|f| f.body.as_slice()).collect()
}
/// 第二个人在别的岛上。 / The second player is on another island.
fn two_islands(h: &mut Harness, near: &str, far: &str) -> (Client, Client) {
    let near = h.join_and_settle(near);
    let far = h.join_and_settle(far);
    h.move_to(&far, 408.5, 8.5);
    h.receive_all_chunks(&far);
    let islands = &h.world.islands;
    if islands.several() {
        assert_ne!(
            islands.island_of_player(near.id),
            islands.island_of_player(far.id)
        );
    }
    (near, far)
}

#[test]
fn the_roster_is_the_same_everywhere_and_on_any_thread() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (alex, steve) = two_islands(&mut h, "Alex", "Steve");
        let handles = [handle(&alex), handle(&steve)];
        for place in ["island", "global", "async"] {
            let far = handles[1];
            let (listed, uuid) = ask_from(&mut h, ("first", place), &alex, move |api, _| {
                let listed = api.online_players().unwrap();
                let found = api.find_player("sTeVe").unwrap();
                assert_eq!((found.player, found.hidden), (far, 0));
                assert_eq!(api.player_by_uuid(found.uuid).unwrap().player, far);
                let text = |what| api.player_text(far, what);
                assert_eq!(text(abi::PLAYER_TEXT_LANGUAGE).as_deref(), Ok("en_us"));
                assert_eq!(text(abi::PLAYER_TEXT_ADDRESS).as_deref(), Ok("127.0.0.1"));
                let host = text(abi::PLAYER_TEXT_HOST);
                assert_eq!(host.as_deref(), Ok("play.example.com"));
                assert_eq!(text(abi::PLAYER_TEXT_BRAND).as_deref(), Ok("vanilla"));
                assert_eq!(api.find_player("Nobody").err(), Some(Status::NOT_FOUND));
                assert_eq!(text(9), Err(Status::INVALID));
                (listed, found.uuid)
            });
            assert_eq!(listed.iter().map(|p| p.player).collect::<Vec<_>>(), handles);
            assert_eq!(uuid.low, u128::from(steve.id.0 as u64) as u64);
        }
        // 换了语言马上看得到。 / A new language shows at once.
        let mut client = super::super::tests::client_requesting(2);
        client.language = "zh_cn".into();
        h.request(&steve, PlayRequest::ClientInformation(client));
        let language = ask(&mut h, &alex, move |api, _| {
            api.player_text(handles[1], abi::PLAYER_TEXT_LANGUAGE)
        });
        assert_eq!(language.as_deref(), Ok("zh_cn"));
        h.leave(&steve);
        h.tick();
        assert_eq!(events("Steve"), ["join", "quit"]);
        let far = handles[1];
        ask_from(&mut h, ("first", "global"), &alex, move |api, _| {
            assert_eq!(api.online_players().unwrap().len(), 1);
            let gone = api.find_player("steve").unwrap();
            assert_eq!(gone.player, 0);
            assert_eq!(api.known_name(gone.uuid).as_deref(), Ok("Steve"));
            assert_eq!(api.player_text(far, 1), Err(Status::NOT_FOUND));
            // 走了的人：转交的几个都说 `GONE`。 / Everything forwarded says `GONE`.
            let text = r#"{"text":"x"}"#;
            let keep = TitleTimes::KEEP;
            assert_eq!(
                api.title_json(far, Some(text), None, keep),
                Err(Status::GONE)
            );
            assert_eq!(api.kick_json(far, text), Err(Status::GONE));
            assert_eq!(api.set_sidebar(far, Some(text), &[]), Err(Status::GONE));
            assert_eq!(api.show_experience(far, None, None), Err(Status::GONE));
            assert_eq!(api.player_view(far).err(), Some(Status::NOT_OWNED));
        });
        h.shut_down();
    }
}

#[test]
fn packets_for_one_player_reach_only_them_from_anywhere() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (alex, steve) = two_islands(&mut h, "Alex", "Steve");
        for place in ["island", "global"] {
            alex.take_frames();
            steve.take_frames();
            let far = handle(&steve);
            ask_from(&mut h, ("first", place), &alex, move |api, _| {
                let text = r#"{"text":"x","color":"gold"}"#;
                let times = TitleTimes {
                    fade_in: 5,
                    stay: -1,
                    fade_out: 9,
                };
                api.title_json(far, Some(text), None, times).unwrap();
                api.title_json(far, None, None, TitleTimes::KEEP).unwrap();
                api.clear_title(far, true).unwrap();
                api.action_bar_json(far, text).unwrap();
                api.show_experience(far, Some(30), None).unwrap();
                let pack = ResourcePack {
                    id: abi::Uuid { high: 1, low: 2 },
                    url: "https://example.com/a.zip",
                    ..Default::default()
                };
                api.send_resource_pack(far, pack).unwrap();
                api.remove_resource_pack(far, None).unwrap();
            });
            let (near, far) = (alex.take_frames(), steve.take_frames());
            let count = |frames: &[Frame], id| bodies(frames, id).len();
            for id in [
                clientbound::SET_TITLES_ANIMATION,
                clientbound::SET_TITLE_TEXT,
                clientbound::SET_SUBTITLE_TEXT,
                clientbound::CLEAR_TITLES,
                clientbound::SET_ACTION_BAR_TEXT,
                clientbound::SET_EXPERIENCE,
                clientbound::RESOURCE_PACK_PUSH,
                clientbound::RESOURCE_PACK_POP,
            ] {
                assert_eq!((count(&near, id), count(&far, id)), (0, 1), "packet {id}");
            }
            let xp = bodies(&far, clientbound::SET_EXPERIENCE)[0];
            assert_eq!(xp, [0, 0, 0, 0, 30, 0]);
            assert_eq!(h.player(&steve).experience.level, 0);
            let times = bodies(&far, clientbound::SET_TITLES_ANIMATION)[0];
            assert_eq!(times, [0, 0, 0, 5, 255, 255, 255, 255, 0, 0, 0, 9]);
        }
        let far = handle(&steve);
        ask(&mut h, &alex, move |api, _| api.kick_json(far, r#""bye""#)).unwrap();
        assert!(steve.is_closed() && !alex.is_closed());
        h.shut_down();
    }
}

/// 客户端那一份计分板，只记这里要看的。 / The client's scoreboard, as far as these tests look.
#[derive(Default)]
struct Board {
    titles: BTreeMap<String, Vec<u8>>,
    slots: BTreeMap<i32, String>,
    lines: BTreeMap<String, (i32, Vec<u8>)>,
    /// 这次收到几包和侧栏有关的。 / How many sidebar packets arrived in this read.
    packets: usize,
}
impl Board {
    fn read(&mut self, client: &Client) {
        self.packets = 0;
        for frame in client.take_frames() {
            let mut r = Reader::new(&frame.body);
            match frame.id {
                clientbound::SET_OBJECTIVE => {
                    let name = r.string(64).unwrap().to_owned();
                    let method = r.u8().unwrap();
                    if method == 1 {
                        assert!(self.titles.remove(&name).is_some());
                        self.slots.retain(|_, shown| *shown != name);
                        self.lines.clear();
                    } else {
                        assert_eq!(self.titles.contains_key(&name), method == 2);
                        self.titles.insert(name, r.rest().to_vec());
                    }
                }
                clientbound::SET_DISPLAY_OBJECTIVE => {
                    let slot = r.varint().unwrap();
                    let name = r.string(64).unwrap().to_owned();
                    // 客户端不认识的名字等于清空。 / A name the client does not know clears the slot.
                    if self.titles.contains_key(&name) {
                        self.slots.insert(slot, name);
                    } else {
                        self.slots.remove(&slot);
                    }
                }
                clientbound::SET_SCORE => {
                    let owner = r.string(64).unwrap().to_owned();
                    if r.string(64).unwrap() != "bamboo:sidebar" {
                        continue;
                    }
                    let score = r.varint().unwrap();
                    self.lines.insert(owner, (score, r.rest().to_vec()));
                }
                clientbound::RESET_SCORE => {
                    let owner = r.string(64).unwrap().to_owned();
                    assert!(self.lines.remove(&owner).is_some());
                }
                _ => continue,
            }
            self.packets += 1;
        }
    }
    /// 从上到下的文字。 / The text from top to bottom.
    fn text(&self) -> Vec<String> {
        let mut lines: Vec<_> = self.lines.values().collect();
        lines.sort_by_key(|line| std::cmp::Reverse(line.0));
        let readable = |body: &Vec<u8>| -> String {
            let text: String = body.iter().map(|&b| char::from(b)).collect();
            text.chars().filter(char::is_ascii_alphanumeric).collect()
        };
        lines.into_iter().map(|line| readable(&line.1)).collect()
    }
    fn at(&self, slot: i32) -> Option<&str> {
        self.slots.get(&slot).map(String::as_str)
    }
}

const OURS: Option<&str> = Some("bamboo:sidebar");

fn sidebar(
    h: &mut Harness,
    plugin: &'static str,
    from: &Client,
    to: &Client,
    title: Option<&'static str>,
    lines: &'static [&'static str],
) {
    let to = handle(to);
    ask_from(h, (plugin, "island"), from, move |api, _| {
        api.set_sidebar(to, title, lines)
    })
    .unwrap();
}

#[test]
fn a_sidebar_sends_only_changes_and_gives_way_in_layers() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (alex, steve) = two_islands(&mut h, "Alex", "Steve");
        let mut board = Board::default();
        let mut other = Board::default();
        board.read(&steve);
        sidebar(
            &mut h,
            "first",
            &alex,
            &steve,
            Some("\"A\""),
            &["\"one\"", "\"two\""],
        );
        board.read(&steve);
        assert_eq!(
            (board.at(1), board.text()),
            (OURS, vec!["one".into(), "two".into()])
        );
        // 一样的内容什么都不发，改一行只发那一行。
        // The same content sends nothing; one changed line sends one packet.
        sidebar(
            &mut h,
            "first",
            &alex,
            &steve,
            Some("\"A\""),
            &["\"one\"", "\"two\""],
        );
        board.read(&steve);
        assert_eq!(board.packets, 0);
        sidebar(
            &mut h,
            "first",
            &alex,
            &steve,
            Some("\"A\""),
            &["\"one\"", "\"2\"", "\"3\""],
        );
        board.read(&steve);
        assert_eq!((board.packets, board.text().join("")), (2, "one23".into()));
        // 第二个插件盖上来，撤掉就露出前一个。
        // A second plugin covers it and reveals it again by leaving.
        sidebar(
            &mut h,
            "second",
            &alex,
            &steve,
            Some("\"B\""),
            &["\"other\""],
        );
        board.read(&steve);
        assert_eq!(board.text(), ["other"]);
        // 换了岛还在。 / It survives moving to another island.
        h.move_to(&steve, 8.5, 408.5);
        h.receive_all_chunks(&steve);
        sidebar(&mut h, "second", &alex, &steve, None, &[]);
        board.read(&steve);
        assert_eq!(board.text().join(""), "one23");
        sidebar(&mut h, "first", &alex, &steve, None, &[]);
        board.read(&steve);
        assert!(board.slots.is_empty() && board.titles.is_empty());
        assert!(player(&mut h, &steve).extras.is_empty());
        other.read(&alex);
        assert_eq!(other.packets, 0, "only the viewer hears about it");
        h.shut_down();
    }
}

#[test]
fn a_sidebar_stays_over_the_real_one_and_puts_it_back() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (alex, steve) = two_islands(&mut h, "Alex", "Steve");
        player(&mut h, &alex).permission_level = 4;
        let mut board = Board::default();
        let run = |h: &mut Harness, command: &str| {
            h.request(&alex, PlayRequest::unsigned_command(command));
            for _ in 0..4 {
                h.tick();
            }
        };
        run(&mut h, "scoreboard objectives add kills dummy");
        run(&mut h, "scoreboard objectives add deaths dummy");
        run(&mut h, "scoreboard objectives setdisplay sidebar kills");
        run(
            &mut h,
            "scoreboard objectives setdisplay sidebar.team.red kills",
        );
        sidebar(&mut h, "first", &alex, &steve, Some("\"A\""), &[]);
        board.read(&steve);
        // 红队的位置在客户端那边优先，也得盖住。
        // The red team's slot wins on the client, so it is covered too.
        let red = 3 + 12;
        assert_eq!((board.at(1), board.at(red)), (OURS, OURS));
        for command in [
            "scoreboard objectives setdisplay sidebar deaths",
            "scoreboard objectives setdisplay sidebar",
            "scoreboard objectives setdisplay sidebar kills",
        ] {
            run(&mut h, command);
            board.read(&steve);
            assert_eq!(board.at(1), OURS, "after {command}");
        }
        run(&mut h, "scoreboard objectives setdisplay sidebar.team.red");
        run(&mut h, "scoreboard objectives setdisplay sidebar deaths");
        // 停用的插件给的，下一刻就收回，真的那个回来。
        // What a disabled plugin gave goes away by the next tick and the real one returns.
        disable(&mut h, "first", &alex);
        board.read(&steve);
        assert_eq!((board.at(1), board.at(red)), (Some("deaths"), None));
        assert!(!board.titles.contains_key("bamboo:sidebar"));
        h.shut_down();
    }
}

/// 收的人正在换岛、换维度：答了 `OK` 的一条不丢、一条不重；下线以后是 `GONE`。
/// The receiver is crossing islands and dimensions: whatever was answered `OK` arrives exactly once
/// and `GONE` follows once they left.
#[test]
fn nothing_forwarded_is_lost_while_the_receiver_moves() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (near, far) = two_islands(&mut h, "Alex", "Steve");
        far.take_frames();
        let to = handle(&far);
        let (send, answers) = std::sync::mpsc::channel();
        let post = |h: &mut Harness, step: usize| {
            let cookie = SERIAL.fetch_add(1, Ordering::Relaxed);
            let send = send.clone();
            let work: Work = Box::new(move |api, _| {
                let text = format!("\"step {step}\"");
                let _ = send.send((step, api.action_bar_json(to, &text)));
            });
            WORK.lock().unwrap().insert(cookie, work);
            if let Some(p) = h.player_region(&near).players.get_mut(&near.id) {
                p.spam = Default::default();
            }
            let place = if step.is_multiple_of(2) {
                "island"
            } else {
                "global"
            };
            let command = format!("first {place} {cookie}");
            h.request(&near, PlayRequest::unsigned_command(&command));
            h.tick();
        };
        let nether = crate::dimension_change::DimensionTransition::absolute(
            Vec3::new(8.5, 70., 8.5),
            0.,
            0.,
        );
        for step in 0..60 {
            match step {
                5 => h.move_to(&far, 8.5, 8.5),
                15 => h.move_to(&far, 408.5, 8.5),
                25 | 45 => {
                    let to = [DimId::Nether, DimId::Overworld][(step - 25) / 20];
                    let there = crate::dimension_change::TransitTarget::Exact(nether);
                    crate::dimension_change::request(h.player_region(&far), far.id, to, there);
                }
                _ => {}
            }
            post(&mut h, step);
            if step == 44 {
                assert_eq!(h.player(&far).dim, DimId::Nether);
            }
        }
        assert_eq!(h.player(&far).dim, DimId::Overworld);
        for _ in 0..6 {
            h.tick();
        }
        let mut sent: Vec<_> = answers.try_iter().collect();
        assert_eq!(sent.len(), 60);
        assert!(sent.iter().all(|(_, status)| status.is_ok()));
        let frames = far.take_frames();
        let mut got: Vec<_> = bodies(&frames, clientbound::SET_ACTION_BAR_TEXT)
            .iter()
            .map(|body| {
                String::from_utf8_lossy(body)
                    .trim_start_matches(|c: char| c != 's')
                    .to_owned()
            })
            .collect();
        assert_eq!(got.len(), 60, "{got:?}");
        got.sort();
        sent.sort_by_key(|(step, _)| format!("step {step}"));
        let sent: Vec<_> = sent
            .iter()
            .map(|(step, _)| format!("step {step}"))
            .collect();
        assert_eq!(got, sent);
        h.leave(&far);
        for step in 60..66 {
            post(&mut h, step);
        }
        for _ in 0..4 {
            h.tick();
        }
        let last = answers.try_iter().last().unwrap();
        assert_eq!(last.1, Err(Status::GONE));
        h.shut_down();
    }
}

/// 让插件在回调里 panic，宿主就停用它。 / Panic inside a callback, which disables the plugin.
fn disable(h: &mut Harness, plugin: &'static str, from: &Client) {
    let cookie = SERIAL.fetch_add(1, Ordering::Relaxed);
    let work: Work = Box::new(|_, _| panic!("a plugin broke, as this test wants"));
    WORK.lock().unwrap().insert(cookie, work);
    let command = format!("{plugin} island {cookie}");
    h.request(from, PlayRequest::unsigned_command(&command));
    for _ in 0..6 {
        h.tick();
    }
    let hooks = &h.world.plugins.as_ref().unwrap().hooks;
    let plugin = hooks.plugins().iter().find(|p| p.id() == plugin).unwrap();
    assert!(plugin.disabled());
}

fn abilities(client: &Client) -> Option<u8> {
    let frames = client.take_frames();
    let all = bodies(&frames, clientbound::PLAYER_ABILITIES);
    all.last().map(|body| body[0])
}

#[test]
fn granted_flight_follows_the_player_until_the_plugin_takes_it_back() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let alex = h.join_and_settle("Alex");
        player(&mut h, &alex).game_mode = GameMode::Survival;
        alex.take_frames();
        // 没有许可时飞不起来，也不来 105。 / Without permission nothing takes off and 105 stays quiet.
        let toggle = |h: &mut Harness, flags| {
            h.request(&alex, PlayRequest::PlayerAbilities { flags });
            h.tick();
            h.tick();
        };
        toggle(&mut h, ABILITY_FLAG_FLYING);
        assert!(!player(&mut h, &alex).sync.flying && !events("Alex").contains(&"toggle"));

        ask(&mut h, &alex, |api, p| {
            assert_eq!(
                api.set_flight(p, true, false, Some(1.5)),
                Err(Status::INVALID)
            );
            assert_eq!(
                api.set_flight(99, true, false, None),
                Err(Status::NOT_OWNED)
            );
            api.set_flight(p, true, false, Some(0.2)).unwrap();
        });
        let frames = alex.take_frames();
        let sent = bodies(&frames, clientbound::PLAYER_ABILITIES)[0];
        // 能飞、没在飞、不无敌，速度 0.2。 / May fly, not flying, not invulnerable, speed 0.2.
        assert_eq!((sent[0], &sent[1..5]), (4, &0.2f32.to_be_bytes()[..]));
        toggle(&mut h, ABILITY_FLAG_FLYING);
        assert!(player(&mut h, &alex).sync.flying);
        let seen = events("Alex").iter().filter(|e| **e == "toggle").count();
        assert!(seen >= 1);
        // 不改速度时留着原来的。 / `None` keeps the speed.
        ask(&mut h, &alex, |api, p| {
            api.set_flight(p, true, true, None).unwrap();
            let view = api.player_view(p).unwrap();
            assert_ne!(view.flags & abi::VIEW_FLYING, 0);
            api.set_game_mode(p, 2).unwrap();
        });
        let state = player(&mut h, &alex);
        assert!(state.sync.flying, "切模式不清");
        assert_eq!(state.abilities().flying_speed, 0.2);
        // 存档里没有这份许可。 / The save carries none of it.
        let saved = crate::player_save::runtime_player_data(state).abilities;
        assert_eq!((saved.flying, saved.fly_speed), (false, 0.05));
        // 能飞的人不摔伤，和官方的 `mayfly` 一样。 / Whoever may fly takes no fall damage, as `mayfly`.
        let fall = |h: &mut Harness| {
            let region = h.player_region(&alex);
            let kind = mc_bamboo_blocks::entity::mob::DamageKind::Fall;
            crate::player_environment::cause_fall_damage(region, alex.id, 10., 1., kind)
        };
        assert!(!fall(&mut h));
        // 两个插件都给，收回一个还能飞。 / With two grants, taking one back leaves the other.
        ask_from(&mut h, ("second", "island"), &alex, |api, p| {
            api.set_flight(p, true, true, None).unwrap();
        });
        ask(&mut h, &alex, |api, p| {
            api.set_flight(p, false, false, None)
        })
        .unwrap();
        assert!(player(&mut h, &alex).may_fly());
        assert_eq!(player(&mut h, &alex).abilities().flying_speed, 0.05);
        // 死一次、换一次维度都还在。 / It outlives a death and a change of dimension.
        ask_from(&mut h, ("second", "island"), &alex, |api, p| {
            api.set_health(p, 0.)
        })
        .unwrap();
        ask_from(&mut h, ("second", "island"), &alex, |api, p| {
            api.respawn(p, None)
        })
        .unwrap();
        settle(&mut h, &alex, |p| !p.dead);
        assert_eq!(abilities(&alex), Some(4));
        ask_from(&mut h, ("second", "island"), &alex, |api, p| {
            api.set_flight(p, true, true, None)
        })
        .unwrap();
        assert_eq!(abilities(&alex), Some(6));
        disable(&mut h, "second", &alex);
        assert_eq!(abilities(&alex), Some(0));
        let state = player(&mut h, &alex);
        assert!(!state.sync.flying && !state.may_fly() && state.extras.is_empty());
        assert!(fall(&mut h));
        h.shut_down();
    }
}

fn settle(h: &mut Harness, c: &Client, done: impl Fn(&crate::player::Player) -> bool) {
    for _ in 0..60 {
        h.tick();
        if done(player(h, c)) {
            h.tick();
            h.tick();
            return;
        }
    }
    panic!("等不到");
}

#[test]
fn hovering_with_permission_never_gets_kicked() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let (alex, steve) = (h.join_and_settle("Alex"), h.join_and_settle("Steve"));
    for c in [&alex, &steve] {
        player(&mut h, c).game_mode = GameMode::Survival;
    }
    ask(&mut h, &alex, |api, p| api.set_flight(p, true, true, None)).unwrap();
    for step in 0..100 {
        for (c, x) in [(&alex, 8.5), (&steve, 4.5)] {
            let up = f64::from(step % 2) * 0.01;
            h.move_to_position(c, Vec3::new(x, -40. + up, 8.5));
        }
        h.tick();
    }
    // 没有许可的那个照旧被踢。 / The one without permission is kicked as before.
    assert!(!alex.is_closed() && steve.is_closed());
    h.shut_down();
}

/// 飞着降下来的高度不算摔落：插件停用时离地一格，落地不该按飞过的整段摔死。
/// Height descended on the wing is no fall: a plugin going away one block above the ground must not
/// kill the player for the whole flight.
#[test]
fn losing_flight_near_the_ground_does_not_count_the_descent() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let (alex, steve) = (h.join_and_settle("Alex"), h.join_and_settle("Steve"));
    player(&mut h, &alex).game_mode = GameMode::Survival;
    ask(&mut h, &alex, |api, p| api.set_flight(p, true, true, None)).unwrap();
    let ground = player(&mut h, &alex).position().y;
    let step = |h: &mut Harness, up: i32| {
        h.load_player(&alex);
        h.request(
            &alex,
            PlayRequest::MovePlayer {
                position: Some(Vec3::new(8.5, ground + f64::from(up), 8.5)),
                rotation: None,
                on_ground: up == 0,
                horizontal_collision: false,
            },
        );
        h.client_tick_end(&alex);
        h.tick();
        h.tick();
    };
    h.move_to_position(&alex, Vec3::new(8.5, ground + 41., 8.5));
    for up in (1..=40).rev() {
        step(&mut h, up);
    }
    let state = player(&mut h, &alex);
    assert!(state.sync.flying && state.position().y < ground + 1.5);
    disable(&mut h, "first", &steve);
    let state = player(&mut h, &alex);
    assert!(!state.sync.flying && !state.may_fly());
    let health = state.health.health;
    step(&mut h, 0);
    let state = player(&mut h, &alex);
    assert!(state.on_ground && !state.dead);
    assert_eq!(state.health.health, health);
    h.shut_down();
}

#[test]
fn a_refused_flight_toggle_keeps_the_granted_permission_on_the_client() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let c = h.join_and_settle("Grounded");
    player(&mut h, &c).game_mode = GameMode::Survival;
    ask(&mut h, &c, |api, p| api.set_flight(p, true, false, None)).unwrap();
    c.take_frames();
    let flags = ABILITY_FLAG_FLYING;
    h.request(&c, PlayRequest::PlayerAbilities { flags });
    h.tick();
    h.tick();
    assert!(!player(&mut h, &c).sync.flying);
    assert_eq!(abilities(&c), Some(4), "still allowed, still on the ground");
    h.shut_down();
}

/// 每一部分都填上东西。 / Put something into every part.
fn fill(p: &mut crate::player::Player) {
    p.inventory.slots[36] = ItemStack::new(items::DIAMOND_SWORD, 1);
    p.inventory.slots[9] = ItemStack::new(items::DIRT, 33);
    p.inventory.slots[5] = ItemStack::new(items::IRON_HELMET, 1);
    p.inventory.slots[45] = ItemStack::new(items::SHIELD, 1);
    p.inventory.selected = 4;
    p.ender_chest.slots[26] = ItemStack::new(items::DIAMOND, 7);
    p.experience = crate::experience::Experience {
        level: 12,
        total: 300,
        progress: 0.5,
    };
    p.attributes
        .set_instance_base(mc_bamboo_data::registries::attribute::MAX_HEALTH, 30.);
    p.health.health = 27.;
    p.health.food.food_level = 11;
    p.game_mode = GameMode::Adventure;
}
fn strip(p: &mut crate::player::Player) {
    for slot in p.inventory.slots.iter_mut().chain(&mut p.ender_chest.slots) {
        *slot = ItemStack::empty();
    }
    p.inventory.slots[20] = ItemStack::new(items::STONE, 1);
    p.inventory.selected = 0;
    p.experience = Default::default();
    p.attributes
        .set_instance_base(mc_bamboo_data::registries::attribute::MAX_HEALTH, 20.);
    p.health.health = 3.;
    p.health.food.food_level = 9;
    p.game_mode = GameMode::Survival;
}

#[test]
fn a_captured_player_comes_back_whole() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let c = h.join_and_settle("Alex");
        fill(player(&mut h, &c));
        // 光标和合成格里的也算在背包里。 / The cursor and crafting grid count as inventory.
        player(&mut h, &c)
            .inventory_cursor
            .hold(ItemStack::new(items::APPLE, 2));
        player(&mut h, &c).inventory.slots[1] = ItemStack::new(items::STICK, 3);
        let saved = ask(&mut h, &c, |api, p| {
            let effect = abi::MobEffect {
                id: mob_effect::SPEED,
                duration: 1000,
                amplifier: 1,
                icon: 1,
                particles: 1,
                ambient: 0,
            };
            api.add_effect(p, effect).unwrap();
            let sword = api.copy_slot(abi::DataTarget::player(p), 0).unwrap();
            sword.set_custom_name(api, r#""Blade""#).unwrap();
            api.write_slot(abi::DataTarget::player(p), 0, sword)
                .unwrap();
            api.capture_player(p, abi::PART_ALL).unwrap()
        });
        let frames = c.take_frames();
        let cursor = bodies(&frames, clientbound::SET_CURSOR_ITEM);
        assert_eq!(cursor, [[0]], "the client's own cursor is emptied");
        let place = player(&mut h, &c).position();
        {
            let p = player(&mut h, &c);
            assert!(p.inventory_cursor.carried().is_empty() && p.inventory.slots[1].is_empty());
            strip(p);
        }
        ask(&mut h, &c, |api, p| {
            api.remove_effect(p, mob_effect::SPEED).unwrap();
            let effect = abi::MobEffect {
                id: mob_effect::HASTE,
                duration: 1000,
                ..Default::default()
            };
            api.add_effect(p, effect).unwrap();
        });
        h.move_to(&c, 408.5, 8.5);
        h.receive_all_chunks(&c);
        c.take_frames();
        // 每件换回来的东西都是原来的，换之前身上的不剩。
        // Everything is what it was and nothing of the interim is left.
        let cookie = SERIAL.fetch_add(1, Ordering::Relaxed);
        ask(&mut h, &c, move |api, p| {
            api.restore_player(p, &saved, abi::PART_ALL, cookie)
                .unwrap();
            // 返回时除了位置都写好了。 / All but the location is written on return.
            assert_eq!(api.experience(p).unwrap().level, 12);
            assert_eq!(api.health(p).unwrap(), 27.);
            let ids: Vec<_> = api
                .effects(abi::DataTarget::player(p))
                .unwrap()
                .iter()
                .map(|e| (e.id, e.amplifier))
                .collect();
            assert_eq!(ids, [(mob_effect::SPEED, 1)]);
            let sword = api.copy_slot(abi::DataTarget::player(p), 0).unwrap();
            assert_eq!(sword.custom_name(api).as_deref(), Ok(r#""Blade""#));
        });
        settle(&mut h, &c, |p| p.position().distance_to_sqr(place) < 1.);
        assert_eq!(receipts(cookie), [true]);
        let p = player(&mut h, &c);
        let at = |slot: usize| (p.inventory.slots[slot].item, p.inventory.slots[slot].count);
        assert_eq!(at(36), (items::DIAMOND_SWORD, 1));
        assert_eq!(
            (at(9), at(5), at(45)),
            (
                (items::DIRT, 33),
                (items::IRON_HELMET, 1),
                (items::SHIELD, 1)
            )
        );
        assert!(p.inventory.slots[20].is_empty());
        let count = |item| {
            p.inventory
                .slots
                .iter()
                .filter(|s| s.item == item)
                .map(|s| s.count)
                .sum::<i32>()
        };
        assert_eq!((count(items::APPLE), count(items::STICK)), (2, 3));
        assert_eq!(p.inventory.selected, 4);
        assert_eq!(p.ender_chest.slots[26].count, 7);
        assert_eq!(
            (p.game_mode, p.health.food.food_level),
            (GameMode::Adventure, 11)
        );
        assert!(p.effects.get(mob_effect::HASTE).is_none());
        let frames = c.take_frames();
        assert!(!bodies(&frames, clientbound::REMOVE_MOB_EFFECT).is_empty());
        assert!(!bodies(&frames, clientbound::CONTAINER_SET_CONTENT).is_empty());
        assert!(!bodies(&frames, clientbound::SET_HELD_SLOT).is_empty());
        h.shut_down();
    }
}

fn snapshot(p: &crate::player::Player) -> mc_bamboo_nbt::Tag {
    let mut data = crate::player_save::runtime_player_data(p);
    data.sleep_timer = 0;
    let mc_bamboo_nbt::Tag::Compound(mut all) = data.encode() else {
        panic!()
    };
    let kept = [
        "Inventory",
        "equipment",
        "EnderItems",
        "XpLevel",
        "Health",
        "attributes",
        "playerGameType",
        "SelectedItemSlot",
    ];
    all.retain(|(key, _)| kept.contains(&key.as_str()));
    mc_bamboo_nbt::Tag::Compound(all)
}

#[test]
fn a_restore_that_cannot_be_done_leaves_everything_as_it_was() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    use mc_bamboo_nbt::Tag;
    let mut h = world(None);
    let c = h.join_and_settle("Modal");
    fill(player(&mut h, &c));
    player(&mut h, &c).game_mode = GameMode::Survival;
    let everything = abi::PART_ALL & !abi::PART_LOCATION;
    let good = ask(&mut h, &c, move |api, p| {
        assert_eq!(api.capture_player(99, 1), Err(Status::NOT_OWNED));
        api.capture_player(p, abi::PART_ALL).unwrap()
    });
    let quota = mc_bamboo_nbt::Accounter::with_depth(1 << 24, 512);
    let Ok(Tag::Compound(entries)) = mc_bamboo_nbt::Reader::new(&good, quota).tag() else {
        panic!()
    };
    let bytes = |entries: Vec<(String, Tag)>| {
        let mut out = Vec::new();
        Tag::Compound(entries).write_network(&mut out);
        out
    };
    let with = |key: &str, value: Option<Tag>| {
        let mut all = entries.clone();
        all.retain(|(name, _)| name != key);
        all.extend(value.map(|value| (key.to_owned(), value)));
        bytes(all)
    };
    let item = |slot: i8, id: &str| {
        Tag::Compound(vec![
            ("Slot".into(), Tag::Byte(slot)),
            ("id".into(), Tag::String(id.into())),
            ("count".into(), Tag::Int(1)),
        ])
    };
    let text = |value: &str| Tag::String(value.into());
    // 1.20.5 以前的写法。 / The layout before 1.20.5.
    let old_item = |slot: i8| {
        Tag::Compound(vec![
            ("Slot".into(), Tag::Byte(slot)),
            ("id".into(), Tag::String("minecraft:dirt".into())),
            ("Count".into(), Tag::Byte(64)),
        ])
    };
    let attribute = |id: &str, base: f64| {
        Some(Tag::List(vec![Tag::Compound(vec![
            ("id".into(), Tag::String(id.into())),
            ("base".into(), Tag::Double(base)),
        ])]))
    };
    let version = mc_bamboo_data::version::DATA_VERSION;
    let bad = [
        (with("DataVersion", None), Status::INVALID),
        (
            with("DataVersion", Some(Tag::Int(version + 1))),
            Status::TOO_OLD,
        ),
        (with("Inventory", None), Status::INVALID),
        (with("EnderItems", None), Status::INVALID),
        (
            with(
                "equipment",
                Some(Tag::Compound(vec![("head".into(), item(0, "mod:gone"))])),
            ),
            Status::INVALID,
        ),
        (with("active_effects", None), Status::INVALID),
        (
            with(
                "Inventory",
                Some(Tag::List(vec![
                    item(0, "minecraft:dirt"),
                    item(1, "mod:gone"),
                ])),
            ),
            Status::INVALID,
        ),
        (
            with(
                "Inventory",
                Some(Tag::List(vec![
                    item(0, "minecraft:dirt"),
                    item(0, "minecraft:stone"),
                ])),
            ),
            Status::INVALID,
        ),
        (with("Health", Some(Tag::Float(0.))), Status::INVALID),
        (with("Health", Some(Tag::Float(f32::NAN))), Status::INVALID),
        (with("XpLevel", Some(Tag::Int(-1))), Status::INVALID),
        // 类型不对、旧写法、多出来的键：读存档会换成缺省值或者跳过，这里要整份退回。
        // Wrong types, old layouts and stray keys: loading a file would fall back or skip, but here
        // the whole thing is refused.
        (with("Health", Some(text("20"))), Status::INVALID),
        (with("foodLevel", Some(text("20"))), Status::INVALID),
        (with("XpTotal", Some(text("300"))), Status::INVALID),
        (with("XpP", Some(Tag::List(vec![]))), Status::INVALID),
        (with("SelectedItemSlot", Some(text("1"))), Status::INVALID),
        (with("playerGameType", Some(Tag::Int(7))), Status::INVALID),
        (with("attributes", Some(Tag::Int(1))), Status::INVALID),
        (
            with("attributes", attribute("minecraft:generic.max_health", 20.)),
            Status::INVALID,
        ),
        (
            with("attributes", attribute("minecraft:max_health", f64::NAN)),
            Status::INVALID,
        ),
        (with("active_effects", Some(Tag::Int(1))), Status::INVALID),
        (
            with(
                "active_effects",
                Some(Tag::List(vec![Tag::Compound(vec![
                    ("id".into(), text("minecraft:speed")),
                    ("duration".into(), text("1000")),
                ])])),
            ),
            Status::INVALID,
        ),
        (
            with("Inventory", Some(Tag::List(vec![old_item(0)]))),
            Status::INVALID,
        ),
        (
            with("EnderItems", Some(Tag::List(vec![old_item(0)]))),
            Status::INVALID,
        ),
        (
            with(
                "equipment",
                Some(Tag::Compound(vec![("head".into(), old_item(0))])),
            ),
            Status::INVALID,
        ),
        (
            with(
                "equipment",
                Some(Tag::Compound(vec![(
                    "hat".into(),
                    item(0, "minecraft:stone"),
                )])),
            ),
            Status::INVALID,
        ),
        // 1.21.5 以前盔甲在背包的 100–103 格。 / Before 1.21.5 armour sat in slots 100 to 103.
        (
            with(
                "Inventory",
                Some(Tag::List(vec![item(103, "minecraft:iron_helmet")])),
            ),
            Status::INVALID,
        ),
        // 名字叫 Modal 的人换模式会被拦。 / Modal's mode changes are vetoed.
        (with("playerGameType", Some(Tag::Int(1))), Status::REFUSED),
    ];
    strip(player(&mut h, &c));
    player(&mut h, &c)
        .inventory_cursor
        .hold(ItemStack::new(items::APPLE, 2));
    let before = snapshot(player(&mut h, &c));
    for (index, (data, status)) in bad.into_iter().enumerate() {
        let got = ask(&mut h, &c, move |api, p| {
            api.restore_player(p, &data, everything, 0)
        });
        assert_eq!(got, Err(status), "case {index}");
        let p = player(&mut h, &c);
        assert_eq!(p.inventory_cursor.carried().count, 2, "case {index}");
        assert!(snapshot(p) == before, "case {index} changed something");
    }
    // 位置出界，或者根本不认识那个维度。 / Out of bounds, or in no known dimension.
    let far = Tag::List(vec![Tag::Double(4e7), Tag::Double(0.), Tag::Double(0.)]);
    for data in [
        with("Pos", Some(far)),
        with("Dimension", Some(Tag::String("mod:x".into()))),
        with(
            "Rotation",
            Some(Tag::List(vec![Tag::Float(f32::NAN), Tag::Float(0.)])),
        ),
    ] {
        let got = ask(&mut h, &c, move |api, p| {
            api.restore_player(p, &data, abi::PART_ALL, 0)
        });
        assert_eq!(got, Err(Status::INVALID));
        assert!(snapshot(player(&mut h, &c)) == before);
    }
    // 死着的人存也不行、写也不行。 / The dead can be neither captured nor restored.
    ask(&mut h, &c, |api, p| api.set_health(p, 0.)).unwrap();
    let dead = snapshot(player(&mut h, &c));
    ask(&mut h, &c, move |api, p| {
        assert_eq!(api.capture_player(p, 1), Err(Status::REFUSED));
        assert_eq!(
            api.restore_player(p, &good, everything, 0),
            Err(Status::REFUSED)
        );
    });
    assert!(snapshot(player(&mut h, &c)) == dead);
    h.shut_down();
}

/// 开着窗口还东西：窗口关掉，光标上和背包里的一起被换掉，背包满着也不掉一地。
/// Restoring with a window open closes it. What the cursor and inventory held is replaced, and even
/// with a full inventory nothing spills onto the ground.
#[test]
fn restoring_items_closes_the_window_without_spilling() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let c = h.join_and_settle("Alex");
    player(&mut h, &c).inventory.slots[9] = ItemStack::new(items::DIAMOND, 9);
    let saved = ask(&mut h, &c, |api, p| {
        api.capture_player(p, abi::PART_INVENTORY)
    })
    .unwrap();
    for slot in &mut player(&mut h, &c).inventory.slots[5..] {
        *slot = ItemStack::new(items::DIRT, 64);
    }
    let region = h.player_region(&c);
    let slots = vec![ItemStack::empty(); 27];
    crate::menu::virtual_chest::open(region, c.id, 0, "x", slots, 0).unwrap();
    let menu = region.menus.get_mut(&c.id).unwrap();
    menu.set_carried(ItemStack::new(items::EMERALD, 4));
    ask(&mut h, &c, move |api, p| {
        api.restore_player(p, &saved, abi::PART_INVENTORY, 0)
    })
    .unwrap();
    let region = h.player_region(&c);
    assert!(!region.menus.contains_key(&c.id));
    let held: Vec<_> = region.players[&c.id]
        .inventory
        .slots
        .iter()
        .filter(|stack| !stack.is_empty())
        .map(|stack| (stack.item, stack.count))
        .collect();
    assert_eq!(held, [(items::DIAMOND, 9)]);
    let spilled = region
        .entities
        .iter_public()
        .any(|row| matches!(row.kind, mc_bamboo_blocks::entity::KindPublic::Item { .. }));
    assert!(!spilled);
    h.shut_down();
}

/// 反复存取：身上、光标、合成格和地上加起来一件不多一件不少；换下来的不会冒出来。
/// Capturing and restoring over and over: worn, carried, in the grid and on the ground, nothing is
/// gained or lost, and what was replaced never resurfaces.
#[test]
fn saving_and_restoring_repeatedly_neither_makes_nor_loses_items() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let c = h.join_and_settle("Alex");
        let total = |h: &mut Harness, item| {
            let region = h.player_region(&c);
            let p = &region.players[&c.id];
            let menu = region.menus.get(&c.id).map(|menu| menu.carried().clone());
            let mine = p.inventory.slots.iter().chain(&p.ender_chest.slots);
            let mine = mine.chain([p.inventory_cursor.carried()]).chain(&menu);
            let held: i32 = mine.filter(|s| s.item == item).map(|s| s.count).sum();
            let ground = region.entities.iter_public().filter(|row| {
                matches!(row.kind, mc_bamboo_blocks::entity::KindPublic::Item { .. })
            });
            (held, ground.count())
        };
        let p = player(&mut h, &c);
        fill(p);
        p.inventory.slots[9] = ItemStack::new(items::DIRT, 33);
        p.inventory.slots[2] = ItemStack::new(items::STICK, 3);
        for round in 0..6 {
            // 单数轮光标在自己手上，双数轮在开着的窗口里。
            // The cursor is their own on odd rounds and an open window's on even ones.
            let taken = {
                let p = player(&mut h, &c);
                p.inventory.slots[9].count -= 5;
                ItemStack::new(items::DIRT, 5)
            };
            if round % 2 == 0 {
                let region = h.player_region(&c);
                let slots = vec![ItemStack::empty(); 27];
                crate::menu::virtual_chest::open(region, c.id, 0, "x", slots, 0).unwrap();
                region.menus.get_mut(&c.id).unwrap().set_carried(taken);
            } else {
                player(&mut h, &c).inventory_cursor.hold(taken);
            }
            assert_eq!(total(&mut h, items::DIRT), (33, 0));
            let parts = abi::PART_ALL & !abi::PART_LOCATION;
            let saved = ask(&mut h, &c, move |api, p| api.capture_player(p, parts)).unwrap();
            assert_eq!(total(&mut h, items::DIRT), (33, 0), "round {round}");
            // 中间换成竞技场的一套，连光标和合成格也拿着。
            // In between they carry an arena kit, on the cursor and in the grid too.
            for slot in &mut player(&mut h, &c).inventory.slots[1..] {
                *slot = ItemStack::new(items::EMERALD, 64);
            }
            let p = player(&mut h, &c);
            p.inventory_cursor.hold(ItemStack::new(items::EMERALD, 64));
            for _ in 0..2 {
                let saved = saved.clone();
                ask(&mut h, &c, move |api, p| {
                    api.restore_player(p, &saved, parts, 0)
                })
                .unwrap();
                let left = [items::DIRT, items::STICK, items::DIAMOND, items::EMERALD]
                    .map(|item| total(&mut h, item));
                assert_eq!(left, [(33, 0), (3, 0), (7, 0), (0, 0)], "round {round}");
            }
            // 下一轮要有一整叠在 9 号格。 / The next round takes from slot 9 again.
            let p = player(&mut h, &c);
            for slot in p.inventory.slots.iter_mut() {
                if slot.item == items::DIRT {
                    *slot = ItemStack::empty();
                }
            }
            p.inventory.slots[9] = ItemStack::new(items::DIRT, 33);
        }
        h.shut_down();
    }
}

/// 只还生命、不还效果：吸收血量不会超过现在的上限。
/// Restoring health without the effects keeps absorption within what the player can have now.
#[test]
fn restored_absorption_needs_its_effect() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let c = h.join_and_settle("Alex");
    let parts = abi::PART_HEALTH | abi::PART_EFFECTS;
    let saved = ask(&mut h, &c, move |api, p| {
        let effect = abi::MobEffect {
            id: mob_effect::ABSORPTION,
            duration: 1000,
            amplifier: 1,
            ..Default::default()
        };
        api.add_effect(p, effect).unwrap();
        let saved = api.capture_player(p, parts).unwrap();
        api.remove_effect(p, -1).unwrap();
        saved
    });
    for (what, hearts) in [(abi::PART_HEALTH, 0.), (parts, 8.)] {
        let saved = saved.clone();
        ask(&mut h, &c, move |api, p| {
            api.restore_player(p, &saved, what, 0)
        })
        .unwrap();
        assert_eq!(player(&mut h, &c).health.absorption, hearts);
    }
    h.shut_down();
}

#[test]
fn restoring_a_location_waits_for_the_landing_and_reports_a_veto() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (rooted, free) = two_islands(&mut h, "Rooted", "Free");
        for (c, lands) in [(&rooted, false), (&free, true)] {
            let saved = ask(&mut h, c, |api, p| {
                api.capture_player(p, abi::PART_LOCATION | abi::PART_EXPERIENCE)
            })
            .unwrap();
            // 去另一个维度，再还回来。 / Go to another dimension and come back.
            let region = h.player_region(c);
            let there = crate::dimension_change::DimensionTransition::absolute(
                Vec3::new(8.5, 70., 8.5),
                0.,
                0.,
            );
            let there = crate::dimension_change::TransitTarget::Exact(there);
            let before = region.players[&c.id].position();
            if lands {
                crate::dimension_change::request(region, c.id, DimId::Nether, there);
                settle(&mut h, c, |p| p.dim == DimId::Nether);
            } else {
                h.move_to(c, 8.5, 408.5);
                h.receive_all_chunks(c);
            }
            let from = h.player(c).position();
            let cookie = SERIAL.fetch_add(1, Ordering::Relaxed);
            let parts = abi::PART_LOCATION | abi::PART_EXPERIENCE;
            ask(&mut h, c, move |api, p| {
                api.restore_player(p, &saved, parts, cookie)
            })
            .unwrap();
            for _ in 0..40 {
                h.tick();
            }
            assert_eq!(receipts(cookie), [lands]);
            let p = h.player(c);
            let target = if lands { before } else { from };
            assert!(
                p.position().distance_to_sqr(target) < 1.,
                "{:?}",
                p.position()
            );
            assert_eq!(p.dim, DimId::Overworld);
        }
        h.shut_down();
    }
}

#[test]
fn the_dead_respawn_where_the_plugin_says() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let c = h.join_and_settle("Alex");
        assert_eq!(
            ask(&mut h, &c, |api, p| api.respawn(p, None)),
            Err(Status::REFUSED)
        );
        let at = |dimension, x: f64| abi::Location {
            dimension,
            x,
            y: 80.,
            z: 8.5,
        };
        let nether = DimId::Nether.index() as u64;
        // 就近、别的岛、别的维度、按官方规则。 / Nearby, another island, another dimension, vanilla.
        for goal in [
            Some(at(0, 9.5)),
            Some(at(0, 408.5)),
            Some(at(nether, 40.5)),
            None,
        ] {
            ask(&mut h, &c, |api, p| api.set_health(p, 0.)).unwrap();
            assert!(player(&mut h, &c).dead);
            ask(&mut h, &c, move |api, p| {
                let nowhere = at(77, 0.);
                assert_eq!(api.respawn(p, Some(nowhere)), Err(Status::INVALID));
                api.respawn(p, goal)
            })
            .unwrap();
            settle(&mut h, &c, |p| !p.dead);
            let p = h.player(&c);
            assert_eq!(p.health.health, 20.);
            if let Some(goal) = goal {
                assert_eq!(p.dim.index() as u64, goal.dimension);
                assert!((p.position().x - goal.x).abs() < 0.5, "{:?}", p.position());
            } else {
                assert_eq!(p.dim, DimId::Overworld);
            }
            h.receive_all_chunks(&c);
        }
        h.shut_down();
    }
}

#[test]
fn a_hardcore_respawn_turns_into_a_spectator() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let c = h.join_and_settle("Alex");
    h.world.master.global.state_mut().hardcore = true;
    h.world.publish_global();
    ask(&mut h, &c, |api, p| api.set_health(p, 0.)).unwrap();
    ask(&mut h, &c, |api, p| api.respawn(p, None)).unwrap();
    settle(&mut h, &c, |p| !p.dead);
    assert_eq!(h.player(&c).game_mode, GameMode::Spectator);
    h.shut_down();
}

#[test]
fn effects_slots_and_spawns_answer_as_documented() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    for threads in WORLDS {
        let mut h = world(threads);
        let (alex, steve) = two_islands(&mut h, "Alex", "Slotted");
        let homeless = h.join_and_settle("Homeless");
        let far = handle(&steve);
        ask(&mut h, &alex, move |api, p| {
            let me = abi::DataTarget::player(p);
            assert_eq!(api.effects(me).unwrap().len(), 0);
            assert_eq!(api.remove_effect(p, -1), Err(Status::NOT_FOUND));
            assert_eq!(api.remove_effect(p, -2), Err(Status::INVALID));
            for id in [mob_effect::SPEED, mob_effect::HASTE, mob_effect::LUCK] {
                let effect = abi::MobEffect {
                    id,
                    duration: 200,
                    ..Default::default()
                };
                api.add_effect(p, effect).unwrap();
            }
            assert_eq!(api.effects(me).unwrap().len(), 3);
            api.remove_effect(p, -1).unwrap();
            assert_eq!(api.effects(me).unwrap().len(), 0);

            api.set_held_slot(p, 5).unwrap();
            assert_eq!(api.player_view(p).unwrap().selected_slot, 5);
            api.set_held_slot(p, 5).unwrap();

            assert_eq!(api.player_spawn(p).err(), Some(Status::NOT_FOUND));
            let mut spawn = abi::SpawnPoint {
                at: abi::Location {
                    dimension: 1,
                    x: -3.5,
                    y: 70.,
                    z: 4.9,
                },
                yaw: 90.,
                pitch: 0.,
            };
            api.set_player_spawn(p, Some(spawn), true).unwrap();
            let set = api.player_spawn(p).unwrap();
            assert_eq!(
                (set.at.dimension, set.at.x, set.at.z, set.yaw),
                (1, -4., 4., 90.)
            );
            spawn.at.dimension = 9;
            assert_eq!(
                api.set_player_spawn(p, Some(spawn), true),
                Err(Status::INVALID)
            );
            api.set_player_spawn(p, None, false).unwrap();
            assert_eq!(api.player_spawn(p).err(), Some(Status::NOT_FOUND));
        });
        if threads.is_some() {
            // 别的岛上的人碰不到。 / Someone on another island is out of reach.
            ask(&mut h, &alex, move |api, _| {
                let gone = Err(Status::NOT_OWNED);
                assert_eq!(api.set_held_slot(far, 1), gone);
                assert_eq!(api.set_flight(far, true, false, None), gone);
                assert_eq!(api.respawn(far, None), gone);
                assert_eq!(api.set_player_spawn(far, None, false), gone);
                assert_eq!(api.restore_player(far, &[10, 0], 1, 0), gone);
                let them = abi::DataTarget::player(far);
                assert_eq!(api.effects(them).err(), Some(Status::NOT_OWNED));
            });
        }
        steve.take_frames();
        assert_eq!(
            ask(&mut h, &steve, |api, p| api.set_held_slot(p, 5)),
            Err(Status::REFUSED)
        );
        assert_eq!(h.player(&steve).inventory.selected, 0);
        let refused = ask(&mut h, &homeless, |api, p| {
            api.set_player_spawn(p, Some(abi::SpawnPoint::default()), true)
        });
        assert_eq!(refused, Err(Status::REFUSED));
        assert!(h.player(&homeless).respawn.is_none());
        // 生物也行。 / Mobs work too.
        let chicken = mc_bamboo_data::registries::entity_type::CHICKEN;
        ask(&mut h, &alex, move |api, p| {
            let at = api.player(p).unwrap();
            let at = abi::Location {
                dimension: at.dimension,
                x: at.x,
                y: at.y,
                z: at.z,
            };
            let mob = api.spawn_entity(chicken, at).unwrap();
            let effect = abi::MobEffect {
                id: mob_effect::SPEED,
                duration: 200,
                ..Default::default()
            };
            api.add_effect(mob, effect).unwrap();
            let target = abi::DataTarget::entity(mob);
            assert_eq!(api.effects(target).unwrap()[0].id, mob_effect::SPEED);
            api.remove_effect(mob, -1).unwrap();
            assert!(api.effects(target).unwrap().is_empty());
        });
        h.shut_down();
    }
}

#[test]
fn a_view_is_readable_while_the_block_world_borrows_the_player() {
    let _turn = TURN.lock().unwrap_or_else(|held| held.into_inner());
    let mut h = world(None);
    let c = h.join_and_settle("Placeless");
    let p = player(&mut h, &c);
    p.pitch = 90.;
    p.game_mode = GameMode::Creative;
    p.inventory.slots[36] = ItemStack::new(items::STONE, 1);
    let feet = p.position();
    let under = BlockPos::new(feet.x as i32 + 1, feet.y as i32 - 1, feet.z as i32);
    h.request(
        &c,
        PlayRequest::UseItemOn {
            hand: mc_bamboo_core::Hand::Main,
            pos: under,
            face: mc_bamboo_core::Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    h.tick();
    h.tick();
    assert!(events("Placeless").contains(&"place"));
    h.shut_down();
}
