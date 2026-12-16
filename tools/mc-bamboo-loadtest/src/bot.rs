//! 一名假玩家：握手 → 登录 → 配置 → Play，进服之后按 20 Hz 发移动包。
//!
//! 每名假玩家只有一条 tokio 任务，读、写、定时都在这一条任务里用 `select!` 串起来；
//! 200 名假玩家也只有一个 tokio 运行时，不会一名玩家一个线程。

use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_data::packets::configuration;
use mc_bamboo_protocol::{
    codec::{Reader, write_varint},
    compression,
    frame::{MAX_FRAME_LEN, find_frame},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use crate::{
    chunk_trace::SharedChunkTrace,
    motion::{Layout, Motion, Pattern},
    stats::{Second, SharedStats, TickSample},
    wire::{self, ABILITY_FLYING, CLIENT_TICKS_PER_SECOND, ServerPacket, State},
};

/// 进服和读包的时限。200 名玩家同时连上时服务端可能忙，留足余量。
const JOIN_TIMEOUT: Duration = Duration::from_secs(30);
/// 移动包的周期，20 Hz。
const CLIENT_TICK: Duration = Duration::from_millis(1000 / CLIENT_TICKS_PER_SECOND as u64);
/// 一秒的统计桶。
const SECOND: Duration = Duration::from_secs(1);

/// 每个客户端 tick 在移动包之外再发几个包（挥手和换格交替），只用来加大入站的量
/// （性能走查方案 17 的测量）。环境变量 `BOT_EXTRA_PACKETS`，缺省 0。
///
/// Extra packets per client tick besides the move (alternating swing and
/// hotbar selection), only to raise the inbound rate (performance review,
/// item 17). Environment variable `BOT_EXTRA_PACKETS`, default 0.
fn extra_packets() -> u64 {
    std::env::var("BOT_EXTRA_PACKETS")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

/// 一次假玩家运行需要的参数。
#[derive(Debug, Clone)]
pub struct BotConfig {
    pub addr: String,
    pub index: usize,
    pub bots: usize,
    pub pattern: Pattern,
    pub layout: Layout,
    pub speed: f64,
    pub start: Instant,
    pub stop: Instant,
    pub stats: SharedStats,
    pub name_prefix: Arc<str>,
    /// 打开后按「进入视距 → 收到区块包」计时，每名假玩家各记一份。
    pub chunk_trace: SharedChunkTrace,
    /// 客户端在 `client_information` 里声明的视距（缺省 8），区块追踪也按它复现 `T(vd)`。
    ///
    /// The view distance declared in `client_information` (default 8); the
    /// chunk trace reproduces `T(vd)` with it too.
    pub view_distance: i32,
    /// 是否量这名玩家从入口到下界区块到达的时间。
    ///
    /// Time this bot's trip from portal entry to arrival of the destination chunk.
    pub portal_probe: bool,
    /// 等初始位置包再开始移动，适用于真实地形的异步落地。
    ///
    /// Wait for initial position before moving while spawn placement is asynchronous.
    pub wait_for_spawn: bool,
    /// 先用自己的 `/tp` 去一个指定地点再落到地面，落地之前不动（同机对比的分散场景）。
    ///
    /// Go to a given place with an own `/tp` and drop to the ground first; no
    /// movement before landing (the cross-server spread scenario).
    pub spot: Option<Spot>,
    /// 定时发一条命令，量到约定回执的往返。
    ///
    /// Send a command periodically and time the round trip to its agreed reply.
    pub probe: Option<CommandProbe>,
    /// 按固定速率发一串命令（只给一名假玩家，比如召唤生物）。
    ///
    /// Send a list of commands at a fixed rate (for one bot, e.g. summoning mobs).
    pub script: Option<Script>,
    /// 像原版客户端一样：脚下的区块还没收到就原地不动，收到再走（同机对比的跑图场景）。
    ///
    /// Like the vanilla client: stand still while the chunk underfoot has not
    /// arrived and move on once it has (the cross-server exploration scenario).
    pub wait_for_chunks: bool,
    /// 盯着这几格（绝对坐标），每变一次记一次（只给一名假玩家，比如核对红石机器在跑）。
    ///
    /// Count each change of these blocks (absolute positions; for one bot,
    /// e.g. to check that redstone machines are running).
    pub watch: Arc<[BlockPos]>,
}

/// 假玩家要去的地点：`(x, z)`、先停在哪个高度、什么时候出发。
///
/// Where a bot goes: `(x, z)`, the height to wait at, and when to set off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub x: f64,
    pub z: f64,
    pub hover_y: f64,
    pub at: Instant,
}

/// 发出去等回执的命令。`token` 出现在 `system_chat` 负载里就算收到。
///
/// A command whose reply is awaited; the reply is the first `system_chat`
/// whose payload contains `token`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandProbe {
    pub command: Arc<str>,
    pub token: Arc<[u8]>,
    pub every: Duration,
}

/// 一串命令和发送速率。
///
/// A list of commands and the rate to send them at.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub lines: Arc<[String]>,
    pub per_second: f64,
    pub at: Instant,
}

/// 隔多久重发一次去地点、落地的命令（上一次没生效时）。
const SPOT_RETRY: Duration = Duration::from_secs(5);
/// 到了地点等中心区块多久还没等到就直接发落地命令。
const SPOT_CHUNK_WAIT: Duration = Duration::from_secs(30);
/// 落地：在自己的位置上按最高的挡路方块（不算树叶）放到地面。
const LAND_COMMAND: &str =
    "execute at @s positioned over motion_blocking_no_leaves run tp @s ~ ~ ~";

