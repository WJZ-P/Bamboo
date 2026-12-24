//! [`mc_bamboo_blocks::Level`] 的实现：方块逻辑通过它读写区块、记下改动、看玩家挡不挡路。

use std::slice;

use mc_bamboo_blocks::block_hooks::Blame;
use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockEvents, BlockGameRules, BlockState, Combined, Container, EntityStore,
    EntityTables, HopperEntity, Level, LevelRandom, LevelTables, RedstoneMemory, ShulkerSlots,
    Slots, WorldBorder,
    container::redstone_signal,
    entity::Entities,
    level::EquipTarget,
    shape::{self, BooleanOp},
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_data::{
    block_of_state, blocks,
    registries::{block_entity_type as entities, data_component_type as kinds, entity_type},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue},
    item::ItemStack,
    packet::play::GameMode,
};
use mc_bamboo_world::{
    poi::PoiStore,
    store::{ChunkStoreMut, ChunkStoreRef},
};

use super::BlockChanges;
use crate::{container::ContainerKind, inbound::PlayerId, player::Player, tick_levels::TickLevels};

/// 换一个新的方块变更版本戳（`wrapping_add` 保证永不溢出 panic）。
///
/// Bump the block-change stamp (`wrapping_add` can never panic on overflow).
pub(crate) fn bump_block_change_stamp(stamp: &std::cell::Cell<u64>) {
    stamp.set(stamp.get().wrapping_add(1));
}

/// 一次方块操作借用的 [`Region`](crate::region::Region) 字段。
pub(crate) struct RegionLevel<'a> {
    pub(crate) hook_mask: &'a mc_bamboo_plugin::HookMask,
    pub(crate) extended_hooks: &'a mc_bamboo_plugin::ExtendedHooks,
    pub(crate) plugins: &'a mut Option<Box<crate::plugin::IslandPlugins>>,
    pub(crate) crafted_maps: &'a mut Vec<(i32, std::sync::Arc<crate::map::MapItemSavedData>)>,
    /// 这个岛持有的龙战的快照（`ServerLevel.getDragonFight()`），没有时 `None`。
    ///
    /// The snapshot of the dragon fight this island holds.
    pub(crate) dragon_fight: Option<mc_bamboo_blocks::entity::mob::ender_dragon::FightView>,
    /// 区块表。方块逻辑读方块很密，读的时候记住上一次读到的区块（[`ChunkStoreMut`]）。
    ///
    /// The chunk store; block reads remember the chunk of the previous read.
    pub(crate) chunks: ChunkStoreMut<'a>,
    /// POI 表和 `chunks` 平级：方块写入时同刻登记 / 注销；查询走这一份。
    pub(crate) poi: &'a mut PoiStore,
    pub(crate) remote_poi_releases:
        &'a mut Vec<mc_bamboo_blocks::entity::mob::villager::RememberedPoi>,
    pub(crate) changes: &'a mut BlockChanges,
    /// 方块实体从物品带来的组件，换了方块就丢，见 [`crate::block_items`]。
    pub(crate) block_items: &'a mut crate::pos_map::PosMap<ComponentPatch>,
    pub(crate) lecterns: &'a mut crate::lectern::Tables,
    /// 这次挖方块的主手物品，`playerWillDestroy` 读它（饰纹陶罐看精准采集）。
    /// 只在 [`RegionLevel::set_break_tool`] 里由挖矿路径设置，其余路径是空手。
    /// 掉落和 `spawnAfterBreak` 不读它：那一份工具由调用方直接传进去。
    ///
    /// The main-hand item of this break, read by `playerWillDestroy` (the decorated pot
    /// checks silk touch). Only the mining path sets it through
    /// [`RegionLevel::set_break_tool`]; other paths are bare-handed. The drops and
    /// `spawnAfterBreak` do not read it: their caller passes that tool explicitly.
    pub(crate) break_tool: mc_bamboo_protocol::item::ItemStack,
    /// 本岛玩家表和按需建好的 `PlayerView` 缓存；改玩家只能经 [`PlayerTable::players_mut`]。
    ///
    /// The island's players and their lazily built `PlayerView` cache; players
    /// change only through [`PlayerTable::players_mut`].
    pub(crate) players: PlayerTable<'a>,
    pub(crate) random: &'a LevelRandom,
    pub(crate) redstone: &'a mut RedstoneMemory,
    pub(crate) block_entities: &'a mut BlockEntities,
    pub(crate) block_events: &'a mut BlockEvents,
    /// 这一岛的游戏事件监听者登记表。
    pub(crate) game_event_listeners:
        &'a mut mc_bamboo_blocks::game_event::registry::GameEventListeners,
    pub(crate) containers: &'a mut crate::container::Containers,
    pub(crate) entities: &'a mut Entities,
    pub(crate) loot_sequences: &'a mc_bamboo_loot::RandomSequences,
    pub(crate) loot_global: &'a crate::global::GlobalView,
    pub(crate) block_rules: BlockGameRules,
    /// 方块逻辑读到的天气快照。权威副本在 `Global`，改完立刻写过来。
    pub(crate) block_weather: mc_bamboo_blocks::BlockWeather,
    /// `Level.getSkyDarken()`：这一刻由全局快照算好的天色变暗值。
    pub(crate) sky_darken: i32,
    /// 该维度的时间线。 / The timelines for this dimension.
    pub(crate) timelines: mc_bamboo_blocks::sky::Timelines,
    /// 村民 / 幼年村民日程活动快照，和 `sky_darken` 一同从 `GlobalView` 读入。
    pub(crate) villager_activity: mc_bamboo_blocks::entity::mob::brain::Activity,
    pub(crate) baby_villager_activity: mc_bamboo_blocks::entity::mob::brain::Activity,
    /// 本岛袭击表的只读快照：`SetRaidStatus` / `ReactToBell` 按中心位置查。
    pub(crate) raids: &'a mc_bamboo_blocks::entity::raid::Raids,
    /// `getOverworldClockTime()`：主世界时钟的整数刻，`MONSTERS_BURN` 和区域难度读它。
    pub(crate) clock_ticks: i64,
    /// `WorldGenLevel.getSeed()`：世界种子，史莱姆区块读它。
    ///
    /// `WorldGenLevel.getSeed()`: the world seed, read for slime chunks.
    pub(crate) world_seed: i64,
    /// 一局的世界生成参数，结构刷怪覆盖按种子重算结构起点时用。
    ///
    /// This session's world-generation parameters, used to recompute structure starts
    /// for the structure spawn override.
    pub(crate) world_gen: &'a crate::world_options::WorldGenConfig,
    /// `BiomeManager.obfuscateSeed(world_gen.seed)`，建这个世界时算一次，查群系时不再碰
    /// 线程本地缓存。
    ///
    /// `BiomeManager.obfuscateSeed(world_gen.seed)`, computed once when this level is
    /// built so biome queries skip the thread-local cache.
    pub(crate) biome_zoom_seed: i64,
    /// 按岛的结构刷怪索引，`Level::structure_spawn_override` 只有 `&self`，
    /// 所以用 `RefCell` 在第一次查询时填进这一区块的拍平行。
    ///
    /// Per-island structure spawn index; `Level::structure_spawn_override` only
    /// gets `&self`, so a `RefCell` fills the chunk's flattened rows on first query.
    pub(crate) structure_spawn_index:
        &'a std::cell::RefCell<crate::structure_spawn::StructureSpawnIndex>,
    /// 这一岛的方块变更版本戳，写方块 / 改方块实体时加一。
    ///
    /// This island's block-change stamp, bumped on block and block-entity writes.
    pub(crate) block_change_stamp: &'a std::cell::Cell<u64>,
    /// `Level.getSeaLevel()`：这一维度的海平面。超平坦是 -63，其余是 63。
    ///
    /// `Level.getSeaLevel()` for this dimension. -63 for superflat and 63 otherwise.
    pub(crate) sea_level: i32,
    /// 这个岛所在维度的事实表，`Level::dimension` 给方块层。
    ///
    /// The island's dimension facts, handed to the block layer by `Level::dimension`.
    pub(crate) dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    /// 计分板：玩家和生物的队伍（`TargetGoal` 的同队判断）。
    pub(crate) scoreboard: &'a crate::scoreboard::Scoreboard,
    /// `GameRules.PVP`，`ServerPlayer.canHarmPlayer` 用。
    ///
    /// `GameRules.PVP`, read by `ServerPlayer.canHarmPlayer`.
    pub(crate) pvp: bool,
    /// 这一刻的难度 ID，权威副本在 `GlobalView`。
    pub(crate) difficulty: crate::world_state::Difficulty,
    /// 这一维度的世界边界快照，`Level.getWorldBorder()`。
    ///
    /// This dimension's world-border snapshot, `Level.getWorldBorder()`.
    pub(crate) world_border: &'a WorldBorder,
    pub(crate) command_blocks:
        &'a mut crate::pos_map::PosMap<crate::command_block::CommandBlockData>,
    /// 岛的时钟，排开合人数的定期复核用。
    ///
    /// The island clock, used to schedule container opener rechecks.
    pub(crate) tick: crate::region::RegionTick,
    /// 这一刻哪些区块参与各阶段。无限超平坦模式下恒为真。
    pub(crate) tick_levels: &'a TickLevels,
    /// 「改过没存」的标记，方块逻辑的每一次写都在这里登记。
    pub(crate) dirty: &'a mut crate::region::dirty::Dirty,
    /// 按区块统计三个方块侧阶段时用的剖析器。默认关闭，`None` 时 `observe` 直接返回。
    pub(crate) chunk_profiler: Option<&'a crate::profiler::Profiler>,
    /// 第 2 步的划分 / 越界统计。默认关闭，两个开关都关时 `observe` 只看两个
    /// `Option`，方块逻辑的读写完全不受影响；`World::new` 也只问一次布尔值。
    pub(crate) partition_profiler: Option<&'a crate::profiler::Profiler>,
    /// `halo = 1 / 2` 两套划分，观察点据此判断触发碰到的区块在不在范围内。
    pub(crate) partitions: &'a [crate::region::partition::Partition],
    /// 允许当场结算玩家伤害的连接和状态。 / Connections and state for immediate player damage.
    pub(crate) player_side: Option<PlayerSide<'a>>,
    /// 并行提交时暂存，运行玩家近战时移入 player_side。
    /// Parked during parallel commit and lent to player melee.
    pub(crate) melee_player_side: Option<PlayerSide<'a>>,
}

/// [`RegionLevel::player_side`]：玩家受伤链路在玩家表之外要用的连接、音效种子和规则。
pub(crate) struct PlayerSide<'a> {
    pub(crate) tracking: &'a mut crate::entity_tracking::EntityTracking,
    pub(crate) grid: &'a mut crate::player_grid::PlayerGrid,
    pub(crate) tick: crate::region::RegionTick,
    pub(crate) dimension_requests: &'a mut Vec<crate::dimension_change::DimensionRequest>,
    pub(crate) links: &'a mut crate::links::Links,
    pub(crate) sound_seeds: &'a LevelRandom,
    pub(crate) rules: &'a crate::gamerules::GameRuleSet,
    /// 精确驱动的实体循环把受伤产生的进度事件也攒回区域队列。
    pub(crate) neutral_deaths: &'a mut Vec<mc_bamboo_blocks::entity::mob::neutral::PlayerDeath>,
    pub(crate) pending_triggers: &'a mut Vec<crate::advancement_triggers::PendingEvent>,
    /// 图腾的随机传送排进区域队列（[`crate::region::Region::pending_totem_teleports`]）。
    ///
    /// Totem random teleports queue on the region
    /// ([`crate::region::Region::pending_totem_teleports`]).
    pub(crate) totem_teleports: &'a mut Vec<crate::player_totem::PendingTeleport>,
    /// 活塞正在推的那名玩家的 `applyEffectsFromBlocks`，推完由 `finish_contacts` 收尾。
    ///
    /// The `applyEffectsFromBlocks` of the player a piston is pushing, closed by
    /// `finish_contacts`.
    pub(crate) push_effects: Option<crate::player_environment::PushEffects>,
}

impl LevelTables for RegionLevel<'_> {
    fn block_entities_table(&self) -> &BlockEntities {
        self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        self.block_events
    }

    fn game_event_listeners(
        &self,
    ) -> Option<&mc_bamboo_blocks::game_event::registry::GameEventListeners> {
        Some(self.game_event_listeners)
    }

    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut mc_bamboo_blocks::game_event::registry::GameEventListeners> {
        Some(self.game_event_listeners)
    }

    fn redstone_table(&self) -> &RedstoneMemory {
        self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut RedstoneMemory {
        self.redstone
    }

    fn mark_chunk_dirty(&mut self, pos: ChunkPos) {
        self.dirty.mark(pos);
    }
}

impl EntityTables for RegionLevel<'_> {
    fn entities_table(&self) -> &EntityStore {
        self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        self.entities
    }

    /// 实体改动只记进实体那一份的集合：官方实体不在区块里，实体动了不会让区块变脏。
    /// Entity changes only go to the entity-file set: vanilla entities live
    /// outside the chunk, so an entity change never makes the chunk dirty.
    fn mark_chunk_dirty(&mut self, pos: ChunkPos) {
        self.dirty.mark_entities(pos);
    }
}

impl RegionLevel<'_> {
    #[inline]
    fn has_game_event_observers(&self) -> bool {
        self.game_event_listeners.has_observers()
    }

    /// 在当前方块世界或实体刻里结算伤害并生成蠹虫。
    /// Resolve player damage and any silverfish spawns in the active block or entity tick.
    pub(crate) fn with_hurt_parts<R>(
        &mut self,
        attacker: Option<&mc_bamboo_blocks::entity::EntityPublic>,
        defer_health: bool,
        run: impl FnOnce(&mut crate::player_hurt::HurtParts<'_>) -> R,
    ) -> Option<R> {
        let has_game_event_observers = self.has_game_event_observers();
        let side = self.player_side.as_mut()?;
        let mut parts = crate::player_hurt::HurtParts {
            hook_mask: self.hook_mask,
            extended_hooks: self.extended_hooks,
            plugins: self.plugins,
            now: &self.loot_global.time.0,
            dim: self.dimension.dim,
            players: self.players.players_mut(),
            links: &mut *side.links,
            sound_seeds: side.sound_seeds,
            level_random: self.random,
            entities: &mut *self.entities,
            difficulty: self.difficulty as i32,
            rules: side.rules,
            scoreboard: self.scoreboard,
            attacker,
            defer_health,
            neutral_deaths: side.neutral_deaths,
            pending_triggers: Some(side.pending_triggers),
            item_blocked: None,
            infested: Vec::new(),
            totem_teleports: Some(&mut *side.totem_teleports),
            has_game_event_observers,
            game_events: Vec::new(),
        };
        let outcome = run(&mut parts);
        let infested = std::mem::take(&mut parts.infested);
        for spawn in &infested {
            mc_bamboo_blocks::entity::mob::trial_effects::spawn_silverfish(self, spawn);
        }
        Some(outcome)
    }

    /// 离床后先更新位置，再结算已经通过判定的伤害。
    /// Apply the bed exit position before settling the accepted hit.
    pub(crate) fn dismount_after_hit(
        &mut self,
        id: PlayerId,
        spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    ) {
        if let Some(side) = self.player_side.as_mut()
            && let Some(player) = self.players.players_mut().get_mut(&id)
        {
            crate::sleep::dismount(player, side.links, side.grid, side.tick, spot);
        }
    }

    /// 官方 `Block.playerWillDestroy` 读挖矿者的主手物品；这里在破坏之前把它挂到这次
    /// 的方块世界上。别的破坏路径不调用，看到的仍是空手。
    ///
    /// Vanilla `Block.playerWillDestroy` reads the breaker's main-hand item; attach it to
    /// this block world before the break. Other break paths leave it empty.
    pub(crate) fn set_break_tool(&mut self, tool: mc_bamboo_protocol::item::ItemStack) {
        self.break_tool = tool;
    }

    #[inline]
    fn spawn_timelines(&self) -> Option<&mc_bamboo_data::timeline::TimelineSet> {
        self.loot_global
            .data
            .bound
            .registries
            .as_ref()?
            .timelines
            .as_deref()
    }

    // 官方 overlay 按分类和实体键覆盖。只取调用方要的那一项，避免合并整张表。
    // Overlay replaces categories and cost keys. Resolve just the requested entry.
    #[cold]
    fn spawn_track<'a, T: Copy>(
        &self,
        set: &'a mc_bamboo_data::timeline::TimelineSet,
        empty: T,
        read: impl Fn(&'a mc_bamboo_data::timeline::SpawnFrame) -> Option<T>,
    ) -> Option<T> {
        use mc_bamboo_data::timeline::{Attribute, Modifier, Value};
        let mut result = None;
        for timeline in set.for_dimension(self.dimension().type_key) {
            let Some(track) = timeline.track(Attribute::NaturalMobSpawns) else {
                continue;
            };
            let ticks = set.ticks(&timeline.clock, self.clock_ticks);
            let Value::Spawns(id) =
                mc_bamboo_blocks::timeline::sample(track, timeline.period, ticks)
            else {
                continue;
            };
            let Some(frame) = timeline.spawns.get(id as usize) else {
                continue;
            };
            if track.modifier == Modifier::Override {
                result = Some(empty);
            }
            result = read(frame).or(result);
        }
        result
    }

    /// 这一维度的群系查询（`Level.getBiome` / `getNoiseBiome`），读的是同一份区块表。
    ///
    /// This dimension's biome queries (`Level.getBiome` / `getNoiseBiome`) over the same
    /// chunk table.
    fn biomes(&self) -> crate::biome_lookup::LevelBiomes<'_> {
        crate::biome_lookup::LevelBiomes::with_zoom_seed(
            &self.chunks,
            self.world_gen,
            self.biome_zoom_seed,
        )
    }

    /// 这一格（以及双箱另一半）的容器内容可能变了：叫醒关注它的睡眠方块实体。
    /// 和 `Region::touch` 是同一条规则，方块逻辑直接写上层表时走这里。
    fn notify_container(&mut self, pos: BlockPos) {
        self.block_entities.notify_cell(pos);
        if let Some(pair) = self.container_pair(pos) {
            for other in [pair.first, pair.second] {
                if other != pos {
                    self.block_entities.notify_cell(other);
                }
            }
        }
    }

    /// Only a double chest has a second cell. A watcher in another chunk
    /// must not turn every block update into a container scan and allocation.
    fn container_pair(&self, pos: BlockPos) -> Option<crate::container::DoubleChest> {
        let state = BlockState(self.chunks.block(pos)?);
        if !state.is_a(mc_bamboo_data::BlockAncestor::ChestBlock)
            || crate::container::kind_of(state) != Some(ContainerKind::Chest)
        {
            return None;
        }
        crate::container::chest_shape_with(&self.chunks, pos, true)
            .ok()
            .flatten()
    }
}

mod farm_loot;
mod player_table;

pub(crate) use player_table::PlayerTable;

impl RegionLevel<'_> {
    fn saved_map(&self, id: i32) -> Option<&crate::map::MapItemSavedData> {
        self.crafted_maps
            .iter()
            .rev()
            .find(|(key, _)| *key == id)
            .map(|(_, map)| map.as_ref())
            .or_else(|| self.loot_global.maps.get(id))
    }
}

