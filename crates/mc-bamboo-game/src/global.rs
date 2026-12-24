//! 全局状态：世界时间和已进入 Play 的玩家名单。
//!
//! 这里碰不到玩家和链路。方法只返回要广播的帧，由 [`World`](crate::World) 决定发给谁。

use std::{collections::BTreeMap, sync::Arc};

mod clocks;
use clocks::PackClocks;

use mc_bamboo_blocks::{BlockGameRules, BlockWeather, WorldBorder};
use mc_bamboo_core::{DimId, PerDim};
use mc_bamboo_protocol::{
    packet::{
        play::{
            ChangeDifficulty, GameMode, PlayerInfoEntry, PlayerInfoRemove, PlayerInfoUpdate,
            SetDefaultSpawnPosition,
        },
        profile::ProfileProperty,
    },
    text::{Color, Component},
};
use uuid::Uuid;

use crate::{
    gamerules::GameRuleSet,
    inbound::PlayerId,
    links::encode_frames,
    plugin::hiding::ListFrames,
    region::Region,
    scoreboard::Scoreboard,
    world_state::{Difficulty, RespawnData, Weather, WorldState},
};

/// 官方的条件是 `++counter > 600`，所以实际周期是 601 tick。
const LATENCY_BROADCAST_THRESHOLD: u32 = 600;

/// 世界时间。写进 `level.dat` 的 `Time`，开服从那里恢复（官方
/// `PrimaryLevelData.parse` 的 `gameTime`）。和
/// [`RegionTick`](crate::region::RegionTick) 同步增长，但不是一回事，不能互相比较。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct GameTime(pub(crate) i64);

pub(crate) use mc_bamboo_data::timeline::Clock;

/// 名单上的一名玩家。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RosterEntry {
    pub(crate) uuid: Uuid,
    pub(crate) name: String,
    /// 皮肤等属性，由 session server 或者代理给出。名单上的人都要带着，
    /// 别人才能看到真实皮肤。
    pub(crate) properties: Vec<ProfileProperty>,
    pub(crate) game_mode: GameMode,
    /// 毫秒。
    pub(crate) latency: i32,
    pub(crate) permission_level: u8,
    /// 进到世界里的时刻（Unix 毫秒）。 / When they entered the world, in Unix milliseconds.
    pub(crate) joined_ms: i64,
    pub(crate) show_hat: bool,
    /// 验过的聊天会话。进服时还没有，等 `chat_session_update` 之后再单独广播。
    ///
    /// Validated chat session. Join has none; `chat_session_update` broadcasts it afterwards.
    pub(crate) chat_session: Option<crate::secure_chat::SessionUpdate>,
}

impl RosterEntry {
    fn tab_entry(&self) -> PlayerInfoEntry<'_> {
        PlayerInfoEntry {
            uuid: self.uuid,
            name: &self.name,
            properties: &self.properties,
            game_mode: self.game_mode,
            listed: true,
            latency: self.latency,
            display_name: None,
            list_order: 0,
            show_hat: self.show_hat,
            chat_session: self.chat_session.as_ref().map(|session| {
                mc_bamboo_protocol::packet::play::ChatSessionView {
                    session_id: session.session_id,
                    expires_at_millis: session.expires_at_millis,
                    public_key: &session.public_key,
                    key_signature: &session.key_signature,
                }
            }),
        }
    }
}

