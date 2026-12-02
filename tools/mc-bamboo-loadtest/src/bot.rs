//! 一名假玩家：握手 → 登录 → 配置 → Play，进服之后按 20 Hz 发移动包。
//!
//! 每名假玩家只有一条 tokio 任务，读、写、定时都在这一条任务里用 `select!` 串起来；
//! 200 名假玩家也只有一个 tokio 运行时，不会一名玩家一个线程。

use std::{
    collections::HashMap,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId};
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
    stats::{Second, SharedStats},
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
    /// 服务端视距，用来复现 `T(vd)`。
    pub view_distance: i32,
    /// 是否量这名玩家从入口到下界区块到达的时间。
    ///
    /// Time this bot's trip from portal entry to arrival of the destination chunk.
    pub portal_probe: bool,
    /// 等初始位置包再开始移动，适用于真实地形的异步落地。
    ///
    /// Wait for initial position before moving while spawn placement is asynchronous.
    pub wait_for_spawn: bool,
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
    let mut connection = Connection::new(stream, config.portal_probe);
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
}

impl Connection {
    fn new(stream: TcpStream, portal_probe: bool) -> Self {
        Self {
            stream,
            read_buffer: Vec::with_capacity(64 * 1024),
            compression: None,
            state: State::Login,
            login_done: false,
            arrival: None,
            position_received: false,
            portal: portal_probe.then(PortalProbe::default),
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
                    self.write(&wire::client_information_frame())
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
            if dim == DimId::Nether
                && let Some(probe) = &mut connection.portal
            {
                probe.respawn = Some(Instant::now());
            }
        }
        ServerPacket::PlayerPosition(position) => {
            connection.position_received = true;
            let at = (position.x, position.y, position.z);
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
        _ => {
            // pong_response 带客户端发起 ping 时的 id，用它量一次往返。
            let mut reader = Reader::new(payload);
            if reader.varint() == Ok(mc_bamboo_data::packets::play::clientbound::PONG_RESPONSE)
                && let Ok(time) = reader.i64()
                && let Some(sent) = pending.remove(&time)
            {
                stats.keep_alive_rtt(sent.elapsed().as_millis() as u64);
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
