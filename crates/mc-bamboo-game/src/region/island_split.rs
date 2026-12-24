//! 岛的拆合（岛的实施计划第 6 节第 9 步、3.3 节）：把一个岛按区块集合和玩家集合整批
//! 拆成两个，或者把两个岛整批合成一个。还不在运行时调用，第 10 步由分区器驱动。
//!
//! 每一类按位置或按玩家存的数据怎么分、怎么并、要不要平移时间，逐类写在计划 3.3 的
//! 「岛上每一类数据的拆合」表里；这里的 [`IslandPart`] 和那张表一一对应。拆的时候
//! 新的 `Region` 用结构体字面量逐个字段给出、合的时候把被吸收方逐个字段解构，
//! 以后给 `Region` 加字段而忘了在这里决定怎么拆合，编译就不过。
//!
//! 两条前提（调用方保证，这里断言）：两部分的已加载区块切比雪夫距离至少 3（实体 tick
//! 要看半径 2 的邻居都已交付；分区器给的间隔至少 8 个区块），以及视野不跨岛（计划
//! 4.2：实体的观察者、玩家的观察者都和它在同一个岛）。
//!
//! Island split and merge (island plan, section 6 step 9 and 3.3): split one
//! island into two by a chunk set and a player set, or merge two into one, in
//! batches. Not called at run time yet; step 10 drives it from the
//! partitioner. Each class of positional or per-player state is listed in the
//! plan's 3.3 table and matches [`IslandPart`] here. The split builds the new
//! `Region` with a struct literal and the merge destructures the absorbed one
//! field by field, so a new field without a split/merge decision does not
//! compile. Preconditions (asserted): the two parts' loaded chunks are at
//! least 3 apart, and no view crosses islands (plan 4.2).

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
};

use mc_bamboo_blocks::{LevelRandom, entity::Entities};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_loot::RandomSequences;
use mc_bamboo_world::store::ChunkStore;

#[cfg(test)]
use super::ClockParts;
use super::{Region, column::NotReady};
use crate::{
    chunk_encoding::ChunkCache, inbound::PlayerId, interaction::BlockChanges,
    island_partition::SectionPos,
};

/// 两部分的已加载区块之间至少要隔开的切比雪夫距离：方块逻辑看半径 1、实体看半径 2 的
/// 邻居是否都已交付（`TickLevels`），邻域不能跨两部分。
///
/// The minimum Chebyshev distance between the two parts' loaded chunks:
/// entity ticking looks at radius 2, so no neighbourhood may span both parts.
pub(crate) const ISLAND_GAP: i32 = 3;

/// 新岛的四个随机源（岛的实施计划第 2 节第 15 行、6.2）。拆的时候由调用方给出，运行时
/// 用 [`IslandRandom::derive`]：只由（世界种子，岛的起源 section，建岛时的全局游戏时间）
/// 派生（计划 3.3「岛的随机源」第 1 条）。合并时吸收方留自己的，被吸收方的丢掉。
/// `/random` 和 `/loot` 的按名序列不在岛上，在主控（同一节第 2 条）。
///
/// The new island's four random sources (plan section 2 row 15, 6.2). The
/// caller supplies them on a split; at run time [`IslandRandom::derive`] takes
/// them from (world seed, the island's origin section, the global game time
/// at creation) only (plan 3.3 item 1). A merge keeps the absorber's and
/// drops the absorbed island's. The named sequences of `/random` and `/loot`
/// live on the master (item 2).
pub(crate) struct IslandRandom {
    /// 官方 `Level.random` 和 `randValue`。
    pub(crate) random: LevelRandom,
    /// 官方 `Level.soundSeedGenerator`。
    pub(crate) sound_seed_generator: LevelRandom,
    /// 战利品表的 `random_sequence`。
    pub(crate) loot_sequences: RandomSequences,
    /// 实体种子源的种子：这个岛上生成的实体从 `JavaRandom::new(这个数)` 依次取种子
    /// （`EntityStore::set_entity_seeds`）。
    ///
    /// The seed of the entity seed source: entities spawned on this island draw
    /// their seeds from `JavaRandom::new(this)` in turn.
    pub(crate) entity_seeds: i64,
}

impl IslandRandom {
    /// 只由（`base`，岛的起源 section，建岛时的全局游戏时间 `time`）派生，和拆合的先后、
    /// 原岛的随机状态都无关。加上建岛时刻是因为同一块地方拆出来、合回去、再拆出来时
    /// 起源 section 相同：只看起源的话新岛会把上一次那串随机数从头重放一遍，实体的种子
    /// 重复，牛的 UUID（取自实体自己的随机源）就和上一次那头撞上，`/summon` 和刷怪蛋失败。
    /// 同一游戏时间内重复建岛时，主控给 base 加盐。战利品的按名序列沿用
    /// 原来的世界种子，`salt` 换成派生值（总设计稿 6.6「按世界种子、序列名、region 起源
    /// section 派生」）。
    ///
    /// Derived from (`base`, origin section, global game time `time` at
    /// creation) only, independent of the split and merge history and of the
    /// parent's random state. The creation time is included because the same
    /// area split off, merged back and split off again has the same origin:
    /// without it the new island would replay the previous run of numbers,
    /// repeating entity seeds and so cow UUIDs (taken from the entity's own
    /// random), making `/summon` and spawn eggs fail. The master salts the base when the same origin is reused at the same game time.
    pub(crate) fn derive(base: i64, origin: SectionPos, time: i64, loot_world_seed: i64) -> Self {
        let stream = |index: u64| -> i64 {
            let key = (u64::from(origin.x as u32) << 32) | u64::from(origin.z as u32);
            splitmix(
                splitmix(base as u64 ^ index.wrapping_mul(0xA24B_AED4_963E_E407))
                    ^ key
                    ^ splitmix(time as u64),
            ) as i64
        };
        let sequences = |world_seed: i64, index: u64| {
            let mut sequences = RandomSequences::new(world_seed);
            sequences.set_seed_defaults(stream(index) as i32, true, true);
            sequences
        };
        Self {
            random: LevelRandom::new(stream(1)),
            sound_seed_generator: LevelRandom::new(stream(2)),
            loot_sequences: sequences(loot_world_seed, 3),
            entity_seeds: stream(4),
        }
    }
}

/// 一个岛「只属于它自己」、不跟着区块或玩家走的东西：四个随机源现在的状态和它的剖析器。
/// 平常的合并留吸收方的、丢被吸收方的；主控把全部岛临时拼成一个执行命令时（计划 4.5）
/// 把每个被并进来的岛的这一份存着，拆回去时原样换上，别的岛的命令不会推进它的随机源。
/// 红石缓存和区块包缓存不在这里：拼着的时候它们收不到失效通知，只能清空。
///
/// What belongs to one island alone and follows neither chunks nor players:
/// the state of its four random sources and its profiler. A normal merge
/// keeps the absorber's and drops the absorbed island's; when the master
/// temporarily joins every island into one to run a command (plan 4.5) it
/// keeps each absorbed island's and puts it back on the split, so another
/// island's command never advances its random sources. The redstone cache
/// and the chunk packet cache are not here: they would miss invalidations
/// while joined and can only be cleared.
pub(crate) struct IslandIdentity {
    pub(crate) plugins: Option<Box<crate::plugin::IslandPlugins>>,
    random: LevelRandom,
    sound_seed_generator: LevelRandom,
    loot_sequences: RandomSequences,
    entity_seeds: mc_bamboo_blocks::entity::JavaRandom,
    profiler: crate::profiler::Profiler,
}

