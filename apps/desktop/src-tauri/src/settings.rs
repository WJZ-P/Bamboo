//! 服务器设置：界面和服务器目录里的两份配置文件之间唯一的转换点。
//!
//! 官方 `server.properties` 和 Bamboo 的 `bamboo.toml` 由
//! [`mc_bamboo_server::config_files`] 读写，命令行版用的是同一套代码。
//! 这里只把文件内容变成前端好用的 [`ServerSettings`]，并做界面上的校验。
//!
//! 老版本把设置存在 APP 配置目录的 `server-settings.json` 里：第一次启动时
//! 如果服务器目录里两个新文件都不存在，就导入一次并写成新文件，之后不再读它。

use std::{fs, path::Path, time::Duration};

pub use crate::host::server_directory;
use crate::{
    host::{AppHandle, old_settings_path},
    text::{Answer, Text, text},
};
use mc_bamboo_game::server_properties::{
    difficulty_name, game_mode_name, parse_difficulty, parse_game_mode,
};
use mc_bamboo_game::world_options::{FlatSettings, LevelType};
use mc_bamboo_game::{
    MAX_CHUNK_WORKER_THREADS, MAX_ENTITY_COLLISIONS, MAX_ENTITY_THREADS, MAX_MOB_DISTANCE,
};
use mc_bamboo_server::panel::SettingValue;
use mc_bamboo_server::{
    CLIENT_READ_TIMEOUT, ForwardingMode, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, ServerConfig,
    SettingsInUse,
    config_files::{
        BAMBOO_FILE, ConfigFiles, MAX_BACKUP_INTERVAL_HOURS, MAX_BACKUP_KEEP, PROPERTIES_FILE,
        exclusive, load_or_create, log_startup, read, write,
    },
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

#[cfg(any(feature = "desktop", test))]
pub(crate) const OLD_SETTINGS_FILE: &str = "server-settings.json";

/// 进入游戏之前的停留时限上限，纯粹是界面上的护栏，服务端本身不限制。
const MAX_PRE_PLAY_TIMEOUT_SECONDS: u64 = 3600;

/// 界面上模拟距离的上限。服务端不限制这个值，但玩家的模拟票在 31 区块就到顶，再大效果一样。
///
/// The UI's upper bound for the simulation distance. The server takes any value, but the
/// player simulation ticket saturates at 31 chunks, so more changes nothing.
const MAX_SIMULATION_DISTANCE: i32 = 32;

/// 域名最长就这么多，再带上端口也够。 / As long as a domain gets, with room for a port.
const MAX_ADDRESS: usize = 260;

/// 开着服就能用上的一项设置。 / A setting that a running server can take up.
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// 界面上的名字。 / Its name in the UI.
    pub field: &'static str,
    /// 交给世界时的名字。 / Its name for the world.
    pub name: &'static str,
    /// `server.properties` 里的键。 / Its key in `server.properties`.
    pub key: &'static str,
    pub value: SettingValue,
}

fn clamped(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// 界面显示 `raw` 时用的值：负数的半径、分钟数和 0 同义，过大的模拟距离和上限同义。
/// 所以文件里任何能开服的值在界面上都合法，不会因为一项少见的写法存不了别的设置。
///
/// What the UI shows for a raw file value. Negative radii and minutes mean the same as 0, and
/// an oversized simulation distance the same as the maximum, so every value the server can
/// start with is also valid in the UI.
fn shown(raw: i32, max: i32) -> i32 {
    raw.clamp(0, max)
}

/// 界面上没动过的值照文件里原来的写法留着。 / Keep the file's spelling of an untouched value.
fn unless_untouched(value: i32, raw: i32, max: i32) -> i32 {
    if value == shown(raw, max) { raw } else { value }
}

/// 从代理接收玩家信息的方式，和 [`ForwardingMode`] 一一对应。
///
/// 另写一份是为了固定 JSON 里的拼写，不把服务端的枚举直接暴露给前端。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Forwarding {
    #[default]
    Off,
    Legacy,
    Modern,
}

impl From<Forwarding> for ForwardingMode {
    fn from(forwarding: Forwarding) -> Self {
        match forwarding {
            Forwarding::Off => Self::Off,
            Forwarding::Legacy => Self::Legacy,
            Forwarding::Modern => Self::Modern,
        }
    }
}

impl From<ForwardingMode> for Forwarding {
    fn from(forwarding: ForwardingMode) -> Self {
        match forwarding {
            ForwardingMode::Off => Self::Off,
            ForwardingMode::Legacy => Self::Legacy,
            ForwardingMode::Modern => Self::Modern,
        }
    }
}

/// 新世界用的世界预设，和 [`LevelType`] 一一对应。
///
/// 另写一份是为了固定 JSON 里的拼写，不把世界生成的枚举直接暴露给前端。
///
/// The world preset for a new world, one-to-one with [`LevelType`]. A separate
/// copy fixes the JSON spelling instead of exposing the worldgen enum.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorldType {
    #[default]
    Normal,
    Flat,
    LargeBiomes,
    Amplified,
}

impl From<WorldType> for LevelType {
    fn from(world_type: WorldType) -> Self {
        match world_type {
            WorldType::Normal => Self::Normal,
            WorldType::Flat => Self::Flat,
            WorldType::LargeBiomes => Self::LargeBiomes,
            WorldType::Amplified => Self::Amplified,
        }
    }
}

impl From<LevelType> for WorldType {
    fn from(level_type: LevelType) -> Self {
        match level_type {
            LevelType::Normal => Self::Normal,
            LevelType::Flat => Self::Flat,
            LevelType::LargeBiomes => Self::LargeBiomes,
            LevelType::Amplified => Self::Amplified,
        }
    }
}

/// 老版本 `server-settings.json` 的结构。字段缺省时按 `ServerSettings::default()` 补齐。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct OldSettings {
    host: String,
    port: u16,
    motd: String,
    max_players: u32,
    view_distance: u8,
    pre_play_timeout_seconds: u64,
    max_pre_play_connections: u32,
    keep_alive_seconds: u64,
    compression_threshold: i32,
    online_mode: bool,
    prevent_proxy_connections: bool,
    enforce_secure_profile: bool,
    forwarding: Forwarding,
    forwarding_secret: String,
}

impl Default for OldSettings {
    fn default() -> Self {
        let defaults = ServerSettings::default();
        Self {
            host: defaults.host,
            port: defaults.port,
            motd: defaults.motd,
            max_players: defaults.max_players,
            view_distance: defaults.view_distance,
            pre_play_timeout_seconds: defaults.pre_play_timeout_seconds,
            max_pre_play_connections: defaults.max_pre_play_connections,
            keep_alive_seconds: defaults.keep_alive_seconds,
            compression_threshold: defaults.compression_threshold,
            online_mode: defaults.online_mode,
            prevent_proxy_connections: defaults.prevent_proxy_connections,
            enforce_secure_profile: defaults.enforce_secure_profile,
            forwarding: defaults.forwarding,
            forwarding_secret: defaults.forwarding_secret,
        }
    }
}

fn default_enforce_secure_profile() -> bool {
    true
}

/// 旧草稿里没有 `logLevel` 时用服务端的缺省 info。
///
/// The server default info when an older draft has no `logLevel`.
fn default_log_level() -> String {
    "info".to_owned()
}

