//! 远程控制台。连接任务只负责认证及收发，命令在主控执行。
//! Remote console connections authenticate and exchange packets; the master runs commands.

use crate::server::Shared;
use mc_bamboo_game::Inbound;
use std::{io, net::SocketAddr, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::warn;

pub(crate) async fn start(
    game: SocketAddr,
    shared: Arc<Shared>,
    tasks: &TaskTracker,
    stop: CancellationToken,
) {
    let port = shared.config.rcon_port;
    let Ok(port @ 1..) = u16::try_from(port) else {
        warn!(port, "invalid remote console port");
        return;
    };
    if shared.config.rcon_password.is_empty() {
        warn!("remote console requires a password");
        return;
    }
    let listener = match TcpListener::bind(SocketAddr::new(game.ip(), port)).await {
        Ok(listener) => listener,
        Err(error) => {
            warn!(%error, port, "could not bind remote console socket");
            return;
        }
    };
    let clients = tasks.clone();
    tasks.spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                () = stop.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, _)) = accepted else { return };
            let shared = shared.clone();
            let stop = stop.clone();
            clients.spawn(async move {
                tokio::select! {
                    () = stop.cancelled() => (),
                    _ = serve(stream, &shared) => (),
                }
            });
        }
    });
}

async fn serve(mut socket: TcpStream, shared: &Shared) -> io::Result<()> {
    let mut authed = false;
    let mut packet = [0; 1460];
    loop {
        let n = socket.read(&mut packet).await?;
        let bytes = &packet[..n];
        if n < 10
            || i32::from_le_bytes(bytes[..4].try_into().expect("长度已检查")) != (n - 4) as i32
        {
            return Ok(());
        }
        let id = i32::from_le_bytes(bytes[4..8].try_into().expect("帧头已检查"));
        let kind = i32::from_le_bytes(packet[8..12].try_into().expect("帧头已检查"));
        if n <= 12 && (kind == 3 || (kind == 2 && authed)) {
            return Ok(());
        }
        let body = bytes.get(12..n - 1).unwrap_or_default();
        let text = String::from_utf8_lossy(body.split(|b| *b == 0).next().unwrap_or_default());
        match kind {
            3 => {
                authed = !text.is_empty() && text == shared.config.rcon_password;
                send(&mut socket, if authed { id } else { -1 }, 2, b"").await?;
            }
            2 if authed => {
                let (tx, rx) = oneshot::channel();
                let command = Inbound::RconCommand(
                    text.into_owned(),
                    Box::new(move |out| {
                        let _ = tx.send(out);
                    }),
                );
                if shared.inbox.send(command).is_err() {
                    return Ok(());
                }
                let Ok(output) = rx.await else { return Ok(()) };
                response(&mut socket, id, &output).await?;
            }
            2 => send(&mut socket, -1, 2, b"").await?,
            _ => response(&mut socket, id, &format!("Unknown request {kind:x}")).await?,
        }
    }
}

async fn send(socket: &mut TcpStream, id: i32, kind: i32, body: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(14 + body.len());
    frame.extend(((10 + body.len()) as i32).to_le_bytes());
    frame.extend(id.to_le_bytes());
    frame.extend(kind.to_le_bytes());
    frame.extend_from_slice(body);
    frame.extend([0, 0]);
    tokio::time::timeout(std::time::Duration::from_secs(30), socket.write_all(&frame)).await?
}

async fn response(socket: &mut TcpStream, id: i32, text: &str) -> io::Result<()> {
    // 4096 指 UTF-16 码元。边界拆开的代理项在每个分片里分别编码成问号。
    // The limit counts UTF-16 units; a split surrogate encodes as '?' in each fragment.
    if text.len() <= 4096 {
        return send(socket, id, 0, text.as_bytes()).await;
    }
    let mut units = text.encode_utf16();
    let mut block = Vec::with_capacity(4096);
    loop {
        block.clear();
        block.extend(units.by_ref().take(4096));
        if block.is_empty() {
            return Ok(());
        }
        let body: String = char::decode_utf16(block.iter().copied())
            .map(|ch| ch.unwrap_or('?'))
            .collect();
        send(socket, id, 0, body.as_bytes()).await?;
    }
}
