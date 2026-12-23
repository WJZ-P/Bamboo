//! 登录：输一次令牌换一个 cookie，刷新、重启面板都不用重输。
//!
//! cookie 里是一串随机数，这里和磁盘上都只存它的散列，文件被人看到也登不进来。换了令牌，原来的
//! 登录全部作废。脚本照旧每次在 `Authorization` 里带令牌，不用登录。
//!
//! **输错限速**：令牌对的永远放行，不看之前错过多少次。面板前面有反向代理时，所有人看起来都从
//! 同一个地址来，代理转述的地址又可以伪造，分不出谁是正主；一刀切地锁，等于谁都能把正主锁在外面。
//! 猜不中靠的是令牌够长够乱，限速只是让一直输错的人慢下来，日志里也看得到。
//!
//! Signing in: the token is entered once for a cookie, which outlives reloads and restarts of the
//! panel.
//!
//! The cookie is random. Only its hash is kept, here and on disk, so the file lets nobody in. A new
//! token ends every session. Scripts still send the token in `Authorization` and never sign in.
//!
//! **Wrong tokens are slowed down**, but the right one always gets in, whatever came before. Behind
//! a reverse proxy everybody seems to come from one address, and what the proxy says about them can
//! be forged, so nobody can tell the owner apart; a lock would let anyone keep the owner out. What
//! stops guessing is a long random token. The limit slows down whoever keeps getting it wrong and
//! leaves a trace in the log.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    Panel,
    controller::now_ms,
    private_file,
    text::{Text, text},
};

const FILE: &str = "panel-sessions.json";
const HOUR: u64 = 60 * 60 * 1000;
/// 「记住这台设备」从登录起算这么久。 / How long "remember this device" lasts from signing in.
const REMEMBERED: u64 = 30 * 24 * HOUR;
/// 没勾的，页面关掉以后还留这么久。 / Without it, how long a session outlives its page.
const UNUSED: u64 = 12 * HOUR;
/// 太多了就挤掉最久没用的。 / Past this the one unused for longest goes.
const MAX_SESSIONS: usize = 64;

/// 连着输错这么多次才开始限速。 / Wrong tokens allowed before the limit.
const FREE_MISTAKES: f64 = 10.0;
/// 过这么久还回一次。 / How long it takes to earn one back.
const FORGIVE_ONE: Duration = Duration::from_secs(10);
/// 限速时，错的回答要等这么久。 / How long a wrong token waits for its answer once limited.
const HOLD: Duration = Duration::from_secs(1);
/// 同时最多让这么多个等着，再多的马上回绝，不占内存。 / More than this are refused at once.
const MAX_HELD: usize = 32;

/// 请求是谁发的。 / Who sent a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// 带着令牌的脚本。 / A script with the token.
    Token,
    /// 登录过的浏览器，里面是编号。 / A browser that signed in, by id.
    Device(String),
}

/// 为什么不让进。 / Why a request is turned away.
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    /// 没登录，或者登录已经失效。 / Not signed in, or no longer.
    SignedOut,
    WrongToken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    id: String,
    /// cookie 的 SHA-256。 / SHA-256 of the cookie.
    hash: String,
    /// 登录时浏览器报的，认不出的是空的。 / As the browser introduced itself, empty if unknown.
    browser: String,
    os: String,
    remembered: bool,
    created_ms: u64,
    seen_ms: u64,
}

impl Session {
    fn until(&self) -> u64 {
        if self.remembered {
            self.created_ms + REMEMBERED
        } else {
            self.seen_ms + UNUSED
        }
    }
}

/// 磁盘上的样子。 / What is on disk.
#[derive(Default, Serialize, Deserialize)]
struct Stored {
    /// 这个面板的编号，写在 cookie 名字里。同一台机器上不同端口的面板共用 cookie，名字不同才不会互相挤掉。
    ///
    /// This panel's id, part of the cookie's name. Panels on different ports of one machine share
    /// their cookies; different names keep them from replacing each other's.
    id: String,
    /// 认得出令牌换过没有。 / Tells whether the token has changed.
    token: String,
    sessions: Vec<Session>,
}

