//! 服务器管理名单：OP、封禁、白名单和空闲超时。
//!
//! 世界线程是这些名单的唯一写者。连接层只拿发布出去的只读快照做登录准入，
//! 写盘由连接层那侧的任务完成，世界线程不碰 IO。
//!
//! Server admin lists: ops, bans, the whitelist and the idle timeout. The world thread is
//! their only writer. The connection layer reads published snapshots for login admission
//! and writes files on its own task, so the world thread never does IO.

use std::{
    collections::{BTreeMap, HashMap},
    sync::mpsc,
};

use uuid::Uuid;

mod order;

pub use order::HashOrder;

/// 一名玩家的身份。官方 `NameAndId`：名单按 UUID 查，名字只用来显示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameAndId {
    pub uuid: Uuid,
    pub name: String,
}

/// `ops.json` 里的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpEntry {
    /// 官方 `PermissionLevel` 的 ID，0 到 4。
    pub level: u8,
    pub bypasses_player_limit: bool,
}

/// 封禁名单里的一项。官方 `BanListEntry`。
///
/// 日期保留官方文件里的文本，同时在读入时算出毫秒值供到期判断使用。
/// `expires` 为 `None` 对应官方的 `forever`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanEntry {
    pub created: String,
    pub source: String,
    pub expires: Option<String>,
    pub expires_millis: Option<i64>,
    pub reason: Option<String>,
}

impl BanEntry {
    pub(crate) fn expired(&self, now_millis: i64) -> bool {
        self.expires_millis
            .is_some_and(|expires| expires <= now_millis)
    }
}

/// 名单里的一项 OP，带显示用的名字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpListEntry {
    pub name: String,
    pub entry: OpEntry,
}

/// 名单里的一项封禁，带显示用的名字（玩家封禁）或 IP（IP 封禁）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanListEntry {
    pub name: String,
    pub entry: BanEntry,
}

/// 四份名单在官方 `HashMap` 里的遍历顺序（见 [`HashOrder`]）：名单文件、`/banlist` 和
/// `/whitelist list` 按它排。
///
/// The four lists' iteration order in vanilla's `HashMap` (see [`HashOrder`]): the list files,
/// `/banlist` and `/whitelist list` follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListOrder {
    pub ops: HashOrder,
    pub player_bans: HashOrder,
    pub ip_bans: HashOrder,
    pub whitelist: HashOrder,
}

impl ListOrder {
    /// 按官方顺序列出 OP。 / The ops in vanilla's order.
    pub fn ops<'a>(
        &self,
        ops: &'a BTreeMap<Uuid, OpListEntry>,
    ) -> Vec<(&'a Uuid, &'a OpListEntry)> {
        sorted_by(&self.ops, ops.iter(), |(uuid, _)| uuid.to_string())
    }

    /// 按官方顺序列出玩家封禁。 / The player bans in vanilla's order.
    pub fn player_bans<'a>(
        &self,
        bans: &'a BTreeMap<Uuid, BanListEntry>,
    ) -> Vec<(&'a Uuid, &'a BanListEntry)> {
        sorted_by(&self.player_bans, bans.iter(), |(uuid, _)| uuid.to_string())
    }

    /// 按官方顺序列出 IP 封禁。 / The IP bans in vanilla's order.
    pub fn ip_bans<'a>(
        &self,
        bans: &'a BTreeMap<String, BanListEntry>,
    ) -> Vec<(&'a String, &'a BanListEntry)> {
        sorted_by(&self.ip_bans, bans.iter(), |(ip, _)| (*ip).clone())
    }

    /// 按官方顺序列出白名单。 / The whitelist in vanilla's order.
    pub fn whitelist<'a>(
        &self,
        whitelist: &'a BTreeMap<Uuid, NameAndId>,
    ) -> Vec<(&'a Uuid, &'a NameAndId)> {
        sorted_by(&self.whitelist, whitelist.iter(), |(uuid, _)| {
            uuid.to_string()
        })
    }
}

fn sorted_by<T>(
    order: &HashOrder,
    items: impl Iterator<Item = T>,
    key: impl Fn(&T) -> String,
) -> Vec<T> {
    let mut items: Vec<T> = items.collect();
    order.sort(&mut items, key);
    items
}

/// 所有管理名单和开关。世界线程持有唯一一份权威副本。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdminState {
    pub ops: BTreeMap<Uuid, OpListEntry>,
    pub player_bans: BTreeMap<Uuid, BanListEntry>,
    pub ip_bans: BTreeMap<String, BanListEntry>,
    pub whitelist: BTreeMap<Uuid, NameAndId>,
    /// 名单在官方 `HashMap` 里的遍历顺序，改名单时跟着改。
    pub order: ListOrder,
    /// 官方 `white-list`，由 `/whitelist on|off` 改，重启恢复 false。
    pub using_whitelist: bool,
    /// 官方 `enforce-whitelist`，官方默认关闭。Bamboo 没有这个配置项。
    pub enforce_whitelist: bool,
    /// 官方 `playerIdleTimeout`，单位是分钟，0 表示关闭。
    pub idle_timeout_minutes: i32,
    /// `/stop` 发的成功消息已经进了出站缓冲，这一 tick 末尾走现有关服流程。
    pub stop_requested: bool,
    /// 用 `/stop` 停服的玩家；控制台和管理接口停的是空的。
    /// The player whose `/stop` it was; empty for the console and the management protocol.
    pub stopped_by: Option<NameAndId>,
    /// 进过服的玩家档案，官方 `CachedUserNameToIdResolver`，存在 `usercache.json`。
    pub user_cache: UserCache,
}

