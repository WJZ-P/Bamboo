//! 进程内测试共用的内存连接和世界驱动。
//! In-memory connections and world driver shared by tests.

use super::*;
use crate::{InFlight, Outgoing, PlayerSink, save_session::PlayerSaves};
use mc_bamboo_blocks::LevelRandom;
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    packet::play::HumanoidArm,
};
use std::sync::{Mutex, atomic::AtomicUsize};
use uuid::Uuid;

const QUOTA: usize = 4096;
#[cfg(test)]
pub(crate) const SPAWN_X: f64 = 8.5;
pub(crate) const SPAWN_Y: f64 = -60.0;
#[cfg(test)]
pub(crate) const SPAWN_Z: f64 = 8.5;

#[derive(Default)]
pub(crate) struct SinkState {
    bytes: Vec<u8>,
    closed: bool,
    refusing: bool,
}

#[derive(Clone, Default)]
pub(crate) struct FakeSink(Arc<Mutex<SinkState>>);

impl PlayerSink for FakeSink {
    fn send(&mut self, frames: Outgoing) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.refusing {
            return false;
        }
        state.bytes.extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {
        self.0.lock().unwrap().closed = true;
    }

    fn second_handle(&self) -> Option<Box<dyn PlayerSink>> {
        Some(Box::new(self.clone()))
    }
}

/// 一个包：ID 和后面的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) id: i32,
    pub(crate) body: Vec<u8>,
}

/// 假客户端。收到的字节按帧拆开，不解释内容。克隆出来的是同一个连接的另一个把手。
#[derive(Clone)]
pub(crate) struct Client {
    pub(crate) id: PlayerId,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) uuid: Uuid,
    sink: FakeSink,
    /// 这名玩家自己的入站队列的发端，和连接层一样。
    inbox: crate::inbound::PlayerSender,
}

impl Client {
    pub(crate) fn take_frames(&self) -> Vec<Frame> {
        let bytes = std::mem::take(&mut self.sink.0.lock().unwrap().bytes);
        let mut rest = bytes.as_slice();
        let mut frames = Vec::new();
        while !rest.is_empty() {
            let bounds = find_frame(rest, MAX_FRAME_LEN)
                .expect("服务端只发合法的帧")
                .expect("flush 的都是完整的帧");
            let end = bounds.header_len + bounds.payload_len;
            let mut reader = Reader::new(&rest[bounds.header_len..end]);
            let id = reader.varint().unwrap();
            frames.push(Frame {
                id,
                body: reader.rest().to_vec(),
            });
            rest = &rest[end..];
        }
        frames
    }

    #[cfg(test)]
    pub(crate) fn take_ids(&self) -> Vec<i32> {
        self.take_frames().iter().map(|frame| frame.id).collect()
    }

    /// 扔掉收到的字节，不拆帧（基准里每刻清一次，免得内存一直涨）。
    ///
    /// Drop the received bytes without splitting frames (benchmarks clear them
    /// every tick so memory does not keep growing).
    #[cfg(test)]
    pub(crate) fn discard_frames(&self) {
        self.sink.0.lock().unwrap().bytes.clear();
    }

    /// 收到了还没取走的字节数。
    ///
    /// Bytes received and not yet taken.
    #[cfg(test)]
    pub(crate) fn pending_bytes(&self) -> usize {
        self.sink.0.lock().unwrap().bytes.len()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.sink.0.lock().unwrap().closed
    }

    #[cfg(test)]
    pub(crate) fn refuse_frames(&self) {
        self.sink.0.lock().unwrap().refusing = true;
    }
}

pub(crate) fn client_requesting(view_distance: i8) -> ClientInformation {
    ClientInformation {
        view_distance,
        model_customisation: 0x7f,
        main_hand: HumanoidArm::Left,
        ..ClientInformation::default()
    }
}

/// 不借 [`Harness`] 也能投递的把手：世界正被借着的时候（刻间等待里）测试拿它发消息。
///
/// A handle that delivers without borrowing the [`Harness`], for tests that
/// send while the world is borrowed (during the wait between ticks).
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Courier {
    inbox: crate::inbound::InboundSender,
    in_flight: Arc<AtomicUsize>,
}

