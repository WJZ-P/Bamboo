//! 生成期生物的 `finalizeSpawn`：结构模板里的生物（`StructureTemplate.placeEntities` 的
//! `finalizeSpawn(level, difficulty, STRUCTURE, null)`）和下界生成期刷出的炽足兽
//! （`NaturalSpawner.spawnMobsForChunkGeneration` 的 `CHUNK_GENERATION`）。
//!
//! 官方这两处的 `level` 都是 `WorldGenRegion`：`getRandom()` 是区域随机源
//! （`worldgen_region_random` 工厂在中心区块世界原点取的源，每个区域新建一份），
//! `getCurrentDifficultyAt` 是 `DifficultyInstance(难度, 主世界时钟, 0, 月相亮度)`。
//! 下界、末地的噪声设置用 `LegacyRandomSource`，所以区域随机源就是一个 `LegacyRandom`，
//! 直接当 [`World`] 的世界随机源用，各生物现成的 `finalize_spawn` 取数和官方逐位相同。
//! 生物自己的随机源（构造时的 `UUID`、朝向，猪灵的 `createSpawnWeapon`）官方不带种子，
//! 这里按世界种子和区块派生，可重放。
//!
//! 难度和主世界时钟取生成任务派发时的快照，居住时间为零。
//!
//! The `finalizeSpawn` of generation-time mobs: structure template mobs
//! (`StructureTemplate.placeEntities`, `finalizeSpawn(level, difficulty,
//! STRUCTURE, null)`) and nether generation-time striders
//! (`spawnMobsForChunkGeneration`, `CHUNK_GENERATION`). Both run on a
//! `WorldGenRegion`, whose `getRandom()` is the region random (a fresh
//! `worldgen_region_random` source at the centre chunk's origin). The nether's
//! and end's noise settings use `LegacyRandomSource`, so the region random is a
//! `LegacyRandom` and serves directly as the [`World`]'s level random: the mobs'
//! existing `finalize_spawn` code draws exactly what vanilla draws. Entity
//! randoms (constructor UUID / yaw, the piglin's `createSpawnWeapon`) are
//! unseeded in vanilla and derived here from the world seed and chunk. Difficulty and the
//! overworld clock travel with the dispatched task. Inhabited time is zero.

use mc_bamboo_blocks::{
    Aabb, BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, EntityTables, Level,
    LevelRandom, LevelTables, RedstoneMemory, World,
    archive::entity::{read_entity_tree, write_entity_tree},
    entity::{
        Entity, EntityRow, EntityUid, FIRST_ENTITY_ID, JavaRandom,
        mob::{
            MobType,
            spawn::{self, SpawnReason},
        },
    },
    gamerules::BlockGameRules,
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, Vec3, sign::SignContent};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::LevelHeight;
use mc_bamboo_worldgen::{
    chunk::Generator, feature::GeneratedEntity, gen_spawn::GenerationSpawn, random::Random,
    structure::jigsaw::place::PlacedEntity,
};

use crate::{world_options::WorldGenConfig, worldgen::with_generator};

/// 派发生成任务时的世界难度、主世界时钟和游戏刻，不参与地形缓存。
/// Difficulty, overworld clock and game time at dispatch, outside the terrain cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GenerationTime {
    pub(crate) difficulty: i32,
    pub(crate) clock: i64,
    /// 骆驼的站姿起点读游戏刻，调昼夜时间不改变它。
    /// Camels date their standing pose by game time, independent of daylight changes.
    pub(crate) game_time: i64,
}

impl Default for GenerationTime {
    fn default() -> Self {
        Self {
            difficulty: 2,
            clock: 0,
            game_time: 0,
        }
    }
}

/// 生成期区域：只有区域随机源、维度事实和一张临时实体表（骑手要先进表才能骑上去）。
/// 方块按空气读（这几种生物的 `finalizeSpawn` 不读方块），群系按生成器重算。
///
/// A generation region: the region random, the dimension facts and a scratch
/// entity table (riders must be in a table to mount). Blocks read as air (these
/// mobs' `finalizeSpawn` reads none); biomes are recomputed from the generator.
struct RegionLevel<'a> {
    facts: &'static DimensionFacts,
    height: LevelHeight,
    generator: &'a Generator,
    random: LevelRandom,
    region_random: Option<Random>,
    hut_cat: bool,
    time: GenerationTime,
    rules: BlockGameRules,
    block_entities: BlockEntities,
    block_events: BlockEvents,
    redstone: RedstoneMemory,
    entities: EntityStore,
}

impl<'a> RegionLevel<'a> {
    /// `(cx, cz)` 这一区块的生成区域。实体编号从 `first_uid` 起，种子源按世界种子、`salt`
    /// 和区块派生。
    ///
    /// The generation region of chunk `(cx, cz)`. Entity ids start at
    /// `first_uid`; the seed source derives from the world seed, `salt` and the chunk.
    fn new(
        config: &WorldGenConfig,
        generator: &'a Generator,
        chunk: ChunkPos,
        first_uid: EntityUid,
        salt: i64,
        time: GenerationTime,
    ) -> Self {
        let facts = DimensionFacts::of(config.dimension);
        // 编号不能落进玩家那一段（`FIRST_ENTITY_ID` 以下），写条目时乘客会被当成玩家跳过。
        // Ids must stay out of the player range (below `FIRST_ENTITY_ID`), or
        // passengers would be skipped as players when entries are written.
        let mut entities = EntityStore::with_next_id(first_uid.max(FIRST_ENTITY_ID));
        entities.set_entity_seed_source(JavaRandom::new(
            config.seed
                ^ salt
                ^ i64::from(chunk.x).wrapping_mul(0x2F0F_1F25_37C5_4E1B)
                ^ i64::from(chunk.z).wrapping_mul(0x5851_F42D_4C95_7F2D),
        ));
        let (random, region_random) = match generator.region_random_at(chunk.x, chunk.z) {
            Random::Legacy(source) => (LevelRandom::from_source(source), None),
            source @ Random::Xoroshiro(_) => (LevelRandom::new(0), Some(source)),
        };
        Self {
            facts,
            height: LevelHeight::of(facts),
            generator,
            random,
            region_random,
            hut_cat: false,
            time,
            rules: BlockGameRules::vanilla(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            redstone: RedstoneMemory::default(),
            entities,
        }
    }

    /// 表里一个实体和它整棵乘客树写成实体条目（不带 `UUID`，交付时再取）。
    ///
    /// One entity in the table and its whole passenger tree as an entry
    /// (without `UUID`; one is drawn at delivery).
    fn entry(&self, root: EntityUid) -> Option<Tag> {
        let row = self.entities.get(root)?.split();
        let lookup = |uid: EntityUid| self.entities.get(uid).map(Entity::split);
        let Ok(Tag::Compound(mut fields)) = write_entity_tree(&row, &lookup) else {
            return None;
        };
        strip_uuids(&mut fields);
        Some(Tag::Compound(fields))
    }
}

/// 去掉条目和乘客里的 `UUID`。
/// Drop `UUID` from an entry and its passengers.
fn strip_uuids(fields: &mut Vec<(String, Tag)>) {
    fields.retain(|(key, _)| key != "UUID");
    for (key, value) in fields.iter_mut() {
        if key == "Passengers"
            && let Tag::List(children) = value
        {
            for child in children {
                if let Tag::Compound(child) = child {
                    strip_uuids(child);
                }
            }
        }
    }
}

impl LevelTables for RegionLevel<'_> {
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
}