pub struct Sessions {
    token: [u8; 32],
    file: PathBuf,
    stored: Mutex<Stored>,
    mistakes: Mutex<Mistakes>,
    held: Arc<()>,
}

struct Mistakes {
    left: f64,
    at: Instant,
    warned: Option<Instant>,
}

/// 界面上的 `Device`。 / `Device` in the UI.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    current: bool,
    browser: String,
    os: String,
    remembered: bool,
    created_at_ms: u64,
    seen_at_ms: u64,
    until_ms: u64,
}

fn hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    parts.iter().for_each(|part| hash.update(part));
    hash.finalize().into()
}

fn hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 244 位随机数。 / 244 random bits.
pub fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// 令牌太好猜。只拦最明显的：同一小段字符翻来覆去。
/// The token is easy to guess. Catches only the obvious: a few characters over and over.
pub fn is_weak(token: &str) -> bool {
    let mut letters: Vec<_> = token.bytes().collect();
    letters.sort_unstable();
    letters.dedup();
    letters.len() < 9
}

impl Sessions {
    pub fn open(directory: &Path, token: &str) -> Self {
        let file = directory.join(FILE);
        let mut stored = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                tracing::warn!("{FILE} 读不懂，要重新登录 / is damaged; sign in again");
                Stored::default()
            }),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!("读不了 / cannot read {FILE}: {error}");
                }
                Stored::default()
            }
        };
        // 编号要写进 cookie 名字，只认自己写的那种。 / The id becomes part of a cookie's name.
        let proper = |id: &str| id.len() == 8 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !proper(&stored.id) {
            stored = Stored {
                id: secret()[..8].to_owned(),
                ..Stored::default()
            };
        }
        let mark = hex(hash(&[stored.id.as_bytes(), b" ", token.as_bytes()]));
        let mut ended = false;
        if stored.token != mark {
            stored.token = mark;
            ended = !stored.sessions.is_empty();
            stored.sessions.clear();
        }
        let sessions = Self {
            token: hash(&[token.as_bytes()]),
            file,
            stored: Mutex::new(stored),
            mistakes: Mutex::new(Mistakes {
                left: FREE_MISTAKES,
                at: Instant::now(),
                warned: None,
            }),
            held: Arc::new(()),
        };
        // 磁盘上也马上作废，不然换回原来的令牌，它们又能用了。
        // On disk as well, or going back to the old token would bring them back.
        if ended {
            sessions.save(&sessions.live(0));
        }
        sessions
    }

    /// 只剩没过期的。 / With the expired ones gone.
    fn live(&self, now: u64) -> MutexGuard<'_, Stored> {
        let mut stored = self.stored.lock().unwrap_or_else(PoisonError::into_inner);
        stored.sessions.retain(|session| session.until() > now);
        stored
    }

    /// 散列比对，用时和对了几个字符无关。 / Compares hashes; the time says nothing about the guess.
    fn is_token(&self, guess: &[u8]) -> bool {
        hash(&[guess]).ct_eq(&self.token).into()
    }

    /// 谁发来的。`Origin` 对不对已经由 [`Addresses`](crate::address::Addresses) 看过了。
    /// Who is asking. Whether `Origin` fits was checked before, by the addresses.
    pub fn caller(&self, headers: &HeaderMap, now: u64) -> Result<Caller, Denied> {
        // 前面的代理自己要密码时，浏览器带的是 `Basic`，那是给代理看的，不是输错了令牌。
        // With a password on the proxy in front, browsers send `Basic`. That is for the proxy and no
        // wrong token.
        if let Some(token) = headers.get(header::AUTHORIZATION).and_then(bearer) {
            return if self.is_token(token) {
                Ok(Caller::Token)
            } else {
                Err(Denied::WrongToken)
            };
        }
        // cookie 是浏览器自动带上的，别的网页发起的请求也有，所以一定要说清是从面板自己的页面来的。
        // 同一台机器别的端口上的网页在 `SameSite` 眼里算自己人，只有 `Origin` 分得出。
        //
        // The browser adds the cookie on its own, to requests of other pages too, so the request has
        // to say that it comes from the panel's own page. `SameSite` takes pages on other ports of
        // this machine for the same site; only `Origin` tells them apart.
        let own_page = headers.contains_key(header::ORIGIN)
            && headers
                .get("sec-fetch-site")
                .is_none_or(|site| site == "same-origin");
        if !own_page {
            return Err(Denied::SignedOut);
        }
        let mut stored = self.live(now);
        let Some(at) = position(&stored, headers) else {
            return Err(Denied::SignedOut);
        };
        let id = stored.sessions[at].id.clone();
        self.used(&mut stored, at, now);
        Ok(Caller::Device(id))
    }

    /// 浏览器自己打开的网址（下载）是哪个登录来取的，没带登录 cookie 的是空的。带着的已经失效就是错。
    /// 这里不看 `Origin`，所以只能用来收紧，不能凭它放行。
    ///
    /// Which session a plain visit, a download, belongs to; none without a session cookie, and an
    /// error when the session is over. `Origin` is not looked at, so this may only narrow access,
    /// never grant it.
    pub fn visitor(&self, headers: &HeaderMap, now: u64) -> Result<Option<Caller>, Denied> {
        let stored = self.live(now);
        if let Some(at) = position(&stored, headers) {
            return Ok(Some(Caller::Device(stored.sessions[at].id.clone())));
        }
        if ours(&stored, headers).next().is_some() {
            return Err(Denied::SignedOut);
        }
        Ok(None)
    }

    /// 记下刚用过；磁盘上隔一小时记一次就够。 / Note the use; the disk hears of it once an hour.
    fn used(&self, stored: &mut Stored, at: usize, now: u64) {
        let seen = &mut stored.sessions[at].seen_ms;
        let last = std::mem::replace(seen, now.max(*seen));
        if last / HOUR < now / HOUR {
            self.save(stored);
        }
    }

    /// 一直开着的事件流还能不能接着发，顺便记下还在用。
    /// Whether an open event stream may go on; also notes that the session is in use.
    pub fn still(&self, caller: &Caller, now: u64) -> bool {
        let Caller::Device(id) = caller else {
            return true;
        };
        let mut stored = self.live(now);
        let Some(at) = stored.sessions.iter().position(|session| session.id == *id) else {
            return false;
        };
        self.used(&mut stored, at, now);
        true
    }

    /// 发一个新 cookie，返回它的值。同一个浏览器再登录一次，旧的那个作废。
    /// Issue a cookie and return its value. Signing in again from a browser ends its old session.
    fn begin(&self, headers: &HeaderMap, remembered: bool, now: u64) -> String {
        let secret = secret();
        let agent = headers
            .get(header::USER_AGENT)
            .and_then(|agent| agent.to_str().ok())
            .unwrap_or_default();
        let (browser, os) = (browser(agent), system(agent));
        let mut stored = self.live(now);
        if let Some(old) = position(&stored, headers) {
            stored.sessions.remove(old);
        }
        while stored.sessions.len() >= MAX_SESSIONS {
            let unused = stored.sessions.iter().enumerate();
            let Some((oldest, _)) = unused.min_by_key(|(_, session)| session.seen_ms) else {
                break;
            };
            stored.sessions.remove(oldest);
        }
        stored.sessions.push(Session {
            id: self::secret()[..16].to_owned(),
            hash: hex(hash(&[secret.as_bytes()])),
            browser: browser.to_owned(),
            os: os.to_owned(),
            remembered,
            created_ms: now,
            seen_ms: now,
        });
        self.save(&stored);
        tracing::info!(browser, os, "someone signed in to the web panel");
        secret
    }

    /// 让一些登录马上失效。 / End some sessions at once.
    fn end(&self, now: u64, gone: impl Fn(&Session) -> bool) {
        let mut stored = self.live(now);
        let before = stored.sessions.len();
        stored.sessions.retain(|session| !gone(session));
        if stored.sessions.len() != before {
            self.save(&stored);
        }
    }

    fn devices(&self, caller: &Caller, now: u64) -> Vec<Device> {
        let stored = self.live(now);
        let mut devices: Vec<_> = stored
            .sessions
            .iter()
            .map(|session| Device {
                id: session.id.clone(),
                current: *caller == Caller::Device(session.id.clone()),
                browser: session.browser.clone(),
                os: session.os.clone(),
                remembered: session.remembered,
                created_at_ms: session.created_ms,
                seen_at_ms: session.seen_ms,
                until_ms: session.until(),
            })
            .collect();
        devices.sort_by_key(|device| (!device.current, std::cmp::Reverse(device.seen_at_ms)));
        devices
    }

    /// 面板退出前记下各自最后用到什么时候。 / Keep the last uses before the panel exits.
    pub fn close(&self) {
        let stored = self.live(now_ms());
        if !stored.sessions.is_empty() {
            self.save(&stored);
        }
    }

    /// 写不进去就把旧文件删掉：已经退出的设备不能因为磁盘满了，在面板重启后又能进来。
    /// If it cannot be written, the old file goes: a device that was signed out must not be let in
    /// again after a restart because the disk was full.
    fn save(&self, stored: &Stored) {
        let written = serde_json::to_vec(stored)
            .map_err(io::Error::from)
            .and_then(|bytes| private_file::replace(&self.file, &bytes));
        if let Err(error) = written {
            tracing::warn!("写不了 / cannot write {FILE}: {error}");
            let _ = fs::remove_file(&self.file);
        }
    }

    /// 又输错一次，返回要不要限速。 / Another wrong token; returns whether to slow down.
    fn mistake(&self, now: Instant) -> bool {
        let mut mistakes = self.mistakes.lock().unwrap_or_else(PoisonError::into_inner);
        let earned = (now - mistakes.at).as_secs_f64() / FORGIVE_ONE.as_secs_f64();
        mistakes.left = (mistakes.left + earned).min(FREE_MISTAKES);
        mistakes.at = now;
        if mistakes.left >= 1.0 {
            mistakes.left -= 1.0;
            return false;
        }
        let quiet = Duration::from_secs(600);
        if mistakes.warned.is_none_or(|warned| now - warned > quiet) {
            mistakes.warned = Some(now);
            tracing::warn!(
                "someone keeps entering wrong tokens in the web panel; the right one still works"
            );
        }
        true
    }

    fn cookie_name(id: &str, https: bool) -> String {
        // 这个前缀让浏览器保证 cookie 只来自 https、只属于这个域名，别的子域名塞不进来。
        // The prefix has browsers guarantee that the cookie came over https from this very host.
        let prefix = if https { "__Host-" } else { "" };
        format!("{prefix}bamboo_{id}")
    }

    fn set_cookie(&self, https: bool, value: &str, age: Option<u64>) -> HeaderValue {
        let name = Self::cookie_name(&self.live(now_ms()).id, https);
        let secure = if https { "; Secure" } else { "" };
        let age = age.map(|seconds| format!("; Max-Age={seconds}"));
        let age = age.unwrap_or_default();
        format!("{name}={value}; Path=/; HttpOnly; SameSite=Strict{secure}{age}")
            .parse()
            .expect("a cookie is plain ASCII")
    }
}

