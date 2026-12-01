//! `RespawnAnchorBlock`。
//!
//! 充能的重生锚空手右键时看维度层的 `respawn_anchor_works`（`canSetSpawn`）：
//! 下界里设重生点（[`Effect::RespawnAnchorSetSpawn`]），主世界和末地里爆炸
//! （`RespawnAnchorBlock.explode`，强度 5、带火、`bad_respawn_point` 伤害、`BLOCK` 交互）。
//! 在重生锚上重生、消耗充能是玩家重生那边的事。
//!
//! A charged anchor used with an empty hand reads the dimension layer's
//! `respawn_anchor_works`: it sets the spawn in the Nether and explodes elsewhere.

use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{items, sounds::sound_event};

use crate::{
    behaviour::Behaviour,
    context::UseContext,
    interact::InteractionResult,
    level::Effect,
    state::{BlockState, RESPAWN_ANCHOR_CHARGES},
    world::World,
};

/// `RespawnAnchorBlock`。
pub(super) struct RespawnAnchor;

/// `MAX_CHARGES`。
const MAX_CHARGES: i32 = 4;

/// `RespawnAnchorBlock.canSetSpawn`：`RESPAWN_ANCHOR_WORKS` 在这一格的值，群系不改它，
/// 就是维度层的值（只有下界为真）。
///
/// `RespawnAnchorBlock.canSetSpawn`: `RESPAWN_ANCHOR_WORKS` here, i.e. the dimension
/// layer (true only in the Nether).
pub fn can_set_spawn(world: &World, _pos: BlockPos) -> bool {
    world.dimension().attributes.respawn_anchor_works
}

/// `canBeCharged`。
fn can_be_charged(state: BlockState) -> bool {
    state.get(RESPAWN_ANCHOR_CHARGES) < MAX_CHARGES
}

/// `getScaledChargeLevel`：官方算的是 `floor(charges / 4.0 * maximum)`，充能非负，整数除法一样。
fn scaled_charge_level(state: BlockState, maximum: i32) -> i32 {
    state.get(RESPAWN_ANCHOR_CHARGES) * maximum / MAX_CHARGES
}

impl Behaviour for RespawnAnchor {
    fn use_item_on(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if ctx.item == items::GLOWSTONE && can_be_charged(state) {
            let charges = state.get(RESPAWN_ANCHOR_CHARGES) + 1;
            let charged = state.with(RESPAWN_ANCHOR_CHARGES, charges);
            let pos = ctx.clicked_pos();
            world.set_block_and_update(pos, charged);
            // `charge`：方块中心出声，`null` 作 `except`。
            world.play_block_sound(
                pos,
                sound_event("minecraft:block.respawn_anchor.charge"),
                1.0,
                1.0,
            );
            return InteractionResult::Success;
        }
        // 主手点不了，让副手的荧石来充能。
        if ctx.hand == Hand::Main && ctx.actor.off_hand == items::GLOWSTONE && can_be_charged(state)
        {
            InteractionResult::Pass
        } else {
            InteractionResult::TryEmptyHandInteraction
        }
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if state.get(RESPAWN_ANCHOR_CHARGES) == 0 {
            return InteractionResult::Pass;
        }
        let pos = ctx.clicked_pos();
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        if !can_set_spawn(world, pos) {
            // `explode`：`Vec3.atCenterOf(pos)`，强度 5、带火，伤害类型 `bad_respawn_point`。
            world.explode_respawn_anchor(center, pos);
            return InteractionResult::SuccessServer;
        }
        // `RespawnConfig.isSamePosition` 只比维度和位置；一样时什么也不做，`CONSUME`。
        // `RespawnConfig.isSamePosition` compares dimension and position only.
        if ctx.actor.respawn == Some((world.dimension().dim, pos)) {
            return InteractionResult::Consume;
        }
        // `setRespawnPosition(new RespawnConfig(RespawnData.of(dimension, pos, 0, 0), false), true)`
        // 由游戏层落地（连同 `block.minecraft.set_spawn` 消息），这里放声音。
        world.push_effect(Effect::RespawnAnchorSetSpawn { pos });
        world.play_sound(
            center,
            sound_event("minecraft:block.respawn_anchor.set_spawn"),
            mc_bamboo_data::sounds::BLOCKS,
            1.0,
            1.0,
            false,
        );
        InteractionResult::SuccessServer
    }