/// 不属于任何区块的状态。`WorldState` 里的随机序列没有 `Debug`。
pub(crate) struct Global {
    pub(crate) management: Option<Box<crate::management::Service>>,
    /// 见 [`crate::management::LiveSettings`]；没有连接层时（单元测试）是空的。
    /// See [`crate::management::LiveSettings`]; `None` without a connection layer (unit tests).
    pub(crate) live_settings: Option<Box<crate::management::LiveSettings>>,
    pub(crate) tick_requests: std::collections::BTreeSet<PlayerId>,
    pub(crate) tick_sample: crate::debug_subscriptions::TickTimes,
    pub(crate) plugin_timers: crate::plugin::Timers,
    pub(crate) plugin_session: Option<Arc<crate::plugin::Session>>,
    pub(crate) hiding: Option<Arc<crate::plugin::hiding::Hiding>>,
    pub(crate) plugin_desk: crate::plugin::Desk,
    pub(crate) plugin_world_effects: Vec<crate::global_port::GlobalEffect>,
    pub(crate) plugin_ticket_changes: Vec<mc_bamboo_plugin::TicketChange>,
    /// 插件交给主控、还没处理的区域和等待。 / Regions and waits plugins handed over, not handled yet.
    pub(crate) plugin_requests: Vec<crate::plugin::regions::Request>,
    /// 发给各岛的区域表。 / The region table islands get.
    pub(crate) plugin_regions: Option<Arc<crate::plugin::regions::Index>>,
    /// 这一刻该在什么时候跑完，没装插件时不记。 / When this tick should end, unset without plugins.
    pub(crate) tick_deadline: Option<std::time::Instant>,
    time: GameTime,
    /// 主世界时钟。官方初值；老存档从 `world_clocks.dat` 恢复。
    ///
    /// The overworld clock, with official defaults; a saved world restores
    /// `world_clocks.dat`.
    clock: Clock,
    /// 末地时钟，和主世界用同一个官方初值。
    ///
    /// The End clock, with the same official defaults.
    end_clock: Clock,
    pack_clocks: Option<Box<PackClocks>>,
    roster: BTreeMap<PlayerId, RosterEntry>,
    /// 名单换过几版：有人进出、改模式、改权限时加一。延迟变了不算。
    /// Goes up when someone comes or goes or their mode or permission changes, not for latency.
    roster_version: u64,
    /// 关服时留给各条连接写的离开消息。 / Leave messages left for the connections at shutdown.
    pub(crate) farewells: BTreeMap<PlayerId, crate::inbound::Farewell>,
    tab_names: Option<BTreeMap<PlayerId, mc_bamboo_protocol::text::Component>>,
    /// 插件排的列表次序，每个插件一层，后装的算数。
    /// List orders set by plugins, one layer each; the plugin loaded last decides.
    tab_orders: BTreeMap<PlayerId, BTreeMap<usize, i32>>,
    permission_players: Option<Arc<crate::plugin::permissions::Players>>,
    /// 官方 `MinecraftServer.tickCount`：每次开服从 0 数起，不存档。
    /// `tickServer` 在 `tickChildren` 之前 `++tickCount`，Bamboo 在 `World::tick`
    /// 开头做同样的事。不能拿 `GameTime` 代替：读档时 `level.dat` 的 `Time`
    /// 接着上次的走，和 `tickCount` 的相位一般不同。
    ///
    /// Official `MinecraftServer.tickCount`: starts at 0 every launch and is
    /// not saved. `tickServer` does `++tickCount` before `tickChildren`;
    /// Bamboo does the same at the start of `World::tick`. It cannot be
    /// replaced by `GameTime`, which resumes from `level.dat`'s `Time`.
    server_ticks: i32,
    pub(crate) tick_rate: crate::tick_rate::ServerTickRateManager,
    /// `/debug` 和 `/perf` 的计时。 / `/debug` and `/perf` timing.
    pub(crate) profilers: crate::command::profiling::TickProfilers,
    /// 测试专用：故意按 `gameTime` 判断周期同步（旧的错相位），改坏确认。
    #[cfg(test)]
    pub(crate) time_sync_break_by_game_time: bool,
    ticks_since_latency_broadcast: u32,
    /// 游戏规则。按官方 `GameRuleMap.CODEC` 写进 `data/minecraft/game_rules.dat`，
    /// 启动时读回。和 [`GlobalView`] 共享，改的时候才复制一份。
    ///
    /// Game rules. Saved to `data/minecraft/game_rules.dat` with the official
    /// `GameRuleMap.CODEC` and read back at startup. Shared with [`GlobalView`];
    /// copied only when written.
    rules: Arc<GameRuleSet>,
    /// 难度、出生点、天气等世界设置。难度、默认游戏模式、出生点写进 `level.dat` 并读回；
    /// 天气、种子、随机序列不存档。
    ///
    /// Difficulty, spawn, weather and other world settings. Difficulty, default
    /// game mode and spawn are saved to `level.dat` and read back; weather, seed
    /// and random sequences are not saved.
    state: WorldState,
    /// 官方 `server.properties` 里归世界线程管的项，启动时由
    /// [`apply_at_startup`](crate::server_properties::apply_at_startup) 填好。
    ///
    /// The `server.properties` entries the world thread owns, filled at startup by
    /// [`apply_at_startup`](crate::server_properties::apply_at_startup).
    pub(crate) properties: crate::server_properties::ServerProperties,
    /// 这一刻主控决定跳过夜晚；发布给每个岛，让它们在自己一刻开头叫醒玩家。
    /// 每刻开头重置，只在跳早的那一刻为真。
    ///
    /// The master decided to skip the night this tick; published to every
    /// island so each wakes its players at the start of its own tick. Reset
    /// at the start of each tick.
    ///
    /// 每个维度一份（多维度设计稿 2.3：睡眠判定是各维度在自己的 `ServerLevel.tick` 里做的）。
    /// One per dimension (dimension design 2.3: each dimension decides in its
    /// own `ServerLevel.tick`).
    pub(crate) sleep_skip: PerDim<bool>,
    /// 每个维度的 `ServerLevel.emptyTime`（见 `World::tick_empty_time`），按岛的维度发布。
    ///
    /// Each dimension's `ServerLevel.emptyTime` (see `World::tick_empty_time`),
    /// published by the island's dimension.
    pub(crate) empty_time: PerDim<u32>,
    /// 全服一份的计分板和队伍，存进 `data/minecraft/scoreboard.dat`。和 [`GlobalView`] 共享，
    /// 改的时候才复制一份。
    ///
    /// The one scoreboard and team set for the whole server, saved to
    /// `data/minecraft/scoreboard.dat`. Shared with [`GlobalView`]; copied only when written.
    scoreboard: Arc<Scoreboard>,
    /// 全服一份的地图索引与地图数据（`data/minecraft/maps/last_id.dat` 与 `<id>.dat`）。
    /// 和 [`GlobalView`] 共享；每张地图按 `Arc` 独立写时复制，避免改一张图复制整张表。
    ///
    /// The one server-wide map index and map data store (`data/minecraft/maps/`).
    /// Shared with [`GlobalView`]; each map is copy-on-write via `Arc`.
    maps: Arc<crate::map::MapStore>,
    pub(crate) lodestones: crate::lodestone::Cache,
    pub(crate) exploration_trades: Vec<crate::exploration_map::trade::OpenTrade>,
    pub(crate) exploration_chests: Vec<crate::exploration_map::chest::OpenChest>,
    /// 全服一份的自定义 Boss 栏。不写存档。
    ///
    /// The one set of custom boss bars for the whole server. Never saved.
    boss_bars: crate::scoreboard::BossBars,
    /// 定位栏的发射方表：岛交回时并进来，随快照发给每个岛（写时复制）。不写存档。
    ///
    /// The locator bar's transmitter table: islands' reports are folded in at
    /// hand-back and it goes out with the snapshot (copy on write). Never saved.
    waypoints: Arc<crate::waypoints::WaypointBoard>,
    /// 主世界的边界。官方按维度各有一份，这里按设计稿 6.6 放在 `Global`（全局状态）：
    /// 同一个维度以后拆成多个 region 时它们要看到同一份，region 每刻只读一份快照。
    /// 权威副本写进按维度存放的 `world_border.dat`（`export_settings` / `restore`，
    /// `restore` 传存档里的游戏时间），启动时读回。
    ///
    /// The overworld's world border. Vanilla keeps one per dimension; here it lives on
    /// `Global` (§6.6 global state) so future regions of the same dimension share it,
    /// each reading a snapshot every tick. It is saved to the per-dimension
    /// `world_border.dat` (`export_settings` / `restore` with the saved game time)
    /// and read back at startup.
    ///
    /// 现在每个维度一份（多维度设计稿 2.3，官方 `ServerLevel.getWorldBorder()` 从本维度的
    /// `SavedDataStorage` 取）；快照按岛的维度投影。
    /// Now one per dimension (dimension design 2.3; vanilla
    /// `ServerLevel.getWorldBorder()` reads the dimension's own
    /// `SavedDataStorage`); the snapshot projects the island's dimension.
    world_border: PerDim<WorldBorder>,
    /// 测试专用：三个维度共用主世界那一份边界（改坏确认，模拟「边界没按维度分开」）。
    ///
    /// Test only: every dimension shares the overworld's border (break-it
    /// check modelling "the border is not split by dimension").
    #[cfg(test)]
    pub(crate) shared_border: bool,
    /// OP、封禁和白名单的权威副本。世界线程是唯一写者。
    pub(crate) admin: crate::admin::AdminState,
    pub(crate) profile_lookup: Option<crate::admin::ProfileLookup>,
    /// 名单变更后发布给连接层并写盘的通道。没有连接层时（单元测试）是 `None`。
    pub(crate) admin_messages: Option<std::sync::mpsc::Sender<crate::admin::AdminMessage>>,
    /// 命令改了东西当场记进大事记，见 [`crate::command::note`]。
    /// Where a command's changes go into the timeline at once, see [`crate::command::note`].
    pub(crate) notes: Option<crate::admin::Notes>,
    /// 命令压进来的存档请求，由 `World` 在 tick 里消费（命令动作不碰 IO）。
    pub(crate) save_requests: Vec<crate::save_session::SaveCommand>,
    /// `/forceload` 强制加载的区块，官方 `TicketStorage.chunksWithForcedTickets`（只看主世界）。
    /// 票本身在 Director 的票表里；这一份是命令查询和存档 `chunk_tickets.dat` 用的权威副本。
    ///
    /// The chunks `/forceload` keeps loaded, official `TicketStorage.chunksWithForcedTickets`
    /// (overworld only). The tickets themselves live in the Director's table; this is the
    /// authoritative copy for command queries and the `chunk_tickets.dat` save.
    pub(crate) forced_chunks: std::collections::BTreeSet<mc_bamboo_core::ChunkPos>,
    /// 下界、末地强制加载的区块（主世界的在 [`Self::forced_chunks`]，命令层现在只认主世界）。
    /// 下标是 `DimId::index() - 1`，经 [`Self::forced_in`] / [`Self::forced_in_mut`] 取。
    ///
    /// The nether's and end's force-loaded chunks (the overworld's are in
    /// [`Self::forced_chunks`]; the command layer only knows the overworld
    /// today). Indexed by `DimId::index() - 1`, reached through
    /// [`Self::forced_in`] / [`Self::forced_in_mut`].
    forced_elsewhere: [std::collections::BTreeSet<mc_bamboo_core::ChunkPos>; 2],
    /// 改了强制加载以后要交给 Director 的票操作；世界线程每刻收走（命令动作不碰票表）。
    ///
    /// Ticket operations for the Director after a force-load change; the world thread
    /// collects them every tick (command actions never touch the ticket table).
    pub(crate) ticket_requests: Vec<mc_bamboo_world::director::TicketOp>,
    /// 给任意维度的票操作（读档恢复下界、末地的强制加载等），世界线程每刻收走交给那个维度
    /// 的宿主（没有就先建）。主世界的老路径仍是 [`Self::ticket_requests`]。
    ///
    /// Ticket operations for any dimension (restoring the nether's and end's
    /// force-loads at start-up and so on); the world thread collects them every
    /// tick for that dimension's host, building it if needed. The overworld's
    /// old path is still [`Self::ticket_requests`].
    pub(crate) dim_ticket_requests:
        Vec<(mc_bamboo_core::DimId, mc_bamboo_world::director::TicketOp)>,
    /// 自动保存开关的权威镜像（命令改它，`World` 同步到存档会话）。
    pub(crate) save_auto: bool,
    /// 官方 `CommandStorage`：`/data storage` 的全服 NBT。不写存档。
    ///
    /// Official `CommandStorage`: the global `/data storage` NBT. Not saved.
    pub(crate) command_storage: crate::command::data_source::CommandStorage,
    /// 官方 `MinecraftServer.getStopwatches()`：`/stopwatch` 的全服秒表，存进
    /// `data/minecraft/stopwatches.dat`。
    ///
    /// The official `MinecraftServer.getStopwatches()`: the server-wide `/stopwatch`
    /// table, saved to `data/minecraft/stopwatches.dat`.
    pub(crate) stopwatches: crate::command::stopwatch::Stopwatches,
    /// 官方 `GameTestTicker.SINGLETON`：在跑的测试和上一轮失败的测试。
    ///
    /// Vanilla `GameTestTicker.SINGLETON`: the running tests and last run's failures.
    pub(crate) game_tests: crate::gametest::runner::Tests,
    /// `/random` 和 `/loot` 的按名随机序列（官方 `ServerLevel.getRandomSequences()`，全世界
    /// 一份）。按世界种子建，不存档。岛的实施计划 3.3「岛的随机源」第 2 条：放在主控上，
    /// 用它的命令归全局类，所以多岛时同名序列也只有一条。
    ///
    /// The named random sequences of `/random` and `/loot` (vanilla
    /// `ServerLevel.getRandomSequences()`, one per world), built from the world
    /// seed and not saved. Island plan 3.3 item 2: they live on the master and
    /// the commands using them are global, so a name has one sequence even with
    /// several islands.
    pub(crate) random_sequences: mc_bamboo_loot::RandomSequences,
    /// 多岛时天气自己的随机源（自然推进和 `/weather` 不给时长时取数，计划 3.3「岛的随机源」
    /// 第 4 条、8.2 第 6 条）。`None` 是只有一个岛：天气照官方用那个岛的 `Level.random`。
    ///
    /// The weather's own random source with several islands (the cycle and
    /// `/weather` without a duration draw from it; plan 3.3 item 4, 8.2 item 6).
    /// `None` with one island: the weather uses that island's `Level.random`
    /// as vanilla does.
    pub(crate) weather_random: Option<mc_bamboo_blocks::random::LevelRandom>,
    pub(crate) spawners: Option<crate::village_spawn::Schedule>,
    /// 全服一份的 `WanderingTraderData`（`data/minecraft/wandering_trader.dat`）。
    ///
    /// The one `WanderingTraderData` (`data/minecraft/wandering_trader.dat`).
    pub(crate) wandering_trader_data:
        mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
    /// 权威的世界生成参数（种子、世界类型、flat 预设、结构开关）。启动时定下来，
    /// 发布到岛上的全局快照，之后整局不变。
    ///
    /// The authoritative world generation parameters (seed, level type, flat
    /// preset, structures). Fixed at startup and published to the islands'
    /// global snapshot; it never changes during a session.
    pub(crate) world_gen: crate::world_options::WorldGenConfig,
    /// 数据包：仓库、当前这一代数据、后台重载和计划事件（`docs/datapack-design.md`）。
    ///
    /// Data packs: the repository, the current generation, the background reload and the
    /// scheduled events (`docs/datapack-design.md`).
    pub(crate) packs: crate::datapack::PackState,
    /// 这一刻 `#tick` 和到期的计划事件由各岛自己跑（多岛），而不是主控（用户决定
    /// 2026-11-28 第 1 条）。`World` 每刻开头按岛的个数定，随快照发布。
    ///
    /// This tick the islands run `#tick` and due scheduled events themselves (several
    /// islands) instead of the master (user decision 2026-11-28, item 1). `World` sets
    /// it from the island count at the start of each tick; it is published with the
    /// snapshot.
    pub(crate) functions_on_islands: bool,
    /// 发给各岛的到期计划事件的批次号（见 `Region::due_functions`）。
    ///
    /// The batch number of due scheduled events handed to the islands (see
    /// `Region::due_functions`).
    pub(crate) due_sequence: u64,
    /// 这是岛线程上的「影子」副本（见 [`with_shadow`]），不是权威的那一份：它的
    /// [`publish`](Self::publish) 只把计分板和命令存储换进岛的快照。
    ///
    /// This is an island thread's shadow copy (see [`with_shadow`]), not the authoritative
    /// one: its [`publish`](Self::publish) only swaps the scoreboard and command storage
    /// into the island's snapshot.
    shadow: bool,
}

