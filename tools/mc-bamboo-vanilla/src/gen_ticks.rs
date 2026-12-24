//! 生成期计划刻的对拍：`ProtoChunk` 的 `getBlockTicks()` / `getFluidTicks()`。
//!
//! 游戏交出结果时会丢掉一定没有动作的刻，也不排树叶的刻（见
//! `mc_bamboo_worldgen::feature::ticks`）。对拍分两步：先打开 `set_keep_idle_ticks`
//! 拿到完整清单，和官方逐条、按先后比；再把 `is_idle` 判为没有动作的每一条在最终方块上
//! 真的执行一遍，写了方块或者又排了刻就报错。湖给挖空的格子排的洞穴空气刻执行起来什么也
//! 不做，两边都不算。
//!
//! The oracle for generation ticks, a `ProtoChunk`'s `getBlockTicks()` / `getFluidTicks()`.
//! The game drops ticks that cannot do anything and schedules none for leaves (see
//! `mc_bamboo_worldgen::feature::ticks`), so this works in two steps: with
//! `set_keep_idle_ticks` on, compare the full list with vanilla's entry by entry in order;
//! then really run every tick `is_idle` calls idle on the final blocks and fail if it writes
//! a block or schedules anything. The cave-air ticks a lake schedules on its carved cells do
//! nothing and are left out on both sides.

use mc_bamboo_blocks::BlockState;
use mc_bamboo_data::{BlockAncestor, blocks::BLOCKS, registries::fluid};
use mc_bamboo_worldgen::feature::{
    ChunkBlocks,
    shape_update::{BlockAccess, run_tick},
    ticks::{GeneratedTick, TickKind, is_idle},
};
use mc_bamboo_worldgen::structure::state_transform::property_of;
use serde_json::Value;

/// 比过的条数，按种类分开。
///
/// How many ticks were compared, by kind.
#[derive(Debug, Default)]
pub(crate) struct TickStats {
    pub fluids: u64,
    pub leaves: u64,
    pub blocks: u64,
    /// 官方湖的空气刻，不比。
    /// Vanilla's lake air ticks, not compared.
    pub air: u64,
    /// 游戏真的留下的刻（流体、方块）。
    /// Ticks the game keeps (fluids, blocks).
    pub kept: (u64, u64),
    /// 丢掉的刻里真的执行过、确认没有动作的。
    /// Dropped ticks that were run and confirmed to do nothing.
    pub idle: u64,
    /// 不排的树叶刻里，执行后 `distance` 会变的条数，和其中从 7 变来的、变成 7 的条数
    /// （只有 7 会让树叶腐烂）。
    /// Of the leaf ticks left out, how many would change `distance`, and how many of those go
    /// from 7 and to 7, the only value that makes leaves decay.
    pub leaf_changes: (u64, u64, u64),
}

impl std::fmt::Display for TickStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} fluid / {} block / {} leaf generation ticks ({} air skipped), game keeps {} fluid \
             / {} block, {} idle ones run, {} leaf ticks would change distance ({} from 7, {} to 7)",
            self.fluids,
            self.blocks,
            self.leaves,
            self.air,
            self.kept.0,
            self.kept.1,
            self.idle,
            self.leaf_changes.0,
            self.leaf_changes.1,
            self.leaf_changes.2,
        )
    }
}

type Tick = (String, (i32, i32, i32));

fn official_ticks(value: Option<&Value>) -> Result<Vec<Tick>, String> {
    value
        .and_then(Value::as_array)
        .ok_or("chunk has no ticks")?
        .iter()
        .map(|row| {
            let at = |index: usize| {
                row.get(index)
                    .and_then(Value::as_i64)
                    .map(|v| v as i32)
                    .ok_or("bad tick position")
            };
            let name = row.get(0).and_then(Value::as_str).ok_or("bad tick name")?;
            Ok((name.to_owned(), (at(1)?, at(2)?, at(3)?)))
        })
        .collect::<Result<_, &str>>()
        .map_err(str::to_owned)
}

fn describe(tick: &GeneratedTick) -> Tick {
    let name = match tick.kind {
        TickKind::Block(block) => BLOCKS[block as usize].name,
        TickKind::Fluid(id) => fluid::name_of(id).unwrap_or("?"),
    };
    (name.to_owned(), tick.pos)
}

