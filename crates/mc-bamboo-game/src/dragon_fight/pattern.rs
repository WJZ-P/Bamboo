//! `EnderDragonFight.exitPortalPattern`：出口门的基岩骨架，官方 `BlockPattern`。
//!
//! 五层（`aisle`，沿 `forwards`），每层 7 行（沿 `-up`）7 列（沿 `forwards × up`）：前三层只有
//! 中心一格基岩（柱子），第四层是一圈基岩加中心（门所在的那一层），第五层是基岩圆盘。`'#'` 是
//! `BlockInWorld.hasState(forBlock(BEDROCK))`（区块没加载时取不到方块，不匹配），`' '` 什么都行。
//!
//! `find(level, pos)` 照 `BlockPattern.find`：`pos` 到 `pos + (6, 6, 6)` 的每个角（`betweenClosed`，
//! x 最快、z 最慢），六个 `forwards` 乘不在同一根轴上的 `up`（都按 `Direction.values()` 顺序），
//! 第一个全对上的返回 `getBlock(3, 3, 3)`。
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
const DEPTH: i32 = 5;
const HEIGHT: i32 = 7;
const WIDTH: i32 = 7;

/// `BlockPattern.find(level, pos)`：返回出口门中心（`getBlock(3, 3, 3)` 的位置）。
///
/// `BlockPattern.find(level, pos)`; returns the portal centre.
pub fn find(level: &dyn FightLevel, pos: BlockPos) -> Option<BlockPos> {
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
                            return Some(translate(origin, forwards, up, 3, 3, 3));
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
