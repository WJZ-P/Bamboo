//! 方块自己的右键（`useItemOn` / `useWithoutItem`）成功时记的统计：唱片机放唱片、
//! 花盆插花、蛋糕插蜡烛和吃蛋糕、敲钟、营火放食物和采蜜。
//!
//! 这些方块的行为都在 `mc-bamboo-blocks` 里按官方建模，结果只留下方块状态的变化和
//! [`Outcome`]。这里比较点击前后的方块状态，认出官方记统计的那一支，不改行为。
//!
//! Stats awarded by a block's own right click (`useItemOn` / `useWithoutItem`):
//! inserting a record, potting a flower, adding a candle to a cake, eating cake,
//! ringing a bell, placing food on a campfire and harvesting honey.
//!
//! The behaviour of these blocks is modelled after official in `mc-bamboo-blocks` and only
//! leaves the block-state change and the [`Outcome`]. This compares the clicked block before
//! and after to recognise the branch where official awards the stat; it changes no behaviour.

use mc_bamboo_blocks::{BlockState, InteractionResult, Outcome, state};
use mc_bamboo_data::{BlockAncestor, registries::custom_stat};

use crate::{inbound::PlayerId, item_use_stats, region::Region};

/// 一次右键要记的统计。
///
/// What one right click awards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Award {
    /// `Stats.CUSTOM` 里的一项。
    ///
    /// One `Stats.CUSTOM` entry.
    Custom(i32),
    /// `Stats.ITEM_USED.get(手里的物品)`。
    ///
    /// `Stats.ITEM_USED.get(the held item)`.
    HeldItemUsed,
}

/// 照点击前后的方块状态和结果认出官方记统计的那一支。
///
/// Recognise the branch where official awards a stat from the clicked block before and
/// after, and the result.
fn classify(before: BlockState, after: BlockState, outcome: &Outcome) -> Option<Award> {
    // 物品自己的 `useOn` 不是方块的右键，那条路径另外记 `ITEM_USED`。
    // The item's own `useOn` is not the block's click; that path awards `ITEM_USED` itself.
    if outcome.awards_item_used || !outcome.result.consumes_action() {
        return None;
    }
    if outcome.used_without_item {
        return without_item(before);
    }
    with_item(before, after, outcome.result)
}

/// `useWithoutItem` 一支：`CakeBlock.eat` / `CandleCakeBlock` 吃一口记 `EAT_CAKE_SLICE`
/// （吃不下时官方返回 `PASS`，前面已经挡掉）；`BellBlock.onHit` 敲响记 `BELL_RING`。
///
/// The `useWithoutItem` branch: `CakeBlock.eat` / `CandleCakeBlock` award `EAT_CAKE_SLICE`
/// for a bite (official returns `PASS` when the player cannot eat, filtered above);
/// `BellBlock.onHit` awards `BELL_RING` when it rings.
fn without_item(before: BlockState) -> Option<Award> {
    if before.is_a(BlockAncestor::CakeBlock) || before.is_a(BlockAncestor::CandleCakeBlock) {
        Some(Award::Custom(custom_stat::EAT_CAKE_SLICE))
    } else if before.is_a(BlockAncestor::BellBlock) {
        Some(Award::Custom(custom_stat::BELL_RING))
    } else {
        None
    }
}

/// `useItemOn` 一支：`JukeboxPlayable.tryInsertIntoJukebox` 记 `PLAY_RECORD`，
/// `FlowerPotBlock.useItemOn` 记 `POT_FLOWER`，`CakeBlock.useItemOn` 插蜡烛记蜡烛的
/// `ITEM_USED`，`CampfireBlock.useItemOn` 放上食物（`SUCCESS_SERVER`）记
/// `INTERACT_WITH_CAMPFIRE`。
///
/// The `useItemOn` branch: `JukeboxPlayable.tryInsertIntoJukebox` awards `PLAY_RECORD`,
/// `FlowerPotBlock.useItemOn` awards `POT_FLOWER`, `CakeBlock.useItemOn` adding a candle
/// awards the candle's `ITEM_USED`, and `CampfireBlock.useItemOn` placing food
/// (`SUCCESS_SERVER`) awards `INTERACT_WITH_CAMPFIRE`.
fn with_item(before: BlockState, after: BlockState, result: InteractionResult) -> Option<Award> {
    if before.is_a(BlockAncestor::SignBlock) && result == InteractionResult::Success {
        return Some(Award::HeldItemUsed);
    }
    if before.is_a(BlockAncestor::JukeboxBlock) {
        let inserted = before.try_get(state::HAS_RECORD) == Some(false)
            && after.try_get(state::HAS_RECORD) == Some(true);
        return inserted.then_some(Award::Custom(custom_stat::PLAY_RECORD));
    }
    if before.is_a(BlockAncestor::FlowerPotBlock) {
        let potted =
            before.block_id() != after.block_id() && after.is_a(BlockAncestor::FlowerPotBlock);
        return potted.then_some(Award::Custom(custom_stat::POT_FLOWER));
    }
    if before.is_a(BlockAncestor::BeehiveBlock) {
        let harvested =
            before.get(state::LEVEL_HONEY) == 5 && after.try_get(state::LEVEL_HONEY) == Some(0);
        return harvested.then_some(Award::HeldItemUsed);
    }
    if before.is_a(BlockAncestor::ComposterBlock) {
        return (before.get(state::LEVEL_COMPOSTER) < 7).then_some(Award::HeldItemUsed);
    }
    if before.is_a(BlockAncestor::CakeBlock) {
        return after
            .is_a(BlockAncestor::CandleCakeBlock)
            .then_some(Award::HeldItemUsed);
    }
    if before.is_a(BlockAncestor::CampfireBlock) && result == InteractionResult::SuccessServer {
        return Some(Award::Custom(custom_stat::INTERACT_WITH_CAMPFIRE));
    }
    None
}

