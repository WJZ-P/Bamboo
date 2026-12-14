//! 官方 `server.properties` 里归世界线程管的那几项，以及它们的取值规则。
//!
//! 解析规则照官方 `DedicatedServerProperties`：`difficulty` 和 `gamemode` 走
//! `dispatchNumberOrString`（先按整数，再按名字），`op-permission-level` 走
//! `deserializePermission`。启动时怎么套到世界上照 `DedicatedServer.initServer`、
//! `MinecraftServer.loadLevel` 的 `forceDifficulty` 和 `Main` 里新建世界的
//! `LevelSettings`。
//!
//! The `server.properties` entries owned by the world thread and their value rules.
//! Parsing follows `DedicatedServerProperties`: `difficulty` and `gamemode` use
//! `dispatchNumberOrString` (integer first, then name) and `op-permission-level` uses
//! `deserializePermission`. Startup application follows `DedicatedServer.initServer`,
//! the `forceDifficulty` call in `MinecraftServer.loadLevel`, and the `LevelSettings`
//! that `Main` builds for a new world.

use mc_bamboo_protocol::packet::play::GameMode;
/// 区域文件的压缩种类（`region-file-compression` 的取值换成它）。
///
/// The region file compression (what a `region-file-compression` value becomes).
pub use mc_bamboo_storage::anvil::RegionCompression;

use crate::{global::Global, world_state::Difficulty};

/// 世界线程读的官方配置项。缺省值是「不读配置文件」的嵌入用法（测试、对拍、压测）
/// 的取值，保持 Bamboo 原有行为；命令行版和桌面版从 `server.properties` 填进来。
///
/// The official settings the world thread reads. The default is for embedded use
/// without config files (tests, oracles, load tests) and keeps Bamboo's previous
/// behaviour; the CLI and the desktop app fill it from `server.properties`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerProperties {
    /// `difficulty`。`None` 时不动世界里的难度（缺省 EASY，读档用存档里的）。
    ///
    /// `difficulty`. `None` leaves the world's difficulty alone (EASY, or the saved one).
    pub difficulty: Option<Difficulty>,
    /// `gamemode`。`None` 时不动默认游戏模式（缺省创造，读档用存档里的）。
    ///
    /// `gamemode`. `None` leaves the default game mode alone (creative, or the saved one).
    pub game_mode: Option<GameMode>,
    /// `force-gamemode`：进服时无视玩家存档里的游戏模式，一律用默认游戏模式。
    ///
    /// `force-gamemode`: joining players get the default game mode whatever their save says.
    pub force_game_mode: bool,
    /// `hardcore`：只对全新世界生效，之后以 `level.dat` 为准。
    ///
    /// `hardcore`: only applies to a brand-new world; afterwards `level.dat` wins.
    pub hardcore: bool,
    /// `spawn-protection`：世界出生点周围的保护半径，小于等于 0 表示关闭。
    ///
    /// `spawn-protection`: protected radius around the world spawn; 0 or less is off.
    pub spawn_protection: i32,
    /// `allow-flight`：为真时不踢悬空太久的玩家。
    ///
    /// `allow-flight`: when true, players floating for too long are not kicked.
    pub allow_flight: bool,
    /// `player-idle-timeout`：挂机多少分钟后踢出，0 表示不踢。
    ///
    /// `player-idle-timeout`: minutes of idling before a kick; 0 never kicks.
    pub player_idle_timeout: i32,
    /// 空服多少秒后暂停。
    /// Seconds before an empty server pauses.
    pub pause_when_empty_seconds: i32,
    /// `enforce-whitelist`：白名单变动后踢掉不在名单上的在线玩家。
    ///
    /// `enforce-whitelist`: kick online players that are no longer listed.
    pub enforce_whitelist: bool,
    /// `op-permission-level`：`/op` 新建条目的权限等级，0 到 4。
    ///
    /// `op-permission-level`: the level of entries created by `/op`, 0 to 4.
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
    /// `chat-spam-threshold-seconds`：聊天刷屏阈值的秒数，0 或更小表示不踢。
    ///
    /// `chat-spam-threshold-seconds`: the chat spam threshold in seconds; 0 or less never kicks.
    pub chat_spam_threshold_seconds: i32,
    /// `command-spam-threshold-seconds`：命令刷屏阈值的秒数，0 或更小表示不踢。
    ///
    /// `command-spam-threshold-seconds`: the command spam threshold in seconds; 0 or less
    /// never kicks.
    pub command_spam_threshold_seconds: i32,
    /// `max-world-size`：夹到 1..=29999984，开服时设成每个维度世界边界的绝对最大值
    /// （官方 `MinecraftServer.createLevels` 的 `setAbsoluteMaxSize`）。
    ///
    /// `max-world-size`: clamped to 1..=29999984 and set as every dimension's world
    /// border absolute maximum at startup (`setAbsoluteMaxSize` in vanilla
    /// `MinecraftServer.createLevels`).
    pub max_world_size: i32,
    /// `max-chained-neighbor-updates`：一串邻居更新最多排多少条（官方
    /// `CollectingNeighborUpdater`），负数不限。
    ///
    /// `max-chained-neighbor-updates`: how many updates one neighbor-update chain may queue
    /// (vanilla `CollectingNeighborUpdater`); negative means no limit.
    pub max_chained_neighbor_updates: i32,
    /// `region-file-compression`：区域文件新写的区块用哪种压缩，见 [`region_compression`]。
    ///
    /// `region-file-compression`: the compression newly written chunks use; see
    /// [`region_compression`].
    pub region_compression: RegionCompression,
}