/// 请求带来的 cookie 是哪一个登录。同名的可能不止一个，挨个看。
/// The session a request's cookies belong to. Several may share the name, so each is tried.
fn position(stored: &Stored, headers: &HeaderMap) -> Option<usize> {
    ours(stored, headers).find_map(|value| {
        let hash = hex(hash(&[value.as_bytes()]));
        let mut sessions = stored.sessions.iter();
        sessions.position(|session| session.hash == hash)
    })
}

/// 这个面板的登录 cookie 的值。 / The values of this panel's session cookies.
fn ours<'a>(stored: &Stored, headers: &'a HeaderMap) -> impl Iterator<Item = &'a str> {
    let names = [true, false].map(|https| Sessions::cookie_name(&stored.id, https));
    cookies(headers)
        .filter(move |(name, _)| names.iter().any(|ours| ours == name))
        .map(|(_, value)| value)
}

fn bearer(value: &HeaderValue) -> Option<&[u8]> {
    let (scheme, token) = value.as_bytes().split_at_checked(7)?;
    scheme.eq_ignore_ascii_case(b"Bearer ").then_some(token)
}

pub fn cookies(headers: &HeaderMap) -> impl Iterator<Item = (&str, &str)> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
}

/// 只认常见的，名字固定，浏览器自己报的那串不会进日志和界面。
/// Common ones only, by fixed names: what the browser says never reaches the log or the UI.
fn browser(agent: &str) -> &'static str {
    // 后面的浏览器都自称 Chrome 或 Safari，先认特别的。 / Most also claim to be Chrome or Safari.
    [
        ("MicroMessenger/", "WeChat"),
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .iter()
    .find_map(|(mark, name)| agent.contains(mark).then_some(*name))
    .unwrap_or_default()
}