/// SplitMix64 的一步，把相近的输入搅开。
fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 拆分时要按位置或按玩家分走的每一类数据（计划 3.3 的表）。正式路径一类不落；
/// 测试用 [`Region::split_off_island_parts`] 故意漏掉一类，确认核对能报出来。
///
/// Every class of state a split moves by position or by player (plan 3.3).
/// Production moves all of them; tests skip one on purpose to make sure the
/// ownership check reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IslandPart {
    /// 区块表：方块、两层光照、版本号、原样起点、已加载登记、存盘改动集合。
    Chunks,
    /// POI 段表：按 `SectionPos` 索引的段、按区块分脏、已装载登记。
    Poi,
    /// 每区块的 tick 档位和三个 tick 集合、待交出的成员变化。
    TickLevels,
    /// 计划刻（主队列、搁置表、活塞记录、每区块标记）。
    BlockTicks,
    /// 方块事件队列。
    BlockEvents,
    /// 方块实体和它们的运行顺序、睡眠日程、关注表。
    BlockEntities,
    /// 红石记忆（比较器、书架、唱片机、合成器、讲台页码、火把记录）。
    Redstone,
    /// 容器内容。
    Containers,
    /// 方块实体从物品带来的组件。
    BlockItems,
    /// 命令方块里的命令。
    CommandBlocks,
    /// 讲台上的书。
    Books,
    /// 实体表。
    Entities,
    /// 实体表里还没交给同步层的生成快照（这一刻同步之后才生成的实体，下一刻按它建
    /// 跟踪状态）。跟着实体走。
    SpawnSnapshots,
    /// 实体表里离场生物留下、还没交给同步层的事件（实体行已经离表）。按生物离场时
    /// 所在的区块走。
    DepartedMobEvents,
    /// 实体和玩家的配对。
    EntityTracking,
    /// 上层内容的待存标记。
    Dirty,
    /// 还没广播的光照变化。
    LightChanges,
    /// 还没广播的方块变化。
    BlockChanges,
    /// 区块包缓存（拆走的部分在原岛丢掉，新岛从空的开始）。
    ChunkCache,
    /// 玩家表。
    Players,
    /// 玩家网格。
    PlayerGrid,
    /// 出站链路和缓冲。
    Links,
    /// 打开的菜单。
    Menus,
    /// 讲台视图和待发格子。
    LecternViews,
    /// 对端 IP。
    PeerIps,
    /// 最后操作时刻。
    LastAction,
}

impl IslandPart {
    /// 全部类别，测试逐类改坏用。
    #[cfg(test)]
    pub(crate) const ALL: [Self; 26] = [
        Self::Chunks,
        Self::Poi,
        Self::TickLevels,
        Self::BlockTicks,
        Self::BlockEvents,
        Self::BlockEntities,
        Self::Redstone,
        Self::Containers,
        Self::BlockItems,
        Self::CommandBlocks,
        Self::Books,
        Self::Entities,
        Self::SpawnSnapshots,
        Self::DepartedMobEvents,
        Self::EntityTracking,
        Self::Dirty,
        Self::LightChanges,
        Self::BlockChanges,
        Self::ChunkCache,
        Self::Players,
        Self::PlayerGrid,
        Self::Links,
        Self::Menus,
        Self::LecternViews,
        Self::PeerIps,
        Self::LastAction,
    ];
}

/// 按键把一张表分成两份：`moves` 为真的搬出去。一遍扫完，和要搬多少无关。
fn split_map<K: Ord, V>(table: &mut BTreeMap<K, V>, moves: impl Fn(&K) -> bool) -> BTreeMap<K, V> {
    let (moved, kept) = std::mem::take(table)
        .into_iter()
        .partition(|(key, _)| moves(key));
    *table = kept;
    moved
}

/// 按区块把一张以区块为键的表分成两份：要搬的区块比表里的条目少时逐个取，否则扫一遍。
/// 两种做法结果相同。
///
/// Split a chunk-keyed table: take the moved chunks one by one when there
/// are fewer of them than entries, otherwise scan once. Same result.
fn split_chunk_map<V>(
    table: &mut BTreeMap<ChunkPos, V>,
    chunks: &BTreeSet<ChunkPos>,
) -> BTreeMap<ChunkPos, V> {
    if chunks.len() < table.len() {
        chunks
            .iter()
            .filter_map(|pos| Some((*pos, table.remove(pos)?)))
            .collect()
    } else {
        split_map(table, |pos| chunks.contains(pos))
    }
}

/// 按玩家把一张表分成两份。玩家只有几个，逐个取。
fn split_players<V>(
    table: &mut BTreeMap<PlayerId, V>,
    players: &BTreeSet<PlayerId>,
) -> BTreeMap<PlayerId, V> {
    players
        .iter()
        .filter_map(|id| Some((*id, table.remove(id)?)))
        .collect()
}

/// 断言 `moved` 里的已加载区块和 `stays` 里的已加载区块切比雪夫距离至少 [`ISLAND_GAP`]。
fn assert_gap(
    moved: impl IntoIterator<Item = ChunkPos>,
    is_moved: impl Fn(ChunkPos) -> bool,
    stays: impl Fn(ChunkPos) -> bool,
) {
    let reach = ISLAND_GAP - 1;
    for pos in moved {
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let near = ChunkPos::new(pos.x.saturating_add(dx), pos.z.saturating_add(dz));
                assert!(
                    !stays(near) || is_moved(near),
                    "岛的两部分靠得太近：{pos:?} 和 {near:?} 都已加载（要隔开至少 {ISLAND_GAP} 个区块）"
                );
            }
        }
    }
}

impl Region {
    /// 按 [`IslandRandom::derive`] 派生新岛的随机源：建岛时刻取这个岛的全局快照里的
    /// 游戏时间（主控每刻发布，所有岛相同），战利品序列沿用这个岛的世界种子。
    ///
    /// Derive a new island's random sources: the creation time is the game time
    /// in this island's global snapshot (published by the master every tick,
    /// the same on every island); the loot sequences keep this island's world seed.
    pub(crate) fn derive_island_random(&self, base: i64, origin: SectionPos) -> IslandRandom {
        IslandRandom::derive(
            base,
            origin,
            self.global.time.0,
            self.loot_sequences.world_seed(),
        )
    }

    /// 换上一份新的四个随机源（空着的岛被当作新岛接手一块时，计划 3.3「岛的随机源」
    /// 第 1 条：新岛的随机源只由世界种子和它的起源 section 派生）。
    ///
    /// Install a fresh set of the four random sources (an empty island taking
    /// over a part as a new island, plan 3.3 item 1: a new island's sources come
    /// from the world seed and its origin section only).
    pub(crate) fn replace_random(&mut self, random: IslandRandom) {
        let IslandRandom {
            random,
            sound_seed_generator,
            loot_sequences,
            entity_seeds,
        } = random;
        self.random = random;
        self.sound_seed_generator = sound_seed_generator;
        self.loot_sequences = loot_sequences;
        self.entities.set_entity_seeds(entity_seeds);
    }

    /// 岛拆分：把位置落在 `chunks` 里的一切和 `players` 的一切整批拆出去，造出新岛的
    /// `Region`。`chunks` 是新岛拥有的全部区块位置（已加载的、还在信箱里的都算）；
    /// 两边时钟相同，不平移。只在 tick 边界调用，前提不满足时返回 [`NotReady`]、岛不变。
    ///
    /// 新岛照抄原岛的时钟、全局快照、配置和区块包模板；红石缓存、单元划分、剖析器
    /// 从空的开始（缓存和统计，丢掉只损失命中）；管理名单的本刻改动留在原岛
    /// （它们是全局的，由主控在交回时取走）。随机源由调用方给（[`IslandRandom`]）。
    ///
    /// Island split: move everything positioned in `chunks` and everything of
    /// `players` into a new island's `Region` in one batch. `chunks` is every
    /// chunk position the new island owns, loaded or still in the mailbox. Both
    /// clocks are equal, so nothing shifts. Tick boundary only; otherwise
    /// [`NotReady`] with the island untouched. The new island copies the clock,
    /// the global snapshot, configuration and the chunk template; the redstone
    /// cache, unit partitioning and profiler start empty; this tick's admin
    /// list changes stay. The caller supplies the random sources.
    pub(crate) fn split_off_island(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        players: &BTreeSet<PlayerId>,
        random: IslandRandom,
    ) -> Result<Region, NotReady> {
        self.split_off_island_parts(chunks, players, random, None)
    }