impl Default for ServerProperties {
    fn default() -> Self {
        Self {
            difficulty: None,
            game_mode: None,
            force_game_mode: false,
            hardcore: false,
            spawn_protection: 0,
            allow_flight: false,
            player_idle_timeout: 0,
            pause_when_empty_seconds: 60,
            enforce_whitelist: false,
            op_permission_level: 4,
            max_tick_time: 60_000,
            broadcast_rcon_to_ops: true,
            function_permission_level: 2,
            entity_broadcast_range_percentage: 100,
            simulation_distance: 10,
            chat_spam_threshold_seconds: 10,
            command_spam_threshold_seconds: 10,
            max_world_size: mc_bamboo_blocks::world_border::ABSOLUTE_MAX_SIZE,
            max_chained_neighbor_updates: mc_bamboo_blocks::world::MAX_CHAINED_NEIGHBOR_UPDATES,
            region_compression: RegionCompression::Zlib,
        }
    }
}

/// `region-file-compression` 的取值换成的压缩（官方 `RegionFileVersion.configure`）。
///
/// 官方认 `deflate`、`none`、`lz4` 三个名字（区分大小写），别的名字记一条错误、保持默认的
/// `deflate`。Bamboo 写不了 LZ4（不引入 lz4 依赖，见 `mc-bamboo-storage` 的 `anvil`），`lz4`
/// 也退回 `deflate` 并记一条警告。返回值的第二项是要记的日志，`None` 表示认得。
///
/// The compression a `region-file-compression` value selects (vanilla
/// `RegionFileVersion.configure`). Vanilla knows `deflate`, `none` and `lz4` (case sensitive);
/// any other name logs an error and keeps the default `deflate`. Bamboo cannot write LZ4 (no
/// lz4 dependency, see `anvil` in `mc-bamboo-storage`), so `lz4` also falls back to `deflate`
/// with a warning. The second item is the message to log, `None` when the name is known.
pub fn region_compression(name: &str) -> (RegionCompression, Option<RegionCompressionIssue>) {
    match name {
        "deflate" => (RegionCompression::Zlib, None),
        "none" => (RegionCompression::None, None),
        "lz4" => (
            RegionCompression::Zlib,
            Some(RegionCompressionIssue::Lz4Unsupported),
        ),
        _ => (
            RegionCompression::Zlib,
            Some(RegionCompressionIssue::Unknown),
        ),
    }
}

/// [`region_compression`] 认不了的取值。
///
/// A value [`region_compression`] does not accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionCompressionIssue {
    /// 官方的 `lz4`，Bamboo 写不了，用 `deflate`。
    ///
    /// Vanilla's `lz4`, which Bamboo cannot write; `deflate` is used.
    Lz4Unsupported,
    /// 官方也不认的名字（`Invalid region-file-compression value`），用 `deflate`。
    ///
    /// A name vanilla rejects too (`Invalid region-file-compression value`); `deflate` is
    /// used.
    Unknown,
}

