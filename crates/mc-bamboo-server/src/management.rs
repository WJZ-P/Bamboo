//! 服务器管理接口的配置。 / Server management configuration.

use rand::{Rng, distributions::Alphanumeric, rngs::OsRng};

/// 管理接口的监听和认证参数。 / Listener and authentication settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ManagementConfig {
    /// 监听主机。 / Bind host.
    pub host: String,
    /// 端口，0 由系统分配。 / Port, zero for an ephemeral port.
    pub port: i32,
    /// 40 位字母数字密钥。 / Forty alphanumeric characters.
    pub secret: String,
    /// 允许用子协议认证的来源，逗号分隔。 / Comma-separated browser origins.
    pub allowed_origins: String,
    /// 是否启用 TLS。 / Require TLS.
    pub tls_enabled: bool,
    /// PKCS#12 密钥库路径。 / PKCS#12 identity path.
    pub keystore: String,
    /// 密钥库口令。 / Keystore password.
    pub keystore_password: String,
    /// 心跳秒数，非正数关闭。 / Heartbeat interval in seconds, disabled when nonpositive.
    pub heartbeat: i32,
}

impl Default for ManagementConfig {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 0,
            secret: OsRng
                .sample_iter(Alphanumeric)
                .take(40)
                .map(char::from)
                .collect(),
            allowed_origins: String::new(),
            tls_enabled: true,
            keystore: String::new(),
            keystore_password: String::new(),
            heartbeat: 0,
        }
    }
}

impl std::fmt::Debug for ManagementConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagementConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("allowed_origins", &self.allowed_origins)
            .field("tls_enabled", &self.tls_enabled)
            .field("keystore", &self.keystore)
            .field("heartbeat", &self.heartbeat)
            .finish_non_exhaustive()
    }
}

mod hub;
mod ws;
pub(crate) use hub::{Hub, invoke};
mod protocol;
#[cfg(test)]
mod tests;
mod websocket;
#[cfg(feature = "oracle-samples")]
pub use protocol::management_sample;

use crate::server::Shared;
use std::{io, path::Path, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    net::TcpListener,
    time::timeout,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use websocket::{DEADLINE, Event};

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
        port: i32,
        #[source]
        source: std::io::Error,
    },
}

/// 在服务端构造时就绑好的监听套接字和 TLS 配置，开服时交给监听任务。
///
/// The listener and TLS setup bound while constructing the server, handed to the accept
/// task at start.
pub(crate) struct Bound {
    listener: std::net::TcpListener,
    tls: Option<tokio_native_tls::TlsAcceptor>,
}

fn valid_secret(secret: &str) -> bool {
    secret.len() == 40 && secret.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Bound {
    pub(crate) fn new(
        settings: &ManagementConfig,
        base: &Path,
    ) -> Result<Self, ManagementStartError> {
        let tls = websocket::security(settings, base)?;
        let bind = |source| ManagementStartError::Bind {
            host: settings.host.clone(),
            port: settings.port,
            source,
        };
        let port = u16::try_from(settings.port)
            .map_err(|_| bind(io::Error::other("invalid management port")))?;
        let listener = std::net::TcpListener::bind((settings.host.as_str(), port)).map_err(bind)?;
        listener.set_nonblocking(true).map_err(bind)?;
        Ok(Self { listener, tls })
    }
}

pub(crate) async fn start(
    shared: &Arc<Shared>,
    tasks: &TaskTracker,
    stop: CancellationToken,
) -> io::Result<()> {
    let (Some(config), Some(hub)) = (shared.config.management.as_deref(), &shared.management)
    else {
        return Ok(());
    };
    let Bound { listener, tls } = hub
        .bound
        .lock()
        .map_err(|_| io::Error::other("management listener unavailable"))?
        .take()
        .ok_or_else(|| io::Error::other("management listener already started"))?;
    let listener = TcpListener::from_std(listener)?;
    tracing::info!(address=%listener.local_addr()?,tls=tls.is_some(),"management listener ready");
    hub.start(shared, config, tasks, stop.clone());
    let shared = shared.clone();
    let clients = tasks.clone();
    let slots = Arc::new(tokio::sync::Semaphore::new(
        shared.config.max_pre_play_connections,
    ));
    tasks.spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                ()=stop.cancelled()=>return,
                a=listener.accept()=>a,
            };
            let Ok((stream, _)) = accepted else { return };
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let shared = shared.clone();
            let tls = tls.clone();
            let stop = stop.clone();
            clients.spawn(async move {
                let _permit = permit;
                let client = async {
                    if let Some(tls) = tls {
                        let stream = timeout(DEADLINE, tls.accept(stream))
                            .await?
                            .map_err(io::Error::other)?;
                        serve(stream, &shared).await
                    } else {
                        serve(stream, &shared).await
                    }
                };
                tokio::select! {
                    ()=stop.cancelled()=>(),
                    _=client=>(),
                }
            });
        }
    });
    Ok(())
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, shared: &Shared) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let Some(config) = shared.config.management.as_deref() else {
        return Ok(());
    };
    timeout(DEADLINE, websocket::upgrade(&mut stream, config)).await??;
    let Some(hub) = &shared.management else {
        return Ok(());
    };
    let mut notices = hub.subscribe();
    let (mut input, mut output) = tokio::io::split(stream);
    let mut reader = websocket::Reader::default();
    loop {
        // 收到通知时保留正在读取的帧，避免丢失半个帧头。
        // Keep a partial frame alive across notification writes.
        let read = reader.read(&mut input);
        tokio::pin!(read);
        let event = loop {
            tokio::select! {
                biased;
                notice=notices.recv()=>match notice {
                    Ok(body)=>websocket::write(&mut output,ws::TEXT,body.as_bytes()).await?,
                    Err(_)=>return Ok(()),
                },
                frame=&mut read=>break frame?,
            }
        };
        match event {
            Event::Close(bytes) => return websocket::write(&mut output, ws::CLOSE, &bytes).await,
            Event::Ping(bytes) => websocket::write(&mut output, ws::PONG, &bytes).await?,
            Event::Text(text) => {
                if let Some(reply) = protocol::respond(hub.ready(), &text, |name, arg| {
                    hub::invoke(shared, name, arg)
                })
                .await
                {
                    websocket::write(&mut output, ws::TEXT, reply.as_bytes()).await?;
                }
            }
        }
    }
}
