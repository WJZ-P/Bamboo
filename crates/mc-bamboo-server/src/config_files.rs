//! 服务器目录里的两份配置文件：`server.properties` 和 `bamboo.toml`。
//!
//! 官方已有的项只在 `server.properties` 里：键名、写法和默认值都照 26.3 的
//! `DedicatedServerProperties`。Bamboo 自己加的项在 `bamboo.toml`。命令行版和桌面版
//! 共用这里的读写，桌面版只要给出同一个服务器目录。
//!
//! 未实现的官方键读进来原样留着，写回时也原样写出去，这样从官方服务端迁过来的
//! `server.properties` 不会丢东西。`ServerConfig::default()` 是「不读配置文件」的
//! 嵌入用法（测试、oracle、压测）的默认值，和这里写出来的官方默认值不同。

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
    islands_from_env, recommended_island_threads,
    server_properties::{self, ServerProperties},
    world_options::WorldGenConfig,
    worldgen_cache::WorldgenCacheSettings,
};
use mc_bamboo_protocol::packet::play::GameMode;
use toml::{Table, Value};
use tracing::{info, warn};

use crate::{DirectorMode, ForwardingMode, ServerConfig};

/// 官方配置文件的文件名。
pub const PROPERTIES_FILE: &str = "server.properties";
/// Bamboo 自己的配置文件的文件名。
pub const BAMBOO_FILE: &str = "bamboo.toml";

/// `log_level` 认的五个级别；其它值回落到 `info`。
///
/// The five levels `log_level` accepts; anything else falls back to `info`.
const LOG_LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];

/// 官方 26.3 `DedicatedServerProperties` 构造函数里的全部键和默认值，按官方第一次
/// 启动时 `Properties.store` 的顺序排列。管理服务器的密钥是启动时随机生成的，
/// 这里留空（Bamboo 不实现管理服务器，空值写回时等价于官方的空密钥）。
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
    ("white-list", r#"true"#),
];

/// `max-world-size` 的默认值和上限，官方 `DedicatedServerProperties` 里的 29999984。
///
/// The default and upper bound of `max-world-size`, 29999984 in vanilla
/// `DedicatedServerProperties`.
const MAX_WORLD_SIZE: i32 = 29_999_984;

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
    "player-idle-timeout",
    "enforce-whitelist",
    "op-permission-level",
    "enable-status",
    "chat-spam-threshold-seconds",
    "command-spam-threshold-seconds",
    "max-world-size",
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
    "player-idle-timeout",
    "enforce-whitelist",
    "op-permission-level",
    "enable-status",
    "chat-spam-threshold-seconds",
    "command-spam-threshold-seconds",
    "max-world-size",
];

/// `bamboo.toml` 里的全部键。
const BAMBOO_KEYS: &[&str] = &[
    "pre_play_timeout_seconds",
    "max_pre_play_connections",
    "keep_alive_seconds",
    "forwarding",
    "forwarding_secret",
    "auth_connect_timeout_seconds",
    "auth_read_timeout_seconds",
    "entity_threads",
    "max_entity_collisions",
    "mob_throttle_distance",
    "mob_sleep_distance",
    "mob_wakeups_scale",
    "mob_pathfinding_phase",
    "mob_pathfinding_budget",
    "mob_pathfinding_fail_cooldown",
    "villager_lobotomize",
    "villager_lobotomize_interval",
    "villager_lobotomize_wait_trade_lock",
    "villager_sleep_brain_interval",
    "redstone_cache",
    "chunk_worker_threads",
    "director_mode",
    "worldgen_terrain_cache_mb",
    "worldgen_feature_cache_mb",
    "worldgen_cache_idle_seconds",
    "spawn_per_player_cap",
    "deliveries_per_tick",
    "reclaims_per_tick",
    "island_threads",
    "islands",
    "island_dead_seconds",
    "log_level",
    "log_file_level",
    "log_filter",
];

/// Bamboo 自己的配置项。每一项都对应 [`ServerConfig`] 里的一个字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BambooConfig {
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
    /// 连接 session server 的时限。
    pub auth_connect_timeout: Duration,
    /// 等 session server 吐下一段字节的时限。
    pub auth_read_timeout: Duration,
    /// 实体阶段线程数。0 = 精确驱动（和官方逐位一致）；≥ 1 = 并行驱动（实验）。
    pub entity_threads: usize,
    /// 每只生物每刻最多处理几次推挤（0 = 不限，精确模式）。
    ///
    /// Per-mob per-tick push cap (0 = unlimited, exact mode).
    pub max_entity_collisions: usize,
    /// 三档降频的两个距离边界（0 = 关，精确模式）：降频档起点、休眠档起点。
    pub mob_throttle_distance: i32,
    pub mob_sleep_distance: i32,
    /// 每刻唤醒名额的倍率（1 = Paper 的缺省值）。
    pub mob_wakeups_scale: usize,
    /// 独立寻路阶段（实验，缺省关）和每岛每刻节点预算 / 失败冷却。
    ///
    /// The opt-in pathfinding phase, its per-island node budget, and the failure cooldown.
    pub mob_pathfinding_phase: bool,
    pub mob_pathfinding_budget: u32,
    pub mob_pathfinding_fail_cooldown: bool,
    /// 被困村民与睡觉村民大脑降频配置（缺省关）。
    pub villager_lobotomize: bool,
    pub villager_lobotomize_interval: i32,
    pub villager_lobotomize_wait_trade_lock: bool,
    pub villager_sleep_brain_interval: i32,
    /// 红石缓存（实验）：结果和官方逐位一致，打开后对大型红石电路有效。默认关。
    pub redstone_cache: bool,
    /// 区块计算池的线程数。0 = 内联执行器（默认）；≥ 1 = 常驻后台线程。
    pub chunk_worker_threads: usize,
    /// Director 的推进方式：`thread`（缺省；没有计算池时按 `tick`）或 `tick`（留作排查）。
    ///
    /// How the Director advances: `thread` (default; runs as `tick` without a
    /// compute pool) or `tick` (kept for diagnosis).
    pub director_mode: DirectorMode,
    /// 世界生成缓存：地形缓存上限、地物缓存上限（MiB）和空闲释放秒数。
    /// 只影响内存和速度，不影响生成结果。
    ///
    /// Worldgen caches: terrain and feature limits (MiB) and the idle-release
    /// delay. They affect memory and speed, never the generated world.
    pub worldgen_cache: WorldgenCacheSettings,
    /// 自然刷怪按玩家算上限（默认 true）；false 只剩官方的全局上限。
    ///
    /// Per-player natural spawn caps (default true); false keeps only the
    /// vanilla global cap.
    pub spawn_per_player_cap: bool,
    /// Director 信箱每刻交付区块的个数上限，0 表示不限。
    pub deliveries_per_tick: usize,
    /// Director 信箱每刻收回区块的个数上限，0 表示不限。
    pub reclaims_per_tick: usize,
    /// 岛的 tick 线程数：0 = 齐步、内联（精确模式）；≥ 1 = 分离、和主控并行（默认逻辑核数的
    /// 一半，夹在 2 到 8 之间，见 `mc_bamboo_game::recommended_island_threads`）。环境变量
    /// `BAMBOO_ISLAND_THREADS` 在运行时盖过它，但不写回文件。
    ///
    /// Island tick threads: 0 is lockstep, inline (exact mode); 1 or more is
    /// detached, parallel to the master (default half the logical cores,
    /// clamped to 2..=8, see `mc_bamboo_game::recommended_island_threads`).
    /// `BAMBOO_ISLAND_THREADS` overrides it at run time but is never written
    /// back to the file.
    pub island_threads: usize,
    /// 多岛：`true`（默认）= 分区器把相距很远的玩家群拆成各自的岛；`false` = 整个世界一个
    /// 岛（精确模式）。环境变量 `BAMBOO_ISLANDS` 在运行时盖过它，不写回文件。
    ///
    /// Multi-island mode: `true` (the default) lets the partitioner split
    /// distant groups onto their own islands; `false` keeps the whole world
    /// one island (exact mode). `BAMBOO_ISLANDS` overrides it at run time and
    /// is never written back to the file.
    pub islands: bool,
    /// 多岛的混合驱动下判死的时限：一个岛的同一刻在 tick 线程上连续跑超过这么久，它的
    /// 玩家被断开、区块从上次存盘重新加载（默认 30 秒）。环境变量
    /// `BAMBOO_ISLAND_DEAD_SECONDS` 在运行时盖过它，不写回文件。
    ///
    /// The dead-island timeout under the multi-island hybrid drive: an
    /// island whose tick runs on its thread longer than this has its players
    /// disconnected and its chunks reloaded from the last save (default 30
    /// s). `BAMBOO_ISLAND_DEAD_SECONDS` overrides it at run time and is never
    /// written back to the file.
    pub island_dead_timeout: Duration,
    /// 全局日志级别（error/warn/info/debug/trace），缺省 info。`RUST_LOG` 优先。
    ///
    /// Global log level (error/warn/info/debug/trace), default info.
    /// `RUST_LOG` takes priority.
    pub log_level: String,
    /// `logs/latest.log` 的级别，缺省空，表示跟 `log_level` 一样。`RUST_LOG` 优先。
    ///
    /// Level of `logs/latest.log`; default empty, meaning the same as
    /// `log_level`. `RUST_LOG` takes priority.
    pub log_file_level: String,
    /// 追加到级别上的 `EnvFilter` 指令（按模块细调），缺省空。
    ///
    /// Extra `EnvFilter` directives appended to the level (per-module tuning),
    /// default empty.
    pub log_filter: String,
}