    /// 同 [`Self::split_off_island`]；`skip` 给出时故意不搬那一类（只给改坏确认用）。
    ///
    /// Like [`Self::split_off_island`]; `skip` leaves one class behind on
    /// purpose (break-it checks only).
    pub(crate) fn split_off_island_parts(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        players: &BTreeSet<PlayerId>,
        random: IslandRandom,
        skip: Option<IslandPart>,
    ) -> Result<Region, NotReady> {
        self.split_island::<false>(chunks, players, random, skip)
    }

    /// 命令造成的跨岛移动在拆分时先解除跨边配对。
    /// A command-induced split removes cross-cut pairings before moving entities.
    pub(crate) fn split_island<const AFTER_COMMAND: bool>(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        players: &BTreeSet<PlayerId>,
        random: IslandRandom,
        skip: Option<IslandPart>,
    ) -> Result<Region, NotReady> {
        assert!(self.chunks.is_loaded_mode(), "只有已加载模式能拆岛");
        if !self.ready_to_split_island() {
            return Err(NotReady);
        }
        let store = &self.chunks;
        // 查邻居用的一份散列集合：要搬的每个区块问 24 个邻居，有序集合每问一次要比十几次。
        // A hash set for the neighbour queries: 24 per moved chunk, each a dozen
        // comparisons in the ordered set.
        let moving: std::collections::HashSet<
            ChunkPos,
            mc_bamboo_world::ticket::ChunkHasherBuilder,
        > = chunks.iter().copied().collect();
        assert_gap(
            chunks.iter().copied().filter(|&pos| store.is_loaded(pos)),
            |pos| moving.contains(&pos),
            |pos| store.is_loaded(pos),
        );
        // 玩家骑手和载具是不可分的一组：整棵骑乘树跟着骑手走。分区器拆岛时
        // `island_runtime::split_ready` 在树跨着切口时推迟，到这里两边一致；借岛的
        // 命令拆回去（`/tp` 一个有人骑着的载具到别的岛）和搬落到别处的实体时，载具
        // 可能已经在切口另一侧：先把这些树的行取出来，实体拆完以后放到骑手那一边，
        // 之后由 `relocate_players` 连人带树搬到脚下的岛。只装一名玩家的跨岛小岛
        // （`chunks` 为空）不用：调用方随后直接把整棵树搬进这个小岛。
        // A player rider and the vehicle are one group: the whole riding tree
        // follows the rider. The partitioner's splits are postponed by
        // `island_runtime::split_ready` while a tree straddles the cut, so the
        // sides agree there; splitting a borrowed command back (`/tp` of a
        // ridden vehicle to another island) or moving stray entities can find
        // the vehicle across the cut already. Those trees' rows are taken out
        // and put on the rider's side once the entities are split, and
        // `relocate_players` later moves rider and tree to the island
        // underfoot. A one-player carrier (empty `chunks`) needs none of this:
        // the caller moves the whole tree into it right after.
        let carried = if chunks.is_empty() {
            Vec::new()
        } else {
            self.take_cut_riding_trees(chunks, players)
        };
        for id in players {
            assert!(
                self.players.contains_key(id),
                "要搬的玩家 {id:?} 不在这个岛上"
            );
        }
        // 视野不跨岛：搬走的玩家只被搬走的玩家看见，留下的只被留下的看见。
        debug_assert!(self.players.iter().all(|(id, player)| {
            if players.contains(id) {
                player.sync.seen_by().is_subset(players)
            } else {
                player.sync.seen_by().is_disjoint(players)
            }
        }));
        let moves = |part: IslandPart| skip != Some(part);
        let inside = |pos: &BlockPos| chunks.contains(&pos.chunk());
        lap("checks");

        // 前提都检查过了，下面每一步都不会失败。
        let new_chunks = if moves(IslandPart::Chunks) {
            self.chunks
                .split_off(chunks)
                .unwrap_or_else(|_| unreachable!("前提已经检查过"))
        } else {
            ChunkStore::loaded_for(self.facts)
        };
        lap("Chunks");
        let poi = if moves(IslandPart::Poi) {
            self.poi.split_off(chunks)
        } else {
            mc_bamboo_world::poi::PoiStore::with_height(self.poi.height())
        };
        lap("Poi");
        let mut tick_levels = if moves(IslandPart::TickLevels) {
            self.tick_levels.split_off(chunks)
        } else {
            crate::tick_levels::TickLevels::new(self.tick_levels.enabled())
        };
        lap("TickLevels");
        let block_ticks = if moves(IslandPart::BlockTicks) {
            self.block_ticks.split_off_island(chunks)
        } else {
            self.block_ticks.split_off_island(&BTreeSet::new())
        };
        lap("BlockTicks");
        let block_events = if moves(IslandPart::BlockEvents) {
            self.block_events.split_off(chunks)
        } else {
            self.block_events.split_off(&BTreeSet::new())
        };
        lap("BlockEvents");
        let game_event_listeners = self.game_event_listeners.split_off(chunks);
        debug_assert!(
            game_event_listeners.check_invariants(chunks).is_ok(),
            "拆出去的游戏事件监听者行必须都落在新岛的区块里"
        );
        let block_entities = self
            .block_entities
            .split_off_island(if moves(IslandPart::BlockEntities) {
                chunks
            } else {
                const { &BTreeSet::new() }
            })
            .unwrap_or_else(|_| unreachable!("前提已经检查过"));
        lap("BlockEntities");
        let redstone = if moves(IslandPart::Redstone) {
            self.redstone.split_off(chunks)
        } else {
            self.redstone.split_off(&BTreeSet::new())
        };
        lap("Redstone");
        let containers = if moves(IslandPart::Containers) {
            self.containers.split_off_chunks(chunks)
        } else {
            crate::container::Containers::default()
        };
        lap("Containers");
        let block_items = if moves(IslandPart::BlockItems) {
            self.block_items.split_off_chunks(chunks)
        } else {
            crate::pos_map::PosMap::default()
        };
        lap("BlockItems");
        let command_blocks = if moves(IslandPart::CommandBlocks) {
            self.command_blocks.split_off_chunks(chunks)
        } else {
            crate::pos_map::PosMap::default()
        };
        lap("CommandBlocks");
        let mut entities = if moves(IslandPart::Entities) {
            let split = if AFTER_COMMAND {
                self.entities
                    .split_off_following_vehicles(chunks, random.entity_seeds)
            } else {
                self.entities.split_off(chunks, random.entity_seeds)
            };
            split.unwrap_or_else(|_| unreachable!("前提已经检查过"))
        } else {
            let mut empty = Entities::with_ids(self.entities.ids_handle().clone());
            empty.set_dimension(self.dim);
            empty.set_entity_seeds(random.entity_seeds);
            empty
        };
        if !moves(IslandPart::SpawnSnapshots) {
            self.entities.reclaim_spawn_snapshots(&mut entities);
        }
        if !moves(IslandPart::DepartedMobEvents) {
            self.entities.reclaim_departed_events(&mut entities);
        }
        if moves(IslandPart::Entities) {
            let moved = carried
                .iter()
                .filter(|(_, to_new)| *to_new)
                .map(|(row, _)| row.public.uid);
            entities
                .persistent_data_mut()
                .extend(self.entities.take_persistent_data(moved));
        }
        for (row, to_new) in carried {
            if to_new && moves(IslandPart::Entities) {
                entities.insert_row_preserving(row);
            } else {
                self.entities.insert_row_preserving(row);
            }
        }
        lap("Entities");
        let moved_entities: BTreeSet<i32> =
            entities.iter_public().map(|public| public.uid).collect();
        tick_levels.rider_origins.extend(
            self.tick_levels
                .rider_origins
                .extract_if(.., |uid, _| moved_entities.contains(uid)),
        );
        let entity_data_moves = self
            .entity_data_moves
            .extract_if(.., |uid| moved_entities.contains(uid))
            .collect();
        let mob_waypoints = split_map(&mut self.mob_waypoints, |uid| moved_entities.contains(uid));
        // 两边的玩家都变了：下一刻每一对都重判。
        // Both sides' players changed: every pair is judged afresh next tick.
        self.player_pairing.reset();
        let entity_tracking = if moves(IslandPart::EntityTracking) {
            if AFTER_COMMAND {
                self.entity_tracking.split_off_after_command(
                    &moved_entities,
                    players,
                    &self.entities,
                    &mut self.links,
                )
            } else {
                self.entity_tracking.split_off(&moved_entities, players)
            }
        } else {
            crate::entity_tracking::EntityTracking::default()
        };
        // 凋灵的实体 Boss 血条跟着搬走的实体走。
        // Wither entity boss bars follow the entities that move.
        let wither_boss_bars = self.wither_boss_bars.split_off(&moved_entities);
        // 龙战跟着原点所在的区块走；两边分开的玩家先从血条上摘下来（remove 包写进他们自己的
        // 链路，跟着链路走）。
        // The dragon fight follows the chunk of its origin; players ending on
        // the other side are taken off its bar first (the remove packet goes
        // into their own link, which moves with them).
        let dragon_fight = crate::dragon_fight::split_off(
            self,
            chunks,
            if moves(IslandPart::Players) {
                players
            } else {
                const { &BTreeSet::new() }
            },
        );
        lap("EntityTracking");
        let dirty = if moves(IslandPart::Dirty) {
            self.dirty.split_off(chunks)
        } else {
            super::dirty::Dirty::default()
        };
        lap("Dirty");
        let light_changes = if moves(IslandPart::LightChanges) {
            split_chunk_map(&mut self.light_changes, chunks)
        } else {
            BTreeMap::new()
        };
        lap("LightChanges");
        let mut block_changes = BlockChanges::default();
        if moves(IslandPart::BlockChanges) {
            let (moved, kept) = std::mem::take(&mut self.block_changes.changed)
                .into_iter()
                .partition(|pos| inside(pos));
            self.block_changes.changed = kept;
            block_changes.changed = moved;
            if let Some(log) = &mut self.block_changes.log {
                block_changes.log = Some(log.split_off(inside));
            }
            let biomes = std::mem::take(&mut self.block_changes.biomes);
            (block_changes.biomes, self.block_changes.biomes) =
                biomes.into_iter().partition(|chunk| chunks.contains(chunk));
        }
        lap("BlockChanges");
        if moves(IslandPart::ChunkCache) {
            self.chunk_cache.forget(chunks);
        }
        lap("ChunkCache");
        let lecterns = self.lecterns.split_off(
            if moves(IslandPart::Books) {
                chunks
            } else {
                const { &BTreeSet::new() }
            },
            if moves(IslandPart::LecternViews) {
                players
            } else {
                const { &BTreeSet::new() }
            },
        );
        lap("Lecterns");
        let none = const { &BTreeSet::new() };
        let pick = |part: IslandPart| if moves(part) { players } else { none };
        let new_players = split_players(&mut self.players, pick(IslandPart::Players));
        // 载具刚离表、还没落地的玩家：记录跟着他走。
        // Players whose vehicle just left and who have not landed yet take the record along.
        self.entities.hand_over_ejected(&mut entities, |uid| {
            new_players.contains_key(&PlayerId(uid))
        });
        // 原岛留下的玩家不能还引用已经搬走的载具名单（双向一致检查）。只装
        // 一名玩家的跨岛小岛例外：调用方在返回后立刻把整棵树搬走，此刻源表
        // 还暂时留着名单里的玩家 ID。
        if !chunks.is_empty() {
            debug_assert!(
                crate::riding::check_consistency(self).is_empty(),
                "拆分后原岛的骑乘关系不一致：{:?}",
                crate::riding::check_consistency(self)
            );
        }
        let player_grid = self.player_grid.split_off(pick(IslandPart::PlayerGrid));
        let chunk_observers = self.chunk_observers.split_off_players(
            &new_players,
            moves(IslandPart::ChunkCache).then_some(&mut self.chunk_cache),
        );
        let links = self.links.split_off(pick(IslandPart::Links));
        let menus = split_players(&mut self.menus, pick(IslandPart::Menus));
        let peer_ips = split_players(&mut self.peer_ips, pick(IslandPart::PeerIps));
        let last_action_millis =
            split_players(&mut self.last_action_millis, pick(IslandPart::LastAction));
        let pending_triggers = crate::advancement_triggers::split_off(
            &mut self.pending_triggers,
            pick(IslandPart::Players),
        );
        lap("Players");

        let IslandRandom {
            random,
            sound_seed_generator,
            loot_sequences,
            entity_seeds: _,
        } = random;
        // 拆岛会重建两边的方块实体表（形状版本戳归零），所以显式把岛级戳各换一个
        // 新值：守卫者的视线缓存不可能因为「加起来的值恰好相同」而复用旧结果。
        //
        // A split rebuilds both block-entity tables (shape stamps reset), so give
        // each side a fresh island stamp; the sum cannot accidentally match an
        // old cached value.
        let next_stamp = self.block_change_stamp.get().wrapping_add(1);
        self.block_change_stamp.set(next_stamp);
        let block_change_stamp = Cell::new(next_stamp.wrapping_add(1));
        let structure_spawn_index =
            RefCell::new(self.structure_spawn_index.borrow_mut().split_off(chunks));
        // 一场袭击整个跟着中心所在的区块搬到新岛。
        // A raid moves whole with the chunk holding its center.
        let raids = self.raids.split_off(inside);
        let mut region = Region {
            dim: self.dim,
            facts: self.facts,
            players: new_players,
            player_grid,
            chunk_observers,
            links,
            pending_triggers,
            pending_totem_teleports: Vec::new(),
            team_kill_victims: Vec::new(),
            neutral_deaths: Vec::new(),
            pending_global_sounds: Vec::new(),
            crafted_maps: Vec::new(),
            riding_global_effects: Vec::new(),
            team_waypoints: Vec::new(),
            remote_advancements: Vec::new(),
            entity_data_moves,
            remote_poi_releases: Vec::new(),
            dimension_requests: Vec::new(),
            dimension_departures: Vec::new(),
            sound_effects: Vec::new(),
            snowflakes: Vec::new(),
            chunks: new_chunks,
            poi,
            tick_levels,
            // 新岛下一次刷怪按自己的玩家重建。 / The new island rebuilds from its own players.
            spawn_order: Default::default(),
            template_body: self.template_body.clone(),
            chunk_cache: ChunkCache::default(),
            block_changes,
            light_changes,
            block_ticks,
            containers,
            block_items,
            menus,
            lecterns,
            block_entities,
            block_events,
            game_event_listeners,
            random,
            redstone_cache: mc_bamboo_blocks::cache::RedstoneCache::new(
                *self.redstone_cache.config(),
            ),
            cube_signals: Vec::new(),
            block_change_stamp,
            structure_spawn_index,
            due_functions: self.due_functions.clone(),
            spawn_per_player_cap: self.spawn_per_player_cap,
            max_entity_collisions: self.max_entity_collisions,
            mob_throttle_distance: self.mob_throttle_distance,
            mob_sleep_distance: self.mob_sleep_distance,
            mob_wakeups_scale: self.mob_wakeups_scale,
            mob_pathfinding_phase: self.mob_pathfinding_phase,
            mob_pathfinding_budget: self.mob_pathfinding_budget,
            mob_pathfinding_fail_cooldown: self.mob_pathfinding_fail_cooldown,
            villager_lobotomize: self.villager_lobotomize,
            villager_lobotomize_interval: self.villager_lobotomize_interval,
            villager_lobotomize_wait_trade_lock: self.villager_lobotomize_wait_trade_lock,
            villager_sleep_brain_interval: self.villager_sleep_brain_interval,
            patrol_spawner: self.patrol_spawner,
            raids,
            loot_sequences,
            sound_seed_generator,
            entities,
            mob_waypoints,
            entity_tracking,
            player_pairing: Default::default(),
            wither_boss_bars,
            dragon_fight,
            redstone,
            tick: self.tick,
            view_distance: self.view_distance,
            max_players: self.max_players,
            online_mode: self.online_mode,
            enforce_secure_profile: self.enforce_secure_profile,
            service_keys: self.service_keys.clone(),
            clock_millis: self.clock_millis,
            hook_mask: self.hook_mask,
            extended_hooks: self.extended_hooks,
            plugins: self.plugins.as_ref().map(|p| p.blank()),
            global: self.global.clone(),
            broadcast_console_to_ops: self.broadcast_console_to_ops,
            command_blocks,
            admin_changes: crate::admin::AdminChanges::default(),
            last_action_millis,
            peer_ips,
            profiler: self.profiler.fresh_like(),
            partitioning: self.partitioning.fresh_like(),
            dirty,
            sleep: crate::sleep::SleepTally::default(),
            // 多岛从主控快照取刷新时机，本地倒数只供单岛驱动使用。
            // Multiple islands read the master's plan. Only a single island runs local timers.
            phantom_spawner: self.phantom_spawner,
            wandering_trader_spawner: self.wandering_trader_spawner,
            spawn_plan_done: self.spawn_plan_done,
            cat_spawner: self.cat_spawner,
            // 围城的进度跟着已选落点搬，不能在两边继续各刷一波。
            // A siege follows the chosen spawn chunk so the two halves never duplicate a wave.
            village_siege: if self.village_siege.has_setup_siege
                && chunks.contains(&self.village_siege.spawn.chunk())
            {
                std::mem::take(&mut self.village_siege)
            } else {
                Default::default()
            },
        };
        crate::plugin::bind_entities(&mut region);
        // 区域跟着区块走，两边各听各的。 / Regions follow their chunks, so each side hears its own.
        crate::plugin::regions::rescope(&mut region);
        if !chunks.is_empty() {
            crate::plugin::regions::rescope(self);
        }
        Ok(region)
    }

