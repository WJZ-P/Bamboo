//! `RandomNeighborSpreadFeature`：下界的荧石簇和垂泪藤的疣块。
//!
//! 官方 `place`：先无条件在 `origin` 放一格 `block`，再取 `attempts` 次随机偏移
//! （x、y、z 依次采样 `xz_offset`、`y_offset`、`xz_offset`）；偏移点过了 `can_replace`、
//! 且六个邻居里**恰好一个**在 `accepted_neighbors` 里，就在那里也放一格。写都是
//! `setBlock(pos, state, 2)`。
//!
//! `RandomNeighborSpreadFeature`: the nether's glowstone clusters and the wart blocks
//! of weeping vines. Vanilla `place` puts `block` at `origin` unconditionally, then
//! tries `attempts` random offsets (x, y, z sampled from `xz_offset`, `y_offset`,
//! `xz_offset` in that order); an offset passing `can_replace` with **exactly one** of
//! its six neighbours in `accepted_neighbors` gets a block too. Every write is
//! `setBlock(pos, state, 2)`.

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    block_predicate::{BlockPredicate, parse_blocks},
    provider::IntProvider,
    state_provider::StateProvider,
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// 已解析的 `RandomNeighborSpreadFeature`。
///
/// A parsed `RandomNeighborSpreadFeature`.
pub struct RandomNeighborSpreadFeature {
    block: StateProvider,
    accepted_neighbors: Vec<i32>,
    can_replace: BlockPredicate,
    attempts: IntProvider,
    xz_offset: IntProvider,
    y_offset: IntProvider,
}

impl RandomNeighborSpreadFeature {
    /// 解析配置；嵌套的 provider / 谓词未移植时返回 `None`。
    ///
    /// Parse the config; `None` when a nested provider or predicate is unported.
    pub fn parse<'a>(
        config: &'a Value,
        lookup: &dyn Fn(&str) -> Option<&'a Value>,
    ) -> Option<Self> {
        let object = config.as_object()?;
        let block = StateProvider::parse_with(object.get("block")?, lookup)?;
        let can_replace = BlockPredicate::parse(object.get("can_replace")?);
        if !block.supported() || !can_replace.is_supported() {
            return None;
        }
        Some(Self {
            block,
            accepted_neighbors: parse_blocks(object.get("accepted_neighbors"))?,
            can_replace,
            attempts: IntProvider::parse(object.get("attempts")?).ok()?,
            xz_offset: IntProvider::parse(object.get("xz_offset")?).ok()?,
            y_offset: IntProvider::parse(object.get("y_offset")?).ok()?,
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
        if let Some(state) = self.block.get_optional_state(world, random, origin) {
            world.set_block_with_heightmaps(origin.0, origin.1, origin.2, state);
        }
        let attempts = self.attempts.sample(random);
        for _ in 0..attempts {
            let dx = self.xz_offset.sample(random);
            let dy = self.y_offset.sample(random);
            let dz = self.xz_offset.sample(random);
            let pos = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
            if !self.can_replace.test(world, pos) {
                continue;
            }
            // `Direction.values()` 的顺序；数到第二个就停，结果只看「恰好一个」。
            // `Direction.values()` order; stop at the second hit, only "exactly one" matters.
            let mut count = 0;
            for (nx, ny, nz) in [
                (0, -1, 0),
                (0, 1, 0),
                (0, 0, -1),
                (0, 0, 1),
                (-1, 0, 0),
                (1, 0, 0),
            ] {
                let neighbour = world.get_block(pos.0 + nx, pos.1 + ny, pos.2 + nz);
                let id = mc_bamboo_data::block_id_of_state(neighbour).map_or(-1, |id| id as i32);
                if self.accepted_neighbors.contains(&id) {
                    count += 1;
                }
                if count > 1 {
                    break;
                }
            }
            if count == 1
                && let Some(state) = self.block.get_optional_state(world, random, pos)
            {
                world.set_block_with_heightmaps(pos.0, pos.1, pos.2, state);
            }
        }
        true
    }
}
