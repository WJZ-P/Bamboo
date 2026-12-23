//! 桌面端和网页面板「玩家」页用的名单接口：一次改一条，再把四份名单整个交回去。
//!
//! 和管理端口共用 [`super::lists`] 里改名单的那几个函数，只在两处不同：按 UUID 删除时不查档案，
//! 很久没来的人也删得掉（管理端口照官方，查不到档案就什么都不做）；加人时查不到就报错，不当成
//! 加好了。世界线程只搬有类型的数据，拼成 JSON、给人看的句子都在外面。
//!
//! The lists behind the "players" page of the desktop app and the web panel: change one entry,
//! then hand all four lists back. It shares the list changes in [`super::lists`] with the
//! management port and differs in two places. Removing by UUID needs no known profile, so people
//! who have not joined for long can be removed too (the port follows vanilla and does nothing).
//! Adding an unknown player is an error instead of a silent success. The world thread only moves
//! typed data; JSON and sentences for people are made elsewhere.

use super::{lists, settings};
use crate::{
    admin::{AdminState, BanEntry, BanListEntry, NameAndId, OpEntry, ban_date},
    command::admin,
    global::Global,
    region::Region,
};
use serde::Serialize;
use uuid::Uuid;

/// 哪一份名单。 / Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// 管理员。 / Operators.
    Operators,
    /// 白名单。 / The whitelist.
    Whitelist,
    /// 玩家封禁。 / Player bans.
    Bans,
    /// IP 封禁。 / IP bans.
    IpBans,
}

/// 要加的人是谁。 / Who to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// 在线的，或者以前来过的。 / Someone online, or who has been here.
    Id(Uuid),
    /// 按名字找。`proxied`：开着代理转发，名字算不出代理给的 UUID，只认来过的。
    ///
    /// By name. With `proxied` the server sits behind a forwarding proxy whose UUIDs cannot be
    /// derived from names, so only people who have been here count.
    Name { name: String, proxied: bool },
    /// 名字已经在世界线程外面查到了是谁。 / A name already looked up off the world thread.
    Found(NameAndId),
}

/// 名单上的一处改动。 / One change to a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// 加人。`reason` 和 `until_ms` 只对封禁。
    /// Add someone; `reason` and `until_ms` only matter for a ban.
    Add {
        list: List,
        who: Subject,
        reason: Option<String>,
        until_ms: Option<i64>,
    },
    /// 按 UUID 移除。 / Remove by UUID.
    Remove { list: List, id: Uuid },
    /// 解除一个 IP 封禁。 / Lift an IP ban.
    PardonIp(String),
    /// 开关整份白名单。 / Turn the whole whitelist on or off.
    Whitelist(bool),
}

/// 改不成的原因。 / Why a change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 名字不在本地，得去问 Mojang：查到之后用 [`Subject::Found`] 再来一次。
    /// Not known here. Ask Mojang, then come back with [`Subject::Found`].
    AskMojang,
    /// 没有这个 UUID 的人。 / Nobody with this UUID.
    UnknownId,
    /// 开着代理转发，又没来过。 / Behind a proxy and never here.
    NeverJoined,
}

/// 真的改了什么，给大事记；本来就是那样时没有。
/// What really changed, for the timeline; absent when it already was like that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changed {
    /// 加了、去了谁。 / Who was added or removed.
    Entry { list: List, add: bool, name: String },
    /// 白名单开了、关了。 / The whitelist was turned on or off.
    Whitelist(bool),
}

/// 四份名单和白名单开关。 / The four lists and the whitelist switch.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rosters {
    /// 白名单开着。 / The whitelist is on.
    pub whitelist_on: bool,
    /// 管理员。 / Operators.
    pub operators: Vec<Operator>,
    /// 白名单。 / The whitelist.
    pub whitelist: Vec<Listed>,
    /// 玩家封禁。 / Player bans.
    pub bans: Vec<Banned>,
    /// IP 封禁。 / IP bans.
    pub ip_bans: Vec<BannedIp>,
}

fn text<S: serde::Serializer>(id: &Uuid, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(id)
}

/// 名单里的一个人。 / Someone on a list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listed {
    #[serde(serialize_with = "text")]
    pub id: Uuid,
    pub name: String,
}

/// 一个管理员。 / An operator.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Operator {
    #[serde(serialize_with = "text")]
    pub id: Uuid,
    pub name: String,
    pub level: u8,
}

/// 封禁的内容。 / What a ban says.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ban {
    pub reason: Option<String>,
    /// 空的是永久。 / Empty is forever.
    pub expires_at_ms: Option<i64>,
    pub source: String,
}

/// 一个被封的人。 / A banned player.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Banned {
    #[serde(serialize_with = "text")]
    pub id: Uuid,
    pub name: String,
    #[serde(flatten)]
    pub ban: Ban,
}

/// 一个被封的地址。 / A banned address.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BannedIp {
    pub ip: String,
    #[serde(flatten)]
    pub ban: Ban,
}

