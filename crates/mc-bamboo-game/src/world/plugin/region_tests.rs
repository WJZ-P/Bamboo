//! 1.4 的维度、规则、区块票、区域和合岛，单线程齐步和多线程各走一遍。
//! 1.4 dimensions, rules, chunk tickets, regions and island merging, in lockstep and on threads.
use super::{
    super::{
        datapack_tests::WorldDir,
        tests::{Client, Harness},
    },
    *,
};
use bamboo_plugin::{Api, ChunkCopy, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::registries::entity_type;
use mc_bamboo_protocol::packet::play::{ClientCommandKind, GameMode};
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};

pub(super) type Job = Box<dyn FnOnce(Api, u64) + Send>;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Seen {
    /// 谁、区域的值、进（真）出、原因、问不问、从和到的 x。
    /// Who, the region's cookie, in or out, cause, whether asked, and x before and after.
    Cross(u64, u64, bool, u32, bool, i32, i32),
    Broken(u64, i32),
    Chunk(bool, i32, i32),
    Task(u64),
    Retired(u64, u8),
    Merged(String, String),
}

static TURN: Mutex<()> = Mutex::new(());
/// 读到的区块。 / Chunks read, `None` for a missing one.
pub(super) static COPIES: Mutex<BTreeMap<u64, Option<Chunk>>> = Mutex::new(BTreeMap::new());
pub(super) static JOBS: Mutex<BTreeMap<u64, Job>> = Mutex::new(BTreeMap::new());
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
/// 不许进出的区域。 / Regions that refuse crossings.
static SHUT: Mutex<Vec<u64>> = Mutex::new(Vec::new());
const SLOT: u64 = 7;

fn seen(what: Seen) {
    SEEN.lock().unwrap().push(what);
}

/// 插件看到的一块，全抄下来。 / Everything a plugin sees of a chunk.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chunk {
    pub at: (i32, i32),
    pub blocks: Vec<u64>,
    pub heights: Vec<i32>,
    pub block_entities: Vec<(abi::BlockPos, i32, bamboo_plugin::Tag)>,
    pub entities: u32,
}

impl Chunk {
    fn of(chunk: ChunkCopy<'_>) -> Self {
        let cells = |y| (0..256).map(move |i| (i & 15, y, i >> 4));
        let kinds = [
            abi::HEIGHT_WORLD_SURFACE,
            abi::HEIGHT_OCEAN_FLOOR,
            abi::HEIGHT_MOTION_BLOCKING,
            abi::HEIGHT_MOTION_BLOCKING_NO_LEAVES,
        ];
        let height = |kind| cells(0).map(move |(x, _, z)| chunk.height(kind, x, z).unwrap());
        assert_eq!(chunk.block(0, chunk.heights().end, 0), None);
        Self {
            at: chunk.position(),
            blocks: chunk
                .heights()
                .flat_map(cells)
                .map(|(x, y, z)| chunk.block(x, y, z).unwrap())
                .collect(),
            heights: kinds.into_iter().flat_map(height).collect(),
            block_entities: chunk
                .block_entities()
                .map(|(pos, kind, data)| (pos, kind, data.unwrap()))
                .collect(),
            entities: chunk.entity_count(),
        }
    }

    pub fn block(&self, x: i32, y: i32, z: i32) -> u64 {
        self.blocks[((y + 64) * 256 + (z & 15) * 16 + (x & 15)) as usize]
    }
}

struct Script(Api);

impl Plugin for Script {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("job", 0, 0)?;
        reg.event(abi::REGION_CROSS, abi::NORMAL, false, 0)?;
        reg.listen_in(abi::BLOCK_BREAK, abi::NORMAL, false, 1)?;
        reg.listen_in(abi::BLOCK_FERTILIZE, abi::NORMAL, false, 3)?;
        reg.listen_in(abi::CHUNK_DELIVERED, abi::MONITOR, false, 2)?;
        reg.listen_in(abi::CHUNK_RECLAIMED, abi::MONITOR, false, 2)?;
        reg.on_islands_merged(SLOT, 0)?;
        // 没有坐标的、不认识的都登记不了。 / Kinds without a position or unknown are refused.
        for kind in [abi::PLAYER_CHAT, abi::WEATHER_CHANGE, 60_000] {
            assert_eq!(reg.listen_in(kind, 0, false, 0), Err(Status::INVALID));
        }
        assert_eq!(reg.on_islands_merged(SLOT, 0), Err(Status::INVALID));
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::RegionCross(e) => {
                let x = |at: abi::Location| at.x.floor() as i32;
                let asked = e.can_cancel != 0;
                let (from, to) = (x(e.from), x(e.to));
                assert!(self.0.player(e.player).is_ok());
                let entered = e.entered != 0;
                seen(Seen::Cross(
                    e.player, e.user, entered, e.cause, asked, from, to,
                ));
                if SHUT.lock().unwrap().contains(&e.user) {
                    event.set_cancelled(true);
                }
            }
            EventData::Break(_, pos, _) => seen(Seen::Broken(event.player, pos.x)),
            _ => {}
        }
        Ok(())
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::ChunkDelivered(e) => seen(Seen::Chunk(true, e.x, e.z)),
            EventData::ChunkReclaimed(e) => seen(Seen::Chunk(false, e.x, e.z)),
            _ => {}
        }
        Ok(())
    }
    fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let number = |at: usize| words[at].parse::<i64>().unwrap();
        let id = number(0) as u64;
        match words[1] {
            "here" => self.on_task(player, id),
            "global" => self.0.run_global(1, id),
            "at" => self.0.run_at(0, number(2) as i32, number(3) as i32, 1, id),
            _ => self.0.run_exclusive(1, id),
        }
    }
    fn on_task(&self, handle: u64, id: u64) -> Result<(), Status> {
        let job = JOBS.lock().unwrap().remove(&id);
        match job {
            Some(job) => job(self.0, handle),
            None => seen(Seen::Task(id)),
        }
        Ok(())
    }
    fn on_retired(&self, id: u64) -> Result<(), Status> {
        seen(Seen::Retired(id, self.0.retire_reason()?));
        Ok(())
    }
    fn on_chunk(&self, chunk: Option<ChunkCopy<'_>>, id: u64) -> Result<(), Status> {
        let thread = std::thread::current();
        assert!(thread.name().unwrap().starts_with("bamboo-plugin-chunk"));
        assert_eq!(self.0.game_tick(), Err(Status::NO_CONTEXT));
        let chunk = chunk.map(Chunk::of);
        assert!(COPIES.lock().unwrap().insert(id, chunk).is_none());
        Ok(())
    }
    fn on_islands_merged(
        &self,
        _: u64,
        kept: &str,
        dropped: &str,
        _: u64,
    ) -> Result<String, Status> {
        seen(Seen::Merged(kept.into(), dropped.into()));
        Ok(format!("{kept}+{dropped}"))
    }
}
bamboo_plugin::export_plugin!(Script, static_when = test);

/// 这段代码在哪儿跑。 / Where a piece of code runs.
#[derive(Clone, Copy)]
pub(super) enum At {
    Here,
    Global,
    Chunk(i32, i32),
    Everywhere,
}