thread_local! {
    static SHADOW: std::cell::RefCell<Option<Box<Global>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// 这个线程上整份快照发布了几次；测试用它守「一刻的函数只整份发布一次」。
    ///
    /// How many full snapshot publishes this thread has done; tests use it to pin "one
    /// full publish per tick of functions".
    static FULL_PUBLISHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// 见 [`FULL_PUBLISHES`]。
///
/// See [`FULL_PUBLISHES`].
#[cfg(test)]
pub(crate) fn full_publishes() -> u64 {
    FULL_PUBLISHES.with(std::cell::Cell::get)
}

/// 在岛自己的快照上试做一条只动计分板 / 命令存储的全局类命令（多岛时岛在自己的线程上跑
/// 函数，拿不到权威的 `Global`）。动作拿到的是这个线程的影子 `Global`：计分板和命令存储
/// 取自岛的快照（写时复制），做完把写过的那一份换回快照，所以同一个岛同一刻里后面的命令
/// 读得到前面的写，和官方一样。权威副本上的结果由主控在交回时重做这条命令得到。`mute`
/// 为真时这一次产生的包都丢掉（重做时再发）。
///
/// Apply a global command that only touches the scoreboard / command storage to the
/// island's own snapshot (with several islands, functions run on island threads and
/// cannot reach the authoritative `Global`). The action gets this thread's shadow
/// `Global`: its scoreboard and command storage come from the island's snapshot (copy on
/// write) and the written copies go back into the snapshot afterwards, so later commands
/// of the same island and tick read earlier writes, as on the official server. The
/// authoritative result comes from the master replaying the command at hand-back. With
/// `mute` the packets produced here are dropped (the replay sends them).
pub(crate) fn with_shadow<W: AsMut<Region> + ?Sized, T>(
    region: &mut W,
    mute: bool,
    f: impl FnOnce(&mut Global, &mut W) -> T,
) -> T {
    let mut shadow = SHADOW
        .with(|cell| cell.borrow_mut().take())
        .unwrap_or_else(|| {
            Box::new(Global {
                shadow: true,
                ..Global::default()
            })
        });
    let view = &region.as_mut().global;
    shadow.time = view.time;
    shadow.rules = Arc::clone(&view.rules);
    shadow.scoreboard = Arc::clone(&view.scoreboard);
    shadow.command_storage = view.command_storage.clone();
    let mark = mute.then(|| region.as_mut().links.begin_muted());
    let result = f(&mut shadow, region);
    if let Some(mark) = mark {
        region.as_mut().links.end_muted(mark);
    }
    shadow.refresh_shared(region.as_mut());
    SHADOW.with(|cell| *cell.borrow_mut() = Some(shadow));
    result
}

/// 方块和矿车先用岛的时钟、规则和世界设置判定同刻连锁，实际广播和事件由主控发。
/// Blocks and carts use the island's clocks, rules and settings for same-tick chains.
/// The master owns the broadcasts and events.
pub(crate) fn with_settings_shadow<W: AsMut<Region> + ?Sized, T>(
    region: &mut W,
    f: impl FnOnce(&mut Global, &mut W) -> T,
) -> T {
    with_shadow(region, true, |shadow, region| {
        let view = &region.as_mut().global;
        shadow.clock = view.clock;
        shadow.end_clock = view.end_clock;
        shadow.state.difficulty = view.difficulty;
        shadow.state.hardcore = view.hardcore;
        shadow.state.weather = view.weather;
        shadow.state.seed = view.seed;
        let result = f(shadow, region);
        shadow.refresh_settings(region.as_mut());
        result
    })
}

impl Default for Global {
    fn default() -> Self {
        Self {
            plugin_timers:Default::default(),
            plugin_session: None,
            hiding: None,
            plugin_desk: Default::default(),
            plugin_world_effects: Vec::new(),
            plugin_ticket_changes: Vec::new(),
            plugin_requests: Vec::new(),
            plugin_regions: None,
            tick_deadline: None,
            time: GameTime::default(),
            clock: Clock::default(),
            end_clock: Clock::default(),
            pack_clocks: None,
            roster: BTreeMap::new(),
            roster_version: 0,
            farewells: BTreeMap::new(),
            tab_names: None,
            tab_orders: BTreeMap::new(),
            permission_players: None,
            server_ticks: 0,
            tick_rate: Default::default(),
            tick_sample: Default::default(),
            tick_requests: Default::default(),
            profilers: Default::default(),
            #[cfg(test)]
            time_sync_break_by_game_time: false,
            ticks_since_latency_broadcast: 0,
            rules: Arc::new(GameRuleSet::vanilla()),
            state: WorldState::default(),
            sleep_skip: PerDim::default(),
            empty_time: PerDim::default(),
            scoreboard: Arc::default(),
            maps: Arc::default(),
            lodestones: crate::lodestone::Cache::default(),
            exploration_chests: Vec::new(),
            exploration_trades: Vec::new(),
            boss_bars: crate::scoreboard::BossBars::default(),
            waypoints: Arc::default(),
            world_border: PerDim::default(),
            #[cfg(test)]
            shared_border: false,
            admin: crate::admin::AdminState::default(),
            admin_messages: None,
            notes: None,
            profile_lookup: None,
            management: None,
            live_settings: None,
            save_requests: Vec::new(),
            forced_chunks: std::collections::BTreeSet::new(),
            forced_elsewhere: Default::default(),
            ticket_requests: Vec::new(),
            dim_ticket_requests: Vec::new(),
            save_auto: true,
            command_storage: crate::command::data_source::CommandStorage::default(),
            stopwatches: crate::command::stopwatch::Stopwatches::default(),
            game_tests: crate::gametest::runner::Tests::default(),
            packs: crate::datapack::PackState::default(),
            functions_on_islands: false,
            due_sequence: 0,
            shadow: false,
            random_sequences: mc_bamboo_loot::RandomSequences::new(crate::world_state::WORLD_SEED),
            weather_random: None,
            spawners: None,
            world_gen: crate::world_options::WorldGenConfig::default(),
            properties: crate::server_properties::ServerProperties::default(),
            wandering_trader_data: mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData::default(),
        }
    }
}

impl Global {
    pub(crate) fn time(&self) -> GameTime {
        self.time
    }

    /// 开服从 `level.dat` 的 `Time` 恢复游戏时间（`PrimaryLevelData.parse` 的 `gameTime`）。
    /// 在任何 tick 之前调用，岛的时钟随后从这个值起算。
    ///
    /// Restore the game time from `level.dat`'s `Time` at startup (vanilla's
    /// `PrimaryLevelData.parse` `gameTime`). Called before any tick; the island
    /// clock then starts from this value.
    pub(crate) fn restore_game_time(&mut self, time: i64) {
        self.time = GameTime(time);
    }

    /// 开服从 `world_clocks.dat` 恢复一个世界时钟（`ServerClockInstance.loadFrom`）。
    ///
    /// Restore one world clock from `world_clocks.dat` at startup
    /// (`ServerClockInstance.loadFrom`).
    pub(crate) fn restore_clock(&mut self, name: &str, state: Clock) {
        if let Some(clock) = self.clock_named_mut(name) {
            *clock = state;
        }
    }

    /// 两个维度的默认时钟。 / The default clocks of the two dimensions.
    #[cfg(test)]
    pub(crate) fn clocks(&self) -> [(&'static str, Clock); 2] {
        [
            ("minecraft:overworld", self.clock),
            ("minecraft:the_end", self.end_clock),
        ]
    }

    /// 权威的游戏规则。
    ///
    /// The authoritative game rules.
    pub(crate) fn rules(&self) -> &GameRuleSet {
        &self.rules
    }

    /// 权威的游戏规则，可写。改完要调用 [`publish`](Self::publish)，岛才看得到。
    ///
    /// The authoritative game rules, writable. Call [`publish`](Self::publish)
    /// afterwards so the island sees the change.
    pub(crate) fn rules_mut(&mut self) -> &mut GameRuleSet {
        Arc::make_mut(&mut self.rules)
    }

    /// 全服的计分板和队伍。
    ///
    /// The server-wide scoreboard and teams.
    pub(crate) fn scoreboard(&self) -> &Arc<Scoreboard> {
        &self.scoreboard
    }

    /// [`scoreboard`](Self::scoreboard) 的可变版本。快照还拿着同一份时先复制，
    /// 所以只在真的要写的时候调用。
    ///
    /// Mutable [`scoreboard`](Self::scoreboard). Copies first while a snapshot
    /// still shares it, so call it only when actually writing.
    pub(crate) fn scoreboard_mut(&mut self) -> &mut Scoreboard {
        Arc::make_mut(&mut self.scoreboard)
    }

    /// 写队伍后把重连用的数据同步进定位栏表。 / Publish the transmitters used for team reconnections.
    pub(crate) fn publish_team_waypoints(&mut self, region: &mut Region) {
        if !region.team_waypoints.is_empty() {
            self.apply_waypoints(std::mem::take(&mut region.team_waypoints));
            region.global.waypoints = self.waypoint_board();
        }
    }

    /// 全服的地图索引与地图数据表。
    ///
    /// The server-wide map index and map data store.
    pub(crate) fn maps(&self) -> &crate::map::MapStore {
        &self.maps
    }

    /// [`maps`](Self::maps) 的可变版本。快照还拿着同一份时只复制外层 `BTreeMap`
    /// 指针，每张地图的数据按需写时复制。
    ///
    /// Mutable [`maps`](Self::maps). Clones only the outer map of `Arc` handles
    /// while a snapshot shares it; individual maps are copy-on-write on access.
    pub(crate) fn maps_mut(&mut self) -> &mut crate::map::MapStore {
        Arc::make_mut(&mut self.maps)
    }

    pub(crate) fn adopt_region_maps(&mut self, region: &Region) {
        self.maps = Arc::clone(&region.global.maps);
    }

    pub(crate) fn publish_maps(&self, region: &mut Region) {
        region.global.maps = Arc::clone(&self.maps);
    }

    /// 开服读档或测试时替换全服地图表。
    ///
    /// Replace the server-wide map store (startup load or tests).
    pub(crate) fn set_maps(&mut self, maps: crate::map::MapStore) {
        self.maps = Arc::new(maps);
    }

    /// 这名玩家当前是否在线（全服名单）。
    ///
    /// Whether this player is currently online in the server-wide roster.
    pub(crate) fn is_online(&self, id: PlayerId) -> bool {
        self.roster.contains_key(&id)
    }

    pub(crate) fn online_name(&self, id: PlayerId) -> Option<&str> {
        self.roster.get(&id).map(|entry| entry.name.as_str())
    }

    /// 在线玩家的名字和延迟（毫秒）。 / Online players with their latency in milliseconds.
    pub(crate) fn latencies(&self) -> Vec<(String, i32)> {
        self.roster
            .values()
            .map(|entry| (entry.name.clone(), entry.latency))
            .collect()
    }

    /// 一名在线玩家的延迟（毫秒）；不在线是 `None`。
    /// An online player's latency in milliseconds, `None` when not online.
    pub(crate) fn latency(&self, id: PlayerId) -> Option<i32> {
        self.roster.get(&id).map(|entry| entry.latency)
    }

    /// 管理界面看的在线名单，按进服先后。 / The list of who is online for the admin UI, in join order.
    pub(crate) fn online_players(&self) -> Vec<crate::live::Online> {
        let online = self.roster.iter().map(|(&id, entry)| crate::live::Online {
            id,
            uuid: entry.uuid,
            name: entry.name.clone(),
            mode: crate::server_properties::game_mode_name(entry.game_mode),
            op_level: entry.permission_level,
            joined_ms: entry.joined_ms,
        });
        online.collect()
    }

    pub(crate) fn roster_version(&self) -> u64 {
        self.roster_version
    }

    /// 全服的自定义 Boss 栏。
    ///
    /// The server-wide custom boss bars.
    pub(crate) fn boss_bars(&self) -> &crate::scoreboard::BossBars {
        &self.boss_bars
    }

    /// [`boss_bars`](Self::boss_bars) 的可变版本。
    ///
    /// Mutable [`boss_bars`](Self::boss_bars).
    pub(crate) fn boss_bars_mut(&mut self) -> &mut crate::scoreboard::BossBars {
        &mut self.boss_bars
    }

    /// 权威的世界边界。
    ///
    /// The authoritative world border.
    pub(crate) fn world_border(&self) -> &WorldBorder {
        &self.world_border[DimId::Overworld]
    }

    /// 维度 `dim` 的权威世界边界。
    ///
    /// The authoritative world border of `dim`.
    pub(crate) fn world_border_of(&self, dim: DimId) -> &WorldBorder {
        &self.world_border[self.border_dim(dim)]
    }

    /// 边界按哪个维度取（测试里可以故意弄成全用主世界的）。
    fn border_dim(&self, dim: DimId) -> DimId {
        #[cfg(test)]
        if self.shared_border {
            return DimId::Overworld;
        }
        dim
    }

    /// 维度 `dim` 的权威世界边界，可写。
    ///
    /// The authoritative world border of `dim`, writable.
    pub(crate) fn world_border_of_mut(&mut self, dim: DimId) -> &mut WorldBorder {
        let dim = self.border_dim(dim);
        &mut self.world_border[dim]
    }

    /// 维度 `dim` 强制加载的区块（官方 `TicketStorage.chunksWithForcedTickets`，每维度一份）。
    ///
    /// The chunks `dim` force-loads (vanilla
    /// `TicketStorage.chunksWithForcedTickets`, one per dimension).
    pub(crate) fn forced_in(
        &self,
        dim: DimId,
    ) -> &std::collections::BTreeSet<mc_bamboo_core::ChunkPos> {
        match dim {
            DimId::Overworld => &self.forced_chunks,
            other => &self.forced_elsewhere[other.index() - 1],
        }
    }

    /// 维度 `dim` 强制加载的区块，可写。改了以后要给那个维度的宿主挂 / 撤票。
    ///
    /// The chunks `dim` force-loads, writable; the dimension's host must get
    /// the matching ticket change.
    pub(crate) fn forced_in_mut(
        &mut self,
        dim: DimId,
    ) -> &mut std::collections::BTreeSet<mc_bamboo_core::ChunkPos> {
        match dim {
            DimId::Overworld => &mut self.forced_chunks,
            other => &mut self.forced_elsewhere[other.index() - 1],
        }
    }

    /// 权威的世界边界，可写。命令改完要调用 [`publish`](Self::publish)。
    ///
    /// The authoritative world border, writable. Call [`publish`](Self::publish)
    /// after a command changes it.
    pub(crate) fn world_border_mut(&mut self) -> &mut WorldBorder {
        &mut self.world_border[DimId::Overworld]
    }

    /// 官方 `ServerLevel.tick` 开头的 `getWorldBorder().tick()`。
    ///
    /// Vanilla `getWorldBorder().tick()` at the start of `ServerLevel.tick`.
    pub(crate) fn tick_world_border(&mut self) {
        self.tick_world_border_of(DimId::Overworld);
    }

    /// 维度 `dim` 的 `ServerLevel.tick` 开头的 `getWorldBorder().tick()`。
    ///
    /// Vanilla `getWorldBorder().tick()` at the start of `dim`'s `ServerLevel.tick`.
    pub(crate) fn tick_world_border_of(&mut self, dim: DimId) {
        self.world_border[dim].tick();
    }

    /// 岛读的只读快照（岛的实施计划第 6 节第 5a 步）。
    ///
    /// The read-only snapshot the island reads (island plan, section 6, step 5a).
    pub(crate) fn view(&self) -> GlobalView {
        self.view_for(DimId::Overworld)
    }

    /// 维度 `dim` 的岛读的快照：全服一份的状态照抄，每维度一份的（边界、天色、睡眠、
    /// `emptyTime`）取这个维度的；不能有天气的维度（下界、末地）看到的是不下雨
    /// （多维度设计稿 2.3）。
    ///
    /// The snapshot islands of `dim` read: server-wide state as is, the
    /// per-dimension parts (border, sky darkening, sleep, `emptyTime`) of this
    /// dimension; dimensions that cannot have weather (nether, end) see clear
    /// skies (dimension design 2.3).
    pub(crate) fn view_for(&self, dim: DimId) -> GlobalView {
        self.view_with_config(dim, self.world_gen.for_dimension(dim))
    }

    fn view_with_config(
        &self,
        dim: DimId,
        world_gen: crate::world_options::WorldGenConfig,
    ) -> GlobalView {
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
        let weather = if facts.can_have_weather() {
            self.state.weather
        } else {
            Weather::default()
        };
        GlobalView {
            tick_sample: self.tick_sample,
            ticking: self.tick_rate.snapshot,
            time: self.time,
            clock: self.clock,
            end_clock: self.end_clock,
            pack_clocks: self.pack_clocks.as_deref().map(PackClocks::snapshot),
            block_rules: self.rules.block_snapshot(),
            send_command_feedback: self
                .rules
                .bool(mc_bamboo_data::gamerules::SEND_COMMAND_FEEDBACK),
            log_admin_commands: self
                .rules
                .bool(mc_bamboo_data::gamerules::LOG_ADMIN_COMMANDS),
            command_blocks_work: self
                .rules
                .bool(mc_bamboo_data::gamerules::COMMAND_BLOCKS_WORK),
            rules: Arc::clone(&self.rules),
            weather,
            block_weather: weather.snapshot(),
            timelines: self.game_tests.timelines[dim]
                .unwrap_or_else(|| mc_bamboo_blocks::sky::Timelines::of(facts)),
            sky_darken: self.sky_darken_of(dim),
            villager_activity: self.villager_activity(),
            baby_villager_activity: self.baby_villager_activity(),
            sleep_skip: self.sleep_skip[dim],
            empty_time: self.empty_time[dim],
            world_border: self.world_border_of(dim).clone(),
            difficulty: self.state.difficulty,
            difficulty_locked: self.state.difficulty_locked,
            spawn: self.state.spawn,
            command_storage: self.command_storage.clone(),
            stopwatches: self.stopwatches.clone(),
            default_game_mode: self.state.default_game_mode,
            seed: self.state.seed,
            // 岛读到的是自己维度的生成配置（种子、结构开关全服一份，世界类型只管主世界）。
            // Islands read their own dimension's generation config.
            world_gen,
            idle_timeout_minutes: self.admin.idle_timeout_minutes,
            properties: self.properties,
            hardcore: self.state.hardcore,
            has_ops: !self.admin.ops.is_empty(),
            scoreboard: Arc::clone(&self.scoreboard),
            plugin_boss_bars: self.boss_bars.plugin_snapshot(),
            plugin_permissions: self.permission_view(),
            hiding: self.hiding.clone(),
            plugin_regions: self.plugin_regions.clone(),
            tick_deadline: self.tick_deadline,
            maps: Arc::clone(&self.maps),
            lodestones: Arc::clone(&self.lodestones.facts[dim]),
            waypoints: Arc::clone(&self.waypoints),
            wandering_trader_data: self.wandering_trader_data,
            spawn_plan: self.spawners.as_ref().map(|s| s.plan),
            templates: self.packs.templates.clone(),
            data: Arc::clone(&self.packs.data),
            functions_on_islands: self.functions_on_islands,
        }
    }

    /// 官方 `Level.updateSkyBrightness()`：按当前主世界时钟和天气渐变强度算天色。
    ///
    /// `ServerLevel.tick` 在天气推进之后、`tickTime` 和方块刻之前调一次；这里
    /// 每次发快照时重算，等价于在那一刻用最新状态调用它。
    ///
    /// Official `Level.updateSkyBrightness()`: derive the sky darkening from the
    /// current overworld clock and smoothed weather levels. Vanilla calls it
    /// once per `ServerLevel.tick`, after the weather step and before `tickTime`
    /// and block ticks; recomputing at every publish is equivalent.
    pub(crate) fn sky_darken_of(&self, dim: DimId) -> i32 {
        let test_layers = self.game_tests.timelines[dim];
        if test_layers.is_some() || self.packs.data.bound.registries_have_timelines() {
            let _bound = self.bind_clocks();
            let weather = &self.state.weather;
            let (rain, thunder) = mc_bamboo_blocks::sky::weather_levels(
                weather.o_rain_level,
                weather.rain_level,
                weather.o_thunder_level,
                weather.thunder_level,
            );
            let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
            return test_layers
                .unwrap_or_else(|| mc_bamboo_blocks::sky::Timelines::of(facts))
                .sky_darken(facts, self.clock.total_ticks, rain, thunder);
        }
        if dim == DimId::Overworld {
            return self.sky_darken();
        }
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
        (15.0 - facts.attributes.sky_light_level) as i32
    }

    pub(crate) fn sky_darken(&self) -> i32 {
        let weather = &self.state.weather;
        let (rain, thunder) = mc_bamboo_blocks::sky::weather_levels(
            weather.o_rain_level,
            weather.rain_level,
            weather.o_thunder_level,
            weather.thunder_level,
        );
        mc_bamboo_blocks::sky::sky_darken(self.clock.total_ticks, rain, thunder)
    }

    /// 成年村民当前日程活动（`villager_schedule.json`），和 `sky_darken` 同路径发布给各岛。
    ///
    /// Current adult villager scheduled activity (`villager_schedule.json`), published
    /// to islands along the same path as `sky_darken`.
    pub(crate) fn villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        if self.packs.data.bound.registries_have_timelines() {
            let _bound = self.bind_clocks();
            let facts = mc_bamboo_data::dimension::DimensionFacts::of(DimId::Overworld);
            return mc_bamboo_blocks::sky::villager_activity_in(facts, self.clock.total_ticks);
        }
        mc_bamboo_blocks::sky::villager_activity(self.clock.total_ticks)
    }

    /// 幼年村民当前日程活动（`villager_schedule.json`），和 `sky_darken` 同路径发布给各岛。
    ///
    /// Current baby villager scheduled activity (`villager_schedule.json`), published
    /// to islands along the same path as `sky_darken`.
    pub(crate) fn baby_villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        if self.packs.data.bound.registries_have_timelines() {
            let _bound = self.bind_clocks();
            let facts = mc_bamboo_data::dimension::DimensionFacts::of(DimId::Overworld);
            return mc_bamboo_blocks::sky::baby_villager_activity_in(facts, self.clock.total_ticks);
        }
        mc_bamboo_blocks::sky::baby_villager_activity(self.clock.total_ticks)
    }

    /// 把快照发布给岛。主控每刻在固定的几处发布（开头、边界推进后、天气和时间推进后）；
    /// 只有一个岛、直接改 `Global` 的时候，每次改完也当场重发，所以岛读到的永远是最新的，
    /// 行为和直接读 `Global` 逐位相同。
    ///
    /// Publish the snapshot to the island. The master publishes at fixed points
    /// each tick (start, after the border step, after weather and time); while
    /// there is one island writing `Global` directly, every write republishes at
    /// once, so the island always reads the latest state, bit for bit like
    /// reading `Global` itself.
    /// 只把写时复制的两份（计分板、命令存储）换成最新的引用，不重建整份快照。函数链里
    /// 每条只动这两份的命令之后调用；没被写过时什么都不做，不分配。
    ///
    /// Swap in the latest references of the two copy-on-write parts (scoreboard and
    /// command storage) without rebuilding the snapshot. Called after each command of a
    /// function chain that only touches these; it does nothing and allocates nothing when
    /// they were not written.
    pub(crate) fn refresh_shared(&self, region: &mut Region) {
        let view = &mut region.global;
        if !Arc::ptr_eq(&view.scoreboard, &self.scoreboard) {
            region
                .entities
                .track_score_removals(self.scoreboard.tracks_removals());
            view.scoreboard = Arc::clone(&self.scoreboard);
        }
        if !view.command_storage.shares(&self.command_storage) {
            view.command_storage = self.command_storage.clone();
        }
    }

    pub(crate) fn is_shadow(&self) -> bool {
        self.shadow
    }

    pub(crate) fn refresh_settings(&self, region: &mut Region) {
        use mc_bamboo_data::gamerules;
        let view = &mut region.global;
        view.difficulty = self.state.difficulty;
        if view.clock != self.clock || view.end_clock != self.end_clock {
            view.clock = self.clock;
            view.end_clock = self.end_clock;
            view.villager_activity = self.villager_activity();
            view.baby_villager_activity = self.baby_villager_activity();
            view.sky_darken = self.sky_darken_of(region.dim);
        }
        if !Arc::ptr_eq(&view.rules, &self.rules) {
            view.rules = Arc::clone(&self.rules);
            view.block_rules = self.rules.block_snapshot();
            view.send_command_feedback = self.rules.bool(gamerules::SEND_COMMAND_FEEDBACK);
            view.log_admin_commands = self.rules.bool(gamerules::LOG_ADMIN_COMMANDS);
            view.command_blocks_work = self.rules.bool(gamerules::COMMAND_BLOCKS_WORK);
        }
    }

    pub(crate) fn publish(&self, region: &mut Region) {
        if self.shadow {
            self.refresh_shared(region);
            return;
        }
        #[cfg(test)]
        FULL_PUBLISHES.with(|count| count.set(count.get() + 1));
        // 发布时上一份快照即将销毁。配置相同时把它的两个缓冲移入新快照，
        // 避免每批函数都复制层和结构名称。
        // Publishing replaces the old snapshot. Move its buffers when the
        // configuration still matches, avoiding copies on each function batch.
        let previous = &mut region.global.world_gen;
        let same_dimension = previous.dimension == region.dim;
        previous.dimension = self.world_gen.dimension;
        let changed = !same_dimension || *previous != self.world_gen;
        let view = if changed {
            self.view_for(region.dim)
        } else {
            let flat = &mut previous.flat;
            let config = crate::world_options::WorldGenConfig {
                dimension: region.dim,
                flat: crate::world_options::FlatSettings {
                    layers: std::mem::take(&mut flat.layers),
                    structure_overrides: flat.structure_overrides.take(),
                    ..*flat
                },
                generation: previous.generation.take(),
                ..self.world_gen
            };
            self.view_with_config(region.dim, config)
        };
        // 结构刷怪索引是按世界生成配置（种子 / 预设 / 超平坦设置）算的纯函数结果；
        // 配置换掉时整张清空，下一次查询按新配置重算。
        //
        // The structure spawn index is a pure function of the world-generation
        // config; clear it when the config changes so the next query rebuilds it.
        if changed {
            *region.structure_spawn_index.borrow_mut() =
                crate::structure_spawn::StructureSpawnIndex::default();
        }
        region
            .entities
            .track_score_removals(view.scoreboard.tracks_removals());
        region.global = view;
    }

    /// 主控自己的插件上下文读的那一份。 / What the master's own plugin context reads.
    pub(crate) fn plugin_facts(&self) -> crate::plugin::regions::Facts {
        crate::plugin::regions::Facts {
            rules: Arc::clone(&self.rules),
            spawn: self.state.spawn,
            deadline: self.tick_deadline,
        }
    }

    pub(crate) fn clock(&self) -> Clock {
        self.clock
    }

    /// 权威的世界设置。
    ///
    /// The authoritative world settings.
    pub(crate) fn state(&self) -> &WorldState {
        &self.state
    }

    /// 存档用的 `WanderingTraderData` 权威副本。
    ///
    /// The authoritative saved copy of `WanderingTraderData`.
    pub(crate) fn wandering_trader_data(
        &self,
    ) -> mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData {
        self.wandering_trader_data
    }

    /// 岛上刷新器改完存档计时后同步回全服。
    ///
    /// Sync the saved timer back after an island spawner changed it.
    pub(crate) fn set_wandering_trader_data(
        &mut self,
        data: mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
    ) {
        self.wandering_trader_data = data;
    }

    /// `WanderingTraderSpawner.tick`：刷出来以后概率回到 25。
    ///
    /// `WanderingTraderSpawner.tick`: the chance goes back to 25 after a spawn.
    pub(crate) fn wandering_trader_spawned(&mut self) {
        self.wandering_trader_data.spawn_chance =
            mc_bamboo_blocks::entity::mob::wandering_trader_spawner::MIN_SPAWN_CHANCE;
    }

    /// 权威的世界设置，可写。
    ///
    /// The authoritative world settings, writable.
    pub(crate) fn state_mut(&mut self) -> &mut WorldState {
        &mut self.state
    }

    /// 官方 `MinecraftServer.sendDifficultyUpdate`：给所有人发当前难度和锁定标志。
    ///
    /// Official `MinecraftServer.sendDifficultyUpdate`: broadcast the current difficulty
    /// and lock flag to everyone.
    pub(crate) fn difficulty_frames(&self) -> Vec<u8> {
        difficulty_frames(self.state.difficulty, self.state.difficulty_locked)
    }

    /// 当前难度的显示名，官方 `Difficulty.getDisplayName()` 的翻译键。
    pub(crate) fn difficulty_name(&self) -> String {
        self.state.difficulty.display_name()
    }

    /// 官方 `MinecraftServer.setDifficulty`：极限模式下一律是 HARD。
    ///
    /// Official `MinecraftServer.setDifficulty`: hardcore always stores HARD.
    pub(crate) fn set_difficulty(&mut self, difficulty: Difficulty) {
        self.state.difficulty = if self.state.hardcore {
            Difficulty::Hard
        } else {
            difficulty
        };
    }

    /// 官方 `MinecraftServer.setRespawnData`：只在真的变化时广播出生点包。
    pub(crate) fn set_spawn(&mut self, spawn: RespawnData) -> Vec<u8> {
        if self.state.spawn == spawn {
            return Vec::new();
        }
        self.state.spawn = spawn;
        encode_frames(&SetDefaultSpawnPosition {
            dimension: spawn.dim.key(),
            pos: spawn.pos,
            yaw: spawn.yaw,
            pitch: spawn.pitch,
        })
    }

    /// 官方 `MinecraftServer.tickChildren` 的 "clocks" 阶段：所有世界时钟在
    /// `ServerLevel.tick` 之前推进，只在 `advance_time` 为真时走。
    ///
    /// Official `MinecraftServer.tickChildren`'s "clocks" phase: all world
    /// clocks tick before `ServerLevel.tick`, gated by `advance_time`.
    pub(crate) fn tick_clocks(&mut self) {
        if !self.rules.bool(mc_bamboo_data::gamerules::ADVANCE_TIME) {
            return;
        }
        self.clock.tick();
        self.end_clock.tick();
        if let Some(pool) = &mut self.pack_clocks {
            for clock in pool.writable() {
                clock.tick();
            }
        }
        self.publish_clock_ticks();
    }

    /// 官方 `ServerLevel.tickTime`：游戏时间每刻照常加一。
    ///
    /// Official `ServerLevel.tickTime`: the game time always advances.
    pub(crate) fn increment_game_time(&mut self) {
        self.time.0 += 1;
    }

    /// 时钟和游戏时间同一步推进；对拍重放和单元测试用。
    /// Advance clocks and game time together; used by replay and unit tests.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn advance_time(&mut self) {
        self.tick_clocks();
        self.increment_game_time();
    }

    /// 官方 `MinecraftServer.tickServer` 开头的 `++tickCount`：每刻加一，
    /// 开服从 0 起、不存档。`World::tick` 开头调用。
    ///
    /// Official `MinecraftServer.tickServer`'s `++tickCount` at the start of
    /// each tick: from 0 on every launch, never saved. Called from `World::tick`.
    pub(crate) fn increment_server_ticks(&mut self) {
        self.server_ticks = self.server_ticks.wrapping_add(1);
    }

    /// 开服以来的刻数。
    pub(crate) fn server_ticks(&self) -> i32 {
        self.server_ticks
    }

    pub(crate) fn waypoint_board(&self) -> Arc<crate::waypoints::WaypointBoard> {
        Arc::clone(&self.waypoints)
    }

    /// 命令内立即修改已有的路标板。 / Mutate the existing board during a command.
    pub(crate) fn waypoint_board_mut(&mut self) -> &mut crate::waypoints::WaypointBoard {
        Arc::make_mut(&mut self.waypoints)
    }

    /// 并进一个岛交回的定位栏报告。
    ///
    /// Fold in the locator bar report an island handed back.
    pub(crate) fn apply_waypoints(&mut self, reports: Vec<crate::waypoints::Report>) {
        let now = u64::try_from(self.server_ticks).unwrap_or(0);
        Arc::make_mut(&mut self.waypoints).apply(reports, now);
    }

    /// 玩家离开了定位栏（下线、去看片尾）：别的玩家下一刻断开和他的连接。
    ///
    /// A player left the locator bar (disconnected, went to the credits): other
    /// players drop their connection to him next tick.
    pub(crate) fn remove_waypoint(&mut self, player: PlayerId) {
        let now = u64::try_from(self.server_ticks).unwrap_or(0);
        Arc::make_mut(&mut self.waypoints).remove(player.0, now);
    }

    /// 官方 `MinecraftServer.tickChildren`：`tickCount % 20 == 0` 时给所有人发一次
    /// 只带 `gameTime`、时钟列表为空的 `set_time`。发包在 `ServerLevel.tick` 之前，
    /// 包里是这一刻 `tickTime` 加一之前的 `gameTime`（读档时它未必和 `tickCount`
    /// 有固定相位，所以要分开记）。
    ///
    /// Official `MinecraftServer.tickChildren`: when `tickCount % 20 == 0`,
    /// broadcast a `set_time` carrying only `gameTime` with an empty clock map.
    /// It goes out before `ServerLevel.tick`, so the packet carries this
    /// tick's not-yet-incremented `gameTime` (which has no fixed phase
    /// relation to `tickCount` when a save was loaded).
    pub(crate) fn time_sync_packet_time(&self) -> Option<GameTime> {
        // 改坏确认：回到按 `gameTime` 判断的旧实现。
        #[cfg(test)]
        let due = if self.time_sync_break_by_game_time {
            (self.time.0 + 1) % 20 == 0
        } else {
            self.server_ticks % 20 == 0
        };
        #[cfg(not(test))]
        let due = self.server_ticks % 20 == 0;
        due.then_some(self.time)
    }

    /// 名单上一名玩家的那一行。 / One player's row in the list.
    fn list_entry(&self, id: PlayerId) -> Option<PlayerInfoEntry<'_>> {
        let entry = self.roster.get(&id)?;
        let orders = self.tab_orders.get(&id);
        Some(PlayerInfoEntry {
            display_name: self.tab_names.as_ref().and_then(|names| names.get(&id)),
            list_order: orders
                .and_then(|layers| layers.last_key_value())
                .map_or(0, |(_, &order)| order),
            ..entry.tab_entry()
        })
    }

    /// 名单更新：这几个人的这几项。有人从名单里隐掉时，给看不见他们的人另编一份。
    /// A list update with these actions for these players. When some are hidden from lists, those
    /// who do not see them get a copy of their own.
    fn list_frames(&self, actions: u8, ids: &[PlayerId]) -> Option<ListFrames> {
        use crate::plugin::hiding::{Listing, Veil};
        let rows: Vec<_> = ids
            .iter()
            .filter_map(|&id| Some((id, self.list_entry(id)?)))
            .collect();
        let entries: Vec<_> = rows.iter().map(|(_, row)| *row).collect();
        let all = update_frames(actions, &entries)?;
        let hiding = self.hiding.as_ref().filter(|hiding| {
            let mut rows = rows.iter();
            rows.any(|(_, row)| hiding.public_listing(&row.uuid) != Listing::Shown)
        });
        let Some(hiding) = hiding else {
            return Some(ListFrames { all, veil: None });
        };
        let (mut public, mut own) = (Vec::new(), Vec::new());
        for (id, row) in &rows {
            match hiding.public_listing(&row.uuid) {
                Listing::Shown => public.push(*row),
                Listing::Unlisted => {
                    public.push(PlayerInfoEntry {
                        listed: false,
                        ..*row
                    });
                    own.push((*id, *row));
                }
                Listing::Unknown => own.push((*id, *row)),
            }
        }
        // 隐身的人收到大家那一份，加上完整的自己。 / A hidden player gets the public copy with himself in full.
        let own = own.into_iter().map(|(id, row)| {
            let others = public.iter().filter(|other| other.uuid != row.uuid);
            let rows: Vec<_> = others.copied().chain([row]).collect();
            (id, update_frames(actions, &rows).unwrap_or_default())
        });
        let own = own.collect();
        Some(ListFrames {
            all,
            veil: Some(Arc::new(Veil {
                hiding: hiding.clone(),
                public: update_frames(actions, &public).unwrap_or_default(),
                own,
            })),
        })
    }

    /// 改隐身：换上新的一份，编好要给各个岛的名单包。没有变化时是 `None`。
    /// Change who is hidden: install the new copy and encode the list packets every island needs.
    /// `None` when nothing changed.
    pub(crate) fn change_hiding(
        &mut self,
        edit: impl FnOnce(&mut crate::plugin::hiding::Hiding) -> bool,
    ) -> Option<crate::plugin::hiding::HidingChange> {
        use crate::plugin::hiding::{Entry, HidingChange};
        let old = self.hiding.clone();
        let mut new = old.as_deref().cloned().unwrap_or_default();
        if !edit(&mut new) {
            return None;
        }
        let new = Arc::new(new);
        self.hiding = Some(new.clone());
        let touched: std::collections::BTreeSet<Uuid> = old
            .iter()
            .chain([&new])
            .flat_map(|hiding| hiding.unlisted().copied())
            .collect();
        let entries = touched
            .into_iter()
            .filter_map(|who| {
                let row = self.list_entry(self.player_with_uuid(who)?)?;
                let hidden = PlayerInfoEntry {
                    listed: false,
                    ..row
                };
                let update = |actions, row| {
                    encode_frames(&PlayerInfoUpdate {
                        actions,
                        entries: &[row],
                    })
                };
                Some(Entry {
                    who,
                    show: update(PlayerInfoUpdate::ALL_ACTIONS, row),
                    introduce: update(PlayerInfoUpdate::ALL_ACTIONS, hidden),
                    list: update(PlayerInfoUpdate::UPDATE_LISTED, row),
                    unlist: update(PlayerInfoUpdate::UPDATE_LISTED, hidden),
                    forget: encode_frames(&PlayerInfoRemove {
                        profile_ids: &[who],
                    }),
                })
            })
            .collect();
        Some(HidingChange { old, new, entries })
    }

    /// 名单上的所有人，发给刚进入的玩家。名单是空的时候返回 `None`。
    pub(crate) fn tab_list(&self, viewer: Uuid) -> Option<Vec<u8>> {
        use crate::plugin::hiding::Listing;
        let rows = self.roster.keys().filter_map(|&id| self.list_entry(id));
        let entries: Vec<PlayerInfoEntry<'_>> = match &self.hiding {
            None => rows.collect(),
            Some(hiding) => rows
                .filter_map(|row| match hiding.listing(&row.uuid, &viewer) {
                    Listing::Shown => Some(row),
                    Listing::Unlisted => Some(PlayerInfoEntry {
                        listed: false,
                        ..row
                    }),
                    Listing::Unknown => None,
                })
                .collect(),
        };
        update_frames(PlayerInfoUpdate::ALL_ACTIONS, &entries)
    }

    /// 改一个插件排的列表次序，`None` 撤掉。 / Change a plugin's list order, `None` to withdraw it.
    pub(crate) fn set_tab_order(
        &mut self,
        plugin: usize,
        id: PlayerId,
        order: Option<i32>,
    ) -> Option<ListFrames> {
        let before = self.list_entry(id)?.list_order;
        if let Some(order) = order {
            let layers = self.tab_orders.entry(id).or_default();
            layers.insert(plugin, order);
        } else if let Some(layers) = self.tab_orders.get_mut(&id) {
            layers.remove(&plugin);
            if layers.is_empty() {
                self.tab_orders.remove(&id);
            }
        }
        (self.list_entry(id)?.list_order != before)
            .then(|| self.list_frames(PlayerInfoUpdate::UPDATE_LIST_ORDER, &[id]))
            .flatten()
    }

    pub(crate) fn has_tab_orders(&self) -> bool {
        !self.tab_orders.is_empty()
    }

    pub(crate) fn release_tab_orders(&mut self, gone: impl Fn(usize) -> bool) -> Vec<ListFrames> {
        let orders = self.tab_orders.iter();
        let old: Vec<_> = orders
            .flat_map(|(&id, layers)| layers.keys().map(move |&plugin| (plugin, id)))
            .filter(|&(plugin, _)| gone(plugin))
            .collect();
        old.into_iter()
            .filter_map(|(plugin, id)| self.set_tab_order(plugin, id, None))
            .collect()
    }

    /// 修改在线玩家列表显示名。 / Change an online player's tab display name.
    pub(crate) fn set_tab_name(
        &mut self,
        id: PlayerId,
        name: Option<mc_bamboo_protocol::text::Component>,
    ) -> Option<ListFrames> {
        self.roster.get(&id)?;
        if self.tab_names.as_ref().and_then(|names| names.get(&id)) == name.as_ref() {
            return None;
        }
        if let Some(name) = name {
            self.tab_names
                .get_or_insert_with(BTreeMap::new)
                .insert(id, name);
        } else if let Some(names) = &mut self.tab_names {
            names.remove(&id);
            if names.is_empty() {
                self.tab_names = None;
            }
        }
        self.list_frames(PlayerInfoUpdate::UPDATE_DISPLAY_NAME, &[id])
    }

    /// 全服在线名单是否为空。
    /// Whether the server-wide player list is empty.
    pub(crate) fn empty(&self) -> bool {
        self.roster.is_empty()
    }

    /// 把玩家加入名单，返回发给所有人的 Tab 列表更新。
    pub(crate) fn add_player(&mut self, id: PlayerId, entry: RosterEntry) -> ListFrames {
        if let Some(players) = &mut self.permission_players {
            Arc::make_mut(players).insert(id, crate::plugin::permissions::Profile::from(&entry));
        }
        if let Some(service) = &self.management {
            service.notify(
                "players/joined",
                Some(crate::management::player(entry.uuid, &entry.name)),
            );
        }
        self.scoreboard_mut()
            .player_joined(id, entry.uuid, &entry.name);
        self.roster.insert(id, entry);
        self.roster_version += 1;
        self.list_frames(PlayerInfoUpdate::ALL_ACTIONS, &[id])
            .expect("刚加进去")
    }

    /// 只带 `INITIALIZE_CHAT` 的名单更新。官方 `resetPlayerChatState` 广播的就是这一个动作。
    ///
    /// A tab update that only carries `INITIALIZE_CHAT`. That is what official `resetPlayerChatState` broadcasts.
    pub(crate) fn initialize_chat(
        &mut self,
        id: PlayerId,
        session: &crate::secure_chat::SessionUpdate,
    ) -> Option<ListFrames> {
        let entry = self.roster.get_mut(&id)?;
        entry.chat_session = Some(session.clone());
        self.list_frames(PlayerInfoUpdate::INITIALIZE_CHAT, &[id])
    }

    /// 把玩家从名单上删掉，返回发给所有人的 Tab 列表更新。不在名单上时返回 `None`。
    pub(crate) fn remove_player(&mut self, id: PlayerId) -> Option<ListFrames> {
        self.tick_requests.remove(&id);
        self.farewells.remove(&id);
        let entry = self.roster.remove(&id)?;
        self.roster_version += 1;
        self.scoreboard_mut().player_left(id);
        if let Some(service) = &self.management {
            service.notify(
                "players/left",
                Some(crate::management::player(entry.uuid, &entry.name)),
            );
        }
        if let Some(players) = &mut self.permission_players {
            Arc::make_mut(players).remove(&id);
        }
        if let Some(names) = &mut self.tab_names {
            names.remove(&id);
            if names.is_empty() {
                self.tab_names = None;
            }
        }
        if let Some(session) = &self.plugin_session {
            session.roster.leave(id);
        }
        self.tab_orders.remove(&id);
        if self.scoreboard.has_name_tags() {
            self.scoreboard_mut()
                .drop_name_tags(|who, _| who == entry.name);
        }
        let all = encode_frames(&PlayerInfoRemove {
            profile_ids: &[entry.uuid],
        });
        // 不认得他的客户端不提他。 / Clients that do not know him are not told.
        let unknown = |hiding: &&Arc<crate::plugin::hiding::Hiding>| {
            hiding.public_listing(&entry.uuid) == crate::plugin::hiding::Listing::Unknown
        };
        let veil = self.hiding.as_ref().filter(unknown).map(|hiding| {
            Arc::new(crate::plugin::hiding::Veil {
                hiding: hiding.clone(),
                public: Vec::new(),
                own: Vec::new(),
            })
        });
        Some(ListFrames { all, veil })
    }

    /// 在线人数，看片尾和换维度途中的也算。 / Players online, including those between islands.
    pub(crate) fn online(&self) -> usize {
        self.roster.len()
    }

    /// 用实体引用中的 UUID 找在线玩家，供跨岛拾取使用。
    /// Resolve an entity reference's UUID against the online player roster.
    pub(crate) fn player_with_uuid(&self, uuid: uuid::Uuid) -> Option<PlayerId> {
        self.roster
            .iter()
            .find_map(|(&id, entry)| (entry.uuid == uuid).then_some(id))
    }

    pub(crate) fn install_permission_view(&mut self) {
        self.permission_players = Some(Arc::new(
            self.roster
                .iter()
                .map(|(&id, entry)| (id, crate::plugin::permissions::Profile::from(entry)))
                .collect(),
        ));
    }

    pub(crate) fn permission_view(&self) -> Option<crate::plugin::permissions::View> {
        Some(crate::plugin::permissions::View {
            session: self.plugin_session.as_ref()?.clone(),
            players: self.permission_players.as_ref()?.clone(),
        })
    }

    pub(crate) fn set_roster_permission(&mut self, uuid: Uuid, level: u8) {
        if let Some((&id, entry)) = self.roster.iter_mut().find(|(_, entry)| entry.uuid == uuid) {
            entry.permission_level = level;
            self.roster_version += 1;
            if let Some(players) = &mut self.permission_players
                && let Some(profile) = Arc::make_mut(players).get_mut(&id)
            {
                profile.set_level(level);
            }
        }
    }

    /// 根据连接句柄读取在线玩家 UUID。 / Resolve an online connection to its UUID.
    pub(crate) fn roster_uuid(&self, id: PlayerId) -> Option<Uuid> {
        self.roster.get(&id).map(|entry| entry.uuid)
    }

    /// 全服在线玩家：连接句柄、UUID 和名字，按句柄（进服先后）排。
    ///
    /// Every online player: handle, UUID and name, in handle (join) order.
    pub(crate) fn roster_players(&self) -> impl Iterator<Item = (PlayerId, Uuid, &str)> {
        self.roster
            .iter()
            .map(|(id, entry)| (*id, entry.uuid, entry.name.as_str()))
    }

    /// 全服在线玩家的档案：UUID、名字和皮肤等属性，按进服先后。
    ///
    /// Every online player's profile: UUID, name and properties such as the skin, in join
    /// order.
    pub(crate) fn roster_profiles(&self) -> impl Iterator<Item = (Uuid, &str, &[ProfileProperty])> {
        self.roster
            .values()
            .map(|entry| (entry.uuid, entry.name.as_str(), entry.properties.as_slice()))
    }

    /// 名单里这名玩家的档案。 / This player's profile in the roster.
    pub(crate) fn roster_profile(&self, id: PlayerId) -> Option<(Uuid, &str, &[ProfileProperty])> {
        self.roster
            .get(&id)
            .map(|entry| (entry.uuid, entry.name.as_str(), entry.properties.as_slice()))
    }

    /// 名单里这名玩家的名字。
    ///
    /// This player's name in the roster.
    pub(crate) fn roster_name(&self, id: PlayerId) -> Option<&str> {
        self.roster.get(&id).map(|entry| entry.name.as_str())
    }

    /// 这名玩家的加入消息。
    pub(crate) fn joined_message(&self, id: PlayerId) -> Option<Component> {
        self.player_message(id, "multiplayer.player.joined")
    }

    /// 这名玩家的离开消息。
    pub(crate) fn left_message(&self, id: PlayerId) -> Option<Component> {
        self.player_message(id, "multiplayer.player.left")
    }

    fn player_message(&self, id: PlayerId, key: &str) -> Option<Component> {
        let entry = self.roster.get(&id)?;
        Some(self.player_text(entry, key))
    }

    fn player_text(&self, entry: &RosterEntry, key: &str) -> Component {
        let name = crate::player_death::player_display_name(
            self.scoreboard(),
            &entry.name,
            *entry.uuid.as_bytes(),
        );
        Component::translate(key, [name.into()]).color(Color::Yellow)
    }

    /// 有插件要看这条进出消息，或者他不想让人知道时，交给主控先问过再发，返回真。
    /// Whether this join or quit message was handed on to ask plugins and pick who hears it,
    /// because a plugin listens or the player is not to be announced.
    pub(crate) fn screen_notice(&mut self, id: PlayerId, kind: u32) -> bool {
        let Some(notice) = self.screened_notice(id, kind) else {
            return false;
        };
        self.plugin_world_effects.push(notice.into_effect());
        true
    }

    /// 要先问插件、挑人的那条进出消息。 / The join or quit message that must be screened first.
    pub(crate) fn screened_notice(&self, id: PlayerId, kind: u32) -> Option<crate::plugin::Notice> {
        use mc_bamboo_plugin::abi;
        let session = self.plugin_session.as_ref()?;
        let entry = self.roster.get(&id)?;
        let hiding = self.hiding.as_ref();
        if !session.hooks.listens(abi::ANNOUNCEMENT)
            && hiding.is_none_or(|hiding| hiding.what(&entry.uuid) & abi::HIDE_ANNOUNCED == 0)
        {
            return None;
        }
        let key = if kind == abi::ANNOUNCE_JOIN {
            "multiplayer.player.joined"
        } else {
            "multiplayer.player.left"
        };
        Some(crate::plugin::Notice {
            kind,
            player: id,
            uuid: entry.uuid,
            name: entry.name.clone(),
            killer: 0,
            text: self.player_text(entry, key),
        })
    }

    /// 记下心跳算出的新延迟。下一次周期广播时才发出去。
    pub(crate) fn set_latency(&mut self, id: PlayerId, millis: i32) {
        if let Some(entry) = self.roster.get_mut(&id) {
            entry.latency = millis;
        }
        if let Some(session) = &self.plugin_session {
            session.roster.set_latency(id, millis);
        }
    }

    /// 更新帽子的显示。真的变了时返回发给所有人的 Tab 列表更新。
    pub(crate) fn set_hat(&mut self, id: PlayerId, show_hat: bool) -> Option<ListFrames> {
        let entry = self.roster.get_mut(&id)?;
        if entry.show_hat == show_hat {
            return None;
        }
        entry.show_hat = show_hat;
        self.list_frames(PlayerInfoUpdate::UPDATE_HAT, &[id])
    }

    /// 更新名单上的游戏模式，返回发给所有人的 Tab 列表更新。`/gamemode` 靠它让别的玩家看到新模式。
    ///
    /// Updates the roster game mode and returns the tab-list update for everyone.
    /// `/gamemode` uses this so other players see the new mode.
    pub(crate) fn set_game_mode(
        &mut self,
        id: PlayerId,
        game_mode: GameMode,
    ) -> Option<ListFrames> {
        let entry = self.roster.get_mut(&id)?;
        if entry.game_mode == game_mode {
            return None;
        }
        entry.game_mode = game_mode;
        self.roster_version += 1;
        self.list_frames(PlayerInfoUpdate::UPDATE_GAME_MODE, &[id])
    }

    /// 每 tick 调用一次，到周期时返回所有人的延迟。
    pub(crate) fn tick_latency_broadcast(&mut self) -> Option<ListFrames> {
        self.ticks_since_latency_broadcast += 1;
        if self.ticks_since_latency_broadcast <= LATENCY_BROADCAST_THRESHOLD {
            return None;
        }
        self.ticks_since_latency_broadcast = 0;
        let everyone: Vec<PlayerId> = self.roster.keys().copied().collect();
        self.list_frames(PlayerInfoUpdate::UPDATE_LATENCY, &everyone)
    }
}

