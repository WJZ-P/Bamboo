//! 用假的 [`PlayerSink`](crate::PlayerSink) 直接驱动 [`World::tick`]，不开 socket。

use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering},
};

use mc_bamboo_blocks::LevelRandom;
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, packets::play::clientbound};
use mc_bamboo_protocol::{
    codec::Reader,
    item::ItemStack,
    packet::play::{
        ClientCommandKind, Disconnect, HumanoidArm, PlayerActionKind, PlayerCommandKind,
    },
    text::Color,
};
use uuid::Uuid;

use super::*;
use crate::{
    chunk_encoding::encode_chunk,
    links::encode_frames,
    profiler::{Metric, Phase, Series},
};

mod enchantment;
mod fuzz;
mod inbound_order;
mod melee;

pub(crate) use super::harness::{
    Client, FakeSink, Frame, Harness, SPAWN_X, SPAWN_Y, SPAWN_Z, client_requesting,
};

pub(crate) fn frames_with_id(frames: &[Frame], id: i32) -> Vec<&Frame> {
    frames.iter().filter(|frame| frame.id == id).collect()
}

/// `award_stats` 里的条目：`(统计类型, 条目, 累计值)`，按包里的顺序。
///
/// The entries of an `award_stats` packet as `(stat type, entry, cumulative value)`, in
/// packet order.
pub(crate) fn award_stats_entries(frame: &Frame) -> Vec<(i32, i32, i32)> {
    let mut reader = Reader::new(&frame.body);
    let count = reader.varint().unwrap();
    (0..count)
        .map(|_| {
            (
                reader.varint().unwrap(),
                reader.varint().unwrap(),
                reader.varint().unwrap(),
            )
        })
        .collect()
}

/// `award_stats` 的正文去掉官方 `ServerPlayer.doTick` 每刻都加的五项时间统计，再按原
/// 格式编回去。只关心某一类统计的测试用它，不必跟着时间变。
///
/// The body of an `award_stats` packet without the five timers official
/// `ServerPlayer.doTick` awards every tick, encoded back in the same format. For tests
/// that look at one kind of stat and must not depend on time.
pub(crate) fn award_stats_body_without_timers(frame: &Frame) -> Vec<u8> {
    use mc_bamboo_data::registries::{custom_stat, stat_type};

    const TIMERS: [i32; 5] = [
        custom_stat::PLAY_TIME,
        custom_stat::TOTAL_WORLD_TIME,
        custom_stat::TIME_SINCE_DEATH,
        custom_stat::SNEAK_TIME,
        custom_stat::TIME_SINCE_REST,
    ];
    let kept: Vec<(i32, i32, i32)> = award_stats_entries(frame)
        .into_iter()
        .filter(|&(kind, id, _)| kind != stat_type::CUSTOM || !TIMERS.contains(&id))
        .collect();
    let mut body = Vec::new();
    mc_bamboo_protocol::codec::write_varint(&mut body, kept.len() as i32);
    for (kind, id, value) in kept {
        for part in [kind, id, value] {
            mc_bamboo_protocol::codec::write_varint(&mut body, part);
        }
    }
    body
}

/// `section_blocks_update` 里的格子：世界坐标和方块状态，按包里的顺序。
pub(crate) fn section_blocks(frame: &Frame) -> Vec<(BlockPos, u32)> {
    let mut reader = Reader::new(&frame.body);
    let section = reader.i64().unwrap();
    // 官方的 `SectionPos.of(long)`：x 在高 22 位，z 在中间 22 位，y 在低 20 位。
    let origin = BlockPos::new(
        (section >> 42) as i32 * 16,
        (section << 44 >> 44) as i32 * 16,
        (section << 22 >> 42) as i32 * 16,
    );
    let count = reader.varint().unwrap();
    let blocks = (0..count)
        .map(|_| {
            let entry = reader.varlong().unwrap();
            let local = (entry & 0xfff) as i32;
            let pos = origin.offset(local >> 8, local & 15, (local >> 4) & 15);
            (pos, (entry >> 12) as u32)
        })
        .collect();
    reader.finish().unwrap();
    blocks
}

/// 客户端按收到的顺序写进世界的方块，`block_update` 和 `section_blocks_update` 都算。
pub(crate) fn block_changes(frames: &[Frame]) -> Vec<(BlockPos, u32)> {
    frames
        .iter()
        .flat_map(|frame| match frame.id {
            clientbound::BLOCK_UPDATE => {
                let mut reader = Reader::new(&frame.body);
                let pos = reader.block_pos().unwrap();
                vec![(pos, reader.varint().unwrap() as u32)]
            }
            clientbound::SECTION_BLOCKS_UPDATE => section_blocks(frame),
            _ => Vec::new(),
        })
        .collect()
}

/// 区块包开头的坐标：两个 Int。
pub(crate) fn chunk_position(frame: &Frame) -> ChunkPos {
    let mut reader = Reader::new(&frame.body);
    ChunkPos::new(reader.i32().unwrap(), reader.i32().unwrap())
}

/// 区块包里坐标之后的内容。
pub(crate) fn chunk_body(frame: &Frame) -> &[u8] {
    &frame.body[8..]
}

pub(crate) fn received_chunks(frames: &[Frame]) -> Vec<ChunkPos> {
    frames_with_id(frames, clientbound::LEVEL_CHUNK_WITH_LIGHT)
        .into_iter()
        .map(chunk_position)
        .collect()
}

pub(crate) fn body_of(frames: Vec<u8>) -> Vec<u8> {
    let mut reader = Reader::new(&frames);
    reader.varint().unwrap();
    reader.varint().unwrap();
    reader.rest().to_vec()
}

/// 显式选的驱动对应的 `island_threads`：齐步 0，分离 1（只有一个岛，多了用不上）。
fn threads_for(drive: crate::island::IslandDrive) -> usize {
    match drive {
        crate::island::IslandDrive::Lockstep => 0,
        crate::island::IslandDrive::Detached => 1,
    }
}

impl Harness {
    /// 默认走「无限超平坦」测试世界：现有单元测试/oracle 都假设哪里都有地。
    /// `BAMBOO_TEST_LOADED=1` 让原本走无限模式的整套测试改走已加载模式，
    /// 只用于「有多少测试依赖隐式存在」的报告，不改变默认行为。
    pub(crate) fn new(view_distance: i32) -> Self {
        let loaded = std::env::var("BAMBOO_TEST_LOADED").is_ok_and(|value| value == "1");
        Self::build(view_distance, loaded)
    }

    /// 同 [`Self::new`]，但显式只要一个岛（`islands = false`）；线程数照缺省（环境变量
    /// 优先）。给断言一个岛时的内部布局（例如打报告的剖析器跟着家岛）的测试用。
    ///
    /// Like [`Self::new`] but with one island explicitly (`islands = false`);
    /// the thread count follows the default (environment first). For tests
    /// asserting the one-island layout, e.g. the reporting profiler living
    /// on the home island.
    pub(crate) fn new_one_island(view_distance: i32) -> Self {
        let loaded = std::env::var("BAMBOO_TEST_LOADED").is_ok_and(|value| value == "1");
        Self::build_with(
            view_distance,
            loaded,
            crate::island::default_island_threads(),
            false,
        )
    }

    /// 显式指定岛的 tick 线程数（0 = 齐步），不看环境变量。
    /// An explicit island thread count (0 = lockstep), regardless of the environment.
    pub(crate) fn new_with_island_threads(
        view_distance: i32,
        loaded: bool,
        threads: usize,
    ) -> Self {
        Self::build_with(view_distance, loaded, threads, false)
    }

    /// 多岛（第 10 步），已加载模式，显式给岛的 tick 线程数（0 = 齐步），不看环境变量。
    /// Multi-island, loaded mode, with an explicit tick-thread count (0 = lockstep).
    pub(crate) fn new_islands(view_distance: i32, threads: usize) -> Self {
        Self::build_with(view_distance, true, threads, true)
    }

    /// 带存档的多岛 + 混合驱动（`island_threads`）+ 计算池 + 可选 Director 线程。
    /// 装配全部走 [`Self::with_save`]；开关在 `World::new` 时写进 `WorldConfig`
    /// （Director 线程只能在建世界时起）。
    ///
    /// Multi-island + hybrid drive (`island_threads`) + compute pool + optional
    /// Director thread, with saving. Built through [`Self::with_save`]; the
    /// switches go into `WorldConfig` at `World::new` time (the Director
    /// thread starts only while building the world).
    pub(crate) fn new_islands_hybrid_with_save(
        view_distance: i32,
        root: &std::path::Path,
        island_threads: usize,
        chunk_worker_threads: usize,
        director_thread: bool,
    ) -> Self {
        Self::with_save(
            view_distance,
            root,
            chunk_worker_threads,
            island_threads,
            true,
            director_thread,
        )
    }

    /// 主控队列的发端，给要在别的线程上发关服的测试用。
    pub(crate) fn inbox_sender(&self) -> crate::inbound::InboundSender {
        self.inbox.clone()
    }

    /// 正式入口（已加载模式）：起点没有加载任何区块，测试自己交付。
    pub(crate) fn new_loaded(view_distance: i32) -> Self {
        Self::build(view_distance, true)
    }

    /// 已加载模式，显式指定驱动（齐步 / 分离），不看环境变量。
    /// Loaded mode with an explicit drive, regardless of the environment.
    pub(crate) fn new_loaded_with_drive(
        view_distance: i32,
        island_drive: crate::island::IslandDrive,
    ) -> Self {
        Self::build_with(view_distance, true, threads_for(island_drive), false)
    }

    /// 已加载模式 + 区块计算池（不接存档）。
    pub(crate) fn new_loaded_with_threads(view_distance: i32, chunk_worker_threads: usize) -> Self {
        let mut harness = Self::build(view_distance, true);
        harness
            .world
            .master
            .host
            .set_compute_threads(chunk_worker_threads);
        harness
    }

    /// 正式入口 + 真实世界目录：`SaveSession` 和 IO 线程都接上，
    /// 供 `/save-off` / `save-all` / 关服这类生命周期测试用。
    /// Real world directory: both `SaveSession` and the IO thread are attached,
    /// for `/save-off` / `save-all` / shutdown lifecycle tests.
    pub(crate) fn new_loaded_with_save(view_distance: i32, root: &std::path::Path) -> Self {
        Self::new_loaded_with_save_and_threads(view_distance, root, 0)
    }

    /// 同上，另外指定区块计算池的线程数（0 = 内联执行器）。
    pub(crate) fn new_loaded_with_save_and_threads(
        view_distance: i32,
        root: &std::path::Path,
        chunk_worker_threads: usize,
    ) -> Self {
        Self::with_save(
            view_distance,
            root,
            chunk_worker_threads,
            crate::island::default_island_threads(),
            crate::island::default_islands(),
            false,
        )
    }

    /// 带存档的多岛世界，显式给岛的 tick 线程数（0 = 齐步）。
    /// A multi-island world with saving and an explicit tick-thread count.
    pub(crate) fn new_islands_with_save(
        view_distance: i32,
        root: &std::path::Path,
        threads: usize,
    ) -> Self {
        Self::with_save(view_distance, root, 0, threads, true, false)
    }

    /// 同上，另外显式指定驱动（齐步 / 分离），不看环境变量。
    /// The same with an explicit drive, regardless of the environment.
    pub(crate) fn new_loaded_with_save_threads_and_drive(
        view_distance: i32,
        root: &std::path::Path,
        chunk_worker_threads: usize,
        island_drive: crate::island::IslandDrive,
    ) -> Self {
        Self::with_save(
            view_distance,
            root,
            chunk_worker_threads,
            threads_for(island_drive),
            false,
            false,
        )
    }

    /// 在计算池的基础上开 Director 线程，做逐字节对拍。
    /// Add a Director thread to the compute pool for byte parity tests.
    pub(crate) fn new_loaded_with_save_threads_drive_and_director(
        view_distance: i32,
        root: &std::path::Path,
        chunk_worker_threads: usize,
        island_drive: crate::island::IslandDrive,
    ) -> Self {
        Self::with_save(
            view_distance,
            root,
            chunk_worker_threads,
            threads_for(island_drive),
            false,
            true,
        )
    }

    fn with_save(
        view_distance: i32,
        root: &std::path::Path,
        chunk_worker_threads: usize,
        island_threads: usize,
        islands: bool,
        director_thread: bool,
    ) -> Self {
        let (inbox, receiver) = crate::inbound::channel();
        let config = WorldConfig {
            view_distance,
            world_dir: Some(root.to_path_buf()),
            chunk_worker_threads,
            island_threads,
            islands,
            director_mode: if director_thread {
                DirectorMode::Thread
            } else {
                DirectorMode::Tick
            },
            ..Default::default()
        };
        let mut world = World::new(config, receiver);
        // 这些测试只测主控骨架：下界、末地交付测试用的超平坦模板，不跑真生成器。
        // These tests only cover the master skeleton: the nether and end
        // deliver the test superflat template instead of running real generators.
        world.master.host_setup.template_other_dimensions = true;
        // 和别的 Harness 一样：这些测试断言固定出生位置，按官方规则设半径 0。
        // Like the other Harnesses: these tests assert a fixed spawn position,
        // so set the official rule to radius 0.
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        world.publish_global();
        world.islands.region.random = LevelRandom::new(0);
        world.islands.region.sound_seed_generator = LevelRandom::new(0);
        Self {
            world,
            inbox,
            in_flight: Arc::default(),
            next_id: 1,
            single_channel: false,
        }
    }

    fn build(view_distance: i32, loaded: bool) -> Self {
        Self::build_with(
            view_distance,
            loaded,
            crate::island::default_island_threads(),
            crate::island::default_islands(),
        )
    }

    fn build_with(view_distance: i32, loaded: bool, island_threads: usize, islands: bool) -> Self {
        let config = WorldConfig {
            view_distance,
            max_players: 20,
            online_mode: false,
            enforce_secure_profile: false,
            admin: Default::default(),
            island_threads,
            islands,
            ..Default::default()
        };
        Self::from_config(config, loaded)
    }

    /// 用指定 UUID 进服，测试重连时用它。
    ///
    /// Join with a given UUID, used by reconnect tests.
    pub(crate) fn join_uuid(&mut self, name: &str, uuid: Uuid) -> Client {
        self.join_uuid_with_data(name, uuid, None)
    }

    /// 用指定 UUID 和存档字节进服，测试老玩家恢复位置时用。
    /// Join with a given UUID and save bytes, for restoring an old player's position.
    pub(crate) fn join_uuid_with_data(
        &mut self,
        name: &str,
        uuid: Uuid,
        player_data: Option<Vec<u8>>,
    ) -> Client {
        self.join_uuid_with_files(name, uuid, player_data, None)
    }

    /// 直接改世界出生点（`LevelData` 里的那份），测试出生点包用。
    /// Set the world spawn (the one in `LevelData`), for spawn-packet tests.
    pub(crate) fn set_spawn(&mut self, spawn: crate::world_state::RespawnData) {
        let _ = self.world.master.global.set_spawn(spawn);
    }

    /// 打开出生点保护：`spawn-protection` 设成 `radius`，OP 名单里放一个不在线的 OP（官方
    /// 名单为空时不保护）；进服的测试玩家都不是 OP。全局快照当场重发。
    ///
    /// Turn spawn protection on: `spawn-protection` becomes `radius` and an offline op
    /// goes on the op list (vanilla does not protect with an empty list); the test
    /// players are not ops. The global snapshot is republished at once.
    pub(crate) fn protect_spawn(&mut self, radius: i32) {
        let global = &mut self.world.master.global;
        global.properties.spawn_protection = radius;
        global.admin.ops.insert(
            Uuid::from_u128(0x5ba3),
            crate::admin::OpListEntry {
                name: "Absent".to_owned(),
                entry: crate::admin::OpEntry {
                    level: 4,
                    bypasses_player_limit: false,
                },
            },
        );
        global.publish(&mut self.world.islands.region);
    }

    pub(crate) fn leave(&self, client: &Client) {
        self.send_player_message(client, Inbound::Leave { player: client.id });
    }

    /// 对照模式：之后玩家的请求和离开都走主控队列（第 4 步之前的单通道）。
    pub(crate) fn use_single_channel(&mut self) {
        self.single_channel = true;
    }

    /// 只推一刻世界，不做 [`Self::tick`] 开头的 IO 同步点。IO 线程被测试按住的时候
    /// 只能这样推：那个同步点会一直等到超时。
    ///
    /// Tick the world without the IO sync point [`Self::tick`] starts with. A test
    /// that holds the IO thread has to tick this way: that sync point would wait
    /// for its timeout.
    pub(crate) fn tick_without_waiting_for_io(&mut self) {
        assert!(self.world.tick().is_continue());
    }

    pub(crate) fn confirm_teleport(&self, client: &Client) {
        self.request(
            client,
            PlayRequest::AcceptTeleportation {
                id: 1,
                x: SPAWN_X,
                y: SPAWN_Y,
                z: SPAWN_Z,
                yaw: 0.0,
                pitch: 0.0,
            },
        );
    }

    pub(crate) fn move_to(&mut self, client: &Client, x: f64, z: f64) {
        self.move_to_position(client, Vec3::new(x, SPAWN_Y, z));
    }

    /// 把玩家放到 `position`。离得远、连接还开着，就直接放过去：测试要的是人已经在那儿。
    /// 人还没进世界，或者已经被踢，就照常把移动包排进队列。
    ///
    /// Puts the player at `position`. A long move on an open connection is applied directly,
    /// because the test wants them already there. A player who has not joined or was kicked
    /// still gets a queued move packet.
    pub(crate) fn move_to_position(&mut self, client: &Client, position: Vec3) {
        // 多岛时玩家不一定在家岛上：在他所在的岛上放置。
        // With several islands the player may be off the home island: place
        // them on theirs.
        let island = self
            .world
            .islands
            .island_of_player(client.id)
            .unwrap_or(mc_bamboo_world::director::HOME_REGION);
        let here = self
            .world
            .islands
            .get(island)
            .and_then(|island| island.region.players.get(&client.id))
            .map(|player| player.position());
        if let Some(here) = here
            && !client.is_closed()
            && position.subtract(here).length_sqr() > 100.0
        {
            let region = &mut self.world.islands.get_mut(island).expect("停放着").region;
            crate::player_move::place_player(region, client.id, position);
            return;
        }
        self.load_player(client);
        self.request(
            client,
            PlayRequest::MovePlayer {
                position: Some(position),
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            },
        );
        self.client_tick_end(client);
    }

    /// 一直回确认，直到没有新区块、也没有还等着岛收取的区块信件，返回收到的全部区块。
    /// 齐步驱动下每刻结束时邮筒总是空的，和只看「这一刻有没有新批次」相同；分离驱动下
    /// 交付晚一刻，进服那一刻还没有区块可发，要等岛下一刻开头把信收走。
    ///
    /// Keep acknowledging until a tick brings no batch and no chunk mail is
    /// still waiting for the island. In lockstep the postbox is always empty at
    /// the end of a tick, so this is the old condition; under the detached drive
    /// delivery is one tick late and the join tick has nothing to send yet.
    pub(crate) fn receive_all_chunks(&mut self, client: &Client) -> Vec<ChunkPos> {
        let mut received = Vec::new();
        loop {
            self.tick();
            let frames = client.take_frames();
            let finished = frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED).len();
            received.extend(received_chunks(&frames));
            for _ in 0..finished {
                self.acknowledge_batch(client, 64.0);
            }
            if finished == 0 && self.world.master.host.posted_len() == 0 {
                return received;
            }
        }
    }

    /// 进服、确认传送、收完区块。
    pub(crate) fn join_and_settle(&mut self, name: &str) -> Client {
        let client = self.join(name);
        self.confirm_teleport(&client);
        self.load_player(&client);
        self.receive_all_chunks(&client);
        client
    }

    /// 看物品栏的判据全当已经完成，拿到东西不再解锁配方。逐包比的测试用。
    ///
    /// Count every criterion about the inventory as done, so that getting an item unlocks no
    /// recipe. For tests that compare packet by packet.
    pub(crate) fn finish_inventory_criteria(&mut self, client: &Client) {
        use mc_bamboo_advancements::{AdvancementTree, progress_file::AdvancementProgress};
        let now = chrono::Local::now();
        let player = self
            .player_region(client)
            .players
            .get_mut(&client.id)
            .expect("the player");
        let progress = Arc::make_mut(&mut player.advancements.progress);
        for (index, node) in AdvancementTree::global().nodes.iter().enumerate() {
            for (name, criterion) in &node.advancement.criteria {
                if criterion.trigger == "minecraft:inventory_changed" {
                    progress
                        .entry(index)
                        .or_insert_with(|| AdvancementProgress::start(&node.advancement))
                        .grant(name, now);
                }
            }
        }
    }

    /// 测试专用：只读票表。
    pub(crate) fn tickets(&self) -> &mc_bamboo_world::ticket::TicketTable {
        self.world.tickets()
    }

    /// 测试专用：直接改票表（视距、模拟距离、超时票等）。
    pub(crate) fn tickets_mut(&mut self) -> &mut mc_bamboo_world::ticket::TicketTable {
        self.world.tickets_mut()
    }

    /// 测试专用：走一批 `TicketOp`。
    pub(crate) fn apply_ticket_for_test(&mut self, op: mc_bamboo_world::director::TicketOp) {
        self.world.apply_ticket(op);
    }

    /// 测量用：清零剖析器样本（只重置样本，不动报告间隔）。
    #[cfg(test)]
    pub(crate) fn clear_profile_samples(&mut self) {
        self.world.islands.region.profiler.reset_samples();
    }

    /// 测量用：取剖析器某个阶段/指标的样本。
    #[cfg(test)]
    pub(crate) fn profile_samples(
        &self,
    ) -> std::collections::BTreeMap<&'static str, (u64, u128, u64, u64, u64)> {
        use crate::profiler::{Phase, Series};
        let mut out = std::collections::BTreeMap::new();
        for (name, series) in [
            ("tick_total", Series::Metric(Metric::TickTotal)),
            ("delivery", Series::Phase(Phase::Delivery)),
            ("chunk_sending", Series::Phase(Phase::ChunkSending)),
            ("chunks_delivered", Series::Metric(Metric::ChunksDelivered)),
        ] {
            let h = self.world.islands.region.profiler.histogram(series);
            out.insert(name, (h.count(), h.sum(), h.p50(), h.p99(), h.max()));
        }
        out
    }

    /// 给其他模块的测试直接看全服状态。
    pub(crate) fn global(&self) -> &crate::global::Global {
        &self.world.master.global
    }

    /// 区块帧缓存里的共享帧，按坐标取。版本号变了就返回 `None`。
    pub(crate) fn shared_chunk_frame(&self, pos: ChunkPos) -> Option<Arc<crate::SharedFrames>> {
        self.world
            .islands
            .region
            .chunk_cache
            .frame(&self.world.islands.region.chunks, pos)
    }

    /// 缓存里的区块帧条目数。
    pub(crate) fn cached_frame_count(&self) -> usize {
        self.world.islands.region.chunk_cache.frame_count()
    }

    /// 缓存里有没有空帧。
    pub(crate) fn has_empty_cached_frame(&self) -> bool {
        self.world.islands.region.chunk_cache.has_empty_frame()
    }

    /// 给其他模块的测试直接看世界的状态。
    /// 只读 region（测试断言用）。
    pub(crate) fn world_region(&self) -> &Region {
        &self.world.islands.region
    }

    /// 玩家所在的岛的 `Region`（只有一个岛时就是家岛）。
    ///
    /// The `Region` of the island the player is on (home with one island).
    pub(crate) fn player_region(&mut self, client: &Client) -> &mut Region {
        let island = self
            .world
            .islands
            .island_of_player(client.id)
            .unwrap_or(mc_bamboo_world::director::HOME_REGION);
        &mut self.world.islands.get_mut(island).expect("停放着").region
    }

    /// 回到原处以后跑到 `pos` 的区块发来为止，收下这期间的全部帧。这一步不跨岛时（一个岛，
    /// 或者多岛但玩家还在新位置所在的岛上）只给一刻，当刻就要到；跨岛时（玩家现在的岛不是
    /// 新位置所在的岛）离境和到达晚一刻（总设计稿第 13 节第 11 条第 ② 项），给两刻。超过
    /// 就不再跑，调用方找不到这个区块就失败。
    ///
    /// After coming back, run until the chunk at `pos` arrives, collecting
    /// every frame. A step that stays on one island (one island, or several
    /// with the player already on the island of the new spot) gets one tick
    /// and must deliver that tick; a step that crosses islands (the player's
    /// island is not the new spot's) departs and arrives a tick late (design
    /// section 13, item 11 ②) and gets two. No more ticks are run, so the
    /// caller fails if the chunk is not there.
    pub(crate) fn tick_until_chunk(&mut self, client: &Client, pos: ChunkPos) -> Vec<Frame> {
        let here = self.player(client).chunk_pos();
        let island = self.world.islands.island_of_player(client.id);
        let target = self.world.master.host.island_of(here);
        let crossing = island.is_some() && target.is_some() && island != target;
        let ticks = if crossing { 2 } else { 1 };
        let mut frames = Vec::new();
        for _ in 0..ticks {
            self.acknowledge_batch(client, 64.0);
            self.tick();
            frames.extend(client.take_frames());
            if frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT)
                .iter()
                .any(|frame| chunk_position(frame) == pos)
            {
                break;
            }
        }
        frames
    }

    pub(crate) fn region(&mut self) -> &mut Region {
        &mut self.world.islands.region
    }

    pub(crate) fn island(&mut self) -> &mut crate::island::Island {
        &mut self.world.islands
    }

    /// 测试并行驱动时直接设线程数，不碰进程级环境变量（同一进程里测试并行跑）。
    /// 同时按这个数建好常驻池，走正式服务端那条路径。
    pub(crate) fn set_entity_threads(&mut self, threads: usize) {
        self.world.islands.entity_threads = threads;
        self.world.master.entity_pool = (threads > 1).then(|| {
            mc_bamboo_blocks::entity::parallel::WorkerPool::new("bamboo-entity-test", threads)
                .expect("起实体线程池")
        });
    }

    /// 已加载模式的测试专用：本刻交付/收回的个数、信箱里还欠着的个数（含邮筒里
    /// 还没被岛收取的；齐步下每刻结束时邮筒是空的）。
    pub(crate) fn director_mail(&self) -> (usize, usize, (usize, usize)) {
        let mailbox = &self.world.islands.mailbox;
        let (delivered, reclaimed) = mailbox.counters_this_tick();
        let (queued_deliveries, queued_reclaims) = mailbox.backlog();
        let (posted_deliveries, posted_reclaims) = self.world.master.host.posted_counts();
        (
            delivered,
            reclaimed,
            (
                queued_deliveries + posted_deliveries,
                queued_reclaims + posted_reclaims,
            ),
        )
    }

    /// 这个世界走分离驱动。
    pub(crate) fn detached(&self) -> bool {
        self.world.master.drive == crate::island::IslandDrive::Detached
    }

    /// 分离驱动下区块晚一刻交付：邮筒里还有信就再跑一刻，让岛在开头收走。
    /// 齐步下每刻结束时邮筒总是空的，这里什么都不做。只用在「交付晚一刻」要调整的断言前。
    ///
    /// Under the detached drive chunks arrive one tick late: if letters are
    /// still posted, run one more tick so the island takes them at its start.
    /// In lockstep the postbox is always empty at the end of a tick, so this
    /// does nothing. Used only before assertions adjusted for the late delivery.
    pub(crate) fn deliver_posted(&mut self) {
        if self.world.master.host.posted_len() > 0 {
            self.tick();
        }
    }

    /// 脚下 3×3 的一格「已经到位」：已交付；或者（分离驱动下）盒子已经投进邮筒，
    /// 或者岛这一刻开头收下时玩家还没走到这里、按预算排在了信箱里——两种都在岛下一刻
    /// 开头按玩家的新位置豁免预算交付。齐步下收信时玩家已经在这里，就是「已交付」。
    ///
    /// A footprint chunk is in place: delivered; or (detached) its box is posted,
    /// or was taken at the start of this tick before the player got here and
    /// waits in the mailbox under the budget. Either way the island delivers it
    /// at its next tick start, exempt from the budget for the player's new
    /// position. In lockstep the player is already here when mail is taken, so
    /// this is just "delivered".
    pub(crate) fn footprint_ready(&self, pos: ChunkPos) -> bool {
        self.world.islands.region.chunks.is_loaded(pos)
            || self.world.master.host.has_posted_delivery(pos)
            || (self.detached() && self.world.islands.mailbox.has_delivery(pos))
    }

    /// 这一刻从 region 取回的区块数（不含直接从信箱退回的盒子）。
    pub(crate) fn region_reclaims_this_tick(&self) -> usize {
        self.world.islands.mailbox.region_reclaims_this_tick()
    }

    /// 测试专用：把每名玩家的加载/生成在途上限改小，模拟慢生成时的积压。
    pub(crate) fn set_demand_caps(&mut self, loads: usize, generates: usize) {
        let demand = self.world.master.host.director().player_demand();
        let snapshot = mc_bamboo_world::director::DemandSnapshot::with_caps(
            demand.players().to_vec(),
            loads,
            generates,
        );
        self.world.master.host.set_player_demand(snapshot);
    }

    /// 测试专用：改这一刻之后的交付/收回上限（不碰进程级环境变量）。
    pub(crate) fn set_mail_budget(&mut self, budget: crate::director_host::MailBudget) {
        self.world.islands.mailbox.set_budget(budget);
    }

    /// 测试专用：Director 里已交付/在途的区块数。
    #[cfg(test)]
    pub(crate) fn director_loaded_count(&self) -> usize {
        self.world.master.host.director().loaded_count()
    }

    /// 测试专用：停放表里的盒子数。
    #[cfg(test)]
    pub(crate) fn parked_count(&self) -> usize {
        self.world.master.host.parked_count()
    }

    /// 测试专用：region 里已加载的区块坐标（按坐标排序）。
    #[cfg(test)]
    pub(crate) fn loaded_positions(&self) -> Vec<mc_bamboo_core::ChunkPos> {
        self.world
            .islands
            .region
            .chunks
            .edited_chunks()
            .map(|(pos, _)| pos)
            .filter(|&pos| self.world.islands.region.chunks.is_loaded(pos))
            .collect()
    }

    /// 测试专用：Director 里每条记录的归属名和代数。
    #[cfg(test)]
    pub(crate) fn director_records(
        &self,
    ) -> std::collections::BTreeMap<mc_bamboo_core::ChunkPos, (String, u64)> {
        self.world
            .master
            .host
            .director()
            .debug_state()
            .records()
            .iter()
            .map(|(&pos, record)| (pos, (format!("{:?}", record.owner), record.generation)))
            .collect()
    }

    /// 测试专用：把失去票之后的逗留改成 `delay` 刻，用来在短测试里看收回。
    pub(crate) fn set_reclaim_delay(&mut self, delay: u64) {
        self.world.master.host.set_reclaim_delay(delay);
    }

    /// 给世界里直接塞一个实体，绕过玩家动作。
    pub(crate) fn spawn_entity(&mut self, entity: mc_bamboo_blocks::entity::Entity) -> i32 {
        let (mut level, ticks) = self.world.islands.region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.spawn_entity(entity)
    }

    /// 给世界里直接写一个方块状态，绕过玩家动作。
    pub(crate) fn set_block(&mut self, pos: BlockPos, state: u32) {
        self.world.islands.region.chunks.set_block(pos, state);
    }

    /// 玩家本人。多岛时在他所在的岛上找（只有一个岛时就是家岛）。
    ///
    /// The player; with several islands, on whichever island they are.
    pub(crate) fn player(&self, client: &Client) -> &crate::player::Player {
        self.world
            .islands
            .iter()
            .find_map(|island| island.region.players.get(&client.id))
            .expect("玩家应该在世界里")
    }

    /// 这名玩家的请求里世界已经取到、还没做的（岛交还主控的、主控排着的），按到达先后。
    /// 分离驱动下岛做到一半发现某条要主控，就把它和后面的留到下一刻（`island_inbound.rs`）。
    ///
    /// This player's requests the world has taken but not run yet (handed
    /// back by the island, held by the master), in arrival order. Under the
    /// detached drive an island that finds a request needs the master leaves
    /// it and the rest for the next tick (`island_inbound.rs`).
    pub(crate) fn unrun_requests(&self, client: &Client) -> Vec<PlayRequest> {
        let mut requests = Vec::new();
        self.player(client)
            .inbox
            .unrun_requests(|request| requests.push(request.clone()));
        self.world
            .master
            .hybrid
            .held_requests(client.id, |request| requests.push(request.clone()));
        requests
    }
}

