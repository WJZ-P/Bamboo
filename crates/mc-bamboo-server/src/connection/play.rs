//! Play 状态：连接任务这一半。
//!
//! 游戏逻辑都在世界线程里。这里只做三件事：读帧转发给世界线程、把出站队列写进 socket、
//! 维持心跳。心跳留在这里，世界线程卡顿或者 socket 写不动时，超时判断都不会跟着停。

use std::{
    borrow::Cow,
    convert::Infallible,
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

use bytes::BytesMut;
use mc_bamboo_auth::{DecryptHalf, EncryptHalf, Encryption};
use mc_bamboo_data::packets::play::serverbound;
use mc_bamboo_game::{
    InFlight, Inbound, JoinRequest, PlayerId, PlayerInbox, PlayerSender, Segment,
};
use mc_bamboo_protocol::{
    compression,
    frame::{append_frame, check_wire_frames, find_packet_frame},
    packet::{
        ClientboundPacket,
        configuration::ResourcePackAction,
        play::{
            ChatVisibility, ClientInformation, Disconnect, KeepAlive, PlayRequest, PongResponse,
        },
    },
    text::Component,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};
use tokio_util::sync::CancellationToken;
use tracing::info;

use super::{
    Connection, ConnectionError, DISCONNECTED, finish,
    outbound::{self, MAX_QUEUED_BYTES, Outbound, OutboundQueue},
    pacing::ChunkPacer,
    read_frame,
};
use crate::{journal::Refusal, players::PlayerSession, server::Shared, timeline::RefuseReason};

/// 一条连接最多有多少条请求排在世界线程前面。正常玩家每 tick 只有几个包，
/// 到这个数说明客户端异常或者世界线程卡住了。不能靠停止读 socket 限速，那样就读不到心跳回应了。
const IN_FLIGHT_LIMIT: usize = 4096;
/// 一次写 socket 的时限。客户端不读数据时不能让连接永远挂着。
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// 关闭时等待写完和等待客户端断开的时限，不能让服务端的关闭流程被一个客户端拖住。
const SHUTDOWN_LINGER: Duration = Duration::from_secs(1);

/// 运行一名玩家的连接直到结束。
///
/// 返回时世界线程已经收到了 `Leave`，所以调用方之后才能销毁 `session`：
/// 同名玩家的下一次 `Join` 一定排在这个 `Leave` 后面。第二个返回值是没进到世界里的原因。
///
/// On return the world thread has the `Leave`, so the caller destroys `session` only then: the
/// same player's next `Join` always comes after it. The second value is why they never got into
/// the world.
pub(super) async fn serve(
    connection: Connection,
    session: &PlayerSession,
    client: ClientInformation,
    shared: &Shared,
    cancel: CancellationToken,
) -> (Result<(), ConnectionError>, Option<Refusal>) {
    let Connection {
        configuration_tags,
        rate,
        mut stream,
        mut read_buffer,
        max_frame_len,
        compression,
        encryption,
        // 进了 Play 就没有进服时限了，阶段这时用不到。
        phase: _,
        proving: _,
        peer_ip,
        visitor,
        report_limit: _,
        journal: _,
        round_trip,
    } = connection;
    let player = PlayerId(session.entity_id);
    // 这名玩家自己的入站队列：请求和离开走它，收端随 `Join` 交给世界线程。
    // This player's own inbound queue: requests and the leave go through it,
    // and the receiver travels to the world thread with `Join`.
    let (player_inbox, inbox) = shared.inbox.player_channel();
    let leave = LeaveGuard {
        inbox: &player_inbox,
        player,
    };

    let pacer = ChunkPacer::new(round_trip);
    let reader = RequestReader {
        pacer: &pacer,
        report_packs: shared
            .network_plugins
            .get()
            .is_some_and(|n| n.listens(mc_bamboo_plugin::abi::RESOURCE_PACK_STATUS)),
        configuration_tags,
        rate,
        player,
        shared,
        player_inbox: &player_inbox,
        join_inbox: Some(inbox),
        max_frame_len,
        compression,
        peer_ip,
        address: visitor.address().to_string(),
        uuid: session.uuid,
    };
    let (outcome, flushed, kicked) = exchange(
        &mut stream,
        &mut read_buffer,
        reader,
        session,
        client,
        encryption,
        cancel,
    )
    .await;

    // 官方 `ServerGamePacketListenerImpl.onDisconnect`，在玩家离开世界之前。
    // Vanilla `ServerGamePacketListenerImpl.onDisconnect`, before the player leaves the world.
    let reason = match &outcome {
        Ok(()) => DISCONNECTED.to_owned(),
        Err(error) => error.log_reason(),
    };
    info!("{} lost connection: {reason}", session.name);
    // 不用等下面的 linger，其他玩家可以马上看到这名玩家离开。
    drop(leave);
    let turned_away = match (session.was_inside(), &outcome, kicked) {
        (true, ..) | (_, Err(ConnectionError::ServerStopped), _) => None,
        (_, _, Some(reason)) => visitor.turned_away_with(&reason.into_tag()),
        (_, outcome, None) => {
            let detail = outcome.as_ref().err().and_then(|error| error.parting().1);
            visitor.turned_away(RefuseReason::Other, detail)
        }
    };
    if flushed {
        // 超时说明客户端不配合，这时直接放弃就好。
        let _ = timeout(SHUTDOWN_LINGER, finish(&mut stream)).await;
    }
    (outcome, turned_away)
}

/// 连接结束时告诉世界线程。放在析构里，所以连接无论怎么结束都能送达。
struct LeaveGuard<'a> {
    inbox: &'a PlayerSender,
    player: PlayerId,
}

