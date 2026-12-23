//! `join-bench`：量进服和传送以后地形多久出现，客户端的限速和链路都照真实的来。
//!
//! 压测用的假玩家（`bot.rs`）每批都回「每刻 64 个」，原版客户端不是这样：它按收到一批花的
//! 时间算（`ChunkBatchSizeCalculator`，见 docs/chunks-movement.md 7.5）。这里照抄那个算法，
//! 再经过 [`crate::link`] 模拟的时延和带宽，得到的时刻才和玩家看到的可比。
//!
//! `join-bench`: how long terrain takes to appear after joining and after a teleport, with
//! the vanilla client's own pacing (`ChunkBatchSizeCalculator`) and a simulated link. The
//! load-test bots always ask for 64 chunks per tick, which no real client does.

use std::{
    collections::{HashMap, HashSet},
    error::Error,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_auth::Encryption;
use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::packets::{configuration, login, play};
use mc_bamboo_protocol::{
    codec::{Reader, write_varint},
    compression,
    frame::{MAX_FRAME_LEN, find_frame},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinSet,
};

use crate::{
    link::{self, LinkSpec},
    number_option, option,
    wire::{self, ServerPacket, State},
};

const CLIENT_TICK: Duration = Duration::from_millis(50);
const PHASE_LIMIT: Duration = Duration::from_secs(120);

/// 原版 `ChunkBatchSizeCalculator`。
///
/// Vanilla `ChunkBatchSizeCalculator`.
struct BatchCalculator {
    nanos_per_chunk: f64,
    weight: f64,
    started: Instant,
}

impl BatchCalculator {
    fn new() -> Self {
        Self {
            nanos_per_chunk: 2_000_000.0,
            weight: 1.0,
            started: Instant::now(),
        }
    }

    fn finished(&mut self, chunks: i32, elapsed: Duration) -> f32 {
        if chunks > 0 {
            let sample = (elapsed.as_nanos() as f64 / f64::from(chunks))
                .clamp(self.nanos_per_chunk / 3.0, self.nanos_per_chunk * 3.0);
            self.nanos_per_chunk =
                (self.nanos_per_chunk * self.weight + sample) / (self.weight + 1.0);
            self.weight = (self.weight + 1.0).min(49.0);
        }
        (7_000_000.0 / self.nanos_per_chunk) as f32
    }
}

/// 服务端的 `T(vd)`：离中心多近的区块会发来。
fn tracked(center: ChunkPos, view_distance: i32) -> HashSet<ChunkPos> {
    let radius = view_distance + 1;
    let axis = |delta: i32| i64::from((delta.abs() - 2).max(0));
    let mut out = HashSet::new();
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            if axis(dx).pow(2) + axis(dz).pow(2) < i64::from(view_distance).pow(2) {
                out.insert(ChunkPos::new(center.x + dx, center.z + dz));
            }
        }
    }
    out
}

/// 一次「地形出现」的过程：从某一刻起，各圈到齐用了多久。
struct Terrain {
    from: Instant,
    center: ChunkPos,
    wanted: HashSet<ChunkPos>,
    total: usize,
    times: HashMap<&'static str, f64>,
}

impl Terrain {
    fn new(from: Instant, center: ChunkPos, view_distance: i32, held: &HashSet<ChunkPos>) -> Self {
        let all = tracked(center, view_distance);
        let total = all.len();
        Self {
            from,
            center,
            wanted: all.difference(held).copied().collect(),
            total,
            times: HashMap::from([("position", ms(from.elapsed()))]),
        }
    }

