//! `TreeGrower`：树苗、红树胎生苗和杜鹃长成树。
//!
//! 26.3 的 `TreeGrower` 有三张加权表（普通树、2×2 大树、旁边有花时的树）和一个
//! `shortestTreeType`。挑哪棵树、2×2 怎么找、长失败了怎么把树苗放回去都照官方；
//! 真正放树走 [`crate::features`]，当场写在同一个世界里，随机数接着用 `level.random`。
//!
//! `TreeGrower`: saplings, mangrove propagules and azaleas growing into trees.
//!
//! The 26.3 `TreeGrower` holds three weighted lists (plain trees, 2x2 mega trees, trees used
//! when flowers are near) and a `shortestTreeType`. Picking the tree, finding the 2x2 and
//! putting the saplings back on failure follow vanilla; the tree itself is placed through
//! [`crate::features`], on the spot in the same world and with the same `level.random`.

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::tags::block_tags;

use crate::{
    features,
    random::LegacyRandom,
    state::BlockState,
    world::{UPDATE_CLIENTS, UPDATE_NONE, UPDATE_SKIP_ALL_SIDEEFFECTS, World},
};

/// `removeSapling` 的标志 818：只发给客户端，不连锁、不掉落、不跑 `onPlace`。
///
/// `removeSapling`'s flags 818: clients only, no chain, no drops, no `onPlace`.
const REMOVE_SAPLING_FLAGS: u32 = UPDATE_SKIP_ALL_SIDEEFFECTS | UPDATE_CLIENTS;
/// `resetSaplings` 的标志 260，也就是 `UPDATE_NONE`：客户端还没看到树苗被拿走。
///
/// `resetSaplings`' flags 260, i.e. `UPDATE_NONE`.
const RESET_SAPLING_FLAGS: u32 = UPDATE_NONE;

/// 一张 `WeightedList<ResourceKey<Feature>>`：地物名和权重，按官方的顺序。
///
/// One `WeightedList<ResourceKey<Feature>>`: feature names and weights in vanilla order.
type Weighted = &'static [(&'static str, i32)];

/// 官方的一个 `TreeGrower` 常量。
///
/// One of vanilla's `TreeGrower` constants.
pub(super) struct TreeGrower {
    trees: Weighted,
    mega_trees: Weighted,
    flower_trees: Weighted,
    shortest_tree: Option<&'static str>,
}

const OAK: TreeGrower = TreeGrower {
    trees: &[("minecraft:oak", 9), ("minecraft:fancy_oak", 1)],
    mega_trees: &[],
    flower_trees: &[
        ("minecraft:oak_bees_005", 9),
        ("minecraft:fancy_oak_bees_005", 1),
    ],
    shortest_tree: Some("minecraft:oak"),
};
const SPRUCE: TreeGrower = TreeGrower {
    trees: &[("minecraft:spruce", 1)],
    mega_trees: &[("minecraft:mega_spruce", 1), ("minecraft:mega_pine", 1)],
    flower_trees: &[],
    shortest_tree: Some("minecraft:spruce"),
};
const MANGROVE: TreeGrower = TreeGrower {
    trees: &[("minecraft:mangrove", 15), ("minecraft:tall_mangrove", 85)],
    mega_trees: &[],
    flower_trees: &[],
    shortest_tree: Some("minecraft:mangrove"),
};
/// `TreeGrower.AZALEA`，杜鹃和开花杜鹃共用。
///
/// `TreeGrower.AZALEA`, shared by azalea and flowering azalea.
pub(super) const AZALEA: TreeGrower = TreeGrower {
    trees: &[("minecraft:azalea_tree", 1)],
    mega_trees: &[],
    flower_trees: &[],
    shortest_tree: Some("minecraft:azalea_tree"),
};
const BIRCH: TreeGrower = TreeGrower {
    trees: &[("minecraft:birch", 1)],
    mega_trees: &[],
    flower_trees: &[("minecraft:birch_bees_005", 1)],
    shortest_tree: Some("minecraft:birch"),
};
const JUNGLE: TreeGrower = TreeGrower {
    trees: &[("minecraft:jungle_tree_no_vine", 1)],
    mega_trees: &[("minecraft:mega_jungle_tree", 1)],
    flower_trees: &[],
    shortest_tree: Some("minecraft:jungle_tree_no_vine"),
};
const ACACIA: TreeGrower = TreeGrower {
    trees: &[("minecraft:acacia", 1)],
    mega_trees: &[],
    flower_trees: &[],
    shortest_tree: Some("minecraft:acacia"),
};
const CHERRY: TreeGrower = TreeGrower {
    trees: &[("minecraft:cherry", 1)],
    mega_trees: &[],
    flower_trees: &[("minecraft:cherry_bees_005", 1)],
    shortest_tree: Some("minecraft:cherry"),
};
const DARK_OAK: TreeGrower = TreeGrower {
    trees: &[],
    mega_trees: &[("minecraft:dark_oak", 1)],
    flower_trees: &[],
    shortest_tree: None,
};
const PALE_OAK: TreeGrower = TreeGrower {
    trees: &[],
    mega_trees: &[("minecraft:pale_oak_bonemeal", 1)],
    flower_trees: &[],
    shortest_tree: None,
};
const POPLAR: TreeGrower = TreeGrower {
    trees: &[
        ("minecraft:red_poplar", 1),
        ("minecraft:orange_poplar", 1),
        ("minecraft:yellow_poplar", 1),
    ],
    mega_trees: &[],
    flower_trees: &[],
    shortest_tree: Some("minecraft:red_poplar"),
};

