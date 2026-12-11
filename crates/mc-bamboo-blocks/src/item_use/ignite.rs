//! `FlintAndSteelItem` 和 `FireChargeItem`：点燃营火、蜡烛和蜡烛蛋糕，点不着时在点中的面前生火。
//!
//! 两者只差写方块的标记，打火石多一个 `UPDATE_IMMEDIATE`。火点亮传送门框架在火的 `onPlace` 里。
//! 点 TNT 在 `TntBlock.useItemOn` 里，轮不到这里。

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{sounds::sound_event, tags::block_tags};

use crate::{
    behaviour::misc::fire,
    context::UseContext,
    interact::InteractionResult,
    state::{BlockState, LIT, WATERLOGGED},
    world::{UPDATE_ALL, UPDATE_ALL_IMMEDIATE, World},
};

/// 两种物品点燃时的声音和音调，音调用的随机数个数不同。
#[derive(Debug, Clone, Copy)]
enum IgniteSound {
    FlintAndSteel,
    FireCharge,
}

impl IgniteSound {
    /// 官方的 `playSound` 在写方块之前。打火石跳过点火的玩家，火焰弹不跳过。
    fn play(self, world: &mut World, pos: BlockPos) {
        match self {
            Self::FlintAndSteel => {
                let pitch = world.random().next_float() * 0.4 + 0.8;
                world.play_block_sound_except(
                    pos,
                    sound_event("minecraft:item.flintandsteel.use"),
                    1.0,
                    pitch,
                );
            }
            Self::FireCharge => {
                let pitch = (world.random().next_float() - world.random().next_float()) * 0.2 + 1.0;
                world.play_block_sound(
                    pos,
                    sound_event("minecraft:item.firecharge.use"),
                    1.0,
                    pitch,
                );
            }
        }
    }
}

/// 成功之后怎么消耗手上的物品。
///
/// How a successful use spends the held item.
enum Spend {
    /// `hurtAndBreak(1)`。
    Hurt,
    /// `ItemStack.shrink(1)`。创造模式的数量由外面改回去。
    ///
    /// `ItemStack.shrink(1)`. Creative mode restores the count outside.
    Shrink,
}

/// `FlintAndSteelItem.useOn`。音效的音调取一个随机数。成功后 `hurtAndBreak(1)`。
///
/// `FlintAndSteelItem.useOn`. The pitch draws one random number. Success calls `hurtAndBreak(1)`.
pub(super) fn flint_and_steel(world: &mut World, ctx: &UseContext) -> InteractionResult {
    ignite(
        world,
        ctx,
        UPDATE_ALL_IMMEDIATE,
        IgniteSound::FlintAndSteel,
        Spend::Hurt,
    )
}

/// `FireChargeItem.useOn`：`setBlockAndUpdate`。音效的音调取两个随机数。成功后 `shrink(1)`。
///
/// `FireChargeItem.useOn`: `setBlockAndUpdate`. The pitch draws two random numbers. Success calls `shrink(1)`.
pub(super) fn fire_charge(world: &mut World, ctx: &UseContext) -> InteractionResult {
    ignite(
        world,
        ctx,
        UPDATE_ALL,
        IgniteSound::FireCharge,
        Spend::Shrink,
    )
}

/// 点着点中的方块，或者在点中的面前生火。火也放不下时是 `FAIL`。
///
/// 世界方块事件拒绝点火时和点不着一样：不出声、不扣物品，返回 `FAIL`。
/// A refused ignition acts as a failed one: no sound, nothing spent, `FAIL`.
fn ignite(
    world: &mut World,
    ctx: &UseContext,
    flags: u32,
    sound: IgniteSound,
    spend: Spend,
) -> InteractionResult {
    let pos = ctx.clicked_pos();
    let state = world.block_state(pos);
    let cause = match sound {
        IgniteSound::FlintAndSteel => crate::block_hooks::IgniteCause::FlintAndSteel,
        IgniteSound::FireCharge => crate::block_hooks::IgniteCause::FireCharge,
    };
    if can_light(state) {
        if world.vetoes_ignition(Some(ctx.actor.uid), pos, state.with(LIT, true), cause) {
            return InteractionResult::Fail;
        }
        sound.play(world, pos);
        world.set_block(pos, state.with(LIT, true), flags);
        // `level.gameEvent(player, BLOCK_CHANGE, pos)`：没有受影响状态。
        emit(world, ctx, crate::game_event::GameEvent::BlockChange, pos);
        spend_held(world, ctx, spend);
        return InteractionResult::Success;
    }
    let fire_pos = pos.relative(ctx.clicked_face());
    if !fire::can_be_placed_at(world, fire_pos, ctx.horizontal_direction()) {
        return InteractionResult::Fail;
    }
    let fire_state = fire::state_at(world, fire_pos);
    if world.vetoes_ignition(Some(ctx.actor.uid), fire_pos, fire_state, cause) {
        return InteractionResult::Fail;
    }
    sound.play(world, fire_pos);
    world.set_block(fire_pos, fire_state, flags);
    // 打火石的 `BLOCK_PLACE` 落在点中的方块上（官方传的是没偏移的 `pos`），火焰弹把 `pos` 改成了
    // 火的位置。
    //
    // Flint and steel emits `BLOCK_PLACE` at the clicked block (official passes the unshifted
    // `pos`); the fire charge reassigns `pos` to the fire.
    let event_pos = match sound {
        IgniteSound::FlintAndSteel => pos,
        IgniteSound::FireCharge => fire_pos,
    };
    emit(
        world,
        ctx,
        crate::game_event::GameEvent::BlockPlace,
        event_pos,
    );
    spend_held(world, ctx, spend);
    InteractionResult::Success
}