impl Drop for LeaveGuard<'_> {
    fn drop(&mut self) {
        // 世界线程已经结束时发送会失败，这时也不需要通知了。
        let _ = self.inbox.send(Inbound::Leave {
            player: self.player,
        });
    }
}

/// 把一个包编码后放进出站队列。放不进去时 [`Outbound::overflowed`] 会结束连接。
fn enqueue<P: ClientboundPacket>(outbound: &Outbound, packet: &P) -> Result<(), ConnectionError> {
    let mut frame = Vec::new();
    append_frame(&mut frame, packet)?;
    outbound.push(frame);
    Ok(())
}

/// 收发到连接该结束为止。第二个返回值表示已经交出的帧都写完了，可以体面地关闭 socket；
/// 第三个是世界线程踢他时给他看的那句话。
async fn exchange(
    stream: &mut TcpStream,
    read_buffer: &mut BytesMut,
    mut reader: RequestReader<'_>,
    session: &PlayerSession,
    client: ClientInformation,
    encryption: Option<Encryption>,
    cancel: CancellationToken,
) -> (Result<(), ConnectionError>, bool, Option<Component>) {
    let (outbound, queue) = outbound::channel(MAX_QUEUED_BYTES);
    let (mut read_half, mut write_half) = stream.split();
    let compression = reader.compression;
    let pacer = reader.pacer;
    // 读和写在下面两个并发的任务里，各自拿走自己那个方向的 AES 流。
    let (encrypt, decrypt) = match encryption {
        Some(encryption) => {
            let (encrypt, decrypt) = encryption.split();
            (Some(encrypt), Some(decrypt))
        }
        None => (None, None),
    };

    let writer = write_queue(
        &mut write_half,
        queue,
        WRITE_TIMEOUT,
        compression,
        encrypt,
        pacer,
    );
    let rate = reader.rate.clone();
    let requests = async {
        reader.join(session, client, &outbound)?;
        reader
            .run(&mut read_half, read_buffer, &outbound, decrypt)
            .await
    };
    let entering = async {
        session.enter_world(outbound.joined().await);
        std::future::pending::<Infallible>().await
    };
    tokio::pin!(writer, requests, entering);

    let outcome = tokio::select! {
        read = &mut requests => read,
        never = &mut entering => match never {},
        // 世界线程关闭了队列：它踢了这名玩家，原因已经写出去了。
        written = &mut writer => {
            let flushed = written.is_ok();
            let outcome = outbound.kick_reason().map_or(written, Err);
            return (outcome, flushed, settle(session, &outbound));
        }
        () = crate::rate::Counter::exceeded(rate.as_ref()) => Err(ConnectionError::TooManyRequests),
        () = session.kicked() => Err(ConnectionError::DuplicateLogin),
        () = cancel.cancelled() => Err(ConnectionError::ServerStopped),
        () = outbound.overflowed() => Err(ConnectionError::OutboundOverflow),
    };

    let reason = outcome
        .as_ref()
        .err()
        .and_then(ConnectionError::disconnect_reason);
    let flushed = match reason {
        Some(reason) => {
            let farewell = enqueue(&outbound, &Disconnect { reason: &reason });
            outbound.finish();
            // 世界线程已经关闭过队列时，这个断开包排在关闭后面，不会写出去。
            let written = timeout(SHUTDOWN_LINGER, &mut writer).await;
            farewell.is_ok() && matches!(written, Ok(Ok(())))
        }
        // 客户端自己走了，或者连接已经坏了。
        None => outcome.is_ok(),
    };
    // 被踢的客户端收到原因就关连接，可能比写出端结束得早，原因仍是被踢。
    // A kicked client closes on receiving the reason, possibly before the writer ends; it was
    // still a kick.
    let outcome = outbound.kick_reason().map_or(outcome, Err);
    (outcome, flushed, settle(session, &outbound))
}

/// 刚进世界连接就断了的，也算进来过。返回踢他时给他看的那句话。
/// Someone cut off right after entering the world still was there. Returns what they were shown
/// if they were kicked.
fn settle(session: &PlayerSession, outbound: &Outbound) -> Option<Component> {
    if let Some(first) = outbound.has_joined() {
        session.enter_world(first);
    }
    outbound.kicked_with()
}

fn raw_frames(segment: &Segment) -> &[u8] {
    match segment {
        Segment::Shared(frames) => frames.raw(),
        Segment::Raw(frames) => frames,
    }
}

fn wire_frames(frames: &[u8], compression: Option<i32>) -> Result<Cow<'_, [u8]>, ConnectionError> {
    match compression {
        Some(threshold) => Ok(Cow::Owned(compression::encode_frames(frames, threshold)?)),
        None => {
            check_wire_frames(frames)?;
            Ok(Cow::Borrowed(frames))
        }
    }
}

