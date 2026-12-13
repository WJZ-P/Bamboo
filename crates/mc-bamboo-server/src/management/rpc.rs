//! JSON-RPC 2.0 的信封、方法表、参数解码和结果编码（官方 `Connection`、`IncomingRpcMethod`
//! 和各 `*Dto` 的 `Codec`）。
//!
//! The JSON-RPC 2.0 envelope, method table, parameter decoding and result encoding (vanilla
//! `Connection`, `IncomingRpcMethod` and the `Codec` of each `*Dto`).

use mc_bamboo_game::{
    admin::NameAndId,
    management::{
        BanRequest, Edit, IpBan, IpBanRequest, KickRequest, ManagementCall, ManagementReply,
        OpRequest, Operator, PlayerRef, RuleValue, Setting, SettingValue, TypedRule, UserBan,
    },
};
use mc_bamboo_protocol::text::{Component, TranslateArg};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// 官方 `JsonRPCErrors`。 / Vanilla `JsonRPCErrors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    Parse,
    InvalidRequest,
    MethodNotFound,
    InvalidParams,
    Internal,
}

impl ErrorKind {
    fn code(self) -> i32 {
        match self {
            Self::Parse => -32700,
            Self::InvalidRequest => -32600,
            Self::MethodNotFound => -32601,
            Self::InvalidParams => -32602,
            Self::Internal => -32603,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Parse => "Parse error",
            Self::InvalidRequest => "Invalid Request",
            Self::MethodNotFound => "Method not found",
            Self::InvalidParams => "Invalid params",
            Self::Internal => "Internal error",
        }
    }
}

/// 一次失败：错误种类和放进 `data` 的说明。
///
/// A failure: the error kind and the text for `data`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RpcError {
    pub(crate) kind: ErrorKind,
    pub(crate) data: Option<String>,
}

impl RpcError {
    fn params(data: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::InvalidParams,
            data: Some(data.into()),
        }
    }
}

/// 官方 `JsonRPCUtils.createError`：`data` 为空白时不写。
///
/// Vanilla `JsonRPCUtils.createError`: a blank `data` is omitted.
pub(crate) fn error_response(id: Value, error: &RpcError) -> Value {
    let mut body = Map::new();
    body.insert("code".into(), json!(error.kind.code()));
    body.insert("message".into(), json!(error.kind.message()));
    if let Some(data) = error.data.as_deref().filter(|data| !data.trim().is_empty()) {
        body.insert("data".into(), json!(data));
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": Value::Object(body) })
}

/// 官方 `JsonRPCUtils.createSuccessResult`。 / Vanilla `JsonRPCUtils.createSuccessResult`.
pub(crate) fn success_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// 官方 `JsonRPCUtils.createRequest` 的通知形式：没有 `id`，参数为空时不写 `params`。
///
/// The notification form of vanilla `JsonRPCUtils.createRequest`: no `id`, and no `params`
/// when there are none.
pub(crate) fn notification(method: &str, param: Option<Value>) -> String {
    let mut object = Map::new();
    object.insert("jsonrpc".into(), json!("2.0"));
    object.insert("method".into(), json!(method));
    if let Some(param) = param {
        object.insert("params".into(), Value::Array(vec![param]));
    }
    Value::Object(object).to_string()
}

/// 名单方法的动作。 / A list method's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListOp {
    Get,
    Set,
    Add,
    Remove,
    Clear,
}

/// 连接层自己管的设置（官方读写 `DedicatedServer` 上的网络设置）。
///
/// The settings the connection layer owns (vanilla reads and writes network settings on
/// `DedicatedServer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalSetting {
    MaxPlayers,
    Motd,
    AcceptTransfers,
    StatusHeartbeatInterval,
    HideOnlinePlayers,
    StatusReplies,
}

/// 方法要做的事。 / What a method does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Discover,
    Allowlist(ListOp),
    Bans(ListOp),
    IpBans(ListOp),
    Operators(ListOp),
    Players,
    Kick,
    Status,
    Save,
    Stop,
    SystemMessage,
    World(Setting, bool),
    Local(LocalSetting, bool),
    GameRules,
    UpdateGameRule,
}