#[test]
fn join_writes_the_ten_steps_in_order_in_one_tick() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");

    server.tick();
    // 分离驱动下第一批区块晚一刻：前面的进服序列不变，区块批次接在下一刻。
    // Detached: the join sequence is unchanged and the first batch follows next tick.
    server.deliver_posted();

    let mut expected = vec![
        clientbound::LOGIN,
        clientbound::CHANGE_DIFFICULTY,
        clientbound::PLAYER_ABILITIES,
        // `placeNewPlayer` 在能力包之后发手持槽位。
        // `placeNewPlayer` sends the held slot right after the abilities.
        clientbound::SET_HELD_SLOT,
        clientbound::UPDATE_RECIPES,
        clientbound::ENTITY_EVENT,
        clientbound::COMMANDS,
        clientbound::RECIPE_BOOK_SETTINGS,
        clientbound::RECIPE_BOOK_ADD,
        clientbound::PLAYER_POSITION,
        clientbound::PLAYER_INFO_UPDATE,
        clientbound::SET_ENTITY_DATA,
        clientbound::UPDATE_ATTRIBUTES,
        clientbound::INITIALIZE_BORDER,
        clientbound::SET_TIME,
        clientbound::SET_DEFAULT_SPAWN_POSITION,
        clientbound::GAME_EVENT,
        clientbound::TICKING_STATE,
        clientbound::TICKING_STEP,
        clientbound::POST_EFFECTS,
        // 进服末尾 `initInventoryMenu` 发整个物品栏（容器 0）。
        // The end of the join sends the whole inventory menu (container 0).
        clientbound::CONTAINER_SET_CONTENT,
        clientbound::SET_CHUNK_CACHE_CENTER,
        // 官方 `placeNewPlayer` 不发这两包；`ServerPlayer.doTick` 在进服这一刻
        // 发现 `lastSentHealth` 和 `lastSentExp` 还是构造时的哨兵值，
        // 先补 `set_health`，再补 `set_experience`。
        //
        // Official `placeNewPlayer` sends neither; `doTick` sends health first
        // then experience on the join tick because both snapshots are sentinels.
        clientbound::SET_HEALTH,
        clientbound::SET_EXPERIENCE,
        // 新玩家第一刻的 `minecraft:tick` 触发器完成几个配方进度，奖励的配方当场
        // `addRecipes` 发出 `recipe_book_add`，在进度包之前。
        // On a new player's first tick the `minecraft:tick` trigger completes a few
        // recipe advancements; their reward recipes go out at once through
        // `addRecipes` as `recipe_book_add`, ahead of the advancement packet.
        clientbound::RECIPE_BOOK_ADD,
        // 官方 `ServerPlayer.doTick` 在进服这一刻发首包 `update_advancements`
        // （`PlayerAdvancements.flushDirty`），夹在经验和区块批次之间。
        clientbound::UPDATE_ADVANCEMENTS,
        clientbound::CHUNK_BATCH_START,
    ];
    expected.extend([clientbound::LEVEL_CHUNK_WITH_LIGHT; 25]);
    expected.push(clientbound::CHUNK_BATCH_FINISHED);
    assert_eq!(client.take_ids(), expected);
}

/// 老玩家存档里的位置和世界出生点不同：官方 `set_default_spawn_position` 发
/// `LevelData` 里的世界出生点，玩家位置包（`teleport` / `player_position`）照存档，
/// 区块中心照玩家位置。三个包分别核对。
/// An old player's saved position differs from the world spawn: vanilla's
/// `set_default_spawn_position` sends the world spawn from `LevelData`, the
/// player-position packet follows the save, and the chunk center follows the
/// player position. Check each of the three packets.
#[test]
fn old_player_spawn_packet_uses_world_spawn_and_position_uses_save() {
    use mc_bamboo_storage::player_data::PlayerData;

    let mut server = Harness::new(8);
    // 世界出生点：一个和存档位置、朝向都不同的值。
    let world_spawn = crate::world_state::RespawnData::of(
        mc_bamboo_core::DimId::Overworld,
        BlockPos::new(1000, 70, -1000),
        90.0,
        30.0,
    );
    server.set_spawn(world_spawn);

    // 老玩家存档：位置、朝向都和世界出生点不同，坐标带小数（站在方块边上）。
    let saved = PlayerData {
        position: [101.3, -59.75, 202.8],
        rotation: [45.0, 20.0],
        ..PlayerData::default()
    };
    let bytes = saved.to_gzip().unwrap();
    let client = server.join_uuid_with_data("OldTimer", Uuid::from_u128(0xabcd), Some(bytes));
    server.tick();
    let frames = client.take_frames();

    // 1) set_default_spawn_position = 世界出生点，不是玩家存档位置。
    let spawn = frames_with_id(&frames, clientbound::SET_DEFAULT_SPAWN_POSITION);
    assert_eq!(spawn.len(), 1);
    let mut r = Reader::new(&spawn[0].body);
    assert_eq!(r.string(32767).unwrap(), "minecraft:overworld");
    assert_eq!(r.i64().unwrap(), world_spawn.pos.pack());
    assert_eq!(r.f32().unwrap(), world_spawn.yaw);
    assert_eq!(r.f32().unwrap(), world_spawn.pitch);
    // 和存档位置确实不同，证明这里发的不是玩家自己的坐标。
    assert_ne!(world_spawn.pos.pack(), BlockPos::new(101, -60, 202).pack());

    // 2) player_position（teleport）= 存档的精确位置（`PrepareSpawnTask` 把 `Pos` 原样交给
    //    `snapTo`，不取整到方块中心）和存档朝向。
    let positions = frames_with_id(&frames, clientbound::PLAYER_POSITION);
    assert_eq!(positions.len(), 1);
    let mut r = Reader::new(&positions[0].body);
    let _teleport_id = r.varint().unwrap();
    let x = r.f64().unwrap();
    let y = r.f64().unwrap();
    let z = r.f64().unwrap();
    let _velocity = r.bytes(24).unwrap();
    let yaw = r.f32().unwrap();
    let pitch = r.f32().unwrap();
    assert_eq!((x, y, z), (101.3, -59.75, 202.8));
    assert_eq!(yaw, 45.0);
    assert_eq!(pitch, 20.0);

    // 3) set_chunk_cache_center = 玩家所在区块（存档位置），不是世界出生点区块。
    let centers = frames_with_id(&frames, clientbound::SET_CHUNK_CACHE_CENTER);
    assert_eq!(centers.len(), 1);
    let mut r = Reader::new(&centers[0].body);
    let center = ChunkPos::new(r.varint().unwrap(), r.varint().unwrap());
    assert_eq!(center, ChunkPos::containing(101.3, 202.8));
    assert_ne!(center, ChunkPos::containing(1000.0, -1000.0));
}

/// 玩家文件里用 codec 读的几项读坏：官方 `TagValueInput.read` 只让那一项缺省，整份文件照样
/// 读进来。`PrepareSpawnTask.start` 读不出位置就从世界出生点找落点（和新玩家落在同一处），
/// 读不出朝向就用世界出生点的，`readPlayerMode` 读不出来用服务端默认游戏模式；经验这些别的
/// 字段照读，不当成新玩家。
///
/// Malformed codec fields in a player file: vanilla `TagValueInput.read` defaults only those
/// fields and still loads the file. `PrepareSpawnTask.start` finds a landing from the world
/// spawn when the position does not read (where a new player lands), takes the world spawn's
/// angles when the rotation does not read, and `readPlayerMode` falls back on the server
/// default game mode; experience and the other fields still read, not a new player.
#[test]
fn malformed_codec_fields_in_a_player_file_default_only_those_fields() {
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::packet::play::GameMode;
    use mc_bamboo_storage::player_data::PlayerData;

    let world_spawn = crate::world_state::RespawnData::of(
        mc_bamboo_core::DimId::Overworld,
        BlockPos::new(8, -60, 8),
        90.0,
        30.0,
    );
    let join = |data: Option<Vec<u8>>| {
        let mut server = Harness::new(8);
        server.set_spawn(world_spawn);
        server.world.master.global.state_mut().default_game_mode = GameMode::Adventure;
        let client = server.join_uuid_with_data("Broken", Uuid::from_u128(0xbad), data);
        for _ in 0..3 {
            server.tick();
        }
        let player = &server.region().players[&client.id];
        (
            player.position(),
            [player.yaw, player.pitch],
            player.game_mode,
            player.experience.level,
        )
    };
    let saved = PlayerData {
        position: [101.3, -59.75, 202.8],
        rotation: [45.0, 20.0],
        game_type: 1,
        xp_level: 7,
        ..PlayerData::default()
    };
    let Tag::Compound(mut root) = saved.encode() else {
        panic!("player data encodes to a compound");
    };
    root.retain(|(key, _)| !matches!(key.as_str(), "Pos" | "Rotation" | "playerGameType"));
    root.push(("Pos".to_owned(), Tag::String("101,-60,202".to_owned())));
    root.push(("Rotation".to_owned(), Tag::Compound(Vec::new())));
    root.push(("playerGameType".to_owned(), Tag::String("1".to_owned())));
    let bytes =
        mc_bamboo_nbt::write_compressed("", &Tag::Compound(root), mc_bamboo_nbt::Compression::Gzip)
            .unwrap();
    let (fresh_position, ..) = join(None);
    let (position, rotation, game_mode, level) = join(Some(bytes));
    assert_eq!(position, fresh_position, "lands where a new player lands");
    assert_eq!(rotation, [90.0, 30.0], "the world spawn's angles");
    assert_eq!(
        game_mode,
        GameMode::Adventure,
        "the server default game mode"
    );
    assert_eq!(level, 7, "the rest of the file still reads");
}

/// 创造模式飞着下线：`Player.readAdditionalSaveData` 的 `abilities.loadSaveData` 读回
/// `flying`，之后 `GameType.updatePlayerAbilities`（创造模式不碰 `flying`）照游戏模式重设
/// 其余几项，所以重进时能力包是 0x0f（无敌、在飞、能飞、瞬间建造），服务端也在飞；生存模式
/// 的存档就算写着在飞也被清掉。再存盘时 `flying` 照实写回。
///
/// Logging out while flying in creative: `abilities.loadSaveData` in
/// `Player.readAdditionalSaveData` reads `flying` back and `GameType.updatePlayerAbilities`
/// (which leaves `flying` alone in creative) resets the rest by game mode, so the join
/// abilities packet is 0x0f (invulnerable, flying, may fly, instabuild) and the server
/// agrees; a survival save that claims flying is grounded. Saving again writes `flying`.
#[test]
fn a_creative_player_who_left_flying_rejoins_flying() {
    use mc_bamboo_storage::player_data::PlayerData;

    for (game_type, flags, flying) in [(1, 0x0f_u8, true), (0, 0x00_u8, false)] {
        let mut server = Harness::new(8);
        let mut saved = PlayerData {
            position: [8.5, -60.0, 8.5],
            game_type,
            ..PlayerData::default()
        };
        saved.abilities.flying = true;
        let bytes = saved.to_gzip().unwrap();
        let client = server.join_uuid_with_data("Flyer", Uuid::from_u128(0xf1e5), Some(bytes));
        server.tick();
        let frames = client.take_frames();
        let abilities = frames_with_id(&frames, clientbound::PLAYER_ABILITIES);
        assert_eq!(abilities.len(), 1);
        assert_eq!(abilities[0].body[0], flags, "game type {game_type}");
        let player = &server.region().players[&client.id];
        assert_eq!(player.sync.flying, flying, "game type {game_type}");
        let resaved = crate::player_save::runtime_player_data(player);
        assert_eq!(resaved.abilities.flying, flying, "game type {game_type}");
    }
}

#[test]
fn old_player_spawn_preserves_fractional_position_across_chunk_boundaries() {
    let mut server = Harness::new(2);
    let saved = mc_bamboo_storage::player_data::PlayerData {
        position: [-16.125, -59.5, 31.9375],
        ..Default::default()
    };
    let client = server.join_uuid_with_data(
        "OldTimer",
        Uuid::from_u128(0xface),
        Some(saved.to_gzip().unwrap()),
    );
    server.tick();
    let frames = client.take_frames();
    let positions = frames_with_id(&frames, clientbound::PLAYER_POSITION);
    assert_eq!(positions.len(), 1);
    let mut r = Reader::new(&positions[0].body);
    r.varint().unwrap();
    let expect = Vec3::new(-16.125, -59.5, 31.9375);
    assert_eq!(
        Vec3::new(r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()),
        expect
    );
    assert_eq!(server.player(&client).position(), expect);
    let centers = frames_with_id(&frames, clientbound::SET_CHUNK_CACHE_CENTER);
    assert_eq!(centers.len(), 1);
    let mut r = Reader::new(&centers[0].body);
    assert_eq!((r.varint().unwrap(), r.varint().unwrap()), (-2, 1));
}

#[test]
fn second_player_gets_the_roster_first_and_the_others_get_the_new_player() {
    let mut server = Harness::new(8);
    let first = server.join_and_settle("Alice");
    first.take_frames();

    let second = server.join("Bob");
    server.tick();

    let frames = second.take_frames();
    let ids: Vec<i32> = frames.iter().take(13).map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::LOGIN,
            clientbound::CHANGE_DIFFICULTY,
            clientbound::PLAYER_ABILITIES,
            clientbound::SET_HELD_SLOT,
            clientbound::UPDATE_RECIPES,
            clientbound::ENTITY_EVENT,
            clientbound::COMMANDS,
            clientbound::RECIPE_BOOK_SETTINGS,
            clientbound::RECIPE_BOOK_ADD,
            clientbound::PLAYER_POSITION,
            clientbound::PLAYER_INFO_UPDATE,
            clientbound::PLAYER_INFO_UPDATE,
            clientbound::SET_ENTITY_DATA,
        ]
    );
    // 已有的玩家先发给新玩家，然后才是它自己，两次都是全部 8 个动作。
    // 难度包、手持槽位、配方同步表、权限事件/命令树和初始配方书插在能力包和传送前后，
    // 所以名单从第 11 个包开始。
    //
    // The difficulty packet, the held slot, recipe sync tables, permission event, command
    // tree and the initial recipe book come before the roster, so it starts at the
    // eleventh packet.
    for (frame, uuid) in [(&frames[10], first.uuid), (&frames[11], second.uuid)] {
        assert_eq!(frame.body[..2], [0xff, 0x01]);
        assert_eq!(frame.body[2..18], *uuid.as_bytes());
    }

    let others = first.take_frames();
    // 后面是配对的 bundle，由 `entity_sync` 的测试检查。
    let ids: Vec<i32> = others.iter().take(2).map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [clientbound::PLAYER_INFO_UPDATE, clientbound::SYSTEM_CHAT]
    );
    assert_eq!(others[0].body[2..18], *second.uuid.as_bytes());

    let name = crate::player_death::victim_component("Bob", *second.uuid.as_bytes());
    let joined =
        Component::translate("multiplayer.player.joined", [name.into()]).color(Color::Yellow);
    let expected = encode_frames(&mc_bamboo_protocol::packet::play::SystemChat {
        content: &joined,
        overlay: false,
    });
    assert_eq!(others[1].body, body_of(expected));
}

#[test]
fn everyone_online_arrives_in_one_tab_list_packet() {
    let mut server = Harness::new(8);
    let first = server.join_and_settle("Alice");
    let second = server.join_and_settle("Bob");

    let third = server.join("Carol");
    server.tick();

    let frames = third.take_frames();
    let updates = frames_with_id(&frames, clientbound::PLAYER_INFO_UPDATE);
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0].body[..2], [0xff, 0x02]);
    assert_eq!(updates[0].body[2..18], *first.uuid.as_bytes());
    assert!(
        updates[0]
            .body
            .windows(16)
            .any(|part| part == second.uuid.as_bytes())
    );
    assert_eq!(updates[1].body[..2], [0xff, 0x01]);
    assert_eq!(updates[1].body[2..18], *third.uuid.as_bytes());
}

#[test]
fn joining_player_does_not_get_its_own_join_message() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");

    server.tick();

    assert!(frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT).is_empty());
}

#[test]
fn login_uses_the_clamped_server_view_distance() {
    for (configured, expected) in [(0, 2), (1, 2), (8, 8), (32, 32), (99, 32)] {
        let mut server = Harness::new(configured);
        let client = server.join_with("Kitten", client_requesting(127));
        server.tick();

        let frames = client.take_frames();
        let login = &frames[0];
        let mut reader = Reader::new(&login.body);
        reader.i32().unwrap(); // 实体 ID
        reader.bool().unwrap(); // 极限模式
        // 维度表：三个维度一直存在（多维度设计稿第 14 节）。
        // The dimension list: all three dimensions always exist.
        assert_eq!(reader.varint(), Ok(3), "维度个数");
        for _ in 0..3 {
            reader.string(32767).unwrap();
        }
        reader.varint().unwrap(); // 最大玩家数
        assert_eq!(reader.varint(), Ok(expected), "configured {configured}");
    }
}

#[test]
fn login_sends_saved_spawn_info() {
    let mut server = Harness::new(8);
    let death = BlockPos::new(-349, 78, 521);
    let saved = mc_bamboo_storage::player_data::PlayerData {
        game_type: 1,
        previous_game_type: Some(2),
        last_death_location: Some(("minecraft:the_end".into(), [death.x, death.y, death.z])),
        portal_cooldown: 173,
        ..Default::default()
    };
    let client = server.join_uuid_with_data(
        "Explorer",
        Uuid::from_u128(19),
        Some(saved.to_gzip().unwrap()),
    );
    server.tick();
    let frames = client.take_frames();
    let login = frames_with_id(&frames, clientbound::LOGIN);
    assert_eq!(login.len(), 1);
    let mut r = Reader::new(&login[0].body);
    r.i32().unwrap();
    r.bool().unwrap();
    for _ in 0..r.varint().unwrap() {
        r.string(32767).unwrap();
    }
    for _ in 0..3 {
        r.varint().unwrap();
    }
    r.bytes(3).unwrap();
    r.varint().unwrap();
    r.string(32767).unwrap();
    r.i64().unwrap();
    assert_eq!(r.varint(), Ok(1));
    assert_eq!(r.varint(), Ok(3));
    r.bytes(2).unwrap();
    assert_eq!(r.bool(), Ok(true));
    assert_eq!(r.string(32767).unwrap(), "minecraft:the_end");
    assert_eq!(r.i64(), Ok(death.pack()));
    assert_eq!(r.varint(), Ok(173));
}

/// 官方 `PlayerList.placeNewPlayer`：进服的 login 包里 `showDeathScreen` 是
/// `!IMMEDIATE_RESPAWN`；规则只通知客户端，不让服务端自己重生。
///
/// Vanilla `PlayerList.placeNewPlayer`: the login packet's `showDeathScreen`
/// is `!IMMEDIATE_RESPAWN`. The rule only notifies the client; the server
/// never respawns on its own.
#[test]
fn login_reports_the_immediate_respawn_rule_as_show_death_screen() {
    for (immediate, show_death_screen) in [(false, true), (true, false)] {
        let mut server = Harness::new(8);
        let _ = server.world.master.global.rules_mut().assign(
            mc_bamboo_data::gamerules::IMMEDIATE_RESPAWN,
            if immediate { "true" } else { "false" },
        );
        server.world.publish_global();
        let client = server.join("Kitten");
        server.tick();

        let frames = client.take_frames();
        let login = frames_with_id(&frames, clientbound::LOGIN);
        assert_eq!(login.len(), 1);
        let mut reader = Reader::new(&login[0].body);
        reader.i32().unwrap(); // 实体 ID
        reader.bool().unwrap(); // 极限模式
        // 维度表：三个维度一直存在（多维度设计稿第 14 节）。
        // The dimension list: all three dimensions always exist.
        assert_eq!(reader.varint(), Ok(3), "维度个数");
        for _ in 0..3 {
            reader.string(32767).unwrap();
        }
        reader.varint().unwrap(); // 最大玩家数
        reader.varint().unwrap(); // 视距
        reader.varint().unwrap(); // 模拟距离
        reader.bool().unwrap(); // 隐藏调试信息
        assert_eq!(
            reader.bool(),
            Ok(show_death_screen),
            "immediate_respawn={immediate}"
        );
    }
}

/// 官方 `placeNewPlayer` 把 `limited_crafting` 写进登录包的 `doLimitedCrafting`。
///
/// Official `placeNewPlayer` writes `limited_crafting` into the login's
/// `doLimitedCrafting`.
#[test]
fn login_reports_the_limited_crafting_rule() {
    for limited in [false, true] {
        let mut server = Harness::new(8);
        let _ = server.world.master.global.rules_mut().assign(
            mc_bamboo_data::gamerules::LIMITED_CRAFTING,
            if limited { "true" } else { "false" },
        );
        server.world.publish_global();
        let client = server.join("Kitten");
        server.tick();

        let frames = client.take_frames();
        let login = frames_with_id(&frames, clientbound::LOGIN);
        let mut reader = Reader::new(&login[0].body);
        reader.i32().unwrap();
        reader.bool().unwrap();
        for _ in 0..reader.varint().unwrap() {
            reader.string(32767).unwrap();
        }
        for _ in 0..3 {
            reader.varint().unwrap();
        }
        reader.bool().unwrap(); // 隐藏调试信息
        reader.bool().unwrap(); // 显示死亡画面
        assert_eq!(reader.bool(), Ok(limited));
    }
}

/// 官方 `placeNewPlayer` 把 `reduced_debug_info` 写进登录包的 `reducedDebugInfo`。
///
/// Official `placeNewPlayer` writes `reduced_debug_info` into the login's
/// `reducedDebugInfo`.
#[test]
fn login_reports_the_reduced_debug_info_rule() {
    for reduced in [false, true] {
        let mut server = Harness::new(8);
        let _ = server.world.master.global.rules_mut().assign(
            mc_bamboo_data::gamerules::REDUCED_DEBUG_INFO,
            if reduced { "true" } else { "false" },
        );
        server.world.publish_global();
        let client = server.join("Kitten");
        server.tick();

        let frames = client.take_frames();
        let login = frames_with_id(&frames, clientbound::LOGIN);
        let mut reader = Reader::new(&login[0].body);
        reader.i32().unwrap();
        reader.bool().unwrap();
        for _ in 0..reader.varint().unwrap() {
            reader.string(32767).unwrap();
        }
        for _ in 0..3 {
            reader.varint().unwrap();
        }
        assert_eq!(reader.bool(), Ok(reduced), "reduced_debug_info={reduced}");
    }
}

/// 官方 `MinecraftServer.onGameRuleChanged`：`reduced_debug_info` 改了以后，每名玩家收到
/// 关于自己的实体事件，开是 22、关是 23；值没变（`not_set`）不发。
///
/// Vanilla `MinecraftServer.onGameRuleChanged`: once `reduced_debug_info` changes, every
/// player gets an entity event about themselves, 22 for on and 23 for off; an unchanged
/// value (`not_set`) sends nothing.
#[test]
fn changing_reduced_debug_info_sends_each_player_its_entity_event() {
    let mut server = Harness::new(8);
    let op = server.join("Op");
    let other = server.join("Other");
    server.tick();
    server
        .world
        .islands
        .region
        .players
        .get_mut(&op.id)
        .unwrap()
        .permission_level = 4;
    op.take_frames();
    other.take_frames();
    let events = |client: &Client| -> Vec<Vec<u8>> {
        frames_with_id(&client.take_frames(), clientbound::ENTITY_EVENT)
            .iter()
            .map(|frame| frame.body.clone())
            .collect()
    };
    let own = |client: &Client, event: u8| {
        let mut body = client.id.0.to_be_bytes().to_vec();
        body.push(event);
        body
    };
    for (value, event) in [("true", 22), ("false", 23)] {
        server.request(
            &op,
            PlayRequest::unsigned_command(format!("gamerule reduced_debug_info {value}")),
        );
        server.tick();
        assert!(events(&op).contains(&own(&op, event)), "{value}");
        assert!(events(&other).contains(&own(&other, event)), "{value}");
    }
    server.request(
        &op,
        PlayRequest::unsigned_command("gamerule reduced_debug_info false"),
    );
    server.tick();
    assert!(!events(&other).contains(&own(&other, 23)));
}

#[test]
fn own_entity_data_comes_from_the_client_information() {
    let mut server = Harness::new(8);
    server.next_id = 7;
    let client = server.join_with("Kitten", client_requesting(2));

    server.tick();

    let frames = client.take_frames();
    let data = frames_with_id(&frames, clientbound::SET_ENTITY_DATA)[0];
    // 实体 7，index 15 左手，index 16 全部外层。
    assert_eq!(data.body, [0x07, 0x0f, 0x2a, 0x00, 0x10, 0x00, 0x7f, 0xff]);
}