pub(crate) type ProfileLookup = Box<dyn Fn(&str) -> Option<NameAndId> + Send + Sync>;

impl crate::global::Global {
    /// 在线模式下，管理命令和管理端口共享相同的档案缓存。
    /// Online administration commands and management requests share a profile cache.
    pub(crate) fn resolve_profile(&mut self, name: &str) -> Option<NameAndId> {
        if let Some(hit) = self.admin.known_player(name) {
            return Some(hit);
        }
        if name.is_empty() || name.len() > 16 || !name.bytes().all(|b| (33..127).contains(&b)) {
            return None;
        }
        let profile = self.profile_lookup.as_ref()?(name)?;
        self.admin.remember_player(&profile);
        Some(profile)
    }
}

impl AdminState {
    /// 官方 `operatorUserPermissions` 默认 OWNER（4）。
    pub const OP_LEVEL: u8 = 4;

    /// 官方 `CachedUserNameToIdResolver.add`：进服时记住档案，一个月后过期。
    pub fn remember_player(&mut self, player: &NameAndId) {
        self.user_cache.add(player.clone(), now_millis());
    }

    /// 官方 `CachedUserNameToIdResolver.get(String)` 的缓存部分：按小写名字查，过期的删掉
    /// 当作查不到。未命中时由连接层继续查询。
    pub fn known_player(&mut self, name: &str) -> Option<NameAndId> {
        self.user_cache.get(name, now_millis())
    }

    pub fn op(&self, uuid: Uuid) -> Option<OpEntry> {
        self.ops.get(&uuid).map(|entry| entry.entry)
    }

    /// 官方 `DedicatedPlayerList.canBypassPlayerLimit` → `ServerOpList.canBypassPlayerLimit`。
    /// 只有列在 OP 表里且 `bypassesPlayerLimit` 为真的玩家能越过人数上限。
    pub fn bypasses_player_limit(&self, uuid: Uuid) -> bool {
        self.ops
            .get(&uuid)
            .is_some_and(|entry| entry.entry.bypasses_player_limit)
    }

    /// 官方 `PlayerList.canPlayerLogin` 的顺序：玩家封禁、白名单、IP 封禁、满员。
    /// `online` 是当前玩家表的人数，由调用方给；满员那一步还要看
    /// `bypassesPlayerLimit`。
    ///
    /// Official `PlayerList.canPlayerLogin` order: player ban, whitelist, IP ban, full.
    pub fn login_refusal(
        &self,
        uuid: Uuid,
        ip: &str,
        now_millis: i64,
        online: usize,
        max_players: u32,
    ) -> Option<LoginRefusal> {
        if let Some(ban) = self.player_bans.get(&uuid)
            && !ban.entry.expired(now_millis)
        {
            return Some(LoginRefusal::PlayerBanned(ban.entry.clone()));
        }
        if self.using_whitelist
            && !self.ops.contains_key(&uuid)
            && !self.whitelist.contains_key(&uuid)
        {
            return Some(LoginRefusal::NotWhitelisted);
        }
        if let Some(ban) = self.ip_bans.get(ip)
            && !ban.entry.expired(now_millis)
        {
            return Some(LoginRefusal::IpBanned(ban.entry.clone()));
        }
        if online >= max_players as usize && !self.bypasses_player_limit(uuid) {
            return Some(LoginRefusal::ServerFull);
        }
        None
    }

    /// 官方 `MinecraftServer.kickUnlistedPlayers` 的条件。
    pub fn kicks_unlisted(&self) -> bool {
        self.enforce_whitelist && self.using_whitelist
    }

    /// `/op` 新建或改写条目。命令只在玩家还不是 OP 时走到新建这条路；
    /// 官方 `PlayerList.op` 改已有条目时会保留它的 `bypassesPlayerLimit`。
    /// `level` 是官方 `server.operatorUserPermissions()`，来自 `op-permission-level`。
    ///
    /// `level` is the official `server.operatorUserPermissions()`, from `op-permission-level`.
    pub fn op_player(&mut self, player: NameAndId, level: u8) {
        self.order.ops.insert(&player.uuid.to_string());
        self.ops
            .entry(player.uuid)
            .and_modify(|entry| {
                entry.entry.level = level;
                entry.name = player.name.clone();
            })
            .or_insert_with(|| OpListEntry {
                name: player.name,
                entry: OpEntry {
                    level,
                    bypasses_player_limit: false,
                },
            });
    }

    pub fn deop_player(&mut self, uuid: Uuid) -> bool {
        self.order.ops.remove(&uuid.to_string());
        self.ops.remove(&uuid).is_some()
    }

    /// 加一项玩家封禁（官方 `UserBanList.add`）。 / Add a player ban (vanilla `UserBanList.add`).
    pub fn ban_player(&mut self, uuid: Uuid, ban: BanListEntry) {
        self.order.player_bans.insert(&uuid.to_string());
        self.player_bans.insert(uuid, ban);
    }

    /// 解除玩家封禁；原来没有时返回假。 / Lift a player ban; false when there was none.
    pub fn pardon_player(&mut self, uuid: Uuid) -> bool {
        self.order.player_bans.remove(&uuid.to_string());
        self.player_bans.remove(&uuid).is_some()
    }