/// `SaplingBlock.treeGrower`：`Blocks` 里每种树苗构造时传进去的那个。
///
/// `SaplingBlock.treeGrower`: the grower each sapling is constructed with in `Blocks`.
pub(super) fn of(state: BlockState) -> Option<&'static TreeGrower> {
    Some(match state.block().name {
        "minecraft:oak_sapling" => &OAK,
        "minecraft:spruce_sapling" => &SPRUCE,
        "minecraft:birch_sapling" => &BIRCH,
        "minecraft:jungle_sapling" => &JUNGLE,
        "minecraft:acacia_sapling" => &ACACIA,
        "minecraft:cherry_sapling" => &CHERRY,
        "minecraft:dark_oak_sapling" => &DARK_OAK,
        "minecraft:pale_oak_sapling" => &PALE_OAK,
        "minecraft:poplar_sapling" => &POPLAR,
        "minecraft:mangrove_propagule" => &MANGROVE,
        _ => return None,
    })
}

/// `WeightedList.getRandom(random).orElse(null)`：空表不取数，否则 `nextInt(totalWeight)`，
/// 从前往后减权重，第一个减到负数的就是。
///
/// `WeightedList.getRandom(random).orElse(null)`: an empty list draws nothing; otherwise
/// `nextInt(totalWeight)`, subtracting weights in order until the value goes negative.
fn pick(list: Weighted, random: &LegacyRandom) -> Option<&'static str> {
    let total: i32 = list.iter().map(|&(_, weight)| weight).sum();
    if total == 0 {
        return None;
    }
    let mut selection = random.next_int(total);
    for &(feature, weight) in list {
        selection -= weight;
        if selection < 0 {
            return Some(feature);
        }
    }
    None
}

/// `TreeGrower.TwoByTwoSaplingPos`：2×2 左下角相对树苗的偏移和四格原来的状态。
///
/// `TreeGrower.TwoByTwoSaplingPos`: the offset of the 2x2's corner from the sapling and the
/// four cells' original states.
struct TwoByTwo {
    dx: i32,
    dz: i32,
    cells: [(BlockState, BlockPos); 4],
}

