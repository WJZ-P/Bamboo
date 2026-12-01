//! 实体过下界传送门的计时：官方 `PortalProcessor`，以及 `Entity.setAsInsidePortal`、
//! `handlePortal`、`setPortalCooldown`、`getDimensionChangingDelay` 和
//! `NetherPortalBlock.getPortalTransitionTime` 里和计时有关的部分。玩家和非玩家实体共用。
//!
//! Nether portal timing shared by players and other entities: vanilla
//! `PortalProcessor` plus the timing parts of `Entity.setAsInsidePortal`,
//! `handlePortal`, `setPortalCooldown`, `getDimensionChangingDelay` and
//! `NetherPortalBlock.getPortalTransitionTime`.

use mc_bamboo_core::{Axis, BlockPos, Vec3};

use crate::world_border::WorldBorder;

/// 实体在换维度冷却上属于哪一类（官方 `getDimensionChangingDelay` 的各个覆盖）。
///
/// Which `getDimensionChangingDelay` override an entity uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayKind {
    /// `Player`：10。
    Player,
    /// `VehicleEntity`（矿车、船）：10，不看乘客。
    ///
    /// `VehicleEntity` (minecarts, boats): 10 regardless of passengers.
    Vehicle,
    /// `Projectile`：2。
    Projectile,
    /// 其余实体（`Entity`）：第一个乘客是玩家时取玩家的值，否则 300。
    ///
    /// Every other entity: the player's value when the first passenger is a
    /// player, otherwise 300.
    Other { first_passenger_is_player: bool },
}

impl DelayKind {
    /// `getDimensionChangingDelay`。
    pub fn dimension_changing_delay(self) -> i32 {
        match self {
            Self::Player | Self::Vehicle => 10,
            Self::Projectile => 2,
            Self::Other {
                first_passenger_is_player: true,
            } => 10,
            Self::Other {
                first_passenger_is_player: false,
            } => 300,
        }
    }
}

/// `NetherPortalBlock.getPortalTransitionTime`：玩家取游戏规则
/// `players_nether_portal_creative_delay`（无敌时）或 `players_nether_portal_default_delay`，
/// 下限 0；非玩家是 0。
///
/// `NetherPortalBlock.getPortalTransitionTime`: players use the creative
/// delay rule when invulnerable, otherwise the default delay rule, floored at
/// 0; other entities 0.
pub fn transition_time(
    player_invulnerable: Option<bool>,
    default_delay: i32,
    creative_delay: i32,
) -> i32 {
    match player_invulnerable {
        Some(true) => creative_delay.max(0),
        Some(false) => default_delay.max(0),
        None => 0,
    }
}

/// `PortalProcessor`：这一次站进门里的计时。
///
/// `PortalProcessor`: the timer of one stay in a portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalProcess {
    /// `entryPosition`：实体碰到的那格传送门方块。
    ///
    /// `entryPosition`: the portal block the entity touched.
    pub entry: BlockPos,
    /// `portalTime`。
    pub time: i32,
    /// `insidePortalThisTick`。
    pub inside_this_tick: bool,
}

/// 实体身上和传送门有关的状态：`portalCooldown` 和 `portalProcess`。换维度时整份跟着走
/// （官方 `restoreFrom` 把两者都抄到新对象上）。
///
/// The portal state on an entity: `portalCooldown` and `portalProcess`. It
/// travels with the entity across dimensions (vanilla `restoreFrom` copies
/// both onto the new object).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PortalState {
    /// `portalCooldown`。
    pub cooldown: i32,
    /// `portalProcess`；只有下界传送门这一种，所以不记是哪种门。
    ///
    /// `portalProcess`; only the nether portal uses it, so the portal kind is
    /// not stored.
    pub process: Option<PortalProcess>,
}

impl PortalState {
    /// 冷却和计时分开存的实体（生物的冷却在 `Mob` 上）借这份状态跑一段逻辑，再写回去。
    ///
    /// Run `f` on the state of an entity that stores the cooldown and the
    /// timer apart (a mob keeps its cooldown on `Mob`), then write it back.
    pub fn run<R>(
        cooldown: &mut i32,
        process: &mut Option<PortalProcess>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let mut state = Self {
            cooldown: *cooldown,
            process: *process,
        };
        let out = f(&mut state);
        *cooldown = state.cooldown;
        *process = state.process;
        out
    }