/// 官方 `IncomingRpcMethods` 注册的方法：名字（不带 `minecraft:`）、参数名（无参方法为
/// `None`）和动作。
///
/// The methods vanilla `IncomingRpcMethods` registers: name (without `minecraft:`), the
/// parameter name (`None` for a parameterless method) and the action.
const METHODS: &[(&str, Option<&str>, Method)] = &[
    ("allowlist", None, Method::Allowlist(ListOp::Get)),
    (
        "allowlist/set",
        Some("players"),
        Method::Allowlist(ListOp::Set),
    ),
    ("allowlist/add", Some("add"), Method::Allowlist(ListOp::Add)),
    (
        "allowlist/remove",
        Some("remove"),
        Method::Allowlist(ListOp::Remove),
    ),
    ("allowlist/clear", None, Method::Allowlist(ListOp::Clear)),
    ("bans", None, Method::Bans(ListOp::Get)),
    ("bans/set", Some("bans"), Method::Bans(ListOp::Set)),
    ("bans/add", Some("add"), Method::Bans(ListOp::Add)),
    ("bans/remove", Some("remove"), Method::Bans(ListOp::Remove)),
    ("bans/clear", None, Method::Bans(ListOp::Clear)),
    ("ip_bans", None, Method::IpBans(ListOp::Get)),
    ("ip_bans/set", Some("banlist"), Method::IpBans(ListOp::Set)),
    ("ip_bans/add", Some("add"), Method::IpBans(ListOp::Add)),
    ("ip_bans/remove", Some("ip"), Method::IpBans(ListOp::Remove)),
    ("ip_bans/clear", None, Method::IpBans(ListOp::Clear)),
    ("players", None, Method::Players),
    ("players/kick", Some("kick"), Method::Kick),
    ("operators", None, Method::Operators(ListOp::Get)),
    (
        "operators/set",
        Some("operators"),
        Method::Operators(ListOp::Set),
    ),
    ("operators/add", Some("add"), Method::Operators(ListOp::Add)),
    (
        "operators/remove",
        Some("remove"),
        Method::Operators(ListOp::Remove),
    ),
    ("operators/clear", None, Method::Operators(ListOp::Clear)),
    ("server/status", None, Method::Status),
    ("server/save", Some("flush"), Method::Save),
    ("server/stop", None, Method::Stop),
    (
        "server/system_message",
        Some("message"),
        Method::SystemMessage,
    ),
    (
        "serversettings/autosave",
        None,
        Method::World(Setting::Autosave, false),
    ),
    (
        "serversettings/autosave/set",
        Some("enable"),
        Method::World(Setting::Autosave, true),
    ),
    (
        "serversettings/difficulty",
        None,
        Method::World(Setting::Difficulty, false),
    ),
    (
        "serversettings/difficulty/set",
        Some("difficulty"),
        Method::World(Setting::Difficulty, true),
    ),
    (
        "serversettings/enforce_allowlist",
        None,
        Method::World(Setting::EnforceAllowlist, false),
    ),
    (
        "serversettings/enforce_allowlist/set",
        Some("enforce"),
        Method::World(Setting::EnforceAllowlist, true),
    ),
    (
        "serversettings/use_allowlist",
        None,
        Method::World(Setting::UseAllowlist, false),
    ),
    (
        "serversettings/use_allowlist/set",
        Some("use"),
        Method::World(Setting::UseAllowlist, true),
    ),
    (
        "serversettings/max_players",
        None,
        Method::Local(LocalSetting::MaxPlayers, false),
    ),
    (
        "serversettings/max_players/set",
        Some("max"),
        Method::Local(LocalSetting::MaxPlayers, true),
    ),
    (
        "serversettings/pause_when_empty_seconds",
        None,
        Method::World(Setting::PauseWhenEmptySeconds, false),
    ),
    (
        "serversettings/pause_when_empty_seconds/set",
        Some("seconds"),
        Method::World(Setting::PauseWhenEmptySeconds, true),
    ),
    (
        "serversettings/player_idle_timeout",
        None,
        Method::World(Setting::PlayerIdleTimeout, false),
    ),
    (
        "serversettings/player_idle_timeout/set",
        Some("seconds"),
        Method::World(Setting::PlayerIdleTimeout, true),
    ),
    (
        "serversettings/allow_flight",
        None,
        Method::World(Setting::AllowFlight, false),
    ),
    (
        "serversettings/allow_flight/set",
        Some("allow"),
        Method::World(Setting::AllowFlight, true),
    ),
    (
        "serversettings/motd",
        None,
        Method::Local(LocalSetting::Motd, false),
    ),
    (
        "serversettings/motd/set",
        Some("message"),
        Method::Local(LocalSetting::Motd, true),
    ),
    (
        "serversettings/spawn_protection_radius",
        None,
        Method::World(Setting::SpawnProtectionRadius, false),
    ),
    (
        "serversettings/spawn_protection_radius/set",
        Some("radius"),
        Method::World(Setting::SpawnProtectionRadius, true),
    ),
    (
        "serversettings/force_game_mode",
        None,
        Method::World(Setting::ForceGameMode, false),
    ),
    (
        "serversettings/force_game_mode/set",
        Some("force"),
        Method::World(Setting::ForceGameMode, true),
    ),
    (
        "serversettings/game_mode",
        None,
        Method::World(Setting::GameMode, false),
    ),
    (
        "serversettings/game_mode/set",
        Some("mode"),
        Method::World(Setting::GameMode, true),
    ),
    (
        "serversettings/view_distance",
        None,
        Method::World(Setting::ViewDistance, false),
    ),
    (
        "serversettings/view_distance/set",
        Some("distance"),
        Method::World(Setting::ViewDistance, true),
    ),
    (
        "serversettings/simulation_distance",
        None,
        Method::World(Setting::SimulationDistance, false),
    ),
    (
        "serversettings/simulation_distance/set",
        Some("distance"),
        Method::World(Setting::SimulationDistance, true),
    ),
    (
        "serversettings/accept_transfers",
        None,
        Method::Local(LocalSetting::AcceptTransfers, false),
    ),
    (
        "serversettings/accept_transfers/set",
        Some("accept"),
        Method::Local(LocalSetting::AcceptTransfers, true),
    ),
    (
        "serversettings/status_heartbeat_interval",
        None,
        Method::Local(LocalSetting::StatusHeartbeatInterval, false),
    ),
    (
        "serversettings/status_heartbeat_interval/set",
        Some("seconds"),
        Method::Local(LocalSetting::StatusHeartbeatInterval, true),
    ),
    (
        "serversettings/operator_user_permission_level",
        None,
        Method::World(Setting::OperatorUserPermissionLevel, false),
    ),
    (
        "serversettings/operator_user_permission_level/set",
        Some("level"),
        Method::World(Setting::OperatorUserPermissionLevel, true),
    ),
    (
        "serversettings/hide_online_players",
        None,
        Method::Local(LocalSetting::HideOnlinePlayers, false),
    ),
    (
        "serversettings/hide_online_players/set",
        Some("hide"),
        Method::Local(LocalSetting::HideOnlinePlayers, true),
    ),
    (
        "serversettings/status_replies",
        None,
        Method::Local(LocalSetting::StatusReplies, false),
    ),
    (
        "serversettings/status_replies/set",
        Some("enable"),
        Method::Local(LocalSetting::StatusReplies, true),
    ),
    (
        "serversettings/entity_broadcast_range",
        None,
        Method::World(Setting::EntityBroadcastRange, false),
    ),
    (
        "serversettings/entity_broadcast_range/set",
        Some("percentage_points"),
        Method::World(Setting::EntityBroadcastRange, true),
    ),
    ("gamerules", None, Method::GameRules),
    ("gamerules/update", Some("gamerule"), Method::UpdateGameRule),
];