pub(super) struct Stage {
    pub h: Harness,
    pub alice: Client,
    next: u64,
    _turn: MutexGuard<'static, ()>,
}

pub(super) fn turn() -> MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
    SHUT.lock().unwrap_or_else(PoisonError::into_inner).clear();
    COPIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    turn
}

fn with_script(h: &mut Harness) {
    install(h, "script", bamboo_plugin_v1);
}

type Entry = extern "C" fn() -> *const abi::PluginDescriptor;

fn install(h: &mut Harness, id: &str, entry: Entry) {
    install_all(h, &[(id, entry)]);
}

/// 脚本插件和 `other` 一起装。 / Install the script plugin together with `other`.
pub(super) fn with_script_and(h: &mut Harness, id: &str, other: Entry) {
    install_all(h, &[("script", bamboo_plugin_v1), (id, other)]);
}

fn install_all(h: &mut Harness, plugins: &[(&str, Entry)]) {
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
        h.world.master.global.packs.commands = None;
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    // 静态描述符存活至进程结束。 / Static descriptors live for the process.
    for (id, entry) in plugins {
        unsafe {
            loader
                .register(id, std::path::Path::new("."), entry())
                .unwrap()
        }
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
}

fn area(x: i32, z: i32, wide: i32) -> abi::Area {
    abi::Area {
        dimension: 0,
        min: abi::BlockPos { x, y: -64, z },
        max: abi::BlockPos {
            x: x + wide,
            y: 320,
            z: z + wide,
        },
    }
}

impl Stage {
    pub fn new(threads: usize) -> Self {
        Self::on(Harness::new_islands(2, threads), turn())
    }

    pub fn on(mut h: Harness, turn: MutexGuard<'static, ()>) -> Self {
        with_script(&mut h);
        let alice = h.join_and_settle("Alice");
        let player = h.player_region(&alice).players.get_mut(&alice.id);
        let player = player.unwrap();
        player.game_mode = GameMode::Creative;
        player.is_op = true;
        player.permission_level = 4;
        Self {
            h,
            alice,
            next: 1000,
            _turn: turn,
        }
    }

    pub fn ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.h.tick();
        }
    }

    /// 在那儿跑一段，拿回结果。 / Run something there and bring the answer back.
    pub fn ask<T: Send + 'static>(
        &mut self,
        at: At,
        job: impl FnOnce(Api, u64) -> T + Send + 'static,
    ) -> T {
        self.next += 1;
        let (send, receive) = mpsc::channel();
        let job: Job = Box::new(move |api, handle| drop(send.send(job(api, handle))));
        JOBS.lock().unwrap().insert(self.next, job);
        let place = match at {
            At::Here => "here".to_owned(),
            At::Global => "global".to_owned(),
            At::Chunk(x, z) => format!("at {x} {z}"),
            At::Everywhere => "everywhere".to_owned(),
        };
        let line = format!("job {} {place}", self.next);
        self.h
            .request(&self.alice, PlayRequest::unsigned_command(&line));
        for _ in 0..20 {
            self.h.tick();
            if let Ok(answer) = receive.try_recv() {
                return answer;
            }
        }
        panic!("插件那段没跑")
    }

    pub fn until(&mut self, what: &str, mut ready: impl FnMut(&mut Harness) -> bool) {
        for _ in 0..3000 {
            if ready(&mut self.h) {
                return;
            }
            self.h.tick();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("等不到：{what}")
    }

    pub fn until_seen(&mut self, what: Seen) {
        self.until(&format!("{what:?}"), |_| {
            SEEN.lock().unwrap().contains(&what)
        });
    }

    pub fn take(&self) -> Vec<Seen> {
        std::mem::take(&mut SEEN.lock().unwrap())
    }

    /// 只看进出，只看这个人。 / Only this player's crossings: region, in, cause, asked.
    fn crossings(&self, client: PlayerId) -> Vec<(u64, bool, u32, bool)> {
        let who = crate::plugin::handle(client);
        self.take()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Cross(player, user, entered, cause, asked, ..) if player == who => {
                    Some((user, entered, cause, asked))
                }
                _ => None,
            })
            .collect()
    }

    fn watch(&mut self, area: abi::Area, flags: u32, user: u64) -> u64 {
        let made = self.ask(At::Global, move |api, _| {
            api.watch_region(area, flags, user)
        });
        // 交上去的下一刻生效。 / Effective the tick after it is handed over.
        self.ticks(3);
        made.unwrap()
    }

    fn walk(&mut self, x: f64) {
        let at = self.h.player(&self.alice).position();
        self.h
            .move_to_position(&self.alice, Vec3::new(x, at.y, at.z));
        self.h.tick();
    }

    fn confirm(&self, client: &Client) {
        let player = self.h.player(client);
        if let Some(at) = player.teleport.awaiting_position {
            self.h.request(
                client,
                PlayRequest::AcceptTeleportation {
                    id: player.teleport.latest_id,
                    x: at.x,
                    y: at.y,
                    z: at.z,
                    yaw: player.yaw,
                    pitch: player.pitch,
                },
            );
        }
    }

    fn x(&self) -> f64 {
        self.h.player(&self.alice).position().x
    }

    /// 走到区域西边一格外站好。 / Stand one cell west of the regions used below.
    fn stand(&mut self) -> i32 {
        self.ticks(2);
        self.take();
        self.x().floor() as i32
    }

    /// 让人站到远处的一座岛上。 / Put a player on an island far away.
    pub fn far(&mut self, name: &str, x: f64) -> Client {
        let bob = self.h.join_and_settle(name);
        self.h.move_to(&bob, x, 8.5);
        self.h.receive_all_chunks(&bob);
        self.h
            .ensure_loaded(&[ChunkPos::new(x.floor() as i32 >> 4, 0)]);
        self.confirm(&bob);
        self.ticks(3);
        bob
    }

    /// 用区块票把两座岛之间填满，它们就并成一座。
    /// Fill the gap between two islands with a chunk ticket so they become one.
    fn bridge(&mut self) {
        let ticket = self.ask(At::Global, |api, _| {
            api.acquire_chunk_ticket_at(0, 13, 0, 13, abi::TICKET_LOAD, false)
        });
        ticket.unwrap();
    }

    fn until_joined(&mut self, other: PlayerId, joined: bool) {
        let me = self.alice.id;
        self.until(if joined { "合成一座" } else { "拆开" }, |h| {
            let islands = &h.world.islands;
            let [a, b] = [other, me].map(|id| islands.island_of_player(id));
            a.is_some() && b.is_some() && (a == b) == joined
        });
    }

    fn island(&self, client: &Client) -> mc_bamboo_world::director::RegionId {
        self.h.world.islands.island_of_player(client.id).unwrap()
    }
}