/// 比一个区块的计划刻，返回不一致的说明。`game` 是 3×3 的完整清单。
///
/// Compare one chunk's ticks and return the mismatches; `game` is the full list of the 3×3.
pub(crate) fn compare_chunk(
    stats: &mut TickStats,
    label: &str,
    (x, z): (i32, i32),
    chunk: &Value,
    game: &[GeneratedTick],
) -> Result<Vec<String>, String> {
    let mut mismatches = Vec::new();
    for (key, fluid) in [("fluidTicks", true), ("blockTicks", false)] {
        let mut want = official_ticks(chunk.get(key))?;
        let before = want.len();
        want.retain(|(name, _)| !matches!(name.as_str(), "minecraft:air" | "minecraft:cave_air"));
        stats.air += (before - want.len()) as u64;
        let have: Vec<Tick> = game
            .iter()
            .filter(|tick| matches!(tick.kind, TickKind::Fluid(_)) == fluid)
            .filter(|tick| (tick.pos.0 >> 4, tick.pos.2 >> 4) == (x, z))
            .map(describe)
            .collect();
        for (name, _) in &want {
            if fluid {
                stats.fluids += 1;
            } else if name.ends_with("leaves") {
                stats.leaves += 1;
            } else {
                stats.blocks += 1;
            }
        }
        if want == have {
            continue;
        }
        let first = want
            .iter()
            .zip(&have)
            .position(|(a, b)| a != b)
            .unwrap_or(want.len().min(have.len()));
        let missing: Vec<_> = want.iter().filter(|t| !have.contains(t)).take(6).collect();
        let extra: Vec<_> = have.iter().filter(|t| !want.contains(t)).take(6).collect();
        mismatches.push(format!(
            "{key} {label} ({x},{z}): official {} vs game {}, first diff at {first}: {:?} vs \
             {:?}; missing {missing:?}, extra {extra:?}",
            want.len(),
            have.len(),
            want.get(first),
            have.get(first),
        ));
    }
    Ok(mismatches)
}

/// 3×3 区块的方块，给 [`run_tick`] 执行用。
///
/// The blocks of a 3×3 of chunks for [`run_tick`].
#[derive(Clone)]
struct Area {
    blocks: Vec<ChunkBlocks>,
    west: i32,
    north: i32,
    min_y: i32,
}

impl Area {
    fn cell(&self, x: i32, y: i32, z: i32) -> Option<(usize, usize, usize)> {
        let (dx, dz) = ((x >> 4) - self.west, (z >> 4) - self.north);
        if !(0..3).contains(&dx) || !(0..3).contains(&dz) || y < self.min_y {
            return None;
        }
        let layer = (y - self.min_y) as usize;
        let chunk = (dz * 3 + dx) as usize;
        (layer < self.blocks[chunk].len()).then_some((
            chunk,
            layer,
            ((x & 15) * 16 + (z & 15)) as usize,
        ))
    }
}

impl BlockAccess for Area {
    fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
        self.cell(x, y, z)
            .map_or(mc_bamboo_data::blocks::AIR, |(chunk, layer, cell)| {
                u32::from(self.blocks[chunk][layer][cell])
            })
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        let Some((chunk, layer, cell)) = self.cell(x, y, z) else {
            return false;
        };
        let state = mc_bamboo_data::state_cell(state);
        let old = std::mem::replace(&mut self.blocks[chunk][layer][cell], state);
        old != state
    }

    fn min_y(&self) -> i32 {
        self.min_y
    }

    fn max_y(&self) -> i32 {
        self.min_y + self.blocks[0].len() as i32 - 1
    }
}

/// 把判为没有动作的刻在最终方块上真的执行一遍，返回不一致；顺带数不排的树叶刻的影响。
///
/// Really run the ticks judged idle on the final blocks and return the mismatches; also count
/// what the leaf ticks left out would have done.
pub(crate) fn check_idle(
    stats: &mut TickStats,
    label: &str,
    (center_x, center_z): (i32, i32),
    min_y: i32,
    blocks: &[ChunkBlocks; 9],
    ticks: &[GeneratedTick],
) -> Vec<String> {
    let mut area = Area {
        blocks: blocks.to_vec(),
        west: center_x - 1,
        north: center_z - 1,
        min_y,
    };
    let mut leaves = area.clone();
    let mut mismatches = Vec::new();
    for tick in ticks {
        let (x, y, z) = tick.pos;
        let state = BlockState(area.get_block(x, y, z));
        if let TickKind::Block(block) = tick.kind
            && BLOCKS[block as usize].name.ends_with("leaves")
        {
            let before = leaves.get_block(x, y, z);
            if BlockState(before).is_a(BlockAncestor::LeavesBlock)
                && run_tick(&mut leaves, *tick) > 0
            {
                stats.leaf_changes.0 += 1;
                let decays = |state| property_of(state, "distance") == Some("7");
                stats.leaf_changes.1 += u64::from(decays(before));
                stats.leaf_changes.2 += u64::from(decays(leaves.get_block(x, y, z)));
            }
            continue;
        }
        if is_idle(tick, |x, y, z| area.get_block(x, y, z)) {
            stats.idle += 1;
            let changes = run_tick(&mut area, *tick);
            if changes != 0 {
                mismatches.push(format!(
                    "idle tick {label} {:?} at {} made {changes} changes",
                    describe(tick),
                    state.block().name,
                ));
            }
        } else if matches!(tick.kind, TickKind::Fluid(_)) {
            stats.kept.0 += 1;
        } else {
            stats.kept.1 += 1;
        }
    }
    mismatches
}
