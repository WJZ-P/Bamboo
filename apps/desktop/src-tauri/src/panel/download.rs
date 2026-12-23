//! 下载一份备份。浏览器自己来取，带不上令牌，靠地址里的凭据：`reveal_backup` 发的，一分钟内
//! 有效，只能用一次。
//!
//! 几 GB 的文件中途会断，所以头一次用的时候给那个浏览器一个只对这个地址有效的 cookie，之后只有
//! 它能用 `Range` 接着下；地址被别人看到也没有用。
//!
//! Downloads of a backup. The browser fetches it on its own, without the token; the ticket in the
//! address stands in for it. It comes from `reveal_backup`, lasts a minute and works once.
//!
//! Gigabytes do get cut off, so the first use leaves that browser a cookie valid for this address
//! only. From then on it alone may carry on with a `Range`; the address is of no use to others.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path as FilePath, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use mc_bamboo_server::backup;
use tokio::{sync::watch, task};
use uuid::Uuid;

use crate::Panel;

/// 发出去之后多久内要开始下。 / How soon after it was issued a download must begin.
const TO_BEGIN: Duration = Duration::from_secs(60);
/// 断了之后多久内还能接着下。 / How long a cut-off download can be carried on.
const TO_RESUME: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_TICKETS: usize = 64;
const CHUNK: usize = 256 * 1024;
const COOKIE: &str = "bamboo_download";

static TICKETS: Mutex<Vec<Ticket>> = Mutex::new(Vec::new());

struct Ticket {
    secret: String,
    server: PathBuf,
    name: String,
    /// 开始下了：那个浏览器手里的 cookie。 / Set once begun: the cookie of that browser.
    owner: Option<String>,
    until: Instant,
}

fn tickets() -> MutexGuard<'static, Vec<Ticket>> {
    let mut tickets = TICKETS.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    tickets.retain(|ticket| ticket.until > now);
    tickets
}

/// 244 位随机数。 / 244 random bits.
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// 给一份备份发一个下载地址。 / Issue an address to download a backup from.
pub fn issue(server: &FilePath, name: &str) -> io::Result<String> {
    backup::path(server, name)?;
    let secret = secret();
    let address = format!("/download/{secret}");
    let mut tickets = tickets();
    if tickets.len() >= MAX_TICKETS {
        tickets.remove(0);
    }
    tickets.push(Ticket {
        secret,
        server: server.to_path_buf(),
        name: name.to_owned(),
        owner: None,
        until: Instant::now() + TO_BEGIN,
    });
    Ok(address)
}

/// 用掉一张凭据，返回要下的文件和要给浏览器的 cookie。
/// Use a ticket up; returns the file and the cookie for the browser.
fn redeem(secret: &str, resume: Option<&str>) -> Option<(PathBuf, String, Option<String>)> {
    let mut tickets = tickets();
    let ticket = tickets.iter_mut().find(|ticket| ticket.secret == secret)?;
    let cookie = match &ticket.owner {
        None => {
            let owner = self::secret();
            ticket.owner = Some(owner.clone());
            Some(owner)
        }
        Some(owner) if resume == Some(owner) => None,
        Some(_) => return None,
    };
    ticket.until = Instant::now() + TO_RESUME;
    Some((ticket.server.clone(), ticket.name.clone(), cookie))
}

pub async fn backup(
    State(panel): State<Arc<Panel>>,
    method: Method,
    Path(ticket): Path<String>,
    headers: HeaderMap,
) -> Response {
    // 浏览器插件、聊天软件的预览会先探一下，不能把凭据用掉。
    // Browser extensions and chat previews look first; that must not use the ticket up.
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let range = text(header::RANGE);
    // 开始过的只认带着 cookie 的续传。 / Once begun, only a resume with the cookie counts.
    let owner = range.and_then(|_| cookie(text(header::COOKIE)?));
    let Some((server, name, cookie)) = redeem(&ticket, owner) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let opening = name.clone();
    let opened = task::spawn_blocking(move || backup::open(&server, &opening)).await;
    let Ok(Ok((mut file, info))) = opened else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // 名字里有随机编号，内容不会变，名字就能当版本。
    // The name holds a random id and the content never changes, so it serves as the version.
    let tag = format!("\"{name}\"");
    let range = range.filter(|_| text(header::IF_RANGE).is_none_or(|wanted| wanted == tag));
    let (status, start, end) = match range.map(|range| parse_range(range, info.size)) {
        None | Some(Range::Ignored) => (StatusCode::OK, 0, info.size),
        Some(Range::Part(start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
        Some(Range::Outside) => {
            let whole = format!("bytes */{}", info.size);
            let headers = [(header::CONTENT_RANGE, whole)];
            return (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response();
        }
    };
    if file.seek(SeekFrom::Start(start)).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let mut response = (
        status,
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (header::CONTENT_LENGTH, (end - start).to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::ACCEPT_RANGES, "bytes".to_owned()),
            (header::ETAG, tag),
            (header::CACHE_CONTROL, "private, no-cache".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::REFERRER_POLICY, "no-referrer".to_owned()),
        ],
        body(file, end - start, panel.closing.subscribe()),
    )
        .into_response();
    let fields = response.headers_mut();
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(range) = format!("bytes {start}-{}/{}", end - 1, info.size).parse()
    {
        fields.insert(header::CONTENT_RANGE, range);
    }
    if let Some(cookie) = cookie
        && let Ok(cookie) = format!(
            "{COOKIE}={cookie}; Path=/download/{ticket}; Max-Age={}; HttpOnly; SameSite=Strict",
            TO_RESUME.as_secs()
        )
        .parse()
    {
        fields.insert(header::SET_COOKIE, cookie);
    }
    response
}

fn cookie(header: &str) -> Option<&str> {
    header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value))
}