impl Default for BambooConfig {
    fn default() -> Self {
        let defaults = ServerConfig::default();
        Self {
            pre_play_timeout: defaults.pre_play_timeout,
            max_pre_play_connections: defaults.max_pre_play_connections,
            keep_alive_interval: defaults.keep_alive_interval,
            forwarding: defaults.forwarding,
            forwarding_secret: defaults.forwarding_secret,
            auth_connect_timeout: defaults.auth_connect_timeout,
            auth_read_timeout: defaults.auth_read_timeout,
            entity_threads: defaults.entity_threads,
            max_entity_collisions: defaults.max_entity_collisions,
            mob_throttle_distance: defaults.mob_throttle_distance,
            mob_sleep_distance: defaults.mob_sleep_distance,
            mob_wakeups_scale: defaults.mob_wakeups_scale,
            mob_pathfinding_phase: false,
            mob_pathfinding_budget: 0,
            mob_pathfinding_fail_cooldown: false,
            villager_lobotomize: defaults.villager_lobotomize,
            villager_lobotomize_interval: defaults.villager_lobotomize_interval,
            villager_lobotomize_wait_trade_lock: defaults.villager_lobotomize_wait_trade_lock,
            villager_sleep_brain_interval: defaults.villager_sleep_brain_interval,
            redstone_cache: defaults.redstone_cache,
            chunk_worker_threads: defaults.chunk_worker_threads,
            director_mode: defaults.director_mode,
            worldgen_cache: defaults.worldgen_cache,
            spawn_per_player_cap: defaults.spawn_per_player_cap,
            deliveries_per_tick: defaults.mail_budget.deliveries,
            reclaims_per_tick: defaults.mail_budget.reclaims,
            // 文件里的缺省不跟环境变量走：环境变量只在运行时盖过，不能被写回文件。
            // The file default ignores the environment: the variable only
            // overrides at run time and must never be written back.
            island_threads: recommended_island_threads(),
            // 文件里的缺省也不跟环境变量走，理由同上。
            // The file default ignores the environment for the same reason.
            islands: DEFAULT_ISLANDS,
            island_dead_timeout: Duration::from_secs(DEFAULT_ISLAND_DEAD_SECONDS),
            log_level: "info".to_owned(),
            log_file_level: String::new(),
            log_filter: String::new(),
        }
    }
}

