//! `isSignalSource` 的方块逐个核对：真的发得出信号，强充能的那几类和官方一致。
//!
//! Every `isSignalSource` block is checked: it can give a signal, and the ones that power
//! strongly are the ones that do so in vanilla.

use std::collections::BTreeMap;

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;

use crate::{BlockState, BlockTicks, LevelSideState, World, testing::TestLevel};

const POS: BlockPos = BlockPos::new(0, 64, 0);

/// 没有覆盖 `getDirectSignal` 的类，只给弱信号。
///
/// Classes that do not override `getDirectSignal` and only give a weak signal.
const WEAK_ONLY: [&str; 4] = [
    "DaylightDetectorBlock",
    "JukeboxBlock",
    "PoweredBlock",
    "TargetBlock",
];

#[test]
fn every_signal_source_gives_a_signal() {
    let mut level = TestLevel::new();
    // 信号存在方块实体里的三种：比较器、唱片机、陷阱箱。
    // The three whose signal lives in the block entity.
    level.set_comparator_output(POS, 9);
    level.set_jukebox_playing(POS, true);
    level.open_counts.insert(POS, 1);
    // 官方类名对应最强的信号和最强的强充能。
    let mut strongest: BTreeMap<String, (i32, i32)> = BTreeMap::new();
    for (index, block) in blocks::BLOCKS.iter().enumerate() {
        let end = blocks::BLOCKS
            .get(index + 1)
            .map_or(block.default_state + 1, |next| next.first_state);
        for state in (block.first_state..end).map(BlockState) {
            if !state.is_signal_source() {
                continue;
            }
            level.set(POS, state);
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            let best = strongest.entry(format!("{:?}", block.class)).or_default();
            for direction in Direction::ALL {
                best.0 = best.0.max(state.signal(&world, POS, direction));
                best.1 = best.1.max(state.direct_signal(&world, POS, direction));
            }
        }
    }
    assert!(strongest.len() > 15, "{strongest:?}");
    for (class, (signal, direct)) in strongest {
        assert!(signal > 0, "{class} 从不发信号");
        assert_eq!(direct == 0, WEAK_ONLY.contains(&class.as_str()), "{class}");
    }
}
