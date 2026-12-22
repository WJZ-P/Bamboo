//! 模拟一条互联网连接：给定往返时延和下行带宽，夹在假玩家和服务端之间。
//!
//! 模型只有三样东西：往返时延、瓶颈带宽、TCP 发送窗口（慢启动从 10 个报文段开始，每收到
//! 一份确认就长一份，上限是「带宽 × 时延」再加 100 ms 的路由器队列；空闲一阵之后回到
//! 起点，和 Linux 缺省一样）。不模拟丢包。窗口满了就不再从服务端的 socket 读，服务端看到
//! 的就是写不动。
//!
//! A simulated internet connection between a bot and the server: a round trip time, a
//! downstream bandwidth and a TCP congestion window (slow start from 10 segments, growing by
//! what is acknowledged, capped at the bandwidth-delay product plus 100 ms of router queue,
//! back to the start after an idle spell as on Linux). No loss. When the window is full
//! nothing more is read from the server's socket, so the server sees a blocked write.

use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpSocket,
};

/// 初始窗口：10 个 1460 字节的报文段。
const INITIAL_WINDOW: f64 = 14_600.0;
/// 没有带宽限制时窗口的上限，等于 Linux 缺省的最大发送缓冲。
const UNLIMITED_WINDOW: f64 = 4.0 * 1024.0 * 1024.0;
/// 瓶颈前面的路由器队列能装多久的数据。
const ROUTER_QUEUE: Duration = Duration::from_millis(100);
/// 一次从服务端读多少。小一点，交付时刻才细。
const SEGMENT: usize = 4 * 1024;
/// 假玩家一侧的接收缓冲。
const RECEIVE_BUFFER: usize = 4 * 1024 * 1024;

pub type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub type Writer = Box<dyn AsyncWrite + Send + Unpin>;

#[derive(Debug, Clone, Copy, Default)]
pub struct LinkSpec {
    pub rtt: Duration,
    /// 下行每秒字节数；0 表示不限。
    pub bytes_per_second: f64,
}

impl LinkSpec {
    fn is_direct(self) -> bool {
        self.rtt.is_zero() && self.bytes_per_second <= 0.0
    }

    fn transmission(self, len: usize) -> Duration {
        if self.bytes_per_second <= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(len as f64 / self.bytes_per_second)
        }
    }

    fn max_window(self) -> f64 {
        if self.bytes_per_second <= 0.0 {
            return UNLIMITED_WINDOW;
        }
        ((self.rtt + ROUTER_QUEUE).as_secs_f64() * self.bytes_per_second)
            .clamp(INITIAL_WINDOW * 2.0, UNLIMITED_WINDOW)
    }
}

/// 连上服务端，返回假玩家一侧的读写两半。建立连接也要一个往返。
pub async fn connect(addr: &str, spec: LinkSpec) -> io::Result<(Reader, Writer)> {
    let target = tokio::net::lookup_host(addr)
        .await?
        .next()
        .ok_or_else(|| io::Error::other("address resolves to nothing"))?;
    let socket = if target.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    if !spec.is_direct() {
        // 代理自己不要替客户端攒数据。
        socket.set_recv_buffer_size(64 * 1024)?;
    }
    let stream = socket.connect(target).await?;
    stream.set_nodelay(true)?;
    let (from_server, to_server) = stream.into_split();
    if spec.is_direct() {
        return Ok((Box::new(from_server), Box::new(to_server)));
    }
    tokio::time::sleep(spec.rtt).await;
    let (client, link) = tokio::io::duplex(RECEIVE_BUFFER);
    let (client_read, client_write) = tokio::io::split(client);
    let (link_read, link_write) = tokio::io::split(link);
    tokio::spawn(downstream(from_server, link_write, spec));
    tokio::spawn(upstream(link_read, to_server, spec.rtt / 2));
    Ok((Box::new(client_read), Box::new(client_write)))
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// 上行只有时延：客户端发的包很小。
async fn upstream(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    delay: Duration,
) {
    let mut waiting: VecDeque<(Instant, Vec<u8>)> = VecDeque::new();
    let mut buffer = vec![0; SEGMENT];
    loop {
        let due = waiting.front().map(|(at, _)| *at);
        tokio::select! {
            biased;
            () = sleep_until(due), if due.is_some() => {
                let (_, bytes) = waiting.pop_front().expect("just checked");
                if to.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            read = from.read(&mut buffer) => match read {
                Ok(0) | Err(_) => return,
                Ok(len) => waiting.push_back((Instant::now() + delay, buffer[..len].to_vec())),
            },
        }
    }
}

async fn downstream(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    spec: LinkSpec,
) {
    let one_way = spec.rtt / 2;
    let max_window = spec.max_window();
    let idle_reset = (spec.rtt * 2).max(Duration::from_millis(200));
    let mut arriving: VecDeque<(Instant, Vec<u8>)> = VecDeque::new();
    let mut acks: VecDeque<(Instant, usize)> = VecDeque::new();
    let mut window = INITIAL_WINDOW;
    let mut in_flight = 0_usize;
    let mut last_send = Instant::now();
    let mut link_free = Instant::now();
    let mut buffer = vec![0; SEGMENT];
    let mut closed = false;
    loop {
        let now = Instant::now();
        while acks.front().is_some_and(|(at, _)| *at <= now) {
            let (_, len) = acks.pop_front().expect("just checked");
            // 只有窗口真的用上了一半以上才长（Linux `tcp_is_cwnd_limited`）。
            if (in_flight as f64) * 2.0 >= window {
                window = (window + len as f64).min(max_window);
            }
            in_flight -= len;
        }
        while arriving.front().is_some_and(|(at, _)| *at <= now) {
            let (_, bytes) = arriving.pop_front().expect("just checked");
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
        if closed && arriving.is_empty() {
            return;
        }
        let next = [
            acks.front().map(|(at, _)| *at),
            arriving.front().map(|(at, _)| *at),
        ]
        .into_iter()
        .flatten()
        .min();
        let room = (window as usize).saturating_sub(in_flight);
        tokio::select! {
            biased;
            () = sleep_until(next), if next.is_some() => {}
            read = from.read(&mut buffer[..room.min(SEGMENT)]), if room > 0 && !closed => match read {
                Ok(0) | Err(_) => closed = true,
                Ok(len) => {
                    let now = Instant::now();
                    if in_flight == 0 && now - last_send > idle_reset {
                        window = window.min(INITIAL_WINDOW);
                    }
                    last_send = now;
                    in_flight += len;
                    link_free = link_free.max(now) + spec.transmission(len);
                    let arrival = link_free + one_way;
                    arriving.push_back((arrival, buffer[..len].to_vec()));
                    acks.push_back((arrival + one_way, len));
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn the_link_adds_its_delay_and_paces_to_its_bandwidth() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let sent: Vec<u8> = (0..100_000_u32).map(|n| n as u8).collect();
        let expected = sent.clone();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            socket.write_all(&sent).await.unwrap();
        });
        let spec = LinkSpec {
            rtt: Duration::from_millis(40),
            bytes_per_second: 1_000_000.0,
        };
        let (mut read, mut write) = connect(&addr, spec).await.unwrap();
        let began = Instant::now();
        write.write_all(&[1]).await.unwrap();
        let mut got = vec![0; expected.len()];
        read.read_exact(&mut got).await.unwrap();
        assert_eq!(got, expected);
        // 100 KB 走 1 MB/s 要 100 ms，再加一个往返；慢启动只会更久。
        assert!(began.elapsed() >= Duration::from_millis(139));
    }
}