#[cfg(test)]
impl Courier {
    pub(crate) fn send(&self, message: Inbound) {
        self.inbox.send(message).unwrap();
    }

    pub(crate) fn request(&self, client: &Client, request: PlayRequest) {
        let in_flight = InFlight::acquire(&self.in_flight, QUOTA).expect("测试不会用完配额");
        let message = Inbound::Request {
            player: client.id,
            request,
            in_flight,
        };
        assert!(client.inbox.send(message).is_ok());
    }

    pub(crate) fn leave(&self, client: &Client) {
        let _ = client.inbox.send(Inbound::Leave { player: client.id });
    }
}

/// 测试里的“连接层”：用内存队列给世界线程发消息。
pub(crate) struct Harness {
    pub(crate) world: World,
    pub(super) inbox: crate::inbound::InboundSender,
    pub(super) in_flight: Arc<AtomicUsize>,
    pub(super) next_id: i32,
    /// 玩家的请求和离开也走主控队列（第 4 步之前「所有消息一条通道」的样子），
    /// 对照测试用。
    pub(super) single_channel: bool,
}

impl Harness {
    #[cfg(test)]
    pub(crate) fn courier(&self) -> Courier {
        Courier {
            inbox: self.inbox.clone(),
            in_flight: Arc::clone(&self.in_flight),
        }
    }

    /// 发一条关服消息并跑完这一刻，世界循环必须结束。
    pub(crate) fn shut_down(&mut self) {
        self.inbox.send(Inbound::Shutdown).unwrap();
        assert!(self.world.tick().is_break(), "关服要结束世界循环");
    }

    #[cfg(test)]
    pub(super) fn from_config(config: WorldConfig, loaded: bool) -> Self {
        let (inbox, receiver) = crate::inbound::channel();
        let world = if loaded {
            World::new(config, receiver)
        } else {
            World::new_infinite_flat_for_tests(config, receiver)
        };
        Self::from_world(world, inbox)
    }

    pub(super) fn from_world(mut world: World, inbox: crate::inbound::InboundSender) -> Self {
        world.master.host_setup.template_other_dimensions = true;
        // 已加载模式的测试自己搭场景：把出生点所在区块先交付，和官方
        // `PrepareSpawnTask` 一样在进服前就有落脚点可读。半径已被设成 0，
        // 这里只需一个区块。
        // Loaded-mode tests build their own scene: deliver the spawn chunk
        // before joining, like vanilla `PrepareSpawnTask`. Radius is 0, so
        // one chunk suffices.
        // 官方缺省 `respawn_radius = 10` 会让新玩家随机落在出生点附近；这些
        // 测试断言的是固定出生位置，所以按官方规则显式把半径设成 0（不是
        // 在生产代码里给测试开后门）。散布本身另有专门的单测 / 对拍。
        // Vanilla defaults `respawn_radius` to 10 and scatters new players;
        // these tests assert a fixed position, so set the official rule to 0.
        // Scatter itself has dedicated unit tests / oracle cases.
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
        // 合成的超平坦测试世界里每个区块都隐式存在、没有真实的区块交付和实体 tick 票，
        // 而官方 `Slime.checkSlimeSpawnRules` 在 y<40 的史莱姆区块不看亮度就能刷出史莱姆；
        // 这类环境刷怪会给实体跟踪、跨岛逐字节比较、弩箭等无关单测塞进额外的实体和包。
        // 这些单测断言的是各自的子系统，环境刷怪只是噪声，按官方规则 `SPAWN_MOBS` 关掉；
        // 生成期刷怪和运行时自然刷怪另有专门的单测与 `mob-oracle --only natural_spawn` 对拍，
        // 后者用的是独立的 `MobLevel` 夹具，不受这里影响。
        //
        // Every chunk implicitly exists in the synthetic superflat test world, with no
        // real chunk delivery or entity-ticking tickets, yet vanilla
        // `Slime.checkSlimeSpawnRules` spawns slimes in slime chunks below y=40 regardless
        // of light. Such ambient spawns would inject extra entities and packets into unrelated
        // unit tests (entity tracking, cross-island byte comparisons, crossbows). Those tests
        // assert their own subsystems, so disable ambient spawning via the official
        // `SPAWN_MOBS` rule. Generation-time and runtime natural spawning have dedicated
        // unit tests and the `mob-oracle --only natural_spawn` comparison, which uses a
        // separate `MobLevel` fixture and is unaffected here.
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "false");
        world.publish_global();
        // 正式启动的随机种子来自时钟，测试要可重复，固定成 0。音效种子会进包，也一样固定。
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