#[test]
fn dimensions_rules_and_spawn_read_and_write() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        for at in [At::Here, At::Global, At::Chunk(0, 0), At::Everywhere] {
            let dims = s.ask(at, |api, _| {
                let all = api.dimensions().unwrap();
                let keys: Vec<_> = all.iter().map(|&d| api.dimension_key(d).unwrap()).collect();
                let back: Vec<_> = keys
                    .iter()
                    .map(|k| api.find_dimension(k).unwrap())
                    .collect();
                (all, keys, back)
            });
            assert_eq!(dims.0, dims.2);
            assert_eq!(dims.1[0], "minecraft:overworld");
            assert_eq!(dims.1.len(), 3);
        }
        let (over, nether, missing) = s.ask(At::Here, |api, _| {
            let nether = api.find_dimension("the_nether").unwrap();
            assert_eq!(api.dimension_key(99), Err(Status::NOT_FOUND));
            (
                api.dimension_info(0).unwrap(),
                api.dimension_info(nether).unwrap(),
                (
                    api.find_dimension("minecraft:moon"),
                    api.dimension_info(99).err(),
                ),
            )
        });
        assert_eq!(
            (over.min_y, over.height, over.sea_level),
            (-64, 384, -63),
            "超平坦的海平面"
        );
        assert_eq!((over.has_skylight, over.has_ceiling), (1, 0));
        assert_eq!((nether.has_ceiling, nether.coordinate_scale), (1, 8.0));
        assert_eq!(missing, (Err(Status::NOT_FOUND), Some(Status::NOT_FOUND)));

        let answers = s.ask(At::Here, |api, _| {
            let rule = "keep_inventory";
            [
                api.set_game_rule(0, rule, "true"),
                api.set_game_rule(0, rule, "perhaps"),
                api.set_game_rule(0, "no_such_rule", "1"),
                api.set_game_rule(9, rule, "true"),
                api.game_rule(0, "no_such_rule").map(drop),
            ]
        });
        let wrong = [Status::INVALID, Status::NOT_FOUND, Status::NOT_FOUND];
        assert_eq!(answers[0], Ok(()));
        assert_eq!(answers[1..4], wrong.map(Err));
        assert_eq!(answers[4], Err(Status::NOT_FOUND));
        s.ticks(2);
        for at in [At::Here, At::Global, At::Chunk(0, 0), At::Everywhere] {
            let read = s.ask(at, |api, _| api.game_rule(0, "minecraft:keep_inventory"));
            assert_eq!(read.as_deref(), Ok("true"));
        }

        let spawn = abi::SpawnPoint {
            at: abi::Location {
                dimension: 0,
                x: 40.7,
                y: 70.0,
                z: -8.2,
            },
            yaw: 90.0,
            pitch: 10.0,
        };
        let refused = s.ask(At::Global, move |api, _| {
            let mut far = spawn;
            far.at.x = 4e7;
            (api.set_world_spawn(spawn), api.set_world_spawn(far))
        });
        assert_eq!(refused, (Ok(()), Err(Status::INVALID)));
        s.ticks(2);
        let spawn = s.ask(At::Here, |api, _| api.world_spawn()).unwrap();
        assert_eq!((spawn.at.x, spawn.at.y, spawn.at.z), (40.0, 70.0, -9.0));
        assert_eq!((spawn.yaw, spawn.pitch), (90.0, 10.0));
        s.h.shut_down();
    }
}

#[test]
fn metrics_and_time_left_describe_the_running_server() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < 1100 {
            s.h.tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (metrics, left, reason) = s.ask(At::Chunk(0, 0), |api, _| {
            let left = api.island_time_left();
            (api.server_metrics().unwrap(), left, api.retire_reason())
        });
        assert_eq!((metrics.players, metrics.stale), (1, 0));
        assert!(metrics.islands >= 1 && metrics.uptime_ticks > 50);
        assert_eq!(metrics.target_tps, 20.0);
        assert!(metrics.tps > 0.0 && metrics.peak_mspt >= metrics.mean_mspt);
        assert!(metrics.mean_mspt > 0.0);
        assert!(left.unwrap() <= 50_000);
        assert_eq!(reason, Err(Status::NO_CONTEXT));
        assert_eq!(
            s.ask(At::Here, |api, _| api.world_directory()),
            Err(Status::UNAVAILABLE),
            "不存盘的世界没有目录"
        );
        s.h.shut_down();
    }
}

#[test]
fn chunk_waits_finish_on_the_owner_or_time_out() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        // 已经加载着的也走一样的路。 / Loaded chunks go the same way.
        let (send, landed) = mpsc::channel();
        for (id, x) in [(1, 0), (2, 60)] {
            let send = send.clone();
            let job: Job = Box::new(move |api, handle| {
                let corner = |dx: i32| abi::BlockPos {
                    x: (x + dx) * 16,
                    y: -60,
                    z: 0,
                };
                let owned =
                    api.read_block(0, corner(-1)).is_ok() && api.read_block(0, corner(1)).is_ok();
                let _ = send.send((id, handle, owned));
            });
            JOBS.lock().unwrap().insert(id, job);
        }
        let answers = s.ask(At::Global, |api, _| {
            [
                api.when_loaded(0, 0, 0, 1, 200, 1),
                api.when_loaded(0, 60, 0, 1, 2000, 2),
                api.when_loaded(0, 120, 0, 12, 1, 3),
                api.when_loaded(0, 0, 0, 33, 10, 4),
                api.when_loaded(0, 0, 0, 0, 0, 4),
                api.when_loaded(0, 0, 0, 0, 72_001, 4),
                api.when_loaded(9, 0, 0, 0, 10, 4),
            ]
        });
        let bad = [Status::INVALID; 3].map(Err);
        assert_eq!(answers[..3], [Ok(()); 3]);
        assert_eq!(answers[3..6], bad);
        assert_eq!(answers[6], Err(Status::NOT_FOUND));
        let mut done = Vec::new();
        s.until("两片都到齐", |_| {
            done.extend(landed.try_iter());
            done.len() == 2
        });
        done.sort_unstable();
        assert!(done.iter().all(|&(_, _, owned)| owned), "{done:?}");
        assert_eq!(s.take(), [Seen::Retired(3, abi::RETIRED_TIMEOUT)]);
        // 不要票的那些，票不给看，也不留着。 / Tickets not asked for are neither listed nor kept.
        assert_eq!(
            s.ask(At::Global, |api, _| api.chunk_tickets().unwrap().len()),
            0
        );
        s.ticks(5);
        assert!(s.h.world.plugin_tickets.owned.is_empty());

        let held = s.ask(At::Global, |api, _| {
            api.when_loaded_and_hold(0, 60, 40, 0, 2000, 5).unwrap()
        });
        s.until_seen(Seen::Task(5));
        s.ticks(5);
        assert_eq!(s.h.world.plugin_tickets.owned.len(), 1);
        let gone = s.ask(At::Global, move |api, _| {
            let mine = api.chunk_tickets().unwrap();
            assert_eq!((mine.len(), mine[0].ticket), (1, held));
            api.release_chunk_ticket(held).unwrap();
            api.chunk_tickets().unwrap().len()
        });
        assert_eq!(gone, 0);
        s.h.shut_down();
    }
}