fn system(agent: &str) -> &'static str {
    [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find_map(|(mark, name)| agent.contains(mark).then_some(*name))
    .unwrap_or_default()
}

impl Panel {
    /// 不让进的回答。 / The answer to a request that is turned away.
    pub async fn deny(&self, why: Denied) -> Response {
        let refuse = |status, text: Text| (status, Json(text)).into_response();
        if why == Denied::SignedOut {
            return refuse(
                StatusCode::UNAUTHORIZED,
                text!(
                    "登录已经失效，请重新输入令牌。",
                    "You are signed out. Enter the token again."
                ),
            );
        }
        self.wrong_token(StatusCode::UNAUTHORIZED).await
    }

    /// 登录过的浏览器做这件事要再输一次令牌。输错和登录时一样限速，登录还在。脚本每次都带着令牌，
    /// 不用再给。可以的话返回空的，不可以就是回答。
    ///
    /// A signed-in browser has to enter the token once more for this. Wrong ones count towards the
    /// same limit as at sign-in, and the session stays. Scripts bring the token every time and need
    /// not repeat it. Returns nothing when all is well, or else the answer.
    pub async fn ask_again(&self, caller: &Caller, key: Option<&str>) -> Option<Response> {
        match (caller, key.filter(|key| !key.is_empty())) {
            (Caller::Token, None) => None,
            (_, Some(key)) if self.sessions.is_token(key.as_bytes()) => None,
            (_, Some(_)) => Some(self.wrong_token(StatusCode::FORBIDDEN).await),
            (Caller::Device(_), None) => {
                let text = text!(
                    "装插件要再输一次面板的管理令牌。",
                    "Enter the panel's token once more to install a plugin."
                );
                Some((StatusCode::FORBIDDEN, Json(text)).into_response())
            }
        }
    }

