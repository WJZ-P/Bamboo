//! `ComposterBlock`。
//!
//! 放一个物品加几层由物品的 `compostable` 组件决定，抽签用世界的随机数，和官方逐位相同。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{CompostLayers, sounds::sound_event};

use crate::{
    behaviour::Behaviour,
    context::UseContext,
    interact::InteractionResult,
    level::{CompostAttempt, CompostInput, CompostSource, Effect},
    state::{BlockState, LEVEL_COMPOSTER},
    world::World,
};

/// `ComposterBlock`。
pub(super) struct Composter;

/// `READY`：可以取骨粉了。
pub(crate) const READY: i32 = 8;
/// `MAX_LEVEL`：满了，等计划刻变成 [`READY`]。
pub(crate) const MAX_LEVEL: i32 = 7;
/// 满了之后等多久变成 [`READY`]。
const READY_DELAY: i32 = 20;

/// `compostable.layers().get(...)`：供村民堆肥等处按等级和随机抽样函数抽层数增量。
///
/// `compostable.layers().get(...)`: rolls compost layer increment for a given level.
pub(crate) fn roll_layers(
    layers: &CompostInput,
    level: i32,
    mut next_int: impl FnMut(i32) -> i32,
) -> i32 {
    let layers = match layers {
        CompostInput::Default(_, layers) => *layers,
        CompostInput::Custom(mc_bamboo_protocol::components::value::ResolvableInt::Constant(
            value,
        )) => return *value,
        CompostInput::Custom(_) => return 0,
    };
    match layers {
        CompostLayers::Constant(layers) => layers,
        CompostLayers::Weighted { when_empty, .. } if level == 0 => when_empty,
        CompostLayers::Weighted { distribution, .. } => {
            let total: i32 = distribution.iter().map(|&(_, weight)| weight).sum();
            if total <= 0 {
                return 0;
            }
            let mut roll = next_int(total);
            for &(value, weight) in distribution {
                roll -= weight;
                if roll < 0 {
                    return value;
                }
            }
            0
        }
    }
}

/// 这次要加的层数：数据包给了规则就按它算，否则按物品自带的分布用世界的随机数抽。
///
/// The layers to add: the pack's rule when it has one, else a roll of the item's own
/// distribution on the world random.
fn layers_to_add(
    layers: &CompostInput,
    state: BlockState,
    world: &World,
    pos: BlockPos,
    source: Option<crate::entity::EntityUid>,
) -> i32 {
    world
        .level()
        .compost_layers(CompostAttempt {
            pos,
            state,
            source: source.map(CompostSource::Player),
            input: layers,
        })
        .unwrap_or_else(|| {
            roll_layers(layers, state.get(LEVEL_COMPOSTER), |bound| {
                world.random().next_int(bound)
            })
        })
}

/// `addLayer`：没抽中时什么也不改，返回更新后的方块状态。加了层就从 `source`（玩家、村民；
/// 漏斗是 null）发 `BLOCK_CHANGE`，受影响状态是新状态。
///
/// `addLayer`: nothing changes on a failed roll. A new layer emits `BLOCK_CHANGE` from `source`
/// (player or villager; null for a hopper) with the new state.
fn add_layer_state(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    added: i32,
    source: Option<crate::entity::EntityUid>,
) -> BlockState {
    if added <= 0 {
        return state;
    }
    let level = state
        .get(LEVEL_COMPOSTER)
        .wrapping_add(added)
        .clamp(0, MAX_LEVEL);
    let next = state.with(LEVEL_COMPOSTER, level);
    world.set_block_and_update(pos, next);
    world.game_event_at_block(
        crate::game_event::GameEvent::BlockChange,
        pos,
        source,
        Some(next),
    );
    if level == MAX_LEVEL {
        world.schedule_tick(pos, state.block(), READY_DELAY);
    }
    next
}