impl EntityTables for RegionLevel<'_> {
    fn entities_table(&self) -> &EntityStore {
        &self.entities
    }

    fn entities_table_mut(&mut self) -> &mut EntityStore {
        &mut self.entities
    }
}

impl Level for RegionLevel<'_> {
    fn block_state(&self, pos: BlockPos) -> BlockState {
        if self.height.contains(pos.y) {
            BlockState(mc_bamboo_data::blocks::AIR)
        } else {
            BlockState(mc_bamboo_data::blocks::VOID_AIR)
        }
    }

    fn write_block(&mut self, _pos: BlockPos, _state: BlockState, _flags: u32) -> bool {
        false
    }

    fn is_unobstructed(&self, _boxes: &[Aabb]) -> bool {
        true
    }

    fn min_y(&self) -> i32 {
        self.height.min_y()
    }

    fn max_y(&self) -> i32 {
        self.height.max_y()
    }

    fn dimension(&self) -> &'static DimensionFacts {
        self.facts
    }

    fn random(&self) -> &LevelRandom {
        &self.random
    }

    fn mob_spawn_random(&self) -> &dyn mc_bamboo_blocks::RandomSource {
        match &self.region_random {
            Some(source) => source,
            None => self.random.source(),
        }
    }

    fn cats_spawn_as_black(&self, _pos: BlockPos) -> bool {
        self.hut_cat
    }

    fn enchant_mob_spawn_equipment(
        &self,
        stack: &mut mc_bamboo_protocol::item::ItemStack,
        special: f32,
    ) {
        crate::interaction::level::enchant_spawn_gear(
            mc_bamboo_loot::LootData::built_in(),
            stack,
            special,
            self.mob_spawn_random(),
        );
    }

    fn difficulty_id(&self) -> i32 {
        self.time.difficulty
    }

    fn clock_ticks(&self) -> i64 {
        self.time.clock
    }

    fn block_game_rules(&self) -> BlockGameRules {
        self.rules
    }

    fn is_randomly_ticking_section(&self, _chunk: ChunkPos, _section_y: i32) -> bool {
        false
    }

    fn any_player_close_enough_to(&self, _pos: BlockPos, _max_distance: i32) -> bool {
        false
    }

    fn brightness(&self, layer: LightLayer, _pos: BlockPos) -> i32 {
        match layer {
            LightLayer::Sky if self.facts.has_skylight => 15,
            _ => 0,
        }
    }

    /// `WorldGenRegion.getBiome`：八角插值后夹进区块高度的 quart 群系。
    ///
    /// `WorldGenRegion.getBiome`: the zoomed quart biome clamped into the chunk height.
    fn biome_id(&self, pos: BlockPos) -> i32 {
        self.generator.region_biome(pos.x, pos.y, pos.z) as i32
    }

    fn noise_biome_id(&self, pos: BlockPos) -> i32 {
        self.generator
            .region_noise_biome(pos.x >> 2, pos.y >> 2, pos.z >> 2) as i32
    }

    fn sign(&self, _pos: BlockPos) -> Option<SignContent> {
        None
    }

    fn set_sign(&mut self, _pos: BlockPos, _content: SignContent) -> bool {
        false
    }

    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }
}

/// 模板实体条目的种子盐（和生成期刷怪的分开，两边的实体随机源互不相干）。
/// The seed salt of template entities (apart from generation spawning).
const TEMPLATE_SALT: i64 = 0x0054_454D_504C;

/// 生成期刷怪的种子盐。 The seed salt of generation-time spawning.
const SPAWN_SALT: i64 = 0x0053_5041_574E;

/// 区块 `(cx, cz)` 跑 FEATURES 时放下的模板实体写成实体条目，按 `addFreshEntityWithPassengers`
/// 的先后：生物照 `StructureTemplate.placeEntities` 在这一区块的区域随机源上依次跑
/// `finalizeSpawn(STRUCTURE)`（装备、幼年、附魔、记忆……），骑士的坐骑 / 骑手一起写进条目。
/// 不是生物、或者游戏层不认识的实体原样写成条目。
///
/// The template entities placed while chunk `(cx, cz)` runs FEATURES, as
/// entries in `addFreshEntityWithPassengers` order. Mobs run
/// `finalizeSpawn(STRUCTURE)` in turn on this chunk's region random, as
/// `StructureTemplate.placeEntities` does; jockey mounts and riders join the
/// entry. Non-mobs and unknown types pass through unchanged.
pub fn template_entity_entries(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    entities: &[PlacedEntity],
) -> Vec<Tag> {
    structure_entity_entries(config, cx, cz, &[], entities).1
}

/// 按结构件实际放置顺序交错处理直接生成的生物和模板实体，共用区块的区域随机源。
/// 不调用 `finalizeSpawn` 的末地城潜影贝和未识别的类型原样返回在首项。
///
/// Interleave piece-created mobs and template entities in placement order on one
/// region random. Return end city shulkers and unknown types unchanged in the first list.
pub fn structure_entity_entries(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    mobs: &[GeneratedEntity],
    templates: &[PlacedEntity],
) -> (Vec<GeneratedEntity>, Vec<Tag>) {
    structure_entries_at(config, cx, cz, mobs, templates, GenerationTime::default())
}

