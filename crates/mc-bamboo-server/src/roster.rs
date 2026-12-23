//! 桌面端和网页面板「玩家」页要的管理名单：改一条的参数，和服务器停着时从文件里看的办法。
//!
//! The admin lists for the "players" page of the desktop app and the web panel: the argument of
//! one change, and how to look at the lists while the server is stopped.

use std::path::Path;

use mc_bamboo_game::{
    admin,
    management::roster::{Change, List, Refusal, Rosters, Subject},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{config_files::ConfigFiles, lists::ListDirectory};

/// 哪一份名单。 / Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Roster {
    /// 管理员，`ops.json`。 / Operators.
    Operators,
    /// 白名单，`whitelist.json`。 / The whitelist.
    Whitelist,
    /// 玩家封禁，`banned-players.json`。 / Player bans.
    Bans,
    /// IP 封禁，`banned-ips.json`；封人时一起封，这里只能解除。
    /// IP bans. They are made by banning a player and can only be lifted here.
    IpBans,
}

impl From<Roster> for List {
    fn from(list: Roster) -> Self {
        match list {
            Roster::Operators => Self::Operators,
            Roster::Whitelist => Self::Whitelist,
            Roster::Bans => Self::Bans,
            Roster::IpBans => Self::IpBans,
        }
    }
}

impl From<List> for Roster {
    fn from(list: List) -> Self {
        match list {
            List::Operators => Self::Operators,
            List::Whitelist => Self::Whitelist,
            List::Bans => Self::Bans,
            List::IpBans => Self::IpBans,
        }
    }
}

/// 名单上的一处改动。加人给 `id`（来过的）或 `name`，移除给 `id` 或 `ip`；开关整份白名单只给
/// `list` 和 `enabled`。
///
/// One change to a list. Adding takes the `id` of someone who has been here or a `name`; removing
/// takes an `id` or an `ip`. Turning the whole whitelist on or off takes only `list` and
/// `enabled`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RosterChange {
    /// 改哪一份。 / Which list.
    pub list: Roster,
    /// 加进去还是移除。 / Add or remove.
    pub add: Option<bool>,
    /// 开关整份白名单。 / Turn the whole whitelist on or off.
    pub enabled: Option<bool>,
    /// 玩家的 UUID。 / The player's UUID.
    pub id: Option<String>,
    /// 玩家的名字。 / The player's name.
    pub name: Option<String>,
    /// 被封的 IP。 / The banned IP.
    pub ip: Option<String>,
    /// 封禁理由，会显示给玩家。 / The ban reason shown to the player.
    pub reason: Option<String>,
    /// 封到什么时候，Unix 毫秒；不给就是永久。
    /// When the ban ends, in Unix milliseconds; absent is forever.
    pub until_ms: Option<u64>,
}

/// 名单没能改。 / Why a list was not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RosterError {
    /// 请求本身不对：缺了东西，或者对不上这份名单。 / The request itself makes no sense.
    Malformed,
    /// 不是玩家名字的样子。 / Not a player name.
    BadName,
    /// 封禁的结束时间已经过了。 / The ban would already be over.
    Past,
    /// 没有这个 UUID 的人。 / Nobody with this UUID.
    UnknownId,
    /// Mojang 那里没有这个人，或者连不上。 / Mojang does not know the name or cannot be reached.
    UnknownName(String),
    /// 开着代理转发，又没来过。 / Behind a proxy and never here.
    NeverJoined(String),
    /// 服务器停了。 / The server has stopped.
    Stopped,
}

/// 封禁理由最多这么多个字，和封禁文件里手写的比够长了。
/// The longest accepted ban reason, in characters.
pub const MAX_REASON: usize = 256;

/// 封禁能写的最晚时刻：再晚官方的日期格式就写不下了（公元 9999 年底）。
/// The latest end a ban can have; vanilla's date format holds no year after 9999.
const LATEST: u64 = 253_402_214_400_000;

/// 去掉两头的空白，太长的截断。 / Trimmed, and cut when too long.
pub fn reason(text: &str) -> String {
    text.trim().chars().take(MAX_REASON).collect()
}

/// 核对封禁的结束时间。 / Check when a ban ends.
pub fn until(ms: u64) -> Result<i64, RosterError> {
    let ms = ms.min(LATEST) as i64;
    if ms <= admin::now_millis() {
        return Err(RosterError::Past);
    }
    Ok(ms)
}

