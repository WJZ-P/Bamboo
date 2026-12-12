//! 管理接口只交换文本消息。 / Management transports text messages only.

use super::ManagementConfig;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha1::{Digest, Sha1};
use std::{io, path::Path, time::Duration};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_native_tls::TlsAcceptor;

const MAX_MESSAGE: usize = 65536;
pub(super) const DEADLINE: Duration = Duration::from_secs(10);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) fn security(config: &ManagementConfig, base: &Path) -> io::Result<Option<TlsAcceptor>> {
    if config.secret.len() != 40 || !config.secret.bytes().all(|ch| ch.is_ascii_alphanumeric()) {
        return Err(invalid(
            "management secret must contain 40 alphanumeric characters",
        ));
    }
    if !config.tls_enabled {
        return Ok(None);
    }
    if config.keystore.is_empty() {
        return Err(invalid("management TLS requires a PKCS#12 keystore"));
    }
    let password = std::env::var("MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD")
        .unwrap_or_else(|_| config.keystore_password.clone());
    let identity =
        native_tls::Identity::from_pkcs12(&std::fs::read(base.join(&config.keystore))?, &password)
            .map_err(io::Error::other)?;
    Ok(Some(
        native_tls::TlsAcceptor::new(identity)
            .map_err(io::Error::other)?
            .into(),
    ))
}

fn authenticate<'a>(
    config: &ManagementConfig,
    header: impl Fn(&str) -> Option<&'a str>,
) -> Result<bool, &'static str> {
    let (key, protocol) =
        if let Some(key) = header("Authorization").and_then(|v| v.strip_prefix("Bearer ")) {
            (key, false)
        } else if let Some(key) =
            header("Sec-WebSocket-Protocol").and_then(|v| v.strip_prefix("minecraft-v1,"))
        {
            let origin = header("Origin").unwrap_or_default();
            if origin.is_empty() || !config.allowed_origins.split(',').any(|v| v == origin) {
                return Err("Origin Not Allowed");
            }
            (key, true)
        } else {
            return Err("Missing API key");
        };
    if !bool::from(key.trim().as_bytes().ct_eq(config.secret.as_bytes())) {
        return Err("Invalid API key");
    }
    Ok(protocol)
}

pub(super) async fn upgrade<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut S,
    config: &ManagementConfig,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= 8192 {
            return Err(invalid("HTTP header too large"));
        }
        bytes.push(socket.read_u8().await?);
    }
    let mut lines = std::str::from_utf8(&bytes)
        .map_err(|_| invalid("HTTP encoding"))?
        .split("\r\n");
    if lines.next() != Some("GET / HTTP/1.1") {
        return Err(invalid("invalid WebSocket target"));
    }
    let header = |name: &str| {
        lines
            .clone()
            .filter_map(|l| l.split_once(':'))
            .find_map(|(k, v)| k.eq_ignore_ascii_case(name).then(|| v.trim()))
    };
    let protocol = match authenticate(config, header) {
        Ok(true) => "Sec-WebSocket-Protocol: minecraft-v1\r\n",
        Ok(false) => "",
        Err(reason) => {
            let body = format!(r#"{{"error":"Unauthorized","message":"{reason}"}}"#);
            socket.write_all(format!("HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await?;
            return Err(invalid(reason));
        }
    };
    let key = header("Sec-WebSocket-Key").unwrap_or_default();
    if !header("Upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
        || !header("Connection").is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
        })
        || header("Sec-WebSocket-Version") != Some("13")
        || !STANDARD.decode(key).is_ok_and(|v| v.len() == 16)
    {
        return Err(invalid("invalid WebSocket upgrade"));
    }
    let digest = Sha1::new()
        .chain_update(key)
        .chain_update("258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
        .finalize();
    let accept = STANDARD.encode(digest);
    socket.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{protocol}\r\n").as_bytes()).await
}

pub(super) enum Event {
    Text(String),
    Ping(Vec<u8>),
    Close(Vec<u8>),
}

#[derive(Default)]
pub(super) struct Reader {
    fragments: Option<Vec<u8>>,
}

impl Reader {
    pub(super) async fn read(
        &mut self,
        socket: &mut (impl AsyncRead + Unpin),
    ) -> io::Result<Event> {
        loop {
            let flags = socket.read_u8().await?;
            let op = flags & 15;
            let last = flags & 128 != 0;
            let len = socket.read_u8().await?;
            if flags & 0x70 != 0 || len & 128 == 0 || (op >= 8 && (!last || len & 127 > 125)) {
                return Err(invalid("invalid WebSocket flags"));
            }
            let n = match len & 127 {
                126 => u64::from(socket.read_u16().await?),
                127 => socket.read_u64().await?,
                x => u64::from(x),
            };
            if n > MAX_MESSAGE as u64 || (len == 254 && n < 126) || (len == 255 && n < 65536) {
                return Err(invalid("invalid WebSocket length"));
            }
            let mut mask = [0; 4];
            socket.read_exact(&mut mask).await?;
            let mut body = vec![0; n as usize];
            socket.read_exact(&mut body).await?;
            for (i, byte) in body.iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
            match op {
                8 if n != 1 => {
                    if let Some(reason) = body.get(2..) {
                        std::str::from_utf8(reason).map_err(|_| invalid("invalid close reason"))?;
                    }
                    return Ok(Event::Close(body));
                }
                9 => return Ok(Event::Ping(body)),
                10 => continue,
                0 if self.fragments.is_some() => {
                    let mut prev = self.fragments.take().unwrap_or_default();
                    if prev.len() + body.len() > MAX_MESSAGE {
                        return Err(invalid("WebSocket message too large"));
                    }
                    prev.extend_from_slice(&body);
                    body = prev;
                }
                1 if self.fragments.is_none() => {}
                _ => return Err(invalid("unexpected WebSocket frame")),
            }
            if last {
                return String::from_utf8(body)
                    .map(Event::Text)
                    .map_err(|_| invalid("invalid WebSocket text"));
            }
            self.fragments = Some(body);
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
        bytes.push(128 | op);
        match body.len() {
            n @ 0..=125 => bytes.push(n as u8),
            n @ 126..=65535 => {
                bytes.push(126);
                bytes.extend((n as u16).to_be_bytes());
            }
            n => {
                bytes.push(127);
                bytes.extend((n as u64).to_be_bytes());
            }
        }
        bytes.extend_from_slice(body);
        socket.write_all(&bytes).await
    })
    .await?
}