/// `initial-enabled-packs` / `initial-disabled-packs`：新世界（没有 `level.dat`）的数据包
/// 选择，官方 `DedicatedServerProperties.initialDataPackConfiguration`。已有世界用
/// `level.dat` 里的 `DataPacks`，不看这一项。
///
/// `initial-enabled-packs` / `initial-disabled-packs`: the data pack selection of a new world
/// (no `level.dat`), vanilla `DedicatedServerProperties.initialDataPackConfiguration`. An
/// existing world uses the `DataPacks` of its `level.dat` instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialDataPacks {
    /// 先选中的包，按写的顺序。
    ///
    /// Packs selected first, in the written order.
    pub enabled: Vec<String>,
    /// 不自动加进来的包。
    ///
    /// Packs not added automatically.
    pub disabled: Vec<String>,
}

impl Default for InitialDataPacks {
    /// 官方 `WorldDataConfiguration.DEFAULT` 的包：只选 `vanilla`。
    ///
    /// The packs of vanilla `WorldDataConfiguration.DEFAULT`: just `vanilla`.
    fn default() -> Self {
        Self {
            enabled: vec!["vanilla".to_owned()],
            disabled: Vec::new(),
        }
    }
}

impl InitialDataPacks {
    /// 官方 `getDatapackConfig`：两项各按 `Splitter.on(',').trimResults()` 切开。空串也切出
    /// 一个空名字（`Splitter` 不丢空段），和官方一样当成一个找不到的包。
    ///
    /// Vanilla `getDatapackConfig`: each entry is split by `Splitter.on(',').trimResults()`.
    /// An empty string still yields one empty name (the splitter keeps empty pieces), a
    /// pack that is not found, as in vanilla.
    pub fn parse(enabled: &str, disabled: &str) -> Self {
        let split = |text: &str| text.split(',').map(|id| id.trim().to_owned()).collect();
        Self {
            enabled: split(enabled),
            disabled: split(disabled),
        }
    }
}

impl ServerProperties {
    pub(crate) fn scaled_tracking_range(&self, blocks: i32) -> i32 {
        blocks * self.entity_broadcast_range_percentage.clamp(10, 1000) / 100
    }
}

/// 官方 `Difficulty.byId`（`OutOfBoundsStrategy.WRAP`）和 `Difficulty.byName`。
/// 名字不认识时返回 `None`，调用方换成默认值 EASY。
///
/// Official `Difficulty.byId` (`OutOfBoundsStrategy.WRAP`) and `Difficulty.byName`.
/// An unknown name gives `None`; the caller substitutes the default EASY.
pub fn parse_difficulty(value: &str) -> Option<Difficulty> {
    if let Some(id) = parse_java_int(value) {
        return Some(Difficulty::ALL[id.rem_euclid(4) as usize]);
    }
    Difficulty::ALL.into_iter().find(|d| d.name() == value)
}

/// 官方 `GameType.byId`（`OutOfBoundsStrategy.ZERO`）和 `GameType.byName(name)`：
/// 越界的编号和不认识的名字都是生存模式。
///
/// Official `GameType.byId` (`OutOfBoundsStrategy.ZERO`) and `GameType.byName(name)`:
/// an out-of-range id and an unknown name are both survival.
pub fn parse_game_mode(value: &str) -> GameMode {
    if let Some(id) = parse_java_int(value) {
        return game_mode_by_id(id);
    }
    [
        GameMode::Survival,
        GameMode::Creative,
        GameMode::Adventure,
        GameMode::Spectator,
    ]
    .into_iter()
    .find(|mode| game_mode_name(*mode) == value)
    .unwrap_or(GameMode::Survival)
}

fn game_mode_by_id(id: i32) -> GameMode {
    match id {
        1 => GameMode::Creative,
        2 => GameMode::Adventure,
        3 => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

/// 官方 `GameType.getName()`，写回 `server.properties` 用。
///
/// Official `GameType.getName()`, used when writing `server.properties` back.
pub const fn game_mode_name(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "survival",
        GameMode::Creative => "creative",
        GameMode::Adventure => "adventure",
        GameMode::Spectator => "spectator",
    }
}

/// 官方 `Difficulty.getSerializedName()`，写回 `server.properties` 用。
///
/// Official `Difficulty.getSerializedName()`, used when writing `server.properties` back.
pub const fn difficulty_name(difficulty: Difficulty) -> &'static str {
    difficulty.name()
}

/// 官方 `deserializePermission`：整数经 `PermissionLevel.byId`（`CLAMP`）夹到 0..=4，
/// 不是整数返回 `None`。
///
/// Official `deserializePermission`: an integer is clamped to 0..=4 by
/// `PermissionLevel.byId` (`CLAMP`); a non-integer gives `None`.
pub fn parse_permission_level(value: &str) -> Option<u8> {
    parse_java_int(value).map(|level| level.clamp(0, 4) as u8)
}