#[test]
fn first_batch_is_exactly_the_five_by_five_around_the_spawn() {
    let mut server = Harness::new(8);
    let client = server.join_with("Kitten", client_requesting(8));

    server.tick();
    // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
    // Under the detached drive chunks arrive one tick late (island plan step 6).
    server.deliver_posted();

    let frames = client.take_frames();
    let chunks: BTreeSet<ChunkPos> = received_chunks(&frames).into_iter().collect();
    let expected: BTreeSet<ChunkPos> = (-2..=2)
        .flat_map(|x| (-2..=2).map(move |z| ChunkPos::new(x, z)))
        .collect();
    assert_eq!(chunks, expected);
    assert_eq!(received_chunks(&frames)[0], ChunkPos::new(0, 0));

    let finished = frames_with_id(&frames, clientbound::CHUNK_BATCH_FINISHED);
    assert_eq!(finished[0].body, [25]);
}

#[test]
fn loading_a_sleeping_player_vacates_the_saved_bed_before_the_first_teleport() {
    use mc_bamboo_blocks::{BlockState, state::OCCUPIED};

    let (mut source, sleeper, foot, head) = sleep_scene();
    let region = &mut source.world.islands.region;
    let player = region.players.get_mut(&sleeper.id).unwrap();
    player.sleep.as_mut().unwrap().counter = 37;
    let uuid = player.uuid;
    let data = crate::player_save::runtime_player_data(player);
    assert_eq!(data.sleep_timer, 37);
    let bytes = data.to_gzip().unwrap();
    let loaded = mc_bamboo_storage::player_data::PlayerData::from_gzip(&bytes).unwrap();
    assert_eq!(loaded.sleeping_pos, Some([head.x, head.y, head.z]));

    let mut server = Harness::new_one_island(8);
    let observer = server.join_uuid("Observer", Uuid::from_u128(0xbee));
    server.receive_all_chunks(&observer);
    for dx in -1..=1 {
        for dz in -1..=1 {
            server.world.islands.region.chunks.set_block(
                BlockPos::new(head.x + dx, head.y - 1, head.z + dz),
                mc_bamboo_data::blocks::STONE,
            );
        }
    }
    for pos in [foot, head] {
        let state = region.chunks.block(pos).unwrap();
        assert!(server.world.islands.region.chunks.set_block(pos, state));
    }
    let client = server.join_uuid_with_data("Sleeper", uuid, Some(bytes));
    server.tick();
    let region = &server.world.islands.region;
    let player = &region.players[&client.id];
    assert!(player.sleep.is_none());
    assert_eq!(player.sleep_timer(), 0);
    assert_ne!(
        mc_bamboo_core::BlockPos::containing(player.position()),
        head
    );
    assert!(!BlockState(region.chunks.block(head).unwrap()).get(OCCUPIED));
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::PLAYER_POSITION).len(),
        1
    );
}

/// 夜里能睡觉的场景：完整的床、站在床尾的玩家、午夜 + 雷暴，还没点床。
///
/// A night to sleep in: a whole bed, a player at its foot, midnight and thunder; the bed
/// is not clicked yet.
pub(super) fn bed_scene() -> (Harness, Client, BlockPos, BlockPos) {
    use mc_bamboo_blocks::{BlockState, state::BED_PART, state::BedPart};
    use mc_bamboo_core::Vec3;

    let mut server = Harness::new_one_island(8);
    let client = server.join_and_settle("Kitten");
    let foot = BlockPos::new(8, -59, 8);
    let head = foot.south();
    let bed = BlockState(mc_bamboo_data::blocks::RED_BED)
        .with(mc_bamboo_blocks::state::HORIZONTAL_FACING, Direction::South);
    server.world.islands.region.chunks.set_block(foot, bed.0);
    server
        .world
        .islands
        .region
        .chunks
        .set_block(head, bed.with(BED_PART, BedPart::Head).0);
    let region = &mut server.world.islands.region;
    if let Some(player) = region.players.get_mut(&client.id) {
        player.set_position(&mut region.player_grid, Vec3::new(8.5, -59.0, 8.5));
    }
    {
        let global = &mut server.world.master.global;
        global
            .clock_named_mut("minecraft:overworld")
            .unwrap()
            .total_ticks = 18_000;
        let weather = &mut global.state_mut().weather;
        weather.raining = true;
        weather.thundering = true;
        weather.rain_level = 1.0;
        weather.o_rain_level = 1.0;
        weather.thunder_level = 1.0;
        weather.o_thunder_level = 1.0;
    }
    server.world.publish_global();
    assert!(
        server.world.master.global.sky_darken() >= 4,
        "夜里天色要够暗"
    );
    client.take_frames();
    (server, client, foot, head)
}

/// 点了床、已经睡着的 [`bed_scene`]。
fn sleep_scene() -> (Harness, Client, BlockPos, BlockPos) {
    let (mut server, client, foot, head) = bed_scene();
    crate::interaction::on_use_item_on(
        &mut server.world.islands.region,
        client.id,
        crate::interaction::UseItemOn {
            hand: Hand::Main,
            pos: foot,
            face: Direction::Up,
            cursor: (0.5, 0.5, 0.5),
            inside: false,
            sequence: 1,
        },
    );
    assert!(
        server.world.islands.region.players[&client.id]
            .sleep
            .is_some(),
        "玩家应该睡着了"
    );
    client.take_frames();
    (server, client, foot, head)
}

/// 午夜晴天、站在床尾，`prepare` 摆好怪物 / 改好模式之后右键床尾。
/// 返回玩家睡着没有，以及这次右键收到的包里有没有 `block.minecraft.bed.not_safe`。
fn try_sleep_with(prepare: impl FnOnce(&mut crate::region::Region, PlayerId)) -> (bool, bool) {
    use mc_bamboo_blocks::{BlockState, state::BED_PART, state::BedPart};
    use mc_bamboo_core::Vec3;

    let mut server = Harness::new_one_island(8);
    let client = server.join_and_settle("Kitten");
    let foot = BlockPos::new(8, -59, 8);
    let head = foot.south();
    let bed = BlockState(mc_bamboo_data::blocks::RED_BED)
        .with(mc_bamboo_blocks::state::HORIZONTAL_FACING, Direction::South);
    server.world.islands.region.chunks.set_block(foot, bed.0);
    server
        .world
        .islands
        .region
        .chunks
        .set_block(head, bed.with(BED_PART, BedPart::Head).0);
    let region = &mut server.world.islands.region;
    if let Some(player) = region.players.get_mut(&client.id) {
        player.set_position(&mut region.player_grid, Vec3::new(8.5, -59.0, 8.5));
    }
    server
        .world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .total_ticks = 18_000;
    server.world.publish_global();
    if let Some(player) = server.world.islands.region.players.get_mut(&client.id) {
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
    }
    prepare(&mut server.world.islands.region, client.id);
    client.take_frames();
    crate::interaction::on_use_item_on(
        &mut server.world.islands.region,
        client.id,
        crate::interaction::UseItemOn {
            hand: Hand::Main,
            pos: foot,
            face: Direction::Up,
            cursor: (0.5, 0.5, 0.5),
            inside: false,
            sequence: 1,
        },
    );
    server.world.islands.region.links.flush();
    let sleeping = server.world.islands.region.players[&client.id]
        .sleep
        .is_some();
    let needle = b"block.minecraft.bed.not_safe";
    let warned = client.take_frames().iter().any(|frame| {
        frame
            .body
            .windows(needle.len())
            .any(|window| window == needle)
    });
    (sleeping, warned)
}

/// 放一只僵尸；`dying` 时血量是 0（倒地动画里，还没被移除）。
fn place_zombie(region: &mut crate::region::Region, x: f64, y: f64, z: f64, dying: bool) -> i32 {
    let mut zombie = mc_bamboo_blocks::entity::Entity::zombie(mc_bamboo_core::Vec3::new(x, y, z));
    if dying && let Some(mob) = zombie.kind.mob_mut() {
        mob.health = 0.0;
    }
    region.entities.spawn(zombie)
}

/// `ServerPlayer.startSleepInBed`：床头底面中心 ±8 / ±5 / ±8 的盒里有怪物就睡不着，
/// 提示 `block.minecraft.bed.not_safe`。床头是 (8, -59, 9)，盒是 x、z 各 [0.5, 16.5]、
/// y [-64, -54]。
#[test]
fn a_zombie_near_the_bed_keeps_the_player_awake() {
    let (sleeping, warned) = try_sleep_with(|region, _| {
        place_zombie(region, 14.5, -60.0, 14.5, false);
    });
    assert!(!sleeping, "附近有僵尸不能睡");
    assert!(warned, "要提示 not_safe");
}

/// 倒地动画里的僵尸还在实体表里，官方的查询不看死活，照样挡着。
#[test]
fn a_dying_zombie_still_counts() {
    let (sleeping, warned) = try_sleep_with(|region, _| {
        place_zombie(region, 14.5, -60.0, 14.5, true);
    });
    assert!(!sleeping && warned, "倒地的僵尸也挡着");
}

/// 盒外的僵尸（碰撞箱离盒的 x 上界还差 0.2）、已经被移除的僵尸都不挡；
/// 创造模式不查怪物。
#[test]
fn zombies_outside_the_box_removed_or_ignored_in_creative_do_not_block_sleep() {
    // 僵尸宽 0.6：中心 17.1 时碰撞箱从 16.8 起，和盒的 16.5 不相交。
    let (sleeping, warned) = try_sleep_with(|region, _| {
        place_zombie(region, 17.1, -60.0, 9.5, false);
    });
    assert!(sleeping && !warned, "盒外的僵尸不挡");
    // 碰撞箱刚好压进盒里 0.1 就挡。
    let (sleeping, _) = try_sleep_with(|region, _| {
        place_zombie(region, 16.7, -60.0, 9.5, false);
    });
    assert!(!sleeping, "碰撞箱和盒相交就挡");
    let (sleeping, warned) = try_sleep_with(|region, _| {
        let uid = place_zombie(region, 14.5, -60.0, 14.5, false);
        region.entities.remove(uid);
    });
    assert!(sleeping && !warned, "移除之后不挡");
    let (sleeping, warned) = try_sleep_with(|region, id| {
        place_zombie(region, 14.5, -60.0, 14.5, false);
        if let Some(player) = region.players.get_mut(&id) {
            player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Creative;
        }
    });
    assert!(sleeping && !warned, "创造模式不查怪物");
    // 牛不是怪物。
    let (sleeping, _) = try_sleep_with(|region, _| {
        region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(14.5, -60.0, 14.5),
        ));
    });
    assert!(sleeping, "牛不挡");
}

/// `ZombifiedPiglin.isPreventingPlayerRest` 是 `isAngryAt(player)`：不生气的不挡，恨别人的
/// 不挡，只有恨着这个玩家的才挡。
///
/// `ZombifiedPiglin.isPreventingPlayerRest` is `isAngryAt(player)`: calm ones and ones
/// angry at somebody else do not block, only one angry at this player does.
#[test]
fn zombified_piglins_only_keep_their_enemy_awake() {
    fn place(region: &mut crate::region::Region, anger: Option<[u8; 16]>) {
        let mut piglin = mc_bamboo_blocks::entity::Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::ZombifiedPiglin,
            mc_bamboo_core::Vec3::new(14.5, -60.0, 14.5),
        );
        if let Some(mob) = piglin.kind.mob_mut() {
            mob.anger.target = anger;
            mob.anger.end_time = 1_000_000;
        }
        region.entities.spawn(piglin);
    }
    let (sleeping, warned) = try_sleep_with(|region, _| place(region, None));
    assert!(sleeping && !warned, "不生气的僵尸猪灵不挡");
    let (sleeping, warned) = try_sleep_with(|region, _| place(region, Some([7; 16])));
    assert!(sleeping && !warned, "恨别人的僵尸猪灵不挡");
    let (sleeping, warned) = try_sleep_with(|region, id| {
        let uuid = *region.players[&id].uuid.as_bytes();
        place(region, Some(uuid));
    });
    assert!(!sleeping && warned, "恨这个玩家的僵尸猪灵挡着");
}

/// 逐刻记录跳早的那一刻：时钟跳到多少、哪一刻发醒来包和时钟同步包。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SleepTrace {
    /// 时钟从夜里跳到清晨的刻号。
    clock_jump_tick: Option<i64>,
    /// 跳到的主世界时钟刻。
    clock_jump_to: i64,
    /// 发出站姿 `set_entity_data` 的刻号。
    wake_pose_tick: Option<i64>,
    /// 发出带主世界时钟的 `set_time` 的刻号（周期同步是空表，不算）。
    clock_sync_tick: Option<i64>,
}

fn sleep_trace(server: &mut Harness, client: &Client, ticks: usize) -> SleepTrace {
    let mut trace = SleepTrace::default();
    let mut last_clock = server.world.master.global.clocks()[0].1.total_ticks;
    let mut was_sleeping = server
        .world
        .islands
        .region
        .players
        .get(&client.id)
        .is_some_and(|player| player.sleep.is_some());
    for _ in 0..ticks {
        let before = server.world.master.global.time().0;
        server.tick();
        let clock = server.world.master.global.clocks()[0].1.total_ticks;
        let expected = last_clock + 1;
        if clock != expected && trace.clock_jump_tick.is_none() {
            trace.clock_jump_tick = Some(before);
            trace.clock_jump_to = clock;
        }
        let sleeping = server
            .world
            .islands
            .region
            .players
            .get(&client.id)
            .is_some_and(|player| player.sleep.is_some());
        let woke = was_sleeping && !sleeping;
        was_sleeping = sleeping;
        let frames = client.take_frames();
        if woke && trace.wake_pose_tick.is_none() {
            trace.wake_pose_tick = Some(before);
            assert!(
                frames
                    .iter()
                    .any(|frame| frame.id == clientbound::SET_ENTITY_DATA),
                "醒来的这一刻要发站姿元数据: tick {before}"
            );
            assert!(
                frames
                    .iter()
                    .any(|frame| frame.id == clientbound::PLAYER_POSITION),
                "醒来的这一刻要发传送包: tick {before}"
            );
        }
        if trace.clock_sync_tick.is_none() {
            for frame in &frames {
                if frame.id == clientbound::SET_TIME {
                    let mut reader = Reader::new(&frame.body);
                    let _game_time = reader.i64().expect("set_time 的 gameTime");
                    if reader.varint().unwrap_or(0) > 0 {
                        trace.clock_sync_tick = Some(before);
                        break;
                    }
                }
            }
        }
        last_clock = clock;
    }
    trace
}

/// 夜里右键床：床被占、玩家睡姿、第二天跳早并清天气。
#[test]
fn sleeping_through_the_night_advances_the_clock_and_clears_weather() {
    use mc_bamboo_blocks::{BlockState, state::OCCUPIED};

    let (mut server, _client, _foot, head) = sleep_scene();
    let region = &server.world.islands.region;
    assert!(
        region
            .chunks
            .block(head)
            .is_some_and(|s| BlockState(s).get(OCCUPIED))
    );
    assert!(
        region.players[&PlayerId(1)].sleep.is_some(),
        "玩家应该睡着了"
    );
    assert!(
        region.players[&PlayerId(1)].sync.sleeping,
        "睡姿应该是 SLEEPING"
    );

    // 逐刻推进睡眠计数，够了人数就跳到早上、清天气、叫醒所有人。
    for _ in 0..101 {
        server.tick();
    }
    let global = &server.world.master.global;
    // 跳早之后时钟照官方继续走，所以这里只要求它落在刚过 0 刻的清晨。
    assert!(
        global.clocks()[0].1.total_ticks.rem_euclid(24_000) < 5,
        "跳到 0 刻（早上）之后照常推进: {}",
        global.clocks()[0].1.total_ticks
    );
    assert!(!global.state().weather.raining);
    assert!(!global.state().weather.thundering);
    let region = &server.world.islands.region;
    assert!(region.players[&PlayerId(1)].sleep.is_none(), "所有人醒来");
    assert!(!region.players[&PlayerId(1)].sync.sleeping);
    assert!(
        !region
            .chunks
            .block(head)
            .is_some_and(|s| BlockState(s).get(OCCUPIED)),
        "床的 occupied 清掉"
    );
}

/// 跳早在主控每刻开头（天气之后、岛开跑之前）决定：逐刻比跳的时刻、
/// 跳到的刻数、醒来包和时钟同步包都在同一刻。把决定推迟一刻的改坏必须被抓到。
#[test]
fn sleep_skip_happens_at_the_official_tick() {
    let (mut server, client, _foot, _head) = sleep_scene();
    let official = sleep_trace(&mut server, &client, 105);
    assert!(
        official.clock_jump_tick.is_some(),
        "熟睡人数够了应该跳早: {official:?}"
    );
    assert_eq!(
        official.clock_jump_tick, official.clock_sync_tick,
        "时钟同步包必须和跳时间同一刻: {official:?}"
    );
    assert_eq!(
        official.clock_jump_tick, official.wake_pose_tick,
        "醒来（站姿 / 传送包）必须和跳时间同一刻: {official:?}"
    );
    assert_eq!(
        official.clock_jump_to.rem_euclid(24_000),
        0,
        "跳到 wake_up_from_sleep 标记: {official:?}"
    );

    // 改坏：把第一次跳早决定推迟一刻，逐刻记录应该整体晚一刻。
    let (mut broken, broken_client, _foot, _head) = sleep_scene();
    broken.world.master.sleep_break_late = true;
    let late = sleep_trace(&mut broken, &broken_client, 106);
    assert_eq!(
        late.clock_jump_tick,
        official.clock_jump_tick.map(|tick| tick + 1),
        "改坏后跳早必须晚一刻: official {official:?}, broken {late:?}"
    );
    assert_eq!(
        late.clock_sync_tick,
        official.clock_sync_tick.map(|tick| tick + 1),
        "改坏后时钟同步包也要晚一刻: {late:?}"
    );
    assert_eq!(
        late.wake_pose_tick,
        official.wake_pose_tick.map(|tick| tick + 1),
        "改坏后醒来包也要晚一刻: {late:?}"
    );
}

/// 官方 `ServerLevel.tick` 的两个独立规则：`advance_time` 为假时不跳时间，
/// `advance_weather` 为假时不清天气，但 `wakeUpAllPlayers` 无条件发生。
#[test]
fn sleep_skip_rules_are_independent() {
    let (mut server, _client, _foot, _head) = sleep_scene();
    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::ADVANCE_TIME, "false");
    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::ADVANCE_WEATHER, "false");
    server.world.publish_global();
    for _ in 0..105 {
        server.tick();
    }
    let global = &server.world.master.global;
    assert_eq!(
        global.clocks()[0].1.total_ticks,
        18_000,
        "advance_time 为假时时钟不动"
    );
    assert!(
        global.state().weather.raining,
        "advance_weather 为假时天气不清"
    );
    assert!(
        server.world.islands.region.players[&PlayerId(1)]
            .sleep
            .is_none(),
        "wakeUpAllPlayers 无条件发生"
    );
}

/// 官方周期同步：每 20 刻一个空时钟表、只带 `gameTime` 的 `set_time`，
/// 包里的游戏时间是这一刻 `tickTime` 加一之前的值。
#[test]
fn periodic_time_sync_carries_the_game_time_before_this_tick() {
    use mc_bamboo_protocol::codec::Reader;

    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    let start = server.world.master.global.time().0;
    client.take_frames();
    // 跑到下一个 `tickCount % 20 == 0`。
    let due = start.div_euclid(20) * 20 + 20;
    while server.world.master.global.time().0 < due {
        server.tick();
    }
    let frames = client.take_frames();
    let syncs: Vec<_> = frames
        .iter()
        .filter(|frame| frame.id == clientbound::SET_TIME)
        .collect();
    assert_eq!(syncs.len(), 1, "每 20 刻一次周期同步: {frames:?}");
    let mut reader = Reader::new(&syncs[0].body);
    assert_eq!(reader.i64().unwrap(), due - 1, "包里的游戏时间");
    assert_eq!(reader.varint().unwrap(), 0, "时钟表是空的");
    assert!(reader.rest().is_empty());
}

/// 官方 `tickCount` 每次开服从 0 数起，和 `level.dat` 的 `Time` 无关：
/// 读档开服时第一个周期时间同步包必须出现在开服后第 20 刻，
/// 包里是当时的 `gameTime`。把判断改回按 `gameTime` 的旧做法会被改坏确认抓到。
#[test]
fn periodic_time_sync_uses_since_launch_ticks_not_saved_game_time() {
    use mc_bamboo_protocol::codec::Reader;
    use mc_bamboo_storage::{level_dat::LevelData, world_dir::WorldDir};

    const SAVED_TIME: i64 = 12_345;

    /// 收到第一个空时钟表的 `set_time` 时，返回 (开服后的刻数, 包里的 gameTime)。
    fn first_sync(break_by_game_time: bool) -> Option<(i32, i64)> {
        let tmp = D6TempDir::new("time-sync-phase");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        mc_bamboo_storage::world_dir::save_level_data(
            &dir,
            &LevelData {
                time: SAVED_TIME,
                ..LevelData::default()
            },
        )
        .unwrap();
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        assert_eq!(
            server.world.master.global.time().0,
            SAVED_TIME,
            "gameTime 要从 level.dat 的 Time 接着走"
        );
        server.world.master.global.time_sync_break_by_game_time = break_by_game_time;
        let client = server.join("Kitten");
        server.tick();
        client.take_frames();
        for _ in 2..=40 {
            server.tick();
            for frame in client.take_frames() {
                if frame.id != clientbound::SET_TIME {
                    continue;
                }
                let mut reader = Reader::new(&frame.body);
                let game_time = reader.i64().expect("set_time 的 gameTime");
                if reader.varint().unwrap_or(-1) == 0 {
                    return Some((server.world.master.global.server_ticks(), game_time));
                }
            }
        }
        None
    }

    let official = first_sync(false).expect("开服后 20 刻内要有周期时间同步包");
    assert_eq!(official.0, 20, "第一个周期包在开服后第 20 刻: {official:?}");
    assert_eq!(
        official.1,
        SAVED_TIME + 19,
        "包里是这一刻 tickTime 加一之前的 gameTime: {official:?}"
    );

    // 改坏：按 `gameTime` 判断会让第一个周期包提前到第 15 刻。
    let broken = first_sync(true).expect("改坏后仍会发周期包");
    assert_ne!(broken.0, 20, "按 gameTime 的相位和开服刻数不同: {broken:?}");
    assert_eq!(broken.0, 15, "12345 + tick 是 20 的倍数时提前到 15 刻");
}

/// 多岛时每个岛读的都是同一份全局时间和天气算出的天色。
#[test]
fn every_island_reads_the_same_sky_darken() {
    use crate::island_partition::SectionPos;

    let mut server = Harness::new_loaded(8);
    let origin = SectionPos::new(64, 64);
    server.world.islands.ensure(1, origin);
    server
        .world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .total_ticks = 18_000;
    let weather = &mut server.world.master.global.state_mut().weather;
    weather.o_rain_level = 1.0;
    weather.rain_level = 1.0;
    weather.o_thunder_level = 1.0;
    weather.thunder_level = 1.0;
    server.world.publish_global();
    let expected = server.world.master.global.sky_darken();
    assert!(expected > 0, "夜晚雷暴要变暗");
    for island in server.world.islands.iter_mut() {
        assert_eq!(island.region.global.sky_darken, expected);
        let (level, _) = island.region.block_level();
        assert_eq!(
            mc_bamboo_blocks::Level::sky_darken(&level),
            expected,
            "精确模式的方块世界读同一份值"
        );
    }
}

#[test]
fn no_more_chunks_without_an_acknowledgement() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
    // Under the detached drive chunks arrive one tick late (island plan step 6).
    server.deliver_posted();
    client.take_frames();

    for _ in 0..50 {
        server.tick();
    }

    // 官方每 20 刻发一次空的 `set_time`，这里只该有周期性时间同步。
    // Vanilla sends an empty `set_time` every 20 ticks; only those periodic
    // time syncs may remain.
    let frames = client.take_frames();
    assert!(
        frames.iter().all(|frame| frame.id == clientbound::SET_TIME),
        "只有周期时间包: {frames:?}"
    );
}

#[test]
fn batches_continue_after_chunk_batch_received() {
    let mut server = Harness::new(8);
    let client = server.join_with("Kitten", client_requesting(8));
    server.tick();
    client.take_frames();

    server.acknowledge_batch(&client, 3.5);
    server.tick();
    assert_eq!(received_chunks(&client.take_frames()).len(), 3);
    server.tick();
    assert_eq!(received_chunks(&client.take_frames()).len(), 3);

    server.acknowledge_batch(&client, 64.0);
    server.acknowledge_batch(&client, 64.0);
    server.tick();
    assert_eq!(received_chunks(&client.take_frames()).len(), 64);
}

#[test]
fn every_chunk_of_the_tracking_set_arrives_once() {
    for (requested, expected) in [(2, 49), (8, 329), (12, 329)] {
        let mut server = Harness::new(8);
        let client = server.join_with("Kitten", client_requesting(requested));

        let chunks = server.receive_all_chunks(&client);

        let unique: BTreeSet<ChunkPos> = chunks.iter().copied().collect();
        assert_eq!(chunks.len(), expected, "requested {requested}");
        assert_eq!(unique.len(), expected, "requested {requested}");
    }
}

#[test]
fn crossing_a_chunk_border_sends_center_then_forgets_then_new_chunks() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server.move_to(&client, 15.9, 8.0);
    server.tick();
    assert!(client.take_frames().is_empty());

    server.move_to(&client, 16.1, 8.0);
    server.tick();

    let frames = client.take_frames();
    let ids: Vec<i32> = frames.iter().map(|frame| frame.id).collect();
    let mut expected = vec![clientbound::SET_CHUNK_CACHE_CENTER];
    expected.extend([clientbound::FORGET_LEVEL_CHUNK; 7]);
    expected.push(clientbound::CHUNK_BATCH_START);
    expected.extend([clientbound::LEVEL_CHUNK_WITH_LIGHT; 7]);
    expected.push(clientbound::CHUNK_BATCH_FINISHED);
    assert_eq!(ids, expected);

    assert_eq!(frames[0].body, [0x01, 0x00]);
    // 线上 z 在前，x 在外层，z 升序。
    assert_eq!(
        frames[1].body,
        [0xff, 0xff, 0xff, 0xfd, 0xff, 0xff, 0xff, 0xfd]
    );
    assert_eq!(
        frames[7].body,
        [0x00, 0x00, 0x00, 0x03, 0xff, 0xff, 0xff, 0xfd]
    );
    // 新区块按到玩家的距离排序。
    let chunks = received_chunks(&frames);
    assert_eq!(chunks[0], ChunkPos::new(4, 0));
    let columns: BTreeSet<i32> = chunks.iter().map(|pos| pos.x).collect();
    assert_eq!(columns, BTreeSet::from([4]));
}

#[test]
fn moving_up_and_down_sends_nothing() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server.request(
        &client,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(SPAWN_X, -50.0, SPAWN_Z)),
            rotation: None,
            on_ground: false,
            horizontal_collision: false,
        },
    );
    server.tick();

    assert!(client.take_frames().is_empty());
}

#[test]
fn walking_before_the_chunks_arrived_drops_them_without_forgetting() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.confirm_teleport(&client);
    server.tick();
    // 分离驱动下区块晚一刻交付（岛的实施计划第 6 节第 6 步）。
    // Under the detached drive chunks arrive one tick late (island plan step 6).
    server.deliver_posted();
    client.take_frames();

    // 第一批确认之前就走远了：新视图和旧视图没有交集。
    server.move_to(&client, 1000.0, 1000.0);
    server.tick();

    let frames = client.take_frames();
    let forgotten = frames_with_id(&frames, clientbound::FORGET_LEVEL_CHUNK);
    assert_eq!(forgotten.len(), 25);
    assert_eq!(frames[0].id, clientbound::SET_CHUNK_CACHE_CENTER);
}

#[test]
fn stale_leave_is_ignored() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server
        .inbox
        .send(Inbound::Leave {
            player: PlayerId(999),
        })
        .unwrap();
    server.tick();

    assert!(client.take_frames().is_empty());
    assert_eq!(server.world.islands.region.players.len(), 1);
    assert!(!client.is_closed());
}

#[test]
fn second_leave_of_the_same_player_changes_nothing() {
    let mut server = Harness::new(8);
    let staying = server.join_and_settle("Alice");
    let leaving = server.join_and_settle("Bob");
    staying.take_frames();

    server.leave(&leaving);
    server.leave(&leaving);
    server.tick();

    let frames = staying.take_frames();
    assert_eq!(frames_with_id(&frames, clientbound::SYSTEM_CHAT).len(), 1);
    assert_eq!(
        frames_with_id(&frames, clientbound::PLAYER_INFO_REMOVE).len(),
        1
    );
}

