//! `TestBlock`：游戏测试用的方块，要权限才能放和打开。
//!
//! 方块实体的 `powered` / `triggered` 记在红石记忆里（模式在方块状态上），这样
//! `start` 模式的输出信号、其它模式收到信号时的 `trigger` 都在方块层完成；消息和日志
//! 在游戏层。
//!
//! `TestBlock`: the GameTest block, which needs permission to place and open. The block
//! entity's `powered` / `triggered` live in the redstone memory (the mode is a block state
//! property), so the `start` mode's output and the `trigger` on an incoming signal for the
//! other modes happen in the block layer; messages and logging stay in the game layer.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::Block;

use crate::{
    behaviour::Behaviour,
    level::Effect,
    state::{BlockState, TEST_BLOCK_MODE, TestBlockMode},
    world::World,
};

/// `TestBlock`。
pub(super) struct TestBlock;

impl Behaviour for TestBlock {
    /// `TestBlock.tick` → `TestBlockEntity.reset`：清掉 `triggered`；`start` 模式收回信号并
    /// 通知邻居。
    ///
    /// `TestBlock.tick` → `TestBlockEntity.reset`: clear `triggered`; the `start` mode drops its
    /// signal and notifies the neighbours.
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        reset(state, world, pos);
    }

    /// `TestBlock.neighborChanged`：`start` 以外的模式，上升沿置 `powered` 并 `trigger`，
    /// 下降沿只清 `powered`。
    ///
    /// `TestBlock.neighborChanged`: for every mode but `start`, a rising edge sets `powered`
    /// and triggers; a falling edge only clears `powered`.
    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        if state.get(TEST_BLOCK_MODE) == TestBlockMode::Start {
            return;
        }
        let signal = world.has_neighbor_signal(pos);
        let powered = world.is_test_block_powered(pos);
        if signal && !powered {
            world.set_test_block_powered(pos, true);
            trigger(state, world, pos);
        } else if !signal && powered {
            world.set_test_block_powered(pos, false);
        }
    }

    /// `TestBlock.ownSignal`：`start` 模式通电时 15。
    ///
    /// `TestBlock.ownSignal`: 15 for a powered `start` block.
    fn own_signal(&self, state: BlockState, world: &World, pos: BlockPos) -> i32 {
        if state.get(TEST_BLOCK_MODE) == TestBlockMode::Start && world.is_test_block_powered(pos) {
            15
        } else {
            0
        }
    }
}

/// `TestBlockEntity.trigger`：`start` 通电并通知邻居；`log` 记日志；`start` 以外都置
/// `triggered`。日志在游戏层（[`Effect::TestBlockLog`]）。
///
/// `TestBlockEntity.trigger`: `start` powers up and notifies the neighbours; `log` logs;
/// every mode but `start` sets `triggered`. Logging happens in the game layer
/// ([`Effect::TestBlockLog`]).
pub fn trigger(state: BlockState, world: &mut World, pos: BlockPos) {
    match state.get(TEST_BLOCK_MODE) {
        TestBlockMode::Start => {
            world.set_test_block_powered(pos, true);
            world.update_neighbors_at(pos, state.block());
            world.push_effect(Effect::TestBlockLog { pos });
        }
        mode => {
            if mode == TestBlockMode::Log {
                world.push_effect(Effect::TestBlockLog { pos });
            }
            world.set_test_block_triggered(pos, true);
        }
    }
}

/// `TestBlockEntity.reset`。 / `TestBlockEntity.reset`.
pub fn reset(state: BlockState, world: &mut World, pos: BlockPos) {
    world.set_test_block_triggered(pos, false);
    if state.get(TEST_BLOCK_MODE) == TestBlockMode::Start {
        world.set_test_block_powered(pos, false);
        world.update_neighbors_at(pos, state.block());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel, world::UPDATE_ALL};
    use mc_bamboo_data::blocks;

    const POS: BlockPos = BlockPos::new(0, 64, 0);
    const NEXT: BlockPos = BlockPos::new(1, 64, 0);

    fn test_block(mode: TestBlockMode) -> BlockState {
        BlockState(blocks::TEST_BLOCK).with(TEST_BLOCK_MODE, mode)
    }

    /// `accept` / `fail` / `log` 收到信号的上升沿置 `powered` 并 `trigger`（置 `triggered`，
    /// `log` 还要游戏层记日志）；信号消失只清 `powered`，`triggered` 要等 `reset`。
    ///
    /// `accept` / `fail` / `log` set `powered` and trigger on a rising edge (setting
    /// `triggered`; `log` also asks the game layer to log); losing the signal only clears
    /// `powered`, and `triggered` waits for `reset`.
    #[test]
    fn a_rising_signal_triggers_every_mode_but_start() {
        for mode in [
            TestBlockMode::Accept,
            TestBlockMode::Fail,
            TestBlockMode::Log,
        ] {
            let mut level = TestLevel::new();
            level.set(POS, test_block(mode));
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block(NEXT, BlockState(blocks::REDSTONE_BLOCK), UPDATE_ALL);
            assert!(world.is_test_block_powered(POS), "{mode:?}");
            assert!(world.is_test_block_triggered(POS), "{mode:?}");
            let logged = world
                .drain_effects()
                .iter()
                .any(|effect| matches!(effect, Effect::TestBlockLog { pos } if *pos == POS));
            assert_eq!(logged, mode == TestBlockMode::Log);
            world.set_block(NEXT, BlockState(blocks::AIR), UPDATE_ALL);
            assert!(!world.is_test_block_powered(POS));
            assert!(world.is_test_block_triggered(POS));
            reset(test_block(mode), &mut world, POS);
            assert!(!world.is_test_block_triggered(POS));
        }
    }

    /// `start` 不理会邻居的信号；`trigger` 让它发 15 级信号并记日志，`reset` 收回。
    ///
    /// `start` ignores neighbour signals; `trigger` makes it emit 15 and log, `reset` drops it.
    #[test]
    fn start_blocks_emit_while_triggered() {
        let mut level = TestLevel::new();
        let start = test_block(TestBlockMode::Start);
        level.set(POS, start);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block(NEXT, BlockState(blocks::REDSTONE_BLOCK), UPDATE_ALL);
        assert!(!world.is_test_block_powered(POS));
        world.set_block(NEXT, BlockState(blocks::AIR), UPDATE_ALL);
        assert_eq!(start.own_signal(&world, POS), 0);
        trigger(start, &mut world, POS);
        assert_eq!(start.own_signal(&world, POS), 15);
        assert!(!world.is_test_block_triggered(POS));
        reset(start, &mut world, POS);
        assert_eq!(start.own_signal(&world, POS), 0);
    }
}