pub(crate) fn structure_entries_at(
    config: &WorldGenConfig,
    cx: i32,
    cz: i32,
    mobs: &[GeneratedEntity],
    templates: &[PlacedEntity],
    time: GenerationTime,
) -> (Vec<GeneratedEntity>, Vec<Tag>) {
    let finalize = |mob: &GeneratedEntity| {
        MobType::by_entity_type(mob.entity_type).is_some_and(|kind| kind != MobType::Shulker)
    };
    if templates.is_empty() && !mobs.iter().any(finalize) {
        return (mobs.to_vec(), Vec::new());
    }
    let built = with_generator(config, |generator| {
        let chunk = ChunkPos::new(cx, cz);
        let mut level = RegionLevel::new(
            config,
            generator,
            chunk,
            FIRST_ENTITY_ID,
            TEMPLATE_SALT,
            time,
        );
        let mut ticks = BlockTicks::new();
        ticks.set_time(time.game_time);
        let mut out = Vec::with_capacity(mobs.len() + templates.len());
        let mut kept = Vec::new();
        let mut pending = templates.iter().peekable();
        for i in 0..=mobs.len() {
            while let Some(template) = pending.next_if(|t| t.preceding_mobs <= i || i == mobs.len())
            {
                let entry = crate::worldgen_entities::template_entity_tag(template);
                // `finalizeMobs` 关掉的模板（冰屋地下室）不建实体、不取随机数，条目原样写出。
                // Templates placed without `finalizeMobs` (the igloo basement) build no entity and
                // draw nothing; the entry is written as is.
                if !template.finalize {
                    out.push(entry);
                    continue;
                }
                out.push(finalize_entry(&mut level, &mut ticks, &entry).unwrap_or(entry));
            }
            if let Some(mob) = mobs.get(i) {
                if finalize(mob) {
                    // 府邸标记先取悦灵数量，再逐只初始化，下一件沿用同一随机源。
                    // Draw the mansion group size before finalizing each allay on the same stream.
                    let count = if mob.entity_type == mc_bamboo_data::registries::entity_type::ALLAY
                    {
                        level.mob_spawn_random().next_int(3) + 1
                    } else {
                        1
                    };
                    for _ in 0..count {
                        out.extend(finalize_structure_mob(&mut level, &mut ticks, mob));
                    }
                } else {
                    kept.push(*mob);
                }
            }
        }
        Ok((kept, out))
    });
    built.unwrap_or_else(|_| {
        (
            mobs.to_vec(),
            templates
                .iter()
                .map(crate::worldgen_entities::template_entity_tag)
                .collect(),
        )
    })
}

/// 结构件代码建的一只生物：`create(STRUCTURE)` → 持久 / 满血 →
/// `snapTo(x + 0.5, y, z + 0.5, 0, 0)` → `finalizeSpawn(STRUCTURE)` →
/// `addFreshEntityWithPassengers`，写成实体条目。
///
/// One mob built by structure piece code: `create(STRUCTURE)` → persistence /
/// full health → `snapTo(x + 0.5, y, z + 0.5, 0, 0)` →
/// `finalizeSpawn(STRUCTURE)` → `addFreshEntityWithPassengers`, as an entry.
fn finalize_structure_mob(
    level: &mut RegionLevel<'_>,
    ticks: &mut BlockTicks,
    mob: &GeneratedEntity,
) -> Option<Tag> {
    let kind = MobType::by_entity_type(mob.entity_type)?;
    let (x, y, z) = mob.pos;
    let at = Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
    // 只有女巫小屋直接生成猫，变种池仍须取一次 nextInt(1)。
    // Only huts create a cat in piece code. Its singleton variant pool still draws nextInt(1).
    level.hut_cat = kind == MobType::Cat;
    let uid = {
        let mut world = World::new(level, ticks);
        let mut entity = world.prepare_entity(Entity::by_mob_type(kind, at));
        snap_to(&mut entity, at, 0.0);
        entity.with_mob(|_, state| {
            state.persistence_required = mob.persistence_required;
            // `heal(getMaxHealth())`：新实体本来就满血，这里照官方显式写一遍。
            // `heal(getMaxHealth())`: a fresh mob is already full; set it explicitly.
            if mob.full_health {
                state.health = state
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::MAX_HEALTH)
                    as f32;
            }
        });
        spawn::finalize_spawn(&mut world, kind, &mut entity, SpawnReason::Structure);
        let uid = world.add_prepared_entity(entity);
        world.finish_jockeys(uid);
        uid
    };
    level.hut_cat = false;
    let top = topmost_vehicle(&level.entities, uid);
    let tag = level.entry(top);
    for uid in level.entities.ids() {
        level.entities.take_row_leaving_dimension(uid);
    }
    tag
}

/// 一条模板实体条目：读成实体、是生物就跑 `finalizeSpawn(STRUCTURE)`，再写回条目。
/// 读不进来（游戏层不认识的类型）返回 `None`，调用方原样保留。
///
/// One template entry: read it, run `finalizeSpawn(STRUCTURE)` on a mob, write
/// it back. `None` when the type is unknown; the caller keeps it verbatim.
fn finalize_entry(level: &mut RegionLevel<'_>, ticks: &mut BlockTicks, entry: &Tag) -> Option<Tag> {
    // 占位号直接用表的号（读完把分配器推过去），读进来的骑乘关系不用改号。
    // Placeholders are the table's own ids (the allocator is advanced past
    // them), so read riding links need no renumbering.
    let ids = level.entities.ids_handle().clone();
    let mut next = ids.peek();
    let rows = read_entity_tree(entry, &mut next).ok()??;
    while ids.peek() < next {
        ids.allocate();
    }
    let mut rows = rows.into_iter();
    let mut entity = level.entities.seed_loaded_row(rows.next()?).into_entity();
    // 模板里的乘客（官方模板都没有）原样跟着根实体进表。
    // Template passengers (no vanilla template has any) follow the root as is.
    for passenger in rows {
        let passenger = level.entities.seed_loaded_row(passenger);
        level.entities.admit_row(passenger);
    }
    let uid = entity.id;
    // 盔甲架在 Bamboo 里借用生物的结构，官方它不是 `Mob`，不跑 `finalizeSpawn`。
    // Armour stands borrow the mob structure here but are not a vanilla `Mob`.
    let kind = entity
        .kind
        .mob()
        .map(|mob| mob.mob_type)
        .filter(|&kind| kind != MobType::ArmorStand);
    {
        let mut world = World::new(level, ticks);
        if let Some(kind) = kind {
            spawn::finalize_spawn(&mut world, kind, &mut entity, SpawnReason::Structure);
        }
        world.add_prepared_entity(entity);
        if kind.is_some() {
            world.finish_jockeys(uid);
        }
    }
    let top = topmost_vehicle(&level.entities, uid);
    let tag = level.entry(top);
    for uid in level.entities.ids() {
        level.entities.take_row_leaving_dimension(uid);
    }
    tag
}