impl Level for RegionLevel<'_> {
    fn logs_writes(&self) -> bool {
        self.changes.log.is_some()
    }

    fn blame(&mut self, blame: Blame) -> Blame {
        self.changes.blame(blame)
    }

    fn locates_structures(&self) -> bool {
        self.world_gen.generate_structures
    }

    fn player_footing(&self, uid: i32) -> (bool, Option<BlockPos>) {
        self.players
            .get(&PlayerId(uid))
            .map_or((false, None), |p| (p.on_ground, p.motion.supporting_block))
    }

    fn sting_player_now(&mut self, target: i32) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target)) {
            player.stingers.add();
        }
    }

    fn falling_portal_target(
        &self,
        kind: mc_bamboo_blocks::portal_travel::PortalKind,
        passengers: &[i32],
    ) -> Option<mc_bamboo_core::DimId> {
        use mc_bamboo_blocks::portal_travel::PortalKind;
        use mc_bamboo_core::DimId;
        match kind {
            PortalKind::EndGateway => return Some(self.dimension.dim),
            PortalKind::Nether => {
                let to = crate::nether_portal::other_side(self.dimension.dim);
                return crate::nether_portal::allows_target(self.loot_global, to).then_some(to);
            }
            PortalKind::End if self.dimension.dim != DimId::End => return Some(DimId::End),
            PortalKind::End => {}
        }
        let to = self.loot_global.spawn.dim;
        if to == DimId::Overworld
            && passengers.iter().any(|&uid| {
                self.players
                    .get(&PlayerId(uid))
                    .is_some_and(|p| !p.carried_save.seen_credits())
            })
        {
            return None;
        }
        Some(to)
    }

    fn has_tracking_players(&self, uid: i32) -> bool {
        self.player_side
            .as_ref()
            .or(self.melee_player_side.as_ref())
            .is_some_and(|side| side.tracking.has_viewers(uid))
    }

    fn on_tracking_end(&mut self, uid: i32, effects: &mut Vec<mc_bamboo_blocks::Effect>) {
        // 不提前取走离场事件。只有发包时才消费它们，未交付的效果仍可在同步时补发。
        // Leave events in the store until delivery so sync can still flush an unconsumed batch.
        if effects.is_empty()
            && let Some(side) = self
                .player_side
                .as_mut()
                .or(self.melee_player_side.as_mut())
            && !self.entities.has_departed_events(uid)
        {
            side.tracking.remove(uid, side.links);
        } else {
            // 方块和命令的世界没有借连接，第一条效果也要排入移除。
            // Block and command worlds borrow no links, even for the first effect.
            effects.push(mc_bamboo_blocks::Effect::EndTracking(uid));
        }
    }

    fn stick_arrow_in_player_now(&mut self, target: i32) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target)) {
            player.arrows.add();
        }
    }

    fn warden_attack_now(
        &mut self,
        uid: i32,
        at: mc_bamboo_core::Vec3,
        pitch: Option<f32>,
    ) -> bool {
        use mc_bamboo_protocol::packet::play::{EntityEvent, Sound};
        let Some(side) = self
            .player_side
            .as_mut()
            .or(self.melee_player_side.as_mut())
        else {
            return false;
        };
        let animation = EntityEvent {
            entity_id: uid,
            event: 4,
        };
        for watcher in side.tracking.seen_by(uid) {
            side.links.send(watcher, &animation);
        }
        if let Some(pitch) = pitch {
            let impact = Sound {
                sound: i32::from(mc_bamboo_data::sounds::sound_event(
                    "minecraft:entity.warden.attack_impact",
                )),
                inline: None,
                source: mc_bamboo_data::sounds::HOSTILE,
                x: at.x,
                y: at.y,
                z: at.z,
                volume: 10.0,
                pitch,
                seed: side.sound_seeds.source().next_long(),
            };
            crate::interaction::send_sound_to(&self.players, side.links, None, &impact);
        }
        true
    }

    fn set_parallel_melee_players(&mut self, enabled: bool) -> bool {
        let (from, to) = if enabled {
            (&mut self.melee_player_side, &mut self.player_side)
        } else {
            (&mut self.player_side, &mut self.melee_player_side)
        };
        if from.is_none() {
            return false;
        }
        #[cfg(test)]
        if enabled {
            SERIAL_MELEE_COMMITS.set(SERIAL_MELEE_COMMITS.get() + 1);
        }
        *to = from.take();
        true
    }

    fn teleport_player_now(
        &mut self,
        target: i32,
        position: Vec3,
        portal_cooldown: bool,
    ) -> Option<mc_bamboo_blocks::entity::thrown_egg::PearlTeleport> {
        // 插件回调需要完整区域，留给原来的落地入口。
        // Plugin callbacks need the full region at the existing landing entry.
        let id = PlayerId(target);
        let side = self.player_side.as_mut()?;
        if self.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_TELEPORT) != 0
            || self
                .extended_hooks
                .contains(mc_bamboo_plugin::abi::REGION_CROSS)
            || !self
                .chunks
                .is_loaded(ChunkPos::containing(position.x, position.z))
            || !side.links.is_open(id)
        {
            return None;
        }
        let player = self.players.players_mut().get_mut(&id)?;
        if player.dead || player.health.health <= 0.0 || player.sleep.is_some() {
            return None;
        }
        let mut result = mc_bamboo_blocks::entity::thrown_egg::PearlTeleport::default();
        if player.riding.is_passenger() {
            if self.entities.hooks.mask & mc_bamboo_blocks::entity::hooks::RIDE != 0 {
                return None;
            }
            let (vehicle, sound) = crate::riding::detach_rider(self.entities, player, 0)?;
            result.dismounted_at = self.entities.public_at(vehicle).map(|row| row.position);
            result.cushion_sound = sound.is_some();
            crate::riding::after_remove_vehicle(self.entities, side.links, id, vehicle);
        }
        if portal_cooldown {
            player.portal.cooldown =
                mc_bamboo_blocks::portal_travel::DelayKind::Player.dimension_changing_delay();
        }
        crate::ender_pearl::teleport_unmounted(player, side.links, side.grid, side.tick, position);
        player.carried_save.reset_impulse_context();
        player.motion.travel_active = true;
        Some(result)
    }

    fn routes_pearl_impacts(&self) -> bool {
        true
    }
    fn map_scale(&self, id: i32) -> Option<i8> {
        self.saved_map(id).map(|map| map.scale)
    }

    fn process_crafted_map(&mut self, stack: &mut mc_bamboo_protocol::item::ItemStack) {
        if let Some((id, mut data)) =
            crate::map::prepare_crafted_map(stack, &self.loot_global.maps.index, |id| {
                self.saved_map(id)
            })
        {
            data.dirty = true;
            self.crafted_maps.push((id, std::sync::Arc::new(data)));
        }
    }

    fn push_players(
        &mut self,
    ) -> Option<&mut dyn mc_bamboo_blocks::world::block_push::PushPlayers> {
        self.player_side.as_ref()?;
        Some(self)
    }

    fn warn_warden(
        &mut self,
        pos: BlockPos,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<i32> {
        use mc_bamboo_blocks::behaviour::misc::warden::PLAYER_SEARCH_RADIUS;
        let target = PlayerId(target);
        let mut tracker = self.players.get(&target)?.warden_spawn_tracker;
        let area = Aabb::new(-23.5, -23.5, -23.5, 24.5, 24.5, 24.5).at(pos);
        let mut warden = false;
        self.entities
            .for_each_of_types_in(area, &[entity_type::WARDEN], &mut |entity| {
                warden |= !entity.removed
            });
        if warden {
            return None;
        }
        let center = area.center();
        let nearby = |player: &Player| {
            player.id == target
                || (!player.dead
                    && player.health.health > 0.0
                    && !player.absent()
                    && player.position().distance_to_sqr(center)
                        < PLAYER_SEARCH_RADIUS * PLAYER_SEARCH_RADIUS)
        };
        for player in self.players.values().filter(|p| nearby(p)) {
            let other = player.warden_spawn_tracker;
            if other.on_cooldown() {
                return None;
            }
            if other.warning_level() > tracker.warning_level() {
                tracker = other;
            }
        }
        let level = tracker.try_warn()?;
        for player in self
            .players
            .players_mut()
            .values_mut()
            .filter(|p| nearby(p))
        {
            player.warden_spawn_tracker = tracker;
        }
        Some(level)
    }

    fn world_border(&self) -> WorldBorder {
        self.world_border.clone()
    }

    /// 官方 `isUnderSpawnProtection`：只有玩家受保护，别的实体 ID 不在玩家表里，恒为假。
    ///
    /// Official `isUnderSpawnProtection`: only players are protected; any other entity id
    /// is not in the player table and is never protected.
    fn spawn_protected(&self, player: mc_bamboo_blocks::entity::EntityUid, pos: BlockPos) -> bool {
        self.players.contains_key(&PlayerId(player))
            && crate::spawn_protection::protects_in(
                &self.chunks,
                self.loot_global,
                &self.players,
                PlayerId(player),
                pos,
            )
    }

    fn chunk_ticks_blocks(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.chunk_ticks_blocks(chunk)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.chunk_ticks_entities(chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        self.tick_levels.entity_listed(chunk)
    }

    fn chunk_is_loaded(&self, chunk: ChunkPos) -> bool {
        self.chunks.is_loaded(chunk)
    }

    /// 官方 `PoiManager.getInRange(#bee_home, center, radius, ANY)`：`beehive` /
    /// `bee_nest` 两类 POI 的全部位置，保持官方遍历序。精确驱动读的是本岛
    /// `PoiStore` 的当前状态（放 / 挖蜂巢时同刻登记）。
    ///
    /// Vanilla `PoiManager.getInRange(#bee_home, center, radius, ANY)`: all
    /// `beehive` / `bee_nest` POIs in official traversal order, read from the
    /// island's live `PoiStore`.
    fn beehives_near(&self, center: BlockPos, radius: i32) -> Vec<BlockPos> {
        crate::poi_query::bee_homes_in_range(&*self.poi, center, radius)
            .into_iter()
            .map(|(_, pos)| pos)
            .collect()
    }

    /// 本岛的玩家。官方 `ServerLevel.players()` 不过滤旁观者和死亡状态，
    /// 具体调用方各自用 `NO_SPECTATORS` / `TargetingConditions` 过滤。
    ///
    /// This island's players. `ServerLevel.players()` does not filter
    /// spectators or dead players; each caller applies its own predicates.
    fn player_on_climbable(&self, view: &mc_bamboo_blocks::entity::ctx::PlayerView) -> bool {
        self.players.get(&PlayerId(view.uid)).is_some_and(|player| {
            crate::player_glide::on_climbable_for_push(
                player,
                &crate::player_move::PlayerBlocks::new(&self.chunks, self.block_entities),
            )
        })
    }

    fn patrol_players(&self, visit: &mut dyn FnMut(u64, mc_bamboo_core::Vec3, bool)) {
        for p in self.players.values() {
            visit(p.join_order, p.position(), p.absent());
        }
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&mc_bamboo_blocks::entity::ctx::PlayerView)) {
        for view in self.players.views() {
            visit(view);
        }
    }

    fn player_view(
        &self,
        uid: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<mc_bamboo_blocks::entity::ctx::PlayerView> {
        self.players.view(uid).copied()
    }

    /// `Entity.isInWaterOrRain()`：玩家碰撞盒接触 `#water`，或脚下 / 碰撞盒顶上在下雨。
    /// 水由 `Region` 的区块表读，雨走方块层自己的天气 / 高度图 / 群系判定。
    ///
    /// `Entity.isInWaterOrRain()`: the player's box touches `#water` or rain falls
    /// at the feet / bounding-box top.
    fn player_in_water_or_rain(&self, view: &mc_bamboo_blocks::entity::ctx::PlayerView) -> bool {
        let Some(player) = self.players.get(&PlayerId(view.uid)) else {
            return false;
        };
        let position = player.position();
        let eye_y = position.y + player.eye_height();
        let in_water = crate::player_environment::EnvironmentView::new(&self.chunks)
            .body_states(position, eye_y)
            .iter()
            .any(|(state, _)| {
                state
                    .fluid()
                    .is_tagged(mc_bamboo_data::tags::fluid_tags::WATER)
            });
        if in_water {
            return true;
        }
        let feet = BlockPos::containing(position);
        let top = BlockPos::containing(Vec3::new(
            position.x,
            position.y + f64::from(view.height),
            position.z,
        ));
        mc_bamboo_blocks::Level::is_raining_at(self, feet)
            || mc_bamboo_blocks::Level::is_raining_at(self, top)
    }

    fn player_visibility_equipment(
        &self,
        uid: mc_bamboo_blocks::entity::EntityUid,
    ) -> [Option<&ItemStack>; 8] {
        self.players
            .get(&PlayerId(uid))
            .map_or([None; 8], |player| player.inventory.visibility_equipment())
    }

    /// 物品栏菜单的 36–44 格就是官方 `Inventory` 的 0–8 格。
    ///
    /// Inventory menu slots 36–44 are vanilla `Inventory` slots 0–8.
    fn player_hotbar(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> Option<[ItemStack; 9]> {
        let player = self.players.get(&PlayerId(uid))?;
        Some(std::array::from_fn(|slot| {
            player.inventory.slots[crate::inventory::HOTBAR_START + slot].clone()
        }))
    }

    fn player_section_order(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> u64 {
        self.players
            .get(&PlayerId(uid))
            .map_or(0, |player| player.push_order)
    }

    fn player_is_op(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> bool {
        self.players
            .get(&PlayerId(uid))
            .is_some_and(|player| player.is_op)
    }

    /// `LivingEntity.isSleeping()`：玩家 `sleep` 非空就是在床上。
    fn player_sleeping(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> bool {
        self.players
            .get(&PlayerId(uid))
            .is_some_and(|player| player.sleep.is_some())
    }

    fn player_sleep_timer(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> i32 {
        self.players
            .get(&PlayerId(uid))
            .map_or(0, |player| player.sleep_timer())
    }

    fn player_catalyst_experience(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> Option<i32> {
        let player = self.players.get(&PlayerId(uid))?;
        if player.skip_drop_experience {
            return None;
        }
        let keep_inventory = self
            .loot_global
            .rules
            .bool(mc_bamboo_data::gamerules::KEEP_INVENTORY);
        if keep_inventory || player.game_mode == GameMode::Spectator {
            Some(0)
        } else {
            Some(player.experience.level.saturating_mul(7).min(100))
        }
    }

    fn mark_player_experience_consumed(&mut self, uid: mc_bamboo_blocks::entity::EntityUid) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) {
            player.skip_drop_experience = true;
        }
    }

    fn player_can_eat(&self, uid: mc_bamboo_blocks::entity::EntityUid) -> bool {
        // `abilities.invulnerable || foodData.needsFood()`。不是玩家的照缺省放行。
        // `abilities.invulnerable || foodData.needsFood()`; anything that is no player passes
        // like the default.
        self.players.get(&PlayerId(uid)).is_none_or(|player| {
            matches!(player.game_mode, GameMode::Creative | GameMode::Spectator)
                || player.health.food.food_level < 20
        })
    }

    fn feed_player(
        &mut self,
        uid: mc_bamboo_blocks::entity::EntityUid,
        nutrition: i32,
        saturation_modifier: f32,
    ) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) {
            crate::player_effects::eat_in(
                player,
                nutrition,
                saturation_modifier,
                *self.hook_mask,
                self.plugins,
                self.loot_global.time.0,
            );
        }
    }

    /// `Mob.equip(EquipmentTable)`：按装备表给一只还没进世界的生物套上装备。
    ///
    /// 官方先给八个槽设掉落几率（`slot_drop_chances`，缺省 0，也接受一个浮点值表示
    /// 所有槽同一个值），再滚战利品表，每件走 `Mob.equipItemIfPossible`：能穿才套，
    /// 套上后 `setGuaranteedDrop` 把掉落几率设成 2.0（必掉），换上更好的一件时旧的那件
    /// 按掉落几率掉出来（返回给调用方 `spawnAtLocation`）。
    fn equip_mob(
        &mut self,
        entity: &mut mc_bamboo_blocks::entity::Entity,
        equipment: &Tag,
    ) -> Vec<ItemStack> {
        use mc_bamboo_blocks::entity::mob::equipment::{SLOTS, slot_name};

        let Tag::Compound(values) = equipment else {
            return Vec::new();
        };
        let get = |key: &str| {
            values
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
        };
        let Some(Tag::String(loot_table)) = get("loot_table") else {
            return Vec::new();
        };
        let mut chances = std::collections::BTreeMap::new();
        match get("slot_drop_chances") {
            Some(Tag::Compound(entries)) => {
                for (name, value) in entries {
                    if let Ok(chance) = mc_bamboo_blocks::archive::tag::java_f32(value) {
                        chances.insert(name.clone(), chance);
                    }
                }
            }
            // `DROP_CHANCES_CODEC` 也接受一个浮点：所有槽同一个值。
            Some(value) => {
                if let Ok(chance) = mc_bamboo_blocks::archive::tag::java_f32(value) {
                    for slot in SLOTS {
                        chances.insert(slot_name(slot).to_owned(), chance);
                    }
                }
            }
            None => {}
        }
        let Some(mob_type) = entity.kind.mob().map(|mob| mob.mob_type) else {
            return Vec::new();
        };
        let origin =
            mc_bamboo_loot::Position::new(entity.position.x, entity.position.y, entity.position.z);
        // 生物自己的随机源按值拷出，打完后写回：`equipItemIfPossible` 的掉落判定取它。
        let mut random = entity.random;
        let mut dropped = Vec::new();
        {
            let mob = entity.kind.mob_mut().expect("mob type checked above");
            for slot in SLOTS {
                mob.equipment
                    .set_drop_chance(slot, chances.get(slot_name(slot)).copied().unwrap_or(0.0));
            }
        }
        let Ok(table) = self.loot_global.data.loot.table(loot_table) else {
            return Vec::new();
        };
        let level =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let mut params = mc_bamboo_loot::LootParams::new(0.0);
        params.level = Some(&level);
        params.this_entity = Some(mc_bamboo_loot::EntityView::new(mob_type.entity_type()));
        params.origin = Some(origin);
        let Ok(stacks) = table.get_random_items(&params, self.random.source()) else {
            return Vec::new();
        };
        {
            let mob = entity.kind.mob_mut().expect("mob type checked above");
            for stack in stacks {
                let stack = crate::loot_stacks::loot_stack(&stack);
                let (_, replaced) = mob.equip_item_if_possible(&mut random, stack);
                if let Some(replaced) = replaced {
                    dropped.push(replaced);
                }
            }
        }
        entity.random = random;
        dropped
    }

    fn trial_spawner_players(
        &self,
        pos: BlockPos,
        range: f64,
    ) -> Vec<mc_bamboo_blocks::level::TrialSpawnerPlayer> {
        use mc_bamboo_data::registries::mob_effect;
        // `PlayerDetector.NO_CREATIVE_PLAYERS`：排除创造和旁观，按脚底整块算距离。
        // `PlayerDetector.NO_CREATIVE_PLAYERS`: no creative or spectator, distance by feet block.
        let mut out = Vec::new();
        for player in self.players.values() {
            let position = player.position();
            if !mc_bamboo_blocks::level::trial_spawner_detects(
                pos,
                range,
                position,
                player.game_mode == GameMode::Creative,
                player.absent(),
            ) {
                continue;
            }
            let eye = Vec3::new(position.x, position.y + player.eye_height(), position.z);
            out.push(mc_bamboo_blocks::level::TrialSpawnerPlayer {
                uuid: *player.uuid.as_bytes(),
                trial_omen: player.effects.has(mob_effect::TRIAL_OMEN),
                bad_omen_amplifier: player.effects.amplifier(mob_effect::BAD_OMEN),
                eye_position: eye,
            });
        }
        out
    }

    fn trial_spawner_mob_untracked(&self, uuid: [u8; 16], pos: BlockPos) -> bool {
        let Some(public) = self
            .entities
            .uid_by_uuid(&uuid)
            .and_then(|uid| self.entities.public_at(uid))
        else {
            return true;
        };
        // `TrialSpawner.shouldMobBeUntracked`：`!entity.isAlive() || blockPosition().distSqr(pos) > 47²`。
        let alive = !public.removed
            && match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => mob.health > 0.0,
                _ => true,
            };
        if !alive {
            return true;
        }
        let mob = public.block_position();
        let dx = i64::from(mob.x - pos.x);
        let dy = i64::from(mob.y - pos.y);
        let dz = i64::from(mob.z - pos.z);
        dx * dx + dy * dy + dz * dz > 2_209
    }

    fn trial_spawner_discard_mobs(&mut self, mobs: &[[u8; 16]]) {
        let doomed: std::collections::BTreeSet<_> = mobs
            .iter()
            .filter_map(|uuid| self.entities.uid_by_uuid(uuid))
            .filter(|&uid| {
                self.entities.public_at(uid).is_some_and(|public| {
                    matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_))
                })
            })
            .collect();
        for uid in doomed {
            let _ = mc_bamboo_blocks::level::LevelEntities::discard_entity(self, uid);
        }
    }

    fn trial_spawner_dispensing(
        &mut self,
        pos: BlockPos,
        loot_table: &str,
    ) -> Vec<(mc_bamboo_protocol::item::ItemStack, i32)> {
        let Ok(table) = self.loot_global.data.loot.table(loot_table) else {
            return Vec::new();
        };
        // `lowResolutionPosition(level, pos)`：坐标分别除以 30 / 20 / 30 后 floor，
        // `level.getSeed() + blockPos.asLong()` 就是 `LootTable.getRandomItems(params, seed)`。
        let low = BlockPos::new(
            (pos.x as f32 / 30.0).floor() as i32,
            (pos.y as f32 / 20.0).floor() as i32,
            (pos.z as f32 / 30.0).floor() as i32,
        );
        let seed = self.world_seed.wrapping_add(low.pack());
        let level =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let mut params = mc_bamboo_loot::LootParams::new(0.0);
        params.level = Some(&level);
        let Ok(stacks) = table.get_random_items_with_seed(
            &params,
            seed,
            Some(self.loot_sequences),
            self.random.source(),
        ) else {
            return Vec::new();
        };
        stacks
            .into_iter()
            .map(|mut stack| {
                let weight = stack.count.max(0);
                stack.count = 1;
                (crate::loot_stacks::loot_stack(&stack), weight)
            })
            .collect()
    }

    fn trial_spawner_eject_reward(&mut self, pos: BlockPos, loot_table: &str) -> bool {
        let Some(stacks) = self.trial_spawner_reward_items(pos, loot_table) else {
            return false;
        };
        if stacks.is_empty() {
            return false;
        }
        for stack in stacks {
            // `DefaultDispenseItemBehavior.spawnItem(level, stack, 2, UP, atBottomCenterOf(pos).relative(UP, 1.2))`。
            let position = Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 1.2 - 0.125,
                f64::from(pos.z) + 0.5,
            );
            let velocity =
                mc_bamboo_blocks::behaviour::trial_spawner::reward_velocity(self.random.source());
            let uid = mc_bamboo_blocks::level::LevelEntities::spawn_entity(
                self,
                mc_bamboo_blocks::entity::Entity::ground_item(position, stack),
            );
            mc_bamboo_blocks::level::LevelEntities::with_entity_mut(self, uid, &mut |entity| {
                entity.delta = velocity;
            });
        }
        true
    }

    fn trial_spawner_reward_items(
        &mut self,
        _pos: BlockPos,
        loot_table: &str,
    ) -> Option<Vec<ItemStack>> {
        let Ok(table) = self.loot_global.data.loot.table(loot_table) else {
            return None;
        };
        let level =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let mut params = mc_bamboo_loot::LootParams::new(0.0);
        params.level = Some(&level);
        // `TrialSpawner.ejectReward`：`LootTable.getRandomItems(params)` 不带显式随机源，
        // 走表的 `random_sequence`，不消耗 `level.random`。
        // `TrialSpawner.ejectReward`: `LootTable.getRandomItems(params)` uses the table's
        // `random_sequence` instead of consuming `level.random`.
        let stacks = table
            .get_random_items_with_seed(&params, 0, Some(self.loot_sequences), self.random.source())
            .ok()?;
        Some(stacks.iter().map(crate::loot_stacks::loot_stack).collect())
    }

    fn vault_players(&self, pos: BlockPos, range: f64) -> Vec<[u8; 16]> {
        // `PlayerDetector.INCLUDING_CREATIVE_PLAYERS`：`blockPosition().closerThan(pos,range)`
        // 用整块坐标平方距离、`< range²`，只排除旁观者，创造模式也算。
        let squared = range * range;
        self.players
            .values()
            .filter(|player| !player.absent())
            .filter(|player| {
                let block = BlockPos::containing(player.position());
                let dx = i64::from(block.x - pos.x);
                let dy = i64::from(block.y - pos.y);
                let dz = i64::from(block.z - pos.z);
                ((dx * dx + dy * dy + dz * dz) as f64) < squared
            })
            .map(|player| *player.uuid.as_bytes())
            .collect()
    }

    fn vault_resolve_reward(
        &mut self,
        pos: BlockPos,
        player: [u8; 16],
        key: &ItemStack,
        loot_table: &str,
    ) -> Vec<ItemStack> {
        let Ok(table) = self.loot_global.data.loot.table(loot_table) else {
            return Vec::new();
        };
        // `resolveItemsToEject`：VAULT 参数集（ORIGIN / luck / THIS_ENTITY / TOOL），
        // 官方 `getRandomItems(params)` 不带显式随机源，走表的 `random_sequence`。
        let mut params =
            mc_bamboo_loot::LootParams::new(0.0).with_origin(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ));
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        params.level = Some(&view);
        params.tool = Some(game_stack_to_loot(key));
        params.this_entity = Some(
            self.players
                .values()
                .find(|p| p.uuid.as_bytes() == &player)
                .map(|p| self.player_loot_view(p))
                .unwrap_or_else(|| mc_bamboo_loot::EntityView::new(entity_type::PLAYER)),
        );
        let Ok(stacks) = table.get_random_items_with_seed(
            &params,
            0,
            Some(self.loot_sequences),
            self.random.source(),
        ) else {
            return Vec::new();
        };
        stacks.iter().map(crate::loot_stacks::loot_stack).collect()
    }

    /// `Block.dropFromBlockInteractLootTable`：`block_interact` 参数集，没有工具，
    /// `getRandomItems(params)` 走表自己的随机序列。
    ///
    /// The `block_interact` parameter set without a tool; the table's own random sequence.
    fn block_interact_loot(
        &mut self,
        table: &str,
        state: BlockState,
        pos: BlockPos,
        interacting: Option<i32>,
    ) -> Vec<ItemStack> {
        let Ok(table) = self.loot_global.data.loot.table(table) else {
            return Vec::new();
        };
        let block_entity = crate::block_drops::collect_view(
            self.block_items,
            self.containers,
            self.block_entities,
            state,
            pos,
        );
        let interacting = interacting
            .and_then(|uid| self.players.get(&PlayerId(uid)))
            .map(|p| self.player_loot_view(p));
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let params = mc_bamboo_loot::LootParams {
            level: Some(&view),
            origin: Some(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            )),
            block_state: Some(state),
            block_entity,
            interacting_entity: interacting,
            ..Default::default()
        };
        match table.get_random_items_with_seed(
            &params,
            0,
            Some(self.loot_sequences),
            self.random.source(),
        ) {
            Ok(stacks) => stacks.iter().map(crate::loot_stacks::loot_stack).collect(),
            Err(error) => {
                tracing::debug!(%error, "skipping block interact loot");
                Vec::new()
            }
        }
    }

    fn brush_loot(
        &mut self,
        pos: BlockPos,
        table: &str,
        seed: i64,
        player: i32,
        tool: &ItemStack,
    ) -> ItemStack {
        let Ok(table) = self.loot_global.data.loot.table(table) else {
            return ItemStack::empty();
        };
        let player = self.players.get(&PlayerId(player));
        let luck = player.map_or(0.0, |p| {
            p.attributes
                .value(mc_bamboo_data::registries::attribute::LUCK) as f32
        });
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let params = mc_bamboo_loot::LootParams {
            level: Some(&view),
            origin: Some(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            )),
            this_entity: player.map(|p| self.player_loot_view(p)),
            tool: Some(game_stack_to_loot(tool)),
            luck,
            ..Default::default()
        };
        table
            .get_random_items_with_seed(
                &params,
                seed,
                Some(self.loot_sequences),
                self.random.source(),
            )
            .ok()
            .and_then(|stacks| stacks.first().map(crate::loot_stacks::loot_stack))
            .unwrap_or_else(ItemStack::empty)
    }

    fn set_brush_update_tag(&mut self, pos: BlockPos, tag: &Tag) {
        let mut bytes = Vec::new();
        tag.write_network(&mut bytes);
        self.chunks.set_update_tag(pos, Some(bytes));
        self.dirty.mark(pos.chunk());
    }

    fn vault_random_display_item(&mut self, loot_table: &str, pos: BlockPos) -> ItemStack {
        let Ok(table) = self.loot_global.data.loot.table(loot_table) else {
            return ItemStack::empty();
        };
        // `getRandomDisplayItemFromLootTable`：`LootParams(ORIGIN=atCenterOf(pos))`
        // → `getRandomItems(params, level.getRandom())` → `Util.getRandom(list, level.random)`。
        let params =
            mc_bamboo_loot::LootParams::new(0.0).with_origin(mc_bamboo_loot::Position::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ));
        let Ok(stacks) = table.get_random_items(&params, self.random.source()) else {
            return ItemStack::empty();
        };
        if stacks.is_empty() {
            return ItemStack::empty();
        }
        // `Util.getRandom(list, random)` = `list.get(random.nextInt(list.size()))`。
        let index = self.random.source().next_int(stacks.len() as i32) as usize;
        crate::loot_stacks::loot_stack(&stacks[index])
    }

    fn vault_consume_key(&mut self, player: [u8; 16], count: i32) {
        // `ItemStack.consume(count, player)`：生存模式扣主手，创造模式不扣。
        let Some(p) = self
            .players
            .players_mut()
            .values_mut()
            .find(|p| p.uuid.as_bytes() == &player)
        else {
            return;
        };
        if p.game_mode == GameMode::Creative {
            return;
        }
        let slot = p.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        let stack = &mut p.inventory.slots[slot];
        stack.count -= count;
        if stack.is_empty() {
            *stack = ItemStack::empty();
        }
    }

    /// 官方 `EnchantmentHelper.processBlockExperience`，见 [`mc_bamboo_loot::process_block_experience`]。
    ///
    /// Vanilla `EnchantmentHelper.processBlockExperience`; see
    /// [`mc_bamboo_loot::process_block_experience`].
    fn process_block_experience(&mut self, tool: &ItemStack, amount: i32) -> i32 {
        mc_bamboo_loot::process_block_experience(tool, amount)
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.chunks.block(pos).unwrap_or(blocks::VOID_AIR))
    }

    fn with_block_reader(&self, run: &mut dyn FnMut(mc_bamboo_blocks::level::BlockReader<'_>)) {
        let chunks = ChunkStoreRef::new(&self.chunks);
        run(&|pos| BlockState(chunks.block(pos).unwrap_or(blocks::VOID_AIR)));
    }

    fn needs_collision_margin(&self, min: BlockPos, max: BlockPos) -> bool {
        use mc_bamboo_data::{CollisionShapeKind, collision_shape_kind};

        let first = min.chunk();
        let last = max.chunk();
        let bottom = min.y >> 4;
        let top = max.y >> 4;
        if last.x - first.x > 1 || last.z - first.z > 1 || top - bottom > 1 {
            return true;
        }
        for z in first.z..=last.z {
            for x in first.x..=last.x {
                let chunk = self.chunks.chunk(ChunkPos::new(x, z));
                for y in bottom..=top {
                    let Some(index) = chunk.height().section_index(y) else {
                        continue;
                    };
                    if chunk.sections()[index].maybe_has(|state| {
                        match collision_shape_kind(state) {
                            CollisionShapeKind::Empty | CollisionShapeKind::FullBlock => false,
                            _ => {
                                shape::has_large_collision_shape(BlockState(state))
                                    || BlockState(state).is(blocks::MOVING_PISTON)
                            }
                        }
                    }) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        // 没加载的位置写不进去（`/fill` 的范围可以穿过没加载的区块）：不留待存标记、不叫醒
        // 关注者。那里的标记本来就是无效的（取走时按「已加载」滤掉），多岛时它还不属于
        // 任何一个岛，拆岛时没处放。
        // An unloaded position cannot be written (a `/fill` range may pass
        // through unloaded chunks): leave no save mark and wake nobody. Such
        // a mark is void anyway (dropped by the loaded filter when taken) and,
        // with several islands, would belong to no island on a split.
        if !self.chunks.is_loaded(pos.chunk()) {
            return false;
        }
        self.dirty.mark(pos.chunk());
        self.block_entities.notify_cell(pos);
        let previous = self.chunks.block(pos).map(BlockState);
        let written = self.chunks.set_block(pos, state.0);
        if written {
            // `ServerLevel.updatePOIOnBlockStateChange`：旧 / 新状态对应的 POI 类型
            // 相等就什么都不做，否则 remove + add。官方丢进主线程队列异步执行，
            // Bamboo 单世界线程、多岛并行，这里同刻顺序应用（文档里记的已知差异）。
            let old = previous.map_or(mc_bamboo_data::blocks::VOID_AIR, |old| old.0);
            self.poi.on_block_state_change(pos, old, state.0);
            if (old == blocks::LODESTONE) != (state.0 == blocks::LODESTONE) {
                self.changes
                    .lodestones
                    .insert(pos, state.0 == blocks::LODESTONE);
            }
            if let Some(log) = &mut self.changes.log {
                log.note(pos, old, state.0, flags);
            }
        }
        // 官方 `LevelChunk.setBlockState`：换成别的方块时旧的方块实体就没了。
        // 区块里那份 `getUpdateTag` 由 `Chunk::set_block` 自己丢。
        if written && previous.is_some_and(|previous| !previous.is_same_block(state)) {
            if previous.is_some_and(|s| {
                s.is(mc_bamboo_data::blocks::STRUCTURE_BLOCK)
                    || s.is(mc_bamboo_data::blocks::JIGSAW)
            }) {
                self.loot_global
                    .templates
                    .editors
                    .invalidate(self.dimension.dim, pos);
            }
            // 铜傀儡像氧化时方块实体留着，名字也留着。
            // A weathering copper golem statue keeps its block entity, name included.
            if previous
                .is_some_and(|old| !mc_bamboo_blocks::block_entity::keeps_block_entity(state, old))
            {
                self.block_items.remove(&pos);
                // 类型相同时区块里原样保留的那份还在，不去掉的话旧的图案、蜜蜂会跟着存盘回来。
                // The chunk keeps the preserved entry when the type is the same; left there, old
                // patterns or bees would come back through the save.
                if state.has_block_entity() && previous.is_some_and(BlockState::has_block_entity) {
                    self.chunks.take_preserved_block_entity(pos);
                }
            }
        }
        if written {
            crate::command_block::forget_if_replaced(self.command_blocks, pos, previous, state);
        }
        // 官方 `Level.setBlock` 只在 `UPDATE_CLIENTS` 时才 `sendBlockUpdated`，
        // 活塞的移动方块用 `UPDATE_INVISIBLE` 写，客户端会自己播放动画。
        if written && flags & mc_bamboo_blocks::world::UPDATE_CLIENTS != 0 {
            self.changes.changed.push(pos);
        }
        if written {
            bump_block_change_stamp(self.block_change_stamp);
        }
        written
    }

    fn block_change_stamp(&self) -> u64 {
        // 方块写和方块实体形状变化各有一份版本戳，加在一起就是岛级的戳。
        // Block writes and block-entity shape changes each have a stamp; their
        // sum is the island-level stamp.
        self.block_change_stamp
            .get()
            .wrapping_add(self.block_entities.shape_stamp())
    }

    /// 发起者自己也算：客户端预测失败时也会发这个包，不查的话方块会放进玩家身体里。
    /// 官方查的是 `NO_SPECTATORS`，旁观者和从世界里隐掉的人不挡。
    /// The placer counts too: a client that mispredicted still sends the packet. Vanilla looks
    /// for `NO_SPECTATORS`, so spectators and players hidden from the world do not block.
    fn is_unobstructed(&self, boxes: &[Aabb]) -> bool {
        !self.players.values().any(|player| {
            if player.absent() {
                return false;
            }
            let body = player.bounding_box();
            shape::join_is_not_empty(boxes, slice::from_ref(&body), BooleanOp::And)
        })
    }

    fn min_y(&self) -> i32 {
        self.chunks.height().min_y()
    }

    fn max_y(&self) -> i32 {
        self.chunks.height().max_y()
    }

    fn sea_level(&self) -> i32 {
        self.sea_level
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.dimension
    }

    fn enchantment_providers(
        &self,
    ) -> Option<&dyn mc_bamboo_blocks::enchantment::EnchantmentProviders> {
        self.loot_global.data.enchantment_providers()
    }

    fn enchant_mob_spawn_equipment(&self, stack: &mut ItemStack, special: f32) {
        self.enchant_mob_spawn_equipment_from(stack, special, self.random().source());
    }

    fn break_tool_has_enchantment_tag(&self, tag: &str) -> bool {
        crate::block_drops::has_enchantment_tag(&self.break_tool, tag)
    }

    fn enchant_mob_spawn_equipment_from(
        &self,
        stack: &mut ItemStack,
        special: f32,
        random: &dyn mc_bamboo_blocks::random::RandomSource,
    ) {
        if let Some(providers) = self.enchantment_providers() {
            providers.apply("minecraft:mob_spawn_equipment", stack, special, random);
            return;
        }
        enchant_spawn_gear(&self.loot_global.data.loot, stack, special, random);
    }

    fn random(&self) -> &LevelRandom {
        self.random
    }

    fn is_randomly_ticking_section(&self, chunk: ChunkPos, section_y: i32) -> bool {
        self.chunks.is_randomly_ticking_section(chunk, section_y)
    }

    fn section_hash(&self, chunk: ChunkPos, section_y: i32) -> Option<u128> {
        self.chunks.section_hash(chunk, section_y)
    }

    fn randomly_ticking_sections(&self, chunk: ChunkPos) -> u32 {
        self.chunks.randomly_ticking_sections(chunk)
    }

    /// 这个世界只有创造模式，没有旁观者。
    fn any_player_close_enough_to(&self, pos: BlockPos, max_distance: i32) -> bool {
        let corner = pos.corner();
        self.players.values().any(|player| {
            player.position().distance_to_sqr(corner).sqrt() < f64::from(max_distance)
        })
    }

    fn any_player_close_enough_for_spawning(&self, pos: BlockPos) -> bool {
        let chunk = pos.chunk();
        self.players.values().any(|player| {
            !player.absent()
                && mc_bamboo_blocks::entity::mob::natural::is_close_to_spawn_chunk(
                    player.position(),
                    chunk,
                )
        })
    }

    /// 读的是上一轮光照算完时的结果，和官方一样：这次操作改的方块要等到下一轮才影响光照。
    fn brightness(&self, layer: LightLayer, pos: BlockPos) -> i32 {
        i32::from(self.chunks.light_value(layer, pos))
    }

    fn sign(&self, pos: BlockPos) -> Option<SignContent> {
        self.chunks.sign(pos)
    }

    fn set_sign(&mut self, pos: BlockPos, content: SignContent) -> bool {
        self.dirty.mark(pos.chunk());
        self.chunks.set_sign(pos, content)
    }

    /// 头颅方块实体认的 `note_block_sound` 存在 [`Self::block_items`] 里，见
    /// [`crate::block_items`] 的 `apply`。
    fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        let skull =
            block_of_state(self.chunks.block(pos)?)?.block_entity_type == Some(entities::SKULL);
        if !skull {
            return None;
        }
        match self.block_items.get(&pos)?.get(kinds::NOTE_BLOCK_SOUND)? {
            ComponentValue::NoteBlockSound(sound) => Some(sound.clone()),
            _ => None,
        }
    }

    /// `CopperGolemStatueBlockEntity` 的自定义名在 `components` 组件表里，
    /// 由 [`Self::block_items`] 的 `CUSTOM_NAME` 补丁建模。
    fn statue_custom_name(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        let statue = block_of_state(self.chunks.block(pos)?)?.block_entity_type
            == Some(entities::COPPER_GOLEM_STATUE);
        if !statue {
            return None;
        }
        match self.block_items.get(&pos)?.get(kinds::CUSTOM_NAME)? {
            ComponentValue::CustomName(component) => Some(component.tag().clone()),
            _ => None,
        }
    }

    /// `createStatue` 把铜傀儡的自定义名搬进雕像方块实体；`None` 时清掉补丁。
    fn set_statue_custom_name(&mut self, pos: BlockPos, name: Option<mc_bamboo_nbt::Tag>) {
        let Some(value) = name else {
            return;
        };
        let Ok(component) = mc_bamboo_protocol::components::archive::text::decode(&value) else {
            return;
        };
        self.dirty.mark(pos.chunk());
        let patch = self
            .block_items
            .get_or_insert_with(pos, ComponentPatch::new);
        patch.put(
            kinds::CUSTOM_NAME,
            mc_bamboo_protocol::components::PatchEntry::Set(ComponentValue::CustomName(component)),
        );
    }

    fn default_adventure_mode(&self) -> bool {
        self.loot_global.default_game_mode == mc_bamboo_protocol::packet::play::GameMode::Adventure
    }

    fn projectile_matches_nbt(&self, pos: BlockPos, expected: &[(String, Tag)]) -> bool {
        let actual = crate::region::block_entity_cell::projectile_pot(self, pos);
        super::adventure::matches_nbt(expected, actual.as_ref())
    }

    fn block_game_rules(&self) -> BlockGameRules {
        self.block_rules
    }

    fn block_weather(&self) -> mc_bamboo_blocks::BlockWeather {
        self.block_weather
    }

    /// `getSkyDarken()`：权威副本在 `GlobalView`，精确模式的 `World` 和
    /// 并行的 `SourceView` 都读这一份。
    fn timelines(&self) -> mc_bamboo_blocks::sky::Timelines {
        self.timelines
    }

    fn sky_darken(&self) -> i32 {
        self.sky_darken
    }

    fn villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        self.villager_activity
    }

    fn baby_villager_activity(&self) -> mc_bamboo_blocks::entity::mob::brain::Activity {
        self.baby_villager_activity
    }

    /// `getDifficulty().getId()`：权威副本在 `GlobalView`，这里读每刻发布的快照。
    fn difficulty_id(&self) -> i32 {
        self.difficulty as i32
    }

    fn clock_ticks(&self) -> i64 {
        self.clock_ticks
    }

    fn live_features(
        &self,
    ) -> Option<std::sync::Arc<dyn mc_bamboo_blocks::features::FeaturePlacer>> {
        Some(self.world_gen.generation.as_ref()?.live.clone())
    }

    fn world_seed(&self) -> i64 {
        self.world_seed
    }

    fn natural_spawn_table(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> &[mc_bamboo_data::spawning::MobSpawnerDef] {
        if let Some(set) = self.spawn_timelines()
            && let Some(rows) = self.spawn_track(set, &[][..], |frame| {
                frame.spawns[category.index()].as_deref()
            })
        {
            return rows;
        }
        let id = self.biome_id(pos);
        if let Some(table) = self.world_gen.biomes() {
            return table
                .gameplay(id as u32)
                .map_or(&[], |s| &s.spawns[category.index()]);
        }
        mc_bamboo_data::spawning::for_biome_id(id).mobs_to_spawn(category)
    }

    fn natural_spawn_cost(
        &self,
        pos: BlockPos,
        entity_type: i32,
    ) -> Option<mc_bamboo_data::spawning::MobSpawnCostDef> {
        if let Some(set) = self.spawn_timelines()
            && let Some(cost) = self.spawn_track(set, None, |frame| {
                frame
                    .costs
                    .iter()
                    .find(|cost| cost.entity_type == entity_type)
                    .copied()
                    .map(Some)
            })
        {
            return cost;
        }
        let id = self.biome_id(pos);
        if let Some(table) = self.world_gen.biomes() {
            return table
                .gameplay(id as u32)?
                .costs
                .iter()
                .find(|cost| cost.entity_type == entity_type)
                .copied();
        }
        mc_bamboo_data::spawning::for_biome_id(id).spawn_cost(entity_type)
    }

    // 时间线只看有没有哪一帧给它记了代价（比按维度、按刻采样宽），够判断能不能跳过群系查询。
    // Timelines count when any frame charges the type (wider than sampling by dimension and
    // tick), which is enough to decide whether the biome lookup can be skipped.
    fn charges_natural_spawn_cost(&self, entity_type: i32) -> bool {
        if let Some(set) = self.spawn_timelines()
            && set.timelines.iter().any(|timeline| {
                timeline.spawns.iter().any(|frame| {
                    frame
                        .costs
                        .iter()
                        .any(|cost| cost.entity_type == entity_type)
                })
            })
        {
            return true;
        }
        match self.world_gen.biomes() {
            Some(table) => table.charges_spawn_cost(entity_type),
            None => mc_bamboo_data::spawning::any_spawn_cost(entity_type),
        }
    }

    fn fire_burnout_base(&self, pos: BlockPos) -> bool {
        let id = self.noise_biome_id(pos);
        let base = self.dimension().attributes.increased_fire_burnout;
        match self.world_gen.biomes() {
            Some(table) => table
                .gameplay(id as u32)
                .and_then(|s| s.increased_fire_burnout)
                .unwrap_or(base),
            None => base || mc_bamboo_blocks::level::core_fire_burnout(id),
        }
    }

    fn snow_golem_melts(&self, pos: BlockPos) -> bool {
        self.biomes()
            .snow_golem_melts(pos, self.dimension().attributes.snow_golem_melts)
    }

    /// `ChunkGenerator.getMobsAt` 的结构分支：位置落在结构覆盖盒里就用结构的表。
    ///
    /// The structure branch of `ChunkGenerator.getMobsAt`: use the structure's list
    /// inside an override box.
    fn structure_spawn_override(
        &self,
        pos: BlockPos,
        category: mc_bamboo_data::spawning::MobCategory,
    ) -> Option<&[mc_bamboo_data::spawning::MobSpawnerDef]> {
        use crate::structure_spawn::ChunkStructures;
        let chunks = &*self.chunks;
        crate::structure_spawn::override_at_loaded(
            self.world_gen,
            self.structure_spawn_index,
            pos,
            category,
            || self.block_state(pos.below()).is(blocks::NETHER_BRICKS),
            |chunk| {
                if chunks.is_loaded(chunk) {
                    ChunkStructures::Loaded(chunks.chunk(chunk).archive().structures.as_ref())
                } else {
                    ChunkStructures::NotLoaded
                }
            },
        )
    }

    /// `StructureCheck` 对 `#minecraft:cats_spawn_as_black`（`minecraft:swamp_hut` 结构件）的查询。
    ///
    /// `StructureCheck` for `#minecraft:cats_spawn_as_black` (`minecraft:swamp_hut` pieces).
    fn cats_spawn_as_black(&self, pos: BlockPos) -> bool {
        use crate::structure_spawn::ChunkStructures;
        let chunks = &*self.chunks;
        crate::structure_spawn::cats_spawn_as_black_at_loaded(
            self.world_gen,
            self.structure_spawn_index,
            pos,
            |chunk| {
                if chunks.is_loaded(chunk) {
                    ChunkStructures::Loaded(chunks.chunk(chunk).archive().structures.as_ref())
                } else {
                    ChunkStructures::NotLoaded
                }
            },
        )
    }

    fn structure_piece_at(&self, pos: BlockPos, structure: &str) -> bool {
        use crate::structure_spawn::ChunkStructures;
        let chunks = &*self.chunks;
        crate::structure_spawn::structure_piece_at_loaded(
            self.world_gen,
            self.structure_spawn_index,
            pos,
            structure,
            |chunk| {
                if chunks.is_loaded(chunk) {
                    ChunkStructures::Loaded(chunks.chunk(chunk).archive().structures.as_ref())
                } else {
                    ChunkStructures::NotLoaded
                }
            },
        )
    }

    /// `EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN`：群系属性（蘑菇岛关掉）叠加
    /// `EARLY_GAME` 时间线（主世界时钟 120000 刻之前不刷巡逻队）。
    ///
    /// `EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN`: the biome attribute (mushroom
    /// fields disables it) combined with the `EARLY_GAME` timeline (no patrols before
    /// overworld-clock tick 120000).
    ///
    /// 这个属性不是全分辨率群系：官方按 `getNoiseBiomeAtPosition` 取这一格所在 quart。
    ///
    /// Not a full-resolution attribute: vanilla takes the quart via
    /// `getNoiseBiomeAtPosition`.
    fn can_pillager_patrol_spawn(&self, pos: BlockPos) -> bool {
        let biome = self.noise_biome_id(pos);
        let biome_allows = match self.world_gen.biomes() {
            Some(table) => table
                .gameplay(biome as u32)
                .and_then(|s| s.can_patrol)
                .unwrap_or(true),
            None => biome != mc_bamboo_data::registries::biome::MUSHROOM_FIELDS,
        };
        self.timelines
            .can_patrol_spawn_in(self.dimension(), self.clock_ticks, biome_allows)
    }

    /// `ServerLevel.hasChunksAt(x - margin, z - margin, x + margin, z + margin)`。
    ///
    /// `ServerLevel.hasChunksAt(...)` over the patrol spawn margin.
    fn patrol_chunks_loaded(&self, center: BlockPos, margin: i32) -> bool {
        let min_x = (center.x - margin) >> 4;
        let max_x = (center.x + margin) >> 4;
        let min_z = (center.z - margin) >> 4;
        let max_z = (center.z + margin) >> 4;
        (min_x..=max_x).all(|x| {
            (min_z..=max_z).all(|z| self.chunks.is_loaded(mc_bamboo_core::ChunkPos::new(x, z)))
        })
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.scoreboard.entity_team_index(uuid)
    }

    fn team_collision_rule(&self, index: u32) -> i32 {
        self.scoreboard.team_collision_by_index(index)
    }

    fn team_collisions_restricted(&self) -> bool {
        self.scoreboard.collisions_restricted()
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.pvp && self.scoreboard.teams_allow_damage(attacker, target)
    }

    fn teams_allow_damage(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.scoreboard.teams_allow_damage(attacker, target)
    }

    fn inhabited_time(&self, chunk: mc_bamboo_core::ChunkPos) -> i64 {
        self.chunks.inhabited_time(chunk)
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.poi.get_type(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        let Some(occupancy) = crate::poi_query::occupancy(occupancy) else {
            return 0;
        };
        self.poi
            .get_count_in_range(|found| found == kind, center, radius, occupancy)
    }

    fn poi_find_closest(
        &self,
        center: BlockPos,
        radius: i32,
        kind: u8,
        occupancy: u8,
        position_filter: &dyn Fn(BlockPos) -> bool,
    ) -> Option<BlockPos> {
        let occupancy = crate::poi_query::occupancy(occupancy)?;
        self.poi.find_closest(
            |found| found == kind,
            position_filter,
            center,
            radius,
            occupancy,
        )
    }

    fn poi_in_range(
        &self,
        center: BlockPos,
        radius: i32,
        type_mask: u32,
        occupancy: u8,
    ) -> Vec<(u8, BlockPos)> {
        let Some(occupancy) = crate::poi_query::occupancy(occupancy) else {
            return Vec::new();
        };
        self.poi
            .get_in_range(
                |found| (type_mask & (1_u32 << found)) != 0,
                center,
                radius,
                occupancy,
            )
            .into_iter()
            .map(|r| (r.kind, r.pos))
            .collect()
    }

    fn poi_take(&mut self, pos: BlockPos, type_mask: u32) -> bool {
        self.poi
            .take(
                |found| (type_mask & (1_u32 << found)) != 0,
                |_, p| p == pos,
                pos,
                1,
            )
            .is_some()
    }

    fn release_remembered_poi(
        &mut self,
        poi: mc_bamboo_blocks::entity::mob::villager::RememberedPoi,
    ) {
        if self.dimension().dim == poi.dimension && self.chunks.is_loaded(poi.pos.chunk()) {
            if self.poi.exists(poi.pos, |kind| poi.matches(kind)) {
                self.poi.release(poi.pos);
            }
        } else {
            self.remote_poi_releases.push(poi);
        }
    }

    fn poi_release(&mut self, pos: BlockPos) -> bool {
        self.poi.release(pos)
    }

    fn poi_sections_to_village(&self, pos: BlockPos) -> i32 {
        self.poi
            .sections_to_village(mc_bamboo_world::light::SectionPos::of(pos))
    }

    fn poi_is_close_to_village(&self, pos: BlockPos, sections: i32) -> bool {
        self.poi.is_close_to_village(pos, sections)
    }

    fn raid_at(&self, pos: BlockPos) -> Option<mc_bamboo_blocks::entity::raid::RaidView> {
        self.raids.view_at(pos, |uid| {
            self.entities
                .public_at(uid)
                .is_some_and(|public| !public.removed)
        })
    }

    /// 精确驱动里生物打玩家：拼出和区域入口同一组借用，当场走玩家受伤的正式入口。
    fn hurt_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: mc_bamboo_blocks::entity::mob::DamageSource,
        amount: f32,
        attacker: Option<&mc_bamboo_blocks::entity::EntityPublic>,
    ) -> Option<mc_bamboo_blocks::level::PlayerHit> {
        let id = PlayerId(target);
        let incoming_motion = if self.player_side.is_some() && !source.kind.no_knockback() {
            self.players
                .get(&id)
                .map(|player| crate::player_move::melee_motion(&self.chunks, player))
        } else {
            None
        };
        self.with_hurt_parts(attacker, true, |parts| {
            crate::player_hurt::hurt_player_by_mob(parts, id, source, amount, incoming_motion)
        })
    }

    fn finish_waking_hit(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: mc_bamboo_blocks::entity::mob::DamageSource,
        _amount: f32,
        attacker: Option<&mc_bamboo_blocks::entity::EntityPublic>,
        accepted: mc_bamboo_blocks::level::AcceptedHit,
        spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    ) -> mc_bamboo_blocks::PlayerHurtNow {
        let id = PlayerId(target);
        self.dismount_after_hit(id, spot);
        self.with_hurt_parts(attacker, true, |parts| {
            crate::player_hurt::settle_mob_hit(parts, id, source, accepted)
        })
        .unwrap_or_default()
    }

    /// 精确驱动里山羊冲撞单独问一次盾牌（`LivingEntity.applyItemBlocking`）；这期间
    /// 攒下的游戏事件（破盾的 `ITEM_INTERACT_FINISH`）交回世界投递。
    ///
    /// A goat ram asking the shield on its own in the precise driver; the game events
    /// queued meanwhile (a disabled shield's `ITEM_INTERACT_FINISH`) go back to the world.
    fn apply_item_blocking_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        source: mc_bamboo_blocks::entity::mob::DamageSource,
        amount: f32,
    ) -> Option<(f32, Vec<mc_bamboo_blocks::level::PendingGameEvent>)> {
        let has_game_event_observers = self.has_game_event_observers();
        let side = self.player_side.as_mut()?;
        let mut parts = crate::player_hurt::HurtParts {
            hook_mask: self.hook_mask,
            extended_hooks: self.extended_hooks,
            plugins: self.plugins,
            now: &self.loot_global.time.0,
            dim: self.dimension.dim,
            players: self.players.players_mut(),
            links: &mut *side.links,
            sound_seeds: side.sound_seeds,
            level_random: self.random,
            entities: &mut *self.entities,
            difficulty: self.difficulty as i32,
            rules: side.rules,
            scoreboard: self.scoreboard,
            attacker: None,
            defer_health: true,
            neutral_deaths: side.neutral_deaths,
            pending_triggers: Some(side.pending_triggers),
            item_blocked: None,
            infested: Vec::new(),
            totem_teleports: Some(&mut *side.totem_teleports),
            has_game_event_observers,
            game_events: Vec::new(),
        };
        let blocked = crate::player_shield::apply_item_blocking(
            &mut parts,
            PlayerId(target),
            &source,
            amount,
        )
        .blocked;
        Some((blocked, std::mem::take(&mut parts.game_events)))
    }

    /// 精确驱动里山羊把玩家撞开：和受伤入口同一组借用，当场累加速度，追踪时同步。
    ///
    /// A goat ramming a player in the precise driver: same borrows as the hurt hook, the
    /// velocity changes immediately and is sent during tracking.
    fn knock_back_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        strength: f64,
        direction: (f64, f64),
    ) -> bool {
        let Some(side) = self.player_side.as_mut() else {
            return false;
        };
        let mut parts = crate::player_hurt::HurtParts {
            hook_mask: self.hook_mask,
            extended_hooks: self.extended_hooks,
            plugins: self.plugins,
            now: &self.loot_global.time.0,
            dim: self.dimension.dim,
            players: self.players.players_mut(),
            links: &mut *side.links,
            sound_seeds: side.sound_seeds,
            level_random: self.random,
            entities: &mut *self.entities,
            difficulty: self.difficulty as i32,
            rules: side.rules,
            scoreboard: self.scoreboard,
            attacker: None,
            defer_health: true,
            neutral_deaths: side.neutral_deaths,
            pending_triggers: Some(side.pending_triggers),
            item_blocked: None,
            infested: Vec::new(),
            totem_teleports: Some(&mut *side.totem_teleports),
            has_game_event_observers: false,
            game_events: Vec::new(),
        };
        crate::player_hurt::knock_back_player(&mut parts, PlayerId(target), strength, direction);
        true
    }

    fn player_knockback_resistance_now(
        &self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<f64> {
        self.players
            .get(&PlayerId(target))
            .map(|player| crate::player_hurt::knockback_resistance(player))
    }

    fn push_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        push: mc_bamboo_core::Vec3,
    ) -> bool {
        let Some(side) = self.player_side.as_mut() else {
            return false;
        };
        let mut parts = crate::player_hurt::HurtParts {
            hook_mask: self.hook_mask,
            extended_hooks: self.extended_hooks,
            plugins: self.plugins,
            now: &self.loot_global.time.0,
            dim: self.dimension.dim,
            players: self.players.players_mut(),
            links: &mut *side.links,
            sound_seeds: side.sound_seeds,
            level_random: self.random,
            entities: &mut *self.entities,
            difficulty: self.difficulty as i32,
            rules: side.rules,
            scoreboard: self.scoreboard,
            attacker: None,
            defer_health: true,
            neutral_deaths: side.neutral_deaths,
            pending_triggers: Some(side.pending_triggers),
            item_blocked: None,
            infested: Vec::new(),
            totem_teleports: Some(&mut *side.totem_teleports),
            has_game_event_observers: false,
            game_events: Vec::new(),
        };
        crate::player_hurt::push_player(&mut parts, PlayerId(target), push);
        true
    }

    /// 附着烟花加速：把官方公式算出的速度直接写进玩家 `getDeltaMovement()`。服务端
    /// 不据此移动玩家（位移由客户端决定），但移动校验的 `expected` 会读到这份速度，
    /// 客户端那份加速同样靠同步的 `DATA_ATTACHED_TO_TARGET` 在本地施加。
    ///
    /// Attached firework boost: land the vanilla-formula velocity straight onto the
    /// player's `getDeltaMovement()`. The server does not move the player from it (the
    /// client owns movement), but the movement check reads it as `expected`; the client
    /// applies the same boost locally thanks to the synced `DATA_ATTACHED_TO_TARGET`.
    fn set_player_delta_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        delta: mc_bamboo_core::Vec3,
    ) -> bool {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target)) {
            player.motion.delta = delta;
        }
        true
    }

    fn player_victim_effects_now(
        &self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<Vec<mc_bamboo_blocks::entity::post_attack::VictimEffect>> {
        self.player_side.as_ref()?;
        let player = self.players.get(&PlayerId(target))?;
        Some(mc_bamboo_blocks::entity::post_attack::victim_effects(
            mc_bamboo_blocks::entity::mob::equipment::SLOTS
                .into_iter()
                .filter_map(|slot| Some((slot, player.inventory.equipment(slot)?))),
        ))
    }

    fn damage_player_item_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        amount: i32,
    ) -> bool {
        self.with_hurt_parts(None, true, |parts| {
            crate::player_armor::hurt_slot_by_effect(parts, PlayerId(target), slot, amount);
        })
        .is_some()
    }

    fn player_random_float_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
    ) -> Option<f32> {
        self.player_side.as_ref()?;
        let player = self.players.players_mut().get_mut(&PlayerId(target))?;
        Some(player.random.next_float())
    }

    fn ignite_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        ticks: i32,
    ) -> bool {
        if self.player_side.is_none() {
            return false;
        }
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target)) {
            crate::player_environment::ignite_player(player, ticks);
        }
        true
    }

    fn lightning_fire_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        bolt: mc_bamboo_blocks::entity::EntityUid,
    ) -> bool {
        if self.player_side.is_none() {
            return false;
        }
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target)) {
            crate::player_environment::lightning_fire(player, &self.entities.hooks, bolt);
        }
        true
    }

    fn give_player_effect_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        instance: &mc_bamboo_blocks::entity::mob::effects::EffectInstance,
        source: Option<mc_bamboo_blocks::entity::mob::effects::EffectSource>,
    ) -> bool {
        let Some(side) = self.player_side.as_mut() else {
            return false;
        };
        if mc_bamboo_blocks::entity::mob::effects::is_instantaneous(instance.effect) {
            return false;
        }
        let id = PlayerId(target);
        if crate::player_effects::give_in(
            &self.entities.hooks,
            self.players.players_mut(),
            side.links,
            id,
            instance.clone(),
        ) {
            // `ServerPlayer.onEffectAdded/Updated` 的 `EffectsChangedTrigger.trigger(this, source)`。
            let players = self.players.players_mut();
            let source = crate::advancement_triggers::effect_source_descriptor_in(
                players,
                self.entities,
                self.dimension.key,
                source,
            );
            if let Some(mut payload) = players
                .get(&id)
                .map(|player| crate::player_effects::effects_payload(player))
            {
                if let Some(source) = source {
                    payload["source"] = source;
                }
                side.pending_triggers
                    .push(crate::advancement_triggers::PendingEvent {
                        player: id,
                        trigger: "minecraft:effects_changed",
                        payload,
                    });
            }
        }
        true
    }

    fn heal_player_now(
        &mut self,
        target: mc_bamboo_blocks::entity::EntityUid,
        amount: f32,
    ) -> bool {
        if self.player_side.is_none() {
            return false;
        }
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(target))
            && player.health.health > 0.0
        {
            let max = crate::player_effects::max_health(player);
            player.health.health = (player.health.health + amount).min(max);
        }
        true
    }

    /// `getHeightmapPos(MOTION_BLOCKING, pos).getY()`：读区块里算好的真实高度图。
    fn heightmap_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .heightmap_y(pos)
            .unwrap_or(self.chunks.height().min_y() - 1)
    }

    fn dragon_fight_view(&self) -> Option<mc_bamboo_blocks::entity::mob::ender_dragon::FightView> {
        self.dragon_fight
    }

    /// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`：读区块里算好的高度图。
    fn heightmap_no_leaves_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .column_height(
                mc_bamboo_world::chunk::HeightmapKind::MotionBlockingNoLeaves,
                pos.x,
                pos.z,
            )
            .unwrap_or(self.chunks.height().min_y())
    }

    /// `getHeight(WORLD_SURFACE, pos)`：读区块里算好的世界表面高度图。
    ///
    /// `getHeight(WORLD_SURFACE, pos)`: the chunk's `WORLD_SURFACE` heightmap.
    fn world_surface_y(&self, pos: BlockPos) -> i32 {
        self.chunks
            .world_surface_y(pos)
            .unwrap_or(self.chunks.height().min_y())
    }

    /// 群系取 `Level.getBiome(pos)`，温度按官方 `Biome.getTemperature` 和这一维度的海平面算。
    ///
    /// The biome is `Level.getBiome(pos)`; the temperature follows vanilla
    /// `Biome.getTemperature` with this dimension's sea level.
    fn precipitation_facts(&self, pos: BlockPos) -> mc_bamboo_blocks::PrecipitationFacts {
        self.precipitation_facts_from(pos, pos)
    }

    fn precipitation_facts_from(
        &self,
        biome_pos: BlockPos,
        pos: BlockPos,
    ) -> mc_bamboo_blocks::PrecipitationFacts {
        crate::entity_view::precipitation_facts(
            self.biomes().climate(biome_pos),
            pos,
            self.sea_level,
        )
    }

    /// 群系只查一次，两份事实都用它。
    /// One biome lookup shared by both facts.
    fn precipitation_facts_pair(
        &self,
        biome_pos: BlockPos,
        first: BlockPos,
        second: BlockPos,
    ) -> (
        mc_bamboo_blocks::PrecipitationFacts,
        mc_bamboo_blocks::PrecipitationFacts,
    ) {
        let biome = self.biomes().climate(biome_pos);
        (
            crate::entity_view::precipitation_facts(biome, first, self.sea_level),
            crate::entity_view::precipitation_facts(biome, second, self.sea_level),
        )
    }

    /// `Level.getBiome(pos)`：八角插值选 quart，读区块调色板，没加载的区块问群系源。
    ///
    /// `Level.getBiome(pos)`: pick the quart by octant interpolation, read the chunk
    /// palette, and ask the biome source for an unloaded chunk.
    fn biome_id(&self, pos: BlockPos) -> i32 {
        self.biomes().biome(pos) as i32
    }

    /// `BiomeManager.getNoiseBiomeAtPosition(pos)`：这一格所在的 quart。
    ///
    /// `BiomeManager.getNoiseBiomeAtPosition(pos)`: the quart containing the cell.
    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        self.biomes().noise_biome_at(pos) as i32
    }

    fn known_container(&self, pos: BlockPos) -> bool {
        matches!(
            crate::container::kind_in(&self.chunks, pos),
            Some(
                ContainerKind::Chest
                    | ContainerKind::ShulkerBox
                    | ContainerKind::Barrel
                    | ContainerKind::Hopper
                    | ContainerKind::Dropper
                    | ContainerKind::Dispenser
            )
        )
    }

    /// `getBlockContainer`：方块是容器时给它建一张槽位表。双箱按 `CompoundContainer`
    /// 的顺序合并，并且和漏斗一样忽略压住箱子的方块。
    ///
    /// 借出去不等于改了：漏斗每次探测都走这里，内容真变了由 `World` 报告
    /// （`notify_storage_change`）。这里再通知一次，读一眼就会叫醒旁边睡着的漏斗。
    ///
    /// Handing out the slots is not a change: every hopper probe comes through here, and
    /// `World` reports real changes (`notify_storage_change`). Notifying here as well would
    /// wake the sleeping hoppers around on every read.
    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        self.dirty.mark(pos.chunk());
        let Some(kind) = crate::container::kind_in(&self.chunks, pos) else {
            return false;
        };
        // 官方的末影箱方块实体不是 `Container`，它的 27 格在玩家身上，漏斗拿不到。
        if kind == ContainerKind::EnderChest {
            return false;
        }
        if kind == ContainerKind::Chest
            && let Ok(Some(chest)) = crate::container::chest_shape_with(&self.chunks, pos, true)
        {
            // 另一半可能在隔壁区块。 / The other half may be in the next chunk.
            self.dirty.mark(chest.first.chunk());
            self.dirty.mark(chest.second.chunk());
            crate::container::entry_in(self.containers, chest.first, ContainerKind::Chest);
            crate::container::entry_in(self.containers, chest.second, ContainerKind::Chest);
            // 两半要同时可变借用，标准库没有稳定的一次借两格，先拿出来再放回去。
            let Some(mut first) = self.containers.remove(&chest.first) else {
                return false;
            };
            let Some(mut second) = self.containers.remove(&chest.second) else {
                self.containers.insert(chest.first, first);
                return false;
            };
            {
                let mut combined = Combined::new(&mut first.slots, &mut second.slots);
                f(&mut combined);
            }
            self.containers.insert(chest.first, first);
            self.containers.insert(chest.second, second);
            return true;
        }
        let entry = crate::container::entry_in(self.containers, pos, kind);
        // 潜影盒是 `WorldlyContainer`：整张表都能用，但不收潜影盒物品。
        if kind == ContainerKind::ShulkerBox {
            let mut shulker = ShulkerSlots::new(&mut entry.slots);
            f(&mut shulker);
        } else {
            let mut slots = Slots::new(&mut entry.slots);
            f(&mut slots);
        }
        true
    }

    fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [ItemStack]),
    ) -> bool {
        let Some(kind) = crate::container::kind_in(&self.chunks, pos) else {
            return false;
        };
        if kind.slots() != len {
            return false;
        }
        self.dirty.mark(pos.chunk());
        let entry = crate::container::entry_in(self.containers, pos, kind);
        f(&mut entry.slots);
        true
    }

    fn slots_at(&self, pos: BlockPos) -> Vec<ItemStack> {
        self.containers
            .get(&pos)
            .map(|entry| entry.slots.clone())
            .unwrap_or_default()
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        crate::container::open_count(self.containers, pos)
    }

    fn container_locked(&self, pos: BlockPos) -> bool {
        crate::block_items::is_locked(self.block_items, pos)
    }

    fn change_container_open_count(&mut self, pos: BlockPos, delta: i32) {
        self.dirty.mark(pos.chunk());
        self.notify_container(pos);
        if crate::container::kind_in(&self.chunks, pos) == Some(ContainerKind::Chest) {
            crate::container::change_openers_by_mob(self.containers, pos, delta, self.tick);
        }
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        crate::container::chest_positions_in(&self.chunks, center, horizontal, vertical)
    }

    fn clear_container(&mut self, pos: BlockPos) {
        self.dirty.mark(pos.chunk());
        self.notify_container(pos);
        self.containers.remove(&pos);
        self.lecterns.books.remove(&pos);
        self.changes.replaced.push(pos);
    }

    fn take_lectern_book(&mut self, pos: BlockPos) -> Option<ItemStack> {
        self.lecterns.books.remove(&pos).map(|book| book.stack)
    }

    fn command_block(&self, pos: BlockPos) -> Option<mc_bamboo_blocks::CommandBlockFlags> {
        let state = BlockState(self.chunks.block(pos)?);
        crate::command_block::flags_at(self.command_blocks, state, pos)
    }

    fn set_command_block_powered(&mut self, pos: BlockPos, powered: bool) {
        let state = mc_bamboo_blocks::level::Level::block_state(self, pos);
        if !crate::command_block::is_command_block(state) {
            return;
        }
        crate::command_block::record_mut(self.command_blocks, pos, state).set_powered(powered);
        self.dirty.mark(pos.chunk());
    }

    fn set_command_block_condition_met(&mut self, pos: BlockPos, met: bool) {
        let state = mc_bamboo_blocks::level::Level::block_state(self, pos);
        if !crate::command_block::is_command_block(state) {
            return;
        }
        crate::command_block::record_mut(self.command_blocks, pos, state).set_condition_met(met);
        self.dirty.mark(pos.chunk());
    }

    /// `BlockEntity.preRemoveSideEffects` 掉落的是这一格方块实体自己的槽位表，
    /// 双箱的另一半不算在内。
    fn own_container_counts(&self, pos: BlockPos) -> Vec<i32> {
        self.containers
            .get(&pos)
            .map(|entry| entry.slots.iter().map(|stack| stack.count).collect())
            .unwrap_or_default()
    }

    /// `ChestBlock.getAnalogOutputSignal` 比较器读信号时不忽略压住箱子的方块，
    /// 双箱按合并后的 54 格算：没放过东西的一半没有条目，也占 27 格。
    fn container_signal(&self, pos: BlockPos) -> i32 {
        let kind = crate::container::kind_in(&self.chunks, pos);
        if kind == Some(ContainerKind::Chest) {
            match crate::container::chest_shape(&self.chunks, self.entities, pos) {
                Err(()) => return 0,
                Ok(None) => {}
                Ok(Some(chest)) => {
                    let first = self
                        .containers
                        .get(&chest.first)
                        .map_or(&[][..], |entry| entry.slots.as_slice());
                    let second = self
                        .containers
                        .get(&chest.second)
                        .map_or(&[][..], |entry| entry.slots.as_slice());
                    return redstone_signal(
                        first.iter().chain(second.iter()),
                        2 * ContainerKind::Chest.slots(),
                    );
                }
            }
        }
        let Some(entry) = self.containers.get(&pos) else {
            return 0;
        };
        redstone_signal(entry.slots.iter(), entry.slots.len())
    }

    fn notify_storage_change(&mut self, pos: BlockPos) {
        if self.block_entities.has_any_watchers() {
            self.notify_container(pos);
        }
    }

    /// `CompoundContainer.setChanged`：双箱两半都通知。
    fn container_positions(&self, pos: BlockPos) -> Vec<BlockPos> {
        if let Some(chest) = self.container_pair(pos) {
            return vec![chest.first, chest.second];
        }
        vec![pos]
    }

    /// 拿漏斗方块实体。它正在 tick 时已经从表里拿出来了，这时返回 `false`。
    fn with_hopper(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut HopperEntity)) -> bool {
        self.dirty.mark(pos.chunk());
        let Some(hopper) = self.block_entities.get_mut(pos) else {
            return false;
        };
        f(hopper);
        true
    }

    /// `RandomizableContainer.unpackLootTable`：漏斗、发射器、陶罐和比较器读之前
    /// 先把这一格的战利品表填进槽位。
    ///
    /// `RandomizableContainer.unpackLootTable`: fill the table into the slots before
    /// a hopper, dispenser, decorated pot or comparator reads this cell.
    fn replace_block_entity_for_cache(&mut self, entity: Box<dyn mc_bamboo_blocks::BlockEntity>) {
        self.dirty.mark(entity.pos().chunk());
        self.block_entities.replace_in_place(entity);
    }

    fn unpack_loot_table(&mut self, pos: BlockPos) -> bool {
        if !self.loot_table_pending(pos) {
            return false;
        }
        self.dirty.mark(pos.chunk());
        self.notify_container(pos);
        crate::container_loot::unpack(
            crate::container_loot::Unpack {
                entities: self.entities,
                player: None,
                luck: 0.0,
                explorer: None,
                chunks: &self.chunks,
                containers: self.containers,
                sequences: self.loot_sequences,
                random: self.random,
                global: self.loot_global,
                players: &self.players,
                dimension: self.dimension,
            },
            pos,
        );
        true
    }

    fn unpack_entity_container_loot_table(&mut self, entity: i32) {
        crate::container_loot::unpack_entity_container_with(
            crate::container_loot::EntityContainerUnpack {
                entities: &mut *self.entities,
                chunks: &self.chunks,
                sequences: self.loot_sequences,
                random: self.random,
                global: self.loot_global,
                players: &self.players,
                dimension: self.dimension,
            },
            entity,
            None,
            0.0,
        );
    }

    fn loot_table_pending(&self, pos: BlockPos) -> bool {
        self.containers
            .get(&pos)
            .is_some_and(|entry| entry.loot_table.is_some())
    }

    /// `ShulkerBoxBlock.playerWillDestroy` 的创造模式分支。空盒子返回 `None`。
    ///
    /// The creative branch of `ShulkerBoxBlock.playerWillDestroy`. An empty box returns `None`.
    fn creative_container_drop(&mut self, pos: BlockPos, item: i32) -> Option<ItemStack> {
        let entry = self.containers.get(&pos)?;
        if entry.slots.iter().all(ItemStack::is_empty) {
            return None;
        }
        let mut stack = ItemStack::new(item, 1);
        let patch = crate::block_items::collect_components_at(
            self.block_items,
            self.containers,
            self.block_entities,
            pos,
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
        Some(stack)
    }

    /// TNT 爆炸的 `getDrops`。没有爆炸半径，因为 `tntExplosionDropDecay` 默认是假。
    ///
    /// `getDrops` for a TNT explosion. There is no explosion radius because
    /// `tntExplosionDropDecay` defaults to false.
    fn explosion_block_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let block_entity = crate::block_drops::collect_from_level(self, state, pos);
        crate::block_drops::explosion_loot(
            &self.chunks,
            self.loot_sequences,
            self.random.source(),
            self.loot_global,
            self.dimension,
            crate::block_drops::ExplodedBlock {
                state,
                pos,
                block_entity,
                source_type,
                explosion_radius: None,
            },
        )
    }

    /// 生物爆炸在 `mobExplosionDropDecay` 下的 `getDrops`：带爆炸半径。
    ///
    /// `getDrops` for a mob explosion under `mobExplosionDropDecay`, with the radius.
    fn explosion_block_drops_decayed(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        radius: f32,
        source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let block_entity = crate::block_drops::collect_from_level(self, state, pos);
        crate::block_drops::explosion_loot(
            &self.chunks,
            self.loot_sequences,
            self.random.source(),
            self.loot_global,
            self.dimension,
            crate::block_drops::ExplodedBlock {
                state,
                pos,
                block_entity,
                source_type,
                explosion_radius: Some(radius),
            },
        )
    }

    fn compost_layers(&self, attempt: mc_bamboo_blocks::level::CompostAttempt<'_>) -> Option<i32> {
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        view.compost_layers(
            attempt,
            || std::borrow::Cow::Borrowed(self.random.source()),
            |uid| {
                self.players
                    .get(&crate::inbound::PlayerId(uid))
                    .map(|player| crate::command::predicate_view::player_entity_view(player))
            },
        )
    }

    fn workstation_fuel(
        &self,
        machine: &dyn mc_bamboo_blocks::BlockEntity,
        items: &[ItemStack],
        fuel: &ItemStack,
        station: mc_bamboo_recipes::FuelStation,
    ) -> Option<(i32, f32)> {
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_loot::{LootContext, LootParams, Position};
        use mc_bamboo_protocol::components::defaults;

        let pos = machine.pos();

        let numbers = self.loot_global.data.numbers.as_ref()?;
        let kind = match station {
            mc_bamboo_recipes::FuelStation::BrewingStand => kinds::BREWING_FUEL,
            _ => kinds::COOKING_FUEL,
        };
        let fuel_patch = fuel.patch();
        let component = defaults::resolve(fuel.item, &fuel_patch, kind)?;
        let mut view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let mut params = LootParams::new(0.0).with_origin(Position::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ));
        params.block_state = Some(self.block_state(pos));
        let cells = WorkstationCells {
            level: self,
            machine,
            items,
        };
        view.cells = Some(&cells);
        params.level = Some(&view);
        params.block_entity = crate::block_drops::BlockAccess::components(&cells, pos);
        numbers.fuel(component, &LootContext::new(&params, self.random.source()))
    }

    /// `destroyBlock` 的 `getDrops`。和爆炸一样没有半径，工具是空手；破坏方块的实体是
    /// `THIS_ENTITY`。
    ///
    /// The `getDrops` of `destroyBlock`: no radius as in explosions, an empty tool, and the
    /// breaking entity as `THIS_ENTITY`.
    fn interact_loot(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        table: &str,
        player: i32,
        tool: &ItemStack,
    ) -> Vec<ItemStack> {
        let Ok(table) = self.loot_global.data.loot.table(table) else {
            return Vec::new();
        };
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let params = mc_bamboo_loot::LootParams {
            level: Some(&view),
            origin: Some(loot_position(mc_bamboo_blocks::world::block_center_public(
                pos,
            ))),
            block_state: Some(state),
            block_entity: crate::block_drops::collect_from_level(self, state, pos),
            interacting_entity: self
                .players
                .get(&PlayerId(player))
                .map(|p| self.player_loot_view(p)),
            tool: Some(game_stack_to_loot(tool)),
            ..Default::default()
        };
        table
            .get_random_items_with_seed(&params, 0, Some(self.loot_sequences), self.random.source())
            .unwrap_or_default()
            .iter()
            .map(crate::loot_stacks::loot_stack)
            .collect()
    }

    fn block_loot_drops(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        breaker_type: Option<i32>,
    ) -> Vec<ItemStack> {
        let block_entity = crate::block_drops::collect_from_level(self, state, pos);
        crate::block_drops::explosion_loot(
            &self.chunks,
            self.loot_sequences,
            self.random.source(),
            self.loot_global,
            self.dimension,
            crate::block_drops::ExplodedBlock {
                state,
                pos,
                block_entity,
                source_type: breaker_type,
                explosion_radius: None,
            },
        )
    }

    /// `LivingEntity.dropFromLootTable`：牛死时的战利品表。
    /// `on_fire` 决定牛肉是不是熟的，攻击者的主手附魔决定抢夺和熔炼加成。
    ///
    /// `LivingEntity.dropFromLootTable` distinguishes the fatal damage source
    /// from the remembered player who supplies kill credit.
    fn mob_loot_drops(
        &mut self,
        loot: mc_bamboo_blocks::entity::mob::MobDeathLoot,
        victim_entity: &mc_bamboo_blocks::entity::Entity,
    ) -> Vec<ItemStack> {
        let origin = victim_entity.position;
        use mc_bamboo_blocks::entity::KindPublic;
        let source = loot.source;
        let actor = |uid| {
            if let Some(player) = self.players.get(&PlayerId(uid)) {
                return Some(self.player_loot_view(player));
            }
            if let Some(entity) = self.entities.public_at(uid) {
                let mut view = mc_bamboo_loot::EntityView::new(entity.kind.entity_type());
                view.position = Some(loot_position(entity.position));
                let inputs = self.loot_global.data.loot.entity_inputs;
                if (inputs.scoreboard || inputs.nbt || inputs.movement || inputs.slots)
                    && let Some(row) = self
                        .entities
                        .row_of(uid)
                        .and_then(|index| self.entities.row_at(index))
                {
                    describe_row(&mut view, row, &self.chunks, self.loot_global);
                }
                if let KindPublic::Mob(mob) = &entity.kind {
                    view.is_living = true;
                    // 青蛙吃掉岩浆怪：`entities/magma_cube` 按攻击者的 `frog/variant` 组件
                    // 选蛙明灯。
                    // A frog eating a magma cube: `entities/magma_cube` picks the froglight
                    // by the attacker's `frog/variant` component.
                    if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Frog {
                        view.components.insert(
                            "minecraft:frog/variant".to_owned(),
                            serde_json::Value::String(
                                mc_bamboo_blocks::entity::mob::frog::variant_key(mob.frog.variant)
                                    .into_owned(),
                            ),
                        );
                    }
                    view.equipment[mc_bamboo_loot::EquipmentSlot::Mainhand.index()] = mob
                        .equipment
                        .iter()
                        .find(|(slot, _)| {
                            *slot == mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand
                        })
                        .map(|(_, stack)| game_stack_to_loot(stack));
                }
                return Some(view);
            }
            // 命中的投射物正在落地命令中，暂时离开实体表：伤害来源带着类型就用它
            // （大火球），否则当成箭。
            // An impacting projectile can be temporarily absent from the entity store: use
            // the type the source carries (large fireballs), otherwise an arrow.
            if source.direct != Some(uid) {
                return None;
            }
            source
                .direct_type()
                .map(mc_bamboo_loot::EntityView::new)
                .or_else(|| {
                    source
                        .projectile_motion
                        .map(|_| mc_bamboo_loot::EntityView::new(entity_type::ARROW))
                })
        };
        // 打人的生物正在 tick 时不在实体表里，按伤害来源带的类型补一个。
        // A mob attacking mid-tick is not in the table; rebuild it from the source's type.
        let typed = |found: Option<mc_bamboo_loot::EntityView>| {
            found.or_else(|| {
                source.attacker_type.map(|kind| {
                    let mut view = mc_bamboo_loot::EntityView::new(kind);
                    // 砸死生物的下落方块不是活体。
                    // A falling block that killed the mob is not living.
                    view.is_living = source.causing_living;
                    if let Some(variant) = source.attacker_frog_variant() {
                        view.components.insert(
                            "minecraft:frog/variant".to_owned(),
                            serde_json::Value::String(
                                mc_bamboo_blocks::entity::mob::frog::variant_key(variant)
                                    .into_owned(),
                            ),
                        );
                    }
                    view
                })
            })
        };
        let attacker = typed(source.attacker.and_then(actor));
        let direct = if source.direct == source.attacker {
            typed(source.direct.and_then(actor))
        } else {
            source.direct.and_then(actor)
        };
        let last_player = match loot.recent_player {
            Some(uuid) => self
                .players
                .values()
                .find(|player| player.uuid.as_bytes() == &uuid),
            None => loot
                .recent_player_id
                .and_then(|uid| self.players.get(&PlayerId(uid))),
        }
        .map(|player| self.player_loot_view(player));
        let mut victim = mc_bamboo_loot::EntityView::new(loot.victim.entity_type());
        describe_nonplayer(&mut victim, victim_entity, &self.chunks, self.loot_global);
        victim.is_living = true;
        victim.is_on_fire = loot.on_fire;
        victim.position = Some(loot_position(origin));
        farm_loot::describe(&mut victim, loot.victim, loot.wool, None);
        if loot.victim.is_slime_like() {
            victim.cube_mob_size = Some(loot.cube_size);
        }
        // `type_specific/raider`：没有袭击，`has_raid` 恒假；队长由生物一侧算好带过来。
        // `type_specific/raider`: no raids, so `has_raid` stays false; the mob side
        // supplies the captain flag.
        victim.is_raider = loot.victim.is_raider();
        victim.is_captain = loot.captain;
        let view =
            crate::block_drops::ChunkLevel::new(&self.chunks, self.loot_global, self.dimension)
                .with_entities(&self.players, self.entities);
        let params = mc_bamboo_loot::EntityDeathParams {
            entity: victim,
            origin: loot_position(origin),
            damage_source: mc_bamboo_loot::DamageSourceView {
                damage_type: source.kind.registry_id().unwrap_or_default(),
                direct_entity: direct.clone().map(Box::new),
                source_entity: attacker.clone().map(Box::new),
                is_direct: source.direct == source.attacker,
            },
            attacking_entity: attacker,
            direct_attacking_entity: direct,
            last_damage_player: last_player,
            luck: 0.0,
            level: Some(&view),
        };
        let table = loot
            .loot_table
            .as_deref()
            .unwrap_or_else(|| loot.victim.loot_table());
        let mut stacks = match mc_bamboo_loot::entity_death_drops(
            table,
            &params,
            loot.loot_table_seed,
            Some(self.loot_sequences),
            self.random.source(),
        ) {
            Ok(stacks) => stacks.iter().map(crate::loot_stacks::loot_stack).collect(),
            Err(error) => {
                tracing::debug!(%error, "skipping mob drops: the loot table needs missing data");
                Vec::new()
            }
        };
        // `Enderman.dropCustomDeathLoot`：搬着的方块用一把带精准采集的假钻石斧查方块表。
        // `Enderman.dropCustomDeathLoot`: the carried block's table is rolled with a fake
        // silk-touch diamond axe.
        if let Some(carried) = loot.carried {
            // 数据包的 `enderman_loot_drop` 给假斧头附过魔时用它，否则用内置的精准采集钻石斧。
            // Use the fake axe the data pack's `enderman_loot_drop` enchanted, else the built-in
            // silk-touch diamond axe.
            let tool = loot.carried_tool.map(|tool| game_stack_to_loot(&tool));
            match params.carried_block_drops(
                carried,
                tool,
                Some(self.loot_sequences),
                self.random.source(),
            ) {
                Ok(drops) => stacks.extend(drops.iter().map(crate::loot_stacks::loot_stack)),
                Err(error) => {
                    tracing::debug!(%error, "skipping the carried block's drops");
                }
            }
        }
        stacks
    }

    fn entity_loot_drops(
        &mut self,
        request: mc_bamboo_blocks::entity::mob::EntityLootRequest,
    ) -> Vec<ItemStack> {
        farm_loot::entity_loot_drops(self, request)
    }

    fn merchant_offers(
        &mut self,
        request: &mc_bamboo_blocks::entity::mob::villager::MerchantOffersRequest,
    ) -> Option<Vec<mc_bamboo_protocol::merchant::MerchantOffer>> {
        Some(crate::merchant::generate_offers(
            request,
            &self.loot_global.data.loot,
            self.loot_sequences,
        ))
    }

    fn is_halloween(&self) -> bool {
        use chrono::Datelike;
        let date = chrono::Local::now().date_naive();
        date.month() == 10 && date.day() == 31
    }

    fn set_player_last_hurt_mob(&mut self, uid: i32, target: Option<i32>) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) {
            player
                .combat_memory
                .set_last_hurt_mob(target, player.entity_ticks);
        }
    }

    fn player_weapon(&self, uid: i32) -> Option<ItemStack> {
        let held = self
            .players
            .get(&PlayerId(uid))?
            .inventory
            .held(mc_bamboo_core::Hand::Main);
        (!held.is_empty()).then(|| held.clone())
    }

    fn player_mob_attack(
        &self,
        uid: i32,
        source: &mc_bamboo_blocks::entity::mob::DamageSource,
        victim: Option<&mc_bamboo_blocks::enchantment::attack::Struck>,
    ) -> Option<mc_bamboo_blocks::entity::mob::PlayerMobAttack> {
        use mc_bamboo_blocks::enchantment::{
            attack::{Hit, Struck},
            killer::{ValueProgram, equipment_drop_program, mob_experience_program},
        };
        let player = self.players.get(&PlayerId(uid))?;
        // `processEquipmentDropChance` 的伤害上下文：`THIS_ENTITY` 和造成者都是这名玩家，
        // 直接实体不是它时（箭、三叉戟）另记。
        // The damage context of `processEquipmentDropChance`: `THIS_ENTITY` and the causing
        // entity are this player; a different direct entity (an arrow, a trident) is kept apart.
        let position = player.position();
        let attacker = Struck::at(mc_bamboo_data::registries::entity_type::PLAYER, position);
        let direct = if source.direct != source.attacker {
            source
                .direct_type()
                .map(|kind| Struck::at(kind, source.position.unwrap_or(position)))
        } else {
            None
        };
        let hit = Hit {
            struck: Some(attacker),
            kind: source.kind,
            direct,
            attacker: Some(attacker),
        };
        let empty = ItemStack::empty();
        let equipment = mc_bamboo_blocks::entity::mob::equipment::SLOTS
            .iter()
            .map(|&slot| (slot, player.inventory.equipment(slot).unwrap_or(&empty)));
        let random = self.random().source();
        let mut level_random = || random.next_float();
        let drop_chance = equipment_drop_program(equipment.clone(), &hit, &mut level_random);
        let mob_experience = victim.map_or(ValueProgram::EMPTY, |victim| {
            mob_experience_program(equipment, victim, &mut level_random)
        });
        Some(mc_bamboo_blocks::entity::mob::PlayerMobAttack {
            uuid: *player.uuid.as_bytes(),
            drop_chance,
            mob_experience,
            may_build: !matches!(
                player.game_mode,
                mc_bamboo_protocol::packet::play::GameMode::Adventure
                    | mc_bamboo_protocol::packet::play::GameMode::Spectator
            ),
        })
    }

    /// `getEntitiesOfClass(LivingEntity)`。玩家按 `PlayerId` 排序，和实体列表的顺序不一定相同。
    ///
    /// `getEntitiesOfClass(LivingEntity)`. Players are ordered by `PlayerId`, which is not
    /// necessarily the entity-list order.
    fn dispenser_targets(&self) -> Vec<EquipTarget> {
        let mut targets: Vec<_> = self
            .players
            .values()
            .map(|player| equip_target(player))
            .collect();
        targets.extend(self.entities.iter_public().filter_map(mob_equip_target));
        targets
    }

    fn dispenser_targets_in(&self, bounds: Aabb) -> Vec<EquipTarget> {
        let mut targets: Vec<_> = self
            .players
            .values()
            .filter(|player| player.bounding_box().intersects(bounds))
            .map(|player| equip_target(player))
            .collect();
        self.entities.for_each_in(bounds, &mut |row| {
            if !row.removed
                && let Some(target) = mob_equip_target(row)
            {
                targets.push(target);
            }
        });
        targets
    }

    /// 写入玩家或生物的装备。
    /// Writes the selected player or mob equipment slot.
    fn set_dispenser_equipment(
        &mut self,
        entity_id: i32,
        component_slot: i32,
        stack: ItemStack,
    ) -> Option<u16> {
        if let Some(player) = self
            .players
            .players_mut()
            .values_mut()
            .find(|player| player.id.0 == entity_id)
        {
            let slot =
                crate::inventory::set_dispenser_slot(&mut player.inventory, component_slot, stack)?;
            return u16::try_from(slot).ok();
        }
        // 官方 `EquipmentDispenseItemBehavior` 给生物上装备：`setItemSlot`、
        // `setGuaranteedDrop` 和 `setPersistenceRequired`。参数是 `equippable.slot`
        // 的注册表顺序（主手 / 靴子 / 护腿 / 胸甲 / 头盔 / 副手 / 身体 / 鞍）。
        //
        // Vanilla `EquipmentDispenseItemBehavior` equips mobs: `setItemSlot`,
        // `setGuaranteedDrop` and `setPersistenceRequired`. The argument is the
        // `equippable.slot` registry order (main hand, feet, legs, chest, head,
        // off hand, body, saddle).
        let slot = match component_slot {
            0 => mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
            1 => mc_bamboo_protocol::packet::play::EquipmentSlot::Feet,
            2 => mc_bamboo_protocol::packet::play::EquipmentSlot::Legs,
            3 => mc_bamboo_protocol::packet::play::EquipmentSlot::Chest,
            4 => mc_bamboo_protocol::packet::play::EquipmentSlot::Head,
            5 => mc_bamboo_protocol::packet::play::EquipmentSlot::OffHand,
            6 => mc_bamboo_protocol::packet::play::EquipmentSlot::Body,
            7 => mc_bamboo_protocol::packet::play::EquipmentSlot::Saddle,
            _ => return None,
        };
        if entity_id < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            return None;
        }
        self.entities.with_mut(entity_id, |entity| {
            entity.with_mob(|_, mob| {
                mob.equipment.set(slot, stack.clone());
                // 只有 `instanceof Mob` 才设保证掉落和持久化；盔甲架、人偶不是 `Mob`。
                // Only `instanceof Mob` gets the guaranteed drop and persistence; armour
                // stands and mannequins are not `Mob`s.
                if !matches!(
                    mob.mob_type,
                    mc_bamboo_blocks::entity::mob::MobType::ArmorStand
                        | mc_bamboo_blocks::entity::mob::MobType::Mannequin
                ) {
                    mob.equipment.set_drop_chance(slot, 2.0);
                    mob.persistence_required = true;
                }
            })
        })?;
        Some(0)
    }

    /// 按区块统计三个方块侧阶段的触发耗时；开关关着时 `chunk_profiler` 是 `None`，
    /// 这一步只有一次 `Option` 判断，和默认的空实现等价。
    fn observe(&self, event: mc_bamboo_blocks::Observation<'_>) {
        if let Some(profiler) = self.chunk_profiler {
            profiler.observe_trigger(event);
        }
        if let Some(profiler) = self.partition_profiler {
            profiler.observe_partition(event, self.partitions);
        }
    }

    fn observe_partition_enabled(&self) -> bool {
        self.partition_profiler
            .is_some_and(crate::profiler::Profiler::partition_enabled)
    }

    fn max_chained_neighbor_updates(&self) -> i32 {
        self.loot_global.properties.max_chained_neighbor_updates
    }
}

