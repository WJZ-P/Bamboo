//! `EnderDragonFight.exitPortalPattern`：出口门的基岩骨架，官方 `BlockPattern`。
//!
//! 五层（`aisle`，沿 `forwards`），每层 7 行（沿 `-up`）7 列（沿 `forwards × up`）：前三层只有
//! 中心一格基岩（柱子），第四层是一圈基岩加中心（门所在的那一层），第五层是基岩圆盘。`'#'` 是
//! `BlockInWorld.hasState(forBlock(BEDROCK))`（区块没加载时取不到方块，不匹配），`' '` 什么都行。
//!
//! `find(level, pos)` 照 `BlockPattern.find`：`pos` 到 `pos + (6, 6, 6)` 的每个角（`betweenClosed`，
//! x 最快、z 最慢），六个 `forwards` 乘不在同一根轴上的 `up`（都按 `Direction.values()` 顺序），
//! 第一个全对上的就是结果（[`Match`]：中心是 `getBlock(3, 3, 3)`，重生龙拆门时逐格取
//! `getBlock(i, j, k)`）。
//!
//! The exit portal's bedrock skeleton, vanilla `BlockPattern`: five aisles
//! of 7 × 7, searched like `BlockPattern.find`; the result is the match's
//! `getBlock(3, 3, 3)`.

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;

use super::FightLevel;

/// 图样：`[aisle][row]`，每行 7 个字符。
const PATTERN: [[&[u8; 7]; 7]; 5] = [
    [
        b"       ", b"       ", b"       ", b"   #   ", b"       ", b"       ", b"       ",
    ],
    [
        b"       ", b"       ", b"       ", b"   #   ", b"       ", b"       ", b"       ",
    ],
    [
        b"       ", b"       ", b"       ", b"   #   ", b"       ", b"       ", b"       ",
    ],
    [
        b"  ###  ", b" #   # ", b"#     #", b"#  #  #", b"#     #", b" #   # ", b"  ###  ",
    ],
    [
        b"       ", b"  ###  ", b" ##### ", b" ##### ", b" ##### ", b"  ###  ", b"       ",
    ],
];
/// `getDepth()`：层数。
pub const DEPTH: i32 = 5;
/// `getHeight()`：每层的行数。
pub const HEIGHT: i32 = 7;
/// `getWidth()`：每行的格数。
pub const WIDTH: i32 = 7;

/// `BlockPattern.BlockPatternMatch`：对上的那个角和朝向。
///
/// `BlockPattern.BlockPatternMatch`: the matched corner and orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub front_top_left: BlockPos,
    pub forwards: Direction,
    pub up: Direction,
}

impl Match {
    /// `getBlock(width, height, depth).getPos()`。
    pub fn block(&self, width: i32, height: i32, depth: i32) -> BlockPos {
        translate(
            self.front_top_left,
            self.forwards,
            self.up,
            width,
            height,
            depth,
        )
    }

    /// 出口门中心：`getBlock(3, 3, 3)`。
    ///
    /// The portal centre, `getBlock(3, 3, 3)`.
    pub fn center(&self) -> BlockPos {
        self.block(3, 3, 3)
    }
}

/// `BlockPattern.find(level, pos)`。
///
/// `BlockPattern.find(level, pos)`.
pub fn find(level: &dyn FightLevel, pos: BlockPos) -> Option<Match> {
    let size = WIDTH.max(HEIGHT).max(DEPTH);
    for dz in 0..size {
        for dy in 0..size {
            for dx in 0..size {
                let origin = pos.offset(dx, dy, dz);
                for forwards in Direction::ALL {
                    for up in Direction::ALL {
                        if up == forwards || up == forwards.opposite() {
                            continue;
                        }
                        if matches(level, origin, forwards, up) {
                            return Some(Match {
                                front_top_left: origin,
                                forwards,
                                up,
                            });
                        }
                    }
                }
            }
        }
    }
    None
}

/// `BlockPattern.matches(origin, forwards, up, cache)`：宽、高、深三层循环，`'#'` 都是基岩。
fn matches(level: &dyn FightLevel, origin: BlockPos, forwards: Direction, up: Direction) -> bool {
    for width in 0..WIDTH {
        for height in 0..HEIGHT {
            for depth in 0..DEPTH {
                if PATTERN[depth as usize][height as usize][width as usize] != b'#' {
                    continue;
                }
                let pos = translate(origin, forwards, up, width, height, depth);
                if !level
                    .block_state(pos)
                    .is_some_and(|state| state.is(blocks::BEDROCK))
                {
                    return false;
                }
            }
        }
    }
    true
}

/// `BlockPattern.translateAndRotate(origin, forwards, up, width, height, depth)`：
/// `origin + up * -height + (forwards × up) * width + forwards * depth`。
pub fn translate(
    origin: BlockPos,
    forwards: Direction,
    up: Direction,
    width: i32,
    height: i32,
    depth: i32,
) -> BlockPos {
    let (fx, fy, fz) = forwards.normal();
    let (ux, uy, uz) = up.normal();
    // `Vec3i.cross`：(y1 z2 - z1 y2, z1 x2 - x1 z2, x1 y2 - y1 x2)。
    let (rx, ry, rz) = (fy * uz - fz * uy, fz * ux - fx * uz, fx * uy - fy * ux);
    origin.offset(
        ux * -height + rx * width + fx * depth,
        uy * -height + ry * width + fy * depth,
        uz * -height + rz * width + fz * depth,
    )
}
