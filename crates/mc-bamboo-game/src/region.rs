//! 世界的一块区域：区块、里面的玩家，以及这些玩家的出站链路。
//!
//! 这里的方法拿不到 [`Global`](crate::global::Global)，全服的事情由
//! [`World`](crate::World) 串起来。现在只有一个 `Region`，将来有多个时，
//! 玩家和它的链路一起搬家。

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockTicks, LevelRandom, RedstoneMemory, entity::Entities,
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::dimension::DimensionFacts;
#[cfg(test)]
use mc_bamboo_data::registries::world_clock;
use mc_bamboo_protocol::components::ComponentPatch;
use mc_bamboo_protocol::packet::play::{
    EntityData, GameEvent, GameMode, InitializeBorder, Login, PlayerAbilities,
    SetDefaultSpawnPosition, SetEntityData, SetHeldSlot, SetTime,
};
use mc_bamboo_world::{flat, light::LightChanges, poi::PoiStore, store::ChunkStore};
use tracing::info;

use crate::{
    chunk_encoding::{ChunkCache, encode_template},
    chunk_tracking,
    entity_tracking::EntityTracking,
    experience::Experience,
    global::{Clock, GameTime},
    inbound::{JoinRequest, PlayerId},
    interaction::{BlockChanges, level::RegionLevel},
    links::Links,
    menu::Menu,
    movement,
    player::Player,
    player_grid::PlayerGrid,
    profiler::Profiler,
    secure_chat::ServiceProfileKeys,
    tick_levels::TickLevels,
    world_state::RespawnData,
};

/// 登录包里的维度表（官方 `MinecraftServer.levelKeys()`），主世界 → 下界 → 末地。
///
/// The dimension list of the login packet (vanilla
/// `MinecraftServer.levelKeys()`), overworld → nether → end.
const LEVEL_KEYS: [&str; DimId::COUNT] = [
    DimId::Overworld.key(),
    DimId::Nether.key(),
    DimId::End.key(),
];

pub mod chunk_content;
mod column;
pub(crate) use column::prepare_loaded_anger;
pub(crate) use column::take_pristine_cost;
pub(crate) mod block_entity_cell;
#[cfg(test)]
mod column_tests;
pub(crate) mod content_id;
pub(crate) mod content_snapshot;
pub(crate) mod dirty;
#[cfg(any(test, debug_assertions))]
pub(crate) mod disk_check;
mod island_hat;
pub(crate) mod island_split;
pub(crate) mod parking;
pub(crate) mod partition;
#[cfg(test)]
mod passenger_save_tests;
pub(crate) mod unit;

// 区块平面和多 region 是后面的步骤，现在还没有调用方。
pub use crate::command_block::{ArchiveCommandBlock, CommandBlockData};
pub use crate::container::ContainerEntry;
pub use crate::container::ContainerKind;
#[allow(unused_imports)]
pub use column::{NotReady, PackedContainer, RegionColumn, RegionColumnParts, RegionColumnView};
pub(crate) use island_split::IslandPart;
pub(crate) use island_split::{IslandIdentity, IslandRandom};

impl Region {
    /// `ServerLevel.getRespawnData()`：`MinecraftServer` 按世界边界调整过的世界出生点
    /// （[`crate::spawn_landing::border_adjusted_spawn`]）。出生点保护、自然刷怪离出生点的
    /// 距离、重生和发给客户端的出生点包都用它；进服找落点用存档里的原值。
    ///
    /// `ServerLevel.getRespawnData()`: the world spawn adjusted to the world border by
    /// `MinecraftServer` ([`crate::spawn_landing::border_adjusted_spawn`]). Spawn
    /// protection, the natural-spawn distance to spawn, respawning and the spawn packet
    /// use it; the join landing search uses the saved value.
    pub(crate) fn effective_spawn(&self) -> RespawnData {
        crate::spawn_landing::border_adjusted_spawn(
            &self.chunks,
            &self.global.world_border,
            self.global.spawn,
        )
    }
}

/// 区块还没就绪时的临时位置：`PlayerSpawnFinder.fixupSpawnHeight` 那一段的高度，
/// 只用于登记玩家和挂票，不发位置包、不是最终落点。进服 / 重生的最终位置
/// 统一由 [`crate::spawn_landing::start_world_spawn`] 算。
///
/// Temporary position while chunks are unready: the height from
/// `PlayerSpawnFinder.fixupSpawnHeight`. It only registers the player and its
/// tickets; no position packet is sent and it is never the final landing. The
/// final join / respawn position always comes from
/// [`crate::spawn_landing::start_world_spawn`].
pub(crate) fn temporary_position(region: &Region) -> Vec3 {
    let pos = region.global.spawn.pos;
    let y = if region.global.world_gen.level_type.is_flat() {
        flat::surface_y()
    } else {
        region.global.world_gen.sea_level() + 1
    };
    Vec3::new(f64::from(pos.x) + 0.5, f64::from(y), f64::from(pos.z) + 0.5)
}

/// 官方 `ServerPlayer.onUpdateAbilities` / `GameType.updatePlayerAbilities`：
/// 按游戏模式和飞行状态构造能力包。生存 / 冒险强制 `flying = false`，旁观强制 `flying = true`，
/// 创造保留传入的 `flying`。
///
/// Official `ServerPlayer.onUpdateAbilities` / `GameType.updatePlayerAbilities`:
/// build the abilities packet from the game mode and flying state. Survival and
/// adventure clear `flying`, spectator forces `flying = true`, creative keeps it.
pub(crate) fn abilities_for_player(game_mode: GameMode, flying: bool) -> PlayerAbilities {
    let can_fly = matches!(game_mode, GameMode::Creative | GameMode::Spectator);
    PlayerAbilities {
        invulnerable: can_fly,
        flying: match game_mode {
            GameMode::Spectator => true,
            GameMode::Creative => flying,
            GameMode::Survival | GameMode::Adventure => false,
        },
        can_fly,
        instant_build: game_mode == GameMode::Creative,
        flying_speed: ABILITIES.flying_speed,
        walking_speed: ABILITIES.walking_speed,
    }
}

/// 官方 `ServerPlayer.onUpdateAbilities`：能力按当前游戏模式推（非旁观不飞）。
///
/// Official `ServerPlayer.onUpdateAbilities`: derive abilities from the game mode
/// (not flying unless spectator).
pub(crate) fn abilities_for(game_mode: GameMode) -> PlayerAbilities {
    abilities_for_player(game_mode, false)
}

pub(crate) const ABILITIES: PlayerAbilities = PlayerAbilities {
    invulnerable: true,
    flying: false,
    can_fly: true,
    instant_build: true,
    flying_speed: 0.05,
    walking_speed: 0.1,
};

/// 岛的时钟（模拟时间）。计划刻队列的 `now`、方块实体的休眠时钟、容器重查、讲台、
/// 传送确认、红石缓存都以它为准（岛的实施计划 5.1）。岛建立时取当时的
/// [`GameTime`]，之后每刻加一；精确模式下两者永远相等，但仍不是一回事：
/// [`GameTime`] 归主控，昼夜、`/time`、存盘的 `Time` 读它。
///
/// 内部用 `i64`：合并时被吸收方的时刻要平移 `吸收方 − 被吸收方`，可能平移到 0 以下。
///
/// The island clock (simulation time). Scheduled ticks, block-entity sleep,
/// container rechecks, lecterns, teleport acks and the redstone cache all use
/// it. It starts at the current [`GameTime`] and advances by one per tick, so
/// the two are always equal in exact mode, but [`GameTime`] belongs to the
/// master. Stored as `i64` because a merge may shift instants below zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RegionTick(i64);

impl RegionTick {
    /// 岛建立时的初值：当时的世界时间。
    ///
    /// The initial value when an island is created: the world time then.
    pub(crate) fn starting_at(time: GameTime) -> Self {
        Self(time.0)
    }

    /// 现在的刻号，给方块逻辑当 `getGameTime()` 用。
    pub(crate) fn game_time(self) -> i64 {
        self.0
    }

    /// 从 `earlier` 到现在过了多少 tick。
    pub(crate) fn since(self, earlier: Self) -> u64 {
        u64::try_from(self.0.saturating_sub(earlier.0)).unwrap_or(0)
    }

    /// `later` 个 tick 之后。
    pub(crate) fn plus(self, later: u64) -> Self {
        Self(
            self.0
                .saturating_add(i64::try_from(later).unwrap_or(i64::MAX)),
        )
    }

    /// 平移 `delta` 刻，岛合并时用。
    ///
    /// Shifted by `delta` ticks, for island merges.
    pub(crate) fn rebased(self, delta: i64) -> Self {
        Self(self.0.saturating_add(delta))
    }

    /// 是否已经到了 `at` 这一刻。这一 tick 开始时增长，所以到期的刻在自己这一 tick 跑。
    pub(crate) fn reached(self, at: Self) -> bool {
        self.0 >= at.0
    }

    /// `at` 距现在还有多少刻，已经到期的算 0。搬区块时把绝对时刻换算成相对值用。
    pub(crate) fn remaining(self, at: Self) -> u64 {
        u64::try_from(at.0.saturating_sub(self.0)).unwrap_or(0)
    }
}

/// [`Region::rebase_clock_parts`] 平移哪几类。正式路径只用 [`Self::ALL`]。
///
/// Which classes [`Region::rebase_clock_parts`] shifts; production uses [`Self::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClockParts {
    pub(crate) clock: bool,
    pub(crate) block_ticks: bool,
    pub(crate) redstone: bool,
    pub(crate) block_entities: bool,
    pub(crate) containers: bool,
    pub(crate) lecterns: bool,
    pub(crate) teleports: bool,
    pub(crate) entities: bool,
}

impl ClockParts {
    pub(crate) const ALL: Self = Self {
        clock: true,
        block_ticks: true,
        redstone: true,
        block_entities: true,
        containers: true,
        lecterns: true,
        teleports: true,
        entities: true,
    };
}