    /// 加一项 IP 封禁（官方 `IpBanList.add`）。 / Add an IP ban (vanilla `IpBanList.add`).
    pub fn ban_ip(&mut self, ip: String, ban: BanListEntry) {
        self.order.ip_bans.insert(&ip);
        self.ip_bans.insert(ip, ban);
    }

    /// 解除 IP 封禁；原来没有时返回假。 / Lift an IP ban; false when there was none.
    pub fn pardon_ip(&mut self, ip: &str) -> bool {
        self.order.ip_bans.remove(ip);
        self.ip_bans.remove(ip).is_some()
    }

    /// 加进白名单（官方 `UserWhiteList.add`）。 / Add to the whitelist (vanilla `UserWhiteList.add`).
    pub fn whitelist_player(&mut self, player: NameAndId) {
        self.order.whitelist.insert(&player.uuid.to_string());
        self.whitelist.insert(player.uuid, player);
    }

    /// 移出白名单；原来没有时返回假。 / Remove from the whitelist; false when absent.
    pub fn unwhitelist_player(&mut self, uuid: Uuid) -> bool {
        self.order.whitelist.remove(&uuid.to_string());
        self.whitelist.remove(&uuid).is_some()
    }

    /// `/whitelist reload`：官方 `UserWhiteList.load` 先 `clear()` 再按文件顺序放回去。
    ///
    /// `/whitelist reload`: vanilla `UserWhiteList.load` clears the map and puts the file's
    /// entries back in order.
    pub fn reload_whitelist(&mut self, entries: Vec<NameAndId>) {
        let keys: Vec<String> = entries.iter().map(|entry| entry.uuid.to_string()).collect();
        self.order.whitelist.reload(keys.iter().map(String::as_str));
        self.whitelist = entries
            .into_iter()
            .map(|entry| (entry.uuid, entry))
            .collect();
    }
}

/// 登录被拒绝的原因。带封禁项时客户端看到的是带原因和到期时间的翻译文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginRefusal {
    PlayerBanned(BanEntry),
    IpBanned(BanEntry),
    NotWhitelisted,
    /// 满员且不能绕过人数上限。
    ServerFull,
}

/// 一条翻译文本和它的参数。Login 阶段的断开原因是 JSON 文本，
/// Play 阶段是 NBT 文本组件，两边都用这个中间形式拼。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalText {
    pub key: &'static str,
    pub args: Vec<RefusalArg>,
    /// 到期时间的第二行，官方 `append` 到第一行后面。
    pub expiration: Option<(&'static str, String)>,
}

/// 翻译参数：字面文本或者另一条翻译文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefusalArg {
    Text(String),
    Translate(&'static str),
}

impl LoginRefusal {
    /// 官方 `PlayerList.canPlayerLogin` 产出的文本结构。
    pub fn text(&self) -> RefusalText {
        match self {
            Self::PlayerBanned(ban) => ban_text(
                "multiplayer.disconnect.banned.reason",
                "multiplayer.disconnect.banned.expiration",
                ban,
            ),
            Self::IpBanned(ban) => ban_text(
                "multiplayer.disconnect.banned_ip.reason",
                "multiplayer.disconnect.banned_ip.expiration",
                ban,
            ),
            Self::NotWhitelisted => RefusalText {
                key: "multiplayer.disconnect.not_whitelisted",
                args: Vec::new(),
                expiration: None,
            },
            Self::ServerFull => RefusalText {
                key: "multiplayer.disconnect.server_full",
                args: Vec::new(),
                expiration: None,
            },
        }
    }
}

fn ban_text(key: &'static str, expiration_key: &'static str, ban: &BanEntry) -> RefusalText {
    let reason = match &ban.reason {
        Some(reason) => RefusalArg::Text(reason.clone()),
        None => RefusalArg::Translate("multiplayer.disconnect.banned.reason.default"),
    };
    RefusalText {
        key,
        args: vec![reason],
        expiration: ban
            .expires
            .as_ref()
            .map(|expires| (expiration_key, expires.clone())),
    }
}

/// 启动时从磁盘读进来的全部名单，交给世界线程；之后每次变更也会发布一份。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdminSnapshot {
    pub ops: BTreeMap<Uuid, OpListEntry>,
    pub player_bans: BTreeMap<Uuid, BanListEntry>,
    pub ip_bans: BTreeMap<String, BanListEntry>,
    pub whitelist: BTreeMap<Uuid, NameAndId>,
    /// 名单在官方 `HashMap` 里的遍历顺序；读盘时按文件顺序放进一张新表。
    pub order: ListOrder,
    /// `/whitelist on|off` 改的开关，登录检查也读它。
    pub using_whitelist: bool,
}

impl AdminSnapshot {
    /// 变成世界线程里的权威副本。`enforce-whitelist` 和空闲超时按官方默认值，
    /// 重启后恢复；`/whitelist on|off` 的开关存在 `server.properties` 的 `white-list` 里。
    pub fn into_state(self) -> AdminState {
        AdminState {
            ops: self.ops,
            player_bans: self.player_bans,
            ip_bans: self.ip_bans,
            whitelist: self.whitelist,
            order: self.order,
            using_whitelist: self.using_whitelist,
            ..AdminState::default()
        }
    }
}