impl TreeGrower {
    /// `getConfiguredFeature(random, hasFlowers)`。
    fn feature(&self, random: &LegacyRandom, flowers: bool) -> Option<&'static str> {
        if flowers && !self.flower_trees.is_empty() {
            pick(self.flower_trees, random)
        } else {
            pick(self.trees, random)
        }
    }

    /// `getConfiguredMegaFeature(random)`。
    fn mega_feature(&self, random: &LegacyRandom) -> Option<&'static str> {
        pick(self.mega_trees, random)
    }

    /// `TreeGrower.getMinimumHeight(level)`：`shortestTreeType` 是树时它的树干基础高度。
    ///
    /// `TreeGrower.getMinimumHeight(level)`: the trunk base height of `shortestTreeType`
    /// when it is a tree.
    pub(super) fn minimum_height(&self) -> Option<i32> {
        let feature = self.shortest_tree?;
        features::feature_placer()?.tree_base_height(feature)
    }

    /// `TreeGrower.canGrow(level, pos, state)`：取两次 `level.random`，只有 2×2 才长的树种
    /// 还要找到 2×2。
    ///
    /// `TreeGrower.canGrow(level, pos, state)`: two draws from `level.random`; growers with
    /// only mega trees also need a 2x2.
    pub(super) fn can_grow(&self, world: &World, pos: BlockPos, state: BlockState) -> bool {
        let flowers = has_flowers(world, pos);
        let tree = self.feature(world.random(), flowers);
        let mega = self.mega_feature(world.random());
        if tree.is_none() && mega.is_some() {
            find_two_by_two(world, state, pos).is_some()
        } else {
            true
        }
    }

    /// `TreeGrower.growTree(level, generator, pos, state, random)`，`random` 就是 `level.random`。
    ///
    /// `TreeGrower.growTree(level, generator, pos, state, random)` with `random` being
    /// `level.random`.
    ///
    /// 长成的树交给世界方块事件（[`World::grow_structure`]），拒绝时树苗回到原处。
    /// The grown tree goes to the world block event; a veto puts the saplings back.
    pub(super) fn grow_tree(&self, world: &mut World, pos: BlockPos, state: BlockState) -> bool {
        world.grow_structure(pos, state, |world| self.place_tree(world, pos, state))
    }

    fn place_tree(&self, world: &mut World, pos: BlockPos, state: BlockState) -> bool {
        if let Some(mega) = self.mega_feature(world.random())
            && features::has_feature(mega)
            && let Some(square) = find_two_by_two(world, state, pos)
        {
            for &(_, cell) in &square.cells {
                remove_sapling(world, cell);
            }
            if features::place_feature(world, mega, pos.offset(square.dx, 0, square.dz)) {
                return true;
            }
            reset_saplings(world, &square.cells);
            return false;
        }
        let flowers = has_flowers(world, pos);
        let Some(tree) = self.feature(world.random(), flowers) else {
            return false;
        };
        if !features::has_feature(tree) {
            return false;
        }
        remove_sapling(world, pos);
        if features::place_feature(world, tree, pos) {
            return true;
        }
        reset_saplings(world, &[(state, pos)]);
        false
    }
}

/// `hasFlowers`：树苗下一层到上一层、水平 5×5 里有 `#flowers`。
///
/// `hasFlowers`: a `#flowers` block within 5x5 horizontally, one layer below to one above.
fn has_flowers(world: &World, pos: BlockPos) -> bool {
    (-2..=2).any(|dx| {
        (-1..=1).any(|dy| {
            (-2..=2).any(|dz| {
                world
                    .block_state(pos.offset(dx, dy, dz))
                    .is_tagged(block_tags::FLOWERS)
            })
        })
    })
}

/// `findTwoByTwoSaplingPos`：偏移 x 从 0 到 -1、z 从 0 到 -1，四格都是同一种方块的第一个。
///
/// `findTwoByTwoSaplingPos`: offsets x from 0 to -1 and z from 0 to -1; the first square
/// whose four cells are all this block.
fn find_two_by_two(world: &World, state: BlockState, pos: BlockPos) -> Option<TwoByTwo> {
    for dx in [0, -1] {
        for dz in [0, -1] {
            let cells = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, z)| {
                let cell = pos.offset(dx + x, 0, dz + z);
                (world.block_state(cell), cell)
            });
            if cells.iter().all(|(cell, _)| cell.is_same_block(state)) {
                return Some(TwoByTwo { dx, dz, cells });
            }
        }
    }
    None
}

/// `removeSapling`：换成这一格的流体方块（泡在水里的胎生苗留下水）。
///
/// `removeSapling`: replace with the cell's fluid block (a waterlogged propagule leaves water).
fn remove_sapling(world: &mut World, pos: BlockPos) {
    let fluid = world.fluid_state(pos).legacy_block();
    world.set_block(pos, fluid, REMOVE_SAPLING_FLAGS);
}

/// `resetSaplings`：树没长成，把原来的状态写回去。
///
/// `resetSaplings`: the tree failed, so write the original states back.
fn reset_saplings(world: &mut World, cells: &[(BlockState, BlockPos)]) {
    for &(state, pos) in cells {
        world.set_block(pos, state, RESET_SAPLING_FLAGS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_pick_subtracts_in_order() {
        // `nextInt(10)` 落在 0..9 是橡树，9 是大橡树。
        // `nextInt(10)` in 0..9 picks oak, 9 picks fancy oak.
        let random = LegacyRandom::new(0);
        let expected = {
            let copy = LegacyRandom::new(0);
            if copy.next_int(10) < 9 {
                "minecraft:oak"
            } else {
                "minecraft:fancy_oak"
            }
        };
        assert_eq!(pick(OAK.trees, &random), Some(expected));
    }

    #[test]
    fn empty_list_draws_nothing() {
        let random = LegacyRandom::new(5);
        let before = random.seed();
        assert_eq!(pick(DARK_OAK.trees, &random), None);
        assert_eq!(random.seed(), before);
    }
}