/// 世界的一块区域。`players` 和 `links` 是两个字段，遍历玩家时可以写链路。
pub(crate) struct Region {
    pub(crate) hook_mask: mc_bamboo_plugin::HookMask,
    pub(crate) extended_hooks: mc_bamboo_plugin::ExtendedHooks,
    pub(crate) plugins: Option<Box<crate::plugin::IslandPlugins>>,
    /// 这块区域在哪个维度。一个岛只属于一个维度，不同维度的岛永不合并。
    ///
    /// The dimension this region belongs to. An island never spans dimensions.
    pub(crate) dim: DimId,
    /// `dim` 的事实表（`DimensionFacts::of(dim)`），方块层经 `Level::dimension()` 读它。
    ///
    /// The fact table of `dim`; the block layer reads it through `Level::dimension()`.
    pub(crate) facts: &'static DimensionFacts,
    /// 已经进入世界的玩家。被踢的玩家留在这里，直到连接层的 `Leave` 到达。
    pub(crate) players: crate::player::PlayerMap,
    /// 玩家在哪一格，广播找附近的人用。和 `players` 一起增删，见 [`Region::insert_player`]。
    ///
    /// Which cell each player is in, for broadcasts. Kept in step with `players`; see
    /// [`Region::insert_player`].
    pub(crate) player_grid: PlayerGrid,
    /// 「区块 → 观察者列表」增量索引：方块广播、光照广播、玩家配对和编码缓存清理共用。
    ///
    /// Incremental `ChunkPos -> observers` index shared by block/light broadcasts,
    /// player pairing, and chunk-cache eviction.
    pub(crate) chunk_observers: chunk_tracking::ChunkObservers,
    pub(crate) links: Links,
    /// 这一刻里方块侧 / 实体侧记下的进度触发事件，在玩家 tick 末尾统一 dispatch。
    /// 借用被拆开的地方（比如 `HurtParts`）只往这里压事件，不另起一套事件系统。
    pub(crate) pending_triggers: Vec<crate::advancement_triggers::PendingEvent>,
    /// 受伤链路里自定义 `death_protection` 要做的随机传送和后续效果。
    /// 受伤借用拿不到区块，借用交回后由 [`crate::player_totem::land_teleports`] 落地。
    ///
    /// Random teleports and subsequent effects of a custom `death_protection`.
    /// The hurt borrow has no chunks, so
    /// [`crate::player_totem::land_teleports`] lands them once the borrow is back.
    pub(crate) pending_totem_teleports: Vec<crate::player_totem::PendingTeleport>,
    /// 等待提交的生物队色击杀分。 / Mob kills awaiting team-colour scores.
    pub(crate) team_kill_victims: Vec<([u8; 16], String)>,
    /// 等主控转给附近岛的玩家死亡通知。 / Player deaths to forward to nearby islands.
    pub(crate) neutral_deaths: Vec<mc_bamboo_blocks::entity::mob::neutral::PlayerDeath>,
    /// 合成器本刻产出的地图，交回主控前供本岛配方读取。
    /// Maps crafted this tick, available to island recipes until hand-back.
    pub(crate) crafted_maps: Vec<(i32, std::sync::Arc<crate::map::MapItemSavedData>)>,
    /// 全服音效交回时投递给其余玩家。
    /// Global sounds to deliver to remaining players at hand-back.
    pub(crate) pending_global_sounds: Vec<crate::links::IslandTask>,
    /// 骑乘事件中需在实体同步时交给主控的效果。 / Global effects from riding events, handed off at entity sync.
    pub(crate) riding_global_effects: Vec<crate::global_port::GlobalEffect>,
    /// 队伍变更已经重建的连接所用的发射方。 / Transmitters refreshed by a team change.
    pub(crate) team_waypoints: Vec<crate::waypoints::Report>,
    /// 拾取事件交给投掷者，跨岛奖励在全岛可借时交付。
    /// Route pickups to the thrower and reward functions to the first full-world borrow.
    pub(crate) remote_advancements: Vec<crate::advancement_rewards::Remote>,
    /// 命令放到本岛没加载的区块里的实体（`/tp`、`/data` 改 `Pos`、`/summon`……），等那个区块
    /// 在哪个岛上，主控就交过去（`World::handoff_moved_entities`）。
    ///
    /// Entities a command put on a chunk this island lacks (`/tp`, `/data` changing `Pos`,
    /// `/summon`, ...); the master hands them to whichever island has that chunk
    /// (`World::handoff_moved_entities`).
    pub(crate) entity_data_moves: BTreeSet<i32>,
    /// 这个岛上记下、等主控刻尾收走的换维度请求（[`crate::dimension_change::request`]）。
    ///
    /// Dimension-change requests recorded on this island, collected by the
    /// master at the tick tail ([`crate::dimension_change::request`]).
    pub(crate) dimension_requests: Vec<crate::dimension_change::DimensionRequest>,
    /// 这个岛上离开去别的维度的实体（整棵骑乘树的行，根在前），等主控刻尾收走。
    ///
    /// Entities leaving this island for another dimension (the rows of the
    /// whole riding tree, root first), collected by the master at the tick tail.
    pub(crate) dimension_departures: Vec<crate::dimension_change::EntityDeparture>,
    /// 这一刻发出去的音效效果，对拍回放逐刻取走比较。只在单测和 `oracle-samples`
    /// 构建里记录位置音效和实体音效，由回放清空；正式构建一直是空的。
    ///
    /// Sound effects emitted this tick; the oracle replay drains them for
    /// per-tick comparison. Only unit tests and `oracle-samples` builds fill it
    /// with positional and entity sounds. In production builds it stays empty.
    #[cfg_attr(
        not(any(test, feature = "oracle-samples")),
        allow(dead_code, reason = "only unit tests and oracle replays read it")
    )]
    pub(crate) sound_effects: Vec<mc_bamboo_blocks::Effect>,
    /// 这一刻发出去的细雪雪花粒子，对拍回放逐刻取走比较。和 `sound_effects` 一样只在单测和
    /// `oracle-samples` 构建里累加；正式构建一直是空的。
    ///
    /// Powder snow snowflakes sent this tick; the oracle replay drains them for per-tick
    /// comparison. Like `sound_effects` only unit tests and `oracle-samples` builds fill it;
    /// in production builds it stays empty.
    #[cfg_attr(
        not(any(test, feature = "oracle-samples")),
        allow(dead_code, reason = "only unit tests and oracle replays read it")
    )]
    pub(crate) snowflakes: Vec<mc_bamboo_blocks::entity::powder_snow::Snowflake>,
    pub(crate) chunks: ChunkStore,
    /// POI 段：`SectionPos → PoiSection`，按 `ChunkPos` 分脏。和 `chunks` 平级，
    /// 改动不进 `ChunkRevision`，也不进区块包缓存；单独存到 `poi/`。
    pub(crate) poi: PoiStore,
    /// 其它岛上的村民票，刻尾交给主控。 / POI releases for another island at tick end.
    pub(crate) remote_poi_releases: Vec<mc_bamboo_blocks::entity::mob::villager::RememberedPoi>,
    /// 每个已交付区块的等级档位和由此算出的 tick 集合。只从 Director 的消息更新。
    pub(crate) tick_levels: TickLevels,
    /// 自然刷怪的玩家距离表。 / Player distances for natural spawning.
    pub(crate) spawn_order: crate::natural_spawn::SpawnOrder,
    /// 没改过的区块共用的编码结果。
    pub(crate) template_body: Vec<u8>,
    /// 改过的区块的编码结果，区块变了就重新编码。
    pub(crate) chunk_cache: ChunkCache,
    /// 这一 tick 改过的方块，等广播阶段发出去。
    pub(crate) block_changes: BlockChanges,
    /// 这一 tick 开头算完光照以后变了的段，等广播阶段发出去。
    pub(crate) light_changes: BTreeMap<ChunkPos, LightChanges>,
    /// 排队的计划刻。
    pub(crate) block_ticks: BlockTicks,
    /// 有内容的方块实体，按位置索引。只在这个区域里存在，没有持久化。
    pub(crate) containers: crate::container::Containers,
    /// 方块实体从物品上带来的组件，官方 `BlockEntity.collectComponents` 的结果，
    /// 见 [`crate::block_items`]。
    pub(crate) block_items: crate::pos_map::PosMap<ComponentPatch>,
    /// 每名玩家打开的菜单。物品栏菜单不在里面，它没有状态要同步。
    pub(crate) menus: BTreeMap<PlayerId, Menu>,
    /// 讲台上的书和打开着的讲台菜单。
    ///
    /// Books on lecterns, and the lectern menus currently open.
    pub(crate) lecterns: crate::lectern::Tables,
    /// 活塞这类会动的方块实体。实体算阶段要按位置读盖子开着的潜影盒。
    pub(crate) block_entities: BlockEntities,
    /// 实体算阶段复用的信号缓冲。 / Reusable signal buffer for parallel entity computation.
    pub(crate) cube_signals: Vec<(BlockPos, i32)>,
    /// 等这一刻末尾处理的方块事件，官方的 `Level.blockEvents`。
    block_events: BlockEvents,
    /// 这一岛的游戏事件监听者，按区段登记。
    pub(crate) game_event_listeners: mc_bamboo_blocks::game_event::registry::GameEventListeners,
    /// 方块逻辑的随机源，官方的 `Level.random` 和 `randValue`。
    pub(crate) random: LevelRandom,
    /// 红石缓存，一个 region 一份；开关从 `bamboo.toml` 读，默认关。
    pub(crate) redstone_cache: mc_bamboo_blocks::cache::RedstoneCache,
    /// 方块变更版本戳：方块或会影响射线的方块实体（移动活塞 / 潜影盒）一变就加一，
    /// 守卫者的激光视线用它判断缓存能不能复用。`Cell` 是因为 `Level` 只有 `&self`。
    ///
    /// Block-change stamp: bumped on block writes and shape-affecting block-entity
    /// changes; the guardian's laser line-of-sight cache uses it to decide whether
    /// a cached result is still valid. A `Cell` because `Level` only has `&self`.
    pub(crate) block_change_stamp: Cell<u64>,
    /// 按岛维护的结构刷怪索引：自然刷怪第一次问到某区块时算一次覆盖行 / 包围盒 /
    /// 结构件盒，之后查表。结构是种子的纯函数，索引内容不进存档、不同步客户端。
    ///
    /// Per-island structure spawn index: the first natural-spawn query for a chunk
    /// computes override rows / boxes / piece boxes; later queries look them up.
    /// Structure data is a pure function of the seed; the index is not saved.
    pub(crate) structure_spawn_index: RefCell<crate::structure_spawn::StructureSpawnIndex>,
    /// 多岛时主控发来、这个岛还没跑的到期计划事件（`datapack::tick_island` 在岛的下一刻
    /// 开头跑完清空）。拆岛时两边各留一份，合岛时按批次号去重。
    ///
    /// Due scheduled events the master handed over with several islands and this island
    /// has not run yet (`datapack::tick_island` runs and clears them at the start of the
    /// island's next tick). A split keeps a copy on both sides; a merge drops duplicates
    /// by batch number.
    pub(crate) due_functions: Vec<crate::datapack::DueBatch>,
    /// 自然刷怪要不要按玩家算上限（`bamboo.toml` 的 `spawn_per_player_cap`）；
    /// 关掉只剩官方的全局上限。
    ///
    /// Whether natural spawning caps each category per player
    /// (`spawn_per_player_cap` in `bamboo.toml`); off keeps only the vanilla
    /// global cap.
    pub(crate) spawn_per_player_cap: bool,
    /// 每只生物每刻最多处理几次推挤（0 = 不限）。
    pub(crate) max_entity_collisions: usize,
    /// 三档降频的两个距离边界（0 = 关，精确模式）和每刻唤醒名额的倍率。
    pub(crate) mob_throttle_distance: i32,
    pub(crate) mob_sleep_distance: i32,
    pub(crate) mob_wakeups_scale: usize,
    /// 独立寻路阶段（实验，缺省关）和它的节点预算 / 失败冷却。
    pub(crate) mob_pathfinding_phase: bool,
    pub(crate) mob_pathfinding_budget: u32,
    pub(crate) mob_pathfinding_fail_cooldown: bool,
    /// 被困村民与睡觉村民大脑降频配置（缺省关）。
    pub(crate) villager_lobotomize: bool,
    pub(crate) villager_lobotomize_interval: i32,
    pub(crate) villager_lobotomize_wait_trade_lock: bool,
    pub(crate) villager_sleep_brain_interval: i32,
    /// `ServerLevel.customSpawners` 里的 `PatrolSpawner`。只有单岛时用；多岛时整个维度的
    /// 一份计时在主控的 [`crate::village_spawn::Schedule`] 上。
    ///
    /// The `PatrolSpawner` of `ServerLevel.customSpawners`. Used with one island only; with
    /// several, the dimension's one timer is on the master's
    /// [`crate::village_spawn::Schedule`].
    pub(crate) patrol_spawner: mc_bamboo_blocks::entity::mob::patrol::PatrolSpawner,
    /// `ServerLevel.raids`：本岛的袭击表。每岛一份，拆/合岛时跟着袭击中心搬；
    /// 存盘时所有岛汇总成一份 `raids.dat`，`next_id` 是全服的全局计数。
    ///
    /// `ServerLevel.raids`: this island's raids. One per island, carried with the
    /// raid center on split/merge; the save rolls every island into one
    /// `raids.dat`, and `next_id` is the server-wide counter.
    pub(crate) raids: mc_bamboo_blocks::entity::raid::Raids,
    /// 战利品表的 `random_sequence`。平坦世界的种子是 0，和 `login` 里的 `hashed_seed` 一样。
    ///
    /// Loot `random_sequence`s. The flat world seed is 0, the same value as `hashed_seed` in `login`.
    pub(crate) loot_sequences: mc_bamboo_loot::RandomSequences,
    /// 音效包的随机种子，官方的 `Level.soundSeedGenerator`。和世界随机分开，只影响客户端挑哪个变体。
    ///
    /// Seed for sound packets, vanilla `Level.soundSeedGenerator`. Separate from the world
    /// random; it only picks which sound variant the client plays.
    pub(crate) sound_seed_generator: LevelRandom,
    /// 下落的方块和点燃的 TNT。世界线程独占，见 `docs/folia.md`。
    ///
    /// Falling blocks and primed TNT. The world thread owns them; see `docs/folia.md`.
    pub(crate) entities: Entities,
    pub(crate) mob_waypoints: BTreeMap<i32, crate::waypoints::MobRegistration>,
    /// 这些实体和玩家之间的配对。
    ///
    /// Pairing between those entities and players.
    pub(crate) entity_tracking: EntityTracking,
    /// 玩家之间配对的增量状态。
    ///
    /// The incremental state of player-to-player pairing.
    pub(crate) player_pairing: crate::entity_sync::PlayerPairing,
    /// 凋灵的实体 Boss 血条（`ServerBossEvent`）：每根栏记住收到过 add 包的玩家、
    /// 上次的进度和栏的 UUID。
    ///
    /// Entity boss bars for withers (`ServerBossEvent`): each bar remembers the
    /// players that got the add packet, the last progress and the bar UUID.
    pub(crate) wither_boss_bars: crate::wither_boss::WitherBossBars,
    /// 末地的龙战（`ServerLevel.dragonFight`）：拥有末地 (0, 0) 区块的岛持有，拆合时跟着这个区块走，
    /// 别的岛和别的维度是 `None`。主控在每刻开头对账（`world/dragon_fight.rs`）。
    ///
    /// The end's dragon fight: held by the island owning the end's chunk
    /// (0, 0), moving with that chunk on splits and merges; `None` elsewhere.
    /// The master reconciles it at the start of each tick.
    pub(crate) dragon_fight: Option<Box<crate::dragon_fight::DragonFight>>,
    /// 比较器的输出、书架最近动的格子、红石火把最近的开关，还有讲台的页码。
    ///
    /// Comparator output, bookshelf slots, redstone-torch toggles, and lectern pages.
    pub(crate) redstone: RedstoneMemory,
    pub(crate) tick: RegionTick,
    /// 服务端视距，已经 clamp 到合法范围。
    pub(crate) view_distance: i32,
    pub(crate) max_players: i32,
    /// 写进 `login` 包的那一位，官方取的是 `MinecraftServer.usesAuthentication()`。
    pub(crate) online_mode: bool,
    /// 配置里的 `enforce-secure-profile`。真正强制还要正版验证和公钥都在。
    ///
    /// Configured `enforce-secure-profile`. Enforcement also needs online mode and service keys.
    pub(crate) enforce_secure_profile: bool,
    /// Mojang 的 `playerCertificateKeys`。连接任务负责填充。
    ///
    /// Mojang's `playerCertificateKeys`. The connection task fills them in.
    pub(crate) service_keys: Arc<ServiceProfileKeys>,
    /// 测试把聊天时钟钉死，两次同样的输入才有同样的字节。`None` 用系统时间，和官方 `Instant.now` 一样。
    ///
    /// Tests pin the chat clock so the same input produces the same bytes.
    /// `None` uses the system clock, matching official `Instant.now`.
    pub(crate) clock_millis: Option<i64>,
    /// 主控发布的全局状态快照（岛的实施计划第 6 节第 5a 步）：游戏规则、天气、时间、
    /// 世界边界、难度、出生点、计分板等。岛里只读这一份，权威副本在 `Global`。
    ///
    /// The global-state snapshot the master publishes (island plan, section 6,
    /// step 5a): rules, weather, time, border, difficulty, spawn, scoreboard and
    /// so on. The island only reads this; the authoritative copy is on `Global`.
    pub(crate) global: crate::global::GlobalView,
    /// 官方 `server.properties` 的 `broadcast-console-to-ops`：控制台命令反馈要不要
    /// 广播给在线 OP。`WorldConfig` 启动时带进来，和游戏规则分开、运行中不变。
    ///
    /// Official `server.properties` `broadcast-console-to-ops`: whether console command
    /// feedback is broadcast to online ops. Set from `WorldConfig` at startup; separate
    /// from game rules and fixed for the run.
    pub(crate) broadcast_console_to_ops: bool,
    /// 命令方块里保存的命令。不执行，也不存档。
    ///
    /// Commands stored in command blocks. They are not executed and not saved.
    pub(crate) command_blocks: crate::pos_map::PosMap<crate::command_block::CommandBlockData>,
    /// 这一 tick 里改过的管理名单，tick 末尾统一发布并写盘。
    pub(crate) admin_changes: crate::admin::AdminChanges,
    /// 每名玩家最近一次动作的时刻，单位毫秒。官方 `ServerPlayer.lastActionTime`。
    pub(crate) last_action_millis: BTreeMap<PlayerId, i64>,
    /// 每名玩家的对端 IP 文本（不含端口），供 `ban-ip` 和登录复查用。
    pub(crate) peer_ips: BTreeMap<PlayerId, String>,
    /// 这个 region 每刻的耗时和数量指标。世界线程独占，一直开着。
    pub(crate) profiler: Profiler,
    /// 第 2 步的划分状态：默认关，只在调试开关下接进世界循环。
    pub(crate) partitioning: crate::region::partition::Partitioning,
    /// 「上次保存之后改过没有」的标记，见 [`dirty`]。
    pub(crate) dirty: dirty::Dirty,
    /// 官方 `ServerLevel.sleepStatus` 里属于这个岛的一份：多少活跃玩家、多少人在睡觉。
    ///
    /// This island's share of official `ServerLevel.sleepStatus`.
    pub(crate) sleep: crate::sleep::SleepTally,
    /// `PhantomSpawner.nextTick`：自定义刷怪器每刻的倒数，跨刻保留。
    ///
    /// `PhantomSpawner.nextTick`: the custom spawner's countdown, kept across ticks.
    pub(crate) phantom_spawner: mc_bamboo_blocks::entity::mob::phantom_spawner::PhantomSpawner,
    /// `WanderingTraderSpawner` 的内存状态：`tickDelay` 和随机源内部种子。
    /// 存档的两个字段在 `GlobalView::wandering_trader_data` 里，全服一份。多岛时计时在
    /// 主控上，这里只有随机源还在用（找落点）。
    ///
    /// `WanderingTraderSpawner`'s in-memory state: `tickDelay` and the RNG's
    /// internal seed; the two saved fields are the global snapshot. With several islands
    /// the timer is on the master and only the RNG is still used here, to find a spot.
    pub(crate) wandering_trader_spawner: WanderingTraderSpawnerState,
    /// `CatSpawner.nextTick`：村庄刷猫的倒数，不存档。
    ///
    /// `CatSpawner.nextTick`: the village cat countdown; not saved.
    pub(crate) cat_spawner: mc_bamboo_blocks::entity::mob::village_spawners::CatSpawner,
    /// 做过的最后一份主控刷怪计划，见 [`crate::village_spawn::begin`]。
    ///
    /// The last spawn plan of the master carried out, see [`crate::village_spawn::begin`].
    pub(crate) spawn_plan_done: u64,
    /// `VillageSiege` 的全部内存状态，不存档。
    ///
    /// All of `VillageSiege`'s in-memory state; not saved.
    pub(crate) village_siege: mc_bamboo_blocks::entity::mob::village_spawners::VillageSiege,
}