impl AdminSnapshot {
    /// 官方 `DedicatedPlayerList.canBypassPlayerLimit` → `ServerOpList.canBypassPlayerLimit`。
    /// 连接层的只读快照和世界线程的权威副本按同一条规则判断。
    pub fn bypasses_player_limit(&self, uuid: Uuid) -> bool {
        self.ops
            .get(&uuid)
            .is_some_and(|entry| entry.entry.bypasses_player_limit)
    }

    /// 官方 `PlayerList.canPlayerLogin` 的前三项：玩家封禁、白名单、IP 封禁。
    /// 连接层先查这三项，再由带锁的玩家表查人数和能不能绕过上限；
    /// 世界线程的权威副本把人数一起传进 [`AdminState::login_refusal`]，
    /// 两处用的是同一份 `bypasses_player_limit` 规则。
    pub fn login_refusal(&self, uuid: Uuid, ip: &str, now_millis: i64) -> Option<LoginRefusal> {
        if let Some(ban) = self.player_bans.get(&uuid)
            && !ban.entry.expired(now_millis)
        {
            return Some(LoginRefusal::PlayerBanned(ban.entry.clone()));
        }
        if self.using_whitelist
            && !self.ops.contains_key(&uuid)
            && !self.whitelist.contains_key(&uuid)
        {
            return Some(LoginRefusal::NotWhitelisted);
        }
        if let Some(ban) = self.ip_bans.get(ip)
            && !ban.entry.expired(now_millis)
        {
            return Some(LoginRefusal::IpBanned(ban.entry.clone()));
        }
        None
    }
}

impl AdminState {
    /// 发布给连接层的只读快照。
    pub fn snapshot(&self) -> AdminSnapshot {
        AdminSnapshot {
            ops: self.ops.clone(),
            player_bans: self.player_bans.clone(),
            ip_bans: self.ip_bans.clone(),
            whitelist: self.whitelist.clone(),
            order: self.order.clone(),
            using_whitelist: self.using_whitelist,
        }
    }
}

/// 登录准入判断到期时间用的当前时刻，单位毫秒。
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// 官方 `BanListEntry.DATE_FORMAT` 是 `yyyy-MM-dd HH:mm:ss Z`。
/// 写入使用该时刻的本地时区偏移，读取使用文本携带的偏移。
/// Write the local offset at the instant and parse the offset supplied in the file.
pub const BAN_DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S %z";

/// 把毫秒时间戳按服务端本地时区写成官方的日期文本。
/// Format a millisecond timestamp in the server time zone.
pub fn ban_date(millis: i64) -> String {
    if let Some(time) = chrono::DateTime::from_timestamp_millis(millis) {
        return time
            .with_timezone(&chrono::Local)
            .format(BAN_DATE_FORMAT)
            .to_string();
    }
    // 毫秒值超出本地日历能表示的范围时，仍保留原时刻。
    // Preserve the instant even outside the range of the local calendar.
    let seconds = millis.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let within = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} +0000",
        within / 3600,
        within / 60 % 60,
        within % 60
    )
}

/// 官方日期文本到毫秒。解析失败时由名单读取方补创建时间或清空到期时间。
pub fn parse_ban_date(text: &str) -> Option<i64> {
    if !text.is_char_boundary(20) || text.len() < 20 {
        return None;
    }
    let number = |start: usize, end: usize| -> Option<i64> { text.get(start..end)?.parse().ok() };
    let year = number(0, 4)?;
    let month = number(5, 7)?;
    let day = number(8, 10)?;
    let hour = number(11, 13)?;
    let minute = number(14, 16)?;
    let second = number(17, 19)?;
    let offset = parse_zone_offset(text.get(20..)?)?;
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - offset) * 1000)
}

fn parse_zone_offset(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => (1, text),
    };
    let digits: String = digits.chars().filter(|c| c.is_ascii_digit()).collect();
    let (hours, minutes) = match digits.len() {
        2 => (digits.parse::<i64>().ok()?, 0),
        4 => (
            digits.get(..2)?.parse().ok()?,
            digits.get(2..)?.parse().ok()?,
        ),
        _ => return None,
    };
    Some(sign * (hours * 3600 + minutes * 60))
}

/// Howard Hinnant 的 civil calendar 换算，1970-01-01 是第 0 天。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let month_prime = month + i64::from(month > 2) * (-3) + i64::from(month <= 2) * 9;
    let doy = (153 * month_prime + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}

/// `usercache.json` 的一条：官方 `CachedUserNameToIdResolver.GameProfileInfo` 落盘的部分。
///
/// One `usercache.json` entry: the saved part of vanilla
/// `CachedUserNameToIdResolver.GameProfileInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserCacheEntry {
    pub player: NameAndId,
    /// `expirationDate`，毫秒时间戳。
    ///
    /// `expirationDate` as a millisecond timestamp.
    pub expires: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedProfile {
    entry: UserCacheEntry,
    /// `lastAccess`：越大越近用过，存盘时按它从大到小排。
    ///
    /// `lastAccess`: larger is more recent; saving sorts by it, largest first.
    last_access: u64,
}