impl BambooConfig {
    /// 每一项写一行中文注释，说明它是什么、默认值是多少。
    fn to_toml(&self) -> String {
        let forwarding = match self.forwarding {
            ForwardingMode::Off => "off",
            ForwardingMode::Legacy => "legacy",
            ForwardingMode::Modern => "modern",
        };
        let secret = toml_string(&self.forwarding_secret);
        format!(
            concat!(
                "# Bamboo 服务端自己的配置。官方 server.properties 里的项不在这里。\n",
                "# 改完要重启服务端才生效；值非法时只把那一项换成默认值并记一条警告。\n",
                "\n",
                "# 一个连接从握手到进入游戏的总时长，单位秒，默认 30。\n",
                "pre_play_timeout_seconds = {}\n",
                "\n",
                "# 同时处于握手、登录、配置阶段的连接上限，超出的连接直接丢弃，默认 1024。\n",
                "max_pre_play_connections = {}\n",
                "\n",
                "# 发送心跳的间隔，单位秒，默认 15；必须小于客户端的 30 秒读取时限。\n",
                "keep_alive_seconds = {}\n",
                "\n",
                "# 代理转发的模式：off（默认）/ legacy（BungeeCord）/ modern（Velocity）。\n",
                "forwarding = \"{}\"\n",
                "\n",
                "# Velocity 现代转发的签名密钥，和代理 forwarding.secret 的内容相同，默认留空。\n",
                "forwarding_secret = {}\n",
                "\n",
                "# 连接 Mojang session server 的时限，单位秒，默认 5。\n",
                "auth_connect_timeout_seconds = {}\n",
                "\n",
                "# 等 session server 回下一段字节的时限，单位秒，默认 5。\n",
                "auth_read_timeout_seconds = {}\n",
                "\n",
                "# 实体并行线程数（实验）：0 = 精确模式（默认，和官方逐位一致）；>= 1 = 性能模式。\n",
                "entity_threads = {}\n",
                "\n",
                "# 每只生物每刻最多处理几次推挤（Paper 的 collisions.maxEntityCollisions）：\n",
                "# 0 = 不限（默认，和官方逐位一致）；>= 1 = 够数就停止枚举，挤成一团时散开变慢。\n",
                "# 不影响 maxEntityCramming 的挤压伤害规则。\n",
                "max_entity_collisions = {}\n",
                "\n",
                "# 生物三档降频（按到最近玩家的水平距离，三项缺省都是关 = 官方逐位一致）：\n",
                "# 降频档起点，推荐 32；0 = 不启用降频档。起点外感知 / 决策每 2-4 刻一次，\n",
                "# 越远越稀；移动、物理、计时器每刻照跑，远处生物反应慢 0.1-0.2 秒。\n",
                "mob_throttle_distance = {}\n",
                "\n",
                "# 休眠档起点，推荐 64；0 = 不启用休眠档。起点外每刻只推进计时器，\n",
                "# 每 20 刻完整 tick 一次但不主动走动，靠生物自己走进陷阱的农场会变慢。\n",
                "mob_sleep_distance = {}\n",
                "\n",
                "# 休眠太久的生物每刻最多唤醒多少只的倍率：1 = Paper 缺省（动物 4 / 怪物 8 /\n",
                "# 飞行怪物 8 / 其它 4 只每刻），0 按 1 算，合法范围 0..=16。\n",
                "mob_wakeups_scale = {}\n",
                "\n",
                "# 独立寻路阶段（实验，缺省 false = 官方逐位一致）：请求挂起一刻，阶段末尾统一\n",
                "# 去重、排优先级、按节点预算算，结果下一刻交给生物；转向晚 50 毫秒。\n",
                "mob_pathfinding_phase = {}\n",
                "\n",
                "# 每个岛每刻最多展开的 A* 节点数，0 = 65536。超出的请求顺延，等得越久越先算。\n",
                "mob_pathfinding_budget = {}\n",
                "\n",
                "# 寻路失败冷却（Paper 的数值）：连续失败超过 10 次后 40 刻内不再试。缺省 false。\n",
                "mob_pathfinding_fail_cooldown = {}\n",
                "\n",
                "# 被困村民降频（照 Purpur 的 lobotomize，缺省 false = 官方逐位一致）：\n",
                "# 四个水平邻格均不可通行时按间隔跑大脑；被打、遇敌、恐慌、交易、钟声立刻回每刻。\n",
                "villager_lobotomize = {}\n",
                "# 被困村民大脑运行间隔（刻），推荐 100，合法范围 1..=6000。\n",
                "villager_lobotomize_interval = {}\n",
                "# 为真时只对已锁定交易（xp > 0）的被困村民降频，推荐 true。\n",
                "villager_lobotomize_wait_trade_lock = {}\n",
                "# 睡觉村民大脑运行间隔（刻）：0 = 关（精确模式），推荐 5，合法范围 0..=6000。\n",
                "villager_sleep_brain_interval = {}\n",
                "\n",
                "# 红石缓存（实验）：结果和官方逐位一致，打开后对大型红石电路有效。默认 false。\n",
                "redstone_cache = {}\n",
                "\n",
                "# 区块计算池的线程数：0（默认）= 自动：真实地形的世界用逻辑核数的一半（夹在 2 到 8），\n",
                "# 超平坦世界在世界线程上内联做；>= 1 = 交给这么多条常驻后台线程。\n",
                "# 区块内容一样，只有到达的时刻可能不同。\n",
                "chunk_worker_threads = {}\n",
                "\n",
                "# Director 的推进方式：\"thread\"（默认）= 另起一条 Director 线程在刻与刻之间继续派活，\n",
                "# 并把区块的完工组装放进计算池（要有计算池，没有时按 tick）；\"tick\" = 只在世界线程上\n",
                "# 按整刻推进，留作排查问题用。区块内容一样，只有到达的时刻不同。\n",
                "director_mode = \"{}\"\n",
                "\n",
                "# 世界生成缓存（只影响内存和速度，不影响生成结果）。\n",
                "# 地形缓存上限，单位 MiB，默认 128（0 到 4096；0 = 不缓存）。\n",
                "worldgen_terrain_cache_mb = {}\n",
                "# 地物结果缓存上限，单位 MiB，默认 64（0 到 1024；0 = 不缓存）。\n",
                "worldgen_feature_cache_mb = {}\n",
                "# 多少秒没有区块生成就清空这两份缓存，默认 30（0 到 3600；0 = 不清）。\n",
                "worldgen_cache_idle_seconds = {}\n",
                "\n",
                "# 自然刷怪按玩家算上限（默认 true）：每名玩家附近的同类生物不超过官方上限；\n",
                "# false = 只剩官方的全局上限（maxInstancesPerChunk * 刷怪区块数 / 289）。\n",
                "spawn_per_player_cap = {}\n",
                "\n",
                "# Director 信箱每刻最多交付多少个区块，0 表示不限，默认 64。\n",
                "deliveries_per_tick = {}\n",
                "\n",
                "# Director 信箱每刻最多收回多少个区块，0 表示不限，默认 64。\n",
                "reclaims_per_tick = {}\n",
                "\n",
                "# 岛的 tick 线程数：0 = 精确模式（岛在世界线程上跑，和官方逐位一致）；\n",
                "# >= 1 = 岛在这么多条线程上和主控并行跑，区块交付晚一刻。默认是这台机器\n",
                "# 逻辑核数的一半，夹在 2 到 8 之间（第一次启动时算好写在这里）；多岛时至少 2 条，\n",
                "# 一个过载的岛才不会拖住别的岛。\n",
                "island_threads = {}\n",
                "\n",
                "# 多岛：true = 相距很远的玩家群各自一个岛，并行跑（默认）；false = 整个世界一个岛\n",
                "# （精确模式）。要求逐位一致的对拍和探针显式选 false。\n",
                "islands = {}\n",
                "\n",
                "# 多岛时一个岛卡死多久判为死岛，单位秒，默认 30（5 到 3600）：它上面的玩家被断开，\n",
                "# 它的区块从上次存盘重新加载，之后的改动丢失。只在 islands = true 时有用。\n",
                "island_dead_seconds = {}\n",
                "\n",
                "# 控制台的日志级别：error / warn / info / debug / trace，默认 info。\n",
                "# RUST_LOG 环境变量设了就盖过这里；改完要重启服务端才生效。\n",
                "log_level = \"{}\"\n",
                "\n",
                "# logs/latest.log 的日志级别，默认留空，表示和 log_level 一样。想让控制台保持 info、\n",
                "# 文件里多记细节，就在这里写 \"debug\" 或 \"trace\"。RUST_LOG 优先。\n",
                "log_file_level = \"{}\"\n",
                "\n",
                "# 追加的 EnvFilter 指令，按模块细调级别，例如 \"mc_bamboo_game::director_host=trace\"，默认留空。\n",
                "# 拼在上面两个级别后面，控制台和 logs/latest.log 都生效；RUST_LOG 优先。\n",
                "log_filter = {}\n",
            ),
            self.pre_play_timeout.as_secs(),
            self.max_pre_play_connections,
            self.keep_alive_interval.as_secs(),
            forwarding,
            secret,
            self.auth_connect_timeout.as_secs(),
            self.auth_read_timeout.as_secs(),
            self.entity_threads,
            self.max_entity_collisions,
            self.mob_throttle_distance,
            self.mob_sleep_distance,
            self.mob_wakeups_scale,
            self.mob_pathfinding_phase,
            self.mob_pathfinding_budget,
            self.mob_pathfinding_fail_cooldown,
            self.villager_lobotomize,
            self.villager_lobotomize_interval,
            self.villager_lobotomize_wait_trade_lock,
            self.villager_sleep_brain_interval,
            self.redstone_cache,
            self.chunk_worker_threads,
            self.director_mode.name(),
            self.worldgen_cache.terrain_mb,
            self.worldgen_cache.feature_mb,
            self.worldgen_cache.idle_seconds,
            self.spawn_per_player_cap,
            self.deliveries_per_tick,
            self.reclaims_per_tick,
            self.island_threads,
            self.islands,
            self.island_dead_timeout.as_secs(),
            self.log_level,
            self.log_file_level,
            toml_string(&self.log_filter),
        )
    }