/// `ComposterBlock.extractProduce`：产出骨粉、清零层数并播放清空音效，返回更新后的方块状态。
pub(crate) fn extract_produce(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    source: Option<crate::entity::EntityUid>,
) -> BlockState {
    let dx = (world.random().next_float() - 0.5_f32) * 0.7_f32;
    let dz = (world.random().next_float() - 0.5_f32) * 0.7_f32;
    world.spawn_at_location(
        mc_bamboo_core::Vec3::new(
            f64::from(pos.x) + 0.5 + f64::from(dx),
            f64::from(pos.y) + 1.01,
            f64::from(pos.z) + 0.5 + f64::from(dz),
        ),
        mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::BONE_MEAL, 1),
    );
    let next = empty(state, world, pos, source);
    world.play_block_sound(
        pos,
        sound_event("minecraft:block.composter.empty"),
        1.0,
        1.0,
    );
    next
}

/// `addLayer` 再加 `levelEvent(1500)`。玩家右键和漏斗塞东西都走这里。
///
/// 抽完层数之后问世界方块事件（Paper 的 `CompostItemEvent`），监听方可以改层数；拒绝时
/// 什么都不写、不发 1500，返回假。
///
/// `addLayer` plus `levelEvent(1500)`, for both a player's click and a hopper. After the
/// roll the world block event may edit the layers; a veto writes nothing, sends no 1500 and
/// returns false.
pub(crate) fn compost_fill(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    (layers, item): (CompostInput, i32),
    source: Option<crate::entity::EntityUid>,
) -> bool {
    let mut added = layers_to_add(&layers, state, world, pos, source);
    if world.vetoes_compost(source, pos, item, &mut added) {
        return false;
    }
    let success = add_layer_state(state, world, pos, added, source) != state;
    world.push_effect(Effect::ComposterFill { pos, success });
    true
}

/// `empty`：等级归零。漏斗取走骨粉走这一支，不生成物品，也不取随机数。
pub(crate) fn compost_empty(state: BlockState, world: &mut World, pos: BlockPos) {
    empty(state, world, pos, None);
}

/// `ComposterBlock.empty`：层数归零，再从 `source` 发 `BLOCK_CHANGE`（受影响状态是新状态）。
///
/// `ComposterBlock.empty`: clear the level, then emit `BLOCK_CHANGE` from `source` with the
/// new state.
fn empty(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    source: Option<crate::entity::EntityUid>,
) -> BlockState {
    let next = state.with(LEVEL_COMPOSTER, 0);
    world.set_block_and_update(pos, next);
    world.game_event_at_block(
        crate::game_event::GameEvent::BlockChange,
        pos,
        source,
        Some(next),
    );
    next
}