// 只在失败后拆包。编码失败只替换出错的帧，整批一个字节都没写出去才处理全部系统消息。
// Split on failure only. Replace only unencodable frames unless the entire write failed at byte zero.
#[cold]
fn recover_messages(
    queue: &OutboundQueue,
    segments: &[Segment],
    compression: Option<i32>,
    write_failed: bool,
) -> Option<Vec<u8>> {
    let mut recovered = false;
    let mut out = Vec::new();
    for segment in segments {
        let mut frames = raw_frames(segment);
        while !frames.is_empty() {
            let header = find_packet_frame(frames).ok()??;
            let (frame, tail) = frames.split_at(header.header_len + header.payload_len);
            frames = tail;
            let payload = &frame[header.header_len..];
            let wire = wire_frames(frame, compression);
            if (write_failed || wire.is_err())
                && let Some(notice) = mc_bamboo_game::system_message_failure(payload)
            {
                recovered = true;
                if !queue.hidden_chat() {
                    out.extend_from_slice(&wire_frames(&notice, compression).ok()?);
                }
            } else {
                out.extend_from_slice(&wire.ok()?);
            }
        }
    }
    recovered.then_some(out)
}

fn encode_segment<'a>(
    segment: &'a Segment,
    queue: &OutboundQueue,
    compression: Option<i32>,
) -> Result<Cow<'a, [u8]>, ConnectionError> {
    let result = match (segment, compression) {
        (Segment::Shared(shared), Some(threshold)) => {
            shared.compressed(threshold).map_err(ConnectionError::from)
        }
        _ => wire_frames(raw_frames(segment), compression),
    };
    result.or_else(|error| {
        recover_messages(queue, std::slice::from_ref(segment), compression, false)
            .map(Cow::Owned)
            .ok_or(error)
    })
}

async fn write_frames<W: AsyncWrite + Unpin>(
    stream: &mut W,
    bytes: &[u8],
    queue: &OutboundQueue,
    segments: &[Segment],
    compression: Option<i32>,
) -> Result<(), ConnectionError> {
    let mut rest = bytes;
    if let Err(error) = stream.write_all_buf(&mut rest).await {
        if rest.len() != bytes.len() {
            return Err(error.into());
        }
        let Some(retry) = recover_messages(queue, segments, compression, true) else {
            return Err(error.into());
        };
        stream.write_all(&retry).await?;
    }
    Ok(())
}

/// 按顺序写出队列里的帧，直到队列结束。压缩启用时每个包在写之前压缩，加密启用时再加密。
///
/// 顺序和官方管线一致：压缩在长度前缀里面，加密在最外面，连长度前缀一起加密。
/// 压缩或加密开着时，一批里的各段按原顺序拼成一次写：加密是一条连接上的字节流，
/// 中间不能插入别的写；两者都关着时逐段写，少一次整批拼接。
async fn write_queue<W: AsyncWrite + Unpin>(
    stream: &mut W,
    mut queue: OutboundQueue,
    time_limit: Duration,
    compression: Option<i32>,
    mut encrypt: Option<EncryptHalf>,
    pacer: &ChunkPacer,
) -> Result<(), ConnectionError> {
    while let Some(batch) = queue.next().await {
        pacer.sending(Instant::now(), batch.segments());
        let uncompressed_len = batch.len_bytes();
        if compression.is_none() && encrypt.is_none() {
            // 各段本来就是完整的帧：逐段写，省掉一次整批拼接。一批仍共用一个写时限。
            let writing = async {
                for segment in batch.segments() {
                    let bytes = encode_segment(segment, &queue, None)?;
                    write_frames(stream, &bytes, &queue, std::slice::from_ref(segment), None)
                        .await?;
                }
                Ok::<(), ConnectionError>(())
            };
            timeout(time_limit, writing)
                .await
                .map_err(|_| ConnectionError::WriteTimeout)??;
        } else {
            if let Some(threshold) = compression {
                for segment in batch.segments() {
                    if let Segment::Shared(shared) = segment {
                        shared.compress_if_free(threshold);
                    }
                }
            }
            let mut payload = Vec::with_capacity(uncompressed_len);
            for segment in batch.segments() {
                payload.extend_from_slice(&encode_segment(segment, &queue, compression)?);
            }
            let writing = async {
                if let Some(encrypt) = &mut encrypt {
                    // 密文流已经前进，不能再插入明文重试。
                    // The cipher state has advanced, so a retry cannot be spliced in.
                    encrypt.encrypt(&mut payload);
                    stream.write_all(&payload).await?;
                    Ok(())
                } else {
                    write_frames(stream, &payload, &queue, batch.segments(), compression).await
                }
            };
            timeout(time_limit, writing)
                .await
                .map_err(|_| ConnectionError::WriteTimeout)??;
        }
        queue.mark_written(uncompressed_len);
    }
    Ok(())
}

/// 读帧、解码，并决定每个请求由谁处理。
struct RequestReader<'a> {
    pacer: &'a ChunkPacer,
    report_packs: bool,
    configuration_tags: Option<Arc<mc_bamboo_game::NetworkTags>>,
    rate: Option<Arc<crate::rate::Counter>>,
    player: PlayerId,
    shared: &'a Shared,
    /// 这名玩家自己的入站队列，请求走它；进服和延迟走主控队列。
    player_inbox: &'a PlayerSender,
    /// 这条队列的收端，进服时随 `Join` 交给世界线程。
    join_inbox: Option<PlayerInbox>,
    max_frame_len: usize,
    compression: Option<i32>,
    /// 对端 IP 文本，交给世界线程复查 IP 封禁。
    peer_ip: String,
    /// 日志里的地址。 / The address for the log.
    address: String,
    uuid: uuid::Uuid,
}