/// 刷新器在岛上的内存状态（不存档；只存随机源的内部种子，便于克隆）。
///
/// The spawner's per-island in-memory state (not saved; only the RNG's
/// internal seed, so it stays cloneable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WanderingTraderSpawnerState {
    pub(crate) tick_delay: i32,
    pub(crate) random_seed: i64,
}

impl Default for WanderingTraderSpawnerState {
    fn default() -> Self {
        Self {
            tick_delay: mc_bamboo_blocks::entity::mob::wandering_trader_spawner::TICK_DELAY,
            random_seed: mc_bamboo_blocks::random::LegacyRandom::new(unique_seed()).seed(),
        }
    }
}

/// 每次启动不同的种子，官方用 `RandomSupport.generateUniqueSeed`，这里用启动时刻的纳秒数。
pub(crate) fn unique_seed() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as i64)
}

// 世界线程以后要能把 `Region` 交给线程池，所以它必须能在线程之间移动。
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Region>();
};

/// 进服时世界线程替这名玩家定好的东西：游戏模式、全局状态里的难度包、出生点，
/// 以及按权威 OP 名单查出的权限和存档里的经验。
///
/// What the world thread settled for a joining player: the game mode, the difficulty frames,
/// spawn from the world state, the permissions from the authoritative op list,
/// and the saved experience.
pub(crate) struct JoinSettings<'a> {
    pub(crate) game_mode: GameMode,
    /// 进服时的飞行状态（来自玩家存档的 `abilities.flying`；新玩家为假）。
    /// 经 [`abilities_for_player`] 按游戏模式归整：旁观强制为真，生存 / 冒险强制为假。
    ///
    /// Initial flying state (from saved `abilities.flying`; false for a new player).
    /// Normalized by [`abilities_for_player`]: spectator forces true, survival / adventure force false.
    pub(crate) flying: bool,
    pub(crate) difficulty_frames: &'a [u8],
    pub(crate) spawn: RespawnData,
    /// 在睡眠中保存的玩家，首次位置同步用离床点。
    /// Use a saved sleeper's dismount for the initial position packet.
    pub(crate) bed_exit: Option<Vec3>,
    /// 登录包发送时玩家仍在构造中，出生信息从已选中的存档读取。
    /// The login packet uses the selected save while the player is being constructed.
    pub(crate) restored: Option<&'a mc_bamboo_storage::player_data::PlayerData>,
    pub(crate) permission_level: u8,
    pub(crate) is_op: bool,
    pub(crate) experience: Experience,
    /// 存档里选中的快捷栏格（新玩家是 0），能力包之后发给客户端。
    ///
    /// The saved hotbar selection (0 for a new player), sent right after the abilities.
    pub(crate) selected_slot: u8,
    /// 存档里读出的配方书（新玩家是空的）。官方 `placeNewPlayer` 在命令树之后发初始配方书。
    ///
    /// The recipe book from the save (empty for a new player). Official
    /// `placeNewPlayer` sends the initial book right after the command tree.
    pub(crate) recipe_book: crate::recipe_book::RecipeBook,
}

