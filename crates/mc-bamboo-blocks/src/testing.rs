//! 单元测试用的假世界。

use std::collections::{HashMap, HashSet};

use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_data::{
    BlockAncestor, blocks, items,
    spawning::{self, MobCategory, MobSpawnerDef},
};
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_world::poi::{Occupancy, PoiStore};

use crate::block_entity::{BlockEntities, BlockEvents};

use crate::{
    Actor, BlockHit, BlockState, BlockTicks, Container, Level, LevelRandom, Outcome, Slots,
    container::redstone_signal,
    destroy_block,
    entity::{Entities, EntityStore},
    hopper::HopperEntity,
    level::{EntityTables, EquipTarget, LevelTables, RedstoneMemory},
    shape::Aabb,
};

const MIN_Y: i32 = -64;
const MAX_Y: i32 = 319;

/// 方块存在表里，没写过的格子是空气，世界外是 `void_air`。随机数的种子固定是 0，玩家总在附近。
pub(crate) struct TestLevel {
    pub(crate) spawn_cost: Option<spawning::MobSpawnCostDef>,
    pub(crate) spawn_table: Option<Vec<MobSpawnerDef>>,
    pub(crate) override_table: Option<Vec<MobSpawnerDef>>,
    blocks: HashMap<BlockPos, BlockState>,
    /// 整个世界的群系，缺省平原。 / The biome everywhere, plains by default.
    pub(crate) biome: i32,
    /// 方块变更版本戳：每次写方块 / 形状变化加一（守卫者视线缓存的差分单测用）。
    ///
    /// Block-change stamp, bumped on every write / shape change.
    block_change_stamp: std::cell::Cell<u64>,
    /// 测试「区块能不能 tick」时手动冻结的区块，两种判断共用这一份。
    pub(crate) frozen_chunks: HashSet<ChunkPos>,
    /// 冻结区块里还算在官方 `EntityTickList` 里的那些（模拟距离外、视距内）：实体不 tick，
    /// 但每刻仍跑 `checkDespawn`。
    ///
    /// Frozen chunks still in vanilla's `EntityTickList` (beyond the simulation
    /// distance, within the view distance): entities do not tick but still run
    /// `checkDespawn` every tick.
    pub(crate) listed_frozen_chunks: HashSet<ChunkPos>,
    /// 告示牌的内容。和区块存储一样，换成别的方块时丢掉。
    pub(crate) signs: HashMap<BlockPos, SignContent>,
    /// 头颅方块实体的 `note_block_sound`，只有那一格还是头颅时才读得到。
    pub(crate) note_block_sounds: HashMap<BlockPos, String>,
    /// 铜傀儡雕像组件表里的自定义名文本标签（`createStatue` / `removeStatue` 单测用）。
    pub(crate) statue_names: HashMap<BlockPos, mc_bamboo_nbt::Tag>,
    /// 几个人开着这一格箱子。
    pub(crate) open_counts: HashMap<BlockPos, i32>,
    /// 按写入顺序记下每一格写过什么，测试连锁顺序时用。
    pub(crate) writes: Vec<(BlockPos, BlockState)>,
    /// 假装有实体挡在任何有碰撞的方块上。
    pub(crate) obstructed: bool,
    pub(crate) random: LevelRandom,
    redstone: RedstoneMemory,
    /// 每一格的天空光和方块光。没设时是开阔的白天：天空光 15，方块光 0。
    pub(crate) light: Option<(i32, i32)>,
    /// 容器方块的槽位表。没有条目的容器方块什么也取不到，测试要显式放。
    pub(crate) containers: HashMap<BlockPos, Vec<ItemStack>>,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    game_event_listeners: crate::game_event::registry::GameEventListeners,
    /// 尖啸体测试用的玩家监守者警告等级，按玩家 uid。
    pub(crate) warden_warnings:
        HashMap<crate::entity::EntityUid, crate::behaviour::misc::warden::WardenSpawnTracker>,
    entities: Entities,
    /// 发射器能穿装备的生物。
    pub(crate) living: Vec<EquipTarget>,
    /// 方块能看见的游戏规则。默认和官方一样，`tnt_explodes` 为真。
    ///
    /// Game rules block logic can see. Vanilla defaults, so `tnt_explodes` starts true.
    pub(crate) rules: crate::gamerules::BlockGameRules,
    /// `block_loot_drops` 返回的掉落堆，测试 `destroyBlock` 的顺序时用。
    pub(crate) loot: Vec<ItemStack>,
    /// 每次调用 `block_loot_drops` / `process_block_experience` / `write_block` 时记下的写入数，
    /// 用来验证掉落在改方块之前。
    pub(crate) drop_order: Vec<(&'static str, usize)>,
    /// `Level.getWorldBorder()`。默认是官方默认边界。
    pub(crate) border: crate::WorldBorder,
    /// 生物能看见的玩家。默认没有。
    pub(crate) players: Vec<crate::entity::ctx::PlayerView>,
    pub(crate) player_order: u64,
    pub(crate) operator: Option<crate::entity::EntityUid>,
    /// 这些玩家在睡觉（`LivingEntity.isSleeping()`）。末影珍珠读它。
    ///
    /// These players are sleeping (`LivingEntity.isSleeping()`), read by ender pearls.
    pub(crate) sleeping: Vec<crate::entity::EntityUid>,
    /// `Level.getSkyDarken()`。默认是开阔的白天（0）。
    pub(crate) sky_darken: i32,
    /// `getDifficulty().getId()`，缺省普通。 / `getDifficulty().getId()`, normal by default.
    pub(crate) difficulty: i32,
    /// `Level.clock_ticks()`：主世界时钟整数刻。默认 0。
    pub(crate) clock_ticks: i64,
    /// `Level.block_weather()` 的天气快照，默认晴天；引雷测试要设成雷暴。
    pub(crate) weather: crate::weather::BlockWeather,
    /// POI 只读表。假世界放 POI 方块时同刻登记，让 `findLightningRod` 等
    /// POI 查询在单测里能跑（只在测试构建里用 `mc-bamboo-world`）。
    pub(crate) poi: PoiStore,
    /// 组队规则单测里强制 `Entity.doTeamsAllowDamage` 的返回值；`None` 走缺省真。
    /// `players_can_harm` 也读它，再叠 `pvp`。
    ///
    /// Force `Entity.doTeamsAllowDamage`'s result in team-rule unit tests; `None`
    /// keeps the default true. `players_can_harm` reads it too, gated by `pvp`.
    pub(crate) teams_allow_damage: Option<bool>,
    /// `ServerPlayer.canHarmPlayer` 里的 PVP 开关，默认开。
    ///
    /// The PVP flag in `ServerPlayer.canHarmPlayer`, on by default.
    pub(crate) pvp: bool,
    /// 对每名玩家都受出生点保护的格子（[`Level::spawn_protected`]）。
    ///
    /// Cells under spawn protection for every player ([`Level::spawn_protected`]).
    pub(crate) spawn_protected: HashSet<BlockPos>,
    /// [`Level::dimension`]，默认主世界。
    pub(crate) dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    /// [`Level::max_chained_neighbor_updates`]，默认官方的 1000000。
    pub(crate) max_chained_neighbor_updates: i32,
    /// [`Level::raid_at`] 对每一格都回答的袭击；默认没有。
    ///
    /// The raid [`Level::raid_at`] answers for every cell; none by default.
    pub(crate) raid: Option<crate::entity::raid::RaidView>,
    /// [`Level::entity_team`] 的表：实体 UUID → 队伍下标。
    ///
    /// The [`Level::entity_team`] table: entity UUID → team index.
    pub(crate) entity_teams: Vec<([u8; 16], u32)>,
    /// [`Level::locates_structures`] 的答案。
    ///
    /// The answer to [`Level::locates_structures`].
    pub(crate) locates_structures: bool,
}

impl TestLevel {
    pub(crate) fn new() -> Self {
        Self {
            blocks: HashMap::new(),
            biome: mc_bamboo_data::registries::biome::PLAINS,
            block_change_stamp: std::cell::Cell::new(0),
            spawn_cost: None,
            spawn_table: None,
            override_table: None,
            frozen_chunks: HashSet::new(),
            listed_frozen_chunks: HashSet::new(),
            signs: HashMap::new(),
            note_block_sounds: HashMap::new(),
            statue_names: HashMap::new(),
            open_counts: HashMap::new(),
            writes: Vec::new(),
            obstructed: false,
            random: LevelRandom::new(0),
            redstone: RedstoneMemory::default(),
            light: None,
            containers: HashMap::new(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: HashMap::new(),
            entities: Entities::default(),
            living: Vec::new(),
            rules: crate::gamerules::BlockGameRules::vanilla(),
            loot: Vec::new(),
            drop_order: Vec::new(),
            border: crate::WorldBorder::default(),
            players: Vec::new(),
            player_order: 0,
            operator: None,
            sleeping: Vec::new(),
            sky_darken: 0,
            difficulty: 2,
            clock_ticks: 0,
            weather: crate::weather::BlockWeather::CLEAR,
            poi: PoiStore::new(),
            teams_allow_damage: None,
            pvp: true,
            spawn_protected: HashSet::new(),
            dimension: &mc_bamboo_data::dimension::OVERWORLD,
            max_chained_neighbor_updates: crate::world::MAX_CHAINED_NEIGHBOR_UPDATES,
            raid: None,
            entity_teams: Vec::new(),
            locates_structures: false,
        }
    }

    fn bump_block_change_stamp(&self) {
        self.block_change_stamp
            .set(self.block_change_stamp.get().wrapping_add(1));
    }

    /// 直接写一格，不做任何连锁。
    pub(crate) fn set(&mut self, pos: BlockPos, state: BlockState) {
        self.bump_block_change_stamp();
        let old = self.block_state(pos);
        self.blocks.insert(pos, state);
        self.poi.on_block_state_change(pos, old.0, state.0);
    }

    pub(crate) fn get(&self, pos: BlockPos) -> BlockState {
        self.block_state(pos)
    }

    /// 给这一格放一张槽位表，模拟官方的容器方块实体。
    pub(crate) fn set_container(&mut self, pos: BlockPos, slots: Vec<ItemStack>) {
        self.containers.insert(pos, slots);
    }

    /// 冻结或恢复一个区块，方块逻辑和实体 tick 都按这份集合判断。
    pub(crate) fn set_frozen(&mut self, chunk: ChunkPos, frozen: bool) {
        if frozen {
            self.frozen_chunks.insert(chunk);
        } else {
            self.frozen_chunks.remove(&chunk);
        }
    }

    /// 世界里已经生成的实体。
    pub(crate) fn entities(&self) -> &Entities {
        &self.entities
    }

    /// 打开游戏事件录制，供测试核对发出的游戏事件序列。
    pub(crate) fn enable_game_event_log(&mut self) {
        self.game_event_listeners.observed = Some(Vec::new());
    }

    /// 取出已录制的游戏事件并重置缓冲区。
    pub(crate) fn take_game_event_log(
        &mut self,
    ) -> Vec<(
        crate::game_event::GameEvent,
        mc_bamboo_core::Vec3,
        crate::game_event::dispatch::EventContext,
    )> {
        self.game_event_listeners
            .observed
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// 方块表的只读快照，给降频对拍的只读视图用。
    #[cfg(test)]
    pub(crate) fn blocks_snapshot(&self) -> HashMap<BlockPos, BlockState> {
        self.blocks.clone()
    }

    /// 给两段式并行驱动的算阶段用。
    pub(crate) fn entities_mut_for_test(&mut self) -> &mut Entities {
        &mut self.entities
    }

    /// 换一张实体表（降频对拍用固定 ID 起点）。
    #[cfg(test)]
    pub(crate) fn set_entities(&mut self, entities: Entities) {
        self.entities = entities;
    }

    /// 测试断言里按具体类型读方块实体。实现者一侧可以直接碰自己的表。
    pub(crate) fn block_entity<T: crate::BlockEntity>(&self, pos: BlockPos) -> Option<&T> {
        self.block_entities.get(pos)
    }

    /// 差分测试用的休眠开关。
    #[cfg(test)]
    pub(crate) fn sleep_enabled(&mut self, enabled: bool) {
        self.block_entities.set_sleep_enabled(enabled);
    }

    /// 上一刻有多少个 ticker 真跑过。
    #[cfg(test)]
    pub(crate) fn due_count(&self) -> usize {
        self.block_entities.due_count()
    }

    /// 把整个区块的方块实体装盒再放回，模拟搬区块。
    #[cfg(test)]
    pub(crate) fn box_chunk(&mut self, chunk: ChunkPos) {
        let boxed = self
            .block_entities
            .take_chunk(chunk)
            .expect("tick 边界可以搬");
        self.block_entities.insert_chunk(boxed);
    }

    /// 把整个区块的红石记忆装盒再放回，两边时钟可以不同。
    #[cfg(test)]
    pub(crate) fn box_redstone(&mut self, chunk: ChunkPos, taken_at: i64, put_at: i64) {
        let boxed = self.redstone.take_chunk(chunk, taken_at);
        self.redstone.insert_chunk(boxed, put_at);
    }

    /// 冻结或恢复区块时通知方块实体日程。
    #[cfg(test)]
    pub(crate) fn set_chunk_block_entity_ticking(&mut self, chunk: ChunkPos, ticks: bool) {
        self.block_entities.set_chunk_ticking(chunk, ticks);
    }
}

impl LevelTables for TestLevel {
    fn block_entities_table(&self) -> &BlockEntities {
        &self.block_entities
    }

    fn block_entities_table_mut(&mut self) -> &mut BlockEntities {
        &mut self.block_entities
    }

    fn block_events_table(&self) -> &BlockEvents {
        &self.block_events
    }

    fn block_events_table_mut(&mut self) -> &mut BlockEvents {
        &mut self.block_events
    }

    fn redstone_table(&self) -> &RedstoneMemory {
        &self.redstone
    }

    fn redstone_table_mut(&mut self) -> &mut RedstoneMemory {
        &mut self.redstone
    }

    fn game_event_listeners(&self) -> Option<&crate::game_event::registry::GameEventListeners> {
        Some(&self.game_event_listeners)
    }

    fn game_event_listeners_mut(
        &mut self,
    ) -> Option<&mut crate::game_event::registry::GameEventListeners> {
        Some(&mut self.game_event_listeners)
    }
}

impl EntityTables for TestLevel {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for TestLevel {
    fn max_chained_neighbor_updates(&self) -> i32 {
        self.max_chained_neighbor_updates
    }

    fn block_change_stamp(&self) -> u64 {
        self.block_change_stamp
            .get()
            .wrapping_add(self.block_entities.shape_stamp())
    }

    fn difficulty_id(&self) -> i32 {
        self.difficulty
    }

    fn sky_darken(&self) -> i32 {
        self.sky_darken
    }

    fn clock_ticks(&self) -> i64 {
        self.clock_ticks
    }

    fn dimension(&self) -> &'static mc_bamboo_data::dimension::DimensionFacts {
        self.dimension
    }

    fn for_each_player(&self, visit: &mut dyn FnMut(&crate::entity::ctx::PlayerView)) {
        for player in &self.players {
            visit(player);
        }
    }

    fn teams_allow_damage(&self, _attacker: Option<u32>, _target: Option<u32>) -> bool {
        self.teams_allow_damage.unwrap_or(true)
    }

    fn players_can_harm(&self, attacker: Option<u32>, target: Option<u32>) -> bool {
        self.pvp && self.teams_allow_damage(attacker, target)
    }

    fn warn_warden(&mut self, _pos: BlockPos, target: crate::entity::EntityUid) -> Option<i32> {
        self.warden_warnings.entry(target).or_default().try_warn()
    }

    fn player_section_order(&self, _uid: crate::entity::EntityUid) -> u64 {
        self.player_order
    }

    fn player_is_op(&self, uid: crate::entity::EntityUid) -> bool {
        self.operator == Some(uid)
    }

    fn player_sleeping(&self, uid: crate::entity::EntityUid) -> bool {
        self.sleeping.contains(&uid)
    }

    fn world_border(&self) -> crate::WorldBorder {
        self.border.clone()
    }

    fn spawn_protected(&self, _player: crate::entity::EntityUid, pos: BlockPos) -> bool {
        self.spawn_protected.contains(&pos)
    }

    fn chunk_ticks_blocks(&self, chunk: ChunkPos) -> bool {
        !self.frozen_chunks.contains(&chunk)
    }

    /// 测试世界不增量维护段哈希，每次逐格现算，公式和录制层没有段哈希时的回退扫描相同。
    /// 有了它红石缓存的守卫在测试世界里也能比对段哈希、真的命中。
    ///
    /// The test world keeps no incremental section hash; it scans the section with the same
    /// formula as the recording fallback, so the redstone cache guard can match and replay here.
    fn section_hash(&self, chunk: ChunkPos, section_y: i32) -> Option<u128> {
        let mut hash = 0_u128;
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    let pos = BlockPos::new(chunk.x * 16 + x, section_y * 16 + y, chunk.z * 16 + z);
                    hash ^= mc_bamboo_core::section_hash::cell_hash(
                        x as usize,
                        y as usize,
                        z as usize,
                        self.block_state(pos).0,
                    );
                }
            }
        }
        Some(hash)
    }

