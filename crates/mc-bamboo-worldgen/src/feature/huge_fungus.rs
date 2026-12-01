//! `HugeFungusFeature`（`huge_fungus`）：绯红 / 诡异森林里的巨型菌。
//!
//! 官方 `place`：下面那格必须是 `valid_base_block`；高度 `Mth.nextInt(4, 13)`，
//! `nextInt(12) == 0` 时翻倍；没种下（`planted == false`）时顶端到不了
//! `generator.getGenDepth()` 就放弃。`nextFloat() < 0.06` 是粗壮的 3×3 菌柄。
//! 先把 `origin` 设成空气（`flags = 260`），再放菌柄和菌盖。
//!
//! 菌盖按层从下到上，半径 1 或 2（`y < height - nextInt(3)` 时是 2），菌盖高于 8 时
//! 下四层是 3，粗壮的再加 1。每格先看能不能替换（`canBeReplaced`，菌盖不看配置里的
//! `replaceable_blocks`），再按位置放疣块、菌光体，疣块下面偶尔挂一串垂泪藤。
//!
//! 种下的（`planted`，菌用骨粉长的 `*_fungus_planted`）不查世界高度、不会粗壮；菌柄和
//! 菌盖的每一格在下面不是空气时先 `destroyBlock(pos, true)` 把原来的方块打掉（掉东西），
//! 菌柄用 `setBlockAndUpdate`。
//!
//! `HugeFungusFeature` (`huge_fungus`): the huge fungi of the crimson and warped forests.
//! The block below must be `valid_base_block`; the height is `Mth.nextInt(4, 13)`,
//! doubled when `nextInt(12) == 0`, and an unplanted fungus whose top would reach
//! `generator.getGenDepth()` gives up. `nextFloat() < 0.06` makes a thick 3×3 stem. The
//! origin is set to air (`flags = 260`), then the stem and the hat are placed. The hat
//! goes layer by layer; the radius is 2 when `y < height - nextInt(3)`, else 1, 3 for
//! the bottom four layers of hats taller than 8, plus 1 when thick. Each cell first
//! checks `canBeReplaced` (the hat ignores `replaceable_blocks`), then gets wart blocks
//! or shroomlights by position, sometimes with weeping vines hanging below. A planted
//! fungus (`planted`, the `*_fungus_planted` grown by bone meal) skips the height check
//! and is never thick; every stem and hat cell whose block below is not air first gets
//! `destroyBlock(pos, true)` (with drops), and the stem goes in with `setBlockAndUpdate`.

use serde_json::Value;

use mc_bamboo_data::{block_by_name, block_id_of_state, facts, state_facts};

use crate::random::WorldgenRandom;

use super::{block_predicate::BlockPredicate, state::parse_state, world::FeatureWorld};

type Pos = (i32, i32, i32);

/// `level.setBlock(origin, AIR, 260)`：先把菌拿掉的标志（`UPDATE_INVISIBLE` +
/// `UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`，不通知邻居）。
///
/// `level.setBlock(origin, AIR, 260)`: the flags that clear the fungus first
/// (`UPDATE_INVISIBLE` + `UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`, no neighbour updates).
const ORIGIN_CLEAR_FLAGS: u32 = 260;

/// `placeWeepingVinesColumn` 写垂泪藤的标志：`UPDATE_CLIENTS`。
///
/// The flags `placeWeepingVinesColumn` writes weeping vines with: `UPDATE_CLIENTS`.
const VINE_FLAGS: u32 = 2;

/// 已解析的 `HugeFungusFeature`。
///
/// A parsed `HugeFungusFeature`.
pub struct HugeFungusFeature {
    valid_base: u32,
    stem: u32,
    hat: u32,
    decor: u32,
    replaceable_blocks: BlockPredicate,
    planted: bool,
}