    /// 没有冷却也没在计时：`handlePortal` 什么都不做。
    ///
    /// No cooldown and no timer: `handlePortal` does nothing.
    pub fn idle(cooldown: i32, process: Option<PortalProcess>) -> bool {
        cooldown <= 0 && process.is_none()
    }

    /// `isOnPortalCooldown`。
    pub fn on_cooldown(&self) -> bool {
        self.cooldown > 0
    }

    /// `Entity.setAsInsidePortal`（`NetherPortalBlock.entityInside` 已经核对过
    /// `canUsePortal(false)`）：冷却中就把冷却重置成满值；否则开始计时，或者在这一刻第一次
    /// 碰到门时换入口格。
    ///
    /// `Entity.setAsInsidePortal` (`NetherPortalBlock.entityInside` already
    /// checked `canUsePortal(false)`): on cooldown the cooldown is refilled;
    /// otherwise the timer starts, or the entry block moves on the first touch
    /// of this tick.
    pub fn set_inside(&mut self, entry: BlockPos, delay: DelayKind) {
        if self.on_cooldown() {
            self.cooldown = delay.dimension_changing_delay();
            return;
        }
        match &mut self.process {
            None => {
                self.process = Some(PortalProcess {
                    entry,
                    time: 0,
                    inside_this_tick: true,
                });
            }
            Some(process) if !process.inside_this_tick => {
                process.entry = entry;
                process.inside_this_tick = true;
            }
            Some(_) => {}
        }
    }

    /// `Entity.handlePortal` 的计时部分：冷却减一；这一刻在门里且 `can_use`
    /// （`canUsePortal(false)`：不是乘客、活着）时累计，旧值到了 `transition` 就设冷却并返回
    /// 入口格，调用方接着解析目的地；不在门里时每刻减 4，减到 0 清掉。
    ///
    /// The timing part of `Entity.handlePortal`: the cooldown counts down; a
    /// tick inside the portal with `can_use` (`canUsePortal(false)`: not a
    /// passenger, alive) advances the timer, and once the old value reaches
    /// `transition` the cooldown is set and the entry block returned for the
    /// caller to resolve the destination; a tick outside decays the timer by
    /// 4 and clears it at 0.
    pub fn tick(&mut self, can_use: bool, transition: i32, delay: DelayKind) -> Option<BlockPos> {
        if self.on_cooldown() {
            self.cooldown -= 1;
        }
        let process = self.process.as_mut()?;
        let fire = if process.inside_this_tick {
            process.inside_this_tick = false;
            if can_use {
                let old = process.time;
                process.time = process.time.wrapping_add(1);
                old >= transition
            } else {
                false
            }
        } else {
            process.time = (process.time - 4).max(0);
            false
        };
        if fire {
            let entry = process.entry;
            self.cooldown = delay.dimension_changing_delay();
            return Some(entry);
        }
        if process.time <= 0 {
            self.process = None;
        }
        None
    }
}

/// `BlockUtil.FoundRectangle`：传送门矩形，`min_corner` 是两条轴上坐标最小的那格。
///
/// `BlockUtil.FoundRectangle`: a portal rectangle; `min_corner` is the cell
/// with the smallest coordinates on both axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundRectangle {
    pub min_corner: BlockPos,
    pub axis1_size: i32,
    pub axis2_size: i32,
}

/// `pos` 沿 `axis` 走 `distance` 格。
fn step(pos: BlockPos, axis: Axis, distance: i32) -> BlockPos {
    match axis {
        Axis::X => pos.offset(distance, 0, 0),
        Axis::Y => pos.offset(0, distance, 0),
        Axis::Z => pos.offset(0, 0, distance),
    }
}

fn block_axis(pos: BlockPos, axis: Axis) -> i32 {
    match axis {
        Axis::X => pos.x,
        Axis::Y => pos.y,
        Axis::Z => pos.z,
    }
}

fn vec_axis(pos: Vec3, axis: Axis) -> f64 {
    match axis {
        Axis::X => pos.x,
        Axis::Y => pos.y,
        Axis::Z => pos.z,
    }
}

/// `BlockUtil.getLimit`：从 `pos` 沿 `axis` 朝 `sign` 方向，满足 `test` 的格子连续有几格，最多 `max`。
fn limit(
    test: &mut impl FnMut(BlockPos) -> bool,
    pos: BlockPos,
    axis: Axis,
    sign: i32,
    max: i32,
) -> i32 {
    let mut count = 0;
    while count < max && test(step(pos, axis, sign * (count + 1))) {
        count += 1;
    }
    count
}