/// 官方 `Identifier.tryParse`：命名空间 `[a-z0-9_.-]`，路径再加 `/`，缺省命名空间是
/// `minecraft`。
///
/// Vanilla `Identifier.tryParse`: namespace `[a-z0-9_.-]`, path also `/`, default namespace
/// `minecraft`.
fn parse_identifier(text: &str) -> Option<(&str, &str)> {
    let (namespace, path) = text.split_once(':').unwrap_or(("minecraft", text));
    let namespace = if namespace.is_empty() {
        "minecraft"
    } else {
        namespace
    };
    let namespace_ok = namespace
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'));
    let path_ok = path
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'/'));
    (namespace_ok && path_ok).then_some((namespace, path))
}

/// 官方 `Connection.dispatchIncomingRequest` 的查表：方法名不是合法标识符是无效请求，查不到
/// 是找不到方法。`rpc.discover` 只在 `minecraft` 命名空间外单独登记。
///
/// The lookup of vanilla `Connection.dispatchIncomingRequest`: a method that is not a valid
/// identifier is an invalid request, an unknown one is not found. `rpc.discover` is
/// registered on its own.
pub(crate) fn find(method: &str) -> Result<(Option<&'static str>, Method), RpcError> {
    let Some((namespace, path)) = parse_identifier(method) else {
        return Err(RpcError {
            kind: ErrorKind::InvalidRequest,
            data: Some(format!("Failed to parse method value: {method}")),
        });
    };
    if namespace == "minecraft" {
        if path == "rpc.discover" {
            return Ok((None, Method::Discover));
        }
        if let Some((_, param, action)) = METHODS.iter().find(|(name, ..)| *name == path) {
            return Ok((*param, *action));
        }
    }
    Err(RpcError {
        kind: ErrorKind::MethodNotFound,
        data: Some(format!("Method not found: {method}")),
    })
}

/// 官方 `IncomingRpcMethod.Method/ParameterlessMethod.apply` 取参数的那一段。
///
/// The parameter-fetching part of vanilla `IncomingRpcMethod.Method/ParameterlessMethod.apply`.
pub(crate) fn take_param<'a>(
    name: Option<&str>,
    params: Option<&'a Value>,
) -> Result<Option<&'a Value>, RpcError> {
    let Some(name) = name else {
        return match params {
            None => Ok(None),
            Some(Value::Array(items)) if items.is_empty() => Ok(None),
            Some(_) => Err(RpcError::params("Expected no params, or an empty array")),
        };
    };
    match params {
        Some(Value::Object(object)) => object.get(name).map(Some).ok_or_else(|| {
            RpcError::params(format!(
                "Params passed by-name, but expected param [{name}] does not exist"
            ))
        }),
        Some(Value::Array(items)) if items.len() == 1 => Ok(Some(&items[0])),
        Some(Value::Array(_)) => Err(RpcError::params(
            "Expected exactly one element in the params array",
        )),
        _ => Err(RpcError::params("Expected params as array or named")),
    }
}

type Decoded<T> = Result<T, String>;

fn object(value: &Value) -> Decoded<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| format!("Not a map: {value}"))
}

fn required<'a>(map: &'a Map<String, Value>, key: &str) -> Decoded<&'a Value> {
    map.get(key)
        .ok_or_else(|| format!("No key {key} in MapLike[{}]", Value::Object(map.clone())))
}