impl RosterChange {
    /// 核对好再交给世界线程。 / Checked before it goes to the world thread.
    pub(crate) fn check(self, proxied: bool) -> Result<Change, RosterError> {
        let list = List::from(self.list);
        if let Some(on) = self.enabled {
            let alone = self.add.is_none() && self.id.is_none() && self.name.is_none();
            return if list == List::Whitelist && alone {
                Ok(Change::Whitelist(on))
            } else {
                Err(RosterError::Malformed)
            };
        }
        let id = self
            .id
            .map(|id| id.parse::<Uuid>().map_err(|_| RosterError::Malformed))
            .transpose()?;
        match (self.add.ok_or(RosterError::Malformed)?, list) {
            (false, List::IpBans) => Ok(Change::PardonIp(self.ip.ok_or(RosterError::Malformed)?)),
            (false, _) => Ok(Change::Remove {
                list,
                id: id.ok_or(RosterError::Malformed)?,
            }),
            (true, List::IpBans) => Err(RosterError::Malformed),
            (true, _) => {
                let who = match (id, self.name) {
                    (Some(id), _) => Subject::Id(id),
                    (None, Some(name)) => {
                        let fits = (1..=16).contains(&name.len());
                        if !fits || !name.bytes().all(|byte| byte.is_ascii_graphic()) {
                            return Err(RosterError::BadName);
                        }
                        Subject::Name { name, proxied }
                    }
                    (None, None) => return Err(RosterError::Malformed),
                };
                Ok(Change::Add {
                    list,
                    who,
                    reason: self.reason.as_deref().map(reason),
                    until_ms: self.until_ms.map(until).transpose()?,
                })
            }
        }
    }
}

impl RosterError {
    pub(crate) fn of(refusal: Refusal, name: String) -> Self {
        match refusal {
            Refusal::AskMojang => Self::UnknownName(name),
            Refusal::NeverJoined => Self::NeverJoined(name),
            Refusal::UnknownId => Self::UnknownId,
        }
    }
}

/// 服务器停着时名单文件里的内容，格式和 [`crate::ServerHandle::rosters`] 一样；只读。
///
/// The lists on disk while the server is stopped, in the shape of
/// [`crate::ServerHandle::rosters`]. Read only.
pub fn saved_rosters(directory: &Path, files: &ConfigFiles) -> Rosters {
    let mut snapshot = ListDirectory::at(directory).load();
    snapshot.using_whitelist = files.official.white_list;
    Rosters::of(&snapshot.into_state(), admin::now_millis())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn checked(change: Value) -> Result<Change, RosterError> {
        let change: RosterChange = serde_json::from_value(change).unwrap();
        change.check(false)
    }

    #[test]
    fn requests_are_checked_before_they_reach_the_world() {
        let id = Uuid::from_u128(7);
        let add = checked(json!({
            "list": "bans", "add": true, "id": id.to_string(),
            "reason": format!("  {}  ", "长".repeat(300)), "untilMs": 4_102_444_800_000_u64,
        }));
        let Ok(Change::Add {
            reason, until_ms, ..
        }) = add
        else {
            panic!("{add:?}");
        };
        assert_eq!(reason.unwrap().chars().count(), MAX_REASON);
        assert_eq!(until_ms, Some(4_102_444_800_000));
        assert_eq!(
            checked(json!({"list": "whitelist", "enabled": true})),
            Ok(Change::Whitelist(true))
        );
        for (change, error) in [
            (
                json!({"list": "bans", "enabled": true}),
                RosterError::Malformed,
            ),
            (json!({"list": "whitelist"}), RosterError::Malformed),
            (
                json!({"list": "ipBans", "add": true, "ip": "192.0.2.1"}),
                RosterError::Malformed,
            ),
            (
                json!({"list": "bans", "add": true, "name": "Alex", "untilMs": 5}),
                RosterError::Past,
            ),
        ] {
            assert_eq!(checked(change.clone()), Err(error), "{change}");
        }
        for name in ["", "two words", "line\nbreak", "名字", "seventeen_letters"] {
            let change = json!({"list": "whitelist", "add": true, "name": name});
            assert_eq!(checked(change), Err(RosterError::BadName), "{name}");
        }
        assert!(
            serde_json::from_value::<RosterChange>(json!({"list": "bans", "level": 4})).is_err()
        );
    }
}