/// 右键方块之后按官方补记统计。`before` / `after` 是被点那一格点击前后的方块状态。
///
/// Award the official stat after a block right click. `before` / `after` are the clicked
/// block's states before and after the click.
pub(crate) fn award(
    region: &mut Region,
    id: PlayerId,
    outcome: &Outcome,
    held_item: i32,
    before: Option<u32>,
    after: Option<u32>,
) {
    let (Some(before), Some(after)) = (before, after) else {
        return;
    };
    match classify(BlockState(before), BlockState(after), outcome) {
        Some(Award::Custom(stat)) => item_use_stats::award_custom(region, id, stat, 1),
        Some(Award::HeldItemUsed) => item_use_stats::award(region, id, held_item),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;

    fn outcome(result: InteractionResult, used_without_item: bool) -> Outcome {
        Outcome {
            result,
            used_without_item,
            awards_item_used: false,
            placed_at: None,
            item_exchange: None,
            gained: None,
            starts_using_item: false,
            effects: Vec::new(),
        }
    }

    fn state(block: u32) -> BlockState {
        BlockState(block)
    }

    #[test]
    fn composting_uses_a_seed_even_when_the_roll_adds_nothing() {
        use mc_bamboo_blocks::{BlockHit, ItemExchange, use_item_on};
        use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
        use mc_bamboo_data::items;

        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = crate::player::Player::new(
            id,
            uuid::Uuid::from_u128(1),
            "Farmer".into(),
            mc_bamboo_protocol::packet::play::GameMode::Survival,
            Default::default(),
            Vec3::new(12.0, 65.0, 1.0),
        );
        let mut actor = crate::interaction::actor_of(&player, id);
        actor.main_hand = items::WHEAT_SEEDS;
        let pos = BlockPos::new(12, 65, 2);
        let hit = BlockHit {
            pos,
            face: Direction::Up,
            location: Vec3::new(12.5, 66.0, 2.5),
            inside: false,
        };
        for (level, expected) in [(3, Some(Award::HeldItemUsed)), (7, None)] {
            let before = state(blocks::COMPOSTER).with(state::LEVEL_COMPOSTER, level);
            region.chunks.set_block(pos, before.0);
            let (mut world, ticks) = region.block_level();
            world.random.source().set_seed(0);
            let result = use_item_on(&mut world, ticks, &actor, Hand::Main, &hit);
            assert_eq!(result.result, InteractionResult::Success);
            assert_eq!(region.chunks.block(pos), Some(before.0));
            assert_eq!(result.item_exchange, expected.map(|_| ItemExchange::Shrink));
            assert_eq!(classify(before, before, &result), expected);
        }
    }

    #[test]
    fn a_flower_entering_an_empty_pot_awards_pot_flower() {
        let success = outcome(InteractionResult::Success, false);
        assert_eq!(
            classify(
                state(blocks::FLOWER_POT),
                state(blocks::POTTED_POPPY),
                &success
            ),
            Some(Award::Custom(custom_stat::POT_FLOWER))
        );
        // 花盆里已经有花时官方返回 `CONSUME`，方块不变，不记。
        // A filled pot returns `CONSUME` without changing; nothing is awarded.
        let consume = outcome(InteractionResult::Consume, false);
        assert_eq!(
            classify(
                state(blocks::POTTED_POPPY),
                state(blocks::POTTED_POPPY),
                &consume
            ),
            None
        );
    }

    #[test]
    fn eating_cake_and_ringing_bells_come_from_use_without_item() {
        let success = outcome(InteractionResult::Success, true);
        assert_eq!(
            classify(state(blocks::CAKE), state(blocks::CAKE), &success),
            Some(Award::Custom(custom_stat::EAT_CAKE_SLICE))
        );
        assert_eq!(
            classify(state(blocks::BELL), state(blocks::BELL), &success),
            Some(Award::Custom(custom_stat::BELL_RING))
        );
        // `CakeBlock.eat` 吃不下时是 `PASS`。
        // `CakeBlock.eat` returns `PASS` when the player cannot eat.
        let pass = outcome(InteractionResult::Pass, true);
        assert_eq!(
            classify(state(blocks::CAKE), state(blocks::CAKE), &pass),
            None
        );
    }

    #[test]
    fn a_candle_on_a_cake_awards_the_held_candle() {
        let success = outcome(InteractionResult::Success, false);
        assert_eq!(
            classify(state(blocks::CAKE), state(blocks::CANDLE_CAKE), &success),
            Some(Award::HeldItemUsed)
        );
    }

    #[test]
    fn a_record_entering_an_empty_jukebox_awards_play_record() {
        let success = outcome(InteractionResult::Success, false);
        let empty = state(blocks::JUKEBOX).with(state::HAS_RECORD, false);
        let full = empty.with(state::HAS_RECORD, true);
        assert_eq!(
            classify(empty, full, &success),
            Some(Award::Custom(custom_stat::PLAY_RECORD))
        );
        assert_eq!(classify(full, full, &success), None);
    }

    #[test]
    fn the_item_use_on_path_is_left_alone() {
        let mut item = outcome(InteractionResult::Success, false);
        item.awards_item_used = true;
        assert_eq!(
            classify(
                state(blocks::FLOWER_POT),
                state(blocks::POTTED_POPPY),
                &item
            ),
            None
        );
    }
}