    /// 发出 `Join`，这一 tick 才处理。
    pub(crate) fn join_with(&mut self, name: &str, client: ClientInformation) -> Client {
        let id = PlayerId(self.next_id);
        self.next_id += 1;
        let sink = FakeSink::default();
        let uuid = Uuid::from_u128(id.0 as u128);
        let (player_sender, player_inbox) = self.inbox.player_channel();
        let request = JoinRequest {
            configuration_tags: None,
            id,
            uuid,
            name: name.to_owned(),
            properties: Vec::new(),
            client,
            permission_level: 0,
            is_op: false,
            transferred: false,
            origin: crate::ClientOrigin {
                host: "play.example.com".to_owned(),
                brand: "vanilla".to_owned(),
            },
            peer_ip: "127.0.0.1".to_owned(),
            address: "/127.0.0.1:50000".to_owned(),
            online_at_login: 0,
            saves: Default::default(),
            sink: Box::new(sink.clone()),
            inbox: player_inbox,
        };
        self.inbox.send(Inbound::Join(Box::new(request))).unwrap();
        Client {
            id,
            uuid,
            sink,
            inbox: player_sender,
        }
    }

    pub(crate) fn join(&mut self, name: &str) -> Client {
        self.join_with(name, client_requesting(2))
    }

    /// 用指定 UUID、存档字节和统计档案原文进服。
    ///
    /// Join with a given UUID, save bytes and statistics file text.
    pub(crate) fn join_uuid_with_files(
        &mut self,
        name: &str,
        uuid: Uuid,
        player_data: Option<Vec<u8>>,
        player_stats: Option<String>,
    ) -> Client {
        let saves = PlayerSaves::for_test(player_data, player_stats);
        self.join_with_saves(name, uuid, saves)
    }

    /// 用指定 UUID 和连接任务读好的存档进服。
    /// Join with a given UUID and the saves a connection task has read.
    pub(crate) fn join_with_saves(&mut self, name: &str, uuid: Uuid, saves: PlayerSaves) -> Client {
        let id = PlayerId(self.next_id);
        self.next_id += 1;
        let sink = FakeSink::default();
        let (player_sender, player_inbox) = self.inbox.player_channel();
        let request = JoinRequest {
            configuration_tags: None,
            id,
            uuid,
            name: name.to_owned(),
            properties: Vec::new(),
            client: client_requesting(2),
            permission_level: 0,
            is_op: false,
            transferred: false,
            origin: crate::ClientOrigin {
                host: "play.example.com".to_owned(),
                brand: "vanilla".to_owned(),
            },
            peer_ip: "127.0.0.1".to_owned(),
            address: "/127.0.0.1:50000".to_owned(),
            online_at_login: 0,
            saves,
            sink: Box::new(sink.clone()),
            inbox: player_inbox,
        };
        self.inbox.send(Inbound::Join(Box::new(request))).unwrap();
        Client {
            id,
            uuid,
            sink,
            inbox: player_sender,
        }
    }

    #[cfg(test)]
    pub(crate) fn request(&self, client: &Client, request: PlayRequest) {
        let in_flight = InFlight::acquire(&self.in_flight, QUOTA).expect("测试不会用完配额");
        self.send_request(client, request, in_flight);
    }

    #[cfg(feature = "plugin-test")]
    pub(super) fn try_request(&self, client: &Client, request: PlayRequest) -> bool {
        let Some(in_flight) = InFlight::acquire(&self.in_flight, QUOTA) else {
            return false;
        };
        self.send_request(client, request, in_flight)
    }