/// 界面里可以修改的服务端设置，分成「官方设置」和「Bamboo 设置」两组。
///
/// Bamboo 这一组只有开服的人看得懂、可能要改的几项（`bamboo.toml` 第一次启动写出的
/// 那几项）；其余的高级项不在界面上，保存设置时照文件里原来的写回。
///
/// The server settings the UI can change, split into the official and the
/// Bamboo groups. The Bamboo group holds only the few keys a server owner
/// understands (the ones a first start writes to `bamboo.toml`); the advanced
/// keys are not in the UI and saving keeps whatever the file has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    /// 服务器目录（只读展示），APP 和命令行版共用这里的两个文件。
    pub server_directory: String,
    /// 监听地址。`server-ip` 为空时表示监听所有网卡。
    pub host: String,
    /// 监听端口。
    pub port: u16,
    /// 朋友连接用的地址，`bamboo.toml` 的 `public_address`；空的就给局域网地址。只给界面看。
    ///
    /// The address friends connect to, `public_address` in `bamboo.toml`; empty shows the LAN
    /// address. For the UI only.
    pub public_address: String,
    /// 世界名字。`level-name`，服务器目录 + 它就是世界目录。
    pub level_name: String,
    pub motd: String,
    pub max_players: u32,
    pub view_distance: u8,
    /// 默认游戏模式（`gamemode`），官方的名字。每次开服都盖过存档里的默认模式，但只有第一次
    /// 进服的玩家按它来，来过的玩家用自己存档里的模式。
    ///
    /// The default game mode (`gamemode`) by its official name. It overrides the saved default
    /// on every start, yet only first-time players get it; others keep their own saved mode.
    pub game_mode: String,
    /// `force-gamemode`：玩家每次进服都换回默认游戏模式。
    ///
    /// `force-gamemode`: players get the default game mode on every join.
    pub force_game_mode: bool,
    /// 难度（`difficulty`），官方的名字。每次开服都盖过存档和 `/difficulty` 设的难度。
    ///
    /// The difficulty by its official name; it overrides the save and `/difficulty` on every
    /// start.
    pub difficulty: String,
    /// `hardcore`：只对新建的世界生效，已有存档以 `level.dat` 为准。
    ///
    /// `hardcore`: only for a new world; an existing save follows its `level.dat`.
    pub hardcore: bool,
    /// `white-list`：开服时开不开白名单。`/whitelist on|off` 也会改写这一项。
    ///
    /// `white-list`: whether the whitelist is on at startup. `/whitelist on|off` writes it too.
    pub white_list: bool,
    /// `spawn-protection`：出生点保护半径（格），0 = 不保护。
    ///
    /// `spawn-protection`: the protected radius in blocks; 0 is off.
    pub spawn_protection: i32,
    /// `allow-flight`：不踢悬空太久的玩家。
    ///
    /// `allow-flight`: do not kick players that float for too long.
    pub allow_flight: bool,
    /// `simulation-distance`：玩家周围多少区块内生物、作物和机器会动。
    ///
    /// `simulation-distance`: how many chunks around a player tick.
    pub simulation_distance: i32,
    /// `player-idle-timeout`：挂机多少分钟踢出，0 = 不踢。`/setidletimeout` 也会改写这一项。
    ///
    /// `player-idle-timeout`: minutes before an idle kick; 0 is off. `/setidletimeout` writes
    /// it too.
    pub player_idle_timeout: i32,
    /// 连接进入游戏之前可以停留的秒数。
    pub pre_play_timeout_seconds: u64,
    /// 同时处于进入游戏之前阶段的连接上限。
    pub max_pre_play_connections: u32,
    /// 发送心跳的间隔秒数。
    pub keep_alive_seconds: u64,
    /// 启用压缩的包负载字节数，-1 表示关闭压缩。
    pub compression_threshold: i32,
    /// 要不要做正版验证，和官方的 `online-mode` 相同。和代理转发互斥。
    pub online_mode: bool,
    /// 问 session server 时带上客户端的 IP，和官方的 `prevent-proxy-connections` 相同。
    pub prevent_proxy_connections: bool,
    /// 正版聊天必须签名，和官方的 `enforce-secure-profile` 相同。没开正版验证时不生效。
    #[serde(default = "default_enforce_secure_profile")]
    pub enforce_secure_profile: bool,
    pub forwarding: Forwarding,
    /// Velocity 现代转发用的签名密钥。
    pub forwarding_secret: String,
    /// 实体并行线程数，`bamboo.toml` 的写法：0 = 自动（按核数），1 = 不并行，≥ 2 = 线程数。
    ///
    /// Entity threads as `bamboo.toml` spells them: 0 automatic (by core
    /// count), 1 no parallelism, 2 or more that many threads.
    pub entity_threads: u32,
    /// 每只生物每刻最多处理几次推挤（缺省 8；0 = 不限，和官方一样）。
    ///
    /// Per-mob per-tick push cap (default 8; 0 = unlimited, like vanilla).
    pub max_entity_collisions: u32,
    /// 生物降频距离（格，缺省 32）：0 = 不降频。
    ///
    /// The mob throttle distance in blocks (default 32); 0 disables it.
    pub mob_throttle_distance: i32,
    /// 生物休眠距离（格，缺省 64）：0 = 不休眠。
    ///
    /// The mob sleep distance in blocks (default 64); 0 disables it.
    pub mob_sleep_distance: i32,
    /// 区块生成线程数：0 = 自动（缺省），≥ 1 = 常驻后台线程。
    ///
    /// Chunk worker threads: 0 automatic (default), 1 or more resident threads.
    pub chunk_worker_threads: u32,
    /// 自然刷怪按玩家算上限（缺省开）；关掉只剩官方的全局上限。
    ///
    /// Per-player natural spawn caps (default on); off keeps only the vanilla
    /// global cap.
    pub spawn_per_player_cap: bool,
    /// 世界生成种子，对应 `level-seed` 的原文：空串表示新建世界时随机取一个，
    /// 数字按 `Long.parseLong`，其它字符串按 `String.hashCode` 算成种子（和官方相同）。
    /// 只在新建世界时生效，已有存档的种子以存档里的为准。
    ///
    /// The world seed, verbatim from `level-seed`: empty picks a random one when
    /// a world is created, digits use `Long.parseLong`, any other string uses
    /// `String.hashCode`. Only applies to new worlds; an existing save keeps its
    /// seed.
    pub level_seed: String,
    /// 世界类型，对应 `level-type`。只在新建世界时生效。
    ///
    /// The world preset (`level-type`). Only applies to new worlds.
    pub level_type: WorldType,
    /// 新世界要不要生成结构，对应 `generate-structures`。
    ///
    /// Whether a new world generates structures (`generate-structures`).
    pub generate_structures: bool,
    /// 超平坦预设的 JSON 原文，对应 `generator-settings`，只在 [`WorldType::Flat`] 下生效。
    ///
    /// The flat preset JSON, verbatim from `generator-settings`; only used by
    /// [`WorldType::Flat`].
    pub generator_settings: String,
    /// 自动备份的间隔，单位小时；0 = 不自动备份。
    ///
    /// Hours between automatic backups; 0 is off.
    pub backup_interval_hours: u32,
    /// 最多留几份自动备份。
    ///
    /// How many automatic backups to keep.
    pub backup_keep: u32,
    /// 控制台（终端和界面）和 `logs/latest.log` 的日志级别（error/warn/info/debug/trace），
    /// 写进 `bamboo.toml` 的 `log_level`。
    ///
    /// The console (terminal and UI) and `logs/latest.log` log level
    /// (error/warn/info/debug/trace), written to `log_level` in `bamboo.toml`.
    #[serde(default = "default_log_level")]
    pub log_level: String,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self::from_files(&ConfigFiles::default(), "")
    }
}

impl ServerSettings {
    /// 从两份配置文件组装界面用的设置。`server_directory` 只是展示，不参与保存。
    pub(crate) fn from_files(files: &ConfigFiles, directory: &str) -> Self {
        let official = &files.official;
        let bamboo = &files.bamboo;
        Self {
            server_directory: directory.to_owned(),
            // 空 server-ip 在界面上显示成「所有网卡」用的地址；保存时再换回空。
            host: if official.server_ip.is_empty() {
                "0.0.0.0".to_owned()
            } else {
                official.server_ip.clone()
            },
            port: official.server_port,
            public_address: bamboo.public_address.clone(),
            level_name: official.level_name.clone(),
            motd: official.motd.clone(),
            max_players: official.max_players,
            view_distance: official.view_distance,
            game_mode: game_mode_name(official.game_mode).to_owned(),
            force_game_mode: official.force_game_mode,
            difficulty: difficulty_name(official.difficulty).to_owned(),
            hardcore: official.hardcore,
            white_list: official.white_list,
            spawn_protection: shown(official.spawn_protection, i32::MAX),
            allow_flight: official.allow_flight,
            simulation_distance: shown(official.simulation_distance, MAX_SIMULATION_DISTANCE),
            player_idle_timeout: shown(official.player_idle_timeout, i32::MAX),
            pre_play_timeout_seconds: bamboo.pre_play_timeout.as_secs(),
            max_pre_play_connections: u32::try_from(bamboo.max_pre_play_connections)
                .unwrap_or(u32::MAX),
            keep_alive_seconds: bamboo.keep_alive_interval.as_secs(),
            compression_threshold: official.compression_threshold,
            online_mode: official.online_mode,
            prevent_proxy_connections: official.prevent_proxy_connections,
            enforce_secure_profile: official.enforce_secure_profile,
            forwarding: bamboo.forwarding.into(),
            forwarding_secret: bamboo.forwarding_secret.clone(),
            entity_threads: u32::try_from(bamboo.entity_threads).unwrap_or(u32::MAX),
            max_entity_collisions: u32::try_from(bamboo.max_entity_collisions).unwrap_or(u32::MAX),
            mob_throttle_distance: bamboo.mob_throttle_distance,
            mob_sleep_distance: bamboo.mob_sleep_distance,
            chunk_worker_threads: u32::try_from(bamboo.chunk_worker_threads).unwrap_or(u32::MAX),
            spawn_per_player_cap: bamboo.spawn_per_player_cap,
            level_seed: official.level_seed.clone(),
            // 旧名 `default` / `largebiomes` 和大小写都按 `LevelType` 归一；
            // 认不出的值服务端本来也会回退 `normal`，界面直接显示成回退后的值。
            // Legacy names and casing normalize through `LevelType`; an unknown
            // value already falls back to `normal` on the server, so show that.
            level_type: LevelType::from_level_id(&official.level_type)
                .unwrap_or_default()
                .into(),
            generate_structures: official.generate_structures,
            generator_settings: official.generator_settings.clone(),
            backup_interval_hours: u32::try_from(bamboo.backup_interval_hours).unwrap_or(u32::MAX),
            backup_keep: u32::try_from(bamboo.backup_keep).unwrap_or(u32::MAX),
            log_level: bamboo.log_level.clone(),
        }
    }

    /// 开服期间 `/whitelist on|off`、`/setidletimeout` 和「世界」页的难度、默认模式会改写
    /// `server.properties`，设置页手上还是旧值。这几项以文件为准，不然重启一次就又改回去了。
    ///
    /// While running, `/whitelist on|off`, `/setidletimeout` and the difficulty and default mode of
    /// the "world" page rewrite `server.properties` behind the settings page's back. Take those
    /// from the file, or a restart would undo them.
    pub(crate) fn with_command_writes(&self, files: &ConfigFiles) -> Self {
        let current = Self::from_files(files, "");
        Self {
            white_list: current.white_list,
            player_idle_timeout: current.player_idle_timeout,
            difficulty: current.difficulty,
            game_mode: current.game_mode,
            ..self.clone()
        }
    }

    /// 起服用的配置：以服务器目录里的两份文件为底（界面上没有的官方项和高级项都从那里来，
    /// 和命令行版同一套规则），再盖上界面上的值。
    ///
    /// The configuration to start with: the two files in the server directory
    /// as the base (official keys without UI and the advanced keys come from
    /// there, by the same rules as the CLI), overlaid with the UI values.
    pub fn to_server_config(&self, existing: &ConfigFiles, directory: &Path) -> ServerConfig {
        let mut config = self.as_files(existing).to_server_config(directory);
        // 桌面端有 GUI 控制台，不读进程 stdin。
        // The desktop has a GUI console and does not read process stdin.
        config.console_enabled = false;
        config
    }

