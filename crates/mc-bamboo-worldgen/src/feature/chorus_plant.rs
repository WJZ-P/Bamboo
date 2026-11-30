//! `ChorusPlantFeature`（`chorus_plant`）：末地高地上的紫颂植株。
//!
//! 官方 `place`：本格是空气、下面在 `supports_chorus_plant` 里时调
//! `ChorusFlowerBlock.generatePlant(level, origin, random, 8)`，否则返回 false。
//! `generatePlant` 先在 origin 放一节紫颂枝（`getStateWithConnections` 按六个邻居定连接），
//! 再 `growTreeRecursive`：往上长 `nextInt(4) + 1` 节（根上再多一节），每节要求四周
//! 水平邻居都是空气；深度小于 4 时分 `nextInt(4)` 个叉（根上再多一个），叉的方向是
//! `Direction.Plane.HORIZONTAL.getRandomDirection`，离根水平距离要小于 8、目标格和下面
//! 都空、除来路外三面都空；一个叉都没长出来就在顶上放一朵 `age=5` 的紫颂花。
//! 写都是 `setBlock(pos, state, 2)`。
//!
//! `ChorusPlantFeature` (`chorus_plant`): chorus plants on the end highlands. When the
//! origin is air over a `supports_chorus_plant` block, vanilla calls
//! `ChorusFlowerBlock.generatePlant(level, origin, random, 8)`; otherwise it returns
//! false. `generatePlant` places one stem (connections from the six neighbours via
//! `getStateWithConnections`) and runs `growTreeRecursive`: grow `nextInt(4) + 1` stems
//! up (one more at the root), each needing four empty horizontal neighbours; below depth
//! 4, try `nextInt(4)` branches (one more at the root) in a
//! `Direction.Plane.HORIZONTAL.getRandomDirection` direction, within 8 blocks of the
//! root, with the target and the cell below empty and the three other sides empty; with
//! no branch grown, cap the top with an `age=5` chorus flower. All writes are
//! `setBlock(pos, state, 2)`.

use mc_bamboo_data::{block_by_name, block_id_of_state, block_tag};

use crate::random::WorldgenRandom;

use super::{state::with_property, world::FeatureWorld};

type Pos = (i32, i32, i32);

/// `Direction.Plane.HORIZONTAL.faces`：北、东、南、西。
const HORIZONTAL: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

/// 官方 `ChorusPlantFeature.place`。
///
/// Vanilla `ChorusPlantFeature.place`.
pub fn place(world: &mut FeatureWorld<'_>, random: &WorldgenRandom, origin: Pos) -> bool {
    if !world.is_air(origin.0, origin.1, origin.2) {
        return false;
    }
    let below = world.get_block(origin.0, origin.1 - 1, origin.2);
    if !in_supports_chorus_plant(below) {
        return false;
    }
    generate_plant(world, random, origin, 8);
    true
}

/// `ChorusFlowerBlock.generatePlant`。
fn generate_plant(world: &mut FeatureWorld<'_>, random: &WorldgenRandom, origin: Pos, spread: i32) {
    set_plant(world, origin);
    grow_tree_recursive(world, random, origin, origin, spread, 0);
}

/// `ChorusFlowerBlock.growTreeRecursive`。
fn grow_tree_recursive(
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    pos: Pos,
    root: Pos,
    spread: i32,
    depth: i32,
) {
    let mut height = random.next_int(4) + 1;
    if depth == 0 {
        height += 1;
    }
    for i in 0..height {
        let stem = (pos.0, pos.1 + i + 1, pos.2);
        if !all_neighbors_empty(world, stem, None) {
            return;
        }
        set_plant(world, stem);
        set_plant(world, (stem.0, stem.1 - 1, stem.2));
    }
    let top = (pos.0, pos.1 + height, pos.2);
    let mut placed = false;
    if depth < 4 {
        let mut branches = random.next_int(4);
        if depth == 0 {
            branches += 1;
        }
        for _ in 0..branches {
            let direction = random.next_int(4) as usize;
            let (dx, dz) = HORIZONTAL[direction];
            let target = (top.0 + dx, top.1, top.2 + dz);
            if (target.0 - root.0).abs() < spread
                && (target.2 - root.2).abs() < spread
                && world.is_air(target.0, target.1, target.2)
                && world.is_air(target.0, target.1 - 1, target.2)
                && all_neighbors_empty(world, target, Some((-dx, -dz)))
            {
                placed = true;
                set_plant(world, target);
                set_plant(world, (target.0 - dx, target.1, target.2 - dz));
                grow_tree_recursive(world, random, target, root, spread, depth + 1);
            }
        }
    }
    if !placed {
        let flower =
            block_by_name("minecraft:chorus_flower").map_or(0, |block| block.default_state);
        let flower = with_property(flower, "age", "5").unwrap_or(flower);
        world.set_block_with_heightmaps(top.0, top.1, top.2, flower);
    }
}

/// `allNeighborsEmpty(level, pos, ignore)`：四个水平邻居（跳过 `ignore`）都是空气。
fn all_neighbors_empty(world: &FeatureWorld<'_>, pos: Pos, ignore: Option<(i32, i32)>) -> bool {
    HORIZONTAL
        .iter()
        .all(|&(dx, dz)| Some((dx, dz)) == ignore || world.is_air(pos.0 + dx, pos.1, pos.2 + dz))
}

/// `setBlock(pos, ChorusPlantBlock.getStateWithConnections(level, pos, CHORUS_PLANT), 2)`。
fn set_plant(world: &mut FeatureWorld<'_>, pos: Pos) {
    let plant = block_by_name("minecraft:chorus_plant").map_or(0, |block| block.default_state);
    let plant_id = block_id_of_state(plant);
    let flower_id = block_by_name("minecraft:chorus_flower")
        .and_then(|block| block_id_of_state(block.default_state));
    let connects = |state: u32| {
        let id = block_id_of_state(state);
        id == plant_id || id == flower_id
    };
    let below = world.get_block(pos.0, pos.1 - 1, pos.2);
    let mut state = plant;
    let flag = |value: bool| if value { "true" } else { "false" };
    for (name, value) in [
        ("down", connects(below) || in_supports_chorus_plant(below)),
        ("up", connects(world.get_block(pos.0, pos.1 + 1, pos.2))),
        ("north", connects(world.get_block(pos.0, pos.1, pos.2 - 1))),
        ("east", connects(world.get_block(pos.0 + 1, pos.1, pos.2))),
        ("south", connects(world.get_block(pos.0, pos.1, pos.2 + 1))),
        ("west", connects(world.get_block(pos.0 - 1, pos.1, pos.2))),
    ] {
        state = with_property(state, name, flag(value)).unwrap_or(state);
    }
    world.set_block_with_heightmaps(pos.0, pos.1, pos.2, state);
}

/// 方块在 `supports_chorus_plant` 标签里。
fn in_supports_chorus_plant(state: u32) -> bool {
    let id = block_id_of_state(state).map_or(-1, |id| id as i32);
    block_tag("minecraft:supports_chorus_plant").is_some_and(|ids| ids.contains(&id))
}