pub(crate) fn string(value: &Value) -> Decoded<String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("Not a string: {value}"))
}

pub(crate) fn boolean(value: &Value) -> Decoded<bool> {
    value
        .as_bool()
        .ok_or_else(|| format!("Not a boolean: {value}"))
}

/// DFU `Codec.INT`：数字转成 `int`（小数截掉）。 / DFU `Codec.INT`: a number as an `int`.
pub(crate) fn int(value: &Value) -> Decoded<i32> {
    if let Some(number) = value.as_i64() {
        return Ok(number as i32);
    }
    value
        .as_f64()
        .map(|number| number as i32)
        .ok_or_else(|| format!("Not a number: {value}"))
}

/// `optionalFieldOf`：缺省是 `None`，有值就要解得开。
///
/// `optionalFieldOf`: missing is `None`; a present value must decode.
fn optional<T>(
    map: &Map<String, Value>,
    key: &str,
    decode: impl FnOnce(&Value) -> Decoded<T>,
) -> Decoded<Option<T>> {
    map.get(key).map(decode).transpose()
}

/// `lenientOptionalFieldOf`：解不开当没有。 / `lenientOptionalFieldOf`: an undecodable
/// value counts as missing.
fn lenient<T>(
    map: &Map<String, Value>,
    key: &str,
    decode: impl FnOnce(&Value) -> Decoded<T>,
) -> Option<T> {
    map.get(key).and_then(|value| decode(value).ok())
}

fn list<T>(value: &Value, decode: impl Fn(&Value) -> Decoded<T>) -> Decoded<Vec<T>> {
    value
        .as_array()
        .ok_or_else(|| format!("Not a list: {value}"))?
        .iter()
        .map(decode)
        .collect()
}

/// `UUIDUtil.STRING_CODEC`：带连字符的 UUID。 / `UUIDUtil.STRING_CODEC`: a hyphenated UUID.
fn uuid(value: &Value) -> Decoded<Uuid> {
    let text = string(value)?;
    Uuid::parse_str(&text).map_err(|error| format!("Invalid UUID {text}: {error}"))
}

/// `PlayerDto.CODEC`。
fn player(value: &Value) -> Decoded<PlayerRef> {
    let map = object(value)?;
    Ok(PlayerRef {
        id: optional(map, "id", uuid)?,
        name: optional(map, "name", string)?,
    })
}

/// `ExtraCodecs.INSTANT_ISO8601`：解成 Unix 毫秒。 / Decoded as Unix milliseconds.
fn instant(value: &Value) -> Decoded<i64> {
    let text = string(value)?;
    chrono::DateTime::parse_from_rfc3339(&text)
        .map(|time| time.timestamp_millis())
        .map_err(|error| format!("Failed to parse instant {text}: {error}"))
}

/// `Message.CODEC` 和 `Message.asComponent`：有翻译键时优先，参数是纯文本。
///
/// `Message.CODEC` and `Message.asComponent`: a translation key wins; its arguments are
/// plain text.
fn message(value: &Value) -> Decoded<Option<Component>> {
    let map = object(value)?;
    let literal = optional(map, "literal", string)?;
    let translatable = optional(map, "translatable", string)?;
    let params =
        lenient(map, "translatableParams", |value| list(value, string)).unwrap_or_default();
    Ok(match (translatable, literal) {
        (Some(key), _) => Some(Component::translate(
            key,
            params.into_iter().map(TranslateArg::from),
        )),
        (None, Some(text)) => Some(Component::text(text)),
        (None, None) => None,
    })
}

fn user_ban(value: &Value) -> Decoded<BanRequest> {
    let map = object(value)?;
    Ok(BanRequest {
        player: player(required(map, "player")?)?,
        reason: optional(map, "reason", string)?,
        source: optional(map, "source", string)?,
        expires: optional(map, "expires", instant)?,
    })
}

/// `IpBanDto`（`ip_bans/set`）：`ip` 必填。 / `IpBanDto` (`ip_bans/set`): `ip` is required.
fn ip_ban(value: &Value) -> Decoded<IpBanRequest> {
    let map = object(value)?;
    Ok(IpBanRequest {
        player: None,
        ip: Some(string(required(map, "ip")?)?),
        reason: optional(map, "reason", string)?,
        source: optional(map, "source", string)?,
        expires: optional(map, "expires", instant)?,
    })
}

/// `IncomingIpBanDto`（`ip_bans/add`）。
fn incoming_ip_ban(value: &Value) -> Decoded<IpBanRequest> {
    let map = object(value)?;
    Ok(IpBanRequest {
        player: optional(map, "player", player)?,
        ip: optional(map, "ip", string)?,
        reason: optional(map, "reason", string)?,
        source: optional(map, "source", string)?,
        expires: optional(map, "expires", instant)?,
    })
}

/// `PermissionLevel.INT_CODEC`：0 到 4。 / `PermissionLevel.INT_CODEC`: 0 to 4.
fn permission_level(value: &Value) -> Decoded<u8> {
    let level = int(value)?;
    u8::try_from(level)
        .ok()
        .filter(|level| *level <= 4)
        .ok_or_else(|| format!("Unknown permission level: {level}"))
}

