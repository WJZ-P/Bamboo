//! `NyliumBlock`、`NetherrackBlock`：被盖住的菌岩退回下界岩，骨粉让下界岩长出旁边的菌岩。
//!
//! 骨粉在菌岩上当场放世界生成的地物 `nylium_bonemeal`，长出菌索、菌和下界苗。
//!
//! `NyliumBlock`, `NetherrackBlock`: covered nylium turns back into netherrack, and bone meal
//! spreads nearby nylium onto netherrack. Bone meal on nylium places the worldgen feature
//! `nylium_bonemeal` on the spot: roots, fungi and sprouts.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, tags::block_tags};

use crate::{behaviour::Behaviour, features, state::BlockState, world::World};

/// `NetherFeatures.NYLIUM_BONEMEAL`。
const NYLIUM_BONEMEAL: &str = "minecraft:nylium_bonemeal";

/// 挡光到这个程度（官方的 `getMaxLightLevel`）菌岩就活不下去。
const MAX_LIGHT: i32 = 15;

/// `NyliumBlock`。
pub(super) struct Nylium;

impl Behaviour for Nylium {
    /// `canBeNylium`：上面挡住了光就变回下界岩。
    fn random_tick(&self, _state: BlockState, world: &mut World, pos: BlockPos) {
        let above = world.block_state(pos.above());
        if above.light_dampening_from_plain_block_below() >= MAX_LIGHT
            && !world.vetoes_fade(pos, BlockState(blocks::NETHERRACK))
        {
            world.set_block_and_update(pos, BlockState(blocks::NETHERRACK));
        }
    }

    /// 上面是空气，而且还在世界里。
    ///
    /// The cell above is air and inside the world.
    fn is_valid_bonemeal_target(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        world.block_state(pos.above()).is_air() && world.is_inside_build_height(pos.y + 1)
    }

    fn is_bonemeal_success(&self, _state: BlockState, _world: &World, _pos: BlockPos) -> bool {
        true
    }

    /// `NyliumBlock.performBonemeal`：上面一格在世界里时放 `nylium_bonemeal`。
    ///
    /// `NyliumBlock.performBonemeal`: place `nylium_bonemeal` when the cell above is inside
    /// the world.
    fn perform_bonemeal(&self, _state: BlockState, world: &mut World, pos: BlockPos) {
        let above = pos.above();
        if world.is_inside_build_height(above.y) && features::has_feature(NYLIUM_BONEMEAL) {
            features::place_feature(world, NYLIUM_BONEMEAL, above);
        }
    }
}

/// `NetherrackBlock`。
pub(super) struct Netherrack;

/// 周围 3×3×3 里的菌岩：有没有、有没有诡异的、有没有绯红的。
fn nearby_nylium(world: &World, pos: BlockPos) -> (bool, bool, bool) {
    let (mut any, mut warped, mut crimson) = (false, false, false);
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                let state = world.block_state(pos.offset(x, y, z));
                if state.is_tagged(block_tags::NYLIUM) {
                    any = true;
                    warped |= state.is(blocks::WARPED_NYLIUM);
                    crimson |= state.is(blocks::CRIMSON_NYLIUM);
                }
            }
        }
    }
    (any, warped, crimson)
}

impl Behaviour for Netherrack {
    /// 上面透光、旁边有菌岩。
    fn is_valid_bonemeal_target(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        world.block_state(pos.above()).propagates_skylight_down() && nearby_nylium(world, pos).0
    }

    /// 两种都有时随机挑一种。
    fn perform_bonemeal(&self, _state: BlockState, world: &mut World, pos: BlockPos) {
        let nylium = match nearby_nylium(world, pos) {
            (_, true, true) => {
                if world.random().next_boolean() {
                    blocks::WARPED_NYLIUM
                } else {
                    blocks::CRIMSON_NYLIUM
                }
            }
            (_, true, false) => blocks::WARPED_NYLIUM,
            (_, false, true) => blocks::CRIMSON_NYLIUM,
            (_, false, false) => return,
        };
        world.set_block_and_update(pos, BlockState(nylium));
    }
}