impl Region {
    /// 测试里直接把玩家挪到某处，网格跟着更新。
    ///
    /// Test helper: moves a player directly and updates the grid.
    #[cfg(test)]
    pub(crate) fn move_player(&mut self, id: PlayerId, position: Vec3) {
        let Self {
            players,
            player_grid,
            ..
        } = self;
        if let Some(player) = players.get_mut(&id) {
            player.set_position(player_grid, position);
        }
    }

    /// 让玩家进入世界：放进玩家表，也记进网格和区块观察者索引。
    ///
    /// Puts a player into the world: the player table, the grid, and the chunk-observer index.
    pub(crate) fn insert_player(&mut self, mut player: Player) {
        if player.join_order == 0 {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT_JOIN: AtomicU64 = AtomicU64::new(1);
            player.join_order = NEXT_JOIN.fetch_add(1, Ordering::Relaxed);
        }
        if player.push_order == 0 {
            player.push_order = mc_bamboo_blocks::entity::store::next_section_order();
        }
        player.publish_anger_target(&self.entities);
        self.player_grid.place(player.id, player.position());
        if let Some(view) = player.chunks.view() {
            self.chunk_observers.add_view(player.id, view);
        }
        player.chunks.note_observer_change();
        // 刚进这个岛：他的配对下一刻整个重判（同一刻里先走又回来时，配对记录看不出来）。
        // Just entered: judge all of this player's pairs next tick (leaving and
        // coming back within one tick is invisible to the pairing records).
        player.sync.invalidate_pairing();
        self.players.insert(player.id, Box::new(player));
        self.sleep.mark_stale();
    }

    /// 让玩家离开这个岛：从玩家表、网格和区块观察者索引移除，失去最后观察者的区块立刻清缓存。
    ///
    /// Remove a player from this region: player table, grid and chunk observers,
    /// evicting any chunk cache entries that lost their last observer.
    pub(crate) fn remove_player(&mut self, id: PlayerId) -> Option<Player> {
        let player = self.players.remove(&id)?;
        self.sleep.mark_stale();
        self.player_grid.remove(id);
        if let Some(view) = player.chunks.view() {
            self.chunk_observers
                .remove_view(id, view, &mut self.chunk_cache);
        }
        Some(*player)
    }

    /// 测试专用：直接设定岛内一名玩家的跟踪范围并同步更新 `chunk_observers`。
    ///
    /// Test only: set a region player's tracked view directly while keeping
    /// `chunk_observers` in sync.
    pub(crate) fn set_player_view_for_test(
        &mut self,
        id: PlayerId,
        center: ChunkPos,
        view_distance: i32,
    ) {
        let Some(player) = self.players.get_mut(&id) else {
            return;
        };
        if let Some(old) = player.chunks.view() {
            self.chunk_observers
                .remove_view(id, old, &mut self.chunk_cache);
        }
        player.chunks.set_view_for_test(center, view_distance);
        if let Some(next) = player.chunks.view() {
            self.chunk_observers.add_view(id, next);
        }
    }

    /// 测试和 oracle 专用：把区块表切回「无限超平坦」（每个位置都隐式存在）。
    /// 正式构造出来的 region 一律用 [`ChunkStore::loaded`](mc_bamboo_world::store::ChunkStore::loaded)。
    pub(crate) fn use_infinite_flat_chunks(&mut self) {
        self.chunks = mc_bamboo_world::store::ChunkStore::flat();
        self.tick_levels.disable();
    }

    /// 测试专用：直接构造一个 region，用「无限超平坦」的退化实现。
    /// 正式世界的 region 由 `World::build` 走 [`Self::with_keys`]（已加载模式）。
    pub(crate) fn new(view_distance: i32, max_players: i32, online_mode: bool) -> Self {
        let mut region = Self::with_keys(
            view_distance,
            max_players,
            online_mode,
            false,
            crate::secure_chat::empty_keys(),
        );
        region.use_infinite_flat_chunks();
        region
    }