#[derive(Debug, PartialEq, Eq)]
enum Range {
    /// 从哪到哪，不含后一个。 / From and to, the latter not included.
    Part(u64, u64),
    Outside,
    /// 看不懂的、一次要几段的，按规矩给整份。
    /// Not understood, or several parts at once: the standard answer is the whole file.
    Ignored,
}

fn parse_range(text: &str, size: u64) -> Range {
    let parsed = || {
        let (from, to) = text.strip_prefix("bytes=")?.split_once('-')?;
        let number = |text: &str| {
            let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| text.parse::<u64>().ok()).flatten()
        };
        if from.is_empty() {
            let last = number(to)?;
            return Some((size.saturating_sub(last), size, last > 0));
        }
        let start = number(from)?;
        if to.is_empty() {
            return Some((start, size, true));
        }
        let end = number(to)?;
        (start <= end).then_some((start, end.saturating_add(1).min(size), true))
    };
    match parsed() {
        None => Range::Ignored,
        Some((start, end, wanted)) if wanted && start < end => Range::Part(start, end),
        Some(_) => Range::Outside,
    }
}

/// 边读边发，内存里只有一小块。面板要退出时断开，不等几个 GB 下完。
/// Read as it is sent, with one small piece in memory. When the panel closes the download is cut
/// off instead of keeping it open for gigabytes.
fn body(file: File, length: u64, closing: watch::Receiver<bool>) -> Body {
    Body::from_stream(futures_util::stream::unfold(
        (Some(file), length, closing),
        |(file, left, mut closing)| async move {
            let mut file = file.filter(|_| left > 0)?;
            let reading = task::spawn_blocking(move || {
                let mut chunk = vec![0; left.min(CHUNK as u64) as usize];
                file.read_exact(&mut chunk)?;
                Ok((file, chunk))
            });
            let read = tokio::select! {
                read = reading => read.unwrap_or_else(|error| Err(io::Error::other(error))),
                _ = closing.wait_for(|closing| *closing) => Err(io::ErrorKind::ConnectionAborted.into()),
            };
            Some(match read {
                Ok((file, chunk)) => {
                    let left = left - chunk.len() as u64;
                    (Ok(Bytes::from(chunk)), (Some(file), left, closing))
                }
                Err(error) => (Err(error), (None, 0, closing)),
            })
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_read_like_the_standard_says() {
        for (text, expected) in [
            ("bytes=0-", Range::Part(0, 100)),
            ("bytes=10-19", Range::Part(10, 20)),
            ("bytes=90-500", Range::Part(90, 100)),
            ("bytes=-30", Range::Part(70, 100)),
            ("bytes=-300", Range::Part(0, 100)),
            ("bytes=100-", Range::Outside),
            ("bytes=-0", Range::Outside),
            ("bytes=5-4", Range::Ignored),
            ("bytes=0-1,5-6", Range::Ignored),
            ("bytes=+1-", Range::Ignored),
            ("lines=0-1", Range::Ignored),
            ("bytes=99999999999999999999-", Range::Ignored),
        ] {
            assert_eq!(parse_range(text, 100), expected, "{text}");
        }
        assert_eq!(parse_range("bytes=0-", 0), Range::Outside);
    }

    #[test]
    fn a_ticket_works_once_and_then_only_for_its_browser() {
        let secret = secret();
        assert_eq!(secret.len(), 64);
        let ticket = |secret: &str, until| Ticket {
            secret: secret.to_owned(),
            server: PathBuf::from("server"),
            name: "a.zip".to_owned(),
            owner: None,
            until,
        };
        tickets().push(ticket(&secret, Instant::now() + TO_BEGIN));
        assert!(redeem("别的", None).is_none());
        let (_, name, cookie) = redeem(&secret, Some("猜的")).unwrap();
        let cookie = cookie.unwrap();
        assert_eq!(name, "a.zip");
        assert!(redeem(&secret, None).is_none() && redeem(&secret, Some("猜的")).is_none());
        let (_, _, again) = redeem(&secret, Some(&cookie)).unwrap();
        assert_eq!(again, None);
        // 过了时间没开始下的作废。 / One not begun in time is void.
        TICKETS.lock().unwrap().push(ticket("old", Instant::now()));
        assert!(redeem("old", None).is_none());
    }
}
