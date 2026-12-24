use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use bamboo_plugin::{
    Api, ArgumentKind, Arguments, CommandNode, CommandScope, Event, EventData, Plugin, Registrar,
    Status, SuggestionRequest, Suggestions, abi,
};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::codec::Reader;

use super::{
    super::{
        datapack_tests::WorldDir,
        tests::{Client, Harness},
    },
    *,
};

const REMOTE: ChunkPos = ChunkPos::new(25, 0);
const TICKET: ChunkPos = ChunkPos::new(40, 20);
static TICKET_HANDLE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq)]
enum Sample {
    Exclusive(u64, bool),
    ForeignTicket,
    Chunk {
        delivered: bool,
        island: u32,
        generation: u64,
        worker: bool,
    },
    Weather(u8, u8),
    Time(i64, i64),
    Save(u8, u8),
    Reload(u64, u64),
}

static SERIAL: Mutex<()> = Mutex::new(());
static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());
static SUGGESTIONS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STALLED: AtomicBool = AtomicBool::new(false);
static RELEASE: AtomicBool = AtomicBool::new(false);

struct Extension(Api);

fn node(parent: Option<u32>, name: &str, kind: ArgumentKind) -> CommandNode<'_> {
    CommandNode {
        parent,
        name,
        kind,
        level: 0,
        execute: None,
        suggest: None,
    }
}

