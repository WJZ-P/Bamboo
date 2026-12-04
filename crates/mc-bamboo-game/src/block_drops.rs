//! 生存和冒险模式挖掉方块之后的 `Block.playerDestroy` → `dropResources`。
//!
//! 战利品走表上的 `random_sequence`，不碰 `level.random`。每个掉落堆再按
//! `Block.popResource` 从 `level.random` 取三个位置 double。
//!
//! Survival and adventure `Block.playerDestroy` → `dropResources`.
//! Loot uses the table's `random_sequence` and does not touch `level.random`.
//! Each dropped stack then draws three position doubles from `level.random`.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{BlockState, World};
use mc_bamboo_core::BlockPos;
use mc_bamboo_loot::{BlockDropParams, BlockEntityView, LevelView, LootStack, block_drops};
use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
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
    let breaker = region.players.get(&player).map(|player| {
        crate::interaction::level::player_loot_view(&region.chunks, &region.block_entities, player)
    });
    let view = ChunkLevel::new(&region.chunks, &region.global, region.facts);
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
    for stack in stacks {
        pop_loot_stack(&mut world, pos, stack);
    }
    // `Block.playerDestroy` → `dropResources` 的 `spawnAfterBreak`：矿石掉经验、
    // 虫蚀方块刷蠹虫。顺序在掉落物之后，工具是同一件（精准采集会挡住蠹虫）。
    //
    // `Block.playerDestroy` → `dropResources` calls `spawnAfterBreak` after the
    // drops: ore experience and infested-block silverfish. The tool decides
    // whether silk touch prevents the infestation.
    mc_bamboo_blocks::spawn_after_break(&mut world, state, pos, tool);
}

/// 官方 `BlockEntity.collectComponents`：挖之前先抄一份，方块实体在 `setBlock` 之后就没了。
///
/// Vanilla `BlockEntity.collectComponents`: take the snapshot before the block entity
/// disappears with the block write.
/// `EnchantmentHelper.hasTag(tool, PREVENTS_BEE_SPAWNS_WHEN_MINING)`。
/// 先解出主手的 `ENCHANTMENTS`（含物品默认组件），再按官方附魔标签里的 ID 判断。
pub(crate) fn prevents_bee_spawns_when_mining(region: &Region, player: PlayerId) -> bool {
    use mc_bamboo_data::registries::data_component_type;
    use mc_bamboo_protocol::components::ComponentValue;
    let Some(stack) = region
        .players
        .get(&player)
        .map(|p| p.inventory.held(mc_bamboo_core::Hand::Main))
    else {
        return false;
    };
    let patch = stack.patch();
    let default = mc_bamboo_protocol::components::defaults::resolve(
        stack.item,
        &patch,
        data_component_type::ENCHANTMENTS,
    );
    let Some(value) = patch.get(data_component_type::ENCHANTMENTS).or(default) else {
        return false;
    };
    let ComponentValue::Enchantments(levels) = value else {
        return false;
    };
    let tags = mc_bamboo_data::active_tags();
    let tagged = tags.ids(
        "minecraft:enchantment",
        "minecraft:prevents_bee_spawns_when_mining",
    );
    levels
        .iter()
        .any(|&(id, level)| level > 0 && tagged.contains(&id))
}

pub(crate) fn collect_block_entity(
    containers: &BTreeMap<BlockPos, crate::container::ContainerEntry>,
    pos: BlockPos,
) -> Option<BlockEntityView> {
    // 官方 `BlockEntity.collectComponents` 会写 `container` 等隐式组件。这里只认
    // 容器表里的条目：没有条目的格子没有需要复制的组件，条件也用不上方块实体。
    // Vanilla writes implicit components such as `container`. Only container entries
    // carry them; other block entities have nothing to copy here.
    let entry = containers.get(&pos)?;
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::CONTAINER,
        PatchEntry::Set(crate::block_items::container_contents_value(&entry.slots)),
    );
    if let Some(loot) = crate::container_loot::pending(entry) {
        patch.put(
            mc_bamboo_data::registries::data_component_type::CONTAINER_LOOT,
            PatchEntry::Set(ComponentValue::ContainerLoot(loot.to_tag())),
        );
    }
    Some(BlockEntityView {
        components: crate::loot_stacks::component_json(&patch),
    })
}

/// 从 [`Region`] 收集方块实体组件，供挖掘和 `/loot mine` 用。
pub(crate) fn collect_from_region(region: &Region, pos: BlockPos) -> Option<BlockEntityView> {
    let patch = crate::block_items::collect(region, pos);
    if patch.entries().is_empty()
        && !BlockState(region.chunks.block(pos).unwrap_or(0)).has_block_entity()
    {
        return None;
    }
    Some(BlockEntityView {
        components: crate::loot_stacks::component_json(&patch),
    })
}

/// 一格要算掉落的方块：状态、位置、方块实体的组件，以及 `DESTROY_WITH_DECAY` 才有的爆炸半径。
///
/// One block whose drops are rolled: state, position, block entity components and the
/// explosion radius that only `DESTROY_WITH_DECAY` supplies.
pub(crate) struct ExplodedBlock {
    pub state: BlockState,
    pub pos: BlockPos,
    pub block_entity: Option<BlockEntityView>,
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
        explosion_radius,
    } = block;
    let view = ChunkLevel::new(chunks, global, dimension);
    let params = BlockDropParams {
        state,
        pos: (pos.x, pos.y, pos.z),
        level: &view,
        block_entity,
        breaker: None,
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

/// 战利品条件读取的世界视图。
/// World view for loot conditions.
pub(crate) struct ChunkLevel<'a> {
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
    pub(crate) fn new(
        chunks: &'a ChunkStore,
        global: &'a crate::global::GlobalView,
        dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    ) -> Self {
        Self {
            chunks,
            weather: global.block_weather,
            global: Some(global),
            explorer: None,
            dimension: dimension.key,
        }
    }
}

impl LevelView for ChunkLevel<'_> {
    fn exploration_map(
        &self,
        request: &mc_bamboo_loot::ExplorationMapRequest<'_>,
    ) -> mc_bamboo_loot::Result<Option<mc_bamboo_loot::ExplorationMapResult>> {
        Ok(self.explorer.and_then(|resolve| resolve(request)))
    }

    fn command_storage(&self, name: &str) -> Option<mc_bamboo_nbt::Tag> {
        Some(self.global?.command_storage.get(name))
    }

    fn score(&self, holder: &str, objective: &str) -> Option<Option<i32>> {
        let board = &self.global?.scoreboard;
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

    fn loot_table_tag(&self, name: &str) -> Option<Vec<String>> {
        self.global?
            .data
            .server_tags
            .get("loot_table", name)
            .map(<[String]>::to_vec)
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

    fn can_see_sky(&self, _: i32, _: i32, _: i32) -> Option<bool> {
        None
    }

    fn is_raining(&self) -> Option<bool> {
        Some(self.weather.is_raining())
    }

    fn is_thundering(&self) -> Option<bool> {
        Some(self.weather.is_thundering())
    }

    fn day_time(&self) -> Option<i64> {
        None
    }

    fn game_time(&self) -> Option<i64> {
        None
    }

    fn dimension(&self) -> Option<&'static str> {
        Some(self.dimension)
    }
}