fn operator(value: &Value) -> Decoded<OpRequest> {
    let map = object(value)?;
    Ok(OpRequest {
        player: player(required(map, "player")?)?,
        level: optional(map, "permissionLevel", permission_level)?,
        bypasses_player_limit: optional(map, "bypassesPlayerLimit", boolean)?,
    })
}

fn kick(value: &Value) -> Decoded<KickRequest> {
    let map = object(value)?;
    Ok(KickRequest {
        player: player(required(map, "player")?)?,
        message: optional(map, "message", message)?.flatten(),
    })
}

fn named(value: &Value, names: &[&'static str]) -> Decoded<&'static str> {
    let text = string(value)?;
    names
        .iter()
        .find(|name| **name == text)
        .copied()
        .ok_or_else(|| format!("Unknown element name:{text}"))
}

const DIFFICULTIES: &[&str] = &["peaceful", "easy", "normal", "hard"];
const GAME_TYPES: &[&str] = &["survival", "creative", "adventure", "spectator"];

fn setting_value(setting: Setting, value: &Value) -> Decoded<SettingValue> {
    Ok(match setting {
        Setting::Autosave
        | Setting::EnforceAllowlist
        | Setting::UseAllowlist
        | Setting::AllowFlight
        | Setting::ForceGameMode => SettingValue::Bool(boolean(value)?),
        Setting::Difficulty => SettingValue::Name(named(value, DIFFICULTIES)?),
        Setting::GameMode => SettingValue::Name(named(value, GAME_TYPES)?),
        Setting::OperatorUserPermissionLevel => {
            SettingValue::Int(i32::from(permission_level(value)?))
        }
        Setting::PauseWhenEmptySeconds
        | Setting::PlayerIdleTimeout
        | Setting::SpawnProtectionRadius
        | Setting::ViewDistance
        | Setting::SimulationDistance
        | Setting::EntityBroadcastRange => SettingValue::Int(int(value)?),
    })
}

/// `GameRuleUpdate` 的无类型形式：`key` 是规则的注册名，`value` 按规则的类型解。
///
/// The untyped `GameRuleUpdate`: `key` names the rule, `value` decodes by the rule's type.
fn game_rule(value: &Value) -> Decoded<(String, RuleValue)> {
    let map = object(value)?;
    let key = string(required(map, "key")?)?;
    let raw = required(map, "value")?;
    let value = match raw {
        Value::Bool(value) => RuleValue::Bool(*value),
        _ => RuleValue::Int(int(raw)?),
    };
    Ok((key, value))
}

fn edit<A, R>(
    op: ListOp,
    param: Option<&Value>,
    add: impl Fn(&Value) -> Decoded<A>,
    remove: impl Fn(&Value) -> Decoded<R>,
) -> Decoded<Edit<A, R>> {
    let param = || param.ok_or_else(|| "Missing params".to_owned());
    Ok(match op {
        ListOp::Get => Edit::Get,
        ListOp::Clear => Edit::Clear,
        ListOp::Set => Edit::Set(list(param()?, add)?),
        ListOp::Add => Edit::Add(list(param()?, add)?),
        ListOp::Remove => Edit::Remove(list(param()?, remove)?),
    })
}

/// 一次请求解出来要做的事。 / What a decoded request does.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Prepared {
    Discover,
    World(ManagementCall),
    Local(LocalSetting, Option<Value>),
}

/// 按方法解参数。 / Decode the parameter for a method.
pub(crate) fn prepare(method: Method, param: Option<&Value>) -> Result<Prepared, RpcError> {
    let value = || param.ok_or_else(|| "Missing params".to_owned());
    let call = match method {
        Method::Discover => return Ok(Prepared::Discover),
        Method::Allowlist(op) => edit(op, param, player, player).map(ManagementCall::Allowlist),
        Method::Bans(op) => edit(op, param, user_ban, player).map(ManagementCall::Bans),
        Method::IpBans(op) => {
            let add = if op == ListOp::Set {
                ip_ban
            } else {
                incoming_ip_ban
            };
            edit(op, param, add, string).map(ManagementCall::IpBans)
        }
        Method::Operators(op) => edit(op, param, operator, player).map(ManagementCall::Operators),
        Method::Players => Ok(ManagementCall::Players),
        Method::Kick => value()
            .and_then(|value| list(value, kick))
            .map(ManagementCall::Kick),
        Method::Status => Ok(ManagementCall::Status),
        Method::Save => value()
            .and_then(boolean)
            .map(|flush| ManagementCall::Save { flush }),
        Method::Stop => Ok(ManagementCall::Stop),
        Method::SystemMessage => value().and_then(|value| {
            let map = object(value)?;
            Ok(ManagementCall::SystemMessage {
                message: message(required(map, "message")?)?,
                overlay: boolean(required(map, "overlay")?)?,
                receivers: lenient(map, "receivingPlayers", |value| list(value, player)),
            })
        }),
        Method::World(setting, false) => Ok(ManagementCall::Setting(setting, None)),
        Method::World(setting, true) => value()
            .and_then(|value| setting_value(setting, value))
            .map(|value| ManagementCall::Setting(setting, Some(value))),
        Method::Local(setting, set) => {
            return Ok(Prepared::Local(
                setting,
                set.then(|| param.cloned()).flatten(),
            ));
        }
        Method::GameRules => Ok(ManagementCall::GameRules),
        Method::UpdateGameRule => value()
            .and_then(game_rule)
            .map(|(key, value)| ManagementCall::UpdateGameRule { key, value }),
    };
    call.map(Prepared::World).map_err(RpcError::params)
}

fn player_json(player: &NameAndId) -> Value {
    json!({ "id": player.uuid.to_string(), "name": player.name })
}

fn player_ref_json(player: &PlayerRef) -> Value {
    let mut map = Map::new();
    if let Some(id) = player.id {
        map.insert("id".into(), json!(id.to_string()));
    }
    if let Some(name) = &player.name {
        map.insert("name".into(), json!(name));
    }
    Value::Object(map)
}

/// `ExtraCodecs.INSTANT_ISO8601` 的写法：`DateTimeFormatter.ISO_INSTANT`。
///
/// How `ExtraCodecs.INSTANT_ISO8601` writes: `DateTimeFormatter.ISO_INSTANT`.
fn instant_json(millis: i64) -> Value {
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|time| json!(time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)))
        .unwrap_or(Value::Null)
}

