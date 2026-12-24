//! 单个客户端连接，从握手到关闭的全过程。
//!
//! 连接会依次经过 Handshake、Status 或 Login、Configuration、Play 这些状态。
//! 每个状态放在一个子模块里，这里只负责分发和帧的收发。

mod configuration;
mod forwarding;
mod listing;
mod login;
mod outbound;
mod pacing;
mod play;
mod report;
mod status;

fn custom_click_action(action: mc_bamboo_protocol::packet::dialog::CustomClickAction) {
    debug!(id = %action.id, payload = %action.payload.as_ref().map_or_else(|| "null".to_owned(), |tag| tag.to_snbt()), "Received custom click action");
}

/// 拒绝登录的翻译文本写成 JSON 组件。 / A translated refusal as a JSON component.
fn refusal_json(text: &mc_bamboo_game::admin::RefusalText) -> serde_json::Value {
    use mc_bamboo_game::admin::RefusalArg;
    let args: Vec<serde_json::Value> = text
        .args
        .iter()
        .map(|arg| match arg {
            RefusalArg::Text(value) => json!({ "text": value }),
            RefusalArg::Translate(key) => json!({ "translate": key }),
        })
        .collect();
    let mut reason = json!({ "translate": text.key });
    // 官方没有参数时不写 `with`。 / Vanilla leaves `with` out when there are no arguments.
    if !args.is_empty() {
        reason["with"] = args.into();
    }
    if let Some((key, expires)) = &text.expiration {
        reason["extra"] = json!([{ "translate": key, "with": [expires] }]);
    }
    reason
}

use std::{
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::{Buf, Bytes, BytesMut};
use mc_bamboo_auth::{CryptError, DecryptHalf, Encryption, SharedSecret};
use mc_bamboo_protocol::{
    GAME_VERSION, PROTOCOL_VERSION,
    codec::DecodeError,
    compression::{self, CompressionError},
    frame::{FrameError, MAX_FRAME_LEN, append_frame, find_frame},
    packet::{
        handshake::{Handshake, Intent, MAX_LEGACY_SERVER_ADDRESS_CHARS, MAX_SERVER_ADDRESS_CHARS},
        login::LoginDisconnect,
        play::ClientInformation,
    },
    text::Component,
};
use serde_json::json;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{OwnedSemaphorePermit, watch},
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::{
    config::ForwardingMode,
    journal::Journal,
    players::PlayerSession,
    server::Shared,
    timeline::{LeaveReason, RefuseReason},
};

#[cfg(test)]
pub(crate) use outbound::MAX_QUEUED_BYTES;
use report::Visitor;
pub(crate) use report::{ReportLimit, source_key, turned_away};

/// 登录之前的帧都很小：最大的合法握手包只有 780 字节。
/// 把上限压到远低于协议允许的 2 MiB，未认证的连接就占不了多少内存。
const MAX_PRE_LOGIN_FRAME_LEN: usize = 1024;

/// 打开转发后，登录前就要收下带皮肤属性的握手包和插件回应。
///
/// legacy 的地址上限是 32767 个 UTF-16 码元，按每个三字节算约 96 KiB；
/// 128 KiB 足够装下最长的合法握手包，同时仍然远低于协议的 2 MiB。
const MAX_FORWARDING_FRAME_LEN: usize = 128 * 1024;

/// 进入游戏之前的时限到点之后，再给客户端这么久把断开消息收下。
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(5);

/// 连接走到哪个阶段了。时限到点时用它决定要不要告别，以及说什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// 等握手包。 / Waiting for the handshake.
    Handshake,
    /// Status 状态：服务器列表在问，出什么错都不值得记。
    ///
    /// Status: a server list is asking, and nothing that goes wrong is worth logging.
    Status,
    /// Login 状态，对应官方的 `ServerLoginPacketListenerImpl`。
    Login,
    /// Configuration 状态。官方在这个阶段没有登录时限。
    Configuration,
    /// 断开原因已经发出并记了日志，等客户端关连接。
    ///
    /// The disconnect reason is sent and logged; waiting for the client to close.
    Refused,
}