/// 官方 `CachedUserNameToIdResolver` 的名字→档案缓存：按 UUID 和小写名字各存一份，
/// 存盘写最近用过的 1000 条。
///
/// Vanilla `CachedUserNameToIdResolver`'s name-to-profile cache: kept by UUID and by
/// lowercase name, saving the 1000 most recently used entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserCache {
    by_uuid: HashMap<Uuid, CachedProfile>,
    by_name: HashMap<String, Uuid>,
    /// `operationCount`。
    operations: u64,
    /// 有改动还没交给连接层写盘（官方 `add` 和删掉过期项后立刻 `save`）。
    ///
    /// Changed and not yet handed to the connection layer (vanilla `add` and expiry
    /// removal `save` right away).
    dirty: bool,
}

impl UserCache {
    /// `save` 最多写这么多条（`getTopMRUProfiles(1000)`）。
    ///
    /// The most entries `save` writes (`getTopMRUProfiles(1000)`).
    pub const SAVED: usize = 1000;

    /// 官方构造器：文件里的顺序是最近用过的在前，倒过来逐条 `safeAdd`，过期的也留着。
    ///
    /// The vanilla constructor: the file lists the most recent first, so entries are
    /// `safeAdd`ed in reverse, expired ones included.
    pub fn load(entries: Vec<UserCacheEntry>) -> Self {
        let mut cache = Self::default();
        for entry in entries.into_iter().rev() {
            cache.safe_add(entry);
        }
        cache
    }

    pub(crate) fn by_id(&self, id: Uuid) -> Option<NameAndId> {
        self.by_uuid
            .get(&id)
            .map(|entry| entry.entry.player.clone())
    }

    fn next_operation(&mut self) -> u64 {
        self.operations += 1;
        self.operations
    }

    fn safe_add(&mut self, entry: UserCacheEntry) {
        let last_access = self.next_operation();
        let uuid = entry.player.uuid;
        self.by_name.insert(entry.player.name.to_lowercase(), uuid);
        self.by_uuid
            .insert(uuid, CachedProfile { entry, last_access });
    }

    /// `addInternal`：过期时间是现在加一个月（`Calendar.add(MONTH, 1)`，按 UTC）。
    ///
    /// `addInternal`: expires one month from now (`Calendar.add(MONTH, 1)`, in UTC).
    pub fn add(&mut self, player: NameAndId, now: i64) {
        self.safe_add(UserCacheEntry {
            player,
            expires: add_one_month(now),
        });
        self.dirty = true;
    }

    /// `get(String)` 的缓存部分：命中就记一次访问；`now >= expires` 的删掉并标脏。
    ///
    /// The cache part of `get(String)`: a hit records an access; an entry with
    /// `now >= expires` is removed and marks the cache dirty.
    pub fn get(&mut self, name: &str, now: i64) -> Option<NameAndId> {
        let key = name.to_lowercase();
        let uuid = *self.by_name.get(&key)?;
        let Some(profile) = self.by_uuid.get(&uuid) else {
            self.by_name.remove(&key);
            return None;
        };
        if now >= profile.entry.expires {
            let stored = profile.entry.player.name.to_lowercase();
            self.by_uuid.remove(&uuid);
            self.by_name.remove(&stored);
            self.by_name.remove(&key);
            self.dirty = true;
            return None;
        }
        let access = self.next_operation();
        let profile = self.by_uuid.get_mut(&uuid)?;
        profile.last_access = access;
        Some(profile.entry.player.clone())
    }

    /// `getTopMRUProfiles(1000)`：最近用过的在前。
    ///
    /// `getTopMRUProfiles(1000)`: most recently used first.
    pub fn saved_entries(&self) -> Vec<UserCacheEntry> {
        let mut profiles: Vec<&CachedProfile> = self.by_uuid.values().collect();
        profiles.sort_by_key(|profile| std::cmp::Reverse(profile.last_access));
        profiles
            .into_iter()
            .take(Self::SAVED)
            .map(|profile| profile.entry.clone())
            .collect()
    }

    /// 取走「有改动要写盘」的标记。
    ///
    /// Take the "needs writing" flag.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

/// `Calendar.add(MONTH, 1)`：月份加一，日子超过下个月的天数时落在月末，时分秒不变。
///
/// `Calendar.add(MONTH, 1)`: one month later, clamped to the end of a shorter month,
/// keeping the time of day.
fn add_one_month(millis: i64) -> i64 {
    let days = millis.div_euclid(86_400_000);
    let within = millis.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (year, month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_month_first = days_from_civil(year, month, 1);
    let following_first = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    let length = following_first - next_month_first;
    let day = day.min(length);
    days_from_civil(year, month, day)
        .saturating_mul(86_400_000)
        .saturating_add(within)
}

/// 世界线程交给连接层的名单变更。每个文件只在真的变了时写。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AdminChanges {
    pub ops: bool,
    pub player_bans: bool,
    pub ip_bans: bool,
    pub whitelist: bool,
    /// `white-list` 开关变了：登录用的快照要跟上（写回配置走 `StoreProperty`）。
    pub using_whitelist: bool,
}

impl AdminChanges {
    pub fn any(&self) -> bool {
        self.ops || self.player_bans || self.ip_bans || self.whitelist || self.using_whitelist
    }

    pub fn merge(&mut self, other: Self) {
        self.ops |= other.ops;
        self.player_bans |= other.player_bans;
        self.ip_bans |= other.ip_bans;
        self.whitelist |= other.whitelist;
        self.using_whitelist |= other.using_whitelist;
    }
}

/// 换掉登录用的快照，并写回变动过的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminUpdate {
    pub snapshot: AdminSnapshot,
    pub changes: AdminChanges,
}