/// Java `Integer.parseInt`：可选的一个正负号加十进制数字，不能有空白，溢出算失败。
///
/// Java `Integer.parseInt`: one optional sign and decimal digits, no whitespace,
/// overflow fails.
pub fn parse_java_int(value: &str) -> Option<i32> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// 启动时把配置套到世界上。`fresh_world` 表示没有读到 `level.dat`。
///
/// 顺序照官方：新世界的 `LevelSettings` 带 `hardcore`；`initServer` 每次启动都用
/// `gamemode` 覆盖默认游戏模式；`loadLevel` 的 `forceDifficulty` 每次启动都用
/// `difficulty` 覆盖难度（无视锁定），极限模式下固定为 HARD。
///
/// Apply the settings to the world at startup. `fresh_world` means no `level.dat` was
/// read. Order follows vanilla: a new world's `LevelSettings` carries `hardcore`;
/// `initServer` overrides the default game mode with `gamemode` on every start; and
/// `forceDifficulty` in `loadLevel` overrides the difficulty with `difficulty` on every
/// start (ignoring the lock), pinned to HARD in hardcore.
pub(crate) fn apply_at_startup(
    global: &mut Global,
    properties: &ServerProperties,
    fresh_world: bool,
) {
    let state = global.state_mut();
    if fresh_world {
        state.hardcore = properties.hardcore;
    }
    if let Some(mode) = properties.game_mode {
        state.default_game_mode = mode;
    }
    if let Some(difficulty) = properties.difficulty {
        global.set_difficulty(difficulty);
    }
    global.admin.idle_timeout_minutes = properties.player_idle_timeout;
    global.admin.enforce_whitelist = properties.enforce_whitelist;
    // 存档里的边界已经读回来了：官方也是先建好维度（读 `world_border.dat`），再设绝对最大值。
    // The saved border is already restored: vanilla also creates the level (reading
    // `world_border.dat`) before setting the absolute maximum.
    global
        .world_border_mut()
        .set_absolute_max_size(properties.max_world_size);
    global.properties = *properties;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_accepts_ids_with_wrap_and_exact_names() {
        assert_eq!(parse_difficulty("0"), Some(Difficulty::Peaceful));
        assert_eq!(parse_difficulty("3"), Some(Difficulty::Hard));
        // `ByIdMap` 的 WRAP 是 `Mth.positiveModulo`。
        // `ByIdMap` WRAP is `Mth.positiveModulo`.
        assert_eq!(parse_difficulty("5"), Some(Difficulty::Easy));
        assert_eq!(parse_difficulty("-1"), Some(Difficulty::Hard));
        assert_eq!(parse_difficulty("normal"), Some(Difficulty::Normal));
        // `StringRepresentable.EnumCodec.byName` 区分大小写。
        // `StringRepresentable.EnumCodec.byName` is case sensitive.
        assert_eq!(parse_difficulty("Normal"), None);
        assert_eq!(parse_difficulty(""), None);
        assert_eq!(parse_difficulty(" 2"), None);
    }

    #[test]
    fn game_mode_falls_back_to_survival() {
        assert_eq!(parse_game_mode("1"), GameMode::Creative);
        assert_eq!(parse_game_mode("spectator"), GameMode::Spectator);
        assert_eq!(parse_game_mode("7"), GameMode::Survival);
        assert_eq!(parse_game_mode("-1"), GameMode::Survival);
        assert_eq!(parse_game_mode("Creative"), GameMode::Survival);
    }

    #[test]
    fn permission_level_is_clamped() {
        assert_eq!(parse_permission_level("2"), Some(2));
        assert_eq!(parse_permission_level("9"), Some(4));
        assert_eq!(parse_permission_level("-3"), Some(0));
        assert_eq!(parse_permission_level("owner"), None);
    }

    #[test]
    fn java_int_rules() {
        assert_eq!(parse_java_int("+7"), Some(7));
        assert_eq!(parse_java_int("-7"), Some(-7));
        assert_eq!(parse_java_int("2147483648"), None);
        assert_eq!(parse_java_int("1_0"), None);
        assert_eq!(parse_java_int("+"), None);
    }

    #[test]
    fn startup_forces_difficulty_and_game_mode_over_the_save() {
        let mut global = Global::default();
        global.state_mut().difficulty = Difficulty::Peaceful;
        global.state_mut().difficulty_locked = true;
        let properties = ServerProperties {
            difficulty: Some(Difficulty::Normal),
            game_mode: Some(GameMode::Adventure),
            player_idle_timeout: 5,
            enforce_whitelist: true,
            op_permission_level: 2,
            ..ServerProperties::default()
        };
        apply_at_startup(&mut global, &properties, false);
        assert_eq!(global.state().difficulty, Difficulty::Normal);
        assert_eq!(global.state().default_game_mode, GameMode::Adventure);
        assert_eq!(global.admin.idle_timeout_minutes, 5);
        assert!(global.admin.enforce_whitelist);
        assert_eq!(global.properties.op_permission_level, 2);
    }

    /// `max-world-size` 成为世界边界的绝对最大值：大到超出它的边界被夹回来。
    ///
    /// `max-world-size` becomes the border's absolute maximum: a larger border is clamped.
    #[test]
    fn max_world_size_caps_the_border() {
        let mut global = Global::default();
        let properties = ServerProperties {
            max_world_size: 1000,
            ..ServerProperties::default()
        };
        apply_at_startup(&mut global, &properties, false);
        let border = global.world_border();
        assert_eq!(border.absolute_max_size(), 1000);
        assert_eq!(border.max_x(), 1000.0);
        assert_eq!(border.min_z(), -1000.0);
    }

    /// `RegionFileVersion.configure`：三个名字区分大小写；`lz4` 在 Bamboo 退回 `deflate`。
    ///
    /// `RegionFileVersion.configure`: the three names are case sensitive; `lz4` falls back
    /// to `deflate` in Bamboo.
    #[test]
    fn region_compression_names_follow_region_file_version() {
        assert_eq!(
            region_compression("deflate"),
            (RegionCompression::Zlib, None)
        );
        assert_eq!(region_compression("none"), (RegionCompression::None, None));
        assert_eq!(
            region_compression("lz4"),
            (
                RegionCompression::Zlib,
                Some(RegionCompressionIssue::Lz4Unsupported)
            )
        );
        for name in ["Deflate", "gzip", "", "zlib"] {
            assert_eq!(
                region_compression(name),
                (
                    RegionCompression::Zlib,
                    Some(RegionCompressionIssue::Unknown)
                ),
                "{name}"
            );
        }
    }

    /// `Splitter.on(',').trimResults()`：段两边的空白去掉，空段保留。
    ///
    /// `Splitter.on(',').trimResults()`: whitespace around each piece goes, empty pieces stay.
    #[test]
    fn initial_data_packs_split_like_the_guava_splitter() {
        let packs = InitialDataPacks::parse(" vanilla , file/a,,file/b ", "");
        assert_eq!(packs.enabled, ["vanilla", "file/a", "", "file/b"]);
        assert_eq!(packs.disabled, [""]);
        assert_eq!(
            InitialDataPacks::parse("vanilla", "file/x"),
            InitialDataPacks {
                enabled: vec!["vanilla".to_owned()],
                disabled: vec!["file/x".to_owned()],
            }
        );
        assert_eq!(InitialDataPacks::parse("vanilla", "").enabled, ["vanilla"]);
    }

    #[test]
    fn hardcore_only_applies_to_a_fresh_world_and_pins_hard() {
        let properties = ServerProperties {
            hardcore: true,
            difficulty: Some(Difficulty::Easy),
            ..ServerProperties::default()
        };
        let mut loaded = Global::default();
        apply_at_startup(&mut loaded, &properties, false);
        assert!(!loaded.state().hardcore);
        assert_eq!(loaded.state().difficulty, Difficulty::Easy);

        let mut fresh = Global::default();
        apply_at_startup(&mut fresh, &properties, true);
        assert!(fresh.state().hardcore);
        assert_eq!(fresh.state().difficulty, Difficulty::Hard);
    }

    #[test]
    fn embedded_default_changes_nothing() {
        let mut global = Global::default();
        let before = (global.state().difficulty, global.state().default_game_mode);
        apply_at_startup(&mut global, &ServerProperties::default(), true);
        assert_eq!(
            (global.state().difficulty, global.state().default_game_mode),
            before
        );
        assert!(!global.state().hardcore);
        assert_eq!(global.properties.op_permission_level, 4);
    }
}
