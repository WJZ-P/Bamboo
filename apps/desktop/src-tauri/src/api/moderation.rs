//! 对在线的人做的事（说句话、踢、封、改模式、传送）和四份管理名单。
//! What can be done to players online (message, kick, ban, mode, teleport) and the four admin
//! lists.

use std::{sync::Arc, time::Duration};

use mc_bamboo_server::{
    Roster, RosterChange, RosterError,
    panel::{self, RosterChanged, Rosters, Uuid, Why},
    timeline::{Area, Event},
};
use serde::{Deserialize, Serialize};
use tokio::task;
use tracing::info;

use super::{
    Context,
    world::{self, GameModeName, Place, stopping},
};
use crate::{
    backend::within,
    host,
    text::{Answer, Text, text},
};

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
pub enum Destination {
    Player(String),
    Place(Place),
    Spawn,
}

/// 界面上 `playerAction` 的结果。 / What `playerAction` returns in the UI.
#[derive(Debug, Default, Serialize)]
pub struct Acted {
    done: Vec<String>,
    failed: Vec<Failed>,
}

#[derive(Debug, Serialize)]
struct Failed {
    uuid: String,
    why: &'static str,
}

fn why(why: Why) -> &'static str {
    match why {
        Why::Offline => "offline",
        Why::Protected => "protected",
        Why::NoPlace => "noPlace",
    }
}

impl PlayerAction {
    /// 核对好，换成世界线程认的样子。 / Checked, in the form the world thread takes.
    fn check(self) -> Answer<panel::PlayerAction> {
        Ok(match self {
            Self::Message { text } => panel::PlayerAction::Message(world::words(&text)?),
            Self::Kick { reason } => panel::PlayerAction::Kick(panel::reason(&reason)),
            Self::Ban {
                reason,
                until_ms,
                with_ip,
            } => panel::PlayerAction::Ban {
                reason: panel::reason(&reason),
                until_ms: until_ms.map(panel::until).transpose().map_err(refused)?,
                with_ip,
            },
            Self::Mode { to } => panel::PlayerAction::Mode(to.into()),
            Self::Teleport { to } => panel::PlayerAction::Teleport(match to {
                Destination::Player(uuid) => {
                    panel::Destination::Player(uuid.parse().map_err(|_| malformed())?)
                }
                Destination::Place(at) => {
                    let (dim, at) = world::place(&at)?;
                    panel::Destination::Place(dim, at)
                }
                Destination::Spawn => panel::Destination::Spawn,
            }),
        })
    }
}

/// 对在线的几个人做一件事。对不上的进 `failed`，别人照样做。
/// One action on players online. Whoever does not match ends up in `failed`; the rest go on.
pub async fn act(cx: Context<'_>, uuids: Vec<String>, action: PlayerAction) -> Answer<Acted> {
    let action = action.check()?;
    let server = cx.backend.server.handle().await.ok_or_else(|| {
        text!(
            "服务器没有在运行，没有人在线。",
            "The server is not running, so nobody is online."
        )
    })?;
    let mut acted = Acted::default();
    let mut to: Vec<Uuid> = Vec::new();
    for uuid in uuids {
        match uuid.parse() {
            // 同一个人写了两次也只做一次。 / Someone named twice is only done once.
            Ok(uuid) if !to.contains(&uuid) => to.push(uuid),
            Ok(_) => {}
            Err(_) => acted.failed.push(Failed {
                uuid,
                why: why(Why::Offline),
            }),
        }
    }
    let (host, backend) = (cx.host.clone(), Arc::clone(cx.backend));
    within(world::CHANGE_WAIT, async move {
        info!(?action, ?to, "acting on players from the panel");
        let outcome = server.player_action(to, action.clone()).await;
        let outcome = outcome.map_err(|panel::Stopped| stopping())?;
        let names = || outcome.done.iter().map(|player| player.name.clone());
        match &action {
            panel::PlayerAction::Ban { with_ip, .. } => {
                for list in [Some(Roster::Bans), with_ip.then_some(Roster::IpBans)] {
                    for (list, name) in list.into_iter().flat_map(|l| names().map(move |n| (l, n)))
                    {
                        let event = Event::Roster {
                            by: host::WHO,
                            list,
                            add: true,
                            name,
                        };
                        backend.note(&host, &event);
                    }
                }
            }
            panel::PlayerAction::Message(text) if !outcome.done.is_empty() => {
                let names: Vec<_> = names().collect();
                let text = format!("→ {}: {text}", names.join(", "));
                let by = host::WHO;
                backend.note(&host, &Event::Said { by, text });
            }
            // 被踢的在「离开」那条里写着；模式和传送在日志里。
            // A kick shows in the player's "left" entry; modes and teleports are in the log.
            _ => {}
        }
        let done = outcome.done.iter().map(|player| player.uuid.to_string());
        acted.done = done.collect();
        let failed = outcome.failed.into_iter().map(|(uuid, reason)| Failed {
            uuid: uuid.to_string(),
            why: why(reason),
        });
        acted.failed.extend(failed);
        Ok(acted)
    })
    .await
}

