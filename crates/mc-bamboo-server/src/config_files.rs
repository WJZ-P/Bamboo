//! 服务器目录里的两份配置文件：`server.properties` 和 `bamboo.toml`。
//!
//! 官方已有的项只在 `server.properties` 里：键名、写法和默认值都照 26.3 的
//! `DedicatedServerProperties`。Bamboo 自己加的项在 `bamboo.toml`。命令行版和桌面版
//! 共用这里的读写，桌面版只要给出同一个服务器目录。
//!
//! 未实现的官方键读进来原样留着，写回时也原样写出去，这样从官方服务端迁过来的
//! `server.properties` 不会丢东西。`ServerConfig::default()` 是「不读配置文件」的
//! 嵌入用法（测试、oracle、压测）的默认值，和这里写出来的官方默认值不同。

mod repair;
mod source;

pub use repair::{damaged, reset_damaged};

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use mc_bamboo_game::{
    DEFAULT_ISLAND_DEAD_SECONDS, DEFAULT_ISLANDS, Difficulty, ISLAND_DEAD_SECONDS_ENV,
    ISLAND_THREADS_ENV, ISLANDS_ENV, MAX_CHUNK_WORKER_THREADS, MAX_ENTITY_COLLISIONS,
    MAX_ENTITY_THREADS, MAX_ISLAND_DEAD_SECONDS, MAX_ISLAND_THREADS, MAX_MAIL_BUDGET,
    MAX_MOB_DISTANCE, MAX_MOB_WAKEUPS_SCALE, MAX_PATHFINDING_BUDGET, MAX_VILLAGER_BRAIN_INTERVAL,
    MIN_ISLAND_DEAD_SECONDS, MailBudget, island_dead_seconds_from_env, island_threads_from_env,
    islands_from_env, recommended_entity_threads, recommended_island_threads,
    server_properties::{self, ServerProperties},
    world_options::{LevelType, PresetSelection, WorldGenConfig},
    worldgen_cache::WorldgenCacheSettings,
};
use mc_bamboo_protocol::packet::play::GameMode;
use mc_bamboo_storage::world_dir::replace_user_file;
use toml::{Table, Value};
use tracing::{error, info, warn};

use crate::{DirectorMode, ForwardingMode, ServerConfig};

/// 官方配置文件的文件名。
pub const PROPERTIES_FILE: &str = "server.properties";
/// Bamboo 自己的配置文件的文件名。
pub const BAMBOO_FILE: &str = "bamboo.toml";

/// `log_level` 认的五个级别；其它值回落到 `info`。
///
/// The five levels `log_level` accepts; anything else falls back to `info`.
/// `backup_interval_hours` 的上限（30 天）。 / Upper bound of `backup_interval_hours`.
pub const MAX_BACKUP_INTERVAL_HOURS: usize = 720;
/// `backup_keep` 的上限。 / Upper bound of `backup_keep`.
pub const MAX_BACKUP_KEEP: usize = 50;

const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];