    /// 令牌输错了，错得太多就慢下来。 / The token was wrong; slow down when that happens a lot.
    async fn wrong_token(&self, status: StatusCode) -> Response {
        let refuse = |status, text: Text| (status, Json(text)).into_response();
        let sessions = &self.sessions;
        if !sessions.mistake(Instant::now()) {
            return refuse(
                status,
                text!(
                    "令牌不对，请检查后重试。",
                    "The token is not right. Check it and try again."
                ),
            );
        }
        // 对方断开时这一份跟着丢掉，名额就还回来了。 / Dropped with the connection, which frees it.
        let held = Arc::clone(&sessions.held);
        if Arc::strong_count(&held) <= MAX_HELD + 1 {
            tokio::time::sleep(HOLD).await;
        }
        drop(held);
        let mut response = refuse(
            StatusCode::TOO_MANY_REQUESTS,
            text!(
                "令牌不对，而且已经连着错了很多次，过十秒再试。",
                "The token is not right, and there have been many wrong ones. Wait ten seconds."
            ),
        );
        let wait = HeaderValue::from(FORGIVE_ONE.as_secs());
        response.headers_mut().insert(header::RETRY_AFTER, wait);
        response
    }

    /// 浏览器那头是 https：地址看得出来，或者带着只在 https 上才有的 cookie（下载是直接打开网址，
    /// 没有 `Origin`，代理又可能换掉了 `Host`）。
    ///
    /// The browser is on https: the address says so, or it has a cookie that exists only there. A
    /// download is a plain visit without `Origin`, and a proxy may have replaced `Host`.
    pub fn over_https(&self, headers: &HeaderMap) -> bool {
        self.addresses.over_https(headers)
            || (self.addresses.public_url().is_some()
                && cookies(headers).any(|(name, _)| name.starts_with("__Host-bamboo_")))
    }
}