    fn send_request(&self, client: &Client, request: PlayRequest, in_flight: InFlight) -> bool {
        self.send_player_message(
            client,
            Inbound::Request {
                player: client.id,
                request,
                in_flight,
            },
        )
    }

    /// 一名玩家的请求和离开：照连接层走他自己的队列；对照模式下走主控队列。
    /// 世界已经扔掉这名玩家的队列（离开之后）时，和连接层一样不算错。
    ///
    /// A player's request or leave: through their own queue like the connection
    /// layer, or through the master queue in comparison mode. Like the
    /// connection layer, a queue the world has already dropped is not an error.
    pub(super) fn send_player_message(&self, client: &Client, message: Inbound) -> bool {
        if self.single_channel {
            self.inbox.send(message).unwrap();
            true
        } else {
            client.inbox.send(message).is_ok()
        }
    }

    pub(crate) fn tick(&mut self) {
        // 正式运行的节拍器在两刻之间留 50 ms，足够 IO 线程把上一刻的读回执
        // 全部送回信箱；测试的 tick 是背靠背的，这里显式做一次同步点，
        // 让「下一刻开头 poll_io 收齐整批读」的时序不依赖机器负载。
        // The real pacer leaves 50 ms between ticks, enough for the IO thread
        // to deliver all read replies. Test ticks are back-to-back, so add an
        // explicit sync point to keep the ordering deterministic.
        // 下界、末地的宿主（建了的话）各有自己的 IO 线程，一起同步。
        // The nether's and end's hosts (when built) have their own IO
        // threads; sync them too.
        for host in self.world.master.host.iter() {
            host.flush_io();
        }
        assert!(self.world.tick().is_continue());
    }

    #[cfg(test)]
    pub(crate) fn acknowledge_batch(&self, client: &Client, desired_chunks_per_tick: f32) {
        self.request(
            client,
            PlayRequest::ChunkBatchReceived {
                desired_chunks_per_tick,
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn load_player(&self, client: &Client) {
        self.request(
            client,
            PlayRequest::Other(mc_bamboo_data::packets::play::serverbound::PLAYER_LOADED),
        );
    }

    #[cfg(test)]
    pub(crate) fn client_tick_end(&self, client: &Client) {
        self.request(
            client,
            PlayRequest::Other(mc_bamboo_data::packets::play::serverbound::CLIENT_TICK_END),
        );
    }

    /// 让 `positions` 里的区块真的加载：走正式的加票 → 生成流水线 → 交付路径。
    /// 无限超平坦模式下每个位置本来就存在，直接返回；已加载模式下用 `Forced`
    /// 票（不过期）保持区块，再按需要推进几刻等交付预算把它们发到 region。
    pub(crate) fn ensure_loaded(&mut self, positions: &[ChunkPos]) {
        if !self.world.islands.region.chunks.is_loaded_mode() {
            return;
        }
        for &pos in positions {
            self.world
                .apply_ticket_ops([mc_bamboo_world::director::TicketOp::Forced {
                    pos,
                    forced: true,
                }]);
        }
        // 交付每刻有个数上限，脚下 3×3 豁免；这里循环到全部到位为止。多岛时远处的区块交付
        // 给它自己的岛，不一定是家岛，所以按任意一个岛已加载算。
        // Deliveries are capped per tick (the 3×3 footprint is exempt), so
        // loop until all are in. With several islands a far chunk goes to its
        // own island, not necessarily home, so any island counts.
        // 有计算线程时生成在后台跑，刻数不代表时间：64 刻以后每刻让一下，最多再等 30 秒。
        // With compute threads generation runs in the background and ticks say nothing
        // about time: past 64 ticks yield between ticks, for at most 30 more seconds.
        let mut ticks = 0;
        let mut deadline = None;
        loop {
            if positions
                .iter()
                .all(|&pos| self.world.islands.island_of_chunk(pos).is_some())
            {
                return;
            }
            self.tick();
            ticks += 1;
            if ticks >= 64 {
                let deadline = *deadline.get_or_insert_with(|| {
                    std::time::Instant::now() + std::time::Duration::from_secs(30)
                });
                if std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        panic!("测试要求交付的区块没能加载：{positions:?}");
    }
}