/// 发射器可写的生物装备槽：官方 `LivingEntity.canEquipWithDispenser` 里和生物有关的两项，
/// `canUseSlot(slot) && canDispenserEquipIntoSlot(slot)`，外加 `isAlive()`。普通生物
/// （`Mob.canDispenserEquipIntoSlot`）只在 `canPickUpLoot` 时每个槽都能装，狼也一样；
/// 猪 / 炽足兽的鞍、马科驯服后的鞍和身体、快乐恶魂 / 硫磺方块怪的身体、驯服鹦鹉螺的鞍和身体
/// 另有覆写。人偶不是 `Mob`，八个槽都能装。
///
/// Equipment slots a dispenser can fill on this mob: the mob half of vanilla
/// `LivingEntity.canEquipWithDispenser`, `canUseSlot(slot) && canDispenserEquipIntoSlot(slot)`,
/// plus `isAlive()`. An ordinary mob (`Mob.canDispenserEquipIntoSlot`), the wolf included,
/// takes every slot only with `canPickUpLoot`; pig / strider saddles, tamed equine saddles and
/// bodies, happy ghast / sulfur cube bodies and tamed nautilus saddles and bodies have their
/// own overrides. A mannequin is not a `Mob` and takes all eight slots.
fn mob_equip_target(public: &mc_bamboo_blocks::entity::EntityPublic) -> Option<EquipTarget> {
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind else {
        return None;
    };
    if mob.mob_type == MobType::ArmorStand {
        return Some(armour_stand_equip_target(public, mob));
    }
    if mob.health <= 0.0 {
        return None;
    }
    // `equippable.slot` 的注册表顺序：主手、脚、腿、胸、头、副手、身体、鞍。
    // `equippable.slot` registry order: main hand, feet, legs, chest, head, off hand, body,
    // saddle.
    const MAIN_HAND: usize = 0;
    const BODY: usize = 6;
    const SADDLE: usize = 7;
    const SLOTS: [EquipmentSlot; 8] = [
        EquipmentSlot::MainHand,
        EquipmentSlot::Feet,
        EquipmentSlot::Legs,
        EquipmentSlot::Chest,
        EquipmentSlot::Head,
        EquipmentSlot::OffHand,
        EquipmentSlot::Body,
        EquipmentSlot::Saddle,
    ];
    let loot = mob.can_pick_up_loot;
    let grown = !mob.baby;
    let usable = |index: usize| -> bool {
        match mob.mob_type {
            MobType::Mannequin => true,
            MobType::Allay => false,
            MobType::Fox | MobType::Dolphin | MobType::Panda => index == MAIN_HAND && loot,
            MobType::HappyGhast | MobType::SulfurCube => index == BODY && grown,
            MobType::Pig | MobType::Strider => {
                if index == SADDLE {
                    grown
                } else {
                    loot
                }
            }
            MobType::Nautilus | MobType::ZombieNautilus => {
                if index == BODY || index == SADDLE {
                    grown && mob.tame_flags & mc_bamboo_blocks::entity::mob::tame::FLAG_TAME != 0
                } else {
                    loot
                }
            }
            kind if kind.is_equine() => {
                // `Camel.isTamed` 恒真。`AbstractHorse.canUseSlot(SADDLE)` 要成年且驯服，
                // 马、骷髅马、僵尸马和羊驼把 `canUseSlot` 覆写成恒真。
                // `Camel.isTamed` is always true. `AbstractHorse.canUseSlot(SADDLE)` needs a
                // tamed adult; horses, skeleton / zombie horses and llamas override it to true.
                let tamed = kind.is_camel() || mob.equine.is_some_and(|e| e.is_tamed());
                let can_use = index != SADDLE
                    || !matches!(
                        kind,
                        MobType::Donkey | MobType::Mule | MobType::Camel | MobType::CamelHusk
                    )
                    || (grown && tamed);
                can_use && (((index == BODY || index == SADDLE) && tamed) || loot)
            }
            _ => loot,
        }
    };
    let mut equipment: [Option<ItemStack>; 8] = std::array::from_fn(|_| None);
    let mut any = false;
    for (index, slot) in SLOTS.into_iter().enumerate() {
        if usable(index) {
            any = true;
            equipment[index] = Some(
                mob.equipment
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map(|(_, item)| item.clone())
                    .unwrap_or_else(ItemStack::empty),
            );
        }
    }
    if !any {
        return None;
    }
    Some(EquipTarget {
        entity_id: public.uid,
        bounds: public.bounding_box(),
        spectator: false,
        entity_type: mob.mob_type.entity_type(),
        baby: mob.baby,
        equipment,
    })
}