    fn analog_output_signal(
        &self,
        state: BlockState,
        _world: &World,
        _pos: BlockPos,
        _direction: Direction,
    ) -> i32 {
        scaled_charge_level(state, 15)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::testing::{TestLevel, actor_holding, top_hit, use_item};

    /// 主世界用充能的重生锚空手右键会爆炸：重生锚被移除，旁边的石头被炸掉。
    #[test]
    fn a_charged_anchor_explodes() {
        let pos = BlockPos::new(0, 64, 0);
        let charged = BlockState(blocks::RESPAWN_ANCHOR).with(RESPAWN_ANCHOR_CHARGES, 1);
        let mut level = TestLevel::new();
        level.set(pos, charged);
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            level.set(pos.offset(dx, 0, dz), BlockState(blocks::STONE));
        }
        let outcome = use_item(&mut level, &actor_holding(items::AIR), top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        // 重生锚被移除。
        assert!(level.get(pos).is_air());
        // 至少一块相邻的石头被炸掉。
        let broken = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .any(|(dx, dz)| level.get(pos.offset(dx, 0, dz)).is_air());
        assert!(broken, "the blast should break the surrounding stone");
    }

    /// 下界的 `respawn_anchor_works`：充能的重生锚不炸，交给游戏层设重生点并放 `set_spawn` 声；
    /// 玩家的重生点已经是这一格（同维度）时什么也不做，`CONSUME`。
    ///
    /// In the Nether a charged anchor sets the spawn instead of exploding; when the
    /// player's spawn is already this anchor nothing happens and the result is `CONSUME`.
    #[test]
    fn a_charged_anchor_sets_the_spawn_in_the_nether() {
        let pos = BlockPos::new(0, 64, 0);
        let charged = BlockState(blocks::RESPAWN_ANCHOR).with(RESPAWN_ANCHOR_CHARGES, 2);
        let mut level = TestLevel::new();
        level.dimension = &mc_bamboo_data::dimension::NETHER;
        level.set(pos, charged);
        let outcome = use_item(&mut level, &actor_holding(items::AIR), top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert_eq!(level.get(pos), charged);
        assert!(matches!(
            outcome.effects.as_slice(),
            [
                Effect::RespawnAnchorSetSpawn { pos: at },
                Effect::Sound { sound, except_initiator: false, .. },
            ] if *at == pos
                && *sound == i32::from(sound_event("minecraft:block.respawn_anchor.set_spawn"))
        ));

        let mut already = actor_holding(items::AIR);
        already.respawn = Some((mc_bamboo_core::DimId::Nether, pos));
        let outcome = use_item(&mut level, &already, top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::Consume);
        assert!(outcome.effects.is_empty());

        // 主世界同一格的重生点不算同一个位置。
        // An overworld spawn at the same coordinates is a different position.
        let mut elsewhere = actor_holding(items::AIR);
        elsewhere.respawn = Some((mc_bamboo_core::DimId::Overworld, pos));
        let outcome = use_item(&mut level, &elsewhere, top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
    }

    /// 末地和主世界一样，充能的重生锚会炸。
    #[test]
    fn a_charged_anchor_explodes_in_the_end() {
        let pos = BlockPos::new(0, 64, 0);
        let mut level = TestLevel::new();
        level.dimension = &mc_bamboo_data::dimension::END;
        level.set(
            pos,
            BlockState(blocks::RESPAWN_ANCHOR).with(RESPAWN_ANCHOR_CHARGES, 1),
        );
        let outcome = use_item(&mut level, &actor_holding(items::AIR), top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert!(level.get(pos).is_air());
    }

    /// 没充能的重生锚空手右键什么也不发生。
    #[test]
    fn an_uncharged_anchor_does_not_explode() {
        let pos = BlockPos::new(0, 64, 0);
        let uncharged = BlockState(blocks::RESPAWN_ANCHOR);
        let mut level = TestLevel::new();
        level.set(pos, uncharged);
        let outcome = use_item(&mut level, &actor_holding(items::AIR), top_hit(pos));
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert_eq!(level.get(pos), uncharged);
    }
}
