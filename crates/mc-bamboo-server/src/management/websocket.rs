//! 管理接口只交换文本消息。 / Management transports text messages only.

use super::{ManagementConfig, ManagementStartError, ws};
use std::{io, path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_native_tls::TlsAcceptor;

pub(super) const DEADLINE: Duration = Duration::from_secs(10);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) fn security(
    config: &ManagementConfig,
    base: &Path,
) -> Result<Option<TlsAcceptor>, ManagementStartError> {
    use ManagementStartError::{InvalidSecret, Tls};
    if !super::valid_secret(&config.secret) {
        return Err(InvalidSecret);
    }
    if !config.tls_enabled {
        return Ok(None);
    }
    if config.keystore.is_empty() {
        return Err(Tls("TLS is enabled but keystore is not configured".into()));
    }
    let path = base.join(&config.keystore);
    if !path.is_file() {
        return Err(Tls(format!(
            "Supplied keystore is not a file or does not exist: '{}'",
            path.display()
        )));
    }
    let password = std::env::var("MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD")
        .unwrap_or_else(|_| config.keystore_password.clone());
    let data = std::fs::read(path).map_err(|e| Tls(e.to_string()))?;
    let identity =
        native_tls::Identity::from_pkcs12(&data, &password).map_err(|e| Tls(e.to_string()))?;
    Ok(Some(
        native_tls::TlsAcceptor::new(identity)
            .map_err(|e| Tls(e.to_string()))?
            .into(),
    ))
}

pub(super) async fn upgrade<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut S,
    config: &ManagementConfig,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= ws::MAX_HEAD {
            return Err(invalid("HTTP header too large"));
        }
        bytes.push(socket.read_u8().await?);
    }
    let request = ws::parse_request(&bytes)
        .ok()
        .flatten()
        .ok_or_else(|| invalid("invalid WebSocket upgrade"))?
        .0;
    let origins: Vec<_> = config
        .allowed_origins
        .split(',')
        .map(str::to_owned)
        .collect();
    let reply = match ws::authenticate(&request, &config.secret, &origins) {
        ws::Auth::Allowed(protocol) => ws::handshake(&request, protocol),
        ws::Auth::Denied(reason) => ws::Handshake::Refuse(ws::unauthorized(reason)),
    };
    match reply {
        ws::Handshake::Upgrade(head) => socket.write_all(&head).await,
        ws::Handshake::Refuse(head) => {
            socket.write_all(&head).await?;
            Err(invalid("upgrade refused"))
        }
        ws::Handshake::Close => Err(invalid("invalid WebSocket target")),
    }
}

pub(super) enum Event {
    Text(String),
    Ping(Vec<u8>),
    Close(Vec<u8>),
}

#[derive(Default)]
pub(super) struct Reader {
    input: bytes::BytesMut,
    state: ws::Reassembly,
}

impl Reader {
    pub(super) async fn read(
        &mut self,
        socket: &mut (impl AsyncRead + Unpin),
    ) -> io::Result<Event> {
        use bytes::Buf;
        loop {
            if let Some((frame, len)) = ws::next_frame(&self.input, &mut self.state) {
                self.input.advance(len);
                return match frame {
                    ws::Frame::Skip => continue,
                    ws::Frame::Ping(v) => Ok(Event::Ping(v)),
                    ws::Frame::Close(v) => Ok(Event::Close(v)),
                    ws::Frame::Text(v) => Ok(Event::Text(v)),
                    ws::Frame::Fail(code) => Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("WebSocket close {code}"),
                    )),
                };
            }
            if socket.read_buf(&mut self.input).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

pub(super) async fn write(
    socket: &mut (impl AsyncWrite + Unpin),
    op: u8,
    body: &[u8],
) -> io::Result<()> {
    tokio::time::timeout(DEADLINE, async {
        let mut bytes = Vec::with_capacity(10 + body.len());
        ws::encode(op, body, &mut bytes);
        socket.write_all(&bytes).await
    })
    .await?
}