    /// 岛合并：把 `other` 整批倒进自己。`delta = 自己的时钟 − other 的时钟`：先按它平移
    /// 被吸收方的全部绝对时刻（[`Self::rebase_clock`]，计划 5.1），平移之后两边时钟
    /// 相同，再逐类并。吸收方的时钟、随机源、全局快照、剖析器留下；被吸收方的红石缓存、
    /// 区块包缓存丢掉，剖析器的样本并进吸收方的；单元划分重建。只在两个岛都在 tick 边界时调用（断言）。
    ///
    /// Island merge: pour `other` into this island. `delta = self.now −
    /// other.now`: first shift every absolute instant of the absorbed island
    /// ([`Self::rebase_clock`], plan 5.1) so both clocks agree, then merge class
    /// by class. The absorber keeps its clock, random sources, global snapshot
    /// and profiler; the absorbed redstone cache and chunk cache are dropped
    /// and its profiler's samples join the absorber's; unit partitioning is rebuilt. Both at a tick boundary.
    pub(crate) fn absorb_island(&mut self, other: Region, delta: i64) {
        let identity = self.absorb_island_keeping(other, delta);
        // 被吸收方还没报告的样本并进吸收方的，不白丢（剖析器不影响行为）。
        // The absorbed island's unreported samples join the absorber's
        // instead of being lost (profilers never affect behaviour).
        self.profiler.merge(&identity.profiler);
        if let (Some(local), Some(mut donor)) = (&mut self.plugins, identity.plugins) {
            local.due.append(&mut donor.due);
            local.placing.append(&mut donor.placing);
            local.chunk_events.append(&mut donor.chunk_events);
            local.loaded.append(&mut donor.loaded);
            local.convoys.append(&mut donor.convoys);
            local.bridge.append(donor.bridge.take());
            crate::plugin::regions::merge_values(&local.bridge, &donor.bridge);
        }
    }