    fn arrived(&mut self, pos: ChunkPos) {
        self.wanted.remove(&pos);
        let elapsed = ms(self.from.elapsed());
        self.times.entry("first").or_insert(elapsed);
        let ring = |radius: i32| {
            !self.wanted.iter().any(|pos| {
                (pos.x - self.center.x).abs() <= radius && (pos.z - self.center.z).abs() <= radius
            })
        };
        // 3×3 到齐玩家就能走（加载画面关掉）；5×5 到齐时脚下这 3×3 都能画出来。
        for (name, radius) in [("near3", 1), ("near5", 2), ("near9", 4)] {
            if !self.times.contains_key(name) && ring(radius) {
                self.times.insert(name, elapsed);
            }
        }
        if self.wanted.len() * 2 <= self.total {
            self.times.entry("half").or_insert(elapsed);
        }
        if self.wanted.is_empty() {
            self.times.entry("full").or_insert(elapsed);
        }
    }

    fn done(&self) -> bool {
        self.wanted.is_empty()
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

struct Client {
    read: link::Reader,
    write: link::Writer,
    buffer: Vec<u8>,
    consumed: usize,
    compression: Option<i32>,
    encryption: Option<Encryption>,
    bytes_in: u64,
}

impl Client {
    async fn send(&mut self, frames: &[u8]) -> Result<(), String> {
        let mut wire = wire::encode_outgoing(frames, self.compression)?;
        if let Some(encryption) = &mut self.encryption {
            encryption.encrypt(&mut wire);
        }
        self.write
            .write_all(&wire)
            .await
            .map_err(|error| format!("write: {error}"))
    }

    fn buffered_packet(&mut self) -> Result<Option<Vec<u8>>, String> {
        let rest = &self.buffer[self.consumed..];
        let Some(bounds) = find_frame(rest, MAX_FRAME_LEN).map_err(|error| error.to_string())?
        else {
            self.buffer.drain(..self.consumed);
            self.consumed = 0;
            return Ok(None);
        };
        let end = bounds.header_len + bounds.payload_len;
        let payload = &rest[bounds.header_len..end];
        let packet = match self.compression {
            Some(threshold) => {
                compression::decode(payload, threshold).map_err(|error| error.to_string())?
            }
            None => payload.to_vec(),
        };
        self.consumed += end;
        Ok(Some(packet))
    }

    /// 取消安全：读到的字节都留在缓冲区里。
    async fn fill(&mut self) -> Result<(), String> {
        let from = self.buffer.len();
        let read = self
            .read
            .read_buf(&mut self.buffer)
            .await
            .map_err(|error| format!("read: {error}"))?;
        if read == 0 {
            return Err("server closed the connection".to_owned());
        }
        self.bytes_in += read as u64;
        if let Some(encryption) = &mut self.encryption {
            encryption.decrypt(&mut self.buffer[from..]);
        }
        Ok(())
    }

    async fn packet(&mut self) -> Result<Vec<u8>, String> {
        loop {
            if let Some(packet) = self.buffered_packet()? {
                return Ok(packet);
            }
            self.fill().await?;
        }
    }

    /// 走完登录和配置，把各段的时刻记进 `times`（从开始连接算，毫秒）。
    async fn join(
        &mut self,
        name: &str,
        view_distance: u8,
        began: Instant,
        times: &mut serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        let mut mark = |key: &str| {
            times
                .entry(key)
                .or_insert_with(|| json!(ms(began.elapsed())));
        };
        self.send(&[wire::handshake_frame(), wire::hello_frame(name)].concat())
            .await?;
        let mut state = State::Login;
        loop {
            let packet = self.packet().await?;
            if matches!(state, State::Login)
                && wire::packet_id(&packet) == Some(login::clientbound::HELLO)
            {
                mark("encryption_request");
                self.answer_encryption(&packet).await?;
                continue;
            }
            match wire::classify(state, &packet) {
                ServerPacket::LoginCompression(threshold) => self.compression = Some(threshold),
                ServerPacket::LoginFinished => {
                    mark("login_finished");
                    state = State::Configuration;
                    self.send(
                        &[
                            wire::login_acknowledged_frame(),
                            wire::client_information_frame_with(view_distance),
                        ]
                        .concat(),
                    )
                    .await?;
                }
                ServerPacket::SelectKnownPacks => {
                    mark("known_packs");
                    self.send(&wire::select_known_packs_frame()).await?;
                }
                ServerPacket::FinishConfiguration => {
                    mark("configured");
                    self.send(&wire::finish_configuration_frame()).await?;
                    return Ok(());
                }
                ServerPacket::ConfigurationKeepAlive(id) => {
                    let mut body = Vec::new();
                    write_varint(&mut body, configuration::serverbound::KEEP_ALIVE);
                    body.extend_from_slice(&id.to_be_bytes());
                    self.send(&wire::frame(&body)).await?;
                }
                ServerPacket::LoginDisconnect(_) | ServerPacket::ConfigurationDisconnect => {
                    return Err(format!(
                        "refused: {}",
                        wire::disconnect_key(state, &packet).unwrap_or_default()
                    ));
                }
                _ => {}
            }
        }
    }

    async fn answer_encryption(&mut self, packet: &[u8]) -> Result<(), String> {
        let mut reader = Reader::new(packet);
        let mut parse = || {
            reader.varint()?;
            reader.string(20)?;
            let key = reader.byte_array(4096)?.to_vec();
            let challenge = reader.byte_array(4096)?.to_vec();
            Ok::<_, mc_bamboo_protocol::codec::DecodeError>((key, challenge))
        };
        let (key, challenge) = parse().map_err(|error| error.to_string())?;
        let secret = *uuid::Uuid::new_v4().as_bytes();
        let seal = |plain: &[u8]| {
            mc_bamboo_auth::encrypt_to_server(&key, plain).map_err(|error| error.to_string())
        };
        let mut body = Vec::new();
        write_varint(&mut body, login::serverbound::KEY);
        for sealed in [seal(&secret)?, seal(&challenge)?] {
            write_varint(&mut body, sealed.len() as i32);
            body.extend_from_slice(&sealed);
        }
        self.send(&wire::frame(&body)).await?;
        self.encryption = Some(Encryption::new(&secret));
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct Options {
    addr: String,
    view_distance: u8,
    server_view_distance: i32,
    link: LinkSpec,
    teleport: Option<(f64, f64)>,
    teleport_spacing: f64,
    teleport_y: f64,
    settle: Duration,
    prefix: String,
    together: Arc<Together>,
}

/// 全员铺满以后，大家在同一时刻做的一件事。
///
/// One thing everyone does at the same moment once all of them have their terrain.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// 全员同时断开；后面还有别的步骤时隔一段再一起进服。
    /// Everyone disconnects at once, and joins again after a pause if steps are left.
    Leave,
    /// 第一名玩家发一条命令（例如 `tp @a …`）。
    /// The first player runs one command, say `tp @a …`.
    Command(String),
    /// 每名玩家各发一条，`{i}` 换成他的序号。
    /// Every player runs it, with `{i}` replaced by their number.
    Each(String),
}

impl Step {
    fn parse(text: &str) -> Self {
        match text.strip_prefix("each:") {
            Some(command) => Self::Each(command.trim().to_owned()),
            None if text == "leave" => Self::Leave,
            None => Self::Command(text.to_owned()),
        }
    }
}

/// 按先后做 [`Step`]，每步隔 `every`。每次进服后都等全员铺满才接着做。
///
/// The [`Step`]s in order, `every` apart; after each join they wait for everyone's terrain.
#[derive(Debug, Default)]
struct Together {
    steps: Vec<Step>,
    every: Duration,
    players: usize,
    /// 每一步各一格，只用一次进服后的第一步那格：到齐的人数，和这一步的时刻。
    /// One slot per step, used by the first step after a join: who is ready, and its moment.
    ready: Vec<(AtomicUsize, OnceLock<Instant>)>,
    /// 每步发生的时刻（Unix 毫秒），拿去和服务端日志的时间戳对。
    /// When each step happened (Unix milliseconds), to match the server log's timestamps.
    happened: Mutex<Vec<Value>>,
}

impl Together {
    fn new(steps: Vec<Step>, every: Duration, players: usize) -> Self {
        Self {
            ready: steps.iter().map(|_| Default::default()).collect(),
            steps,
            every,
            players,
            happened: Mutex::default(),
        }
    }

    fn arrive(&self, step: usize) {
        let (ready, start) = &self.ready[step];
        if ready.fetch_add(1, Ordering::SeqCst) + 1 == self.players {
            let _ = start.set(Instant::now() + Duration::from_secs(1));
        }
    }

    fn started(&self, step: usize) -> Option<Instant> {
        self.ready[step].1.get().copied()
    }

    fn note(&self, step: usize) {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64() * 1e3);
        self.happened
            .lock()
            .expect("never poisoned")
            .push(json!({ "step": format!("{:?}", self.steps[step]), "unix_ms": at }));
    }
}

/// 一名玩家从头到尾：进服，一起做的事里有断开时断开再进，直到做完。报告取第一次进服的。
///
/// One player start to finish: joining, and joining again after each step that disconnects.
/// The report is that of the first join.
async fn player(options: Options, index: usize) -> Result<Value, String> {
    let steps = options.together.steps.len();
    let (report, mut step) = session(options.clone(), index, 0).await?;
    while step < steps {
        tokio::time::sleep(options.together.every).await;
        step = session(options.clone(), index, step).await?.1;
    }
    Ok(report)
}

/// 进服、等视距里的区块到齐，再按需传送一次，然后从第 `step` 件一起做的事做起。返回报告和
/// 下一次进服从第几件做起。
///
/// Join, wait for every chunk in view, teleport once if asked, then go on with the shared
/// steps from `step`. Returns the report and the step the next join continues from.
async fn session(
    options: Options,
    index: usize,
    mut step: usize,
) -> Result<(Value, usize), String> {
    let began = Instant::now();
    let mut times = serde_json::Map::new();
    let (read, write) = link::connect(&options.addr, options.link)
        .await
        .map_err(|error| format!("connect: {error}"))?;
    times.insert("connected".to_owned(), json!(ms(began.elapsed())));
    let mut client = Client {
        read,
        write,
        buffer: Vec::with_capacity(256 * 1024),
        consumed: 0,
        compression: None,
        encryption: None,
        bytes_in: 0,
    };
    client
        .join(
            &format!("{}{index:04}", options.prefix),
            options.view_distance,
            began,
            &mut times,
        )
        .await?;
    let configuration_bytes = client.bytes_in;

    let view_distance = i32::from(options.view_distance).min(options.server_view_distance);
    let mut calculator = BatchCalculator::new();
    let mut held: HashSet<ChunkPos> = HashSet::new();
    let mut at = (0.0, 0.0, 0.0);
    let mut terrain: Option<Terrain> = None;
    let mut loaded_sent = false;
    let mut tick = tokio::time::interval(CLIENT_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ping_id = -1_i64;
    let mut pings: HashMap<i64, Instant> = HashMap::new();
    let mut loading_pings = Vec::new();
    let mut idle_pings = Vec::new();
    let mut rates = Vec::new();
    let mut batches = 0_u32;
    let mut deadline = Instant::now() + PHASE_LIMIT;
    let mut teleport_at: Option<Instant> = None;
    let mut teleport_sent: Option<Instant> = None;
    let mut finished: Option<Instant> = None;
    let mut report = json!({ "bot": index });
    let together = Arc::clone(&options.together);
    let first_step = step;
    let mut waiting = false;
    let mut next_step: Option<Instant> = None;
    loop {
        let packet = tokio::select! {
            biased;
            () = async { tokio::time::sleep_until(next_step.expect("checked").into()).await },
                if next_step.is_some() =>
            {
                let Some(current) = together.steps.get(step) else {
                    break;
                };
                if index == 0 {
                    together.note(step);
                }
                step += 1;
                next_step = next_step.map(|at| at + together.every);
                match current {
                    Step::Leave => break,
                    Step::Command(command) if index == 0 => {
                        client.send(&wire::chat_command_frame(command)).await?;
                    }
                    Step::Command(_) => {}
                    Step::Each(command) => {
                        let command = command.replace("{i}", &index.to_string());
                        client.send(&wire::chat_command_frame(&command)).await?;
                    }
                }
                continue;
            }
            _ = tick.tick() => {
                let now = Instant::now();
                if waiting && next_step.is_none() {
                    next_step = together.started(first_step);
                }
                if now >= deadline && next_step.is_none() {
                    let missing = terrain.as_ref().map_or(0, |terrain| terrain.wanted.len());
                    return Err(format!("timed out with {missing} chunks missing"));
                }
                if finished.is_some_and(|at| now >= at) {
                    finished = None;
                    if first_step >= together.steps.len() {
                        break;
                    }
                    waiting = true;
                    deadline = now + PHASE_LIMIT;
                    together.arrive(first_step);
                }
                if teleport_at.is_some_and(|at| now >= at) {
                    teleport_at = None;
                    teleport_sent = Some(now);
                    deadline = now + PHASE_LIMIT;
                    let (x, z) = options.teleport.expect("only set with a target");
                    let x = x + options.teleport_spacing * index as f64;
                    let command = format!("tp @s {x:.1} {:.1} {z:.1}", options.teleport_y);
                    client.send(&wire::chat_command_frame(&command)).await?;
                }
                ping_id -= 1;
                pings.insert(ping_id, now);
                client
                    .send(&[wire::client_tick_end_frame(), wire::ping_request_frame(ping_id)].concat())
                    .await?;
                continue;
            }
            packet = client.packet() => packet?,
        };
        times
            .entry("play")
            .or_insert_with(|| json!(ms(began.elapsed())));
        match wire::classify(State::Play, &packet) {
            ServerPacket::KeepAlive(id) => client.send(&wire::keep_alive_frame(id)).await?,
            ServerPacket::PlayerPosition(position) => {
                at = position.resolve(at);
                client
                    .send(&wire::accept_teleportation_frame(position.id, at))
                    .await?;
                let center = ChunkPos::containing(at.0, at.2);
                let from = teleport_sent.take().or(terrain.is_none().then_some(began));
                if let Some(from) = from {
                    terrain = Some(Terrain::new(from, center, view_distance, &held));
                }
            }
            ServerPacket::LevelChunkWithLight { x, z } => {
                let pos = ChunkPos::new(x, z);
                held.insert(pos);
                if let Some(current) = &mut terrain
                    && !current.done()
                {
                    current.arrived(pos);
                    if !loaded_sent && current.times.contains_key("near3") {
                        loaded_sent = true;
                        client.send(&wire::player_loaded_frame()).await?;
                    }
                    if current.done() {
                        let phase = json!(current.times);
                        if report.get("join").is_none() {
                            times.insert("terrain".to_owned(), phase);
                            times.insert("bytes".to_owned(), json!(client.bytes_in));
                            times.insert(
                                "configuration_bytes".to_owned(),
                                json!(configuration_bytes),
                            );
                            times.insert("chunks".to_owned(), json!(current.total));
                            times.insert("batches".to_owned(), json!(batches));
                            times.insert("rates".to_owned(), json!(rates));
                            report["join"] = Value::Object(std::mem::take(&mut times));
                            if options.teleport.is_some() {
                                teleport_at = Some(Instant::now() + options.settle);
                            } else {
                                finished = Some(Instant::now() + options.settle);
                            }
                        } else {
                            report["teleport"] = phase;
                            finished = Some(Instant::now() + options.settle);
                        }
                    }
                }
            }
            ServerPacket::ForgetLevelChunk { x, z } => {
                held.remove(&ChunkPos::new(x, z));
            }
            ServerPacket::ChunkBatchFinished => {
                let mut reader = Reader::new(&packet);
                let _ = reader.varint();
                let chunks = reader.varint().unwrap_or(0);
                let desired = calculator.finished(chunks, calculator.started.elapsed());
                batches += 1;
                if rates.len() < 200 {
                    rates.push((chunks, (desired * 10.0).round() / 10.0));
                }
                let mut body = Vec::new();
                write_varint(&mut body, play::serverbound::CHUNK_BATCH_RECEIVED);
                body.extend_from_slice(&desired.to_be_bytes());
                client.send(&wire::frame(&body)).await?;
            }
            ServerPacket::PlayerCombatKill => client.send(&wire::perform_respawn_frame()).await?,
            ServerPacket::Disconnect(_) => {
                return Err(format!(
                    "kicked: {}",
                    wire::disconnect_key(State::Play, &packet).unwrap_or_default()
                ));
            }
            _ => match wire::packet_id(&packet) {
                Some(play::clientbound::CHUNK_BATCH_START) => calculator.started = Instant::now(),
                Some(play::clientbound::PONG_RESPONSE) => {
                    let mut reader = Reader::new(&packet);
                    let _ = reader.varint();
                    if let Some(sent) = reader.i64().ok().and_then(|id| pings.remove(&id)) {
                        let rtt = ms(sent.elapsed());
                        if terrain.as_ref().is_none_or(|terrain| !terrain.done()) {
                            loading_pings.push(rtt);
                        } else {
                            idle_pings.push(rtt);
                        }
                    }
                }
                _ => {}
            },
        }
    }
    report["loading_rtt"] = percentiles(loading_pings);
    report["idle_rtt"] = percentiles(idle_pings);
    Ok((report, step))
}

fn percentiles(mut samples: Vec<f64>) -> Value {
    if samples.is_empty() {
        return Value::Null;
    }
    samples.sort_by(f64::total_cmp);
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    json!({ "n": samples.len(), "p50": at(0.5), "p95": at(0.95), "max": at(1.0) })
}

/// 把每名玩家同一个数字收在一起取分位数。
fn summarize(reports: &[Value], pointer: &str) -> Value {
    percentiles(
        reports
            .iter()
            .filter_map(|report| report.pointer(pointer)?.as_f64())
            .collect(),
    )
}

#[tokio::main]
pub async fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let bots = number_option::<usize>(args, "--bots")?.unwrap_or(1).max(1);
    let ramp = number_option::<f64>(args, "--ramp")?.unwrap_or(0.0);
    let teleport = option(args, "--teleport")?
        .map(|value| {
            let (x, z) = value.split_once(',').ok_or("--teleport needs <x>,<z>")?;
            Ok::<_, Box<dyn Error>>((x.trim().parse::<f64>()?, z.trim().parse::<f64>()?))
        })
        .transpose()?;
    let steps: Vec<Step> = option(args, "--together")?
        .iter()
        .flat_map(|steps| steps.split(';'))
        .map(|step| Step::parse(step.trim()))
        .collect();
    let every = Duration::from_secs_f64(number_option(args, "--every")?.unwrap_or(4.0));
    let together = Arc::new(Together::new(steps, every, bots));
    let options = Options {
        together: Arc::clone(&together),
        addr: option(args, "--addr")?.unwrap_or_else(|| crate::DEFAULT_ADDR.to_owned()),
        view_distance: crate::client_view_distance(args)?,
        server_view_distance: number_option(args, "--server-view-distance")?.unwrap_or(32),
        link: LinkSpec {
            rtt: Duration::from_secs_f64(
                number_option::<f64>(args, "--rtt")?.unwrap_or(0.0).max(0.0) / 1e3,
            ),
            bytes_per_second: number_option::<f64>(args, "--mbps")?.unwrap_or(0.0) * 1e6 / 8.0,
        },
        teleport,
        teleport_spacing: number_option(args, "--teleport-spacing")?.unwrap_or(0.0),
        teleport_y: number_option(args, "--teleport-y")?.unwrap_or(150.0),
        settle: Duration::from_secs_f64(number_option(args, "--settle")?.unwrap_or(2.0)),
        prefix: option(args, "--name-prefix")?.unwrap_or_else(|| "Bot".to_owned()),
    };
    let mut tasks = JoinSet::new();
    for index in 0..bots {
        let options = options.clone();
        let delay = Duration::from_secs_f64(ramp * index as f64 / bots as f64);
        tasks.spawn(async move {
            tokio::time::sleep(delay).await;
            player(options, index).await
        });
    }
    let mut reports = Vec::new();
    let mut failures = Vec::new();
    while let Some(result) = tasks.join_next().await {
        match result? {
            Ok(report) => reports.push(report),
            Err(reason) => failures.push(reason),
        }
    }
    reports.sort_by_key(|report| report["bot"].as_u64());
    let mut summary = serde_json::Map::new();
    for key in [
        "/join/connected",
        "/join/encryption_request",
        "/join/login_finished",
        "/join/known_packs",
        "/join/configured",
        "/join/play",
        "/join/terrain/position",
        "/join/terrain/first",
        "/join/terrain/near3",
        "/join/terrain/near5",
        "/join/terrain/near9",
        "/join/terrain/half",
        "/join/terrain/full",
        "/join/bytes",
        "/join/configuration_bytes",
        "/join/chunks",
        "/join/batches",
        "/teleport/position",
        "/teleport/near3",
        "/teleport/near5",
        "/teleport/half",
        "/teleport/full",
        "/loading_rtt/p50",
        "/loading_rtt/p95",
        "/loading_rtt/max",
        "/idle_rtt/p50",
        "/idle_rtt/p95",
    ] {
        let value = summarize(&reports, key);
        if !value.is_null() {
            summary.insert(key[1..].to_owned(), value);
        }
    }
    let output = json!({
        "bots": bots,
        "failures": failures,
        "summary": summary,
        "together": *together.happened.lock().expect("never poisoned"),
        "players": reports,
    });
    match option(args, "--json")? {
        Some(path) => std::fs::write(path, serde_json::to_string_pretty(&output)?)?,
        None => println!("{}", serde_json::to_string(&output)?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calculator_matches_the_documented_sequence() {
        // docs/chunks-movement.md 7.5：很快的连接上前几次确认。
        let mut calculator = BatchCalculator::new();
        let got: Vec<f32> = (0..6)
            .map(|_| calculator.finished(9, Duration::from_nanos(1)))
            .collect();
        for (got, expected) in got.iter().zip([5.25, 6.75, 8.10, 9.35, 10.51, 11.62]) {
            assert!((got - expected).abs() < 0.01, "{got} vs {expected}");
        }
        let mut slow = BatchCalculator::new();
        assert_eq!(slow.finished(9, Duration::from_secs(10)), 1.75);
    }

    #[test]
    fn shared_steps_are_parsed_and_start_once_everyone_is_ready() {
        let steps: Vec<Step> = "tp @a 0 150 0; each:tp @s ~ ~ ~;leave"
            .split(';')
            .map(|step| Step::parse(step.trim()))
            .collect();
        assert_eq!(
            steps,
            [
                Step::Command("tp @a 0 150 0".to_owned()),
                Step::Each("tp @s ~ ~ ~".to_owned()),
                Step::Leave,
            ]
        );
        let together = Together::new(steps, Duration::from_secs(4), 2);
        together.arrive(0);
        assert!(together.started(0).is_none());
        together.arrive(0);
        assert!(together.started(0).is_some());
        assert!(together.started(1).is_none());
    }

    #[test]
    fn the_tracked_area_matches_the_server() {
        // docs/chunks-movement.md：`vd = 8` 时有 329 个区块。
        assert_eq!(tracked(ChunkPos::new(3, -4), 8).len(), 329);
    }
}
