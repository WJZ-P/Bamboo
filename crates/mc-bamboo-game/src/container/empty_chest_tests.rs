//! 箱子里没东西时也要当成箱子看。
//!
//! A chest with nothing in it is still a chest.

use mc_bamboo_blocks::entity::ctx::BlockView;
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;

use super::{ContainerKind, entry_at};
use crate::world::tests::Harness;

const CHEST: BlockPos = BlockPos::new(10, -60, 10);

/// 算阶段的只读视图照实报开盖人数，岛上有没有铜傀儡都一样；猫靠它决定能不能坐上去。
///
/// The compute phase's read-only view reports opener counts whether or not a copper golem is
/// around. Cats go by it to decide where to sit.
#[test]
fn the_parallel_view_counts_openers_without_a_golem() {
    let mut server = Harness::new(8);
    let _client = server.join_and_settle("Kitten");
    let region = server.region();
    assert!(region.chunks.set_block(CHEST, blocks::CHEST));
    entry_at(region, CHEST, ContainerKind::Chest).open_count = 2;
    crate::interaction::with_entity_view(region, |view, _| {
        assert_eq!(view.container_open_count(CHEST), 2);
        assert_eq!(view.container_open_count(CHEST.above()), 0);
    });
}