/// `level.gameEvent(player, event, pos)`：来源是动手的玩家，没有受影响状态。
fn emit(world: &mut World, ctx: &UseContext, event: crate::game_event::GameEvent, pos: BlockPos) {
    let context = crate::game_event::dispatch::EventContext::for_actor(ctx.actor, None);
    world.game_event(event, crate::world::block_center_public(pos), context);
}

/// 写完方块再消耗。没有玩家时两个函数都不做事。
///
/// Spend after the block is written. Both functions do nothing when there is no player.
fn spend_held(world: &mut World, ctx: &UseContext, spend: Spend) {
    match spend {
        Spend::Hurt => crate::durability::hurt_hand(world, ctx.hand, 1),
        Spend::Shrink => crate::durability::shrink_hand(ctx.hand, 1),
    }
}

/// `CampfireBlock.canLight`、`CandleBlock.canLight`、`CandleCakeBlock.canLight`：
/// 还没点着，营火和蜡烛还不能泡在水里。
///
/// `CampfireBlock.canLight`, `CandleBlock.canLight`, `CandleCakeBlock.canLight`: unlit, and a
/// campfire or candle must not be waterlogged.
pub(crate) fn can_light(state: BlockState) -> bool {
    let unlit = state.try_get(LIT) == Some(false);
    let dry = state.try_get(WATERLOGGED) == Some(false);
    let needs_dry = state.is_tagged(block_tags::CAMPFIRES) || state.is_tagged(block_tags::CANDLES);
    (needs_dry && unlit && dry) || (state.is_tagged(block_tags::CANDLE_CAKES) && unlit)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        BlockHit,
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn flint_and_steel_on(level: &mut TestLevel, hit: BlockHit) -> InteractionResult {
        use_item(level, &actor_holding(items::FLINT_AND_STEEL), hit).result
    }

    #[test]
    fn fire_goes_in_front_of_the_clicked_face() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        assert_eq!(
            flint_and_steel_on(&mut level, top_hit(POS)),
            InteractionResult::Success
        );
        assert_eq!(level.get(POS.above()), BlockState(blocks::FIRE));
    }

    #[test]
    fn fire_on_soul_sand_is_soul_fire() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::SOUL_SAND));
        flint_and_steel_on(&mut level, top_hit(POS));
        assert_eq!(level.get(POS.above()), BlockState(blocks::SOUL_FIRE));
    }

    #[test]
    fn fire_that_cannot_stay_fails() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::STONE));
        let side = BlockHit {
            face: Direction::North,
            ..top_hit(POS)
        };
        assert_eq!(
            flint_and_steel_on(&mut level, side),
            InteractionResult::Fail
        );
        assert!(level.get(POS.north()).is_air());
    }

    #[test]
    fn campfires_light_unless_they_are_under_water() {
        let mut level = TestLevel::new();
        let campfire = BlockState(blocks::CAMPFIRE).with(LIT, false);
        level.set(POS, campfire);
        flint_and_steel_on(&mut level, top_hit(POS));
        assert_eq!(level.get(POS), campfire.with(LIT, true));

        let drowned = campfire.with(WATERLOGGED, true);
        level.set(POS, drowned);
        flint_and_steel_on(&mut level, top_hit(POS));
        assert_eq!(level.get(POS), drowned);
    }

    #[test]
    fn a_fire_charge_lights_a_candle_cake() {
        let mut level = TestLevel::new();
        level.set(POS.below(), BlockState(blocks::STONE));
        level.set(POS, BlockState(blocks::CANDLE_CAKE));
        let outcome = use_item(&mut level, &actor_holding(items::FIRE_CHARGE), top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(
            level.get(POS),
            BlockState(blocks::CANDLE_CAKE).with(LIT, true)
        );
    }

    #[test]
    fn fire_inside_an_obsidian_frame_opens_a_portal() {
        let mut level = TestLevel::new();
        let obsidian = BlockState(blocks::OBSIDIAN);
        for x in 1..=2 {
            level.set(BlockPos::new(x, 64, 0), obsidian);
            level.set(BlockPos::new(x, 68, 0), obsidian);
        }
        for y in 65..=67 {
            level.set(BlockPos::new(0, y, 0), obsidian);
            level.set(BlockPos::new(3, y, 0), obsidian);
        }
        flint_and_steel_on(&mut level, top_hit(BlockPos::new(1, 64, 0)));
        assert!(level.get(BlockPos::new(2, 67, 0)).is(blocks::NETHER_PORTAL));
    }
}
