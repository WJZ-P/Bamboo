//! 生存和冒险模式挖掉方块之后的 `Block.playerDestroy` → `dropResources`。
//!
//! 战利品走表上的 `random_sequence`，不碰 `level.random`。每个掉落堆再按
//! `Block.popResource` 从 `level.random` 取三个位置 double。
//!
//! Survival and adventure `Block.playerDestroy` → `dropResources`.
//! Loot uses the table's `random_sequence` and does not touch `level.random`.
//! Each dropped stack then draws three position doubles from `level.random`.

mod environment;
mod text;

use std::collections::BTreeMap;

use mc_bamboo_blocks::{BlockState, World};
use mc_bamboo_core::{BlockPos, LightLayer};
use mc_bamboo_loot::{BlockDropParams, BlockEntityView, LevelView, LootStack, block_drops};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_world::store::ChunkStore;
use tracing::debug;

use crate::{inbound::PlayerId, loot_stacks, region::Region};

/// 挖掉 `state` 之后生成掉落：官方 `Block.dropResources(state, level, pos, blockEntity,
/// player, tool)`。`tool` 是 `ServerPlayerGameMode.destroyBlock` 在扣耐久之前拷下的主手物品，
/// 整堆（含组件）放进 `TOOL`，玩家放进 `THIS_ENTITY`；`spawnAfterBreak` 用的也是它。
///
/// Spawns the drops of a broken `state`: vanilla `Block.dropResources(state, level, pos,
/// blockEntity, player, tool)`. `tool` is the main-hand copy `ServerPlayerGameMode.destroyBlock`
/// takes before the durability loss; the whole stack (components included) goes into
/// `TOOL` and the player into `THIS_ENTITY`, and `spawnAfterBreak` gets the same tool.
pub(crate) fn drop_broken_block(
    region: &mut Region,
    state: BlockState,
    pos: BlockPos,
    player: PlayerId,
    tool: &ItemStack,
    block_entity: Option<BlockEntityView>,
) {
    let breaker = region
        .players
        .get(&player)
        .map(|player| crate::interaction::level::player_loot_view(region, player));
    let mut view = ChunkLevel::new(&region.chunks, &region.global, region.facts)
        .with_entities(&region.players, &region.entities);
    view.cells = Some(region);
    let params = BlockDropParams {
        state,
        pos: (pos.x, pos.y, pos.z),
        level: &view,
        block_entity,
        breaker,
        tool: Some(loot_stacks::from_item(tool)),
        explosion_radius: None,
        luck: 0.0,
    };
    let stacks = match block_drops(
        &params,
        Some(&region.loot_sequences),
        region.random.source(),
    ) {
        Ok(stacks) => stacks,
        Err(error) => {
            debug!(%error, "skipping block drops: the loot table needs data this world does not have");
            return;
        }
    };
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    // 世界方块事件（Paper 的 `BlockDropItemEvent`）可以改或清空掉落；没人听时只测一位。
    // 改过时按改后的列表逐个 `popResource`，每个照样取三个位置 double。
    //
    // The world block event may edit or clear the drops; unheard it costs one bit test.
    // Edited drops are popped one by one, each drawing its three position doubles.
    if world.watches(mc_bamboo_blocks::block_hooks::DROP) {
        let mut items: Vec<ItemStack> = stacks.iter().map(loot_stacks::loot_stack).collect();
        world.adjust_drops(
            Some(player.0),
            None,
            pos,
            state,
            mc_bamboo_blocks::block_hooks::DropCause::Player,
            &mut items,
        );
        for stack in items {
            world.pop_resource(pos, stack);
        }
    } else {
        for stack in stacks {
            pop_loot_stack(&mut world, pos, stack);
        }
    }
    // `Block.playerDestroy` → `dropResources` 的 `spawnAfterBreak(level, pos, tool, true)`：
    // 矿石、幽匿方块和刷怪笼掉经验，虫蚀方块刷蠹虫。顺序在掉落物之后，工具是同一件：
    // 精准采集让矿石的经验清零（刷怪笼不过这一步），也挡住蠹虫。
    //
    // `Block.playerDestroy` → `dropResources` calls `spawnAfterBreak(level, pos, tool, true)`
    // after the drops: ores, sculk blocks and spawners award experience and infested blocks
    // spawn silverfish. The same tool is used: silk touch zeroes an ore's experience (a
    // spawner skips that step) and prevents the infestation.
    world.spawn_after_break(state, pos, tool, true);
}

