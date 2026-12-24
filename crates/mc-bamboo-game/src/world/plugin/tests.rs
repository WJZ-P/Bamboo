use super::super::{
    datapack_tests::WorldDir,
    tests::{Client, Frame, Harness},
};
use super::*;
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, PlayerActionKind},
};
use std::sync::Mutex;

#[derive(Debug, PartialEq, Eq)]
enum Sample {
    Event(&'static str),
    Placement(BlockPos, u64, u64),
    Foreign(Status, String),
    Clock(i64),
    At(bool, String),
    Retired(String),
    Follow(i32, String),
}
static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());

const SUBMIT: u64 = 1 << 32;
const CLOCK: u64 = u64::MAX - 1;
struct Routing(Api, std::sync::atomic::AtomicU64);
impl Plugin for Routing {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("route", 0, 0)?;
        for kind in [
            abi::PLAYER_JOIN,
            abi::PLAYER_QUIT,
            abi::PLAYER_CHAT,
            abi::PLAYER_COMMAND,
            abi::BLOCK_BREAK,
            abi::BLOCK_PLACE,
        ] {
            reg.monitor(kind, false, 0)?;
        }
        Ok(Self(reg.api(), Default::default()))
    }
    fn on_enable(&self) -> Status {
        self.0.run_global(1, CLOCK).err().unwrap_or(Status::OK)
    }
    fn on_monitor(&self, e: &bamboo_plugin::Event<'_>, _: u64) -> Result<(), Status> {
        use bamboo_plugin::EventData;
        let name = match e.data {
            EventData::Join => {
                if self.0.player_name(e.player)? == "Remote" {
                    self.1.store(e.player, std::sync::atomic::Ordering::Relaxed);
                }
                "join"
            }
            EventData::Quit if self.0.player_name(e.player)? == "Guest" => "quit",
            EventData::Chat("across") => "chat",
            EventData::Command(_) => "command",
            EventData::Break(_, _, _) if e.cancelled() => "break",
            EventData::Place(dim, pos, previous, placed) => {
                let mode = if placed == u64::from(blocks::LILY_PAD) {
                    GameMode::Survival
                } else {
                    GameMode::Creative
                };
                let remote = self.1.load(std::sync::atomic::Ordering::Relaxed);
                if self.0.player_name(e.player)? != "Guest"
                    || self.0.player(e.player)?.game_mode != mode as u8
                    || self.0.player(remote).err() != Some(Status::NOT_OWNED)
                    || self.0.inventory_slot(e.player, 0).err() != Some(Status::UNAVAILABLE)
                    || self
                        .0
                        .set_inventory_slot(e.player, 0, abi::Item::default())
                        .err()
                        != Some(Status::UNAVAILABLE)
                    || self.0.inventory_slot(remote, 0).err() != Some(Status::NOT_OWNED)
                    || self.0.read_block(dim, pos)? != previous
                    || !e.cancelled()
                {
                    return Err(Status::INVALID);
                }
                SAMPLES.lock().unwrap().push(Sample::Placement(
                    BlockPos::new(pos.x, pos.y, pos.z),
                    previous,
                    placed,
                ));
                return Ok(());
            }
            _ => return Err(Status::INVALID),
        };
        SAMPLES.lock().unwrap().push(Sample::Event(name));
        Ok(())
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let x = args.parse::<i32>().map_err(|_| Status::INVALID)?;
        let uuid = self.0.player(p)?.uuid;
        self.0.run_on_player(uuid, 1, SUBMIT | x as u64)?;
        self.0.run_on_player(uuid, 20, 0)
    }
    fn on_task(&self, p: u64, user: u64) -> Result<(), Status> {
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        if user == CLOCK {
            SAMPLES
                .lock()
                .unwrap()
                .push(Sample::Clock(self.0.game_tick()?));
            return Ok(());
        }
        if user & SUBMIT != 0 {
            let x = user as i32;
            let pos = abi::BlockPos { x, y: -60, z: 8 };
            let status = self.0.read_block(0, pos).err().unwrap_or(Status::OK);
            SAMPLES
                .lock()
                .unwrap()
                .push(Sample::Foreign(status, thread));
            let remote = self.1.load(std::sync::atomic::Ordering::Relaxed);
            self.0.message(remote, "Across islands")?;
            self.0.run_at(0, x >> 4, 0, 1, x as u64)?;
            return self.0.run_at(0, 900_000, 900_000, 1, u64::MAX);
        }
        let value = if p == 0 {
            Sample::At(
                self.0
                    .read_block(
                        0,
                        abi::BlockPos {
                            x: user as i32,
                            y: -60,
                            z: 8,
                        },
                    )
                    .is_ok(),
                thread,
            )
        } else {
            Sample::Follow(self.0.player(p)?.x.floor() as i32, thread)
        };
        SAMPLES.lock().unwrap().push(value);
        Ok(())
    }
    fn on_retired(&self, _: u64) -> Result<(), Status> {
        SAMPLES.lock().unwrap().push(Sample::Retired(
            std::thread::current().name().unwrap_or_default().to_owned(),
        ));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Routing, static_when = test);