/// 分散场景里一名假玩家走到哪一步了。
///
/// How far a bot has got in the spread scenario.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SpotPhase {
    Waiting,
    Teleporting { sent: Instant },
    AwaitChunk { since: Instant },
    Landing { sent: Instant, positions: u64 },
    Landed,
}

/// 一名假玩家的结果。`Joined` 表示它走到过 Play 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 跑满了时长，正常结束。
    Completed,
    /// 没走到 Play 就结束了。
    JoinFailed(String),
    /// 进服之后中途掉线。
    Dropped(String),
}

/// `roam` 一次在线多久（秒）、断开以后隔多久再连（秒）。
const ROAM_SESSION_SECS: (u64, u64) = (180, 480);
const ROAM_REJOIN_SECS: (u64, u64) = (3, 15);
/// `roam` 隔多久聊一句、发一条命令（秒）。
const ROAM_CHAT_SECS: (u64, u64) = (20, 60);
const ROAM_COMMAND_SECS: (u64, u64) = (60, 180);

/// 一名假玩家跑完，返回它的结果。`roam` 一直跑到时长用完：每次在线一段随机的时间就断开、
/// 过几秒用同一个名字再连（进服失败或者中途掉线都记进统计，然后照样再连）。
///
/// Run one bot and return its outcome. A `roam` bot keeps going until the
/// run ends: after a random time online it disconnects and comes back a few
/// seconds later under the same name (failed joins and drops are counted and
/// it reconnects anyway).
pub async fn run(config: BotConfig) -> Outcome {
    if config.pattern != Pattern::Roam {
        return run_inner(&config, config.stop)
            .await
            .unwrap_or_else(|outcome| outcome);
    }
    let mut rng = Lcg::new(config.index as u64 ^ 0x5eed);
    loop {
        let now = Instant::now();
        if now >= config.stop {
            return Outcome::Completed;
        }
        let session = Duration::from_secs(rng.between(ROAM_SESSION_SECS));
        let until = (now + session).min(config.stop);
        match run_inner(&config, until).await {
            Ok(_) => {}
            Err(Outcome::JoinFailed(reason)) => config.stats.login_failure(reason),
            Err(Outcome::Dropped(reason)) => {
                config
                    .stats
                    .dropped(config.index, config.start.elapsed(), reason)
            }
            Err(Outcome::Completed) => {}
        }
        let pause = Duration::from_secs(rng.between(ROAM_REJOIN_SECS));
        let resume = (Instant::now() + pause).min(config.stop);
        tokio::time::sleep_until(resume.into()).await;
    }
}

/// 一个不需要额外依赖的确定性伪随机数，只用来挑时长和聊天对象。
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// `low..=high` 之间。
    fn between(&mut self, (low, high): (u64, u64)) -> u64 {
        low + self.next() % (high - low + 1)
    }
}

async fn run_inner(config: &BotConfig, until: Instant) -> Result<Outcome, Outcome> {
    let BotConfig {
        addr,
        index,
        bots,
        pattern,
        layout,
        speed,
        start,
        stop: _,
        stats,
        name_prefix,
        ..
    } = config;
    let name = format!("{name_prefix}{index:04}");
    let stream = tokio::time::timeout(JOIN_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| Outcome::JoinFailed("connect timed out".to_owned()))?
        .map_err(|error| Outcome::JoinFailed(format!("connect: {error}")))?;
    stream
        .set_nodelay(true)
        .map_err(|error| Outcome::JoinFailed(format!("set_nodelay: {error}")))?;
    let mut connection = Connection::new(stream, config.portal_probe, view_distance_byte(config));
    connection.run_start = Some(*start);
    connection.bot = *index;
    connection.token = config.probe.as_ref().map(|probe| probe.token.clone());
    connection.watch = config
        .watch
        .iter()
        .enumerate()
        .map(|(i, &pos)| (pos, i))
        .collect();
    connection.spot_chunk = config.spot.map(|spot| ChunkPos::containing(spot.x, spot.z));
    if config.wait_for_chunks {
        connection.loaded = Some(HashSet::new());
    }
    let joined = tokio::time::timeout(JOIN_TIMEOUT, connection.join(&name))
        .await
        .map_err(|_| Outcome::JoinFailed("login timed out".to_owned()))??;
    stats.connected(start.elapsed(), joined);

    let mut motion = Motion::new(*pattern, *layout, *index, *bots, *speed);
    motion.reseed(start.elapsed().as_millis() as u64);
    play(config, &mut connection, &mut motion, until)
        .await
        .map(|()| Outcome::Completed)
        .map_err(Outcome::Dropped)
}

#[derive(Clone, Copy)]
enum Arrival {
    WaitingForPosition(DimId),
    WaitingForChunk(DimId, ChunkPos),
}

#[derive(Default)]
struct PortalProbe {
    entry: Option<Instant>,
    respawn: Option<Instant>,
}

fn view_distance_byte(config: &BotConfig) -> u8 {
    u8::try_from(config.view_distance.clamp(2, 32)).unwrap_or(8)
}

