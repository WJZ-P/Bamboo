//! 管理服务器（JSON-RPC）在世界线程上执行的部分：名单、在线玩家、服务器状态、设置和游戏规则。
//!
//! 官方 `net.minecraft.server.jsonrpc.methods` 各服务的语义搬到这里；JSON 的编解码和传输在
//! 连接层，这里只收发类型化的值。找人照官方 `MinecraftPlayerListService.getUser`：给了 UUID
//! 只按 UUID 查本次启动见过的档案（官方再问 Mojang，Bamboo 没有这个查询），没给 UUID 才按名字
//! 查；在线模式查不到的名字跳过，离线模式用离线 UUID。
//!
//! The part of the management server (JSON-RPC) that runs on the world thread: the lists,
//! online players, server state, settings and game rules. The semantics of vanilla
//! `net.minecraft.server.jsonrpc.methods` live here; JSON and transport are the connection
//! layer's. Players resolve like vanilla `MinecraftPlayerListService.getUser`: a UUID is
//! looked up only among profiles seen this run (vanilla then asks Mojang, which Bamboo
//! cannot), a name only without a UUID; an unknown name is skipped in online mode and
//! takes the offline UUID in offline mode.

use mc_bamboo_data::gamerules::{GameRuleKind, RULES};
use mc_bamboo_protocol::text::Component;
use uuid::Uuid;

use crate::{
    admin::{BanEntry, BanListEntry, NameAndId},
    command::CommandWorld,
    gamerules::Assignment,
    global::Global,
    inbound::PlayerId,
    region::Region,
};

/// 官方 `BanListEntry` 没给理由时的默认理由。
///
/// Vanilla `BanListEntry`'s reason when none is given.
pub const DEFAULT_BAN_REASON: &str = "Banned by an operator.";

/// 管理服务器加的封禁没写来源时的来源。
///
/// The source of a management-server ban that names none.
pub const DEFAULT_BAN_SOURCE: &str = "Management server";

/// 请求里的一名玩家（官方 `PlayerDto`）：UUID 和名字都可以不给。
///
/// A player in a request (vanilla `PlayerDto`); both fields are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerRef {
    pub id: Option<Uuid>,
    pub name: Option<String>,
}

/// 一条要加的玩家封禁（官方 `UserBanDto`）。到期时间是 Unix 毫秒。
///
/// A player ban to add (vanilla `UserBanDto`). The expiry is Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanRequest {
    pub player: PlayerRef,
    pub reason: Option<String>,
    pub source: Option<String>,
    pub expires: Option<i64>,
}

/// 一条要加的 IP 封禁。`ip/add` 用官方 `IncomingIpBanDto`（地址或在线玩家），`ip_bans/set`
/// 用 `IpBanDto`（只有地址）。
///
/// An IP ban to add. `ip_bans/add` uses vanilla `IncomingIpBanDto` (an address or an online
/// player), `ip_bans/set` uses `IpBanDto` (an address only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpBanRequest {
    pub player: Option<PlayerRef>,
    pub ip: Option<String>,
    pub reason: Option<String>,
    pub source: Option<String>,
    pub expires: Option<i64>,
}

/// 一条要加的 OP（官方 `OperatorDto`）。
///
/// An operator to add (vanilla `OperatorDto`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpRequest {
    pub player: PlayerRef,
    pub level: Option<u8>,
    pub bypasses_player_limit: Option<bool>,
}

/// 一条踢人请求（官方 `KickDto`）。
///
/// A kick (vanilla `KickDto`).
#[derive(Debug, Clone, PartialEq)]
pub struct KickRequest {
    pub player: PlayerRef,
    pub message: Option<Component>,
}

/// 名单方法的五种动作。`A` 是加的项，`R` 是删的项。
///
/// The five list actions. `A` is an added entry, `R` a removed one.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit<A, R> {
    Get,
    Set(Vec<A>),
    Add(Vec<A>),
    Remove(Vec<R>),
    Clear,
}

/// 世界线程管的设置项（官方 `ServerSettingsService`）。最大人数、MOTD 这几项在连接层。
///
/// The settings the world thread owns (vanilla `ServerSettingsService`). Max players, the
/// MOTD and a few more live in the connection layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Autosave,
    Difficulty,
    EnforceAllowlist,
    UseAllowlist,
    PauseWhenEmptySeconds,
    PlayerIdleTimeout,
    AllowFlight,
    SpawnProtectionRadius,
    ForceGameMode,
    GameMode,
    ViewDistance,
    SimulationDistance,
    OperatorUserPermissionLevel,
    EntityBroadcastRange,
}

/// 设置项的值。难度和游戏模式是官方的序列化名，连接层已经校验过。
///
/// A setting value. Difficulty and game mode are vanilla serialized names, already
/// checked by the connection layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Bool(bool),
    Int(i32),
    Name(&'static str),
}

/// 游戏规则的值。 / A game rule value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleValue {
    Bool(bool),
    Int(i32),
}

/// 一次方法调用。 / One method call.
#[derive(Debug, Clone, PartialEq)]
pub enum ManagementCall {
    Allowlist(Edit<PlayerRef, PlayerRef>),
    Bans(Edit<BanRequest, PlayerRef>),
    IpBans(Edit<IpBanRequest, String>),
    Operators(Edit<OpRequest, PlayerRef>),
    Players,
    Kick(Vec<KickRequest>),
    Status,
    Save {
        flush: bool,
    },
    Stop,
    SystemMessage {
        message: Option<Component>,
        overlay: bool,
        receivers: Option<Vec<PlayerRef>>,
    },
    Setting(Setting, Option<SettingValue>),
    GameRules,
    UpdateGameRule {
        key: String,
        value: RuleValue,
    },
}

/// 一条玩家封禁的结果（官方 `UserBanDto.from`）。 / A player ban (vanilla `UserBanDto.from`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserBan {
    pub player: NameAndId,
    pub reason: String,
    pub source: String,
    pub expires: Option<i64>,
}

/// 一条 IP 封禁的结果。 / An IP ban.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpBan {
    pub ip: String,
    pub reason: String,
    pub source: String,
    pub expires: Option<i64>,
}

/// 一名 OP 的结果。 / An operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operator {
    pub player: NameAndId,
    pub level: u8,
    pub bypasses_player_limit: bool,
}

/// 一条游戏规则（官方 `GameRuleUpdate`）：`minecraft:` 标识符和值。
///
/// A game rule (vanilla `GameRuleUpdate`): its `minecraft:` identifier and value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedRule {
    pub key: String,
    pub value: RuleValue,
}

