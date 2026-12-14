//! 三个入口，对应官方游戏里触发战利品表的地方。
//!
//! - [`block_drops`]：`Block.getDrops(state, level, pos, blockEntity, entity, tool)`。
//! - [`entity_death_drops`]：`LivingEntity.dropFromLootTable`。
//! - [`chest_loot`]：`RandomizableContainer.unpackLootTable` / `LootTable.fill`。
//!
//! 方块破坏、实体死亡、开箱子各自往 `LootParams` 里放的参数不一样，这里按官方
//! 的顺序逐个放好，随机源的选择也交给 [`LootTable`]。

use mc_bamboo_blocks::BlockState;

use crate::Result;
use crate::context::{
    BlockEntityView, DamageSourceView, EntityView, LevelView, LootParams, Position,
};
use crate::random_sequence::RandomSequences;
use crate::stack::LootStack;
use crate::table::LootContainer;

/// 没有世界视图时用内置的战利品族。
///
/// The built-in loot family when there is no level view.
fn data_of(level: Option<&dyn LevelView>) -> &crate::LootData {
    match level {
        Some(level) => level.loot_data(),
        None => crate::LootData::built_in(),
    }
}

/// `Block.getDrops` 的参数。
pub struct BlockDropParams<'a> {
    pub state: BlockState,
    pub pos: (i32, i32, i32),
    pub level: &'a dyn LevelView,
    /// `BlockEntity`，没有就是 `None`。
    pub block_entity: Option<BlockEntityView>,
    /// 破坏方块的实体，对应 `THIS_ENTITY`。
    pub breaker: Option<EntityView>,
    /// 手里拿的工具，官方缺省是 `ItemStack.EMPTY`。
    pub tool: Option<LootStack>,
    /// 爆炸掉落时才有，对应 `EXPLOSION_RADIUS`。
    pub explosion_radius: Option<f32>,
    pub luck: f32,
}

impl BlockDropParams<'_> {
    /// 组装官方的 `LootParams`：`ORIGIN` 是方块中心，
    /// `TOOL` 是工具或空栈，其余按有没有提供来放。
    fn loot_params(&self) -> LootParams<'_> {
        LootParams {
            level: Some(self.level),
            origin: Some(Position::new(
                f64::from(self.pos.0) + 0.5,
                f64::from(self.pos.1) + 0.5,
                f64::from(self.pos.2) + 0.5,
            )),
            block_state: Some(self.state),
            block_entity: self.block_entity.clone(),
            tool: Some(self.tool.clone().unwrap_or_else(LootStack::empty)),
            this_entity: self.breaker.clone(),
            explosion_radius: self.explosion_radius,
            luck: self.luck,
            ..LootParams::default()
        }
    }
}

/// 官方几种方块覆写的 `getDrops` 先往 `LootParams.Builder` 里塞的动态掉落，表里的
/// `minecraft:dynamic` 条目按名字取：
///
/// - `DecoratedPotBlock`：`minecraft:sherds`，方块实体的四面装饰按左、后、前、右各
///   `ItemStackTemplate.create()` 一份；
/// - `ShulkerBoxBlock`：`minecraft:contents`，27 格逐格 `getItem`，空格也算。
///
/// 两种都只在 `BLOCK_ENTITY` 是对应的方块实体时才加；方块实体的内容取自它
/// `collectComponents` 的 `pot_decorations` / `container`。
///
/// The dynamic drops some `Block.getDrops` overrides add to `LootParams.Builder` before
/// the table rolls; a `minecraft:dynamic` entry picks them by name:
///
/// - `DecoratedPotBlock`: `minecraft:sherds`, one `ItemStackTemplate.create()` per decorated
///   side in left, back, front, right order;
/// - `ShulkerBoxBlock`: `minecraft:contents`, `getItem` of each of the 27 slots, empty ones
///   included.
///
/// Both only apply when `BLOCK_ENTITY` is the matching block entity, read through the
/// `pot_decorations` / `container` its `collectComponents` writes.
pub fn add_block_dynamic_drops(params: &mut LootParams<'_>) {
    use mc_bamboo_data::{BlockAncestor, blocks, registries::data_component_type as kinds};
    use mc_bamboo_protocol::components::ComponentValue;

    let (Some(state), Some(block_entity)) = (params.block_state, params.block_entity.as_ref())
    else {
        return;
    };
    let decode = |kind: i32, name: &str| {
        block_entity
            .components
            .get(name)
            .and_then(|value| crate::item_parts::decode(kind, value))
    };
    let stack = |template: &mc_bamboo_protocol::components::stack::ItemStackTemplate| {
        LootStack::from_template(template)
            .unwrap_or_else(|_| LootStack::new(template.item, template.count))
    };
    if state.is(blocks::DECORATED_POT) {
        let mut sherds = Vec::new();
        if let Some(ComponentValue::PotDecorations {
            back,
            left,
            right,
            front,
        }) = decode(kinds::POT_DECORATIONS, "minecraft:pot_decorations")
        {
            for side in [left, back, front, right].iter().flatten() {
                sherds.push(stack(side));
            }
        }
        params
            .dynamic_drops
            .insert("minecraft:sherds".to_owned(), sherds);
    } else if state.is_a(BlockAncestor::ShulkerBoxBlock) {
        let slots = match decode(kinds::CONTAINER, "minecraft:container") {
            Some(ComponentValue::Container(slots)) => slots,
            _ => Vec::new(),
        };
        let contents = (0..SHULKER_BOX_SLOTS)
            .map(|slot| match slots.get(slot) {
                Some(Some(template)) => stack(template),
                _ => LootStack::empty(),
            })
            .collect();
        params
            .dynamic_drops
            .insert("minecraft:contents".to_owned(), contents);
    }
}