#[test]
fn leave_tells_the_others_in_order() {
    let mut server = Harness::new(8);
    let staying = server.join_and_settle("Alice");
    let leaving = server.join_and_settle("Bob");
    staying.take_frames();

    server.leave(&leaving);
    server.tick();

    let frames = staying.take_frames();
    let ids: Vec<i32> = frames.iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::SYSTEM_CHAT,
            clientbound::REMOVE_ENTITIES,
            clientbound::PLAYER_INFO_REMOVE,
        ]
    );
    let name = crate::player_death::victim_component("Bob", *leaving.uuid.as_bytes());
    let left = Component::translate("multiplayer.player.left", [name.into()]).color(Color::Yellow);
    let expected = encode_frames(&mc_bamboo_protocol::packet::play::SystemChat {
        content: &left,
        overlay: false,
    });
    assert_eq!(frames[0].body, body_of(expected));
    assert_eq!(frames[2].body[0], 1);
    assert_eq!(frames[2].body[1..], *leaving.uuid.as_bytes());
    assert_eq!(server.world.islands.region.players.len(), 1);
}

#[test]
fn leave_before_reaching_the_world_sends_nothing() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    // 在 Configuration 里断开的玩家有 ID，但是世界线程从没见过它。
    server
        .inbox
        .send(Inbound::Leave {
            player: PlayerId(server.next_id),
        })
        .unwrap();
    server.tick();

    assert!(client.take_frames().is_empty());
}

#[test]
fn join_and_leave_in_the_same_tick_leaves_no_ghost() {
    let mut server = Harness::new(8);
    let staying = server.join_and_settle("Alice");
    staying.take_frames();

    let ghost = server.join("Bob");
    server.leave(&ghost);
    server.tick();

    assert_eq!(server.world.islands.region.players.len(), 1);
    assert!(server.world.master.global.left_message(ghost.id).is_none());
    let frames = staying.take_frames();
    let ids: Vec<i32> = frames.iter().map(|frame| frame.id).collect();
    assert_eq!(
        ids,
        [
            clientbound::PLAYER_INFO_UPDATE,
            clientbound::SYSTEM_CHAT,
            clientbound::SYSTEM_CHAT,
            clientbound::PLAYER_INFO_REMOVE,
        ]
    );
}

#[test]
fn reconnecting_with_the_same_uuid_in_one_tick_keeps_the_new_player() {
    let mut server = Harness::new(8);
    let old = server.join_and_settle("Kitten");
    let new_id = PlayerId(50);
    let sink = FakeSink::default();

    server.leave(&old);
    let request = JoinRequest {
        configuration_tags: None,
        id: new_id,
        uuid: old.uuid,
        name: "Kitten".to_owned(),
        properties: Vec::new(),
        client: client_requesting(2),
        permission_level: 0,
        is_op: false,
        transferred: false,
        origin: Default::default(),
        peer_ip: "127.0.0.1".to_owned(),
        address: "/127.0.0.1:50000".to_owned(),
        online_at_login: 0,
        admitted: false,
        saves: Default::default(),
        sink: Box::new(sink),
        inbox: server.inbox.player_channel().1,
    };
    server.inbox.send(Inbound::Join(Box::new(request))).unwrap();
    server.tick();

    let ids: Vec<PlayerId> = server
        .world
        .islands
        .region
        .players
        .keys()
        .copied()
        .collect();
    assert_eq!(ids, [new_id]);
}

/// 离开 → 存档写还在 IO 线程排队 → 同 uuid 立刻重进：应拿到离开时的数据，
/// 而不是连接层从盘上读到的旧字节（官方 `PlayerDataStorage.save` 同步写，没有这个窗口）。
/// Leave -> the save write is still queued on the IO thread -> immediate rejoin
/// with the same uuid: the rejoining player must get the leaving data, not the
/// stale disk bytes read by the connection layer.
#[test]
fn rejoin_uses_in_flight_player_save_over_stale_disk() {
    use mc_bamboo_protocol::packet::play::GameMode;
    use mc_bamboo_storage::{chunk_io::ChunkIo, player_data::PlayerData, world_dir::WorldDir};

    // 一个只活到测试结束的临时世界目录。声明顺序：tmp 先、server 后，
    // drop 时 server 先关掉 IO 线程，tmp 再删目录。
    // A temp world dir that lives until the test ends. Declared before `server`
    // so the IO thread is closed before the directory is removed.
    struct TempWorldDir(std::path::PathBuf);
    impl TempWorldDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-rejoin-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for TempWorldDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let tmp = TempWorldDir::new();
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new(8);
    // 给无限超平坦测试世界接上真实 IO 线程，让 `submit_player_write` 记录待写副本。
    // Attach a real IO thread so `submit_player_write` records the in-flight copy.
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());

    let uuid = Uuid::from_u128(0x1234_5678_9abc_def0_1234_5678_9abc_def0);
    let old = server.join_uuid("Kitten", uuid);
    server.tick();
    // 把要离开的玩家改成旁观模式，作为"离开时的数据"的可区分标记。
    server.region().players.get_mut(&old.id).unwrap().game_mode = GameMode::Spectator;

    // 连接层读到的旧档：生存模式（和离开时的旁观模式不同）。
    let stale = PlayerData {
        game_type: 0,
        ..PlayerData::default()
    }
    .to_gzip()
    .unwrap();

    let new_id = PlayerId(50);
    let sink = FakeSink::default();
    // 同一个 tick 里先处理 Leave 再处理 Join：poll_io 在 tick 开头已经跑过，
    // 这次写的 PlayerWritten 回执要到下一刻才收，所以待写副本此刻一定还在。
    server.leave(&old);
    let request = JoinRequest {
        configuration_tags: None,
        id: new_id,
        uuid,
        name: "Kitten".to_owned(),
        properties: Vec::new(),
        client: client_requesting(2),
        permission_level: 0,
        is_op: false,
        transferred: false,
        origin: Default::default(),
        peer_ip: "127.0.0.1".to_owned(),
        address: "/127.0.0.1:50000".to_owned(),
        online_at_login: 0,
        admitted: false,
        saves: crate::save_session::PlayerSaves::for_test(Some(stale), None),
        sink: Box::new(sink),
        inbox: server.inbox.player_channel().1,
    };
    server.inbox.send(Inbound::Join(Box::new(request))).unwrap();
    server.tick();

    // 重进拿到的是离开时的旁观模式（待写内存副本），不是盘上的生存模式旧档。
    let rejoined = server.world.islands.region.players.get(&new_id).unwrap();
    assert_eq!(
        rejoined.game_mode,
        GameMode::Spectator,
        "rejoin must use the in-flight leaving save, not the stale disk bytes"
    );
}

/// 临时世界目录，测试结束自动删。IO 线程要在删目录前关掉，所以 tmp 先声明、
/// server 后声明（drop 时 server 先关）。
pub(crate) struct D6TempDir(pub(crate) std::path::PathBuf);

impl D6TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        // macOS 的钟只到微秒，同时开始的两个测试会拿到同一个时刻，删掉对方的世界。
        // The macOS clock only counts microseconds, so two tests starting together could read the
        // same time and delete each other's world.
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "bamboo-d6-{tag}-{}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for D6TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 收回 IO 信箱里所有 `Written`，返回写过的区块坐标。
pub(crate) fn written_chunks(
    host: &crate::director_host::DirectorHost,
) -> Vec<mc_bamboo_core::ChunkPos> {
    use mc_bamboo_storage::chunk_io::Reply;
    let io = host.io().expect("测试接了 IO 线程");
    std::iter::from_fn(|| io.try_recv())
        .filter_map(|r| match r {
            Reply::Written { pos, .. } => Some(pos),
            _ => None,
        })
        .collect()
}

/// 帧里有没有 `commands.save.success` 这段翻译键（系统消息的 NBT 里是明文）。
fn has_save_success(client: &Client) -> bool {
    const KEY: &[u8] = b"commands.save.success";
    client
        .take_frames()
        .iter()
        .any(|f| f.body.windows(KEY.len()).any(|w| w == KEY))
}

/// 帧里有没有 `commands.save.failed`（F9）。
fn has_save_failure(client: &Client) -> bool {
    const KEY: &[u8] = b"commands.save.failed";
    client
        .take_frames()
        .iter()
        .any(|f| f.body.windows(KEY.len()).any(|w| w == KEY))
}

/// D6：匀速保存把仍加载的脏区块拍快照交给 IO 线程，区块不卸载；
/// 已经存过且没再改的区块下一刻不会重复存。
#[test]
fn d6_saves_a_loaded_dirty_chunk_and_keeps_it_loaded() {
    use mc_bamboo_data::blocks;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("paced");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.set_block(mc_bamboo_core::BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    // 只读快照照复查「中 6」会推迟有待算光照的区块，先让光照算完。
    server.world.islands.region.chunks.finish_light_updates();
    // 和正式路径一样走写路径的改动标记；测试直接改 ChunkStore 时补一下。
    server
        .world
        .islands
        .region
        .touch(mc_bamboo_core::BlockPos::new(3, -60, 3));

    // 有待算光照时快照按复查「中 6」推迟；先跑几刻让光照算完再重试。
    for t in 1..8 {
        server.world.master.host.save_loaded_dirty(
            &mut server.world.islands.all_mut(),
            t,
            true,
            t.is_multiple_of(6000),
        );
    }
    server.world.master.host.flush_io();

    assert!(
        server.world.islands.region.chunks.is_loaded(pos),
        "snapshot must not unload the chunk"
    );
    assert!(
        written_chunks(&server.world.master.host).contains(&pos),
        "a dirty loaded chunk should be written"
    );

    // 版本号已经记为「已存」，且 10 秒冷却没到，pos 不该被重复写。
    // 发光方块的光照会顺带弄脏邻居，D6 之后几刻把那些摊平写盘，属于正常匀速行为，
    // 所以这里只针对 pos 本身，不断言整批为空。
    // Its revision is now recorded as saved and the cooldown has not elapsed, so
    // pos must not be written again. A light-emitting block also dirties nearby
    // chunks, which D6 paces over the following ticks; only assert about pos.
    for t in 2..12 {
        server.world.master.host.save_loaded_dirty(
            &mut server.world.islands.all_mut(),
            t,
            true,
            t.is_multiple_of(6000),
        );
        server.world.master.host.flush_io();
        assert!(
            !written_chunks(&server.world.master.host).contains(&pos),
            "a clean chunk must not be re-saved inside the cooldown"
        );
    }
}

/// `InhabitedTime` 的累加照官方不置脏（`incrementInhabitedTime` 不 `markUnsaved`）：
/// 只累加的区块不写盘；之后改了方块再存，写进去的是累加后的值。
#[test]
fn inhabited_time_is_saved_only_with_another_change() {
    use mc_bamboo_storage::{
        anvil::{RegionCompression, RegionFile},
        chunk_io::ChunkIo,
        world_dir::WorldDir,
    };

    let tmp = D6TempDir::new("inhabited");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.world.islands.region.chunks.finish_light_updates();
    // 先把加载时已经脏的区块存掉，从干净的状态开始。
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    server.world.master.host.flush_io();
    let _ = written_chunks(&server.world.master.host);

    for _ in 0..5 {
        server
            .world
            .islands
            .region
            .chunks
            .increment_inhabited_time(pos);
    }
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 2);
    server.world.master.host.flush_io();
    assert!(
        !written_chunks(&server.world.master.host).contains(&pos),
        "只累加 InhabitedTime 的区块不写盘"
    );

    server.set_block(BlockPos::new(3, -60, 3), blocks::STONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    server.world.islands.region.chunks.finish_light_updates();
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 3);
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).contains(&pos));
    let path = dir
        .region_dir(mc_bamboo_core::DimId::Overworld)
        .join("r.0.0.mca");
    let mut region = RegionFile::open(
        &path,
        dir.region_dir(mc_bamboo_core::DimId::Overworld),
        RegionCompression::Zlib,
    )
    .expect("区域文件能打开");
    let bytes = region.read(pos, 32 << 20).unwrap().expect("区块在盘上");
    let decoded = mc_bamboo_storage::chunk_nbt::decode_bytes(&bytes).expect("官方格式能解");
    assert_eq!(decoded.inhabited_time, 5, "存进去的是累加后的值");
}

/// 读盘上某一类区域文件里的一格（0 = `region/`，1 = `entities/`）。
fn read_cell_on_disk(
    dir: &mc_bamboo_storage::world_dir::WorldDir,
    kind: u8,
    pos: ChunkPos,
) -> Option<Vec<u8>> {
    use mc_bamboo_storage::anvil::{RegionCompression, RegionFile, RegionPos};
    let directory = if kind == 0 {
        dir.region_dir(mc_bamboo_core::DimId::Overworld)
    } else {
        dir.entities_dir(mc_bamboo_core::DimId::Overworld)
    };
    let path = directory.join(RegionPos::of(pos).file_name());
    if !path.exists() {
        return None;
    }
    let mut region =
        RegionFile::open(&path, directory, RegionCompression::Zlib).expect("区域文件能打开");
    region.read(pos, 32 << 20).unwrap()
}

#[test]
fn empty_pause_writes_dirty_forced_chunks_before_any_subsequent_simulation() {
    let tmp = D6TempDir::new("empty-pause-dirty");
    let dir = mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0);
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let pos = BlockPos::new(5, -59, 5);
    server.ensure_loaded(&[pos.chunk()]);
    server
        .world
        .master
        .global
        .properties
        .pause_when_empty_seconds = 1;
    server.world.master.empty_ticks = 19;
    server.set_block(pos, blocks::DIAMOND_BLOCK);
    server.world.islands.region.touch(pos);
    let before = server.global().server_ticks();
    server.tick();
    server.world.master.host.flush_io();
    assert_eq!(server.global().server_ticks(), before);
    let bytes = read_cell_on_disk(&dir, 0, pos.chunk()).expect("暂停时写入脏区块");
    let saved = mc_bamboo_storage::chunk_nbt::decode_bytes(&bytes).unwrap();
    assert_eq!(saved.column.chunk().block(5, -59, 5), blocks::DIAMOND_BLOCK);
    server.shut_down();
}

#[test]
fn entity_persistent_data_survives_world_shutdown_and_restart() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_nbt::Tag;

    let tmp = D6TempDir::new("persistent-entity-restart");
    let chunk = ChunkPos::new(0, 0);
    let values = vec![("example:count".into(), Tag::Int(8))];
    let (marked, plain) = {
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        server.ensure_loaded(&[chunk]);
        let a = server.spawn_entity(Entity::cow(Vec3::new(4.5, -60.0, 4.5)));
        let b = server.spawn_entity(Entity::cow(Vec3::new(5.5, -60.0, 5.5)));
        let entities = &mut server.world.islands.region.entities;
        let ids = (
            entities.public_at(a).unwrap().uuid,
            entities.public_at(b).unwrap().uuid,
        );
        entities.persistent_data_mut().insert(a, values.clone());
        server.shut_down();
        ids
    };
    let mut reopened = Harness::new_loaded_with_save(2, &tmp.0);
    reopened.ensure_loaded(&[chunk]);
    let entities = &reopened.world.islands.region.entities;
    let marked = entities.uid_by_uuid(&marked).unwrap();
    let plain = entities.uid_by_uuid(&plain).unwrap();
    assert_eq!(entities.persistent_data().get(&marked), Some(&values));
    assert!(!entities.persistent_data().contains_key(&plain));
    reopened.shut_down();
}

/// `region-file-compression=none` 经 `WorldConfig` 交给存档的 IO 线程：存下去的区块那一格的
/// 压缩 ID 是 3（官方 `RegionFileVersion.VERSION_NONE`）。
///
/// `region-file-compression=none` reaches the save's IO thread through `WorldConfig`: the
/// saved chunk's cell carries compression id 3 (vanilla `RegionFileVersion.VERSION_NONE`).
#[test]
fn the_configured_region_compression_reaches_the_chunk_io() {
    use mc_bamboo_storage::{
        anvil::{RegionCompression, RegionPos},
        world_dir::WorldDir,
    };

    let tmp = D6TempDir::new("region-compression");
    let mut server = Harness::from_config(
        WorldConfig {
            view_distance: 2,
            world_dir: Some(tmp.0.clone()),
            properties: crate::server_properties::ServerProperties {
                region_compression: RegionCompression::None,
                ..Default::default()
            },
            ..Default::default()
        },
        true,
    );
    assert!(server.world.master.startup_error.is_none());
    let pos = ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server.world.islands.region.chunks.finish_light_updates();
    server.set_block(BlockPos::new(3, -60, 3), blocks::STONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    server.world.islands.region.chunks.finish_light_updates();
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    server.world.master.host.flush_io();
    let file = WorldDir::new(&tmp.0)
        .region_dir(mc_bamboo_core::DimId::Overworld)
        .join(RegionPos::of(pos).file_name());
    let bytes = std::fs::read(&file).unwrap();
    let sector = (u32::from_be_bytes(bytes[0..4].try_into().unwrap()) >> 8) as usize;
    assert!(sector >= 2, "区块在盘上");
    assert_eq!(bytes[sector * 4096 + 4], RegionCompression::None.id());
    server.shut_down();
}

/// 官方实体不在区块里：实体动了不让区块变脏（方块那一份不重写），实体那一份只在
/// 6000 刻自动保存开的那一轮里单独写出；`/save-all` 连实体一起存。
///
/// Vanilla entities live outside the chunk: an entity change never makes the
/// chunk dirty (the block file is not rewritten), and the entity file is
/// written on its own in the round opened by the 6000-tick autosave;
/// `/save-all` saves entities too.
#[test]
fn entity_changes_wait_for_the_entity_round_and_write_only_the_entity_file() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("entity-round");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.world.islands.region.chunks.finish_light_updates();
    // 先把整柱存一次：盘上有了这个区块，之后才能只写实体那一份。
    server.set_block(BlockPos::new(3, -60, 3), blocks::STONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    server.world.islands.region.chunks.finish_light_updates();
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).contains(&pos));
    let chunk_before = read_cell_on_disk(&dir, 0, pos).expect("区块在盘上");
    assert_eq!(read_cell_on_disk(&dir, 1, pos), None, "还没有实体");

    let uid = server.spawn_entity(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
        8.5, -60.0, 8.5,
    )));
    let region = &server.world.islands.region;
    assert!(
        region.dirty.entity_marks().contains(&pos),
        "生成实体记进实体集合"
    );
    assert!(
        !region.dirty.pending_contains(pos),
        "实体改动不让区块整柱变脏"
    );
    // 匀速保存的普通刻：既不整柱重存，也不单写实体。
    for t in 2..30 {
        server.world.master.host.save_loaded_dirty(
            &mut server.world.islands.all_mut(),
            t,
            true,
            t.is_multiple_of(6000),
        );
    }
    server.world.master.host.flush_io();
    assert!(
        !written_chunks(&server.world.master.host).contains(&pos),
        "实体改动不触发 10 秒一次的整柱重存"
    );
    // 6000 刻自动保存那一刻开一轮：只写实体那一份，方块那一份不动。
    server.world.master.host.save_loaded_dirty(
        &mut server.world.islands.all_mut(),
        6000,
        true,
        true,
    );
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).contains(&pos));
    assert_eq!(
        read_cell_on_disk(&dir, 0, pos).as_deref(),
        Some(chunk_before.as_slice()),
        "只写实体的快照不碰 region/"
    );
    let entities = read_cell_on_disk(&dir, 1, pos).expect("实体那一份写出来了");
    let (_, tag) =
        mc_bamboo_nbt::read_named(&entities, mc_bamboo_nbt::Accounter::uncompressed_quota())
            .expect("实体文件能解");
    let file = mc_bamboo_storage::chunk_content::EntityFile::decode(
        &mc_bamboo_nbt::Tag::Compound(tag),
        pos,
    )
    .expect("官方实体文件结构");
    assert_eq!(file.entities.len(), 1, "盘上就是这一头牛");
    let region = &server.world.islands.region;
    assert!(region.dirty.entity_round().is_empty(), "这一轮编完了");

    // 实体被移除：`/save-all` 连实体一起存，盘上的实体那一格删掉。
    server.world.islands.region.entities.remove(uid);
    server.world.islands.region.dirty.mark_entities(pos);
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 6001);
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).contains(&pos));
    assert_eq!(read_cell_on_disk(&dir, 1, pos), None, "实体那一格删掉了");
    assert_eq!(
        read_cell_on_disk(&dir, 0, pos).as_deref(),
        Some(chunk_before.as_slice()),
        "方块那一份仍然没动"
    );
}

/// 实体从一个区块走进另一个区块：两个区块的实体那一份都要在下一轮写，原来的区块
/// 写成空（取出时也标脏）。否则盘上两个区块各有一份，读回来多一只。
///
/// An entity walking from one chunk into another: both chunks' entity files
/// are written in the next round, the old one empty (taking also marks).
/// Otherwise both chunks keep a copy on disk and it comes back doubled.
#[test]
fn an_entity_leaving_a_chunk_rewrites_both_entity_files() {
    use mc_bamboo_blocks::level::LevelEntities;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("entity-move");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let from = ChunkPos::new(0, 0);
    let to = ChunkPos::new(1, 0);
    server.ensure_loaded(&[from, to]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    for x in [3, 19] {
        server.set_block(BlockPos::new(x, -60, 3), blocks::STONE);
        server.world.islands.region.touch(BlockPos::new(x, -60, 3));
    }
    server.world.islands.region.chunks.finish_light_updates();
    let uid = server.spawn_entity(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
        8.5, -60.0, 8.5,
    )));
    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    server.world.master.host.flush_io();
    let _ = written_chunks(&server.world.master.host);
    assert!(read_cell_on_disk(&dir, 1, from).is_some());
    assert_eq!(read_cell_on_disk(&dir, 1, to), None);
    // 一刻里的取出、挪到隔壁区块、放回，和实体驱动的做法一样。
    {
        let (mut level, _) = server.world.islands.region.block_level();
        let mut cow = level.take_entity(uid).expect("牛在表里");
        cow.position = Vec3::new(24.5, -60.0, 8.5);
        level.put_entity(cow);
    }
    {
        let mut islands = server.world.islands.all_mut();
        let dirty = server
            .world
            .master
            .host
            .dirty_loaded_chunks(islands[0], false);
        assert!(dirty.is_empty(), "实体走动不让区块整柱变脏：{dirty:?}");
    }
    server.world.master.host.save_loaded_dirty(
        &mut server.world.islands.all_mut(),
        6000,
        true,
        true,
    );
    server.world.master.host.flush_io();
    let written = written_chunks(&server.world.master.host);
    assert!(
        written.contains(&from) && written.contains(&to),
        "{written:?}"
    );
    assert_eq!(read_cell_on_disk(&dir, 1, from), None, "原来的区块写成空");
    assert!(read_cell_on_disk(&dir, 1, to).is_some(), "新的区块有这头牛");
}

/// 盘上还没有这个区块时，实体存盘轮不单写实体文件（读盘没有区块会整柱重新生成，
/// 实体文件白写），改成整柱保存。
///
/// When the chunk is not on disk yet, the entity-save round does not write
/// the entity file alone (a read without the chunk regenerates it whole);
/// the chunk is saved whole instead.
#[test]
fn an_entity_round_saves_a_chunk_not_on_disk_whole() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("entity-round-new");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.world.islands.region.chunks.finish_light_updates();
    server.spawn_entity(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
        8.5, -60.0, 8.5,
    )));
    assert!(!server.world.master.host.io().unwrap().has_chunk(pos));
    for t in [6000, 6001, 6002] {
        server.world.master.host.save_loaded_dirty(
            &mut server.world.islands.all_mut(),
            t,
            true,
            t.is_multiple_of(6000),
        );
    }
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).contains(&pos));
    assert!(read_cell_on_disk(&dir, 0, pos).is_some(), "整柱存下来了");
    assert!(read_cell_on_disk(&dir, 1, pos).is_some(), "实体那一份也在");
}

/// `save-off` 期间匀速保存整个停掉。
#[test]
fn d6_stops_when_auto_save_is_off() {
    use mc_bamboo_data::blocks;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("off");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.set_block(mc_bamboo_core::BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));

    server.world.master.host.save_loaded_dirty(
        &mut server.world.islands.all_mut(),
        1,
        false,
        false,
    );
    server.world.master.host.flush_io();
    assert!(
        written_chunks(&server.world.master.host).is_empty(),
        "save-off must stop the paced snapshots"
    );
}

/// `/save-all` 立刻给所有已加载脏区块拍快照，不受匀速和冷却限制。
#[test]
fn save_all_snapshots_every_dirty_loaded_chunk() {
    use mc_bamboo_data::blocks;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("all");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let a = mc_bamboo_core::ChunkPos::new(0, 0);
    let b = mc_bamboo_core::ChunkPos::new(1, 0);
    server.ensure_loaded(&[a, b]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());
    server.set_block(mc_bamboo_core::BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    server.set_block(mc_bamboo_core::BlockPos::new(19, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(19, -60, 3));
    server
        .world
        .islands
        .region
        .touch(mc_bamboo_core::BlockPos::new(3, -60, 3));
    server
        .world
        .islands
        .region
        .touch(mc_bamboo_core::BlockPos::new(19, -60, 3));
    server.world.islands.region.chunks.finish_light_updates();

    server
        .world
        .master
        .host
        .snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    server.world.master.host.flush_io();
    let written = written_chunks(&server.world.master.host);
    assert!(
        written.contains(&a),
        "first dirty loaded chunk should be written"
    );
    assert!(
        written.contains(&b),
        "second dirty loaded chunk should be written"
    );
}

/// F7：`/save-off` 之后 `/save-all` 用 force 照样把脏区块写下去
/// （官方 `ServerLevel.save(..., noSave && !force)`）。
/// F7: `/save-all` forces the save even during `/save-off` (official
/// `ServerLevel.save(..., noSave && !force)`).
#[test]
fn save_all_is_a_force_even_during_save_off() {
    use mc_bamboo_data::blocks;
    use mc_bamboo_storage::world_dir::WorldDir;

    let tmp = D6TempDir::new("force-off");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    // 接真实 SaveSession：`/save-off` 才会把 noSave 落到会话上。
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server.set_block(mc_bamboo_core::BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveOff);
    server.tick();
    assert!(
        !server.world.master.save.as_ref().unwrap().auto_save(),
        "save-off must reach the SaveSession (noSave)"
    );
    // save-off 期间匀速不写：先确认没有 Written。
    server.world.master.host.flush_io();
    assert!(written_chunks(&server.world.master.host).is_empty());

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: false,
            source: crate::inbound::PlayerId(1),
        });
    server.tick();
    server.world.master.host.flush_io();
    assert!(
        written_chunks(&server.world.master.host).contains(&pos),
        "save-all must force the dirty chunk out despite save-off"
    );
}

/// 在线备份：先全部落盘再回执，期间匀速写盘停住，放开后恢复；强制保存让它作废。
///
/// Online backup: everything is on disk before the reply, paced writes pause until the
/// release, and a forced save voids it.
#[test]
fn an_online_backup_saves_first_then_pauses_writes_until_released() {
    use crate::save_session::{BackupHold, BackupRequest, SaveCommand};
    use mc_bamboo_storage::world_dir::WorldDir;

    let tmp = D6TempDir::new("online-backup");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server.set_block(BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));

    let start = |server: &mut Harness| {
        let hold = Arc::new(BackupHold::default());
        let (ready, saved) = std::sync::mpsc::channel();
        server.world.begin_backup(BackupRequest {
            hold: Arc::clone(&hold),
            ready: Box::new(move |ok| ready.send(ok).unwrap()),
        });
        for _ in 0..500 {
            server.tick();
            if let Ok(ok) = saved.try_recv() {
                assert!(ok);
                return hold;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the backup never heard that the world was saved");
    };
    let writing = |server: &Harness| server.world.master.save.as_ref().unwrap().auto_save();

    let hold = start(&mut server);
    // 回执到的时候区块已经在盘上，不只是交给了 IO 线程。
    // By the reply the chunk is on disk, not merely queued.
    let region = dir
        .region_dir(mc_bamboo_core::DimId::Overworld)
        .join("r.0.0.mca");
    assert!(std::fs::metadata(region).unwrap().len() > 8192);
    assert!(dir.level_dat().is_file());
    assert!(!writing(&server) && !hold.broken());
    hold.release();
    assert!(writing(&server), "写盘要随备份结束恢复");

    let hold = start(&mut server);
    server
        .world
        .master
        .global
        .save_requests
        .push(SaveCommand::SaveAll {
            flush: false,
            source: crate::inbound::PlayerId(1),
        });
    server.tick();
    assert!(hold.broken(), "强制保存要让备份作废");
    assert!(writing(&server));
}

/// F7：官方 `PlayerList.remove` / `saveAll` 不看 `noSave`，
/// 所以 `/save-off` 期间玩家离开照样写存档。
/// F7: official `PlayerList.remove`/`saveAll` ignore `noSave`, so a leave
/// during `/save-off` still writes the player save.
#[test]
fn save_off_keeps_player_leave_saves_like_vanilla() {
    use mc_bamboo_storage::world_dir::WorldDir;

    let tmp = D6TempDir::new("leave-off");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let client = server.join("Admin");
    server.tick();

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveOff);
    server.tick();
    server.world.on_leave(client.id);
    server.world.master.host.flush_io();

    assert!(
        std::fs::read_dir(dir.players_data_dir())
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().ends_with(".dat")),
        "the leaving player's save must still be written during save-off"
    );
}