/// `UserBanDto`：`reason` 和 `source` 总在，`expires` 有才写。
///
/// `UserBanDto`: `reason` and `source` always, `expires` only when set.
pub(crate) fn user_ban_json(ban: &UserBan) -> Value {
    let mut map = Map::new();
    map.insert("player".into(), player_json(&ban.player));
    map.insert("reason".into(), json!(ban.reason));
    map.insert("source".into(), json!(ban.source));
    if let Some(expires) = ban.expires {
        map.insert("expires".into(), instant_json(expires));
    }
    Value::Object(map)
}

pub(crate) fn ip_ban_json(ban: &IpBan) -> Value {
    let mut map = Map::new();
    map.insert("ip".into(), json!(ban.ip));
    map.insert("reason".into(), json!(ban.reason));
    map.insert("source".into(), json!(ban.source));
    if let Some(expires) = ban.expires {
        map.insert("expires".into(), instant_json(expires));
    }
    Value::Object(map)
}

pub(crate) fn operator_json(op: &Operator) -> Value {
    json!({
        "player": player_json(&op.player),
        "permissionLevel": op.level,
        "bypassesPlayerLimit": op.bypasses_player_limit,
    })
}

pub(crate) fn player_list_json(players: &[NameAndId]) -> Value {
    Value::Array(players.iter().map(player_json).collect())
}

/// `ServerState`：玩家表为空时不写（`lenientOptionalFieldOf` 的缺省值）。
///
/// `ServerState`: an empty player list is omitted (the `lenientOptionalFieldOf` default).
pub(crate) fn server_state_json(started: bool, players: &[NameAndId]) -> Value {
    let mut map = Map::new();
    map.insert("started".into(), json!(started));
    if !players.is_empty() {
        map.insert("players".into(), player_list_json(players));
    }
    map.insert(
        "version".into(),
        json!({ "name": mc_bamboo_protocol::GAME_VERSION, "protocol": mc_bamboo_protocol::PROTOCOL_VERSION }),
    );
    Value::Object(map)
}

pub(crate) fn typed_rule_json(rule: &TypedRule) -> Value {
    let (kind, value) = match rule.value {
        RuleValue::Bool(value) => ("boolean", json!(value)),
        RuleValue::Int(value) => ("integer", json!(value)),
    };
    json!({ "type": kind, "key": rule.key, "value": value })
}

/// 把世界线程的结果编成 JSON。 / Encode a world-thread result as JSON.
pub(crate) fn reply_json(reply: ManagementReply) -> Result<Value, RpcError> {
    Ok(match reply {
        ManagementReply::Players(players) => player_list_json(&players),
        ManagementReply::Bans(bans) => Value::Array(bans.iter().map(user_ban_json).collect()),
        ManagementReply::IpBans(bans) => Value::Array(bans.iter().map(ip_ban_json).collect()),
        ManagementReply::Operators(ops) => Value::Array(ops.iter().map(operator_json).collect()),
        ManagementReply::Status { started, players } => server_state_json(started, &players),
        ManagementReply::Bool(value) => json!(value),
        ManagementReply::Setting(SettingValue::Bool(value)) => json!(value),
        ManagementReply::Setting(SettingValue::Int(value)) => json!(value),
        ManagementReply::Setting(SettingValue::Name(value)) => json!(value),
        ManagementReply::GameRules(rules) => {
            Value::Array(rules.iter().map(typed_rule_json).collect())
        }
        ManagementReply::GameRule(rule) => typed_rule_json(&rule),
        ManagementReply::Kicked(players) => {
            Value::Array(players.iter().map(player_ref_json).collect())
        }
        ManagementReply::InvalidParams(message) => return Err(RpcError::params(message)),
    })
}