/// 一条连接的读写状态和压缩阈值。
struct Connection {
    stream: TcpStream,
    read_buffer: Vec<u8>,
    compression: Option<i32>,
    state: State,
    login_done: bool,
    arrival: Option<Arrival>,
    position_received: bool,
    portal: Option<PortalProbe>,
    /// 在 `client_information` 里声明的视距。
    view_distance: u8,
    /// 整次运行的起点和这名假玩家的编号，给带时刻的样本用。
    run_start: Option<Instant>,
    bot: usize,
    /// 这条连接上收到过几个 `set_time`、上一个的到达时刻和 `gameTime`。
    set_times_seen: u32,
    last_set_time: Option<(Instant, i64)>,
    /// 服务端给过几次位置、最近一次（换算成绝对坐标）是哪里。
    positions: u64,
    last_position: Option<(f64, f64, f64)>,
    /// 要去的地点所在的区块，和它是否已经到了。
    spot_chunk: Option<ChunkPos>,
    spot_chunk_seen: bool,
    /// 命令往返：约定的回执字节串、在等的那一条是什么时候发的。
    token: Option<Arc<[u8]>>,
    awaiting_reply: Option<Instant>,
    /// 手上有哪些区块（只在 `wait_for_chunks` 时记）。
    ///
    /// The chunks held (tracked only with `wait_for_chunks`).
    loaded: Option<HashSet<ChunkPos>>,
    /// 盯着的格子，和读方块变化包用的缓冲。
    ///
    /// The watched blocks and a buffer for reading block-change packets.
    watch: HashMap<BlockPos, usize>,
    changes: Vec<BlockPos>,
}

impl Connection {
    fn new(stream: TcpStream, portal_probe: bool, view_distance: u8) -> Self {
        Self {
            stream,
            read_buffer: Vec::with_capacity(64 * 1024),
            compression: None,
            state: State::Login,
            login_done: false,
            arrival: None,
            position_received: false,
            portal: portal_probe.then(PortalProbe::default),
            view_distance,
            run_start: None,
            bot: 0,
            set_times_seen: 0,
            last_set_time: None,
            positions: 0,
            last_position: None,
            spot_chunk: None,
            spot_chunk_seen: false,
            token: None,
            awaiting_reply: None,
            loaded: None,
            watch: HashMap::new(),
            changes: Vec::new(),
        }
    }

    /// 走完 Login 和 Configuration，返回连接用了多久。
    async fn join(&mut self, name: &str) -> Result<Duration, Outcome> {
        let began = Instant::now();
        // 握手和 hello 都在压缩启用之前，直接写未压缩帧。
        self.write(&wire::handshake_frame())
            .await
            .map_err(Outcome::JoinFailed)?;
        self.write(&wire::hello_frame(name))
            .await
            .map_err(Outcome::JoinFailed)?;

        loop {
            let payload = self.read_packet().await.map_err(Outcome::JoinFailed)?;
            match wire::classify(self.state, &payload) {
                ServerPacket::LoginCompression(threshold) => {
                    self.compression = Some(threshold);
                    // 压缩包本身是未压缩的，之后两个方向都要带压缩层。
                }
                ServerPacket::LoginFinished => {
                    self.login_done = true;
                    self.state = State::Configuration;
                    self.write(&wire::login_acknowledged_frame())
                        .await
                        .map_err(Outcome::JoinFailed)?;
                    self.write(&wire::client_information_frame_with(self.view_distance))
                        .await
                        .map_err(Outcome::JoinFailed)?;
                }
                ServerPacket::LoginDisconnect(_) => {
                    return Err(Outcome::JoinFailed(format!(
                        "login refused: {}",
                        wire::disconnect_key(State::Login, &payload)
                            .unwrap_or_else(|| "unknown reason".to_owned())
                    )));
                }
                ServerPacket::SelectKnownPacks => {
                    self.write(&wire::select_known_packs_frame())
                        .await
                        .map_err(Outcome::JoinFailed)?;
                }
                ServerPacket::FinishConfiguration => {
                    self.write(&wire::finish_configuration_frame())
                        .await
                        .map_err(Outcome::JoinFailed)?;
                    self.state = State::Play;
                    return Ok(began.elapsed());
                }
                ServerPacket::ConfigurationDisconnect => {
                    return Err(Outcome::JoinFailed(format!(
                        "configuration refused: {}",
                        wire::disconnect_key(State::Configuration, &payload)
                            .unwrap_or_else(|| "unknown reason".to_owned())
                    )));
                }
                ServerPacket::ConfigurationKeepAlive(id) => {
                    let mut body = Vec::new();
                    write_varint(&mut body, configuration::serverbound::KEEP_ALIVE);
                    body.extend_from_slice(&id.to_be_bytes());
                    self.write(&wire::frame(&body))
                        .await
                        .map_err(Outcome::JoinFailed)?;
                }
                _ => {}
            }
        }
    }

    /// 读一个包。压缩包在客户端这边直接消化，返回的总是解压后的负载。
    async fn read_packet(&mut self) -> Result<Vec<u8>, String> {
        loop {
            let bounds = find_frame(&self.read_buffer, MAX_FRAME_LEN)
                .map_err(|error| format!("invalid frame: {error}"))?;
            let Some(bounds) = bounds else {
                let read = self
                    .stream
                    .read_buf(&mut self.read_buffer)
                    .await
                    .map_err(|error| format!("read: {error}"))?;
                if read == 0 {
                    let reason = if self.read_buffer.is_empty() {
                        "server closed the connection".to_owned()
                    } else {
                        "truncated frame".to_owned()
                    };
                    return Err(reason);
                }
                continue;
            };
            let end = bounds.header_len + bounds.payload_len;
            let mut payload = self.read_buffer[bounds.header_len..end].to_vec();
            self.read_buffer.drain(..end);

            if self.compression.is_none()
                && !self.login_done
                && wire::packet_id(&payload)
                    == Some(mc_bamboo_data::packets::login::clientbound::LOGIN_COMPRESSION)
            {
                self.compression = wire::login_compression_threshold(&payload);
                continue;
            }
            if let Some(threshold) = self.compression {
                payload = compression::decode(&payload, threshold)
                    .map_err(|error| format!("invalid compressed packet: {error}"))?;
            }
            return Ok(payload);
        }
    }
}