    /// 同 [`Self::absorb_island`]，但把被吸收方「只属于它自己」的东西交还给调用方，而不是
    /// 丢掉（见 [`IslandIdentity`]）。主控把全部岛临时拼成一个执行命令时用：做完按原样
    /// 拆回去，再用 [`Self::restore_identity`] 换上（计划 4.5）。
    ///
    /// Like [`Self::absorb_island`], but hands back what belongs to the
    /// absorbed island alone instead of dropping it (see [`IslandIdentity`]).
    /// Used when the master temporarily joins every island into one to run a
    /// command; afterwards the islands are split back and get theirs again
    /// through [`Self::restore_identity`] (plan 4.5).
    pub(crate) fn absorb_island_keeping(
        &mut self,
        mut other: Region,
        delta: i64,
    ) -> IslandIdentity {
        self.assert_mergeable(&other);
        other.rebase_clock(delta);
        lap("merge rebase");
        self.merge_rebased(other)
    }

    /// [`Self::absorb_island_keeping`] 的逆操作：把 `chunks` 和 `players` 拆出去，新岛
    /// 换上存下来的随机源状态和剖析器，而不是派生一份新的。
    ///
    /// The inverse of [`Self::absorb_island_keeping`]: split `chunks` and
    /// `players` off and give the new island its saved random-source state and
    /// profiler instead of freshly derived ones.
    pub(crate) fn split_off_island_restoring(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        players: &BTreeSet<PlayerId>,
        identity: IslandIdentity,
    ) -> Result<Region, NotReady> {
        if !self.ready_to_split_island() {
            return Err(NotReady);
        }
        let IslandIdentity {
            random,
            sound_seed_generator,
            loot_sequences,
            entity_seeds,
            profiler,
            plugins,
        } = identity;
        let mut region = self.split_island::<true>(
            chunks,
            players,
            IslandRandom {
                random,
                sound_seed_generator,
                loot_sequences,
                entity_seeds: 0,
            },
            None,
        )?;
        region.entities.set_entity_seed_source(entity_seeds);
        region.profiler = profiler;
        if plugins.is_some() {
            region.plugins = plugins;
            crate::plugin::bind_entities(&mut region);
        }
        Ok(region)
    }

    /// 玩家要去别的岛，却等不到视野和配对自己散开：当场清干净。视野跟到他现在的位置，看得见他的
    /// 人和他看得见的玩家、实体互相收到移除包，菜单和讲台关掉，鱼钩收回。
    ///
    /// A player leaves for another island without waiting for views and pairings to come apart:
    /// clear them now. The view follows their position, they and everything they see or are seen
    /// by get removal packets, menus and lecterns close and the fishing hook goes.
    pub(crate) fn clear_for_crossing(&mut self, id: PlayerId) {
        let view_distance = self.view_distance;
        if let Some(player) = self.players.get_mut(&id) {
            crate::chunk_tracking::update_player_view(
                player,
                &mut self.links,
                &mut self.chunk_observers,
                &mut self.chunk_cache,
                view_distance,
            );
        }
        let players = self.players.values();
        let gone: Vec<i32> = players
            .filter(|other| other.sync.seen_by().contains(&id))
            .map(|other| other.id.0)
            .chain(self.entity_tracking.watched(id))
            .collect();
        if !gone.is_empty() {
            self.links.send(
                id,
                &mc_bamboo_protocol::packet::play::RemoveEntities { entity_ids: &gone },
            );
        }
        crate::entity_sync::on_change_dimension(self, id);
        crate::entity_tracking::on_leave(self, id);
        crate::menu::close_for_crossing(self, id);
        crate::lectern::close_for_crossing(self, id);
        crate::player_fishing::remove_on_leave(self, id);
    }