    /// 把界面上的值写进两份文件内容；界面上没有的项（未实现的官方键、Bamboo 的高级项）
    /// 照 `existing` 原样保留。
    ///
    /// Write the UI values into both files; everything the UI lacks
    /// (unimplemented official keys, Bamboo's advanced keys) stays as in
    /// `existing`.
    fn as_files(&self, existing: &ConfigFiles) -> ConfigFiles {
        let mut files = existing.clone();
        let official = &mut files.official;
        official.motd = self.motd.clone();
        official.max_players = self.max_players;
        official.view_distance = self.view_distance;
        official.game_mode = parse_game_mode(&self.game_mode);
        official.force_game_mode = self.force_game_mode;
        if let Some(difficulty) = parse_difficulty(&self.difficulty) {
            official.difficulty = difficulty;
        }
        official.hardcore = self.hardcore;
        official.white_list = self.white_list;
        official.spawn_protection =
            unless_untouched(self.spawn_protection, official.spawn_protection, i32::MAX);
        official.allow_flight = self.allow_flight;
        official.simulation_distance = unless_untouched(
            self.simulation_distance,
            official.simulation_distance,
            MAX_SIMULATION_DISTANCE,
        );
        official.player_idle_timeout = unless_untouched(
            self.player_idle_timeout,
            official.player_idle_timeout,
            i32::MAX,
        );
        official.online_mode = self.online_mode;
        official.prevent_proxy_connections = self.prevent_proxy_connections;
        official.enforce_secure_profile = self.enforce_secure_profile;
        official.compression_threshold = self.compression_threshold;
        official.server_ip = if self.host.trim() == "0.0.0.0" {
            String::new()
        } else {
            self.host.trim().to_owned()
        };
        official.server_port = self.port;
        official.level_name = self.level_name.trim().to_owned();
        // 四个世界生成键按官方 `Properties.store` 的写法写回原文（值的转义由那边负责）。
        // `level-type` 归一成注册名；种子和 JSON 前后空白在官方解析时本来就会忽略。
        //
        // Write the four world-generation keys back verbatim, escaped by the
        // official `Properties.store` rules. `level-type` normalizes to its
        // registry id; leading/trailing space is ignored by vanilla's parsers.
        official.level_seed = self.level_seed.trim().to_owned();
        official.level_type = LevelType::from(self.level_type).id().to_owned();
        official.generator_settings = self.generator_settings.trim().to_owned();
        official.generate_structures = self.generate_structures;
        let bamboo = &mut files.bamboo;
        bamboo.public_address = self.public_address.trim().to_owned();
        bamboo.pre_play_timeout = Duration::from_secs(self.pre_play_timeout_seconds);
        bamboo.max_pre_play_connections = self.max_pre_play_connections as usize;
        bamboo.keep_alive_interval = Duration::from_secs(self.keep_alive_seconds);
        bamboo.forwarding = self.forwarding.into();
        bamboo.forwarding_secret = self.forwarding_secret.clone();
        bamboo.entity_threads = self.entity_threads as usize;
        bamboo.max_entity_collisions = self.max_entity_collisions as usize;
        bamboo.mob_throttle_distance = self.mob_throttle_distance;
        bamboo.mob_sleep_distance = self.mob_sleep_distance;
        bamboo.chunk_worker_threads = self.chunk_worker_threads as usize;
        bamboo.spawn_per_player_cap = self.spawn_per_player_cap;
        bamboo.backup_interval_hours = self.backup_interval_hours as usize;
        bamboo.backup_keep = self.backup_keep as usize;
        bamboo.log_level = self.log_level.clone();
        files
    }

    /// 开服以后又改过的盖上去，就是现在在用的设置。
    /// What is in use now: these settings with what has been taken up since the start on top.
    pub fn with_in_use(&self, taken_up: &SettingsInUse) -> Self {
        let mut settings = self.clone();
        for (&key, value) in taken_up.iter() {
            let on = value == "true";
            let number = value.parse().unwrap_or(0);
            match key {
                "motd" => settings.motd.clone_from(value),
                "max-players" => settings.max_players = u32::try_from(number).unwrap_or(0),
                "view-distance" => {
                    settings.view_distance = u8::try_from(number.max(0)).unwrap_or(u8::MAX);
                }
                "simulation-distance" => {
                    settings.simulation_distance = shown(number, MAX_SIMULATION_DISTANCE);
                }
                "gamemode" => settings.game_mode.clone_from(value),
                "force-gamemode" => settings.force_game_mode = on,
                "difficulty" => settings.difficulty.clone_from(value),
                "white-list" => settings.white_list = on,
                "spawn-protection" => settings.spawn_protection = shown(number, i32::MAX),
                "allow-flight" => settings.allow_flight = on,
                "player-idle-timeout" => settings.player_idle_timeout = shown(number, i32::MAX),
                // 界面上没有的。 / Not in the UI.
                _ => {}
            }
        }
        settings
    }

    /// `next` 里和现在不一样、开着服就能用上的那几项，要一起交给世界。
    /// Those of `next` that differ from now and that a running server can take up.
    pub fn live_changes(&self, next: &Self) -> Vec<Live> {
        let all = |settings: &Self| -> [Live; 11] {
            [
                (
                    "maxPlayers",
                    "max_players",
                    "max-players",
                    clamped(settings.max_players).into(),
                ),
                ("motd", "motd", "motd", settings.motd.as_str().into()),
                (
                    "viewDistance",
                    "view_distance",
                    "view-distance",
                    i32::from(settings.view_distance).into(),
                ),
                (
                    "simulationDistance",
                    "simulation_distance",
                    "simulation-distance",
                    settings.simulation_distance.into(),
                ),
                (
                    "gameMode",
                    "game_mode",
                    "gamemode",
                    settings.game_mode.as_str().into(),
                ),
                (
                    "forceGameMode",
                    "force_game_mode",
                    "force-gamemode",
                    settings.force_game_mode.into(),
                ),
                (
                    "difficulty",
                    "difficulty",
                    "difficulty",
                    settings.difficulty.as_str().into(),
                ),
                (
                    "whiteList",
                    "use_allowlist",
                    "white-list",
                    settings.white_list.into(),
                ),
                (
                    "spawnProtection",
                    "spawn_protection_radius",
                    "spawn-protection",
                    settings.spawn_protection.into(),
                ),
                (
                    "allowFlight",
                    "allow_flight",
                    "allow-flight",
                    settings.allow_flight.into(),
                ),
                (
                    "playerIdleTimeout",
                    "player_idle_timeout",
                    "player-idle-timeout",
                    settings.player_idle_timeout.into(),
                ),
            ]
            .map(|(field, name, key, value)| Live {
                field,
                name,
                key,
                value,
            })
        };
        let now = all(self);
        let changed = all(next).into_iter().zip(now);
        changed
            .filter(|(next, now)| next != now)
            .map(|(next, _)| next)
            .collect()
    }

    /// 存成 `saved` 以后，哪些要重启才用得上。只对新世界起作用的几项，世界不换就重启多少次也
    /// 用不上，不算。
    ///
    /// Which of `saved` only come into use after a restart. The items for new worlds do not count
    /// unless the world changes too: no restart would bring them into use.
    pub fn waiting_for(&self, saved: &Self) -> Vec<String> {
        const NEW_WORLD: [&str; 5] = [
            "hardcore",
            "levelSeed",
            "levelType",
            "generateStructures",
            "generatorSettings",
        ];
        let mut waiting = self.differing(saved);
        let new_world = self.level_name != saved.level_name;
        waiting.retain(|name| {
            name != "publicAddress" && (new_world || !NEW_WORLD.contains(&name.as_str()))
        });
        waiting
    }

    /// 存盘前后变了哪些，给大事记：名字、原来的、现在的。密钥只说改了。
    /// What a save changed, for the timeline: name, before and after. A secret only says that it
    /// changed.
    pub fn changes(&self, next: &Self) -> Vec<(String, String, String)> {
        let text = |value: &serde_json::Value| match value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let (before, after) = (self.fields(), next.fields());
        let names = self.differing(next).into_iter();
        names
            .map(|name| {
                if name == "forwardingSecret" {
                    return (name, String::new(), String::new());
                }
                let (from, to) = (text(&before[&name]), text(&after[&name]));
                (name, from, to)
            })
            .collect()
    }