/// `EnchantmentHelper.hasTag(tool, PREVENTS_BEE_SPAWNS_WHEN_MINING)`，看的是玩家的主手。
pub(crate) fn prevents_bee_spawns_when_mining(region: &Region, player: PlayerId) -> bool {
    region.players.get(&player).is_some_and(|player| {
        has_enchantment_tag(
            player.inventory.held(mc_bamboo_core::Hand::Main),
            "minecraft:prevents_bee_spawns_when_mining",
        )
    })
}

/// `EnchantmentHelper.hasTag(stack, tag)`：先解出 `ENCHANTMENTS`（含物品默认组件），再按
/// 官方附魔标签里的 ID 判断。
///
/// `EnchantmentHelper.hasTag(stack, tag)`: resolve `ENCHANTMENTS` (item defaults included),
/// then match the ids of the vanilla enchantment tag.
pub(crate) fn has_enchantment_tag(stack: &ItemStack, tag: &str) -> bool {
    use mc_bamboo_data::registries::data_component_type;
    use mc_bamboo_protocol::components::ComponentValue;
    if stack.is_empty() {
        return false;
    }
    let patch = stack.patch();
    let Some(ComponentValue::Enchantments(levels)) =
        mc_bamboo_protocol::components::defaults::resolve(
            stack.item,
            &patch,
            data_component_type::ENCHANTMENTS,
        )
    else {
        return false;
    };
    let tags = mc_bamboo_data::active_tags();
    let tagged = tags.ids("minecraft:enchantment", tag);
    levels
        .iter()
        .any(|&(id, level)| level > 0 && tagged.contains(&id))
}

/// 官方 `ServerPlayerGameMode.destroyBlock` 交给 `playerDestroy`（也就是掉落）的是
/// `playerWillDestroy` 返回的状态；只有饰纹陶罐会在这里换状态（裂开）。
///
/// Vanilla `ServerPlayerGameMode.destroyBlock` hands `playerDestroy` (and so the drops) the
/// state `playerWillDestroy` returns; only the decorated pot changes it here (cracking).
pub(crate) fn will_destroy_state(state: BlockState, tool: &ItemStack) -> BlockState {
    use mc_bamboo_blocks::behaviour::misc::decorated_pot;
    if state.is(mc_bamboo_data::blocks::DECORATED_POT)
        && decorated_pot::cracks_when_mined(
            tool.item,
            has_enchantment_tag(tool, decorated_pot::PREVENTS_SHATTERING),
        )
    {
        state.with(mc_bamboo_blocks::state::CRACKED, true)
    } else {
        state
    }
}

/// 官方 `BlockEntity.collectComponents`：方块实体身上的组件（旗帜图案、陶罐装饰、容器内容……）
/// 变成 `BLOCK_ENTITY` 参数的 JSON 组件表。这一格没有方块实体时是 `None`。
///
/// Vanilla `BlockEntity.collectComponents`: the block entity's components (banner
/// patterns, pot decorations, container contents…) as the JSON map of the `BLOCK_ENTITY`
/// loot parameter, `None` when the cell has no block entity.
pub(crate) fn collect_view(
    block_items: &BTreeMap<BlockPos, mc_bamboo_protocol::components::ComponentPatch>,
    containers: &BTreeMap<BlockPos, crate::container::ContainerEntry>,
    block_entities: &mc_bamboo_blocks::BlockEntities,
    state: BlockState,
    pos: BlockPos,
) -> Option<BlockEntityView> {
    let patch =
        crate::block_items::collect_components_at(block_items, containers, block_entities, pos);
    if patch.entries().is_empty() && !state.has_block_entity() {
        return None;
    }
    Some(BlockEntityView {
        nbt: None,
        components: crate::loot_stacks::component_json(&patch),
    })
}

/// 从 [`Region`] 收集方块实体组件，供挖掘和 `/loot mine` 用。
pub(crate) fn collect_from_region(region: &Region, pos: BlockPos) -> Option<BlockEntityView> {
    let state = BlockState(region.chunks.block(pos).unwrap_or(0));
    let mut view = collect_view(
        &region.block_items,
        &region.containers,
        &region.block_entities,
        state,
        pos,
    )?;
    if region.global.data.loot.entity_inputs.block_nbt {
        view.nbt = crate::region::block_entity_cell::read(region, pos)
            .ok()
            .map(std::sync::Arc::new);
    }
    Some(view)
}