    /// 骑乘树有区块落在切口另一侧（相对骑手要去的那一边）的那些树：取出整棵树的实体行，
    /// 标上要放到哪一边（`true` 是拆出去的新岛）。按玩家编号的顺序走，结果确定；同一棵树
    /// 有几名骑手时只取一次，他们都在同一边（`Islands::divide` 先把分在几个岛的归拢了）。
    ///
    /// The riding trees with a chunk across the cut from the side their
    /// rider goes to: take every row of the tree out, tagged with the side it
    /// belongs on (`true` for the new island). Walked in player order, so the
    /// result is deterministic; a tree with several riders is taken
    /// once, all of them being on one side (`Islands::divide` first brings together those of
    /// several islands).
    fn take_cut_riding_trees(
        &mut self,
        chunks: &BTreeSet<ChunkPos>,
        players: &BTreeSet<PlayerId>,
    ) -> Vec<(mc_bamboo_blocks::entity::EntityRow, bool)> {
        let cut: Vec<(PlayerId, bool)> = self
            .players
            .keys()
            .map(|&id| (id, players.contains(&id)))
            .filter(|&(id, to_new)| {
                crate::riding::riding_tree_chunks(self, id)
                    .iter()
                    .any(|pos| chunks.contains(pos) != to_new)
            })
            .collect();
        let mut rows = Vec::new();
        for (id, to_new) in cut {
            for uid in crate::riding::riding_entities(self, id) {
                if let Some(row) = self.entities.take_row(uid) {
                    rows.push((row, to_new));
                }
            }
        }
        rows
    }

    /// 同 [`Self::absorb_island`]，平移只做 `clock` 选中的几类（只给改坏确认用）。
    ///
    /// Like [`Self::absorb_island`] shifting only the selected classes
    /// (break-it checks only).
    #[cfg(test)]
    pub(crate) fn absorb_island_parts(&mut self, mut other: Region, delta: i64, clock: ClockParts) {
        self.assert_mergeable(&other);
        other.rebase_clock_parts(delta, clock);
        let _ = self.merge_rebased(other);
    }

    fn assert_mergeable(&self, other: &Region) {
        assert_eq!(self.dim, other.dim, "不同维度的岛不能合并");
        assert!(
            self.chunks.is_loaded_mode() && other.chunks.is_loaded_mode(),
            "只有已加载模式能合岛"
        );
        assert!(
            self.ready_to_split_island() && other.ready_to_split_island(),
            "只能在 tick 边界合岛"
        );
    }

    /// 被吸收方已经平移到吸收方的时钟，逐类并进来。返回被吸收方自己的随机源和剖析器
    /// （平常的合并把它们丢掉）。
    fn merge_rebased(&mut self, other: Region) -> IslandIdentity {
        debug_assert_eq!(other.tick, self.tick, "平移之后两边的时钟要相同");
        debug_assert_eq!(
            other.block_ticks.now(),
            self.block_ticks.now(),
            "平移之后两边计划刻的时钟要相同"
        );
        let mine = &self.chunks;
        assert_gap(
            other.chunks.loaded_unordered(),
            |_| false,
            |pos| mine.is_loaded(pos),
        );
        lap("merge checks");
        let Region {
            dim: _,
            facts: _,
            players,
            player_grid,
            chunk_observers,
            links,
            chunks,
            poi,
            tick_levels,
            spawn_order: _,
            template_body: _,
            chunk_cache: _,
            block_changes,
            light_changes,
            block_ticks,
            containers,
            block_items,
            menus,
            lecterns,
            block_entities,
            block_events,
            game_event_listeners,
            random,
            redstone_cache: _,
            cube_signals: _,
            block_change_stamp: _,
            structure_spawn_index,
            due_functions,
            spawn_per_player_cap: _,
            max_entity_collisions: _,
            mob_throttle_distance: _,
            mob_sleep_distance: _,
            mob_wakeups_scale: _,
            mob_pathfinding_phase: _,
            mob_pathfinding_budget: _,
            mob_pathfinding_fail_cooldown: _,
            villager_lobotomize: _,
            villager_lobotomize_interval: _,
            villager_lobotomize_wait_trade_lock: _,
            villager_sleep_brain_interval: _,
            patrol_spawner: _,
            raids: other_raids,
            loot_sequences,
            sound_seed_generator,
            entities,
            mob_waypoints,
            entity_tracking,
            player_pairing: _,
            wither_boss_bars,
            dragon_fight,
            redstone,
            tick: _,
            view_distance: _,
            max_players: _,
            online_mode: _,
            enforce_secure_profile: _,
            service_keys: _,
            clock_millis: _,
            hook_mask,
            extended_hooks,
            plugins,
            global: _,
            broadcast_console_to_ops: _,
            command_blocks,
            admin_changes,
            last_action_millis,
            peer_ips,
            profiler,
            partitioning: _,
            dirty,
            sleep: _,
            phantom_spawner: _,
            wandering_trader_spawner: _,
            spawn_plan_done,
            cat_spawner: _,
            village_siege,
            pending_triggers,
            pending_totem_teleports,
            team_kill_victims,
            neutral_deaths,
            pending_global_sounds,
            crafted_maps,
            riding_global_effects,
            team_waypoints,
            remote_advancements,
            entity_data_moves,
            remote_poi_releases,
            dimension_requests,
            dimension_departures,
            sound_effects: _,
            snowflakes: _,
        } = other;
        if village_siege.has_setup_siege {
            self.village_siege = village_siege;
        }
        // 两边各自做过的计划里取新的，合并后不把同一份再做一遍。
        // Keep the newer of the plans each side has carried out, so the merged island does
        // not repeat it.
        self.spawn_plan_done = self.spawn_plan_done.max(spawn_plan_done);
        let identity = IslandIdentity {
            plugins,
            random,
            sound_seed_generator,
            loot_sequences,
            entity_seeds: entities.entity_seed_source(),
            profiler,
        };
        self.structure_spawn_index
            .borrow_mut()
            .absorb(structure_spawn_index.into_inner());
        // 两个岛收到的是同一批计划事件：按批次号去重，不跑两遍（只有一边拿着的批次已经由
        // `World::run_unshared_due` 在合并前跑掉）。
        // Both islands were handed the same batches: drop duplicates by batch number so
        // nothing runs twice (batches held by one side only were already run by
        // `World::run_unshared_due` before the merge).
        for batch in due_functions {
            if !self.due_functions.iter().any(|kept| kept.seq == batch.seq) {
                self.due_functions.push(batch);
            }
        }
        // 被吸收岛的袭击并进来，id 不变：袭击者的 `RaidId` 指着它。
        // Absorb the other island's raids under their own ids: raiders' `RaidId`
        // point at them.
        self.raids.absorb(other_raids);
        // 被吸收岛带过来的实体可能带着按旧戳算出的视线缓存；换一个新戳强制重算。
        // Entities arriving from the absorbed island may carry sight caches
        // computed under its stamp, so bump ours to force a fresh ray.
        self.block_change_stamp
            .set(self.block_change_stamp.get().wrapping_add(1));
        self.pending_triggers.extend(pending_triggers);
        self.pending_totem_teleports.extend(pending_totem_teleports);
        self.team_kill_victims.extend(team_kill_victims);
        self.neutral_deaths.extend(neutral_deaths);
        self.pending_global_sounds.extend(pending_global_sounds);
        self.crafted_maps.extend(crafted_maps);
        self.riding_global_effects.extend(riding_global_effects);
        self.team_waypoints.extend(team_waypoints);
        self.remote_advancements.extend(remote_advancements);
        self.entity_data_moves.extend(entity_data_moves);
        self.remote_poi_releases.extend(remote_poi_releases);
        self.dimension_requests.extend(dimension_requests);
        self.dimension_departures.extend(dimension_departures);
        self.chunks
            .absorb(chunks)
            .unwrap_or_else(|_| unreachable!("前提已经检查过"));
        lap("merge Chunks");
        self.poi.absorb(poi);
        lap("merge Poi");
        self.tick_levels.absorb(tick_levels);
        lap("merge TickLevels");
        self.block_ticks.absorb(block_ticks);
        lap("merge BlockTicks");
        self.block_events.absorb(block_events);
        self.game_event_listeners.absorb(game_event_listeners);
        lap("merge BlockEvents");
        self.block_entities.absorb_island(block_entities);
        lap("merge BlockEntities");
        self.redstone.absorb(redstone);
        lap("merge Redstone");
        self.containers.absorb(containers);
        self.block_items.absorb(block_items);
        self.command_blocks.absorb(command_blocks);
        lap("merge Containers/BlockItems/CommandBlocks");
        self.entities.absorb(entities);
        self.mob_waypoints.extend(mob_waypoints);
        lap("merge Entities");
        self.entity_tracking.absorb(entity_tracking);
        // 并进来的玩家还没和这边的玩家判定过：下一刻每一对都重判。
        // Absorbed players were never judged against this side's: judge every
        // pair afresh next tick.
        self.player_pairing.reset();
        self.wither_boss_bars.absorb(wither_boss_bars);
        if self.dragon_fight.is_none() {
            self.dragon_fight = dragon_fight;
        }
        lap("merge EntityTracking");
        self.dirty.absorb(dirty);
        self.light_changes.extend(light_changes);
        self.block_changes.changed.extend(block_changes.changed);
        self.block_changes.biomes.extend(block_changes.biomes);
        // 两座岛的插件一样，有没有账也一样。 / Both islands have the same plugins.
        if let Some(log) = block_changes.log {
            self.block_changes.log.get_or_insert_default().absorb(*log);
        }
        lap("merge Dirty/Light/BlockChanges");
        self.sleep.mark_stale();
        for (id, player) in players {
            let previous = self.players.insert(id, player);
            assert!(previous.is_none(), "玩家 {id:?} 在两个岛上");
        }
        self.player_grid.absorb(player_grid);
        self.chunk_observers.absorb(chunk_observers);
        self.links.absorb(links);
        self.menus.extend(menus);
        self.lecterns.absorb(lecterns);
        self.peer_ips.extend(peer_ips);
        self.last_action_millis.extend(last_action_millis);
        self.admin_changes.merge(admin_changes);
        lap("merge Players");
        self.partitioning = self.partitioning.fresh_like();
        crate::plugin::regions::join_hooks(self, hook_mask, extended_hooks);
        identity
    }
}