/// Play 状态的主循环：读包、自动回应、按 20 Hz 移动、按秒汇总计数。
async fn play(
    config: &BotConfig,
    connection: &mut Connection,
    motion: &mut Motion,
    stop: Instant,
) -> Result<(), String> {
    let BotConfig {
        pattern,
        stats,
        index,
        chunk_trace,
        view_distance,
        bots,
        name_prefix,
        start,
        ..
    } = config;
    let stop = &stop;
    let tracing = chunk_trace.as_deref();
    let mut second = Second::default();
    // 秒桶按整次运行的起点算，`roam` 重连以后接着原来的编号。
    // Second buckets count from the start of the whole run, so a `roam`
    // reconnect continues the numbering.
    let mut second_index = start.elapsed().as_secs();
    let roam = *pattern == Pattern::Roam;
    let mut rng = Lcg::new((*index as u64) << 20 ^ second_index);
    let mut next_chat = Instant::now() + Duration::from_secs(rng.between(ROAM_CHAT_SECS));
    let mut next_command = Instant::now() + Duration::from_secs(rng.between(ROAM_COMMAND_SECS));
    let mut chats = 0_u64;
    // 客户端主动发的 ping 用负数 id，不会和服务端心跳的 id 撞上。
    let mut ping_id = -1_i64;
    let mut pending: HashMap<i64, Instant> = HashMap::new();
    let mut flying = false;
    let extra = extra_packets();
    let mut spot_phase = if config.spot.is_some() {
        SpotPhase::Waiting
    } else {
        SpotPhase::Landed
    };
    // 命令往返从落地（没有地点时从进服）5 秒后开始，按编号错开。
    // Command round trips start 5 s after landing (or joining without a
    // spot), staggered by index.
    let mut probe_next: Option<Instant> = None;
    let mut script_sent = 0_usize;

    // 真实客户端画出世界之后才发 player_loaded；这里进服就发，服务端才会接受移动。
    connection.write(&wire::player_loaded_frame()).await?;
    // stand 也要每 tick 发位置包，服务端才持续看到在线活动。
    let mut second_ends = Instant::now() + SECOND;
    // 服务端跑得慢时一次 select 可能跨过好几个 20 Hz 时刻；只补一个移动包，
    // 否则一口气塞进去的位置会被速度检查拉回。
    let mut ticks_sent = 0_u64;
    let started = Instant::now();
    if let Some(trace) = tracing {
        trace.tick(
            *index,
            started,
            motion.position(),
            motion.direction(),
            *view_distance,
        );
    }

    loop {
        let now = Instant::now();
        let remaining = stop.saturating_duration_since(now);
        if remaining.is_zero() {
            break;
        }
        let next_tick = started
            .checked_add(
                CLIENT_TICK * u32::try_from(ticks_sent.saturating_add(1)).unwrap_or(u32::MAX),
            )
            .map_or(remaining, |due| {
                due.saturating_duration_since(now).min(remaining)
            });
        let next_second = second_ends.saturating_duration_since(now).min(remaining);
        let sleep = next_tick.min(next_second);
        tokio::select! {
            // 读 socket 的同时等下一个 20 Hz 时刻，不让定时器另起任务。
            readable = connection.stream.readable(), if sleep > Duration::ZERO => {
                let _ = readable;
                // 读满一帧或者读到一个完整包后退出这次 select 分支。
                drain_available(
                    connection,
                    &mut second,
                    stats,
                    &mut pending,
                    motion,
                    tracing,
                    *index,
                )
                .await?;
            }
            _ = tokio::time::sleep(sleep) => {}
        }

        let now = Instant::now();
        let landed_before = spot_phase == SpotPhase::Landed;
        if let Some(spot) = config.spot {
            spot_phase = advance_spot(connection, &mut second, spot, spot_phase, now).await?;
        }
        if let Some(probe) = &config.probe
            && spot_phase == SpotPhase::Landed
        {
            let due = *probe_next.get_or_insert_with(|| {
                let every = probe.every.as_millis().max(1) as u64;
                let offset = (*index as u64).wrapping_mul(7919) % every;
                now + Duration::from_secs(5) + Duration::from_millis(offset)
            });
            if now >= due {
                if connection.awaiting_reply.take().is_some() {
                    stats.command_timeout(start.elapsed());
                }
                second.bytes_out += connection
                    .write(&wire::chat_command_frame(&probe.command))
                    .await?;
                second.packets_out += 1;
                connection.awaiting_reply = Some(Instant::now());
                probe_next = Some(due + probe.every);
            }
        }
        if let Some(script) = &config.script
            && now >= script.at
            && script_sent < script.lines.len()
        {
            let due = ((now - script.at).as_secs_f64() * script.per_second) as usize;
            let due = due.clamp(script_sent, script.lines.len());
            if due > script_sent {
                let batch: Vec<u8> = script.lines[script_sent..due]
                    .iter()
                    .flat_map(|line| wire::chat_command_frame(line))
                    .collect();
                second.bytes_out += connection.write(&batch).await?;
                second.packets_out += (due - script_sent) as u64;
                if due == script.lines.len() {
                    tracing::info!(bot = *index, lines = due, "bench script finished");
                }
                script_sent = due;
            }
        }
        if !landed_before && spot_phase == SpotPhase::Landed {
            tracing::debug!(bot = *index, "bench bot landed at its spot");
        }
        if now >= second_ends {
            stats.second(second_index, second);
            second = Second::default();
            second_index += 1;
            second_ends += SECOND;
            // 每秒一次往返测量。服务端的 pong 在连接任务里就地回，不经过世界线程，
            // 所以量的是网络加连接层的往返，和心跳回应走同一条路径。
            let now = Instant::now();
            pending.insert(ping_id, now);
            let bytes = connection.write(&wire::ping_request_frame(ping_id)).await?;
            second.bytes_out += bytes;
            second.packets_out += 1;
            ping_id -= 1;
        }
        let target_ticks = u64::try_from((now - started).as_millis() / CLIENT_TICK.as_millis())
            .unwrap_or(u64::MAX);
        if target_ticks > ticks_sent {
            ticks_sent = target_ticks.max(ticks_sent + 1);
            if config.wait_for_spawn
                && (!connection.position_received || connection.arrival.is_some())
            {
                continue;
            }
            if spot_phase != SpotPhase::Landed {
                continue;
            }
            if let Some(loaded) = &connection.loaded {
                // 原版客户端在收到出生位置之前、脚下区块没到时都不走这一刻，也不发移动包。
                // The vanilla client skips the tick, move included, before the
                // spawn position and while the chunk underfoot has not arrived.
                if connection.positions == 0 {
                    continue;
                }
                let (x, _, z) = motion.position();
                if !loaded.contains(&ChunkPos::containing(x, z)) {
                    second.chunk_waits += 1;
                    continue;
                }
            }
            second.moves += 1;
            // 被服务端拉回之后从服务端给的位置继续走。
            let position = motion.step(CLIENT_TICK.as_secs_f64());
            if let Some(trace) = tracing {
                trace.tick(*index, now, position, motion.direction(), *view_distance);
            }
            let on_ground = !motion.flying();
            let batch = [
                wire::move_player_pos_frame(position, on_ground),
                wire::client_tick_end_frame(),
            ]
            .concat();
            let bytes = connection.write(&batch).await?;
            second.bytes_out += bytes;
            second.packets_out += 2;
            if extra > 0 {
                let mut burst = Vec::new();
                for n in 0..extra {
                    if n % 2 == 0 {
                        burst.extend(wire::punch_frame());
                    } else {
                        let slot = ((ticks_sent + n) % 9) as i16;
                        burst.extend(wire::set_carried_item_frame(slot));
                    }
                }
                second.bytes_out += connection.write(&burst).await?;
                second.packets_out += extra;
            }
            if roam {
                // 起飞、落地时报一次飞行状态；聊天和命令按各自的随机间隔。
                // Report flying on take-off and landing; chat and commands
                // on their own random intervals.
                if motion.flying() != flying {
                    flying = motion.flying();
                    let flags = if flying { ABILITY_FLYING } else { 0 };
                    second.bytes_out += connection
                        .write(&wire::player_abilities_frame(flags))
                        .await?;
                    second.packets_out += 1;
                }
                if now >= next_chat {
                    chats += 1;
                    second.bytes_out += connection
                        .write(&wire::chat_frame(&format!("roaming {index} #{chats}")))
                        .await?;
                    second.packets_out += 1;
                    next_chat = now + Duration::from_secs(rng.between(ROAM_CHAT_SECS));
                }
                if now >= next_command {
                    let other = rng.between((0, (*bots).max(1) as u64 - 1));
                    // 后三种要管理员（场景给每名假玩家 `op`），量按需借岛：改自己的模式、
                    // 杀自己（死了按 `player_combat_kill` 点重生）、给自己加效果。
                    // The last three need operator status (the scene ops every bot)
                    // and exercise on-demand borrowing: own game mode, killing
                    // oneself (respawning on `player_combat_kill`), an own effect.
                    let command = match rng.between((0, 5)) {
                        0 => format!("msg {name_prefix}{other:04} hello from {index}"),
                        1 => "list".to_owned(),
                        2 => "me waves".to_owned(),
                        3 => "gamemode creative".to_owned(),
                        4 => "kill @s".to_owned(),
                        _ => "effect give @s minecraft:speed 5".to_owned(),
                    };
                    second.bytes_out += connection
                        .write(&wire::chat_command_frame(&command))
                        .await?;
                    second.packets_out += 1;
                    next_command = now + Duration::from_secs(rng.between(ROAM_COMMAND_SECS));
                }
            } else if !flying && pattern.needs_flying() && ticks_sent >= 2 {
                // 服务端按创造模式允许飞行；先上报正在飞，避免飞行踢。
                let bytes = connection
                    .write(&wire::player_abilities_frame(ABILITY_FLYING))
                    .await?;
                second.bytes_out += bytes;
                second.packets_out += 1;
                flying = true;
            }
        }
    }

    // 结束前把最后一秒的零头记进去。
    stats.second(second_index, second);
    Ok(())
}

