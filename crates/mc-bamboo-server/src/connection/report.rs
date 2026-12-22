//! 日志里说清谁没进来、谁掉了线、为什么。
//!
//! 写法照官方 `ServerLoginPacketListenerImpl`：拒绝是 `Disconnecting 名字 (/地址): 原因`，断开是
//! `名字 (/地址) lost connection: 原因`，名字还没报来时只有地址。原因是玩家看到的那句的英文。
//!
//! 公网上的端口天天有扫描器来敲门，所以进游戏之前的这些行有限额：每个来源 [`PER_SOURCE`] 条，
//! 全部加起来 [`PER_WINDOW`] 条，每 [`WINDOW`] 重新算。来源表也就最多 [`PER_WINDOW`] 项。
//!
//! Says in the log who could not join or lost the connection, and why.
//!
//! The wording follows vanilla `ServerLoginPacketListenerImpl`: `Disconnecting name (/address):
//! reason` for refusals, `name (/address) lost connection: reason` otherwise, with just the
//! address before a name is known. The reason is the English form of what the player sees.
//!
//! Scanners knock on public ports all day, so these lines are limited before play: [`PER_SOURCE`]
//! per source and [`PER_WINDOW`] in total, counted afresh every [`WINDOW`]. That also bounds the
//! table of sources to [`PER_WINDOW`] entries.

use std::{
    collections::HashMap,
    fmt,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use mc_bamboo_nbt::Tag;
use tokio::time::Instant;
use tracing::{debug, info};

use crate::server::Shared;

const WINDOW: Duration = Duration::from_secs(5 * 60);
const PER_SOURCE: usize = 20;
const PER_WINDOW: usize = 100;

/// 限额用完的那一条后面补的话。 / Appended to the line that uses up a limit.
const LAST_LINE: &str = " (more failed connections are not logged for up to 5 minutes)";

/// 进游戏之前的连接日志的限额。 / The limits on log lines about connections before play.
#[derive(Default)]
pub(crate) struct ReportLimit(Mutex<Window>);

#[derive(Default)]
struct Window {
    started: Option<Instant>,
    lines: usize,
    sources: HashMap<IpAddr, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Shown,
    /// 照常记，但这是最后一条。 / Logged, but the last one.
    Last,
    Hidden,
}

impl ReportLimit {
    fn take(&self, source: IpAddr, now: Instant) -> Line {
        let mut window = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if window
            .started
            .is_none_or(|started| now.saturating_duration_since(started) >= WINDOW)
        {
            *window = Window {
                started: Some(now),
                ..Window::default()
            };
        }
        if window.lines >= PER_WINDOW {
            return Line::Hidden;
        }
        let lines = window.sources.entry(source_key(source)).or_default();
        if *lines >= PER_SOURCE {
            return Line::Hidden;
        }
        *lines += 1;
        let source_full = *lines == PER_SOURCE;
        window.lines += 1;
        if source_full || window.lines == PER_WINDOW {
            Line::Last
        } else {
            Line::Shown
        }
    }
}

/// 一家人的 IPv6 地址随便换，按前 64 位算同一个来源。
///
/// One customer can use any address in an IPv6 /64, so that counts as one source.
fn source_key(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => IpAddr::V6(Ipv6Addr::from_bits(address.to_bits() >> 64 << 64)),
        address => address,
    }
}

/// 连着的这一位：日志里怎么称呼，算哪个来源。
///
/// Whoever is connected: what the log calls them and which source they count as.
pub(crate) struct Visitor {
    address: SocketAddr,
    log_ips: bool,
    name: Option<String>,
}

impl Visitor {
    pub(crate) fn new(address: SocketAddr, log_ips: bool) -> Self {
        Self {
            address: SocketAddr::new(address.ip().to_canonical(), address.port()),
            log_ips,
            name: None,
        }
    }

    /// 客户端报来的名字。不合规的可能带换行和控制字符，转义后才能进日志。
    ///
    /// The name the client sent. An invalid one may hold line breaks and control characters,
    /// which are escaped for the log.
    pub(super) fn named(&mut self, name: &str) {
        let mut shown = String::with_capacity(name.len());
        for c in name.chars() {
            if c == ' ' || c.is_ascii_graphic() || c.is_alphanumeric() {
                shown.push(c);
            } else {
                shown.extend(c.escape_default());
            }
        }
        self.name = Some(shown);
    }

    /// 代理转发来的玩家地址，端口仍是代理那条连接的（Spigot 也这样换）。
    ///
    /// The player address a proxy forwarded; the port stays the proxy connection's, as in Spigot.
    pub(super) fn forwarded_from(&mut self, address: IpAddr) {
        self.address.set_ip(address.to_canonical());
    }

    /// 官方 `Connection.getLoggableAddress`：`/地址:端口`，或者 `log-ips=false` 时的 `IP hidden`。
    ///
    /// Vanilla `Connection.getLoggableAddress`: `/address:port`, or `IP hidden` with
    /// `log-ips=false`.
    pub(super) fn address(&self) -> impl fmt::Display {
        let (address, shown) = (self.address, self.log_ips);
        fmt::from_fn(move |f| {
            if shown {
                write!(f, "/{address}")
            } else {
                f.write_str("IP hidden")
            }
        })
    }

    /// 服务端拒绝了这条连接。`detail` 是只给服主看的补充。
    ///
    /// The server refused this connection. `detail` is extra information for the server owner.
    pub(super) fn refused(&self, limit: &ReportLimit, reason: &str, detail: &str) {
        self.report(
            limit,
            format_args!("Disconnecting {self}: {reason}{detail}"),
        );
    }