    /// 正版验证和公钥从 `World::with_service_keys` 进来。测试走 [`Self::new`]。
    ///
    /// Online mode and the profile keys arrive through `World::with_service_keys`. Tests use [`Self::new`].
    pub(crate) fn with_keys(
        view_distance: i32,
        max_players: i32,
        online_mode: bool,
        enforce_secure_profile: bool,
        service_keys: Arc<ServiceProfileKeys>,
    ) -> Self {
        let chunks = ChunkStore::loaded();
        let template_body = encode_template(&ChunkStore::flat());
        Self {
            dim: DimId::Overworld,
            facts: DimensionFacts::of(DimId::Overworld),
            players: BTreeMap::new(),
            player_grid: PlayerGrid::default(),
            chunk_observers: chunk_tracking::ChunkObservers::default(),
            links: Links::default(),
            pending_triggers: Vec::new(),
            pending_totem_teleports: Vec::new(),
            team_kill_victims: Vec::new(),
            neutral_deaths: Vec::new(),
            pending_global_sounds: Vec::new(),
            crafted_maps: Vec::new(),
            riding_global_effects: Vec::new(),
            team_waypoints: Vec::new(),
            remote_advancements: Vec::new(),
            entity_data_moves: Default::default(),
            dimension_requests: Vec::new(),
            dimension_departures: Vec::new(),
            sound_effects: Vec::new(),
            snowflakes: Vec::new(),
            tick_levels: TickLevels::new(chunks.is_loaded_mode()),
            spawn_order: Default::default(),
            chunks,
            poi: PoiStore::new(),
            remote_poi_releases: Vec::new(),
            template_body,
            chunk_cache: ChunkCache::default(),
            block_changes: BlockChanges::default(),
            light_changes: BTreeMap::new(),
            block_ticks: BlockTicks::new(),
            containers: crate::container::Containers::default(),
            block_items: crate::pos_map::PosMap::default(),
            menus: BTreeMap::new(),
            lecterns: crate::lectern::Tables::default(),
            block_entities: BlockEntities::default(),
            cube_signals: Vec::new(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            random: LevelRandom::new(unique_seed()),
            redstone_cache: mc_bamboo_blocks::cache::RedstoneCache::new(
                mc_bamboo_blocks::cache::CacheConfig::default(),
            ),
            // 0 表示没有版本戳。 / 0 stands for having no stamp.
            block_change_stamp: Cell::new(1),
            structure_spawn_index: RefCell::default(),
            due_functions: Vec::new(),
            spawn_per_player_cap: true,
            max_entity_collisions: 0,
            mob_throttle_distance: 0,
            mob_sleep_distance: 0,
            mob_wakeups_scale: 1,
            mob_pathfinding_phase: false,
            mob_pathfinding_budget: 0,
            mob_pathfinding_fail_cooldown: false,
            villager_lobotomize: false,
            villager_lobotomize_interval: 100,
            villager_lobotomize_wait_trade_lock: true,
            villager_sleep_brain_interval: 0,
            patrol_spawner: mc_bamboo_blocks::entity::mob::patrol::PatrolSpawner::default(),
            raids: mc_bamboo_blocks::entity::raid::Raids::new(),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            sound_seed_generator: LevelRandom::new(unique_seed()),
            entities: Entities::default(),
            mob_waypoints: BTreeMap::new(),
            entity_tracking: EntityTracking::default(),
            player_pairing: Default::default(),
            wither_boss_bars: Default::default(),
            dragon_fight: None,
            redstone: RedstoneMemory::default(),
            tick: RegionTick::default(),
            view_distance,
            max_players,
            online_mode,
            enforce_secure_profile,
            service_keys,
            clock_millis: None,
            hook_mask: 0,
            extended_hooks: Default::default(),
            plugins: None,
            global: crate::global::GlobalView::default(),
            broadcast_console_to_ops: true,
            command_blocks: crate::pos_map::PosMap::default(),
            admin_changes: crate::admin::AdminChanges::default(),
            last_action_millis: BTreeMap::new(),
            peer_ips: BTreeMap::new(),
            profiler: Profiler::default(),
            partitioning: crate::region::partition::Partitioning::default(),
            dirty: dirty::Dirty::default(),
            sleep: crate::sleep::SleepTally::default(),
            phantom_spawner: Default::default(),
            wandering_trader_spawner: WanderingTraderSpawnerState::default(),
            spawn_plan_done: 0,
            cat_spawner: Default::default(),
            village_siege: Default::default(),
        }
    }

    /// 当前岛是否有任意游戏事件监听者或观测器；无监听者时跳过事件上下文构造。
    ///
    /// Whether any game-event listener or observer is active on this island; lets hot
    /// paths skip event context construction when nothing listens.
    #[inline]
    pub(crate) fn has_game_event_observers(&self) -> bool {
        self.game_event_listeners.has_observers()
    }

    /// 一份空的 `Region`（没有区块、玩家、实体，已加载模式），连接配置、全局快照、时钟和实体 ID
    /// 分配器照 `self` 抄。命令换到一个没有岛的维度时用（`command::command_world`）。
    ///
    /// A blank `Region` (no chunks, players or entities, in loaded mode) with the
    /// connection settings, global snapshot, clock and entity-id allocator copied from
    /// `self`. Used when a command switches to a dimension without an island
    /// (`command::command_world`).
    #[allow(dead_code, reason = "跨维度的入口在下一步接上")]
    pub(crate) fn blank_like(&self) -> Self {
        let mut blank = Self::with_keys(
            self.view_distance,
            self.max_players,
            self.online_mode,
            self.enforce_secure_profile,
            self.service_keys.clone(),
        );
        blank.hook_mask = self.hook_mask;
        blank.extended_hooks = self.extended_hooks;
        blank.plugins = self.plugins.as_ref().map(|p| p.blank());
        crate::plugin::bind_entities(&mut blank);
        blank.global = self.global.clone();
        blank
            .block_entities
            .set_recipes(self.block_entities.recipes().clone());
        blank.broadcast_console_to_ops = self.broadcast_console_to_ops;
        blank.clock_millis = self.clock_millis;
        blank.tick = self.tick;
        blank.block_ticks.set_time(self.tick.game_time());
        blank.entities = Entities::with_ids(self.entities.ids_handle().clone());
        blank
    }

    /// 已停放的岛在换代时丢弃按旧配方计算的休眠日程和红石结果。
    /// Discard sleep schedules and redstone results derived from the previous recipes.
    pub(crate) fn bind_workstation_recipes(&mut self, recipes: mc_bamboo_recipes::RecipeSource) {
        if self.block_entities.recipes() != &recipes {
            self.block_entities.set_recipes(recipes);
            self.redstone_cache =
                mc_bamboo_blocks::cache::RedstoneCache::new(*self.redstone_cache.config());
        }
    }

    /// 无限平坦世界用玩家的模拟半径和加载半径计算可运行的区块。
    ///
    /// Ticking radius around a player in an infinite flat world.
    pub(crate) fn simulation_radius(&self) -> i32 {
        self.global
            .properties
            .simulation_distance
            .clamp(-1, self.view_distance + 1)
    }

    /// 未签名消息和过期判断用的现在。测试可以钉死。
    ///
    /// Now, for unsigned messages and expiry checks. Tests can pin it.
    pub(crate) fn now_millis(&self) -> i64 {
        self.clock_millis
            .unwrap_or_else(crate::secure_chat::now_millis)
    }

    /// 改用世界共享的实体 ID 分配器。只在建好、还没有实体时调用一次。
    ///
    /// Switch to the world's shared entity-id allocator. Called once, right
    /// after construction and before any entity exists.
    pub(crate) fn use_entity_ids(&mut self, ids: mc_bamboo_blocks::EntityIds) {
        debug_assert!(
            self.entities.is_empty(),
            "switching allocators under live entities"
        );
        self.entities = Entities::with_ids(ids);
    }

    pub(crate) fn advance_tick(&mut self) {
        self.tick.0 += i64::from(self.global.ticking.runs_normally);
        if let Some(local) = &mut self.plugins {
            local.bridge.set_tick(&self.global);
            local.count_tick(&mut self.profiler, self.dim);
        }
        // 这一刻交付的区块已经进 region：照官方 `PrepareSpawnTask.tick`
        // 完成挂着的落位搜索，位置包排在下一刻的客户端确认之前。
        // Chunks delivered this tick are now in the region: like vanilla
        // `PrepareSpawnTask.tick`, finish pending landings so the position
        // packet precedes next tick's client confirmation.
        let _ = crate::spawn_landing::finish_pending(self);
    }

    /// 岛建立时把时钟定在当时的世界时间；计划刻队列的时钟一起对上。
    ///
    /// Set the island clock to the world time when the island is created, and
    /// line the scheduled-tick clock up with it.
    pub(crate) fn start_clock(&mut self, time: GameTime) {
        self.tick = RegionTick::starting_at(time);
        self.block_ticks.set_time(self.tick.game_time());
    }

    /// 岛合并前把被吸收方的全部绝对时刻平移 `delta = 吸收方.now − 被吸收方.now`
    /// （岛的实施计划 5.1）。平移之后再跑，等于这个岛的时钟本来就差 `delta` 时跑。
    /// 只在 tick 边界调用。
    ///
    /// 平移的七类：计划刻（含搁置表、活塞的 `lastTicked`、每区块最近排刻时刻和时钟）、
    /// 红石火把开关记录、方块实体表的睡眠日程和每个方块实体自己存的时刻（漏斗、
    /// 熔炉、酿造台、营火）、容器的 `recheck_at`、讲台待发的格子、玩家传送的
    /// `sent_at`，以及岛的时钟本身。红石缓存直接丢掉重建（结果和解释执行逐位相同，
    /// 只是暂时没有记录）；单元划分的统计不平移，合并时重建。
    ///
    /// Shift every absolute instant of the absorbed island by
    /// `delta = absorber.now − absorbed.now` before a merge, so that running
    /// afterwards equals running on a clock that was always `delta` apart.
    /// Tick boundary only. The redstone cache is dropped (replay is
    /// result-identical); partition statistics are rebuilt on merge instead.
    ///
    /// `delta` 为 0 时每一类都是恒等的（全是同加一个数），不逐条走：拆合时两边的时钟
    /// 通常相同，逐条走一遍等于每次合并都把被吸收方整个扫一遍。红石缓存照样换空。
    ///
    /// With `delta == 0` every class is the identity (all are additive), so
    /// nothing is walked: both clocks usually agree in a merge and walking
    /// would scan the whole absorbed island each time. The redstone cache is
    /// still replaced with an empty one.
    pub(crate) fn rebase_clock(&mut self, delta: i64) {
        if delta == 0 {
            self.redstone_cache =
                mc_bamboo_blocks::cache::RedstoneCache::new(*self.redstone_cache.config());
            return;
        }
        self.rebase_clock_parts(delta, ClockParts::ALL);
    }

    /// 同 [`Self::rebase_clock`]，按 `parts` 只平移其中几类。给改坏确认用。
    ///
    /// Like [`Self::rebase_clock`] but only the selected classes; for break-it checks.
    pub(crate) fn rebase_clock_parts(&mut self, delta: i64, parts: ClockParts) {
        if parts.clock {
            self.tick = self.tick.rebased(delta);
        }
        if parts.block_ticks {
            self.block_ticks.rebase(delta);
        }
        if parts.redstone {
            self.redstone.rebase(delta);
        }
        if parts.block_entities {
            self.block_entities.rebase(delta);
        }
        if parts.containers {
            self.containers.rebase(delta);
        }
        if parts.lecterns {
            self.lecterns.rebase(delta);
        }
        if parts.teleports {
            for player in self.players.values_mut() {
                player.teleport.sent_at = player.teleport.sent_at.rebased(delta);
                player.motion.rebase_piston(delta);
            }
        }
        if parts.entities {
            self.entities.rebase(delta);
        }
        self.redstone_cache =
            mc_bamboo_blocks::cache::RedstoneCache::new(*self.redstone_cache.config());
    }

    /// 游戏层直接改了按位置索引的上层表：把那一格所在区块标脏。
    /// 宁多勿少，多存一次没有错，漏存一次才是错。
    /// Game-layer direct write to a positional upper-layer table: mark the chunk.
    pub(crate) fn touch(&mut self, pos: BlockPos) {
        self.dirty.mark(pos.chunk());
        // 同一个入口同时报告「这一格内容变了」：以后新写的容器路径只要标脏，
        // 关注这格的睡眠漏斗也会醒，不用再记一份清单。
        self.block_entities.notify_cell(pos);
        // 双箱两半合成一张容器时，内容变化要报告两格：漏斗可能只关注其中一半。
        if crate::container::kind_in(&self.chunks, pos)
            == Some(crate::container::ContainerKind::Chest)
            && let Ok(Some(chest)) = crate::container::chest_shape_with(&self.chunks, pos, true)
        {
            for half in [chest.first, chest.second] {
                self.dirty.mark(half.chunk());
                self.block_entities.notify_cell(half);
            }
        }
    }

    /// 测试专用：直接排一条方块事件。
    #[cfg(test)]
    pub(crate) fn push_block_event_for_test(&mut self, event: mc_bamboo_blocks::BlockEvent) {
        self.block_events.push(event);
    }

    /// 划分阶段取走本刻排过方块事件的区块，并报告还排着事件的区块。
    /// 两个入口都在 region 里，因为 `block_events` 表只对它可见。
    pub(crate) fn drain_block_event_activity(&mut self) -> Vec<ChunkPos> {
        self.block_events.drain_touched_chunks()
    }

    pub(crate) fn queued_block_event_chunks(&self) -> std::collections::BTreeSet<ChunkPos> {
        self.block_events.queued_chunks()
    }

    /// 划分开关关着时清掉第 1 步攒下的本刻活动清单，不让它们无限增长。
    pub(crate) fn clear_activity_touched(&mut self) {
        self.block_ticks.clear_touched_chunks();
        self.block_events.clear_touched_chunks();
    }

    /// 游戏层直接改一个实体（不经过方块层的世界）。回调把它标成 removed 时它当场离表
    /// （`EntityStore::with_mut`），它登记所在的区块的实体文件要重写，这里顺手标脏。
    ///
    /// Edit one entity directly from the game layer, outside the block-layer
    /// world. When the callback marks it removed it leaves the table at once
    /// (`EntityStore::with_mut`), so its chunk's entity file is marked for saving.
    pub(crate) fn edit_entity<R>(
        &mut self,
        uid: i32,
        f: impl FnOnce(&mut mc_bamboo_blocks::entity::Entity) -> R,
    ) -> Option<R> {
        let mut departed = None;
        let result = self.entities.with_mut(uid, |entity| {
            let chunk = entity.block_position().chunk();
            let result = f(entity);
            if entity.removed {
                departed = Some(chunk);
            }
            result
        });
        if let Some(chunk) = departed {
            self.dirty.mark_entities(chunk);
        }
        result
    }

    /// 方块逻辑要的世界和计划刻队列。它们借用不同的字段，所以要一起拿。
    pub(crate) fn block_level(&mut self) -> (RegionLevel<'_>, &mut BlockTicks) {
        let (level, ticks, _) = self.split_level(false);
        (level, ticks)
    }

    /// 带红石缓存的方块逻辑入口：只有游戏 tick 的两段用得到。
    pub(crate) fn block_level_with_cache(
        &mut self,
    ) -> (
        RegionLevel<'_>,
        &mut BlockTicks,
        &mut mc_bamboo_blocks::cache::RedstoneCache,
    ) {
        self.split_level(false)
    }

    /// 实体逻辑读的那份规则：已发布的方块快照加 Bamboo 自己的挤压上限配置。
    /// 只改一个字段，不重算整份规则（这条路径每刻要跑很多次）。
    pub(crate) fn entity_game_rules(&self) -> mc_bamboo_blocks::BlockGameRules {
        let mut rules = self.global.block_rules;
        rules.max_entity_collisions = self.max_entity_collisions;
        rules.mob_throttle_distance = self.mob_throttle_distance;
        rules.mob_sleep_distance = self.mob_sleep_distance;
        rules.mob_wakeups_scale = self.mob_wakeups_scale;
        rules.mob_pathfinding_phase = self.mob_pathfinding_phase;
        rules.mob_pathfinding_budget = self.mob_pathfinding_budget;
        rules.mob_pathfinding_fail_cooldown = self.mob_pathfinding_fail_cooldown;
        rules.villager_lobotomize = self.villager_lobotomize;
        rules.villager_lobotomize_interval = self.villager_lobotomize_interval;
        rules.villager_lobotomize_wait_trade_lock = self.villager_lobotomize_wait_trade_lock;
        rules.villager_sleep_brain_interval = self.villager_sleep_brain_interval;
        rules
    }

    /// 精确驱动的实体循环用的世界：额外借出连接、音效种子和规则，生物打玩家时
    /// 能在自己的 tick 里当场走玩家受伤的正式入口（[`RegionLevel::player_side`]）。
    pub(crate) fn entity_level(&mut self) -> (RegionLevel<'_>, &mut BlockTicks) {
        let (level, ticks, _) = self.split_level(true);
        (level, ticks)
    }

    pub(crate) fn split_level(
        &mut self,
        with_players: bool,
    ) -> (
        RegionLevel<'_>,
        &mut BlockTicks,
        &mut mc_bamboo_blocks::cache::RedstoneCache,
    ) {
        let entity_rules = self.entity_game_rules();
        let player_side = with_players.then(|| crate::interaction::level::PlayerSide {
            tracking: &mut self.entity_tracking,
            grid: &mut self.player_grid,
            tick: self.tick,
            links: &mut self.links,
            dimension_requests: &mut self.dimension_requests,
            sound_seeds: &self.sound_seed_generator,
            rules: &self.global.rules,
            neutral_deaths: &mut self.neutral_deaths,
            pending_triggers: &mut self.pending_triggers,
            totem_teleports: &mut self.pending_totem_teleports,
            push_effects: None,
        });
        let level = RegionLevel {
            hook_mask: &self.hook_mask,
            extended_hooks: &self.extended_hooks,
            plugins: &mut self.plugins,
            crafted_maps: &mut self.crafted_maps,
            dragon_fight: self
                .dragon_fight
                .as_deref()
                .map(crate::dragon_fight::DragonFight::view),
            chunks: mc_bamboo_world::store::ChunkStoreMut::new(&mut self.chunks),
            poi: &mut self.poi,
            remote_poi_releases: &mut self.remote_poi_releases,
            changes: &mut self.block_changes,
            block_items: &mut self.block_items,
            lecterns: &mut self.lecterns,
            break_tool: mc_bamboo_protocol::item::ItemStack::empty(),
            players: crate::interaction::level::PlayerTable::new(
                &mut self.players,
                &self.global.scoreboard,
            ),
            random: &self.random,
            redstone: &mut self.redstone,
            block_entities: &mut self.block_entities,
            block_events: &mut self.block_events,
            game_event_listeners: &mut self.game_event_listeners,
            containers: &mut self.containers,
            entities: &mut self.entities,
            loot_sequences: &self.loot_sequences,
            loot_global: &self.global,
            block_rules: entity_rules,
            block_weather: self.global.block_weather,
            timelines: self.global.timelines,
            sky_darken: self.global.sky_darken,
            villager_activity: self.global.villager_activity,
            baby_villager_activity: self.global.baby_villager_activity,
            raids: &self.raids,
            clock_ticks: self.global.clock.total_ticks,
            scoreboard: &self.global.scoreboard,
            pvp: self.global.rules.bool(mc_bamboo_data::gamerules::PVP),
            world_seed: self.global.seed,
            world_gen: &self.global.world_gen,
            biome_zoom_seed: crate::biome_lookup::zoom_seed(self.global.world_gen.seed),
            block_change_stamp: &self.block_change_stamp,
            structure_spawn_index: &self.structure_spawn_index,
            sea_level: self.global.world_gen.sea_level(),
            dimension: self.facts,
            difficulty: self.global.difficulty,
            world_border: &self.global.world_border,
            command_blocks: &mut self.command_blocks,
            tick: self.tick,
            tick_levels: &self.tick_levels,
            dirty: &mut self.dirty,
            chunk_profiler: self
                .profiler
                .chunk_timing_enabled()
                .then_some(&self.profiler),
            partition_profiler: self.profiler.partition_enabled().then_some(&self.profiler),
            partitions: &self.partitioning.partitions,
            player_side,
            melee_player_side: None,
        };
        (level, &mut self.block_ticks, &mut self.redstone_cache)
    }

    /// 进服开头：`login`、`change_difficulty`、`player_abilities`、权限事件、命令树、
    /// `player_position`。官方 `PlayerList.placeNewPlayer` 把难度包放在 login 后面，
    /// **不发** `set_experience`：那一包由 `ServerPlayer.doTick` 在进服这一刻
    /// （`lastSentExp` 仍是构造时的 -99999999）补发。
    ///
    /// The start of join: `login`, `change_difficulty`, `player_abilities`, the
    /// permission event, the command tree, then `player_position`. Official
    /// `placeNewPlayer` puts the difficulty packet right after `login` and does
    /// **not** send `set_experience`: `ServerPlayer.doTick` sends it on the join
    /// tick because `lastSentExp` is still -99999999.
    pub(crate) fn add_player(&mut self, request: JoinRequest, settings: JoinSettings<'_>) {
        let JoinSettings {
            game_mode,
            flying,
            difficulty_frames,
            spawn,
            bed_exit,
            restored,
            permission_level,
            is_op,
            experience,
            selected_slot,
            recipe_book,
        } = settings;
        let JoinRequest {
            id,
            uuid,
            name,
            properties,
            configuration_tags,
            client,
            permission_level: _,
            is_op: _,
            peer_ip,
            address,
            transferred: _,
            online_at_login: _,
            saves: _,
            sink,
            inbox,
        } = request;
        self.links.add(id, sink);
        if self
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::PLAYER_KICK)
        {
            self.links.watch_kick(id);
        }
        self.peer_ips.insert(id, peer_ip);

        let login = Login {
            entity_id: id.0,
            hardcore: self.global.hardcore,
            // 官方 `MinecraftServer.levelKeys()`：服务端有哪些维度。三个维度一直存在
            // （多维度设计稿第 14 节）；官方的顺序是主世界在前、其余按注册表的哈希顺序，
            // 这里固定 主世界 → 下界 → 末地。
            // Vanilla `MinecraftServer.levelKeys()`. All three dimensions always
            // exist (dimension design section 14); vanilla puts the overworld
            // first and the rest in registry hash order, Bamboo fixes
            // overworld → nether → end.
            dimensions: &LEVEL_KEYS,
            max_players: self.max_players,
            view_distance: self.view_distance,
            simulation_distance: self.global.properties.simulation_distance,
            info: crate::dimension_change::common_spawn_info(
                self,
                game_mode,
                restored
                    .and_then(|data| data.previous_game_type)
                    .map(crate::player_save::game_mode_from_id),
                restored.and_then(crate::player_save::saved_death_location),
                restored.map_or(0, |data| data.portal_cooldown),
            ),
            online_mode: self.online_mode,
            enforces_secure_chat: crate::secure_chat::enforces(self),
            reduced_debug_info: self
                .global
                .rules
                .bool(mc_bamboo_data::gamerules::REDUCED_DEBUG_INFO),
            // 官方 `PlayerList.placeNewPlayer`：规则开着就不显示死亡界面。
            // Vanilla `PlayerList.placeNewPlayer`: with the rule on, the
            // client does not show the death screen.
            show_death_screen: !self
                .global
                .rules
                .bool(mc_bamboo_data::gamerules::IMMEDIATE_RESPAWN),
            do_limited_crafting: self
                .global
                .rules
                .bool(mc_bamboo_data::gamerules::LIMITED_CRAFTING),
        };
        let mut abilities = abilities_for_player(game_mode, flying);
        if let Some(data) = restored {
            abilities.flying_speed = data.abilities.fly_speed;
            abilities.walking_speed = data.abilities.walk_speed;
        }
        self.links.send(id, &login);
        // 官方在 login 后立刻同步难度；帧已经由 `Global` 编码好，广播时也用它。
        self.links.send_frames(id, difficulty_frames);
        self.links.send(id, &abilities);
        self.links.send(
            id,
            &SetHeldSlot {
                slot: i32::from(selected_slot),
            },
        );
        // 官方在能力包和 `set_held_slot` 之后发配方同步表。
        // Official sends the recipe sync tables after abilities and `set_held_slot`.
        if configuration_tags
            .is_some_and(|sent| !std::sync::Arc::ptr_eq(&sent, &self.global.data.tag_frames))
        {
            self.links
                .send_frames(id, &self.global.data.tag_frames.play);
        }
        crate::recipe_book::send_update_recipes(&mut self.links, id, &recipe_book.source);
        // 官方在能力包之后、传送之前发权限事件和命令树。
        //
        // Official sends the permission event and the command tree after abilities and before the teleport.
        crate::command::send_join_session(self, id, permission_level, uuid, &name);
        // 官方 `ServerRecipeBook.sendInitialRecipeBook`，紧跟在命令树后面。
        // Official `ServerRecipeBook.sendInitialRecipeBook`, right after the command tree.
        crate::recipe_book::send_initial(&mut self.links, id, &recipe_book);

        // `PrepareSpawnTask`：区块就绪时直接算精确落点并发 `player_position`；
        // 没就绪只放一个临时位置，挂上官方 `PlayerSpawnFinder` 状态机等 `SPAWN_SEARCH`
        // 票加载完由 `finish_pending` 补发位置包。
        // `PrepareSpawnTask`: compute the exact landing and send
        // `player_position` when chunks are ready; otherwise use a temporary
        // position and keep the `PlayerSpawnFinder` state until `SPAWN_SEARCH`
        // delivers the candidate chunk.
        let (position, pending_finder) = if let Some(exit) = bed_exit {
            (exit, None)
        } else if let Some(data) = restored.filter(|data| !data.unread.position) {
            // 预加载按方块选区块，入场时仍用存档的完整坐标。
            // Only chunk selection uses a block position. Joining uses the exact saved coordinates.
            let [x, y, z] = data.position;
            let position = if data.position.iter().all(|value| value.is_finite()) {
                Vec3::new(x, y, z)
            } else {
                Vec3::new(
                    f64::from(spawn.pos.x) + 0.5,
                    f64::from(spawn.pos.y),
                    f64::from(spawn.pos.z) + 0.5,
                )
            };
            (position, None)
        } else {
            match crate::spawn_landing::start_world_spawn(self, true) {
                Ok(landing) => (landing.position, None),
                Err(finder) => (temporary_position(self), Some(finder)),
            }
        };
        // 官方 `PlayerList.placeNewPlayer` 的那一行。新世界的出生点还没定好时是临时位置。
        // The line from vanilla `PlayerList.placeNewPlayer`; a provisional position while the
        // landing in a new world is still being searched.
        info!(
            "{name}[{address}] logged in with entity id {} at ({:?}, {:?}, {:?})",
            id.0, position.x, position.y, position.z
        );
        let mut player = Player::new(id, uuid, name, game_mode, client, position);
        player.sync.flying = abilities.flying;
        player.profile_properties = properties;
        player.dim = self.dim;
        player.experience = experience;
        player.permission_level = permission_level;
        player.is_op = is_op;
        player.inbox = inbox;
        player.recipe_book = recipe_book;
        player.yaw = spawn.yaw;
        player.pitch = spawn.pitch;
        if let Some(finder) = pending_finder {
            player.spawn_pending = Some(crate::spawn_landing::PendingLanding::join(finder));
        } else {
            movement::teleport(
                &mut player,
                &mut self.links,
                &mut self.player_grid,
                self.tick,
                position,
            );
        }
        self.insert_player(player);
    }