#[derive(Debug, thiserror::Error)]
enum ConnectionError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Compression(#[from] CompressionError),
    #[error(transparent)]
    Crypt(#[from] CryptError),
    #[error("client answered the encryption challenge with the wrong bytes")]
    ChallengeMismatch,
    #[error("connection closed in the middle of a frame")]
    TruncatedFrame,
    #[error("connection closed before joining the game")]
    ClosedBeforeJoining,
    #[error("client requested the status twice")]
    RepeatedStatusRequest,
    #[error("packet is not allowed at this point")]
    UnexpectedPacket,
    #[error("unsolicited query response")]
    UnexpectedQuery,
    #[error("unsolicited configuration acknowledgement")]
    UnexpectedConfigurationAck,
    #[error("invalid forwarded player data: {0}")]
    InvalidForwarding(String),
    #[error("client did not answer the keep-alive")]
    KeepAliveTimeout,
    #[error("writing to the client took too long")]
    WriteTimeout,
    #[error("client sent requests faster than the world can handle them")]
    TooManyRequests,
    #[error("client does not read fast enough, its outbound queue is full")]
    OutboundOverflow,
    #[error("the same player logged in again")]
    DuplicateLogin,
    #[error("the server is stopping")]
    ServerStopped,
    #[error("client declined the required resource pack")]
    ResourcePackDeclined,
    /// 世界线程踢了这名玩家，带着给他看的原因。
    ///
    /// The world thread kicked this player for the reason it showed them.
    #[error("{0}")]
    Kicked(String),
}

/// 官方拒绝必需资源包时的断开原因。
///
/// The vanilla disconnect reason for declining a required resource pack.
const REQUIRED_PACK_DECLINED: &str = "multiplayer.requiredTexturePrompt.disconnect";

const UNEXPECTED_QUERY: &str = "multiplayer.disconnect.unexpected_query_response";

impl ConnectionError {
    /// 在 Play 状态告诉客户端的断开原因，是客户端语言文件里的翻译键。
    /// 返回 `None` 时直接断开：要么写不出去了，要么是客户端自己的问题。
    fn disconnect_reason(&self) -> Option<Component> {
        let key = match self {
            Self::UnexpectedQuery => UNEXPECTED_QUERY,
            Self::UnexpectedConfigurationAck => {
                return Some(Component::translate("disconnect.genericReason", [
                    "Internal Exception: java.lang.IllegalStateException: Client acknowledged config, but none was requested".into(),
                ]));
            }
            Self::KeepAliveTimeout => "disconnect.timeout",
            Self::TooManyRequests => "disconnect.exceeded_packet_rate",
            Self::DuplicateLogin => "multiplayer.disconnect.duplicate_login",
            Self::ServerStopped => "multiplayer.disconnect.server_shutdown",
            Self::ResourcePackDeclined => REQUIRED_PACK_DECLINED,
            _ => return None,
        };
        Some(Component::translate(key, []))
    }

    /// 日志里的断开原因：玩家看得到原因的用同一句英文，客户端自己断开的照官方写
    /// `Disconnected`。
    ///
    /// The reason for the log: the English form of what the player sees, or vanilla's
    /// `Disconnected` when the client went away by itself.
    fn log_reason(&self) -> String {
        if let Some(reason) = self.disconnect_reason() {
            return report::english(reason.into_tag());
        }
        match self {
            Self::ClosedBeforeJoining | Self::TruncatedFrame => DISCONNECTED.to_owned(),
            Self::Io(error) => format!("{DISCONNECTED} ({error})"),
            error => error.to_string(),
        }
    }

    /// 大事记里算哪一种离开。客户端退出时常常还有没读完的数据，系统发的是 reset 而不是正常
    /// 关闭，所以那也算自己走的；真的断了网的连 reset 都没有，等到心跳超时。
    ///
    /// Which kind of leaving this is in the timeline. A client that quits often has unread data,
    /// and the system then sends a reset instead of a clean close, so a reset counts as leaving
    /// by choice. With the network really gone not even that arrives, and the keep-alive times
    /// out.
    fn parting(&self) -> (LeaveReason, Option<String>) {
        use io::ErrorKind::{HostUnreachable, NetworkDown, NetworkUnreachable, TimedOut};
        match self {
            Self::Kicked(reason) => (LeaveReason::Kicked, Some(reason.clone())),
            Self::DuplicateLogin | Self::ResourcePackDeclined => {
                (LeaveReason::Kicked, Some(self.log_reason()))
            }
            Self::ServerStopped => (LeaveReason::Shutdown, None),
            Self::KeepAliveTimeout | Self::WriteTimeout => (LeaveReason::Timeout, None),
            Self::Io(error)
                if matches!(
                    error.kind(),
                    TimedOut | HostUnreachable | NetworkUnreachable | NetworkDown
                ) =>
            {
                (LeaveReason::Timeout, None)
            }
            Self::Io(_) | Self::ClosedBeforeJoining | Self::TruncatedFrame => {
                (LeaveReason::Quit, None)
            }
            _ => (LeaveReason::Error, Some(self.log_reason())),
        }
    }
}

/// `multiplayer.disconnect.generic` 的英文。 / The English of `multiplayer.disconnect.generic`.
const DISCONNECTED: &str = "Disconnected";

/// 等待已知包回应、行为准则或资源包时，心跳接管进服时限。
/// Heartbeats replace the pre-play deadline during long configuration waits.
struct PrePlayClock {
    /// 到点的时刻；`None` 表示暂停中。
    ///
    /// When the limit expires; `None` while paused.
    deadline: watch::Sender<Option<Instant>>,
    /// 暂停时还剩的时间。
    ///
    /// The time left when paused.
    remaining: Mutex<Duration>,
}

/// 进入游戏之前的时限到点了。
///
/// The time limit before play expired.
struct TimedOut;

impl PrePlayClock {
    fn new(limit: Duration) -> Self {
        Self {
            deadline: watch::Sender::new(Some(Instant::now() + limit)),
            remaining: Mutex::new(limit),
        }
    }

    /// 暂停计时。
    ///
    /// Pause the clock.
    fn pause(&self) {
        let deadline = self.deadline.send_replace(None);
        if let Some(deadline) = deadline {
            *self.remaining.lock().expect("进服时限的锁不应该中毒") =
                deadline.saturating_duration_since(Instant::now());
        }
    }

    /// 从暂停时剩下的时间接着算。
    ///
    /// Continue from the time left when paused.
    fn resume(&self) {
        let remaining = *self.remaining.lock().expect("进服时限的锁不应该中毒");
        self.deadline.send_if_modified(|deadline| {
            let paused = deadline.is_none();
            if paused {
                *deadline = Some(Instant::now() + remaining);
            }
            paused
        });
    }

    /// 在时限内跑完 `future`。暂停和恢复会重新设定到点的时刻。
    ///
    /// Run `future` within the limit. Pausing and resuming move the deadline.
    async fn limit<F: Future>(&self, future: F) -> Result<F::Output, TimedOut> {
        tokio::pin!(future);
        let mut changes = self.deadline.subscribe();
        loop {
            let deadline = *changes.borrow_and_update();
            let expiry = async move {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                output = &mut future => return Ok(output),
                () = expiry => return Err(TimedOut),
                // 发送端就在 `self` 里，不会先没；改了就按新的时刻重来。
                // The sender lives in `self` and cannot go away; on a change, start over.
                _ = changes.changed() => {}
            }
        }
    }
}

/// 走完进入游戏之前的流程的玩家。
struct Joined {
    session: PlayerSession,
    /// Configuration 阶段收到的客户端设置，没收到时是默认值。
    client: ClientInformation,
}

/// 运行一条连接直到结束。
///
/// 进入游戏之前的时限覆盖整个过程，而不是每次读取，
/// 这样客户端没法靠一个字节一个字节地慢慢发来占住名额。默认的 30 秒和官方
/// `ServerLoginPacketListenerImpl` 的 `MAX_TICKS_BEFORE_LOGIN`（600 刻）一样长，
/// 在 Login 阶段到点时也和官方一样说 `multiplayer.disconnect.slow_login`。
pub(crate) async fn handle(
    stream: TcpStream,
    peer: SocketAddr,
    shared: Arc<Shared>,
    slot: OwnedSemaphorePermit,
    cancel: CancellationToken,
) {
    let visitor = Visitor::new(peer, shared.config.log_ips);
    if let Err(error) = stream.set_nodelay(true) {
        debug!(peer = %visitor, %error, "failed to disable Nagle's algorithm");
    }

    let mut connection = Connection::new(
        stream,
        pre_login_frame_len(shared.config.forwarding),
        visitor,
        Arc::clone(&shared.report_limit),
        Arc::clone(&shared.journal),
    );
    connection.rate = shared
        .rate_registrations
        .as_ref()
        .map(|registry| registry.register());
    let rate = connection.rate.clone();
    let clock = PrePlayClock::new(shared.config.pre_play_timeout);
    let outcome = {
        let pre_play = clock.limit(pre_play(&mut connection, &shared, &clock));
        tokio::select! {
            () = cancel.cancelled() => {
                debug!(peer = %connection.visitor, "connection closed by shutdown");
                return;
            }
            () = crate::rate::Counter::exceeded(rate.as_ref()) => Ok(Err(ConnectionError::TooManyRequests)),
            outcome = pre_play => outcome,
        }
    };
    let joined = match outcome {
        Ok(Ok(joined)) => joined,
        Ok(Err(error)) => {
            let reason = match error {
                ConnectionError::UnexpectedQuery => UNEXPECTED_QUERY,
                ConnectionError::TooManyRequests => "disconnect.exceeded_packet_rate",
                _ => "",
            };
            match connection.phase {
                Phase::Login if matches!(error, ConnectionError::UnexpectedQuery) => {
                    let goodbye = connection.refuse_login_translated(reason);
                    let _ = timeout(GOODBYE_TIMEOUT, goodbye).await;
                }
                Phase::Configuration if !reason.is_empty() => {
                    connection.log_loss(&error.log_reason());
                    connection.missed(&error);
                    let goodbye = configuration::disconnect(&mut connection, reason);
                    let _ = timeout(GOODBYE_TIMEOUT, goodbye).await;
                }
                _ => {
                    connection.log_loss(&error.log_reason());
                    connection.missed(&error);
                }
            }
            return;
        }
        Err(TimedOut) => {
            if connection.phase != Phase::Login {
                let reason = format!(
                    "did not finish joining within {} seconds (pre_play_timeout_seconds in bamboo.toml)",
                    shared.config.pre_play_timeout.as_secs()
                );
                connection.log_loss(&reason);
                connection.missed_because(RefuseReason::Other, Some(reason));
            }
            say_goodbye_to_a_slow_login(&mut connection).await;
            return;
        }
    };

    // 名额只限制进入游戏之前的连接，玩家数量由玩家表限制。
    drop(slot);
    let Some(Joined {
        mut session,
        client,
    }) = joined
    else {
        connection.log_loss(DISCONNECTED);
        return;
    };

    session.entered = true;
    let (outcome, turned_away) = play::serve(connection, &session, client, &shared, cancel).await;
    if session.was_inside() {
        session.parting = Some(match &outcome {
            Ok(()) => (LeaveReason::Quit, None),
            Err(error) => error.parting(),
        });
    } else if let Some(refusal) = turned_away {
        // 世界线程又查了一遍名单、没放他进去的，日志里也不能写成离开了游戏。
        // Whoever the world thread turned away after checking the lists once more did not leave
        // the game either.
        session.entered = !matches!(outcome, Err(ConnectionError::Kicked(_)));
        shared.journal.refused(refusal);
    }
}

/// 时限到点时告别。只有 Login 阶段有话要说，和官方 `ServerLoginPacketListenerImpl.tick` 一样。
///
/// 这一步已经在时限之外了，所以自己带一个短时限，不让收不下这个包的客户端拖着名额。
async fn say_goodbye_to_a_slow_login(connection: &mut Connection) {
    if connection.phase != Phase::Login {
        return;
    }
    let goodbye = connection.refuse_login_translated(login::SLOW_LOGIN);
    let _ = timeout(GOODBYE_TIMEOUT, goodbye).await;
}

/// 处理进入游戏之前的全部流程。玩家成功进入游戏时返回它的在线状态。
async fn pre_play(
    connection: &mut Connection,
    shared: &Arc<Shared>,
    clock: &PrePlayClock,
) -> Result<Option<Joined>, ConnectionError> {
    let Some(payload) = connection.next_frame().await? else {
        return Ok(None);
    };
    // 官方的 600 刻从建立 Login 监听器开始算，就是这里：握手包一到就分得出去向。
    // Vanilla counts its 600 ticks from the login listener, which is here: the first packet
    // already says where the connection goes.
    connection.phase = Phase::Login;
    // Spigot 为了让 legacy 转发把皮肤塞进地址，把握手的地址上限提高到了 32767。
    let max_address_chars = match shared.config.forwarding {
        ForwardingMode::Legacy => MAX_LEGACY_SERVER_ADDRESS_CHARS,
        _ => MAX_SERVER_ADDRESS_CHARS,
    };
    let handshake = Handshake::decode_with_address_limit(&payload, max_address_chars)?;
    connection.visitor.speaks(handshake.protocol_version);
    debug!(intent = ?handshake.intent, protocol = handshake.protocol_version, "received handshake");

    match handshake.intent {
        // 官方 `ServerHandshakePacketListenerImpl`：`enable-status` 关着时
        // `connection.disconnect(IGNORE_STATUS_REASON)`，status 协议没有断开包，直接关连接。
        // Official `ServerHandshakePacketListenerImpl`: with `enable-status` off the
        // connection is closed; the status protocol has no disconnect packet.
        Intent::Status if !shared.current(|c| c.replies) => {
            connection.phase = Phase::Status;
            connection.finish().await?;
            Ok(None)
        }
        Intent::Status => {
            connection.phase = Phase::Status;
            status::serve(connection, shared, &handshake).await?;
            connection.finish().await?;
            Ok(None)
        }
        Intent::Transfer if !shared.current(|c| c.transfers) => {
            connection
                .refuse_login_translated("multiplayer.disconnect.transfers_disabled")
                .await?;
            Ok(None)
        }
        Intent::Login | Intent::Transfer if handshake.protocol_version != PROTOCOL_VERSION => {
            let key = if handshake.protocol_version < 754 {
                "multiplayer.disconnect.outdated_client"
            } else {
                "multiplayer.disconnect.incompatible"
            };
            let reason = json!({ "translate": key, "with": [GAME_VERSION] });
            let versions = format!(
                " (client protocol {}, server {GAME_VERSION} protocol {PROTOCOL_VERSION})",
                handshake.protocol_version
            );
            connection.send_login_disconnect(&reason, &versions).await?;
            Ok(None)
        }
        Intent::Login | Intent::Transfer => {
            let host = typed_host(handshake.server_address);
            let identity =
                match forwarding::identity(shared.config.forwarding, handshake.server_address) {
                    Ok(identity) => identity,
                    Err(error) => {
                        debug!(%error, "invalid forwarding data");
                        connection.refuse_login(forwarding::BAD_LEGACY_DATA).await?;
                        return Ok(None);
                    }
                };
            let Some(mut session) = login::admit(connection, shared, identity).await? else {
                return Ok(None);
            };
            session.transferred = handshake.intent == Intent::Transfer;
            session.origin.host = host;
            // 还没进入 Play 时被同名玩家顶掉，连接直接结束就好，客户端看到的是连接断开。
            let (client, brand) = tokio::select! {
                () = session.kicked() => return Err(ConnectionError::DuplicateLogin),
                answers = configure(connection, &session, shared, clock) => answers?,
            };
            session.origin.brand = brand;
            Ok(Some(Joined { session, client }))
        }
    }
}

/// 玩家填的域名：转发和 Forge 在 NUL 后面附加别的，经 SRV 记录来的末尾带点。
/// The host name the player typed: forwarding and Forge append after a NUL, and an address
/// reached through an SRV record ends with a dot.
fn typed_host(address: &str) -> String {
    let host = address.split('\0').next().unwrap_or_default();
    host.strip_suffix('.')
        .unwrap_or(host)
        .chars()
        .take(255)
        .collect()
}

async fn configure(
    connection: &mut Connection,
    session: &PlayerSession,
    shared: &Shared,
    clock: &PrePlayClock,
) -> Result<(ClientInformation, String), ConnectionError> {
    login::finish(connection, session, shared).await?;
    connection.phase = Phase::Configuration;
    configuration::serve(connection, shared, clock).await
}

/// 返回下一帧的负载。客户端关闭连接后返回 `None`。
///
/// 这个函数是取消安全的：放进 `select!` 被打断时，已读到的数据都留在缓冲区里。
/// 加密是最外面的一层，所以字节一读进来就解密，长度前缀也在里面。
async fn read_frame<R: AsyncRead + Unpin>(
    stream: &mut R,
    buffer: &mut BytesMut,
    max_frame_len: usize,
    compression: Option<i32>,
    mut decrypt: Option<&mut DecryptHalf>,
) -> Result<Option<Bytes>, ConnectionError> {
    loop {
        if let Some(frame) = find_frame(buffer, max_frame_len)? {
            buffer.advance(frame.header_len);
            let payload = buffer.split_to(frame.payload_len).freeze();
            return Ok(Some(match compression {
                Some(threshold) => {
                    compression::decode_limited(&payload, threshold, max_packet_len(max_frame_len))?
                        .into()
                }
                None => payload,
            }));
        }
        let read_from = buffer.len();
        if stream.read_buf(buffer).await? == 0 {
            return if buffer.is_empty() {
                Ok(None)
            } else {
                Err(ConnectionError::TruncatedFrame)
            };
        }
        if let Some(decrypt) = decrypt.as_deref_mut() {
            decrypt.decrypt(&mut buffer[read_from..]);
        }
    }
}

/// 登录之前允许的帧大小。转发打开时要把带皮肤属性的握手包和插件回应也收下。
fn pre_login_frame_len(mode: ForwardingMode) -> usize {
    match mode {
        ForwardingMode::Off => MAX_PRE_LOGIN_FRAME_LEN,
        ForwardingMode::Legacy | ForwardingMode::Modern => MAX_FORWARDING_FRAME_LEN,
    }
}

/// 解压后的包最多多长。进入 Play 之前帧被限制得比官方小，解压后也照这个限制；
/// 之后和官方一样，只受协议的解压上限约束。
fn max_packet_len(max_frame_len: usize) -> usize {
    if max_frame_len < MAX_FRAME_LEN {
        max_frame_len
    } else {
        compression::MAX_UNCOMPRESSED_LEN
    }
}

/// 写完最后一个包之后关闭连接。
///
/// 如果 socket 里还有没读的数据，直接关闭会让系统发送 reset，
/// 客户端可能还没读到最后一个包就被丢弃了。握手后马上被拒绝的客户端通常还在发数据，
/// 所以这里要等客户端先关闭。
async fn finish(stream: &mut TcpStream) -> io::Result<()> {
    stream.shutdown().await?;
    let mut discarded = [0; 256];
    while stream.read(&mut discarded).await? != 0 {}
    Ok(())
}

/// 切分成协议帧的 TCP 流。
struct Connection {
    configuration_tags: Option<Arc<mc_bamboo_game::NetworkTags>>,
    rate: Option<Arc<crate::rate::Counter>>,
    stream: TcpStream,
    read_buffer: BytesMut,
    max_frame_len: usize,
    /// 对端 IP 文本（不含端口），进 Play 时交给世界线程。
    peer_ip: String,
    /// 日志里怎么称呼这条连接。 / What the log calls this connection.
    visitor: Visitor,
    report_limit: Arc<ReportLimit>,
    journal: Arc<Journal>,
    /// 压缩启用后是服务端声明的阈值，两个方向都换成压缩帧。
    compression: Option<i32>,
    /// 正版验证交换出密钥之后两个方向的 AES 流。
    encryption: Option<Encryption>,
    /// 连接走到哪个阶段了。时限到点时要看它。
    phase: Phase,
    /// 正等他拿出正版登录。 / Waiting for them to prove their account.
    proving: bool,
    /// 登录成功包到客户端确认之间的往返，客户端在网络线程上立刻回。
    ///
    /// From login success to its acknowledgement, which the client sends at once from its
    /// network thread.
    round_trip: Option<Duration>,
}

impl Connection {
    fn new(
        stream: TcpStream,
        max_frame_len: usize,
        visitor: Visitor,
        report_limit: Arc<ReportLimit>,
        journal: Arc<Journal>,
    ) -> Self {
        let peer_ip = stream
            .peer_addr()
            .map(|peer| peer.ip().to_string())
            .unwrap_or_default();
        Self {
            stream,
            read_buffer: BytesMut::with_capacity(max_frame_len),
            configuration_tags: None,
            max_frame_len,
            peer_ip,
            visitor,
            report_limit,
            journal,
            compression: None,
            encryption: None,
            phase: Phase::Handshake,
            proving: false,
            round_trip: None,
            rate: None,
        }
    }

    /// 开了转发时，代理报来的才是玩家的地址：IP 封禁、`/ban-ip <玩家>` 和日志都用它。
    /// 不换的话 `peer_ip` 是代理的地址，封一个人的 IP 等于封掉代理后面所有人。
    /// Spigot 和 Paper 也是在这里把连接的远端地址换成转发来的地址。
    ///
    /// With forwarding on, the address the proxy reports is the player's: IP bans,
    /// `/ban-ip <player>` and logs use it. Otherwise `peer_ip` is the proxy's address
    /// and banning one player's IP bans everyone behind the proxy. Spigot and Paper
    /// replace the connection's remote address with the forwarded one at this point too.
    fn adopt_forwarded_address(&mut self, address: IpAddr) {
        self.peer_ip = address.to_string();
        self.visitor.forwarded_from(address);
    }

    /// 进游戏之前断开了，记一行。服务器列表的 ping、没说话就走的端口探测和已经记过原因的拒绝
    /// 不记；旧式 ping（1.6 以前的客户端和一些列表网站）是单独一个 `0xFE` 开头。
    ///
    /// Log a connection lost before play. Server list pings, port probes that leave without a
    /// word and refusals whose reason is already logged stay out; the legacy ping (clients
    /// before 1.6 and some list sites) starts with a lone `0xFE`.
    fn log_loss(&self, reason: &str) {
        let quiet = match self.phase {
            Phase::Status | Phase::Refused => true,
            Phase::Handshake => self.read_buffer.first().is_none_or(|byte| *byte == 0xFE),
            Phase::Login | Phase::Configuration => false,
        };
        if quiet {
            debug!(peer = %self.visitor, reason, "connection finished");
        } else {
            self.visitor.lost(&self.report_limit, reason);
        }
    }

    /// 没进来，记进大事记。自己断开的看断在哪：正要他拿出正版登录时断开，多半是没有正版账号，
    /// 客户端在自己那边就拦下了；登录成功之后断开，多半是加载时出错或者按了取消；更早的到处都
    /// 是，不记。
    ///
    /// Record that they did not get in. For those who went away by themselves it depends on when:
    /// while being asked to prove their account they mostly have none, and their own client gave
    /// up; after logging in it was an error while loading or they cancelled. Leaving earlier is
    /// too common to record.
    fn missed(&self, error: &ConnectionError) {
        match error {
            ConnectionError::ClosedBeforeJoining
            | ConnectionError::TruncatedFrame
            | ConnectionError::Io(_) => {
                if self.proving {
                    self.missed_because(RefuseReason::Auth, None);
                } else if self.visitor.is_identified() {
                    self.missed_because(RefuseReason::Other, None);
                }
            }
            ConnectionError::DuplicateLogin => self.missed_because(RefuseReason::Duplicate, None),
            _ => self.missed_because(RefuseReason::Other, Some(error.log_reason())),
        }
    }

    fn missed_because(&self, reason: RefuseReason, detail: Option<String>) {
        if matches!(self.phase, Phase::Login | Phase::Configuration)
            && let Some(refusal) = self.visitor.turned_away(reason, detail)
        {
            self.journal.refused(refusal);
        }
    }

    /// 客户端的地址，拿不到时返回 `None`。开了 `prevent-proxy-connections` 要把它告诉 Mojang。
    fn peer_ip(&self) -> Option<IpAddr> {
        self.stream.peer_addr().ok().map(|peer| peer.ip())
    }

    /// 登录完成后放开帧大小限制，客户端可能发送较大的配置数据。
    fn allow_full_size_frames(&mut self) {
        self.max_frame_len = MAX_FRAME_LEN;
    }

    /// 从下一个包开始两个方向都用压缩帧。调用前要保证登录压缩包已经写进 socket。
    fn enable_compression(&mut self, threshold: i32) {
        self.compression = Some(threshold);
    }

    /// 从下一个字节开始两个方向都加密。官方在收到 key 包时就切换，之后没有未加密的字节。
    fn enable_encryption(&mut self, secret: &SharedSecret) {
        self.encryption = Some(Encryption::new(secret));
    }

    async fn next_frame(&mut self) -> Result<Option<Bytes>, ConnectionError> {
        let frame = read_frame(
            &mut self.stream,
            &mut self.read_buffer,
            self.max_frame_len,
            self.compression,
            self.encryption.as_mut().map(Encryption::decrypt_half),
        )
        .await?;
        if frame.is_some()
            && let Some(rate) = &self.rate
        {
            rate.received();
        }
        Ok(frame)
    }

    /// 写一批帧。压缩启用后逐个包压缩，世界线程交来的帧本身不压缩；
    /// 加密在最外层，连长度前缀一起加密。
    async fn write(&mut self, frames: &[u8]) -> Result<(), ConnectionError> {
        let compressed = match self.compression {
            Some(threshold) => Some(compression::encode_frames(frames, threshold)?),
            None => {
                mc_bamboo_protocol::frame::check_wire_frames(frames)?;
                None
            }
        };
        self.write_wire(compressed.as_deref().unwrap_or(frames))
            .await
    }

    /// 写一批很多连接都要发的帧，压缩结果共用。
    ///
    /// Write frames many connections send, sharing the compressed bytes.
    async fn write_shared(
        &mut self,
        frames: &mc_bamboo_game::SharedFrames,
    ) -> Result<(), ConnectionError> {
        match self.compression {
            Some(threshold) => self.write_wire(&frames.compressed(threshold)?).await,
            None => self.write(frames.raw()).await,
        }
    }

    async fn write_wire(&mut self, payload: &[u8]) -> Result<(), ConnectionError> {
        match &mut self.encryption {
            Some(encryption) => {
                let mut encrypted = payload.to_vec();
                encryption.encrypt(&mut encrypted);
                self.stream.write_all(&encrypted).await?;
            }
            None => self.stream.write_all(payload).await?,
        }
        Ok(())
    }

    /// 发送登录阶段的断开消息并关闭连接。
    async fn refuse_login(&mut self, reason: &str) -> Result<(), ConnectionError> {
        self.send_login_disconnect(&json!({ "text": reason }), "")
            .await
    }

    /// 用插件给的 JSON 组件拒绝登录。 / Refuse with a JSON component written by a plugin.
    async fn refuse_login_json(&mut self, reason: &str) -> Result<(), ConnectionError> {
        let reason = serde_json::from_str(reason).unwrap_or_else(|_| json!({ "text": reason }));
        self.send_login_disconnect(&reason, "").await
    }

    /// 用客户端语言文件里的翻译键拒绝登录。Login 阶段的断开原因还是 JSON，不是 NBT。
    async fn refuse_login_translated(&mut self, key: &str) -> Result<(), ConnectionError> {
        self.send_login_disconnect(&json!({ "translate": key }), "")
            .await
    }

    /// 封禁或白名单的断开原因。Login 阶段用 JSON 文本组件表达翻译参数和 `extra`。
    async fn refuse_login_component(
        &mut self,
        text: &mc_bamboo_game::admin::RefusalText,
    ) -> Result<(), ConnectionError> {
        self.send_login_disconnect(&refusal_json(text), "").await
    }

    /// 发出断开原因、记日志、等客户端关闭。`detail` 只进日志，玩家看不到。
    ///
    /// Send the reason, log it and wait for the client to close. `detail` is for the log only.
    async fn send_login_disconnect(
        &mut self,
        reason: &serde_json::Value,
        detail: &str,
    ) -> Result<(), ConnectionError> {
        self.phase = Phase::Refused;
        let shown = mc_bamboo_loot::json_to_tag(reason);
        if let Some(refusal) = self.visitor.turned_away_with(&shown) {
            self.journal.refused(refusal);
        }
        self.visitor
            .refused(&self.report_limit, &report::english(shown), detail);
        let mut frame = Vec::new();
        append_frame(
            &mut frame,
            &LoginDisconnect {
                reason_json: &reason.to_string(),
            },
        )?;
        self.write(&frame).await?;
        self.finish().await?;
        Ok(())
    }

    async fn finish(&mut self) -> io::Result<()> {
        finish(&mut self.stream).await
    }
}

#[cfg(test)]
mod tests {
    use super::typed_host;

    #[test]
    fn the_typed_host_loses_what_others_append() {
        for (address, host) in [
            ("play.example.com", "play.example.com"),
            ("play.example.com.", "play.example.com"),
            ("play.example.com\0FML3\0", "play.example.com"),
            (
                "mc.example.com\u{0}203.0.113.7\u{0}uuid\u{0}[]",
                "mc.example.com",
            ),
            ("", ""),
        ] {
            assert_eq!(typed_host(address), host);
        }
    }
}
