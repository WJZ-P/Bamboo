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
use crate::host::{AppHandle, old_settings_path};
use mc_bamboo_game::world_options::{FlatSettings, LevelType};
use mc_bamboo_game::{
    MAX_CHUNK_WORKER_THREADS, MAX_ENTITY_COLLISIONS, MAX_ENTITY_THREADS, MAX_MOB_DISTANCE,
};
use mc_bamboo_server::{
    CLIENT_READ_TIMEOUT, ForwardingMode, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, ServerConfig,
    config_files::{
        BAMBOO_FILE, ConfigFiles, MAX_BACKUP_INTERVAL_HOURS, MAX_BACKUP_KEEP, PROPERTIES_FILE,
        load_or_create, log_startup, read, write,
    },
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

#[cfg(any(feature = "desktop", test))]
pub(crate) const OLD_SETTINGS_FILE: &str = "server-settings.json";

/// 进入游戏之前的停留时限上限，纯粹是界面上的护栏，服务端本身不限制。
const MAX_PRE_PLAY_TIMEOUT_SECONDS: u64 = 3600;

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
    /// 世界名字。`level-name`，服务器目录 + 它就是世界目录。
    pub level_name: String,
    pub motd: String,
    pub max_players: u32,
    pub view_distance: u8,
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
            level_name: official.level_name.clone(),
            motd: official.motd.clone(),
            max_players: official.max_players,
            view_distance: official.view_distance,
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

    /// 检查设置是不是能直接交给服务端。
    ///
    /// 边界和 `ServerConfig::normalized`、`bamboo.toml` 的读法一致：那边会把越界的值悄悄
    /// 改掉，与其让用户以为自己填的值生效了，不如在保存和启动时就说清楚。
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() {
            return Err("监听地址不能为空".to_owned());
        }
        if self.port == 0 {
            return Err("端口必须在 1 到 65535 之间".to_owned());
        }
        if self.level_name.trim().is_empty() {
            return Err("世界名字不能为空".to_owned());
        }
        if self.level_name.contains('/') || self.level_name.contains('\\') {
            return Err("世界名字不能带路径分隔符".to_owned());
        }
        if self.max_players == 0 {
            return Err("最大玩家数至少是 1".to_owned());
        }
        if !(MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE).contains(&self.view_distance) {
            return Err(format!(
                "视距必须在 {MIN_VIEW_DISTANCE} 到 {MAX_VIEW_DISTANCE} 之间"
            ));
        }
        if !(1..=MAX_PRE_PLAY_TIMEOUT_SECONDS).contains(&self.pre_play_timeout_seconds) {
            return Err(format!(
                "进服时限必须在 1 到 {MAX_PRE_PLAY_TIMEOUT_SECONDS} 秒之间"
            ));
        }
        if self.max_pre_play_connections == 0 {
            return Err("进服连接数上限至少是 1，否则没有人能连进来".to_owned());
        }
        // 心跳必须留出余量：到了客户端的读取时限它就自己断开了。
        let max_keep_alive = CLIENT_READ_TIMEOUT.as_secs() - 1;
        if !(1..=max_keep_alive).contains(&self.keep_alive_seconds) {
            return Err(format!("心跳间隔必须在 1 到 {max_keep_alive} 秒之间"));
        }
        if self.compression_threshold < -1 {
            return Err("压缩阈值最小是 -1，-1 表示关闭压缩".to_owned());
        }
        // 官方只对 flat 预设解析 `generator-settings`，坏 JSON 会安静地退回默认预设；
        // 界面这边说清楚，免得用户以为自己填的 preset 生效了。
        // Vanilla parses `generator-settings` only for the flat preset and falls
        // back silently on bad JSON; the UI says so instead of dropping the input.
        if self.level_type == WorldType::Flat && !self.generator_settings.trim().is_empty() {
            FlatSettings::parse(&self.generator_settings)
                .map_err(|error| format!("超平坦设置不是合法的 JSON：{error}"))?;
        }
        if self.forwarding == Forwarding::Modern && self.forwarding_secret.is_empty() {
            return Err("现代转发必须填写转发密钥".to_owned());
        }
        if self.entity_threads as usize > MAX_ENTITY_THREADS {
            return Err(format!("实体并行线程数不能超过 {MAX_ENTITY_THREADS}"));
        }
        if self.max_entity_collisions as usize > MAX_ENTITY_COLLISIONS {
            return Err(format!("推挤上限不能超过 {MAX_ENTITY_COLLISIONS}"));
        }
        if !(0..=MAX_MOB_DISTANCE as i32).contains(&self.mob_throttle_distance) {
            return Err(format!("降频距离必须在 0 到 {MAX_MOB_DISTANCE} 格之间"));
        }
        if !(0..=MAX_MOB_DISTANCE as i32).contains(&self.mob_sleep_distance) {
            return Err(format!("休眠距离必须在 0 到 {MAX_MOB_DISTANCE} 格之间"));
        }
        if self.chunk_worker_threads as usize > MAX_CHUNK_WORKER_THREADS {
            return Err(format!("区块生成线程数不能超过 {MAX_CHUNK_WORKER_THREADS}"));
        }
        if self.backup_interval_hours as usize > MAX_BACKUP_INTERVAL_HOURS {
            return Err(format!(
                "自动备份间隔不能超过 {MAX_BACKUP_INTERVAL_HOURS} 小时"
            ));
        }
        if !(1..=MAX_BACKUP_KEEP).contains(&(self.backup_keep as usize)) {
            return Err(format!(
                "自动备份保留份数必须在 1 到 {MAX_BACKUP_KEEP} 之间"
            ));
        }
        // 服务端那边会把正版验证悄悄关掉，与其让用户以为两个都开着，不如在这里说清楚。
        if self.online_mode && self.forwarding != Forwarding::Off {
            return Err("正版验证和代理转发不能同时打开：代理已经替服务端验过身份了".to_owned());
        }
        if !matches!(
            self.log_level.as_str(),
            "error" | "warn" | "info" | "debug" | "trace"
        ) {
            return Err("日志级别只能是 error / warn / info / debug / trace".to_owned());
        }
        Ok(())
    }
}