    /// 进服第 6 步：只有服务端会告诉客户端自己的皮肤外层、主手和触及距离。
    pub(crate) fn send_own_entity_data(&mut self, id: PlayerId) {
        let Some(player) = self.players.get(&id) else {
            return;
        };
        let items = [
            EntityData::MainHand(player.client.main_hand),
            EntityData::ModelCustomisation(player.client.model_customisation),
        ];
        self.links.send(
            id,
            &SetEntityData {
                entity_id: id.0,
                items: &items,
            },
        );
        // 进服第 6 步同时把全量可同步属性发给玩家自己。
        // Step 6 also sends the full syncable attributes to the player.
        crate::player_attributes::send_full_to_self(self, id);
    }

    /// 玩家收到进服状态后，按当前位置初始化区块视野。
    ///
    /// Initialize the player's chunk view after synchronizing the join state.
    pub(crate) fn start_loading_chunks(&mut self, id: PlayerId) {
        let now = self.profiler.now();
        if let Some(player) = self.players.get_mut(&id) {
            player.chunks.sender.set_now(now);
            chunk_tracking::update_player_view(
                player,
                &mut self.links,
                &mut self.chunk_observers,
                &mut self.chunk_cache,
                self.view_distance,
            );
        }
    }

    /// `PlayerList.sendLevelInfo` 里 Bamboo 有的那几包：边界、时间、出生点、下雨、开始加载区块。
    /// 进服和换维度共用。
    ///
    /// The packets of `PlayerList.sendLevelInfo` Bamboo has: border, time,
    /// spawn, rain and chunk loading start. Shared by joining and changing
    /// dimension.
    pub(crate) fn send_level_info(&mut self, id: PlayerId) {
        // `PlayerList.sendLevelInfo` 发的是 `level.getRespawnData()`：按边界调整过的出生点。
        // `PlayerList.sendLevelInfo` sends `level.getRespawnData()`, the border-adjusted spawn.
        let world_spawn = self.effective_spawn();
        let (time, weather) = (self.global.time, self.global.weather);
        let border = &self.global.world_border;
        self.links.send(
            id,
            &InitializeBorder {
                center_x: border.center_x(),
                center_z: border.center_z(),
                old_size: border.size(),
                new_size: border.lerp_target(),
                lerp_time: border.lerp_time(),
                absolute_max_size: border.absolute_max_size(),
                warning_blocks: border.warning_blocks(),
                warning_time: border.warning_time(),
            },
        );
        self.send_time(id, time);
        self.links.send(
            id,
            &SetDefaultSpawnPosition {
                dimension: world_spawn.dim.key(),
                pos: world_spawn.pos,
                yaw: world_spawn.yaw,
                pitch: world_spawn.pitch,
            },
        );
        // 官方 `PlayerList.sendLevelInfo` 按 `Level.isRaining()`（渐变雨强 > 0.2）判断，
        // 两个强度包带的是当前强度，不是固定的 0 或 1。
        if weather.is_raining() {
            self.links.send(
                id,
                &GameEvent {
                    event: GameEvent::START_RAINING,
                    param: 0.0,
                },
            );
            self.links.send(
                id,
                &GameEvent {
                    event: GameEvent::RAIN_LEVEL_CHANGE,
                    param: weather.rain_level,
                },
            );
            self.links.send(
                id,
                &GameEvent {
                    event: GameEvent::THUNDER_LEVEL_CHANGE,
                    param: weather.rain_level * weather.thunder_level,
                },
            );
        }
        // 客户端收不到它就永远停在加载画面。
        self.links.send(
            id,
            &GameEvent {
                event: GameEvent::LEVEL_CHUNKS_LOAD_START,
                param: 0.0,
            },
        );
        self.send_ticking_state(id);
    }