impl HugeFungusFeature {
    pub fn parse(config: &Value) -> Option<Self> {
        let object = config.as_object()?;
        let replaceable_blocks = BlockPredicate::parse(object.get("replaceable_blocks")?);
        if !replaceable_blocks.is_supported() {
            return None;
        }
        Some(Self {
            valid_base: parse_state(object.get("valid_base_block")?).ok()?,
            stem: parse_state(object.get("stem_state")?).ok()?,
            hat: parse_state(object.get("hat_state")?).ok()?,
            decor: parse_state(object.get("decor_state")?).ok()?,
            replaceable_blocks,
            planted: object
                .get("planted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// 官方 `place`。`gen_depth` 是 `ChunkGenerator.getGenDepth()`（噪声设置的高度）。
    ///
    /// Vanilla `place`; `gen_depth` is `ChunkGenerator.getGenDepth()` (the noise height).
    pub fn place(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
        gen_depth: i32,
    ) -> bool {
        let below = world.get_block(origin.0, origin.1 - 1, origin.2);
        if block_id_of_state(below) != block_id_of_state(self.valid_base) {
            return false;
        }
        let mut height = mth_next_int(random, 4, 13);
        if random.next_int(12) == 0 {
            height *= 2;
        }
        if !self.planted && origin.1 + height + 1 >= gen_depth {
            return false;
        }
        let huge = !self.planted && random.next_float() < 0.06;
        world.set_block_flags(
            origin.0,
            origin.1,
            origin.2,
            mc_bamboo_data::blocks::AIR,
            ORIGIN_CLEAR_FLAGS,
        );
        self.place_stem(world, random, origin, height, huge);
        self.place_hat(world, random, origin, height, huge);
        true
    }

    /// `isReplaceable(level, pos, checkConfig)`。
    fn is_replaceable(&self, world: &FeatureWorld<'_>, pos: Pos, check_config: bool) -> bool {
        if state_facts(world.get_block(pos.0, pos.1, pos.2)) & facts::REPLACEABLE != 0 {
            return true;
        }
        check_config && self.replaceable_blocks.test(world, pos)
    }

    /// `planted` 时菌柄 / 菌盖的一格先 `destroyBlock(pos, true)`：下面不是空气才打。
    ///
    /// For a planted fungus, a stem or hat cell first gets `destroyBlock(pos, true)` when
    /// the block below is not air.
    fn clear_planted_cell(&self, world: &mut FeatureWorld<'_>, pos: Pos) {
        if self.planted && !world.is_air(pos.0, pos.1 - 1, pos.2) {
            world.destroy_block(pos.0, pos.1, pos.2);
        }
    }

    /// `placeStem`。种下的菌不会粗壮（`huge` 恒假），角上那次取数也就不会发生。
    ///
    /// `placeStem`. A planted fungus is never thick (`huge` is false), so the corner draw
    /// never happens for it.
    fn place_stem(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
        height: i32,
        huge: bool,
    ) {
        let radius = i32::from(huge);
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let corner = huge && dx.abs() == radius && dz.abs() == radius;
                for dy in 0..height {
                    let pos = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    if !self.is_replaceable(world, pos, true) {
                        continue;
                    }
                    if self.planted {
                        // `setBlockAndUpdate`：标志 3。
                        // `setBlockAndUpdate`: flags 3.
                        self.clear_planted_cell(world, pos);
                        world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.stem);
                    } else if !corner || random.next_float() < 0.1 {
                        world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.stem);
                    }
                }
            }
        }
    }