/// 方法的结果。 / A method result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagementReply {
    Players(Vec<NameAndId>),
    Bans(Vec<UserBan>),
    IpBans(Vec<IpBan>),
    Operators(Vec<Operator>),
    /// `server/status`：是否已开服和在线玩家。
    Status {
        started: bool,
        players: Vec<NameAndId>,
    },
    Bool(bool),
    Setting(SettingValue),
    GameRules(Vec<TypedRule>),
    GameRule(TypedRule),
    /// `players/kick`：回传踢到了的那些请求里的玩家。
    Kicked(Vec<PlayerRef>),
    /// 参数解码通过了，值本身不合法（官方 `InvalidParameterJsonRpcException`）。
    InvalidParams(String),
}

/// 世界线程发给管理服务器的通知（连接层在名单快照的变化里另算名单的增删）。
///
/// Notifications from the world thread (the connection layer derives list changes from
/// snapshot diffs on its own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagementEvent {
    SaveStarted,
    SaveCompleted,
    GameRuleChanged(TypedRule),
}

/// 管理服务器调用的来源：不是玩家也不是控制台，存档完成的反馈没人收。
///
/// The management server's source: neither a player nor the console, so save feedback
/// reaches nobody.
pub(crate) const SOURCE: PlayerId = PlayerId(i32::MIN + 3);

/// 把一条通知交给连接层。没开管理服务器时什么都不做。
///
/// Hand a notification to the connection layer; nothing without a management server.
pub(crate) fn notify(global: &Global, event: ManagementEvent) {
    if !global.management_events {
        return;
    }
    if let Some(sender) = &global.admin_messages {
        let _ = sender.send(crate::admin::AdminMessage::Notify(event));
    }
}

/// 规则真的变了之后的通知（官方 `NotificationManager.onGameRuleChanged`）。
///
/// The notification after a rule really changed (vanilla
/// `NotificationManager.onGameRuleChanged`).
pub(crate) fn notify_rule(global: &Global, index: usize) {
    if global.management_events {
        notify(
            global,
            ManagementEvent::GameRuleChanged(typed_rule(global, index)),
        );
    }
}

fn typed_rule(global: &Global, index: usize) -> TypedRule {
    let rule = &RULES[index];
    let value = match rule.kind {
        GameRuleKind::Bool => RuleValue::Bool(global.rules().bool(index)),
        GameRuleKind::Int => RuleValue::Int(global.rules().int(index)),
    };
    TypedRule {
        key: format!("minecraft:{}", rule.name),
        value,
    }
}

/// 在主控上执行一次调用。全部岛停放、全部玩家借到 `world` 上。
///
/// Run one call on the master with every island parked and every player borrowed onto
/// `world`.
pub(crate) fn run(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    call: ManagementCall,
) -> ManagementReply {
    match call {
        ManagementCall::Allowlist(edit) => allowlist(global, world, edit),
        ManagementCall::Bans(edit) => bans(global, world, edit),
        ManagementCall::IpBans(edit) => ip_bans(global, world, edit),
        ManagementCall::Operators(edit) => operators(global, world, edit),
        ManagementCall::Players => ManagementReply::Players(online(global)),
        ManagementCall::Kick(kicks) => kick(global, world, kicks),
        ManagementCall::Status => ManagementReply::Status {
            started: true,
            players: online(global),
        },
        ManagementCall::Save { flush } => {
            global
                .save_requests
                .push(crate::save_session::SaveCommand::SaveAll {
                    flush,
                    source: SOURCE,
                });
            ManagementReply::Bool(true)
        }
        ManagementCall::Stop => {
            global.admin.stop_requested = true;
            ManagementReply::Bool(true)
        }
        ManagementCall::SystemMessage {
            message,
            overlay,
            receivers,
        } => system_message(global, world, message, overlay, receivers),
        ManagementCall::Setting(setting, value) => {
            ManagementReply::Setting(self::setting(global, world, setting, value))
        }
        ManagementCall::GameRules => ManagementReply::GameRules(
            (0..RULES.len())
                .filter(|&index| RULES[index].enabled)
                .map(|index| typed_rule(global, index))
                .collect(),
        ),
        ManagementCall::UpdateGameRule { key, value } => update_rule(global, world, &key, value),
    }
}

/// 官方 `PlayerService.get`：全服在线玩家，按进服顺序。
///
/// Vanilla `PlayerService.get`: every online player in join order.
fn online(global: &Global) -> Vec<NameAndId> {
    global
        .roster_players()
        .map(|(_, uuid, name)| NameAndId {
            uuid,
            name: name.to_owned(),
        })
        .collect()
}

/// 官方 `getUser`：见本模块开头。 / Vanilla `getUser`; see the module docs.
fn resolve(global: &Global, region: &Region, player: &PlayerRef) -> Option<NameAndId> {
    if let Some(uuid) = player.id {
        let online = global
            .roster_players()
            .find(|(_, online, _)| *online == uuid);
        if let Some((_, _, name)) = online {
            return Some(NameAndId {
                uuid,
                name: name.to_owned(),
            });
        }
        let admin = &global.admin;
        return admin
            .known_players
            .values()
            .find(|known| known.uuid == uuid)
            .cloned()
            .or_else(|| admin.whitelist.get(&uuid).cloned())
            .or_else(|| {
                admin.ops.get(&uuid).map(|op| NameAndId {
                    uuid,
                    name: op.name.clone(),
                })
            })
            .or_else(|| {
                admin.player_bans.get(&uuid).map(|ban| NameAndId {
                    uuid,
                    name: ban.name.clone(),
                })
            });
    }
    let name = player.name.as_deref()?;
    if let Some((_, uuid, online)) = global
        .roster_players()
        .find(|(_, _, online)| online.eq_ignore_ascii_case(name))
    {
        return Some(NameAndId {
            uuid,
            name: online.to_owned(),
        });
    }
    if let Some(known) = global.admin.known_player(name) {
        return Some(known.clone());
    }
    (!region.online_mode).then(|| NameAndId {
        uuid: crate::command::admin::offline_uuid(name),
        name: name.to_owned(),
    })
}

/// 官方 `getPlayer(Optional, Optional)`：只找在线玩家，UUID 优先。
///
/// Vanilla `getPlayer(Optional, Optional)`: online players only, UUID first.
fn online_player(global: &Global, player: &PlayerRef) -> Option<PlayerId> {
    if let Some(uuid) = player.id {
        return global
            .roster_players()
            .find(|(_, online, _)| *online == uuid)
            .map(|(id, ..)| id);
    }
    let name = player.name.as_deref()?;
    global
        .roster_players()
        .find(|(_, _, online)| online.eq_ignore_ascii_case(name))
        .map(|(id, ..)| id)
}

/// 拿着这名玩家的那一份世界（别的维度的玩家在别的份里）。
///
/// The share of the world holding this player (players in other dimensions live in
/// other shares).
fn holder<'w>(world: &'w mut CommandWorld<'_>, id: PlayerId) -> &'w mut Region {
    world.region_of(crate::command::select::Target::Player(id))
}