/// 把 socket 里已经能读到的字节都消化掉，回应需要回应的包。
///
/// 返回 `Err` 表示连接结束（正常关闭、服务端断开、协议错误）。
async fn drain_available(
    connection: &mut Connection,
    second: &mut Second,
    stats: &SharedStats,
    pending: &mut HashMap<i64, Instant>,
    motion: &mut Motion,
    tracing: Option<&crate::chunk_trace::ChunkTrace>,
    bot: usize,
) -> Result<(), String> {
    loop {
        // 只在缓冲区里已有完整帧时解析；没有就读一次 socket。
        let has_frame = matches!(
            find_frame(&connection.read_buffer, MAX_FRAME_LEN),
            Ok(Some(_))
        );
        if !has_frame {
            match connection.stream.try_read_buf(&mut connection.read_buffer) {
                Ok(read) if read > 0 => {
                    second.bytes_in += read as u64;
                    continue;
                }
                Ok(_) => return Err("server closed the connection".to_owned()),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(format!("read: {error}")),
            }
        }
        let payload = match connection.read_packet().await {
            Ok(payload) => payload,
            Err(reason) => return Err(reason),
        };
        second.packets_in += 1;
        // 一帧的长度前缀不进统计里：read_buf 记的是 socket 上真实收到的字节。
        handle(
            connection,
            second,
            stats,
            pending,
            motion,
            &payload,
            (tracing, bot),
        )
        .await?;
    }
}