/// `ArmorStand.canUseSlot` 在发射器目标里的形状：六个人形 / 手槽可用，
/// `DisabledSlots` 锁住的槽与 BODY / SADDLE 是 `None`。
///
/// The dispenser target shape of `ArmorStand.canUseSlot`: six humanoid / hand
/// slots are usable; locked slots and BODY / SADDLE are `None`.
fn armour_stand_equip_target(
    public: &mc_bamboo_blocks::entity::EntityPublic,
    mob: &mc_bamboo_blocks::entity::mob::MobPublic,
) -> EquipTarget {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    // `equippable.slot` 注册表顺序 → (EquipmentSlot, `isDisabled` 用的 ordinal, 是否手槽)。
    // `equippable.slot` registry order → (EquipmentSlot, ordinal for `isDisabled`, is hand).
    const SLOTS: [(EquipmentSlot, i32, bool); 8] = [
        (EquipmentSlot::MainHand, 0, true),
        (EquipmentSlot::Feet, 2, false),
        (EquipmentSlot::Legs, 3, false),
        (EquipmentSlot::Chest, 4, false),
        (EquipmentSlot::Head, 5, false),
        (EquipmentSlot::OffHand, 1, true),
        (EquipmentSlot::Body, 6, false),
        (EquipmentSlot::Saddle, 7, false),
    ];
    let stand = mob.armor_stand;
    let mut equipment: [Option<ItemStack>; 8] = std::array::from_fn(|_| None);
    for (index, &(slot, ordinal, is_hand)) in SLOTS.iter().enumerate() {
        if matches!(slot, EquipmentSlot::Body | EquipmentSlot::Saddle)
            || stand.is_disabled(ordinal, is_hand)
        {
            continue;
        }
        equipment[index] = Some(
            mob.equipment
                .iter()
                .find(|(candidate, _)| *candidate == slot)
                .map(|(_, stack)| stack.clone())
                .unwrap_or_else(ItemStack::empty),
        );
    }
    let (width, height) = public.kind.dimensions();
    let half = f64::from(width) / 2.0;
    EquipTarget {
        entity_id: public.uid,
        bounds: Aabb::new(
            public.position.x - half,
            public.position.y,
            public.position.z - half,
            public.position.x + half,
            public.position.y + f64::from(height),
            public.position.z + half,
        ),
        spectator: false,
        entity_type: mc_bamboo_blocks::entity::mob::MobType::ArmorStand.entity_type(),
        baby: false,
        equipment,
    }
}

