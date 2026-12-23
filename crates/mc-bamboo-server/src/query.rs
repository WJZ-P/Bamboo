//! GameSpy4 的握手、基本状态和完整状态。
//! GameSpy4 handshakes, basic status and full status.

use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};

use rand::Rng;
use tokio::{
    net::UdpSocket,
    time::{Instant, MissedTickBehavior, interval_at},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::warn;

use crate::{GAME_VERSION, server::Shared};

const SWEEP: Duration = Duration::from_secs(30);
const CACHE_TIME: Duration = Duration::from_secs(5);

pub(crate) async fn start(
    game: SocketAddr,
    shared: Arc<Shared>,
    tasks: &TaskTracker,
    stop: CancellationToken,
) {
    let port = shared.config.query_port;
    let Ok(port @ 1..) = u16::try_from(port) else {
        warn!(port, "invalid query port");
        return;
    };
    let socket = match UdpSocket::bind(SocketAddr::new(game.ip(), port)).await {
        Ok(socket) => socket,
        Err(error) => {
            warn!(%error, port, "could not bind query socket");
            return;
        }
    };
    tasks.spawn(async move {
        tokio::select! {
            () = stop.cancelled() => (),
            () = serve(socket, game, &shared) => (),
        }
    });
}

async fn host_ip(game: SocketAddr, configured: &str) -> String {
    if !configured.is_empty() && configured != "0.0.0.0" {
        return configured.to_owned();
    }
    if !game.ip().is_unspecified() {
        return game.ip().to_string();
    }
    if let Ok(host) = sysinfo::System::host_name()
        && let Ok(mut ips) = tokio::net::lookup_host((host.as_str(), 0)).await
        && let Some(address) = ips.next()
    {
        return address.ip().to_string();
    }
    game.ip().to_string()
}

async fn serve(socket: UdpSocket, game: SocketAddr, shared: &Shared) {
    let host = host_ip(game, &shared.config.query_host).await;
    let map = shared.config.level_name.as_str();
    let mut challenges = HashMap::new();
    // 官方以 Date.getTime() 签发、以 Util.getMillis()（单调时钟）清扫。统一时钟，
    // 使旧令牌过期，并及时释放来源记录。
    // Vanilla issues against Date.getTime() but sweeps against monotonic Util.getMillis().
    // A single monotonic clock expires old tokens and releases their address records.
    let mut sweep = interval_at(Instant::now() + SWEEP, SWEEP);
    sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut cache = None;
    let mut packet = [0; 1460];
    let mut reply = Vec::new();
    loop {
        let (len, peer) = tokio::select! {
            biased;
            _ = sweep.tick() => { challenges.clear(); continue; }
            received = socket.recv_from(&mut packet) => match received {
                Ok(data) => data,
                Err(error) => { warn!(%error, "query receive failed"); return; }
            },
        };
        let [0xfe, 0xfd, kind, a, b, c, d, rest @ ..] = &packet[..len] else {
            continue;
        };
        reply.clear();
        let ident = [*a, *b, *c, *d];
        let bytes: &[u8] = match *kind {
            9 => {
                let token = rand::thread_rng().gen_range(0..1i32 << 24);
                challenges.insert(peer, (token, ident));
                reply.push(9);
                reply.extend_from_slice(String::from_utf8_lossy(&ident).as_bytes());
                string(&mut reply, &token.to_string());
                &reply
            }
            0 => {
                let Some(&(token, original_id)) = challenges.get(&peer) else {
                    continue;
                };
                if !rest.starts_with(&token.to_be_bytes()) {
                    continue;
                }
                if len == 15 {
                    let now = Instant::now();
                    if cache
                        .as_ref()
                        .is_none_or(|(built, _)| now - *built >= CACHE_TIME)
                    {
                        let names = shared.query_names();
                        cache = Some((now, full(shared, &names, map, game.port(), &host)));
                    }
                    let bytes = &mut cache.as_mut().expect("已填入完整状态缓存").1;
                    bytes[1..5].copy_from_slice(&original_id);
                    bytes
                } else {
                    reply.push(0);
                    reply.extend_from_slice(&original_id);
                    shared.current(|config| {
                        for field in [
                            &config.motd,
                            "SMP",
                            map,
                            &shared.query_count().to_string(),
                            &config.max_players.max(0).to_string(),
                        ] {
                            string(&mut reply, field);
                        }
                    });
                    reply.extend(game.port().to_le_bytes());
                    string(&mut reply, &host);
                    &reply
                }
            }
            _ => continue,
        };
        let _ = socket.send_to(bytes, peer).await;
    }
}

fn string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(value.as_bytes());
    out.push(0);
}

fn full(shared: &Shared, names: &[String], map: &str, port: u16, host: &str) -> Vec<u8> {
    let mut out = b"\0\0\0\0\0splitnum\0\x80\0".to_vec();
    shared.current(|config| {
        for (key, value) in [
            ("hostname", config.motd.as_str()),
            ("gametype", "SMP"),
            ("game_id", "MINECRAFT"),
            ("version", GAME_VERSION),
            ("plugins", ""),
            ("map", map),
            ("numplayers", &names.len().to_string()),
            ("maxplayers", &config.max_players.max(0).to_string()),
            ("hostport", &port.to_string()),
            ("hostip", host),
        ] {
            string(&mut out, key);
            string(&mut out, value);
        }
    });
    out.extend_from_slice(b"\0\x01player_\0\0");
    for name in names {
        string(&mut out, name);
    }
    out.push(0);
    out
}