/// 补 9：只改容器内容不改方块（方块版本号不变），匀速保存也必须把它写下去，
/// 否则崩溃会丢箱子里的东西。
/// Item 9: a container-only edit (block revision unchanged) must still be
/// snapshotted by paced D6 saving, or a crash loses the chest contents.
#[test]
fn d6_saves_a_chunk_with_only_a_container_edit() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("container-only");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());

    // 只往容器表放一个条目，不改任何方块：ChunkStore 的版本号不会变，
    // 写路径的改动标记要让它照样被 D6 写下去。
    let chest = mc_bamboo_core::BlockPos::new(3, -60, 3);
    server.world.islands.region.touch(chest);
    server.world.islands.region.containers.insert(
        chest,
        crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest),
    );

    server
        .world
        .master
        .host
        .save_loaded_dirty(&mut server.world.islands.all_mut(), 1, true, false);
    server.world.master.host.flush_io();
    assert!(
        written_chunks(&server.world.master.host).contains(&pos),
        "只改容器内容也要被 D6 写下去"
    );
}

#[test]
fn low_disk_space_warning_is_empty_and_only_reaches_admins_below_64_mib() {
    let mut server = Harness::new(2);
    let admin = server.join_and_settle("Admin");
    let builder = server.join_and_settle("Builder");
    for (client, level) in [(&admin, 3), (&builder, 2)] {
        server
            .world
            .islands
            .region
            .players
            .get_mut(&client.id)
            .unwrap()
            .permission_level = level;
        client.take_frames();
    }
    for (bytes, expected) in [(67_108_864, 0), (67_108_863, 1), (0, 1)] {
        server.world.master.host.record_disk_space(bytes);
        server.tick();
        let frames = admin.take_frames();
        let warnings = frames_with_id(&frames, 51);
        assert_eq!(warnings.len(), expected);
        assert!(warnings.iter().all(|frame| frame.body.is_empty()));
        assert!(frames_with_id(&builder.take_frames(), 51).is_empty());
    }
}

/// 没 `flush`：`save-all` 成功消息在快照都交给 IO 之后这一刻就发。
#[test]
fn save_all_sends_success_after_handoff() {
    let mut server = Harness::new_loaded(2);
    server.world.islands.region.global.send_command_feedback = true;
    let client = server.join("Admin");
    server.tick();
    client.take_frames();

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: false,
            source: client.id,
        });
    server.tick();
    if server.detached() {
        // 分离驱动下 `/save-all` 等岛这一刻交回、停放之后才过栅栏，成功消息排在
        // 这一刻刷出之后，下一刻才到客户端。
        // Detached: `/save-all` passes its barrier after the island hands back,
        // so the success message is flushed one tick later.
        server.tick();
    }
    assert!(
        has_save_success(&client),
        "non-flush success is sent once snapshots are handed off"
    );
    assert!(server.world.master.pending_save_success.is_empty());
}

/// 有 `flush`：成功消息要等 IO 栅栏回执（信箱），世界线程不等待；
/// 回执到达前不发，到达后补发。
#[test]
fn save_all_flush_success_waits_for_the_io_barrier() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("flush-success");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    server.world.islands.region.global.send_command_feedback = true;
    let client = server.join("Admin");
    server.tick();
    client.take_frames();
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: true,
            source: client.id,
        });
    server.tick();
    assert!(
        !has_save_success(&client),
        "flush must defer success until the IO barrier acked"
    );
    assert_eq!(server.world.master.pending_save_success.len(), 1);

    // 让 IO 线程处理栅栏，再跑一刻让 poll_io 收回执、补发成功消息。
    server.world.master.host.flush_io();
    server.tick();
    assert!(
        has_save_success(&client),
        "success is sent after the IO barrier acked"
    );
    assert!(server.world.master.pending_save_success.is_empty());
}

/// F3：接了真实 IO 的 `save-all`（不带 flush）也不许世界线程阻塞等 IO；
/// 成功消息一律等信箱栅栏回执，回执到达后补发。
/// F3: with a real IO thread, even non-flush `save-all` must not block the world
/// thread on IO; success always waits for the mailbox barrier ack.
#[test]
fn non_flush_save_all_with_io_waits_for_the_mailbox_barrier() {
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("nonflush-barrier");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded(2);
    server.world.islands.region.global.send_command_feedback = true;
    let client = server.join("Admin");
    server.tick();
    client.take_frames();
    server
        .world
        .master
        .host
        .set_io(ChunkIo::open(&dir).unwrap());

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: false,
            source: client.id,
        });
    server.tick();
    assert!(
        !has_save_success(&client),
        "success must wait for the IO ack, not be sent inline"
    );
    assert_eq!(server.world.master.pending_save_success.len(), 1);

    server.world.master.host.flush_io();
    server.tick();
    assert!(has_save_success(&client), "success follows the barrier ack");
    assert!(server.world.master.pending_save_success.is_empty());
    let _ = dir; // 这一局没有 SaveSession，level.dat 的字节另由 save_session 测试覆盖
}

/// F9：写盘失败时 `save-all` 发 `commands.save.failed`，绝不报成功；
/// 消息在栅栏回执（保存真正完成）之后才发。
/// F9: a failed `save-all` sends `commands.save.failed`, never success, and
/// only after the barrier ack (the save really completed).
#[test]
fn save_all_reports_failed_when_the_io_write_fails() {
    use mc_bamboo_data::blocks;
    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    let tmp = D6TempDir::new("save-failed");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let io = ChunkIo::open(&dir).unwrap();
    // 区域目录换成普通文件，任何区块写都会失败。
    for directory in [
        dir.region_dir(mc_bamboo_core::DimId::Overworld),
        dir.entities_dir(mc_bamboo_core::DimId::Overworld),
    ] {
        std::fs::remove_dir(&directory).unwrap();
        std::fs::write(&directory, b"not a directory").unwrap();
    }

    let mut server = Harness::new_loaded(2);
    server.world.islands.region.global.send_command_feedback = true;
    let client = server.join("Admin");
    server.tick();
    client.take_frames();
    let pos = mc_bamboo_core::ChunkPos::new(0, 0);
    server.ensure_loaded(&[pos]);
    server.set_block(mc_bamboo_core::BlockPos::new(3, -60, 3), blocks::GLOWSTONE);
    server.world.islands.region.touch(BlockPos::new(3, -60, 3));
    server.world.master.host.set_io(io);

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: false,
            source: client.id,
        });
    server.tick();
    assert!(!has_save_success(&client), "no success before the ack");
    assert!(!has_save_failure(&client), "failure waits for the ack too");

    // 让 IO 处理栅栏（写失败会把回执标成 ok=false），下一刻收回执。
    server.world.master.host.flush_io();
    server.tick();
    assert!(
        has_save_failure(&client),
        "commands.save.failed must be sent"
    );
}

/// IO 线程 panic 是致命错误：世界线程要发现、记日志、走关服流程（tick 返回 Break），
/// 且 level.dat / data/ 的字节仍会尝试交给 IO，不挂死。
/// A dead IO thread is fatal: the world loop detects it and breaks into shutdown
/// without hanging (level/data bytes are still attempted).
#[test]
fn a_dead_io_thread_shuts_the_world_down_without_hanging() {
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    use mc_bamboo_storage::{chunk_io::ChunkIo, world_dir::WorldDir};

    // 用独立线程加宽裕总超时（60 秒）兜底：既不因机器满载误判，也能在关服真的挂死时失败。
    // Run on a helper thread with a generous 60 s overall timeout so heavy load
    // does not flake, while a genuine shutdown hang fails cleanly.
    const LIMIT: Duration = Duration::from_secs(60);
    let (done, finished) = mpsc::channel();
    // 测试正文换到这条线程上跑：把起它的线程的标签和启动表绑定带过来。
    // The test body moves to this thread: carry over the binding of tags and startup
    // registries of the thread that starts it.
    let world = mc_bamboo_data::world_data::carry();
    let worker = std::thread::Builder::new()
        .stack_size(crate::island_pool::ISLAND_THREAD_STACK)
        .spawn(move || {
            let _bound = world.bind();
            let tmp = D6TempDir::new("io-fatal");
            let dir = WorldDir::new(&tmp.0);
            dir.create_layout().unwrap();
            let mut server = Harness::new_loaded(2);
            server
                .world
                .master
                .host
                .set_io(ChunkIo::open(&dir).unwrap());

            // 故意留一个在途读请求：IO 线程死了也不能让 Director 永远等结果。
            // Leave a read in flight: a dead IO thread must not leave the Director waiting.
            server.world.master.host.io().unwrap().submit_read(
                mc_bamboo_core::ChunkPos::new(3, 3),
                99,
                0,
            );
            server.world.master.host.io().unwrap().crash_for_test();
            // 等 IO 线程真正退出（宽裕超时，不依赖 2 秒内跑完）。
            // Wait until the IO worker has actually stopped (generous timeout).
            let deadline = Instant::now() + LIMIT;
            while !server.world.master.host.io().unwrap().worker_stopped() {
                assert!(
                    Instant::now() < deadline,
                    "IO worker did not exit within {LIMIT:?}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                server.world.master.host.io_failed(),
                "world must notice the dead IO thread"
            );
            // 关服路径不能挂死：这一 tick 直接走完 shut_down 并返回 Break。
            // Shutdown must not hang: this tick runs shut_down and returns Break.
            assert!(
                server.world.tick().is_break(),
                "a fatal IO error must end the world loop"
            );
            let _ = done.send(());
        })
        .expect("spawn test thread");
    match finished.recv_timeout(LIMIT) {
        Ok(()) => worker.join().expect("test thread"),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            if let Err(payload) = worker.join() {
                std::panic::resume_unwind(payload);
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!("dead IO thread shutdown test hung past {LIMIT:?}")
        }
    }
}

#[test]
fn refused_sink_is_closed_and_the_player_waits_for_its_leave() {
    let mut server = Harness::new(8);
    let staying = server.join_and_settle("Alice");
    let refusing = server.join_and_settle("Bob");
    staying.take_frames();

    refusing.refuse_frames();
    server.move_to(&refusing, 100.0, 100.0);
    server.tick();

    assert!(refusing.is_closed());
    assert!(!server.world.islands.region.links.is_open(refusing.id));
    assert_eq!(server.world.islands.region.players.len(), 2);
    // Bob 走出了 Alice 的视距。
    assert_eq!(staying.take_ids(), [clientbound::REMOVE_ENTITIES]);

    server.leave(&refusing);
    server.tick();
    assert_eq!(server.world.islands.region.players.len(), 1);
    assert!(!staying.is_closed());
    assert_eq!(
        frames_with_id(&staying.take_frames(), clientbound::SYSTEM_CHAT).len(),
        1
    );
}

#[test]
fn nan_position_kicks_and_later_requests_are_ignored() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server.request(
        &client,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(f64::NAN, 0.0, 0.0)),
            rotation: None,
            on_ground: false,
            horizontal_collision: false,
        },
    );
    server.request(
        &client,
        PlayRequest::MovePlayer {
            position: Some(Vec3::new(100.0, SPAWN_Y, 100.0)),
            rotation: None,
            on_ground: true,
            horizontal_collision: false,
        },
    );
    server.tick();

    let reason = Component::translate("multiplayer.disconnect.invalid_player_movement", []);
    let expected = Frame {
        id: clientbound::DISCONNECT,
        body: body_of(encode_frames(&Disconnect { reason: &reason })),
    };
    assert_eq!(client.take_frames(), [expected]);
    assert!(client.is_closed());
    // 被踢的玩家留到 `Leave`，请求和写入都不再有效果。
    assert_eq!(server.player(&client).position().x, SPAWN_X);

    server.leave(&client);
    server.tick();
    assert!(server.world.islands.region.players.is_empty());
}

#[test]
fn quota_is_returned_after_each_request() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();

    server.acknowledge_batch(&client, 1.0);
    // 一步之内，请求才会进队列。再远就直接放过去，不占名额。
    //
    // A step this short is queued. Anything past the speed limit is placed and does not
    // take a quota slot.
    server.move_to(&client, SPAWN_X + 1.0, SPAWN_Z);
    // 确认、player_loaded、移动、client_tick_end。
    //
    // The acknowledgement, player_loaded, the move, and client_tick_end.
    assert_eq!(server.in_flight.load(Ordering::Relaxed), 4);
    server.tick();

    assert_eq!(server.in_flight.load(Ordering::Relaxed), 0);
}

#[test]
fn requests_from_players_that_left_are_dropped_with_their_quota() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.leave(&client);
    server.move_to(&client, 1.0, 1.0);

    server.tick();

    assert_eq!(server.in_flight.load(Ordering::Relaxed), 0);
    assert!(server.world.islands.region.players.is_empty());
}

#[test]
fn edited_chunk_is_resent_with_the_edit() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    let edited = ChunkPos::new(0, 0);
    let flat = server.world.islands.region.template_body.clone();

    let pos = BlockPos::new(1, -60, 1);
    assert!(
        server
            .world
            .islands
            .region
            .chunks
            .set_block(pos, blocks::CHEST)
    );

    // 走到视距外，再走回来，这个区块要重新发。
    server.move_to(&client, 1000.0, 1000.0);
    server.tick();
    let frames = client.take_frames();
    assert!(
        frames_with_id(&frames, clientbound::FORGET_LEVEL_CHUNK)
            .iter()
            .any(|frame| frame.body == [0, 0, 0, 0, 0, 0, 0, 0])
    );
    server.acknowledge_batch(&client, 64.0);
    server.tick();
    client.take_frames();

    server.move_to(&client, SPAWN_X, SPAWN_Z);
    let frames = server.tick_until_chunk(&client, edited);
    let chunks = frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT);
    let resent = chunks
        .iter()
        .find(|frame| chunk_position(frame) == edited)
        .expect("这个区块又进入了视图");
    let store = &server.world.islands.region.chunks;
    assert!(store.edited(edited).is_some(), "这个区块改过了");
    let current = encode_chunk(store, edited);
    assert_eq!(chunk_body(resent), current);
    assert_ne!(chunk_body(resent), flat);

    let neighbour = chunks
        .iter()
        .find(|frame| chunk_position(frame) != edited)
        .expect("这一批不只一个区块");
    assert_eq!(chunk_body(neighbour), flat);
}

#[test]
fn new_player_receives_chunks_edited_before_it_joined() {
    let mut server = Harness::new(8);
    let edited = ChunkPos::new(1, 1);
    let pos = BlockPos::new(17, -60, 17);
    server.ensure_loaded(&[edited]);
    server
        .world
        .islands
        .region
        .chunks
        .set_block(pos, blocks::STONE);

    let client = server.join("Kitten");
    server.tick();

    let frames = client.take_frames();
    let chunks = frames_with_id(&frames, clientbound::LEVEL_CHUNK_WITH_LIGHT);
    let chunk = chunks
        .iter()
        .find(|frame| chunk_position(frame) == edited)
        .expect("3×3 里有这个区块");
    assert_ne!(chunk_body(chunk), server.world.islands.region.template_body);
}

#[test]
fn client_information_changes_the_view_distance_on_the_next_tick() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server.request(
        &client,
        PlayRequest::ClientInformation(client_requesting(3)),
    );
    let chunks = server.receive_all_chunks(&client);
    // 第一轮没有未确认的批次，配额从确认之后的值开始累积，所以这一批就能发出去。
    assert_eq!(chunks.len(), 81 - 49);

    server.request(
        &client,
        PlayRequest::ClientInformation(client_requesting(2)),
    );
    server.tick();
    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::FORGET_LEVEL_CHUNK).len(),
        81 - 49
    );
    assert!(frames_with_id(&frames, clientbound::SET_CHUNK_CACHE_CENTER).is_empty());
}

#[test]
fn hat_change_broadcasts_update_hat_to_everyone() {
    let mut server = Harness::new(8);
    let watcher = server.join_and_settle("Alice");
    let client = server.join_and_settle("Bob");
    watcher.take_frames();
    client.take_frames();

    let without_hat = ClientInformation {
        model_customisation: 0x3f,
        ..client_requesting(2)
    };
    server.request(&client, PlayRequest::ClientInformation(without_hat.clone()));
    server.tick();

    for receiver in [&watcher, &client] {
        let frames = receiver.take_frames();
        // 皮肤外层也变了，所以还有一个 `set_entity_data`。
        let updates = frames_with_id(&frames, clientbound::PLAYER_INFO_UPDATE);
        assert_eq!(updates.len(), 1);
        let mut expected = vec![0x80, 0x01];
        expected.extend_from_slice(client.uuid.as_bytes());
        expected.push(0x00);
        assert_eq!(updates[0].body, expected);
    }

    // 内容没变的 `client_information` 不用再广播。
    server.request(&client, PlayRequest::ClientInformation(without_hat));
    server.tick();
    let frames = watcher.take_frames();
    assert!(frames_with_id(&frames, clientbound::PLAYER_INFO_UPDATE).is_empty());
}

#[test]
fn skin_parts_and_main_hand_are_stored_and_sent_in_the_same_tick() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");

    server.request(
        &client,
        PlayRequest::ClientInformation(client_requesting(2)),
    );
    server.tick();
    assert!(!server.player(&client).sync.metadata_dirty);

    server.request(
        &client,
        PlayRequest::ClientInformation(ClientInformation {
            main_hand: HumanoidArm::Right,
            model_customisation: 0x01,
            ..client_requesting(2)
        }),
    );
    server.tick();

    let player = server.player(&client);
    assert!(!player.sync.metadata_dirty);
    assert_eq!(player.client.main_hand, HumanoidArm::Right);
    assert_eq!(player.client.model_customisation, 0x01);
}

#[test]
fn latency_reaches_the_tab_list_on_the_periodic_broadcast() {
    let mut server = Harness::new(8);
    // 自然刷怪会在这 600 刻里刷出生物并发实体包，这个测试只关心延迟广播。
    // Natural spawning would add entities and their packets during these 600 ticks;
    // this test only cares about the latency broadcast.
    let _ = server
        .world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "false");
    server.world.publish_global();
    let client = server.join_and_settle("Kitten");
    let ticks_so_far = server.world.master.global.time().0;
    client.take_frames();

    server
        .inbox
        .send(Inbound::Latency {
            player: client.id,
            millis: 42,
        })
        .unwrap();
    server
        .inbox
        .send(Inbound::Latency {
            player: PlayerId(999),
            millis: 1,
        })
        .unwrap();
    for _ in ticks_so_far..600 {
        server.tick();
        // 每 20 刻的官方时间同步包不算延迟广播。
        // The official 20-tick time sync is not a latency broadcast.
        let frames = client.take_frames();
        assert!(
            frames.iter().all(|frame| frame.id == clientbound::SET_TIME),
            "只有周期时间包: {frames:?}"
        );
    }
    server.tick();

    let frames: Vec<_> = client
        .take_frames()
        .into_iter()
        .filter(|frame| frame.id != clientbound::SET_TIME)
        .collect();
    assert_eq!(frames.len(), 1);
    let mut expected = vec![0x10, 0x01];
    expected.extend_from_slice(client.uuid.as_bytes());
    expected.push(42);
    assert_eq!(frames[0].body, expected);
}

#[test]
fn shutdown_disconnects_everyone_and_stops() {
    let mut server = Harness::new(8);
    let first = server.join_and_settle("Alice");
    let second = server.join_and_settle("Bob");
    first.take_frames();
    second.take_frames();

    server.inbox.send(Inbound::Shutdown).unwrap();

    assert!(server.world.tick().is_break());
    let reason = Component::translate("multiplayer.disconnect.server_shutdown", []);
    let expected = Frame {
        id: clientbound::DISCONNECT,
        body: body_of(encode_frames(&Disconnect { reason: &reason })),
    };
    for client in [&first, &second] {
        assert_eq!(client.take_frames(), std::slice::from_ref(&expected));
        assert!(client.is_closed());
    }
}

#[test]
fn messages_before_shutdown_still_run_in_order() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.confirm_teleport(&client);
    server.inbox.send(Inbound::Shutdown).unwrap();

    assert!(server.world.tick().is_break());

    let ids = client.take_ids();
    assert_eq!(ids.first(), Some(&clientbound::LOGIN));
    assert_eq!(ids.last(), Some(&clientbound::DISCONNECT));
    assert!(client.is_closed());
}

#[test]
fn losing_every_sender_stops_the_world_like_a_shutdown() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    let Harness {
        mut world, inbox, ..
    } = server;
    drop(inbox);

    assert!(world.tick().is_break());
    assert_eq!(client.take_ids(), [clientbound::DISCONNECT]);
    assert!(client.is_closed());
}

#[test]
fn run_returns_after_shutdown() {
    let mut server = Harness::new(2);
    let client = server.join("Kitten");
    server.inbox.send(Inbound::Shutdown).unwrap();

    server.world.run();

    assert_eq!(client.take_ids().last(), Some(&clientbound::DISCONNECT));
}

#[test]
fn profiler_charges_every_phase_once_per_tick() {
    // 断言的是一个岛时的布局：打报告的剖析器跟着家岛。多岛（混合驱动）时主控的各段记在
    // 主控自己的剖析器里，见 `island_hybrid_tests::profiling_covers_every_master_tick_and_every_island_tick`。
    // Asserts the one-island layout (the reporting profiler is the home
    // island's); the hybrid drive is covered by a test of its own.
    let mut server = Harness::new_one_island(2);
    server.tick();

    for phase in [
        Phase::Inbox,
        Phase::LightUpdates,
        Phase::WeatherAndTime,
        Phase::ScheduledTicks,
        Phase::RandomTicks,
        Phase::BlockEvents,
        Phase::Entities,
        Phase::BlockEntities,
        Phase::PlayerMisc,
        Phase::Views,
        Phase::BlockChangeBroadcast,
        Phase::EntitySyncAndTracking,
        Phase::ChunkSending,
        Phase::Flush,
        Phase::TickTail,
    ] {
        assert_eq!(
            server
                .world
                .islands
                .region
                .profiler
                .histogram(Series::Phase(phase))
                .count(),
            1,
            "{phase:?}"
        );
    }
    assert_eq!(
        server
            .world
            .islands
            .region
            .profiler
            .histogram(Series::Metric(Metric::TickTotal))
            .count(),
        1
    );
    for metric in [
        Metric::InboundMessages,
        Metric::OnlinePlayers,
        Metric::DueScheduledTicks,
        Metric::Entities,
        Metric::ChunksSent,
    ] {
        assert_eq!(
            server
                .world
                .islands
                .region
                .profiler
                .histogram(Series::Metric(metric))
                .count(),
            1,
            "{metric:?}"
        );
    }
    let report = server.world.islands.region.profiler.report();
    assert!(report.contains("phases (by mean):"));
    for phase in [
        "inbox",
        "light_updates",
        "weather_and_time",
        "scheduled_ticks",
        "random_ticks",
        "block_events",
        "entities",
        "block_entities",
        "player_misc",
        "views",
        "block_change_broadcast",
        "entity_sync_and_tracking",
        "chunk_sending",
        "flush",
        "tick_tail",
    ] {
        assert!(report.contains(phase), "{phase}");
    }
}

#[test]
fn early_return_from_inbox_still_finishes_the_tick_timing() {
    // 断言的是一个岛时的布局：打报告的剖析器跟着家岛。多岛（混合驱动）时主控的各段记在
    // 主控自己的剖析器里，见 `island_hybrid_tests::profiling_covers_every_master_tick_and_every_island_tick`。
    // Asserts the one-island layout (the reporting profiler is the home
    // island's); the hybrid drive is covered by a test of its own.
    let mut server = Harness::new_one_island(2);
    server.tick();
    server.world.islands.region.profiler.reset_samples();

    server.inbox.send(Inbound::Shutdown).unwrap();
    assert!(server.world.tick().is_break());

    assert_eq!(
        server
            .world
            .islands
            .region
            .profiler
            .histogram(Series::Phase(Phase::Inbox))
            .count(),
        0
    );
    assert_eq!(
        server
            .world
            .islands
            .region
            .profiler
            .histogram(Series::Metric(Metric::TickTotal))
            .count(),
        1
    );
    assert_eq!(
        server
            .world
            .islands
            .region
            .profiler
            .histogram(Series::Metric(Metric::InboundMessages))
            .count(),
        1
    );
}

#[test]
fn chunk_latency_counts_wall_time_between_entering_pending_and_sending() {
    let mut server = Harness::new(8);
    let client = server.join_with("Kitten", client_requesting(8));
    // 第一刻：区块进入 pending，并发出最近的 9 个。
    server.tick();
    client.take_frames();
    server.world.islands.region.profiler.reset_samples();

    // 确认上一批，下一刻继续发，延迟按「进入 pending 到写出」的刻数记。
    server.acknowledge_batch(&client, 10.0);
    server.tick();

    let latency = server
        .world
        .islands
        .region
        .profiler
        .histogram(Series::Metric(Metric::ChunkLatencyUs));
    assert!(latency.count() > 0);
    let chunks_sent = server
        .world
        .islands
        .region
        .profiler
        .histogram(Series::Metric(Metric::ChunksSent));
    assert_eq!(chunks_sent.count(), 1);
    assert_eq!(chunks_sent.sum(), latency.count() as u128);
}

#[test]
fn world_time_advances_once_per_tick() {
    let mut server = Harness::new(2);

    for _ in 0..5 {
        server.tick();
    }

    assert_eq!(server.world.master.global.time().0, 5);
    assert_eq!(server.world.islands.region.block_ticks.now(), 5);
    assert_eq!(
        server.world.islands.region.tick.since(Default::default()),
        5
    );
}

/// 存盘 → 重开：官方 `PrimaryLevelData.parse` 从 `level.dat` 的 `Time` 接着走，
/// 世界时钟从 `world_clocks.dat` 接着走，岛的计划刻时钟也跟着世界时间对上。
/// 重启前后「还有多少刻到点」不变，漏斗等读盘后的相对时刻不会退货到 0。
///
/// Save → restart: vanilla's `PrimaryLevelData.parse` resumes `Time` from
/// `level.dat`, world clocks resume from `world_clocks.dat`, and the island's
/// scheduled-tick clock starts at the restored game time. Relative tick
/// deadlines are unchanged across the restart.
#[test]
fn save_and_reopen_resumes_game_time_day_time_and_scheduled_ticks() {
    use mc_bamboo_storage::world_dir::WorldDir;

    const TICKS_AFTER: usize = 5;
    // 交付区块最多可能走 64 刻，排刻延迟要远大于它，免得比较前刻就到期了。
    // Chunk delivery may take up to 64 ticks, so the scheduled delay must
    // exceed that or the tick would fire before we compare.
    const TICK_DELAY: i32 = 1000;
    let tmp = D6TempDir::new("restore-time");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let pos = BlockPos::new(3, -60, 3);

    let (saved_time, saved_day_time, before) = {
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        server.ensure_loaded(&[ChunkPos::new(0, 0)]);
        // 让主世界时钟真的走起来并留一个非零的流速，重开后必须一起恢复。
        // Resume the overworld clock with a non-default rate so the restore
        // checks every field of ClockState.
        let clock = server
            .world
            .master
            .global
            .clock_named_mut("minecraft:overworld")
            .unwrap();
        clock.set_paused(false);
        clock.set_rate(2.0);
        for _ in 0..137 {
            server.tick();
        }
        // 排一个计划刻，记录到点时刻相对当前游戏时间的差。
        server.world.islands.region.block_ticks.schedule(
            pos,
            mc_bamboo_data::blocks::STONE as usize,
            TICK_DELAY,
            mc_bamboo_blocks::ticks::TickPriority::Normal,
        );
        let saved_now = server.world.islands.region.block_ticks.now();
        let before: Vec<i64> = server
            .world
            .islands
            .region
            .block_ticks
            .pending()
            .map(|tick| tick.trigger_tick - saved_now)
            .collect();
        assert!(!before.is_empty(), "存档里应该有一项到点的计划刻");
        let state = (
            server.world.master.global.time().0,
            server.world.master.global.clock().total_ticks,
            before,
        );
        // 走关服路径：写 level.dat / data/（含 Time 和 world_clocks），释放锁。
        server.shut_down();
        state
    };
    assert!(saved_time > 0, "第一局确实推进过游戏时间");
    assert!(saved_day_time > 0, "第一局确实推进过昼夜时间");

    let mut reopened = Harness::new_loaded_with_save(2, &tmp.0);
    assert_eq!(
        reopened.world.master.global.time().0,
        saved_time,
        "游戏时间要从 level.dat 的 Time 恢复"
    );
    assert_eq!(
        reopened.world.islands.region.block_ticks.now(),
        saved_time,
        "岛的时钟从恢复的游戏时间起算"
    );
    assert_eq!(
        reopened.world.islands.region.tick.game_time(),
        saved_time,
        "岛的模拟时钟也从恢复的游戏时间起算"
    );
    let clock = reopened.world.master.global.clock();
    assert_eq!(clock.total_ticks, saved_day_time, "昼夜时间接着走");
    assert_eq!(clock.rate, 2.0, "流速也要从 world_clocks.dat 恢复");
    assert!(!clock.paused, "暂停标志也要从 world_clocks.dat 恢复");
    // 全新世界里 world_clocks.dat 写的是默认（0 / rate 1 / 不暂停）的末地时钟。
    assert_eq!(
        reopened
            .world
            .master
            .global
            .clock_named("minecraft:the_end")
            .unwrap()
            .rate,
        1.0
    );

    // 计划刻读盘后的绝对到点时刻和重启前一致（`ensure_loaded` 为了交付区块
    // 可能又走了几刻，所以按存盘时的基准比较），再走几刻仍逐刻同步。
    reopened.ensure_loaded(&[ChunkPos::new(0, 0)]);
    // 区块不在岛上时它的计划刻不走，到点时刻从交付那一刻算起。分离驱动下交付晚一刻，
    // 所以基准也晚一刻。
    // A chunk's scheduled ticks do not advance while it is away; they count from
    // delivery. Under the detached drive delivery is one tick later, and so is the base.
    let delivered_at = saved_time + i64::from(reopened.detached());
    let after: Vec<i64> = reopened
        .world
        .islands
        .region
        .block_ticks
        .pending()
        .map(|tick| tick.trigger_tick - delivered_at)
        .collect();
    assert_eq!(after, before, "重启前后计划刻的相对到点时刻不变");
    let resume_at = reopened.world.master.global.time().0;
    for step in 1..=TICKS_AFTER as i64 {
        reopened.tick();
        assert_eq!(reopened.world.master.global.time().0, resume_at + step);
        assert_eq!(
            reopened.world.islands.region.block_ticks.now(),
            resume_at + step
        );
    }
}