/// 从正在运行方块逻辑的岛上捕获方块实体。
/// Capture the cell while block logic is running on the island.
pub(crate) fn collect_from_level(
    level: &crate::interaction::level::RegionLevel<'_>,
    state: BlockState,
    pos: BlockPos,
) -> Option<BlockEntityView> {
    let mut view = collect_view(
        level.block_items,
        level.containers,
        level.block_entities,
        state,
        pos,
    )?;
    if level.loot_global.data.loot.entity_inputs.block_nbt {
        view.nbt = crate::region::block_entity_cell::read_for_drops(level, state, pos)
            .map(std::sync::Arc::new);
    }
    Some(view)
}

/// 一格要算掉落的方块：状态、位置、方块实体的组件、`THIS_ENTITY` 来源类型，以及
/// `DESTROY_WITH_DECAY` 才有的爆炸半径。
///
/// One block whose drops are rolled: state, position, block entity components, direct
/// `THIS_ENTITY` source type and the explosion radius that only `DESTROY_WITH_DECAY` supplies.
pub(crate) struct ExplodedBlock {
    pub state: BlockState,
    pub pos: BlockPos,
    pub block_entity: Option<BlockEntityView>,
    pub source_type: Option<i32>,
    pub explosion_radius: Option<f32>,
}

/// 爆炸里 `state.getDrops`。工具是空的；`explosion_radius` 只有 `DESTROY_WITH_DECAY` 才给。
///
/// `state.getDrops` during an explosion. The tool is empty; `explosion_radius` is set
/// only under `DESTROY_WITH_DECAY`.
pub(crate) fn explosion_loot(
    chunks: &ChunkStore,
    sequences: &mc_bamboo_loot::RandomSequences,
    fallback: &dyn mc_bamboo_blocks::random::RandomSource,
    global: &crate::global::GlobalView,
    dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    block: ExplodedBlock,
) -> Vec<ItemStack> {
    let ExplodedBlock {
        state,
        pos,
        block_entity,
        source_type,
        explosion_radius,
    } = block;
    let view = ChunkLevel::new(chunks, global, dimension);
    let params = BlockDropParams {
        state,
        pos: (pos.x, pos.y, pos.z),
        level: &view,
        block_entity,
        breaker: source_type.map(mc_bamboo_loot::EntityView::new),
        tool: None,
        explosion_radius,
        luck: 0.0,
    };
    match block_drops(&params, Some(sequences), fallback) {
        Ok(stacks) => stacks.iter().map(loot_stacks::loot_stack).collect(),
        Err(error) => {
            debug!(%error, "skipping explosion drops: the loot table needs data this world does not have");
            Vec::new()
        }
    }
}

fn pop_loot_stack(world: &mut World, pos: BlockPos, stack: LootStack) {
    // 空堆也要 `popResource`，三个位置 double 照取。
    // An empty stack still runs `popResource`, so the three position doubles are drawn.
    world.pop_resource(pos, loot_stacks::loot_stack(&stack));
}

pub(crate) trait BlockAccess {
    fn nbt(&self, pos: BlockPos) -> Option<Tag>;
    fn components(&self, pos: BlockPos) -> Option<BlockEntityView>;
}

impl BlockAccess for Region {
    fn nbt(&self, pos: BlockPos) -> Option<Tag> {
        crate::region::block_entity_cell::read(self, pos).ok()
    }
    fn components(&self, pos: BlockPos) -> Option<BlockEntityView> {
        collect_from_region(self, pos)
    }
}

/// 战利品条件可查询的玩家表。
/// Player table available to loot conditions.
pub(crate) type LootPlayers = crate::player::PlayerMap;

/// 掉落时可读的区块和世界数据。 / Chunk and world data available to drops.
pub(crate) struct ChunkLevel<'a> {
    pub(crate) players: Option<&'a LootPlayers>,
    pub(crate) cells: Option<&'a dyn BlockAccess>,
    pub(crate) entities: Option<&'a mc_bamboo_blocks::entity::Entities>,
    /// 同一个维度别的岛的实体，主控让全部岛坐着时有（`command::command_world::Sight`）；文本里的
    /// 选择器从这里和 `entities` 一起选。
    ///
    /// Entities of the dimension's other islands, present while the master seats every island
    /// (`command::command_world::Sight`); selectors in text pick from these and `entities`.
    pub(crate) elsewhere: Vec<&'a mc_bamboo_blocks::entity::Entities>,
    pub(crate) chunks: &'a ChunkStore,
    pub(crate) weather: mc_bamboo_blocks::BlockWeather,
    pub(crate) global: Option<&'a crate::global::GlobalView>,
    pub(crate) explorer: Option<&'a crate::exploration_map::ResolveMap<'a>>,
    /// 这些区块所在维度的资源键，`location_check` 的 `dimension` 读它。
    ///
    /// The dimension key of these chunks, read by `location_check`'s `dimension`.
    pub(crate) dimension: &'static str,
}