#[test]
fn ticket_levels_place_what_they_say() {
    let mut s = Stage::new(0);
    let tickets = s.ask(At::Global, |api, _| {
        assert_eq!(
            api.acquire_chunk_ticket_at(0, 0, 0, 0, 3, false),
            Err(Status::INVALID)
        );
        [
            api.acquire_chunk_ticket_at(0, 100, 0, 2, abi::TICKET_LOAD, false),
            api.acquire_chunk_ticket_at(0, 200, 0, 1, abi::TICKET_BLOCKS, false),
            api.acquire_chunk_ticket_at(0, 300, 0, 1, abi::TICKET_ENTITIES, false),
        ]
        .map(Result::unwrap)
    });
    s.ticks(2);
    let level = |s: &Stage, x: i32| {
        let holds = &s.h.world.plugin_tickets.columns;
        let find = |key: &&super::Hold| key.1 == ChunkPos::new(x, 0);
        holds.keys().find(find).map(|key| key.3)
    };
    assert_eq!(level(&s, 100), Some(31), "半径 2 的边上正好整块");
    assert_eq!((level(&s, 201), level(&s, 202)), (Some(32), None));
    assert_eq!((level(&s, 299), level(&s, 300)), (Some(31), Some(31)));
    s.ask(At::Global, move |api, _| {
        for ticket in tickets {
            api.release_chunk_ticket(ticket).unwrap();
        }
    });
    s.ticks(2);
    assert!(s.h.world.plugin_tickets.columns.is_empty());
    s.h.shut_down();
}

#[test]
fn kept_tickets_and_the_world_directory_survive_restarts() {
    for threads in [0, 2] {
        let dir = WorldDir::new(&format!("regions-restart-{threads}"));
        let open = || Harness::new_islands_with_save(2, dir.root(), threads);
        let pos = ChunkPos::new(50, 7);

        let mut s = Stage::on(open(), turn());
        let place = s.ask(At::Global, |api, _| {
            api.acquire_chunk_ticket_at(0, 50, 7, 1, abi::TICKET_BLOCKS, true)
                .unwrap();
            api.acquire_chunk_ticket_at(0, 80, 7, 0, abi::TICKET_LOAD, false)
                .unwrap();
            let place = api.world_directory().unwrap();
            std::fs::write(place.join("claims"), "mine").unwrap();
            place
        });
        assert!(place.is_absolute());
        let inside = dir
            .root()
            .canonicalize()
            .unwrap()
            .join("data/bamboo_plugins");
        assert_eq!(place.canonicalize().unwrap().parent(), Some(&*inside));
        s.ticks(2);
        s.h.shut_down();
        drop(s);

        // 没装这个插件的一次：票留在档里，区块不加载。
        // A run without the plugin: the ticket stays on file and nothing is loaded for it.
        let mut h = open();
        install(&mut h, "other", other::bamboo_plugin_v1);
        for _ in 0..3 {
            h.tick();
        }
        assert!(h.world.plugin_tickets.owned.is_empty());
        h.shut_down();
        drop(h);

        let mut s = Stage::on(open(), turn());
        let (tickets, claims) = s.ask(At::Global, |api, _| {
            let claims = api.world_directory().unwrap().join("claims");
            (
                api.chunk_tickets().unwrap(),
                std::fs::read_to_string(claims).unwrap(),
            )
        });
        assert_eq!(claims, "mine");
        assert_eq!(tickets.len(), 1, "不留的那张不在了");
        let kept = tickets[0];
        assert_eq!((kept.x, kept.z, kept.radius), (50, 7, 1));
        assert_eq!((kept.level, kept.persist), (abi::TICKET_BLOCKS, 1));
        s.until("找回来的票把区块加载了", |h| {
            h.world.islands.island_of_chunk(pos).is_some()
        });
        s.ask(At::Global, move |api, _| {
            api.release_chunk_ticket(kept.ticket).unwrap()
        });
        s.ticks(2);
        s.h.shut_down();
        drop(s);

        let mut s = Stage::on(open(), turn());
        let left = s.ask(At::Global, |api, _| api.chunk_tickets().unwrap().len());
        assert_eq!(left, 0, "放掉的不再回来");
        s.h.shut_down();
    }
}

/// 插件中途出错被停用：它的票当场都放掉，写明要留的下次开服还给它。空服照样暂停，票撑不住。
/// A plugin fails and is disabled: its tickets are let go at once, and those marked to be kept are
/// handed back at the next start. An empty server still pauses whatever tickets there are.
#[test]
fn a_failed_plugin_gets_its_kept_tickets_back_and_none_stops_an_empty_server_pausing() {
    let dir = WorldDir::new("regions-failed");
    let open = || Harness::new_islands_with_save(2, dir.root(), 0);
    let mut s = Stage::on(open(), turn());
    s.ask(At::Global, |api, _| {
        for (x, keep) in [(50, true), (80, false)] {
            api.acquire_chunk_ticket_at(0, x, 7, 1, abi::TICKET_ENTITIES, keep)
                .unwrap();
        }
    });
    s.ticks(3);
    assert_eq!(s.h.world.plugin_tickets.owned.len(), 2);
    let fall: Job = Box::new(|_, _| panic!("on purpose"));
    JOBS.lock().unwrap().insert(9, fall);
    s.h.request(&s.alice, PlayRequest::unsigned_command("job 9 here"));
    s.ticks(3);
    assert!(s.h.world.plugin_tickets.owned.is_empty());
    assert!(s.h.world.plugin_tickets.columns.is_empty());
    s.h.shut_down();
    drop(s);

    let mut s = Stage::on(open(), turn());
    let tickets = s.ask(At::Global, |api, _| api.chunk_tickets().unwrap());
    assert_eq!(tickets.iter().map(|t| t.x).collect::<Vec<_>>(), [50]);
    assert_eq!(s.h.world.plugin_tickets.owned.len(), 1);
    s.h.world.master.global.properties.pause_when_empty_seconds = 1;
    s.h.leave(&s.alice);
    s.ticks(40);
    assert!(s.h.world.master.paused, "有票也照样暂停");
    s.h.shut_down();
}

mod other {
    use super::*;
    struct Other;
    impl Plugin for Other {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("other", 0, 0)?;
            Ok(Self)
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
    }
    bamboo_plugin::export_plugin!(Other, static_when = test);
}

#[test]
fn walking_in_and_out_is_told_once_and_can_be_refused() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let x = s.stand();
        s.watch(area(x + 1, -100, 200), abi::WATCH_ASK, 1);
        s.watch(area(x + 1, -100, 200), abi::WATCH_CROSSING, 2);
        s.watch(area(x + 1, -100, 200), abi::WATCH_LISTEN_ONLY, 3);
        assert_eq!(s.take(), []);

        s.walk(f64::from(x) + 1.5);
        let walk = abi::CROSS_WALK;
        let who = s.alice.id;
        assert_eq!(
            s.crossings(who),
            [(1, true, walk, true), (2, true, walk, false)]
        );
        s.walk(f64::from(x) + 1.8);
        s.ticks(3);
        assert_eq!(s.crossings(who), [], "在里面走动不报");
        s.walk(f64::from(x) + 0.5);
        assert_eq!(
            s.crossings(who),
            [(1, false, walk, true), (2, false, walk, false)]
        );

        // 不许进：人留在外面，只问的那片听说了，别的一声不响。
        // Refused: they stay outside, and only the region that was asked hears of it.
        SHUT.lock().unwrap().push(1);
        s.walk(f64::from(x) + 1.5);
        assert_eq!(s.x().floor() as i32, x);
        assert_eq!(s.crossings(who), [(1, true, walk, true)]);
        s.confirm(&s.alice);
        s.ticks(3);
        assert_eq!(s.crossings(who), []);
        // 不许出：在里面走动照常，关不死人（传送也问，重生不问）。
        SHUT.lock().unwrap().clear();
        s.walk(f64::from(x) + 1.5);
        SHUT.lock().unwrap().push(1);
        s.take();
        s.walk(f64::from(x) + 0.5);
        assert_eq!(s.x().floor() as i32, x + 1);
        assert_eq!(s.crossings(who), [(1, false, walk, true)]);
        s.confirm(&s.alice);
        s.h.tick();
        s.walk(f64::from(x) + 2.5);
        assert_eq!(s.x().floor() as i32, x + 2, "里面还能走");
        s.h.shut_down();
    }
}