/// 主控发布给岛的全局状态只读快照（岛的实施计划第 2 节、第 6 节第 5a 步）。
/// 岛里读规则、天气、时间和时钟、边界、难度、出生点、默认模式、种子哈希、闲置时限和
/// 计分板的地方都读这一份，不碰 `Global`。规则和计分板是共享的，发布只是加引用计数。
/// 方块逻辑读的几项（`block_rules`、`block_weather`、`world_border` 和三个命令布尔）
/// 是热路径上的现成副本，和权威副本同时发布。
///
/// The read-only snapshot of global state the master publishes to the island
/// (island plan, sections 2 and 6, step 5a). Island code reading rules, weather,
/// time and clock, the border, difficulty, spawn, default mode, seed hash, idle
/// timeout and the scoreboard reads this, never `Global`. Rules and the
/// scoreboard are shared, so publishing only bumps reference counts. The few
/// items block logic reads (`block_rules`, `block_weather`, `world_border` and
/// the three command booleans) are ready-made hot-path copies published along.
#[derive(Clone)]
pub(crate) struct GlobalView {
    pub(crate) tick_sample: crate::debug_subscriptions::TickTimes,
    pub(crate) spawn_plan: Option<crate::village_spawn::Plan>,
    pub(crate) ticking: crate::tick_rate::TickSnapshot,
    pub(crate) time: GameTime,
    /// 主世界时钟。
    pub(crate) clock: Clock,
    /// 末地时钟，整表同步时和主世界一起发。
    pub(crate) end_clock: Clock,
    pack_clocks: Option<Arc<[Clock]>>,
    pub(crate) rules: Arc<GameRuleSet>,
    /// 方块逻辑读的那几条规则（挤压上限恒为 0，实体逻辑另取一份带配置的快照）。
    pub(crate) block_rules: BlockGameRules,
    /// `GameRules.SEND_COMMAND_FEEDBACK`。
    pub(crate) send_command_feedback: bool,
    /// `GameRules.LOG_ADMIN_COMMANDS`。
    pub(crate) log_admin_commands: bool,
    /// `GameRules.COMMAND_BLOCKS_WORK`。
    pub(crate) command_blocks_work: bool,
    pub(crate) weather: Weather,
    /// 方块逻辑读的天气。
    pub(crate) block_weather: BlockWeather,
    /// 该维度的时间线，包含测试环境追加的层。 / Dimension timelines including test layers.
    pub(crate) timelines: mc_bamboo_blocks::sky::Timelines,
    /// `Level.getSkyDarken()`：按官方 `updateSkyBrightness` 从主世界时钟和天气算出，
    /// 每刻随全局快照一起发布。精确模式的 `World`、并行的实体视图和两种驱动读同一份。
    ///
    /// `Level.getSkyDarken()`: computed from the overworld clock and weather as
    /// vanilla's `updateSkyBrightness` does, published with the global snapshot
    /// every tick. The exact-mode `World`, the parallel entity view and both
    /// drives read this one value.
    pub(crate) sky_darken: i32,
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY` / `BABY_VILLAGER_ACTIVITY`：
    /// 由主控按主世界时钟和 `villager_schedule.json` 关键帧算出，最多旧一刻，与 `sky_darken` 同路径。
    ///
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY` / `BABY_VILLAGER_ACTIVITY`: computed by
    /// the master from the overworld clock and `villager_schedule.json`, at most one tick
    /// stale, on the same path as `sky_darken`.
    pub(crate) villager_activity: mc_bamboo_blocks::entity::mob::brain::Activity,
    pub(crate) baby_villager_activity: mc_bamboo_blocks::entity::mob::brain::Activity,
    /// 主控这一刻决定跳过夜晚；岛在自己一刻开头据此叫醒玩家。
    ///
    /// The master decided to skip the night this tick; islands wake their
    /// players at the start of their tick when this is set.
    pub(crate) sleep_skip: bool,
    /// 这个维度的 `ServerLevel.emptyTime`；到 `EMPTY_TIME_LIMIT` 以后岛不跑实体和方块实体。
    ///
    /// This dimension's `ServerLevel.emptyTime`; from `EMPTY_TIME_LIMIT` on the
    /// island skips entities and block entities.
    pub(crate) empty_time: u32,
    /// 这一维度的世界边界。方块逻辑、移动校验和实体碰撞都读这一份。
    pub(crate) world_border: WorldBorder,
    pub(crate) difficulty: Difficulty,
    pub(crate) difficulty_locked: bool,
    pub(crate) spawn: RespawnData,
    /// 官方 `CommandStorage` 的只读快照；权威副本在 `Global`。
    pub(crate) command_storage: crate::command::data_source::CommandStorage,
    /// 秒表表的只读快照（`execute if stopwatch` 在岛上读）；权威副本在 `Global`。
    ///
    /// A read-only copy of the stopwatches (`execute if stopwatch` reads it on the
    /// island); the authoritative copy lives in `Global`.
    pub(crate) stopwatches: crate::command::stopwatch::Stopwatches,
    pub(crate) default_game_mode: GameMode,
    /// 世界种子。哈希要算 SHA-256，只在进服时用到，所以发布时不算。
    pub(crate) seed: i64,
    /// 一局的世界生成参数。`ServerLevel.isFlat()` / `ChunkGenerator.getSeaLevel()`
    /// 和落脚点搜索都读它；存档里的 `world_gen_settings.dat` 比配置文件优先。
    ///
    /// This session's world generation parameters. `ServerLevel.isFlat()`,
    /// `ChunkGenerator.getSeaLevel()` and the spawn landing search all read it;
    /// a saved `world_gen_settings.dat` wins over the config file.
    pub(crate) world_gen: crate::world_options::WorldGenConfig,
    /// `/setidletimeout` 的分钟数，0 表示不踢。
    pub(crate) idle_timeout_minutes: i32,
    /// 官方 `server.properties` 里归世界线程管的项（`allow-flight`、`spawn-protection` 等）。
    ///
    /// The `server.properties` entries the world thread owns (`allow-flight`,
    /// `spawn-protection` and so on).
    pub(crate) properties: crate::server_properties::ServerProperties,
    /// 官方 `MinecraftServer.isHardcore()`。
    ///
    /// Official `MinecraftServer.isHardcore()`.
    pub(crate) hardcore: bool,
    /// 官方 `getPlayerList().getOps().isEmpty()` 的反面，出生点保护要看它。
    ///
    /// The negation of official `getPlayerList().getOps().isEmpty()`; spawn
    /// protection reads it.
    pub(crate) has_ops: bool,
    pub(crate) scoreboard: Arc<Scoreboard>,
    pub(crate) plugin_boss_bars: Option<Arc<crate::scoreboard::boss::PluginBars>>,
    pub(crate) plugin_permissions: Option<crate::plugin::permissions::View>,
    pub(crate) hiding: Option<Arc<crate::plugin::hiding::Hiding>>,
    pub(crate) plugin_regions: Option<Arc<crate::plugin::regions::Index>>,
    pub(crate) tick_deadline: Option<std::time::Instant>,
    /// 全服地图索引与数据的只读快照；权威副本在 `Global`。
    pub(crate) maps: Arc<crate::map::MapStore>,
    pub(crate) lodestones: Arc<crate::lodestone::Facts>,
    /// 定位栏的发射方表（别的岛上的玩家最多旧一刻）；权威副本在 `Global`。
    ///
    /// The locator bar's transmitter table (players on other islands at most one
    /// tick old); the authoritative copy lives in `Global`.
    pub(crate) waypoints: Arc<crate::waypoints::WaypointBoard>,
    /// 全服的 `WanderingTraderData`，写盘时用。
    pub(crate) wandering_trader_data:
        mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData,
    /// 这一代数据包数据（函数库）。岛上跑函数、解析函数名都读它；换代只在刻边界，由主控
    /// 换权威的那一份再发布，所以岛在一刻里看到的不会变。发布只加引用计数。
    ///
    /// This generation of data pack data (the function library). Islands running
    /// functions and resolving function names read it; generations swap only at a tick
    /// boundary, on the master, and are then published, so an island never sees it change
    /// within a tick. Publishing only bumps a reference count.
    pub(crate) data: Arc<crate::datapack::DataGeneration>,
    pub(crate) templates: Arc<crate::structure_template::Templates>,
    /// 见 [`Global::functions_on_islands`]。
    ///
    /// See [`Global::functions_on_islands`].
    pub(crate) functions_on_islands: bool,
}