    fn chunk_ticks_entities(&self, chunk: ChunkPos) -> bool {
        !self.frozen_chunks.contains(&chunk)
    }

    fn chunk_has_entity_ticking_status(&self, chunk: ChunkPos) -> bool {
        !self.frozen_chunks.contains(&chunk) || self.listed_frozen_chunks.contains(&chunk)
    }

    fn block_state(&self, pos: BlockPos) -> BlockState {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return BlockState(blocks::VOID_AIR);
        }
        self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn write_block(&mut self, pos: BlockPos, state: BlockState, _flags: u32) -> bool {
        if !(MIN_Y..=MAX_Y).contains(&pos.y) {
            return false;
        }
        self.bump_block_change_stamp();
        let old = self.block_state(pos);
        if !old.is_same_block(state) {
            self.signs.remove(&pos);
            self.note_block_sounds.remove(&pos);
            self.statue_names.remove(&pos);
        }
        self.blocks.insert(pos, state);
        self.poi.on_block_state_change(pos, old.0, state.0);
        self.writes.push((pos, state));
        self.drop_order.push(("write", self.writes.len()));
        true
    }

    fn poi_type_at(&self, pos: BlockPos) -> Option<u8> {
        self.poi.get_type(pos)
    }

    fn poi_count_in_range(&self, center: BlockPos, radius: i32, kind: u8, occupancy: u8) -> usize {
        let occupancy = match occupancy {
            0 => Occupancy::HasSpace,
            1 => Occupancy::IsOccupied,
            2 => Occupancy::Any,
            _ => return 0,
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
        let occupancy = match occupancy {
            0 => Occupancy::HasSpace,
            1 => Occupancy::IsOccupied,
            2 => Occupancy::Any,
            _ => return None,
        };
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
        let occupancy = match occupancy {
            0 => Occupancy::HasSpace,
            1 => Occupancy::IsOccupied,
            2 => Occupancy::Any,
            _ => return Vec::new(),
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

    fn is_unobstructed(&self, _boxes: &[Aabb]) -> bool {
        !self.obstructed
    }

    fn min_y(&self) -> i32 {
        MIN_Y
    }

    fn max_y(&self) -> i32 {
        MAX_Y
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    fn natural_spawn_table(&self, pos: BlockPos, category: MobCategory) -> &[MobSpawnerDef] {
        self.spawn_table
            .as_deref()
            .unwrap_or_else(|| spawning::for_biome_id(self.biome_id(pos)).mobs_to_spawn(category))
    }

    fn natural_spawn_cost(
        &self,
        pos: BlockPos,
        entity_type: i32,
    ) -> Option<spawning::MobSpawnCostDef> {
        self.spawn_cost
            .filter(|cost| cost.entity_type == entity_type)
            .or_else(|| spawning::for_biome_id(self.biome_id(pos)).spawn_cost(entity_type))
    }

    fn charges_natural_spawn_cost(&self, entity_type: i32) -> bool {
        self.spawn_cost
            .is_some_and(|cost| cost.entity_type == entity_type)
            || spawning::any_spawn_cost(entity_type)
    }

    fn structure_spawn_override(
        &self,
        _pos: BlockPos,
        _category: MobCategory,
    ) -> Option<&[MobSpawnerDef]> {
        self.override_table.as_deref()
    }

    /// 测试世界处处是平原。
    ///
    /// The test level is plains everywhere.
    fn biome_id(&self, _pos: BlockPos) -> i32 {
        self.biome
    }

    fn noise_biome_id(&self, _pos: BlockPos) -> i32 {
        mc_bamboo_data::registries::biome::PLAINS
    }

    fn is_randomly_ticking_section(&self, chunk: ChunkPos, section_y: i32) -> bool {
        self.blocks.iter().any(|(pos, state)| {
            pos.chunk() == chunk
                && pos.y >> 4 == section_y
                && (state.is_randomly_ticking() || state.is_fluid_randomly_ticking())
        })
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        true
    }

    fn block_weather(&self) -> crate::weather::BlockWeather {
        self.weather
    }

    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        let (sky, block) = self.light.unwrap_or((15, 0));
        match layer {
            LightLayer::Sky => sky,
            LightLayer::Block => block,
        }
    }

    fn sign(&self, pos: BlockPos) -> Option<SignContent> {
        if !self.block_state(pos).is_a(BlockAncestor::SignBlock) {
            return None;
        }
        Some(self.signs.get(&pos).cloned().unwrap_or_default())
    }

    fn set_sign(&mut self, pos: BlockPos, content: SignContent) -> bool {
        if !self.block_state(pos).is_a(BlockAncestor::SignBlock) {
            return false;
        }
        self.signs.insert(pos, content);
        true
    }

    /// 和官方的假世界不同，这里可以给头颅方块实体放一个 `note_block_sound`。
    /// 换成别的方块以后那个方块实体就没了，和 [`Level::sign`] 一样读不到。
    fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        if !self
            .block_state(pos)
            .is_a(BlockAncestor::AbstractSkullBlock)
        {
            return None;
        }
        self.note_block_sounds.get(&pos).cloned()
    }

    fn statue_custom_name(&self, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        self.statue_names.get(&pos).cloned()
    }

    fn set_statue_custom_name(&mut self, pos: BlockPos, name: Option<mc_bamboo_nbt::Tag>) {
        match name {
            Some(name) => {
                self.statue_names.insert(pos, name);
            }
            None => {
                self.statue_names.remove(&pos);
            }
        }
    }

    fn known_container(&self, pos: BlockPos) -> bool {
        self.containers.contains_key(&pos)
    }

    fn with_container(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut dyn Container)) -> bool {
        let Some(slots) = self.containers.get_mut(&pos) else {
            return false;
        };
        let mut container = Slots::new(slots);
        f(&mut container);
        true
    }

    fn with_slots(
        &mut self,
        pos: BlockPos,
        len: usize,
        f: &mut dyn FnMut(&mut [ItemStack]),
    ) -> bool {
        let slots = self
            .containers
            .entry(pos)
            .or_insert_with(|| vec![ItemStack::empty(); len]);
        if slots.len() != len {
            *slots = vec![ItemStack::empty(); len];
        }
        f(slots);
        true
    }

    fn slots_at(&self, pos: BlockPos) -> Vec<ItemStack> {
        self.containers.get(&pos).cloned().unwrap_or_default()
    }

    fn container_open_count(&self, pos: BlockPos) -> i32 {
        self.open_counts.get(&pos).copied().unwrap_or(0)
    }

    fn change_container_open_count(&mut self, pos: BlockPos, delta: i32) {
        *self.open_counts.entry(pos).or_insert(0) += delta;
    }

    fn chest_positions_in(
        &self,
        center: BlockPos,
        horizontal: i32,
        vertical: i32,
    ) -> Vec<BlockPos> {
        let mut out: Vec<_> = self
            .blocks
            .iter()
            .filter(|(pos, state)| {
                state.is_a(BlockAncestor::ChestBlock)
                    && (pos.x - center.x).abs() <= horizontal
                    && (pos.y - center.y).abs() <= vertical
                    && (pos.z - center.z).abs() <= horizontal
            })
            .map(|(pos, _)| *pos)
            .collect();
        out.sort_unstable();
        out
    }

    fn clear_container(&mut self, pos: BlockPos) {
        self.containers.remove(&pos);
    }

    fn own_container_counts(&self, pos: BlockPos) -> Vec<i32> {
        self.containers
            .get(&pos)
            .map(|slots| slots.iter().map(|stack| stack.count).collect())
            .unwrap_or_default()
    }

    fn container_signal(&self, pos: BlockPos) -> i32 {
        let Some(slots) = self.containers.get(&pos) else {
            return 0;
        };
        redstone_signal(slots.iter(), slots.len())
    }

    fn with_hopper(&mut self, pos: BlockPos, f: &mut dyn FnMut(&mut HopperEntity)) -> bool {
        let Some(hopper) = self.block_entities.get_mut(pos) else {
            return false;
        };
        f(hopper);
        true
    }

    fn dispenser_targets(&self) -> Vec<EquipTarget> {
        self.living.clone()
    }

    fn block_game_rules(&self) -> crate::gamerules::BlockGameRules {
        self.rules
    }

    fn raid_at(&self, _pos: BlockPos) -> Option<crate::entity::raid::RaidView> {
        self.raid
    }

    fn locates_structures(&self) -> bool {
        self.locates_structures
    }

    fn entity_team(&self, uuid: &[u8; 16]) -> Option<u32> {
        self.entity_teams
            .iter()
            .find(|(owner, _)| owner == uuid)
            .map(|(_, team)| *team)
    }

    fn block_loot_drops(
        &mut self,
        _state: BlockState,
        _pos: BlockPos,
        _breaker_type: Option<i32>,
    ) -> Vec<ItemStack> {
        self.drop_order.push(("drops", self.writes.len()));
        self.loot.clone()
    }

    /// 爆炸掉落和缺省一样是空的，只记下走的是不带衰减的那一支。
    /// Explosion drops stay empty as by default; only the undecayed branch is noted.
    fn explosion_block_drops(
        &mut self,
        _state: BlockState,
        _pos: BlockPos,
        _source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        self.drop_order.push(("explosion", self.writes.len()));
        Vec::new()
    }

    /// 同上，记下带衰减（`EXPLOSION_RADIUS`）的那一支。
    /// As above, noting the decayed (`EXPLOSION_RADIUS`) branch.
    fn explosion_block_drops_decayed(
        &mut self,
        _state: BlockState,
        _pos: BlockPos,
        _radius: f32,
        _source_type: Option<i32>,
    ) -> Vec<ItemStack> {
        self.drop_order
            .push(("explosion_decayed", self.writes.len()));
        Vec::new()
    }

    fn process_block_experience(&mut self, _tool: &ItemStack, amount: i32) -> i32 {
        self.drop_order
            .push(("block_experience", self.writes.len()));
        amount
    }

    fn set_dispenser_equipment(
        &mut self,
        entity_id: i32,
        component_slot: i32,
        stack: ItemStack,
    ) -> Option<u16> {
        let target = self
            .living
            .iter_mut()
            .find(|target| target.entity_id == entity_id)?;
        let index = usize::try_from(component_slot).ok()?;
        let stored = target.equipment.get_mut(index)?.as_mut()?;
        *stored = stack;
        u16::try_from(component_slot).ok()
    }
}

/// 站在原点、看着南方的玩家，主手拿着 `item`。UUID 全是零，创造模式。
pub(crate) fn actor_holding(item: i32) -> Actor {
    Actor {
        uid: 0,
        uuid: [0; 16],
        position: Vec3::new(0.5, 70.0, 0.5),
        yaw: 0.0,
        head_yaw: 0.0,
        pitch: 0.0,
        secondary_use: false,
        main_hand: item,
        off_hand: items::AIR,
        eye_height: 1.62,
        block_interaction_range: 5.0,
        may_build: true,
        prevents_block_drops: true,
        can_use_game_master_blocks: false,
        text_filtering: false,
        respawn: None,
    }
}

/// 点在这一格顶面的中间。
pub(crate) fn top_hit(pos: BlockPos) -> BlockHit {
    BlockHit {
        pos,
        face: Direction::Up,
        location: Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 1.0,
            f64::from(pos.z) + 0.5,
        ),
        inside: false,
    }
}

/// 主手右键。
pub(crate) fn use_item(level: &mut TestLevel, actor: &Actor, hit: BlockHit) -> Outcome {
    crate::use_item_on(level, &mut BlockTicks::new(), actor, Hand::Main, &hit)
}

/// 主手对着空气右键。
pub(crate) fn use_in_air(level: &mut TestLevel, actor: &Actor) -> Outcome {
    crate::use_item(level, &mut BlockTicks::new(), actor, Hand::Main)
}

/// 空手的玩家破坏这一格。
pub(crate) fn break_block(level: &mut TestLevel, pos: BlockPos) -> Outcome {
    let actor = actor_holding(items::AIR);
    destroy_block(level, &mut BlockTicks::new(), &actor, pos)
}