fn kick_player(world: &mut CommandWorld<'_>, id: PlayerId, reason: &Component) {
    holder(world, id).links.kick(id, reason);
}

fn resolve_all(global: &Global, region: &Region, players: &[PlayerRef]) -> Vec<NameAndId> {
    players
        .iter()
        .filter_map(|player| resolve(global, region, player))
        .collect()
}

fn allowlist(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    edit: Edit<PlayerRef, PlayerRef>,
) -> ManagementReply {
    let mut kick = false;
    match edit {
        Edit::Get => {}
        Edit::Add(players) => {
            for player in resolve_all(global, world, &players) {
                global.admin.whitelist.insert(player.uuid, player);
            }
        }
        Edit::Remove(players) => {
            for player in resolve_all(global, world, &players) {
                global.admin.whitelist.remove(&player.uuid);
            }
            kick = true;
        }
        Edit::Set(players) => {
            let wanted = resolve_all(global, world, &players);
            global
                .admin
                .whitelist
                .retain(|uuid, _| wanted.iter().any(|player| player.uuid == *uuid));
            for player in wanted {
                global.admin.whitelist.entry(player.uuid).or_insert(player);
            }
            kick = true;
        }
        Edit::Clear => global.admin.whitelist.clear(),
    }
    world.admin_changes.whitelist = true;
    if kick {
        kick_unlisted(global, world);
    }
    ManagementReply::Players(global.admin.whitelist.values().cloned().collect())
}

fn ban_entry(
    region: &Region,
    reason: Option<String>,
    source: Option<String>,
    expires: Option<i64>,
) -> BanEntry {
    BanEntry {
        created: crate::admin::ban_date(region.now_millis()),
        source: source.unwrap_or_else(|| DEFAULT_BAN_SOURCE.to_owned()),
        expires: expires.map(crate::admin::ban_date),
        expires_millis: expires,
        reason,
    }
}

fn user_ban(uuid: Uuid, ban: &BanListEntry) -> UserBan {
    UserBan {
        player: NameAndId {
            uuid,
            name: ban.name.clone(),
        },
        reason: ban
            .entry
            .reason
            .clone()
            .unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        source: ban.entry.source.clone(),
        expires: ban.entry.expires_millis,
    }
}

fn bans(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    edit: Edit<BanRequest, PlayerRef>,
) -> ManagementReply {
    let mut added = Vec::new();
    match edit {
        Edit::Get => {}
        Edit::Add(requests) => {
            for request in requests {
                let Some(player) = resolve(global, world, &request.player) else {
                    continue;
                };
                let entry = ban_entry(world, request.reason, request.source, request.expires);
                global.admin.player_bans.insert(
                    player.uuid,
                    BanListEntry {
                        name: player.name,
                        entry,
                    },
                );
                added.push(player.uuid);
            }
        }
        Edit::Remove(players) => {
            for player in resolve_all(global, world, &players) {
                global.admin.player_bans.remove(&player.uuid);
            }
        }
        Edit::Set(requests) => {
            // 官方按整条记录（玩家、理由、来源、到期）比较：不在新表里的删掉，新表里没有的加上。
            // Vanilla compares whole records (player, reason, source, expiry): drop the
            // ones missing from the new table and add the ones not present yet.
            let mut wanted = Vec::new();
            for request in requests {
                if let Some(player) = resolve(global, world, &request.player) {
                    wanted.push(UserBan {
                        player,
                        reason: request
                            .reason
                            .unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
                        source: request
                            .source
                            .unwrap_or_else(|| DEFAULT_BAN_SOURCE.to_owned()),
                        expires: request.expires,
                    });
                }
            }
            let current: Vec<UserBan> = global
                .admin
                .player_bans
                .iter()
                .map(|(uuid, ban)| user_ban(*uuid, ban))
                .collect();
            for ban in current.iter().filter(|ban| !wanted.contains(ban)) {
                global.admin.player_bans.remove(&ban.player.uuid);
            }
            for ban in wanted.into_iter().filter(|ban| !current.contains(ban)) {
                let entry = ban_entry(world, Some(ban.reason), Some(ban.source), ban.expires);
                global.admin.player_bans.insert(
                    ban.player.uuid,
                    BanListEntry {
                        name: ban.player.name,
                        entry,
                    },
                );
                added.push(ban.player.uuid);
            }
        }
        Edit::Clear => global.admin.player_bans.clear(),
    }
    world.admin_changes.player_bans = true;
    for uuid in added {
        kick_uuid(global, world, uuid, "multiplayer.disconnect.banned");
    }
    ManagementReply::Bans(
        global
            .admin
            .player_bans
            .iter()
            .map(|(uuid, ban)| user_ban(*uuid, ban))
            .collect(),
    )
}

fn kick_uuid(global: &Global, world: &mut CommandWorld<'_>, uuid: Uuid, key: &'static str) {
    let reason = Component::translate(key, []);
    let ids: Vec<PlayerId> = global
        .roster_players()
        .filter(|(_, online, _)| *online == uuid)
        .map(|(id, ..)| id)
        .collect();
    for id in ids {
        kick_player(world, id, &reason);
    }
}

fn kick_ip(global: &Global, world: &mut CommandWorld<'_>, ip: &str) {
    let reason = Component::translate("multiplayer.disconnect.ip_banned", []);
    let ids: Vec<PlayerId> = global.roster_players().map(|(id, ..)| id).collect();
    for id in ids {
        if holder(world, id).peer_ip(id) == Some(ip) {
            kick_player(world, id, &reason);
        }
    }
}

/// 官方 `kickUnlistedPlayers`：白名单生效时踢掉不在白名单也不是 OP 的在线玩家。
///
/// Vanilla `kickUnlistedPlayers`: with the allowlist in force, kick online players who are
/// neither listed nor operators.
fn kick_unlisted(global: &Global, world: &mut CommandWorld<'_>) {
    if !global.admin.kicks_unlisted() {
        return;
    }
    let reason = Component::translate("multiplayer.disconnect.not_whitelisted", []);
    let ids: Vec<PlayerId> = global
        .roster_players()
        .filter(|(_, uuid, _)| {
            !global.admin.whitelist.contains_key(uuid) && !global.admin.ops.contains_key(uuid)
        })
        .map(|(id, ..)| id)
        .collect();
    for id in ids {
        kick_player(world, id, &reason);
    }
}

fn ip_ban(ip: &str, ban: &BanListEntry) -> IpBan {
    IpBan {
        ip: ip.to_owned(),
        reason: ban
            .entry
            .reason
            .clone()
            .unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
        source: ban.entry.source.clone(),
        expires: ban.entry.expires_millis,
    }
}

fn is_inet_address(text: &str) -> bool {
    text.parse::<std::net::IpAddr>().is_ok()
}