/// `BlockUtil.getMaxRectangleLocation`：直方图里的最大矩形，返回（起点、终点（含）、高）。
fn max_rectangle_location(heights: &[i32]) -> (i32, i32, i32) {
    let (mut start, mut end, mut height) = (0i32, 0i32, 0i32);
    let mut stack: Vec<i32> = vec![0];
    let len = heights.len() as i32;
    for at in 1..=len {
        let current = if at == len { 0 } else { heights[at as usize] };
        while let Some(&top) = stack.last() {
            let top_height = heights[top as usize];
            if current >= top_height {
                stack.push(at);
                break;
            }
            stack.pop();
            let from = stack.last().map_or(0, |&below| below + 1);
            if top_height * (at - from) > height * (end - start) {
                end = at;
                start = from;
                height = top_height;
            }
        }
        if stack.is_empty() {
            stack.push(at);
        }
    }
    (start, end - 1, height)
}

/// `BlockUtil.getLargestRectangleAround`：围着 `center`、在 `axis1` × `axis2` 平面里、格子都满足
/// `test` 的最大矩形。
///
/// `BlockUtil.getLargestRectangleAround`: the largest rectangle around
/// `center` in the `axis1` × `axis2` plane whose cells all pass `test`.
pub fn largest_rectangle_around(
    center: BlockPos,
    axis1: Axis,
    limit1: i32,
    axis2: Axis,
    limit2: i32,
    mut test: impl FnMut(BlockPos) -> bool,
) -> FoundRectangle {
    let below = limit(&mut test, center, axis1, -1, limit1);
    let above = limit(&mut test, center, axis1, 1, limit1);
    let mid = below as usize;
    let mut bounds = vec![(0i32, 0i32); (below + 1 + above) as usize];
    bounds[mid] = (
        limit(&mut test, center, axis2, -1, limit2),
        limit(&mut test, center, axis2, 1, limit2),
    );
    let base = bounds[mid].0;
    for offset in 1..=below {
        let (min, max) = bounds[mid - (offset as usize - 1)];
        let at = step(center, axis1, -offset);
        bounds[mid - offset as usize] = (
            limit(&mut test, at, axis2, -1, min),
            limit(&mut test, at, axis2, 1, max),
        );
    }
    for offset in 1..=above {
        let (min, max) = bounds[mid + offset as usize - 1];
        let at = step(center, axis1, offset);
        bounds[mid + offset as usize] = (
            limit(&mut test, at, axis2, -1, min),
            limit(&mut test, at, axis2, 1, max),
        );
    }
    let (mut best_start, mut best_row, mut best_width, mut best_height) = (0, 0, 0, 0);
    let mut heights = vec![0i32; bounds.len()];
    for row in (0..=base).rev() {
        for (height, &(min, max)) in heights.iter_mut().zip(&bounds) {
            let low = base - min;
            let high = base + max;
            *height = if row >= low && row <= high {
                high + 1 - row
            } else {
                0
            };
        }
        let (start, end, height) = max_rectangle_location(&heights);
        let width = 1 + end - start;
        if width * height > best_width * best_height {
            best_start = start;
            best_row = row;
            best_width = width;
            best_height = height;
        }
    }
    FoundRectangle {
        min_corner: step(
            step(center, axis1, best_start - below),
            axis2,
            best_row - base,
        ),
        axis1_size: best_width,
        axis2_size: best_height,
    }
}