/// 世界线程发给连接层写盘任务的消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminMessage {
    Update(Box<AdminUpdate>),
    /// `/whitelist reload` 让连接层重新读盘，再把结果送回来。
    ReloadWhitelist,
    /// 官方 `CachedUserNameToIdResolver.save`：把最近用过的档案写进 `usercache.json`。
    ///
    /// Vanilla `CachedUserNameToIdResolver.save`: write the most recently used profiles
    /// to `usercache.json`.
    SaveUserCache(Vec<UserCacheEntry>),
    /// 官方 `Settings.update`：命令改了会持久化的 `server.properties` 项，让连接层写回文件。
    ///
    /// Official `Settings.update`: a command changed a persisted `server.properties`
    /// entry; the connection layer writes it back to the file.
    StoreProperty {
        key: &'static str,
        value: String,
    },
    /// 服务器列表和登录用的几项设置改了。
    /// Settings used by the server list and by logins have changed.
    Network(crate::management::NetworkSettings),
}

/// 收大事记的人，在世界线程上调用：只许记在内存里，不能等磁盘。
/// Takes what belongs in the timeline, on the world thread: it may only note it in memory, never
/// wait for a disk.
pub(crate) type Notes = Box<dyn Fn(Note) + Send>;

/// 一条命令改了什么，是谁发的。 / What a command changed, and who sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// 空的是控制台，远程控制台也算。 / `None` is the console, the remote one included.
    pub by: Option<NameAndId>,
    pub what: Noted,
}

/// 命令改的东西。 / What a command changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Noted {
    /// 一项设置、规则或世界的样子。 / A setting, a rule or something about the world.
    Changed {
        area: NotedArea,
        what: &'static str,
        from: String,
        to: String,
    },
    /// 名单上加了、去了一个人（IP 名单是地址）。
    /// Someone (an address on the IP list) was put on a list or taken off it.
    Roster {
        list: crate::management::roster::List,
        add: bool,
        name: String,
    },
}

/// 改的是哪一类。 / The kind of thing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotedArea {
    Settings,
    Rule,
    World,
}

/// `/whitelist reload` 读回来的白名单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhitelistReload {
    /// 文件里的条目，按文件顺序（重复的 UUID 后面的覆盖前面的值、位置留在第一次）。
    ///
    /// The file's entries in file order (a repeated UUID overrides the value and keeps the
    /// first position).
    pub entries: Vec<NameAndId>,
}

/// 名单和用户缓存的启动参数。`/whitelist reload` 的读盘结果走
/// `Inbound::WhitelistReload`，和别的世界消息同一条队列。
#[derive(Debug)]
pub struct AdminInit {
    pub snapshot: AdminSnapshot,
    /// 启动时读到的 `usercache.json`，文件里的顺序。
    ///
    /// `usercache.json` as read at start-up, in file order.
    pub user_cache: Vec<UserCacheEntry>,
    pub messages: Option<mpsc::Sender<AdminMessage>>,
}

impl AdminInit {
    /// 取走启动参数，留一份空的占位。`Server::run` 只调用一次。
    pub fn split(&mut self) -> Self {
        Self {
            snapshot: std::mem::take(&mut self.snapshot),
            user_cache: std::mem::take(&mut self.user_cache),
            messages: self.messages.take(),
        }
    }
}

/// 官方 26.3 `version.json` 里没有单独进 `mc-bamboo-data` 的固定字段。
pub const SERIES: &str = "main";
pub const BUILD_TIME: &str = "2026-09-15T11:20:48+00:00";
pub const PACK_RESOURCE: &str = "97.1";
pub const PACK_DATA: &str = "121.0";

/// 集成测试用的桥：把命令树序列化成 `commands.json` 的形状。
#[doc(hidden)]
pub mod tests {
    use mc_bamboo_command::{ArgumentType, NodeKind, StringKind};

    /// 返回 `{"op": {...}, ...}`，只包含 `roots` 里点名的根节点。
    pub fn command_tree_json(roots: &[&str]) -> String {
        let graph = &crate::command::commands().graph;
        let mut out = serde_json::Map::new();
        for &name in roots {
            let node = graph.node(graph.root()).children.iter().copied().find(
                |&child| matches!(&graph.node(child).kind, NodeKind::Literal(text) if text == name),
            );
            if let Some(node) = node {
                out.insert(name.to_owned(), node_json(graph, node));
            }
        }
        serde_json::Value::Object(out).to_string()
    }

