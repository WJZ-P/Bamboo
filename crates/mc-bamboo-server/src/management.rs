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

mod protocol;
#[cfg(test)]
mod tests;
mod websocket;
#[cfg(feature = "oracle-samples")]
pub use protocol::management_discovery;

use crate::server::Shared;
use std::{io, path::Path, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    net::TcpListener,
    time::timeout,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use websocket::{DEADLINE, Event};

pub(crate) async fn start(
    shared: &Arc<Shared>,
    tasks: &TaskTracker,
    stop: CancellationToken,
) -> io::Result<()> {
    let Some(config) = shared.config.management.as_deref() else {
        return Ok(());
    };
    let base = shared
        .config
        .properties_directory
        .as_deref()
        .unwrap_or(Path::new("."));
    let tls = websocket::security(config, base)?;
    let port =
        u16::try_from(config.port).map_err(|_| io::Error::other("invalid management port"))?;
    let listener = TcpListener::bind((config.host.as_str(), port)).await?;
    tracing::info!(address=%listener.local_addr()?,tls=tls.is_some(),"management listener ready");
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
    let mut reader = websocket::Reader::default();
    loop {
        match reader.read(&mut stream).await? {
            Event::Close(bytes) => return websocket::write(&mut stream, 8, &bytes).await,
            Event::Ping(bytes) => websocket::write(&mut stream, 10, &bytes).await?,
            Event::Text(text) => {
                if let Some(reply) = protocol::respond(&text, |name, _| async move {
                    Err(format!(
                        "Method cannot be dispatched pre server initialization: {name}"
                    ))
                })
                .await
                {
                    websocket::write(&mut stream, 1, reply.as_bytes()).await?;
                }
            }
        }
    }
}