/// 两片都问，后一片不许：前一片听说过的那次进收回去。
/// Two regions ask and the later one refuses: what the first heard is taken back.
#[test]
fn a_later_refusal_takes_back_what_was_told() {
    let mut s = Stage::new(0);
    let x = s.stand();
    s.watch(area(x + 1, -100, 200), abi::WATCH_ASK, 1);
    s.watch(area(x + 1, -100, 200), abi::WATCH_ASK, 2);
    SHUT.lock().unwrap().push(2);
    s.walk(f64::from(x) + 1.5);
    let walk = abi::CROSS_WALK;
    let who = s.alice.id;
    let heard = s.crossings(who);
    assert_eq!(
        heard,
        [
            (1, true, walk, true),
            (2, true, walk, true),
            (1, false, walk, false)
        ]
    );
    assert_eq!(s.x().floor() as i32, x);
    s.h.shut_down();
}

#[test]
fn regions_coming_and_going_under_a_player_are_told() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let x = s.stand();
        let who = s.alice.id;
        let here = area(x - 2, -100, 200);
        let first = s.watch(here, abi::WATCH_ASK, 1);
        let region = abi::CROSS_REGION;
        assert_eq!(s.crossings(who), [(1, true, region, false)]);
        let second = s.watch(here, abi::WATCH_CROSSING, 2);
        assert_eq!(s.crossings(who), [(2, true, region, false)]);
        for (handle, user) in [(first, 1), (second, 2)] {
            let answers = s.ask(At::Here, move |api, _| {
                [
                    api.unwatch_region(handle),
                    api.unwatch_region(handle),
                    api.unwatch_region(1),
                ]
            });
            assert_eq!(answers[..2], [Ok(()), Err(Status::NOT_FOUND)]);
            assert!(answers[2].is_err());
            s.ticks(3);
            assert_eq!(s.crossings(who), [(user, false, region, false)]);
        }
        // 一片都没有了，监听位也收回去。 / With none left the subscription bit goes away.
        let bits = s.h.player_region(&s.alice).extended_hooks;
        assert!(!bits.contains(abi::REGION_CROSS));
        let flags = s.ask(At::Here, move |api, _| {
            let both = abi::WATCH_ASK | abi::WATCH_LISTEN_ONLY;
            let mut flat = here;
            flat.max.x = flat.min.x;
            [
                api.watch_region(here, 0, 0),
                api.watch_region(here, both, 0),
                api.watch_region(here, 64, 0),
                api.watch_region(flat, 1, 0),
            ]
        });
        assert!(
            flags.iter().all(|f| *f == Err(Status::INVALID)),
            "{flags:?}"
        );
        s.h.shut_down();
    }
}

#[test]
fn teleports_respawns_joins_and_quits_are_told_once() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let x = s.stand();
        let who = s.alice.id;
        s.watch(area(x + 40, -100, 200), abi::WATCH_ASK, 1);
        let home = area(x - 3, -4, 24);
        s.watch(home, abi::WATCH_CROSSING, 2);
        s.take();

        let go = |s: &mut Stage, x: f64| {
            let line = format!("tp @s {x} ~ ~");
            s.h.request(&s.alice, PlayRequest::unsigned_command(&line));
            s.ticks(2);
            s.confirm(&s.alice);
            s.ticks(2);
        };
        let tp = abi::CROSS_TELEPORT;
        SHUT.lock().unwrap().push(1);
        go(&mut s, f64::from(x) + 50.5);
        assert_eq!(s.crossings(who), [(1, true, tp, true)]);
        assert_eq!(s.x().floor() as i32, x, "传不进去");
        SHUT.lock().unwrap().clear();
        go(&mut s, f64::from(x) + 50.5);
        assert_eq!(s.x().floor() as i32, x + 50);
        assert_eq!(
            s.crossings(who),
            [(1, true, tp, true), (2, false, tp, false)]
        );

        // 关着也重生得回来。 / A shut region cannot keep the dead.
        SHUT.lock().unwrap().push(1);
        s.h.request(&s.alice, PlayRequest::unsigned_command("kill @s"));
        s.ticks(2);
        s.h.request(
            &s.alice,
            PlayRequest::ClientCommand {
                action: ClientCommandKind::PerformRespawn,
            },
        );
        s.ticks(3);
        s.confirm(&s.alice);
        s.ticks(3);
        let back = abi::CROSS_RESPAWN;
        assert_eq!(
            s.crossings(who),
            [(1, false, back, false), (2, true, back, false)]
        );

        let bob = s.h.join_and_settle("Bob");
        assert_eq!(s.crossings(bob.id), [(2, true, abi::CROSS_JOIN, false)]);
        s.h.leave(&bob);
        s.ticks(3);
        assert_eq!(s.crossings(bob.id), [(2, false, abi::CROSS_QUIT, false)]);
        s.h.shut_down();
        assert_eq!(s.crossings(who), [(2, false, abi::CROSS_QUIT, false)]);
    }
}

#[test]
fn changing_dimension_is_told_once() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let x = s.stand();
        let who = s.alice.id;
        s.watch(area(x - 3, -100, 200), abi::WATCH_ASK, 1);
        let mut below = area(-1000, -1000, 2000);
        below.dimension = 1;
        below.min.y = 0;
        below.max.y = 256;
        s.watch(below, abi::WATCH_ASK, 2);
        s.take();
        SHUT.lock().unwrap().extend([1, 2]);
        s.h.request(
            &s.alice,
            PlayRequest::unsigned_command("execute in minecraft:the_nether run tp @s 8 100 8"),
        );
        s.until("到下界", |h| {
            let islands = &h.world.islands;
            let island = islands.island_of_player(who).and_then(|id| islands.get(id));
            island.is_some_and(|island| island.region.players[&who].dim == DimId::Nether)
        });
        s.ticks(3);
        let change = abi::CROSS_DIMENSION;
        assert_eq!(
            s.crossings(who),
            [(1, false, change, false), (2, true, change, false)]
        );
        s.h.shut_down();
    }
}