    fn fields(&self) -> serde_json::Map<String, serde_json::Value> {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(fields)) => fields,
            _ => serde_json::Map::new(),
        }
    }

    /// 两份设置里不一样的项，用界面上的名字。 / The items that differ, by their names in the UI.
    pub fn differing(&self, other: &Self) -> Vec<String> {
        let other = other.fields();
        self.fields()
            .into_iter()
            .filter(|(name, value)| other.get(name) != Some(value))
            .map(|(name, _)| name)
            .collect()
    }

    /// 检查设置是不是能直接交给服务端。
    ///
    /// 边界和 `ServerConfig::normalized`、`bamboo.toml` 的读法一致：那边会把越界的值悄悄
    /// 改掉，与其让用户以为自己填的值生效了，不如在保存和启动时就说清楚。
    ///
    /// Check that the settings can go to the server as they are. The bounds match
    /// `ServerConfig::normalized` and how `bamboo.toml` is read: those quietly fix a value out of
    /// range, and saying so when saving and starting is better than letting the user believe it
    /// is in use.
    pub fn validate(&self) -> Answer<()> {
        if self.host.trim().is_empty() {
            return Err(text!(
                "监听地址不能为空",
                "The listening address cannot be empty"
            ));
        }
        if self.port == 0 {
            return Err(text!(
                "端口必须在 1 到 65535 之间",
                "The port must be between 1 and 65535"
            ));
        }
        if self.public_address.chars().count() > MAX_ADDRESS
            || self.public_address.trim().contains(char::is_whitespace)
            || self.public_address.contains(char::is_control)
        {
            return Err(text!(
                "给朋友的地址是一个域名或 IP，可以带端口，中间没有空格，最长 {MAX_ADDRESS} 个字",
                "The address for friends is a domain or IP with an optional port, without spaces \
                 and at most {MAX_ADDRESS} characters"
            ));
        }
        if self.level_name.trim().is_empty() {
            return Err(text!("世界名字不能为空", "The world name cannot be empty"));
        }
        if self.level_name.contains('/') || self.level_name.contains('\\') {
            return Err(text!(
                "世界名字不能带路径分隔符",
                "The world name cannot contain a slash or backslash"
            ));
        }
        if self.max_players == 0 {
            return Err(text!(
                "最大玩家数至少是 1",
                "The player limit must be at least 1"
            ));
        }
        if !(MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&self.view_distance) {
            return Err(text!(
                "视距必须在 {MIN_VIEW_DISTANCE} 到 {MAX_VIEW_DISTANCE} 之间",
                "The view distance must be between {MIN_VIEW_DISTANCE} and {MAX_VIEW_DISTANCE}"
            ));
        }
        if game_mode_name(parse_game_mode(&self.game_mode)) != self.game_mode {
            return Err(text!(
                "游戏模式只能是 survival / creative / adventure / spectator",
                "The game mode must be survival, creative, adventure or spectator"
            ));
        }
        if parse_difficulty(&self.difficulty).map(difficulty_name) != Some(self.difficulty.as_str())
        {
            return Err(text!(
                "难度只能是 peaceful / easy / normal / hard",
                "The difficulty must be peaceful, easy, normal or hard"
            ));
        }
        if self.spawn_protection < 0 {
            return Err(text!(
                "出生点保护不能是负数，0 表示不保护",
                "Spawn protection cannot be negative; 0 turns it off"
            ));
        }
        if !(0..=MAX_SIMULATION_DISTANCE).contains(&self.simulation_distance) {
            return Err(text!(
                "模拟距离必须在 0 到 {MAX_SIMULATION_DISTANCE} 之间",
                "The simulation distance must be between 0 and {MAX_SIMULATION_DISTANCE}"
            ));
        }
        if self.player_idle_timeout < 0 {
            return Err(text!(
                "挂机踢出不能是负数，0 表示不踢",
                "The idle timeout cannot be negative; 0 turns it off"
            ));
        }
        if !(1..=MAX_PRE_PLAY_TIMEOUT_SECONDS).contains(&self.pre_play_timeout_seconds) {
            return Err(text!(
                "进服时限必须在 1 到 {MAX_PRE_PLAY_TIMEOUT_SECONDS} 秒之间",
                "The joining time limit must be between 1 and {MAX_PRE_PLAY_TIMEOUT_SECONDS} seconds"
            ));
        }
        if self.max_pre_play_connections == 0 {
            return Err(text!(
                "进服连接数上限至少是 1，否则没有人能连进来",
                "The limit on joining connections must be at least 1, or nobody can join"
            ));
        }
        // 心跳必须留出余量：到了客户端的读取时限它就自己断开了。
        let max_keep_alive = CLIENT_READ_TIMEOUT.as_secs() - 1;
        if !(1..=max_keep_alive).contains(&self.keep_alive_seconds) {
            return Err(text!(
                "心跳间隔必须在 1 到 {max_keep_alive} 秒之间",
                "The keep-alive interval must be between 1 and {max_keep_alive} seconds"
            ));
        }
        if self.compression_threshold < -1 {
            return Err(text!(
                "压缩阈值最小是 -1，-1 表示关闭压缩",
                "The compression threshold is at least -1, which turns compression off"
            ));
        }
        // 官方只对 flat 预设解析 `generator-settings`，坏 JSON 会安静地退回默认预设；
        // 界面这边说清楚，免得用户以为自己填的 preset 生效了。
        // Vanilla parses `generator-settings` only for the flat preset and falls
        // back silently on bad JSON; the UI says so instead of dropping the input.
        if self.level_type == WorldType::Flat && !self.generator_settings.trim().is_empty() {
            FlatSettings::parse(&self.generator_settings).map_err(|error| {
                text!(
                    "超平坦设置不是合法的 JSON：{error}",
                    "The superflat settings are not valid JSON: {error}"
                )
            })?;
        }
        if self.forwarding == Forwarding::Modern && self.forwarding_secret.is_empty() {
            return Err(text!(
                "现代转发必须填写转发密钥",
                "Modern forwarding needs its secret"
            ));
        }
        if self.entity_threads as usize > MAX_ENTITY_THREADS {
            return Err(text!(
                "实体并行线程数不能超过 {MAX_ENTITY_THREADS}",
                "At most {MAX_ENTITY_THREADS} entity threads are possible"
            ));
        }
        if self.max_entity_collisions as usize > MAX_ENTITY_COLLISIONS {
            return Err(text!(
                "推挤上限不能超过 {MAX_ENTITY_COLLISIONS}",
                "The push limit cannot exceed {MAX_ENTITY_COLLISIONS}"
            ));
        }
        if !(0..=MAX_MOB_DISTANCE as i32).contains(&self.mob_throttle_distance) {
            return Err(text!(
                "降频距离必须在 0 到 {MAX_MOB_DISTANCE} 格之间",
                "The slowdown distance must be between 0 and {MAX_MOB_DISTANCE} blocks"
            ));
        }
        if !(0..=MAX_MOB_DISTANCE as i32).contains(&self.mob_sleep_distance) {
            return Err(text!(
                "休眠距离必须在 0 到 {MAX_MOB_DISTANCE} 格之间",
                "The sleep distance must be between 0 and {MAX_MOB_DISTANCE} blocks"
            ));
        }
        if self.chunk_worker_threads as usize > MAX_CHUNK_WORKER_THREADS {
            return Err(text!(
                "区块生成线程数不能超过 {MAX_CHUNK_WORKER_THREADS}",
                "At most {MAX_CHUNK_WORKER_THREADS} chunk threads are possible"
            ));
        }
        if self.backup_interval_hours as usize > MAX_BACKUP_INTERVAL_HOURS {
            return Err(text!(
                "自动备份间隔不能超过 {MAX_BACKUP_INTERVAL_HOURS} 小时",
                "Automatic backups cannot be more than {MAX_BACKUP_INTERVAL_HOURS} hours apart"
            ));
        }
        if !(1..=MAX_BACKUP_KEEP).contains(&(self.backup_keep as usize)) {
            return Err(text!(
                "自动备份保留份数必须在 1 到 {MAX_BACKUP_KEEP} 之间",
                "Between 1 and {MAX_BACKUP_KEEP} automatic backups can be kept"
            ));
        }
        // 服务端那边会把正版验证悄悄关掉，与其让用户以为两个都开着，不如在这里说清楚。
        if self.online_mode && self.forwarding != Forwarding::Off {
            return Err(text!(
                "正版验证和代理转发不能同时打开：代理已经替服务端验过身份了",
                "Online mode and proxy forwarding cannot both be on: the proxy already checks who players are"
            ));
        }
        if !matches!(
            self.log_level.as_str(),
            "error" | "warn" | "info" | "debug" | "trace"
        ) {
            return Err(text!(
                "日志级别只能是 error / warn / info / debug / trace",
                "The log level must be error, warn, info, debug or trace"
            ));
        }
        Ok(())
    }
}

/// 读取设置。两个新文件都不存在且老 `server-settings.json` 存在时导入一次，
/// 之后只读新文件。导入后老文件保留，但不再读它。
pub fn load(app: &AppHandle) -> Answer<ServerSettings> {
    let directory = server_directory(app)?;
    let new_properties = directory.join(PROPERTIES_FILE);
    let new_bamboo = directory.join(BAMBOO_FILE);
    if !new_properties.exists()
        && !new_bamboo.exists()
        && let Some(old_path) = old_settings_path(app)?
        && old_path.is_file()
    {
        import_old_settings(&directory, &old_path)?;
    }
    let files = load_or_create(&directory, true).map_err(unreadable)?;
    log_startup(&directory, &files);
    Ok(ServerSettings::from_files(
        &files,
        &directory.display().to_string(),
    ))
}

/// 只读地看一眼两份文件现在的内容：不补键、不写回，也不重打一遍启动日志。命令改过
/// `server.properties` 之后，设置页靠它跟上。
///
/// Read both files as they are now, without writing back or repeating the startup log. The
/// settings page uses it to follow commands that changed `server.properties`.
pub fn current(app: &AppHandle) -> Answer<ServerSettings> {
    let directory = server_directory(app)?;
    let files = read(&directory).map_err(unreadable)?;
    Ok(ServerSettings::from_files(
        &files,
        &directory.display().to_string(),
    ))
}

/// 内容写坏、读不了的配置文件。 / Settings files whose content cannot be read.
pub fn damaged(app: &AppHandle) -> Answer<Vec<&'static str>> {
    mc_bamboo_server::config_files::damaged(&server_directory(app)?).map_err(unreadable)
}

/// `server.properties` 里手写的注释。开头那句和日期是程序写的，不算。
/// The handwritten comments of `server.properties`, without the title and date programs put on top.
pub fn notes(directory: &Path) -> Answer<Vec<String>> {
    let bytes = match fs::read(directory.join(PROPERTIES_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable(error)),
    };
    let text = String::from_utf8_lossy(&bytes);
    let written = |line: &str| {
        // `#Thu Dec 24 10:46:00 CST 2026`
        let words: Vec<_> = line.trim_start_matches('#').split_whitespace().collect();
        line == "#Minecraft server properties"
            || (words.len() == 6 && words[3].len() == 8 && words[3].matches(':').count() == 2)
    };
    let comments = text.lines().map(str::trim);
    Ok(comments
        .filter(|line| line.starts_with(['#', '!']) && !written(line))
        .map(str::to_owned)
        .collect())
}

fn unreadable(error: std::io::Error) -> Text {
    text!("读取配置失败：{error}", "Cannot read the settings: {error}")
}

fn unwritable(error: std::io::Error) -> Text {
    text!("保存设置失败：{error}", "Cannot save the settings: {error}")
}

/// 把老 JSON 映射到两份新文件，缺的字段取老版本默认值。
fn import_old_settings(directory: &Path, old_path: &Path) -> Answer<()> {
    let text = fs::read_to_string(old_path).map_err(unreadable)?;
    let old: OldSettings = match serde_json::from_str(&text) {
        Ok(settings) => settings,
        Err(error) => {
            warn!(%error, file = %old_path.display(), "cannot parse the old settings file, using defaults");
            OldSettings::default()
        }
    };
    let mut settings = ServerSettings {
        host: old.host,
        port: old.port,
        motd: old.motd,
        max_players: old.max_players,
        view_distance: old.view_distance,
        pre_play_timeout_seconds: old.pre_play_timeout_seconds,
        max_pre_play_connections: old.max_pre_play_connections,
        keep_alive_seconds: old.keep_alive_seconds,
        compression_threshold: old.compression_threshold,
        online_mode: old.online_mode,
        prevent_proxy_connections: old.prevent_proxy_connections,
        enforce_secure_profile: old.enforce_secure_profile,
        forwarding: old.forwarding,
        forwarding_secret: old.forwarding_secret,
        ..Default::default()
    };
    // 旧文件里非法的组合照服务端的行为修正，导入不能比启动更严格。
    if settings.online_mode && settings.forwarding != Forwarding::Off {
        settings.online_mode = false;
    }
    let existing = read(directory).unwrap_or_default();
    let files = settings.as_files(&existing);
    write(directory, &files).map_err(unwritable)?;
    info!(file = %old_path.display(), directory = %directory.display(), "imported the old server-settings.json once; it will not be read again");
    Ok(())
}

pub struct SaveResult {
    pub saved: bool,
    pub before: ServerSettings,
    pub settings: ServerSettings,
}

pub fn save(
    app: &AppHandle,
    settings: &ServerSettings,
    expected: &ServerSettings,
) -> Answer<SaveResult> {
    save_checked(&server_directory(app)?, settings, expected)
}

fn save_checked(
    directory: &Path,
    settings: &ServerSettings,
    expected: &ServerSettings,
) -> Answer<SaveResult> {
    settings.validate()?;
    // 读、比较、写回一口气做完：别的标签页、命令和管理协议也会写这两份文件。
    // Read, compare and write in one go: other tabs, commands and the management protocol write
    // these files too.
    let _alone = exclusive();
    let existing = read(directory).map_err(unreadable)?;
    let label = directory.display().to_string();
    let current = ServerSettings::from_files(&existing, &label);
    if &current != expected {
        return Ok(SaveResult {
            saved: false,
            before: current.clone(),
            settings: current,
        });
    }
    let next = settings.as_files(&existing);
    write(directory, &next).map_err(unwritable)?;
    Ok(SaveResult {
        saved: true,
        before: current,
        settings: ServerSettings::from_files(&next, &label),
    })
}