/// 请求里 `id` 的三种合法写法（官方 `isValidRequestId`）。
///
/// The three valid request `id` forms (vanilla `isValidRequestId`).
pub(crate) fn valid_request_id(id: &Value) -> bool {
    matches!(id, Value::Null | Value::Number(_) | Value::String(_))
}

/// 一个 JSON 对象按官方 `Connection.handleJsonObject` 分好的类。
///
/// A JSON object classified like vanilla `Connection.handleJsonObject`.
#[derive(Debug, PartialEq)]
pub(crate) enum Envelope<'a> {
    /// 要执行的请求；`id` 为 `None` 时是通知，不回。
    Request {
        id: Option<&'a Value>,
        method: &'a str,
        params: Option<&'a Value>,
    },
    /// 直接回这条（无效请求等）。 / Answer this directly (an invalid request and so on).
    Reply(Value),
    /// 不回（对方的回应或错误）。 / No answer (the peer's response or error).
    Silent,
}

pub(crate) fn classify(object: &Map<String, Value>) -> Envelope<'_> {
    let id = object.get("id");
    // `GsonHelper.getAsString(.., "method", null)`：基本类型都转成字符串。
    // `GsonHelper.getAsString(.., "method", null)`: any primitive converts to a string.
    let method = object.get("method");
    let result = object.get("result");
    let error = object.get("error").filter(|error| error.is_object());
    match (method, result, error) {
        (Some(Value::String(method)), None, None) => {
            if let Some(id) = id
                && !valid_request_id(id)
            {
                return Envelope::Reply(error_response(
                    Value::Null,
                    &RpcError {
                        kind: ErrorKind::InvalidRequest,
                        data: Some(
                            "Invalid request id - only String, Number and NULL supported".into(),
                        ),
                    },
                ));
            }
            Envelope::Request {
                id,
                method,
                params: object.get("params"),
            }
        }
        (Some(Value::Object(_) | Value::Array(_)), None, None) => Envelope::Reply(error_response(
            Value::Null,
            &RpcError {
                kind: ErrorKind::Internal,
                data: Some(
                    "Unknown error handling request - check server logs for stack trace".into(),
                ),
            },
        )),
        (Some(_), None, None) => Envelope::Reply(error_response(
            Value::Null,
            &RpcError {
                kind: ErrorKind::MethodNotFound,
                data: Some(format!(
                    "Method not found: {}",
                    method.map(Value::to_string).unwrap_or_default()
                )),
            },
        )),
        (None, Some(_), None) if id.is_some() => Envelope::Silent,
        (None, None, Some(_)) => Envelope::Silent,
        _ => Envelope::Reply(error_response(
            id.cloned().unwrap_or(Value::Null),
            &RpcError {
                kind: ErrorKind::InvalidRequest,
                data: None,
            },
        )),
    }
}