/// 从高处贴着不让进的区域往下掉、一直按着前进：每次都被拉回半空，不能算成飞行踢掉。骑着也一样。
/// Falling along a closed region while holding forward: every refusal puts them back in mid-air,
/// which must not count as flying. The same goes for a mount.
#[test]
fn being_refused_in_mid_air_is_not_flying() {
    for riding in [false, true] {
        let mut s = Stage::new(0);
        let x = f64::from(s.stand());
        let who = s.alice.id;
        s.watch(area(x as i32 + 1, -100, 200), abi::WATCH_ASK, 1);
        SHUT.lock().unwrap().push(1);
        let at = Vec3::new(x + 0.95, s.h.player(&s.alice).position().y + 30.0, 8.5);
        s.h.move_to_position(&s.alice, at);
        let region = s.h.player_region(&s.alice);
        region.players.get_mut(&who).unwrap().game_mode = GameMode::Survival;
        if riding {
            let mut boat = Entity::boat(entity_type::OAK_BOAT, Vec3::default());
            boat.position = at;
            let boat = region.entities.spawn(boat);
            crate::riding::mount(region, who, boat);
        }
        s.confirm(&s.alice);
        s.h.tick();
        for _ in 0..200 {
            if riding {
                let id = s.h.player(&s.alice).riding.vehicle.unwrap();
                let boat = s.h.player_region(&s.alice).entities.public_at(id);
                let here = boat.unwrap().position;
                // 被拉回以后客户端先报一次原处，再往前。 / Pulled back, the client reports that place, then moves.
                for position in [here, here.add(Vec3::new(0.3, -0.05, 0.0))] {
                    s.h.request(
                        &s.alice,
                        PlayRequest::MoveVehicle {
                            position,
                            yaw: -90.0,
                            pitch: 0.0,
                            on_ground: false,
                        },
                    );
                }
            } else {
                let here = s.h.player(&s.alice).position();
                s.h.request(
                    &s.alice,
                    PlayRequest::MovePlayer {
                        position: Some(here.add(Vec3::new(0.1, -0.08, 0.0))),
                        rotation: None,
                        on_ground: false,
                        horizontal_collision: false,
                    },
                );
                s.h.client_tick_end(&s.alice);
            }
            s.h.tick();
            s.confirm(&s.alice);
            assert!(!s.alice.is_closed(), "riding: {riding}");
        }
        assert!(s.crossings(who).len() > 100, "一直在被拒");
        assert!(s.x() < x + 1.0);
        s.h.shut_down();
    }
}

#[test]
fn being_carried_is_told_once_and_can_be_refused() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let x = s.stand();
        let who = s.alice.id;
        let mut boat = Entity::boat(entity_type::OAK_BOAT, Vec3::default());
        let at = s.h.player(&s.alice).position();
        boat.position = at;
        boat.on_ground = true;
        let region = s.h.player_region(&s.alice);
        let boat = region.entities.spawn(boat);
        crate::riding::mount(region, who, boat);
        s.confirm(&s.alice);
        s.ticks(2);
        s.watch(area(x + 2, -100, 200), abi::WATCH_ASK, 1);
        s.take();
        let drive = |s: &mut Stage, x: f64| {
            s.h.request(
                &s.alice,
                PlayRequest::MoveVehicle {
                    position: Vec3::new(x, at.y, at.z),
                    yaw: -90.0,
                    pitch: 0.0,
                    on_ground: true,
                },
            );
            s.h.tick();
        };
        let x = f64::from(x);
        for step in 1..=5 {
            drive(&mut s, x + 0.5 * f64::from(step) + 0.2);
        }
        s.ticks(2);
        assert_eq!(s.crossings(who), [(1, true, abi::CROSS_RIDE, true)]);
        assert!(s.x() >= x + 2.0);
        SHUT.lock().unwrap().push(1);
        for step in 1..=3 {
            drive(&mut s, x + 2.7 - 0.5 * f64::from(step));
        }
        s.ticks(2);
        assert!(s.x() >= x + 2.0, "带不出去");
        let asked = s.crossings(who);
        assert!(!asked.is_empty());
        let out = (1, false, abi::CROSS_RIDE, true);
        assert!(asked.iter().all(|crossing| *crossing == out), "{asked:?}");
        s.h.shut_down();
    }
}

#[test]
fn bounded_listeners_hear_only_their_regions() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        let x = s.stand();

        let bit = |s: &mut Stage, near: bool| {
            let client = if near { &s.alice } else { &bob };
            s.h.player_region(client).hook_mask & (1 << abi::BLOCK_BREAK) != 0
        };
        assert!(!bit(&mut s, true) && !bit(&mut s, false), "没圈地就没人听");
        let z = s.h.player(&s.alice).position().z.floor() as i32;
        s.watch(area(x + 1, z, 2), abi::WATCH_LISTEN_ONLY, 1);
        assert!(bit(&mut s, true), "碰得到区域的岛听");
        assert!(!bit(&mut s, false), "别的岛不听");
        let dig = |s: &mut Stage, x: i32| {
            let y = s.h.player(&s.alice).position().y.floor() as i32 - 1;
            s.h.request(
                &s.alice,
                PlayRequest::PlayerAction {
                    action: mc_bamboo_protocol::packet::play::PlayerActionKind::StartDestroyBlock,
                    pos: BlockPos::new(x, y, z),
                    face: mc_bamboo_core::Direction::Up,
                    sequence: 1,
                },
            );
            s.ticks(2);
            s.take()
        };
        let who = s.alice.id;
        assert_eq!(dig(&mut s, x - 1), []);
        let me = crate::plugin::handle(who);
        assert_eq!(dig(&mut s, x + 1), [Seen::Broken(me, x + 1)]);

        // 区块来去也按区域筛，岛刚生出来那一刻的也不漏。
        // Chunk arrivals are filtered as well, including those that found an island.
        s.watch(area(1600, 0, 16), abi::WATCH_LISTEN_ONLY, 2);
        let ticket = s.ask(At::Global, |api, _| {
            api.acquire_chunk_ticket_at(0, 100, 0, 1, abi::TICKET_LOAD, false)
        });
        s.until_seen(Seen::Chunk(true, 100, 0));
        s.ticks(5);
        let chunks: Vec<_> = s.take();
        assert_eq!(chunks, [Seen::Chunk(true, 100, 0)]);
        s.ask(At::Global, move |api, _| {
            api.release_chunk_ticket(ticket.unwrap())
        })
        .unwrap();
        s.until_seen(Seen::Chunk(false, 100, 0));
        s.h.shut_down();
    }
}