/// 一名玩家能被发射器看到的装备。
///
/// Equipment a dispenser can see on one player. Body and saddle are `None`.
fn equip_target(player: &Player) -> EquipTarget {
    let worn = |slot| player.inventory.equipment(slot).cloned();
    use mc_bamboo_protocol::packet::play::EquipmentSlot::{
        Body, Chest, Feet, Head, Legs, MainHand, OffHand, Saddle,
    };
    EquipTarget {
        entity_id: player.id.0,
        bounds: player.bounding_box(),
        spectator: player.absent(),
        entity_type: entity_type::PLAYER,
        baby: false,
        equipment: [
            worn(MainHand),
            worn(Feet),
            worn(Legs),
            worn(Chest),
            worn(Head),
            worn(OffHand),
            worn(Body),
            worn(Saddle),
        ],
    }
}

/// 把游戏里的物品堆换成战利品能读的一堆，保留 `minecraft:enchantments` 里的等级。
/// 官方 `LootItemFunctions` 的条件和 `enchanted_count_increase` 只问这个组件。
///
/// Converts a game item stack into a loot stack, carrying the enchantment levels
/// that loot conditions and `enchanted_count_increase` read.
fn loot_position(pos: Vec3) -> mc_bamboo_loot::Position {
    mc_bamboo_loot::Position::new(pos.x, pos.y, pos.z)
}

