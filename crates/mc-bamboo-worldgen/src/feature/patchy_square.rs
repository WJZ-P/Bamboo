//! `ProjectedRandomPatchySquare`（`projected_random_patchy_square`）：玄武岩柱顶上那片
//! 「往下投影」的碎块，`basalt_pillar` 的 `cap_feature` 里用它。
//!
//! 官方 `place`：`size` 采样一次，在 `origin ± size` 的方形里逐格（x 外 z 内），
//! `nextInt(size² + 1) < size² + 1 - |x|·|z|` 才放（越靠角越少）；放之前沿
//! `project_through` 往下走，最多 `max_projection_height` 步，然后
//! `block.getOptionalState` 有值就 `setBlock(pos, state, 2)`。
//!
//! `ProjectedRandomPatchySquare` (`projected_random_patchy_square`): the patch projected
//! downward at the top of basalt pillars, used by `basalt_pillar`'s `cap_feature`.
//! `size` is sampled once; each cell of the `origin ± size` square (x outer, z inner)
//! is kept when `nextInt(size² + 1) < size² + 1 - |x|·|z|`, walks down through
//! `project_through` at most `max_projection_height` steps, and gets
//! `block.getOptionalState` via `setBlock(pos, state, 2)` when present.

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    block_predicate::BlockPredicate, provider::IntProvider, state_provider::StateProvider,
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// 已解析的 `ProjectedRandomPatchySquare`。
///
/// A parsed `ProjectedRandomPatchySquare`.
pub struct ProjectedRandomPatchySquare {
    block: StateProvider,
    project_through: BlockPredicate,
    size: IntProvider,
    max_projection_height: i32,
}

impl ProjectedRandomPatchySquare {
    pub fn parse<'a>(
        config: &'a Value,
        lookup: &dyn Fn(&str) -> Option<&'a Value>,
    ) -> Option<Self> {
        let object = config.as_object()?;
        let block = StateProvider::parse_with(object.get("block")?, lookup)?;
        let project_through = BlockPredicate::parse(object.get("project_through")?);
        if !block.supported() || !project_through.is_supported() {
            return None;
        }
        Some(Self {
            block,
            project_through,
            size: IntProvider::parse(object.get("size")?).ok()?,
            max_projection_height: object.get("max_projection_height")?.as_i64()? as i32,
        })
    }

    /// 官方 `place`，恒返回 true。
    ///
    /// Vanilla `place`; always returns true.
    pub fn place(
        &self,
        world: &mut FeatureWorld<'_>,
        random: &WorldgenRandom,
        origin: Pos,
    ) -> bool {
        let size = self.size.sample(random);
        let total = size * size + 1;
        for x in -size..=size {
            for z in -size..=size {
                let corner = x.abs() * z.abs();
                if random.next_int(total) >= total - corner {
                    continue;
                }
                let mut pos = (origin.0 + x, origin.1, origin.2 + z);
                let mut remaining = self.max_projection_height;
                while self.project_through.test(world, (pos.0, pos.1 - 1, pos.2)) {
                    pos.1 -= 1;
                    remaining -= 1;
                    if remaining <= 0 {
                        break;
                    }
                }
                if let Some(state) = self.block.get_optional_state(world, random, pos) {
                    world.set_block_with_heightmaps(pos.0, pos.1, pos.2, state);
                }
            }
        }
        true
    }
}