/// 回应一个服务端发来的包，其余只计数。
async fn handle(
    connection: &mut Connection,
    second: &mut Second,
    stats: &SharedStats,
    pending: &mut HashMap<i64, Instant>,
    motion: &mut Motion,
    payload: &[u8],
    (trace, bot): (Option<&crate::chunk_trace::ChunkTrace>, usize),
) -> Result<(), String> {
    match wire::classify(State::Play, payload) {
        ServerPacket::KeepAlive(id) => {
            // 用客户端发起的 ping 量往返：服务端会立刻回一个 pong。
            // 心跳本身也原样回，服务端才不会按超时断开。
            let now = Instant::now();
            pending.insert(id, now);
            let batch = [wire::keep_alive_frame(id), wire::ping_request_frame(id)].concat();
            let bytes = connection.write(&batch).await?;
            second.bytes_out += bytes;
            second.packets_out += 2;
        }
        ServerPacket::ChunkBatchFinished => {
            let bytes = connection
                .write(&wire::chunk_batch_received_frame())
                .await?;
            second.bytes_out += bytes;
            second.packets_out += 1;
        }
        ServerPacket::Respawn(dim) => {
            connection.arrival = Some(Arrival::WaitingForPosition(dim));
            if let Some(loaded) = &mut connection.loaded {
                loaded.clear();
            }
            if dim == DimId::Nether
                && let Some(probe) = &mut connection.portal
            {
                probe.respawn = Some(Instant::now());
            }
        }
        ServerPacket::PlayerPosition(position) => {
            connection.position_received = true;
            let at = position.resolve(motion.position());
            connection.positions += 1;
            connection.last_position = Some(at);
            if let Some(probe) = &mut connection.portal
                && probe.entry.is_none()
                && at == crate::dimensions::PORTAL_ENTRY
            {
                probe.entry = Some(Instant::now());
                tracing::info!(bot, "bench portal client entry");
            }
            if let Some(Arrival::WaitingForPosition(dim)) = connection.arrival {
                connection.arrival = Some(Arrival::WaitingForChunk(
                    dim,
                    ChunkPos::containing(at.0, at.2),
                ));
                tracing::debug!(target: "bamboo_bench", bot, %dim, "bench bot arrived");
                if dim == DimId::Nether
                    && let Some(entry) = connection.portal.as_ref().and_then(|probe| probe.entry)
                {
                    tracing::info!(
                        bot,
                        elapsed_ns = entry.elapsed().as_nanos() as u64,
                        "bench portal position"
                    );
                }
            }
            motion.snap_to(at);
            let bytes = connection
                .write(&wire::accept_teleportation_frame(position.id, at))
                .await?;
            second.bytes_out += bytes;
            second.packets_out += 1;
        }
        ServerPacket::LevelChunkWithLight { x, z } => {
            second.chunks_in += 1;
            if let Some(loaded) = &mut connection.loaded {
                loaded.insert(ChunkPos::new(x, z));
            }
            if connection.spot_chunk == Some(ChunkPos::new(x, z)) {
                connection.spot_chunk_seen = true;
            }
            if let Some(Arrival::WaitingForChunk(dim, center)) = connection.arrival
                && center == ChunkPos::new(x, z)
            {
                if dim == DimId::Nether
                    && let Some(entry) = connection.portal.as_ref().and_then(|probe| probe.entry)
                {
                    let now = Instant::now();
                    let respawn = connection.portal.as_ref().and_then(|probe| probe.respawn);
                    tracing::info!(
                        bot,
                        x,
                        z,
                        elapsed_ns = now.duration_since(entry).as_nanos() as u64,
                        after_respawn_ns =
                            respawn.map_or(0, |at| now.duration_since(at).as_nanos() as u64),
                        "bench portal center chunk"
                    );
                }
                connection.arrival = None;
                second.bytes_out += connection.write(&wire::player_loaded_frame()).await?;
                second.packets_out += 1;
            }
            if let Some(trace) = trace {
                trace.chunk(
                    bot,
                    Instant::now(),
                    x,
                    z,
                    motion.position(),
                    motion.direction(),
                );
            }
        }
        ServerPacket::PlayerCombatKill => {
            let bytes = connection.write(&wire::perform_respawn_frame()).await?;
            second.bytes_out += bytes;
            second.packets_out += 1;
        }
        ServerPacket::Disconnect(_) => {
            return Err(format!(
                "kicked: {}",
                wire::disconnect_key(State::Play, payload)
                    .unwrap_or_else(|| "unknown reason".to_owned())
            ));
        }
        ServerPacket::SetTime { game_time, .. } => {
            let now = Instant::now();
            connection.set_times_seen = connection.set_times_seen.saturating_add(1);
            // 进服那一个（带全部时钟）不在 20 刻的节拍上，从第二个起才算间隔。
            // The join one (with every clock) is off the 20-tick beat; intervals
            // count from the second one on.
            if connection.set_times_seen >= 3
                && let Some((previous, previous_time)) = connection.last_set_time
            {
                let interval = now - previous;
                let game_ticks = game_time - previous_time;
                second.set_times += 1;
                second.set_time_us += interval.as_micros() as u64;
                second.game_ticks += u64::try_from(game_ticks).unwrap_or(0);
                if let Some(start) = connection.run_start {
                    stats.tick_sample(TickSample {
                        bot: connection.bot,
                        at: now - start,
                        interval,
                        game_ticks,
                    });
                }
            }
            connection.last_set_time = Some((now, game_time));
        }
        ServerPacket::ForgetLevelChunk { x, z } => {
            if let Some(loaded) = &mut connection.loaded {
                loaded.remove(&ChunkPos::new(x, z));
            }
        }
        ServerPacket::BlockChanges => {
            let mut changes = std::mem::take(&mut connection.changes);
            wire::block_changes(payload, &mut changes);
            second.block_changes += changes.len() as u64;
            if !connection.watch.is_empty()
                && let Some(start) = connection.run_start
            {
                let at = start.elapsed();
                for pos in &changes {
                    if let Some(&index) = connection.watch.get(pos) {
                        stats.watched_change(at, index);
                    }
                }
            }
            connection.changes = changes;
        }
        ServerPacket::SystemChat => {
            if let (Some(token), Some(sent)) = (&connection.token, connection.awaiting_reply)
                && payload
                    .windows(token.len())
                    .any(|window| window == &token[..])
            {
                let census = &token[..] == b"commands.execute.conditional.pass_count";
                connection.awaiting_reply = None;
                if let Some(start) = connection.run_start {
                    stats.command_rtt(start.elapsed(), sent.elapsed());
                    if census && let Some(count) = wire::conditional_count(payload) {
                        stats.entity_count(start.elapsed(), count);
                    }
                }
            }
        }
        _ => {
            // pong_response 带客户端发起 ping 时的 id，用它量一次往返。
            let mut reader = Reader::new(payload);
            if reader.varint() == Ok(mc_bamboo_data::packets::play::clientbound::PONG_RESPONSE)
                && let Ok(time) = reader.i64()
                && let Some(sent) = pending.remove(&time)
            {
                stats.keep_alive_rtt(sent.elapsed().as_millis() as u64);
                if let Some(start) = connection.run_start {
                    stats.timed_rtt(start.elapsed(), sent.elapsed());
                }
            }
        }
    }
    Ok(())
}