/// 顺着 `vehicle` 往上找到整棵骑乘树的根（鸡骑士的鸡在僵尸下面）。
/// Follow `vehicle` up to the riding tree's root (a chicken jockey's chicken).
fn topmost_vehicle(store: &EntityStore, uid: EntityUid) -> EntityUid {
    let mut at = uid;
    for _ in 0..8 {
        match store.public_at(at).and_then(|public| public.vehicle) {
            Some(vehicle) if store.public_at(vehicle).is_some() => at = vehicle,
            _ => break,
        }
    }
    at
}

/// 下界生成期刷出的生物（炽足兽）：照 `spawnMobsForChunkGeneration` 依次 `create` →
/// `snapTo(x, y, z, yRot, 0)` → 在这一区块 `SPAWN` 阶段的区域随机源上跑
/// `finalizeSpawn(CHUNK_GENERATION)`（僵尸猪灵 / 小炽足兽骑手、鞍、幼年）→
/// `addFreshEntityWithPassengers`。返回实体行（骑手跟在坐骑后面），编号从 `first_uid` 起。
/// `spawn_monsters` 是 `SPAWN_MONSTERS` 规则（`isSpawningMonsters` 的另一半；`SPAWN_MOBS`
/// 为假时调用方根本不刷）。游戏层不认识的类型跳过。
///
/// Nether generation-time mobs (striders): `create` → `snapTo(x, y, z, yRot, 0)`
/// → `finalizeSpawn(CHUNK_GENERATION)` on this chunk's `SPAWN`-stage region
/// random (zombified piglin / baby strider riders, saddle, babies) →
/// `addFreshEntityWithPassengers`. Returns the rows (riders after their mount),
/// ids from `first_uid`. `spawn_monsters` is the `SPAWN_MONSTERS` rule.
pub(crate) fn generation_spawn_rows(
    config: &WorldGenConfig,
    generator: &Generator,
    chunk: ChunkPos,
    spawned: &[GenerationSpawn],
    spawn_monsters: bool,
    first_uid: EntityUid,
    time: GenerationTime,
) -> Vec<EntityRow> {
    let mut level = RegionLevel::new(config, generator, chunk, first_uid, SPAWN_SALT, time);
    spawn_generation_mobs(&mut level, spawned, spawn_monsters);
    level
        .entities
        .ids()
        .into_iter()
        .filter_map(|uid| level.entities.take_row_leaving_dimension(uid))
        .collect()
}

/// 同 [`generation_spawn_rows`]，每只（连同骑手）写成一条实体条目，对拍用。
///
/// Like [`generation_spawn_rows`], one entry per mob with its riders; for the oracle.
pub fn generation_spawn_entries(
    config: &WorldGenConfig,
    chunk: ChunkPos,
    spawned: &[GenerationSpawn],
    spawn_monsters: bool,
) -> Result<Vec<Tag>, String> {
    with_generator(config, |generator| {
        let mut level = RegionLevel::new(
            config,
            generator,
            chunk,
            FIRST_ENTITY_ID,
            SPAWN_SALT,
            GenerationTime::default(),
        );
        let roots = spawn_generation_mobs(&mut level, spawned, spawn_monsters);
        Ok(roots
            .into_iter()
            .filter_map(|uid| level.entry(uid))
            .collect())
    })
}

/// 在 `level` 上依次生成、`finalizeSpawn`、放进表；返回每只的编号（骑手不算）。
///
/// Create, finalize and add each mob on `level`; returns each mob's id (riders
/// excluded).
fn spawn_generation_mobs(
    level: &mut RegionLevel<'_>,
    spawned: &[GenerationSpawn],
    spawn_monsters: bool,
) -> Vec<EntityUid> {
    level.rules.spawn_monsters = spawn_monsters;
    let mut ticks = BlockTicks::new();
    let mut world = World::new(level, &mut ticks);
    // 组数据在一组之间共享；成年炽足兽每次都换一份新的，所以整块共用一份也一样。
    // Group data is shared within a group; adult striders always start a fresh
    // one, so one per chunk behaves the same.
    let mut group = None;
    let mut roots = Vec::with_capacity(spawned.len());
    for mob in spawned {
        let Some(kind) = MobType::by_entity_type(mob.entity_type) else {
            continue;
        };
        let at = Vec3::new(mob.x, mob.y, mob.z);
        let mut entity = world.prepare_entity(Entity::by_mob_type(kind, at));
        snap_to(&mut entity, at, mob.y_rot);
        spawn::finalize_spawn_with_group(&mut world, kind, &mut entity, &mut group);
        let uid = world.add_prepared_entity(entity);
        world.finish_jockeys(uid);
        roots.push(uid);
    }
    roots
}