    /// `placeHat`。
    fn place_hat(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
        height: i32,
        huge: bool,
    ) {
        let wart = block_by_name("minecraft:nether_wart_block").map(|block| block.default_state);
        let is_wart = block_id_of_state(self.hat) == wart.and_then(block_id_of_state);
        let hat_height = (random.next_int(1 + height / 3) + 5).min(height);
        let hat_start = height - hat_height;
        for y in hat_start..=height {
            let mut radius = if y < height - random.next_int(3) {
                2
            } else {
                1
            };
            if hat_height > 8 && y < hat_start + 4 {
                radius = 3;
            }
            if huge {
                radius += 1;
            }
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let edge_x = dx == -radius || dx == radius;
                    let edge_z = dz == -radius || dz == radius;
                    let inside = !edge_x && !edge_z && y != height;
                    let corner = edge_x && edge_z;
                    let low = y < hat_start + 3;
                    let pos = (origin.0 + dx, origin.1 + y, origin.2 + dz);
                    if !self.is_replaceable(world, pos, false) {
                        continue;
                    }
                    self.clear_planted_cell(world, pos);
                    if low {
                        if !inside {
                            self.place_hat_drop_block(world, random, pos, is_wart);
                        }
                    } else if inside {
                        let vines = if is_wart { 0.1 } else { 0.0 };
                        self.place_hat_block(world, random, pos, 0.1, 0.2, vines);
                    } else if corner {
                        let vines = if is_wart { 0.083 } else { 0.0 };
                        self.place_hat_block(world, random, pos, 0.01, 0.7, vines);
                    } else {
                        let vines = if is_wart { 0.07 } else { 0.0 };
                        self.place_hat_block(world, random, pos, 5.0e-4, 0.98, vines);
                    }
                }
            }
        }
    }

    /// `placeHatBlock`。
    fn place_hat_block(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        pos: Pos,
        decor_chance: f32,
        hat_chance: f32,
        vines_chance: f32,
    ) {
        if random.next_float() < decor_chance {
            world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.decor);
        } else if random.next_float() < hat_chance {
            world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.hat);
            if random.next_float() < vines_chance {
                try_place_weeping_vines(world, random, pos);
            }
        }
    }

    /// `placeHatDropBlock`。
    fn place_hat_drop_block(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        pos: Pos,
        is_wart: bool,
    ) {
        let below = world.get_block(pos.0, pos.1 - 1, pos.2);
        if block_id_of_state(below) == block_id_of_state(self.hat) {
            world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.hat);
        } else if f64::from(random.next_float()) < 0.15 {
            world.set_block_with_heightmaps(pos.0, pos.1, pos.2, self.hat);
            if is_wart && random.next_int(11) == 0 {
                try_place_weeping_vines(world, random, pos);
            }
        }
    }
}

/// `tryPlaceWeepingVines`：下面一格是空气时挂 `Mth.nextInt(1, 5)` 格（七分之一翻倍）。
fn try_place_weeping_vines(world: &mut FeatureWorld<'_>, random: &WorldgenRandom, pos: Pos) {
    let start = (pos.0, pos.1 - 1, pos.2);
    if !world.is_air(start.0, start.1, start.2) {
        return;
    }
    let mut length = mth_next_int(random, 1, 5);
    if random.next_int(7) == 0 {
        length *= 2;
    }
    place_weeping_vines_column(world, random, start, length, 23, 25);
}

/// `placeWeepingVinesColumn`：往下逐格，下一格不是空气或到了长度就放藤尖并停下。
fn place_weeping_vines_column(
    world: &mut FeatureWorld<'_>,
    random: &WorldgenRandom,
    start: Pos,
    length: i32,
    min_age: i32,
    max_age: i32,
) {
    let head = block_by_name("minecraft:weeping_vines").map(|block| block.default_state);
    let body = block_by_name("minecraft:weeping_vines_plant").map(|block| block.default_state);
    let (Some(head), Some(body)) = (head, body) else {
        return;
    };
    let mut pos = start;
    for i in 0..=length {
        if world.is_air(pos.0, pos.1, pos.2) {
            if i == length || !world.is_air(pos.0, pos.1 - 1, pos.2) {
                let age = mth_next_int(random, min_age, max_age);
                let state =
                    super::state::with_property(head, "age", &age.to_string()).unwrap_or(head);
                world.set_block_flags(pos.0, pos.1, pos.2, state, VINE_FLAGS);
                break;
            }
            world.set_block_flags(pos.0, pos.1, pos.2, body, VINE_FLAGS);
        }
        pos.1 -= 1;
    }
}

/// `Mth.nextInt(random, min, max)`：含端点，`min >= max` 时不取随机数。
fn mth_next_int(random: &WorldgenRandom, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        random.next_int_between_inclusive(min, max)
    }
}