impl<'a> ChunkLevel<'a> {
    pub(crate) fn compost_layers<'r>(
        &self,
        attempt: mc_bamboo_blocks::level::CompostAttempt<'_>,
        random: impl FnOnce() -> std::borrow::Cow<'r, mc_bamboo_blocks::LegacyRandom>,
        player: impl FnOnce(i32) -> Option<mc_bamboo_loot::EntityView>,
    ) -> Option<i32> {
        use mc_bamboo_blocks::level::{CompostInput, CompostSource};
        use mc_bamboo_loot::{EntityView, LootContext, LootParams, Position};
        use mc_bamboo_protocol::components::value::ResolvableInt;

        let numbers = self.global?.data.numbers.as_deref();
        if numbers.is_none() && matches!(attempt.input, CompostInput::Default(..)) {
            return None;
        }
        let value = attempt.input.layers()?;
        if let ResolvableInt::Constant(value) = value {
            return Some(*value);
        }
        let pos = attempt.pos;
        let mut params = LootParams::new(0.0).with_origin(Position::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ));
        params.level = Some(self);
        params.block_state = Some(attempt.state);
        params.interacting_entity = match attempt.source {
            None => None,
            Some(CompostSource::Player(uid)) => player(uid),
            Some(CompostSource::Villager(pos)) => {
                let mut view = EntityView::new(mc_bamboo_data::registries::entity_type::VILLAGER);
                view.position = Some(Position::new(pos.x, pos.y, pos.z));
                view.is_living = true;
                Some(view)
            }
        };
        let random = random();
        let context = LootContext::new(&params, &*random);
        if let Some(numbers) = numbers {
            return Some(numbers.integer(value, &context));
        }
        let ResolvableInt::Reference(name) = value else {
            return None;
        };
        Some(
            self.loot_data()
                .scope(|| {
                    mc_bamboo_loot::parse_int_provider(
                        &serde_json::Value::String(name.clone()),
                        "compostable",
                    )
                })
                .ok()?
                .get(&context)
                .unwrap_or(0),
        )
    }

    /// 借岛上的玩家表和实体表：统计、动态文本和选择器从这里查。
    /// Borrow the island's player and entity tables for statistics, dynamic text and selectors.
    pub(crate) fn with_entities(
        mut self,
        players: &'a LootPlayers,
        entities: &'a mc_bamboo_blocks::entity::Entities,
    ) -> Self {
        self.players = Some(players);
        self.entities = Some(entities);
        self
    }

    pub(crate) fn new(
        chunks: &'a ChunkStore,
        global: &'a crate::global::GlobalView,
        dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    ) -> Self {
        Self {
            players: None,
            cells: None,
            entities: None,
            elsewhere: Vec::new(),
            chunks,
            weather: global.block_weather,
            global: Some(global),
            explorer: None,
            dimension: dimension.key,
        }
    }
}