/// `PortalShape.getRelativePosition`：实体在入口矩形里的相对位置（水平、竖直各 0–1，另一条
/// 水平轴是到矩形中线的偏移）。
///
/// `PortalShape.getRelativePosition`: the entity's position relative to the
/// entry rectangle (0–1 along the portal and up, the offset from the middle
/// across it).
pub fn relative_position(
    rect: FoundRectangle,
    axis: Axis,
    pos: Vec3,
    width: f32,
    height: f32,
) -> Vec3 {
    let free_width = f64::from(rect.axis1_size) - f64::from(width);
    let free_height = f64::from(rect.axis2_size) - f64::from(height);
    let corner = rect.min_corner;
    let along = if free_width > 0.0 {
        let low = f64::from(block_axis(corner, axis)) + f64::from(width) / 2.0;
        ((vec_axis(pos, axis) - low) / free_width).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let up = if free_height > 0.0 {
        ((pos.y - f64::from(corner.y)) / free_height).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let across_axis = if axis == Axis::X { Axis::Z } else { Axis::X };
    let across = vec_axis(pos, across_axis) - (f64::from(block_axis(corner, across_axis)) + 0.5);
    Vec3::new(along, up, across)
}

/// `NetherPortalBlock.getPortalDestination` 的目标点：坐标乘缩放，再用目标维度的边界
/// `clampToBounds`（只夹水平，y 原样取整）。
///
/// The target point of `NetherPortalBlock.getPortalDestination`: the
/// position times the scale, clamped with the target's border
/// (`clampToBounds` clamps x and z only; y is floored as is).
pub fn scaled_target(pos: Vec3, scale: f64, border: &WorldBorder) -> BlockPos {
    // `1.0E-5F` 转成 double。 / `1.0E-5F` widened to double.
    let margin = f64::from(1.0e-5_f32);
    let x = (pos.x * scale).clamp(border.min_x(), border.max_x() - margin);
    let z = (pos.z * scale).clamp(border.min_z(), border.max_z() - margin);
    BlockPos::containing(Vec3::new(x, pos.y, z))
}

/// `NetherPortalBlock.createDimensionTransition` 在 `findCollisionFreePosition` 之前的那部分：
/// 出口矩形 `rect`、出口的轴 `exit_axis`（`min_corner` 那格的水平轴，没有时 X）、入口的轴和
/// 相对位置，算出出口点和要加的朝向（轴相同 0，不同 90）。
///
/// The part of `NetherPortalBlock.createDimensionTransition` before
/// `findCollisionFreePosition`: from the exit rectangle, the exit axis (the
/// min corner's horizontal axis, X when missing), the entry axis and the
/// relative position, the exit point and the yaw to add (0 for the same
/// axis, 90 otherwise).
pub fn exit_position(
    rect: FoundRectangle,
    exit_axis: Axis,
    entry_axis: Axis,
    relative: Vec3,
    width: f32,
    height: f32,
) -> (Vec3, f32) {
    let yaw = if entry_axis == exit_axis { 0.0 } else { 90.0 };
    let width = f64::from(width);
    let along = width / 2.0 + (f64::from(rect.axis1_size) - width) * relative.x;
    let up = (f64::from(rect.axis2_size) - f64::from(height)) * relative.y;
    let across = 0.5 + relative.z;
    let corner = rect.min_corner;
    let x_axis = exit_axis == Axis::X;
    let pos = Vec3::new(
        f64::from(corner.x) + if x_axis { along } else { across },
        f64::from(corner.y) + up,
        f64::from(corner.z) + if x_axis { across } else { along },
    );
    (pos, yaw)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: BlockPos = BlockPos::new(3, 64, -2);
    const NEXT: BlockPos = BlockPos::new(4, 64, -2);
    const MOB: DelayKind = DelayKind::Other {
        first_passenger_is_player: false,
    };

    #[test]
    fn delays_follow_the_overrides() {
        assert_eq!(DelayKind::Player.dimension_changing_delay(), 10);
        assert_eq!(DelayKind::Vehicle.dimension_changing_delay(), 10);
        assert_eq!(DelayKind::Projectile.dimension_changing_delay(), 2);
        assert_eq!(MOB.dimension_changing_delay(), 300);
        assert_eq!(
            DelayKind::Other {
                first_passenger_is_player: true
            }
            .dimension_changing_delay(),
            10
        );
        assert_eq!(transition_time(Some(false), 80, 0), 80);
        assert_eq!(transition_time(Some(true), 80, 1), 1);
        assert_eq!(transition_time(Some(false), -5, 0), 0);
        assert_eq!(transition_time(None, 80, 1), 0);
    }

    #[test]
    fn a_mob_goes_through_on_the_first_tick_inside() {
        let mut state = PortalState::default();
        state.set_inside(AT, MOB);
        assert_eq!(state.tick(true, 0, MOB), Some(AT));
        assert_eq!(state.cooldown, 300);
        // 冷却中再碰门只把冷却重置回满值。
        // Touching the portal on cooldown only refills the cooldown.
        assert_eq!(state.tick(true, 0, MOB), None);
        assert_eq!(state.cooldown, 299);
        state.set_inside(NEXT, MOB);
        assert_eq!(state.cooldown, 300);
    }

    #[test]
    fn a_player_waits_the_delay_and_the_timer_decays_outside() {
        let mut state = PortalState::default();
        let mut fired = None;
        for tick in 0..=80 {
            state.set_inside(AT, DelayKind::Player);
            if let Some(entry) = state.tick(true, 80, DelayKind::Player) {
                fired = Some(tick);
                assert_eq!(entry, AT);
                break;
            }
        }
        // 旧值和 80 比：第 81 次在门里的那一刻（下标 80）走。
        // The old value is compared with 80: the 81st tick inside fires.
        assert_eq!(fired, Some(80));
        assert_eq!(state.cooldown, 10);

        let mut state = PortalState::default();
        for _ in 0..10 {
            state.set_inside(AT, DelayKind::Player);
            state.tick(true, 80, DelayKind::Player);
        }
        assert_eq!(state.process.map(|p| p.time), Some(10));
        state.tick(true, 80, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.time), Some(6));
        state.tick(true, 80, DelayKind::Player);
        state.tick(true, 80, DelayKind::Player);
        assert_eq!(state.process, None);
    }

    #[test]
    fn the_entry_moves_once_per_tick_and_passengers_do_not_count() {
        let mut state = PortalState::default();
        state.set_inside(AT, DelayKind::Player);
        state.set_inside(NEXT, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.entry), Some(AT));
        state.tick(true, 80, DelayKind::Player);
        state.set_inside(NEXT, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.entry), Some(NEXT));
        // 在门里但不能用门：不累计、不衰减；时间是 0 时清掉。
        // Inside but unable to use the portal: no advance or decay; cleared
        // at time 0.
        let mut state = PortalState::default();
        state.set_inside(AT, MOB);
        assert_eq!(state.tick(false, 0, MOB), None);
        assert_eq!(state.process, None);
    }

    #[test]
    fn the_rectangle_and_the_relative_position_round_trip() {
        // 2 宽 3 高的门，沿 X，最小角 (0, 64, 0)。
        // A 2-wide, 3-tall portal along X with its min corner at (0, 64, 0).
        let inside =
            |pos: BlockPos| (0..=1).contains(&pos.x) && (64..=66).contains(&pos.y) && pos.z == 0;
        let rect =
            largest_rectangle_around(BlockPos::new(1, 65, 0), Axis::X, 21, Axis::Y, 21, inside);
        assert_eq!(
            rect,
            FoundRectangle {
                min_corner: BlockPos::new(0, 64, 0),
                axis1_size: 2,
                axis2_size: 3,
            }
        );
        let relative = relative_position(rect, Axis::X, Vec3::new(1.0, 64.0, 0.75), 0.6, 1.8);
        assert!((relative.x - 0.5).abs() < 1e-9);
        assert_eq!(relative.y, 0.0);
        assert!((relative.z - 0.25).abs() < 1e-9);
        // 出口沿 Z：轴不同，朝向加 90，沿门的分量落到 Z 上。
        // An exit along Z: a different axis adds 90 and the along-portal part
        // goes to Z.
        let exit = FoundRectangle {
            min_corner: BlockPos::new(10, 70, -5),
            axis1_size: 2,
            axis2_size: 3,
        };
        let (pos, yaw) = exit_position(exit, Axis::Z, Axis::X, relative, 0.6, 1.8);
        assert_eq!(yaw, 90.0);
        assert!((pos.x - 10.75).abs() < 1e-9);
        assert_eq!(pos.y, 70.0);
        assert!((pos.z - -4.0).abs() < 1e-9);
    }

    #[test]
    fn the_largest_rectangle_skips_a_ragged_edge() {
        // 3 宽 2 高，再加左上角多出的一格：取 3 × 2。
        // 3 wide and 2 tall plus an extra cell on the top left: 3 × 2 wins.
        let inside = |pos: BlockPos| {
            pos.z == 0
                && (((0..=2).contains(&pos.x) && (0..=1).contains(&pos.y))
                    || (pos.x == 0 && pos.y == 2))
        };
        let rect =
            largest_rectangle_around(BlockPos::new(1, 0, 0), Axis::X, 21, Axis::Y, 21, inside);
        assert_eq!(rect.min_corner, BlockPos::new(0, 0, 0));
        assert_eq!((rect.axis1_size, rect.axis2_size), (3, 2));
    }
}
