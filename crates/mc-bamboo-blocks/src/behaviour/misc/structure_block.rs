//! `StructureBlock` 和 `JigsawBlock` 里方块层的那一半。
//!
//! 两种方块的方块实体字段、存取模板、拼图生成都在游戏层：这里只做右键的结果
//! （有权限时 `SUCCESS`，客户端自己开界面，服务端什么包也不发）、拼图方块的放置朝向，
//! 结构方块的放置者（`setPlacedBy` 记作者）和红石（`neighborChanged`）交给游戏层的
//! [`Effect`]。
//!
//! The block-layer half of `StructureBlock` and `JigsawBlock`. Block entity fields,
//! template saving and loading, and jigsaw generation live in the game layer; this only
//! decides the use result (`SUCCESS` with permission: the client opens its own screen and
//! the server sends nothing), the jigsaw's placement orientation, and hands the structure
//! block's placer (`setPlacedBy` records the author) and redstone (`neighborChanged`) to
//! the game layer as an [`Effect`].

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::Block;

use crate::{
    behaviour::{Behaviour, Plain},
    context::{Actor, PlaceContext, UseContext},
    interact::InteractionResult,
    level::Effect,
    state::{BlockState, FrontAndTop, ORIENTATION, PropertyValue},
    world::World,
};

/// `StructureBlock`。
pub(super) struct Structure;

impl Behaviour for Structure {
    /// `StructureBlock.useWithoutItem` → `StructureBlockEntity.usedBy`：有权限才 `SUCCESS`。
    ///
    /// `StructureBlock.useWithoutItem` → `StructureBlockEntity.usedBy`: `SUCCESS` only
    /// with permission.
    fn use_without_item(
        &self,
        _state: BlockState,
        _world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if ctx.actor.can_use_game_master_blocks {
            InteractionResult::Success
        } else {
            InteractionResult::Pass
        }
    }

    /// `StructureBlock.setPlacedBy`：服务端上方块实体 `createdBy(placer)`，作者记成放置者的名字。
    ///
    /// `StructureBlock.setPlacedBy`: on the server the block entity runs
    /// `createdBy(placer)`, recording the placer's name as the author.
    fn set_placed_by(&self, _state: BlockState, world: &mut World, pos: BlockPos, _placer: &Actor) {
        world.push_effect(Effect::StructureBlockPlaced { pos });
    }

    /// `StructureBlock.neighborChanged`：这一格有没有信号交给游戏层，和方块实体里的
    /// `powered` 比较，上升沿触发。
    ///
    /// `StructureBlock.neighborChanged`: whether the cell is powered goes to the game
    /// layer, which compares it with the block entity's `powered` and triggers on a
    /// rising edge.
    fn neighbor_changed(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        let powered = world.has_neighbor_signal(pos);
        world.push_effect(Effect::StructureBlockSignal { pos, powered });
    }
}

/// `JigsawBlock`。
pub(super) struct Jigsaw;

impl Behaviour for Jigsaw {
    /// `JigsawBlock.getStateForPlacement`：正面是点的那个面；正面竖直时顶面取玩家水平朝向的
    /// 反方向，否则朝上。
    ///
    /// `JigsawBlock.getStateForPlacement`: the front is the clicked face; with a vertical
    /// front the top is opposite to the player's horizontal facing, otherwise up.
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let front = ctx.clicked_face();
        let top = if matches!(front, Direction::Up | Direction::Down) {
            ctx.horizontal_direction().opposite()
        } else {
            Direction::Up
        };
        let state = Plain.state_for_placement(block, ctx, world)?;
        Some(
            match FrontAndTop::from_name(&format!("{}_{}", front.name(), top.name())) {
                Some(orientation) => state.with(ORIENTATION, orientation),
                None => state,
            },
        )
    }

    /// `JigsawBlock.useWithoutItem`：有权限才 `SUCCESS`。
    ///
    /// `JigsawBlock.useWithoutItem`: `SUCCESS` only with permission.
    fn use_without_item(
        &self,
        _state: BlockState,
        _world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if ctx.actor.can_use_game_master_blocks {
            InteractionResult::Success
        } else {
            InteractionResult::Pass
        }
    }
}
