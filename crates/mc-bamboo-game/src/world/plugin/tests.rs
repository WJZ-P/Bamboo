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
    Foreign(Status),
    At(bool, String),
    Retired(String),
    Follow(i32, String),
}
static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());

struct Routing(Api);
impl Plugin for Routing {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("route", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let x = args.parse::<i32>().map_err(|_| Status::INVALID)?;
        let pos = abi::BlockPos { x, y: -60, z: 8 };
        let status = self.0.read_block(0, pos).err().unwrap_or(Status::OK);
        SAMPLES.lock().unwrap().push(Sample::Foreign(status));
        self.0.run_at(0, x >> 4, 0, 1, x as u64)?;
        self.0.run_at(0, 900_000, 900_000, 1, u64::MAX)?;
        self.0.run_on_player(self.0.player(p)?.uuid, 20, 0)
    }
    fn on_task(&self, p: u64, user: u64) -> Result<(), Status> {
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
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

fn has_message(frames: &[Frame], text: &str) -> bool {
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
    command(&mut h, &c, "guard:hello");
    assert!(has_message(&c.take_frames(), "Hello!"));
    command(&mut h, &c, &format!("route {x}"));
    command(&mut h, &c, "guard mark");
    command(&mut h, &c, "tp Guest Remote");
    assert_eq!(
        h.world.islands.island_of_player(c.id),
        h.world.islands.island_of_player(elder.id)
    );
    for _ in 0..21 {
        h.tick();
    }
    let p = h.player(&c).position();
    let marked = BlockPos::new(
        p.x.floor() as i32,
        p.y.floor() as i32 - 1,
        p.z.floor() as i32,
    );
    assert_eq!(marked.x, x);
    assert_eq!(
        h.player_region(&c).chunks.block(marked),
        Some(blocks::GOLD_BLOCK)
    );
    let samples = std::mem::take(&mut *SAMPLES.lock().unwrap());
    let mut order = Vec::new();
    for sample in samples {
        match sample {
            Sample::Foreign(status) => {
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
    assert_eq!(order, ["foreign", "retired", "at", "follow"]);
    h.shut_down();
    order
}

#[test]
fn guard_cancels_only_protected_edits_and_tasks_follow_their_owner() {
    let first = guard_scene(0);
    assert_eq!(guard_scene(0), first);
    guard_scene(2);
}