impl LevelView for ChunkLevel<'_> {
    fn player_stat(&self, player: &str, stat_type: &str, stat: &str) -> Option<i32> {
        crate::stats::player_value(self.players?, player, stat_type, stat)
    }

    fn block_entity_nbt(&self, x: i32, y: i32, z: i32) -> Option<Tag> {
        self.cells?.nbt(BlockPos::new(x, y, z))
    }

    fn block_entity_components(
        &self,
        x: i32,
        y: i32,
        z: i32,
    ) -> mc_bamboo_loot::Result<Option<BTreeMap<String, serde_json::Value>>> {
        let cells = self.cells.ok_or_else(|| {
            mc_bamboo_loot::LootError::Unsupported("missing block entity view".into())
        })?;
        Ok(cells
            .components(BlockPos::new(x, y, z))
            .map(|v| v.components))
    }

    fn exploration_map(
        &self,
        request: &mc_bamboo_loot::ExplorationMapRequest<'_>,
    ) -> mc_bamboo_loot::Result<Option<mc_bamboo_loot::ExplorationMapResult>> {
        Ok(self.explorer.and_then(|resolve| resolve(request)))
    }

    fn resolve_text(
        &self,
        source: Option<&mc_bamboo_loot::EntityView>,
        lines: &[serde_json::Value],
    ) -> Option<Vec<serde_json::Value>> {
        let Some(source) = source else {
            return Some(lines.to_vec());
        };
        Some(text::resolve(self, self.global?, source, lines))
    }

    fn command_storage(&self, name: &str) -> Option<mc_bamboo_nbt::Tag> {
        Some(self.global?.command_storage.get(name))
    }

    fn score(&self, holder: &str, objective: &str) -> Option<Option<i32>> {
        let board = &self.global?.scoreboard;
        if !board.objective_exists(objective) {
            return Some(None);
        }
        Some(board.score_value(holder, objective))
    }

    fn is_loaded(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        Some(self.chunks.block(BlockPos::new(x, y, z)).is_some())
    }

    fn block_state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        self.chunks.block(BlockPos::new(x, y, z)).map(BlockState)
    }

    fn loot_data(&self) -> &mc_bamboo_loot::LootData {
        match self.global {
            Some(global) => &global.data.loot,
            None => mc_bamboo_loot::LootData::built_in(),
        }
    }

    fn recipes(&self) -> &mc_bamboo_recipes::RecipeManager<'_> {
        match self.global {
            Some(global) => global.data.recipe_source.manager(),
            None => mc_bamboo_recipes::RecipeManager::global(),
        }
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        let config = &self.global?.world_gen;
        let biomes = crate::biome_lookup::LevelBiomes::new(self.chunks, config);
        Some(biomes.biome(BlockPos::new(x, y, z)) as i32)
    }

    fn can_see_sky(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        Some(
            self.chunks
                .light_value(LightLayer::Sky, BlockPos::new(x, y, z))
                >= 15,
        )
    }

    fn light(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        if !(-30_000_000..30_000_000).contains(&x) || !(-30_000_000..30_000_000).contains(&z) {
            return Some(15);
        }
        let pos = BlockPos::new(x, y, z);
        let sky = i32::from(self.chunks.light_value(LightLayer::Sky, pos));
        let block = i32::from(self.chunks.light_value(LightLayer::Block, pos));
        Some(block.max(sky - self.global?.sky_darken))
    }

    fn structure_with_piece_at(
        &self,
        x: i32,
        y: i32,
        z: i32,
        structures: &[String],
    ) -> Option<bool> {
        Some(crate::command::structure_predicate::matches(
            self.chunks,
            BlockPos::new(x, y, z),
            structures,
        ))
    }

    fn is_raining(&self) -> Option<bool> {
        Some(self.weather.is_raining())
    }

    fn is_thundering(&self) -> Option<bool> {
        Some(self.weather.is_thundering())
    }

    fn day_time(&self) -> Option<i64> {
        Some(self.global?.clock.total_ticks)
    }

    fn game_time(&self) -> Option<i64> {
        Some(self.global?.time.0)
    }

    fn environment_expected(
        &self,
        name: &str,
        value: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::datapack::world_registries::timeline::appearance::expected(name, value)
    }

    fn environment_attribute(
        &self,
        name: &str,
        origin: Option<(i32, i32, i32)>,
    ) -> Option<serde_json::Value> {
        self.attribute(name, origin)
    }

    fn clock_time(&self, clock: &str) -> Option<i64> {
        self.global?
            .clocks()
            .find(|(name, _)| *name == clock)
            .map(|(_, instance)| instance.total_ticks)
    }

    fn dimension(&self) -> Option<&'static str> {
        Some(self.dimension)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_conditions_use_the_sky_channel_and_the_requested_clock() {
        let (_, mut region, _) = crate::command::tests::world_with("Kitten", 2);
        region.global.time.0 = 42;
        region.global.clock.total_ticks = 18000;
        region.global.end_clock.total_ticks = 17;
        region.global.sky_darken = 11;
        let drops = ChunkLevel::new(&region.chunks, &region.global, region.facts)
            .with_entities(&region.players, &region.entities);
        let origin = Some((0, 80, 0));
        assert_eq!(
            drops.environment_attribute("gameplay/sky_light_level", None),
            Some(serde_json::json!(4.0))
        );
        assert_eq!(
            drops.environment_attribute("minecraft:gameplay/creaking_active", origin),
            Some(serde_json::json!(true))
        );
        assert_eq!(
            drops.environment_attribute("minecraft:gameplay/creaking_active", None),
            Some(serde_json::json!(false))
        );
        assert_eq!(
            drops.environment_attribute("visual/moon_phase", origin),
            Some(serde_json::json!("full_moon"))
        );
        assert_eq!(drops.day_time(), Some(18000));
        assert_eq!(drops.game_time(), Some(42));
        assert_eq!(drops.clock_time("minecraft:the_end"), Some(17));
        assert_eq!(drops.clock_time("probe:unknown"), None);
        assert_eq!(drops.can_see_sky(0, 80, 0), Some(true));
        assert_eq!(drops.light(0, 80, 0), Some(4));
        assert_eq!(drops.light(30_000_000, 0, 0), Some(15));
    }
}