/// `ShulkerBoxBlockEntity.getContainerSize()`。
const SHULKER_BOX_SLOTS: usize = 27;

/// `Block.getDrops`：返回方块掉落物，已经按最大堆叠数拆好。
///
/// 没有掉落表的方块（比如空气）得到空列表。
pub fn block_drops(
    params: &BlockDropParams<'_>,
    sequences: Option<&RandomSequences>,
    fallback: &dyn mc_bamboo_blocks::random::RandomSource,
) -> Result<Vec<LootStack>> {
    let Some(table_name) = mc_bamboo_data::loot::block_loot_table(params.state.block().name) else {
        return Ok(Vec::new());
    };
    let table = params.level.loot_data().table(table_name)?;
    let mut loot_params = params.loot_params();
    add_block_dynamic_drops(&mut loot_params);
    table.get_random_items_with_seed(&loot_params, 0, sequences, fallback)
}

/// `LivingEntity.dropFromLootTable` 的参数。
pub struct EntityDeathParams<'a> {
    /// 死掉的实体，对应 `THIS_ENTITY`。
    pub entity: EntityView,
    /// 死亡位置，官方用的是 `this.position()`。
    pub origin: Position,
    pub damage_source: DamageSourceView,
    /// `damageSource.getEntity()`。
    pub attacking_entity: Option<EntityView>,
    /// `damageSource.getDirectEntity()`。
    pub direct_attacking_entity: Option<EntityView>,
    /// 只有玩家击杀时官方才放，对应 `LAST_DAMAGE_PLAYER`。
    pub last_damage_player: Option<EntityView>,
    /// 玩家击杀时是玩家的幸运值，否则 0。
    pub luck: f32,
    pub level: Option<&'a dyn LevelView>,
}

impl EntityDeathParams<'_> {
    /// `tool` 是数据包 `enderman_loot_drop` 附魔过的假斧头；没有时用内置的精准采集钻石斧。
    /// `tool` is the fake axe enchanted by the data pack's `enderman_loot_drop`; without one the
    /// built-in silk-touch diamond axe is used.
    fn carried_block_params(&self, state: BlockState, tool: Option<LootStack>) -> LootParams<'_> {
        let tool = tool.unwrap_or_else(|| {
            let mut tool = LootStack::new(mc_bamboo_data::items::DIAMOND_AXE, 1);
            if let Some(silk) = crate::enchantment_id("minecraft:silk_touch") {
                tool.enchant(silk, 1);
            }
            tool
        });
        LootParams {
            level: self.level,
            origin: Some(self.origin),
            this_entity: Some(self.entity.clone()),
            block_state: Some(state),
            tool: Some(tool),
            ..LootParams::default()
        }
    }

    /// 末影人搬运的方块用独立的方块上下文求值，保留实体和精确死亡位置。
    /// Evaluate the carried block with a fresh block context at the enderman's exact position.
    pub fn carried_block_drops(
        &self,
        state: BlockState,
        tool: Option<LootStack>,
        sequences: Option<&RandomSequences>,
        fallback: &dyn mc_bamboo_blocks::random::RandomSource,
    ) -> Result<Vec<LootStack>> {
        let Some(name) = mc_bamboo_data::loot::block_loot_table(state.block().name) else {
            return Ok(Vec::new());
        };
        let data = match self.level {
            Some(level) => level.loot_data(),
            None => crate::LootData::built_in(),
        };
        let mut params = self.carried_block_params(state, tool);
        add_block_dynamic_drops(&mut params);
        data.table(name)?
            .get_random_items_with_seed(&params, 0, sequences, fallback)
    }

    /// 组装 `LootContextParamSets.ENTITY` 的参数，顺序和
    /// `LivingEntity.dropFromLootTable` 放进 `LootParams.Builder` 的一样。
    ///
    /// Builds the `LootContextParamSets.ENTITY` parameters in the same order
    /// `LivingEntity.dropFromLootTable` fills `LootParams.Builder`.
    pub fn loot_params(&self) -> LootParams<'_> {
        LootParams {
            level: self.level,
            origin: Some(self.origin),
            this_entity: Some(self.entity.clone()),
            damage_source: Some(self.damage_source.clone()),
            attacking_entity: self.attacking_entity.clone(),
            direct_attacking_entity: self.direct_attacking_entity.clone(),
            last_damage_player: self.last_damage_player.clone(),
            luck: self.luck,
            ..LootParams::default()
        }
    }
}