fn malformed() -> Text {
    text!(
        "这个请求缺了东西，或者写得不对。刷新页面再试。",
        "Something is missing from this request or malformed. Reload the page and try again."
    )
}

/// 名单没能改的原因。 / Why a list was not changed.
fn refused(error: RosterError) -> Text {
    match error {
        RosterError::Malformed => malformed(),
        RosterError::BadName => text!(
            "玩家名字是 1–16 个英文字母、数字或符号，中间没有空格。",
            "A player name is 1–16 letters, digits or symbols without spaces."
        ),
        RosterError::Past => text!(
            "封禁的结束时间已经过了。",
            "That ban would already be over."
        ),
        RosterError::UnknownId => text!(
            "找不到这名玩家，请改用名字添加。",
            "This player was not found. Add them by name instead."
        ),
        RosterError::UnknownName(name) => text!(
            "找不到叫「{name}」的正版玩家。请检查拼写；拼写没错的话，可能是现在连不上 Mojang。",
            "There is no player called \"{name}\". Check the spelling; if it is right, Mojang may \
             be out of reach."
        ),
        RosterError::NeverJoined(name) => text!(
            "服务器开着代理转发，只能加进过服的玩家。请让「{name}」先进一次服。",
            "Behind a proxy only players who have joined before can be added. Have \"{name}\" \
             join once first."
        ),
        RosterError::Stopped => stopping(),
    }
}

/// 四份管理名单。运行时问世界线程，先改 `change` 这一条；停着时只读看文件，改不了。
///
/// The four admin lists. A running server applies `change` first; a stopped one only shows
/// what the files hold.
pub async fn rosters(cx: Context<'_>, change: Option<RosterChange>) -> Answer<Rosters> {
    let Some(server) = cx.backend.server.handle().await else {
        if change.is_some() {
            return Err(text!(
                "服务器没有在运行，启动之后才能改名单。",
                "The server is not running. Start it to change the lists."
            ));
        }
        let root = host::server_directory(cx.host)?;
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
    let (host, backend) = (cx.host.clone(), Arc::clone(cx.backend));
    within(ROSTER_WAIT, async move {
        let (rosters, changed) = server.rosters(change).await.map_err(refused)?;
        let by = host::WHO;
        let event = changed.map(|changed| match changed {
            RosterChanged::Entry { list, add, name } => Event::Roster {
                by,
                list: list.into(),
                add,
                name,
            },
            RosterChanged::Whitelist(on) => Event::Changed {
                by,
                area: Area::Settings,
                what: "whiteList".to_owned(),
                from: (!on).to_string(),
                to: on.to_string(),
            },
        });
        if let Some(event) = event {
            backend.note(&host, &event);
        }
        Ok(rosters)
    })
    .await
}