/// 一批玩家在一个岛上的全部「跟着玩家走」的表（计划 3.3 表里按玩家分的八类：玩家、
/// 玩家网格、出站链路、菜单、讲台视图和待发格子、对端 IP、最后操作时刻、待判的进度事件）。主控借玩家
/// （[`Region::lend_players`]）时整套借出、整套还回，和拆合时搬的是同一套，少一类都会
/// 让借来的玩家在发起人的岛上留下东西（比如 `/tp` 写进网格的登记）。
///
/// Every player-following table of a batch of players on one island (the
/// eight per-player classes of plan 3.3: players, player grid, outbound
/// links, menus, lectern views and pending slots, peer IPs, last action, advancement
/// events awaiting judgement).
/// The master's borrowing ([`Region::lend_players`]) moves the whole set out
/// and back, the same set a split moves; missing one would leave something of
/// a borrowed player on the sender's island (such as a grid entry written by
/// `/tp`).
pub(crate) struct PlayerTables {
    players: crate::player::PlayerMap,
    player_grid: crate::player_grid::PlayerGrid,
    links: crate::links::Links,
    menus: BTreeMap<PlayerId, crate::menu::Menu>,
    lecterns: crate::lectern::Tables,
    peer_ips: BTreeMap<PlayerId, String>,
    last_action_millis: BTreeMap<PlayerId, i64>,
    /// 触发了还没判的进度事件，在玩家自己的岛上派发。
    ///
    /// Advancement events not judged yet, dispatched on the player's own island.
    pending_triggers: Vec<crate::advancement_triggers::PendingEvent>,
    /// 借出时岛的时钟。玩家身上有按岛时钟记的绝对时刻（传送确认的 `sent_at`、讲台待发
    /// 格子的 `deliver_at`），放进另一个岛时按两岛时钟差平移（计划 5.5.2）。
    ///
    /// The lending island's clock. Players carry absolute instants on the
    /// island clock (`sent_at` of an unconfirmed teleport, `deliver_at` of a
    /// pending lectern slot); they are rebased by the clock difference when
    /// the tables enter another island (plan 5.5.2).
    clock: i64,
    /// 借出那一刻每名玩家的跟踪范围，见 [`LentViews`]。
    ///
    /// Every player's tracked view at the moment of lending; see [`LentViews`].
    views: LentViews,
}

/// 借出去的玩家和他们借出那一刻的跟踪范围，按编号升序。
///
/// 借玩家是「借出去、做一件事、原样还回来」。一名玩家在「区块 → 观察者」索引里登记着
/// `T(vd)` 的每个区块（视距 10 时 441 个），如果借出、还回各搬一遍，一条命令就要给全服每名
/// 玩家做四遍 441 次哈希表增删，原岛的区块包缓存也跟着清空。所以借的时候索引不动：原岛
/// 留着登记，借入的岛不登记。借来的玩家的视野盖的是他自己岛上的区块，借入的岛没有加载
/// 它们，方块广播、光照广播、实体配对本来就查不到这些登记。还回去时按这里记下的范围核对：
/// 没动过（绝大多数）什么都不用做；这件事真动了某名玩家的登记时（换了范围、换维度丢了
/// 范围、被拿出去又放回来），借入的岛撤掉它期间登记上的，原岛从旧范围换到新范围，两边的
/// 索引和逐个搬的结果相同。借入期间登记上的区块一定都在最后的范围里，所以按最后的范围撤
/// 一遍就干净了。
///
/// The players on loan and the tracked view each had when lent, by ascending id.
///
/// Borrowing is "lend, do one thing, give back unchanged". A player is listed
/// in the chunk-observer index for every chunk of `T(vd)` (441 at view
/// distance 10); moving those entries out and back made one command cost four
/// rounds of 441 hash-map updates for every player on the server and emptied
/// the lending islands' chunk packet caches. So the index is left alone: the
/// home island keeps its entries and the borrowing island adds none. A
/// borrowed player's view covers chunks of their own island, which the
/// borrowing island has not loaded, so block and light broadcasts and entity
/// pairing never looked those entries up there. On return the views recorded
/// here are compared: untouched (nearly always) means nothing to do; if the
/// work did touch a player's entries (a new view, a view dropped on a
/// dimension change, the player taken out and put back), the borrowing island
/// drops what was registered meanwhile and the home island moves from the old
/// view to the new one, ending with the same index a move in both directions
/// gives. Whatever was registered on the borrowing island lies inside the
/// final view, so removing that view there leaves nothing behind.
#[derive(Default)]
pub(crate) struct LentViews(Vec<(PlayerId, LentView)>);

/// 借出那一刻的跟踪范围和登记变动计数（[`crate::chunk_tracking::ChunkTracker::observer_state`]）。
type LentView = (Option<crate::chunk_tracking::ChunkView>, u32);

impl LentViews {
    /// 借出去的玩家，按编号升序。
    ///
    /// The players on loan, by ascending id.
    pub(crate) fn ids(&self) -> BTreeSet<PlayerId> {
        self.0.iter().map(|&(id, _)| id).collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn holds(&self, player: PlayerId) -> bool {
        self.0.iter().any(|&(id, _)| id == player)
    }
}

impl Region {
    /// 把 `players` 的八类表整套借出去（见 [`PlayerTables`]）。不在这个岛上的编号跳过。
    /// 区块观察者索引不动，见 [`LentViews`]。
    ///
    /// Lend the eight tables of `players` (see [`PlayerTables`]); ids not on
    /// this island are skipped. The chunk-observer index stays as it is, see
    /// [`LentViews`].
    pub(crate) fn lend_players(&mut self, players: &BTreeSet<PlayerId>) -> PlayerTables {
        let moved = split_players(&mut self.players, players);
        let views = LentViews(
            moved
                .iter()
                .map(|(&id, player)| (id, player.chunks.observer_state()))
                .collect(),
        );
        self.split_player_tables(moved, players, views)
    }