    /// 从解析好的 TOML 表格逐键取值。语法已经检查过，坏的单个键只回落自己。
    fn from_table(table: &Table, file: &Path) -> Self {
        let defaults = Self::default();
        let seconds = |key: &str, default: Duration| -> Duration {
            let used = integer(table, key, file, default.as_secs() as usize, 1, 3600);
            Duration::from_secs(used as u64)
        };
        let forwarding = match string(table, "forwarding", file, "off").as_str() {
            "legacy" => ForwardingMode::Legacy,
            "modern" => ForwardingMode::Modern,
            "off" => ForwardingMode::Off,
            other => {
                warn!(%other, file = %file.display(), key = "forwarding", used = "off", "invalid Bamboo config value, using default");
                ForwardingMode::Off
            }
        };
        let director_default = defaults.director_mode.name();
        let director_mode = {
            let value = string(table, "director_mode", file, director_default);
            DirectorMode::parse(&value).unwrap_or_else(|| {
                warn!(other = %value, file = %file.display(), key = "director_mode", used = director_default, "invalid Bamboo config value, using default");
                defaults.director_mode
            })
        };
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
            forwarding,
            forwarding_secret: string(table, "forwarding_secret", file, ""),
            auth_connect_timeout: seconds(
                "auth_connect_timeout_seconds",
                defaults.auth_connect_timeout,
            ),
            auth_read_timeout: seconds("auth_read_timeout_seconds", defaults.auth_read_timeout),
            entity_threads: integer(table, "entity_threads", file, 0, 0, MAX_ENTITY_THREADS),
            max_entity_collisions: integer(
                table,
                "max_entity_collisions",
                file,
                0,
                0,
                MAX_ENTITY_COLLISIONS,
            ),
            mob_throttle_distance: integer(
                table,
                "mob_throttle_distance",
                file,
                0,
                0,
                MAX_MOB_DISTANCE,
            ) as i32,
            mob_sleep_distance: integer(table, "mob_sleep_distance", file, 0, 0, MAX_MOB_DISTANCE)
                as i32,
            mob_wakeups_scale: integer(
                table,
                "mob_wakeups_scale",
                file,
                1,
                0,
                MAX_MOB_WAKEUPS_SCALE,
            ),
            mob_pathfinding_phase: boolean(table, "mob_pathfinding_phase", file, false),
            mob_pathfinding_budget: integer(
                table,
                "mob_pathfinding_budget",
                file,
                0,
                0,
                MAX_PATHFINDING_BUDGET as usize,
            ) as u32,
            mob_pathfinding_fail_cooldown: boolean(
                table,
                "mob_pathfinding_fail_cooldown",
                file,
                false,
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
            redstone_cache: boolean(table, "redstone_cache", file, false),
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
            warn!(key, original = %value, file = %file.display(), used = default, "invalid Bamboo config value, using default");
            default.to_owned()
        }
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
    /// `enforce-whitelist`：白名单变动后踢掉不在名单上的在线玩家。
    ///
    /// `enforce-whitelist`: kick online players that are no longer whitelisted.
    pub enforce_whitelist: bool,
    /// `op-permission-level`：`/op` 给的权限等级，0 到 4。
    ///
    /// `op-permission-level`: the level granted by `/op`, 0 to 4.
    pub op_permission_level: u8,
    /// `enable-status`：关掉后不回应服务器列表请求。
    ///
    /// `enable-status`: when off, server list requests get no reply.
    pub enable_status: bool,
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
        let passthrough = OFFICIAL_DEFAULTS
            .iter()
            .filter(|(key, _)| !IMPLEMENTED.contains(key))
            .map(|&(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        Self {
            motd: get("motd").to_owned(),
            max_players: get("max-players").parse().unwrap_or(20),
            view_distance: get("view-distance").parse().unwrap_or(10),
            online_mode: parse_bool(get("online-mode")),
            prevent_proxy_connections: parse_bool(get("prevent-proxy-connections")),
            enforce_secure_profile: parse_bool(get("enforce-secure-profile")),
            compression_threshold: get("network-compression-threshold").parse().unwrap_or(256),
            broadcast_console_to_ops: parse_bool(get("broadcast-console-to-ops")),
            server_ip: String::new(),
            server_port: get("server-port").parse().unwrap_or(25565),
            level_name: get("level-name").to_owned(),
            level_seed: get("level-seed").to_owned(),
            level_type: get("level-type").to_owned(),
            generator_settings: get("generator-settings").to_owned(),
            generate_structures: parse_bool(get("generate-structures")),
            difficulty: DEFAULT_DIFFICULTY,
            game_mode: GameMode::Survival,
            force_game_mode: parse_bool(get("force-gamemode")),
            hardcore: parse_bool(get("hardcore")),
            spawn_protection: get("spawn-protection").parse().unwrap_or(16),
            allow_flight: parse_bool(get("allow-flight")),
            player_idle_timeout: get("player-idle-timeout").parse().unwrap_or(0),
            enforce_whitelist: parse_bool(get("enforce-whitelist")),
            op_permission_level: DEFAULT_OP_PERMISSION_LEVEL,
            enable_status: parse_bool(get("enable-status")),
            chat_spam_threshold_seconds: get("chat-spam-threshold-seconds").parse().unwrap_or(10),
            command_spam_threshold_seconds: get("command-spam-threshold-seconds")
                .parse()
                .unwrap_or(10),
            max_world_size: get("max-world-size").parse().unwrap_or(MAX_WORLD_SIZE),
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
                "player-idle-timeout" => self.player_idle_timeout.to_string(),
                "enforce-whitelist" => self.enforce_whitelist.to_string(),
                "op-permission-level" => self.op_permission_level.to_string(),
                "enable-status" => self.enable_status.to_string(),
                "chat-spam-threshold-seconds" => self.chat_spam_threshold_seconds.to_string(),
                "command-spam-threshold-seconds" => self.command_spam_threshold_seconds.to_string(),
                "max-world-size" => self.max_world_size.to_string(),
                _ => continue,
            };
            out.push(((*key).to_owned(), value));
        }
        out.extend(self.passthrough.iter().cloned());
        out
    }

    /// 官方逐键读 `Properties`：坏的整型用默认值并写回默认值，坏的布尔按
    /// `Boolean.valueOf` 一律当 false，字符串原样用。
    fn from_properties(text: &str, file: &Path) -> Self {
        let mut config = Self::default();
        let mut passthrough = Vec::new();
        let mut seen = BTreeSet::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.starts_with('#') || line.starts_with('!') || line.trim().is_empty() {
                continue;
            }
            let (key, value) = split_property(line);
            if key.is_empty() || seen.contains(&key) {
                continue;
            }
            seen.insert(key.clone());
            if !IMPLEMENTED.contains(&key.as_str()) {
                // 存的是解码后的原值：写回时统一转义一次，避免反复写回把反斜杠越堆越多。
                passthrough.push((key, unescape(&value)));
                continue;
            }
            match key.as_str() {
                "motd" => config.motd = value,
                "max-players" => config.max_players = parse_u32(&value, "max-players", file, 20),
                "view-distance" => {
                    config.view_distance = parse_u8(&value, "view-distance", file, 10)
                }
                "online-mode" => config.online_mode = parse_bool(&value),
                "prevent-proxy-connections" => {
                    config.prevent_proxy_connections = parse_bool(&value)
                }
                "enforce-secure-profile" => config.enforce_secure_profile = parse_bool(&value),
                "network-compression-threshold" => {
                    config.compression_threshold =
                        parse_i32(&value, "network-compression-threshold", file, 256);
                }
                "broadcast-console-to-ops" => config.broadcast_console_to_ops = parse_bool(&value),
                "server-ip" => config.server_ip = value,
                "server-port" => config.server_port = parse_u16(&value, "server-port", file, 25565),
                "level-name" => config.level_name = value,
                "level-seed" => config.level_seed = value,
                "level-type" => config.level_type = value,
                "generator-settings" => config.generator_settings = value,
                "generate-structures" => config.generate_structures = parse_bool(&value),
                "difficulty" => config.difficulty = parse_difficulty(&value, file),
                // 官方 `GameType.byName(name)` 不认识的名字就是生存模式，不算坏值。
                // Official `GameType.byName(name)` maps an unknown name to survival.
                "gamemode" => config.game_mode = server_properties::parse_game_mode(&value),
                "force-gamemode" => config.force_game_mode = parse_bool(&value),
                "hardcore" => config.hardcore = parse_bool(&value),
                "spawn-protection" => {
                    config.spawn_protection = parse_i32(&value, "spawn-protection", file, 16);
                }
                "allow-flight" => config.allow_flight = parse_bool(&value),
                "player-idle-timeout" => {
                    config.player_idle_timeout = parse_i32(&value, "player-idle-timeout", file, 0);
                }
                "enforce-whitelist" => config.enforce_whitelist = parse_bool(&value),
                "op-permission-level" => {
                    config.op_permission_level = parse_permission_level(&value, file);
                }
                "enable-status" => config.enable_status = parse_bool(&value),
                "chat-spam-threshold-seconds" => {
                    config.chat_spam_threshold_seconds =
                        parse_i32(&value, "chat-spam-threshold-seconds", file, 10);
                }
                "command-spam-threshold-seconds" => {
                    config.command_spam_threshold_seconds =
                        parse_i32(&value, "command-spam-threshold-seconds", file, 10);
                }
                // `get("max-world-size", v -> Mth.clamp(v, 1, 29999984), 29999984)`：坏值用默认，
                // 读到的值夹进范围。
                // A bad value takes the default; a read value is clamped into range.
                "max-world-size" => {
                    config.max_world_size =
                        parse_i32(&value, "max-world-size", file, MAX_WORLD_SIZE)
                            .clamp(1, MAX_WORLD_SIZE);
                }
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
            enforce_whitelist: self.enforce_whitelist,
            op_permission_level: self.op_permission_level,
            chat_spam_threshold_seconds: self.chat_spam_threshold_seconds,
            command_spam_threshold_seconds: self.command_spam_threshold_seconds,
            max_world_size: self.max_world_size,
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
        config.enable_status = self.enable_status;
        config.properties_directory = Some(directory.to_path_buf());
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

fn parse_permission_level(value: &str, file: &Path) -> u8 {
    server_properties::parse_permission_level(value).unwrap_or_else(|| {
        warn!(key = "op-permission-level", original = value, file = %file.display(), used = DEFAULT_OP_PERMISSION_LEVEL, "invalid server.properties value, using default");
        DEFAULT_OP_PERMISSION_LEVEL
    })
}

/// 命令改了会持久化的官方项时把它写回 `server.properties`（官方 `Settings.update`
/// 也是整份重写）。现在只有 `/setidletimeout` 的 `player-idle-timeout`。
///
/// Write a persisted official entry back to `server.properties` after a command
/// changed it (official `Settings.update` rewrites the whole file too). Only
/// `player-idle-timeout` from `/setidletimeout` for now.
pub fn store_property(directory: &Path, key: &str, value: &str) -> io::Result<()> {
    let path = directory.join(PROPERTIES_FILE);
    let mut official = read_official(&path)?;
    match key {
        "player-idle-timeout" => {
            official.player_idle_timeout = parse_i32(value, key, &path, 0);
        }
        _ => {
            warn!(key, "this server.properties entry is not written back");
            return Ok(());
        }
    }
    fs::write(path, official.to_properties())
}

/// 官方 `Boolean.valueOf`：只有忽略大小写等于 "true" 才是真，其它值都是假。
fn parse_bool(value: &str) -> bool {
    value.eq_ignore_ascii_case("true")
}

fn parse_u32(value: &str, key: &str, file: &Path, default: u32) -> u32 {
    value.parse().unwrap_or_else(|_| {
        warn!(key, original = value, file = %file.display(), used = default, "invalid server.properties value, using default");
        default
    })
}

fn parse_u8(value: &str, key: &str, file: &Path, default: u8) -> u8 {
    value.parse().unwrap_or_else(|_| {
        warn!(key, original = value, file = %file.display(), used = default, "invalid server.properties value, using default");
        default
    })
}

fn parse_i32(value: &str, key: &str, file: &Path, default: i32) -> i32 {
    value.parse().unwrap_or_else(|_| {
        warn!(key, original = value, file = %file.display(), used = default, "invalid server.properties value, using default");
        default
    })
}

fn parse_u16(value: &str, key: &str, file: &Path, default: u16) -> u16 {
    value.parse().unwrap_or_else(|_| {
        warn!(key, original = value, file = %file.display(), used = default, "invalid server.properties value, using default");
        default
    })
}

/// Java `Properties.load` 的一行：键和值用第一个未转义的 `=`、`:` 或空白分开。
fn split_property(line: &str) -> (String, String) {
    let mut escaped = false;
    let mut separator = None;
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '=' || ch == ':' || ch.is_whitespace() {
            separator = Some(index);
            break;
        }
    }
    let Some(at) = separator else {
        return (unescape(line), String::new());
    };
    let key = unescape(&line[..at]);
    let rest = &line[at + 1..];
    let rest = rest.trim_start_matches(|c: char| c == '=' || c == ':' || c.is_whitespace());
    (key, unescape(rest))
}

/// Java 属性文件里 `\=` `\:` `\ ` `\\` `\n` 这些转义还原成原字符。
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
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
        let (world_gen, warnings) = WorldGenConfig::from_properties(
            &self.official.level_seed,
            &self.official.level_type,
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
            pre_play_timeout: self.bamboo.pre_play_timeout,
            max_pre_play_connections: self.bamboo.max_pre_play_connections,
            keep_alive_interval: self.bamboo.keep_alive_interval,
            compression_threshold: self.official.compression_threshold,
            online_mode: self.official.online_mode,
            prevent_proxy_connections: self.official.prevent_proxy_connections,
            session_server_url: defaults.session_server_url,
            auth_connect_timeout: self.bamboo.auth_connect_timeout,
            auth_read_timeout: self.bamboo.auth_read_timeout,
            enforce_secure_profile: self.official.enforce_secure_profile,
            forwarding: self.bamboo.forwarding,
            forwarding_secret: self.bamboo.forwarding_secret.clone(),
            list_directory: directory.to_path_buf(),
            world_dir: Some(world_dir(directory, self)),
            entity_threads: self.bamboo.entity_threads,
            max_entity_collisions: self.bamboo.max_entity_collisions,
            mob_throttle_distance: self.bamboo.mob_throttle_distance,
            mob_sleep_distance: self.bamboo.mob_sleep_distance,
            mob_wakeups_scale: self.bamboo.mob_wakeups_scale,
            mob_pathfinding_phase: self.bamboo.mob_pathfinding_phase,
            mob_pathfinding_budget: self.bamboo.mob_pathfinding_budget,
            mob_pathfinding_fail_cooldown: self.bamboo.mob_pathfinding_fail_cooldown,
            villager_lobotomize: self.bamboo.villager_lobotomize,
            villager_lobotomize_interval: self.bamboo.villager_lobotomize_interval,
            villager_lobotomize_wait_trade_lock: self.bamboo.villager_lobotomize_wait_trade_lock,
            villager_sleep_brain_interval: self.bamboo.villager_sleep_brain_interval,
            redstone_cache: self.bamboo.redstone_cache,
            chunk_worker_threads: self.bamboo.chunk_worker_threads,
            worldgen_cache: self.bamboo.worldgen_cache,
            spawn_per_player_cap: self.bamboo.spawn_per_player_cap,
            mail_budget: MailBudget {
                deliveries: self.bamboo.deliveries_per_tick,
                reclaims: self.bamboo.reclaims_per_tick,
            },
            // 环境变量 `BAMBOO_ISLAND_THREADS` 设了就盖过文件（对拍、探针整进程切精确模式用）。
            // `BAMBOO_ISLAND_THREADS`, when set, overrides the file (oracles and
            // probes use it to put a whole process in exact mode).
            island_threads: island_threads_from_env().unwrap_or(self.bamboo.island_threads),
            islands: islands_from_env().unwrap_or(self.bamboo.islands),
            island_dead_timeout: island_dead_seconds_from_env()
                .map_or(self.bamboo.island_dead_timeout, Duration::from_secs),
            world_gen,
            spawn_radius: None,
            broadcast_console_to_ops: self.official.broadcast_console_to_ops,
            // 从真实 server.properties 建起来的命令行版才读进程 stdin；嵌入用法不读。
            // Only the CLI, built from a real server.properties, reads process stdin.
            console_enabled: true,
            // 下面三项由 `apply_to` 从 `server.properties` 填。
            // The next three are filled from `server.properties` by `apply_to`.
            properties: defaults.properties,
            enable_status: defaults.enable_status,
            properties_directory: None,
            director_mode: self.bamboo.director_mode,
        };
        self.official.apply_to(&mut config, directory);
        config
    }

    /// 从 [`ServerConfig`] 反向组装文件内容，保留已有的未实现键。
    pub fn from_server_config(config: &ServerConfig, existing: &Self) -> Self {
        let mut official = existing.official.clone();
        official.motd = config.motd.clone();
        official.max_players = config.max_players;
        official.view_distance = config.view_distance;
        official.online_mode = config.online_mode;
        official.prevent_proxy_connections = config.prevent_proxy_connections;
        official.enforce_secure_profile = config.enforce_secure_profile;
        official.compression_threshold = config.compression_threshold;
        official.broadcast_console_to_ops = config.broadcast_console_to_ops;
        let mut bamboo = existing.bamboo.clone();
        bamboo.pre_play_timeout = config.pre_play_timeout;
        bamboo.max_pre_play_connections = config.max_pre_play_connections;
        bamboo.keep_alive_interval = config.keep_alive_interval;
        bamboo.forwarding = config.forwarding;
        bamboo.forwarding_secret = config.forwarding_secret.clone();
        bamboo.auth_connect_timeout = config.auth_connect_timeout;
        bamboo.auth_read_timeout = config.auth_read_timeout;
        bamboo.entity_threads = config.entity_threads;
        bamboo.max_entity_collisions = config.max_entity_collisions;
        bamboo.mob_throttle_distance = config.mob_throttle_distance;
        bamboo.mob_sleep_distance = config.mob_sleep_distance;
        bamboo.mob_wakeups_scale = config.mob_wakeups_scale;
        bamboo.mob_pathfinding_phase = config.mob_pathfinding_phase;
        bamboo.mob_pathfinding_budget = config.mob_pathfinding_budget;
        bamboo.mob_pathfinding_fail_cooldown = config.mob_pathfinding_fail_cooldown;
        bamboo.villager_lobotomize = config.villager_lobotomize;
        bamboo.villager_lobotomize_interval = config.villager_lobotomize_interval;
        bamboo.villager_lobotomize_wait_trade_lock = config.villager_lobotomize_wait_trade_lock;
        bamboo.villager_sleep_brain_interval = config.villager_sleep_brain_interval;
        bamboo.redstone_cache = config.redstone_cache;
        bamboo.chunk_worker_threads = config.chunk_worker_threads;
        bamboo.director_mode = config.director_mode;
        bamboo.worldgen_cache = config.worldgen_cache;
        bamboo.spawn_per_player_cap = config.spawn_per_player_cap;
        bamboo.deliveries_per_tick = config.mail_budget.deliveries;
        bamboo.reclaims_per_tick = config.mail_budget.reclaims;
        // 环境变量盖过时 `config` 里的值来自环境变量，不写回文件。
        // Under the environment override the value came from the variable; keep the file's.
        if island_threads_from_env().is_none() {
            bamboo.island_threads = config.island_threads;
        }
        if islands_from_env().is_none() {
            bamboo.islands = config.islands;
        }
        if island_dead_seconds_from_env().is_none() {
            bamboo.island_dead_timeout = config.island_dead_timeout;
        }
        Self { official, bamboo }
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
                out.push(format!("{key}={value}"));
            }
        }
        let bamboo = [
            (
                "pre_play_timeout_seconds",
                self.bamboo.pre_play_timeout.as_secs(),
                defaults.bamboo.pre_play_timeout.as_secs(),
            ),
            (
                "max_pre_play_connections",
                self.bamboo.max_pre_play_connections as u64,
                defaults.bamboo.max_pre_play_connections as u64,
            ),
            (
                "keep_alive_seconds",
                self.bamboo.keep_alive_interval.as_secs(),
                defaults.bamboo.keep_alive_interval.as_secs(),
            ),
            (
                "auth_connect_timeout_seconds",
                self.bamboo.auth_connect_timeout.as_secs(),
                defaults.bamboo.auth_connect_timeout.as_secs(),
            ),
            (
                "auth_read_timeout_seconds",
                self.bamboo.auth_read_timeout.as_secs(),
                defaults.bamboo.auth_read_timeout.as_secs(),
            ),
            (
                "entity_threads",
                self.bamboo.entity_threads as u64,
                defaults.bamboo.entity_threads as u64,
            ),
            (
                "max_entity_collisions",
                self.bamboo.max_entity_collisions as u64,
                defaults.bamboo.max_entity_collisions as u64,
            ),
            (
                "mob_throttle_distance",
                self.bamboo.mob_throttle_distance as u64,
                defaults.bamboo.mob_throttle_distance as u64,
            ),
            (
                "mob_sleep_distance",
                self.bamboo.mob_sleep_distance as u64,
                defaults.bamboo.mob_sleep_distance as u64,
            ),
            (
                "mob_wakeups_scale",
                self.bamboo.mob_wakeups_scale as u64,
                defaults.bamboo.mob_wakeups_scale as u64,
            ),
            (
                "mob_pathfinding_phase",
                u64::from(self.bamboo.mob_pathfinding_phase),
                u64::from(defaults.bamboo.mob_pathfinding_phase),
            ),
            (
                "mob_pathfinding_budget",
                u64::from(self.bamboo.mob_pathfinding_budget),
                u64::from(defaults.bamboo.mob_pathfinding_budget),
            ),
            (
                "mob_pathfinding_fail_cooldown",
                u64::from(self.bamboo.mob_pathfinding_fail_cooldown),
                u64::from(defaults.bamboo.mob_pathfinding_fail_cooldown),
            ),
            (
                "villager_lobotomize",
                u64::from(self.bamboo.villager_lobotomize),
                u64::from(defaults.bamboo.villager_lobotomize),
            ),
            (
                "villager_lobotomize_interval",
                self.bamboo.villager_lobotomize_interval as u64,
                defaults.bamboo.villager_lobotomize_interval as u64,
            ),
            (
                "villager_lobotomize_wait_trade_lock",
                u64::from(self.bamboo.villager_lobotomize_wait_trade_lock),
                u64::from(defaults.bamboo.villager_lobotomize_wait_trade_lock),
            ),
            (
                "villager_sleep_brain_interval",
                self.bamboo.villager_sleep_brain_interval as u64,
                defaults.bamboo.villager_sleep_brain_interval as u64,
            ),
            (
                "redstone_cache",
                u64::from(self.bamboo.redstone_cache),
                u64::from(defaults.bamboo.redstone_cache),
            ),
            (
                "chunk_worker_threads",
                self.bamboo.chunk_worker_threads as u64,
                defaults.bamboo.chunk_worker_threads as u64,
            ),
            (
                "worldgen_terrain_cache_mb",
                self.bamboo.worldgen_cache.terrain_mb as u64,
                defaults.bamboo.worldgen_cache.terrain_mb as u64,
            ),
            (
                "worldgen_feature_cache_mb",
                self.bamboo.worldgen_cache.feature_mb as u64,
                defaults.bamboo.worldgen_cache.feature_mb as u64,
            ),
            (
                "worldgen_cache_idle_seconds",
                self.bamboo.worldgen_cache.idle_seconds,
                defaults.bamboo.worldgen_cache.idle_seconds,
            ),
            (
                "deliveries_per_tick",
                self.bamboo.deliveries_per_tick as u64,
                defaults.bamboo.deliveries_per_tick as u64,
            ),
            (
                "reclaims_per_tick",
                self.bamboo.reclaims_per_tick as u64,
                defaults.bamboo.reclaims_per_tick as u64,
            ),
            (
                "island_threads",
                self.bamboo.island_threads as u64,
                defaults.bamboo.island_threads as u64,
            ),
            (
                "islands",
                u64::from(self.bamboo.islands),
                u64::from(defaults.bamboo.islands),
            ),
            (
                "island_dead_seconds",
                self.bamboo.island_dead_timeout.as_secs(),
                defaults.bamboo.island_dead_timeout.as_secs(),
            ),
        ];
        for (key, value, default) in bamboo {
            if value != default {
                out.push(format!("{key}={value}"));
            }
        }
        if self.bamboo.forwarding != defaults.bamboo.forwarding {
            let mode = match self.bamboo.forwarding {
                ForwardingMode::Off => "off",
                ForwardingMode::Legacy => "legacy",
                ForwardingMode::Modern => "modern",
            };
            out.push(format!("forwarding={mode}"));
        }
        if !self.bamboo.forwarding_secret.is_empty() {
            out.push("forwarding_secret=已设置".to_owned());
        }
        if self.bamboo.director_mode != defaults.bamboo.director_mode {
            out.push(format!(
                "director_mode={}",
                self.bamboo.director_mode.name()
            ));
        }
        if self.bamboo.log_level != defaults.bamboo.log_level {
            out.push(format!("log_level={}", self.bamboo.log_level));
        }
        if !self.bamboo.log_file_level.is_empty() {
            out.push(format!("log_file_level={}", self.bamboo.log_file_level));
        }
        if !self.bamboo.log_filter.is_empty() {
            out.push(format!("log_filter={}", self.bamboo.log_filter));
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
    let mut files = ConfigFiles::default();
    let official_path = directory.join(PROPERTIES_FILE);
    files.official = read_official(&official_path)?;
    let bamboo_path = directory.join(BAMBOO_FILE);
    files.bamboo = read_bamboo(&bamboo_path)?;
    if write_back {
        write(directory, &files)?;
    }
    Ok(files)
}

/// 只读两份文件，不创建也不写回；文件不存在时用默认值。
pub fn read(directory: &Path) -> io::Result<ConfigFiles> {
    Ok(ConfigFiles {
        official: read_official(&directory.join(PROPERTIES_FILE))?,
        bamboo: read_bamboo(&directory.join(BAMBOO_FILE))?,
    })
}

fn read_official(path: &Path) -> io::Result<OfficialConfig> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(OfficialConfig::from_properties(&text, path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(OfficialConfig::default()),
        Err(error) => {
            warn!(file = %path.display(), %error, "cannot read server.properties, using official defaults");
            Ok(OfficialConfig::default())
        }
    }
}

fn read_bamboo(path: &Path) -> io::Result<BambooConfig> {
    match fs::read_to_string(path) {
        Ok(text) => match text.parse::<Table>() {
            Ok(table) => Ok(BambooConfig::from_table(&table, path)),
            Err(error) => {
                warn!(file = %path.display(), %error, "cannot parse bamboo.toml, using all defaults");
                Ok(BambooConfig::default())
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BambooConfig::default()),
        Err(error) => {
            warn!(file = %path.display(), %error, "cannot read bamboo.toml, using all defaults");
            Ok(BambooConfig::default())
        }
    }
}

/// 把两份文件写到服务器目录。写之前先建目录，写失败只返回错误、不崩。
pub fn write(directory: &Path, files: &ConfigFiles) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    fs::write(
        directory.join(PROPERTIES_FILE),
        files.official.to_properties(),
    )?;
    fs::write(directory.join(BAMBOO_FILE), files.bamboo.to_toml())?;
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
    let unsupported = files.unsupported_keys();
    if !unsupported.is_empty() {
        warn!(keys = %unsupported.join(", "), "these server.properties keys are not implemented by Bamboo yet and currently have no effect");
    }
    let unknown = files.unknown_keys();
    if !unknown.is_empty() {
        info!(keys = %unknown.join(", "), "unknown server.properties keys are preserved as-is");
    }
    let known: BTreeSet<&str> = BAMBOO_KEYS.iter().copied().collect();
    // TOML 里的额外表/键在解析阶段就被忽略，这里补一条提示，免得用户以为生效了。
    let extra: Vec<String> = fs::read_to_string(canonical.join(BAMBOO_FILE))
        .ok()
        .and_then(|text| text.parse::<Table>().ok())
        .map(|table| {
            table
                .keys()
                .filter(|key| !known.contains(key.as_str()))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if !extra.is_empty() {
        info!(keys = %extra.join(", "), "unknown bamboo.toml keys are ignored");
    }
}

/// 服务器目录 + `level-name` = 世界目录。存档接进来之后由调用方把它放进
/// `ServerConfig.world_dir`；这里先只提供换算。
pub fn world_dir(directory: &Path, files: &ConfigFiles) -> PathBuf {
    directory.join(&files.official.level_name)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        // 四个世界生成键和 broadcast-console-to-ops 是实现项（59 -> 54），之后又接上
        // 难度、默认游戏模式等 12 个键和 max-world-size，passthrough 减到 41。
        // The four world-gen keys and broadcast-console-to-ops are implemented (59 -> 54);
        // twelve more keys (difficulty, gamemode and so on) and max-world-size bring
        // passthrough down to 41.
        assert_eq!(defaults.official.passthrough.len(), 41);
        assert_eq!(defaults.official.difficulty, Difficulty::Easy);
        assert_eq!(defaults.official.game_mode, GameMode::Survival);
        assert!(!defaults.official.force_game_mode);
        assert!(!defaults.official.hardcore);
        assert_eq!(defaults.official.spawn_protection, 16);
        assert!(!defaults.official.allow_flight);
        assert_eq!(defaults.official.player_idle_timeout, 0);
        assert!(!defaults.official.enforce_whitelist);
        assert_eq!(defaults.official.op_permission_level, 4);
        assert!(defaults.official.enable_status);
        assert_eq!(defaults.official.chat_spam_threshold_seconds, 10);
        assert_eq!(defaults.official.command_spam_threshold_seconds, 10);
        assert_eq!(defaults.bamboo.entity_threads, 0);
        assert_eq!(defaults.bamboo.max_entity_collisions, 0);
        // 三档降频缺省全关（精确模式），唤醒倍率是 1。
        assert_eq!(defaults.bamboo.mob_throttle_distance, 0);
        assert_eq!(defaults.bamboo.mob_sleep_distance, 0);
        assert_eq!(defaults.bamboo.mob_wakeups_scale, 1);
        assert!(!defaults.bamboo.mob_pathfinding_phase);
        assert_eq!(defaults.bamboo.mob_pathfinding_budget, 0);
        assert!(!defaults.bamboo.mob_pathfinding_fail_cooldown);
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
        assert_eq!(files, ConfigFiles::default());
        let properties = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(properties.starts_with("#Minecraft server properties\n"));
        for (key, value) in OFFICIAL_DEFAULTS {
            assert!(
                properties.contains(&format!("{}={}\n", escape_key(key), escape_value(value))),
                "missing {key} in {properties}"
            );
        }
        let bamboo = fs::read_to_string(dir.path().join(BAMBOO_FILE)).unwrap();
        for key in BAMBOO_KEYS {
            assert!(bamboo.contains(&format!("{key} = ")), "missing {key}");
        }
        // 每一项上方都有一行中文注释说明默认值。
        assert!(bamboo.contains("默认 30"));
        assert!(bamboo.contains("默认 1024"));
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
        assert_eq!(loaded.unsupported_keys().len(), 41);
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
        assert!(text.contains("white-list=true\n"));
    }

    #[test]
    fn bamboo_illegal_values_fall_back_per_key() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(BAMBOO_FILE),
            "entity_threads = -1\nmax_entity_collisions = -3\nmob_throttle_distance = -9\nmob_sleep_distance = \"far\"\nmob_wakeups_scale = 99\nmob_pathfinding_phase = \"yes\"\nmob_pathfinding_budget = -1\nmob_pathfinding_fail_cooldown = 3\ndeliveries_per_tick = \"many\"\nkeep_alive_seconds = 99\nforwarding = \"other\"\ndirector_mode = \"subtick\"\nreclaims_per_tick = 16\nisland_threads = -2\nislands = \"false\"\n",
        )
        .unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.bamboo.entity_threads, 0);
        assert_eq!(loaded.bamboo.max_entity_collisions, 0, "坏值回落到精确模式");
        assert_eq!(loaded.bamboo.mob_throttle_distance, 0);
        assert_eq!(loaded.bamboo.mob_sleep_distance, 0);
        assert_eq!(loaded.bamboo.mob_wakeups_scale, 1, "超上限回落到缺省 1");
        assert!(!loaded.bamboo.mob_pathfinding_phase);
        assert_eq!(loaded.bamboo.mob_pathfinding_budget, 0);
        assert!(!loaded.bamboo.mob_pathfinding_fail_cooldown);
        assert_eq!(loaded.bamboo.deliveries_per_tick, 64);
        assert_eq!(loaded.bamboo.keep_alive_interval, Duration::from_secs(15));
        assert_eq!(loaded.bamboo.forwarding, ForwardingMode::Off);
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