/// 实体死亡掉落。`seed` 是实体的 `LootTableSeed`，非零时会用旧版随机源。
pub fn entity_death_drops(
    table_name: &str,
    params: &EntityDeathParams<'_>,
    seed: i64,
    sequences: Option<&RandomSequences>,
    fallback: &dyn mc_bamboo_blocks::random::RandomSource,
) -> Result<Vec<LootStack>> {
    let table = data_of(params.level).table(table_name)?;
    let loot_params = params.loot_params();
    table.get_random_items_with_seed(&loot_params, seed, sequences, fallback)
}

/// `LivingEntity.dropFromShearingLootTable` / `dropFromGiftLootTable` 的参数：原点、实体本身，
/// 剪毛时再加工具。
///
/// Parameters of `dropFromShearingLootTable` / `dropFromGiftLootTable`: origin, this entity,
/// and the tool when shearing.
pub struct EntityLootParams<'a> {
    pub entity: EntityView,
    pub origin: Position,
    pub tool: Option<LootStack>,
    pub level: Option<&'a dyn LevelView>,
}

/// 按 [`EntityLootParams`] 求值一张实体战利品表（剪羊毛、鸡下蛋）。
///
/// Rolls an entity loot table (shearing, egg laying) with [`EntityLootParams`].
pub fn entity_loot_drops(
    table_name: &str,
    params: &EntityLootParams<'_>,
    sequences: Option<&RandomSequences>,
    fallback: &dyn mc_bamboo_blocks::random::RandomSource,
) -> Result<Vec<LootStack>> {
    let table = data_of(params.level).table(table_name)?;
    let loot_params = LootParams {
        level: params.level,
        origin: Some(params.origin),
        this_entity: Some(params.entity.clone()),
        tool: params.tool.clone(),
        ..LootParams::default()
    };
    table.get_random_items_with_seed(&loot_params, 0, sequences, fallback)
}

/// `RandomizableContainer.unpackLootTable` 的参数。
pub struct ChestParams<'a> {
    /// 方块实体的位置，`ORIGIN` 取它的中心。
    pub pos: (i32, i32, i32),
    /// 打开容器的玩家，官方只有这时才放 `THIS_ENTITY` 和幸运值。
    pub player: Option<EntityView>,
    pub luck: f32,
    pub level: &'a dyn LevelView,
}

impl ChestParams<'_> {
    fn loot_params(&self) -> LootParams<'_> {
        LootParams {
            level: Some(self.level),
            origin: Some(Position::new(
                f64::from(self.pos.0) + 0.5,
                f64::from(self.pos.1) + 0.5,
                f64::from(self.pos.2) + 0.5,
            )),
            this_entity: self.player.clone(),
            luck: self.luck,
            ..LootParams::default()
        }
    }
}

/// 箱子填充。`seed` 是方块实体里的 `LootTableSeed`，0 表示按表的随机序列走。
pub fn chest_loot(
    table_name: &str,
    container: &mut dyn LootContainer,
    params: &ChestParams<'_>,
    seed: i64,
    sequences: Option<&RandomSequences>,
    fallback: &dyn mc_bamboo_blocks::random::RandomSource,
) -> Result<()> {
    let table = params.level.loot_data().table(table_name)?;
    let loot_params = params.loot_params();
    table.fill(container, &loot_params, seed, sequences, fallback)
}

#[test]
fn carried_block_uses_the_exact_enderman_position_and_no_death_parameters() {
    let kind = mc_bamboo_data::registries::entity_type::ENDERMAN;
    let death = EntityDeathParams {
        entity: EntityView::new(kind),
        origin: Position::new(-1.125, 64.0, 2.875),
        damage_source: DamageSourceView::default(),
        attacking_entity: None,
        direct_attacking_entity: None,
        last_damage_player: None,
        luck: 1.0,
        level: None,
    };
    let params = death.carried_block_params(BlockState(mc_bamboo_data::blocks::GRASS_BLOCK), None);
    let origin = params.origin.unwrap();
    assert_eq!((origin.x, origin.y, origin.z), (-1.125, 64.0, 2.875));
    assert_eq!(params.this_entity.unwrap().entity_type, kind);
    assert!(params.damage_source.is_none());
    assert_eq!(params.luck, 0.0);
}