/// 写一批未压缩帧，返回写出去的字节数。
impl Connection {
    async fn write(&mut self, frames: &[u8]) -> Result<u64, String> {
        let encoded = wire::encode_outgoing(frames, self.compression)?;
        let len = encoded.len() as u64;
        self.stream
            .write_all(&encoded)
            .await
            .map_err(|error| format!("write: {error}"))?;
        Ok(len)
    }
}

/// 分散场景的一步：到点发 `/tp` 去地点，等那里的区块到了再落地；上一次没生效就隔
/// [`SPOT_RETRY`] 重发（比如管理员权限还没给上）。
///
/// One step of the spread scenario: when due, `/tp` to the spot, wait for
/// its chunk, then drop to the ground; resend every [`SPOT_RETRY`] while the
/// last one has not taken effect (for example before operator status lands).
async fn advance_spot(
    connection: &mut Connection,
    second: &mut Second,
    spot: Spot,
    phase: SpotPhase,
    now: Instant,
) -> Result<SpotPhase, String> {
    let near = |position: Option<(f64, f64, f64)>| {
        position.is_some_and(|(x, _, z)| (x - spot.x).abs() < 2.0 && (z - spot.z).abs() < 2.0)
    };
    let teleport = format!("tp @s {:.1} {:.1} {:.1}", spot.x, spot.hover_y, spot.z);
    let next = match phase {
        SpotPhase::Waiting if now >= spot.at && connection.position_received => {
            send_command(connection, second, &teleport).await?;
            SpotPhase::Teleporting { sent: now }
        }
        SpotPhase::Teleporting { .. } if near(connection.last_position) => {
            SpotPhase::AwaitChunk { since: now }
        }
        SpotPhase::Teleporting { sent } if now - sent >= SPOT_RETRY => {
            send_command(connection, second, &teleport).await?;
            SpotPhase::Teleporting { sent: now }
        }
        SpotPhase::AwaitChunk { since }
            if connection.spot_chunk_seen || now - since >= SPOT_CHUNK_WAIT =>
        {
            let positions = connection.positions;
            send_command(connection, second, LAND_COMMAND).await?;
            SpotPhase::Landing {
                sent: now,
                positions,
            }
        }
        SpotPhase::Landing { positions, .. }
            if connection.positions > positions && near(connection.last_position) =>
        {
            SpotPhase::Landed
        }
        SpotPhase::Landing { sent, .. } if now - sent >= SPOT_RETRY => {
            let positions = connection.positions;
            send_command(connection, second, LAND_COMMAND).await?;
            SpotPhase::Landing {
                sent: now,
                positions,
            }
        }
        other => other,
    };
    Ok(next)
}

async fn send_command(
    connection: &mut Connection,
    second: &mut Second,
    command: &str,
) -> Result<(), String> {
    second.bytes_out += connection.write(&wire::chat_command_frame(command)).await?;
    second.packets_out += 1;
    Ok(())
}

/// 第 `n` 个地点在方形螺旋上的格子：0 是原点（出生点），1–8 是第一圈，依此类推。
///
/// The cell of spot `n` on a square spiral: 0 is the origin (spawn), 1–8
/// the first ring, and so on.
pub fn spiral_cell(n: usize) -> (i32, i32) {
    if n == 0 {
        return (0, 0);
    }
    let mut remaining = n - 1;
    let mut ring = 1_i32;
    loop {
        let cells = 8 * ring as usize;
        if remaining < cells {
            let side = 2 * ring as usize;
            let k = (remaining % side) as i32;
            return match remaining / side {
                0 => (ring, -ring + 1 + k),
                1 => (ring - 1 - k, ring),
                2 => (-ring, ring - 1 - k),
                _ => (-ring + 1 + k, -ring),
            };
        }
        remaining -= cells;
        ring += 1;
    }
}