fn ip_bans(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    edit: Edit<IpBanRequest, String>,
) -> ManagementReply {
    let mut added = Vec::new();
    match edit {
        Edit::Get => {}
        Edit::Add(requests) => {
            for request in requests {
                // 官方 `IncomingIpBanDto.toIpBan`：合法地址优先，否则找在线玩家的地址。
                // Vanilla `IncomingIpBanDto.toIpBan`: a valid address first, otherwise the
                // address of an online player.
                let ip = match request.ip.filter(|ip| is_inet_address(ip)) {
                    Some(ip) => ip,
                    None => {
                        let found = request
                            .player
                            .as_ref()
                            .and_then(|player| online_player(global, player))
                            .and_then(|id| holder(world, id).peer_ip(id).map(str::to_owned));
                        let Some(ip) = found else { continue };
                        ip
                    }
                };
                let entry = ban_entry(world, request.reason, request.source, request.expires);
                global.admin.ip_bans.insert(
                    ip.clone(),
                    BanListEntry {
                        name: ip.clone(),
                        entry,
                    },
                );
                added.push(ip);
            }
        }
        Edit::Remove(ips) => {
            for ip in ips {
                global.admin.ip_bans.remove(&ip);
            }
        }
        Edit::Set(requests) => {
            let wanted: Vec<IpBan> = requests
                .into_iter()
                .filter_map(|request| {
                    let ip = request.ip.filter(|ip| is_inet_address(ip))?;
                    Some(IpBan {
                        ip,
                        reason: request
                            .reason
                            .unwrap_or_else(|| DEFAULT_BAN_REASON.to_owned()),
                        source: request
                            .source
                            .unwrap_or_else(|| DEFAULT_BAN_SOURCE.to_owned()),
                        expires: request.expires,
                    })
                })
                .collect();
            let current: Vec<IpBan> = global
                .admin
                .ip_bans
                .iter()
                .map(|(ip, ban)| ip_ban(ip, ban))
                .collect();
            for ban in current.iter().filter(|ban| !wanted.contains(ban)) {
                global.admin.ip_bans.remove(&ban.ip);
            }
            for ban in wanted.into_iter().filter(|ban| !current.contains(ban)) {
                let entry = ban_entry(world, Some(ban.reason), Some(ban.source), ban.expires);
                global.admin.ip_bans.insert(
                    ban.ip.clone(),
                    BanListEntry {
                        name: ban.ip.clone(),
                        entry,
                    },
                );
                added.push(ban.ip);
            }
        }
        Edit::Clear => global.admin.ip_bans.clear(),
    }
    world.admin_changes.ip_bans = true;
    for ip in added {
        kick_ip(global, world, &ip);
    }
    ManagementReply::IpBans(
        global
            .admin
            .ip_bans
            .iter()
            .map(|(ip, ban)| ip_ban(ip, ban))
            .collect(),
    )
}

fn operator_list(global: &Global) -> Vec<Operator> {
    global
        .admin
        .ops
        .iter()
        .map(|(uuid, op)| Operator {
            player: NameAndId {
                uuid: *uuid,
                name: op.name.clone(),
            },
            level: op.entry.level,
            bypasses_player_limit: op.entry.bypasses_player_limit,
        })
        .collect()
}

/// 官方 `PlayerList.op(NameAndId, Optional, Optional)`：已有的项整条换掉；没给等级用
/// `op-permission-level`，没给 `bypassesPlayerLimit` 沿用原来的值。
///
/// Vanilla `PlayerList.op(NameAndId, Optional, Optional)`: an existing entry is replaced;
/// a missing level takes `op-permission-level`, a missing `bypassesPlayerLimit` keeps the
/// old value.
fn op(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    player: NameAndId,
    level: Option<u8>,
    bypass: Option<bool>,
) {
    let level = level.unwrap_or(global.properties.op_permission_level);
    let bypass = bypass.unwrap_or_else(|| global.admin.bypasses_player_limit(player.uuid));
    let uuid = player.uuid;
    global.admin.ops.insert(
        uuid,
        crate::admin::OpListEntry {
            name: player.name,
            entry: crate::admin::OpEntry {
                level,
                bypasses_player_limit: bypass,
            },
        },
    );
    global.set_roster_permission(uuid, level);
    for id in online_ids(global, uuid) {
        crate::command::admin::apply_online_permission(holder(world, id), uuid, level, true);
    }
}

fn online_ids(global: &Global, uuid: Uuid) -> Vec<PlayerId> {
    global
        .roster_players()
        .filter(|(_, online, _)| *online == uuid)
        .map(|(id, ..)| id)
        .collect()
}

fn deop(global: &mut Global, world: &mut CommandWorld<'_>, uuid: Uuid) {
    if global.admin.deop_player(uuid) {
        global.set_roster_permission(uuid, 0);
        for id in online_ids(global, uuid) {
            crate::command::admin::apply_online_permission(holder(world, id), uuid, 0, false);
        }
    }
}

fn operators(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    edit: Edit<OpRequest, PlayerRef>,
) -> ManagementReply {
    match edit {
        Edit::Get => {}
        Edit::Add(requests) => {
            for request in requests {
                if let Some(player) = resolve(global, world, &request.player) {
                    op(
                        global,
                        world,
                        player,
                        request.level,
                        request.bypasses_player_limit,
                    );
                }
            }
        }
        Edit::Remove(players) => {
            for player in resolve_all(global, world, &players) {
                deop(global, world, player.uuid);
            }
        }
        Edit::Set(requests) => {
            // 官方比较 `Op(玩家, 等级?, 越过上限?)`：现有项两个可选值都在，所以请求里省掉的项
            // 总会重新加一遍。
            // Vanilla compares `Op(player, level?, bypass?)`; existing entries carry both
            // options, so a request that omits one is always applied again.
            let wanted: Vec<(NameAndId, Option<u8>, Option<bool>)> = requests
                .into_iter()
                .filter_map(|request| {
                    let player = resolve(global, world, &request.player)?;
                    Some((player, request.level, request.bypasses_player_limit))
                })
                .collect();
            let current: Vec<(NameAndId, Option<u8>, Option<bool>)> = operator_list(global)
                .into_iter()
                .map(|op| (op.player, Some(op.level), Some(op.bypasses_player_limit)))
                .collect();
            for (player, ..) in current.iter().filter(|op| !wanted.contains(op)) {
                deop(global, world, player.uuid);
            }
            for (player, level, bypass) in wanted.into_iter().filter(|op| !current.contains(op)) {
                op(global, world, player, level, bypass);
            }
        }
        Edit::Clear => {
            // `ServerOpList.clear` 不给在线玩家发权限包，官方之后按名单现算权限。
            // `ServerOpList.clear` sends no permission packets; vanilla derives
            // permissions from the list afterwards.
            let uuids: Vec<Uuid> = global.admin.ops.keys().copied().collect();
            global.admin.ops.clear();
            for uuid in uuids {
                global.set_roster_permission(uuid, 0);
                for id in online_ids(global, uuid) {
                    if let Some(player) = holder(world, id).players.get_mut(&id) {
                        player.permission_level = 0;
                        player.is_op = false;
                    }
                }
            }
        }
    }
    world.admin_changes.ops = true;
    ManagementReply::Operators(operator_list(global))
}