#[derive(Deserialize)]
pub struct Login {
    token: String,
    #[serde(default)]
    remember: bool,
}

/// 用令牌换 cookie。 / Trade the token for a cookie.
pub async fn login(
    State(panel): State<Arc<Panel>>,
    headers: HeaderMap,
    Json(login): Json<Login>,
) -> Response {
    let sessions = &panel.sessions;
    if !sessions.is_token(login.token.as_bytes()) {
        return panel.deny(Denied::WrongToken).await;
    }
    let secret = sessions.begin(&headers, login.remember, now_ms());
    let age = login.remember.then_some(REMEMBERED / 1000);
    let cookie = sessions.set_cookie(panel.over_https(&headers), &secret, age);
    ([(header::SET_COOKIE, cookie)], Json(())).into_response()
}

/// 退出这个浏览器。 / Sign this browser out.
pub async fn logout(
    State(panel): State<Arc<Panel>>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
) -> Response {
    if let Caller::Device(id) = caller {
        panel.sessions.end(now_ms(), |session| session.id == id);
    }
    let https = panel.over_https(&headers);
    let cookie = panel.sessions.set_cookie(https, "", Some(0));
    ([(header::SET_COOKIE, cookie)], Json(())).into_response()
}

/// 登录着的设备。 / The devices that are signed in.
pub async fn devices(
    State(panel): State<Arc<Panel>>,
    Extension(caller): Extension<Caller>,
) -> Response {
    Json(panel.sessions.devices(&caller, now_ms())).into_response()
}

#[derive(Deserialize)]
pub struct Forget {
    /// 空的是「除了我都退出」。 / Null signs everyone else out.
    id: Option<String>,
}