    #[test]
    fn a_broken_toml_uses_all_defaults() {
        let dir = Temp::new();
        fs::write(dir.path().join(BAMBOO_FILE), "entity_threads = [1,\n").unwrap();
        let loaded = read(dir.path()).unwrap();
        assert_eq!(loaded.bamboo, BambooConfig::default());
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
        let rebuilt = ConfigFiles::from_server_config(&config, &files);
        assert_eq!(rebuilt, files);
    }

    #[test]
    fn game_keys_parse_like_vanilla_and_reach_the_server_config() {
        let dir = Temp::new();
        fs::write(
            dir.path().join(PROPERTIES_FILE),
            "difficulty=2\ngamemode=1\nforce-gamemode=true\nhardcore=TRUE\nspawn-protection=0\n\
             allow-flight=true\nplayer-idle-timeout=7\nenforce-whitelist=true\n\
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
        assert!(properties.allow_flight);
        assert_eq!(properties.player_idle_timeout, 7);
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
        // 从 `ServerConfig` 反向组装时这些键照原样留着。
        // Rebuilding from a `ServerConfig` keeps these keys as they were.
        assert_eq!(ConfigFiles::from_server_config(&config, &loaded), loaded);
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
        let rebuilt = ConfigFiles::from_server_config(&config, &loaded);
        assert!(!rebuilt.official.broadcast_console_to_ops);
        // 写入的文件里有这一项，值是 false。
        let text = fs::read_to_string(dir.path().join(PROPERTIES_FILE)).unwrap();
        assert!(text.contains("broadcast-console-to-ops=false\n"));
    }

    #[test]
    fn non_defaults_hide_secrets() {
        let mut files = ConfigFiles::default();
        files.bamboo.forwarding_secret = "supersecret".to_owned();
        let changed = files.non_defaults();
        assert!(
            changed
                .iter()
                .any(|line| line == "forwarding_secret=已设置")
        );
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
}