/// `Entity.snapTo(x, y, z, yRot, 0)`。
fn snap_to(entity: &mut Entity, at: Vec3, y_rot: f32) {
    entity.position = at;
    entity.old_position = at;
    entity.y_rot = y_rot;
    entity.with_mob(|_, mob| {
        mob.x_rot = 0.0;
        mob.y_rot_o = y_rot;
        mob.x_rot_o = 0.0;
    });
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::DimId;

    use super::*;
    use crate::world_options::LevelType;

    #[test]
    fn template_and_direct_mobs_share_placement_order() {
        use mc_bamboo_data::registries::entity_type;
        let config = overworld(42);
        let direct = GeneratedEntity {
            entity_type: entity_type::IRON_GOLEM,
            pos: (2, 65, 2),
            persistence_required: true,
            full_health: false,
        };
        let mut middle = PlacedEntity {
            preceding_mobs: 1,
            finalize: true,
            block_pos: direct.pos,
            x: 2.5,
            y: 65.,
            z: 2.5,
            y_rot: 0.,
            x_rot: 0.,
            raw_y_rot: 0.,
            tag: Tag::Compound(vec![
                ("id".into(), Tag::String("minecraft:iron_golem".into())),
                ("PersistenceRequired".into(), Tag::Byte(1)),
                ("anger_end_time".into(), Tag::Long(0)),
            ]),
        };
        let last = GeneratedEntity {
            pos: (4, 65, 4),
            ..direct
        };
        let reference = structure_entity_entries(&config, 0, 0, &[direct, direct, last], &[]).1;
        let mixed =
            |template| structure_entity_entries(&config, 0, 0, &[direct, last], &[template]).1;
        assert_eq!(mixed(middle.clone()), reference);
        middle.finalize = false;
        let unfinalized = mixed(middle);
        assert!(!summary(&unfinalized[1]).contains("bonus=true"));
        assert_eq!(
            unfinalized[2],
            structure_entity_entries(&config, 0, 0, &[direct, last], &[]).1[1]
        );
    }

    #[test]
    fn structure_mobs_draw_from_the_region_source_without_reseeding() {
        use mc_bamboo_data::registries::entity_type;
        let config = overworld(42);
        with_generator(&config, |generator| {
            let mut ticks = BlockTicks::new();
            let mut level = RegionLevel::new(
                &config,
                generator,
                ChunkPos::new(-71, -16),
                FIRST_ENTITY_ID,
                TEMPLATE_SALT,
                GenerationTime::default(),
            );
            let expected = generator.region_random_at(-71, -16);
            assert!(matches!(expected, Random::Xoroshiro(_)));
            for i in 0..3 {
                let mob = GeneratedEntity {
                    entity_type: entity_type::ELDER_GUARDIAN,
                    pos: (-1136 + i, 50, -256),
                    persistence_required: true,
                    full_health: true,
                };
                let entry = finalize_structure_mob(&mut level, &mut ticks, &mob).unwrap();
                let bonus =
                    (expected.next_double() - expected.next_double()) * 0.114_850_000_000_000_01;
                let left = expected.next_float() < 0.05;
                assert_eq!(
                    field(&entry, "LeftHanded"),
                    Some(&Tag::Byte(i8::from(left)))
                );
                assert_eq!(follow_bonus(&entry), Some(&Tag::Double(bonus)));
            }
            assert_eq!(level.mob_spawn_random().next_long(), expected.next_long());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn structure_camel_pose_uses_elapsed_ticks_independently_of_daylight() {
        let camel = GeneratedEntity {
            entity_type: mc_bamboo_data::registries::entity_type::CAMEL,
            pos: (2, 64, 3),
            persistence_required: true,
            full_health: true,
        };
        let (_, entries) = structure_entries_at(
            &overworld(101),
            0,
            0,
            &[camel],
            &[],
            GenerationTime {
                game_time: 12345,
                clock: 96000,
                ..Default::default()
            },
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(field(&entries[0], "LastPoseTick"), Some(&Tag::Long(12292)));
    }

    #[test]
    fn mixed_structure_pieces_keep_their_placement_and_random_order() {
        use mc_bamboo_data::registries::entity_type;
        let config = overworld(101);
        let piece = GeneratedEntity {
            entity_type: entity_type::ELDER_GUARDIAN,
            pos: (2, 50, 3),
            persistence_required: true,
            full_health: true,
        };
        let template = |preceding_mobs| PlacedEntity {
            preceding_mobs,
            finalize: true,
            block_pos: (1, 50, 1),
            x: 1.5,
            y: 50.0,
            z: 1.5,
            y_rot: 0.0,
            x_rot: 0.0,
            raw_y_rot: 0.0,
            tag: Tag::Compound(vec![(
                "id".into(),
                Tag::String("minecraft:guardian".into()),
            )]),
        };
        let (kept, entries) = structure_entity_entries(
            &config,
            0,
            0,
            &[piece; 2],
            &[template(0), template(1), template(1)],
        );
        assert!(kept.is_empty());
        let elder = "minecraft:elder_guardian";
        let guard = "minecraft:guardian";
        assert_eq!(
            entries.iter().map(|e| string(e, "id")).collect::<Vec<_>>(),
            [guard, elder, guard, guard, elder]
        );
        with_generator(&config, |generator| {
            let random = generator.region_random_at(0, 0);
            for entry in &entries {
                let amount =
                    (random.next_double() - random.next_double()) * 0.114_850_000_000_000_01;
                assert_eq!(follow_bonus(entry), Some(&Tag::Double(amount)));
                assert_eq!(
                    field(entry, "LeftHanded"),
                    Some(&Tag::Byte(i8::from(random.next_float() < 0.05)))
                );
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn hard_nether_spawn_equipment_uses_the_enchantment_provider() {
        use mc_bamboo_data::registries::entity_type;
        let config = nether(42);
        let mobs = (0..64)
            .map(|i| GeneratedEntity {
                entity_type: entity_type::ZOMBIFIED_PIGLIN,
                pos: (i % 16, 65, i / 16),
                persistence_required: true,
                full_health: false,
            })
            .collect::<Vec<_>>();
        let enchanted = |time| {
            let (_, entries) = structure_entries_at(&config, 0, 0, &mobs, &[], time);
            assert_eq!(entries.len(), mobs.len());
            entries
                .iter()
                .filter(|entry| {
                    field(entry, "equipment")
                        .and_then(|gear| field(gear, "mainhand"))
                        .and_then(|stack| field(stack, "components"))
                        .and_then(|components| field(components, "minecraft:enchantments"))
                        .is_some()
                })
                .count()
        };
        assert_eq!(enchanted(GenerationTime::default()), 0);
        assert!(
            enchanted(GenerationTime {
                difficulty: 3,
                clock: 1_920_000,
                ..Default::default()
            }) > 0
        );
    }

    #[test]
    fn generation_difficulty_uses_overworld_time_and_zero_inhabited_ticks() {
        use mc_bamboo_blocks::entity::ctx::BlockView;
        for (config, clock, difficulty, expected) in [
            (overworld(3), 0, 2, 1.5),
            (overworld(3), 0, 3, 2.25),
            (overworld(3), 68 * 24_000, 3, 3.0),
            (nether(3), 68 * 24_000, 3, 3.75),
            (nether(3), 68 * 24_000, 0, 0.0),
        ] {
            with_generator(&config, |generator| {
                let mut level = RegionLevel::new(
                    &config,
                    generator,
                    ChunkPos::new(0, 0),
                    FIRST_ENTITY_ID,
                    SPAWN_SALT,
                    GenerationTime {
                        difficulty,
                        clock,
                        ..Default::default()
                    },
                );
                let mut ticks = BlockTicks::new();
                let world = World::new(&mut level, &mut ticks);
                assert_eq!(
                    BlockView::effective_difficulty(&world, BlockPos::new(1, 64, 1)),
                    expected
                );
                Ok(())
            })
            .unwrap();
        }
    }

    /// 下界的生成配置（带结构）。 A nether generation config with structures.
    fn nether(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
        .for_dimension(DimId::Nether)
    }

    fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
        let Tag::Compound(fields) = tag else {
            return None;
        };
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    fn follow_bonus(tag: &Tag) -> Option<&Tag> {
        let Tag::List(attributes) = field(tag, "attributes")? else {
            return None;
        };
        let range = attributes
            .iter()
            .find(|attr| string(attr, "id") == "minecraft:follow_range")?;
        let Tag::List(modifiers) = field(range, "modifiers")? else {
            return None;
        };
        let bonus = modifiers
            .iter()
            .find(|modifier| string(modifier, "id") == "minecraft:random_spawn_bonus")?;
        field(bonus, "amount")
    }

    fn string(tag: &Tag, key: &str) -> String {
        match field(tag, key) {
            Some(Tag::String(value)) => value.clone(),
            _ => String::new(),
        }
    }

    /// 装备槽里的物品名，空槽是空串。 The item in an equipment slot, empty if none.
    fn slot(tag: &Tag, name: &str) -> String {
        field(tag, "equipment")
            .and_then(|equipment| field(equipment, name))
            .map(|stack| string(stack, "id"))
            .unwrap_or_default()
    }

    /// 条目的摘要：类型、主手、四件盔甲、幼年、左撇子、跟随距离加成、乘客。
    /// An entry's summary.
    fn summary(tag: &Tag) -> String {
        let slot = |name: &str| slot(tag, name);
        let passengers = match field(tag, "Passengers") {
            Some(Tag::List(list)) => list.iter().map(summary).collect::<Vec<_>>().join(";"),
            _ => String::new(),
        };
        format!(
            "{} main={} head={} chest={} legs={} feet={} saddle={} baby={:?} age={:?} left={:?} bonus={} [{}]",
            string(tag, "id"),
            slot("mainhand"),
            slot("head"),
            slot("chest"),
            slot("legs"),
            slot("feet"),
            slot("saddle"),
            field(tag, "IsBaby"),
            field(tag, "Age"),
            field(tag, "LeftHanded"),
            format!("{:?}", field(tag, "attributes")).contains("random_spawn_bonus"),
            passengers
        )
    }

    /// 种子 1 的下界堡垒遗迹（`dimension-starts`：起点区块 (12, 0)）里放了模板生物的几个区块。
    /// Chunks of seed 1's nether bastion (start chunk (12, 0)) holding template mobs.
    const BASTION_CHUNKS: [(i32, i32); 5] = [(12, -2), (12, 0), (12, 2), (13, -2), (13, 0)];

    /// 堡垒遗迹模板里的猪灵、猪灵蛮兵跑过 `finalizeSpawn(STRUCTURE)`：猪灵留着模板给的弩 / 金剑、
    /// 有的穿上金甲；蛮兵拿到金斧、`HOME` 记的是下界；每只都有跟随距离的随机加成；同一区块重跑
    /// 结果相同。改坏确认见 `.agent-notes.md`。
    ///
    /// Bastion template piglins and brutes ran `finalizeSpawn(STRUCTURE)`: piglins
    /// keep the template's crossbow / golden sword and some wear golden armour;
    /// brutes hold golden axes with a nether `HOME`; every mob has the random
    /// follow-range bonus; reruns are identical.
    #[test]
    fn bastion_template_mobs_run_finalize_spawn() {
        let config = nether(1);
        let (mut piglins, mut brutes, mut armoured) = (0, 0, 0);
        for (cx, cz) in BASTION_CHUNKS {
            let result = crate::worldgen_features::game_features(&config, cx, cz, None).unwrap();
            let entries = template_entity_entries(&config, cx, cz, &result.template_entities);
            assert_eq!(
                entries,
                template_entity_entries(&config, cx, cz, &result.template_entities),
                "同一区块重跑要相同"
            );
            for entry in &entries {
                let text = summary(entry);
                assert!(
                    text.contains("bonus=true"),
                    "没跑 Mob.finalizeSpawn：{text}"
                );
                match string(entry, "id").as_str() {
                    "minecraft:piglin" => {
                        piglins += 1;
                        assert!(
                            text.contains("main=minecraft:crossbow")
                                || text.contains("main=minecraft:golden_sword"),
                            "猪灵空手：{text}"
                        );
                        assert!(
                            text.contains("baby=Some(Byte(0))"),
                            "STRUCTURE 不抽幼年：{text}"
                        );
                        if ["head", "chest", "legs", "feet"]
                            .iter()
                            .any(|name| !slot(entry, name).is_empty())
                        {
                            armoured += 1;
                        }
                    }
                    "minecraft:piglin_brute" => {
                        brutes += 1;
                        assert!(
                            text.contains("main=minecraft:golden_axe"),
                            "蛮兵没有金斧：{text}"
                        );
                        let brain = format!("{:?}", field(entry, "Brain"));
                        assert!(
                            brain.contains("minecraft:home")
                                && brain.contains("minecraft:the_nether"),
                            "蛮兵的 HOME 要记下界：{brain}"
                        );
                    }
                    other => panic!("意外的模板实体 {other}"),
                }
            }
        }
        assert!(piglins >= 5 && brutes >= 5, "猪灵 {piglins}、蛮兵 {brutes}");
        assert!(armoured > 0, "{piglins} 只猪灵里应该有穿金甲的");
    }

    /// 一批区块里各放 8 只炽足兽走生成期的 `finalizeSpawn`：有僵尸猪灵骑手（手拿诡异菌钓竿、
    /// 坐骑上了鞍）、有小炽足兽骑手，骑手的 `vehicle` 指着同一批里的炽足兽；关掉
    /// `SPAWN_MONSTERS` 以后一个僵尸猪灵都没有，小炽足兽骑手照旧。
    ///
    /// Eight striders per chunk through generation `finalizeSpawn`: zombified
    /// piglin riders (warped fungus on a stick, saddled mount) and baby strider
    /// riders appear, riders point at striders of the same batch; with
    /// `SPAWN_MONSTERS` off no zombified piglin appears, baby riders still do.
    #[test]
    fn generation_striders_get_riders_saddles_and_babies() {
        use mc_bamboo_blocks::entity::mob::Mob;
        use mc_bamboo_data::{items, registries::entity_type};
        use mc_bamboo_protocol::packet::play::EquipmentSlot;

        let config = nether(42);
        let count = |spawn_monsters: bool| {
            let (mut piglin_riders, mut baby_riders) = (0, 0);
            with_generator(&config, |generator| {
                for cx in 0..40 {
                    let spawned: Vec<GenerationSpawn> = (0..8)
                        .map(|i| GenerationSpawn {
                            entity_type: entity_type::STRIDER,
                            x: f64::from(cx * 16 + 2 + i),
                            y: 31.0,
                            z: 5.5,
                            y_rot: 10.0 * i as f32,
                        })
                        .collect();
                    let rows = generation_spawn_rows(
                        &config,
                        generator,
                        ChunkPos::new(cx, 0),
                        &spawned,
                        spawn_monsters,
                        FIRST_ENTITY_ID,
                        GenerationTime::default(),
                    );
                    let mobs: Vec<(EntityUid, Option<EntityUid>, Mob)> = rows
                        .into_iter()
                        .map(|row| {
                            let entity = row.into_entity();
                            let vehicle = entity.vehicle;
                            (entity.id, vehicle, entity.kind.mob().expect("生物").clone())
                        })
                        .collect();
                    for (_, vehicle, mob) in &mobs {
                        let Some(vehicle) = vehicle else {
                            assert_eq!(mob.mob_type, MobType::Strider);
                            continue;
                        };
                        let (_, _, mount) = mobs
                            .iter()
                            .find(|(uid, _, _)| uid == vehicle)
                            .expect("骑手的坐骑在同一批里");
                        assert_eq!(mount.mob_type, MobType::Strider);
                        match mob.mob_type {
                            MobType::ZombifiedPiglin => {
                                piglin_riders += 1;
                                assert_eq!(
                                    mob.equipment.get(EquipmentSlot::MainHand).item,
                                    items::WARPED_FUNGUS_ON_A_STICK
                                );
                                assert_eq!(
                                    mount.equipment.get(EquipmentSlot::Saddle).item,
                                    items::SADDLE
                                );
                            }
                            MobType::Strider => {
                                baby_riders += 1;
                                assert!(mob.is_baby(), "炽足兽骑手是幼年");
                            }
                            other => panic!("意外的骑手 {other:?}"),
                        }
                    }
                }
                Ok(())
            })
            .unwrap();
            (piglin_riders, baby_riders)
        };
        let (piglin_riders, baby_riders) = count(true);
        assert!(
            piglin_riders > 0 && baby_riders > 0,
            "{piglin_riders} / {baby_riders}"
        );
        let (piglin_riders, baby_riders) = count(false);
        assert_eq!(piglin_riders, 0, "关掉 SPAWN_MONSTERS 不该有僵尸猪灵骑手");
        assert!(baby_riders > 0);
    }

    /// 主世界的生成配置（带结构）。 An overworld generation config with structures.
    fn overworld(seed: i64) -> WorldGenConfig {
        WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        }
    }

    #[test]
    fn igloo_basement_places_both_clerics_once_without_finalization() {
        use mc_bamboo_worldgen::{
            feature::{FeatureChunks, Heightmaps, world::FeatureWorld},
            random::{Random, WorldgenRandom},
            structure::{pieces::Piece, post_process::igloo::igloo},
        };
        let mut piece = Piece::plain("minecraft:iglu", [0; 6], 0);
        piece.put_str("Template", "minecraft:igloo/bottom");
        piece.put_str("Rot", "CLOCKWISE_90");
        piece.put_int("TPX", 0);
        piece.put_int("TPY", 72);
        piece.put_int("TPZ", 9);
        let mut heights = Heightmaps::new(0);
        heights.world_surface_wg.fill(64);
        let chunks = FeatureChunks {
            center_x: 0,
            center_z: 0,
            min_y: 0,
            height: 96,
            blocks: std::array::from_fn(|_| {
                vec![vec![mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR); 256]; 96]
            }),
            biomes: std::array::from_fn(|_| vec![vec![0; 64]; 6]),
            heights: [heights; 9],
            post_processing: std::array::from_fn(|_| Vec::new()),
        };
        let random = WorldgenRandom::new(Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(0)));
        // 绕 (3, 7) 顺时针旋转后两个方块坐标分别落在 z=15、17。
        // Clockwise rotation around (3, 7) puts the two block positions at z=15 and 17.
        for (cz, z, x_pos, id) in [
            (0, 15, 9.5, "minecraft:villager"),
            (1, 17, 9.699999988079071, "minecraft:zombie_villager"),
        ] {
            let mut world = FeatureWorld::new(&chunks, 63, 0).unwrap();
            igloo(
                &mut world,
                &mut piece,
                [0, 0, cz * 16, 15, 95, cz * 16 + 15],
                &random,
            )
            .unwrap();
            let templates = world.template_entities;
            assert_eq!(templates.len(), 1);
            let entity = &templates[0];
            assert_eq!(entity.block_pos, (9, 47, z));
            assert_eq!(
                (entity.x, entity.y, entity.z),
                (x_pos, 47.0, f64::from(z) + 0.5)
            );
            let entries = template_entity_entries(&overworld(0), 0, cz, &templates);
            assert_eq!(
                entries,
                [crate::worldgen_entities::template_entity_tag(entity)]
            );
            assert_eq!(string(&entries[0], "id"), id);
            assert!(field(&entries[0], "UUID").is_none());
            let data = field(&entries[0], "VillagerData").unwrap();
            assert_eq!(string(data, "profession"), "minecraft:cleric");
            assert_eq!(string(data, "type"), "minecraft:plains");
        }
    }

    /// 区块 `(cx, cz)` 这次 FEATURES 放下的结构生物条目（和 `compute_feature_run` 同一份调用）。
    /// The structure mob entries of chunk `(cx, cz)`'s FEATURES run.
    fn structure_entries(config: &WorldGenConfig, cx: i32, cz: i32) -> Vec<Tag> {
        let result = crate::worldgen_features::game_features(config, cx, cz, None).unwrap();
        let (kept, entries) =
            structure_entity_entries(config, cx, cz, &result.entities, &result.template_entities);
        assert!(
            kept.is_empty(),
            "主世界没有不 finalize 的结构生物：{kept:?}"
        );
        entries
    }

    /// 主世界结构里的生物都生成、都跑过 `finalizeSpawn(STRUCTURE)`（跟随距离加成）而且持久：
    /// 女巫小屋的女巫和黑猫（种子 42 区块 (-17, 22)）、海底废墟的溺尸（种子 0 (28, 21)）、
    /// 海底神殿的远古守卫者（种子 0 (-71, -16)）、林地府邸的卫道士和唤魔者（种子 42
    /// (-6380, -6053)，结构生成的唤魔者不当巡逻队长、头上没有旗帜）、村庄的村民（种子 2
    /// (-26, 15)，模板实体）。
    ///
    /// Overworld structure mobs exist, ran `finalizeSpawn(STRUCTURE)` (follow-range
    /// bonus) and persist: the swamp hut's witch and black cat, ocean ruin drowned,
    /// monument elder guardians, mansion vindicators and evokers (a structure evoker
    /// never leads a patrol, so no banner), and village villagers (template entities).
    #[test]
    fn overworld_structure_mobs_run_finalize_spawn() {
        let ids = |entries: &[Tag]| -> Vec<String> {
            entries.iter().map(|entry| string(entry, "id")).collect()
        };
        let finalized = |entry: &Tag| summary(entry).contains("bonus=true");
        let persistent =
            |entry: &Tag| matches!(field(entry, "PersistenceRequired"), Some(Tag::Byte(1)));

        let hut = structure_entries(&overworld(42), -17, 22);
        assert_eq!(ids(&hut), ["minecraft:witch", "minecraft:cat"]);
        assert!(
            hut.iter()
                .all(|entry| finalized(entry) && persistent(entry))
        );
        assert_eq!(string(&hut[1], "variant"), "minecraft:all_black");

        let ruin = structure_entries(&overworld(0), 28, 21);
        assert!(!ruin.is_empty() && ids(&ruin).iter().all(|id| id == "minecraft:drowned"));
        assert!(
            ruin.iter()
                .all(|entry| finalized(entry) && persistent(entry))
        );

        let monument = structure_entries(&overworld(0), -71, -16);
        assert_eq!(ids(&monument), ["minecraft:elder_guardian"]);
        assert!(finalized(&monument[0]) && persistent(&monument[0]));

        let mansion = structure_entries(&overworld(42), -6380, -6053);
        let mansion_ids = ids(&mansion);
        assert!(
            mansion_ids.contains(&"minecraft:evoker".to_owned()),
            "{mansion_ids:?}"
        );
        assert!(
            mansion_ids.contains(&"minecraft:vindicator".to_owned()),
            "{mansion_ids:?}"
        );
        for entry in &mansion {
            assert!(finalized(entry) && persistent(entry), "{}", summary(entry));
            assert!(
                slot(entry, "head").is_empty(),
                "结构生成不抽队长：{}",
                summary(entry)
            );
            if string(entry, "id") == "minecraft:vindicator" {
                assert_eq!(slot(entry, "mainhand"), "minecraft:iron_axe");
            }
        }

        let village = structure_entries(&overworld(2), -26, 15);
        let village_ids = ids(&village);
        assert!(
            village_ids.contains(&"minecraft:villager".to_owned()),
            "{village_ids:?}"
        );
        assert!(village.iter().all(finalized), "{village_ids:?}");
    }

    /// 结构件直接建的猫（只有女巫小屋会建）不管落在哪个区块、区域随机源抽到什么，都是黑猫。
    ///
    /// A cat built by piece code (only swamp huts build one) is black whatever
    /// chunk it lands in and whatever the region random draws.
    #[test]
    fn swamp_hut_cats_are_always_black() {
        let config = overworld(5);
        for cx in 0..24 {
            let cat = GeneratedEntity {
                entity_type: mc_bamboo_data::registries::entity_type::CAT,
                pos: (cx * 16 + 3, 70, 9),
                persistence_required: true,
                full_health: false,
            };
            let (kept, entries) = structure_entity_entries(&config, cx, 0, &[cat], &[]);
            assert!(kept.is_empty());
            assert_eq!(entries.len(), 1);
            assert_eq!(string(&entries[0], "variant"), "minecraft:all_black");
        }
    }

    /// 接进游戏：女巫小屋那一格经 `feature_writes_into` 合进区块、`build_region_column` 交付，
    /// 盒子里有活的女巫和猫。
    ///
    /// Wired into the game: the swamp hut chunk merged through `feature_writes_into`
    /// and delivered by `build_region_column` holds a live witch and cat.
    #[test]
    fn swamp_hut_mobs_arrive_with_their_chunk() {
        let config = overworld(42);
        let terrain =
            crate::worldgen_features::cached_generate_chunk_with_structures(&config, -17, 22)
                .unwrap();
        let mut chunk = (*terrain).clone();
        crate::worldgen_features::merge_feature_writes(
            &mut chunk,
            crate::worldgen_features::feature_writes_into(&config, -17, 22).unwrap(),
        );
        let column = crate::worldgen::build_region_column(&chunk).unwrap();
        let mut kinds: Vec<MobType> = column
            .entities()
            .rows()
            .iter()
            .filter_map(|row| match &row.public.kind {
                mc_bamboo_blocks::entity::store::KindPublic::Mob(mob) => Some(mob.mob_type),
                _ => None,
            })
            .collect();
        kinds.sort_by_key(|kind| format!("{kind:?}"));
        assert_eq!(kinds, [MobType::Cat, MobType::Witch]);
    }
}
