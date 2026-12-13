//! 管理服务器：官方 `net.minecraft.server.jsonrpc` 的 JSON-RPC over WebSocket。
//!
//! 连接任务做 TLS、认证、WebSocket 帧和 JSON-RPC 信封；名单、玩家、规则和世界设置经
//! [`Inbound::Management`] 交给世界线程执行，人数上限、MOTD 这类连接层设置就地读写。
//! 通知从三处来：名单快照变化（写盘线程比较前后两份）、世界线程报的事件、玩家进出事件。
//! 没开管理服务器时这里什么都不起，热路径上只多一次 `Option` 判断。
//!
//! The management server: vanilla `net.minecraft.server.jsonrpc`, JSON-RPC over WebSocket.
//! Connection tasks handle TLS, authentication, WebSocket frames and the JSON-RPC envelope;
//! lists, players, rules and world settings go to the world thread through
//! [`Inbound::Management`], while connection-layer settings such as the player limit and
//! MOTD are read and written in place. Notifications come from list snapshot changes (the
//! writer thread compares both copies), world-thread events and player join/leave events.
//! Without a management server nothing starts here; hot paths pay one `Option` check.

pub(crate) mod rpc;
mod ws;

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use mc_bamboo_game::{
    Inbound,
    admin::{AdminSnapshot, BanListEntry, NameAndId},
    management::{DEFAULT_BAN_REASON, IpBan, ManagementEvent, ManagementReply, Operator, UserBan},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::{Notify, broadcast, oneshot},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::{ManagementSettings, ServerEvent, server::Shared};
use rpc::{ErrorKind, LocalSetting, Prepared, RpcError};

/// 每条连接排队的通知上限；落后太多的连接丢掉中间的。
///
/// The per-connection notification backlog; a connection too far behind skips some.
const NOTIFICATION_BUFFER: usize = 256;
/// 官方 `ServerActivityMonitor` 的最短间隔（30 秒）。
///
/// The minimum interval of vanilla `ServerActivityMonitor` (30 seconds).
const ACTIVITY_INTERVAL_MILLIS: i64 = 30_000;

/// 管理服务器起不来（官方 `JsonRpc.create` 抛出、服务端随之启动失败的那几种情况）。
///
/// The management server cannot start (the cases where vanilla `JsonRpc.create` throws and
/// the server fails to start with it).
#[derive(Debug, thiserror::Error)]
pub enum ManagementStartError {
    /// 密钥不是 40 个字母或数字。 / The secret is not 40 letters or digits.
    #[error("Invalid management server secret, must be 40 alphanumeric characters")]
    InvalidSecret,
    /// TLS 配不起来，带原因。 / TLS cannot be set up; carries the cause.
    #[error("Failed to configure TLS for the server management protocol: {0}")]
    Tls(String),
    /// 监听地址绑不上。 / The listen address cannot be bound.
    #[error("Failed to bind the management server on {host}:{port}: {source}")]
    Bind {
        host: String,
        port: u16,
        #[source]
        source: std::io::Error,
    },
}

/// 在服务端构造时就绑好的监听套接字和 TLS 配置，开服时交给监听任务。
///
/// The listener and TLS setup bound while constructing the server, handed to the accept
/// task at start.
struct Bound {
    listener: std::net::TcpListener,
    tls: Option<Arc<tokio_native_tls::TlsAcceptor>>,
}

/// 管理服务器的设置和通知广播。 / The management server's settings and notification fan-out.
pub(crate) struct Hub {
    settings: ManagementSettings,
    bound: std::sync::Mutex<Option<Bound>>,
    notifications: broadcast::Sender<Arc<str>>,
    heartbeat_changed: Notify,
    /// 上次发 `server/activity` 的毫秒时间。 / When `server/activity` last went out, in millis.
    last_activity: AtomicI64,
}

impl Hub {
    /// 官方 `JsonRpc.create`：先查密钥，再配 TLS，再同步绑定地址；任何一步失败服务端都起不来。
    ///
    /// Vanilla `JsonRpc.create`: check the secret, set up TLS, then bind synchronously; any
    /// failure stops the server from starting.
    pub(crate) fn new(settings: ManagementSettings) -> Result<Self, ManagementStartError> {
        if !valid_secret(&settings.secret) {
            return Err(ManagementStartError::InvalidSecret);
        }
        let tls = match &settings.tls {
            Some((keystore, password)) => {
                let password = std::env::var(PASSWORD_ENV).unwrap_or_else(|_| password.clone());
                match tls_acceptor(keystore, &password) {
                    Ok(acceptor) => Some(Arc::new(acceptor)),
                    Err(reason) => {
                        print_tls_instructions();
                        return Err(ManagementStartError::Tls(reason));
                    }
                }
            }
            None => None,
        };
        info!(
            "Starting json RPC server on {}:{}",
            settings.host, settings.port
        );
        let bind = |source| ManagementStartError::Bind {
            host: settings.host.clone(),
            port: settings.port,
            source,
        };
        let listener =
            std::net::TcpListener::bind((settings.host.as_str(), settings.port)).map_err(bind)?;
        listener.set_nonblocking(true).map_err(bind)?;
        Ok(Self {
            bound: std::sync::Mutex::new(Some(Bound { listener, tls })),
            settings,
            notifications: broadcast::channel(NOTIFICATION_BUFFER).0,
            heartbeat_changed: Notify::new(),
            last_activity: AtomicI64::new(0),
        })
    }

    /// 没人连着时不编码。 / Nothing is encoded while nobody is connected.
    fn send(&self, method: &str, param: impl FnOnce() -> Option<Value>) {
        if self.notifications.receiver_count() == 0 {
            return;
        }
        let text = rpc::notification(&format!("minecraft:notification/{method}"), param());
        let _ = self.notifications.send(text.into());
    }

    /// 比较名单快照的前后两份，发官方 `StoredUserList.add/remove` 的那些通知。
    ///
    /// Compare two list snapshots and send the notifications vanilla
    /// `StoredUserList.add/remove` sends.
    pub(crate) fn lists_changed(&self, before: &AdminSnapshot, after: &AdminSnapshot) {
        if self.notifications.receiver_count() == 0 {
            return;
        }
        let operator = |uuid: &Uuid, entry: &mc_bamboo_game::admin::OpListEntry| {
            rpc::operator_json(&Operator {
                player: NameAndId {
                    uuid: *uuid,
                    name: entry.name.clone(),
                },
                level: entry.entry.level,
                bypasses_player_limit: entry.entry.bypasses_player_limit,
            })
        };
        for (uuid, entry) in &before.ops {
            if !after.ops.contains_key(uuid) {
                self.send("operators/removed", || Some(operator(uuid, entry)));
            }
        }
        for (uuid, entry) in &after.ops {
            if before.ops.get(uuid) != Some(entry) {
                self.send("operators/added", || Some(operator(uuid, entry)));
            }
        }
        for (uuid, player) in &before.whitelist {
            if !after.whitelist.contains_key(uuid) {
                self.send("allowlist/removed", || Some(player_json(player)));
            }
        }
        for (uuid, player) in &after.whitelist {
            if before.whitelist.get(uuid) != Some(player) {
                self.send("allowlist/added", || Some(player_json(player)));
            }
        }
        let user_ban = |uuid: &Uuid, ban: &BanListEntry| {
            rpc::user_ban_json(&UserBan {
                player: NameAndId {
                    uuid: *uuid,
                    name: ban.name.clone(),
                },
                reason: reason(ban),
                source: ban.entry.source.clone(),
                expires: ban.entry.expires_millis,
            })
        };
        for (uuid, ban) in &before.player_bans {
            if !after.player_bans.contains_key(uuid) {
                let player = NameAndId {
                    uuid: *uuid,
                    name: ban.name.clone(),
                };
                self.send("bans/removed", || Some(player_json(&player)));
            }
        }
        for (uuid, ban) in &after.player_bans {
            if before.player_bans.get(uuid) != Some(ban) {
                self.send("bans/added", || Some(user_ban(uuid, ban)));
            }
        }
        for ip in before.ip_bans.keys() {
            if !after.ip_bans.contains_key(ip) {
                self.send("ip_bans/removed", || Some(json!(ip)));
            }
        }
        for (ip, ban) in &after.ip_bans {
            if before.ip_bans.get(ip) != Some(ban) {
                self.send("ip_bans/added", || {
                    Some(rpc::ip_ban_json(&IpBan {
                        ip: ip.clone(),
                        reason: reason(ban),
                        source: ban.entry.source.clone(),
                        expires: ban.entry.expires_millis,
                    }))
                });
            }
        }
    }

    /// 世界线程报来的事件。 / An event reported by the world thread.
    pub(crate) fn event(&self, event: &ManagementEvent) {
        match event {
            ManagementEvent::SaveStarted => self.send("server/saving", || None),
            ManagementEvent::SaveCompleted => self.send("server/saved", || None),
            ManagementEvent::GameRuleChanged(rule) => {
                self.send("gamerules/updated", || Some(rpc::typed_rule_json(rule)));
            }
        }
    }

    /// 官方 `ServerActivityMonitor.reportLoginActivity`：距上次通知满 30 秒才发；没发的
    /// 这次也不留到以后（官方随后的 `tick` 会把标记清掉）。
    ///
    /// Vanilla `ServerActivityMonitor.reportLoginActivity`: notify only 30 seconds after the
    /// previous one; a skipped report is not kept (vanilla's next `tick` clears the flag).
    pub(crate) fn report_login_activity(&self) {
        let now = chrono::Utc::now().timestamp_millis();
        let last = self.last_activity.load(Ordering::Relaxed);
        if now - last >= ACTIVITY_INTERVAL_MILLIS
            && self
                .last_activity
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.send("server/activity", || None);
        }
    }

    /// 心跳间隔改了，重新排。 / The heartbeat interval changed; reschedule.
    fn heartbeat_changed(&self) {
        self.heartbeat_changed.notify_waiters();
    }
}