    /// 进服、重生和换维度在开始加载区块后同步服务器节拍。
    /// Synchronize the server clock after the chunk loading event on level entry.
    pub(crate) fn send_ticking_state(&mut self, id: PlayerId) {
        self.links.send(id, &self.global.ticking.state);
        self.links.send(id, &self.global.ticking.step);
    }

    /// 把指定注册表 ID 的时钟发给所有人：官方 `ServerClockManager.modifyClock`
    /// 只带被改的那一个时钟。
    ///
    /// Broadcasts one clock by registry id: official `ServerClockManager.modifyClock`
    /// sends only the clock that changed.
    pub(crate) fn broadcast_clock(
        &mut self,
        time: GameTime,
        clock_id: i32,
        clock: Clock,
        advance_time: bool,
    ) {
        let state = clock_state(clock_id, clock, advance_time);
        self.links.broadcast(&crate::links::encode_frames(&SetTime {
            game_time: time.0,
            clocks: &[state],
        }));
    }

    /// 官方 `ServerClockManager.createFullSyncPacket`：进服和 `advance_time` 改变时
    /// 发全部时钟。
    ///
    /// Official `ServerClockManager.createFullSyncPacket`: send every clock on
    /// join and whenever `advance_time` changes.
    pub(crate) fn broadcast_all_clocks(
        &mut self,
        time: GameTime,
        clocks: impl Iterator<Item = Clock>,
        advance_time: bool,
    ) {
        let states = clock_states(clocks, advance_time);
        self.links.broadcast(&crate::links::encode_frames(&SetTime {
            game_time: time.0,
            clocks: &states,
        }));
    }

    /// 官方 `forceGameTimeSynchronization`：每 20 刻只发游戏时间，时钟表为空。
    ///
    /// Official `forceGameTimeSynchronization`: every 20 ticks, send only the
    /// game time with an empty clock map.
    pub(crate) fn broadcast_game_time(&mut self, time: GameTime) {
        self.links.broadcast(&crate::links::encode_frames(&SetTime {
            game_time: time.0,
            clocks: &[],
        }));
    }