    fn node_json(graph: &mc_bamboo_command::CommandGraph, id: usize) -> serde_json::Value {
        let node = graph.node(id);
        let mut out = serde_json::Map::new();
        match &node.kind {
            NodeKind::Root => {
                out.insert("type".to_owned(), "root".into());
            }
            NodeKind::Literal(_) => {
                out.insert("type".to_owned(), "literal".into());
            }
            NodeKind::Argument { name: _, kind } => {
                out.insert("type".to_owned(), "argument".into());
                out.insert("parser".to_owned(), kind.parser_name().into());
                if let Some(properties) = argument_properties(kind) {
                    out.insert("properties".to_owned(), properties);
                }
            }
        }
        if node.executable {
            out.insert("executable".to_owned(), true.into());
        }
        if node.requires > 0 {
            let level = match node.requires {
                1 => "moderators",
                2 => "gamemasters",
                3 => "admins",
                _ => "owners",
            };
            out.insert(
                "permissions".to_owned(),
                serde_json::json!({
                    "type": "minecraft:require",
                    "permission": {
                        "type": "minecraft:command_level",
                        "level": level,
                    },
                }),
            );
        }
        if let Some(redirect) = node.redirect {
            out.insert("redirect".to_owned(), redirect.into());
        }
        if !node.children.is_empty() {
            let mut children = serde_json::Map::new();
            for &child in &node.children {
                let child_node = graph.node(child);
                let key = match &child_node.kind {
                    NodeKind::Literal(text) => text.clone(),
                    NodeKind::Argument { name, .. } => name.clone(),
                    NodeKind::Root => "root".to_owned(),
                };
                children.insert(key, node_json(graph, child));
            }
            out.insert("children".to_owned(), serde_json::Value::Object(children));
        }
        serde_json::Value::Object(out)
    }