#[test]
fn players_are_brought_together_while_others_run() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        let who = s.alice.id;
        assert_ne!(s.island(&s.alice), s.island(&bob));
        let uuid = |client: &Client| {
            let (high, low) = client.uuid.as_u64_pair();
            abi::Uuid { high, low }
        };
        let (a, b) = (uuid(&s.alice), uuid(&bob));
        let handles = [who, bob.id].map(crate::plugin::handle);
        let (send, met) = mpsc::channel();
        let job: Job = Box::new(move |api, handle| {
            let both = handles.map(|player| {
                api.set_food(
                    player,
                    abi::Food {
                        level: 9,
                        saturation: 0.0,
                    },
                )
            });
            let _ = send.send((handle, both));
        });
        JOBS.lock().unwrap().insert(1, job);
        let nobody = abi::Uuid { high: 5, low: 5 };
        let answers = s.ask(At::Here, move |api, _| {
            [
                api.run_together(&[a, b, a], 2, 1),
                api.run_together(&[a, nobody], 1, 2),
                api.run_together(&[], 1, 3),
                api.run_together(&[a; 9], 1, 3),
            ]
        });
        assert_eq!(answers[..2], [Ok(()); 2]);
        assert_eq!(answers[2..], [Status::INVALID; 2].map(Err));
        s.ticks(10);
        assert_eq!(met.try_recv(), Ok((0, [Ok(()); 2])));
        assert!(met.try_recv().is_err(), "只来一次");
        assert_eq!(s.h.player(&bob).health.food.food_level, 9);
        assert_eq!(s.take(), [Seen::Retired(2, abi::RETIRED_OFFLINE)]);

        // 一个在主世界、一个在下界，也合得到一起。 / Players in different dimensions meet too.
        let region = s.h.player_region(&bob);
        region.players.get_mut(&bob.id).unwrap().is_op = true;
        region.players.get_mut(&bob.id).unwrap().permission_level = 4;
        s.h.request(
            &bob,
            PlayRequest::unsigned_command("execute in minecraft:the_nether run tp @s 8 100 8"),
        );
        s.until("到下界", |h| {
            let island = h.world.islands.island_of_player(bob.id);
            island.is_some_and(|id| crate::island::dim_of(id) == DimId::Nether)
        });
        let (send, met) = mpsc::channel();
        let job: Job = Box::new(move |api, _| {
            let both = handles.map(|player| api.player(player).map(|info| info.dimension));
            let _ = send.send(both);
        });
        JOBS.lock().unwrap().insert(4, job);
        s.ask(At::Here, move |api, _| api.run_together(&[a, b], 1, 4))
            .unwrap();
        s.ticks(10);
        assert_eq!(met.try_recv(), Ok([Ok(0), Ok(1)]));
        s.h.shut_down();
    }
}

#[test]
fn merging_islands_combines_both_values() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        s.ask(At::Chunk(0, 0), |api, _| api.set_island_value(SLOT, "here"))
            .unwrap();
        s.ask(At::Chunk(25, 0), |api, _| {
            api.set_island_value(SLOT, "there")
        })
        .unwrap();
        s.take();
        s.bridge();
        s.until_joined(bob.id, true);
        s.until("值并好了", |_| {
            SEEN.lock()
                .unwrap()
                .iter()
                .any(|seen| matches!(seen, Seen::Merged(..)))
        });
        let value = s
            .ask(At::Chunk(0, 0), |api, _| api.island_value(SLOT))
            .unwrap();
        assert!(["here+there", "there+here"].contains(&&*value), "{value}");
        s.h.shut_down();
    }
}

/// 别的岛上的红石缓存照样命中：圈地前后，同一个侦测器时钟每 120 刻重放的次数一样。
/// The redstone cache of other islands is unaffected: an observer clock replays as often in
/// 120 ticks after a region is made elsewhere as before.
#[test]
fn a_region_elsewhere_leaves_the_redstone_cache_alone() {
    use mc_bamboo_blocks::{BlockState, cache::RedstoneCache, state::FACING};
    use mc_bamboo_core::Direction;
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        let region = s.h.player_region(&bob);
        let mut config = *region.redstone_cache.config();
        (config.enabled, config.min_work, config.observer_min_work) = (true, 0, 0);
        region.redstone_cache = RedstoneCache::new(config);
        let west = BlockPos::new(404, 100, 8);
        for (pos, facing) in [
            (west, Direction::East),
            (west.relative(Direction::East), Direction::West),
        ] {
            let observer = BlockState(mc_bamboo_data::blocks::OBSERVER).with(FACING, facing);
            region.chunks.set_block(pos, observer.0);
        }
        let observer = mc_bamboo_data::block_id_of_state(mc_bamboo_data::blocks::OBSERVER);
        let normal = mc_bamboo_blocks::TickPriority::Normal;
        region
            .block_ticks
            .schedule(west, observer.unwrap(), 2, normal);
        let count = |s: &mut Stage| {
            let before = s.h.player_region(&bob).redstone_cache.stats().replays;
            s.ticks(120);
            s.h.player_region(&bob).redstone_cache.stats().replays - before
        };
        count(&mut s);
        let before = count(&mut s);
        assert!(before > 0, "时钟在走，缓存在命中");
        let x = s.x().floor() as i32;
        s.watch(area(x, -8, 16), abi::WATCH_LISTEN_ONLY, 1);
        let caches = |s: &mut Stage, client: &Client| {
            let hooks = &s.h.player_region(client).entities.hooks;
            hooks.allows_redstone_cache()
        };
        assert!(caches(&mut s, &bob));
        let near = &s.h.player_region(&s.alice).entities.hooks;
        assert!(!near.allows_redstone_cache());
        assert_eq!(count(&mut s), before);
        s.h.shut_down();
    }
}

/// 岛合了又拆，区域里的人还是进一次出一次。
/// Islands merge and split while each player is told of one entry and one exit.
#[test]
fn crossings_survive_islands_merging_and_splitting() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        let who = s.alice.id;
        s.stand();
        s.watch(area(-1000, -1000, 1380), abi::WATCH_CROSSING, 1);
        s.watch(area(380, -1000, 1380), abi::WATCH_CROSSING, 2);
        let region = abi::CROSS_REGION;
        let first = s.take();
        assert_eq!(first.len(), 2, "{first:?}");
        for _ in 0..2 {
            s.h.move_to(&bob, 20.5, 8.5);
            s.until("合成一座", |h| {
                let islands = &h.world.islands;
                islands.island_of_player(bob.id) == islands.island_of_player(who)
            });
            s.ticks(5);
            let there = s.crossings(bob.id);
            assert_eq!(
                there.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(),
                [(2, false), (1, true)]
            );
            assert!(there.iter().all(|c| c.2 != region));
            s.h.move_to(&bob, 408.5, 8.5);
            s.h.receive_all_chunks(&bob);
            s.until("拆成两座", |h| {
                let islands = &h.world.islands;
                islands.island_of_player(bob.id) != islands.island_of_player(who)
            });
            s.ticks(5);
            let seen = s.take();
            let mine = crate::plugin::handle(who);
            assert!(
                !seen
                    .iter()
                    .any(|c| matches!(c, Seen::Cross(p, ..) if *p == mine))
            );
            assert_eq!(seen.len(), 2, "{seen:?}");
        }
        // 人不动，两座岛自己合了又拆，一声不响。 / Players stand still while islands join and part.
        for _ in 0..2 {
            let (a, b) = (s.island(&s.alice), s.island(&bob));
            let world = &mut s.h.world;
            let partition = world.master.host.partition_mut().expect("多岛");
            assert!(partition.force_merge(a, b));
            world.master.host.take_partition_ops();
            world.settle_islands();
            assert_eq!(s.island(&s.alice), s.island(&bob));
            s.ticks(2);
            let whole = s.island(&bob);
            let world = &mut s.h.world;
            let partition = world.master.host.partition_mut().expect("多岛");
            partition.force_split(whole);
            world.master.host.take_partition_ops();
            world.settle_islands();
            s.until_joined(bob.id, false);
            s.ticks(2);
        }
        assert_eq!(s.take(), []);
        s.h.shut_down();
    }
}

