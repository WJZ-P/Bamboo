//! 对在线的人做的事（说句话、踢、封、改模式、传送）和四份管理名单。
//! What can be done to players online (message, kick, ban, mode, teleport) and the four admin
//! lists.

use std::time::Duration;

use mc_bamboo_server::RosterChange;
use serde::Deserialize;
use serde_json::Value;
use tokio::task;
use tracing::info;

use super::{
    Context,
    world::{GameModeName, Place},
};
use crate::text::{Answer, Text, not_yet, text};

/// 改名单最多等世界线程这么久：正版服查一个没见过的名字要联网。
/// How long a list change waits for the world thread; looking up a new name goes online.
const ROSTER_WAIT: Duration = Duration::from_secs(45);

/// 对几个在线的人做一件事。 / One action on players online.
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[expect(dead_code, reason = "接口已定，还没接上")]
pub enum PlayerAction {
    Message {
        text: String,
    },
    Kick {
        reason: String,
    },
    Ban {
        reason: String,
        /// 空的是永久。 / Empty is forever.
        until_ms: Option<u64>,
        with_ip: bool,
    },
    Mode {
        to: GameModeName,
    },
    Teleport {
        to: Destination,
    },
}

/// 传送到谁身边、哪个地方，或者世界出生点。 / To a player, a place, or the world spawn.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(dead_code, reason = "接口已定，还没接上")]
pub enum Destination {
    Player(String),
    Place(Place),
    Spawn,
}

pub async fn act(_: Context<'_>, _uuids: Vec<String>, _action: PlayerAction) -> Answer<Value> {
    not_yet()
}

/// 四份管理名单。运行时问世界线程，先改 `change` 这一条；停着时只读看文件，改不了。
///
/// The four admin lists. A running server applies `change` first; a stopped one only shows
/// what the files hold.
pub async fn rosters(cx: Context<'_>, change: Option<RosterChange>) -> Answer<Value> {
    let Some(server) = cx.backend.server.handle().await else {
        if change.is_some() {
            return Err(text!(
                "服务器没有在运行，启动之后才能改名单。",
                "The server is not running. Start it to change the lists."
            ));
        }
        let root = crate::host::server_directory(cx.host)?;
        return task::spawn_blocking(move || {
            let files = mc_bamboo_server::config_files::read(&root).map_err(|error| {
                text!(
                    "读取配置文件失败：{error}",
                    "Cannot read the settings: {error}"
                )
            })?;
            Ok(mc_bamboo_server::saved_rosters(&root, &files))
        })
        .await
        .map_err(|error| text!("读取名单中断：{error}", "Reading the lists failed: {error}"))?;
    };
    if let Some(change) = &change {
        info!(?change, "changing an admin list from the panel");
    }
    match tokio::time::timeout(ROSTER_WAIT, server.rosters(change)).await {
        Ok(Err(error)) if error == "Server stopped" => Err(text!(
            "服务器正在停止，名单没有改。",
            "The server is stopping; the list was not changed."
        )),
        Ok(result) => result.map_err(Text::from),
        Err(_) => Err(text!(
            "服务器太忙，还没有回应。过一会儿重新打开这一页，看看改好了没有。",
            "The server is too busy to answer. Open this page again in a moment to see whether it \
             went through."
        )),
    }
}