#[test]
fn every_decoded_request_reaches_a_module_without_disconnecting() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    let pos = BlockPos::new(1, -61, 1);

    let requests = [
        PlayRequest::unsigned_chat("hi"),
        PlayRequest::unsigned_command("foo"),
        PlayRequest::ClientCommand {
            action: ClientCommandKind::RequestStats,
        },
        PlayRequest::PlayerInput { flags: 0x21 },
        PlayRequest::PlayerCommand {
            action: PlayerCommandKind::StartSprinting,
            data: 0,
        },
        PlayRequest::PlayerAbilities { flags: 0x02 },
        PlayRequest::Punch,
        PlayRequest::SetCarriedItem { slot: 3 },
        PlayRequest::SetCreativeModeSlot {
            slot: 36,
            stack: ItemStack::new(1, 64),
        },
        PlayRequest::PickItemFromBlock {
            pos,
            include_data: false,
        },
        PlayRequest::PlayerAction {
            action: PlayerActionKind::StartDestroyBlock,
            pos,
            face: Direction::Up,
            sequence: 1,
        },
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 2,
        },
        PlayRequest::UseItem {
            hand: Hand::Off,
            sequence: 3,
            yaw: 0.0,
            pitch: 0.0,
        },
        PlayRequest::EditBook {
            slot: -1,
            pages: vec!["hi".to_owned()],
            title: None,
        },
        // 这三种本来不会发到世界线程。
        PlayRequest::KeepAlive(1),
        PlayRequest::PingRequest(1),
        PlayRequest::Other(13),
    ];
    for request in requests {
        server.request(&client, request);
    }
    server.tick();

    assert!(!client.is_closed());
}

#[test]
fn start_fall_flying_is_refused_with_the_current_flags() {
    let mut server = Harness::new(8);
    server.next_id = 7;
    let client = server.join_and_settle("Kitten");
    client.take_frames();

    server.request(
        &client,
        PlayRequest::PlayerCommand {
            action: PlayerCommandKind::StartFallFlying,
            data: 0,
        },
    );
    server.tick();

    let frames = client.take_frames();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].id, clientbound::SET_ENTITY_DATA);
    assert_eq!(frames[0].body, [0x07, 0x00, 0x00, 0x00, 0xff]);

    server
        .world
        .islands
        .region
        .players
        .get_mut(&client.id)
        .unwrap()
        .sync
        .shared_flags = 0x88;
    server.request(
        &client,
        PlayRequest::PlayerCommand {
            action: PlayerCommandKind::StartFallFlying,
            data: 0,
        },
    );
    server.tick();
    let frames = client.take_frames();
    assert_eq!(frames[0].body, [0x07, 0x00, 0x00, 0x08, 0xff]);
}

#[test]
fn schedule_waits_for_the_rest_of_the_tick() {
    let start = Instant::now();
    let mut schedule = Schedule::starting_at(start);

    assert_eq!(
        schedule.after_tick(start + Duration::from_millis(10)),
        Duration::from_millis(40)
    );
    // 上一次 sleep 多睡了 5 ms，下一次就少等 5 ms，误差不累积。
    assert_eq!(
        schedule.after_tick(start + Duration::from_millis(55)),
        Duration::from_millis(45)
    );
}

#[test]
fn schedule_catches_up_after_a_small_delay() {
    let start = Instant::now();
    let mut schedule = Schedule::starting_at(start);

    // 这一 tick 本该在 0 ms 结束，所以 50、100、150、200 ms 这 4 个 tick 都不用等。
    let mut now = start + Duration::from_millis(200);
    for _ in 0..4 {
        assert_eq!(schedule.after_tick(now), Duration::ZERO);
        assert!(schedule.catching_up(), "连续跑的刻标成追赶");
        now += Duration::from_millis(1);
    }
    assert!(!schedule.after_tick(now).is_zero());
    assert!(!schedule.catching_up(), "重新睡上之后不再是追赶");
}

#[test]
fn schedule_skips_ahead_when_it_is_too_far_behind() {
    let start = Instant::now();
    let mut schedule = Schedule::starting_at(start);

    let now = start + Duration::from_secs(10);
    assert_eq!(schedule.after_tick(now), Duration::ZERO);
    assert!(schedule.skipped_catch_up());

    // 不再补那 10 秒，下一 tick 从现在算起。
    assert_eq!(schedule.after_tick(now), Duration::from_millis(50));
    assert!(!schedule.skipped_catch_up());
}

/// 进服照官方 `PlayerList.placeNewPlayer` → `CachedUserNameToIdResolver.add` 记下档案，
/// 并在这一刻末尾把 `usercache.json` 的内容交给连接层写盘。
///
/// Joining records the profile like vanilla `PlayerList.placeNewPlayer` →
/// `CachedUserNameToIdResolver.add` and hands the `usercache.json` contents to the
/// connection layer at the end of the tick.
#[test]
fn join_remembers_the_profile_for_admin_name_lookups() {
    let mut server = Harness::new(2);
    let (sender, receiver) = std::sync::mpsc::channel();
    server.world.master.global.admin_messages = Some(sender);
    let client = server.join("Kitten");
    server.tick();
    let saved: Vec<_> = receiver
        .try_iter()
        .filter_map(|message| match message {
            crate::admin::AdminMessage::SaveUserCache(entries) => Some(entries),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 1, "一刻只写一次");
    assert_eq!(saved[0].len(), 1);
    assert_eq!(saved[0][0].player.uuid, client.uuid);
    assert_eq!(saved[0][0].player.name, "Kitten");
    assert_eq!(
        server
            .world
            .master
            .global
            .admin
            .known_player("kItTeN")
            .map(|player| player.uuid),
        Some(client.uuid)
    );
}

/// 并行驱动的场景：掉落物、下落方块、TNT 和漏斗各来一点，跑若干刻并收集世界线程
/// 发出的全部字节。线程数只影响怎么算，不影响结果，所以 1 和 4 必须逐位相同。
fn entity_bytes(threads: usize) -> Vec<u8> {
    use mc_bamboo_blocks::{BlockState, entity::Entity};
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    server.set_entity_threads(threads);

    // 一小片石头地面上的相邻物品（会互相合并）、孤立物品、下落沙块和点燃的 TNT。
    let floor = BlockPos::new(8, -61, 8);
    for dx in 0..4 {
        server.set_block(floor.offset(dx, 0, 0), blocks::STONE);
    }
    for dx in 0..3 {
        server.spawn_entity(Entity::ground_item(
            Vec3::new(8.5 + f64::from(dx) * 0.2, -59.5, 8.5),
            ItemStack::new(1, 1),
        ));
    }
    server.spawn_entity(Entity::ground_item(
        Vec3::new(24.5, -59.5, 8.5),
        ItemStack::new(2, 1),
    ));
    server.spawn_entity(Entity::falling_block(
        BlockPos::new(10, -55, 8),
        BlockState(blocks::SAND),
    ));
    server.spawn_entity(Entity::primed_tnt(Vec3::new(12.5, -58.5, 8.5), 0.25));
    // 漏斗：物品落在它里面时会走 `SuckIntoHopper` 命令，落地阶段写容器。
    server.set_block(BlockPos::new(9, -60, 8), blocks::HOPPER);
    server.spawn_entity(Entity::ground_item(
        Vec3::new(9.5, -59.7, 8.5),
        ItemStack::new(3, 1),
    ));

    let mut bytes = Vec::new();
    for _ in 0..12 {
        server.tick();
        for frame in client.take_frames() {
            mc_bamboo_protocol::codec::write_varint(&mut bytes, frame.id);
            bytes.extend_from_slice(&frame.body);
        }
    }
    bytes
}

#[test]
fn transient_block_follows_the_landing_update_before_entity_removal() {
    use mc_bamboo_blocks::{BlockState, entity::Entity};
    for threads in [0, 4] {
        let mut server = Harness::new(2);
        let client = server.join_and_settle("Tester");
        client.take_frames();
        server.set_entity_threads(threads);
        let pos = BlockPos::new(8, -60, 8);
        server.set_block(pos.below(), blocks::STONE);
        server.spawn_entity(Entity::falling_block(
            pos.above().offset(0, 5, 0),
            BlockState(blocks::SAND),
        ));
        let mut frames = Vec::new();
        for _ in 0..30 {
            server.tick();
            frames.extend(client.take_frames());
        }
        let transient = frames
            .iter()
            .position(|f| f.id == clientbound::ADD_TRANSIENT_BLOCK)
            .expect("落沙临时方块");
        assert_eq!(
            frames_with_id(&frames, clientbound::ADD_TRANSIENT_BLOCK).len(),
            1
        );
        assert_eq!(frames[transient - 1].id, clientbound::BLOCK_UPDATE);
        assert_eq!(frames[transient - 1].body, frames[transient].body);
        let mut reader = Reader::new(&frames[transient].body);
        assert_eq!(reader.block_pos().unwrap(), pos);
        assert_eq!(reader.varint().unwrap(), blocks::SAND as i32);
        reader.finish().unwrap();
        assert!(
            frames[transient + 1..]
                .iter()
                .any(|f| f.id == clientbound::REMOVE_ENTITIES)
        );
    }
}

#[test]
fn one_and_four_entity_threads_emit_identical_bytes() {
    let one = entity_bytes(1);
    let four = entity_bytes(4);
    assert!(!one.is_empty(), "场景要真的产生实体同步包");
    assert_eq!(one, four);
}

/// 没有实体互相作用时，并行驱动和精确驱动发出的字节也逐位相同。
/// 设计稿第 13 节第 5 条：差别只来自「看到的别的实体是这一刻开始时的样子」。
#[test]
fn isolated_entities_emit_identical_bytes_in_both_drivers() {
    fn isolated(threads: usize) -> Vec<u8> {
        use mc_bamboo_blocks::entity::Entity;
        use mc_bamboo_protocol::item::ItemStack;

        let mut server = Harness::new(2);
        let client = server.join_and_settle("Kitten");
        client.take_frames();
        server.set_entity_threads(threads);
        // 相距很远的几个孤立物品，物理、随机源、发包顺序都不涉及别的实体。
        for index in 0..3 {
            server.spawn_entity(Entity::ground_item(
                Vec3::new(8.5 + f64::from(index) * 120.0, -59.5, 8.5),
                ItemStack::new(1, 1),
            ));
        }
        let mut bytes = Vec::new();
        for _ in 0..8 {
            server.tick();
            for frame in client.take_frames() {
                bytes.extend_from_slice(&(frame.id as u64).to_le_bytes());
                bytes.extend_from_slice(&frame.body);
            }
        }
        bytes
    }
    let precise = isolated(0);
    let parallel = isolated(4);
    assert!(!precise.is_empty());
    assert_eq!(precise, parallel);
}

/// 移动中的活塞：`moving_piston` 的碰撞形状来自方块实体，只读视图在这一格要和
/// 精确驱动给出同一个 `isFaceSturdy` 答案。物品泡在下落的水里时，
/// `FlowingFluid.getFlow` 会查四周这一面结不结实，两种驱动因此必须逐刻一致。
fn moving_piston_entity_snapshots(threads: usize) -> Vec<(Vec3, Vec3, i32, bool)> {
    use mc_bamboo_blocks::{
        BlockState, archive::create_block_entity, entity::Entity, state::LEVEL,
    };
    use mc_bamboo_data::blocks;
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    server.set_entity_threads(threads);

    let piston_pos = BlockPos::new(9, -60, 8);
    server.set_block(piston_pos, blocks::MOVING_PISTON);
    let tag = Tag::Compound(vec![
        (
            "blockState".to_owned(),
            Tag::String("minecraft:stone".to_owned()),
        ),
        ("facing".to_owned(), Tag::Byte(1)),
        ("progress".to_owned(), Tag::Float(0.5)),
        ("extending".to_owned(), Tag::Byte(1)),
        ("source".to_owned(), Tag::Byte(0)),
    ]);
    let entity = create_block_entity(
        "minecraft:piston",
        piston_pos,
        BlockState(blocks::MOVING_PISTON),
        &tag,
    )
    .expect("活塞方块实体")
    .expect("类型已知");
    server.region().block_entities.insert(entity);

    // 下落的水在活塞旁边，物品泡在里面。流动的水会查四周的 `isFaceSturdy`。
    let water = BlockPos::new(8, -60, 8);
    server.set_block(water, BlockState::WATER.with(LEVEL, 8).0);
    server.set_block(water.above(), BlockState::WATER.0);
    let mut item = Entity::ground_item_with_delta(
        Vec3::new(8.5, -59.5, 8.5),
        ItemStack::new(1, 1),
        Vec3::new(0.0, 0.0, 0.0),
    );
    item.ground_mut().unwrap().set_pickup_delay(1000);
    server.spawn_entity(item);

    let _ = client.take_frames();
    let mut snapshots = Vec::new();
    for _ in 0..6 {
        server.tick();
        for uid in server.world_region().entities.ids() {
            let entity = server.world_region().entities.get(uid).expect("物品还在");
            snapshots.push((
                entity.position,
                entity.delta,
                entity.ground().map_or(-1, |item| item.age),
                entity.on_ground,
            ));
        }
    }
    snapshots
}

#[test]
fn moving_piston_entities_match_in_both_drivers() {
    let precise = moving_piston_entity_snapshots(0);
    let parallel = moving_piston_entity_snapshots(4);
    assert!(!precise.is_empty());
    assert_eq!(precise, parallel);
}

/// 掉落物和下落方块落在一台正在伸缩的活塞上。形状来自方块实体，两种驱动都必须
/// 用同一份按位置拷出的形状，逐刻位置、速度、落地标记要一样。
///
/// Items and falling blocks land on a piston mid-animation. The shape comes from the
/// block entity, so both drivers must use the same per-position snapshot and agree
/// on every tick's position, velocity and grounding.
fn landing_on_moving_piston(threads: usize) -> Vec<(i32, Vec3, Vec3, bool)> {
    use mc_bamboo_blocks::{BlockState, archive::create_block_entity, entity::Entity};
    use mc_bamboo_data::blocks;
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    server.set_entity_threads(threads);

    // 这一格是 moving_piston，形状是「被推的石头」朝上平移的半格；再放一台正在
    // 缩回的源活塞，两种方向的形状都要被实体碰到。
    let extending = BlockPos::new(9, -60, 8);
    let retracting = BlockPos::new(11, -60, 8);
    for pos in [extending, retracting] {
        server.set_block(pos, blocks::MOVING_PISTON);
    }
    let piston = |pos: BlockPos, tag: Vec<(String, Tag)>| {
        create_block_entity(
            "minecraft:piston",
            pos,
            BlockState(blocks::MOVING_PISTON),
            &Tag::Compound(tag),
        )
        .expect("活塞方块实体")
        .expect("类型已知")
    };
    server.region().block_entities.insert(piston(
        extending,
        vec![
            (
                "blockState".to_owned(),
                Tag::String("minecraft:stone".to_owned()),
            ),
            ("facing".to_owned(), Tag::Byte(1)),
            ("progress".to_owned(), Tag::Float(0.5)),
            ("extending".to_owned(), Tag::Byte(1)),
            ("source".to_owned(), Tag::Byte(0)),
        ],
    ));
    server.region().block_entities.insert(piston(
        retracting,
        vec![
            (
                "blockState".to_owned(),
                Tag::String("minecraft:piston".to_owned()),
            ),
            ("facing".to_owned(), Tag::Byte(1)),
            ("progress".to_owned(), Tag::Float(0.5)),
            ("extending".to_owned(), Tag::Byte(0)),
            ("source".to_owned(), Tag::Byte(1)),
        ],
    ));

    let mut item = Entity::ground_item_with_delta(
        Vec3::new(9.5, -57.5, 8.5),
        ItemStack::new(1, 1),
        Vec3::default(),
    );
    item.ground_mut().unwrap().set_pickup_delay(1000);
    server.spawn_entity(item);
    server.spawn_entity(Entity::falling_block(
        BlockPos::new(11, -56, 8),
        BlockState(blocks::SAND),
    ));

    let mut snapshots = Vec::new();
    for _ in 0..16 {
        server.tick();
        for uid in server.world_region().entities.ids() {
            let entity = server.world_region().entities.get(uid).expect("实体还在");
            snapshots.push((entity.id, entity.position, entity.delta, entity.on_ground));
        }
    }
    snapshots
}

#[test]
fn falling_entities_land_on_moving_pistons_in_both_drivers() {
    let precise = landing_on_moving_piston(0);
    let parallel = landing_on_moving_piston(4);
    // 有方块实体时物品会停在移动活塞平移后的那一层，不会一直往下掉。
    assert!(
        precise
            .iter()
            .any(|(_, position, _, on_ground)| *on_ground && (position.y - -59.0).abs() < 1.0e-6),
        "有方块实体时实体要落在移动活塞上"
    );
    assert!(!precise.is_empty());
    assert_eq!(precise, parallel);
}

/// 没有方块实体时官方给 `Shapes.empty()`，实体要穿过去。两种驱动也一致。
#[test]
fn moving_piston_without_block_entity_is_empty_in_both_drivers() {
    fn fall(threads: usize) -> Vec<(Vec3, bool)> {
        use mc_bamboo_blocks::{BlockState, entity::Entity};
        use mc_bamboo_data::blocks;

        let mut server = Harness::new(2);
        let client = server.join_and_settle("Kitten");
        client.take_frames();
        server.set_entity_threads(threads);
        server.set_block(BlockPos::new(9, -60, 8), blocks::MOVING_PISTON);
        server.spawn_entity(Entity::falling_block(
            BlockPos::new(9, -56, 8),
            BlockState(blocks::SAND),
        ));
        let mut snapshots = Vec::new();
        for _ in 0..6 {
            server.tick();
            let region = server.world_region();
            let uid = *region.entities.ids().first().expect("下落方块还在");
            let entity = region.entities.get(uid).expect("下落方块还在");
            snapshots.push((entity.position, entity.on_ground));
        }
        snapshots
    }
    let precise = fall(0);
    let parallel = fall(4);
    // 没有方块实体时形状是空的，这几刻里不会落地。
    assert!(
        precise.iter().all(|(_, on_ground)| !on_ground),
        "没有方块实体时 moving_piston 是空形状"
    );
    assert!(!precise.is_empty());
    assert_eq!(precise, parallel);
}

/// 开着盖子的潜影盒、随机偏移的竹子、细雪和脚手架：这些 `dynamicShape` 方块的
/// 碰撞形状按状态或方块实体变化。两种驱动逐刻都要读到同一份形状。
fn dynamic_shape_entities(threads: usize) -> Vec<(i32, Vec3, Vec3, bool)> {
    use mc_bamboo_blocks::{BlockState, ShulkerBoxEntity, entity::Entity};
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    client.take_frames();
    server.set_entity_threads(threads);

    let base_y = -60;
    let cells = [
        (8, blocks::SHULKER_BOX),
        (10, blocks::BAMBOO),
        (12, blocks::POWDER_SNOW),
        (14, blocks::SCAFFOLDING),
        (16, blocks::POINTED_DRIPSTONE),
    ];
    for (x, state) in cells {
        server.set_block(BlockPos::new(x, base_y, 8), state);
    }
    let shulker_pos = BlockPos::new(8, base_y, 8);
    let mut shulker = ShulkerBoxEntity::new(shulker_pos);
    shulker.set_progress(1.0);
    server.region().block_entities.insert(Box::new(shulker));

    // 落上、横穿（贴着一侧）、从下面竖直穿过，三种撞法都要覆盖。
    for (x, _) in cells {
        let mut item = Entity::ground_item_with_delta(
            Vec3::new(f64::from(x) + 0.5, f64::from(base_y) + 4.0, 8.5),
            ItemStack::new(1, 1),
            Vec3::default(),
        );
        item.ground_mut().unwrap().set_pickup_delay(1000);
        server.spawn_entity(item);
        let mut side = Entity::ground_item_with_delta(
            Vec3::new(f64::from(x) + 0.5, f64::from(base_y) + 0.5, 8.5),
            ItemStack::new(1, 1),
            Vec3::new(0.6, 0.0, 0.0),
        );
        side.ground_mut().unwrap().set_pickup_delay(1000);
        server.spawn_entity(side);
    }
    server.spawn_entity(Entity::falling_block(
        BlockPos::new(8, base_y + 4, 8),
        BlockState(blocks::SAND),
    ));

    let mut snapshots = Vec::new();
    for _ in 0..20 {
        server.tick();
        for uid in server.world_region().entities.ids() {
            let entity = server.world_region().entities.get(uid).expect("实体还在");
            snapshots.push((entity.id, entity.position, entity.delta, entity.on_ground));
        }
    }
    snapshots
}

#[test]
fn dynamic_shape_entities_match_in_both_drivers() {
    let precise = dynamic_shape_entities(0);
    let parallel = dynamic_shape_entities(4);
    assert!(precise.len() > 100, "要有逐刻的实体快照");
    assert_eq!(precise, parallel);
}

/// 崩溃测试的具体方块路径：`/setblock` 之后 `save-all flush`，
/// 盘上要真的能读出那一格（用同一个 `world-block` 的解码路径）。
#[test]
fn setblock_then_save_all_flush_persists_the_block() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_storage::{
        anvil::{RegionCompression, RegionFile},
        world_dir::WorldDir,
    };

    let tmp = D6TempDir::new("setblock-persist");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let client = server.join("Admin");
    server.tick();
    client.take_frames();
    let pos = BlockPos::new(5, -59, 5);
    let chunk = ChunkPos::new(0, 0);
    server.ensure_loaded(&[chunk]);
    server
        .world
        .islands
        .region
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;

    server.request(
        &client,
        PlayRequest::unsigned_command("setblock 5 -59 5 minecraft:diamond_block"),
    );
    server.tick();
    assert_eq!(
        server.world.islands.region.chunks.block(pos),
        Some(blocks::DIAMOND_BLOCK)
    );
    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: true,
            source: client.id,
        });
    for _ in 0..6 {
        server.tick();
    }
    server.world.master.host.flush_io();
    server.tick();
    let path = dir
        .region_dir(mc_bamboo_core::DimId::Overworld)
        .join("r.0.0.mca");
    assert!(path.exists(), "区块区域文件已经写出");
    let mut region = RegionFile::open(
        &path,
        dir.region_dir(mc_bamboo_core::DimId::Overworld),
        RegionCompression::Zlib,
    )
    .expect("区域文件能打开");
    let bytes = region.read(chunk, 32 << 20).unwrap().expect("区块在盘上");
    let decoded = mc_bamboo_storage::chunk_nbt::decode_bytes(&bytes).expect("官方格式能解");
    assert_eq!(
        decoded.column.chunk().block(5, -59, 5),
        blocks::DIAMOND_BLOCK,
        "kill -9 之前改的那一格要在盘上"
    );
}

/// 每个世界一个实体 ID 分配器，从 `FIRST_ENTITY_ID` 起；两个世界互不影响
/// （不是进程级静态量），岛的实体表拿的就是这个世界的句柄。
///
/// One entity-id allocator per world, starting at `FIRST_ENTITY_ID`; two worlds
/// stay independent (no process-wide static), and the island's store holds the
/// world's handle.
#[test]
fn each_world_has_its_own_entity_id_allocator() {
    use mc_bamboo_blocks::entity::{Entity, FIRST_ENTITY_ID};
    let mut first = Harness::new(8);
    let second = Harness::new(8);
    let item = || {
        Entity::ground_item(
            mc_bamboo_core::Vec3::new(0.5, -60.0, 0.5),
            mc_bamboo_protocol::item::ItemStack::new(1, 1),
        )
    };
    let entities = &mut first.world.islands.region.entities;
    assert_eq!(entities.spawn(item()), FIRST_ENTITY_ID);
    assert_eq!(entities.spawn(item()), FIRST_ENTITY_ID + 1);
    let other = &second.world.islands.region.entities;
    assert_eq!(other.ids_handle().peek(), FIRST_ENTITY_ID);
    assert!(!other.ids_handle().same_counter(entities.ids_handle()));
}

/// 岛的时钟从世界时间起算、每刻和它一起加一；计划刻队列的时钟跟的是岛的时钟，
/// 不是世界时间：把岛的时钟平移之后，队列的 `now` 跟着走，世界时间不动。
///
/// The island clock starts at the world time and advances with it; the
/// scheduled-tick clock follows the island clock, not the world time.
#[test]
fn the_island_clock_drives_scheduled_ticks() {
    let mut server = Harness::new(8);
    for _ in 0..5 {
        server.tick();
        let region = &server.world.islands.region;
        let time = server.world.master.global.time().0;
        assert_eq!(region.tick.game_time(), time);
        assert_eq!(region.block_ticks.now(), time);
    }
    server.world.islands.region.rebase_clock(1_000);
    server.tick();
    let time = server.world.master.global.time().0;
    let region = &server.world.islands.region;
    assert_eq!(time, 6);
    assert_eq!(region.tick.game_time(), 1_006);
    assert_eq!(region.block_ticks.now(), 1_006);
}

/// 首击走原版键，冷却期内第二击靠包里的标签生效，两个事件都用本世界的编号。
/// A pack tag permits the second hit during cooldown. Both events carry world ids.
#[test]
fn damage_command_uses_the_bound_type_for_cooldown_and_packets() {
    let dir = super::datapack_tests::WorldDir::new("damage-type");
    dir.write(
        "datapacks/counter/data/counter/damage_type/zzz.json",
        r#"{"message_id":"newHit","scaling":"never","exhaustion":0.375,"effects":"burning"}"#,
    );
    dir.write(
        "datapacks/counter/data/minecraft/tags/damage_type/bypasses_cooldown.json",
        r#"{"values":["counter:zzz"]}"#,
    );
    let mut server = Harness::new_loaded_with_save(2, dir.root());
    let client = server.join("Kitten");
    server.load_player(&client);
    server.tick();
    server
        .world
        .islands
        .region
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;
    server.request(
        &client,
        PlayRequest::unsigned_command("gamemode survival @s"),
    );
    server.tick();
    client.take_frames();
    let drown = mc_bamboo_data::damage_type_id("minecraft:drown").unwrap();
    for (command, expected, health) in [
        ("damage @s 2 minecraft:drown", drown, 18.0),
        ("damage @s 1 counter:zzz", 51, 17.0),
    ] {
        server.request(&client, PlayRequest::unsigned_command(command));
        server.tick();
        assert_eq!(
            server.world.islands.region.players[&client.id]
                .health
                .health,
            health
        );
        let frames = client.take_frames();
        let event = frames
            .iter()
            .find(|frame| frame.id == clientbound::DAMAGE_EVENT)
            .unwrap();
        let mut reader = Reader::new(&event.body);
        assert_eq!(reader.varint().unwrap(), client.id.0);
        assert_eq!(reader.varint().unwrap(), expected);
    }
}