fn reason(ban: &BanListEntry) -> String {
    ban.entry
        .reason
        .clone()
        .unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned())
}

fn player_json(player: &NameAndId) -> Value {
    json!({ "id": player.uuid.to_string(), "name": player.name })
}

/// 官方 `SecurityConfig.isValid`：40 个字母或数字。
///
/// Vanilla `SecurityConfig.isValid`: 40 letters or digits.
fn valid_secret(secret: &str) -> bool {
    secret.len() == 40 && secret.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// 官方 `getKeystorePassword` 先看的环境变量（系统属性 Bamboo 没有）。
///
/// The environment variable vanilla `getKeystorePassword` checks first (Bamboo has no
/// system properties).
const PASSWORD_ENV: &str = "MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD";

/// 官方 `JsonRpcSslContextProvider.printInstructions`。
fn print_tls_instructions() {
    info!("To use TLS for the management server, please follow these steps:");
    info!("1. Set the server property 'management-server-tls-enabled' to 'true' to enable TLS");
    info!(
        "2. Create a keystore file of type PKCS12 containing your server certificate and private key"
    );
    info!(
        "3. Set the server property 'management-server-tls-keystore' to the path of your keystore file"
    );
    info!(
        "4. Set the keystore password via the environment variable 'MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD', or system property 'management.tls.keystore.password', or server property 'management-server-tls-keystore-password'"
    );
    info!("5. Restart the server to apply the changes.");
}

/// 官方 `JsonRpcSslContextProvider.createFrom`：PKCS#12 密钥库。
///
/// Vanilla `JsonRpcSslContextProvider.createFrom`: a PKCS#12 keystore.
fn tls_acceptor(
    keystore: &std::path::Path,
    password: &str,
) -> Result<tokio_native_tls::TlsAcceptor, String> {
    if keystore.as_os_str().is_empty() {
        return Err("TLS is enabled but keystore is not configured".into());
    }
    if !keystore.is_file() {
        return Err(format!(
            "Supplied keystore is not a file or does not exist: '{}'",
            keystore.display()
        ));
    }
    let bytes = std::fs::read(keystore).map_err(|error| error.to_string())?;
    let identity =
        native_tls::Identity::from_pkcs12(&bytes, password).map_err(|error| error.to_string())?;
    let acceptor = native_tls::TlsAcceptor::new(identity).map_err(|error| error.to_string())?;
    Ok(acceptor.into())
}

/// 官方 `ManagementServer.start` 绑好之后的部分：接受连接、起通知任务。绑定和校验在
/// [`Hub::new`] 里已经做完。
///
/// The part of vanilla `ManagementServer.start` after binding: accept connections and start
/// the notifiers. Binding and validation already happened in [`Hub::new`].
pub(crate) async fn start(shared: Arc<Shared>, tasks: &TaskTracker, stop: CancellationToken) {
    let Some(hub) = &shared.management else {
        return;
    };
    let Some(Bound { listener, tls }) = hub
        .bound
        .lock()
        .expect("管理服务器监听的锁不应该中毒")
        .take()
    else {
        return;
    };
    let listener = match TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(error) => {
            warn!(%error, "could not register the management listener");
            return;
        }
    };
    if let Ok(address) = listener.local_addr() {
        info!(
            "Json-RPC Management connection listening on {}:{}",
            address.ip(),
            address.port()
        );
    }
    spawn_notifiers(&shared, tasks, &stop);
    let clients = tasks.clone();
    tasks.spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                () = stop.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, peer)) = accepted else {
                continue;
            };
            let shared = shared.clone();
            let stop = stop.clone();
            let tls = tls.clone();
            clients.spawn(async move {
                let result = match tls {
                    Some(acceptor) => match acceptor.accept(stream).await {
                        Ok(stream) => serve(stream, peer, &shared, &stop).await,
                        Err(error) => {
                            debug!(%error, %peer, "management TLS handshake failed");
                            return;
                        }
                    },
                    None => serve(stream, peer, &shared, &stop).await,
                };
                if let Err(error) = result {
                    debug!(%error, %peer, "management connection ended");
                }
            });
        }
    });
}