impl Behaviour for Composter {
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, _old: BlockState) {
        if state.get(LEVEL_COMPOSTER) == MAX_LEVEL {
            world.schedule_tick(pos, state.block(), READY_DELAY);
        }
    }

    fn use_item_on(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        let level = state.get(LEVEL_COMPOSTER);
        let compostable = CompostInput::of(ctx.item, ctx.stack);
        let Some(layers) = compostable.filter(|_| level < READY) else {
            return InteractionResult::TryEmptyHandInteraction;
        };
        if level < MAX_LEVEL {
            // 世界方块事件拒绝时什么都没发生：物品不扣，返回失败，免得手上的东西接着被放下。
            // A vetoed compost changes nothing: nothing is spent, and failing keeps the held
            // item from being placed instead.
            if !compost_fill(
                state,
                world,
                ctx.clicked_pos(),
                (layers, ctx.item),
                Some(ctx.actor.uid),
            ) {
                return InteractionResult::Fail;
            }
            // 官方 `itemStack.consume(1, player)`：没抽中也扣，创造模式不扣。
            // Vanilla `itemStack.consume(1, player)`: spent even on a failed roll, never in
            // creative.
            world.set_item_exchange(crate::ItemExchange::Shrink);
        }
        InteractionResult::Success
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if state.get(LEVEL_COMPOSTER) != READY {
            return InteractionResult::Pass;
        }
        // `extractProduce`：`Vec3.offsetRandomXZ` 两个 `nextFloat` 算出骨粉落点，
        // 生成物品实体后把层数清零，最后 `empty` 的音效（传给 `except` 的是 null）。
        //
        // `extractProduce`: two `nextFloat`s pick the bone meal drop point, an item entity is
        // spawned, the level is cleared, and the `empty` sound follows with a null `except`.
        let pos = ctx.clicked_pos();
        extract_produce(state, world, pos, Some(ctx.actor.uid));
        InteractionResult::Success
    }

    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if state.get(LEVEL_COMPOSTER) == MAX_LEVEL {
            world.set_block_and_update(pos, state.with(LEVEL_COMPOSTER, READY));
            world.play_block_sound(
                pos,
                sound_event("minecraft:block.composter.ready"),
                1.0,
                1.0,
            );
        }
    }

    fn analog_output_signal(
        &self,
        state: BlockState,
        _world: &World,
        _pos: BlockPos,
        _direction: Direction,
    ) -> i32 {
        state.get(LEVEL_COMPOSTER)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        behaviour::misc::test_support::tick,
        level::Effect,
        random::LegacyRandom,
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const COMPOSTER: BlockPos = BlockPos::new(0, 64, 0);

    fn compost(level: &mut TestLevel, item: i32) -> InteractionResult {
        use_item(level, &actor_holding(item), top_hit(COMPOSTER)).result
    }

    #[test]
    fn an_empty_composter_always_takes_a_layer() {
        let mut level = TestLevel::new();
        level.set(COMPOSTER, BlockState(blocks::COMPOSTER));
        let outcome = use_item(
            &mut level,
            &actor_holding(items::WHEAT_SEEDS),
            top_hit(COMPOSTER),
        );
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(COMPOSTER).get(LEVEL_COMPOSTER), 1);
        // 空桶走 `when_empty`，一定加一层，`levelEvent` 的数据是 1。
        assert_eq!(
            outcome.effects,
            [Effect::ComposterFill {
                pos: COMPOSTER,
                success: true,
            }]
        );
    }

    /// 种子是 `compostable/low`：不空的时候 `nextInt(100) < 30` 才加一层。
    #[test]
    fn seeds_add_a_layer_on_a_thirty_percent_draw() {
        let mut level = TestLevel::new();
        let expected = LegacyRandom::new(0).next_int(100) < 30;
        level.set(
            COMPOSTER,
            BlockState(blocks::COMPOSTER).with(LEVEL_COMPOSTER, 3),
        );
        let outcome = use_item(
            &mut level,
            &actor_holding(items::WHEAT_SEEDS),
            top_hit(COMPOSTER),
        );
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(
            level.get(COMPOSTER).get(LEVEL_COMPOSTER),
            3 + i32::from(expected)
        );
        // 没抽中也发 `levelEvent(1500)`，数据是 0。
        assert_eq!(
            outcome.effects,
            [Effect::ComposterFill {
                pos: COMPOSTER,
                success: expected,
            }]
        );
    }

    #[test]
    fn a_cake_always_adds_a_layer() {
        let mut level = TestLevel::new();
        level.set(
            COMPOSTER,
            BlockState(blocks::COMPOSTER).with(LEVEL_COMPOSTER, 6),
        );
        compost(&mut level, items::CAKE);
        assert_eq!(level.get(COMPOSTER).get(LEVEL_COMPOSTER), MAX_LEVEL);
    }

    #[test]
    fn stone_is_not_compostable() {
        // 堆肥桶不认石头，官方接着让物品自己试，石头是方块物品，会在上面放下来。
        // 要点是堆肥桶没有加层。
        let mut level = TestLevel::new();
        level.set(COMPOSTER, BlockState(blocks::COMPOSTER));
        assert_eq!(
            compost(&mut level, items::STONE),
            InteractionResult::Success
        );
        assert_eq!(level.get(COMPOSTER).get(LEVEL_COMPOSTER), 0);
    }

    #[test]
    fn a_full_composter_turns_ready_on_its_tick() {
        let mut level = TestLevel::new();
        let full = BlockState(blocks::COMPOSTER).with(LEVEL_COMPOSTER, MAX_LEVEL);
        level.set(COMPOSTER, full);
        tick(&mut level, COMPOSTER);
        assert_eq!(level.get(COMPOSTER).get(LEVEL_COMPOSTER), READY);
    }
}