/// 让别的设备退出，返回剩下的。 / Sign other devices out and return the rest.
pub async fn forget(
    State(panel): State<Arc<Panel>>,
    Extension(caller): Extension<Caller>,
    Json(Forget { id }): Json<Forget>,
) -> Response {
    let now = now_ms();
    panel.sessions.end(now, |session| match &id {
        Some(id) => session.id == *id,
        None => caller != Caller::Device(session.id.clone()),
    });
    Json(panel.sessions.devices(&caller, now)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    struct Place(PathBuf);

    impl Place {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("panel-sessions-{}", secret()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn open(&self) -> Sessions {
            Sessions::open(&self.0, TOKEN)
        }

        fn text(&self) -> String {
            fs::read_to_string(self.0.join(FILE)).unwrap()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 浏览器从面板页面发来的请求。 / A request from the panel's page in a browser.
    fn browser_with(sessions: &Sessions, secret: &str) -> HeaderMap {
        let id = sessions.live(0).id.clone();
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, "http://localhost:1".parse().unwrap());
        let cookie = format!("other=1; bamboo_{id}=forged; bamboo_{id}={secret}");
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        headers
    }

    fn device(sessions: &Sessions, headers: &HeaderMap, now: u64) -> Option<String> {
        match sessions.caller(headers, now) {
            Ok(Caller::Device(id)) => Some(id),
            Err(Denied::SignedOut) => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_hashes_are_kept_and_a_session_outlives_the_panel() {
        let place = Place::new();
        let sessions = place.open();
        let secret = sessions.begin(&HeaderMap::new(), true, 1);
        let headers = browser_with(&sessions, &secret);
        let id = device(&sessions, &headers, 2).unwrap();
        let text = place.text();
        assert!(!text.contains(&secret) && !text.contains(TOKEN));
        assert!(!text.contains(&hex(hash(&[TOKEN.as_bytes()]))));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(place.0.join(FILE)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
        let again = place.open();
        assert_eq!(device(&again, &headers, 3), Some(id));
        // 换了令牌，都要重新登录；cookie 的名字不变。 / A new token ends them all.
        let changed = Sessions::open(&place.0, "another token of at least 32 characters");
        assert_eq!(device(&changed, &headers, 3), None);
        assert_eq!(changed.live(0).id, again.live(0).id);
        // 换回原来的令牌，它们也不会回来。 / Going back to the old token does not revive them.
        assert_eq!(device(&place.open(), &headers, 3), None);
        // 坏掉的文件只是要重新登录。 / A damaged file only means signing in again.
        fs::write(place.0.join(FILE), "{").unwrap();
        assert_eq!(device(&place.open(), &headers, 3), None);
    }

    #[test]
    fn sessions_end_on_time_and_on_request() {
        let place = Place::new();
        let sessions = place.open();
        let remembered = sessions.begin(&HeaderMap::new(), true, 0);
        let remembered = browser_with(&sessions, &remembered);
        let short = sessions.begin(&HeaderMap::new(), false, 0);
        let short = browser_with(&sessions, &short);
        // 没勾「记住」的，用着就一直在，放着 12 小时就没了。
        // Without "remember" it lasts while in use and ends after twelve idle hours.
        let id = device(&sessions, &short, UNUSED - 1).unwrap();
        let caller = Caller::Device(id);
        assert!(sessions.still(&caller, 2 * UNUSED - 2));
        assert!(!sessions.still(&caller, 3 * UNUSED));
        assert_eq!(device(&sessions, &short, 3 * UNUSED), None);
        // 勾了的从登录起算 30 天，用着也不延长。 / Thirty days from signing in, used or not.
        let id = device(&sessions, &remembered, REMEMBERED - 1).unwrap();
        assert!(!sessions.still(&Caller::Device(id), REMEMBERED));

        let begin = || sessions.begin(&HeaderMap::new(), true, REMEMBERED);
        let [mine, other] = [begin(), begin()].map(|secret| browser_with(&sessions, &secret));
        let now = REMEMBERED + 1;
        let me = Caller::Device(device(&sessions, &mine, now).unwrap());
        let them = Caller::Device(device(&sessions, &other, now).unwrap());
        assert_eq!(sessions.devices(&me, now).len(), 2);
        assert!(sessions.devices(&me, now)[0].current);
        sessions.end(now, |session| me != Caller::Device(session.id.clone()));
        assert!(sessions.still(&me, now) && !sessions.still(&them, now));
        assert_eq!(device(&sessions, &other, now), None);
        // 磁盘上也马上没了。 / Gone from the disk as well.
        assert_eq!(device(&place.open(), &other, now), None);
    }

    #[test]
    fn a_cookie_alone_is_not_enough() {
        let place = Place::new();
        let sessions = place.open();
        let secret = sessions.begin(&HeaderMap::new(), false, 0);
        let good = browser_with(&sessions, &secret);
        assert!(device(&sessions, &good, 1).is_some());
        let mut silent = good.clone();
        silent.remove(header::ORIGIN);
        assert_eq!(device(&sessions, &silent, 1), None);
        for site in ["same-site", "cross-site", "none"] {
            let mut other = good.clone();
            other.insert("sec-fetch-site", site.parse().unwrap());
            assert_eq!(device(&sessions, &other, 1), None, "{site}");
        }
        // 代理自己的密码不是令牌。 / The proxy's own password is no token.
        let mut both = good;
        both.insert(header::AUTHORIZATION, "Basic YTpi".parse().unwrap());
        assert!(device(&sessions, &both, 1).is_some());
        // 带了令牌就只看令牌。 / With a token, only the token counts.
        both.insert(header::AUTHORIZATION, "Bearer nope".parse().unwrap());
        assert_eq!(sessions.caller(&both, 1), Err(Denied::WrongToken));
        both.insert(
            header::AUTHORIZATION,
            format!("Bearer {TOKEN}").parse().unwrap(),
        );
        assert_eq!(sessions.caller(&both, 1), Ok(Caller::Token));
    }

    #[test]
    fn a_browser_has_one_session_and_there_is_a_limit() {
        let place = Place::new();
        let sessions = place.open();
        let first = sessions.begin(&HeaderMap::new(), false, 0);
        let first = browser_with(&sessions, &first);
        sessions.begin(&first, false, 1);
        assert_eq!(sessions.devices(&Caller::Token, 1).len(), 1);
        for now in 2..200 {
            sessions.begin(&HeaderMap::new(), false, now);
        }
        assert_eq!(sessions.devices(&Caller::Token, 200).len(), MAX_SESSIONS);
    }

    #[test]
    fn mistakes_are_forgiven_over_time() {
        let place = Place::new();
        let sessions = place.open();
        let start = Instant::now();
        let limited = (0..12).filter(|_| sessions.mistake(start)).count();
        assert_eq!(limited, 2);
        assert!(sessions.mistake(start + FORGIVE_ONE / 2));
        assert!(!sessions.mistake(start + FORGIVE_ONE * 2));
        let later = start + FORGIVE_ONE * 1000;
        assert_eq!((0..12).filter(|_| sessions.mistake(later)).count(), 2);
    }

    #[test]
    fn a_session_that_cannot_be_saved_does_not_come_back() {
        let place = Place::new();
        let sessions = place.open();
        let secret = sessions.begin(&HeaderMap::new(), true, 0);
        let headers = browser_with(&sessions, &secret);
        // 占住临时文件的名字，写就一定失败。 / Taking the temporary name makes writing fail.
        fs::create_dir(place.0.join("panel-sessions.json.tmp")).unwrap();
        sessions.end(1, |_| true);
        assert!(!place.0.join(FILE).exists());
        assert_eq!(device(&place.open(), &headers, 1), None);
    }

    #[test]
    fn devices_go_by_known_names_only() {
        let edge = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like \
                    Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0";
        assert_eq!((browser(edge), system(edge)), ("Edge", "Windows"));
        let phone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 \
                     (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
        assert_eq!((browser(phone), system(phone)), ("Safari", "iPhone"));
        let odd = "<script>\n[ERROR] forged";
        assert_eq!((browser(odd), system(odd)), ("", ""));
    }

    #[test]
    fn repeated_characters_make_a_weak_token() {
        for weak in ["a".repeat(32), "password".repeat(4), "12345678".repeat(4)] {
            assert!(is_weak(&weak), "{weak}");
        }
        assert!(!is_weak(TOKEN) && !is_weak(&secret()));
    }
}