    /// 还没进游戏，连接就断了。 / The connection ended before play.
    pub(crate) fn lost(&self, limit: &ReportLimit, reason: impl fmt::Display) {
        self.report(limit, format_args!("{self} lost connection: {reason}"));
    }

    fn report(&self, limit: &ReportLimit, line: fmt::Arguments<'_>) {
        match limit.take(self.address.ip(), Instant::now()) {
            Line::Shown => info!("{line}"),
            Line::Last => info!("{line}{LAST_LINE}"),
            Line::Hidden => debug!("{line}"),
        }
    }
}

impl fmt::Display for Visitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{name} ({})", self.address()),
            None => self.address().fmt(f),
        }
    }
}

/// 名额满了、没有处理就关掉的连接。 / A connection dropped unhandled because all slots are taken.
pub(crate) fn turned_away(peer: SocketAddr, shared: &Shared) {
    Visitor::new(peer, shared.config.log_ips).lost(
        &shared.report_limit,
        "too many connections are waiting to join (max_pre_play_connections in bamboo.toml)",
    );
}

/// 玩家看到的断开原因，用专用服务端的英文语言表展开（官方 `Component.getString`）。封禁的
/// 原因分两行，日志里接成一行。
///
/// The disconnect reason the player sees, in the dedicated server's English (vanilla
/// `Component.getString`). Ban reasons span lines; the log keeps them on one.
pub(super) fn english(reason: Tag) -> String {
    let mut out = String::new();
    mc_bamboo_protocol::text::append_string(&reason, &mut out);
    reason.release();
    out.lines().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_log::captured;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_visitor_is_named_like_vanilla() {
        for (address, shown) in [
            ("192.0.2.1:34251", "/192.0.2.1:34251"),
            ("[::ffff:192.0.2.1]:34251", "/192.0.2.1:34251"),
            ("[2001:db8::1]:34251", "/[2001:db8::1]:34251"),
        ] {
            let address = address.parse().unwrap();
            let mut visitor = Visitor::new(address, true);
            assert_eq!(visitor.to_string(), shown);
            visitor.named("Kitten");
            assert_eq!(visitor.to_string(), format!("Kitten ({shown})"));
            visitor.forwarded_from(ip("203.0.113.7"));
            assert_eq!(visitor.to_string(), "Kitten (/203.0.113.7:34251)");
            let mut hidden = Visitor::new(address, false);
            assert_eq!(hidden.to_string(), "IP hidden");
            hidden.named("竹 'a\n");
            assert_eq!(hidden.to_string(), "竹 'a\\n (IP hidden)");
        }
    }

    /// 一个来源用完自己的份额不影响别人；过了一段重新算。
    ///
    /// One source using up its share does not affect others, and the count starts afresh later.
    #[test]
    fn a_source_is_limited_and_the_table_is_bounded() {
        let limit = ReportLimit::default();
        let now = Instant::now();
        let scanner = ip("192.0.2.1");
        for _ in 1..PER_SOURCE {
            assert_eq!(limit.take(scanner, now), Line::Shown);
        }
        assert_eq!(limit.take(scanner, now), Line::Last);
        assert_eq!(limit.take(scanner, now), Line::Hidden);
        assert_eq!(limit.take(ip("::ffff:192.0.2.1"), now), Line::Hidden);
        assert_eq!(limit.take(ip("192.0.2.2"), now), Line::Shown);
        assert_eq!(limit.take(scanner, now + WINDOW), Line::Shown);

        // 每次换一个地址也撑不大表，总数有上限。
        // A new address every time neither grows the table nor passes the total.
        let limit = ReportLimit::default();
        let shown = (0..10_000_u32)
            .filter(|i| limit.take(IpAddr::V4((*i).into()), now) != Line::Hidden)
            .count();
        assert_eq!(shown, PER_WINDOW);
        assert_eq!(limit.0.lock().unwrap().sources.len(), PER_WINDOW);
        assert_eq!(limit.take(scanner, now + WINDOW), Line::Shown);
        assert_eq!(limit.0.lock().unwrap().sources.len(), 1);
    }

    #[test]
    fn an_ipv6_network_is_one_source() {
        let limit = ReportLimit::default();
        let now = Instant::now();
        let shown = (0..1000_u128)
            .map(|i| Ipv6Addr::from_bits(ip6("2001:db8::").to_bits() + i))
            .filter(|address| limit.take(IpAddr::V6(*address), now) != Line::Hidden)
            .count();
        assert_eq!(shown, PER_SOURCE);
        assert_eq!(limit.take(ip("2001:db8:0:1::1"), now), Line::Shown);
    }

    fn ip6(text: &str) -> Ipv6Addr {
        text.parse().unwrap()
    }

    #[test]
    fn the_last_line_says_that_more_are_hidden() {
        let limit = ReportLimit::default();
        let visitor = Visitor::new("192.0.2.1:1".parse().unwrap(), true);
        let ((), log) = captured(|| {
            for _ in 0..PER_SOURCE * 3 {
                visitor.lost(&limit, "Disconnected");
            }
        });
        assert_eq!(log.lines().count(), PER_SOURCE, "{log}");
        assert!(log.lines().last().unwrap().ends_with(LAST_LINE), "{log}");
        assert_eq!(log.matches(LAST_LINE).count(), 1);
        assert!(log.contains("/192.0.2.1:1 lost connection: Disconnected"));
    }
}