    fn argument_properties(kind: &ArgumentType) -> Option<serde_json::Value> {
        Some(match *kind {
            ArgumentType::Integer { min, max } => {
                // 官方报告省略 IntegerArgumentType 的默认值（min = i32::MIN，max = i32::MAX）。
                match (min, max) {
                    (i32::MIN, i32::MAX) => return None,
                    (_, i32::MAX) => serde_json::json!({ "min": min }),
                    (i32::MIN, _) => serde_json::json!({ "max": max }),
                    _ => serde_json::json!({ "min": min, "max": max }),
                }
            }
            ArgumentType::String(StringKind::SingleWord) => {
                serde_json::json!({ "type": "word" })
            }
            ArgumentType::String(StringKind::Quotable) => {
                serde_json::json!({ "type": "phrase" })
            }
            ArgumentType::String(StringKind::Greedy) => {
                serde_json::json!({ "type": "greedy" })
            }
            ArgumentType::Entity {
                single,
                players_only,
            } => serde_json::json!({
                "type": if players_only { "players" } else { "entities" },
                "amount": if single { "single" } else { "multiple" },
            }),
            ArgumentType::Resource { registry } | ArgumentType::ResourceSelector { registry } => {
                serde_json::json!({ "registry": registry })
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;

    fn player(n: u128, name: &str) -> NameAndId {
        NameAndId {
            uuid: Uuid::from_u128(n),
            name: name.to_owned(),
        }
    }

    /// `Calendar.add(MONTH, 1)`：日子落在下个月里，超出时取月末（闰年二月 29 日），时刻不变。
    ///
    /// `Calendar.add(MONTH, 1)`: the day lands in the next month, clamped to its end (29
    /// February in a leap year), keeping the time of day.
    #[test]
    fn expiry_is_one_calendar_month_later() {
        let at = |text: &str| parse_ban_date(text).unwrap();
        assert_eq!(
            add_one_month(at("2026-01-31 23:59:58 +0000")),
            at("2026-02-28 23:59:58 +0000")
        );
        assert_eq!(
            add_one_month(at("2028-01-30 01:02:03 +0000")),
            at("2028-02-29 01:02:03 +0000")
        );
        assert_eq!(
            add_one_month(at("2026-12-15 12:00:00 +0000")),
            at("2027-01-15 12:00:00 +0000")
        );
    }

    /// 文件里最近用过的在前，读进来再存回去顺序不变；查一次就排到最前；过期的查不到并删掉；
    /// 存盘只写最近的 1000 条。
    ///
    /// The file lists the most recent first and survives a load and save unchanged; a lookup
    /// moves an entry to the front; an expired entry is not found and is removed; saving
    /// keeps the 1000 most recent.
    #[test]
    fn user_cache_keeps_the_official_recency_order() {
        let entry = |n, name: &str, expires| UserCacheEntry {
            player: player(n, name),
            expires,
        };
        let file = vec![
            entry(1, "Newest", 2_000),
            entry(2, "Middle", 2_000),
            entry(3, "Stale", 500),
        ];
        let mut cache = UserCache::load(file.clone());
        assert_eq!(cache.saved_entries(), file);
        assert!(!cache.take_dirty());

        assert_eq!(cache.get("MIDDLE", 1_000), Some(player(2, "Middle")));
        assert_eq!(
            cache.saved_entries(),
            vec![file[1].clone(), file[0].clone(), file[2].clone()]
        );
        assert!(!cache.take_dirty());

        assert_eq!(cache.get("stale", 1_000), None);
        assert!(cache.take_dirty());
        assert_eq!(cache.saved_entries().len(), 2);

        cache.add(player(4, "Joined"), 0);
        assert!(cache.take_dirty());
        assert_eq!(cache.saved_entries()[0].player, player(4, "Joined"));
        assert_eq!(cache.saved_entries()[0].expires, add_one_month(0));

        for n in 0..UserCache::SAVED as u128 {
            cache.add(player(100 + n, &format!("p{n}")), 0);
        }
        let saved = cache.saved_entries();
        assert_eq!(saved.len(), UserCache::SAVED);
        assert!(saved.iter().all(|entry| entry.player.uuid.as_u128() >= 100));
    }

    fn ban(expires: Option<&str>) -> BanEntry {
        BanEntry {
            created: "2026-09-15 11:20:48 +0000".to_owned(),
            source: "Server".to_owned(),
            expires: expires.map(str::to_owned),
            expires_millis: expires.and_then(parse_ban_date),
            reason: Some("testing".to_owned()),
        }
    }

    #[test]
    fn login_refusal_follows_the_official_order() {
        let uuid = Uuid::from_u128(1);
        let mut state = AdminState::default();
        state.player_bans.insert(
            uuid,
            BanListEntry {
                name: "Kitten".to_owned(),
                entry: ban(None),
            },
        );
        state.ip_bans.insert(
            "127.0.0.1".to_owned(),
            BanListEntry {
                name: "127.0.0.1".to_owned(),
                entry: ban(None),
            },
        );
        assert!(
            matches!(
                state.login_refusal(uuid, "127.0.0.1", 0, 1, 1),
                Some(LoginRefusal::PlayerBanned(_))
            ),
            "玩家封禁排在白名单、IP 封禁和满员之前"
        );
        state.player_bans.clear();
        assert!(
            matches!(
                state.login_refusal(uuid, "127.0.0.1", 0, 1, 1),
                Some(LoginRefusal::IpBanned(_))
            ),
            "IP 封禁排在满员之前"
        );
        state.ip_bans.clear();
        assert_eq!(
            state.login_refusal(uuid, "127.0.0.1", 0, 1, 1),
            Some(LoginRefusal::ServerFull),
            "满员是最后一项"
        );
        assert_eq!(state.login_refusal(uuid, "127.0.0.1", 0, 0, 1), None);
    }

    #[test]
    fn only_an_op_with_bypasses_player_limit_gets_into_a_full_server() {
        let allowed = Uuid::from_u128(1);
        let plain_op = Uuid::from_u128(2);
        let stranger = Uuid::from_u128(3);
        let mut state = AdminState::default();
        state.ops.insert(
            allowed,
            OpListEntry {
                name: "Allowed".to_owned(),
                entry: OpEntry {
                    level: 4,
                    bypasses_player_limit: true,
                },
            },
        );
        state.ops.insert(
            plain_op,
            OpListEntry {
                name: "Plain".to_owned(),
                entry: OpEntry {
                    level: 4,
                    bypasses_player_limit: false,
                },
            },
        );

        assert_eq!(state.login_refusal(allowed, "127.0.0.1", 0, 1, 1), None);
        assert_eq!(
            state.login_refusal(plain_op, "127.0.0.1", 0, 1, 1),
            Some(LoginRefusal::ServerFull)
        );
        assert_eq!(
            state.login_refusal(stranger, "127.0.0.1", 0, 1, 1),
            Some(LoginRefusal::ServerFull)
        );

        // `/op`、`/deop` 改的是同一份权威副本，世界线程的复查即时生效。
        state.op_player(
            NameAndId {
                uuid: stranger,
                name: "NewOp".to_owned(),
            },
            AdminState::OP_LEVEL,
        );
        assert_eq!(
            state.login_refusal(stranger, "127.0.0.1", 0, 1, 1),
            Some(LoginRefusal::ServerFull),
            "新 OP 默认不绕过人数上限"
        );
        assert!(state.deop_player(allowed));
        assert_eq!(
            state.login_refusal(allowed, "127.0.0.1", 0, 1, 1),
            Some(LoginRefusal::ServerFull)
        );
        // 连接层的只读快照按同一条规则判断。
        let snapshot = state.snapshot();
        assert!(!snapshot.bypasses_player_limit(plain_op));
        state
            .ops
            .get_mut(&plain_op)
            .unwrap()
            .entry
            .bypasses_player_limit = true;
        assert!(state.snapshot().bypasses_player_limit(plain_op));
    }

    #[test]
    fn whitelist_lets_ops_and_listed_players_through() {
        let listed = Uuid::from_u128(1);
        let op = Uuid::from_u128(2);
        let stranger = Uuid::from_u128(3);
        let mut state = AdminState {
            using_whitelist: true,
            ..Default::default()
        };
        state.whitelist.insert(
            listed,
            NameAndId {
                uuid: listed,
                name: "Listed".to_owned(),
            },
        );
        state.ops.insert(
            op,
            OpListEntry {
                name: "Op".to_owned(),
                entry: OpEntry {
                    level: 4,
                    bypasses_player_limit: false,
                },
            },
        );
        assert_eq!(state.login_refusal(listed, "127.0.0.1", 0, 0, 1), None);
        assert_eq!(state.login_refusal(op, "127.0.0.1", 0, 0, 1), None);
        assert_eq!(
            state.login_refusal(stranger, "127.0.0.1", 0, 0, 1),
            Some(LoginRefusal::NotWhitelisted),
            "白名单排在满员之前"
        );
        assert!(!state.kicks_unlisted());
        state.enforce_whitelist = true;
        assert!(state.kicks_unlisted());
    }

    #[test]
    fn expired_bans_do_not_block_login() {
        let uuid = Uuid::from_u128(1);
        let mut state = AdminState::default();
        let past = "2020-01-01 00:00:00 +0000";
        state.player_bans.insert(
            uuid,
            BanListEntry {
                name: "Kitten".to_owned(),
                entry: ban(Some(past)),
            },
        );
        assert_eq!(
            state.login_refusal(uuid, "127.0.0.1", 1_800_000_000_000, 0, 1),
            None
        );
    }
}