impl RequestReader<'_> {
    /// 把玩家交给世界线程，从这一刻起所有发给客户端的包都由世界线程写。
    fn join(
        &mut self,
        session: &PlayerSession,
        client: ClientInformation,
        outbound: &Outbound,
    ) -> Result<(), ConnectionError> {
        outbound.set_hidden_chat(client.chat_visibility == ChatVisibility::Hidden);
        let inbox = self.join_inbox.take().expect("每条连接只进服一次");
        self.shared
            .set_player_listing(self.uuid, client.allows_listing);
        let op = self
            .shared
            .admin
            .read()
            .expect("管理名单的锁不应该中毒")
            .ops
            .get(&session.uuid)
            .map(|entry| entry.entry);
        let request = JoinRequest {
            configuration_tags: self.configuration_tags.take(),
            id: self.player,
            uuid: session.uuid,
            name: session.name.clone(),
            properties: session.properties.clone(),
            client,
            // 官方 `PlayerList.getPermissions` 只按 UUID 查 OP 表，没列出来的都是 0。
            // `is_op` 供刷屏豁免使用，等级 0 的 OP 也算 OP。
            //
            // Official `PlayerList.getPermissions` looks the UUID up in the op list.
            // Anyone missing from it is level 0. `is_op` is the spam exemption, so a level-0 op still counts.
            permission_level: op.map_or(0, |entry| entry.level),
            is_op: op.is_some(),
            transferred: session.transferred,
            peer_ip: self.peer_ip.clone(),
            address: self.address.clone(),
            origin: session.origin.clone(),
            online_at_login: session.online_at_login,
            admitted: session.admitted,
            // 三份存档在这条连接的任务上读和解析，世界线程只管用。
            // The three save files are read and parsed on this connection's task; the world
            // thread just uses them.
            saves: self
                .shared
                .config
                .world_dir
                .as_ref()
                .map(|root| self.shared.inbox.load_player(root, session.uuid.as_bytes()))
                .unwrap_or_default(),
            sink: Box::new(outbound.clone()),
            inbox,
        };
        self.send_to_world(Inbound::Join(Box::new(request)))
    }

    /// 走主控队列：进服和延迟。
    /// Through the master queue: join and latency.
    fn send_to_world(&self, message: Inbound) -> Result<(), ConnectionError> {
        self.shared
            .inbox
            .send(message)
            .map_err(|_| ConnectionError::ServerStopped)
    }

    /// 走这名玩家自己的队列：请求。
    /// Through this player's own queue: requests.
    fn send_request(&self, message: Inbound) -> Result<(), ConnectionError> {
        self.player_inbox
            .send(message)
            .map_err(|_| ConnectionError::ServerStopped)
    }

    /// 读到连接结束。客户端正常关闭连接时返回 `Ok`。
    async fn run<R: AsyncRead + Unpin>(
        &self,
        stream: &mut R,
        buffer: &mut BytesMut,
        outbound: &Outbound,
        mut decrypt: Option<DecryptHalf>,
    ) -> Result<(), ConnectionError> {
        let period = self.shared.config.keep_alive_interval;
        let mut ticks = interval_at(Instant::now() + period, period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut keep_alive = KeepAliveState::default();
        let in_flight = Arc::new(AtomicUsize::new(0));

        loop {
            tokio::select! {
                _ = ticks.tick() => {
                    // 放进队列就算发出，计时从这一刻开始，不等 socket 写完。
                    let id = keep_alive
                        .challenge(Instant::now())
                        .ok_or(ConnectionError::KeepAliveTimeout)?;
                    enqueue(outbound, &KeepAlive { id })?;
                }
                frame = read_frame(
                    stream,
                    buffer,
                    self.max_frame_len,
                    self.compression,
                    decrypt.as_mut(),
                ) => {
                    let Some(payload) = frame? else {
                        return Ok(());
                    };
                    self.receive(&payload, &mut keep_alive, &in_flight, outbound)?;
                }
            }
        }
    }

    /// 解码一帧并处理。同步的一段：解码物品、组件要读这个世界的启动表和标签（数据包
    /// 加的条目也是合法编号），所以这一段绑着世界现在这一代；守卫不留过 `.await`。
    ///
    /// Decode one frame and handle it. One synchronous piece: decoding items and components
    /// reads this world's startup registries and tags (entries added by data packs are valid
    /// ids too), so the world's current generation is bound for it; the guard is never held
    /// across an `.await`.
    fn receive(
        &self,
        payload: &[u8],
        keep_alive: &mut KeepAliveState,
        in_flight: &Arc<AtomicUsize>,
        outbound: &Outbound,
    ) -> Result<(), ConnectionError> {
        let _bound = self.shared.inbox.bind_world_data();
        let request = PlayRequest::decode_with_channels(payload, |ns, path| {
            self.shared
                .network_plugins
                .get()
                .is_some_and(|n| n.hooks.tracks_channel(ns, path))
        })?;
        if let Some(rate) = &self.rate {
            rate.received();
        }
        self.handle(request, keep_alive, in_flight, outbound)
    }

    fn handle(
        &self,
        request: PlayRequest,
        keep_alive: &mut KeepAliveState,
        in_flight: &Arc<AtomicUsize>,
        outbound: &Outbound,
    ) -> Result<(), ConnectionError> {
        match request {
            PlayRequest::KeepAlive(id) => {
                // 官方 `handleKeepAlive`：只有正在等的那个 id 才更新延迟。
                // 对不上，或者当前没在等，都用 `disconnect.timeout` 断开。
                // 单人房主是例外，Bamboo 没有单人模式。
                //
                // Official `handleKeepAlive` updates latency only for the pending id.
                // A mismatch, or a response while none is pending, disconnects with
                // `disconnect.timeout`. The singleplayer-owner exception does not apply.
                let millis = keep_alive
                    .answer(id, Instant::now())
                    .ok_or(ConnectionError::KeepAliveTimeout)?;
                self.send_to_world(Inbound::Latency {
                    player: self.player,
                    millis,
                })
            }
            PlayRequest::PingRequest(time) => enqueue(outbound, &PongResponse { time }),
            // 官方 `ServerCommonPacketListenerImpl.handleResourcePackResponse`：拒绝了必需的服务器
            // 资源包就断开；其余回应（包括下载失败）什么都不做。
            // Vanilla `ServerCommonPacketListenerImpl.handleResourcePackResponse`: declining a
            // required server pack disconnects; every other answer (download failures
            // included) does nothing.
            PlayRequest::ResourcePack { id, action } => {
                if self.report_packs {
                    let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                        .ok_or(ConnectionError::TooManyRequests)?;
                    self.send_request(Inbound::Request {
                        player: self.player,
                        request: PlayRequest::ResourcePack { id, action },
                        in_flight,
                    })?;
                }
                if action == ResourcePackAction::Declined
                    && self
                        .shared
                        .config
                        .resource_pack
                        .as_ref()
                        .is_some_and(|pack| pack.required)
                {
                    return Err(ConnectionError::ResourcePackDeclined);
                }
                Ok(())
            }
            PlayRequest::ClientInformation(information) => {
                outbound.set_hidden_chat(information.chat_visibility == ChatVisibility::Hidden);
                self.shared
                    .set_player_listing(self.uuid, information.allows_listing);
                let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                    .ok_or(ConnectionError::TooManyRequests)?;
                self.send_request(Inbound::Request {
                    player: self.player,
                    request: PlayRequest::ClientInformation(information),
                    in_flight,
                })
            }
            // 这两种要进世界线程：一个结束客户端 tick，一个表示区块已经显示出来。
            // 其余没解码的包仍然留在连接上，不占世界线程的配额。
            //
            // These two belong on the world thread: one ends the client tick, the other says the
            // chunks are on screen. Other undecoded packets stay here and do not take a world slot.
            PlayRequest::Other(id)
                if id == serverbound::CLIENT_TICK_END || id == serverbound::PLAYER_LOADED =>
            {
                let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                    .ok_or(ConnectionError::TooManyRequests)?;
                self.send_request(Inbound::Request {
                    player: self.player,
                    request: PlayRequest::Other(id),
                    in_flight,
                })
            }
            PlayRequest::CustomClickAction(action) => {
                let network = self.shared.network_plugins.get();
                if !network
                    .is_some_and(|net| net.hooks.listens(mc_bamboo_plugin::abi::CUSTOM_CLICK))
                {
                    super::custom_click_action(action);
                    return Ok(());
                }
                let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                    .ok_or(ConnectionError::TooManyRequests)?;
                self.send_request(Inbound::Request {
                    player: self.player,
                    request: PlayRequest::CustomClickAction(action),
                    in_flight,
                })
            }
            PlayRequest::ChunkBatchReceived {
                desired_chunks_per_tick,
            } => {
                let desired_chunks_per_tick = self
                    .pacer
                    .acknowledged(Instant::now(), desired_chunks_per_tick);
                let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                    .ok_or(ConnectionError::TooManyRequests)?;
                self.send_request(Inbound::Request {
                    player: self.player,
                    request: PlayRequest::ChunkBatchReceived {
                        desired_chunks_per_tick,
                    },
                    in_flight,
                })
            }
            PlayRequest::Other(serverbound::COOKIE_RESPONSE) => {
                Err(ConnectionError::UnexpectedQuery)
            }
            PlayRequest::Other(serverbound::CONFIGURATION_ACKNOWLEDGED) => {
                Err(ConnectionError::UnexpectedConfigurationAck)
            }
            PlayRequest::Other(_) => Ok(()),
            request => {
                let in_flight = InFlight::acquire(in_flight, IN_FLIGHT_LIMIT)
                    .ok_or(ConnectionError::TooManyRequests)?;
                self.send_request(Inbound::Request {
                    player: self.player,
                    request,
                    in_flight,
                })
            }
        }
    }
}