/// 官方 `PlayerService.kick`：只踢在线的；结果原样回传请求里的玩家。
///
/// Vanilla `PlayerService.kick`: online players only; the result echoes the requests'
/// players.
fn kick(global: &Global, world: &mut CommandWorld<'_>, kicks: Vec<KickRequest>) -> ManagementReply {
    let mut kicked = Vec::new();
    for request in kicks {
        let Some(id) = online_player(global, &request.player) else {
            continue;
        };
        let reason = request
            .message
            .unwrap_or_else(|| Component::translate("multiplayer.disconnect.kicked", []));
        kick_player(world, id, &reason);
        kicked.push(request.player);
    }
    ManagementReply::Kicked(kicked)
}

/// 官方 `ServerStateService.systemMessage`。 / Vanilla `ServerStateService.systemMessage`.
fn system_message(
    global: &Global,
    world: &mut CommandWorld<'_>,
    message: Option<Component>,
    overlay: bool,
    receivers: Option<Vec<PlayerRef>>,
) -> ManagementReply {
    let Some(message) = message else {
        return ManagementReply::Bool(false);
    };
    let targets: Vec<PlayerId> = match receivers {
        Some(receivers) => {
            if receivers.is_empty() {
                return ManagementReply::Bool(false);
            }
            receivers
                .iter()
                .filter_map(|player| online_player(global, player))
                .collect()
        }
        None => global.roster_players().map(|(id, ..)| id).collect(),
    };
    for id in targets {
        crate::chat::send_system_message(holder(world, id), id, &message, overlay);
    }
    ManagementReply::Bool(true)
}

/// 把改过的设置写回 `server.properties`（官方 `DedicatedServerSettings.update`）。
///
/// Write a changed setting back to `server.properties` (vanilla
/// `DedicatedServerSettings.update`).
fn store(global: &Global, key: &'static str, value: String) {
    if let Some(sender) = &global.admin_messages {
        let _ = sender.send(crate::admin::AdminMessage::StoreProperty { key, value });
    }
}

fn game_mode_name(mode: mc_bamboo_protocol::packet::play::GameMode) -> &'static str {
    use mc_bamboo_protocol::packet::play::GameMode;
    match mode {
        GameMode::Survival => "survival",
        GameMode::Creative => "creative",
        GameMode::Adventure => "adventure",
        GameMode::Spectator => "spectator",
    }
}

fn game_mode_of(name: &str) -> Option<mc_bamboo_protocol::packet::play::GameMode> {
    use mc_bamboo_protocol::packet::play::GameMode;
    Some(match name {
        "survival" => GameMode::Survival,
        "creative" => GameMode::Creative,
        "adventure" => GameMode::Adventure,
        "spectator" => GameMode::Spectator,
        _ => return None,
    })
}

/// 官方 `enforceGameTypeForPlayers(getForcedGameType())`：开了 `force-gamemode` 才把在线玩家
/// 切成默认模式。
///
/// Vanilla `enforceGameTypeForPlayers(getForcedGameType())`: only with `force-gamemode`
/// are online players switched to the default mode.
fn enforce_game_mode(global: &mut Global, world: &mut CommandWorld<'_>) {
    if !global.properties.force_game_mode {
        return;
    }
    let mode = global.state().default_game_mode;
    let online: Vec<PlayerId> = global.roster_players().map(|(id, ..)| id).collect();
    for target in online {
        crate::command::players::change_own_mode(
            &mut crate::global_port::GlobalPort::Direct(global),
            holder(world, target),
            target,
            mode,
        );
    }
}

fn value_bool(value: &SettingValue) -> Option<bool> {
    match value {
        SettingValue::Bool(value) => Some(*value),
        _ => None,
    }
}

fn value_int(value: &SettingValue) -> Option<i32> {
    match value {
        SettingValue::Int(value) => Some(*value),
        _ => None,
    }
}

/// 官方 `ServerSettingsService` 的读写：写的时候先改值再读回来，结果是改后的值。
///
/// Vanilla `ServerSettingsService` getters and setters; a setter returns the value read
/// back after the change.
fn setting(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    setting: Setting,
    value: Option<SettingValue>,
) -> SettingValue {
    if let Some(value) = value {
        apply_setting(global, world, setting, &value);
        global.publish(world);
    }
    current_setting(global, world, setting)
}

fn current_setting(global: &Global, region: &Region, setting: Setting) -> SettingValue {
    let properties = &global.properties;
    match setting {
        Setting::Autosave => SettingValue::Bool(global.save_auto),
        Setting::Difficulty => SettingValue::Name(global.state().difficulty.name()),
        Setting::EnforceAllowlist => SettingValue::Bool(global.admin.enforce_whitelist),
        Setting::UseAllowlist => SettingValue::Bool(global.admin.using_whitelist),
        Setting::PauseWhenEmptySeconds => SettingValue::Int(properties.pause_when_empty_seconds),
        Setting::PlayerIdleTimeout => SettingValue::Int(global.admin.idle_timeout_minutes),
        Setting::AllowFlight => SettingValue::Bool(properties.allow_flight),
        Setting::SpawnProtectionRadius => SettingValue::Int(properties.spawn_protection),
        Setting::ForceGameMode => SettingValue::Bool(properties.force_game_mode),
        Setting::GameMode => SettingValue::Name(game_mode_name(global.state().default_game_mode)),
        Setting::ViewDistance => {
            SettingValue::Int(global.view_distance_setting.unwrap_or(region.view_distance))
        }
        Setting::SimulationDistance => SettingValue::Int(properties.simulation_distance),
        Setting::OperatorUserPermissionLevel => {
            SettingValue::Int(i32::from(properties.op_permission_level))
        }
        Setting::EntityBroadcastRange => {
            SettingValue::Int(properties.entity_broadcast_range_percentage)
        }
    }
}