impl Plugin for Extension {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for (name, scope) in [
            ("owned", CommandScope::Sender),
            ("whole", CommandScope::World),
        ] {
            reg.command_tree(
                scope,
                &[
                    node(None, name, ArgumentKind::Literal),
                    CommandNode {
                        level: 4,
                        ..node(Some(0), "typed", ArgumentKind::Literal)
                    },
                    node(Some(1), "count", ArgumentKind::Integer(1, 10)),
                    node(Some(2), "fraction", ArgumentKind::Double(-2.0, 3.0)),
                    node(Some(3), "label", ArgumentKind::Quoted),
                    node(Some(4), "where", ArgumentKind::BlockPos),
                    node(Some(5), "one", ArgumentKind::Entity(true)),
                    CommandNode {
                        execute: Some(u64::from(name == "whole")),
                        ..node(Some(6), "players", ArgumentKind::Player(false))
                    },
                ],
            )?;
        }
        reg.command_tree(
            CommandScope::Sender,
            &[
                node(None, "choices", ArgumentKind::Literal),
                node(Some(0), "prefix", ArgumentKind::Word),
                CommandNode {
                    execute: Some(2),
                    suggest: Some(2),
                    ..node(Some(1), "option", ArgumentKind::Word)
                },
            ],
        )?;
        reg.command("ticket", 0, 0)?;
        for kind in abi::CHUNK_DELIVERED..=abi::DATAPACK_RELOAD {
            reg.monitor(kind, false, 0)?;
        }
        Ok(Self(reg.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_parsed_command(
        &self,
        player: abi::Handle,
        args: Arguments<'_>,
        whole: u64,
    ) -> Result<(), Status> {
        if whole == 2 {
            return Ok(());
        }
        assert_eq!(args.integer("count"), Ok(7));
        assert_eq!(args.number("fraction"), Ok(2.5));
        assert_eq!(args.text("label"), Ok("three words here"));
        let pos = args.block_pos("where")?;
        assert_eq!((pos.x, pos.y, pos.z), (408, -60, 8));
        assert_eq!(args.entities("one")?.len(), 1);
        assert_eq!(args.entities("one")?[0].handle, player);
        assert_eq!(args.players("players")?.len(), 2);
        let remote = if args.players("players")?[0].handle == player {
            args.players("players")?[1].handle
        } else {
            args.players("players")?[0].handle
        };
        let found = self.0.read_block(0, pos);
        if whole == 1 {
            assert!(found.is_ok());
            assert_eq!(self.0.player_name(remote).as_deref(), Ok("Remote"));
            assert_eq!(self.0.world_stats()?.players, 2);
        } else {
            assert_eq!(found, Err(Status::NOT_OWNED));
            assert_eq!(self.0.world_stats().err(), Some(Status::NOT_OWNED));
        }
        self.0.message(
            player,
            if whole == 1 {
                "whole arguments"
            } else {
                "owned arguments"
            },
        )
    }

    fn on_command(&self, _: u64, arg: &str, _: u64) -> Result<(), Status> {
        match arg {
            "add" => {
                assert_eq!(
                    self.0.acquire_chunk_ticket(13, TICKET.x, TICKET.z),
                    Err(Status::NOT_OWNED)
                );
                let id = self.0.acquire_chunk_ticket(0, TICKET.x, TICKET.z)?;
                TICKET_HANDLE.store(id, Ordering::Release);
                self.0.run_exclusive(1, 8)
            }
            "remove" => self
                .0
                .release_chunk_ticket(TICKET_HANDLE.load(Ordering::Acquire)),
            _ => Ok(()),
        }
    }

    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        let remote = abi::BlockPos {
            x: 408,
            y: -60,
            z: 8,
        };
        let stats = self.0.world_stats()?;
        let worker = std::thread::current()
            .name()
            .is_some_and(|n| n.starts_with("bamboo-island"));
        assert!(self.0.read_block(0, remote).is_ok());
        SAMPLES
            .lock()
            .unwrap()
            .push(Sample::Exclusive(stats.players, worker));
        Ok(())
    }

    fn on_suggestion(
        &self,
        request: SuggestionRequest<'_>,
        out: &mut Suggestions<'_>,
        _: u64,
    ) -> Result<(), Status> {
        assert_eq!(self.0.game_tick(), Err(Status::NO_CONTEXT));
        assert_eq!(
            self.0.acquire_chunk_ticket(u64::MAX, i32::MAX, 0),
            Err(Status::NO_CONTEXT)
        );
        assert!(
            std::thread::current()
                .name()
                .unwrap()
                .starts_with("bamboo-suggestions-")
        );
        assert_eq!(
            request.cursor as usize,
            request.input.encode_utf16().count()
        );
        assert!(!request.player.is_empty());
        assert_ne!((request.uuid.high, request.uuid.low), (0, 0));
        let prefix = request.arguments.text("prefix")?;
        SUGGESTIONS.lock().unwrap().push(prefix.to_owned());
        if prefix == "wrong" {
            // 排任务也不行；最后没做成的那次写进日志。
            // Scheduling is out too; the last failed call goes to the log.
            assert_eq!(self.0.run_global(1, 0), Err(Status::NO_CONTEXT));
            assert_eq!(self.0.run_async(0), Err(Status::NO_CONTEXT));
            self.0.player_name(1)?;
        }
        if prefix == "stall" {
            STALLED.store(true, Ordering::Release);
            while !RELEASE.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        out.add(prefix)
    }

    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        let worker = std::thread::current()
            .name()
            .is_some_and(|n| n.starts_with("bamboo-island"));
        let sample = match event.data {
            EventData::ChunkDelivered(e) if (e.x, e.z) == (TICKET.x, TICKET.z) => {
                assert_eq!(e.dimension, 0);
                Sample::Chunk {
                    delivered: true,
                    island: e.island,
                    generation: e.generation,
                    worker,
                }
            }
            EventData::ChunkReclaimed(e) if (e.x, e.z) == (TICKET.x, TICKET.z) => {
                assert_eq!(e.dimension, 0);
                Sample::Chunk {
                    delivered: false,
                    island: e.island,
                    generation: e.generation,
                    worker,
                }
            }
            EventData::TimeJump(e) => {
                assert!(!worker);
                assert_eq!(e.dimension, 0);
                Sample::Time(e.previous, e.time)
            }
            EventData::WeatherChange(e) => {
                assert!(!worker);
                assert_eq!(e.dimension, 0);
                Sample::Weather(e.previous, e.weather)
            }
            EventData::WorldSave(e) => {
                assert!(!worker);
                Sample::Save(e.reason, e.flush)
            }
            EventData::DatapackReload(e) => {
                assert!(!worker);
                Sample::Reload(e.previous, e.generation)
            }
            _ => return Ok(()),
        };
        assert!(!event.cancelled());
        SAMPLES.lock().unwrap().push(sample);
        Ok(())
    }
}

bamboo_plugin::export_plugin!(Extension, static_when = test);

mod completion {
    bamboo_plugin::export_plugin!(super::Extension, static_when = test);
}

mod other {
    use super::*;
    struct Other(Api);
    impl Plugin for Other {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("other", 0, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, _: u64, _: &str, _: u64) -> Result<(), Status> {
            assert_eq!(
                self.0
                    .release_chunk_ticket(TICKET_HANDLE.load(Ordering::Acquire)),
                Err(Status::NOT_OWNED)
            );
            SAMPLES.lock().unwrap().push(Sample::ForeignTicket);
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Other, static_when = test);
}

fn setup(threads: usize, dir: &WorldDir) -> (Harness, Client, Client) {
    let mut h = Harness::new_islands_with_save(2, dir.root(), threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("extension", dir.root(), bamboo_plugin_v1())
            .unwrap();
        loader
            .register("other", dir.root(), other::bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let guest = h.join_and_settle("Guest");
    let remote = h.join_and_settle("Remote");
    h.move_to(&remote, 408.5, 8.5);
    h.receive_all_chunks(&remote);
    h.ensure_loaded(&[REMOTE]);
    let first = h.world.islands.island_of_player(guest.id).unwrap();
    let second = h.world.islands.island_of_player(remote.id).unwrap();
    assert_ne!(first, second);
    assert_eq!(h.world.islands.island_of_chunk(REMOTE), Some(second));
    (h, guest, remote)
}

fn command(h: &mut Harness, player: &Client, input: &str) {
    h.request(player, PlayRequest::unsigned_command(input));
    h.tick();
}

fn console(h: &mut Harness, input: &str) {
    h.inbox_sender()
        .send(Inbound::ConsoleCommand(input.to_owned()))
        .unwrap();
    h.tick();
}

fn until(h: &mut Harness, mut ready: impl FnMut(&Harness) -> bool) {
    for _ in 0..2000 {
        if ready(h) {
            return;
        }
        h.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("插件测试没有在 2000 刻内达到预期状态");
}

#[test]
fn phase_three_world_commands_and_events() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut sequences = Vec::new();
    for threads in [0, 2] {
        let dir = WorldDir::new(if threads == 0 {
            "phase3-inline"
        } else {
            "phase3-detached"
        });
        let (mut h, guest, remote) = setup(threads, &dir);
        let player = h.player_region(&guest).players.get_mut(&guest.id).unwrap();
        player.permission_level = 4;
        player.is_op = true;
        SAMPLES.lock().unwrap().clear();

        command(
            &mut h,
            &guest,
            "owned typed 7 2.5 \"three words here\" 408 -60 8 @s @a",
        );
        command(
            &mut h,
            &guest,
            "extension:whole typed 7 2.5 \"three words here\" 408 -60 8 @s @a",
        );
        let frames = guest.take_frames();
        assert!(super::tests::has_message(&frames, "owned arguments"));
        assert!(super::tests::has_message(&frames, "whole arguments"));
        // 链尾是插件的命令也照样执行，要整个世界的照样借到。
        // A plugin command at the end of a chain runs too, with the whole world when it needs it.
        for head in ["execute as @s run", "execute run execute run", "return run"] {
            let line = format!("{head} whole typed 7 2.5 \"three words here\" 408 -60 8 @s @a");
            command(&mut h, &guest, &line);
            let frames = guest.take_frames();
            assert!(
                super::tests::has_message(&frames, "whole arguments"),
                "{line}"
            );
        }
        command(&mut h, &guest, "ticket add");
        if threads != 0 {
            let owner = h.world.islands.island_of_player(remote.id).unwrap();
            let ticket = h.world.islands.next_ticket();
            let away = h.world.islands.slot_mut(owner).unwrap().take(ticket);
            assert!(!h.world.islands.all_parked());
            assert!(h.world.start_plugin_tasks().is_empty());
            assert!(
                !SAMPLES
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|sample| matches!(sample, Sample::Exclusive(..)))
            );
            h.world.islands.slot_mut(owner).unwrap().put(away);
            h.world.drain_held();
            assert!(
                SAMPLES
                    .lock()
                    .unwrap()
                    .contains(&Sample::Exclusive(2, false))
            );
        }
        command(&mut h, &guest, "other");
        until(&mut h, |h| {
            h.world.islands.island_of_chunk(TICKET).is_some()
        });
        h.tick();
        assert!(
            h.world
                .tickets()
                .tickets_at(TICKET)
                .iter()
                .any(|ticket| ticket.ty == mc_bamboo_world::ticket::TicketType::Plugin)
        );
        let island = h.world.islands.island_of_chunk(TICKET).unwrap();
        command(&mut h, &guest, "ticket remove");
        until(&mut h, |_| {
            SAMPLES.lock().unwrap().iter().any(|sample| {
                matches!(
                    sample,
                    Sample::Chunk {
                        delivered: false,
                        ..
                    }
                )
            })
        });
        assert!(
            h.world
                .tickets()
                .tickets_at(TICKET)
                .iter()
                .all(|ticket| ticket.ty != mc_bamboo_world::ticket::TicketType::Plugin)
        );

        console(&mut h, "weather thunder 100");
        console(&mut h, "time set 12000");
        console(&mut h, "save-all flush");
        console(&mut h, "reload");
        until(&mut h, |_| {
            SAMPLES
                .lock()
                .unwrap()
                .iter()
                .any(|sample| matches!(sample, Sample::Reload(..)))
        });
        command(&mut h, &guest, "ticket add");
        assert!(!h.world.plugin_tickets.owned.is_empty());
        h.shut_down();
        assert!(h.world.plugin_tickets.owned.is_empty());
        let samples = std::mem::take(&mut *SAMPLES.lock().unwrap());
        assert!(
            samples.contains(&Sample::Exclusive(2, false)),
            "{samples:?}"
        );
        assert!(samples.contains(&Sample::ForeignTicket));
        assert!(samples.contains(&Sample::Weather(abi::WEATHER_CLEAR, abi::WEATHER_THUNDER)));
        assert!(
            samples.iter().any(|e| matches!(e, Sample::Time(_, 12000))),
            "{samples:?}"
        );
        assert!(samples.contains(&Sample::Save(abi::SAVE_COMMAND, 1)));
        assert!(samples.contains(&Sample::Save(abi::SAVE_SHUTDOWN, 1)));
        let chunks: Vec<_> = samples
            .iter()
            .filter_map(|e| match e {
                Sample::Chunk {
                    delivered,
                    island: owner,
                    worker,
                    generation,
                } => {
                    assert_eq!(*owner, island);
                    assert_eq!(*worker, threads > 0, "{samples:?}");
                    Some((*delivered, *generation))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            chunks
                .iter()
                .map(|(delivered, _)| *delivered)
                .collect::<Vec<_>>(),
            [true, false]
        );
        sequences.push(chunks);
    }
    assert_eq!(sequences[0], sequences[1]);
}

fn suggest(h: &mut Harness, player: &Client, transaction: i32, input: &str) {
    h.request(
        player,
        PlayRequest::CommandSuggestion {
            id: transaction,
            command: input.to_owned(),
        },
    );
    h.tick();
}

fn reply(player: &Client) -> Vec<(i32, String)> {
    player
        .take_frames()
        .iter()
        .filter(|frame| frame.id == clientbound::COMMAND_SUGGESTIONS)
        .map(|frame| {
            let transaction = Reader::new(&frame.body).varint().unwrap();
            (
                transaction,
                String::from_utf8_lossy(&frame.body).into_owned(),
            )
        })
        .collect()
}

#[test]
fn suggestions_coalesce_and_timeout_without_waiting_on_the_master() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut h = Harness::new_islands(2, 2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let dir = WorldDir::new("phase3-suggest");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("extension", dir.root(), completion::bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let player = h.join_and_settle("Requester");
    let other = h.join_and_settle("Other");
    STALLED.store(false, Ordering::Release);
    RELEASE.store(false, Ordering::Release);
    struct Unblock;
    impl Drop for Unblock {
        fn drop(&mut self) {
            RELEASE.store(true, Ordering::Release);
        }
    }
    let _unblock = Unblock;
    suggest(&mut h, &player, 10, "/choices stall ");
    until(&mut h, |_| STALLED.load(Ordering::Acquire));
    let before = h.global().time();
    for _ in 0..4 {
        h.tick();
    }
    assert!(h.global().time().0 >= before.0 + 4);
    assert!(reply(&player).is_empty());
    std::thread::sleep(Duration::from_millis(280));
    h.tick();
    suggest(&mut h, &player, 11, "/choices old ");
    suggest(&mut h, &player, 12, "/choices new ");
    suggest(&mut h, &other, 20, "/choices else ");
    RELEASE.store(true, Ordering::Release);
    let mut received_player = Vec::new();
    let mut received_other = Vec::new();
    for _ in 0..100 {
        h.tick();
        received_player.extend(reply(&player));
        received_other.extend(reply(&other));
        if !received_player.is_empty() && !received_other.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(received_player.len(), 1, "{received_player:?}");
    assert_eq!(received_player[0].0, 12);
    assert!(received_player[0].1.contains("new"));
    assert_eq!(received_other.len(), 1, "{received_other:?}");
    assert_eq!(received_other[0].0, 20);
    assert!(received_other[0].1.contains("else"));
    assert_eq!(
        std::mem::take(&mut *SUGGESTIONS.lock().unwrap()),
        ["stall", "new", "else"]
    );
    suggest(&mut h, &player, 13, "/choices wrong ");
    let error = || {
        let session = h.world.plugins.as_ref().unwrap();
        session.hooks.plugins()[0].last_error()
    };
    let begun = std::time::Instant::now();
    while error().is_empty() && begun.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        error(),
        "suggestion choices: NO_CONTEXT; player_name returned NO_CONTEXT: on_suggestion only \
         sees its request; keep what it needs in the plugin beforehand"
    );
    h.shut_down();
}