impl Default for GlobalView {
    /// 新建的 `Global` 的快照，和发布第一份之前岛上原来的初值一致。
    fn default() -> Self {
        Global::default().view()
    }
}

impl GlobalView {
    /// 官方 `MinecraftServer.sendDifficultyUpdate` 的那一包。
    pub(crate) fn difficulty_frames(&self) -> Vec<u8> {
        difficulty_frames(self.difficulty, self.difficulty_locked)
    }

    /// `GameRules.ADVANCE_TIME`，发给客户端的时钟流速要跟着它归零。
    ///
    /// `GameRules.ADVANCE_TIME`: the network clock rate becomes zero when it is off.
    pub(crate) fn time_advances(&self) -> bool {
        self.rules.bool(mc_bamboo_data::gamerules::ADVANCE_TIME)
    }

    /// 写进 `login` 包的种子哈希（官方 `BiomeManager.obfuscateSeed`）。
    pub(crate) fn hashed_seed(&self) -> i64 {
        crate::world_state::hashed_seed(self.seed)
    }
}

fn difficulty_frames(difficulty: Difficulty, locked: bool) -> Vec<u8> {
    encode_frames(&ChangeDifficulty {
        difficulty: difficulty as u8,
        locked,
    })
}

fn update_frames(actions: u8, entries: &[PlayerInfoEntry<'_>]) -> Option<Vec<u8>> {
    (!entries.is_empty()).then(|| encode_frames(&PlayerInfoUpdate { actions, entries }))
}

/// `clock-oracle` 的逐刻重放：用与 `Global::advance_time` / `Clock::tick` /
/// `Global::sky_darken` 完全相同的产品实现，把官方场景里的输入重放一遍。
/// 只在 `oracle-samples` feature 下编进库里。
///
/// The `clock-oracle` replay: run the official scene's inputs through the very
/// same production `Global::advance_time` / `Clock::tick` / `Global::sky_darken`
/// implementation. Gated behind the `oracle-samples` feature.
#[cfg(feature = "oracle-samples")]
pub(crate) fn replay_clock_scene(scene: &crate::ClockReplayScene) -> Vec<crate::ClockReplayStep> {
    let mut global = Global::default();
    global.rules_mut().assign(
        mc_bamboo_data::gamerules::ADVANCE_TIME,
        if scene.advance_time { "true" } else { "false" },
    );
    for clock in [&mut global.clock, &mut global.end_clock] {
        clock.total_ticks = scene.start_ticks;
        clock.partial_tick = 0.0;
        clock.rate = scene.rate;
        clock.paused = scene.paused;
    }
    {
        let weather = &mut global.state.weather;
        weather.o_rain_level = scene.o_rain;
        weather.rain_level = scene.rain;
        weather.o_thunder_level = scene.o_thunder;
        weather.thunder_level = scene.thunder;
    }
    let mut steps = Vec::with_capacity((scene.ticks + 1) as usize);
    for tick in 0..=scene.ticks {
        // 官方场景在某刻执行 `/time set`；和命令实现一样清掉不足一整刻的部分。
        if scene.jumps.iter().any(|jump| i64::from(*jump) == tick) {
            global.clock.set_total_ticks(tick);
        }
        if scene.rising_rain && tick > 0 {
            let weather = &mut global.state.weather;
            weather.o_rain_level = (scene.rain + 0.01 * (tick - 1) as f32).min(1.0);
            weather.rain_level = (scene.rain + 0.01 * tick as f32).min(1.0);
            weather.o_thunder_level = 0.0;
            weather.thunder_level = 0.0;
        }
        steps.push(crate::ClockReplayStep {
            tick,
            overworld_ticks: global.clock.total_ticks,
            overworld_partial: global.clock.partial_tick,
            overworld_rate: global.clock.rate,
            overworld_paused: global.clock.paused,
            end_ticks: global.end_clock.total_ticks,
            end_partial: global.end_clock.partial_tick,
            end_rate: global.end_clock.rate,
            end_paused: global.end_clock.paused,
            sky_darken: global.sky_darken(),
        });
        // 官方 `MinecraftServer.tickChildren` 的时钟阶段在这一刻末尾。
        global.advance_time();
    }
    steps
}

#[cfg(test)]
mod tests {
    use mc_bamboo_protocol::codec::Reader;

    use super::*;

    const STEVE: PlayerId = PlayerId(7);
    const STEVE_UUID: Uuid = Uuid::from_u128(0x069a79f4_44e9_4726_a5be_fca90e38aaf5);

    fn steve() -> RosterEntry {
        RosterEntry {
            uuid: STEVE_UUID,
            name: "Steve".to_owned(),
            properties: Vec::new(),
            game_mode: GameMode::Creative,
            latency: 42,
            show_hat: true,
            permission_level: 0,
            joined_ms: 0,
            chat_session: None,
        }
    }

    /// 帧头、包 ID 之后的内容。
    fn body(frames: &[u8]) -> Vec<u8> {
        let mut reader = Reader::new(frames);
        reader.varint().unwrap();
        reader.varint().unwrap();
        reader.rest().to_vec()
    }

    fn roster_with_steve() -> Global {
        let mut global = Global::default();
        global.add_player(STEVE, steve());
        global
    }

    #[test]
    fn new_player_goes_out_with_all_eight_actions() {
        let frames = Global::default().add_player(STEVE, steve());

        let mut expected = vec![0xff, 0x01];
        expected.extend_from_slice(STEVE_UUID.as_bytes());
        expected.extend_from_slice(&[5, b'S', b't', b'e', b'v', b'e']);
        // 没有属性、没有聊天会话、创造、显示、延迟 42、没有显示名、顺序 0、显示帽子。
        expected.extend_from_slice(&[0x00, 0x00, 0x01, 0x01, 0x2a, 0x00, 0x00, 0x01]);
        assert_eq!(body(&frames.all), expected);
    }

    /// 皮肤跟着新玩家的 Tab 列表条目一起广播出去，别人才看得到。
    #[test]
    fn a_new_player_brings_their_skin() {
        let mut entry = steve();
        entry.properties = vec![ProfileProperty {
            name: "textures".to_owned(),
            value: "ewo=".to_owned(),
            signature: None,
        }];
        let frames = Global::default().add_player(STEVE, entry);

        let mut expected = vec![0xff, 0x01];
        expected.extend_from_slice(STEVE_UUID.as_bytes());
        expected.extend_from_slice(&[5, b'S', b't', b'e', b'v', b'e']);
        // 一项属性：名字 textures，值 ewo=，没有签名。
        expected.push(0x01);
        expected.extend_from_slice(&[8, b't', b'e', b'x', b't', b'u', b'r', b'e', b's']);
        expected.extend_from_slice(&[4, b'e', b'w', b'o', b'=']);
        expected.push(0x00);
        expected.extend_from_slice(&[0x00, 0x01, 0x01, 0x2a, 0x00, 0x00, 0x01]);
        assert_eq!(body(&frames.all), expected);
    }

    #[test]
    fn empty_roster_has_no_tab_list() {
        assert_eq!(Global::default().tab_list(STEVE_UUID), None);
        assert!(roster_with_steve().tab_list(STEVE_UUID).is_some());
    }

    #[test]
    fn removing_a_player_twice_only_reports_it_once() {
        let mut global = roster_with_steve();

        let frames = global.remove_player(STEVE).expect("Steve 在名单上");
        let mut expected = vec![0x01];
        expected.extend_from_slice(STEVE_UUID.as_bytes());
        assert_eq!(body(&frames.all), expected);
        assert_eq!(global.remove_player(STEVE), None);
    }

    #[test]
    fn messages_are_yellow_translations() {
        let global = roster_with_steve();

        for (message, key) in [
            (global.joined_message(STEVE), "multiplayer.player.joined"),
            (global.left_message(STEVE), "multiplayer.player.left"),
        ] {
            let name = crate::player_death::victim_component("Steve", *STEVE_UUID.as_bytes());
            let content = Component::translate(key, [name.into()]).color(Color::Yellow);
            assert_eq!(message, Some(content));
        }
        assert_eq!(global.joined_message(PlayerId(8)), None);
    }

    #[test]
    fn hat_update_is_only_sent_when_the_hat_changes() {
        let mut global = roster_with_steve();

        assert_eq!(global.set_hat(STEVE, true), None);
        let frames = global.set_hat(STEVE, false).expect("帽子变了");
        let mut expected = vec![0x80, 0x01];
        expected.extend_from_slice(STEVE_UUID.as_bytes());
        expected.push(0x00);
        assert_eq!(body(&frames.all), expected);
        assert_eq!(global.set_hat(PlayerId(8), false), None);
    }

    #[test]
    fn latency_is_broadcast_every_601_ticks() {
        let mut global = roster_with_steve();
        global.set_latency(STEVE, 100);
        global.set_latency(PlayerId(8), 5);

        for period in 0..2 {
            for tick in 0..600 {
                assert_eq!(global.tick_latency_broadcast(), None, "{period}/{tick}");
            }
            let frames = global.tick_latency_broadcast().expect("到周期了");
            let mut expected = vec![0x10, 0x01];
            expected.extend_from_slice(STEVE_UUID.as_bytes());
            expected.extend_from_slice(&[0x64]);
            assert_eq!(body(&frames.all), expected);
        }
    }

    /// 官方 `ServerClockInstance` 的初值和 `packNetworkState` 的流速。
    #[test]
    fn fresh_clocks_follow_vanilla_and_freeze_with_the_game_rule() {
        let mut global = Global::default();
        let clock = global.clock();
        assert_eq!(clock.total_ticks, 0);
        assert_eq!(clock.partial_tick, 0.0);
        assert_eq!(clock.rate, 1.0);
        assert!(!clock.paused);
        assert_eq!(clock.network_rate(true), 1.0);
        assert_eq!(clock.network_rate(false), 0.0);
        assert_eq!(global.clocks()[1].1, clock, "末地时钟用同一个官方初值");

        // `advance_time` 为真时两份时钟都走，为假时都不走；游戏时间总在加。
        global.advance_time();
        assert_eq!(global.time().0, 1);
        assert_eq!(global.clock().total_ticks, 1);
        assert_eq!(global.clocks()[1].1.total_ticks, 1);
        global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::ADVANCE_TIME, "false");
        global.advance_time();
        assert_eq!(global.time().0, 2);
        assert_eq!(global.clock().total_ticks, 1);
        assert_eq!(global.clocks()[1].1.total_ticks, 1);
    }

    /// 天色从主世界时钟和天气算出；夜里、雨和雷暴都要变暗。
    #[test]
    fn sky_darken_follows_the_clock_and_weather() {
        let mut global = Global::default();
        assert_eq!(
            global.sky_darken(),
            mc_bamboo_blocks::sky::sky_darken(0, 0.0, 0.0)
        );
        global
            .clock_named_mut("minecraft:overworld")
            .unwrap()
            .total_ticks = 18_000;
        let night = global.sky_darken();
        assert!(night > 0, "夜里天色要变暗");
        let weather = &mut global.state.weather;
        weather.o_rain_level = 1.0;
        weather.rain_level = 1.0;
        weather.o_thunder_level = 1.0;
        weather.thunder_level = 1.0;
        let storm = global.sky_darken();
        assert!(storm > 0, "雷暴天色要变暗");
        // 快照给精确模式 / 并行视图的是同一份权威值。
        assert_eq!(global.view().sky_darken, storm);
    }

    #[test]
    fn latency_period_with_nobody_online_sends_nothing() {
        let mut global = Global::default();
        for _ in 0..1000 {
            assert_eq!(global.tick_latency_broadcast(), None);
        }
    }
}