/// `rpc.discover` 的结果：官方 `DiscoveryService` 的 OpenRPC 文档（就是生成报告里那份）。
///
/// The `rpc.discover` result: the OpenRPC document of vanilla `DiscoveryService` (the one
/// in the generated reports).
pub(crate) fn discover() -> Value {
    serde_json::from_str(mc_bamboo_data::JSON_RPC_SCHEMA).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_resolve_by_identifier_and_report_the_vanilla_errors() {
        assert_eq!(
            find("minecraft:allowlist/add"),
            Ok((Some("add"), Method::Allowlist(ListOp::Add)))
        );
        assert_eq!(
            find("allowlist"),
            Ok((None, Method::Allowlist(ListOp::Get)))
        );
        assert_eq!(find("rpc.discover"), Ok((None, Method::Discover)));
        assert_eq!(
            find("Bad Name").unwrap_err().data.as_deref(),
            Some("Failed to parse method value: Bad Name")
        );
        let missing = find("minecraft:nope").unwrap_err();
        assert_eq!(missing.kind, ErrorKind::MethodNotFound);
        assert_eq!(
            missing.data.as_deref(),
            Some("Method not found: minecraft:nope")
        );
    }

    #[test]
    fn every_method_of_the_official_schema_is_registered() {
        let schema: Value = serde_json::from_str(mc_bamboo_data::JSON_RPC_SCHEMA).unwrap();
        let mut count = 0;
        for method in schema["methods"].as_array().unwrap() {
            let name = method["name"].as_str().unwrap();
            if name.starts_with("minecraft:notification/") {
                continue;
            }
            count += 1;
            let (param, _) = find(name).unwrap_or_else(|_| panic!("{name}"));
            let expected = method["params"]
                .as_array()
                .and_then(|params| params.first())
                .map(|param| param["name"].as_str().unwrap());
            assert_eq!(param, expected, "{name}");
        }
        assert_eq!(count, METHODS.len());
    }

    #[test]
    fn params_follow_the_by_position_and_by_name_rules() {
        let one = json!([true]);
        assert_eq!(
            take_param(Some("flush"), Some(&one)),
            Ok(Some(&json!(true)))
        );
        let named = json!({ "flush": false });
        assert_eq!(
            take_param(Some("flush"), Some(&named)),
            Ok(Some(&json!(false)))
        );
        assert_eq!(
            take_param(Some("flush"), Some(&json!({ "other": 1 }))),
            Err(RpcError::params(
                "Params passed by-name, but expected param [flush] does not exist"
            ))
        );
        assert_eq!(
            take_param(Some("flush"), Some(&json!([1, 2]))),
            Err(RpcError::params(
                "Expected exactly one element in the params array"
            ))
        );
        assert_eq!(
            take_param(Some("flush"), None),
            Err(RpcError::params("Expected params as array or named"))
        );
        assert_eq!(take_param(None, Some(&json!([]))), Ok(None));
        assert_eq!(
            take_param(None, Some(&json!({}))),
            Err(RpcError::params("Expected no params, or an empty array"))
        );
    }

    #[test]
    fn dtos_decode_with_optional_fields_and_defaults() {
        let bans = json!([{
            "player": { "name": "Alex" },
            "expires": "2100-01-01T00:00:00Z",
        }]);
        assert_eq!(
            prepare(Method::Bans(ListOp::Add), Some(&bans)),
            Ok(Prepared::World(ManagementCall::Bans(Edit::Add(vec![
                BanRequest {
                    player: PlayerRef {
                        id: None,
                        name: Some("Alex".into()),
                    },
                    reason: None,
                    source: None,
                    expires: Some(4_102_444_800_000),
                }
            ]))))
        );
        let message = json!({
            "message": { "translatable": "chat.type.text", "translatableParams": ["a", "b"], "literal": "x" },
            "overlay": true,
        });
        let Ok(Prepared::World(ManagementCall::SystemMessage {
            message: Some(component),
            overlay: true,
            receivers: None,
        })) = prepare(Method::SystemMessage, Some(&message))
        else {
            panic!("系统消息解得开");
        };
        assert_eq!(
            component,
            Component::translate("chat.type.text", ["a".into(), "b".into()])
        );
        assert!(
            prepare(
                Method::Operators(ListOp::Add),
                Some(&json!([{ "player": {}, "permissionLevel": 9 }]))
            )
            .is_err()
        );
        assert!(prepare(Method::Save, Some(&json!("yes"))).is_err());
        assert_eq!(
            prepare(
                Method::World(Setting::Difficulty, true),
                Some(&json!("hard"))
            ),
            Ok(Prepared::World(ManagementCall::Setting(
                Setting::Difficulty,
                Some(SettingValue::Name("hard"))
            )))
        );
    }

    #[test]
    fn results_encode_in_the_codec_field_order() {
        let ban = UserBan {
            player: NameAndId {
                uuid: Uuid::nil(),
                name: "Alex".into(),
            },
            reason: "Banned by an operator.".into(),
            source: "Management server".into(),
            expires: Some(4_102_444_800_123),
        };
        assert_eq!(
            user_ban_json(&ban).to_string(),
            r#"{"player":{"id":"00000000-0000-0000-0000-000000000000","name":"Alex"},"reason":"Banned by an operator.","source":"Management server","expires":"2100-01-01T00:00:00.123Z"}"#
        );
        assert_eq!(
            server_state_json(true, &[]).to_string(),
            format!(
                r#"{{"started":true,"version":{{"name":"{}","protocol":{}}}}}"#,
                mc_bamboo_protocol::GAME_VERSION,
                mc_bamboo_protocol::PROTOCOL_VERSION
            )
        );
        assert_eq!(
            typed_rule_json(&TypedRule {
                key: "minecraft:keep_inventory".into(),
                value: RuleValue::Bool(true)
            })
            .to_string(),
            r#"{"type":"boolean","key":"minecraft:keep_inventory","value":true}"#
        );
        assert_eq!(
            error_response(
                json!(1),
                &RpcError {
                    kind: ErrorKind::InvalidRequest,
                    data: Some("  ".into())
                }
            )
            .to_string(),
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"Invalid Request"}}"#
        );
        assert_eq!(
            notification("minecraft:notification/server/saving", None),
            r#"{"jsonrpc":"2.0","method":"minecraft:notification/server/saving"}"#
        );
    }

    #[test]
    fn envelopes_split_requests_notifications_and_responses() {
        let request = json!({ "jsonrpc": "2.0", "id": 3, "method": "minecraft:players" });
        assert!(matches!(
            classify(request.as_object().unwrap()),
            Envelope::Request {
                id: Some(_),
                method: "minecraft:players",
                params: None
            }
        ));
        let notification = json!({ "method": "minecraft:players" });
        assert!(matches!(
            classify(notification.as_object().unwrap()),
            Envelope::Request { id: None, .. }
        ));
        let bad_id = json!({ "id": [1], "method": "minecraft:players" });
        assert!(matches!(
            classify(bad_id.as_object().unwrap()),
            Envelope::Reply(_)
        ));
        let response = json!({ "id": 1, "result": 5 });
        assert_eq!(classify(response.as_object().unwrap()), Envelope::Silent);
        let neither = json!({ "id": "x" });
        assert_eq!(
            classify(neither.as_object().unwrap()),
            Envelope::Reply(json!({
                "jsonrpc": "2.0",
                "id": "x",
                "error": { "code": -32600, "message": "Invalid Request" }
            }))
        );
    }
}