    /// 八类表里除了玩家本身以外的七类跟着 `players` 拆出来。
    fn split_player_tables(
        &mut self,
        moved: crate::player::PlayerMap,
        players: &BTreeSet<PlayerId>,
        views: LentViews,
    ) -> PlayerTables {
        self.sleep.mark_stale();
        PlayerTables {
            players: moved,
            player_grid: self.player_grid.split_off(players),
            links: self.links.split_off(players),
            menus: split_players(&mut self.menus, players),
            lecterns: self.lecterns.split_off(&BTreeSet::new(), players),
            peer_ips: split_players(&mut self.peer_ips, players),
            last_action_millis: split_players(&mut self.last_action_millis, players),
            pending_triggers: crate::advancement_triggers::split_off(
                &mut self.pending_triggers,
                players,
            ),
            clock: self.tick.game_time(),
            views,
        }
    }

    /// 收下借来的玩家表，返回他们借出时的跟踪范围，还的时候交给 [`Self::return_players`]。
    /// 两个岛的时钟不同时（混合驱动下慢岛落后，计划 5.5），玩家身上按岛时钟记的两样绝对
    /// 时刻按时钟差平移到这个岛的时钟（见 [`PlayerTables::clock`]）；还回去时再平移回来，
    /// 一来一回分毫不差。
    ///
    /// Take borrowed player tables and return the views they were lent with,
    /// to be handed to [`Self::return_players`]. When the clocks differ (a
    /// slow island lags under the hybrid drive, plan 5.5), the two absolute
    /// instants players carry are rebased onto this island's clock (see
    /// [`PlayerTables::clock`]); returning them rebases back exactly.
    ///
    /// `shift` 为假时故意不平移（只给改坏确认用，正式路径恒为真）。
    ///
    /// `shift = false` skips the rebase on purpose (break-it checks only;
    /// always true on production paths).
    pub(crate) fn take_players(&mut self, mut tables: PlayerTables, shift: bool) -> LentViews {
        let views = std::mem::take(&mut tables.views);
        self.insert_player_tables(tables, shift);
        views
    }

    /// 把借来的玩家（`views` 是 [`Self::take_players`] 给的）整套拿出来，准备还回原岛。
    /// 期间登记被动过的玩家，撤掉他在这个岛的观察者索引里登记上的区块。
    ///
    /// Take the borrowed players out again (`views` came from
    /// [`Self::take_players`]) to give them back. For a player whose entries
    /// were touched meanwhile, the chunks registered in this island's
    /// observer index are dropped.
    pub(crate) fn return_players(&mut self, views: LentViews) -> PlayerTables {
        let players = views.ids();
        let moved = split_players(&mut self.players, &players);
        for &(id, lent) in &views.0 {
            let Some(player) = moved.get(&id) else {
                continue;
            };
            let now = player.chunks.observer_state();
            if now != lent
                && let Some(view) = now.0
            {
                self.chunk_observers
                    .remove_view(id, view, &mut self.chunk_cache);
            }
        }
        self.split_player_tables(moved, &players, views)
    }

    /// 原岛收回借出去的玩家。登记在外面被动过的（或者人没回来的），把索引从借出时的范围
    /// 换到现在的范围；没动过的索引本来就留在这里。
    ///
    /// The home island takes its players back. For a player whose entries were
    /// touched while away (or who did not come back) the index moves from the
    /// lent view to the current one; untouched entries never left the index.
    pub(crate) fn take_back_players(&mut self, mut tables: PlayerTables, shift: bool) {
        let views = std::mem::take(&mut tables.views);
        for (id, lent) in views.0 {
            let now = tables
                .players
                .get(&id)
                .map(|player| player.chunks.observer_state());
            if now == Some(lent) {
                continue;
            }
            if let Some(view) = lent.0 {
                self.chunk_observers
                    .remove_view(id, view, &mut self.chunk_cache);
            }
            if let Some(view) = now.and_then(|state| state.0) {
                self.chunk_observers.add_view(id, view);
            }
        }
        self.insert_player_tables(tables, shift);
    }

    /// 借出去的玩家回不了原岛（原岛不在了）时留在这个岛：他们的跟踪范围在这里从头登记。
    ///
    /// Borrowed players whose home island is gone stay here: their views are
    /// registered on this island from scratch.
    pub(crate) fn keep_players(&mut self, mut tables: PlayerTables, shift: bool) {
        tables.views = LentViews::default();
        for (&id, player) in &tables.players {
            if let Some(view) = player.chunks.view() {
                self.chunk_observers.add_view(id, view);
            }
        }
        self.insert_player_tables(tables, shift);
    }

    fn insert_player_tables(&mut self, tables: PlayerTables, shift: bool) {
        let PlayerTables {
            mut players,
            player_grid,
            links,
            menus,
            mut lecterns,
            peer_ips,
            last_action_millis,
            pending_triggers,
            clock,
            views,
        } = tables;
        debug_assert!(views.is_empty(), "借出时的跟踪范围要先取走");
        let delta = self.tick.game_time() - clock;
        if delta != 0 && shift {
            lecterns.rebase(delta);
            for player in players.values_mut() {
                player.teleport.sent_at = player.teleport.sent_at.rebased(delta);
                player.motion.rebase_piston(delta);
            }
        }
        self.sleep.mark_stale();
        for (id, player) in players {
            let previous = self.players.insert(id, player);
            assert!(previous.is_none(), "玩家 {id:?} 在两个岛上");
        }
        self.player_grid.absorb(player_grid);
        self.links.absorb(links);
        self.menus.extend(menus);
        self.lecterns.absorb(lecterns);
        self.peer_ips.extend(peer_ips);
        self.last_action_millis.extend(last_action_millis);
        self.pending_triggers.extend(pending_triggers);
    }
}

#[cfg(test)]
pub(crate) use laps::lap;

/// 正式构建：不记。
#[cfg(not(test))]
#[inline(always)]
pub(crate) fn lap(_: &'static str) {}

/// 测试专用：拆合（和拼 / 拆整个世界）每一段各花了多久，微基准按段打印。正式构建里
/// [`lap`] 是空函数。
///
/// Test only: how long each stage of a split or merge (and of joining /
/// dividing the world) took, printed per stage by the micro-benchmarks. In
/// production builds [`lap`] is an empty function.
#[cfg(test)]
pub(crate) mod laps {
    use std::{
        cell::RefCell,
        time::{Duration, Instant},
    };

    type Laps = Option<(Instant, Vec<(&'static str, Duration)>)>;

    thread_local! {
        static LAPS: RefCell<Laps> = const { RefCell::new(None) };
    }

    /// 开始记：之后每次 [`lap`] 记下从上一次到现在的时长。
    pub(crate) fn start() {
        LAPS.with(|laps| *laps.borrow_mut() = Some((Instant::now(), Vec::new())));
    }

    /// 记一段（没在记时什么都不做）。
    pub(crate) fn lap(name: &'static str) {
        LAPS.with(|laps| {
            if let Some((last, out)) = laps.borrow_mut().as_mut() {
                let now = Instant::now();
                out.push((name, now - *last));
                *last = now;
            }
        });
    }

    /// 停下并取走记下的各段。
    pub(crate) fn take() -> Vec<(&'static str, Duration)> {
        LAPS.with(|laps| {
            laps.borrow_mut()
                .take()
                .map(|(_, out)| out)
                .unwrap_or_default()
        })
    }
}