/// 心跳的状态。配置阶段等资源包时也用它。
///
/// The keep-alive state, also used in configuration while a resource pack loads.
#[derive(Debug, Default)]
pub(super) struct KeepAliveState {
    /// 等着回应的心跳和它进队列的时刻。
    pending: Option<(i64, Instant)>,
    last_id: i64,
    /// 毫秒。
    latency: i32,
}

impl KeepAliveState {
    /// 到了发下一个心跳的时候。上一个还没回应时返回 `None`。
    pub(super) fn challenge(&mut self, now: Instant) -> Option<i64> {
        if self.pending.is_some() {
            return None;
        }
        self.last_id += 1;
        self.pending = Some((self.last_id, now));
        Some(self.last_id)
    }

    /// 收到回应，返回新的平均延迟。内容不对或者没在等回应时返回 `None`。
    pub(super) fn answer(&mut self, id: i64, now: Instant) -> Option<i32> {
        let (expected, sent_at) = self.pending?;
        if id != expected {
            return None;
        }
        self.pending = None;
        let round_trip = now.saturating_duration_since(sent_at).as_millis() as i64;
        self.latency = ((i64::from(self.latency) * 3 + round_trip) / 4) as i32;
        Some(self.latency)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mc_bamboo_auth::SHARED_SECRET_LEN;
    use mc_bamboo_game::{Outgoing, SharedFrames};
    use mc_bamboo_protocol::frame::{MAX_FRAME_LEN, find_frame};
    use mc_bamboo_protocol::text::Component;
    use tokio::io::{AsyncReadExt, duplex};

    use super::*;

    #[test]
    fn keep_alive_ids_increase_and_wait_for_the_answer() {
        let mut state = KeepAliveState::default();
        let now = Instant::now();

        assert_eq!(state.challenge(now), Some(1));
        assert_eq!(state.challenge(now), None);

        assert!(state.answer(1, now).is_some());
        assert_eq!(state.challenge(now), Some(2));
    }

    #[test]
    fn wrong_or_unsolicited_answers_are_refused() {
        let mut state = KeepAliveState::default();
        let now = Instant::now();

        assert_eq!(state.answer(1, now), None);
        state.challenge(now);
        assert_eq!(state.answer(9, now), None);
        assert!(state.answer(1, now).is_some());
        assert_eq!(state.answer(1, now), None);
    }

    #[test]
    fn latency_is_a_rolling_average_in_integer_math() {
        let mut state = KeepAliveState::default();
        let start = Instant::now();

        let mut answer_after = |millis: u64| {
            state.challenge(start);
            state.answer(state.last_id, start + Duration::from_millis(millis))
        };

        assert_eq!(answer_after(100), Some(25));
        assert_eq!(answer_after(100), Some(43));
        assert_eq!(answer_after(0), Some(32));
    }

    #[tokio::test]
    async fn failed_system_writes_check_visibility_and_never_splice_a_partial_frame() {
        use mc_bamboo_protocol::{packet::play::SystemChat, text::Color};
        use std::{
            io,
            pin::Pin,
            task::{Context, Poll},
        };
        struct FailOnce {
            initial: usize,
            failed: bool,
            bytes: Vec<u8>,
        }
        impl AsyncWrite for FailOnce {
            fn poll_write(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
                bytes: &[u8],
            ) -> Poll<io::Result<usize>> {
                if self.failed {
                    self.bytes.extend_from_slice(bytes);
                    return Poll::Ready(Ok(bytes.len()));
                }
                if self.initial != 0 {
                    let len = self.initial.min(bytes.len());
                    self.bytes.extend_from_slice(&bytes[..len]);
                    self.initial = 0;
                    return Poll::Ready(Ok(len));
                }
                self.failed = true;
                Poll::Ready(Err(io::Error::other("test")))
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
            fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
        }
        let mut frames = Vec::new();
        append_frame(
            &mut frames,
            &SystemChat {
                content: &Component::text("hello"),
                overlay: true,
            },
        )
        .unwrap();
        let mut expected = Vec::new();
        append_frame(
            &mut expected,
            &SystemChat {
                content: &Component::translate(
                    "multiplayer.message_not_delivered",
                    [Component::text("hello").color(Color::Yellow).into()],
                )
                .color(Color::Red),
                overlay: false,
            },
        )
        .unwrap();
        for (initial, hidden, compression) in [
            (0, false, None),
            (0, true, None),
            (1, false, None),
            (0, false, Some(0)),
        ] {
            let (outbound, queue) = outbound::channel(1024);
            outbound.push(frames.clone());
            outbound.set_hidden_chat(hidden);
            outbound.finish();
            let mut stream = FailOnce {
                initial,
                failed: false,
                bytes: Vec::new(),
            };
            let result = write_queue(
                &mut stream,
                queue,
                Duration::from_secs(1),
                compression,
                None,
                &ChunkPacer::new(None),
            )
            .await;
            if initial != 0 {
                assert!(result.is_err());
                assert_eq!(stream.bytes, frames[..1]);
            } else {
                result.unwrap();
                if hidden {
                    assert!(stream.bytes.is_empty());
                } else {
                    assert_eq!(
                        stream.bytes,
                        wire_frames(&expected, compression).unwrap().as_ref()
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn failed_system_frame_keeps_its_neighbours_before_encryption() {
        use mc_bamboo_protocol::packet::play::SystemChat;
        let content = Component::trusted(mc_bamboo_nbt::Tag::List(vec![
            mc_bamboo_nbt::Tag::String(
                "a".repeat(65535)
            );
            33
        ]));
        let mut batch = Vec::new();
        append_frame(&mut batch, &KeepAlive { id: 1 }).unwrap();
        let mut expected = batch.clone();
        append_frame(
            &mut batch,
            &SystemChat {
                content: &content,
                overlay: false,
            },
        )
        .unwrap();
        let header = find_packet_frame(&batch[expected.len()..])
            .unwrap()
            .unwrap();
        expected.extend(
            mc_bamboo_game::system_message_failure(&batch[expected.len() + header.header_len..])
                .unwrap(),
        );
        append_frame(&mut batch, &KeepAlive { id: 2 }).unwrap();
        append_frame(&mut expected, &KeepAlive { id: 2 }).unwrap();
        let (outbound, queue) = outbound::channel(MAX_QUEUED_BYTES);
        outbound.push(batch);
        outbound.finish();
        let (encrypt, mut decrypt) = Encryption::new(&[7; SHARED_SECRET_LEN]).split();
        let mut result = Vec::new();
        write_queue(
            &mut result,
            queue,
            Duration::from_secs(1),
            None,
            Some(encrypt),
            &ChunkPacer::new(None),
        )
        .await
        .unwrap();
        decrypt.decrypt(&mut result);
        assert_eq!(result, expected);
    }

    #[tokio::test]
    async fn writer_stops_when_the_client_does_not_read() {
        let (outbound, queue) = outbound::channel(1024);
        let (mut near, _far) = duplex(4);

        outbound.push(vec![0; 16]);
        let result = write_queue(
            &mut near,
            queue,
            Duration::from_millis(20),
            None,
            None,
            &ChunkPacer::new(None),
        )
        .await;

        assert!(matches!(result, Err(ConnectionError::WriteTimeout)));
    }

    #[tokio::test]
    async fn writer_writes_in_order_and_ends_at_close() {
        let (outbound, queue) = outbound::channel(1024);
        let (mut near, mut far) = duplex(64);

        outbound.push(vec![1, 2]);
        outbound.push(vec![3]);
        outbound.finish();
        outbound.push(vec![4]);
        write_queue(
            &mut near,
            queue,
            Duration::from_secs(1),
            None,
            None,
            &ChunkPacer::new(None),
        )
        .await
        .unwrap();
        drop(near);

        let mut written = Vec::new();
        far.read_to_end(&mut written).await.unwrap();
        assert_eq!(written, [1, 2, 3]);
    }

    /// 加密是最外的一层：长度前缀也在里面，而且一条连接上的字节是一条流，
    /// 所以要连着两批帧一起解密才能还原。
    #[tokio::test]
    async fn writer_encrypts_the_whole_stream_including_the_length() {
        let secret = [7; SHARED_SECRET_LEN];
        let (outbound, queue) = outbound::channel(1024);
        let (mut near, mut far) = duplex(1024);
        let mut batch = Vec::new();
        append_frame(&mut batch, &KeepAlive { id: 7 }).unwrap();
        outbound.push(batch.clone());
        outbound.push(batch.clone());
        outbound.finish();

        let (encrypt, mut decrypt) = Encryption::new(&secret).split();
        write_queue(
            &mut near,
            queue,
            Duration::from_secs(1),
            None,
            Some(encrypt),
            &ChunkPacer::new(None),
        )
        .await
        .unwrap();
        drop(near);

        let mut written = Vec::new();
        far.read_to_end(&mut written).await.unwrap();
        assert_ne!(written[..batch.len()], batch[..]);
        decrypt.decrypt(&mut written);
        assert_eq!(written, [batch.clone(), batch].concat());
    }

    #[tokio::test]
    async fn writer_compresses_every_packet_when_compression_is_on() {
        let (outbound, queue) = outbound::channel(1024);
        let (mut near, mut far) = duplex(1024);
        let mut batch = Vec::new();
        append_frame(&mut batch, &KeepAlive { id: 7 }).unwrap();
        outbound.push(batch.clone());
        outbound.finish();

        write_queue(
            &mut near,
            queue,
            Duration::from_secs(1),
            Some(0),
            None,
            &ChunkPacer::new(None),
        )
        .await
        .unwrap();
        drop(near);

        let mut written = Vec::new();
        far.read_to_end(&mut written).await.unwrap();
        let frame = find_frame(&written, MAX_FRAME_LEN).unwrap().unwrap();
        let decoded = compression::decode(
            &written[frame.header_len..frame.header_len + frame.payload_len],
            0,
        )
        .unwrap();
        let original = find_frame(&batch, MAX_FRAME_LEN).unwrap().unwrap();
        let payload = &batch[original.header_len..original.header_len + original.payload_len];
        assert_eq!(decoded, payload);
    }

    /// 一批里交替放普通帧和共享帧：共享帧自己也带几个包，压缩要按包进行。
    fn mixed_batch() -> (Outgoing, Vec<u8>) {
        let mut raw = Vec::new();
        let mut append = |byte: u8, len: usize| {
            let mut frames = Vec::new();
            append_frame(&mut frames, &Filler(byte, len)).unwrap();
            raw.extend_from_slice(&frames);
            frames
        };
        let first = append(1, 300);
        let shared = append(2, 700);
        let second = append(3, 10);
        let shared_two = [append(4, 400), append(6, 9)].concat();
        let third = append(5, 20);

        let mut outgoing = Outgoing::default();
        outgoing.push_raw(&first);
        outgoing.push_shared(Arc::new(SharedFrames::new(shared)));
        outgoing.push_raw(&second);
        outgoing.push_shared(Arc::new(SharedFrames::new(shared_two)));
        outgoing.push_raw(&third);
        (outgoing, raw)
    }

    /// 超过 21 位的包：开了压缩照常发（官方 `CompressionEncoder` 收到 8 MiB），
    /// 没开压缩时发不出去，连接出错结束（官方 `Varint21LengthFieldPrepender` 抛异常）。
    ///
    /// A packet past 21 bits goes out when compression is on (official
    /// `CompressionEncoder` takes up to 8 MiB); without compression it cannot be
    /// sent and the connection ends with an error (official
    /// `Varint21LengthFieldPrepender` throws).
    #[tokio::test]
    async fn a_packet_past_the_wire_limit_needs_compression() {
        let mut big = Vec::new();
        append_frame(&mut big, &Filler(7, 3 << 20)).unwrap();
        for shared in [false, true] {
            for (threshold, encrypted) in [(Some(256), false), (None, false), (None, true)] {
                let (outbound, queue) = outbound::channel(MAX_QUEUED_BYTES);
                let (mut near, mut far) = duplex(64 * 1024);
                let mut outgoing = Outgoing::default();
                if shared {
                    outgoing.push_shared(Arc::new(SharedFrames::new(big.clone())));
                } else {
                    outgoing.push_raw(&big);
                }
                outbound.push_outgoing(outgoing);
                outbound.finish();
                let secret = [7; SHARED_SECRET_LEN];
                let encrypt = encrypted.then(|| Encryption::new(&secret).split().0);
                let reading = tokio::spawn(async move {
                    let mut written = Vec::new();
                    far.read_to_end(&mut written).await.unwrap();
                    written
                });
                let result = write_queue(
                    &mut near,
                    queue,
                    Duration::from_secs(30),
                    threshold,
                    encrypt,
                    &ChunkPacer::new(None),
                )
                .await;
                drop(near);
                let written = reading.await.unwrap();

                match threshold {
                    Some(threshold) => {
                        result.unwrap();
                        let frame = find_frame(&written, MAX_FRAME_LEN).unwrap().unwrap();
                        let body = &written[frame.header_len..];
                        assert_eq!(body.len(), frame.payload_len);
                        let packet = compression::decode(body, threshold).unwrap();
                        assert_eq!(packet.len(), (3 << 20) + 1);
                    }
                    None => {
                        assert!(
                            matches!(result, Err(ConnectionError::Frame(_))),
                            "shared {shared}, encrypted {encrypted}: {result:?}"
                        );
                        assert!(written.is_empty());
                    }
                }
            }
        }
    }

    /// 内容是 `len` 个 `byte` 的测试包。
    struct Filler(u8, usize);

    impl ClientboundPacket for Filler {
        const ID: i32 = 0x2a;

        fn write_body(&self, out: &mut Vec<u8>) {
            out.resize(out.len() + self.1, self.0);
        }
    }

    /// 旧办法：整批未压缩帧一次压缩、一次加密。
    fn old_pipeline(
        raw: &[u8],
        threshold: Option<i32>,
        encrypt: Option<&[u8; SHARED_SECRET_LEN]>,
    ) -> Vec<u8> {
        let compressed = threshold.map(|value| compression::encode_frames(raw, value).unwrap());
        let mut payload = compressed.unwrap_or_else(|| raw.to_vec());
        if let Some(secret) = encrypt {
            Encryption::new(secret).encrypt(&mut payload);
        }
        payload
    }

    #[tokio::test]
    async fn mixed_segments_match_the_old_flat_pipeline() {
        let secret = [9; SHARED_SECRET_LEN];
        for (compression_threshold, encrypted) in [
            (None, false),
            (Some(0), false),
            (Some(256), false),
            (None, true),
            (Some(0), true),
            (Some(256), true),
        ] {
            let (outgoing, raw) = mixed_batch();
            assert_eq!(outgoing.to_raw_bytes(), raw);
            let (outbound, queue) = outbound::channel(1024 * 1024);
            assert!(outbound.push_outgoing(outgoing));
            outbound.finish();
            let (mut near, mut far) = duplex(64 * 1024);
            let encrypt = encrypted.then(|| Encryption::new(&secret).split().0);

            write_queue(
                &mut near,
                queue,
                Duration::from_secs(1),
                compression_threshold,
                encrypt,
                &ChunkPacer::new(None),
            )
            .await
            .unwrap();
            drop(near);

            let mut written = Vec::new();
            far.read_to_end(&mut written).await.unwrap();
            let expected = old_pipeline(&raw, compression_threshold, encrypted.then_some(&secret));
            assert_eq!(
                written, expected,
                "压缩 {compression_threshold:?}，加密 {encrypted}"
            );
        }
    }

    #[tokio::test]
    async fn a_shared_segment_is_compressed_only_once_across_batches() {
        let (outbound, queue) = outbound::channel(1024 * 1024);
        let shared = Arc::new(SharedFrames::new({
            let mut frames = Vec::new();
            append_frame(&mut frames, &Filler(7, 300)).unwrap();
            frames
        }));
        for _ in 0..3 {
            let mut outgoing = Outgoing::default();
            outgoing.push_shared(Arc::clone(&shared));
            assert!(outbound.push_outgoing(outgoing));
        }
        outbound.finish();
        let (mut near, mut far) = duplex(64 * 1024);
        write_queue(
            &mut near,
            queue,
            Duration::from_secs(1),
            Some(0),
            None,
            &ChunkPacer::new(None),
        )
        .await
        .unwrap();
        drop(near);

        let mut written = Vec::new();
        far.read_to_end(&mut written).await.unwrap();
        let once = old_pipeline(shared.raw(), Some(0), None);
        assert_eq!(written, [once.clone(), once.clone(), once].concat());
        // 三批借出的都是缓存里的同一份压缩字节。
        assert!(std::ptr::eq(
            shared.compressed(0).unwrap().as_ptr(),
            shared.compressed(0).unwrap().as_ptr()
        ));
    }
}