impl RegionLevel<'_> {
    fn player_loot_view(&self, player: &Player) -> mc_bamboo_loot::EntityView {
        let scene = crate::command::looking_at::Scene {
            chunks: &self.chunks,
            block_entities: self.block_entities,
            players: &self.players,
            entities: self.entities,
        };
        describe_player(
            &scene,
            self.loot_global,
            player,
            player.inventory_cursor.carried(),
            0,
        )
    }
}

pub(crate) fn player_loot_view(
    region: &crate::region::Region,
    player: &Player,
) -> mc_bamboo_loot::EntityView {
    let carried = region.menus.get(&player.id).map_or_else(
        || player.inventory_cursor.carried(),
        crate::menu::Menu::carried,
    );
    describe_player(&region.into(), &region.global, player, carried, 0)
}

/// 死亡和收竿时实体已从实体表中取出，直接借本次结算的实体。
/// During death and retrieval the entity is out of the store. Borrow the live entity directly.
pub(crate) fn describe_nonplayer(
    view: &mut mc_bamboo_loot::EntityView,
    entity: &mc_bamboo_blocks::entity::Entity,
    chunks: &mc_bamboo_world::store::ChunkStore,
    global: &crate::global::GlobalView,
) {
    let inputs = global.data.loot.entity_inputs;
    if inputs.nbt || inputs.slots {
        describe_row(view, &entity.clone().split(), chunks, global);
        return;
    }
    if inputs.scoreboard {
        describe_holder(view, entity.uuid, global);
    }
    if inputs.movement {
        view.movement = Some(loot_position(entity.delta));
        view.fall_distance = Some(entity.fall_distance);
        view.is_on_ground = entity.on_ground;
        crate::command::predicate_view::entity_world_fields(
            chunks,
            entity.position,
            entity.main_supporting_block,
            entity.in_water,
            view,
        );
    }
}

