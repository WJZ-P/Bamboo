//! 桌面端和网页面板「玩家」页要的管理名单：改一条的参数，和服务器停着时从文件里看的办法。
//!
//! The admin lists for the "players" page of the desktop app and the web panel: the argument of
//! one change, and how to look at the lists while the server is stopped.

use std::path::Path;

use mc_bamboo_game::{admin, management::roster};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
    /// IP 封禁，`banned-ips.json`；只能解除。 / IP bans, which can only be lifted.
    IpBans,
}

/// 名单上的一处改动。加人给 `id`（在线的）或 `name`，移除给 `id` 或 `ip`。
///
/// One change to a list. Adding takes the `id` of an online player or a `name`; removing takes
/// an `id` or an `ip`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterChange {
    /// 改哪一份。 / Which list.
    pub list: Roster,
    /// 加进去还是移除。 / Add or remove.
    pub add: bool,
    /// 玩家的 UUID。 / The player's UUID.
    pub id: Option<String>,
    /// 玩家的名字。 / The player's name.
    pub name: Option<String>,
    /// 被封的 IP。 / The banned IP.
    pub ip: Option<String>,
    /// 封禁理由，会显示给玩家。 / The ban reason shown to the player.
    pub reason: Option<String>,
}

impl RosterChange {
    /// 封禁理由最多这么多个字，和封禁文件里手写的比够长了。
    /// The longest accepted ban reason, in characters.
    const MAX_REASON: usize = 256;

    pub(crate) fn argument(self, proxied: bool) -> Value {
        json!({
            "list": match self.list {
                Roster::Operators => "operators",
                Roster::Whitelist => "allowlist",
                Roster::Bans => "bans",
                Roster::IpBans => "ip_bans",
            },
            "action": if self.add { "add" } else { "remove" },
            "id": self.id,
            "name": self.name,
            "ip": self.ip,
            "reason": self.reason.map(|text| {
                text.trim().chars().take(Self::MAX_REASON).collect::<String>()
            }),
            "proxied": proxied,
        })
    }
}

/// 服务器停着时名单文件里的内容，格式和 [`crate::ServerHandle::rosters`] 一样；只读。
///
/// The lists on disk while the server is stopped, in the shape of
/// [`crate::ServerHandle::rosters`]. Read only.
pub fn saved_rosters(directory: &Path, files: &ConfigFiles) -> Value {
    let mut snapshot = ListDirectory::at(directory).load();
    snapshot.using_whitelist = files.official.white_list;
    roster::view(&snapshot.into_state(), admin::now_millis())
}