pub(super) fn has_message(frames: &[Frame], text: &str) -> bool {
    let body = super::super::tests::body_of(crate::links::encode_frames(
        &mc_bamboo_protocol::packet::play::SystemChat {
            content: &mc_bamboo_protocol::text::Component::text(text),
            overlay: false,
        },
    ));
    frames
        .iter()
        .any(|f| f.id == clientbound::SYSTEM_CHAT && f.body == body)
}
fn command(h: &mut Harness, c: &Client, line: &str) {
    h.request(c, PlayRequest::unsigned_command(line));
    h.tick();
}

fn guard_scene(threads: usize) -> Vec<&'static str> {
    SAMPLES.lock().unwrap().clear();
    let dir = WorldDir::new("guard-phase-one");
    dir.write(
        "config.toml",
        "mark_block='minecraft:gold_block'\n[box]\nmin=[0,-64,0]\nmax=[15,90,15]\n",
    );
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("guard", dir.root(), guard::bamboo_plugin_v1())
            .unwrap();
        loader
            .register("routing", dir.root(), bamboo_plugin_v1())
            .unwrap();
    }
    let mut h = Harness::new_islands(2, threads);
    // 测试显式提供自己的插件时取代环境里的空插件。 / Explicit fixture overrides the environment's noop.
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let first_tick = h.world.master.global.time().0 + 1;
    h.tick();
    assert_eq!(
        SAMPLES.lock().unwrap().as_slice(),
        [Sample::Clock(first_tick)]
    );
    let c = h.join("Guest");
    h.tick();
    let frames = c.take_frames();
    assert!(has_message(&frames, "Welcome, Guest!"));
    let tree = frames
        .iter()
        .find(|f| f.id == clientbound::COMMANDS)
        .unwrap();
    assert!(tree.body.windows(11).any(|s| s == b"guard:hello"));
    h.confirm_teleport(&c);
    h.load_player(&c);
    h.receive_all_chunks(&c);
    let elder = h.join_and_settle("Remote");
    let x = 408;
    h.move_to(&elder, f64::from(x) + 0.5, 8.5);
    h.receive_all_chunks(&elder);
    assert_ne!(
        h.world.islands.island_of_player(c.id),
        h.world.islands.island_of_player(elder.id)
    );
    let p = h.player(&c).position();
    let base = BlockPos::new(
        p.x.floor() as i32 + 2,
        p.y.floor() as i32 - 1,
        p.z.floor() as i32,
    );
    let r = h.player_region(&c);
    r.chunks.set_block(base, blocks::STONE);
    r.chunks.set_block(base.above(), blocks::AIR);
    let player = r.players.get_mut(&c.id).unwrap();
    player.game_mode = GameMode::Creative;
    player.is_op = true;
    player.permission_level = 4;
    let slot = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[slot] = ItemStack::new(items::DIRT, 8);
    c.take_frames();
    h.request(
        &c,
        PlayRequest::PlayerAction {
            action: PlayerActionKind::StartDestroyBlock,
            pos: base,
            face: Direction::Up,
            sequence: 1,
        },
    );
    h.tick();
    assert_eq!(h.player_region(&c).chunks.block(base), Some(blocks::STONE));
    let frames = c.take_frames();
    assert!(has_message(&frames, "This block is protected."));
    assert!(frames.iter().any(|f| f.id == clientbound::BLOCK_UPDATE));
    h.request(
        &c,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: base,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 2,
        },
    );
    h.tick();
    assert_eq!(
        h.player_region(&c).chunks.block(base.above()),
        Some(blocks::AIR)
    );
    let frames = c.take_frames();
    assert!(has_message(&frames, "This block is protected."));
    assert!(
        frames
            .iter()
            .filter(|f| f.id == clientbound::BLOCK_UPDATE)
            .count()
            >= 2
    );
    let water = BlockPos::new(
        p.x.floor() as i32,
        p.y.floor() as i32 - 2,
        p.z.floor() as i32,
    );
    let r = h.player_region(&c);
    r.chunks.set_block(water, blocks::WATER);
    r.chunks.set_block(water.above(), blocks::AIR);
    let player = r.players.get_mut(&c.id).unwrap();
    player.game_mode = GameMode::Survival;
    let slot = player.inventory.hand_slot(Hand::Off);
    player.inventory.slots[slot] = ItemStack::new(items::LILY_PAD, 2);
    h.request(
        &c,
        PlayRequest::UseItem {
            hand: Hand::Off,
            sequence: 3,
            yaw: 0.0,
            pitch: 90.0,
        },
    );
    h.tick();
    assert_eq!(
        h.player_region(&c).chunks.block(water.above()),
        Some(blocks::AIR)
    );
    assert_eq!(h.player(&c).inventory.held(Hand::Off).count, 2);
    let frames = c.take_frames();
    assert!(has_message(&frames, "This block is protected."));
    assert!(
        frames
            .iter()
            .any(|f| f.id == clientbound::BLOCK_CHANGED_ACK && f.body == [3])
    );
    h.player_region(&c)
        .players
        .get_mut(&c.id)
        .unwrap()
        .game_mode = GameMode::Creative;
    let (send, reply) = std::sync::mpsc::channel();
    h.inbox_sender()
        .send(Inbound::RconCommand(
            "plugins".into(),
            Box::new(move |line| send.send(line).unwrap()),
        ))
        .unwrap();
    h.tick();
    // RCON 和控制台看到状态，玩家看到名字。 / RCON and the console see states, players see names.
    let listed: Vec<_> = reply.try_iter().collect();
    let listed = listed.join("\n");
    assert!(listed.contains("插件：在跑 2") && listed.contains("Plugins: 2 running"));
    assert!(listed.contains("[running] guard") && listed.contains("[在跑] routing"));
    command(&mut h, &c, "plugins");
    let listed = c.take_frames();
    let says = |text: &[u8]| {
        let mut chat = listed.iter().filter(|f| f.id == clientbound::SYSTEM_CHAT);
        chat.any(|f| f.body.windows(text.len()).any(|part| part == text))
    };
    assert!(says(b"[running] guard") && says(b"[running] routing"));
    command(&mut h, &c, "guard:hello");
    assert!(has_message(&c.take_frames(), "Hello!"));
    command(&mut h, &c, &format!("route {x}"));
    let mark_due = h.player_region(&c).global.time.0 + 20;
    command(&mut h, &c, "guard mark");
    command(&mut h, &c, "tp Guest Remote");
    assert_eq!(
        h.world.islands.island_of_player(c.id),
        h.world.islands.island_of_player(elder.id)
    );
    assert!(has_message(&elder.take_frames(), "Across islands"));
    let p = h.player(&c).position();
    let marked = BlockPos::new(
        p.x.floor() as i32,
        p.y.floor() as i32 - 1,
        p.z.floor() as i32,
    );
    assert_eq!(marked.x, x);
    while h.world.master.global.time().0 < mark_due - 1 {
        h.tick();
        assert_ne!(
            h.player_region(&c).chunks.block(marked),
            Some(blocks::GOLD_BLOCK)
        );
    }
    h.tick();
    assert_eq!(h.world.master.global.time().0, mark_due);
    assert_eq!(
        h.player_region(&c).chunks.block(marked),
        Some(blocks::GOLD_BLOCK)
    );
    h.request(&c, PlayRequest::unsigned_chat("across"));
    h.tick();
    assert!(
        elder
            .take_frames()
            .iter()
            .any(|frame| frame.id == clientbound::PLAYER_CHAT)
    );
    h.inbox_sender()
        .send(Inbound::Leave { player: c.id })
        .unwrap();
    h.tick();
    let samples = std::mem::take(&mut *SAMPLES.lock().unwrap());
    let mut order = Vec::new();
    let mut placements = Vec::new();
    for sample in samples {
        match sample {
            Sample::Event(name) => order.push(name),
            Sample::Placement(pos, previous, placed) => {
                placements.push((pos, previous, placed));
                order.push("place");
            }
            Sample::Clock(_) => order.push("clock"),
            Sample::Foreign(status, thread) => {
                assert_eq!(thread.starts_with("bamboo-island-"), threads > 0);
                assert_eq!(status, Status::NOT_OWNED);
                order.push("foreign");
            }
            Sample::Retired(thread) => {
                assert_eq!(thread, std::thread::current().name().unwrap());
                order.push("retired");
            }
            Sample::At(owned, thread) => {
                assert!(owned);
                assert_eq!(thread.starts_with("bamboo-island-"), threads > 0);
                order.push("at");
            }
            Sample::Follow(pos, thread) => {
                assert_eq!(pos, x);
                assert_eq!(thread.starts_with("bamboo-island-"), threads > 0);
                order.push("follow");
            }
        }
    }
    assert_eq!(
        placements,
        [
            (
                base.above(),
                u64::from(blocks::AIR),
                u64::from(blocks::DIRT)
            ),
            (
                water.above(),
                u64::from(blocks::AIR),
                u64::from(blocks::LILY_PAD)
            ),
        ]
    );
    let tasks: Vec<_> = order
        .iter()
        .copied()
        .filter(|s| matches!(*s, "foreign" | "retired" | "at" | "follow"))
        .collect();
    assert_eq!(tasks, ["foreign", "retired", "at", "follow"]);
    for event in ["join", "quit", "chat", "command", "break", "place"] {
        assert!(order.contains(&event), "{event} missing in {order:?}");
    }
    h.shut_down();
    order
}

#[test]
fn guard_cancels_only_protected_edits_and_tasks_follow_their_owner() {
    let first = guard_scene(0);
    assert_eq!(guard_scene(0), first);
    guard_scene(2);
}