/// 出厂设置。界面用它显示每一项的默认值，也用来恢复默认。
pub fn defaults(app: &AppHandle) -> Answer<ServerSettings> {
    let directory = server_directory(app)?;
    Ok(ServerSettings::from_files(
        &ConfigFiles::default(),
        &directory.display().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "bamboo-desktop-settings-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            Self(temp_dir())
        }
    }

    #[test]
    fn stale_save_is_rejected_before_either_file_changes() {
        let dir = Temp::new();
        let original = load_or_create(&dir.0, true).unwrap();
        let first = ServerSettings::from_files(&original, &dir.0.display().to_string());
        let mut a = first.clone();
        a.max_players = 48;
        a.mob_throttle_distance = 22;
        let saved = save_checked(&dir.0, &a, &first).unwrap();
        assert!(saved.saved);
        let snapshot =
            || [PROPERTIES_FILE, BAMBOO_FILE].map(|file| fs::read(dir.0.join(file)).unwrap());
        let bytes = snapshot();
        let mut b = first.clone();
        b.max_players = 200;
        let rejected = save_checked(&dir.0, &b, &first).unwrap();
        assert!(!rejected.saved);
        assert_eq!(rejected.settings, saved.settings);
        assert_eq!(snapshot(), bytes);
        let mut merged = rejected.settings.clone();
        merged.max_players = b.max_players;
        let retried = save_checked(&dir.0, &merged, &rejected.settings).unwrap();
        assert!(retried.saved);
        assert_eq!(retried.settings.mob_throttle_distance, 22);
        assert_eq!(retried.settings.max_players, 200);
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 绕过 Tauri 的 AppHandle，直接测导入和文件往返。
    fn import_into(directory: &Path, old_text: &str) {
        let old = directory.parent().unwrap().join(OLD_SETTINGS_FILE);
        fs::write(&old, old_text).unwrap();
        import_old_settings(directory, &old).unwrap();
    }

    /// 界面的缺省值就是 `bamboo.toml` 的缺省值：性能优先。
    ///
    /// The UI defaults are `bamboo.toml`'s: performance first.
    #[test]
    fn defaults_come_from_the_config_files() {
        let defaults = ServerSettings::default();
        assert_eq!(defaults.motd, "A Minecraft Server");
        assert_eq!(defaults.view_distance, 10);
        assert_eq!(defaults.game_mode, "survival");
        assert!(!defaults.force_game_mode);
        assert_eq!(defaults.difficulty, "easy");
        assert!(!defaults.hardcore);
        assert!(!defaults.white_list);
        assert_eq!(defaults.spawn_protection, 16);
        assert!(!defaults.allow_flight);
        assert_eq!(defaults.simulation_distance, 10);
        assert_eq!(defaults.player_idle_timeout, 0);
        assert!(defaults.online_mode);
        assert_eq!(defaults.entity_threads, 0, "0 = 自动");
        assert_eq!(defaults.max_entity_collisions, 8);
        assert_eq!(defaults.mob_throttle_distance, 32);
        assert_eq!(defaults.mob_sleep_distance, 64);
        assert_eq!(defaults.chunk_worker_threads, 0, "0 = 自动");
        assert!(defaults.spawn_per_player_cap);
        assert_eq!(defaults.port, 25565);
        assert_eq!(defaults.level_name, "world");
        assert_eq!(defaults.level_seed, "");
        assert_eq!(defaults.level_type, WorldType::Normal);
        assert!(defaults.generate_structures);
        assert_eq!(defaults.generator_settings, "{}");
        assert_eq!(defaults.log_level, "info");
        assert_eq!(ServerSettings::default().validate(), Ok(()));
    }

    /// 日志级别写进 bamboo.toml、读回来；缺字段的旧草稿取 info，非法级别被挡住。
    ///
    /// The log level round-trips through bamboo.toml; a draft missing it gets
    /// info and an invalid level is rejected.
    #[test]
    fn log_settings_round_trip_and_old_drafts_default_to_info() {
        let temp = Temp::new();
        let directory = temp.0.join("server");
        fs::create_dir_all(&directory).unwrap();
        let mut settings =
            ServerSettings::from_files(&ConfigFiles::default(), &directory.display().to_string());
        settings.log_level = "trace".to_owned();
        assert_eq!(settings.validate(), Ok(()));
        write(&directory, &settings.as_files(&ConfigFiles::default())).unwrap();
        let loaded = ServerSettings::from_files(
            &read(&directory).unwrap(),
            &directory.display().to_string(),
        );
        assert_eq!(loaded.log_level, "trace");
        let bamboo = fs::read_to_string(directory.join(BAMBOO_FILE)).unwrap();
        assert!(bamboo.contains("log_level = \"trace\"\n"), "{bamboo}");
        // 没有 logLevel 字段的旧 JSON 取 info。
        // An old JSON without logLevel defaults to info.
        let parsed: ServerSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.log_level, "info");
        // 非法级别在界面就被挡住。
        // An invalid level is rejected by the UI.
        let bad = ServerSettings {
            log_level: "verbose".to_owned(),
            ..ServerSettings::default()
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn a_running_server_takes_up_what_it_can_and_the_rest_waits() {
        let started = ServerSettings::default();
        // 有人在游戏里开了白名单，文件也跟着改了：不用重启。
        // Someone turned the whitelist on in game and the file followed: no restart needed.
        let taken_up: SettingsInUse = std::sync::Arc::new(
            [
                ("white-list", "true".to_owned()),
                ("max-players", "33".to_owned()),
            ]
            .into(),
        );
        let used = started.with_in_use(&taken_up);
        assert!(used.white_list && used.max_players == 33);
        let mut saved = used.clone();
        assert!(used.waiting_for(&saved).is_empty());
        assert!(used.live_changes(&saved).is_empty());

        saved.motd = "新的".to_owned();
        saved.port += 1;
        saved.public_address = "mc.example.com".to_owned();
        saved.level_seed = "7".to_owned();
        let live = used.live_changes(&saved);
        assert_eq!(live.len(), 1);
        assert_eq!((live[0].name, live[0].key), ("motd", "motd"));
        assert_eq!(live[0].value, SettingValue::from("新的"));
        // 种子只对新世界有用，换了世界名字才算。 / A seed only matters for a new world.
        assert_eq!(used.waiting_for(&saved), ["port", "motd"]);
        saved.level_name = "another".to_owned();
        assert!(used.waiting_for(&saved).contains(&"levelSeed".to_owned()));
    }

    /// 每一项马上生效的设置，世界认的名字和值、文件里的键都对得上：用上以后就不再有差别。
    /// Every live setting has the right name, value and key: once taken up nothing differs.
    #[test]
    fn every_live_setting_reads_back_as_what_was_saved() {
        let started = ServerSettings::default();
        let saved = ServerSettings {
            max_players: 7,
            motd: "a \u{a7} b".to_owned(),
            view_distance: 5,
            simulation_distance: 4,
            game_mode: "creative".to_owned(),
            force_game_mode: !started.force_game_mode,
            difficulty: "hard".to_owned(),
            white_list: !started.white_list,
            spawn_protection: 3,
            allow_flight: !started.allow_flight,
            player_idle_timeout: 9,
            ..started.clone()
        };
        let live = started.live_changes(&saved);
        assert_eq!(live.len(), 11);
        let mut fields: Vec<_> = live.iter().map(|live| live.field.to_owned()).collect();
        let mut differing = started.differing(&saved);
        fields.sort();
        differing.sort();
        assert_eq!(fields, differing);
        let taken_up = live.iter().map(|live| (live.key, live.value.property()));
        let taken_up = SettingsInUse::new(taken_up.collect());
        assert_eq!(started.with_in_use(&taken_up), saved);
    }

    #[test]
    fn the_timeline_hears_what_changed_but_never_the_secret() {
        let before = ServerSettings::default();
        let after = ServerSettings {
            forwarding_secret: "hunter2".to_owned(),
            max_players: before.max_players + 1,
            ..before.clone()
        };
        let mut changes = before.changes(&after);
        changes.sort();
        let players = before.max_players;
        let text = |text: &str| text.to_owned();
        assert_eq!(
            changes,
            [
                (text("forwardingSecret"), String::new(), String::new()),
                (
                    text("maxPlayers"),
                    players.to_string(),
                    (players + 1).to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_public_address_is_one_word() {
        let check = |address: &str| {
            let public_address = address.to_owned();
            ServerSettings {
                public_address,
                ..ServerSettings::default()
            }
            .validate()
        };
        for good in [
            "",
            "  ",
            "mc.example.com:25566",
            "[2001:db8::1]:25565",
            " 我的.服务器 ",
        ] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in ["two words", "a\nb", "a\u{7}", &"a".repeat(MAX_ADDRESS + 1)] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_option_reaches_the_server_config() {
        let settings = ServerSettings {
            server_directory: "/tmp/server".to_owned(),
            host: "0.0.0.0".to_owned(),
            port: 25566,
            public_address: "mc.example.com".to_owned(),
            level_name: "survival".to_owned(),
            motd: "hello".to_owned(),
            max_players: 7,
            view_distance: 12,
            game_mode: "creative".to_owned(),
            force_game_mode: true,
            difficulty: "hard".to_owned(),
            hardcore: true,
            white_list: true,
            spawn_protection: 5,
            allow_flight: true,
            simulation_distance: 6,
            player_idle_timeout: 15,
            pre_play_timeout_seconds: 45,
            max_pre_play_connections: 64,
            keep_alive_seconds: 20,
            compression_threshold: -1,
            // 转发开着时正版验证不能开，所以这一项在下一个测试里单独试。
            online_mode: false,
            prevent_proxy_connections: true,
            enforce_secure_profile: false,
            forwarding: Forwarding::Modern,
            forwarding_secret: "secret".to_owned(),
            entity_threads: 4,
            max_entity_collisions: 0,
            mob_throttle_distance: 40,
            mob_sleep_distance: 80,
            chunk_worker_threads: 3,
            spawn_per_player_cap: false,
            level_seed: "123456789".to_owned(),
            level_type: WorldType::Amplified,
            generate_structures: false,
            generator_settings: r#"{"layers":[{"block":"minecraft:stone","height":3}]}"#.to_owned(),
            backup_interval_hours: 6,
            backup_keep: 9,
            log_level: "debug".to_owned(),
        };
        let directory = Path::new("/tmp/server");
        let config = settings.to_server_config(&ConfigFiles::default(), directory);
        assert_eq!(config.motd, "hello");
        assert_eq!(config.max_players, 7);
        assert_eq!(config.view_distance, 12);
        let play = &config.properties;
        assert_eq!(play.game_mode.map(game_mode_name), Some("creative"));
        assert!(play.force_game_mode);
        assert_eq!(play.difficulty.map(difficulty_name), Some("hard"));
        assert!(play.hardcore);
        assert!(config.white_list);
        assert_eq!(play.spawn_protection, 5);
        assert!(play.allow_flight);
        assert_eq!(play.simulation_distance, 6);
        assert_eq!(play.player_idle_timeout, 15);
        assert_eq!(config.pre_play_timeout, Duration::from_secs(45));
        assert_eq!(config.max_pre_play_connections, 64);
        assert_eq!(config.keep_alive_interval, Duration::from_secs(20));
        assert_eq!(config.compression_threshold, -1);
        assert!(!config.online_mode);
        assert!(config.prevent_proxy_connections);
        assert!(!config.enforce_secure_profile);
        assert_eq!(config.forwarding, ForwardingMode::Modern);
        assert_eq!(config.forwarding_secret, "secret");
        assert_eq!(config.entity_threads, 4);
        assert_eq!(config.max_entity_collisions, 0);
        assert_eq!(config.mob_throttle_distance, 40);
        assert_eq!(config.mob_sleep_distance, 80);
        assert_eq!(config.chunk_worker_threads, 3);
        assert_eq!(config.backup_interval, Duration::from_secs(6 * 3600));
        assert_eq!(config.backup_keep, 9);
        assert!(!config.spawn_per_player_cap);
        // 界面上没有的高级项取 bamboo.toml 的缺省（性能值）。
        // Advanced keys absent from the UI take bamboo.toml's defaults.
        assert!(config.mob_pathfinding_phase);
        assert!(config.villager_lobotomize);
        assert_eq!(config.villager_sleep_brain_interval, 5);
        assert!(!config.console_enabled);
        assert_eq!(config.list_directory, PathBuf::from("/tmp/server"));
        assert_eq!(
            config.world_dir,
            Some(PathBuf::from("/tmp/server/survival"))
        );
        assert_eq!(config.world_gen.seed, 123_456_789);
        assert_eq!(config.world_gen.level_type, LevelType::Amplified);
        assert!(!config.world_gen.generate_structures);
        assert_eq!(config.world_gen.flat.layers.len(), 1);
        assert_eq!(config.world_gen.flat.layers[0].1, 3);
    }

    /// `entity_threads` 在界面上按文件的写法：0 = 自动，1 = 串行驱动。
    ///
    /// `entity_threads` in the UI uses the file's spelling: 0 automatic, 1 the
    /// serial driver.
    #[test]
    fn entity_threads_zero_is_automatic_and_one_is_serial() {
        let directory = Path::new("/tmp/server");
        let automatic =
            ServerSettings::default().to_server_config(&ConfigFiles::default(), directory);
        assert_eq!(
            automatic.entity_threads,
            mc_bamboo_game::recommended_entity_threads()
        );
        let serial = ServerSettings {
            entity_threads: 1,
            ..ServerSettings::default()
        };
        assert_eq!(
            serial
                .to_server_config(&ConfigFiles::default(), directory)
                .entity_threads,
            0
        );
    }

    #[test]
    fn online_mode_reaches_the_server_config() {
        let settings = ServerSettings {
            online_mode: true,
            ..ServerSettings::default()
        };
        assert!(settings.validate().is_ok());
        assert!(
            settings
                .to_server_config(&ConfigFiles::default(), Path::new("/tmp/server"))
                .online_mode
        );
    }

    #[test]
    fn forwarding_modes_map_one_to_one() {
        assert_eq!(ForwardingMode::from(Forwarding::Off), ForwardingMode::Off);
        assert_eq!(
            ForwardingMode::from(Forwarding::Legacy),
            ForwardingMode::Legacy
        );
        assert_eq!(
            ForwardingMode::from(Forwarding::Modern),
            ForwardingMode::Modern
        );
        assert_eq!(Forwarding::from(ForwardingMode::Modern), Forwarding::Modern);
    }

    #[test]
    fn forwarding_is_stored_as_a_lower_case_word() {
        let settings = ServerSettings {
            forwarding: Forwarding::Modern,
            ..ServerSettings::default()
        };
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains(r#""forwarding":"modern""#), "{text}");
        let parsed: ServerSettings = serde_json::from_str(r#"{"forwarding":"legacy"}"#).unwrap();
        assert_eq!(parsed.forwarding, Forwarding::Legacy);
    }

    #[test]
    fn an_empty_settings_draft_reads_as_the_defaults() {
        let parsed: ServerSettings = serde_json::from_str("{}").unwrap();
        let defaults = ServerSettings::default();
        assert_eq!(parsed.host, defaults.host);
        assert_eq!(parsed.port, defaults.port);
        assert_eq!(parsed.compression_threshold, defaults.compression_threshold);
        assert_eq!(parsed.forwarding, defaults.forwarding);
    }

    /// 老界面草稿里还带着已经拿掉的字段（寻路阶段、村民降频等）：读进来直接忽略。
    ///
    /// An old UI draft still carrying removed fields (pathfinding phase,
    /// villager throttling and so on) is read with those fields ignored.
    #[test]
    fn removed_fields_in_an_old_draft_are_ignored() {
        let parsed: ServerSettings = serde_json::from_str(
            r#"{"entityThreads":3,"mobPathfindingPhase":false,"villagerLobotomize":false,"islandThreads":0,"logFilter":"x"}"#,
        )
        .unwrap();
        assert_eq!(parsed.entity_threads, 3);
    }

    #[test]
    fn saving_writes_both_files_and_reading_back_is_identical() {
        let temp = Temp::new();
        let directory = temp.0.join("server");
        fs::create_dir_all(&directory).unwrap();
        let mut settings =
            ServerSettings::from_files(&ConfigFiles::default(), &directory.display().to_string());
        settings.motd = "my server".to_owned();
        settings.port = 25600;
        settings.level_name = "creative".to_owned();
        settings.entity_threads = 2;
        settings.max_entity_collisions = 16;
        settings.mob_throttle_distance = 48;
        settings.mob_sleep_distance = 96;
        settings.chunk_worker_threads = 3;
        settings.spawn_per_player_cap = false;
        settings.keep_alive_seconds = 20;
        settings.level_seed = "my seed".to_owned();
        settings.level_type = WorldType::Flat;
        settings.generate_structures = false;
        settings.generator_settings =
            r#"{"layers":[{"block":"minecraft:stone","height":3}],"biome":"minecraft:desert"}"#
                .to_owned();
        let files = settings.as_files(&ConfigFiles::default());
        write(&directory, &files).unwrap();
        let loaded = ServerSettings::from_files(
            &read(&directory).unwrap(),
            &directory.display().to_string(),
        );
        assert_eq!(loaded.motd, "my server");
        assert_eq!(loaded.port, 25600);
        assert_eq!(loaded.level_name, "creative");
        assert_eq!(loaded.entity_threads, 2);
        assert_eq!(loaded.max_entity_collisions, 16);
        assert_eq!(loaded.mob_throttle_distance, 48);
        assert_eq!(loaded.mob_sleep_distance, 96);
        assert_eq!(loaded.chunk_worker_threads, 3);
        assert!(!loaded.spawn_per_player_cap);
        assert_eq!(loaded.keep_alive_seconds, 20);
        assert_eq!(loaded.level_seed, "my seed");
        assert_eq!(loaded.level_type, WorldType::Flat);
        assert!(!loaded.generate_structures);
        assert_eq!(loaded.generator_settings, settings.generator_settings);
        let properties = fs::read_to_string(directory.join(PROPERTIES_FILE)).unwrap();
        assert!(properties.contains("server-port=25600\n"));
        assert!(properties.contains("motd=my server\n"));
        assert!(properties.contains("white-list=false\n"));
        assert!(properties.contains("level-seed=my seed\n"));
        assert!(properties.contains("level-type=minecraft\\:flat\n"));
        assert!(properties.contains("generate-structures=false\n"));
        // `:` 按官方 `Properties.store` 转义成 `\:`，读回来再还原。
        // `:` is escaped to `\:` like `Properties.store`; reading restores it.
        assert!(
            properties.contains(
                r#"generator-settings={"layers"\:[{"block"\:"minecraft\:stone","height"\:3}],"biome"\:"minecraft\:desert"}"#
            ),
            "{properties}"
        );
        let bamboo = fs::read_to_string(directory.join(BAMBOO_FILE)).unwrap();
        assert!(bamboo.contains("entity_threads = 2\n"));
        assert!(bamboo.contains("max_entity_collisions = 16\n"));
        assert!(bamboo.contains("mob_throttle_distance = 48\n"));
        assert!(bamboo.contains("mob_sleep_distance = 96\n"));
        assert!(bamboo.contains("chunk_worker_threads = 3\n"));
        assert!(bamboo.contains("spawn_per_player_cap = false\n"));
        // 界面上没有的高级项不会因为保存设置被写进文件。
        // Saving the settings does not write the advanced keys into the file.
        assert!(!bamboo.contains("mob_pathfinding_phase"), "{bamboo}");
        assert!(!bamboo.contains("island_threads"), "{bamboo}");
    }

    /// 界面上没有的项（高级项、官方的广播开关）保存设置后还是文件里原来的值。
    ///
    /// Keys without UI (the advanced keys, the official broadcast flag) keep
    /// the file's values when the settings are saved.
    #[test]
    fn saving_keeps_the_keys_without_ui_from_the_file() {
        let settings = ServerSettings::default();
        let fresh = settings.as_files(&ConfigFiles::default());
        assert_eq!(
            fresh.bamboo.director_mode,
            mc_bamboo_server::DirectorMode::Thread
        );
        let temp = Temp::new();
        let directory = temp.0.join("server");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(BAMBOO_FILE),
            "director_mode = \"tick\"\nmob_pathfinding_phase = false\nisland_threads = 0\nlog_filter = \"mc_bamboo_game=debug\"\n",
        )
        .unwrap();
        fs::write(
            directory.join(PROPERTIES_FILE),
            "broadcast-console-to-ops=false\n",
        )
        .unwrap();
        let existing = read(&directory).unwrap();
        let saved = settings.as_files(&existing);
        assert_eq!(
            saved.bamboo.director_mode,
            mc_bamboo_server::DirectorMode::Tick
        );
        assert!(!saved.bamboo.mob_pathfinding_phase);
        assert_eq!(saved.bamboo.island_threads, 0);
        assert_eq!(saved.bamboo.log_filter, "mc_bamboo_game=debug");
        assert!(!saved.official.broadcast_console_to_ops);
        write(&directory, &saved).unwrap();
        let text = fs::read_to_string(directory.join(BAMBOO_FILE)).unwrap();
        assert!(text.contains("\ndirector_mode = \"tick\"\n"), "{text}");
        assert!(text.contains("\nmob_pathfinding_phase = false\n"), "{text}");
        let config = settings.to_server_config(&existing, &directory);
        assert_eq!(config.director_mode, mc_bamboo_server::DirectorMode::Tick);
        assert!(!config.mob_pathfinding_phase);
        assert!(!config.broadcast_console_to_ops);
    }

    /// 在界面上改难度和白名单，只动这两行：别的官方键、没实现的键、自己加的键和
    /// `bamboo.toml` 都还在，值也没变。
    ///
    /// Changing the difficulty and the whitelist in the UI touches those two lines only: other
    /// official keys, unimplemented keys, custom keys and `bamboo.toml` keep their values.
    #[test]
    fn saving_gameplay_settings_changes_only_their_lines() {
        let temp = Temp::new();
        let properties = temp.0.join(PROPERTIES_FILE);
        fs::write(
            &properties,
            "# 自己写的注释\nmotd=家 a\\=b\ndifficulty=2\nspawn-protection=-1\nsimulation-distance=64\n\
             player-idle-timeout=-5\nrcon.password=hunter2\nsync-chunk-writes=false\nmy-own-key=kept\n",
        )
        .unwrap();
        let expected = ServerSettings::from_files(&load_or_create(&temp.0, true).unwrap(), "");
        let label = temp.0.display().to_string();
        let expected = ServerSettings {
            server_directory: label,
            ..expected
        };
        assert_eq!(expected.difficulty, "normal", "编号 2 显示成名字");
        assert_eq!(expected.spawn_protection, 0);
        assert_eq!(expected.simulation_distance, MAX_SIMULATION_DISTANCE);
        assert_eq!(expected.player_idle_timeout, 0);
        assert_eq!(expected.validate(), Ok(()));
        let lines = || -> Vec<String> {
            fs::read_to_string(&properties)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let before = lines();
        let bamboo = fs::read(temp.0.join(BAMBOO_FILE)).unwrap();
        let next = ServerSettings {
            difficulty: "hard".to_owned(),
            white_list: true,
            ..expected.clone()
        };
        let saved = save_checked(&temp.0, &next, &expected).unwrap();
        assert!(saved.saved);
        assert_eq!(saved.settings, next);
        let after = lines();
        assert_eq!(before.len(), after.len());
        let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
        assert_eq!(
            changed,
            [
                (
                    &"difficulty=normal".to_owned(),
                    &"difficulty=hard".to_owned()
                ),
                (
                    &"white-list=false".to_owned(),
                    &"white-list=true".to_owned()
                ),
            ]
        );
        for kept in [
            "motd=家 a\\=b",
            "spawn-protection=-1",
            "simulation-distance=64",
            "player-idle-timeout=-5",
            "rcon.password=hunter2",
            "sync-chunk-writes=false",
            "my-own-key=kept",
        ] {
            assert!(after.iter().any(|line| line == kept), "{kept}: {after:?}");
        }
        assert_eq!(fs::read(temp.0.join(BAMBOO_FILE)).unwrap(), bamboo);
    }

    /// 配置文件读不了时（这里借缺了行为准则文件夹来触发），保存要报错，原文件一个字节都不动。
    ///
    /// When the files cannot be read (triggered here by a missing code of conduct folder),
    /// saving fails and leaves every byte of them alone.
    #[test]
    fn saving_over_unreadable_files_fails_without_touching_them() {
        let temp = Temp::new();
        let texts = [
            "enable-code-of-conduct=true\nmotd=mine\n",
            "entity_threads = 3\n",
        ];
        let paths = [PROPERTIES_FILE, BAMBOO_FILE].map(|file| temp.0.join(file));
        for (path, text) in paths.iter().zip(texts) {
            fs::write(path, text).unwrap();
        }
        let settings = ServerSettings::default();
        assert!(save_checked(&temp.0, &settings, &settings).is_err());
        assert!(load_or_create(&temp.0, true).is_err());
        for (path, text) in paths.iter().zip(texts) {
            assert_eq!(fs::read_to_string(path).unwrap(), text);
        }
    }

    /// 开服期间命令改的两项以文件为准，别的项照界面手上的那份。
    ///
    /// The two entries commands write come from the file; everything else stays as the UI has it.
    #[test]
    fn values_written_by_commands_win_over_the_ui_copy() {
        let mut files = ConfigFiles::default();
        let known = ServerSettings::from_files(&files, "/srv");
        files.official.white_list = true;
        files.official.player_idle_timeout = 9;
        let refreshed = known.with_command_writes(&files);
        assert_eq!(refreshed, ServerSettings::from_files(&files, "/srv"));
        files.official.motd = "手改的".to_owned();
        assert_ne!(
            known.with_command_writes(&files),
            ServerSettings::from_files(&files, "/srv"),
            "别的改动仍要先核对"
        );
    }

    /// 世界生成四项在界面 JSON 里的拼写是固定的 camelCase，读写要能原样往返。
    /// The four world-gen fields keep fixed camelCase spellings in the UI JSON and
    /// must survive a round trip unchanged.
    #[test]
    fn world_gen_fields_round_trip_through_the_ui_json() {
        let settings = ServerSettings {
            level_seed: "hello".to_owned(),
            level_type: WorldType::LargeBiomes,
            generate_structures: false,
            generator_settings: r#"{"biome":"minecraft:desert"}"#.to_owned(),
            ..ServerSettings::default()
        };
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains(r#""levelSeed":"hello""#), "{text}");
        assert!(text.contains(r#""levelType":"largeBiomes""#), "{text}");
        assert!(text.contains(r#""generateStructures":false"#), "{text}");
        assert!(
            text.contains(r#""generatorSettings":"{\"biome\":\"minecraft:desert\"}""#),
            "{text}"
        );
        assert!(text.contains(r#""spawnPerPlayerCap":true"#), "{text}");
        let parsed: ServerSettings = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.level_seed, "hello");
        assert_eq!(parsed.level_type, WorldType::LargeBiomes);
        assert!(!parsed.generate_structures);
        assert_eq!(parsed.generator_settings, r#"{"biome":"minecraft:desert"}"#);
    }

    #[test]
    fn world_type_maps_one_to_one_to_the_level_type() {
        assert_eq!(LevelType::from(WorldType::Normal), LevelType::Normal);
        assert_eq!(LevelType::from(WorldType::Flat), LevelType::Flat);
        assert_eq!(
            LevelType::from(WorldType::LargeBiomes),
            LevelType::LargeBiomes
        );
        assert_eq!(LevelType::from(WorldType::Amplified), LevelType::Amplified);
        assert_eq!(WorldType::from(LevelType::Flat), WorldType::Flat);
    }

    /// 旧名 `default` 读进界面时归一成 `normal`，保存写回注册名。
    /// The legacy `default` alias shows up as `normal` and is saved as the id.
    #[test]
    fn legacy_level_type_aliases_load_as_the_canonical_preset() {
        let mut files = ConfigFiles::default();
        files.official.level_type = "default".to_owned();
        let settings = ServerSettings::from_files(&files, "");
        assert_eq!(settings.level_type, WorldType::Normal);
        assert_eq!(
            settings.as_files(&files).official.level_type,
            "minecraft:normal"
        );
    }

    #[test]
    fn a_bad_flat_preset_is_rejected_before_saving() {
        assert!(
            validate(|settings| {
                settings.level_type = WorldType::Flat;
                settings.generator_settings = "[".to_owned();
            })
            .is_err()
        );
        assert!(
            validate(|settings| {
                settings.level_type = WorldType::Flat;
                settings.generator_settings =
                    r#"{"layers":[{"block":"minecraft:nope","height":1}]}"#.to_owned();
            })
            .is_err()
        );
        assert_eq!(
            validate(|settings| {
                settings.level_type = WorldType::Flat;
                settings.generator_settings = String::new();
            }),
            Ok(())
        );
        // 非 flat 预设下官方根本不看这个键，坏 JSON 也不该拦住保存。
        // Outside the flat preset vanilla never reads the key, so bad JSON must
        // not block saving either.
        assert_eq!(
            validate(|settings| {
                settings.level_type = WorldType::Normal;
                settings.generator_settings = "[".to_owned();
            }),
            Ok(())
        );
    }

    /// 空种子保存成空的 `level-seed`，交给服务端在建世界时取随机值。
    /// An empty seed is saved as an empty `level-seed`; the server rolls one when
    /// it creates the world.
    #[test]
    fn an_empty_seed_is_written_as_an_empty_value() {
        let settings = ServerSettings {
            level_seed: "   ".to_owned(),
            ..ServerSettings::default()
        };
        let files = settings.as_files(&ConfigFiles::default());
        assert_eq!(files.official.level_seed, "");
        assert_ne!(
            settings
                .to_server_config(&ConfigFiles::default(), Path::new("/tmp/server"))
                .world_gen
                .seed,
            0
        );
    }

    #[test]
    fn an_old_settings_file_is_imported_once() {
        let temp = Temp::new();
        let directory = temp.0.join("server");
        fs::create_dir_all(&directory).unwrap();
        import_into(
            &directory,
            r#"{
                "host": "0.0.0.0",
                "port": 25600,
                "motd": "old",
                "maxPlayers": 50,
                "viewDistance": 16,
                "onlineMode": true,
                "forwarding": "legacy",
                "keepAliveSeconds": 20
            }"#,
        );
        let files = read(&directory).unwrap();
        assert_eq!(files.official.motd, "old");
        assert_eq!(files.official.server_port, 25600);
        assert_eq!(files.official.max_players, 50);
        assert_eq!(files.official.view_distance, 16);
        assert_eq!(files.bamboo.keep_alive_interval, Duration::from_secs(20));
        // 旧文件里非法组合（正版验证 + 转发）按服务端的行为修正。
        assert!(!files.official.online_mode);
        assert_eq!(files.bamboo.forwarding, ForwardingMode::Legacy);
        // 导入后两个新文件都在；之后 load 就不再看旧文件了。
        assert!(directory.join(PROPERTIES_FILE).exists());
        assert!(directory.join(BAMBOO_FILE).exists());
        assert_eq!(
            files.unsupported_keys(),
            [
                "enable-jmx-monitoring",
                "sync-chunk-writes",
                "text-filtering-config",
                "text-filtering-version",
                "use-native-transport",
            ]
        );
    }

    #[test]
    fn a_broken_old_settings_file_still_writes_usable_defaults() {
        let temp = Temp::new();
        let directory = temp.0.join("server");
        fs::create_dir_all(&directory).unwrap();
        import_into(&directory, "{not json");
        let files = read(&directory).unwrap();
        let mut defaults = ConfigFiles::default();
        let secret = &files.official.management.secret;
        assert_eq!(secret.len(), 40);
        assert!(secret.bytes().all(|byte| byte.is_ascii_alphanumeric()));
        assert_ne!(secret, &defaults.official.management.secret);
        defaults.official.management.secret.clone_from(secret);
        assert_eq!(files, defaults);
        assert_eq!(read(&directory).unwrap(), files);
    }

    /// 改一项之后的校验结果，方便一项一项地试边界。
    fn validate(patch: impl FnOnce(&mut ServerSettings)) -> Answer<()> {
        let mut settings = ServerSettings::default();
        patch(&mut settings);
        settings.validate()
    }

    #[test]
    fn the_listening_address_cannot_be_blank() {
        assert!(validate(|settings| settings.host = String::new()).is_err());
        assert!(validate(|settings| settings.host = "   ".to_owned()).is_err());
        assert!(validate(|settings| settings.host = "0.0.0.0".to_owned()).is_ok());
    }

    #[test]
    fn port_and_level_name_cannot_be_blank() {
        assert!(validate(|settings| settings.port = 0).is_err());
        assert!(validate(|settings| settings.port = 1).is_ok());
        assert!(validate(|settings| settings.level_name = String::new()).is_err());
        assert!(validate(|settings| settings.level_name = "../x".to_owned()).is_err());
    }

    #[test]
    fn the_view_distance_bounds_match_the_server() {
        assert!(validate(|settings| settings.view_distance = MIN_VIEW_DISTANCE - 1).is_err());
        assert!(validate(|settings| settings.view_distance = MIN_VIEW_DISTANCE).is_ok());
        assert!(validate(|settings| settings.view_distance = MAX_VIEW_DISTANCE).is_ok());
        assert!(validate(|settings| settings.view_distance = MAX_VIEW_DISTANCE + 1).is_err());
    }

    #[test]
    fn gameplay_values_outside_the_official_ones_are_rejected() {
        for mode in ["survival", "creative", "adventure", "spectator"] {
            assert!(validate(|settings| settings.game_mode = mode.to_owned()).is_ok());
        }
        for level in ["peaceful", "easy", "normal", "hard"] {
            assert!(validate(|settings| settings.difficulty = level.to_owned()).is_ok());
        }
        // 服务端会把认不出的写法悄悄换掉，编号也认；界面只收规范的名字。
        for bad in ["", "Hard", "1", "nightmare"] {
            assert!(validate(|settings| settings.game_mode = bad.to_owned()).is_err());
            assert!(validate(|settings| settings.difficulty = bad.to_owned()).is_err());
        }
        assert!(validate(|settings| settings.spawn_protection = -1).is_err());
        assert!(validate(|settings| settings.spawn_protection = 0).is_ok());
        assert!(validate(|settings| settings.player_idle_timeout = -1).is_err());
        assert!(validate(|settings| settings.player_idle_timeout = 0).is_ok());
        assert!(validate(|settings| settings.simulation_distance = -1).is_err());
        assert!(validate(|settings| settings.simulation_distance = 0).is_ok());
        assert!(
            validate(|settings| settings.simulation_distance = MAX_SIMULATION_DISTANCE).is_ok()
        );
        assert!(
            validate(|settings| settings.simulation_distance = MAX_SIMULATION_DISTANCE + 1)
                .is_err()
        );
    }

    #[test]
    fn the_keep_alive_interval_must_stay_under_the_client_timeout() {
        let timeout = CLIENT_READ_TIMEOUT.as_secs();
        assert!(validate(|settings| settings.keep_alive_seconds = 0).is_err());
        assert!(validate(|settings| settings.keep_alive_seconds = 1).is_ok());
        assert!(validate(|settings| settings.keep_alive_seconds = timeout - 1).is_ok());
        assert!(validate(|settings| settings.keep_alive_seconds = timeout).is_err());
    }

    #[test]
    fn the_pre_play_limits_leave_room_for_one_connection() {
        assert!(validate(|settings| settings.pre_play_timeout_seconds = 0).is_err());
        assert!(validate(|settings| settings.pre_play_timeout_seconds = 1).is_ok());
        assert!(
            validate(|settings| settings.pre_play_timeout_seconds = MAX_PRE_PLAY_TIMEOUT_SECONDS)
                .is_ok()
        );
        assert!(
            validate(
                |settings| settings.pre_play_timeout_seconds = MAX_PRE_PLAY_TIMEOUT_SECONDS + 1
            )
            .is_err()
        );
        assert!(validate(|settings| settings.max_pre_play_connections = 0).is_err());
        assert!(validate(|settings| settings.max_pre_play_connections = 1).is_ok());
    }

    #[test]
    fn compression_below_minus_one_is_rejected() {
        assert!(validate(|settings| settings.compression_threshold = i32::MIN).is_err());
        assert!(validate(|settings| settings.compression_threshold = -2).is_err());
        assert!(validate(|settings| settings.compression_threshold = -1).is_ok());
        assert!(validate(|settings| settings.compression_threshold = 0).is_ok());
        assert!(validate(|settings| settings.compression_threshold = i32::MAX).is_ok());
    }

    #[test]
    fn the_performance_knobs_have_upper_bounds() {
        assert!(validate(|settings| settings.entity_threads = 1).is_ok());
        assert!(validate(|settings| settings.entity_threads = MAX_ENTITY_THREADS as u32).is_ok());
        assert!(validate(|settings| settings.entity_threads = u32::MAX).is_err());
        assert!(validate(|settings| settings.max_entity_collisions = 0).is_ok());
        assert!(
            validate(|settings| settings.max_entity_collisions = MAX_ENTITY_COLLISIONS as u32)
                .is_ok()
        );
        assert!(
            validate(|settings| settings.max_entity_collisions = MAX_ENTITY_COLLISIONS as u32 + 1)
                .is_err()
        );
        assert!(validate(|settings| settings.mob_throttle_distance = -1).is_err());
        assert!(validate(|settings| settings.mob_throttle_distance = 0).is_ok());
        assert!(
            validate(|settings| settings.mob_throttle_distance = MAX_MOB_DISTANCE as i32).is_ok()
        );
        assert!(
            validate(|settings| settings.mob_throttle_distance = MAX_MOB_DISTANCE as i32 + 1)
                .is_err()
        );
        // 休眠档和降频档用同一组边界。
        assert!(validate(|settings| settings.mob_sleep_distance = -1).is_err());
        assert!(validate(|settings| settings.mob_sleep_distance = MAX_MOB_DISTANCE as i32).is_ok());
        assert!(
            validate(|settings| settings.mob_sleep_distance = MAX_MOB_DISTANCE as i32 + 1).is_err()
        );
        assert!(validate(|settings| settings.chunk_worker_threads = 0).is_ok());
        assert!(
            validate(|settings| settings.chunk_worker_threads = MAX_CHUNK_WORKER_THREADS as u32)
                .is_ok()
        );
        assert!(
            validate(
                |settings| settings.chunk_worker_threads = MAX_CHUNK_WORKER_THREADS as u32 + 1
            )
            .is_err()
        );
    }

    #[test]
    fn max_players_cannot_be_zero() {
        assert!(validate(|settings| settings.max_players = 0).is_err());
        assert!(validate(|settings| settings.max_players = 1).is_ok());
    }

    #[test]
    fn modern_forwarding_needs_a_secret() {
        // 官方默认是开正版验证的，测试转发时要先把它关掉（两者互斥）。
        let without_online_mode = |patch: fn(&mut ServerSettings)| {
            let mut settings = ServerSettings {
                online_mode: false,
                ..Default::default()
            };
            patch(&mut settings);
            settings.validate()
        };
        assert!(without_online_mode(|settings| settings.forwarding = Forwarding::Modern).is_err());
        assert!(
            without_online_mode(|settings| {
                settings.forwarding = Forwarding::Modern;
                settings.forwarding_secret = "secret".to_owned();
            })
            .is_ok()
        );
        // 旧式转发由代理自己保证可信，不需要密钥。
        assert!(without_online_mode(|settings| settings.forwarding = Forwarding::Legacy).is_ok());
    }

    #[test]
    fn online_mode_and_forwarding_are_mutually_exclusive() {
        assert!(validate(|settings| settings.online_mode = true).is_ok());
        assert!(
            validate(|settings| {
                settings.online_mode = true;
                settings.forwarding = Forwarding::Legacy;
            })
            .is_err()
        );
        assert!(
            validate(|settings| {
                settings.online_mode = true;
                settings.forwarding = Forwarding::Modern;
                settings.forwarding_secret = "secret".to_owned();
            })
            .is_err()
        );
    }

    /// 新字段在旧结构的 JSON 里不存在时取默认值，不能让旧草稿偷偷改变服务端行为。
    #[test]
    fn old_drafts_keep_the_new_defaults() {
        let parsed: ServerSettings = serde_json::from_str("{}").unwrap();
        assert!(parsed.online_mode);
        assert!(!parsed.prevent_proxy_connections);
        assert_eq!(parsed.entity_threads, 0);
        assert_eq!(parsed.max_entity_collisions, 8);
        assert!(parsed.spawn_per_player_cap);
        // 世界生成四项也要保持官方默认，不能让旧草稿把新世界变成超平坦。
        // The four world-gen fields keep their official defaults too, so an old
        // draft cannot silently turn a new world into superflat.
        assert_eq!(parsed.level_seed, "");
        assert_eq!(parsed.level_type, WorldType::Normal);
        assert!(parsed.generate_structures);
        assert_eq!(parsed.generator_settings, "{}");
    }
    /// 只数手写的注释，程序自己写在开头的那两行不算。
    /// Only handwritten comments count, not the two lines that programs put on top.
    #[test]
    fn handwritten_comments_are_told_from_the_heading() {
        let temp = Temp(temp_dir());
        fs::create_dir_all(&temp.0).unwrap();
        assert_eq!(notes(&temp.0), Ok(Vec::new()));
        fs::write(
            temp.0.join(PROPERTIES_FILE),
            "#Minecraft server properties\n#Thu Dec 24 10:46:00 CST 2026\n# 周末开 40 人\nmax-players=20\n!old\nmotd=a # b\n",
        )
        .unwrap();
        assert_eq!(
            notes(&temp.0),
            Ok(vec!["# 周末开 40 人".to_owned(), "!old".to_owned()])
        );
    }
}