/// 玩家进出、开服完成和状态心跳。 / Player join/leave, server started and the status heartbeat.
fn spawn_notifiers(shared: &Arc<Shared>, tasks: &TaskTracker, stop: &CancellationToken) {
    let mut events = shared.subscribe_events();
    let (relay, events_stop) = (shared.clone(), stop.clone());
    tasks.spawn(async move {
        let Some(hub) = &relay.management else { return };
        loop {
            let event = tokio::select! {
                () = events_stop.cancelled() => return,
                event = events.recv() => event,
            };
            let (method, player) = match event {
                Ok(ServerEvent::PlayerJoined(player)) => ("players/joined", player),
                Ok(ServerEvent::PlayerLeft(player)) => ("players/left", player),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            };
            hub.send(method, || {
                Some(json!({ "id": player.uuid, "name": player.name }))
            });
        }
    });
    let (started, started_stop) = (shared.clone(), stop.clone());
    tasks.spawn(async move {
        tokio::select! {
            () = started_stop.cancelled() => return,
            () = started.world_ready() => {}
        }
        if let Some(hub) = &started.management {
            hub.send("server/started", || None);
        }
    });
    let (beating, beat_stop) = (shared.clone(), stop.clone());
    tasks.spawn(async move {
        let Some(hub) = &beating.management else {
            return;
        };
        loop {
            let seconds = beating.live.heartbeat_seconds();
            let changed = hub.heartbeat_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let wait = u64::try_from(seconds).ok().filter(|seconds| *seconds > 0);
            tokio::select! {
                () = beat_stop.cancelled() => return,
                () = &mut changed => continue,
                () = async {
                    match wait {
                        Some(seconds) => tokio::time::sleep(Duration::from_secs(seconds)).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
            let state = local_status(&beating).await;
            hub.send("server/status", || Some(state));
        }
    });
}

/// 心跳用的服务器状态，不经世界线程：在线玩家取连接层的玩家表。
///
/// The server state for the heartbeat, without the world thread: online players come
/// from the connection layer's table.
async fn local_status(shared: &Shared) -> Value {
    let players: Vec<NameAndId> = shared
        .joined_profiles()
        .into_iter()
        .map(|(uuid, name)| NameAndId { uuid, name })
        .collect();
    rpc::server_state_json(shared.world_is_ready(), &players)
}

/// 一条管理连接：先认证再升级成 WebSocket，然后收请求、发回应和通知，直到对方关或关服。
/// 关服时先发 `server/stopping` 再关。
///
/// One management connection: authenticate, upgrade to WebSocket, then take requests and
/// send responses and notifications until the peer closes or the server stops. On stop,
/// `server/stopping` goes out before the close.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    peer: SocketAddr,
    shared: &Shared,
    stop: &CancellationToken,
) -> std::io::Result<()> {
    let Some(hub) = &shared.management else {
        return Ok(());
    };
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0; 4096];
    let request = loop {
        match ws::parse_request(&buffer) {
            Err(()) => return Ok(()),
            Ok(Some((request, used))) => {
                buffer.drain(..used);
                break request;
            }
            Ok(None) => {}
        }
        let read = tokio::select! {
            () = stop.cancelled() => return Ok(()),
            read = stream.read(&mut chunk) => read?,
        };
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let subprotocol = match ws::authenticate(
        &request,
        &hub.settings.secret,
        &hub.settings.allowed_origins,
    ) {
        ws::Auth::Allowed(subprotocol) => subprotocol,
        ws::Auth::Denied(reason) => {
            debug!(ip = %peer.ip(), reason, "Authentication rejected for management connection");
            stream.write_all(&ws::unauthorized(reason)).await?;
            return stream.shutdown().await;
        }
    };
    match ws::handshake(&request, subprotocol) {
        ws::Handshake::Upgrade(response) => stream.write_all(&response).await?,
        ws::Handshake::Refuse(response) => {
            stream.write_all(&response).await?;
            return stream.shutdown().await;
        }
        ws::Handshake::Close => return Ok(()),
    }
    info!("Management connection opened for {peer}");
    let mut notifications = hub.notifications.subscribe();
    let mut state = ws::Reassembly::default();
    let mut out = Vec::new();
    let result = async {
        loop {
            while let Some((frame, used)) = ws::next_frame(&buffer, &mut state) {
                buffer.drain(..used);
                match frame {
                    ws::Frame::Text(text) => {
                        if let Some(reply) = handle_text(shared, &text).await {
                            ws::encode(ws::TEXT, reply.as_bytes(), &mut out);
                        }
                    }
                    ws::Frame::Ping(payload) => ws::encode(ws::PONG, &payload, &mut out),
                    ws::Frame::Close => {
                        ws::encode(ws::CLOSE, &[], &mut out);
                        stream.write_all(&out).await?;
                        return Ok(());
                    }
                    ws::Frame::Fail(code) => {
                        ws::encode(ws::CLOSE, &code.to_be_bytes(), &mut out);
                        stream.write_all(&out).await?;
                        return Ok(());
                    }
                    ws::Frame::Skip => {}
                }
                if !out.is_empty() {
                    stream.write_all(&out).await?;
                    out.clear();
                }
            }
            tokio::select! {
                biased;
                () = stop.cancelled() => {
                    let text = rpc::notification("minecraft:notification/server/stopping", None);
                    ws::encode(ws::TEXT, text.as_bytes(), &mut out);
                    ws::encode(ws::CLOSE, &1001u16.to_be_bytes(), &mut out);
                    stream.write_all(&out).await?;
                    return Ok(());
                }
                notification = notifications.recv() => match notification {
                    Ok(text) => {
                        ws::encode(ws::TEXT, text.as_bytes(), &mut out);
                        stream.write_all(&out).await?;
                        out.clear();
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                },
                read = stream.read(&mut chunk) => {
                    let read = read?;
                    if read == 0 {
                        return Ok(());
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                }
            }
        }
    }
    .await;
    info!("Management connection closed for {peer}");
    result
}

/// 一条文本消息：对象是一个请求，数组是一批，其余是无效请求。JSON 解不开回解析错误。
///
/// One text message: an object is a request, an array a batch, anything else an invalid
/// request. Unparsable JSON answers a parse error.
async fn handle_text(shared: &Shared, text: &str) -> Option<String> {
    let invalid = || {
        rpc::error_response(
            Value::Null,
            &RpcError {
                kind: ErrorKind::InvalidRequest,
                data: None,
            },
        )
    };
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return Some(
                rpc::error_response(
                    Value::Null,
                    &RpcError {
                        kind: ErrorKind::Parse,
                        data: Some(error.to_string()),
                    },
                )
                .to_string(),
            );
        }
    };
    match value {
        Value::Object(object) => handle_object(shared, &object)
            .await
            .map(|reply| reply.to_string()),
        Value::Array(items) => {
            let mut replies = Vec::new();
            for item in &items {
                let reply = match item {
                    Value::Object(object) => handle_object(shared, object).await,
                    _ => Some(invalid()),
                };
                replies.extend(reply);
            }
            Some(Value::Array(replies).to_string())
        }
        _ => Some(invalid().to_string()),
    }
}

/// 官方 `Connection.handleJsonObject` 和 `handleIncomingRequest`：没有 `id` 的请求成功、
/// 失败都不回。
///
/// Vanilla `Connection.handleJsonObject` and `handleIncomingRequest`: a request without an
/// `id` gets no answer either way.
async fn handle_object(shared: &Shared, object: &serde_json::Map<String, Value>) -> Option<Value> {
    match rpc::classify(object) {
        rpc::Envelope::Reply(reply) => Some(reply),
        rpc::Envelope::Silent => None,
        rpc::Envelope::Request { id, method, params } => {
            let result = dispatch(shared, method, params).await;
            let id = id?.clone();
            Some(match result {
                Ok(value) => rpc::success_response(id, value),
                Err(error) => rpc::error_response(id, &error),
            })
        }
    }
}

async fn dispatch(
    shared: &Shared,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, RpcError> {
    let (name, method) = rpc::find(method)?;
    let param = rpc::take_param(name, params)?;
    match rpc::prepare(method, param)? {
        Prepared::Discover => Ok(rpc::discover()),
        Prepared::Local(setting, value) => local_setting(shared, setting, value.as_ref()),
        Prepared::World(call) => {
            let (sender, receiver) = oneshot::channel::<ManagementReply>();
            let internal = || RpcError {
                kind: ErrorKind::Internal,
                data: Some(
                    "Unknown error handling request - check server logs for stack trace".into(),
                ),
            };
            shared
                .inbox
                .send(Inbound::Management(
                    call,
                    Box::new(move |reply| {
                        let _ = sender.send(reply);
                    }),
                ))
                .map_err(|_| internal())?;
            let reply = receiver.await.map_err(|_| internal())?;
            rpc::reply_json(reply)
        }
    }
}

/// 连接层自己的设置：读、写、写回 `server.properties`，再按官方读回来。
///
/// The connection layer's own settings: read, write, persist to `server.properties`, then
/// read back as vanilla does.
fn local_setting(
    shared: &Shared,
    setting: LocalSetting,
    value: Option<&Value>,
) -> Result<Value, RpcError> {
    let live = &shared.live;
    if let Some(value) = value {
        let invalid = |message: String| RpcError {
            kind: ErrorKind::InvalidParams,
            data: Some(message),
        };
        match setting {
            LocalSetting::MaxPlayers => {
                let max = rpc::int(value).map_err(invalid)?;
                // 官方 `PlayerList.setMaxPlayers` 存 `int`；负数这里当 0。
                // Vanilla stores an `int`; a negative count is treated as 0 here.
                live.set_max_players(u32::try_from(max).unwrap_or(0));
                shared.store_property("max-players", live.max_players().to_string());
            }
            LocalSetting::Motd => {
                let motd = rpc::string(value).map_err(invalid)?;
                live.set_motd(&motd);
                shared.store_property("motd", motd);
            }
            LocalSetting::AcceptTransfers => {
                let accept = rpc::boolean(value).map_err(invalid)?;
                live.set_accepts_transfers(accept);
                shared.store_property("accepts-transfers", accept.to_string());
            }
            LocalSetting::StatusHeartbeatInterval => {
                let seconds = rpc::int(value).map_err(invalid)?;
                live.set_heartbeat_seconds(seconds);
                shared.store_property("status-heartbeat-interval", seconds.to_string());
                if let Some(hub) = &shared.management {
                    hub.heartbeat_changed();
                }
            }
            LocalSetting::HideOnlinePlayers => {
                let hide = rpc::boolean(value).map_err(invalid)?;
                live.set_hide_online_players(hide);
                shared.store_property("hide-online-players", hide.to_string());
            }
            LocalSetting::StatusReplies => {
                let enable = rpc::boolean(value).map_err(invalid)?;
                live.set_enable_status(enable);
                shared.store_property("enable-status", enable.to_string());
            }
        }
        shared.invalidate_status();
    }
    Ok(match setting {
        LocalSetting::MaxPlayers => json!(live.max_players()),
        LocalSetting::Motd => json!(&*live.motd()),
        LocalSetting::AcceptTransfers => json!(live.accepts_transfers()),
        LocalSetting::StatusHeartbeatInterval => json!(live.heartbeat_seconds()),
        LocalSetting::HideOnlinePlayers => json!(live.hide_online_players()),
        LocalSetting::StatusReplies => json!(live.enable_status()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(secret: &str, tls: Option<(&str, &str)>) -> ManagementSettings {
        ManagementSettings {
            host: "127.0.0.1".into(),
            port: 0,
            secret: secret.into(),
            tls: tls.map(|(keystore, password)| (keystore.into(), password.into())),
            allowed_origins: Vec::new(),
            heartbeat_seconds: 0,
        }
    }

    const SECRET: &str = "abcdefghijABCDEFGHIJ0123456789abcdefghij";

    #[test]
    fn bad_secrets_and_tls_setups_stop_the_start_with_the_vanilla_messages() {
        let error = Hub::new(settings("short", None)).err().unwrap();
        assert_eq!(
            error.to_string(),
            "Invalid management server secret, must be 40 alphanumeric characters"
        );
        let error = Hub::new(settings(SECRET, Some(("", "")))).err().unwrap();
        assert_eq!(
            error.to_string(),
            "Failed to configure TLS for the server management protocol: TLS is enabled but keystore is not configured"
        );
        let missing = std::env::temp_dir().join(format!("bamboo-no-keystore-{}", Uuid::new_v4()));
        let error = Hub::new(settings(SECRET, Some((missing.to_str().unwrap(), ""))))
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to configure TLS for the server management protocol: Supplied keystore is not a file or does not exist: '{}'",
                missing.display()
            )
        );
        let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut busy = settings(SECRET, None);
        busy.port = taken.local_addr().unwrap().port();
        assert!(matches!(
            Hub::new(busy),
            Err(ManagementStartError::Bind { .. })
        ));
        assert!(Hub::new(settings(SECRET, None)).is_ok());
    }

    #[test]
    fn secrets_must_be_forty_letters_or_digits() {
        assert!(valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghij"));
        assert!(!valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghi"));
        assert!(!valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghi-"));
    }
}