impl Rosters {
    /// 过期的封禁不列：它们已经不挡人了。 / Expired bans are left out; they refuse nobody.
    pub fn of(state: &AdminState, now_millis: i64) -> Self {
        let order = &state.order;
        let ban = |entry: &BanListEntry| Ban {
            reason: entry.entry.reason.clone(),
            expires_at_ms: entry.entry.expires_millis,
            source: entry.entry.source.clone(),
        };
        let active = |entry: &BanListEntry| !entry.entry.expired(now_millis);
        Self {
            whitelist_on: state.using_whitelist,
            operators: order
                .ops(&state.ops)
                .into_iter()
                .map(|(&id, e)| Operator {
                    id,
                    name: e.name.clone(),
                    level: e.entry.level,
                })
                .collect(),
            whitelist: order
                .whitelist(&state.whitelist)
                .into_iter()
                .map(|(&id, p)| Listed {
                    id,
                    name: p.name.clone(),
                })
                .collect(),
            bans: order
                .player_bans(&state.player_bans)
                .into_iter()
                .filter(|(_, e)| active(e))
                .map(|(&id, e)| Banned {
                    id,
                    name: e.name.clone(),
                    ban: ban(e),
                })
                .collect(),
            ip_bans: order
                .ip_bans(&state.ip_bans)
                .into_iter()
                .filter(|(_, e)| active(e))
                .map(|(ip, e)| BannedIp {
                    ip: ip.clone(),
                    ban: ban(e),
                })
                .collect(),
        }
    }
}

/// 要加的人是谁。在线的按界面给的 UUID 或名字找；不在线的，正版服查档案，离线服按名字算 UUID，
/// 都和 `/op`、`/ban` 一样，只是没见过的名字不在世界线程上等 Mojang。
///
/// Who to add. Online players are found by the given UUID or name. For others an online-mode
/// server looks the profile up and an offline-mode one derives the UUID from the name, like `/op`
/// and `/ban`, except that the world thread does not wait for Mojang over an unknown name.
fn find(global: &mut Global, region: &Region, who: Subject) -> Result<NameAndId, Refusal> {
    let online = |found: &dyn Fn(&crate::player::Player) -> bool| {
        let player = region.players.values().find(|player| found(player));
        player.map(|player| NameAndId {
            uuid: player.uuid,
            name: player.name.clone(),
        })
    };
    match who {
        Subject::Id(id) => online(&|player| player.uuid == id)
            .or_else(|| global.admin.user_cache.by_id(id))
            .ok_or(Refusal::UnknownId),
        Subject::Name { name, proxied } => {
            if let Some(player) = online(&|player| player.name.eq_ignore_ascii_case(&name)) {
                return Ok(player);
            }
            if proxied {
                return global.admin.known_player(&name).ok_or(Refusal::NeverJoined);
            }
            if region.online_mode {
                return global.admin.known_player(&name).ok_or(Refusal::AskMojang);
            }
            Ok(NameAndId {
                uuid: admin::offline_uuid(&name),
                name,
            })
        }
        Subject::Found(player) => {
            global.admin.remember_player(&player);
            Ok(player)
        }
    }
}

/// 改这一条，返回真的改了什么。 / Make the change and say what really changed.
pub(super) fn change(
    global: &mut Global,
    region: &mut Region,
    change: Change,
) -> Result<Option<Changed>, Refusal> {
    let entry =
        |list, add, name: Option<String>| name.map(|name| Changed::Entry { list, add, name });
    Ok(match change {
        Change::PardonIp(ip) => entry(List::IpBans, false, lists::pardon_ip(global, region, &ip)),
        Change::Remove { list, id } => {
            let name = lists::remove_player(global, region, list, id);
            if list == List::Whitelist {
                admin::kick_unlisted(global, region);
            }
            entry(list, false, name)
        }
        Change::Whitelist(on) => {
            if global.admin.using_whitelist == on {
                return Ok(None);
            }
            settings::set(global, region, "use_allowlist", &on.into())
                .ok()
                .map(|_| Changed::Whitelist(on))
        }
        Change::Add {
            list,
            who,
            reason,
            until_ms,
        } => {
            let player = find(global, region, who)?;
            let name = player.name.clone();
            let addition = match list {
                // 已经是管理员的不重写，免得把单独调过的等级改掉。
                // An existing operator is left alone, so a hand-set level survives.
                List::Operators if global.admin.op(player.uuid).is_some() => return Ok(None),
                List::Whitelist if global.admin.whitelist.contains_key(&player.uuid) => {
                    return Ok(None);
                }
                List::Operators => {
                    let level = global.properties.op_permission_level;
                    let bypasses_player_limit = false;
                    lists::Addition::Operator(
                        player,
                        OpEntry {
                            level,
                            bypasses_player_limit,
                        },
                    )
                }
                List::Whitelist => lists::Addition::Allowed(player),
                List::Bans => ban(region, player, reason, until_ms),
                // 界面不直接加 IP：封人时可以连他的 IP 一起封。
                // The UI adds no IP by itself; banning a player can take their IP along.
                List::IpBans => return Ok(None),
            };
            lists::add(global, region, addition);
            entry(list, true, Some(name))
        }
    })
}

/// 封一个人。来源写 `Server`，和控制台的 `/ban` 一样。
/// A ban on a player, with the source `Server` like `/ban` from the console.
pub(super) fn ban(
    region: &Region,
    player: NameAndId,
    reason: Option<String>,
    until_ms: Option<i64>,
) -> lists::Addition {
    lists::Addition::Banned(
        Some(player.uuid),
        ban_entry(region, player.name, reason, until_ms),
    )
}

pub(super) fn ban_entry(
    region: &Region,
    name: String,
    reason: Option<String>,
    until_ms: Option<i64>,
) -> BanListEntry {
    BanListEntry {
        name,
        entry: BanEntry {
            source: "Server".into(),
            reason: reason.filter(|text| !text.is_empty()),
            created: ban_date(region.now_millis()),
            expires: until_ms.map(ban_date),
            expires_millis: until_ms,
        },
    }
}