    pub(crate) fn send_time(&mut self, id: PlayerId, time: GameTime) {
        let states = clock_states(
            self.global.clocks().map(|(_, clock)| clock),
            self.global.time_advances(),
        );
        self.links.send(
            id,
            &SetTime {
                game_time: time.0,
                clocks: &states,
            },
        );
    }

    /// 连接层报来的对端 IP。
    pub(crate) fn peer_ip(&self, id: PlayerId) -> Option<&str> {
        self.peer_ips.get(&id).map(String::as_str)
    }

    /// 登录包里的玩家上限。
    ///
    /// The player cap written into the login packet.
    pub(crate) fn max_players(&self) -> i32 {
        self.max_players
    }
}

fn clock_states(
    clocks: impl Iterator<Item = Clock>,
    advance_time: bool,
) -> Vec<mc_bamboo_protocol::packet::play::ClockState> {
    clocks
        .enumerate()
        .map(|(id, clock)| clock_state(id as i32, clock, advance_time))
        .collect()
}

/// 官方 `ClockInstance.packNetworkState` 的一项。
///
/// One entry of official `ClockInstance.packNetworkState`.
fn clock_state(
    clock_id: i32,
    clock: Clock,
    advance_time: bool,
) -> mc_bamboo_protocol::packet::play::ClockState {
    mc_bamboo_protocol::packet::play::ClockState {
        clock: clock_id,
        ticks: clock.total_ticks,
        partial: clock.partial_tick,
        rate: clock.network_rate(advance_time),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 主世界的事实表给出的数和现在写死的常量一样，岛把它透给方块层。
    #[test]
    fn overworld_facts_match_the_constants_in_use() {
        let facts = DimensionFacts::of(DimId::Overworld);
        assert_eq!(facts.min_y, mc_bamboo_world::MIN_Y);
        assert_eq!(facts.height, mc_bamboo_world::WORLD_HEIGHT);
        assert_eq!(
            facts.type_id,
            mc_bamboo_data::registries::dimension_type::OVERWORLD
        );
        assert_eq!(facts.default_clock_id(), Some(world_clock::OVERWORLD));
        assert_eq!(
            facts.infiniburn,
            mc_bamboo_data::tags::block_tags::INFINIBURN_OVERWORLD.name
        );
        assert_eq!(
            facts.sea_level,
            crate::spawn_landing::noise_sea_level(crate::world_options::LevelType::Normal)
        );

        let mut region = Region::new(2, 20, false);
        assert_eq!(region.dim, DimId::Overworld);
        assert!(std::ptr::eq(region.facts, facts));
        let (level, _, _) = region.split_level(false);
        assert!(std::ptr::eq(
            mc_bamboo_blocks::Level::dimension(&level),
            facts
        ));
    }

    #[test]
    fn tick_clock_measures_elapsed_ticks() {
        let mut region = Region::new(2, 20, false);
        let start = region.tick;

        for _ in 0..21 {
            region.advance_tick();
        }

        assert_eq!(region.tick.since(start), 21);
        assert_eq!(start.since(region.tick), 0);
    }

    #[test]
    fn a_scheduled_tick_runs_on_its_own_tick() {
        let mut region = Region::new(2, 20, false);
        let start = region.tick;
        let at = start.plus(5);

        for _ in 0..4 {
            region.advance_tick();
            assert!(!region.tick.reached(at));
        }
        region.advance_tick();
        assert!(region.tick.reached(at));
    }

    /// 生物的平移脚本：几头牛随机在「现在」记下受伤、卡住检查和重算时刻，
    /// 每刻观测距这三个时刻过了几刻。`shift` 给出时第 `mid` 刻后按 `parts`
    /// 平移岛的时钟。
    ///
    /// Mob rebase script: a few cows randomly stamp their damage, stuck-check
    /// and recompute times at "now"; each tick observes how long ago each was.
    fn mob_script(seed: u64, base: i64, shift: Option<(i64, i64, ClockParts)>) -> Vec<[i64; 18]> {
        use mc_bamboo_blocks::entity::Entity;
        use mc_bamboo_core::Vec3;

        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut region = Region::new(2, 20, false);
        region.start_clock(crate::global::GameTime(base));
        let cows: Vec<_> = (0..3)
            .map(|i| {
                let mut cow = Entity::cow(Vec3::new(f64::from(i) * 4.0, -60.0, 0.0));
                let now = region.tick.game_time();
                let mob = cow.kind.mob_mut().expect("cow is a mob");
                mob.last_damage_stamp = now;
                mob.navigation.last_timeout_check = now;
                mob.navigation.time_last_recompute = now;
                // 降频的三个时刻也是岛时钟的绝对刻号，拆岛平移要跟着走。
                mob.throttle.last_decision = now;
                mob.throttle.last_active = now;
                mob.throttle.awake_until = now;
                region.entities.spawn(cow)
            })
            .collect();
        let mut out = Vec::new();
        for step in 1..=150_i64 {
            region.advance_tick();
            let now = region.tick.game_time();
            let mut row = [0; 18];
            for (i, &uid) in cows.iter().enumerate() {
                let roll = next();
                let seen = region.entities.with_mut(uid, |cow| {
                    let mob = cow.kind.mob_mut().expect("cow is a mob");
                    match roll % 7 {
                        0 => mob.last_damage_stamp = now,
                        1 => mob.navigation.last_timeout_check = now,
                        2 => mob.navigation.time_last_recompute = now,
                        _ => {}
                    }
                    [
                        now - mob.last_damage_stamp,
                        now - mob.navigation.last_timeout_check,
                        now - mob.navigation.time_last_recompute,
                        now - mob.throttle.last_decision,
                        now - mob.throttle.last_active,
                        now - mob.throttle.awake_until,
                    ]
                });
                row[i * 6..i * 6 + 6].copy_from_slice(&seen.expect("cow is stored"));
            }
            out.push(row);
            if let Some((mid, delta, parts)) = shift
                && step == mid
            {
                region.rebase_clock_parts(delta, parts);
            }
        }
        out
    }

    /// 岛合并平移时钟后，生物记着的绝对时刻跟着平移；漏掉生物会被发现。
    ///
    /// After a clock rebase, mob time stamps move along; leaving mobs out is caught.
    #[test]
    fn mob_time_stamps_follow_a_clock_rebase() {
        let mut caught = false;
        for seed in 1..=8_u64 {
            let base = 1_000 + (seed as i64) * 37;
            let delta = 5_000 + (seed as i64) * 11;
            let apart = mob_script(seed, base + delta, None);
            assert_eq!(
                mob_script(seed, base, Some((70, delta, ClockParts::ALL))),
                apart,
                "seed {seed}"
            );
            let broken = ClockParts {
                entities: false,
                ..ClockParts::ALL
            };
            caught |= mob_script(seed, base, Some((70, delta, broken))) != apart;
        }
        assert!(caught, "leaving mobs out of the rebase went unnoticed");
    }

    /// 初始属性同步照官方 `AttributeMap.getSyncableAttributes()`：只发基础值偏离缺省
    /// 或带修饰符的可同步属性（纯生存空包、创造含两项触及距离、改基础值或挂药水后只发
    /// 对应可同步属性，不发非同步属性）。
    #[test]
    fn full_attribute_sync_uses_the_real_table() {
        use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::registries::{attribute, mob_effect};
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
        use uuid::Uuid;

        fn varint(buf: &[u8], at: &mut usize) -> i32 {
            let mut value = 0i32;
            let mut shift = 0;
            loop {
                let byte = buf[*at];
                *at += 1;
                value |= i32::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return value;
                }
                shift += 7;
            }
        }

        // 1. 纯生存缺省状态无实例化属性，不发空包（与官方重生 / 进服一致）。
        let mut plain = crate::player::Player::new(
            crate::inbound::PlayerId(1),
            Uuid::nil(),
            "T".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        assert!(crate::player_attributes::full_frames(&plain).is_none());

        // 2. 创造模式发两项触及距离，另加改过基础值的 MAX_HEALTH 与速度药水、
        //    以及非同步的 ATTACK_DAMAGE（不应出现）。
        plain.game_mode = GameMode::Creative;
        plain
            .attributes
            .instance(attribute::MAX_HEALTH)
            .unwrap()
            .base = 26.0;
        plain
            .attributes
            .instance(attribute::ATTACK_DAMAGE)
            .unwrap()
            .base = 5.0;
        plain
            .effects
            .add(EffectInstance::with_amplifier(mob_effect::SPEED, 200, 0));
        crate::player_attributes::rebuild_player(&mut plain, false);

        let frames = crate::player_attributes::full_frames(&plain).expect("non-empty frames");
        let body = crate::world::tests::body_of(frames);
        let mut at = 0;
        assert_eq!(varint(&body, &mut at), 1, "entity_id");
        let count = varint(&body, &mut at);
        assert_eq!(
            count, 4,
            "block/entity reach + modified MAX_HEALTH + speed MOVEMENT_SPEED"
        );
        let mut ids = Vec::new();
        for _ in 0..count {
            let attribute_id = varint(&body, &mut at);
            let base = f64::from_be_bytes(body[at..at + 8].try_into().unwrap());
            at += 8;
            let modifiers = varint(&body, &mut at);
            for _ in 0..modifiers {
                let len = varint(&body, &mut at) as usize;
                at += len + 8;
                let _op = varint(&body, &mut at);
            }
            assert_eq!(base, plain.attributes.base(attribute_id), "base");
            ids.push(attribute_id);
        }
        assert_eq!(at, body.len(), "no trailing bytes");
        assert!(ids.contains(&attribute::BLOCK_INTERACTION_RANGE));
        assert!(ids.contains(&attribute::ENTITY_INTERACTION_RANGE));
        assert!(ids.contains(&attribute::MAX_HEALTH));
        assert!(ids.contains(&attribute::MOVEMENT_SPEED));
        assert!(!ids.contains(&attribute::ATTACK_DAMAGE));
        assert!(
            ids.iter()
                .all(|id| mc_bamboo_data::is_client_syncable_attribute(*id)),
            "only client-syncable attributes"
        );
    }
}