/// `/damage` 对玩家：难度缩放、护甲、吸收和出站包。这一期血量归零不触发死亡。
#[test]
fn damage_command_hurts_a_player_and_sends_health_packets() {
    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    // 客户端加载完才吃伤害（`ServerPlayer.isInvulnerableTo`）。
    // Damage only lands once the client has loaded (`ServerPlayer.isInvulnerableTo`).
    server.load_player(&client);
    server.tick();
    client.take_frames();
    server
        .world
        .islands
        .region
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;

    // 缺省是创造模式（能力无敌），先切到生存。
    server.request(
        &client,
        PlayRequest::unsigned_command("gamemode survival @s"),
    );
    server.tick();
    client.take_frames();
    server.request(&client, PlayRequest::unsigned_command("damage @s 5"));
    server.tick();
    let player = server.world.islands.region.players.get(&client.id).unwrap();
    assert_eq!(player.health.health, 15.0);
    assert_eq!(player.health.damage_cooldown, 19);
    assert_eq!(player.health.hurt_time, 9);
    let ids: Vec<i32> = client.take_frames().iter().map(|frame| frame.id).collect();
    assert!(ids.contains(&clientbound::SET_HEALTH), "{ids:?}");
    assert!(ids.contains(&clientbound::DAMAGE_EVENT), "{ids:?}");

    // 冷却期内同样大小的伤害打不进来；`/damage` 明确报错。
    server.request(&client, PlayRequest::unsigned_command("damage @s 5"));
    server.tick();
    assert_eq!(
        server
            .world
            .islands
            .region
            .players
            .get(&client.id)
            .unwrap()
            .health
            .health,
        15.0
    );
}

/// 激流在父类的移动中命中。主手为空时充能周期为 5 刻，碰撞读到 2.5 / 5。
/// Riptide hits during parent travel. An empty main hand gives a charge of 2.5 / 5.
#[test]
fn riptide_contact_uses_the_charge_before_the_tick_increment() {
    use mc_bamboo_blocks::entity::{Entity, KindPublic};
    use mc_bamboo_core::Hand;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(8);
    let client = server.join("Surfer");
    server.tick();
    let region = &mut server.world.islands.region;
    let player = region.players.get_mut(&client.id).unwrap();
    let trident = ItemStack::new(mc_bamboo_data::items::TRIDENT, 1);
    let slot = player.inventory.hand_slot(Hand::Off);
    player.inventory.slots[slot] = trident.clone();
    player.attack_strength_ticker = 2;
    let cow = region.entities.spawn(Entity::cow(player.position()));
    crate::player_auto_spin::start(region, client.id, 20, 8.0, trident, Hand::Off);
    server.tick();

    let region = &server.world.islands.region;
    let KindPublic::Mob(cow) = &region.entities.public_at(cow).unwrap().kind else {
        panic!("expected cow");
    };
    assert_eq!(cow.health.to_bits(), (10.0_f32 - 8.0 * 0.4).to_bits());
    assert_eq!(region.players[&client.id].attack_strength_ticker, 1);
}

/// 左键打牛：满充能空手一次 `player_attack` 伤害是 1（玩家的
/// `ATTACK_DAMAGE` 基值 1.0 × 满充能系数 1.0）。
#[test]
fn left_click_attack_hurts_a_cow() {
    use mc_bamboo_blocks::entity::Entity;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    // 牛放在玩家身边，够距判定才会通过。
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(position));
    region
        .players
        .get_mut(&client.id)
        .unwrap()
        .attack_strength_ticker = 100;
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let health = server
        .world
        .islands
        .region
        .entities
        .public_at(cow)
        .and_then(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.health),
            _ => None,
        });
    assert_eq!(health, Some(9.0), "满充能空手一次攻击扣 1 点");
}

/// `handleAttack` 的够距是「实体交互距离（生存 3.0）＋ 3.0 缓冲」，量的是眼睛到
/// 目标碰撞盒的距离，闭区间。牛盒 0.9×1.4、眼睛高 1.62：D=6.4 命中、D=6.5 不中；
/// 旧的方块交互距离（4.5 + 3.0）会把 6.5 也判成命中。
///
/// `handleAttack`'s reach is the entity interaction range (3.0 in survival) plus
/// a 3.0 buffer, measured from the eye to the target's collision box as a closed
/// interval. With a 0.9×1.4 cow and a 1.62 eye height, D=6.4 hits and D=6.5
/// misses; the old block-interaction reach (4.5 + 3.0) would accept 6.5.
#[test]
fn attack_reach_uses_the_entity_interaction_range() {
    use mc_bamboo_blocks::entity::Entity;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    // 生存模式的攻击距离是 3.0 + 3.0；创造模式是 5.0 + 3.0。
    //
    // Survival attack reach is 3.0 + 3.0; creative is 5.0 + 3.0.
    region.players.get_mut(&client.id).unwrap().game_mode = GameMode::Survival;
    let position = region.players.get(&client.id).unwrap().position();
    let near = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 6.4,
        position.y,
        position.z,
    )));
    let far = region.entities.spawn(Entity::cow(Vec3::new(
        position.x - 6.5,
        position.y,
        position.z,
    )));
    region
        .players
        .get_mut(&client.id)
        .unwrap()
        .attack_strength_ticker = 100;

    // 近处那头打得中。
    // The near cow is hit.
    server.request(&client, PlayRequest::Attack { entity_id: near });
    server.tick();
    let health = |server: &Harness, id: i32| {
        server
            .world
            .islands
            .region
            .entities
            .public_at(id)
            .and_then(|public| match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.health),
                _ => None,
            })
    };
    assert_eq!(health(&server, near), Some(9.0));

    // 远处那头超出 6.0，攻击被丢弃。
    // The far cow is past 6.0, so the attack is dropped.
    server
        .world
        .islands
        .region
        .players
        .get_mut(&client.id)
        .unwrap()
        .attack_strength_ticker = 100;
    server.request(&client, PlayRequest::Attack { entity_id: far });
    server.tick();
    assert_eq!(health(&server, far), Some(10.0));
}

/// 满充能下落暴击：暴击动画、攻击音效和伤害指示粒子都真的发到客户端，
/// 不是只生成效果就丢掉。
///
/// A full-strength falling critical sends its critical animation, attack sound
/// and damage-indicator particles to clients, not just into an internal queue.
#[test]
fn a_critical_attack_emits_its_packets() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::{items, packets::play::clientbound};
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(position));
    {
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(items::DIAMOND_SWORD, 1);
        player.attack_strength_ticker = 100;
        player.motion.fall_distance = 2.0;
        player.on_ground = false;
        player.last_main_hand_item = player.inventory.held(Hand::Main).clone();
        crate::player_attributes::rebuild_player(player, false);
    }
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let frames = client.take_frames();
    let has = |id: i32| frames.iter().any(|frame| frame.id == id);
    assert!(
        has(clientbound::ANIMATE),
        "CRITICAL_HIT animation must reach the client"
    );
    assert!(
        has(clientbound::SOUND),
        "the attack sound must reach the client"
    );
    assert!(
        has(clientbound::LEVEL_PARTICLES),
        "damage-indicator particles must reach the client"
    );
}

/// 满充能剑横扫时，火焰附加按官方 `doSweepAttack` 对横扫命中的目标也生效，
/// 不只点燃主目标。
///
/// A full-strength sword sweep with Fire Aspect ignites swept targets too, not
/// just the main target, per vanilla `doSweepAttack`.
#[test]
fn a_sweep_ignites_swept_targets_with_fire_aspect() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    // 主目标和横扫目标相邻，都落在主目标 inflate(1, 0.25, 1) 盒内、离玩家 < 3 格。
    // The main and swept targets sit next to each other, inside the swept box
    // and within 3 blocks of the player.
    let main = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.0,
        position.y,
        position.z,
    )));
    let swept = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.5,
        position.y,
        position.z,
    )));
    let fire_aspect = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| {
            registry
                .entries
                .iter()
                .position(|entry| *entry == "minecraft:fire_aspect")
        })
        .expect("fire_aspect exists") as i32;
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(fire_aspect, 2)])),
    );
    let (added, removed) = patch.to_opaque();
    let weapon = ItemStack {
        item: mc_bamboo_data::items::DIAMOND_SWORD,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    };
    {
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = weapon.clone();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.last_main_hand_item = weapon;
        crate::player_attributes::rebuild_player(player, false);
    }
    server.request(&client, PlayRequest::Attack { entity_id: main });
    server.tick();
    let entities = &server.world.islands.region.entities;
    let fire = |uid: i32| {
        entities
            .get(uid)
            .map_or(0, |entity| entity.remaining_fire_ticks)
    };
    assert!(fire(main) > 0, "the main target must be ignited");
    assert!(fire(swept) > 0, "the swept target must be ignited too");
}

/// 玩家互打（`pvp` 为真）：伤害落在另一名玩家身上，火焰附加点燃它，额外击退
/// 把速度包发过去，而服务端速度照官方 `ServerPlayer.syncVelocity` 分支改回受击
/// 前的值；横扫也把旁边的玩家算进候选。
///
/// Player-versus-player with `pvp` on: the hit lands on the other player, Fire
/// Aspect ignites them, the extra knockback sends them a velocity packet, and
/// the server-side velocity is put back as vanilla's `ServerPlayer.syncVelocity`
/// branch does. Sweeping counts nearby players too.
#[test]
fn melee_attack_hits_another_player() {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    let mut server = Harness::new(8);
    let attacker = server.join("Kitten");
    let victim = server.join("Puppy");
    let bystander = server.join("Bunny");
    // 客户端加载完才吃伤害（`ServerPlayer.isInvulnerableTo`）。
    // Damage only lands once the client has loaded (`ServerPlayer.isInvulnerableTo`).
    for client in [&attacker, &victim, &bystander] {
        server.load_player(client);
    }
    // 已加载模式下起点没有区块：等脚下的区块到了再打，受击者才会落地。
    // In loaded mode nothing is loaded at first: wait for the chunks so the
    // victim can land after the hit.
    for client in [&attacker, &victim, &bystander] {
        server.receive_all_chunks(client);
    }
    server.tick();
    attacker.take_frames();
    victim.take_frames();
    bystander.take_frames();
    let region = &mut server.world.islands.region;
    assert!(
        region.global.rules.bool(mc_bamboo_data::gamerules::PVP),
        "pvp defaults to true"
    );
    let base = region.players.get(&attacker.id).unwrap().position();
    {
        let (players, grid) = (&mut region.players, &mut region.player_grid);
        for id in [attacker.id, victim.id, bystander.id] {
            let player = players.get_mut(&id).unwrap();
            player.game_mode = GameMode::Survival;
            player.health.health = 20.0;
        }
        players
            .get_mut(&attacker.id)
            .unwrap()
            .set_position(grid, base);
        players
            .get_mut(&victim.id)
            .unwrap()
            .set_position(grid, Vec3::new(base.x + 2.0, base.y, base.z));
        players
            .get_mut(&bystander.id)
            .unwrap()
            .set_position(grid, Vec3::new(base.x + 2.5, base.y, base.z));
    }
    let fire_aspect = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| {
            registry
                .entries
                .iter()
                .position(|entry| *entry == "minecraft:fire_aspect")
        })
        .expect("fire_aspect exists") as i32;
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(fire_aspect, 2)])),
    );
    let (added, removed) = patch.to_opaque();
    let weapon = ItemStack {
        item: mc_bamboo_data::items::DIAMOND_SWORD,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    };
    let victim_delta = {
        let player = region.players.get_mut(&attacker.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = weapon.clone();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.last_main_hand_item = weapon;
        crate::player_attributes::rebuild_player(player, false);
        region.players.get(&victim.id).unwrap().motion.delta
    };
    server.request(
        &attacker,
        PlayRequest::Attack {
            entity_id: victim.id.0,
        },
    );
    server.tick();
    let region = &server.world.islands.region;
    let target = region.players.get(&victim.id).expect("victim");
    assert!(target.health.health < 20.0, "the victim must take damage");
    assert!(
        target.environment.remaining_fire_ticks > 0,
        "Fire Aspect must ignite the player victim"
    );
    // 官方把速度包发出去之后恢复受击前的速度。
    // Vanilla restores the pre-hit velocity after sending the packet.
    assert_eq!(
        target.motion.delta, victim_delta,
        "the server keeps the pre-hit velocity for a player target"
    );
    let victim_motions = |frames: Vec<Frame>| {
        frames
            .into_iter()
            .filter(|frame| frame.id == clientbound::SET_ENTITY_MOTION)
            .filter_map(|frame| {
                let mut reader = Reader::new(&frame.body);
                (reader.varint().ok()? == victim.id.0).then(|| reader.rest().to_vec())
            })
            .collect::<Vec<_>>()
    };
    let knockback = victim_motions(victim.take_frames());
    let tracked = victim_motions(attacker.take_frames());
    assert_eq!(knockback.len(), 1);
    assert!(!tracked.contains(&knockback[0]));
    // 旁观者看到的是恢复后的落地速度。 / Viewers see the restored velocity after landing.
    assert_eq!(tracked, [[0xf9, 0xff, 0x7f, 0xfe, 0xeb, 0xed]]);
    let swept = region.players.get(&bystander.id).expect("bystander");
    assert!(
        swept.health.health < 20.0,
        "the swept player must take damage"
    );
}

/// 某类包里每条帧的首个 VarInt：音效注册表 ID 加一，或粒子 ID。
///
/// The first VarInt of each frame with the given packet id: a sound registry
/// id plus one, or a particle id.
fn first_varints(frames: &[Frame], packet_id: i32) -> Vec<i32> {
    frames
        .iter()
        .filter(|frame| frame.id == packet_id)
        .filter_map(|frame| Reader::new(&frame.body).varint().ok())
        .collect()
}

/// `ClientboundAnimatePacket` 帧里的动作字节（在实体 ID 的 VarInt 之后）。
///
/// The action byte of each `ClientboundAnimatePacket` frame, after the entity
/// id VarInt.
fn animate_actions(frames: &[Frame]) -> Vec<u8> {
    frames
        .iter()
        .filter(|frame| frame.id == clientbound::ANIMATE)
        .filter_map(|frame| frame.body.last().copied())
        .collect()
}

/// 音效包里的注册表 ID（`Sound.write_body` 发的是 `id + 1`）。
///
/// Sound registry ids from the sound packets (`Sound.write_body` sends `id + 1`).
pub(crate) fn sound_event_ids(frames: &[Frame]) -> Vec<i32> {
    first_varints(frames, clientbound::SOUND)
        .into_iter()
        .map(|id| id - 1)
        .collect()
}

/// 满充能剑横扫：`PLAYER_ATTACK_SWEEP` 音效和 `SWEEP_ATTACK` 粒子都真的发到
/// 客户端，横扫命中的第二头牛也掉血。弓箭曾出过「生成了效果却没发出去」的问题，
/// 这里按音效注册表 ID 和粒子 ID 精确断言，避免只查包类型漏掉漏发。
///
/// A full-strength sword sweep sends its `PLAYER_ATTACK_SWEEP` sound and
/// `SWEEP_ATTACK` particle to clients and damages the nearby cow. The bow path
/// once recorded effects without delivering them, so assert on specific sound
/// and particle ids instead of only packet types.
#[test]
fn a_sweep_attack_emits_its_sound_and_particle() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{items, registries::particle_type, sounds};
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    // 主目标和横扫目标相邻，都落在主目标 inflate(1, 0.25, 1) 盒内、离玩家 < 3 格。
    //
    // The main and swept targets sit next to each other, inside the swept box
    // and within 3 blocks of the player.
    let main = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.0,
        position.y,
        position.z,
    )));
    let swept = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.5,
        position.y,
        position.z,
    )));
    {
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        let weapon = ItemStack::new(items::DIAMOND_SWORD, 1);
        player.inventory.slots[slot] = weapon.clone();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.last_main_hand_item = weapon;
        crate::player_attributes::rebuild_player(player, false);
    }
    server.request(&client, PlayRequest::Attack { entity_id: main });
    server.tick();
    let frames = client.take_frames();

    let sweep_sound = i32::from(sounds::sound_event("minecraft:entity.player.attack.sweep"));
    assert!(
        sound_event_ids(&frames).contains(&sweep_sound),
        "the sweep attack sound must reach the client"
    );
    assert!(
        first_varints(&frames, clientbound::LEVEL_PARTICLES).contains(&particle_type::SWEEP_ATTACK),
        "the sweep attack particle must reach the client"
    );
    let swept_health = server
        .world
        .islands
        .region
        .entities
        .public_at(swept)
        .and_then(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.health),
            _ => None,
        });
    assert!(
        swept_health.is_some_and(|health| health < 10.0),
        "the swept cow must take damage"
    );
}

/// 横扫候选按主目标**整个碰撞盒** `inflate(1, 0.25, 1)` 与候选碰撞盒相交判定，
/// 不是按位置点：牛宽 0.9，第二头牛在 z+1.5 处位置已超出旧窗口（0.45 + 1 = 1.45），
/// 但两个碰撞盒仍然相交，官方会扫到它。
///
/// Sweep candidates are the mobs whose collision box intersects the main target's
/// whole box inflated by (1, 0.25, 1), not a position test: a cow 0.9 wide at
/// z+1.5 is outside the old window (0.45 + 1 = 1.45) by position, yet the two
/// boxes still intersect, so vanilla sweeps it.
#[test]
fn sweep_uses_the_target_collision_box() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let main = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.0,
        position.y,
        position.z,
    )));
    let edge = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.0,
        position.y,
        position.z + 1.5,
    )));
    {
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        let weapon = ItemStack::new(items::DIAMOND_SWORD, 1);
        player.inventory.slots[slot] = weapon.clone();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.last_main_hand_item = weapon;
        crate::player_attributes::rebuild_player(player, false);
    }
    server.request(&client, PlayRequest::Attack { entity_id: main });
    server.tick();
    let health = |server: &Harness, id: i32| {
        server
            .world
            .islands
            .region
            .entities
            .public_at(id)
            .and_then(|public| match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.health),
                _ => None,
            })
    };
    assert!(
        health(&server, main).is_some_and(|hp| hp < 10.0),
        "the main cow is hit"
    );
    assert!(
        health(&server, edge).is_some_and(|hp| hp < 10.0),
        "a cow whose box touches the inflated box is swept"
    );
}

/// 附魔加成 > 0 的满充能攻击发 `MAGIC_CRITICAL_HIT` 动画；这一击不是下落暴击，
/// 所以不发 `CRITICAL_HIT`。两种动作按 `ClientboundAnimatePacket` 的字节值区分。
///
/// A full-strength hit with a positive enchantment boost sends the
/// `MAGIC_CRITICAL_HIT` animation; it is not a falling critical, so no
/// `CRITICAL_HIT`. The two actions are told apart by their animate byte values.
#[test]
fn an_enchanted_attack_emits_the_magic_critical_animation() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{items, registries::data_component_type};
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        item::ItemStack,
        packet::play::Animate,
    };

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(Vec3::new(
        position.x + 2.0,
        position.y,
        position.z,
    )));
    let sharpness = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| {
            registry
                .entries
                .iter()
                .position(|entry| *entry == "minecraft:sharpness")
        })
        .expect("sharpness exists") as i32;
    let mut patch = ComponentPatch::new();
    patch.put(
        data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(sharpness, 3)])),
    );
    let (added, removed) = patch.to_opaque();
    let weapon = ItemStack {
        item: items::DIAMOND_SWORD,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    };
    {
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = weapon.clone();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
        player.last_main_hand_item = weapon;
        crate::player_attributes::rebuild_player(player, false);
    }
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let actions = animate_actions(&client.take_frames());
    assert!(
        actions.contains(&Animate::MAGIC_CRITICAL_HIT),
        "the magic-critical animation must reach the client"
    );
    assert!(
        !actions.contains(&Animate::CRITICAL_HIT),
        "a non-critical attack must not send the critical animation"
    );
}

/// 非满充能空手攻击发 `PLAYER_ATTACK_WEAK` 音效，不发 strong / crit / sweep 音效。
///
/// A non-full-strength empty-hand attack sends the `PLAYER_ATTACK_WEAK` sound,
/// not the strong / crit / sweep sounds.
#[test]
fn a_weak_attack_emits_its_sound() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_data::sounds;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(position));
    region
        .players
        .get_mut(&client.id)
        .unwrap()
        .attack_strength_ticker = 0;
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let ids = sound_event_ids(&client.take_frames());
    let sound = |name| i32::from(sounds::sound_event(name));
    assert!(
        ids.contains(&sound("minecraft:entity.player.attack.weak")),
        "the weak attack sound must reach the client"
    );
    for absent in [
        "minecraft:entity.player.attack.strong",
        "minecraft:entity.player.attack.crit",
        "minecraft:entity.player.attack.sweep",
    ] {
        assert!(
            !ids.contains(&sound(absent)),
            "the {absent} sound must not be sent"
        );
    }
}

/// 满充能空手攻击（够距、非暴击、非疾跑，空手不会横扫）发
/// `PLAYER_ATTACK_STRONG` 音效，不发 weak / crit / sweep 音效。按音效注册表 ID
/// 精确断言，补上 `a_weak_attack_emits_its_sound` 没覆盖到的 strong 分支。
///
/// A full-strength empty-hand attack (in range, non-critical, non-sprint; an
/// empty hand never sweeps) sends `PLAYER_ATTACK_STRONG`, not weak / crit /
/// sweep. Assert by sound registry id to cover the strong branch that
/// `a_weak_attack_emits_its_sound` leaves out.
#[test]
fn a_full_strength_attack_emits_the_strong_sound() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_data::sounds;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(position));
    {
        let player = region.players.get_mut(&client.id).unwrap();
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
    }
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let ids = sound_event_ids(&client.take_frames());
    let sound = |name| i32::from(sounds::sound_event(name));
    assert!(
        ids.contains(&sound("minecraft:entity.player.attack.strong")),
        "the strong attack sound must reach the client"
    );
    for absent in [
        "minecraft:entity.player.attack.weak",
        "minecraft:entity.player.attack.crit",
        "minecraft:entity.player.attack.sweep",
    ] {
        assert!(
            !ids.contains(&sound(absent)),
            "the {absent} sound must not be sent"
        );
    }
}

/// 官方 `Player.attack` 在 `hurtOrSimulate` 返回 false 时只播
/// `PLAYER_ATTACK_NODAMAGE`，不播 strong / weak / crit / sweep，也不扣血。
/// 用一头刚受伤、还带着无敌帧的牛造出这次拒绝。对拍夹具没有这个场景，
/// 这里按音效注册表 ID 补上。
///
/// Vanilla `Player.attack` plays only `PLAYER_ATTACK_NODAMAGE` when
/// `hurtOrSimulate` returns false: no strong / weak / crit / sweep and no
/// damage. A cow still inside its hurt invulnerability window produces the
/// rejection. The oracle fixtures have no such scene, so pin the sound ids here.
#[test]
fn a_rejected_attack_emits_only_the_nodamage_sound() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_data::sounds;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let region = &mut server.world.islands.region;
    let position = region.players.get(&client.id).unwrap().position();
    let cow = region.entities.spawn(Entity::cow(position));
    region.entities.with_mut(cow, |entity| {
        if let Some(mob) = entity.kind.mob_mut() {
            mob.invulnerable_time = 20;
        }
    });
    {
        let player = region.players.get_mut(&client.id).unwrap();
        // 创造模式攻击者的伤害源会穿透无敌帧，这里必须是生存模式。
        // A creative attacker's source bypasses invulnerability, so stay in survival.
        player.game_mode = GameMode::Survival;
        player.attack_strength_ticker = 100;
        player.on_ground = true;
        player.motion.fall_distance = 0.0;
    }
    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    let frames = client.take_frames();
    let ids = sound_event_ids(&frames);
    let sound = |name| i32::from(sounds::sound_event(name));
    assert!(
        ids.contains(&sound("minecraft:entity.player.attack.nodamage")),
        "the nodamage sound must reach the client; sounds seen: {ids:?}"
    );
    for absent in [
        "minecraft:entity.player.attack.weak",
        "minecraft:entity.player.attack.strong",
        "minecraft:entity.player.attack.crit",
        "minecraft:entity.player.attack.sweep",
    ] {
        assert!(
            !ids.contains(&sound(absent)),
            "the {absent} sound must not be sent"
        );
    }
    let health = server
        .world
        .islands
        .region
        .entities
        .get(cow)
        .and_then(|entity| entity.kind.mob().map(|mob| mob.health));
    assert_eq!(
        health,
        Some(10.0),
        "the rejected hit must not damage the cow"
    );
}

/// 官方 `damageStatsAndHearts` 只在实际伤害大于 2 时发 `DAMAGE_INDICATOR`
/// 粒子：空手满充能（1 点）不发，钻石剑满充能（7 点）发。按粒子 ID 精确断言，
/// 补上此前只按包类型松散覆盖的伤害指示粒子和它的伤害门槛。
///
/// Vanilla `damageStatsAndHearts` sends `DAMAGE_INDICATOR` particles only when
/// actual damage exceeds 2: a full-strength empty hand (1 point) sends none,
/// a full-strength diamond sword (7 points) does. Assert by particle id to
/// cover the damage-indicator branch and its threshold, previously checked
/// only by packet type.
#[test]
fn damage_indicator_particles_follow_the_damage_threshold() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::{items, registries::particle_type};
    use mc_bamboo_protocol::item::ItemStack;

    let particle_ids = |weapon: Option<i32>| {
        let mut server = Harness::new(8);
        let client = server.join("Kitten");
        server.tick();
        client.take_frames();
        let region = &mut server.world.islands.region;
        let position = region.players.get(&client.id).unwrap().position();
        let cow = region.entities.spawn(Entity::cow(position));
        {
            let player = region.players.get_mut(&client.id).unwrap();
            if let Some(item) = weapon {
                let slot = player.inventory.hand_slot(Hand::Main);
                let stack = ItemStack::new(item, 1);
                player.inventory.slots[slot] = stack.clone();
                player.last_main_hand_item = stack;
                crate::player_attributes::rebuild_player(player, false);
            }
            player.attack_strength_ticker = 100;
            player.on_ground = true;
            player.motion.fall_distance = 0.0;
        }
        server.request(&client, PlayRequest::Attack { entity_id: cow });
        server.tick();
        first_varints(&client.take_frames(), clientbound::LEVEL_PARTICLES)
    };

    let empty = particle_ids(None);
    assert!(
        !empty.contains(&particle_type::DAMAGE_INDICATOR),
        "1 point of damage must not emit damage-indicator particles"
    );
    let sword = particle_ids(Some(items::DIAMOND_SWORD));
    assert!(
        sword.contains(&particle_type::DAMAGE_INDICATOR),
        "7 points of damage must emit damage-indicator particles"
    );
}

/// 官方 `Player.damageStatsAndHearts` 给攻击者记 `DAMAGE_DEALT`；客户端发
/// `RequestStats` 时，`ServerStatsCounter.sendStats` 把这个累计值作为
/// `minecraft:custom` 统计发出去。值按 `Math.round(实际伤害 × 10)` 算。
///
/// Vanilla `Player.damageStatsAndHearts` awards `DAMAGE_DEALT` to the attacker;
/// `RequestStats` makes `ServerStatsCounter.sendStats` send that cumulative
/// value as a `minecraft:custom` stat. The value is `Math.round(actual damage × 10)`.
#[test]
fn melee_hit_awards_damage_dealt_on_request_stats() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::{
        items,
        packets::play::clientbound,
        registries::{custom_stat, stat_type},
    };
    use mc_bamboo_protocol::item::ItemStack;

    let mut server = Harness::new(8);
    let client = server.join("Kitten");
    server.tick();
    client.take_frames();
    let (cow, health_before) = {
        let region = &mut server.world.islands.region;
        let position = region.players.get(&client.id).unwrap().position();
        let cow = region.entities.spawn(Entity::cow(position));
        {
            let player = region.players.get_mut(&client.id).unwrap();
            let slot = player.inventory.hand_slot(Hand::Main);
            let stack = ItemStack::new(items::DIAMOND_SWORD, 1);
            player.inventory.slots[slot] = stack.clone();
            player.last_main_hand_item = stack;
            crate::player_attributes::rebuild_player(player, false);
            player.attack_strength_ticker = 100;
            player.on_ground = true;
            player.motion.fall_distance = 0.0;
        }
        let health = region
            .entities
            .get(cow)
            .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
            .expect("cow");
        (cow, health)
    };

    server.request(&client, PlayRequest::Attack { entity_id: cow });
    server.tick();
    client.take_frames();

    let health_after = server
        .world
        .islands
        .region
        .entities
        .get(cow)
        .and_then(|entity| entity.kind.mob().map(|mob| mob.health))
        .expect("cow");
    let actual_damage = health_before - health_after;
    let expected = (actual_damage * 10.0).round() as i32;
    assert!(expected > 0, "the sword hit must damage the cow");

    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::RequestStats,
        },
    );
    server.tick();
    let frames = client.take_frames();
    let stats = frames_with_id(&frames, clientbound::AWARD_STATS);
    assert_eq!(stats.len(), 1, "RequestStats must answer the requester");
    // `ItemStack.hurtEnemy` 对带 `WEAPON` 组件的钻石剑额外记一次
    // `Stats.ITEM_USED.get(item)`，和 `DAMAGE_DEALT` 一起发。
    // `ItemStack.hurtEnemy` also awards `Stats.ITEM_USED.get(item)` for the
    // diamond sword's `WEAPON` component, sent alongside `DAMAGE_DEALT`.
    let sent = award_stats_entries(stats[0]);
    for entry in [
        (stat_type::USED, items::DIAMOND_SWORD, 1),
        (stat_type::CUSTOM, custom_stat::DAMAGE_DEALT, expected),
    ] {
        assert!(
            sent.contains(&entry),
            "DAMAGE_DEALT and the weapon's ITEM_USED must be sent together: {sent:?}"
        );
    }
    // 第二次请求只发这期间又变了的统计（每刻的时间统计），不再重发上面两项。
    //
    // A second request sends only what changed meanwhile (the per-tick timers), not the
    // two entries above again.
    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::RequestStats,
        },
    );
    server.tick();
    let frames = client.take_frames();
    let again = award_stats_entries(frames_with_id(&frames, clientbound::AWARD_STATS)[0]);
    assert!(again.iter().all(|&(kind, id, _)| {
        (kind, id) != (stat_type::USED, items::DIAMOND_SWORD)
            && (kind, id) != (stat_type::CUSTOM, custom_stat::DAMAGE_DEALT)
    }));
}