/// 读取设置。两个新文件都不存在且老 `server-settings.json` 存在时导入一次，
/// 之后只读新文件。导入后老文件保留，但不再读它。
pub fn load(app: &AppHandle) -> Result<ServerSettings, String> {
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
    let files =
        load_or_create(&directory, true).map_err(|error| format!("读取配置失败：{error}"))?;
    log_startup(&directory, &files);
    Ok(ServerSettings::from_files(
        &files,
        &directory.display().to_string(),
    ))
}

/// 把老 JSON 映射到两份新文件，缺的字段取老版本默认值。
fn import_old_settings(directory: &Path, old_path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(old_path).map_err(|error| format!("读取旧设置失败：{error}"))?;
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
    write(directory, &files).map_err(|error| format!("写入新配置失败：{error}"))?;
    info!(file = %old_path.display(), directory = %directory.display(), "imported the old server-settings.json once; it will not be read again");
    Ok(())
}

#[derive(Serialize)]
pub struct SaveResult {
    pub saved: bool,
    pub settings: ServerSettings,
}

pub fn save(
    app: &AppHandle,
    settings: &ServerSettings,
    expected: &ServerSettings,
) -> Result<SaveResult, String> {
    save_checked(&server_directory(app)?, settings, expected)
}

fn save_checked(
    directory: &Path,
    settings: &ServerSettings,
    expected: &ServerSettings,
) -> Result<SaveResult, String> {
    // The web host also serializes mutations across tabs. Protect the native
    // command's read-compare-write sequence from concurrent invocations too.
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WRITER
        .lock()
        .map_err(|_| "上次保存设置时发生异常，请重启面板。")?;
    settings.validate()?;
    let existing = read(directory).map_err(|e| format!("读取已有配置失败：{e}"))?;
    let label = directory.display().to_string();
    let current = ServerSettings::from_files(&existing, &label);
    if &current != expected {
        return Ok(SaveResult {
            saved: false,
            settings: current,
        });
    }
    let next = settings.as_files(&existing);
    write(directory, &next).map_err(|error| format!("保存设置失败：{error}"))?;
    Ok(SaveResult {
        saved: true,
        settings: ServerSettings::from_files(&next, &label),
    })
}

/// 出厂设置。界面用它显示每一项的默认值，也用来恢复默认。
pub fn defaults(app: &AppHandle) -> Result<ServerSettings, String> {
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
    fn every_option_reaches_the_server_config() {
        let settings = ServerSettings {
            server_directory: "/tmp/server".to_owned(),
            host: "0.0.0.0".to_owned(),
            port: 25566,
            level_name: "survival".to_owned(),
            motd: "hello".to_owned(),
            max_players: 7,
            view_distance: 12,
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
    fn validate(patch: impl FnOnce(&mut ServerSettings)) -> Result<(), String> {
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
}
