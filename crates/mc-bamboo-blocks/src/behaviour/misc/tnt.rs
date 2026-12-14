//! `TntBlock`。点燃时生成一个 [`PrimedTnt`](crate::entity::PrimedTnt)，方块随之消失。
//!
//! 火和火焰弹点燃的路子不在范围里：这个世界没有火焰 tick，火焰箭也没有。
//!
//! `TntBlock`. Priming spawns a [`PrimedTnt`](crate::entity::PrimedTnt) and the block
//! disappears. Fire ticks and flaming arrows are out of scope.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{Block, items};

use crate::{
    behaviour::{Behaviour, Plain},
    context::UseContext,
    interact::InteractionResult,
    level::Effect,
    state::BlockState,
    world::{UPDATE_ALL_IMMEDIATE, World},
};

/// `TntBlock`。
pub(super) struct Tnt;

/// `TntBlock.prime` 加 `removeBlock`：有信号时点燃这一格，方块换成空气或者流体。
/// 点燃声在 `World::spawn_tnt` 里，和官方一样在实体生成之后。被爆炸点着的短引信不走这里。
///
/// `TntBlock.prime` plus `removeBlock`: a neighbor signal primes the block and
/// replaces it with air or the fluid left behind. The primed sound is in `World::spawn_tnt`,
/// after the entity exists, as in vanilla. Short-fuse TNT lit by an explosion does not use this.
fn prime_if_powered(world: &mut World, pos: BlockPos) {
    // `TntBlock.neighborChanged`：`prime` 成功才 `removeBlock`。规则为假时 `prime` 不取随机数。
    //
    // `TntBlock.neighborChanged` calls `removeBlock` only when `prime` succeeds.
    // A false rule draws no random.
    // 世界方块事件拒绝点燃时 TNT 留着。 / A refused prime keeps the TNT.
    if world.has_neighbor_signal(pos)
        && world.block_game_rules().tnt_explodes
        && !world.vetoes_prime(None, pos, crate::block_hooks::PrimeCause::Redstone)
        && world.spawn_tnt(pos, None) >= 0
    {
        world.remove_block(pos);
    }
}

impl Behaviour for Tnt {
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is_same_block(state) {
            prime_if_powered(world, pos);
        }
    }

    fn neighbor_changed(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        prime_if_powered(world, pos);
    }

    fn use_item_on(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if ctx.item != items::FLINT_AND_STEEL && ctx.item != items::FIRE_CHARGE {
            return Plain.use_item_on(state, world, ctx);
        }
        // `TntBlock.useItemOn`：规则为假时提示 `block.minecraft.tnt.disabled`，返回 `PASS`，不消耗物品。
        //
        // `TntBlock.useItemOn`: a false rule shows `block.minecraft.tnt.disabled`, returns `PASS`,
        // and does not consume the item.
        if !world.block_game_rules().tnt_explodes {
            world.push_effect(Effect::Overlay {
                key: "block.minecraft.tnt.disabled",
                first: None,
                second: None,
            });
            return InteractionResult::Pass;
        }
        // 世界方块事件拒绝点燃时什么都不做：不出声、不扣物品，返回 `FAIL`。
        // A refused prime does nothing: no sound, nothing spent, `FAIL`.
        let cause = crate::block_hooks::PrimeCause::Player;
        if world.vetoes_prime(Some(ctx.actor.uid), ctx.clicked_pos(), cause) {
            return InteractionResult::Fail;
        }
        // 官方的 `prime` 先放实体（`spawn_tnt` 里接着放点燃声），再用 11 号标志位把方块换成空气。
        // 打火石 / 火焰弹点着的 TNT 记下点它的玩家当 owner（死亡消息的 `player_explosion` 用它）。
        // Official `prime` spawns the entity (and `spawn_tnt` then plays the primed sound),
        // then `setBlock` with flags 11 replaces the block with air. The player who lit it
        // becomes the owner (`player_explosion` deaths credit them).
        world.spawn_tnt(ctx.clicked_pos(), Some(ctx.actor.uid));
        world.set_block(ctx.clicked_pos(), BlockState::AIR, UPDATE_ALL_IMMEDIATE);
        // 打火石 `hurtAndBreak(1)`，火焰弹 `consume(1)`。都在方块消失之后。
        //
        // Flint and steel uses `hurtAndBreak(1)`; a fire charge uses `consume(1)`. Both happen after the block is gone.
        if ctx.item == items::FLINT_AND_STEEL {
            crate::durability::hurt_hand(world, ctx.hand, 1);
        } else {
            crate::durability::consume_hand(ctx.hand, 1);
        }
        InteractionResult::Success
    }
}