/// `max_entity_collisions` 从 `WorldConfig` 走到岛的规则快照：实体逻辑通过
/// `BlockView::block_game_rules()` 读到配置值。
#[test]
fn the_collision_cap_reaches_entity_rules() {
    use mc_bamboo_blocks::Level;

    let (inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        max_entity_collisions: 8,
        mob_throttle_distance: 32,
        mob_sleep_distance: 64,
        mob_wakeups_scale: 2,
        mob_pathfinding_phase: true,
        mob_pathfinding_budget: 8192,
        mob_pathfinding_fail_cooldown: true,
        ..Default::default()
    };
    let mut world = World::new(config, receiver);
    let _ = inbox;
    assert_eq!(world.islands.region.max_entity_collisions, 8);
    let entity_rules = world.islands.region.entity_game_rules();
    assert_eq!(entity_rules.max_entity_collisions, 8);
    // 精确驱动构造 `World` 时读到的规则快照带着配置值；方块逻辑不读这一项。
    let level = world.islands.region.block_level().0;
    assert_eq!(level.block_game_rules().max_entity_collisions, 8);
    assert_eq!(entity_rules.mob_throttle_distance, 32);
    assert_eq!(entity_rules.mob_sleep_distance, 64);
    assert_eq!(entity_rules.mob_wakeups_scale, 2);
    assert_eq!(level.block_game_rules().mob_throttle_distance, 32);
    assert!(entity_rules.mob_pathfinding_phase);
    assert_eq!(entity_rules.mob_pathfinding_budget, 8192);
    assert!(entity_rules.mob_pathfinding_fail_cooldown);
    assert!(level.block_game_rules().mob_pathfinding_phase);
}

/// 闪电最后一刻 `discard()` 时发出的 `LightningTick` 仍要落地：精确驱动当场写火，
/// 并行驱动不能因为「算阶段已标记移除」跳过命令。两种驱动逐刻比对落点的火方块
/// 和出站包字节。
#[test]
fn lightning_last_tick_commands_match_in_both_drivers() {
    type Cells = Vec<(i32, i32, i32, u32)>;
    fn strike(threads: usize) -> (Cells, Vec<u8>) {
        use mc_bamboo_blocks::entity::lightning;
        use mc_bamboo_core::Vec3;

        let mut server = Harness::new(2);
        let client = server.join_and_settle("Kitten");
        client.take_frames();
        server.set_entity_threads(threads);
        let center = Vec3::new(8.5, -59.0, 8.5);
        let floor = BlockPos::new(8, -60, 8);
        server.set_block(floor, blocks::GRASS_BLOCK);
        // 把闪电的闪光次数固定成 1、life 固定成 0，让下一刻就是它的最终一刻。
        let mut bolt = lightning::entity(center, false);
        if let mc_bamboo_blocks::entity::EntityKind::LightningBolt(state) = &mut bolt.kind {
            state.life = 0;
            state.flashes = 1;
        }
        server.spawn_entity(bolt);
        let mut bytes = Vec::new();
        let mut changes = Vec::new();
        for _ in 0..4 {
            server.tick();
            for frame in client.take_frames() {
                bytes.extend_from_slice(&(frame.id as u64).to_le_bytes());
                bytes.extend_from_slice(&frame.body);
            }
            let region = server.world_region();
            for x in 6..=10 {
                for y in -60..=-57 {
                    for z in 6..=10 {
                        let pos = BlockPos::new(x, y, z);
                        let state = region.chunks.block(pos).unwrap_or(0);
                        if state != 0 {
                            changes.push((x, y, z, state));
                        }
                    }
                }
            }
        }
        (changes, bytes)
    }
    let precise = strike(0);
    let parallel = strike(4);
    assert!(!precise.1.is_empty());
    assert_eq!(precise, parallel);
}

/// 通过方块逻辑的共享写入口（`RegionLevel::write_block`，`/setblock` / `/fill` /
/// `/clone` / 玩家放方块 / 活塞 / 爆炸都走它）放下床头时同刻登记 POI，拆掉时注销；
/// POI 票数的变化既不换区块包 `ChunkRevision`，也不重发区块包。
#[test]
fn block_logic_registers_poi_without_bumping_the_chunk_revision() {
    use mc_bamboo_blocks::{World, world::UPDATE_CLIENTS};
    use mc_bamboo_data::poi::{POI_TYPES, poi_type_id};

    let mut server = Harness::new_loaded(2);
    let client = server.join("Admin");
    server.tick();
    server.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let pos = BlockPos::new(5, -59, 5);
    let home = poi_type_id("home").unwrap();
    let bed_head = *POI_TYPES[home as usize].states.first().unwrap();
    let region = server.region();
    let before = region.chunks.revision(pos.chunk());
    assert_eq!(region.poi.get_type(pos), None);

    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.set_block(pos, mc_bamboo_blocks::BlockState(bed_head), UPDATE_CLIENTS));
        let _ = world.drain_effects();
    }
    let region = server.region();
    assert_eq!(region.chunks.block(pos), Some(bed_head));
    assert_eq!(region.poi.get_type(pos), Some(home));
    assert_eq!(region.poi.free_tickets(pos), 1);
    // 方块本身变了，版本号当然换了；下面单独核对「只有 POI 票变了」的情况。
    let after_block = region.chunks.revision(pos.chunk());
    assert_ne!(before, after_block, "方块写入要换版本号");

    region.poi.take(|_| true, |_, _| true, pos, 8);
    assert_eq!(region.poi.free_tickets(pos), 0);
    assert_eq!(
        region.chunks.revision(pos.chunk()),
        after_block,
        "POI 扣票不换区块包版本号"
    );
    region.poi.release(pos);
    assert_eq!(region.poi.free_tickets(pos), 1);
    assert_eq!(
        region.chunks.revision(pos.chunk()),
        after_block,
        "POI 还票不换区块包版本号"
    );

    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.set_block(
            pos,
            mc_bamboo_blocks::BlockState(blocks::AIR),
            UPDATE_CLIENTS
        ));
        let _ = world.drain_effects();
    }
    let region = server.region();
    assert_eq!(region.chunks.block(pos), Some(blocks::AIR));
    assert_eq!(region.poi.get_type(pos), None);
    assert!(
        region.poi.dirty_chunks().contains(&pos.chunk()),
        "POI 变化要按区块标脏"
    );
    let _ = client;
}

/// 放下床头顶登记 POI，`/save-all flush` 之后 `poi/r.0.0.mca` 里能读回同一条
/// 记录（含扣掉的票）；这是 `region/` 之外的第三份持久数据。
#[test]
fn save_all_flush_persists_poi_in_its_own_region_file() {
    use mc_bamboo_blocks::{World, world::UPDATE_CLIENTS};
    use mc_bamboo_storage::{
        anvil::{RegionCompression, RegionFile},
        poi_nbt,
        world_dir::WorldDir,
    };

    let tmp = D6TempDir::new("poi-persist");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    let client = server.join("Admin");
    server.tick();
    server.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let pos = BlockPos::new(5, -59, 5);
    let home = mc_bamboo_data::poi::poi_type_id("home").unwrap();
    let bed_head = *mc_bamboo_data::poi::POI_TYPES[home as usize]
        .states
        .first()
        .unwrap();
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.set_block(pos, mc_bamboo_blocks::BlockState(bed_head), UPDATE_CLIENTS));
        let _ = world.drain_effects();
    }
    server.region().poi.take(|_| true, |_, _| true, pos, 8);
    assert_eq!(server.region().poi.free_tickets(pos), 0);

    server
        .world
        .master
        .global
        .save_requests
        .push(crate::save_session::SaveCommand::SaveAll {
            flush: true,
            source: client.id,
        });
    for _ in 0..6 {
        server.tick();
    }
    server.world.master.host.flush_io();
    server.tick();

    let path = dir
        .poi_dir(mc_bamboo_core::DimId::Overworld)
        .join("r.0.0.mca");
    assert!(path.exists(), "POI 区域文件已经写出");
    let mut region = RegionFile::open(
        &path,
        dir.poi_dir(mc_bamboo_core::DimId::Overworld),
        RegionCompression::Zlib,
    )
    .expect("POI 区域文件能打开");
    let bytes = region
        .read(ChunkPos::new(0, 0), 32 << 20)
        .unwrap()
        .expect("POI 区块在盘上");
    let tag = mc_bamboo_nbt::read_named(&bytes, mc_bamboo_nbt::Accounter::uncompressed_quota())
        .map(|(_, entries)| mc_bamboo_nbt::Tag::Compound(entries))
        .unwrap();
    let stored = poi_nbt::decode(&tag).expect("官方格式能解");
    let section = &stored
        .sections
        .iter()
        .find(|(y, _)| *y == (pos.y >> 4))
        .expect("这一段写进去了")
        .1;
    let record = section.get(pos).expect("床头的 POI 记录在盘上");
    assert_eq!(record.kind, home);
    assert_eq!(record.free_tickets, 0, "扣掉的票要在盘上");
}

/// 进服 `player_abilities` 按游戏模式发送（官方 `PlayerList.placeNewPlayer` +
/// `GameType.updatePlayerAbilities`），服务端 `sync.flying` 与之保持一致；
/// 创造模式死亡重生清掉 `sync.flying`（和发出去的能力包一致）。
///
/// Join `player_abilities` follows the player's game mode (`PlayerList.placeNewPlayer`
/// and `GameType.updatePlayerAbilities`) and matches server `sync.flying`; respawning
/// after death in creative clears `sync.flying` to match the abilities packet sent.
#[test]
fn join_abilities_match_game_mode_and_respawn_resets_flying() {
    use mc_bamboo_protocol::packet::play::{ClientCommandKind, GameMode};

    let make_harness = |mode: GameMode| {
        let (inbox, receiver) = crate::inbound::channel();
        let mut config = WorldConfig {
            view_distance: 8,
            island_threads: 0,
            islands: false,
            spawn_radius: Some(0),
            ..WorldConfig::default()
        };
        config.properties.game_mode = Some(mode);
        let world = World::new(config, receiver);
        Harness {
            world,
            inbox,
            in_flight: Arc::default(),
            next_id: 1,
            single_channel: false,
        }
    };

    for (mode, expected_flags, expected_flying) in [
        (GameMode::Survival, 0x00_u8, false),
        (GameMode::Adventure, 0x00_u8, false),
        (GameMode::Creative, 0x0d_u8, false),
        (GameMode::Spectator, 0x07_u8, true),
    ] {
        let mut server = make_harness(mode);
        let client = server.join("Kitten");
        server.tick();
        let frames = client.take_frames();
        let abilities = frames
            .iter()
            .find(|f| f.id == clientbound::PLAYER_ABILITIES)
            .expect("PLAYER_ABILITIES on join");
        assert_eq!(
            abilities.body[0], expected_flags,
            "mode={mode:?} abilities flags"
        );
        assert_eq!(
            server.region().players[&client.id].sync.flying,
            expected_flying,
            "mode={mode:?} sync.flying"
        );
    }

    // 创造模式飞行中死亡并重生：服务端 `sync.flying` 应归假，避免重生后滑翔被拒。
    // Dying while flying in creative and respawning clears `sync.flying` so gliding is not refused.
    let mut server = make_harness(GameMode::Creative);
    let client = server.join_and_settle("Kitten");
    server.request(&client, PlayRequest::PlayerAbilities { flags: 0x02 });
    server.tick();
    assert!(server.region().players[&client.id].sync.flying);
    {
        let region = server.region();
        let source = mc_bamboo_blocks::entity::mob::DamageSource::environment(
            mc_bamboo_blocks::entity::mob::DamageKind::GenericKill,
        );
        crate::player_hurt::hurt_player(region, client.id, source, f32::MAX, &mut None);
    }
    server.tick();
    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    assert!(
        !server.region().players[&client.id].sync.flying,
        "respawned creative player must not keep stale sync.flying=true"
    );
}

/// 模拟原版 26.3 客户端平地起跳（及高处跳下）发包序列，覆盖生存 / 创造模式以及
/// 创造栏放入、`/give` 后背包点击、`/give` 后手持右键穿戴鞘翅全部路径。
///
/// Replay the vanilla 26.3 flat-ground jump (and high-ledge drop) packet sequence across
/// survival and creative modes and all three elytra equipping paths (creative slot,
/// `/give` + container click, and `/give` + right-click `UseItem`).
#[test]
fn elytra_ground_jump_start_in_survival_and_creative() {
    use mc_bamboo_data::{items, packets::play::serverbound};
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_protocol::packet::play::{
        ContainerInput, ENTITY_FLAG_FALL_FLYING, GameMode, HashedStack,
    };

    #[derive(Clone, Copy)]
    enum EquipPath {
        GiveRightClick,
        GiveQuickMove,
        CreativeSlot,
    }

    let make_harness = |mode: GameMode| {
        let (inbox, receiver) = crate::inbound::channel();
        let mut config = WorldConfig {
            view_distance: 8,
            island_threads: 0,
            islands: false,
            spawn_radius: Some(0),
            ..WorldConfig::default()
        };
        config.properties.game_mode = Some(mode);
        let world = World::new(config, receiver);
        Harness {
            world,
            inbox,
            in_flight: Arc::default(),
            next_id: 1,
            single_channel: false,
        }
    };

    let cases = [
        (
            "survival_right_click",
            GameMode::Survival,
            EquipPath::GiveRightClick,
            2usize,
        ),
        (
            "survival_right_click_late",
            GameMode::Survival,
            EquipPath::GiveRightClick,
            8,
        ),
        (
            "survival_quick_move",
            GameMode::Survival,
            EquipPath::GiveQuickMove,
            5,
        ),
        (
            "creative_slot",
            GameMode::Creative,
            EquipPath::CreativeSlot,
            8,
        ),
        (
            "creative_right_click",
            GameMode::Creative,
            EquipPath::GiveRightClick,
            8,
        ),
    ];

    for (label, mode, equip, start_tick) in cases {
        let mut server = make_harness(mode);
        let actor = server.join("Kitten");
        server.tick();
        let join_frames = actor.take_frames();
        let abilities = join_frames
            .iter()
            .find(|f| f.id == clientbound::PLAYER_ABILITIES)
            .expect("PLAYER_ABILITIES on join");
        let client_may_fly = abilities.body[0] & 0x04 != 0;
        let client_instabuild = abilities.body[0] & 0x08 != 0;
        assert_eq!(
            client_may_fly,
            mode == GameMode::Creative,
            "{label}: client mayfly must match game mode"
        );
        assert_eq!(
            client_instabuild,
            mode == GameMode::Creative,
            "{label}: client instabuild must match game mode"
        );
        // 生存模式在 7 刻双击飞行窗口内（start_tick=2/5）依赖 `mayfly == false`，
        // 否则原版客户端会切到能力飞行而不发 `START_FALL_FLYING`。
        if start_tick <= 7 {
            assert!(
                !client_may_fly,
                "{label}: client with mayfly=true cannot start gliding within 7-tick double-tap window"
            );
        }

        // 完成传送确认、加载与区块交付。
        let teleport_id = join_frames
            .iter()
            .find(|f| f.id == clientbound::PLAYER_POSITION)
            .map(|f| {
                mc_bamboo_protocol::codec::Reader::new(&f.body)
                    .varint()
                    .unwrap()
            })
            .expect("initial PLAYER_POSITION");
        let ground = server.region().players[&actor.id].position();
        server.request(
            &actor,
            PlayRequest::AcceptTeleportation {
                id: teleport_id,
                x: ground.x,
                y: ground.y,
                z: ground.z,
                yaw: 0.0,
                pitch: 0.0,
            },
        );
        server.load_player(&actor);
        server.receive_all_chunks(&actor);
        let observer = server.join_and_settle("Mochi");

        // 穿上鞘翅。
        match equip {
            EquipPath::GiveRightClick => {
                server
                    .region()
                    .players
                    .get_mut(&actor.id)
                    .unwrap()
                    .inventory
                    .slots[36] = ItemStack::new(items::ELYTRA, 1);
                server.request(
                    &actor,
                    PlayRequest::UseItem {
                        hand: Hand::Main,
                        sequence: 1,
                        yaw: 0.0,
                        pitch: 0.0,
                    },
                );
                server.tick();
            }
            EquipPath::GiveQuickMove => {
                server
                    .region()
                    .players
                    .get_mut(&actor.id)
                    .unwrap()
                    .inventory
                    .slots[36] = ItemStack::new(items::ELYTRA, 1);
                let state_id = server.region().players[&actor.id].inventory.state_id();
                server.request(
                    &actor,
                    PlayRequest::ContainerClick {
                        container_id: 0,
                        state_id,
                        slot: 36,
                        button: 0,
                        input: ContainerInput::QuickMove,
                        changed_slots: Default::default(),
                        carried: HashedStack::Empty,
                    },
                );
                server.tick();
            }
            EquipPath::CreativeSlot => {
                server.request(
                    &actor,
                    PlayRequest::SetCreativeModeSlot {
                        slot: 6,
                        stack: ItemStack::new(items::ELYTRA, 1),
                    },
                );
                server.tick();
            }
        }
        assert_eq!(
            server.region().players[&actor.id].inventory.slots[6].item,
            items::ELYTRA,
            "{label}: elytra must be in chest slot on server"
        );

        // 先在平地上站稳（on_ground = true）。
        server.request(
            &actor,
            PlayRequest::MovePlayer {
                position: Some(ground),
                rotation: Some((0.0, 0.0)),
                on_ground: true,
                horizontal_collision: false,
            },
        );
        server.request(&actor, PlayRequest::Other(serverbound::CLIENT_TICK_END));
        server.tick();
        assert!(
            server.region().players[&actor.id].on_ground,
            "{label}: on ground"
        );
        actor.take_frames();
        observer.take_frames();

        // 照原版 LocalPlayer 每刻发包序列平地起跳并在第 `start_tick` 刻按空格滑翔。
        let mut y = ground.y;
        let mut z = ground.z;
        let mut vy = 0.42_f64;
        let mut vz = 0.0_f64;
        let mut client_gliding = false;
        let mut saw_observer_glide_data = false;
        let mut saw_self_glide_data = false;

        for t in 1..=(start_tick + 3) {
            if t == 1 {
                server.request(&actor, PlayRequest::PlayerInput { flags: 0x10 });
            } else if t == 2 {
                server.request(&actor, PlayRequest::PlayerInput { flags: 0x00 });
            }
            if t == start_tick {
                client_gliding = true;
                server.request(&actor, PlayRequest::PlayerInput { flags: 0x10 });
                server.request(
                    &actor,
                    PlayRequest::PlayerCommand {
                        action: PlayerCommandKind::StartFallFlying,
                        data: 0,
                    },
                );
            }
            if client_gliding {
                let mut nvy = vy + 0.08 * (-1.0 + 0.75);
                let mut nvz = vz;
                if nvy < 0.0 {
                    let lift = nvy * -0.1;
                    nvz += lift;
                    nvy += lift;
                }
                nvz += (vz - nvz) * 0.1;
                vy = nvy * f64::from(0.98_f32);
                vz = nvz * f64::from(0.99_f32);
                y += vy;
                z += vz;
            } else {
                y += vy;
                vy = (vy - 0.08) * 0.98;
            }
            assert!(y > ground.y, "{label}: still airborne at tick {t}");
            server.request(
                &actor,
                PlayRequest::MovePlayer {
                    position: Some(Vec3::new(ground.x, y, z)),
                    rotation: Some((0.0, 0.0)),
                    on_ground: false,
                    horizontal_collision: false,
                },
            );
            server.request(&actor, PlayRequest::Other(serverbound::CLIENT_TICK_END));
            server.tick();

            let self_frames = actor.take_frames();
            let obs_frames = observer.take_frames();
            assert!(
                !self_frames
                    .iter()
                    .any(|f| f.id == clientbound::PLAYER_POSITION),
                "{label}: unexpected rubberband teleport at tick {t}"
            );
            if t >= start_tick {
                assert!(
                    server.region().players[&actor.id].sync.is_fall_flying(),
                    "{label}: must be fall_flying at tick {t}"
                );
                assert_eq!(
                    server.region().players[&actor.id].sync.shared_flags & ENTITY_FLAG_FALL_FLYING,
                    ENTITY_FLAG_FALL_FLYING,
                    "{label}: shared flag 0x80 at tick {t}"
                );
                if self_frames
                    .iter()
                    .any(|f| f.id == clientbound::SET_ENTITY_DATA)
                {
                    saw_self_glide_data = true;
                }
                if obs_frames
                    .iter()
                    .any(|f| f.id == clientbound::SET_ENTITY_DATA)
                {
                    saw_observer_glide_data = true;
                }
            }
        }
        assert!(
            saw_self_glide_data,
            "{label}: actor received SET_ENTITY_DATA"
        );
        assert!(
            saw_observer_glide_data,
            "{label}: observer received SET_ENTITY_DATA"
        );

        // 落地应清除滑翔标志。
        server.request(
            &actor,
            PlayRequest::MovePlayer {
                position: Some(Vec3::new(ground.x, ground.y, z)),
                rotation: Some((0.0, 0.0)),
                on_ground: true,
                horizontal_collision: false,
            },
        );
        server.request(&actor, PlayRequest::Other(serverbound::CLIENT_TICK_END));
        server.tick();
        assert!(
            !server.region().players[&actor.id].sync.is_fall_flying(),
            "{label}: landing clears fall_flying"
        );
    }

    // 高处跳下（生存与创造）同样可以进入滑翔。
    for mode in [GameMode::Survival, GameMode::Creative] {
        let mut server = make_harness(mode);
        let actor = server.join_and_settle("Kitten");
        let ground = server.region().players[&actor.id].position();
        server
            .region()
            .players
            .get_mut(&actor.id)
            .unwrap()
            .inventory
            .slots[6] = ItemStack::new(items::ELYTRA, 1);
        server.request(
            &actor,
            PlayRequest::MovePlayer {
                position: Some(ground.add(Vec3::new(0.0, 20.0, 0.0))),
                rotation: Some((0.0, 0.0)),
                on_ground: false,
                horizontal_collision: false,
            },
        );
        server.request(&actor, PlayRequest::Other(serverbound::CLIENT_TICK_END));
        server.tick();
        server.request(
            &actor,
            PlayRequest::PlayerCommand {
                action: PlayerCommandKind::StartFallFlying,
                data: 0,
            },
        );
        server.request(
            &actor,
            PlayRequest::MovePlayer {
                position: Some(ground.add(Vec3::new(0.0, 19.5, 0.2))),
                rotation: Some((0.0, 0.0)),
                on_ground: false,
                horizontal_collision: false,
            },
        );
        server.request(&actor, PlayRequest::Other(serverbound::CLIENT_TICK_END));
        server.tick();
        assert!(
            server.region().players[&actor.id].sync.is_fall_flying(),
            "high ledge drop starts fall_flying in {mode:?}"
        );
    }
}

#[test]
fn management_requests_apply_in_order_and_save_replies_follow_the_barrier() {
    use crate::management::{Event, NetworkSettings, Request, Service};
    use serde_json::json;
    let mut server = Harness::new_one_island(2);
    let (tx, events) = std::sync::mpsc::channel();
    let network = NetworkSettings {
        motd: "hello".into(),
        max_players: 20,
        hide_players: false,
        replies: true,
        transfers: false,
        heartbeat: 0,
    };
    server
        .world
        .enable_management(Service::new(network, move |e| {
            tx.send(e).unwrap();
        }));
    let alex = server.join_and_settle("Alex");
    let (send, results) = std::sync::mpsc::channel();
    for (method, argument) in [
        ("players", json!(null)),
        ("serversettings/max_players/set", json!(17)),
        ("serversettings/view_distance/set", json!(3)),
        ("serversettings/simulation_distance/set", json!(5)),
        ("serversettings/motd/set", json!("new")),
        (
            "gamerules/update",
            json!({"key":"minecraft:keep_inventory","value":true}),
        ),
        ("server/save", json!(true)),
    ] {
        let send = send.clone();
        server
            .inbox
            .send(Inbound::Management(Box::new(Request {
                method,
                argument,
                reply: Box::new(move |result| send.send(result.unwrap()).unwrap()),
            })))
            .unwrap();
    }
    server
        .inbox
        .send(Inbound::ConsoleCommand("whitelist add Alex".into()))
        .unwrap();
    server.tick();
    assert_eq!(results.try_recv().unwrap()[0]["name"], "Alex");
    for expected in [json!(17), json!(3), json!(5), json!("new")] {
        assert_eq!(results.try_recv().unwrap(), expected);
    }
    assert_eq!(results.try_recv().unwrap()["value"], true);
    assert_eq!(results.try_recv().unwrap(), true);
    assert_eq!(server.world.max_players(), 17);
    assert_eq!(server.world.islands.region.view_distance, 3);
    server.leave(&alex);
    server.tick();
    server.shut_down();
    let notices: Vec<_> = events
        .try_iter()
        .filter_map(|e| match e {
            Event::Notification(msg) => Some(msg["method"].as_str().unwrap().to_owned()),
            _ => None,
        })
        .collect();
    for name in [
        "server/started",
        "players/joined",
        "players/left",
        "gamerules/updated",
        "allowlist/added",
        "server/saving",
        "server/saved",
        "server/stopping",
    ] {
        assert!(
            notices.contains(&format!("minecraft:notification/{name}")),
            "{notices:?}"
        );
    }
}

#[test]
fn join_abilities_restore_speeds_and_override_the_movement_base() {
    use mc_bamboo_data::registries::attribute;
    use mc_bamboo_protocol::packet::play::GameMode;
    use mc_bamboo_storage::player_data::PlayerData;
    let mut server = Harness::new(2);
    let mut saved = PlayerData {
        position: [0.25, -60.0, 0.125],
        game_type: GameMode::Creative as i32,
        ..Default::default()
    };
    saved.abilities.flying = true;
    saved.abilities.fly_speed = 0.25;
    saved.abilities.walk_speed = 0.375;
    let mut attrs = mc_bamboo_blocks::entity::mob::attributes::Attributes::player();
    attrs.set_base(attribute::MOVEMENT_SPEED, 0.625);
    saved.attributes = Some(mc_bamboo_blocks::entity::mob::nbt::attributes_tag(&attrs));
    let client = server.join_uuid_with_data(
        "Aviator",
        Uuid::from_u128(0x100),
        Some(saved.to_gzip().unwrap()),
    );
    server.tick();
    let frames = client.take_frames();
    let packets = frames_with_id(&frames, clientbound::PLAYER_ABILITIES);
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].body, [15, 62, 128, 0, 0, 62, 192, 0, 0]);
    let player = server.player(&client);
    assert_eq!(player.attributes.base(attribute::MOVEMENT_SPEED), 0.375);
    let data = crate::player_save::runtime_player_data(player);
    assert!(data.abilities.flying);
    assert_eq!(data.abilities.fly_speed, 0.25);
    assert_eq!(data.abilities.walk_speed, 0.375);
    assert!(crate::command::set_mode(
        server.region(),
        client.id,
        GameMode::Survival
    ));
    let updated = crate::player_save::runtime_player_data(server.player(&client));
    assert!(!updated.abilities.flying);
    assert_eq!(updated.abilities.fly_speed, 0.25);
    assert_eq!(updated.abilities.walk_speed, 0.375);
}