fn apply_setting(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    setting: Setting,
    value: &SettingValue,
) {
    match setting {
        Setting::Autosave => {
            let Some(on) = value_bool(value) else { return };
            // 官方 `setAutoSave` 只在值变了时动存档开关。
            // Vanilla `setAutoSave` only touches the save switch when the value changes.
            if global.save_auto != on {
                global.save_auto = on;
                global.save_requests.push(if on {
                    crate::save_session::SaveCommand::SaveOn
                } else {
                    crate::save_session::SaveCommand::SaveOff
                });
            }
        }
        Setting::Difficulty => {
            let SettingValue::Name(name) = value else {
                return;
            };
            let Some(difficulty) = crate::world_state::Difficulty::ALL
                .into_iter()
                .find(|difficulty| difficulty.name() == *name)
            else {
                return;
            };
            store(global, "difficulty", difficulty.name().to_owned());
            // 官方 `forceDifficulty`：按配置写进世界，再给所有人发难度包。
            // Vanilla `forceDifficulty`: write it into the world and send everyone the
            // difficulty packet.
            global.set_difficulty(difficulty);
            world.links.broadcast(&global.difficulty_frames());
        }
        Setting::EnforceAllowlist | Setting::UseAllowlist => {
            let Some(on) = value_bool(value) else { return };
            let enforce = setting == Setting::EnforceAllowlist;
            let field = if enforce {
                &mut global.admin.enforce_whitelist
            } else {
                &mut global.admin.using_whitelist
            };
            if *field == on {
                return;
            }
            *field = on;
            store(
                global,
                if enforce {
                    "enforce-whitelist"
                } else {
                    "white-list"
                },
                on.to_string(),
            );
            world.admin_changes.using_whitelist = true;
            kick_unlisted(global, world);
        }
        Setting::PauseWhenEmptySeconds => {
            let Some(seconds) = value_int(value) else {
                return;
            };
            global.properties.pause_when_empty_seconds = seconds;
            store(global, "pause-when-empty-seconds", seconds.to_string());
        }
        Setting::PlayerIdleTimeout => {
            let Some(minutes) = value_int(value) else {
                return;
            };
            global.admin.idle_timeout_minutes = minutes;
            store(global, "player-idle-timeout", minutes.to_string());
        }
        Setting::AllowFlight => {
            let Some(on) = value_bool(value) else { return };
            global.properties.allow_flight = on;
            store(global, "allow-flight", on.to_string());
        }
        Setting::SpawnProtectionRadius => {
            let Some(radius) = value_int(value) else {
                return;
            };
            global.properties.spawn_protection = radius;
            store(global, "spawn-protection", radius.to_string());
        }
        Setting::ForceGameMode => {
            let Some(on) = value_bool(value) else { return };
            global.properties.force_game_mode = on;
            store(global, "force-gamemode", on.to_string());
            enforce_game_mode(global, world);
        }
        Setting::GameMode => {
            let SettingValue::Name(name) = value else {
                return;
            };
            let Some(mode) = game_mode_of(name) else {
                return;
            };
            store(global, "gamemode", (*name).to_owned());
            global.state_mut().default_game_mode = mode;
            enforce_game_mode(global, world);
        }
        Setting::ViewDistance => {
            let Some(distance) = value_int(value) else {
                return;
            };
            store(global, "view-distance", distance.to_string());
            global.view_distance_setting = Some(distance);
            // 官方 `PlayerList.setViewDistance`：先给所有人广播 `set_chunk_cache_radius`（原值），
            // 再让每个维度的 `ChunkMap.setServerViewDistance` 夹到 2..=32、改票、重算各玩家的
            // 区块跟踪。后面那半由主控在这一刻收走票操作时做。
            // Vanilla `PlayerList.setViewDistance`: broadcast `set_chunk_cache_radius` (the raw
            // value) first, then every dimension's `ChunkMap.setServerViewDistance` clamps to
            // 2..=32, updates tickets and re-tracks each player's chunks. The master does the
            // second half when it collects this tick's ticket operations.
            world.links.broadcast(&crate::links::encode_frames(
                &mc_bamboo_protocol::packet::play::SetChunkCacheRadius { radius: distance },
            ));
            global
                .ticket_requests
                .push(mc_bamboo_world::director::TicketOp::ViewDistance(
                    distance.clamp(2, 32),
                ));
        }
        Setting::SimulationDistance => {
            let Some(distance) = value_int(value) else {
                return;
            };
            global.properties.simulation_distance = distance;
            global
                .ticket_requests
                .push(mc_bamboo_world::director::TicketOp::SimulationDistance(
                    distance,
                ));
            store(global, "simulation-distance", distance.to_string());
            // 官方 `PlayerList.setSimulationDistance` 先给所有人广播新的距离。
            // Vanilla `PlayerList.setSimulationDistance` broadcasts the new distance to all.
            world.links.broadcast(&crate::links::encode_frames(
                &mc_bamboo_protocol::packet::play::SetSimulationDistance { distance },
            ));
        }
        Setting::OperatorUserPermissionLevel => {
            let Some(level) = value_int(value).and_then(|level| u8::try_from(level).ok()) else {
                return;
            };
            global.properties.op_permission_level = level.min(4);
            store(global, "op-permission-level", level.min(4).to_string());
        }
        Setting::EntityBroadcastRange => {
            let Some(percentage) = value_int(value) else {
                return;
            };
            global.properties.entity_broadcast_range_percentage = percentage;
            store(
                global,
                "entity-broadcast-range-percentage",
                percentage.to_string(),
            );
        }
    }
}