fn describe_holder(
    view: &mut mc_bamboo_loot::EntityView,
    uuid: [u8; 16],
    global: &crate::global::GlobalView,
) {
    let name = uuid::Uuid::from_bytes(uuid).to_string();
    view.team = global.scoreboard.team_of(&name).map(str::to_owned);
    view.scoreboard_name = Some(name);
}

fn describe_row(
    view: &mut mc_bamboo_loot::EntityView,
    row: &mc_bamboo_blocks::entity::EntityRow,
    chunks: &mc_bamboo_world::store::ChunkStore,
    global: &crate::global::GlobalView,
) {
    let inputs = global.data.loot.entity_inputs;
    if inputs.scoreboard {
        describe_holder(view, row.public.uuid, global);
    }
    if inputs.nbt {
        view.nbt = mc_bamboo_blocks::archive::entity::predicate_tag(row).ok();
    }
    if inputs.slots {
        view.slots = crate::command::slots::row_items(row)
            .iter()
            .map(|(&slot, stack)| (slot, game_stack_to_loot(stack)))
            .collect();
    }
    if inputs.movement {
        view.movement = Some(loot_position(row.public.delta));
        view.fall_distance = Some(row.state.fall_distance);
        view.is_on_ground = row.public.on_ground;
        crate::command::predicate_view::entity_world_fields(
            chunks,
            row.public.position,
            row.state.main_supporting_block,
            row.state.in_water,
            view,
        );
    }
}

fn describe_player(
    scene: &crate::command::looking_at::Scene<'_>,
    global: &crate::global::GlobalView,
    player: &Player,
    carried: &ItemStack,
    depth: usize,
) -> mc_bamboo_loot::EntityView {
    use crate::command::{predicate_view, select::Target, slots};
    let inputs = global.data.loot.entity_inputs;
    let mut view = predicate_view::player_entity_view(player);
    if inputs.profile {
        predicate_view::add_profile(&mut view, player);
    }
    predicate_view::player_world_fields(scene.chunks, scene.block_entities, player, &mut view);
    if inputs.scoreboard {
        view.team = global.scoreboard.team_of(&player.name).map(str::to_owned);
    }
    if inputs.slots {
        view.slots = slots::inventory_items(player, carried)
            .iter()
            .map(|(&slot, stack)| (slot, game_stack_to_loot(stack)))
            .collect();
    }
    if let Some(edges) = inputs.relations.get(depth) {
        if edges.looking_at
            && let Some(info) = &mut view.player
        {
            info.looking_at = Some(
                scene
                    .target(player.id)
                    .and_then(|target| related_view(scene, global, target, depth + 1))
                    .map(Box::new),
            );
        }
        if edges.vehicle
            && let Some(uid) = player.riding.vehicle
        {
            view.vehicle = related_view(scene, global, Target::World(uid), depth + 1).map(Box::new);
        }
    }
    view
}

/// 运行时和生成区域共用同一附魔提供器，取数跟随调用方的随机源。
/// Both live and generation regions use the provider with the caller's random source.
pub(crate) fn enchant_spawn_gear(
    data: &mc_bamboo_loot::LootData,
    stack: &mut ItemStack,
    special: f32,
    random: &dyn mc_bamboo_blocks::RandomSource,
) {
    use mc_bamboo_protocol::components::{ComponentValue, PatchEntry};
    let levels =
        mc_bamboo_loot::mob_spawn_enchantments(data, &game_stack_to_loot(stack), special, random);
    if !levels.is_empty() {
        let mut patch = stack.patch();
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        (stack.added, stack.removed) = patch.to_opaque();
    }
}

/// 视线目标、载具、乘客和攻击目标按谓词引用的方向逐层展开。
/// Expand sight targets, vehicles, passengers and attack targets in the directions predicates use.
fn related_view(
    scene: &crate::command::looking_at::Scene<'_>,
    global: &crate::global::GlobalView,
    target: crate::command::select::Target,
    depth: usize,
) -> Option<mc_bamboo_loot::EntityView> {
    use crate::command::{predicate_view, select::Target};
    use mc_bamboo_blocks::entity::{FIRST_ENTITY_ID, KindState};

    let uid = match target {
        Target::Player(id) => {
            let player = scene.players.get(&id)?;
            return Some(describe_player(
                scene,
                global,
                player,
                player.inventory_cursor.carried(),
                depth,
            ));
        }
        Target::World(uid) => uid,
    };
    let row = scene.entities.row_at(scene.entities.row_of(uid)?)?;
    let mut view = predicate_view::row_base(row);
    describe_row(&mut view, row, scene.chunks, global);
    if let Some(edges) = global.data.loot.entity_inputs.relations.get(depth) {
        let child = |uid| {
            let target = if uid < FIRST_ENTITY_ID {
                Target::Player(PlayerId(uid))
            } else {
                Target::World(uid)
            };
            related_view(scene, global, target, depth + 1)
        };
        if edges.vehicle {
            view.vehicle = row.public.vehicle.and_then(child).map(Box::new);
        }
        if edges.passenger {
            view.passengers = row
                .public
                .passengers
                .iter()
                .copied()
                .filter_map(child)
                .collect();
        }
        if edges.targeted_entity
            && let KindState::Mob(mob) = &row.state.kind
        {
            view.targeted_entity = mob.target.and_then(child).map(Box::new);
        }
    }
    Some(view)
}