#[test]
fn shutdown_settles_every_promise_and_a_dead_plugin_leaves_nothing() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);

        let (high, low) = s.alice.uuid.as_u64_pair();
        let alice = crate::plugin::handle(s.alice.id);
        s.ask(At::Global, move |api, _| {
            api.when_loaded(0, 900, 0, 5, 72_000, 1).unwrap();
            api.run_together(&[abi::Uuid { high, low }], 500, 2)
                .unwrap();
        });
        s.ask(At::Here, move |api, _| {
            // 回执在收到关服的那一刻到点。 / Its receipt is due in the very tick that shuts down.
            let there = abi::Location {
                x: 20_000.5,
                y: 100.,
                z: 8.5,
                ..Default::default()
            };
            let who = abi::DataTarget::player(alice);
            api.teleport(who, there, 0., 0., 0, 3).unwrap();
        });
        s.take();
        s.h.shut_down();
        let mut told = s.take();
        told.sort_by_key(|seen| format!("{seen:?}"));
        let stop = abi::RETIRED_STOPPING;
        let promised: Vec<_> = told
            .into_iter()
            .filter(|seen| matches!(seen, Seen::Retired(..) | Seen::Task(_)))
            .collect();
        assert_eq!(promised, [1, 2, 3].map(|user| Seen::Retired(user, stop)));
        drop(s);

        // 出错被停用的插件：区域、等着的事、票都收走，不再叫它。
        // A plugin disabled by a failure: its regions, waits and tickets go, and it is not called.
        let mut s = Stage::new(threads);
        let x = s.stand();
        s.watch(area(x + 1, -100, 200), abi::WATCH_ASK, 1);
        SHUT.lock().unwrap().push(1);
        s.ask(At::Global, |api, _| {
            api.when_loaded(0, 900, 0, 0, 72_000, 1).unwrap();
        });
        s.take();
        let fall: Job = Box::new(|_, _| panic!("on purpose"));
        JOBS.lock().unwrap().insert(9, fall);
        s.h.request(&s.alice, PlayRequest::unsigned_command("job 9 here"));
        s.h.tick();
        assert!(s.h.world.plugins.as_ref().unwrap().hooks.plugins()[0].disabled());
        s.ticks(3);
        s.walk(f64::from(x) + 1.5);
        assert_eq!(s.x().floor() as i32, x + 1, "没人拦了");
        s.ticks(200);
        assert_eq!(s.take(), []);
        assert!(s.h.world.plugin_tickets.owned.is_empty());
        assert!(
            !s.h.player_region(&s.alice)
                .extended_hooks
                .contains(abi::REGION_CROSS)
        );
        s.h.shut_down();
    }
}

/// 一名玩家来回跨格要花多少，200 名玩家一起跨格的一刻要花多少；圈了 0 片、1 片、5,000 片各量一遍。
/// `cargo test --release -p mc-bamboo-game --lib region_costs -- --ignored --nocapture`
///
/// What a player's cell change costs, and a tick in which 200 players each change cells, with 0, 1
/// and 5,000 regions.
#[test]
#[ignore = "measurement"]
fn region_costs() {
    use std::time::Instant;
    let mut h = Harness::new_one_island(2);
    let guard = turn();
    let clients: Vec<_> = (0..200).map(|n| h.join(&format!("P{n}"))).collect();
    for client in &clients {
        h.confirm_teleport(client);
        h.load_player(client);
    }
    for _ in 0..60 {
        h.tick();
        for client in &clients {
            client.discard_frames();
            h.acknowledge_batch(client, 64.0);
        }
    }
    let mut s = Stage {
        alice: h.join_and_settle("Alice"),
        h,
        next: 1000,
        _turn: guard,
    };
    let at = s.h.player(&s.alice).position();
    let walk = |s: &mut Stage| {
        let mut ticks = Vec::new();
        for n in 0..600 {
            let x = 8.5 + f64::from(n % 2);
            for client in &clients {
                s.h.move_to(client, x, 8.5);
            }
            let begun = Instant::now();
            s.h.tick();
            ticks.push(begun.elapsed().as_nanos() as f64 / 1000.0);
            clients.iter().for_each(Client::discard_frames);
        }
        ticks
    };
    let median = |mut runs: Vec<f64>| {
        runs.sort_by(f64::total_cmp);
        runs[runs.len() / 2]
    };
    println!(
        "no plugin: tick with 200 walkers {:.0} us",
        median(walk(&mut s))
    );
    with_script(&mut s.h);
    for regions in [0_i64, 1, 5000] {
        let more = if regions == 5000 { 4999 } else { regions };
        s.ask(At::Global, move |api, _| {
            for n in 0..more {
                // 一片挨一片的 16 格见方，围着出生点。 / Adjacent 16-block squares around spawn.
                let (x, z) = ((n % 71 - 35) * 16, (n / 71 - 35) * 16);
                let flags = if n % 2 == 0 {
                    abi::WATCH_ASK
                } else {
                    abi::WATCH_CROSSING
                };
                api.watch_region(area(x as i32, z as i32, 16), flags, 0)
                    .unwrap();
            }
        });
        s.ticks(5);
        let steps = 200_000_u32;
        // 同一片里跨格，和一步跨到另一片。 / Cell changes inside one region, and into the next.
        let (mut inside, mut across) = (Vec::new(), Vec::new());
        for _ in 0..7 {
            for (runs, stride) in [(&mut inside, 1.0), (&mut across, 16.0)] {
                let region = s.h.player_region(&s.alice);
                let on = region.extended_hooks.contains(abi::REGION_CROSS);
                let player = region.players.get_mut(&s.alice.id).unwrap();
                let base = Vec3::new(8.5, at.y, 8.5);
                let begun = Instant::now();
                for n in 0..steps {
                    let to = base.add(Vec3::new(stride * f64::from(n % 2), 0.0, 0.0));
                    if std::hint::black_box(on) {
                        let refused = crate::plugin::regions::refuses_region(
                            &region.plugins,
                            1,
                            player,
                            to,
                            abi::CROSS_WALK,
                        );
                        std::hint::black_box(refused);
                    }
                }
                runs.push(begun.elapsed().as_nanos() as f64 / f64::from(steps));
                SEEN.lock().unwrap().clear();
            }
        }
        let ticks = walk(&mut s);
        let region = s.h.player_region(&s.alice);
        let begun = Instant::now();
        for _ in 0..1000 {
            crate::plugin::regions::settle_regions(region);
        }
        let settle = begun.elapsed().as_nanos() as f64 / 1000.0 / 201.0;
        println!(
            "{regions} regions: cell change {:.1} ns inside, {:.1} ns into another region; \
             settling {settle:.1} ns per player; tick with 200 walkers {:.0} us",
            median(inside),
            median(across),
            median(ticks)
        );
    }
    let session = s.h.world.plugins.clone().unwrap();
    let begun = Instant::now();
    for _ in 0..100_000 {
        let board = &*session.regions.board;
        std::hint::black_box(mc_bamboo_plugin::RegionsAnywhere::server_metrics(board)).unwrap();
    }
    println!(
        "server_metrics {:.1} ns",
        begun.elapsed().as_nanos() as f64 / 1e5
    );
}

#[path = "region_walk_tests.rs"]
mod walk_tests;