/// 官方 `GameRulesService.updateGameRule`：规则不存在或类型不对是参数错误；值没变也照样
/// 回这条规则。
///
/// Vanilla `GameRulesService.updateGameRule`: an unknown rule or a wrong type is an invalid
/// parameter; an unchanged value still answers with the rule.
fn update_rule(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    key: &str,
    value: RuleValue,
) -> ManagementReply {
    let Some(index) = mc_bamboo_data::gamerules::find(key).filter(|&index| RULES[index].enabled)
    else {
        return ManagementReply::InvalidParams(format!("Game rule '{key}' does not exist"));
    };
    let text = match (RULES[index].kind, value) {
        (GameRuleKind::Bool, RuleValue::Bool(value)) => value.to_string(),
        (GameRuleKind::Int, RuleValue::Int(value)) => value.to_string(),
        _ => {
            return ManagementReply::InvalidParams(format!(
                "Game rule '{key}' has a different type"
            ));
        }
    };
    match global.rules_mut().assign(index, &text) {
        Assignment::Updated(_) => {
            global.publish(world);
            crate::gamerules::on_rule_changed(global, world, index);
        }
        Assignment::Invalid => {
            return ManagementReply::InvalidParams(format!("Invalid value for game rule '{key}'"));
        }
        Assignment::Unchanged(_) | Assignment::Disabled(_) => {}
    }
    ManagementReply::GameRule(typed_rule(global, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::{Scene, describe};
    use mc_bamboo_data::packets::play::clientbound;
    use mc_bamboo_protocol::packet::play::GameMode;

    /// 场景里的玩家都进全服名单（真服务端进服时做的事）。
    ///
    /// Put the scene's players on the roster, as a real join does.
    fn scene(names: &[(&str, u8)]) -> Scene {
        let mut scene = Scene::new(names);
        let entries: Vec<_> = scene
            .region
            .players
            .iter()
            .map(|(id, player)| (*id, player.uuid, player.name.clone()))
            .collect();
        for (id, uuid, name) in entries {
            scene.global.add_player(
                id,
                crate::global::RosterEntry {
                    uuid,
                    name,
                    properties: Vec::new(),
                    game_mode: GameMode::Creative,
                    latency: 0,
                    permission_level: 0,
                    show_hat: true,
                    chat_session: None,
                },
            );
        }
        scene
    }

    fn call(scene: &mut Scene, call: ManagementCall) -> ManagementReply {
        for (_, sink) in &scene.players {
            sink.take_frames();
        }
        let reply = {
            let mut world = CommandWorld::single(&mut scene.region);
            run(&mut scene.global, &mut world, call)
        };
        scene.region.links.flush();
        scene.received = scene
            .players
            .iter()
            .map(|(_, sink)| sink.take_frames())
            .collect();
        reply
    }

    fn named(name: &str) -> PlayerRef {
        PlayerRef {
            id: None,
            name: Some(name.to_owned()),
        }
    }

    fn kicked_with(scene: &Scene, index: usize) -> Option<String> {
        scene
            .packets(index, clientbound::DISCONNECT)
            .next()
            .map(|body| {
                let mut nbt =
                    mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
                describe(&nbt.tag().expect("断线原因是文本"))
            })
    }

    #[test]
    fn allowlist_resolves_online_names_and_offline_uuids_and_kicks_on_removal() {
        let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
        let alex = scene.region.players[&scene.id(0)].uuid;
        let ManagementReply::Players(list) = call(
            &mut scene,
            ManagementCall::Allowlist(Edit::Add(vec![named("alex"), named("Notch")])),
        ) else {
            panic!("名单方法回玩家表");
        };
        let offline = crate::command::admin::offline_uuid("Notch");
        let mut expected = vec![
            NameAndId {
                uuid: alex,
                name: "Alex".into(),
            },
            NameAndId {
                uuid: offline,
                name: "Notch".into(),
            },
        ];
        expected.sort_by_key(|player| player.uuid);
        assert_eq!(list, expected);
        assert!(scene.region.admin_changes.whitelist);

        // 白名单生效时，`set` 去掉的在线玩家被踢；OP 不踢。
        // With the allowlist in force, `set` kicks dropped online players; ops stay.
        scene.global.admin.using_whitelist = true;
        scene.global.admin.enforce_whitelist = true;
        call(
            &mut scene,
            ManagementCall::Allowlist(Edit::Set(vec![named("Notch")])),
        );
        assert_eq!(
            kicked_with(&scene, 0).as_deref(),
            Some("multiplayer.disconnect.not_whitelisted")
        );
        assert_eq!(
            kicked_with(&scene, 1).as_deref(),
            Some("multiplayer.disconnect.not_whitelisted")
        );
        assert_eq!(
            scene
                .global
                .admin
                .whitelist
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [offline]
        );
    }

    #[test]
    fn online_mode_skips_names_nobody_has_seen() {
        let mut scene = scene(&[("Alex", 0)]);
        scene.region.online_mode = true;
        let reply = call(
            &mut scene,
            ManagementCall::Allowlist(Edit::Add(vec![named("Notch")])),
        );
        assert_eq!(reply, ManagementReply::Players(Vec::new()));
    }

    #[test]
    fn bans_fill_the_vanilla_defaults_and_kick_the_banned_player() {
        let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
        let alex = scene.region.players[&scene.id(0)].uuid;
        let ManagementReply::Bans(bans) = call(
            &mut scene,
            ManagementCall::Bans(Edit::Add(vec![BanRequest {
                player: named("Alex"),
                reason: None,
                source: None,
                expires: None,
            }])),
        ) else {
            panic!("封禁方法回封禁表");
        };
        assert_eq!(
            bans,
            [UserBan {
                player: NameAndId {
                    uuid: alex,
                    name: "Alex".into()
                },
                reason: DEFAULT_BAN_REASON.into(),
                source: DEFAULT_BAN_SOURCE.into(),
                expires: None,
            }]
        );
        assert_eq!(
            kicked_with(&scene, 0).as_deref(),
            Some("multiplayer.disconnect.banned")
        );
        assert_eq!(kicked_with(&scene, 1), None);

        // `set` 一样的记录不动，不一样的整条换掉。
        // `set` leaves identical records alone and replaces differing ones.
        let reply = call(
            &mut scene,
            ManagementCall::Bans(Edit::Set(vec![BanRequest {
                player: named("Alex"),
                reason: Some("grief".into()),
                source: None,
                expires: Some(4_102_444_800_000),
            }])),
        );
        let ManagementReply::Bans(bans) = reply else {
            panic!("封禁方法回封禁表");
        };
        assert_eq!(bans[0].reason, "grief");
        assert_eq!(bans[0].expires, Some(4_102_444_800_000));
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::Bans(Edit::Remove(vec![named("Alex")]))
            ),
            ManagementReply::Bans(Vec::new())
        );
    }

    #[test]
    fn ip_bans_need_a_valid_address_or_an_online_player_with_one() {
        let mut scene = scene(&[("Alex", 0)]);
        let reply = call(
            &mut scene,
            ManagementCall::IpBans(Edit::Add(vec![
                IpBanRequest {
                    player: None,
                    ip: Some("not an ip".into()),
                    reason: None,
                    source: None,
                    expires: None,
                },
                IpBanRequest {
                    player: Some(named("Alex")),
                    ip: None,
                    reason: None,
                    source: None,
                    expires: None,
                },
                IpBanRequest {
                    player: None,
                    ip: Some("10.0.0.1".into()),
                    reason: Some("spam".into()),
                    source: Some("panel".into()),
                    expires: None,
                },
            ])),
        );
        // 场景里的玩家没有连接地址，只剩那条合法地址。
        // Scene players have no peer address, so only the valid address remains.
        assert_eq!(
            reply,
            ManagementReply::IpBans(vec![IpBan {
                ip: "10.0.0.1".into(),
                reason: "spam".into(),
                source: "panel".into(),
                expires: None,
            }])
        );
        assert!(scene.region.admin_changes.ip_bans);
    }

    #[test]
    fn operators_default_to_the_configured_level_and_update_online_permissions() {
        let mut scene = scene(&[("Alex", 0)]);
        scene.global.properties.op_permission_level = 3;
        let alex = scene.region.players[&scene.id(0)].uuid;
        let reply = call(
            &mut scene,
            ManagementCall::Operators(Edit::Add(vec![OpRequest {
                player: named("Alex"),
                level: None,
                bypasses_player_limit: None,
            }])),
        );
        assert_eq!(
            reply,
            ManagementReply::Operators(vec![Operator {
                player: NameAndId {
                    uuid: alex,
                    name: "Alex".into()
                },
                level: 3,
                bypasses_player_limit: false,
            }])
        );
        let player = &scene.region.players[&scene.id(0)];
        assert_eq!((player.permission_level, player.is_op), (3, true));
        // 在线玩家收到 `entity_event` 24 + 3 和新的命令树。
        // The online player gets `entity_event` 24 + 3 and a new command tree.
        assert!(scene.packets(0, clientbound::COMMANDS).next().is_some());

        call(
            &mut scene,
            ManagementCall::Operators(Edit::Remove(vec![named("Alex")])),
        );
        let player = &scene.region.players[&scene.id(0)];
        assert_eq!((player.permission_level, player.is_op), (0, false));
        assert!(scene.global.admin.ops.is_empty());
    }

    #[test]
    fn kick_reports_only_online_players_and_uses_the_default_reason() {
        let mut scene = scene(&[("Alex", 0)]);
        let reply = call(
            &mut scene,
            ManagementCall::Kick(vec![
                KickRequest {
                    player: named("Alex"),
                    message: None,
                },
                KickRequest {
                    player: named("Ghost"),
                    message: Some(Component::text("bye")),
                },
            ]),
        );
        assert_eq!(reply, ManagementReply::Kicked(vec![named("Alex")]));
        assert_eq!(
            kicked_with(&scene, 0).as_deref(),
            Some("multiplayer.disconnect.kicked")
        );
    }

    #[test]
    fn system_messages_need_a_message_and_a_non_empty_receiver_list() {
        let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
        let message = Some(Component::text("hello"));
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::SystemMessage {
                    message: None,
                    overlay: false,
                    receivers: None,
                }
            ),
            ManagementReply::Bool(false)
        );
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::SystemMessage {
                    message: message.clone(),
                    overlay: false,
                    receivers: Some(Vec::new()),
                }
            ),
            ManagementReply::Bool(false)
        );
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::SystemMessage {
                    message,
                    overlay: false,
                    receivers: Some(vec![named("Steve")]),
                }
            ),
            ManagementReply::Bool(true)
        );
        assert!(scene.messages(0).is_empty());
        assert_eq!(scene.messages(1), ["hello"]);
    }

    #[test]
    fn settings_read_back_after_writing_and_force_the_game_mode() {
        let mut scene = scene(&[("Alex", 0)]);
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::Setting(Setting::Difficulty, Some(SettingValue::Name("hard")))
            ),
            ManagementReply::Setting(SettingValue::Name("hard"))
        );
        assert!(
            scene
                .packets(0, clientbound::CHANGE_DIFFICULTY)
                .next()
                .is_some()
        );
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::Setting(Setting::Autosave, Some(SettingValue::Bool(false)))
            ),
            ManagementReply::Setting(SettingValue::Bool(false))
        );
        assert_eq!(
            scene.global.save_requests,
            [crate::save_session::SaveCommand::SaveOff]
        );
        scene.global.properties.force_game_mode = true;
        call(
            &mut scene,
            ManagementCall::Setting(Setting::GameMode, Some(SettingValue::Name("adventure"))),
        );
        assert_eq!(
            scene.region.players[&scene.id(0)].game_mode,
            GameMode::Adventure
        );
        assert_eq!(
            call(&mut scene, ManagementCall::Setting(Setting::GameMode, None)),
            ManagementReply::Setting(SettingValue::Name("adventure"))
        );
    }

    /// `PlayerList.setSimulationDistance`：写回配置，再给所有人广播一个 VarInt。
    ///
    /// `PlayerList.setSimulationDistance`: write the configuration back, then broadcast one
    /// VarInt to everyone.
    #[test]
    fn simulation_distance_changes_are_broadcast() {
        let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::Setting(Setting::SimulationDistance, Some(SettingValue::Int(6)))
            ),
            ManagementReply::Setting(SettingValue::Int(6))
        );
        for index in 0..2 {
            let bodies: Vec<&[u8]> = scene
                .packets(index, clientbound::SET_SIMULATION_DISTANCE)
                .collect();
            assert_eq!(bodies, [&[6_u8][..]]);
        }
    }

    /// `PlayerList.setViewDistance`：广播原值的 `set_chunk_cache_radius`，回复也是原值
    /// （`getViewDistance` 读不夹的字段）；票表收到夹到 2..=32 的值（`ChunkMap`）。
    ///
    /// `PlayerList.setViewDistance`: broadcast `set_chunk_cache_radius` with the raw value and
    /// reply with it (`getViewDistance` reads the unclamped field); the tickets get the value
    /// clamped to 2..=32 (`ChunkMap`).
    #[test]
    fn view_distance_changes_are_broadcast_and_queued_clamped() {
        let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::Setting(Setting::ViewDistance, Some(SettingValue::Int(40)))
            ),
            ManagementReply::Setting(SettingValue::Int(40))
        );
        for index in 0..2 {
            let bodies: Vec<&[u8]> = scene
                .packets(index, clientbound::SET_CHUNK_CACHE_RADIUS)
                .collect();
            assert_eq!(bodies, [&[40_u8][..]]);
        }
        assert_eq!(
            scene.global.ticket_requests,
            [mc_bamboo_world::director::TicketOp::ViewDistance(32)]
        );
    }

    #[test]
    fn game_rule_updates_check_the_rule_and_its_type_and_notify() {
        let mut scene = scene(&[("Alex", 0)]);
        let (sender, receiver) = std::sync::mpsc::channel();
        scene.global.admin_messages = Some(sender);
        scene.global.management_events = true;
        assert!(matches!(
            call(
                &mut scene,
                ManagementCall::UpdateGameRule {
                    key: "minecraft:no_such_rule".into(),
                    value: RuleValue::Bool(true),
                }
            ),
            ManagementReply::InvalidParams(_)
        ));
        assert!(matches!(
            call(
                &mut scene,
                ManagementCall::UpdateGameRule {
                    key: "minecraft:keep_inventory".into(),
                    value: RuleValue::Int(1),
                }
            ),
            ManagementReply::InvalidParams(_)
        ));
        let rule = TypedRule {
            key: "minecraft:keep_inventory".into(),
            value: RuleValue::Bool(true),
        };
        assert_eq!(
            call(
                &mut scene,
                ManagementCall::UpdateGameRule {
                    key: "minecraft:keep_inventory".into(),
                    value: RuleValue::Bool(true),
                }
            ),
            ManagementReply::GameRule(rule.clone())
        );
        assert_eq!(
            receiver.try_iter().collect::<Vec<_>>(),
            [crate::admin::AdminMessage::Notify(
                ManagementEvent::GameRuleChanged(rule)
            )]
        );
        let ManagementReply::GameRules(rules) = call(&mut scene, ManagementCall::GameRules) else {
            panic!("规则表");
        };
        assert_eq!(
            rules.len(),
            RULES.iter().filter(|rule| rule.enabled).count()
        );
    }
}