/// 游戏里的物品堆变成战利品视角。组件不在这里编码：原样带着网络字节走，谓词真的要读
/// 某个组件时才解那一个，见 `LootStack::from_game_stack`。
///
/// A game item stack as a loot view. Components are not encoded here: the opaque bytes
/// are carried over and one component is decoded when a predicate actually reads it, see
/// `LootStack::from_game_stack`.
pub(crate) fn game_stack_to_loot(stack: &ItemStack) -> mc_bamboo_loot::LootStack {
    mc_bamboo_loot::LootStack::from_game_stack(stack)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::{
        World,
        entity::{
            Entity, KindPublic,
            mob::{DamageKind, DamageSource, MobType},
        },
    };
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    use crate::region::Region;
    use mc_bamboo_core::Vec3;

    #[test]
    fn adventure_projectile_reads_the_live_decorated_pot_before_it_cracks() {
        use crate::container::{ContainerKind, entry_at};
        use mc_bamboo_blocks::Level;
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_nbt::Tag;
        let mut region = Region::new(2, 20, false);
        let pos = BlockPos::new(3, 64, 0);
        region
            .chunks
            .set_block(pos, mc_bamboo_data::blocks::DECORATED_POT);
        let expected = [(
            "item".into(),
            Tag::Compound(vec![("id".into(), Tag::String("minecraft:emerald".into()))]),
        )];
        assert!(
            !region
                .block_level()
                .0
                .projectile_matches_nbt(pos, &expected)
        );
        entry_at(&mut region, pos, ContainerKind::DecoratedPot).slots[0] =
            ItemStack::new(items::EMERALD, 5);
        assert!(
            region
                .block_level()
                .0
                .projectile_matches_nbt(pos, &expected)
        );
        assert!(
            !region
                .block_level()
                .0
                .projectile_matches_nbt(pos.above(), &[])
        );
        region.global.default_game_mode = mc_bamboo_protocol::packet::play::GameMode::Adventure;
        let (mut level, _) = region.block_level();
        let recording = mc_bamboo_blocks::recording::Recording::new(&mut level);
        assert!(recording.default_adventure_mode());
        assert!(recording.projectile_matches_nbt(pos, &expected));
        assert!(!recording.projectile_matches_nbt(pos.above(), &[]));
    }

    #[test]
    fn collision_sweep_appends_after_entities_in_scan_order() {
        use mc_bamboo_blocks::{entity::ctx::BlockView, shape::CollisionContext};
        use mc_bamboo_core::{Aabb, BlockPos};
        use mc_bamboo_data::blocks;
        use mc_bamboo_world::column::ChunkColumn;

        let mut region = Region::new(2, 20, false);
        let area = Aabb::new(-0.2, 63.7, 0.2, 0.2, 64.2, 0.8);
        let before = Aabb::new(-1.0, 63.0, 0.0, 0.0, 64.0, 1.0);
        let after = before.moved(1.0, 1.0, 0.0);
        for pos in [BlockPos::new(-1, 63, 0), BlockPos::new(0, 64, 0)] {
            region
                .chunks
                .load(pos.chunk(), Box::new(ChunkColumn::from_template()));
            assert!(region.chunks.set_block(pos, blocks::STONE));
        }
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        let mut colliders = vec![area];
        world.append_block_colliders(area, CollisionContext::Empty, &mut colliders);
        assert_eq!(colliders, [area, before, after]);

        // 下方一格的栅栏高 1.5，要从外圈伸进来；换成石头时外圈可以跳过。
        // A fence one cell below is 1.5 tall and reaches in from the margin;
        // stone in its place lets the margin be skipped.
        let below = BlockPos::new(4, 63, 4);
        let above = Aabb::new(4.4, 64.2, 4.4, 4.6, 64.7, 4.6);
        let post = Aabb::new(4.375, 63.0, 4.375, 4.625, 64.5, 4.625);
        for (state, expected) in [(blocks::OAK_FENCE, vec![post]), (blocks::STONE, vec![])] {
            assert!(region.chunks.set_block(below, state));
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            let mut colliders = Vec::new();
            world.append_block_colliders(above, CollisionContext::Empty, &mut colliders);
            assert_eq!(colliders, expected);
        }
    }

    #[test]
    fn collision_margin_keeps_fences_across_section_boundaries() {
        use mc_bamboo_blocks::{Level, shape::CollisionContext};
        use mc_bamboo_core::{Aabb, BlockPos};
        use mc_bamboo_data::blocks;
        use mc_bamboo_world::column::ChunkColumn;

        let mut region = Region::new(2, 20, false);
        let min = BlockPos::new(-2, 63, -2);
        let max = BlockPos::new(0, 65, 0);
        let fence = BlockPos::new(-1, 63, -1);
        region
            .chunks
            .load(fence.chunk(), Box::new(ChunkColumn::from_template()));
        let query = Aabb::new(-0.6, 64.2, -0.6, -0.4, 64.4, -0.4);
        for (state, margin) in [(blocks::STONE, false), (blocks::OAK_FENCE, true)] {
            assert!(region.chunks.set_block(fence, state));
            let (mut level, ticks) = region.block_level();
            assert_eq!(level.needs_collision_margin(min, max), margin);
            let world = World::new(&mut level, ticks);
            let center = Vec3::new(-0.5, 64.2, -0.5);
            assert_eq!(
                world.find_supporting_block(
                    center,
                    query.moved(0.0, -0.5, 0.0),
                    CollisionContext::Empty
                ),
                Some(fence),
            );
            assert_eq!(
                world.find_supporting_block(
                    Vec3::new(-0.5, 64.2, -0.5),
                    query,
                    CollisionContext::Empty,
                ),
                margin.then_some(fence),
            );
        }
    }

    #[test]
    fn collision_reader_matches_live_blocks_across_chunk_and_height_edges() {
        use mc_bamboo_blocks::{BlockState, entity::ctx::BlockView};
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::blocks;
        use mc_bamboo_world::column::ChunkColumn;

        let mut region = Region::new(2, 20, false);
        let left = BlockPos::new(-1, 64, -1);
        let right = BlockPos::new(0, 64, -1);
        for pos in [left, right] {
            region
                .chunks
                .load(pos.chunk(), Box::new(ChunkColumn::from_template()));
        }
        for state in [blocks::STONE, blocks::GLASS] {
            assert!(region.chunks.set_block(left, state));
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            let view: &dyn BlockView = &world;
            let mut calls = 0;
            let ((), allocations) = crate::alloc_count::allocations(|| {
                view.with_block_reader(&mut |read| {
                    calls += 1;
                    for pos in [
                        left,
                        right,
                        left,
                        BlockPos::new(0, 64, 0),
                        BlockPos::new(0, i32::MIN, -1),
                        BlockPos::new(-1, i32::MAX, -1),
                        right,
                    ] {
                        assert_eq!(read(pos), world.block_state(pos));
                    }
                    assert_eq!(read(left), BlockState(state));
                });
            });
            assert_eq!((calls, allocations), (1, 0));
        }
    }

    #[test]
    fn level_reads_current_raids_and_border_without_allocating() {
        use mc_bamboo_blocks::{Level, entity::raid::Raid};
        use mc_bamboo_core::BlockPos;

        let mut region = Region::new(2, 20, false);
        let pos = BlockPos::new(11, 64, 22);
        for id in [1, 2] {
            region.raids.raids.clear();
            region.raids.raids.insert(id, Raid::new(pos, 2));
            region.global.world_border.set_center(f64::from(id), 22.0);
            let ((level, _), count) = crate::alloc_count::allocations(|| region.block_level());
            assert_eq!(count, 0);
            assert_eq!(level.raid_at(pos).unwrap().id, id);
            assert_eq!(level.world_border().center_x(), f64::from(id));
        }
    }

    #[test]
    fn indirect_skeleton_death_uses_the_causing_players_current_looting() {
        use crate::{inbound::PlayerId, player::Player};
        use mc_bamboo_core::Hand;
        use mc_bamboo_protocol::{
            components::{ComponentValue, PatchEntry},
            packet::play::{ClientInformation, GameMode},
        };
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1025);
        let uuid = uuid::Uuid::from_u128(53);
        let position = Vec3::new(2.5, 64.0, 0.5);
        let mut player = Player::new(
            id,
            uuid,
            "Archer".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            position,
        );
        let mut sword = ItemStack::new(items::DIAMOND_SWORD, 1);
        let mut patch = sword.patch();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(
                mc_bamboo_loot::enchantment_id("minecraft:looting").unwrap(),
                3,
            )])),
        );
        (sword.added, sword.removed) = patch.to_opaque();
        let hand = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[hand] = sword;
        region.insert_player(player);
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let mut skeleton = world.prepare_entity(Entity::by_mob_type(
            MobType::Skeleton,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        skeleton.random = mc_bamboo_blocks::entity::JavaRandom::new(20261173);
        skeleton.with_mob(|_, mob| {
            mob.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::BOW, 1))
        });
        let uid = world.add_prepared_entity(skeleton);
        let mut source = DamageSource::player(id.0, position, false);
        source.kind = DamageKind::Arrow;
        source.direct = Some(2000);
        source.projectile_motion = Some(Vec3::new(1.0, 0.0, 0.0));
        assert!(world.hurt_mob(uid, source, 100.0));
        let entity = world.entity(uid).unwrap();
        let mob = entity.kind.mob().unwrap();
        assert_eq!(mob.last_hurt_by_player_ref, Some(*uuid.as_bytes()));
        assert!(mob.equipment.get(EquipmentSlot::MainHand).is_empty());
    }

    #[test]
    fn skeleton_death_uses_the_region_loot_table_and_drops_preserved_gear() {
        let mut region = Region::new(2, 20, false);
        let mut skeleton = Entity::by_mob_type(MobType::Skeleton, Vec3::new(0.5, 64.0, 0.5));
        skeleton.with_mob(|_, mob| {
            mob.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::BOW, 1));
            mob.equipment.set_drop_chance(EquipmentSlot::MainHand, 2.0);
        });
        // 世界种子 0 的首组战利品可以为空；连续击杀推进同一条表随机序列。
        // Seed zero can produce empty initial loot; repeated kills advance the same table stream.
        let mut saw_loot = false;
        for _ in 0..4 {
            {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                let uid = world.spawn_entity(skeleton.clone());
                assert!(world.hurt_mob(uid, DamageSource::environment(DamageKind::Fall), 100.0));
            }
            let spawned = region.entities.take_spawn_snapshots();
            let items: Vec<_> = spawned
                .iter()
                .filter_map(|entity| match &entity.kind {
                    KindPublic::Item { stack, .. } => Some(stack.item),
                    KindPublic::ExperienceOrb { .. } => panic!("environmental death awarded XP"),
                    _ => None,
                })
                .collect();
            let (last, loot) = items.split_last().expect("preserved bow drop");
            assert_eq!(*last, items::BOW);
            assert!(
                loot.iter()
                    .all(|&item| matches!(item, items::ARROW | items::BONE))
            );
            saw_loot |= !loot.is_empty();
        }
        assert!(saw_loot);
    }

    /// 宝库的四个 Level 钩子：探测范围内玩家、按 VAULT 战利品表解出奖励、
    /// 随机展示物品、消耗主手钥匙。
    #[test]
    fn vault_hooks_detect_resolve_display_and_consume() {
        use crate::{inbound::PlayerId, player::Player};
        use mc_bamboo_blocks::Level;
        use mc_bamboo_core::{BlockPos, Hand};
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1026);
        let uuid = uuid::Uuid::from_u128(77);
        let position = Vec3::new(1.5, 64.0, 0.5);
        let mut player = Player::new(
            id,
            uuid,
            "VaultOpener".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            position,
        );
        let hand = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[hand] = ItemStack::new(items::TRIAL_KEY, 2);
        region.insert_player(player);

        let (mut level, _ticks) = region.block_level();
        let pos = BlockPos::new(0, 64, 0);
        // `INCLUDING_CREATIVE_PLAYERS`：范围内玩家进候选。
        assert_eq!(level.vault_players(pos, 4.5), vec![*uuid.as_bytes()]);
        assert!(level.vault_players(pos, 0.5).is_empty());

        // VAULT 战利品表能解出一组物品（用奖励表）。
        let reward = level.vault_resolve_reward(
            pos,
            *uuid.as_bytes(),
            &ItemStack::new(items::TRIAL_KEY, 1),
            "minecraft:chests/trial_chambers/reward",
        );
        assert!(!reward.is_empty(), "reward table produced items");

        // 随机展示物品非空。
        let display =
            level.vault_random_display_item("minecraft:chests/trial_chambers/reward", pos);
        assert!(!display.is_empty(), "display item is not empty");

        // 生存模式扣主手钥匙（默认 1 把）。
        level.vault_consume_key(*uuid.as_bytes(), 1);
        assert_eq!(
            level.players.get(&id).unwrap().inventory.slots[hand].count,
            1
        );
    }

    /// 不祥物品生成器掉的表用 `level.getSeed() + lowResolutionPosition(pos).asLong()`
    /// 做种子：同一个世界随机源下，只换世界种子就会换掉掉落表的 uniform 数量权重。
    #[test]
    fn ominous_dispensing_seeds_from_the_level_seed() {
        use mc_bamboo_blocks::Level;
        use mc_bamboo_core::BlockPos;

        let pos = BlockPos::new(0, 64, 0);
        let loot_table = "minecraft:spawners/trial_chamber/items_to_drop_when_ominous";

        let mut region = Region::new(2, 20, false);
        let (mut level, _ticks) = region.block_level();

        level.random.source().set_seed(42);
        level.world_seed = 0;
        let first = level.trial_spawner_dispensing(pos, loot_table);

        level.random.source().set_seed(42);
        level.world_seed = 1;
        let second = level.trial_spawner_dispensing(pos, loot_table);

        assert!(
            !first.is_empty() && !second.is_empty(),
            "the table resolves"
        );
        assert_ne!(
            first, second,
            "the level seed must feed the dispensing loot table"
        );
    }

    #[test]
    fn trial_spawner_pending_conversion_only_changes_the_selected_player() {
        use crate::{inbound::PlayerId, player::Player};
        use mc_bamboo_blocks::{Effect, World, entity::mob::effects::EffectInstance};
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::registries::mob_effect;
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

        let mut region = Region::new(2, 20, false);
        for id in [1, 2] {
            let mut player = Player::new(
                PlayerId(id),
                uuid::Uuid::from_u128(id as u128),
                format!("P{id}"),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(2.5, 64.0, 0.5),
            );
            player
                .effects
                .add(EffectInstance::with_amplifier(mob_effect::BAD_OMEN, 600, 1));
            region.insert_player(player);
        }
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.push_effect(Effect::TrialSpawnerTransformBadOmen {
            player: 2_u128.to_be_bytes(),
            duration: 36000,
        });
        let players = world.trial_spawner_players(BlockPos::new(5, 64, 0), 14.0);
        assert_eq!(players.len(), 2);
        for player in players {
            let converted = player.uuid == 2_u128.to_be_bytes();
            assert_eq!(player.trial_omen, converted);
            assert_eq!(player.bad_omen_amplifier, (!converted).then_some(1));
        }
    }

    /// 试炼刷怪笼的玩家筛选照官方 `PlayerDetector.NO_CREATIVE_PLAYERS`：排除创造和旁观，
    /// 距离按整块坐标的平方距离 `< range²`。
    ///
    /// Trial spawner player detection follows vanilla `PlayerDetector.NO_CREATIVE_PLAYERS`:
    /// exclude creative and spectator players, using block-position `distSqr < range²`.
    #[test]
    fn trial_spawner_players_excludes_creative_spectator_and_uses_block_distance() {
        use crate::{inbound::PlayerId, player::Player};
        use mc_bamboo_blocks::Level;
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

        let mut region = Region::new(2, 20, false);
        let add = |region: &mut Region, id: i32, u: u128, mode: GameMode, pos: Vec3| {
            let player = Player::new(
                PlayerId(id),
                uuid::Uuid::from_u128(u),
                format!("P{id}"),
                mode,
                ClientInformation::default(),
                pos,
            );
            region.insert_player(player);
        };
        let pos = BlockPos::new(0, 64, 0);
        // 创造、旁观即使紧贴刷怪笼也不能被探测到。
        // Creative and spectator players right next to the spawner must not be detected.
        add(
            &mut region,
            1001,
            1,
            GameMode::Creative,
            Vec3::new(1.5, 64.0, 0.5),
        );
        add(
            &mut region,
            1002,
            2,
            GameMode::Spectator,
            Vec3::new(1.5, 64.0, 0.5),
        );
        // 整块坐标 (14, 64, 0) 距 (0, 64, 0) 平方距离 196 == 14²，不满足 `< range²`。
        // BlockPos (14, 64, 0) has distSqr 196 == 14², which fails `< range²`.
        add(
            &mut region,
            1003,
            3,
            GameMode::Survival,
            Vec3::new(14.0, 64.0, 0.5),
        );
        // 整块坐标 (13, 64, 0) 平方距离 169 < 196，且冒险模式也算有效玩家。
        // BlockPos (13, 64, 0) has distSqr 169 < 196, and adventure players are detected.
        add(
            &mut region,
            1004,
            4,
            GameMode::Survival,
            Vec3::new(13.9, 64.0, 0.5),
        );
        add(
            &mut region,
            1005,
            5,
            GameMode::Adventure,
            Vec3::new(2.0, 64.0, 0.5),
        );

        let (level, _ticks) = region.block_level();
        let detected: Vec<[u8; 16]> = level
            .trial_spawner_players(pos, 14.0)
            .into_iter()
            .map(|p| p.uuid)
            .collect();
        assert_eq!(
            detected,
            vec![
                *uuid::Uuid::from_u128(4).as_bytes(),
                *uuid::Uuid::from_u128(5).as_bytes(),
            ]
        );
    }

    /// 发射器目标的可用槽照 `canUseSlot && canDispenserEquipIntoSlot`：狼和僵尸只在
    /// `canPickUpLoot` 时每格都能装；狐狸只有主手；悦灵哪格都不行；骆驼没有驯服标志也能上鞍
    /// （`Camel.isTamed` 恒真）；驯服的驴身体和鞍都行，没驯服的不行。
    ///
    /// Dispenser target slots follow `canUseSlot && canDispenserEquipIntoSlot`: wolves and
    /// zombies take every slot only with `canPickUpLoot`; a fox only its main hand; an allay
    /// nothing; a camel takes a saddle without the tame flag (`Camel.isTamed` is always true);
    /// a tamed donkey takes body and saddle, a wild one neither.
    /// `EquipmentDispenseItemBehavior.dispenseEquipment`：只有 `instanceof Mob` 才
    /// `setGuaranteedDrop` 和 `setPersistenceRequired`；人偶和盔甲架只穿上。
    ///
    /// `EquipmentDispenseItemBehavior.dispenseEquipment`: only `instanceof Mob` gets
    /// `setGuaranteedDrop` and `setPersistenceRequired`; mannequins and armour stands are
    /// only dressed.
    #[test]
    fn dispensed_equipment_guarantees_drops_only_on_mobs() {
        use mc_bamboo_blocks::Level;

        for (kind, is_mob) in [
            (MobType::Zombie, true),
            (MobType::Mannequin, false),
            (MobType::ArmorStand, false),
        ] {
            let mut region = Region::new(2, 20, false);
            let entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            let before = entity
                .kind
                .mob()
                .map(|mob| mob.equipment.drop_chance(EquipmentSlot::Head))
                .expect("是生物");
            let uid = {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                world.spawn_entity(entity)
            };
            {
                let (mut level, _) = region.block_level();
                assert_eq!(
                    level.set_dispenser_equipment(uid, 4, ItemStack::new(items::IRON_HELMET, 1)),
                    Some(0)
                );
            }
            let mob = region
                .entities
                .get(uid)
                .and_then(|entity| entity.kind.mob().cloned())
                .expect("还在");
            assert_eq!(
                mob.equipment.get(EquipmentSlot::Head).item,
                items::IRON_HELMET
            );
            let chance = mob.equipment.drop_chance(EquipmentSlot::Head);
            if is_mob {
                assert!(chance > 1.0, "{kind:?}");
                assert!(mob.persistence_required, "{kind:?}");
            } else {
                assert_eq!(chance, before, "{kind:?}");
                assert!(!mob.persistence_required, "{kind:?}");
            }
        }
    }

    #[test]
    fn dispenser_targets_follow_can_use_slot_and_can_dispenser_equip() {
        use mc_bamboo_blocks::{Aabb, Level};

        let cases: [(MobType, bool, bool, [bool; 8]); 9] = [
            (MobType::Wolf, false, false, [false; 8]),
            (MobType::Wolf, true, false, [true; 8]),
            (MobType::Zombie, false, false, [false; 8]),
            (MobType::Zombie, true, false, [true; 8]),
            (
                MobType::Fox,
                true,
                false,
                [true, false, false, false, false, false, false, false],
            ),
            (MobType::Allay, true, false, [false; 8]),
            (
                MobType::Camel,
                false,
                false,
                [false, false, false, false, false, false, true, true],
            ),
            (
                MobType::Donkey,
                false,
                true,
                [false, false, false, false, false, false, true, true],
            ),
            (MobType::Donkey, false, false, [false; 8]),
        ];
        for (kind, loot, tame, expected) in cases {
            let mut region = Region::new(2, 20, false);
            let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            entity.with_mob(|_, mob| {
                mob.can_pick_up_loot = loot;
                if let Some(state) = mob.equine.as_mut() {
                    state.tame = tame;
                }
            });
            {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                world.spawn_entity(entity);
            }
            let (level, _) = region.block_level();
            let targets = level.dispenser_targets_in(Aabb::new(0.0, 64.0, 0.0, 1.0, 65.0, 1.0));
            let usable = targets.first().map_or([false; 8], |target| {
                target.equipment.each_ref().map(Option::is_some)
            });
            assert_eq!(usable, expected, "{kind:?} loot={loot} tame={tame}");
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static SERIAL_MELEE_COMMITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct WorkstationCells<'a, 'b> {
    level: &'a RegionLevel<'b>,
    machine: &'a dyn mc_bamboo_blocks::BlockEntity,
    items: &'a [ItemStack],
}

impl crate::block_drops::BlockAccess for WorkstationCells<'_, '_> {
    fn nbt(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        crate::region::block_entity_cell::read_during_tick(self.level, self.machine, pos)
    }
    fn components(&self, pos: BlockPos) -> Option<mc_bamboo_loot::BlockEntityView> {
        if pos == self.machine.pos() {
            use mc_bamboo_data::registries::data_component_type as kinds;
            use mc_bamboo_protocol::components::PatchEntry;
            // 刻执行时工作站已从方块实体表取出，用消耗燃料前的槽位补齐组件。
            // The ticking machine is out of the block entity table. Read its slots before consumption.
            let mut patch = self
                .level
                .block_items
                .get(&pos)
                .cloned()
                .unwrap_or_default();
            patch.put(
                kinds::CONTAINER,
                PatchEntry::Set(crate::block_items::container_contents_value(self.items)),
            );
            return Some(mc_bamboo_loot::BlockEntityView {
                nbt: None,
                components: crate::loot_stacks::component_json(&patch),
            });
        }
        crate::block_drops::collect_view(
            self.level.block_items,
            self.level.containers,
            self.level.block_entities,
            self.level.block_state(pos),
            pos,
        )
    }
}