/// 官方 26.3 `DedicatedServerProperties` 构造函数里的全部键和默认值，按官方第一次
/// 启动时 `Properties.store` 的顺序排列。管理服务器的密钥是启动时随机生成的，
/// 由配置构造函数生成，表中留空。
const OFFICIAL_DEFAULTS: &[(&str, &str)] = &[
    ("accepts-transfers", r#"false"#),
    ("allow-flight", r#"false"#),
    ("broadcast-console-to-ops", r#"true"#),
    ("broadcast-rcon-to-ops", r#"true"#),
    ("bug-report-link", r#""#),
    ("chat-spam-threshold-seconds", r#"10"#),
    ("command-spam-threshold-seconds", r#"10"#),
    ("difficulty", r#"easy"#),
    ("enable-code-of-conduct", r#"false"#),
    ("enable-jmx-monitoring", r#"false"#),
    ("enable-query", r#"false"#),
    ("enable-rcon", r#"false"#),
    ("enable-status", r#"true"#),
    ("enforce-secure-profile", r#"true"#),
    ("enforce-whitelist", r#"false"#),
    ("entity-broadcast-range-percentage", r#"100"#),
    ("force-gamemode", r#"false"#),
    ("function-permission-level", r#"2"#),
    ("gamemode", r#"survival"#),
    ("generate-structures", r#"true"#),
    ("generator-settings", r#"{}"#),
    ("hardcore", r#"false"#),
    ("hide-online-players", r#"false"#),
    ("initial-disabled-packs", r#""#),
    ("initial-enabled-packs", r#"vanilla"#),
    ("level-name", r#"world"#),
    ("level-seed", r#""#),
    ("level-type", "minecraft:normal"),
    ("log-ips", r#"true"#),
    ("management-server-allowed-origins", r#""#),
    ("management-server-enabled", r#"false"#),
    ("management-server-host", r#"localhost"#),
    ("management-server-port", r#"0"#),
    ("management-server-secret", ""),
    ("management-server-tls-enabled", r#"true"#),
    ("management-server-tls-keystore", r#""#),
    ("management-server-tls-keystore-password", r#""#),
    ("max-chained-neighbor-updates", r#"1000000"#),
    ("max-players", r#"20"#),
    ("max-tick-time", r#"60000"#),
    ("max-world-size", r#"29999984"#),
    ("motd", r#"A Minecraft Server"#),
    ("network-compression-threshold", r#"256"#),
    ("online-mode", r#"true"#),
    ("op-permission-level", r#"4"#),
    ("pause-when-empty-seconds", r#"60"#),
    ("player-idle-timeout", r#"0"#),
    ("prevent-proxy-connections", r#"false"#),
    ("query.port", r#"25565"#),
    ("rate-limit", r#"0"#),
    ("rcon.password", r#""#),
    ("rcon.port", r#"25575"#),
    ("region-file-compression", r#"deflate"#),
    ("require-resource-pack", r#"false"#),
    ("resource-pack", r#""#),
    ("resource-pack-id", r#""#),
    ("resource-pack-prompt", r#""#),
    ("resource-pack-sha1", r#""#),
    ("server-ip", r#""#),
    ("server-port", r#"25565"#),
    ("simulation-distance", r#"10"#),
    ("spawn-protection", r#"16"#),
    ("status-heartbeat-interval", r#"0"#),
    ("sync-chunk-writes", r#"true"#),
    ("text-filtering-config", r#""#),
    ("text-filtering-version", r#"0"#),
    ("use-native-transport", r#"true"#),
    ("view-distance", r#"10"#),
    // 官方 26.3 是 true。新服名单是空的，照搬会让服主自己也进不来，所以这里缺省关。
    // Vanilla 26.3 says true; a new server has an empty list, which would lock out everyone.
    ("white-list", r#"false"#),
];

/// `max-world-size` 的默认值和上限，官方 `DedicatedServerProperties` 里的 29999984。
///
/// The default and upper bound of `max-world-size`, 29999984 in vanilla
/// `DedicatedServerProperties`.
const MAX_WORLD_SIZE: i32 = 29_999_984;

/// `max-chained-neighbor-updates` 的默认值，官方 `DedicatedServerProperties` 里的 1000000。
///
/// The default of `max-chained-neighbor-updates`, 1000000 in vanilla
/// `DedicatedServerProperties`.
const MAX_CHAINED_NEIGHBOR_UPDATES: i32 = 1_000_000;

/// `server.properties` 里 Bamboo 已经实现的键。
const IMPLEMENTED: &[&str] = &[
    "online-mode",
    "prevent-proxy-connections",
    "server-ip",
    "motd",
    "level-name",
    "server-port",
    "view-distance",
    "max-players",
    "network-compression-threshold",
    "enforce-secure-profile",
    "white-list",
    "broadcast-console-to-ops",
    "level-seed",
    "level-type",
    "generator-settings",
    "generate-structures",
    "difficulty",
    "gamemode",
    "force-gamemode",
    "hardcore",
    "spawn-protection",
    "allow-flight",
    "pause-when-empty-seconds",
    "player-idle-timeout",
    "enforce-whitelist",
    "op-permission-level",
    "enable-status",
    "max-tick-time",
    "rate-limit",
    "broadcast-rcon-to-ops",
    "rcon.password",
    "rcon.port",
    "enable-rcon",
    "query.port",
    "enable-query",
    "management-server-enabled",
    "management-server-host",
    "management-server-port",
    "management-server-secret",
    "management-server-allowed-origins",
    "management-server-tls-enabled",
    "management-server-tls-keystore",
    "management-server-tls-keystore-password",
    "status-heartbeat-interval",
    "function-permission-level",
    "entity-broadcast-range-percentage",
    "simulation-distance",
    "log-ips",
    "accepts-transfers",
    "chat-spam-threshold-seconds",
    "command-spam-threshold-seconds",
    "max-world-size",
    "max-chained-neighbor-updates",
    "initial-enabled-packs",
    "initial-disabled-packs",
    "region-file-compression",
    "enable-code-of-conduct",
    "require-resource-pack",
    "resource-pack",
    "resource-pack-id",
    "resource-pack-prompt",
    "resource-pack-sha1",
    "hide-online-players",
    "bug-report-link",
];

/// 启动日志里按写回原文比较默认值的官方键（见 [`ConfigFiles::non_defaults`]）。
///
/// Official keys whose non-default report compares the written text (see
/// [`ConfigFiles::non_defaults`]).
const LATE_OFFICIAL_KEYS: &[&str] = &[
    "difficulty",
    "gamemode",
    "force-gamemode",
    "hardcore",
    "spawn-protection",
    "allow-flight",
    "pause-when-empty-seconds",
    "player-idle-timeout",
    "enforce-whitelist",
    "op-permission-level",
    "enable-status",
    "max-tick-time",
    "rate-limit",
    "broadcast-rcon-to-ops",
    "rcon.password",
    "rcon.port",
    "enable-rcon",
    "query.port",
    "enable-query",
    "management-server-enabled",
    "management-server-host",
    "management-server-port",
    "management-server-secret",
    "management-server-allowed-origins",
    "management-server-tls-enabled",
    "management-server-tls-keystore",
    "management-server-tls-keystore-password",
    "status-heartbeat-interval",
    "function-permission-level",
    "entity-broadcast-range-percentage",
    "simulation-distance",
    "log-ips",
    "accepts-transfers",
    "chat-spam-threshold-seconds",
    "command-spam-threshold-seconds",
    "max-world-size",
    "max-chained-neighbor-updates",
    "initial-enabled-packs",
    "initial-disabled-packs",
    "region-file-compression",
    "enable-code-of-conduct",
    "require-resource-pack",
    "resource-pack",
    "resource-pack-id",
    "resource-pack-prompt",
    "resource-pack-sha1",
    "hide-online-players",
    "bug-report-link",
];

/// `bamboo.toml` 里写出来、界面和文档里列出的项：开服的人看得懂、可能要改的那几项。
/// 第一次启动只写这些；每次写回都写全。
///
/// The `bamboo.toml` keys that are written out and listed in the UI and the
/// docs: the few a server owner understands and may want to change. A first
/// start writes only these; every write-back writes all of them.
const VISIBLE_KEYS: &[&str] = &[
    "entity_threads",
    "max_entity_collisions",
    "mob_throttle_distance",
    "mob_sleep_distance",
    "chunk_worker_threads",
    "spawn_per_player_cap",
    "public_address",
    "pre_play_timeout_seconds",
    "max_pre_play_connections",
    "keep_alive_seconds",
    "forwarding",
    "forwarding_secret",
    "backup_interval_hours",
    "backup_keep",
    "log_level",
];

/// 高级项：首次启动不写进文件，界面和配置说明的表里也不列，缺省直接取性能值。文件里
/// 手写了照样生效（排查问题用），写回时原样保留。
///
/// Advanced keys: a first start does not write them and neither the UI nor
/// the configuration table lists them; their defaults are the performance
/// values. A hand-written one still takes effect (for diagnosis) and is kept
/// on write-back.
const ADVANCED_KEYS: &[&str] = &[
    "mob_wakeups_scale",
    "mob_pathfinding_phase",
    "mob_pathfinding_budget",
    "mob_pathfinding_fail_cooldown",
    "villager_lobotomize",
    "villager_lobotomize_interval",
    "villager_lobotomize_wait_trade_lock",
    "villager_sleep_brain_interval",
    "redstone_cache",
    "island_threads",
    "islands",
    "island_dead_seconds",
    "director_mode",
    "deliveries_per_tick",
    "reclaims_per_tick",
    "worldgen_terrain_cache_mb",
    "worldgen_feature_cache_mb",
    "worldgen_cache_idle_seconds",
    "auth_connect_timeout_seconds",
    "auth_read_timeout_seconds",
    "log_file_level",
    "log_filter",
];

/// 老版本写出的 `bamboo.toml` 的第一行。老版本每次启动都把全部键连同缺省值写回，
/// 分不出哪些是用户自己选的；见 [`forget_old_defaults`]。
///
/// The first line of a `bamboo.toml` written by an older version. Older
/// versions wrote every key with its default on every start, so a chosen
/// value cannot be told from a default one; see [`forget_old_defaults`].
const OLD_HEADER: &str = "# Bamboo 服务端自己的配置。官方 server.properties 里的项不在这里。";

/// 文件里手写了的高级项。写回时照样写出（值等于缺省也写），这样用户写过的值不会
/// 被换掉。只是记账，不算配置的一部分：比较两份配置时不看它。
///
/// The advanced keys the file sets by hand. They are written back even when
/// equal to the default, so a value the user wrote is never replaced. This is
/// bookkeeping, not configuration: comparing two configurations ignores it.
#[derive(Debug, Clone, Default)]
pub struct WrittenAdvanced(BTreeSet<&'static str>);

impl WrittenAdvanced {
    /// 文件里有没有手写这一项。
    ///
    /// Whether the file sets this key by hand.
    pub fn contains(&self, key: &str) -> bool {
        self.0.contains(key)
    }

    /// 手写了的高级项的键名，按字母序。
    ///
    /// The hand-written advanced keys, in alphabetical order.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().copied()
    }
}

impl PartialEq for WrittenAdvanced {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for WrittenAdvanced {}

/// `bamboo.toml` 里不认识的项，多半是键名写错了。不起作用，但写回时原样留着：写错名字的
/// 转发密钥不能因为启动一次就没了。和 [`WrittenAdvanced`] 一样只是记账，比较时不看。
///
/// Entries of `bamboo.toml` Bamboo does not know, usually misspelt keys. They have no effect
/// but are written back: a secret under a misspelt key must survive a start. Bookkeeping like
/// [`WrittenAdvanced`], ignored when comparing.
#[derive(Debug, Clone, Default)]
pub struct UnknownEntries(Table);

impl PartialEq for UnknownEntries {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for UnknownEntries {}

/// Bamboo 自己的配置项，按 `bamboo.toml` 里的写法存（`entity_threads = 0` 是「自动」）。
/// 变成运行时的 [`ServerConfig`] 见 [`BambooConfig::apply_to`]。
///
/// Bamboo's own settings as `bamboo.toml` spells them (`entity_threads = 0`
/// means automatic). [`BambooConfig::apply_to`] turns them into the runtime
/// [`ServerConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BambooConfig {
    /// 朋友连接用的地址（域名或公网 IP，可以带端口），只给界面显示和复制，不影响监听。
    ///
    /// The address friends connect to, a domain or public IP with an optional port. The UI shows
    /// and copies it; it changes nothing about listening.
    pub public_address: String,
    /// 连接进入游戏之前可以停留的总时长。
    pub pre_play_timeout: Duration,
    /// 同时处于进入游戏之前阶段的连接上限。
    pub max_pre_play_connections: usize,
    /// 发送心跳的间隔。
    pub keep_alive_interval: Duration,
    /// 从代理接收玩家信息的方式。
    pub forwarding: ForwardingMode,
    /// Velocity 现代转发用的签名密钥。
    pub forwarding_secret: String,
    /// 开服时每隔几小时自动备份一次世界；0 = 不自动备份。
    ///
    /// Hours between automatic world backups while running; 0 turns them off.
    pub backup_interval_hours: usize,
    /// 最多留几份自动备份，手动备份不算在内。
    ///
    /// How many automatic backups to keep; manual ones are never counted.
    pub backup_keep: usize,
    /// 连接 session server 的时限（高级项）。
    pub auth_connect_timeout: Duration,
    /// 等 session server 吐下一段字节的时限（高级项）。
    pub auth_read_timeout: Duration,
    /// 实体并行线程数：0 = 自动（[`recommended_entity_threads`]）；1 = 不并行（逐个落地的
    /// 串行驱动，和官方逐位一致）；≥ 2 = 这么多条线程。
    ///
    /// Entity threads: 0 is automatic ([`recommended_entity_threads`]); 1 is
    /// no parallelism (the serial driver, bit for bit vanilla); 2 or more is
    /// that many threads.
    pub entity_threads: usize,
    /// 每只生物每刻最多处理几次推挤（缺省 8；0 = 不限，和官方一样）。
    ///
    /// Per-mob per-tick push cap (default 8; 0 = unlimited, like vanilla).
    pub max_entity_collisions: usize,
    /// 三档降频的两个距离边界（缺省 32 / 64；0 = 关）：降频档起点、休眠档起点。
    ///
    /// The two distance tiers (default 32 / 64; 0 = off): throttle and sleep.
    pub mob_throttle_distance: i32,
    pub mob_sleep_distance: i32,
    /// 每刻唤醒名额的倍率（高级项，1 = Paper 的缺省值）。
    pub mob_wakeups_scale: usize,
    /// 独立寻路阶段和每岛每刻节点预算 / 失败冷却（高级项，缺省开 / 0 = 65536 / 开）。
    ///
    /// The pathfinding phase, its per-island node budget and the failure
    /// cooldown (advanced; default on / 0 = 65536 / on).
    pub mob_pathfinding_phase: bool,
    pub mob_pathfinding_budget: u32,
    pub mob_pathfinding_fail_cooldown: bool,
    /// 被困村民与睡觉村民大脑降频（高级项，缺省开 / 100 刻 / 等交易锁定 / 5 刻）。
    ///
    /// Stuck and sleeping villager brain throttling (advanced; default on /
    /// 100 ticks / wait for the trade lock / 5 ticks).
    pub villager_lobotomize: bool,
    pub villager_lobotomize_interval: i32,
    pub villager_lobotomize_wait_trade_lock: bool,
    pub villager_sleep_brain_interval: i32,
    /// 红石缓存（高级项，实验，缺省关）：结果和官方逐位一致，对大型红石电路有效。
    pub redstone_cache: bool,
    /// 区块计算池的线程数。0 = 自动（真实地形用逻辑核数减一，至少 2 条；超平坦内联）。
    pub chunk_worker_threads: usize,
    /// Director 的推进方式（高级项）：`thread`（缺省；没有计算池时按 `tick`）或 `tick`。
    ///
    /// How the Director advances (advanced): `thread` (default; `tick` without
    /// a compute pool) or `tick`.
    pub director_mode: DirectorMode,
    /// 世界生成缓存（高级项）：地形缓存上限、地物缓存上限（MiB）和空闲释放秒数。
    /// 只影响内存和速度，不影响生成结果。
    ///
    /// Worldgen caches (advanced): terrain and feature limits (MiB) and the
    /// idle-release delay. They affect memory and speed, never the world.
    pub worldgen_cache: WorldgenCacheSettings,
    /// 自然刷怪按玩家算上限（默认 true）；false 只剩官方的全局上限。
    ///
    /// Per-player natural spawn caps (default true); false keeps only the
    /// vanilla global cap.
    pub spawn_per_player_cap: bool,
    /// Director 信箱每刻交付区块的个数上限（高级项），0 表示不限。
    pub deliveries_per_tick: usize,
    /// Director 信箱每刻收回区块的个数上限（高级项），0 表示不限。
    pub reclaims_per_tick: usize,
    /// 岛的 tick 线程数（高级项）：0 = 齐步、内联（精确模式）；≥ 1 = 分离、和主控并行。
    /// 文件里没写时每次启动按这台机器算（[`recommended_island_threads`]）。环境变量
    /// `BAMBOO_ISLAND_THREADS` 在运行时盖过它，但不写回文件。
    ///
    /// Island tick threads (advanced): 0 is lockstep, inline (exact mode); 1
    /// or more is detached. Without a value in the file it is worked out for
    /// this machine on every start ([`recommended_island_threads`]).
    /// `BAMBOO_ISLAND_THREADS` overrides it at run time and is never written
    /// back.
    pub island_threads: usize,
    /// 多岛（高级项）：`true`（默认）= 分区器把相距很远的玩家群拆成各自的岛；`false` =
    /// 整个世界一个岛（精确模式）。环境变量 `BAMBOO_ISLANDS` 在运行时盖过它。
    ///
    /// Multi-island mode (advanced): `true` (the default) lets the partitioner
    /// split distant groups onto their own islands; `false` keeps one island
    /// (exact mode). `BAMBOO_ISLANDS` overrides it at run time.
    pub islands: bool,
    /// 多岛的混合驱动下判死的时限（高级项，默认 30 秒）。环境变量
    /// `BAMBOO_ISLAND_DEAD_SECONDS` 在运行时盖过它。
    ///
    /// The dead-island timeout under the hybrid drive (advanced, default 30
    /// s). `BAMBOO_ISLAND_DEAD_SECONDS` overrides it at run time.
    pub island_dead_timeout: Duration,
    /// 全局日志级别（error/warn/info/debug/trace），缺省 info。`RUST_LOG` 优先。
    ///
    /// Global log level (error/warn/info/debug/trace), default info.
    /// `RUST_LOG` takes priority.
    pub log_level: String,
    /// `logs/latest.log` 的级别（高级项），缺省空，表示跟 `log_level` 一样。
    ///
    /// Level of `logs/latest.log` (advanced); default empty, meaning the same
    /// as `log_level`.
    pub log_file_level: String,
    /// 追加到级别上的 `EnvFilter` 指令（高级项，按模块细调），缺省空。
    ///
    /// Extra `EnvFilter` directives appended to the level (advanced,
    /// per-module tuning), default empty.
    pub log_filter: String,
    /// 文件里手写了的高级项，写回时保留。
    ///
    /// The advanced keys the file sets by hand, kept on write-back.
    pub written_advanced: WrittenAdvanced,
    /// 文件里不认识的项，写回时保留。 / Entries the file has that Bamboo does not know, kept.
    pub unknown: UnknownEntries,
}

impl Default for BambooConfig {
    /// 缺省就是性能优先的值（用户 2026-12-01 定的准则）：玩家体感差距不大的不一致可以
    /// 接受。和官方的差别见 README「缺省是性能优先」。
    ///
    /// The defaults are the performance values (user decision, 2026-12-01):
    /// differences players hardly notice are accepted. README lists what
    /// differs from vanilla.
    fn default() -> Self {
        let defaults = ServerConfig::default();
        Self {
            public_address: String::new(),
            pre_play_timeout: defaults.pre_play_timeout,
            max_pre_play_connections: defaults.max_pre_play_connections,
            keep_alive_interval: defaults.keep_alive_interval,
            forwarding: defaults.forwarding,
            forwarding_secret: defaults.forwarding_secret,
            backup_interval_hours: 24,
            backup_keep: 3,
            auth_connect_timeout: defaults.auth_connect_timeout,
            auth_read_timeout: defaults.auth_read_timeout,
            // 0 = 自动，按核数算，见 `recommended_entity_threads`。
            // 0 = automatic, by core count; see `recommended_entity_threads`.
            entity_threads: 0,
            max_entity_collisions: 8,
            mob_throttle_distance: 32,
            mob_sleep_distance: 64,
            mob_wakeups_scale: 1,
            mob_pathfinding_phase: true,
            // 0 = 65536 个节点。
            // 0 = 65536 nodes.
            mob_pathfinding_budget: 0,
            mob_pathfinding_fail_cooldown: true,
            villager_lobotomize: true,
            villager_lobotomize_interval: 100,
            villager_lobotomize_wait_trade_lock: true,
            villager_sleep_brain_interval: 5,
            redstone_cache: false,
            chunk_worker_threads: 0,
            director_mode: defaults.director_mode,
            worldgen_cache: defaults.worldgen_cache,
            spawn_per_player_cap: defaults.spawn_per_player_cap,
            deliveries_per_tick: defaults.mail_budget.deliveries,
            reclaims_per_tick: defaults.mail_budget.reclaims,
            // 文件里的缺省不跟环境变量走：环境变量只在运行时盖过，不能被写回文件。
            // The file default ignores the environment: the variable only
            // overrides at run time and must never be written back.
            island_threads: recommended_island_threads(),
            islands: DEFAULT_ISLANDS,
            island_dead_timeout: Duration::from_secs(DEFAULT_ISLAND_DEAD_SECONDS),
            log_level: "info".to_owned(),
            log_file_level: String::new(),
            log_filter: String::new(),
            written_advanced: WrittenAdvanced::default(),
            unknown: UnknownEntries::default(),
        }
    }
}

impl BambooConfig {
    /// 把这些项放进运行时的 [`ServerConfig`]。`entity_threads = 0` 换成这台机器的自动值、
    /// `1` 换成串行驱动；岛的三项先看环境变量（对拍、探针整进程切精确模式用）。
    ///
    /// Put these settings into the runtime [`ServerConfig`].
    /// `entity_threads = 0` becomes this machine's automatic count and `1` the
    /// serial driver; the three island keys yield to their environment
    /// variables (oracles and probes put a whole process in exact mode).
    pub fn apply_to(&self, config: &mut ServerConfig) {
        config.pre_play_timeout = self.pre_play_timeout;
        config.max_pre_play_connections = self.max_pre_play_connections;
        config.keep_alive_interval = self.keep_alive_interval;
        config.forwarding = self.forwarding;
        config.forwarding_secret = self.forwarding_secret.clone();
        config.backup_interval = Duration::from_secs(self.backup_interval_hours as u64 * 3600);
        config.backup_keep = self.backup_keep;
        config.auth_connect_timeout = self.auth_connect_timeout;
        config.auth_read_timeout = self.auth_read_timeout;
        config.entity_threads = self.resolved_entity_threads();
        config.max_entity_collisions = self.max_entity_collisions;
        config.mob_throttle_distance = self.mob_throttle_distance;
        config.mob_sleep_distance = self.mob_sleep_distance;
        config.mob_wakeups_scale = self.mob_wakeups_scale;
        config.mob_pathfinding_phase = self.mob_pathfinding_phase;
        config.mob_pathfinding_budget = self.mob_pathfinding_budget;
        config.mob_pathfinding_fail_cooldown = self.mob_pathfinding_fail_cooldown;
        config.villager_lobotomize = self.villager_lobotomize;
        config.villager_lobotomize_interval = self.villager_lobotomize_interval;
        config.villager_lobotomize_wait_trade_lock = self.villager_lobotomize_wait_trade_lock;
        config.villager_sleep_brain_interval = self.villager_sleep_brain_interval;
        config.redstone_cache = self.redstone_cache;
        config.chunk_worker_threads = self.chunk_worker_threads;
        config.director_mode = self.director_mode;
        config.worldgen_cache = self.worldgen_cache;
        config.spawn_per_player_cap = self.spawn_per_player_cap;
        config.mail_budget = MailBudget {
            deliveries: self.deliveries_per_tick,
            reclaims: self.reclaims_per_tick,
        };
        config.island_threads = island_threads_from_env().unwrap_or(self.island_threads);
        config.islands = islands_from_env().unwrap_or(self.islands);
        config.island_dead_timeout =
            island_dead_seconds_from_env().map_or(self.island_dead_timeout, Duration::from_secs);
    }

    /// 运行时真正用的实体线程数（[`ServerConfig::entity_threads`] 的写法：0 = 串行驱动）。
    ///
    /// The entity thread count actually used, in [`ServerConfig::entity_threads`]
    /// terms (0 = the serial driver).
    pub fn resolved_entity_threads(&self) -> usize {
        match self.entity_threads {
            0 => recommended_entity_threads(),
            1 => 0,
            threads => threads.min(MAX_ENTITY_THREADS),
        }
    }

    /// 每个键在文件里的写法，按 [`VISIBLE_KEYS`]、[`ADVANCED_KEYS`] 的顺序。
    ///
    /// Every key as the file spells it, in [`VISIBLE_KEYS`] then
    /// [`ADVANCED_KEYS`] order.
    fn entries(&self) -> Vec<(&'static str, String)> {
        let forwarding = match self.forwarding {
            ForwardingMode::Off => "off",
            ForwardingMode::Legacy => "legacy",
            ForwardingMode::Modern => "modern",
        };
        vec![
            ("entity_threads", self.entity_threads.to_string()),
            (
                "max_entity_collisions",
                self.max_entity_collisions.to_string(),
            ),
            (
                "mob_throttle_distance",
                self.mob_throttle_distance.to_string(),
            ),
            ("mob_sleep_distance", self.mob_sleep_distance.to_string()),
            (
                "chunk_worker_threads",
                self.chunk_worker_threads.to_string(),
            ),
            (
                "spawn_per_player_cap",
                self.spawn_per_player_cap.to_string(),
            ),
            ("public_address", toml_string(&self.public_address)),
            (
                "pre_play_timeout_seconds",
                self.pre_play_timeout.as_secs().to_string(),
            ),
            (
                "max_pre_play_connections",
                self.max_pre_play_connections.to_string(),
            ),
            (
                "keep_alive_seconds",
                self.keep_alive_interval.as_secs().to_string(),
            ),
            ("forwarding", toml_string(forwarding)),
            ("forwarding_secret", toml_string(&self.forwarding_secret)),
            (
                "backup_interval_hours",
                self.backup_interval_hours.to_string(),
            ),
            ("backup_keep", self.backup_keep.to_string()),
            ("log_level", toml_string(&self.log_level)),
            ("mob_wakeups_scale", self.mob_wakeups_scale.to_string()),
            (
                "mob_pathfinding_phase",
                self.mob_pathfinding_phase.to_string(),
            ),
            (
                "mob_pathfinding_budget",
                self.mob_pathfinding_budget.to_string(),
            ),
            (
                "mob_pathfinding_fail_cooldown",
                self.mob_pathfinding_fail_cooldown.to_string(),
            ),
            ("villager_lobotomize", self.villager_lobotomize.to_string()),
            (
                "villager_lobotomize_interval",
                self.villager_lobotomize_interval.to_string(),
            ),
            (
                "villager_lobotomize_wait_trade_lock",
                self.villager_lobotomize_wait_trade_lock.to_string(),
            ),
            (
                "villager_sleep_brain_interval",
                self.villager_sleep_brain_interval.to_string(),
            ),
            ("redstone_cache", self.redstone_cache.to_string()),
            ("island_threads", self.island_threads.to_string()),
            ("islands", self.islands.to_string()),
            (
                "island_dead_seconds",
                self.island_dead_timeout.as_secs().to_string(),
            ),
            ("director_mode", toml_string(self.director_mode.name())),
            ("deliveries_per_tick", self.deliveries_per_tick.to_string()),
            ("reclaims_per_tick", self.reclaims_per_tick.to_string()),
            (
                "worldgen_terrain_cache_mb",
                self.worldgen_cache.terrain_mb.to_string(),
            ),
            (
                "worldgen_feature_cache_mb",
                self.worldgen_cache.feature_mb.to_string(),
            ),
            (
                "worldgen_cache_idle_seconds",
                self.worldgen_cache.idle_seconds.to_string(),
            ),
            (
                "auth_connect_timeout_seconds",
                self.auth_connect_timeout.as_secs().to_string(),
            ),
            (
                "auth_read_timeout_seconds",
                self.auth_read_timeout.as_secs().to_string(),
            ),
            ("log_file_level", toml_string(&self.log_file_level)),
            ("log_filter", toml_string(&self.log_filter)),
        ]
    }

    /// 要写进文件的高级项：文件里手写了的，加上和缺省值不同的（代码里改过的）。
    ///
    /// The advanced keys to write: those the file sets by hand plus those that
    /// differ from the default (changed in code).
    fn advanced_to_write(&self) -> Vec<(&'static str, String)> {
        let defaults: BTreeMap<&str, String> = Self::default().entries().into_iter().collect();
        self.entries()
            .into_iter()
            .filter(|(key, value)| {
                ADVANCED_KEYS.contains(key)
                    && (self.written_advanced.contains(key) || defaults.get(key) != Some(value))
            })
            .collect()
    }

    /// 写成 `bamboo.toml`：保留可见的几项每一项一段中文说明；高级项只在文件里手写过
    /// （或代码里改过）时才写，排在最后。
    ///
    /// Render `bamboo.toml`: each visible key with a short Chinese note; the
    /// advanced keys only when the file set them by hand (or code changed
    /// them), at the end.
    fn to_toml(&self) -> String {
        let value: BTreeMap<&str, String> = self.entries().into_iter().collect();
        let mut out = format!(
            concat!(
                "# Bamboo 服务端自己的配置（官方 server.properties 里的项不在这里）。\n",
                "# 缺省是性能优先：远处的生物降频、休眠，推挤有上限，实体并行算；和官方的差别见 README。\n",
                "# 改完要重启服务端才生效；值非法时只把那一项换成缺省值并记一条警告。\n",
                "\n",
                "# ---- 性能 ----\n",
                "\n",
                "# 实体并行线程数：0 = 自动（缺省，CPU 逻辑核数的一半，最多 8 条）；\n",
                "# 1 = 不并行，生物一个一个算，和官方逐位一致；2 以上 = 用这么多条线程。\n",
                "entity_threads = {}\n",
                "\n",
                "# 每只生物每刻最多被推挤几次，缺省 8（和 Paper 一样）：挤成一团的生物散开得慢一点，\n",
                "# 挤压伤害照旧。0 = 不限（和官方一样，刷怪塔里挤着很多生物时会很卡）。\n",
                "max_entity_collisions = {}\n",
                "\n",
                "# 生物降频距离，单位格，缺省 32：离最近的玩家超过这么远，生物每 2-4 刻才想一次\n",
                "# 下一步做什么，反应慢 0.1-0.2 秒，走路和物理照常。0 = 不降频。\n",
                "mob_throttle_distance = {}\n",
                "\n",
                "# 生物休眠距离，单位格，缺省 64：离最近的玩家超过这么远，生物基本不动，每秒才完整\n",
                "# 活动一次；靠生物自己走进陷阱的远处刷怪塔会变慢。0 = 不休眠。\n",
                "mob_sleep_distance = {}\n",
                "\n",
                "# 区块生成线程数：0 = 自动（缺省，真实地形用 CPU 逻辑核数减一，至少 2 条；超平坦不用）；\n",
                "# 1 以上 = 用这么多条线程。区块内容一样，只有到达的时刻可能不同。\n",
                "chunk_worker_threads = {}\n",
                "\n",
                "# 自然刷怪按玩家算上限（缺省 true）：每名玩家附近的同类生物不超过官方上限；\n",
                "# false = 只剩官方的全局上限（maxInstancesPerChunk * 刷怪区块数 / 289）。\n",
                "spawn_per_player_cap = {}\n",
                "\n",
                "# ---- 连接 ----\n",
                "\n",
                "# 朋友连接用的地址：域名或公网 IP，可以带端口，例如 \"mc.example.com:25565\"。只给管理界面\n",
                "# 显示和复制，不影响监听，改了不用重启；缺省留空，界面上显示局域网地址。\n",
                "public_address = {}\n",
                "\n",
                "# 一个连接从握手到进入游戏的总时长，单位秒，缺省 30。\n",
                "pre_play_timeout_seconds = {}\n",
                "\n",
                "# 同时处于握手、登录、配置阶段的连接上限，超出的连接直接丢弃，缺省 1024。\n",
                "max_pre_play_connections = {}\n",
                "\n",
                "# 发送心跳的间隔，单位秒，缺省 15；必须小于客户端的 30 秒读取时限。\n",
                "keep_alive_seconds = {}\n",
                "\n",
                "# ---- 代理转发 ----\n",
                "\n",
                "# 代理转发的模式：off（缺省）/ legacy（BungeeCord）/ modern（Velocity）。\n",
                "forwarding = {}\n",
                "\n",
                "# Velocity 现代转发的签名密钥，和代理 forwarding.secret 的内容相同，缺省留空。\n",
                "forwarding_secret = {}\n",
                "\n",
                "# ---- 自动备份 ----\n",
                "\n",
                "# 开服时每隔几小时自动备份一次世界，存在 backups 文件夹，缺省 24；0 = 不自动备份。\n",
                "# 上次备份之后没有玩家进过服就不备份；磁盘空间不够时跳过。\n",
                "backup_interval_hours = {}\n",
                "\n",
                "# 最多留几份自动备份，缺省 3，多的从最旧的删起；手动备份不会被删。\n",
                "backup_keep = {}\n",
                "\n",
                "# ---- 日志 ----\n",
                "\n",
                "# 控制台和 logs/latest.log 的日志级别：error / warn / info / debug / trace，缺省 info。\n",
                "# RUST_LOG 环境变量设了就盖过这里。\n",
                "log_level = {}\n",
            ),
            value["entity_threads"],
            value["max_entity_collisions"],
            value["mob_throttle_distance"],
            value["mob_sleep_distance"],
            value["chunk_worker_threads"],
            value["spawn_per_player_cap"],
            value["public_address"],
            value["pre_play_timeout_seconds"],
            value["max_pre_play_connections"],
            value["keep_alive_seconds"],
            value["forwarding"],
            value["forwarding_secret"],
            value["backup_interval_hours"],
            value["backup_keep"],
            value["log_level"],
        );
        let advanced = self.advanced_to_write();
        if !advanced.is_empty() {
            out.push_str(concat!(
                "\n",
                "# ---- 高级项 ----\n",
                "\n",
                "# 下面是文件里手写的排查用项，界面里没有；删掉一行就回到缺省值。\n",
                "# 键名和缺省值见 docs/configuration.md 的「排查用的高级项」。\n",
            ));
            for (key, text) in advanced {
                out.push_str(&format!("{key} = {text}\n"));
            }
        }
        // 排在最后：里面可能有 `[表]`，它后面的键都算那张表的。
        // Last, because a `[table]` in here would swallow every key after it.
        if !self.unknown.0.is_empty() {
            out.push_str(concat!(
                "\n",
                "# ---- 不认识的项 ----\n",
                "\n",
                "# Bamboo 不认识下面的项，它们没有起作用：键名多半写错了，改对名字，或者删掉。\n",
            ));
            out.push_str(&self.unknown.0.to_string());
        }
        out
    }

    /// 从解析好的 TOML 表格逐键取值。语法已经检查过，坏的单个键只回落自己；代理转发不能
    /// 这样回落，已经由 [`read_forwarding`] 单独读好。
    ///
    /// Read each key from the parsed table. The syntax is already checked and a bad key falls
    /// back alone, except proxy forwarding, which [`read_forwarding`] has read beforehand.
    fn from_table(table: &Table, file: &Path, forwarding: ForwardingMode) -> Self {
        let defaults = Self::default();
        let seconds = |key: &str, default: Duration| -> Duration {
            let used = integer(table, key, file, default.as_secs() as usize, 1, 3600);
            Duration::from_secs(used as u64)
        };
        let director_default = defaults.director_mode.name();
        let director_mode = {
            let value = string(table, "director_mode", file, director_default);
            DirectorMode::parse(&value).unwrap_or_else(|| {
                warn!(other = %value, file = %file.display(), key = "director_mode", used = director_default, "invalid Bamboo config value, using default");
                defaults.director_mode
            })
        };
        let unknown = UnknownEntries(
            table
                .iter()
                .filter(|(key, _)| {
                    !VISIBLE_KEYS.contains(&key.as_str()) && !ADVANCED_KEYS.contains(&key.as_str())
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        let written_advanced = WrittenAdvanced(
            ADVANCED_KEYS
                .iter()
                .copied()
                .filter(|key| table.contains_key(*key))
                .collect(),
        );
        Self {
            pre_play_timeout: seconds("pre_play_timeout_seconds", defaults.pre_play_timeout),
            max_pre_play_connections: integer(
                table,
                "max_pre_play_connections",
                file,
                defaults.max_pre_play_connections,
                1,
                usize::MAX,
            ),
            keep_alive_interval: Duration::from_secs(integer(
                table,
                "keep_alive_seconds",
                file,
                defaults.keep_alive_interval.as_secs() as usize,
                1,
                29,
            ) as u64),
            public_address: string(table, "public_address", file, ""),
            forwarding,
            forwarding_secret: string(table, "forwarding_secret", file, ""),
            backup_interval_hours: integer(
                table,
                "backup_interval_hours",
                file,
                defaults.backup_interval_hours,
                0,
                MAX_BACKUP_INTERVAL_HOURS,
            ),
            backup_keep: integer(
                table,
                "backup_keep",
                file,
                defaults.backup_keep,
                1,
                MAX_BACKUP_KEEP,
            ),
            auth_connect_timeout: seconds(
                "auth_connect_timeout_seconds",
                defaults.auth_connect_timeout,
            ),
            auth_read_timeout: seconds("auth_read_timeout_seconds", defaults.auth_read_timeout),
            entity_threads: integer(
                table,
                "entity_threads",
                file,
                defaults.entity_threads,
                0,
                MAX_ENTITY_THREADS,
            ),
            max_entity_collisions: integer(
                table,
                "max_entity_collisions",
                file,
                defaults.max_entity_collisions,
                0,
                MAX_ENTITY_COLLISIONS,
            ),
            mob_throttle_distance: integer(
                table,
                "mob_throttle_distance",
                file,
                defaults.mob_throttle_distance as usize,
                0,
                MAX_MOB_DISTANCE,
            ) as i32,
            mob_sleep_distance: integer(
                table,
                "mob_sleep_distance",
                file,
                defaults.mob_sleep_distance as usize,
                0,
                MAX_MOB_DISTANCE,
            ) as i32,
            mob_wakeups_scale: integer(
                table,
                "mob_wakeups_scale",
                file,
                defaults.mob_wakeups_scale,
                0,
                MAX_MOB_WAKEUPS_SCALE,
            ),
            mob_pathfinding_phase: boolean(
                table,
                "mob_pathfinding_phase",
                file,
                defaults.mob_pathfinding_phase,
            ),
            mob_pathfinding_budget: integer(
                table,
                "mob_pathfinding_budget",
                file,
                defaults.mob_pathfinding_budget as usize,
                0,
                MAX_PATHFINDING_BUDGET as usize,
            ) as u32,
            mob_pathfinding_fail_cooldown: boolean(
                table,
                "mob_pathfinding_fail_cooldown",
                file,
                defaults.mob_pathfinding_fail_cooldown,
            ),
            villager_lobotomize: boolean(
                table,
                "villager_lobotomize",
                file,
                defaults.villager_lobotomize,
            ),
            villager_lobotomize_interval: integer(
                table,
                "villager_lobotomize_interval",
                file,
                defaults.villager_lobotomize_interval as usize,
                1,
                MAX_VILLAGER_BRAIN_INTERVAL as usize,
            ) as i32,
            villager_lobotomize_wait_trade_lock: boolean(
                table,
                "villager_lobotomize_wait_trade_lock",
                file,
                defaults.villager_lobotomize_wait_trade_lock,
            ),
            villager_sleep_brain_interval: integer(
                table,
                "villager_sleep_brain_interval",
                file,
                defaults.villager_sleep_brain_interval as usize,
                0,
                MAX_VILLAGER_BRAIN_INTERVAL as usize,
            ) as i32,
            redstone_cache: boolean(table, "redstone_cache", file, defaults.redstone_cache),
            chunk_worker_threads: integer(
                table,
                "chunk_worker_threads",
                file,
                defaults.chunk_worker_threads,
                0,
                MAX_CHUNK_WORKER_THREADS,
            ),
            director_mode,
            worldgen_cache: worldgen_cache_from_table(table, file, defaults.worldgen_cache),
            spawn_per_player_cap: boolean(
                table,
                "spawn_per_player_cap",
                file,
                defaults.spawn_per_player_cap,
            ),
            deliveries_per_tick: integer(
                table,
                "deliveries_per_tick",
                file,
                defaults.deliveries_per_tick,
                0,
                MAX_MAIL_BUDGET,
            ),
            reclaims_per_tick: integer(
                table,
                "reclaims_per_tick",
                file,
                defaults.reclaims_per_tick,
                0,
                MAX_MAIL_BUDGET,
            ),
            island_threads: integer(
                table,
                "island_threads",
                file,
                defaults.island_threads,
                0,
                MAX_ISLAND_THREADS,
            ),
            islands: boolean(table, "islands", file, defaults.islands),
            island_dead_timeout: Duration::from_secs(integer(
                table,
                "island_dead_seconds",
                file,
                defaults.island_dead_timeout.as_secs() as usize,
                MIN_ISLAND_DEAD_SECONDS as usize,
                MAX_ISLAND_DEAD_SECONDS as usize,
            ) as u64),
            log_level: read_log_level(table, "log_level", file, "info"),
            log_file_level: read_log_level(table, "log_file_level", file, ""),
            log_filter: string(table, "log_filter", file, ""),
            written_advanced,
            unknown,
        }
    }
}

/// 老版本写出的文件：去掉值等于老版本缺省值的键，让它们取现在的缺省（性能值）。
///
/// 老版本每次启动都把全部键连同缺省值写回文件，用户没碰过的项也一行不少，分不出是
/// 自己选的还是程序写的。按「性能优先」的准则，值等于老版本缺省值的一律当成没写；
/// 和老缺省不同的值是用户自己改的，照留。只认老版本的第一行注释，新版本写出的文件和
/// 用户手写的文件都不碰。返回去掉的键。
///
/// A file written by an older version: drop the keys whose value equals that
/// version's default so they take today's defaults (the performance values).
/// Older versions wrote every key with its default on every start, so a value
/// the user chose cannot be told from one the program wrote. Following the
/// performance-first rule, a value equal to an old default counts as unset;
/// a value that differs was changed by the user and stays. Only the old first
/// comment line triggers this; files written by this version or by hand are
/// left alone. Returns the dropped keys.
fn forget_old_defaults(table: &mut Table) -> Vec<String> {
    use OldDefault::{Flag, Int, Text};
    let cache = WorldgenCacheSettings::default();
    // 11-17 那一天岛线程的缺省是 1，之后是按核数算的值；director_mode 11-28 那一天缺省
    // 是 tick，之后是 thread。
    // Island threads defaulted to 1 for a day (11-17), then to the core-based
    // value; director_mode defaulted to tick for a day (11-28), then thread.
    let old = [
        ("pre_play_timeout_seconds", Int(vec![30])),
        ("max_pre_play_connections", Int(vec![1024])),
        ("keep_alive_seconds", Int(vec![15])),
        ("forwarding", Text(&["off"])),
        ("forwarding_secret", Text(&[""])),
        ("auth_connect_timeout_seconds", Int(vec![5])),
        ("auth_read_timeout_seconds", Int(vec![5])),
        ("entity_threads", Int(vec![0])),
        ("max_entity_collisions", Int(vec![0])),
        ("mob_throttle_distance", Int(vec![0])),
        ("mob_sleep_distance", Int(vec![0])),
        ("mob_wakeups_scale", Int(vec![1])),
        ("mob_pathfinding_phase", Flag(false)),
        ("mob_pathfinding_budget", Int(vec![0])),
        ("mob_pathfinding_fail_cooldown", Flag(false)),
        ("villager_lobotomize", Flag(false)),
        ("villager_lobotomize_interval", Int(vec![100])),
        ("villager_lobotomize_wait_trade_lock", Flag(true)),
        ("villager_sleep_brain_interval", Int(vec![0])),
        ("redstone_cache", Flag(false)),
        ("chunk_worker_threads", Int(vec![0])),
        ("director_mode", Text(&["thread", "tick"])),
        ("worldgen_terrain_cache_mb", Int(vec![128])),
        (
            "worldgen_feature_cache_mb",
            Int(vec![cache.feature_mb as i64]),
        ),
        (
            "worldgen_cache_idle_seconds",
            Int(vec![cache.idle_seconds as i64]),
        ),
        ("spawn_per_player_cap", Flag(true)),
        ("deliveries_per_tick", Int(vec![64])),
        ("reclaims_per_tick", Int(vec![64])),
        (
            "island_threads",
            Int(vec![1, recommended_island_threads() as i64]),
        ),
        ("islands", Flag(true)),
        ("island_dead_seconds", Int(vec![30])),
        ("log_level", Text(&["info"])),
        ("log_file_level", Text(&[""])),
        ("log_filter", Text(&[""])),
    ];
    let mut dropped = Vec::new();
    for (key, default) in &old {
        if table.get(*key).is_some_and(|value| default.matches(value)) {
            table.remove(*key);
            dropped.push((*key).to_owned());
        }
    }
    dropped
}

/// 老版本写进文件的缺省值（可能有几种，见 [`forget_old_defaults`]）。
///
/// A default an older version wrote to the file (possibly several, see
/// [`forget_old_defaults`]).
enum OldDefault {
    Int(Vec<i64>),
    Text(&'static [&'static str]),
    Flag(bool),
}

impl OldDefault {
    fn matches(&self, value: &Value) -> bool {
        match self {
            Self::Int(values) => value.as_integer().is_some_and(|v| values.contains(&v)),
            Self::Text(values) => value.as_str().is_some_and(|v| values.contains(&v)),
            Self::Flag(expected) => value.as_bool() == Some(*expected),
        }
    }
}

/// 用 TOML 的基本字符串写出，转义引号和反斜杠。
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn string(table: &Table, key: &str, file: &Path, default: &str) -> String {
    match table.get(key) {
        None => default.to_owned(),
        Some(Value::String(value)) => value.clone(),
        Some(value) => {
            let original = if source::is_secret(key) {
                "(hidden)".to_owned()
            } else {
                value.to_string()
            };
            warn!(key, original, file = %file.display(), used = default, "invalid Bamboo config value, using default");
            default.to_owned()
        }
    }
}

/// 改 `white-list` 之前的版本（0.1.0-beta.1 及更早）把官方缺省 `white-list=true` 写进每一份
/// `server.properties`，却从来不读它。照字面执行会把玩家全挡在门外，所以名单是空的老目录
/// 改成关；认法是 `bamboo.toml` 在、但还没有这一版才有的备份键。新版本写回之后就有了，
/// 只迁移一次，之后严格照文件执行。官方迁过来的目录没有 `bamboo.toml`，也照字面执行。
///
/// Versions up to 0.1.0-beta.1 wrote vanilla's `white-list=true` into every
/// `server.properties` without ever reading it. Taking it literally would lock everyone
/// out, so an old directory with an empty list turns it off once. Such a directory has a
/// `bamboo.toml` without the backup key introduced alongside this change.
fn migrate_unused_whitelist(directory: &Path, files: &mut ConfigFiles) {
    if !files.official.white_list {
        return;
    }
    let old = fs::read_to_string(directory.join(BAMBOO_FILE))
        .ok()
        .and_then(|text| text.parse::<Table>().ok())
        .is_some_and(|table| !table.contains_key("backup_interval_hours"));
    if old && crate::lists::whitelist_is_empty(directory) {
        files.official.white_list = false;
        warn!(
            "white-list=true was written by an older Bamboo that never applied it, and whitelist.json is empty; turning it off. Use /whitelist on to enable it"
        );
    }
}

/// 日志级别的键只认五个级别（和缺省值本身），别的（含拼错）回落到缺省并记一条警告。
///
/// A log-level key accepts only the five levels (and its own default); anything
/// else (including a typo) falls back to the default with a warning.
fn read_log_level(table: &Table, key: &str, file: &Path, default: &str) -> String {
    let value = string(table, key, file, default);
    if value == default || LOG_LEVELS.contains(&value.as_str()) {
        return value;
    }
    warn!(key, original = %value, file = %file.display(), used = default, "invalid Bamboo config value, using default");
    default.to_owned()
}

fn boolean(table: &Table, key: &str, file: &Path, default: bool) -> bool {
    match table.get(key) {
        None => default,
        Some(Value::Boolean(value)) => *value,
        Some(value) => {
            warn!(key, original = %value, file = %file.display(), used = default, "invalid Bamboo config value, using default");
            default
        }
    }
}

/// 世界生成缓存的三个键；坏的单个键只回落自己。
/// The three worldgen cache keys; a bad key only falls back itself.
fn worldgen_cache_from_table(
    table: &Table,
    file: &Path,
    defaults: WorldgenCacheSettings,
) -> WorldgenCacheSettings {
    use mc_bamboo_game::worldgen_cache::{
        MAX_FEATURE_CACHE_MB, MAX_IDLE_SECONDS, MAX_TERRAIN_CACHE_MB,
    };
    WorldgenCacheSettings {
        terrain_mb: integer(
            table,
            "worldgen_terrain_cache_mb",
            file,
            defaults.terrain_mb,
            0,
            MAX_TERRAIN_CACHE_MB,
        ),
        feature_mb: integer(
            table,
            "worldgen_feature_cache_mb",
            file,
            defaults.feature_mb,
            0,
            MAX_FEATURE_CACHE_MB,
        ),
        idle_seconds: integer(
            table,
            "worldgen_cache_idle_seconds",
            file,
            defaults.idle_seconds as usize,
            0,
            MAX_IDLE_SECONDS as usize,
        ) as u64,
    }
}

fn integer(table: &Table, key: &str, file: &Path, default: usize, min: usize, max: usize) -> usize {
    match table.get(key) {
        None => default,
        Some(value) => match value.as_integer().and_then(|v| usize::try_from(v).ok()) {
            Some(v) if (min..=max).contains(&v) => v,
            _ => {
                warn!(key, original = %value, file = %file.display(), used = default, "invalid Bamboo config value, using default");
                default
            }
        },
    }
}

/// 官方 `server.properties` 的键值对。已实现的键有强类型的值，其余原样保留。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialConfig {
    /// 服务器列表里的介绍文字。
    pub motd: String,
    /// 同时在线的玩家上限。
    pub max_players: u32,
    /// 服务端视距。
    pub view_distance: u8,
    /// 要不要做正版验证。
    pub online_mode: bool,
    /// 问 session server 时带上客户端的 IP。
    pub prevent_proxy_connections: bool,
    /// 正版聊天必须带 Mojang 签过的公钥。
    pub enforce_secure_profile: bool,
    /// 登录之后启用压缩的阈值，小于 0 表示关闭。
    pub compression_threshold: i32,
    /// 控制台命令反馈要不要广播给在线 OP（`broadcast-console-to-ops`）。
    pub broadcast_console_to_ops: bool,
    /// 监听地址，空字符串表示监听所有网卡。
    pub server_ip: String,
    /// 监听端口。
    pub server_port: u16,
    /// 世界名字。服务器目录 + 这个名字就是世界目录。
    pub level_name: String,
    /// `level-seed` 原文。空串表示随机种子；数字或字符串按官方 `WorldOptions.parseSeed` 解析。
    pub level_seed: String,
    /// `level-type` 原文，例如 `minecraft:normal`。
    pub level_type: String,
    /// `generator-settings` 原文（flat 预设的 JSON）。
    pub generator_settings: String,
    /// 控制新区块的结构生成与放置（普通与超平坦）。
    ///
    /// Controls structure generation and placement in new chunks (noise and flat).
    pub generate_structures: bool,
    /// `difficulty`：每次启动都盖过存档里的难度（官方 `forceDifficulty`）。
    ///
    /// `difficulty`: overrides the saved difficulty on every start (official `forceDifficulty`).
    pub difficulty: Difficulty,
    /// `gamemode`：默认游戏模式，每次启动都盖过存档里的。
    ///
    /// `gamemode`: the default game mode; overrides the saved one on every start.
    pub game_mode: GameMode,
    /// `force-gamemode`：进服时一律用默认游戏模式。
    ///
    /// `force-gamemode`: joining players always get the default game mode.
    pub force_game_mode: bool,
    /// `hardcore`：只对全新世界生效。
    ///
    /// `hardcore`: only applies to a brand-new world.
    pub hardcore: bool,
    /// `spawn-protection`：出生点保护半径，小于等于 0 关闭。
    ///
    /// `spawn-protection`: the protected radius around the spawn; 0 or less is off.
    pub spawn_protection: i32,
    /// `allow-flight`：不踢悬空太久的玩家。
    ///
    /// `allow-flight`: do not kick players that float for too long.
    pub allow_flight: bool,
    /// `player-idle-timeout`：挂机踢出的分钟数，0 关闭。`/setidletimeout` 会写回这一项。
    ///
    /// `player-idle-timeout`: minutes before an idle kick, 0 is off. `/setidletimeout`
    /// writes it back.
    pub player_idle_timeout: i32,
    /// 空服暂停延迟。
    /// Delay before an empty server pauses.
    pub pause_when_empty_seconds: i32,
    /// `enforce-whitelist`：白名单变动后踢掉不在名单上的在线玩家。
    ///
    /// `enforce-whitelist`: kick online players that are no longer whitelisted.
    pub enforce_whitelist: bool,
    /// `white-list`：开服时白名单开不开。`/whitelist on|off` 会写回这一项。
    ///
    /// `white-list`: whether the whitelist is on at start-up; `/whitelist on|off` writes it back.
    pub white_list: bool,
    /// `op-permission-level`：`/op` 给的权限等级，0 到 4。
    ///
    /// `op-permission-level`: the level granted by `/op`, 0 to 4.
    pub op_permission_level: u8,
    /// 单个主控刻超过期限后允许的毫秒数，非正值关闭。
    ///
    /// Milliseconds a master tick may overrun its deadline. Nonpositive values disable the watchdog.
    pub max_tick_time: i64,
    /// 远程控制台命令是否通知在线管理员。
    ///
    /// Whether remote console commands inform online operators.
    pub broadcast_rcon_to_ops: bool,
    /// 加载函数时可用的命令权限等级。
    ///
    /// Permission level used when compiling functions.
    pub function_permission_level: u8,
    /// 实体跟踪距离的百分比。
    ///
    /// Percentage of the entity tracking range.
    pub entity_broadcast_range_percentage: i32,
    /// 登录包和玩家模拟票的距离（区块）。
    ///
    /// Distance in chunks for the login packet and player simulation tickets.
    pub simulation_distance: i32,
    /// `enable-status`：关掉后不回应服务器列表请求。
    ///
    /// `enable-status`: when off, server list requests get no reply.
    pub enable_status: bool,
    /// 平滑入站包速率上限，非正值关闭。
    ///
    /// Maximum smoothed incoming packet rate. Nonpositive values disable the limit.
    pub rate_limit: i32,
    /// 远程控制台密码；空值关闭监听。
    ///
    /// Remote console password; an empty password disables the listener.
    pub rcon_password: String,
    /// 远程控制台的监听端口。
    ///
    /// Remote console listener port.
    pub rcon_port: i32,
    /// 启用远程控制台。
    ///
    /// Enable the remote console.
    pub enable_rcon: bool,
    /// 查询监听的 UDP 端口。
    ///
    /// UDP port for the query listener.
    pub query_port: i32,
    /// 启用查询监听。
    ///
    /// Enable the query listener.
    pub enable_query: bool,
    /// 是否开放管理接口。 / Enable management.
    pub management_enabled: bool,
    /// 管理接口设置。 / Management settings.
    pub management: crate::ManagementConfig,
    /// 连接日志是否显示对端地址。
    ///
    /// Whether connection logs show the peer address.
    pub log_ips: bool,
    /// 是否接受转移握手。
    ///
    /// Whether to accept transfer handshakes.
    pub accepts_transfers: bool,
    /// `chat-spam-threshold-seconds`：聊天刷屏阈值的秒数。
    ///
    /// `chat-spam-threshold-seconds`: the chat spam threshold in seconds.
    pub chat_spam_threshold_seconds: i32,
    /// `command-spam-threshold-seconds`：命令刷屏阈值的秒数。
    ///
    /// `command-spam-threshold-seconds`: the command spam threshold in seconds.
    pub command_spam_threshold_seconds: i32,
    /// `max-world-size`：世界边界的绝对最大值，读进来就夹到 1..=29999984（官方
    /// `DedicatedServerProperties` 的 `Mth.clamp`），写回夹过的值。
    ///
    /// `max-world-size`: the world border's absolute maximum, clamped to 1..=29999984 on
    /// read (`Mth.clamp` in vanilla `DedicatedServerProperties`) and written back clamped.
    pub max_world_size: i32,
    /// `max-chained-neighbor-updates`：一串邻居更新最多排多少条，负数不限。
    ///
    /// `max-chained-neighbor-updates`: how many updates one neighbor-update chain may
    /// queue; negative means no limit.
    pub max_chained_neighbor_updates: i32,
    /// `initial-enabled-packs`：新世界先选的数据包，逗号分隔，原文保留。
    ///
    /// `initial-enabled-packs`: the packs a new world selects first, comma separated, kept
    /// as written.
    pub initial_enabled_packs: String,
    /// `initial-disabled-packs`：新世界不自动加的数据包，逗号分隔，原文保留。
    ///
    /// `initial-disabled-packs`: the packs a new world does not add automatically, comma
    /// separated, kept as written.
    pub initial_disabled_packs: String,
    /// `region-file-compression`：`deflate` / `none`（`lz4` 写不了，退回 `deflate`），原文保留。
    ///
    /// `region-file-compression`: `deflate` / `none` (`lz4` cannot be written and falls back
    /// to `deflate`), kept as written.
    pub region_file_compression: String,
    /// `require-resource-pack`：拒绝服务器资源包的玩家被断开。
    ///
    /// `require-resource-pack`: players that decline the server resource pack are
    /// disconnected.
    pub require_resource_pack: bool,
    /// `resource-pack`：资源包下载地址，空串不推送。
    ///
    /// `resource-pack`: the pack's download URL; empty pushes nothing.
    pub resource_pack: String,
    /// `resource-pack-id`：资源包 UUID 原文，空串按地址算。
    ///
    /// `resource-pack-id`: the pack UUID text; empty derives it from the URL.
    pub resource_pack_id: String,
    /// `resource-pack-prompt`：提示文字的 JSON 文本组件原文。
    ///
    /// `resource-pack-prompt`: the prompt as JSON text component source.
    pub resource_pack_prompt: String,
    /// `resource-pack-sha1`：资源包的 SHA-1。
    ///
    /// `resource-pack-sha1`: the pack's SHA-1.
    pub resource_pack_sha1: String,
    /// `hide-online-players`：服务器列表不给在线玩家样本。
    ///
    /// `hide-online-players`: the server list gets no online player sample.
    pub hide_online_players: bool,
    /// `enable-code-of-conduct`：进服前给玩家看 `codeofconduct/` 里的行为准则。
    ///
    /// `enable-code-of-conduct`: show the code of conduct from `codeofconduct/` before
    /// joining.
    pub enable_code_of_conduct: bool,
    /// 开着 `enable-code-of-conduct` 时 [`read`] / [`load_or_create`] 读到的行为准则，按语言
    /// （小写）排，不写回文件。
    ///
    /// The codes of conduct [`read`] / [`load_or_create`] load while `enable-code-of-conduct`
    /// is on, keyed by lowercase language; never written back.
    pub code_of_conduct: Vec<(String, String)>,
    /// `bug-report-link`：暂停菜单「报告错误」链接，只认 http / https。
    ///
    /// `bug-report-link`: the pause menu "report bug" link; only http / https.
    pub bug_report_link: String,
    /// 未实现或未知的键，按读入顺序保存原文，写回时原样输出。
    passthrough: Vec<(String, String)>,
}

impl Default for OfficialConfig {
    fn default() -> Self {
        let mut defaults = BTreeMap::new();
        for &(key, value) in OFFICIAL_DEFAULTS {
            defaults.insert(key, value);
        }
        let get = |key: &str| defaults.get(key).copied().unwrap_or("");
        let flag = |key: &str| get(key) == "true";
        let passthrough = OFFICIAL_DEFAULTS
            .iter()
            .filter(|(key, _)| !IMPLEMENTED.contains(key))
            .map(|&(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        Self {
            motd: get("motd").to_owned(),
            max_players: get("max-players").parse().unwrap_or(20),
            view_distance: get("view-distance").parse().unwrap_or(10),
            online_mode: flag("online-mode"),
            prevent_proxy_connections: flag("prevent-proxy-connections"),
            enforce_secure_profile: flag("enforce-secure-profile"),
            compression_threshold: get("network-compression-threshold").parse().unwrap_or(256),
            broadcast_console_to_ops: flag("broadcast-console-to-ops"),
            server_ip: String::new(),
            server_port: get("server-port").parse().unwrap_or(25565),
            level_name: get("level-name").to_owned(),
            level_seed: get("level-seed").to_owned(),
            level_type: get("level-type").to_owned(),
            generator_settings: get("generator-settings").to_owned(),
            generate_structures: flag("generate-structures"),
            difficulty: DEFAULT_DIFFICULTY,
            game_mode: GameMode::Survival,
            force_game_mode: flag("force-gamemode"),
            hardcore: flag("hardcore"),
            spawn_protection: get("spawn-protection").parse().unwrap_or(16),
            allow_flight: flag("allow-flight"),
            pause_when_empty_seconds: get("pause-when-empty-seconds").parse().unwrap_or(60),
            player_idle_timeout: get("player-idle-timeout").parse().unwrap_or(0),
            enforce_whitelist: flag("enforce-whitelist"),
            white_list: flag("white-list"),
            op_permission_level: DEFAULT_OP_PERMISSION_LEVEL,
            max_tick_time: 60_000,
            broadcast_rcon_to_ops: true,
            function_permission_level: 2,
            entity_broadcast_range_percentage: 100,
            simulation_distance: 10,
            enable_status: flag("enable-status"),
            rate_limit: 0,
            rcon_password: String::new(),
            rcon_port: 25575,
            enable_rcon: false,
            query_port: 25565,
            enable_query: false,
            management_enabled: false,
            management: crate::ManagementConfig::default(),
            log_ips: flag("log-ips"),
            accepts_transfers: flag("accepts-transfers"),
            chat_spam_threshold_seconds: get("chat-spam-threshold-seconds").parse().unwrap_or(10),
            command_spam_threshold_seconds: get("command-spam-threshold-seconds")
                .parse()
                .unwrap_or(10),
            max_world_size: get("max-world-size").parse().unwrap_or(MAX_WORLD_SIZE),
            max_chained_neighbor_updates: get("max-chained-neighbor-updates")
                .parse()
                .unwrap_or(MAX_CHAINED_NEIGHBOR_UPDATES),
            initial_enabled_packs: get("initial-enabled-packs").to_owned(),
            initial_disabled_packs: get("initial-disabled-packs").to_owned(),
            region_file_compression: get("region-file-compression").to_owned(),
            require_resource_pack: flag("require-resource-pack"),
            resource_pack: get("resource-pack").to_owned(),
            resource_pack_id: get("resource-pack-id").to_owned(),
            resource_pack_prompt: get("resource-pack-prompt").to_owned(),
            resource_pack_sha1: get("resource-pack-sha1").to_owned(),
            hide_online_players: flag("hide-online-players"),
            enable_code_of_conduct: flag("enable-code-of-conduct"),
            code_of_conduct: Vec::new(),
            bug_report_link: get("bug-report-link").to_owned(),
            passthrough,
        }
    }
}

impl OfficialConfig {
    /// 照 Java `Properties.store` 的写法序列化：`key=value`，只转义键里的分隔符。
    fn to_properties(&self) -> String {
        let mut out = String::from("#Minecraft server properties\n");
        for (key, value) in self.entries() {
            out.push_str(&escape_key(&key));
            out.push('=');
            out.push_str(&escape_value(&value));
            out.push('\n');
        }
        out
    }

    fn entries(&self) -> Vec<(String, String)> {
        let mut out = Vec::with_capacity(OFFICIAL_DEFAULTS.len());
        for (key, _) in OFFICIAL_DEFAULTS {
            let value = match *key {
                "motd" => self.motd.clone(),
                "max-players" => self.max_players.to_string(),
                "view-distance" => self.view_distance.to_string(),
                "online-mode" => self.online_mode.to_string(),
                "prevent-proxy-connections" => self.prevent_proxy_connections.to_string(),
                "enforce-secure-profile" => self.enforce_secure_profile.to_string(),
                "network-compression-threshold" => self.compression_threshold.to_string(),
                "broadcast-console-to-ops" => self.broadcast_console_to_ops.to_string(),
                "server-ip" => self.server_ip.clone(),
                "server-port" => self.server_port.to_string(),
                "level-name" => self.level_name.clone(),
                "level-seed" => self.level_seed.clone(),
                "level-type" => self.level_type.clone(),
                "generator-settings" => self.generator_settings.clone(),
                "generate-structures" => self.generate_structures.to_string(),
                "difficulty" => server_properties::difficulty_name(self.difficulty).to_owned(),
                "gamemode" => server_properties::game_mode_name(self.game_mode).to_owned(),
                "force-gamemode" => self.force_game_mode.to_string(),
                "hardcore" => self.hardcore.to_string(),
                "spawn-protection" => self.spawn_protection.to_string(),
                "allow-flight" => self.allow_flight.to_string(),
                "pause-when-empty-seconds" => self.pause_when_empty_seconds.to_string(),
                "player-idle-timeout" => self.player_idle_timeout.to_string(),
                "enforce-whitelist" => self.enforce_whitelist.to_string(),
                "white-list" => self.white_list.to_string(),
                "op-permission-level" => self.op_permission_level.to_string(),
                "enable-status" => self.enable_status.to_string(),
                "max-tick-time" => self.max_tick_time.to_string(),
                "rate-limit" => self.rate_limit.to_string(),
                "broadcast-rcon-to-ops" => self.broadcast_rcon_to_ops.to_string(),
                "rcon.password" => self.rcon_password.clone(),
                "rcon.port" => self.rcon_port.to_string(),
                "enable-rcon" => self.enable_rcon.to_string(),
                "management-server-enabled" => self.management_enabled.to_string(),
                "management-server-host" => self.management.host.clone(),
                "management-server-port" => self.management.port.to_string(),
                "management-server-secret" => self.management.secret.clone(),
                "management-server-allowed-origins" => self.management.allowed_origins.clone(),
                "management-server-tls-enabled" => self.management.tls_enabled.to_string(),
                "management-server-tls-keystore" => self.management.keystore.clone(),
                "management-server-tls-keystore-password" => {
                    self.management.keystore_password.clone()
                }
                "status-heartbeat-interval" => self.management.heartbeat.to_string(),
                "query.port" => self.query_port.to_string(),
                "enable-query" => self.enable_query.to_string(),
                "function-permission-level" => self.function_permission_level.to_string(),
                "entity-broadcast-range-percentage" => {
                    self.entity_broadcast_range_percentage.to_string()
                }
                "simulation-distance" => self.simulation_distance.to_string(),
                "log-ips" => self.log_ips.to_string(),
                "accepts-transfers" => self.accepts_transfers.to_string(),
                "chat-spam-threshold-seconds" => self.chat_spam_threshold_seconds.to_string(),
                "command-spam-threshold-seconds" => self.command_spam_threshold_seconds.to_string(),
                "max-world-size" => self.max_world_size.to_string(),
                "max-chained-neighbor-updates" => self.max_chained_neighbor_updates.to_string(),
                "initial-enabled-packs" => self.initial_enabled_packs.clone(),
                "initial-disabled-packs" => self.initial_disabled_packs.clone(),
                "region-file-compression" => self.region_file_compression.clone(),
                "require-resource-pack" => self.require_resource_pack.to_string(),
                "resource-pack" => self.resource_pack.clone(),
                "resource-pack-id" => self.resource_pack_id.clone(),
                "resource-pack-prompt" => self.resource_pack_prompt.clone(),
                "resource-pack-sha1" => self.resource_pack_sha1.clone(),
                "hide-online-players" => self.hide_online_players.to_string(),
                "enable-code-of-conduct" => self.enable_code_of_conduct.to_string(),
                "bug-report-link" => self.bug_report_link.clone(),
                _ => continue,
            };
            out.push(((*key).to_owned(), value));
        }
        out.extend(self.passthrough.iter().cloned());
        out
    }

    /// 官方逐键读 `Properties`：坏的整型用默认值并写回默认值，坏的布尔按
    /// `Boolean.valueOf` 一律当 false，字符串原样用。
    fn from_entries(entries: Vec<(String, String)>, file: &Path) -> Self {
        let mut config = Self::default();
        let mut passthrough = Vec::new();
        let mut seen = BTreeSet::new();
        for (key, value) in entries {
            seen.insert(key.clone());
            if !IMPLEMENTED.contains(&key.as_str()) {
                passthrough.push((key, value));
                continue;
            }
            match key.as_str() {
                "motd" => config.motd = value,
                "max-players" => config.max_players = parse_number(&value, "max-players", file, 20),
                "view-distance" => {
                    config.view_distance = parse_number(&value, "view-distance", file, 10)
                }
                "online-mode" => config.online_mode = parse_bool(&value, "online-mode", file),
                "prevent-proxy-connections" => {
                    config.prevent_proxy_connections =
                        parse_bool(&value, "prevent-proxy-connections", file)
                }
                "enforce-secure-profile" => {
                    config.enforce_secure_profile =
                        parse_bool(&value, "enforce-secure-profile", file)
                }
                "network-compression-threshold" => {
                    config.compression_threshold =
                        parse_number(&value, "network-compression-threshold", file, 256);
                }
                "broadcast-console-to-ops" => {
                    config.broadcast_console_to_ops =
                        parse_bool(&value, "broadcast-console-to-ops", file)
                }
                "server-ip" => config.server_ip = value,
                "server-port" => {
                    config.server_port = parse_number(&value, "server-port", file, 25565)
                }
                "level-name" => config.level_name = value,
                "level-seed" => config.level_seed = value,
                "level-type" => config.level_type = value,
                "generator-settings" => config.generator_settings = value,
                "generate-structures" => {
                    config.generate_structures = parse_bool(&value, "generate-structures", file)
                }
                "difficulty" => config.difficulty = parse_difficulty(&value, file),
                // 官方 `GameType.byName(name)` 不认识的名字就是生存模式，不算坏值。
                // Official `GameType.byName(name)` maps an unknown name to survival.
                "gamemode" => config.game_mode = server_properties::parse_game_mode(&value),
                "force-gamemode" => {
                    config.force_game_mode = parse_bool(&value, "force-gamemode", file)
                }
                "hardcore" => config.hardcore = parse_bool(&value, "hardcore", file),
                "spawn-protection" => {
                    config.spawn_protection = parse_number(&value, "spawn-protection", file, 16);
                }
                "allow-flight" => config.allow_flight = parse_bool(&value, "allow-flight", file),
                "pause-when-empty-seconds" => {
                    config.pause_when_empty_seconds =
                        parse_number(&value, "pause-when-empty-seconds", file, 60)
                }
                "player-idle-timeout" => {
                    config.player_idle_timeout =
                        parse_number(&value, "player-idle-timeout", file, 0);
                }
                "enforce-whitelist" => {
                    config.enforce_whitelist = parse_bool(&value, "enforce-whitelist", file)
                }
                "white-list" => config.white_list = parse_bool(&value, "white-list", file),
                "op-permission-level" => {
                    config.op_permission_level = parse_permission_level(
                        &value,
                        file,
                        "op-permission-level",
                        DEFAULT_OP_PERMISSION_LEVEL,
                    );
                }
                "enable-status" => config.enable_status = parse_bool(&value, "enable-status", file),
                "max-tick-time" => {
                    config.max_tick_time = parse_number(&value, "max-tick-time", file, 60_000)
                }
                "rate-limit" => config.rate_limit = parse_number(&value, "rate-limit", file, 0),
                "broadcast-rcon-to-ops" => {
                    config.broadcast_rcon_to_ops = parse_bool(&value, "broadcast-rcon-to-ops", file)
                }
                "rcon.password" => config.rcon_password = value,
                "rcon.port" => config.rcon_port = parse_number(&value, "rcon.port", file, 25575),
                "enable-rcon" => config.enable_rcon = parse_bool(&value, "enable-rcon", file),
                "management-server-enabled" => {
                    config.management_enabled =
                        parse_bool(&value, "management-server-enabled", file)
                }
                "management-server-host" => config.management.host = value,
                "management-server-port" => {
                    config.management.port = parse_number(&value, "management-server-port", file, 0)
                }
                "management-server-secret" => config.management.secret = value,
                "management-server-allowed-origins" => config.management.allowed_origins = value,
                "management-server-tls-enabled" => {
                    config.management.tls_enabled =
                        parse_bool(&value, "management-server-tls-enabled", file)
                }
                "management-server-tls-keystore" => config.management.keystore = value,
                "management-server-tls-keystore-password" => {
                    config.management.keystore_password = value
                }
                "status-heartbeat-interval" => {
                    config.management.heartbeat =
                        parse_number(&value, "status-heartbeat-interval", file, 0)
                }
                "query.port" => config.query_port = parse_number(&value, "query.port", file, 25565),
                "enable-query" => config.enable_query = parse_bool(&value, "enable-query", file),
                "function-permission-level" => {
                    config.function_permission_level =
                        parse_permission_level(&value, file, "function-permission-level", 2)
                }
                "entity-broadcast-range-percentage" => {
                    config.entity_broadcast_range_percentage =
                        parse_number(&value, "entity-broadcast-range-percentage", file, 100)
                            .clamp(10, 1000)
                }
                "simulation-distance" => {
                    config.simulation_distance =
                        parse_number(&value, "simulation-distance", file, 10)
                }
                "log-ips" => config.log_ips = parse_bool(&value, "log-ips", file),
                "accepts-transfers" => {
                    config.accepts_transfers = parse_bool(&value, "accepts-transfers", file)
                }
                "chat-spam-threshold-seconds" => {
                    config.chat_spam_threshold_seconds =
                        parse_number(&value, "chat-spam-threshold-seconds", file, 10);
                }
                "command-spam-threshold-seconds" => {
                    config.command_spam_threshold_seconds =
                        parse_number(&value, "command-spam-threshold-seconds", file, 10);
                }
                // `get("max-world-size", v -> Mth.clamp(v, 1, 29999984), 29999984)`：坏值用默认，
                // 读到的值夹进范围。
                // A bad value takes the default; a read value is clamped into range.
                "max-world-size" => {
                    config.max_world_size =
                        parse_number(&value, "max-world-size", file, MAX_WORLD_SIZE)
                            .clamp(1, MAX_WORLD_SIZE);
                }
                "max-chained-neighbor-updates" => {
                    config.max_chained_neighbor_updates = parse_number(
                        &value,
                        "max-chained-neighbor-updates",
                        file,
                        MAX_CHAINED_NEIGHBOR_UPDATES,
                    );
                }
                "initial-enabled-packs" => config.initial_enabled_packs = value,
                "initial-disabled-packs" => config.initial_disabled_packs = value,
                "region-file-compression" => config.region_file_compression = value,
                "require-resource-pack" => {
                    config.require_resource_pack = parse_bool(&value, "require-resource-pack", file)
                }
                "resource-pack" => config.resource_pack = value,
                "resource-pack-id" => config.resource_pack_id = value,
                "resource-pack-prompt" => config.resource_pack_prompt = value,
                "resource-pack-sha1" => config.resource_pack_sha1 = value,
                "hide-online-players" => {
                    config.hide_online_players = parse_bool(&value, "hide-online-players", file)
                }
                "enable-code-of-conduct" => {
                    config.enable_code_of_conduct =
                        parse_bool(&value, "enable-code-of-conduct", file)
                }
                "bug-report-link" => config.bug_report_link = value,
                _ => unreachable!("IMPLEMENTED 和 match 必须同步"),
            }
        }
        // 官方第一次启动会把所有缺省键写回文件，缺的键也补上默认值。
        for (key, value) in OFFICIAL_DEFAULTS {
            if !IMPLEMENTED.contains(key) && !seen.contains(*key) {
                passthrough.push(((*key).to_owned(), (*value).to_owned()));
            }
        }
        config.passthrough = passthrough;
        config
    }
}

impl OfficialConfig {
    /// 世界线程读的那几项，照官方的语义组装。
    ///
    /// The entries the world thread reads, assembled with the official semantics.
    pub fn game_properties(&self) -> ServerProperties {
        ServerProperties {
            difficulty: Some(self.difficulty),
            game_mode: Some(self.game_mode),
            force_game_mode: self.force_game_mode,
            hardcore: self.hardcore,
            spawn_protection: self.spawn_protection,
            allow_flight: self.allow_flight,
            player_idle_timeout: self.player_idle_timeout,
            pause_when_empty_seconds: self.pause_when_empty_seconds,
            enforce_whitelist: self.enforce_whitelist,
            op_permission_level: self.op_permission_level,
            max_tick_time: self.max_tick_time,
            broadcast_rcon_to_ops: self.broadcast_rcon_to_ops,
            function_permission_level: self.function_permission_level,
            entity_broadcast_range_percentage: self.entity_broadcast_range_percentage,
            simulation_distance: self.simulation_distance,
            chat_spam_threshold_seconds: self.chat_spam_threshold_seconds,
            command_spam_threshold_seconds: self.command_spam_threshold_seconds,
            max_world_size: self.max_world_size,
            max_chained_neighbor_updates: self.max_chained_neighbor_updates,
            region_compression: server_properties::region_compression(
                &self.region_file_compression,
            )
            .0,
        }
    }

    /// 把不经过界面的官方项填进 [`ServerConfig`]。命令行版在
    /// [`ConfigFiles::to_server_config`] 里调，桌面版在起服前调，两边读同一份文件。
    /// `directory` 是 `server.properties` 所在的目录，命令改了能写回的项时写回这里。
    ///
    /// Fill the official entries that have no UI into a [`ServerConfig`]. The CLI calls
    /// it from [`ConfigFiles::to_server_config`] and the desktop app before starting, so
    /// both read the same file. `directory` holds `server.properties`; commands that
    /// change a persisted entry write it back there.
    pub fn apply_to(&self, config: &mut ServerConfig, directory: &Path) {
        config.properties = self.game_properties();
        match server_properties::region_compression(&self.region_file_compression).1 {
            Some(server_properties::RegionCompressionIssue::Lz4Unsupported) => warn!(
                "region-file-compression=lz4 is not supported, writing region files with deflate"
            ),
            Some(server_properties::RegionCompressionIssue::Unknown) => error!(
                "Invalid `region-file-compression` value `{}` in server.properties. Please use one of: deflate, none, lz4",
                self.region_file_compression
            ),
            None => {}
        }
        config.initial_data_packs = mc_bamboo_game::server_properties::InitialDataPacks::parse(
            &self.initial_enabled_packs,
            &self.initial_disabled_packs,
        );
        config.white_list = self.white_list;
        config.enable_status = self.enable_status;
        config.rate_limit = self.rate_limit;
        config.rcon_password = self.rcon_password.clone();
        config.rcon_port = self.rcon_port;
        config.enable_rcon = self.enable_rcon;
        config.query_port = self.query_port;
        config.query_host.clone_from(&self.server_ip);
        config.level_name.clone_from(&self.level_name);
        config.enable_query = self.enable_query;
        config.management = self
            .management_enabled
            .then(|| Box::new(self.management.clone()));
        config.log_ips = self.log_ips;
        config.accepts_transfers = self.accepts_transfers;
        config.properties_directory = Some(directory.to_path_buf());
        config.resource_pack = self.resource_pack_info();
        config.hide_online_players = self.hide_online_players;
        config.code_of_conduct.clone_from(&self.code_of_conduct);
        config.code_of_conduct_directory = self
            .enable_code_of_conduct
            .then(|| directory.join(CODE_OF_CONDUCT_DIR));
        config.bug_report_link = bug_report_link(&self.bug_report_link);
    }

    /// 官方 `DedicatedServerProperties.getServerPackInfo`：地址为空不推送；`resource-pack-sha1`
    /// 为空时退回已废弃的 `resource-pack-hash`；`resource-pack-id` 为空时取地址的
    /// `UUID.nameUUIDFromBytes`，写错时整个资源包作废。
    ///
    /// Vanilla `DedicatedServerProperties.getServerPackInfo`: an empty URL pushes
    /// nothing; an empty `resource-pack-sha1` falls back to the deprecated
    /// `resource-pack-hash`; an empty `resource-pack-id` takes `UUID.nameUUIDFromBytes`
    /// of the URL, and a malformed one drops the pack.
    fn resource_pack_info(&self) -> Option<crate::config::ResourcePackInfo> {
        let url = &self.resource_pack;
        if url.is_empty() {
            return None;
        }
        let legacy = self
            .passthrough
            .iter()
            .find(|(key, _)| key == "resource-pack-hash")
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty());
        let hash = if !self.resource_pack_sha1.is_empty() {
            if legacy.is_some() {
                warn!(
                    "resource-pack-hash is deprecated and found along side resource-pack-sha1. resource-pack-hash will be ignored."
                );
            }
            self.resource_pack_sha1.clone()
        } else if let Some(legacy) = legacy {
            warn!("resource-pack-hash is deprecated. Please use resource-pack-sha1 instead.");
            legacy.to_owned()
        } else {
            String::new()
        };
        if hash.is_empty() {
            warn!(
                "You specified a resource pack without providing a sha1 hash. Pack will be updated on the client only if you change the name of the pack."
            );
        } else if !is_sha1(&hash) {
            warn!("Invalid sha1 for resource-pack-sha1");
        }
        let prompt = resource_pack_prompt(&self.resource_pack_prompt);
        let id = if self.resource_pack_id.is_empty() {
            let id = name_uuid_from_bytes(url.as_bytes());
            warn!(%id, "resource-pack-id missing, using default");
            id
        } else {
            match java_uuid_from_string(&self.resource_pack_id) {
                Some(id) => id,
                None => {
                    warn!(value = %self.resource_pack_id, "Failed to parse resource-pack-id into UUID");
                    return None;
                }
            }
        };
        Some(crate::config::ResourcePackInfo {
            id,
            url: url.clone(),
            hash,
            required: self.require_resource_pack,
            prompt,
        })
    }
}

/// 官方 `SHA1` 正则 `^[a-fA-F0-9]{40}$`。
///
/// The vanilla `SHA1` pattern `^[a-fA-F0-9]{40}$`.
fn is_sha1(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 官方 `parseResourcePackPrompt`：空串没有提示；JSON 解析或文本 `Codec` 失败时记日志、
/// 没有提示。
///
/// Vanilla `parseResourcePackPrompt`: an empty string has no prompt; a JSON or text
/// codec failure is logged and leaves no prompt.
fn resource_pack_prompt(text: &str) -> Option<mc_bamboo_protocol::text::Component> {
    if text.is_empty() {
        return None;
    }
    let parsed = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .map(|json| mc_bamboo_loot::json_to_tag(&json))
        .and_then(|tag| mc_bamboo_protocol::components::text::checked_component(&tag));
    if parsed.is_none() {
        warn!(prompt = text, "Failed to parse resource pack prompt");
    }
    parsed
}

/// Java `UUID.nameUUIDFromBytes`：MD5 之后标成第 3 版、IETF 变体。
///
/// Java `UUID.nameUUIDFromBytes`: MD5, then stamped as version 3 with the IETF variant.
fn name_uuid_from_bytes(bytes: &[u8]) -> uuid::Uuid {
    use md5::{Digest, Md5};
    uuid::Builder::from_md5_bytes(Md5::digest(bytes).into()).into_uuid()
}

/// Java `UUID.fromString`：最长 36 个字符，五段用 `-` 分开，每段按 `Long.parseLong(.., 16)`
/// 读（可以带正负号）再截到各自的位宽。
///
/// Java `UUID.fromString`: at most 36 characters, five groups split by `-`, each read
/// with `Long.parseLong(.., 16)` (a sign is allowed) and masked to its width.
fn java_uuid_from_string(text: &str) -> Option<uuid::Uuid> {
    if text.len() > 36 {
        return None;
    }
    let parts: Vec<&str> = text.split('-').collect();
    let [a, b, c, d, e] = parts.as_slice() else {
        return None;
    };
    let group = |part: &str, bits: u32| -> Option<u64> {
        let value = i64::from_str_radix(part, 16).ok()? as u64;
        Some(value & ((1_u64 << bits) - 1))
    };
    let most = (group(a, 32)? << 32) | (group(b, 16)? << 16) | group(c, 16)?;
    let least = (group(d, 16)? << 48) | group(e, 48)?;
    Some(uuid::Uuid::from_u64_pair(most, least))
}

/// 官方 `DedicatedServer.parseBugReportLink`：空串没有链接；`Util.parseAndValidateUntrustedUri`
/// 只收 http / https，坏地址记日志、不发链接。
///
/// Vanilla `DedicatedServer.parseBugReportLink`: empty has no link;
/// `Util.parseAndValidateUntrustedUri` accepts only http / https, and a bad address is
/// logged and sends no link.
fn bug_report_link(link: &str) -> Option<String> {
    if link.is_empty() {
        return None;
    }
    let accepted = link.split_once(':').is_some_and(|(scheme, tail)| {
        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && !tail.is_empty()
            && !tail.starts_with('#')
            && tail != "//"
            && tail.matches('#').count() <= 1
            && !tail
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control() || "\"<>\\^`{|}".contains(ch))
            && tail.match_indices('%').all(|(index, _)| {
                tail.as_bytes()
                    .get(index + 1..index + 3)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
            })
    });
    if accepted {
        Some(link.to_owned())
    } else {
        warn!(link, "Failed to parse bug link");
        None
    }
}

/// 官方 `difficulty` 的默认值 `Difficulty.EASY`。
///
/// The official default for `difficulty`, `Difficulty.EASY`.
const DEFAULT_DIFFICULTY: Difficulty = Difficulty::Easy;
/// 官方 `op-permission-level` 的默认值 `LevelBasedPermissionSet.OWNER`。
///
/// The official default for `op-permission-level`, `LevelBasedPermissionSet.OWNER`.
const DEFAULT_OP_PERMISSION_LEVEL: u8 = 4;

fn parse_difficulty(value: &str, file: &Path) -> Difficulty {
    server_properties::parse_difficulty(value).unwrap_or_else(|| {
        warn!(key = "difficulty", original = value, file = %file.display(), used = "easy", "invalid server.properties value, using default");
        DEFAULT_DIFFICULTY
    })
}

fn parse_permission_level(value: &str, file: &Path, key: &str, default: u8) -> u8 {
    server_properties::parse_permission_level(value).unwrap_or_else(|| {
        warn!(key, original = value, file = %file.display(), used = default, "invalid server.properties value, using default");
        default
    })
}

const MUTABLE_PROPERTIES: &[&str] = &[
    "player-idle-timeout",
    "difficulty",
    "enforce-whitelist",
    "white-list",
    "max-players",
    "pause-when-empty-seconds",
    "allow-flight",
    "motd",
    "spawn-protection",
    "force-gamemode",
    "gamemode",
    "view-distance",
    "simulation-distance",
    "accepts-transfers",
    "status-heartbeat-interval",
    "op-permission-level",
    "hide-online-players",
    "enable-status",
    "entity-broadcast-range-percentage",
];

#[cfg(feature = "oracle-samples")]
/// 只读取管理接口能改动的键，排除密钥。 / Read mutable properties only, excluding secrets.
pub fn stored_settings(directory: &Path) -> io::Result<std::collections::BTreeMap<String, String>> {
    let text = fs::read_to_string(directory.join(PROPERTIES_FILE))?;
    Ok(text
        .lines()
        .filter_map(split_property)
        .filter(|(k, _)| MUTABLE_PROPERTIES.contains(&k.as_str()))
        .collect())
}

/// 读出来、改、再写回这一段拿着它。命令改的由写盘线程写，界面改的由界面写，两边同时写时不能
/// 互相盖掉。
///
/// Held from reading the files to writing them back. Changes by commands are written by the list
/// writer and those from the UI by the UI; neither may overwrite the other.
pub fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    static FILES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 在名单写盘线程串行更新可变设置。 / Serialize mutable settings on the list writer.
pub fn store_property(directory: &Path, key: &str, value: &str) -> io::Result<()> {
    if !MUTABLE_PROPERTIES.contains(&key) {
        warn!(key, "this server.properties entry is not written back");
        return Ok(());
    }
    let _alone = exclusive();
    let path = directory.join(PROPERTIES_FILE);
    // 已在管理接口校验过。用启动配置的无符号类型再解析会丢掉负数和超范围的视距。
    // Management already validated this value. Startup's unsigned fields would lose
    // negative numbers and large view distances when writing an unrelated setting.
    let read = source::read(&path)?;
    let exists = read.is_some();
    let old = match read {
        Some(bytes) => source::properties_text(&path, bytes)?.0,
        None => OfficialConfig::default().to_properties(),
    };
    let entry = format!("{key}={}\n", escape_value(value));
    let mut text = String::with_capacity(old.len() + entry.len());
    let mut found = false;
    for line in old.lines() {
        if split_property(line).is_some_and(|(found, _)| found == key) {
            if !found {
                text.push_str(&entry);
                found = true;
            }
        } else {
            text.push_str(line);
            text.push('\n');
        }
    }
    if !found {
        text.push_str(&entry);
    }
    // 界面存设置时先写好了文件才让服务器用上，这里多半已经是这个值，不用再写一遍。
    // The UI writes the file before the server takes a setting up, so it mostly holds this value
    // already and needs no second write.
    if exists && text == old {
        return Ok(());
    }
    replace_user_file(&path, text.as_bytes())
}

/// 官方 `Boolean.valueOf`：只有 `true`（不分大小写）是真，其余全是假。`yes`、`on`、`1` 和后面
/// 多了空格的 `true` 也就都是假，写了这些的多半不是这个意思，说一声。
///
/// Vanilla `Boolean.valueOf`: only `true` in any case is true. That makes `yes`, `on`, `1` and
/// a `true` followed by a space false, which is rarely what was meant, so it is reported.
fn parse_bool(value: &str, key: &str, file: &Path) -> bool {
    let on = value.eq_ignore_ascii_case("true");
    if !on && !value.eq_ignore_ascii_case("false") {
        warn!(key, original = value, file = %file.display(), used = false, "server.properties switches only understand true and false; anything else counts as false, like the official server");
    }
    on
}

fn parse_number<T: std::str::FromStr + std::fmt::Display>(
    value: &str,
    key: &str,
    file: &Path,
    default: T,
) -> T {
    value.parse().unwrap_or_else(|_| {
        warn!(key, original = value, file = %file.display(), used = %default, "invalid server.properties value, using default");
        default
    })
}

/// 文件里的一行键值；注释、空行和写坏的行是 `None`。
///
/// One line's entry; `None` for comments, blank lines and malformed lines.
fn split_property(line: &str) -> Option<(String, String)> {
    source::java_properties(line).ok()?.into_iter().next()
}

/// 写回时值里的 `=`、`:`、`#`、`!` 和反斜杠要转义，和 `Properties.store` 一致；
/// 空白只有开头那一段要转义，中间的空格原样写（官方的 `motd` 默认值就是这样）。
fn escape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut leading = true;
    for ch in value.chars() {
        leading &= ch == ' ';
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{000c}' => out.push_str("\\f"),
            ' ' if leading => out.push_str("\\ "),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

/// 键里的 `=`、`:`、空格、反斜杠也要转义；官方键里只有 `.` 这类字符。
fn escape_key(key: &str) -> String {
    escape_value(key)
}

/// 两份配置文件合起来的可编辑内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigFiles {
    /// 官方 `server.properties` 的内容。
    pub official: OfficialConfig,
    /// Bamboo 自己的项。
    pub bamboo: BambooConfig,
}

impl ConfigFiles {
    /// 变成运行时用的 [`ServerConfig`]。四份管理名单固定放在服务器目录里。
    pub fn to_server_config(&self, directory: &Path) -> ServerConfig {
        let defaults = ServerConfig::default();
        // 按官方 `DedicatedServerProperties` 解析四个世界生成键；坏值回退并记日志。
        // Resolve the four world-gen keys like `DedicatedServerProperties`; bad values fall back and log.
        let preset = PresetSelection::from_properties(
            &self.official.level_type,
            &self.official.generator_settings,
        );
        let fallback = LevelType::from_level_id(&preset.key).unwrap_or_default();
        let (world_gen, warnings) = WorldGenConfig::from_properties(
            &self.official.level_seed,
            fallback.id(),
            &self.official.generator_settings,
            self.official.generate_structures,
        );
        for message in warnings {
            warn!(%message, "falling back to default world generation setting");
        }
        let mut config = ServerConfig {
            motd: self.official.motd.clone(),
            max_players: self.official.max_players,
            view_distance: self.official.view_distance,
            compression_threshold: self.official.compression_threshold,
            online_mode: self.official.online_mode,
            prevent_proxy_connections: self.official.prevent_proxy_connections,
            enforce_secure_profile: self.official.enforce_secure_profile,
            list_directory: directory.to_path_buf(),
            world_dir: Some(world_dir(directory, self)),
            world_gen,
            world_preset: Some(preset),
            spawn_radius: None,
            broadcast_console_to_ops: self.official.broadcast_console_to_ops,
            // 从真实 server.properties 建起来的命令行版才读进程 stdin；嵌入用法不读。
            // Only the CLI, built from a real server.properties, reads process stdin.
            console_enabled: true,
            // `properties`、`enable_status`、`properties_directory` 由 `apply_to` 从
            // `server.properties` 填。
            // `properties`, `enable_status` and `properties_directory` are filled
            // from `server.properties` by `apply_to`.
            ..defaults
        };
        self.bamboo.apply_to(&mut config);
        self.official.apply_to(&mut config, directory);
        config
    }

    /// 和官方默认值不同的项，给启动日志用。密钥只报「已设置」，不打印值。
    pub fn non_defaults(&self) -> Vec<String> {
        let defaults = Self::default();
        let mut out = Vec::new();
        let official = [
            (
                "motd",
                self.official.motd.clone(),
                defaults.official.motd.clone(),
            ),
            (
                "max-players",
                self.official.max_players.to_string(),
                defaults.official.max_players.to_string(),
            ),
            (
                "view-distance",
                self.official.view_distance.to_string(),
                defaults.official.view_distance.to_string(),
            ),
            (
                "online-mode",
                self.official.online_mode.to_string(),
                defaults.official.online_mode.to_string(),
            ),
            (
                "prevent-proxy-connections",
                self.official.prevent_proxy_connections.to_string(),
                defaults.official.prevent_proxy_connections.to_string(),
            ),
            (
                "enforce-secure-profile",
                self.official.enforce_secure_profile.to_string(),
                defaults.official.enforce_secure_profile.to_string(),
            ),
            (
                "network-compression-threshold",
                self.official.compression_threshold.to_string(),
                defaults.official.compression_threshold.to_string(),
            ),
            (
                "broadcast-console-to-ops",
                self.official.broadcast_console_to_ops.to_string(),
                defaults.official.broadcast_console_to_ops.to_string(),
            ),
            (
                "server-ip",
                self.official.server_ip.clone(),
                defaults.official.server_ip.clone(),
            ),
            (
                "server-port",
                self.official.server_port.to_string(),
                defaults.official.server_port.to_string(),
            ),
            (
                "level-name",
                self.official.level_name.clone(),
                defaults.official.level_name.clone(),
            ),
            (
                "level-seed",
                self.official.level_seed.clone(),
                defaults.official.level_seed.clone(),
            ),
            (
                "level-type",
                self.official.level_type.clone(),
                defaults.official.level_type.clone(),
            ),
            (
                "generator-settings",
                self.official.generator_settings.clone(),
                defaults.official.generator_settings.clone(),
            ),
            (
                "generate-structures",
                self.official.generate_structures.to_string(),
                defaults.official.generate_structures.to_string(),
            ),
        ];
        for (key, value, default) in official {
            if value != default {
                out.push(format!("{key}={value}"));
            }
        }
        // 后来接上的官方键没有强类型的对照表，直接比写回文件的原文。
        // Later official keys have no typed table; compare the text written to the file.
        let default_entries = defaults.official.entries();
        for (key, value) in self.official.entries() {
            let late = LATE_OFFICIAL_KEYS.contains(&key.as_str());
            if late && !default_entries.contains(&(key.clone(), value.clone())) {
                let shown = if matches!(
                    key.as_str(),
                    "rcon.password"
                        | "management-server-secret"
                        | "management-server-tls-keystore-password"
                ) {
                    "已设置"
                } else {
                    &value
                };
                out.push(format!("{key}={shown}"));
            }
        }
        // `bamboo.toml` 逐键比文件里的写法；密钥只报「已设置」。
        // `bamboo.toml` compares each key as written; the secret only says it is set.
        let default_bamboo: BTreeMap<&str, String> =
            defaults.bamboo.entries().into_iter().collect();
        for (key, value) in self.bamboo.entries() {
            if default_bamboo.get(key) == Some(&value) {
                continue;
            }
            if key == "forwarding_secret" {
                out.push("forwarding_secret=已设置".to_owned());
            } else {
                out.push(format!("{key}={}", value.trim_matches('"')));
            }
        }
        out
    }

    /// 官方有、Bamboo 还没实现的键。启动时列一次「这些键现在不起作用」。
    pub fn unsupported_keys(&self) -> Vec<String> {
        let official: BTreeSet<&str> = OFFICIAL_DEFAULTS.iter().map(|(key, _)| *key).collect();
        self.official
            .passthrough
            .iter()
            .filter(|(key, _)| official.contains(key.as_str()))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// 官方键之外用户自己加的键，原样保留但不列进「未实现」日志。
    pub fn unknown_keys(&self) -> Vec<String> {
        let official: BTreeSet<&str> = OFFICIAL_DEFAULTS.iter().map(|(key, _)| *key).collect();
        self.official
            .passthrough
            .iter()
            .filter(|(key, _)| !official.contains(key.as_str()))
            .map(|(key, _)| key.clone())
            .collect()
    }
}

/// 读两份文件，必要时用默认值创建它们，并把读入的值写回一遍（照官方第一次
/// 启动的 `forceSave()`：坏值换成默认值、缺的键补齐）。
///
/// `write_back` 为 false 时只读不写，给测试和 APP 的「恢复默认」用。
pub fn load_or_create(directory: &Path, write_back: bool) -> io::Result<ConfigFiles> {
    fs::create_dir_all(directory)?;
    let _alone = write_back.then(exclusive);
    let mut files = ConfigFiles::default();
    let official_path = directory.join(PROPERTIES_FILE);
    files.official = read_official(&official_path)?;
    validate_portable_world(directory, &files.official.level_name)?;
    load_code_of_conduct(directory, &mut files.official)?;
    let bamboo_path = directory.join(BAMBOO_FILE);
    files.bamboo = read_bamboo(&bamboo_path)?;
    migrate_unused_whitelist(directory, &mut files);
    if write_back {
        write(directory, &files)?;
    }
    Ok(files)
}

/// 只读两份文件，不创建也不写回；文件不存在时用默认值。
pub fn read(directory: &Path) -> io::Result<ConfigFiles> {
    let mut official = read_official(&directory.join(PROPERTIES_FILE))?;
    validate_portable_world(directory, &official.level_name)?;
    load_code_of_conduct(directory, &mut official)?;
    let mut files = ConfigFiles {
        official,
        bamboo: read_bamboo(&directory.join(BAMBOO_FILE))?,
    };
    migrate_unused_whitelist(directory, &mut files);
    Ok(files)
}

/// 行为准则放在服务器目录下的这个文件夹里，一种语言一个 `<语言>.txt`。
///
/// The codes of conduct live in this folder under the server directory, one
/// `<language>.txt` per language.
pub const CODE_OF_CONDUCT_DIR: &str = "codeofconduct";

/// 开着 `enable-code-of-conduct` 时读行为准则（官方 `DedicatedServer.readCodeOfConducts`），
/// 读不了就让开服失败，和官方构造服务器时抛异常一样。
///
/// Load the codes of conduct while `enable-code-of-conduct` is on (vanilla
/// `DedicatedServer.readCodeOfConducts`); a failure fails the start, as the exception in
/// vanilla's server constructor does.
fn load_code_of_conduct(directory: &Path, official: &mut OfficialConfig) -> io::Result<()> {
    official.code_of_conduct = if official.enable_code_of_conduct {
        crate::code_of_conduct::CodeOfConducts::read(&directory.join(CODE_OF_CONDUCT_DIR))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
            .texts
    } else {
        Vec::new()
    };
    Ok(())
}

/// `BufferedReader.readLine` 的分行：`\n`、`\r`、`\r\n` 都结束一行，最后一行没有换行符
/// 也算，末尾的换行符不多出一个空行。
///
/// The lines of `BufferedReader.readLine`: `\n`, `\r` and `\r\n` each end a line, a last
/// line without a terminator still counts, and a final terminator adds no empty line.
pub(crate) fn java_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => {
                lines.push(&text[start..index]);
                start = index + 1;
            }
            b'\r' => {
                lines.push(&text[start..index]);
                if bytes.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// 官方 `StringUtil.stripColor`：去掉 `(?i)§[0-9A-FK-OR]`。
///
/// Vanilla `StringUtil.stripColor`: removes `(?i)§[0-9A-FK-OR]`.
pub(crate) fn strip_color(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§'
            && chars.peek().is_some_and(
                |next| matches!(next.to_ascii_lowercase(), '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'),
            )
        {
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

fn read_official(path: &Path) -> io::Result<OfficialConfig> {
    Ok(match source::read(path)? {
        Some(bytes) => OfficialConfig::from_entries(source::properties(path, bytes)?, path),
        None => OfficialConfig::default(),
    })
}

fn read_bamboo(path: &Path) -> io::Result<BambooConfig> {
    let Some(bytes) = source::read(path)? else {
        return Ok(BambooConfig::default());
    };
    let (text, mut table) = source::toml(path, bytes)?;
    if text.lines().next() == Some(OLD_HEADER) {
        let dropped = forget_old_defaults(&mut table);
        if !dropped.is_empty() {
            info!(file = %path.display(), keys = %dropped.join(", "), "bamboo.toml was written by an older version; values equal to its old defaults now take the performance defaults");
        }
    }
    let forwarding = read_forwarding(path, &text, &table)?;
    Ok(BambooConfig::from_table(&table, path, forwarding))
}

/// 代理转发写错了不能退回 `off`：代理后面的服务器是离线模式，关掉转发就谁都能直接连进来，
/// 冒用任何人的名字。
///
/// A mistake in proxy forwarding must not fall back to `off`: a server behind a proxy runs in
/// offline mode, and without forwarding anyone can connect directly under any name.
fn read_forwarding(path: &Path, text: &str, table: &Table) -> io::Result<ForwardingMode> {
    match table.get("forwarding").map(Value::as_str) {
        None | Some(Some("off")) => return Ok(ForwardingMode::Off),
        Some(Some("legacy")) => return Ok(ForwardingMode::Legacy),
        Some(Some("modern")) => {}
        Some(_) => {
            return Err(source::bad_value(
                path,
                text,
                "forwarding",
                "forwarding 只能写 \"off\"、\"legacy\" 或 \"modern\"，要小写、加英文双引号",
                "代理是 Velocity 就写 \"modern\"，是 BungeeCord 就写 \"legacy\"，不用代理就写 \"off\"，改好再启动",
            ));
        }
    }
    let secret = table.get("forwarding_secret");
    if secret
        .and_then(Value::as_str)
        .is_some_and(|secret| !secret.is_empty())
    {
        return Ok(ForwardingMode::Modern);
    }
    let key = secret.map_or("forwarding", |_| "forwarding_secret");
    Err(source::bad_value(
        path,
        text,
        key,
        "forwarding 是 \"modern\"，但 forwarding_secret 没有填，或者没加英文双引号",
        "把 Velocity 目录里 forwarding.secret 文件的内容填进 forwarding_secret（加英文双引号）再启动；\
         不用代理就把 forwarding 改成 \"off\"",
    ))
}

/// 把两份文件写到服务器目录，每份都是写好临时文件再换上去，中途断电不会留半份。
/// 写之前先建目录，写失败只返回错误、不崩。
///
/// Write both files into the server directory. Each is replaced by a finished temporary file,
/// so a power cut never leaves half of one.
pub fn write(directory: &Path, files: &ConfigFiles) -> io::Result<()> {
    validate_portable_world(directory, &files.official.level_name)?;
    fs::create_dir_all(directory)?;
    for (name, text) in [
        (PROPERTIES_FILE, files.official.to_properties()),
        (BAMBOO_FILE, files.bamboo.to_toml()),
    ] {
        let path = directory.join(name);
        replace_user_file(&path, text.as_bytes()).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "写不进 {}：{error}。请检查运行服务器的用户有没有写入权限、磁盘是不是满了",
                    source::shown(&path)
                ),
            )
        })?;
    }
    Ok(())
}

/// 启动时把文件位置和「不是默认值的项」记一条日志，再报一次未实现的官方键。
pub fn log_startup(directory: &Path, files: &ConfigFiles) {
    let canonical = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.to_path_buf());
    let official = canonical.join(PROPERTIES_FILE);
    let bamboo = canonical.join(BAMBOO_FILE);
    let non_defaults = files.non_defaults();
    if non_defaults.is_empty() {
        info!(properties = %official.display(), bamboo = %bamboo.display(), "configuration files (all defaults)");
    } else {
        info!(properties = %official.display(), bamboo = %bamboo.display(), changed = %non_defaults.join(", "), "configuration files");
    }
    if let Some(threads) = island_threads_from_env()
        && threads != files.bamboo.island_threads
    {
        info!(
            env = ISLAND_THREADS_ENV,
            threads,
            file = files.bamboo.island_threads,
            "island_threads comes from the environment, not bamboo.toml"
        );
    }
    if let Some(islands) = islands_from_env()
        && islands != files.bamboo.islands
    {
        info!(
            env = ISLANDS_ENV,
            islands,
            file = files.bamboo.islands,
            "islands comes from the environment, not bamboo.toml"
        );
    }
    if let Some(seconds) = island_dead_seconds_from_env()
        && seconds != files.bamboo.island_dead_timeout.as_secs()
    {
        info!(
            env = ISLAND_DEAD_SECONDS_ENV,
            seconds,
            file = files.bamboo.island_dead_timeout.as_secs(),
            "island_dead_seconds comes from the environment, not bamboo.toml"
        );
    }
    if files.official.white_list && crate::lists::whitelist_is_empty(directory) {
        warn!(
            "the whitelist is on but whitelist.json is empty: only operators can join. Add players with /whitelist add <name> or turn it off with /whitelist off"
        );
    }
    let unsupported = files.unsupported_keys();
    if !unsupported.is_empty() {
        warn!(keys = %unsupported.join(", "), "these server.properties keys are not implemented by Bamboo yet and currently have no effect");
    }
    let unknown = files.unknown_keys();
    if !unknown.is_empty() {
        info!(keys = %unknown.join(", "), "unknown server.properties keys are preserved as-is");
    }
    let written: Vec<&str> = files.bamboo.written_advanced.keys().collect();
    if !written.is_empty() {
        info!(keys = %written.join(", "), "bamboo.toml sets advanced keys by hand (not in the settings UI)");
    }
    if files.bamboo.entity_threads == 0 {
        info!(
            entity_threads = files.bamboo.resolved_entity_threads(),
            "entity_threads = 0 picks the entity thread count for this machine"
        );
    }
    let ignored: Vec<&str> = files.bamboo.unknown.0.keys().map(String::as_str).collect();
    if !ignored.is_empty() {
        warn!(keys = %ignored.join(", "), file = %bamboo.display(), "Bamboo does not know these bamboo.toml keys and ignores them; check the spelling");
    }
}

fn validate_portable_world(directory: &Path, name: &str) -> io::Result<()> {
    if crate::portable::marked(directory)? {
        crate::portable::local_path(directory, Path::new(name))?;
    }
    Ok(())
}

/// 服务器目录 + `level-name` = 世界目录。存档接进来之后由调用方把它放进
/// `ServerConfig.world_dir`；这里先只提供换算。
pub fn world_dir(directory: &Path, files: &ConfigFiles) -> PathBuf {
    directory.join(&files.official.level_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_log::captured;
    use uuid::Uuid;

    /// 每个测试用独立的临时目录，不碰仓库里的文件。
    fn temp_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!("bamboo-config-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            Self(temp_dir())
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn defaults_match_the_official_26_3_file() {
        let defaults = ConfigFiles::default();
        assert_eq!(defaults.official.motd, "A Minecraft Server");
        assert_eq!(defaults.official.view_distance, 10);
        assert_eq!(defaults.official.max_players, 20);
        assert_eq!(defaults.official.server_port, 25565);
        assert!(defaults.official.online_mode);
        assert!(defaults.official.enforce_secure_profile);
        assert_eq!(defaults.official.compression_threshold, 256);
        assert_eq!(defaults.official.level_name, "world");
        assert_eq!(defaults.official.level_seed, "");
        assert_eq!(defaults.official.level_type, "minecraft:normal");
        assert_eq!(defaults.official.generator_settings, "{}");
        assert!(defaults.official.generate_structures);
        assert_eq!(defaults.official.passthrough.len(), 5);
        assert_eq!(defaults.official.difficulty, Difficulty::Easy);
        assert_eq!(defaults.official.game_mode, GameMode::Survival);
        assert!(!defaults.official.force_game_mode);
        assert!(!defaults.official.hardcore);
        assert_eq!(defaults.official.spawn_protection, 16);
        assert!(!defaults.official.allow_flight);
        assert_eq!(defaults.official.player_idle_timeout, 0);
        assert_eq!(defaults.official.pause_when_empty_seconds, 60);
        assert!(!defaults.official.enforce_whitelist);
        assert_eq!(defaults.official.op_permission_level, 4);
        assert!(defaults.official.enable_status);
        assert_eq!(defaults.official.chat_spam_threshold_seconds, 10);
        assert_eq!(defaults.official.command_spam_threshold_seconds, 10);
        // 缺省是性能优先（用户 2026-12-01 定的准则）：实体线程自动、推挤上限 8、
        // 降频 32 / 休眠 64、寻路阶段和失败冷却开、两种村民降频开。
        // Performance first by default (user decision, 2026-12-01).
        assert_eq!(defaults.bamboo.entity_threads, 0, "0 = 自动");
        assert_eq!(
            defaults.bamboo.resolved_entity_threads(),
            recommended_entity_threads()
        );
        assert_eq!(defaults.bamboo.max_entity_collisions, 8);
        assert_eq!(defaults.bamboo.mob_throttle_distance, 32);
        assert_eq!(defaults.bamboo.mob_sleep_distance, 64);
        assert_eq!(defaults.bamboo.mob_wakeups_scale, 1);
        assert!(defaults.bamboo.mob_pathfinding_phase);
        assert_eq!(defaults.bamboo.mob_pathfinding_budget, 0);
        assert!(defaults.bamboo.mob_pathfinding_fail_cooldown);
        assert!(defaults.bamboo.villager_lobotomize);
        assert_eq!(defaults.bamboo.villager_lobotomize_interval, 100);
        assert!(defaults.bamboo.villager_lobotomize_wait_trade_lock);
        assert_eq!(defaults.bamboo.villager_sleep_brain_interval, 5);
        assert!(!defaults.bamboo.redstone_cache);
        assert_eq!(defaults.bamboo.chunk_worker_threads, 0, "0 = 自动");
        assert!(defaults.bamboo.spawn_per_player_cap);
        assert_eq!(defaults.bamboo.director_mode, DirectorMode::Thread);
        assert_eq!(defaults.bamboo.deliveries_per_tick, 64);
        assert_eq!(defaults.bamboo.reclaims_per_tick, 64);
        assert_eq!(defaults.bamboo.island_threads, recommended_island_threads());
        assert!((2..=8).contains(&defaults.bamboo.island_threads));
        // 多岛在第 10 步验收后缺省打开（岛的实施计划第 6 节第 10 步）。
        // Multi-island is on by default once step 10 is accepted (island plan, 6).
        assert!(defaults.bamboo.islands);
        assert_eq!(defaults.bamboo.forwarding, ForwardingMode::Off);
    }

    #[test]
    fn first_start_writes_both_files_with_all_defaults() {
        let dir = Temp::new();
        let files = load_or_create(dir.path(), true).unwrap();
        let mut defaults = ConfigFiles::default();
        let secret = &files.official.management.secret;
        assert_eq!(secret.len(), 40);
        assert!(secret.bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(secret, &defaults.official.management.secret);
        defaults.official.management.secret.clone_from(secret);
        assert_eq!(files, defaults);
        let properties = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(properties.starts_with("#Minecraft server properties\n"));
        for (key, value) in OFFICIAL_DEFAULTS {
            let value = if *key == "management-server-secret" {
                secret.as_str()
            } else {
                *value
            };
            assert!(
                properties.contains(&format!("{}={}\n", escape_key(key), escape_value(value))),
                "missing {key} in {properties}"
            );
        }
        // 只写保留可见的几项；高级项不写，缺省直接取性能值。
        // Only the visible keys are written; advanced keys keep their defaults unwritten.
        let bamboo = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();
        for key in VISIBLE_KEYS {
            assert!(bamboo.contains(&format!("\n{key} = ")), "missing {key}");
        }
        for key in ADVANCED_KEYS {
            assert!(
                !bamboo.contains(&format!("{key} =")),
                "{key} should not be written"
            );
        }
        assert!(!bamboo.starts_with(OLD_HEADER));
        // 每一项上方都有中文说明缺省值。
        assert!(bamboo.contains("缺省 30"));
        assert!(bamboo.contains("缺省 1024"));
        assert!(bamboo.contains("entity_threads = 0\n"));
        assert!(bamboo.contains("max_entity_collisions = 8\n"));
        assert!(bamboo.contains("mob_throttle_distance = 32\n"));
        assert!(bamboo.contains("mob_sleep_distance = 64\n"));
        // 再启动一次文件一字不变。
        // Starting again leaves the file byte for byte the same.
        load_or_create(dir.path(), true).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap(),
            bamboo
        );
    }

    /// 手写的高级项照样生效，写回时原样保留，值等于缺省也不丢；没写的高级项不会被补上。
    ///
    /// A hand-written advanced key takes effect and survives write-back, even
    /// when equal to its default; unwritten advanced keys are not added.
    #[test]
    fn hand_written_advanced_keys_take_effect_and_are_kept() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(BAMBOO_FILE),
            "mob_pathfinding_phase = false\nvillager_lobotomize = true\nisland_threads = 0\n",
        )
        .unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        assert!(!files.bamboo.mob_pathfinding_phase);
        assert!(files.bamboo.villager_lobotomize);
        assert_eq!(files.bamboo.island_threads, 0);
        let config = files.to_server_config(dir.path());
        assert!(!config.mob_pathfinding_phase);
        assert_eq!(
            config.island_threads,
            island_threads_from_env().unwrap_or(0)
        );
        let text = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();
        assert!(text.contains("\nmob_pathfinding_phase = false\n"));
        assert!(
            text.contains("\nvillager_lobotomize = true\n"),
            "值等于缺省也照写回"
        );
        assert!(text.contains("\nisland_threads = 0\n"));
        assert!(!text.contains("villager_sleep_brain_interval"));
        for key in VISIBLE_KEYS {
            assert!(text.contains(&format!("\n{key} = ")), "missing {key}");
        }
        assert_eq!(read(dir.path()).unwrap(), files);
        assert!(
            files
                .non_defaults()
                .contains(&"mob_pathfinding_phase=false".to_owned())
        );
    }

    /// 老版本写出的文件（第一行是老注释、全部键连同缺省值）：值等于老缺省的键取现在的
    /// 性能缺省，用户改过的值照留；写回后是新格式。
    ///
    /// A file from an older version (the old first line, every key with its
    /// default): keys equal to the old defaults take today's performance
    /// defaults, changed values stay, and write-back uses the new layout.
    #[test]
    fn an_old_file_takes_the_new_defaults_but_keeps_changed_values() {
        let dir = Temp::new();
        let old = format!(
            "{OLD_HEADER}\n# 改完要重启服务端才生效。\n\npre_play_timeout_seconds = 30\n\
             max_pre_play_connections = 1024\nkeep_alive_seconds = 20\nforwarding = \"off\"\n\
             forwarding_secret = \"\"\nauth_connect_timeout_seconds = 5\nauth_read_timeout_seconds = 5\n\
             entity_threads = 0\nmax_entity_collisions = 0\nmob_throttle_distance = 0\n\
             mob_sleep_distance = 48\nmob_wakeups_scale = 1\nmob_pathfinding_phase = false\n\
             mob_pathfinding_budget = 0\nmob_pathfinding_fail_cooldown = false\n\
             villager_lobotomize = false\nvillager_lobotomize_interval = 200\n\
             villager_lobotomize_wait_trade_lock = true\nvillager_sleep_brain_interval = 0\n\
             redstone_cache = false\nchunk_worker_threads = 0\ndirector_mode = \"thread\"\n\
             worldgen_terrain_cache_mb = 128\nworldgen_feature_cache_mb = 64\n\
             worldgen_cache_idle_seconds = 30\nspawn_per_player_cap = true\n\
             deliveries_per_tick = 64\nreclaims_per_tick = 64\nisland_threads = {}\n\
             islands = true\nisland_dead_seconds = 30\nlog_level = \"info\"\n\
             log_file_level = \"\"\nlog_filter = \"\"\n",
            recommended_island_threads()
        );
        fs::write(dir.path().join(BAMBOO_FILE), old).unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        let defaults = BambooConfig::default();
        // 老缺省 → 新缺省。
        assert_eq!(files.bamboo.max_entity_collisions, 8);
        assert_eq!(files.bamboo.mob_throttle_distance, 32);
        assert!(files.bamboo.mob_pathfinding_phase);
        assert!(files.bamboo.mob_pathfinding_fail_cooldown);
        assert!(files.bamboo.villager_lobotomize);
        assert_eq!(files.bamboo.villager_sleep_brain_interval, 5);
        assert_eq!(files.bamboo.island_threads, defaults.island_threads);
        assert_eq!(files.bamboo.worldgen_cache, defaults.worldgen_cache);
        // 用户改过的照留。
        assert_eq!(files.bamboo.keep_alive_interval, Duration::from_secs(20));
        assert_eq!(files.bamboo.mob_sleep_distance, 48);
        assert_eq!(files.bamboo.villager_lobotomize_interval, 200);
        let text = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();
        assert!(!text.starts_with(OLD_HEADER));
        assert!(text.contains("\nvillager_lobotomize_interval = 200\n"));
        assert!(!text.contains("mob_pathfinding_phase"));
        assert!(!text.contains("island_threads"));
        // 写回之后就是新格式，再启动不会再动用户的值。
        // After the write-back it is the new layout; later starts keep every value.
        assert_eq!(load_or_create(dir.path(), true).unwrap(), files);
    }

    /// 不是老版本写出的文件（没有老注释）里写的值，哪怕等于老缺省也照用。
    ///
    /// A file not written by an older version (no old comment) keeps every
    /// value, even one equal to an old default.
    #[test]
    fn a_file_without_the_old_header_keeps_exact_values() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(BAMBOO_FILE),
            "entity_threads = 1\nmax_entity_collisions = 0\nmob_throttle_distance = 0\n\
             mob_sleep_distance = 0\nmob_pathfinding_phase = false\nvillager_lobotomize = false\n\
             villager_sleep_brain_interval = 0\nmob_pathfinding_fail_cooldown = false\n",
        )
        .unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        let config = files.to_server_config(dir.path());
        assert_eq!(config.entity_threads, 0, "1 = 不并行，走串行驱动");
        assert_eq!(config.max_entity_collisions, 0);
        assert_eq!(config.mob_throttle_distance, 0);
        assert_eq!(config.mob_sleep_distance, 0);
        assert!(!config.mob_pathfinding_phase);
        assert!(!config.mob_pathfinding_fail_cooldown);
        assert!(!config.villager_lobotomize);
        assert_eq!(config.villager_sleep_brain_interval, 0);
        assert_eq!(read(dir.path()).unwrap(), files);
    }

    #[test]
    fn round_trip_is_byte_identical_and_keeps_unimplemented_keys() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        files.official.motd = "a=b:c 中文 \\z".to_owned();
        files.official.view_distance = 12;
        files.official.online_mode = false;
        files.official.server_ip = "127.0.0.1".to_owned();
        files.official.server_port = 25999;
        files.official.level_name = "survival".to_owned();
        files
            .official
            .passthrough
            .push(("my-custom-key".to_owned(), "keep=this".to_owned()));
        files.bamboo.entity_threads = 4;
        files.bamboo.mob_throttle_distance = 32;
        files.bamboo.mob_sleep_distance = 64;
        files.bamboo.mob_wakeups_scale = 2;
        files.bamboo.mob_pathfinding_phase = true;
        files.bamboo.mob_pathfinding_budget = 8192;
        files.bamboo.mob_pathfinding_fail_cooldown = true;
        files.bamboo.forwarding = ForwardingMode::Modern;
        files.bamboo.forwarding_secret = "s\"ec\\ret".to_owned();
        files.bamboo.director_mode = DirectorMode::Tick;
        files.bamboo.deliveries_per_tick = 0;
        files.bamboo.island_threads = 0;
        write(dir.path(), &files).unwrap();
        let properties = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        let bamboo = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();

        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded, files);
        write(dir.path(), &loaded).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap(),
            properties
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap(),
            bamboo
        );
        assert_eq!(loaded.unsupported_keys().len(), 5);
        assert_eq!(loaded.unknown_keys(), ["my-custom-key"]);
        assert_eq!(world_dir(dir.path(), &loaded), dir.path().join("survival"));
    }

    #[test]
    fn official_illegal_values_fall_back_per_key_like_vanilla() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "view-distance=abc\nmax-players=-1\nnetwork-compression-threshold=x\nserver-port=99999\nonline-mode=YES\nmotd=hello\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.official.view_distance, 10);
        assert_eq!(loaded.official.max_players, 20);
        assert_eq!(loaded.official.compression_threshold, 256);
        assert_eq!(loaded.official.server_port, 25565);
        // Boolean.valueOf 只有忽略大小写的 true 是真。
        assert!(!loaded.official.online_mode);
        assert_eq!(loaded.official.motd, "hello");
        // 写回时坏值换成默认值，缺失的键补齐。
        load_or_create(dir.path(), true).unwrap();
        let text = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(text.contains("view-distance=10\n"));
        assert!(text.contains("max-players=20\n"));
        assert!(text.contains("server-port=25565\n"));
        assert!(text.contains("white-list=false\n"));
    }

    /// 旧版本写进文件却从不生效的 `white-list=true` 只在名单为空时关一次；名单有人、
    /// 新版本写过的目录、官方迁来的目录都照字面执行。
    ///
    /// The never-applied `white-list=true` of older versions is turned off once, and only
    /// with an empty list; every other directory takes the file literally.
    #[test]
    fn the_whitelist_switch_is_read_and_old_unused_defaults_migrate_once() {
        let on = |dir: &Path| load_or_create(dir, true).unwrap().official.white_list;
        let set = |dir: &Path| {
            fs::write(dir.join(PROPERTIES_FILE), "white-list=true\n").unwrap();
        };
        let fresh = Temp::new();
        assert!(!on(fresh.path()));

        let old = Temp::new();
        set(old.path());
        fs::write(old.path().join(BAMBOO_FILE), "entity_threads = 0\n").unwrap();
        assert!(!read(old.path()).unwrap().official.white_list);
        assert!(!on(old.path()));
        // 迁移过一次之后，OP 自己开的空白名单（维护模式）重启仍然有效。
        // After migrating, an operator's own empty whitelist survives a restart.
        store_property(old.path(), "white-list", "true").unwrap();
        assert!(on(old.path()));

        let listed = Temp::new();
        set(listed.path());
        fs::write(listed.path().join(BAMBOO_FILE), "entity_threads = 0\n").unwrap();
        fs::write(
            listed.path().join("whitelist.json"),
            r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch"}]"#,
        )
        .unwrap();
        assert!(on(listed.path()));

        let vanilla = Temp::new();
        set(vanilla.path());
        assert!(on(vanilla.path()));
    }

    #[test]
    fn bamboo_illegal_values_fall_back_per_key() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(BAMBOO_FILE),
            "entity_threads = -1\nmax_entity_collisions = -3\nmob_throttle_distance = -9\nmob_sleep_distance = \"far\"\nmob_wakeups_scale = 99\nmob_pathfinding_phase = \"yes\"\nmob_pathfinding_budget = -1\nmob_pathfinding_fail_cooldown = 3\ndeliveries_per_tick = \"many\"\nkeep_alive_seconds = 99\ndirector_mode = \"subtick\"\nreclaims_per_tick = 16\nisland_threads = -2\nislands = \"false\"\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.bamboo.entity_threads, 0);
        assert_eq!(loaded.bamboo.max_entity_collisions, 8, "坏值回落到缺省");
        assert_eq!(loaded.bamboo.mob_throttle_distance, 32);
        assert_eq!(loaded.bamboo.mob_sleep_distance, 64);
        assert_eq!(loaded.bamboo.mob_wakeups_scale, 1, "超上限回落到缺省 1");
        assert!(loaded.bamboo.mob_pathfinding_phase);
        assert_eq!(loaded.bamboo.mob_pathfinding_budget, 0);
        assert!(loaded.bamboo.mob_pathfinding_fail_cooldown);
        assert_eq!(loaded.bamboo.deliveries_per_tick, 64);
        assert_eq!(loaded.bamboo.keep_alive_interval, Duration::from_secs(15));
        assert_eq!(
            loaded.bamboo.director_mode,
            DirectorMode::Thread,
            "坏的取值回落到缺省的 thread"
        );
        assert_eq!(loaded.bamboo.reclaims_per_tick, 16);
        assert_eq!(loaded.bamboo.island_threads, recommended_island_threads());
        assert!(loaded.bamboo.islands, "坏的多岛值回落到缺省的开");
    }

    /// `islands` 写进文件、读回来、到达 `ServerConfig`，`true` 和 `false` 都不丢。
    ///
    /// `islands` survives a file round trip and reaches `ServerConfig`, both
    /// when on and when off.
    #[test]
    fn islands_round_trip_and_reach_server_config() {
        let dir = Temp::new();
        for value in [true, false] {
            let mut files = ConfigFiles::default();
            files.bamboo.islands = value;
            write(dir.path(), &files).unwrap();
            assert_eq!(read(dir.path()).unwrap().bamboo.islands, value);
            assert_eq!(
                read(dir.path())
                    .unwrap()
                    .to_server_config(dir.path())
                    .islands,
                islands_from_env().unwrap_or(value)
            );
        }
    }

    /// `island_dead_seconds` 写进文件、读回来、到达 `ServerConfig`；超出 5 到 3600 的值
    /// 回落到缺省 30。
    ///
    /// `island_dead_seconds` survives a file round trip and reaches
    /// `ServerConfig`; values outside 5 to 3600 fall back to the default 30.
    #[test]
    fn island_dead_seconds_round_trip_and_reach_server_config() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        assert_eq!(files.bamboo.island_dead_timeout, Duration::from_secs(30));
        files.bamboo.island_dead_timeout = Duration::from_secs(90);
        write(dir.path(), &files).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.bamboo.island_dead_timeout, Duration::from_secs(90));
        assert_eq!(
            loaded.to_server_config(dir.path()).island_dead_timeout,
            Duration::from_secs(island_dead_seconds_from_env().unwrap_or(90))
        );
        assert!(
            loaded
                .non_defaults()
                .contains(&"island_dead_seconds=90".to_owned())
        );
        for bad in ["1", "4000", "\"x\""] {
            fs::write(
                dir.path().join(BAMBOO_FILE),
                format!("island_dead_seconds = {bad}\n"),
            )
            .unwrap();
            assert_eq!(
                read(dir.path()).unwrap().bamboo.island_dead_timeout,
                Duration::from_secs(30),
                "{bad} 回落到缺省"
            );
        }
    }

    /// 日志级别和过滤指令写进文件、读回来；拼错的级别回落到 info。
    ///
    /// The log level and filter round-trip through the file; a misspelled level
    /// falls back to info.
    #[test]
    fn log_config_round_trips_and_rejects_an_unknown_level() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        assert_eq!(files.bamboo.log_level, "info");
        assert!(files.bamboo.log_filter.is_empty());
        files.bamboo.log_level = "debug".to_owned();
        files.bamboo.log_file_level = "trace".to_owned();
        files.bamboo.log_filter = "mc_bamboo_game::director=trace".to_owned();
        write(dir.path(), &files).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.bamboo.log_level, "debug");
        assert_eq!(loaded.bamboo.log_file_level, "trace");
        assert_eq!(loaded.bamboo.log_filter, "mc_bamboo_game::director=trace");
        assert!(
            loaded
                .non_defaults()
                .contains(&"log_level=debug".to_owned())
        );
        assert!(
            loaded
                .non_defaults()
                .iter()
                .any(|line| line.starts_with("log_filter="))
        );
        fs::write(
            dir.path().join(BAMBOO_FILE),
            "log_level = \"verbose\"\nlog_file_level = \"loud\"\nlog_filter = 3\n",
        )
        .unwrap();
        let bad = read(dir.path()).unwrap();
        assert_eq!(bad.bamboo.log_level, "info");
        assert!(bad.bamboo.log_file_level.is_empty());
        assert!(bad.bamboo.log_filter.is_empty());
    }

    /// 代理转发写错了不许启动（退回 `off` 会让离线模式的后端被人冒名直连），文件原样留着；
    /// 报错指到写错的那一行，不带出密钥。没用现代转发时不要求密钥。
    ///
    /// A mistake in proxy forwarding refuses the start (falling back to `off` would let anyone
    /// join an offline-mode backend under any name) and leaves the file alone; the error points at
    /// the line and never shows the secret. Only modern forwarding needs one.
    #[test]
    fn a_mistake_in_proxy_forwarding_stops_the_start() {
        for (toml, place, says) in [
            (
                "island_threads = 2\nforwarding = \"Modern\"\n",
                "第 2 行第 14 列",
                "只能写",
            ),
            ("forwarding = true\n", "第 1 行第 14 列", "只能写"),
            ("forwarding = \"modern\"\n", "第 1 行第 14 列", "没有填"),
            (
                "forwarding_secret = \"\"\nforwarding = \"modern\"\n",
                "第 1 行第 21 列",
                "没有填",
            ),
            (
                "forwarding = \"modern\"\n\nforwarding_secret = 12345\n",
                "第 3 行第 21 列",
                "没有填",
            ),
        ] {
            let dir = Temp::new();
            let file = dir.path().join(BAMBOO_FILE);
            fs::write(&file, toml).unwrap();
            let error = load_or_create(dir.path(), true).unwrap_err().to_string();
            for part in [
                file.to_str().unwrap(),
                place,
                says,
                "forwarding",
                "服务器没有启动，文件没有改动",
            ] {
                assert!(error.contains(part), "{part} / {error}");
            }
            assert!(!error.contains("12345"), "{error}");
            assert_eq!(read(dir.path()).unwrap_err().to_string(), error);
            assert_eq!(fs::read_to_string(&file).unwrap(), toml);
        }
        for (toml, mode) in [
            ("forwarding = \"legacy\"\n", ForwardingMode::Legacy),
            ("forwarding = \"off\"\n", ForwardingMode::Off),
            (
                "forwarding = \"modern\"\nforwarding_secret = \"abc\"\n",
                ForwardingMode::Modern,
            ),
        ] {
            let dir = Temp::new();
            fs::write(dir.path().join(BAMBOO_FILE), toml).unwrap();
            assert_eq!(read(dir.path()).unwrap().bamboo.forwarding, mode);
        }
    }

    /// 读不懂的 `bamboo.toml` 不许启动，两份文件都原样留着；报错说清哪个文件、第几行第几列、
    /// 那一行写了什么、怎么办。
    ///
    /// An unreadable `bamboo.toml` refuses the start and leaves both files alone; the error names
    /// the file, line and column, what the line says and what to do.
    #[test]
    fn a_broken_toml_stops_the_start_and_keeps_both_files() {
        let properties = "level-name=my world\nwhite-list=true\n";
        for (toml, place, line) in [
            (
                "# mine\nforwarding_secret = \"abc\"\nforwarding = modern\n".as_bytes(),
                "第 3 行第 14 列",
                "forwarding = modern",
            ),
            (
                b"redstone_cache = yes\n",
                "第 1 行第 18 列",
                "redstone_cache = yes",
            ),
            (
                b"island_threads = 4\nforwarding off\n",
                "第 2 行第 12 列",
                "forwarding off",
            ),
            (
                b"island_threads = 4\nlog_filter = \"\xc4\xe3\"\n",
                "第 2 行第 15 列",
                "log_filter",
            ),
        ] {
            let dir = Temp::new();
            fs::write(dir.path().join(PROPERTIES_FILE), properties).unwrap();
            let file = dir.path().join(BAMBOO_FILE);
            fs::write(&file, toml).unwrap();
            let error = load_or_create(dir.path(), true).unwrap_err().to_string();
            for part in [
                file.to_str().unwrap(),
                place,
                line,
                "服务器没有启动，文件没有改动",
                "启动",
            ] {
                assert!(error.contains(part), "{part} / {error}");
            }
            assert_eq!(read(dir.path()).unwrap_err().to_string(), error);
            assert_eq!(fs::read(&file).unwrap(), toml);
            assert_eq!(
                fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap(),
                properties
            );
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }

    /// 坏在 `server.properties` 时一样：`\\u` 写坏（官方也起不来）、存成 UTF-16。
    ///
    /// The same for `server.properties`: a malformed `\\u` (vanilla does not start either) and a
    /// file saved as UTF-16.
    #[test]
    fn broken_properties_stop_the_start_and_keep_both_files() {
        let utf16: Vec<u8> = "\u{feff}motd=hi\r\nlevel-name=mine\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for (bytes, place, reason) in [
            (
                &b"level-name=mine\nresource-pack=C:\\users\\pack.zip\n"[..],
                "第 2 行第 17 列",
                "\\u 后面要跟四位十六进制数",
            ),
            (&utf16, "第 1 行第 4 列", "UTF-16"),
        ] {
            let dir = Temp::new();
            let file = dir.path().join(PROPERTIES_FILE);
            fs::write(&file, bytes).unwrap();
            fs::write(dir.path().join(BAMBOO_FILE), "island_threads = 3\n").unwrap();
            let error = load_or_create(dir.path(), true).unwrap_err().to_string();
            for part in [file.to_str().unwrap(), place, reason, "文件没有改动"] {
                assert!(error.contains(part), "{part} / {error}");
            }
            assert_eq!(fs::read(&file).unwrap(), bytes);
            assert_eq!(
                fs::read(dir.path().join(BAMBOO_FILE)).unwrap(),
                b"island_threads = 3\n"
            );
        }
    }

    /// 读不了的文件（没有权限、是个文件夹、链接断了）也不许当成没有。
    ///
    /// A file that cannot be read (no permission, a folder, a dangling link) is not a missing one.
    #[test]
    fn a_file_that_cannot_be_read_stops_the_start() {
        for name in [PROPERTIES_FILE, BAMBOO_FILE] {
            let dir = Temp::new();
            let file = dir.path().join(name);
            fs::create_dir(&file).unwrap();
            let error = load_or_create(dir.path(), true).unwrap_err().to_string();
            assert!(error.contains(file.to_str().unwrap()), "{error}");
            assert!(error.contains("文件没有改动"), "{error}");
            fs::remove_dir(&file).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::{PermissionsExt, symlink};
                symlink(dir.path().join("gone"), &file).unwrap();
                load_or_create(dir.path(), true).unwrap_err();
                assert!(!dir.path().join("gone").exists());
                fs::remove_file(&file).unwrap();
                fs::write(&file, "secret = 1\n").unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o0)).unwrap();
                // root 不受权限限制。 / Permissions do not bind root.
                if fs::read(&file).is_err() {
                    let error = load_or_create(dir.path(), true).unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
                    assert_eq!(fs::read(&file).unwrap(), b"secret = 1\n");
                }
            }
        }
    }

    /// 官方 `Settings.loadFromFile`：UTF-8 解不开就整份按 ISO-8859-1 读。中文会变成乱码，
    /// 所以要说出是哪几个键。
    ///
    /// Vanilla `Settings.loadFromFile`: a file that is not UTF-8 is read as ISO-8859-1. That
    /// garbles anything but Western European text, so the affected keys are named.
    #[test]
    fn properties_that_are_not_utf8_are_read_as_latin1_like_vanilla() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            b"motd=caf\xe9\nlevel-name=mine\n",
        )
        .unwrap();
        let (files, log) = captured(|| load_or_create(dir.path(), true).unwrap());
        assert_eq!(files.official.motd, "café");
        assert_eq!(files.official.level_name, "mine");
        assert!(
            log.contains("ISO-8859-1") && log.contains("keys=motd"),
            "{log}"
        );
        assert!(
            fs::read_to_string(dir.path().join(PROPERTIES_FILE))
                .unwrap()
                .contains("motd=café\n")
        );
    }

    /// 键名写错的项（最怕是转发密钥）没有起作用，但启动不能把它删掉，还要说出来。
    ///
    /// Misspelt keys (a forwarding secret above all) have no effect, but a start must not delete
    /// them, and must say so.
    #[test]
    fn unknown_toml_keys_survive_a_start_and_are_reported() {
        let dir = Temp::new();
        let text = "forwarding-secret = \"kept\"\nisland_threads = 3\n\n[old]\nname = \"x\"\n";
        fs::write(dir.path().join(BAMBOO_FILE), text).unwrap();
        for _ in 0..2 {
            let (files, log) = captured(|| {
                let files = load_or_create(dir.path(), true).unwrap();
                log_startup(dir.path(), &files);
                files
            });
            assert_eq!(files.bamboo.island_threads, 3);
            assert!(
                log.contains("WARN") && log.contains("keys=forwarding-secret, old"),
                "{log}"
            );
            assert!(!log.contains("kept"), "{log}");
            let saved = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();
            assert!(saved.contains("forwarding-secret = \"kept\"\n"), "{saved}");
            assert!(saved.contains("[old]\nname = \"x\"\n"), "{saved}");
        }
    }

    /// 官方的开关只认 `true`，别的都当关；写了 `yes`、`on` 的要告诉他没打开。
    ///
    /// Official switches only know `true`; whoever wrote `yes` or `on` is told it stayed off.
    #[test]
    fn switches_that_are_neither_true_nor_false_are_reported() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "white-list=yes\nhardcore=TRUE\nallow-flight=False\nenable-query=true \nmax-tick-time=1m\nrate-limit=ten\n",
        )
        .unwrap();
        let (files, log) = captured(|| load_or_create(dir.path(), true).unwrap());
        assert!(!files.official.white_list);
        assert!(files.official.hardcore);
        assert!(!files.official.enable_query);
        for (key, original) in [
            ("white-list", "yes"),
            ("enable-query", "true "),
            ("max-tick-time", "1m"),
            ("rate-limit", "ten"),
        ] {
            assert!(
                log.contains(&format!("key=\"{key}\" original=\"{original}\"")),
                "{key}: {log}"
            );
        }
        for key in ["hardcore", "allow-flight"] {
            assert!(!log.contains(&format!("\"{key}\"")), "{log}");
        }
    }

    /// 写回不改权限：这两份文件里有密钥。
    ///
    /// Writing back keeps the permissions: both files hold secrets.
    #[cfg(unix)]
    #[test]
    fn a_start_keeps_the_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Temp::new();
        for name in [PROPERTIES_FILE, BAMBOO_FILE] {
            let file = dir.path().join(name);
            fs::write(&file, "").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        load_or_create(dir.path(), true).unwrap();
        for name in [PROPERTIES_FILE, BAMBOO_FILE] {
            let metadata = fs::metadata(dir.path().join(name)).unwrap();
            assert!(metadata.len() > 0);
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn custom_world_preset_survives_until_pack_loading() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        for (level, settings, key, present) in [
            ("DEMO:RIDGES", "{}", "demo:ridges", false),
            ("flat", "{}", "minecraft:flat", false),
            ("flat", r#"{"layers":[]}"#, "minecraft:flat", true),
        ] {
            files.official.level_type = level.into();
            files.official.generator_settings = settings.into();
            let selection = files.to_server_config(dir.path()).world_preset.unwrap();
            assert_eq!(selection.key, key);
            assert_eq!(selection.override_flat, present);
        }
    }

    #[test]
    fn world_gen_keys_round_trip_and_reach_server_config() {
        use mc_bamboo_game::world_options::LevelType;
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        files.official.level_seed = "123456789".to_owned();
        files.official.level_type = "minecraft:amplified".to_owned();
        files.official.generator_settings =
            r#"{"layers":[{"block":"minecraft:stone","height":2}],"biome":"minecraft:desert"}"#
                .to_owned();
        files.official.generate_structures = false;
        write(dir.path(), &files).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.official, files.official);
        let config = loaded.to_server_config(dir.path());
        assert_eq!(config.world_gen.seed, 123456789);
        assert_eq!(config.world_gen.level_type, LevelType::Amplified);
        assert!(!config.world_gen.generate_structures);
        assert_eq!(config.world_gen.flat.layers.len(), 1);
    }

    #[test]
    fn server_config_carries_every_value_and_the_list_directory() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        files.official.view_distance = 16;
        files.bamboo.entity_threads = 8;
        files.bamboo.max_entity_collisions = 8;
        files.bamboo.mob_throttle_distance = 32;
        files.bamboo.mob_sleep_distance = 64;
        files.bamboo.mob_wakeups_scale = 3;
        files.bamboo.deliveries_per_tick = 32;
        files.bamboo.island_threads = 3;
        let config = files.to_server_config(dir.path());
        assert_eq!(config.view_distance, 16);
        assert_eq!(config.entity_threads, 8);
        assert_eq!(config.max_entity_collisions, 8);
        assert_eq!(config.mob_throttle_distance, 32);
        assert_eq!(config.mob_sleep_distance, 64);
        assert_eq!(config.mob_wakeups_scale, 3);
        // 环境变量 `BAMBOO_ISLAND_THREADS` 设了就盖过文件（整套测试可能整进程设成 0）。
        // The environment variable overrides the file (a test run may set it to 0).
        assert_eq!(
            config.island_threads,
            island_threads_from_env().unwrap_or(3)
        );
        assert_eq!(config.mail_budget.deliveries, 32);
        assert_eq!(config.list_directory, dir.path());
        // session server 地址只能由代码指定，不出现在任何配置文件里。
        assert_eq!(
            config.session_server_url,
            ServerConfig::default().session_server_url
        );
        // `entity_threads`：0 = 自动，1 = 串行驱动（`ServerConfig` 里的 0）。
        // `entity_threads`: 0 is automatic, 1 the serial driver (0 in `ServerConfig`).
        files.bamboo.entity_threads = 0;
        assert_eq!(
            files.to_server_config(dir.path()).entity_threads,
            recommended_entity_threads()
        );
        files.bamboo.entity_threads = 1;
        assert_eq!(files.to_server_config(dir.path()).entity_threads, 0);
    }

    #[test]
    fn game_keys_parse_like_vanilla_and_reach_the_server_config() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "difficulty=2\ngamemode=1\nforce-gamemode=true\nhardcore=TRUE\nspawn-protection=0\nsimulation-distance=3\n\
             allow-flight=true\npause-when-empty-seconds=-1\nplayer-idle-timeout=7\nenforce-whitelist=true\n\
             op-permission-level=9\nenable-status=false\nchat-spam-threshold-seconds=3\n\
             command-spam-threshold-seconds=0\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        let config = loaded.to_server_config(dir.path());
        let properties = config.properties;
        assert_eq!(properties.difficulty, Some(Difficulty::Normal));
        assert_eq!(properties.game_mode, Some(GameMode::Creative));
        assert!(properties.force_game_mode);
        assert!(properties.hardcore);
        assert_eq!(properties.spawn_protection, 0);
        assert_eq!(properties.simulation_distance, 3);
        assert!(properties.allow_flight);
        assert_eq!(properties.player_idle_timeout, 7);
        assert_eq!(properties.pause_when_empty_seconds, -1);
        assert!(properties.enforce_whitelist);
        assert_eq!(properties.op_permission_level, 4);
        assert_eq!(properties.chat_spam_threshold_seconds, 3);
        assert_eq!(properties.command_spam_threshold_seconds, 0);
        assert!(!config.enable_status);
        assert_eq!(config.properties_directory.as_deref(), Some(dir.path()));
        // 写回时编号换成名字、越界的权限等级夹回 4（官方的 serializer）。
        // Written back, ids become names and the out-of-range level is clamped to 4.
        write(dir.path(), &loaded).unwrap();
        let text = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(text.contains("difficulty=normal\n"));
        assert!(text.contains("gamemode=creative\n"));
        assert!(text.contains("op-permission-level=4\n"));
        assert!(text.contains("hardcore=true\n"));
        assert_eq!(read(dir.path()).unwrap(), loaded);
        let changed = loaded.non_defaults();
        assert!(changed.contains(&"difficulty=normal".to_owned()));
        assert!(changed.contains(&"enable-status=false".to_owned()));
    }

    #[test]
    fn bad_game_keys_fall_back_like_vanilla() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "difficulty=Hard\ngamemode=hardcore\nspawn-protection=x\nop-permission-level=owner\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        // `Difficulty.byName` 区分大小写，查不到用默认 EASY；`GameType.byName` 查不到是生存。
        // `Difficulty.byName` is case sensitive and falls back to EASY; an unknown
        // `GameType` name is survival.
        assert_eq!(loaded.official.difficulty, Difficulty::Easy);
        assert_eq!(loaded.official.game_mode, GameMode::Survival);
        assert_eq!(loaded.official.spawn_protection, 16);
        assert_eq!(loaded.official.op_permission_level, 4);
    }

    /// `max-world-size`：坏值用默认 29999984，读到的值夹到 1..=29999984，写回夹过的值，
    /// 交给世界线程的属性里也是夹过的。
    ///
    /// `max-world-size`: a bad value takes the default 29999984, a read value is clamped
    /// to 1..=29999984 and written back clamped, and the world thread gets it clamped too.
    #[test]
    fn max_world_size_is_clamped_like_vanilla() {
        for (text, expected) in [
            ("max-world-size=1000\n", 1000),
            ("max-world-size=50000000\n", 29_999_984),
            ("max-world-size=0\n", 1),
            ("max-world-size=-7\n", 1),
            ("max-world-size=wide\n", 29_999_984),
        ] {
            let dir = Temp::new();
            fs::write(dir.path().join(PROPERTIES_FILE), text).unwrap();
            let loaded = read(dir.path()).unwrap();
            assert_eq!(loaded.official.max_world_size, expected, "{text}");
            assert_eq!(
                loaded.official.game_properties().max_world_size,
                expected,
                "{text}"
            );
            assert!(
                loaded
                    .official
                    .to_properties()
                    .contains(&format!("max-world-size={expected}\n")),
                "{text}"
            );
        }
    }

    #[test]
    fn the_idle_timeout_is_written_back() {
        let dir = Temp::new();
        load_or_create(dir.path(), true).unwrap();
        store_property(dir.path(), "player-idle-timeout", "12").unwrap();
        let text = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(text.contains("player-idle-timeout=12\n"));
        assert_eq!(read(dir.path()).unwrap().official.player_idle_timeout, 12);
        // 别的键不受影响。
        // Other keys are untouched.
        assert!(text.contains("motd=A Minecraft Server\n"));
    }

    #[test]
    fn management_writes_preserve_other_settings_and_signed_values() {
        let dir = Temp::new();
        let file = dir.path().join(PROPERTIES_FILE);
        fs::write(
            &file,
            "# comment\nextra\u{3000}value\nmotd=old\nmotd=older\n",
        )
        .unwrap();
        store_property(dir.path(), "max-players", "-1").unwrap();
        store_property(dir.path(), "view-distance", "512").unwrap();
        let motd = " 宣言\nline\u{c}key=value:ok\\";
        store_property(dir.path(), "motd", motd).unwrap();
        let saved = fs::read_to_string(&file).unwrap();
        assert!(saved.starts_with("# comment\nextra\u{3000}value\n"));
        assert!(saved.contains("max-players=-1\n"));
        assert!(saved.contains("view-distance=512\n"));
        assert_eq!(saved.matches("motd=").count(), 1);
        let line = saved
            .lines()
            .find(|line| line.starts_with("motd="))
            .unwrap();
        assert_eq!(split_property(line).unwrap().1, motd);
    }

    #[test]
    fn management_properties_round_trip_without_logging_credentials() {
        let dir = Temp::new();
        let file = dir.path().join(PROPERTIES_FILE);
        let initial = load_or_create(dir.path(), true).unwrap();
        assert!(initial.to_server_config(dir.path()).management.is_none());
        assert_eq!(read(dir.path()).unwrap(), initial);
        let key = "a7".repeat(20);
        fs::write(&file,format!("management-server-enabled=true\nmanagement-server-host=127.0.0.1\nmanagement-server-port=39251\nmanagement-server-secret={key}\nmanagement-server-allowed-origins=https://example.org\nmanagement-server-tls-enabled=false\nmanagement-server-tls-keystore=local.p12\nmanagement-server-tls-keystore-password=privatepass\nstatus-heartbeat-interval=7\n")).unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        assert_eq!(read(dir.path()).unwrap(), files);
        let management = files.to_server_config(dir.path()).management.unwrap();
        assert_eq!(management.host, "127.0.0.1");
        assert_eq!(management.port, 39251);
        assert_eq!(management.secret, key);
        assert_eq!(management.allowed_origins, "https://example.org");
        assert!(!management.tls_enabled);
        assert_eq!(management.keystore, "local.p12");
        assert_eq!(management.keystore_password, "privatepass");
        assert_eq!(management.heartbeat, 7);
        let report = format!("{management:?} {:?}", files.non_defaults());
        assert!(!report.contains(&key) && !report.contains("privatepass"));
    }

    #[test]
    fn query_switch_and_port_reach_the_listener() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "enable-query=true\nquery.port=34271\n",
        )
        .unwrap();
        let config = read(dir.path()).unwrap().to_server_config(dir.path());
        assert!(config.enable_query);
        assert_eq!(config.query_port, 34271);
    }

    #[test]
    fn function_compilation_permission_uses_its_own_default_and_clamps_levels() {
        let dir = Temp::new();
        for (text, level) in [("bad", 2), ("-3", 0), ("1", 1), ("7", 4)] {
            fs::write(
                dir.path().join(PROPERTIES_FILE),
                format!("function-permission-level={text}\n"),
            )
            .unwrap();
            let files = read(dir.path()).unwrap();
            assert_eq!(
                files
                    .to_server_config(dir.path())
                    .properties
                    .function_permission_level,
                level
            );
            assert!(
                files
                    .official
                    .to_properties()
                    .contains(&format!("function-permission-level={level}\n"))
            );
        }
    }

    #[test]
    fn transfer_and_address_settings_round_trip_and_reach_the_server() {
        let dir = Temp::new();
        let path = dir.path().join(PROPERTIES_FILE);
        let defaults = read(dir.path()).unwrap().to_server_config(dir.path());
        assert!(!defaults.accepts_transfers);
        assert!(defaults.log_ips);
        fs::write(path, "accepts-transfers=true\nlog-ips=false\n").unwrap();
        let files = read(dir.path()).unwrap();
        let config = files.to_server_config(dir.path());
        assert!(config.accepts_transfers);
        assert!(!config.log_ips);
        write(dir.path(), &files).unwrap();
        assert_eq!(read(dir.path()).unwrap(), files);
        assert!(files.non_defaults().contains(&"log-ips=false".to_owned()));
        assert!(
            files
                .non_defaults()
                .contains(&"accepts-transfers=true".to_owned())
        );
    }

    #[test]
    fn server_operations_properties_reach_runtime_and_round_trip() {
        let dir = Temp::new();
        let defaults = read(dir.path()).unwrap().to_server_config(dir.path());
        assert_eq!(defaults.properties.max_tick_time, 60_000);
        assert_eq!(defaults.rate_limit, 0);
        assert_eq!(defaults.properties.simulation_distance, 10);
        assert_eq!(defaults.properties.entity_broadcast_range_percentage, 100);
        assert!(!defaults.enable_query && !defaults.enable_rcon);
        assert_eq!((defaults.query_port, defaults.rcon_port), (25565, 25575));
        assert!(defaults.rcon_password.is_empty());
        assert!(defaults.properties.broadcast_rcon_to_ops);
        fs::write(dir.path().join(PROPERTIES_FILE), concat!(
            "max-tick-time=9876543210\nrate-limit=33\nsimulation-distance=3\n",
            "entity-broadcast-range-percentage=1001\nfunction-permission-level=4\n",
            "enable-rcon=true\nrcon.port=34281\nrcon.password=sample\nbroadcast-rcon-to-ops=false\n",
            "enable-query=true\nquery.port=34271\n",
        )).unwrap();
        let files = read(dir.path()).unwrap();
        let config = files.to_server_config(dir.path());
        assert_eq!(config.properties.max_tick_time, 9_876_543_210);
        assert_eq!(config.rate_limit, 33);
        assert_eq!(config.properties.simulation_distance, 3);
        assert_eq!(config.properties.entity_broadcast_range_percentage, 1000);
        assert_eq!(config.properties.function_permission_level, 4);
        assert!(config.enable_rcon && config.enable_query);
        assert_eq!((config.rcon_port, config.query_port), (34281, 34271));
        assert_eq!(config.rcon_password, "sample");
        assert!(!config.properties.broadcast_rcon_to_ops);
        write(dir.path(), &files).unwrap();
        assert_eq!(read(dir.path()).unwrap(), files);
    }

    /// `initial-enabled-packs` / `initial-disabled-packs`：原文写回，按逗号切开交给新世界；
    /// 默认只选 `vanilla`。
    ///
    /// `initial-enabled-packs` / `initial-disabled-packs`: written back as is and split by
    /// commas for a new world; the default selects just `vanilla`.
    #[test]
    fn initial_data_packs_reach_the_world_and_round_trip() {
        let dir = Temp::new();
        let defaults = read(dir.path()).unwrap();
        // 默认文件里 `initial-disabled-packs=` 是空串，`Splitter` 切出一个空名字，和官方一样。
        // The default file has an empty `initial-disabled-packs=`; the splitter yields one
        // empty name, as in vanilla.
        let packs = defaults.to_server_config(dir.path()).initial_data_packs;
        assert_eq!(packs.enabled, ["vanilla"]);
        assert_eq!(packs.disabled, [""]);
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "initial-enabled-packs=vanilla, file/b\ninitial-disabled-packs=file/a\n",
        )
        .unwrap();
        let files = read(dir.path()).unwrap();
        let packs = files.to_server_config(dir.path()).initial_data_packs;
        assert_eq!(packs.enabled, ["vanilla", "file/b"]);
        assert_eq!(packs.disabled, ["file/a"]);
        write(dir.path(), &files).unwrap();
        let written = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(written.contains("initial-enabled-packs=vanilla, file/b\n"));
        assert!(written.contains("initial-disabled-packs=file/a\n"));
        assert!(
            files
                .unsupported_keys()
                .iter()
                .all(|key| !key.starts_with("initial-"))
        );
        assert!(
            files
                .non_defaults()
                .contains(&"initial-disabled-packs=file/a".to_owned())
        );
    }

    /// `enable-code-of-conduct`：关着时不看文件夹；开着时文件夹不在就开服失败（官方
    /// `Code of Conduct folder does not exist`）。只读 `.txt`，名字转小写当语言，按
    /// `readAllLines` 分行再用 `\n` 连起来，去掉 `§` 颜色代码。
    ///
    /// `enable-code-of-conduct`: off, the folder is not looked at; on, a missing folder fails
    /// the start (vanilla `Code of Conduct folder does not exist`). Only `.txt` files count,
    /// the lowercased name is the language, lines split like `readAllLines` are joined with
    /// `\n` and `§` colour codes are stripped.
    #[test]
    fn management_keys_reach_the_server_config_like_vanilla() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "management-server-enabled=true\nmanagement-server-host=0.0.0.0\nmanagement-server-port=25585\nmanagement-server-tls-enabled=false\nmanagement-server-allowed-origins=http\\://a,http\\://b\nstatus-heartbeat-interval=30\n",
        )
        .unwrap();
        let files = read(dir.path()).unwrap();
        // 文件里没有密钥：照官方现生成一个。
        // No secret in the file: generate one as vanilla does.
        assert_eq!(files.official.management.secret.len(), 40);
        let mut config = ServerConfig::default();
        files.official.apply_to(&mut config, dir.path());
        assert_eq!(
            config.management,
            Some(Box::new(crate::ManagementConfig {
                host: "0.0.0.0".into(),
                port: 25585,
                secret: files.official.management.secret.clone(),
                tls_enabled: false,
                keystore: String::new(),
                keystore_password: String::new(),
                allowed_origins: "http://a,http://b".into(),
                heartbeat: 30,
            }))
        );
        let mut off = files.official.clone();
        off.management_enabled = false;
        let mut config = ServerConfig::default();
        off.apply_to(&mut config, dir.path());
        assert_eq!(config.management, None);
    }

    /// `enable-code-of-conduct`：缺省关；打开后交给运行时的是 `server.properties` 旁边的
    /// `codeofconduct/` 目录，写回后原样读回。
    ///
    /// `enable-code-of-conduct`: off by default; when on, the runtime gets the
    /// `codeofconduct/` folder next to `server.properties`, and it survives a write back.
    #[test]
    fn code_of_conduct_key_points_at_the_folder_next_to_the_properties() {
        let dir = Temp::new();
        let off = ConfigFiles::default().to_server_config(dir.path());
        assert_eq!(off.code_of_conduct_directory, None);
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "enable-code-of-conduct=true\n",
        )
        .unwrap();
        fs::create_dir(dir.path().join(CODE_OF_CONDUCT_DIR)).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert!(loaded.official.enable_code_of_conduct);
        let config = loaded.to_server_config(dir.path());
        assert_eq!(
            config.code_of_conduct_directory,
            Some(dir.path().join("codeofconduct"))
        );
        write(dir.path(), &loaded).unwrap();
        assert_eq!(read(dir.path()).unwrap(), loaded);
        assert!(
            loaded
                .non_defaults()
                .contains(&"enable-code-of-conduct=true".to_owned())
        );
    }

    #[test]
    fn code_of_conduct_files_reach_the_server() {
        let dir = Temp::new();
        assert!(
            read(dir.path())
                .unwrap()
                .official
                .code_of_conduct
                .is_empty()
        );
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "enable-code-of-conduct=true\n",
        )
        .unwrap();
        let error = read(dir.path()).unwrap_err().to_string();
        assert!(
            error.starts_with("Code of Conduct folder does not exist: "),
            "{error}"
        );
        assert!(load_or_create(dir.path(), false).is_err());

        let folder = dir.path().join(CODE_OF_CONDUCT_DIR);
        fs::create_dir(&folder).unwrap();
        fs::write(
            folder.join("DE_DE.txt"),
            "§aSei §Lnett\r\nZeile 2\rZeile 3\n\n",
        )
        .unwrap();
        fs::write(folder.join("notes.md"), "ignored").unwrap();
        let files = read(dir.path()).unwrap();
        assert_eq!(
            files.official.code_of_conduct,
            [(
                "de_de".to_owned(),
                "Sei nett\nZeile 2\nZeile 3\n".to_owned()
            )]
        );
        let config = files.to_server_config(dir.path());
        assert_eq!(config.code_of_conduct, files.official.code_of_conduct);
        assert!(
            files
                .non_defaults()
                .contains(&"enable-code-of-conduct=true".to_owned())
        );
        assert!(
            files
                .unsupported_keys()
                .iter()
                .all(|key| key != "enable-code-of-conduct")
        );

        fs::write(folder.join("long.txt"), "x".repeat(32768)).unwrap();
        let error = read(dir.path()).unwrap_err().to_string();
        assert!(error.contains("long.txt is too long"), "{error}");
        fs::remove_file(folder.join("long.txt")).unwrap();

        #[cfg(unix)]
        {
            fs::write(dir.path().join("outside.txt"), "x").unwrap();
            std::os::unix::fs::symlink(dir.path().join("outside.txt"), folder.join("en_us.txt"))
                .unwrap();
            let error = read(dir.path()).unwrap_err().to_string();
            assert_eq!(
                error,
                "Failed to read Code of Conduct file \"en_us.txt\" because it links to a file outside the allowed directory"
            );
        }
    }

    /// `BufferedReader.readLine` 的分行和 `StringUtil.stripColor`。
    ///
    /// The line split of `BufferedReader.readLine` and `StringUtil.stripColor`.
    #[test]
    fn code_of_conduct_text_follows_read_all_lines_and_strip_color() {
        assert_eq!(java_lines(""), Vec::<&str>::new());
        assert_eq!(java_lines("a"), ["a"]);
        assert_eq!(java_lines("a\n"), ["a"]);
        assert_eq!(java_lines("a\r\n\rb"), ["a", "", "b"]);
        assert_eq!(java_lines("\n\n"), ["", ""]);
        assert_eq!(strip_color("§x§0a§Fb§kc§Rd§"), "§xabcd§");
    }

    /// `region-file-compression`：默认 `deflate` 写 zlib，`none` 不压缩；认不了的和写不了的
    /// `lz4` 都退回 zlib，原文照写回。
    ///
    /// `region-file-compression`: the default `deflate` writes zlib and `none` writes
    /// uncompressed; unknown names and the unwritable `lz4` fall back to zlib and are written
    /// back as they were.
    #[test]
    fn region_file_compression_reaches_the_world() {
        use mc_bamboo_game::server_properties::RegionCompression;
        let dir = Temp::new();
        let defaults = read(dir.path()).unwrap();
        assert_eq!(
            defaults
                .to_server_config(dir.path())
                .properties
                .region_compression,
            RegionCompression::Zlib
        );
        for (text, expected) in [
            ("none", RegionCompression::None),
            ("lz4", RegionCompression::Zlib),
            ("NONE", RegionCompression::Zlib),
        ] {
            fs::write(
                dir.path().join(PROPERTIES_FILE),
                format!("region-file-compression={text}\n"),
            )
            .unwrap();
            let files = read(dir.path()).unwrap();
            let config = files.to_server_config(dir.path());
            assert_eq!(config.properties.region_compression, expected, "{text}");
            write(dir.path(), &files).unwrap();
            let written = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
            assert!(written.contains(&format!("region-file-compression={text}\n")));
            assert!(
                files
                    .non_defaults()
                    .contains(&format!("region-file-compression={text}"))
            );
        }
    }

    /// `max-chained-neighbor-updates`：默认 1000000；负数原样保留（官方表示不限），坏值用
    /// 默认值并写回；改过的值进启动日志的非默认项。
    ///
    /// `max-chained-neighbor-updates`: 1000000 by default; a negative value is kept as is
    /// (vanilla's "no limit"), a bad one takes the default and is written back; a changed
    /// value shows among the non-defaults.
    #[test]
    fn max_chained_neighbor_updates_reaches_the_world() {
        let dir = Temp::new();
        let defaults = read(dir.path()).unwrap();
        assert_eq!(
            defaults
                .to_server_config(dir.path())
                .properties
                .max_chained_neighbor_updates,
            1_000_000
        );
        for (text, expected) in [("-1", -1), ("50", 50), ("lots", 1_000_000)] {
            fs::write(
                dir.path().join(PROPERTIES_FILE),
                format!("max-chained-neighbor-updates={text}\n"),
            )
            .unwrap();
            let files = read(dir.path()).unwrap();
            assert!(
                files
                    .unsupported_keys()
                    .iter()
                    .all(|key| key != "max-chained-neighbor-updates")
            );
            let config = files.to_server_config(dir.path());
            assert_eq!(
                config.properties.max_chained_neighbor_updates, expected,
                "{text}"
            );
            write(dir.path(), &files).unwrap();
            let written = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
            assert!(written.contains(&format!("max-chained-neighbor-updates={expected}\n")));
            assert_eq!(
                files
                    .non_defaults()
                    .contains(&format!("max-chained-neighbor-updates={expected}")),
                expected != 1_000_000
            );
        }
    }

    #[test]
    fn console_config_reaches_the_server_and_round_trips() {
        let dir = Temp::new();
        let mut files = ConfigFiles::default();
        // 官方默认 true；改成 false 后要能从文件读回来、带进 ServerConfig。
        // Official default is true; a false value must survive the file and reach ServerConfig.
        assert!(files.official.broadcast_console_to_ops);
        files.official.broadcast_console_to_ops = false;
        write(dir.path(), &files).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert!(!loaded.official.broadcast_console_to_ops);
        let config = loaded.to_server_config(dir.path());
        assert!(!config.broadcast_console_to_ops);
        assert!(config.console_enabled);
        // 写入的文件里有这一项，值是 false。
        let text = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(text.contains("broadcast-console-to-ops=false\n"));
    }

    /// 老文件里没有 `public_address`：读成空的，写回时补上这一行和说明，别的不动；填了就留着。
    /// An older file lacks `public_address`: it reads as empty and is written back with the key and
    /// its comment while the rest stays. A given one is kept.
    #[test]
    fn a_public_address_is_added_to_older_files_and_kept() {
        let dir = Temp::new();
        let path = dir.path().join(BAMBOO_FILE);
        fs::write(&path, "log_level = \"warn\"\n").unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        assert_eq!(files.bamboo.public_address, "");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\npublic_address = \"\"\n"), "{text}");
        assert!(text.contains("log_level = \"warn\""));

        let given = text.replace(
            "public_address = \"\"",
            "public_address = \"mc.example.com:25570\"",
        );
        fs::write(&path, &given).unwrap();
        let files = load_or_create(dir.path(), true).unwrap();
        assert_eq!(files.bamboo.public_address, "mc.example.com:25570");
        assert_eq!(fs::read_to_string(&path).unwrap(), given);
    }

    #[test]
    fn non_defaults_hide_secrets() {
        let mut files = ConfigFiles::default();
        files.bamboo.forwarding_secret = "supersecret".to_owned();
        files.official.rcon_password = "supersecret".to_owned();
        let changed = files.non_defaults();
        assert!(
            changed
                .iter()
                .any(|line| line == "forwarding_secret=已设置")
        );
        assert!(changed.contains(&"rcon.password=已设置".to_owned()));
        assert!(!changed.iter().any(|line| line.contains("supersecret")));
    }

    /// 反复写回不能把未实现键里的转义一层层堆起来。
    #[test]
    fn repeated_start_does_not_pile_up_escapes() {
        let dir = Temp::new();
        load_or_create(dir.path(), true).unwrap();
        let first = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        for _ in 0..3 {
            load_or_create(dir.path(), true).unwrap();
        }
        let last = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert_eq!(last, first);
        assert!(last.contains("level-type=minecraft\\:normal\n"));
        assert!(last.contains("motd=A Minecraft Server\n"));
    }

    #[test]
    fn properties_escaping_round_trips_like_java() {
        let dir = Temp::new();
        let text = "motd=a\\=b\\:c\\ \\#d \\\\z\\nline\nlevel-type=minecraft\\:normal\n";
        fs::write(dir.path().join(PROPERTIES_FILE), text).unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.official.motd, "a=b:c #d \\z\nline");
        write(dir.path(), &loaded).unwrap();
        let reread = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert_eq!(read(dir.path()).unwrap(), loaded);
        assert!(reread.contains("level-type=minecraft\\:normal\n"));
    }

    /// 资源包、玩家样本和错误报告链接这几个官方键：解析、写回，交给运行时的是
    /// `getServerPackInfo` / `parseBugReportLink` 的结果。
    ///
    /// The resource pack, player sample and bug report keys: parsed, written back, and
    /// handed to the runtime as `getServerPackInfo` / `parseBugReportLink` produce them.
    #[test]
    fn resource_pack_and_status_keys_parse_like_vanilla() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "resource-pack=https\\://example.com/pack.zip\nrequire-resource-pack=true\n\
             resource-pack-sha1=0123456789abcdef0123456789ABCDEF01234567\n\
             resource-pack-prompt={\"text\":\"hi\",\"bold\":true}\n\
             hide-online-players=true\nbug-report-link=https\\://example.com/bugs\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        let config = loaded.to_server_config(dir.path());
        let pack = config.resource_pack.expect("a pack with a URL is pushed");
        // 没写 `resource-pack-id` 时是地址的 `UUID.nameUUIDFromBytes`（Java 算出的值）。
        // Without `resource-pack-id` it is `UUID.nameUUIDFromBytes` of the URL (from Java).
        assert_eq!(pack.id.to_string(), "50227fe1-89d1-393b-8884-7d487e29fa5a");
        assert_eq!(pack.url, "https://example.com/pack.zip");
        assert_eq!(pack.hash, "0123456789abcdef0123456789ABCDEF01234567");
        assert!(pack.required);
        let prompt = pack.prompt.expect("a valid JSON prompt");
        let mut wire = Vec::new();
        prompt.write(&mut wire);
        // 线上是带 `bold` 和 `text` 的复合标签。
        // On the wire it is a compound with `bold` and `text`.
        assert_eq!(wire[0], 10);
        assert!(wire.windows(4).any(|window| window == b"bold"));
        assert!(wire.windows(2).any(|window| window == b"hi"));
        assert!(config.hide_online_players);
        assert_eq!(
            config.bug_report_link.as_deref(),
            Some("https://example.com/bugs")
        );
        write(dir.path(), &loaded).unwrap();
        assert_eq!(read(dir.path()).unwrap(), loaded);
        assert!(
            loaded
                .non_defaults()
                .contains(&"hide-online-players=true".to_owned())
        );
    }

    #[test]
    fn bad_resource_pack_keys_fall_back_like_vanilla() {
        let mut official = OfficialConfig::default();
        assert_eq!(official.resource_pack_info(), None);
        official.resource_pack = "http://a/p.zip".to_owned();
        // `UUID.fromString` 每段按 `Long.parseLong` 读再截位宽（Java 的结果）。
        // `UUID.fromString` reads each group with `Long.parseLong` and masks it (as Java).
        official.resource_pack_id = "123456789-2-3-4-5".to_owned();
        let pack = official.resource_pack_info().unwrap();
        assert_eq!(pack.id.to_string(), "23456789-0002-0003-0004-000000000005");
        assert_eq!(pack.hash, "");
        assert_eq!(pack.prompt, None);
        assert!(!pack.required);
        // 写错的 UUID 让整个资源包作废；坏的提示只是没有提示。
        // A malformed UUID drops the whole pack; a bad prompt just has no prompt.
        official.resource_pack_id = "not-a-uuid".to_owned();
        assert_eq!(official.resource_pack_info(), None);
        official.resource_pack_id = String::new();
        official.resource_pack_prompt = "{oops".to_owned();
        assert_eq!(official.resource_pack_info().unwrap().prompt, None);
        // 只写了废弃的 `resource-pack-hash` 时用它。
        // Only the deprecated `resource-pack-hash` is used when it is the only hash.
        official
            .passthrough
            .push(("resource-pack-hash".to_owned(), "abc".to_owned()));
        assert_eq!(official.resource_pack_info().unwrap().hash, "abc");
        official.resource_pack_sha1 = "def".to_owned();
        assert_eq!(official.resource_pack_info().unwrap().hash, "def");

        assert_eq!(bug_report_link(""), None);
        assert_eq!(bug_report_link("ftp://example.com"), None);
        assert_eq!(bug_report_link("example.com/bugs"), None);
        assert_eq!(bug_report_link("https://a b"), None);
        assert_eq!(bug_report_link("http:"), None);
        assert_eq!(bug_report_link("https://"), None);
        assert_eq!(bug_report_link("https://example.org/%zz"), None);
        assert_eq!(bug_report_link("HTTP://x").as_deref(), Some("HTTP://x"));
    }
}