/// 第 `index` 名假玩家的地点中心：每 `per_spot` 人一处，地点之间隔 `spacing_chunks` 个区块，
/// 从第一圈排起（不占出生点那一格）。
///
/// The spot centre for bot `index`: `per_spot` bots per spot, spots
/// `spacing_chunks` chunks apart, starting from the first ring (spawn's cell
/// is left out).
pub fn spot_center(index: usize, per_spot: usize, spacing_chunks: i32) -> (f64, f64) {
    let (cx, cz) = spiral_cell(index / per_spot.max(1) + 1);
    let stride = f64::from(spacing_chunks) * 16.0;
    (f64::from(cx) * stride + 8.5, f64::from(cz) * stride + 8.5)
}

/// `wait-join` 的结果：第几次尝试进的服，各个时刻（Unix 毫秒）。
///
/// The result of `wait-join`: which attempt got in and when (Unix ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinTimes {
    pub attempts: u32,
    pub connected_ms: u128,
    pub play_ms: u128,
    pub position_ms: u128,
    pub chunk_ms: u128,
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

/// 反复尝试进服，直到走进 Play、收到出生位置和第一个区块，或者到了 `deadline`。
/// 服务端还没监听、还没开始处理登录时都只是重试。量冷启动到能进服的时间用。
///
/// Keep trying to join until Play is reached and the spawn position and a
/// first chunk have arrived, or `deadline` passes. A server that is not yet
/// listening or not yet handling logins is simply retried. Used to time a
/// cold start until the server can be joined.
pub async fn wait_join(
    addr: &str,
    name: &str,
    view_distance: u8,
    deadline: Instant,
) -> Result<JoinTimes, String> {
    let mut attempts = 0_u32;
    let mut last_error = String::from("no attempt");
    while Instant::now() < deadline {
        attempts += 1;
        let stream = match TcpStream::connect(addr).await {
            Ok(stream) => stream,
            Err(error) => {
                last_error = format!("connect: {error}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let connected_ms = unix_ms();
        let mut connection = Connection::new(stream, false, view_distance);
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left.min(JOIN_TIMEOUT * 4), connection.join(name)).await {
            Ok(Ok(_)) => {}
            Ok(Err(outcome)) => {
                last_error = format!("{outcome:?}");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            Err(_) => {
                last_error = "login timed out".to_owned();
                continue;
            }
        }
        let play_ms = unix_ms();
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, first_world(&mut connection)).await {
            Ok(Ok((position_ms, chunk_ms))) => {
                return Ok(JoinTimes {
                    attempts,
                    connected_ms,
                    play_ms,
                    position_ms,
                    chunk_ms,
                });
            }
            Ok(Err(error)) => last_error = error,
            Err(_) => last_error = "no position or chunk before the deadline".to_owned(),
        }
    }
    Err(format!(
        "could not join after {attempts} attempts: {last_error}"
    ))
}

/// 进了 Play 以后等出生位置和第一个区块，期间照常回心跳、确认传送和区块批次。
///
/// After entering Play, wait for the spawn position and a first chunk while
/// answering keep-alives, teleports and chunk batches as usual.
async fn first_world(connection: &mut Connection) -> Result<(u128, u128), String> {
    let mut position = None;
    let mut chunk = None;
    loop {
        let payload = connection.read_packet().await?;
        match wire::classify(State::Play, &payload) {
            ServerPacket::KeepAlive(id) => {
                connection.write(&wire::keep_alive_frame(id)).await?;
            }
            ServerPacket::ChunkBatchFinished => {
                connection
                    .write(&wire::chunk_batch_received_frame())
                    .await?;
            }
            ServerPacket::PlayerPosition(teleport) => {
                position.get_or_insert_with(unix_ms);
                let at = teleport.resolve((0.0, 0.0, 0.0));
                connection
                    .write(&wire::accept_teleportation_frame(teleport.id, at))
                    .await?;
            }
            ServerPacket::LevelChunkWithLight { .. } => {
                chunk.get_or_insert_with(unix_ms);
            }
            ServerPacket::Disconnect(_) => {
                return Err(format!(
                    "kicked: {}",
                    wire::disconnect_key(State::Play, &payload)
                        .unwrap_or_else(|| "unknown reason".to_owned())
                ));
            }
            _ => {}
        }
        if let (Some(position), Some(chunk)) = (position, chunk) {
            return Ok((position, chunk));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn the_spiral_visits_distinct_cells_ring_by_ring() {
        assert_eq!(spiral_cell(0), (0, 0));
        let cells: Vec<(i32, i32)> = (1..=8).map(spiral_cell).collect();
        let ring: BTreeSet<(i32, i32)> = cells.iter().copied().collect();
        assert_eq!(ring.len(), 8);
        assert!(ring.iter().all(|(x, z)| x.abs().max(z.abs()) == 1));
        let all: BTreeSet<(i32, i32)> = (0..=200).map(spiral_cell).collect();
        assert_eq!(all.len(), 201);
        // 第 9–24 个在第二圈。 / Spots 9–24 are on the second ring.
        assert!((9..=24).all(|n| {
            let (x, z) = spiral_cell(n);
            x.abs().max(z.abs()) == 2
        }));
    }

    #[test]
    fn spots_group_bots_and_skip_spawn() {
        assert_eq!(spot_center(0, 4, 64), spot_center(3, 4, 64));
        assert_ne!(spot_center(3, 4, 64), spot_center(4, 4, 64));
        let (x, z) = spot_center(0, 4, 64);
        assert_eq!((x, z), (1024.0 + 8.5, 8.5));
    }
}
