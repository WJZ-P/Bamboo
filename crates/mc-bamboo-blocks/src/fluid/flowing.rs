//! `FlowingFluid` 和两个子类覆盖的部分：流动、下落、干涸、生成新的源头、冲掉挡路的方块，岩浆碰到水。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{BlockAncestor, blocks, tags::block_tags};

use super::{Fluid, can_be_replaced_with, empty, height};
use crate::{
    shape,
    state::{BlockState, FluidState},
    world::World,
};

/// `getSlopeDistance` 没找到口子时的距离。
const NO_SLOPE: i32 = 1000;
/// 从三个方向都有同种源头的格子往下流时，还会往旁边流。
const SOURCES_TO_KEEP_SPREADING: usize = 3;
/// 往下落的流体往旁边流时当作这么多。
const FALLING_SPREAD_AMOUNT: i32 = 7;

/// `FlowingFluid.tick`。
///
/// 非源头的流体原地改高度或干涸之前问世界方块事件（Paper 的 `FluidLevelChangeEvent`），
/// 拒绝时这一格不变、不排下一刻，这一刻也不再往外流。延迟照常先算，取数不变。
///
/// A non-source fluid asks the world block event before rewriting its own cell; a veto
/// keeps the cell, schedules nothing and skips this tick's spread. The delay is still
/// computed first, so the draws do not change.
pub(super) fn tick(
    world: &mut World,
    kind: Fluid,
    pos: BlockPos,
    mut state: BlockState,
    mut fluid: FluidState,
) {
    if !fluid.is_source() {
        let current = world.block_state(pos);
        let new = new_liquid(world, kind, pos, current);
        let delay = spread_delay(world, kind, pos, fluid, new);
        if (new.is_empty() || new != fluid)
            && world.watches(crate::block_hooks::LEVEL)
            && world.vetoes(crate::block_hooks::BlockChange::Level {
                pos,
                previous: current,
                proposed: if new.is_empty() {
                    BlockState::AIR
                } else {
                    new.legacy_block()
                },
            })
        {
            return;
        }
        if new.is_empty() {
            fluid = new;
            state = BlockState::AIR;
            world.set_block_and_update(pos, state);
        } else if new != fluid {
            fluid = new;
            state = fluid.legacy_block();
            world.set_block_and_update(pos, state);
            world.schedule_fluid_tick_with_delay(pos, fluid.fluid(), delay);
        }
    }
    spread(world, kind, pos, state, fluid);
}

/// `getSpreadDelay`。岩浆变高时官方有四分之三的概率慢四倍。
fn spread_delay(
    world: &World,
    kind: Fluid,
    pos: BlockPos,
    old: FluidState,
    new: FluidState,
) -> i32 {
    let delay = kind.tick_delay(world.dimension());
    let rising = kind == Fluid::Lava
        && !old.is_empty()
        && !new.is_empty()
        && !old.is_falling()
        && !new.is_falling()
        && height(new, world, pos) > height(old, world, pos);
    if rising && slow_lava(world) {
        delay * 4
    } else {
        delay
    }
}

/// `level.getRandom().nextInt(4) != 0`：涨起来的岩浆四分之三的机会慢四倍。
fn slow_lava(world: &World) -> bool {
    world.random().next_int(4) != 0
}

/// `spread`：能往下就往下，不能时往旁边。
fn spread(world: &mut World, kind: Fluid, pos: BlockPos, state: BlockState, fluid: FluidState) {
    if fluid.is_empty() {
        return;
    }
    let below_pos = pos.below();
    let below = world.block_state(below_pos);
    let below_fluid = below.fluid();
    if can_maybe_pass_through(
        world,
        kind,
        (pos, state),
        Direction::Down,
        (below_pos, below),
    ) {
        let new_below = new_liquid(world, kind, below_pos, below);
        let new_type = new_below.fluid();
        if can_be_replaced_with(below_fluid, world, below_pos, new_type, Direction::Down)
            && can_hold_specific_fluid(world, below_pos, below, new_type)
        {
            // 往下流被拒绝时这一格这次不再往旁边流。
            // A vetoed downward flow also skips this tick's sideways spread.
            if flow_vetoed(world, pos, below_pos, below, Direction::Down, new_below) {
                return;
            }
            spread_to(world, kind, below_pos, below, Direction::Down, new_below);
            if source_neighbor_count(world, kind, pos) >= SOURCES_TO_KEEP_SPREADING {
                spread_to_sides(world, kind, pos, fluid, state);
            }
            return;
        }
    }
    if fluid.is_source() || !is_water_hole(world, kind, (pos, state), (below_pos, below)) {
        spread_to_sides(world, kind, pos, fluid, state);
    }
}

/// `spreadToSides`。
fn spread_to_sides(
    world: &mut World,
    kind: Fluid,
    pos: BlockPos,
    fluid: FluidState,
    state: BlockState,
) {
    let amount = if fluid.is_falling() {
        FALLING_SPREAD_AMOUNT
    } else {
        fluid.amount() - kind.drop_off(world.dimension())
    };
    if amount <= 0 {
        return;
    }
    let targets = spread_targets(world, kind, pos, state);
    for direction in Direction::ALL {
        let Some(new) = targets[direction.id() as usize] else {
            continue;
        };
        let neighbor_pos = pos.relative(direction);
        let neighbor = world.block_state(neighbor_pos);
        if flow_vetoed(world, pos, neighbor_pos, neighbor, direction, new) {
            continue;
        }
        spread_to(world, kind, neighbor_pos, neighbor, direction, new);
    }
}

/// 世界方块事件：流进 `to` 之前问监听方，没人听时只测一位。
///
/// World block event before flowing into `to`; a single bit test when nobody listens.
#[inline]
fn flow_vetoed(
    world: &World,
    from: BlockPos,
    to: BlockPos,
    previous: BlockState,
    direction: Direction,
    target: FluidState,
) -> bool {
    world.watches(crate::block_hooks::FLOW)
        && world.vetoes(crate::block_hooks::BlockChange::Flow {
            from,
            to,
            direction,
            previous,
            proposed: target.legacy_block(),
        })
}

/// `getNewLiquid`：按四周和上面的同种流体，这一格应该是什么流体。
fn new_liquid(world: &World, kind: Fluid, pos: BlockPos, state: BlockState) -> FluidState {
    let mut highest = 0;
    let mut sources = 0;
    for direction in Direction::HORIZONTAL {
        let neighbor_pos = pos.relative(direction);
        let neighbor = world.block_state(neighbor_pos);
        let neighbor_fluid = neighbor.fluid();
        if kind.is_same(neighbor_fluid)
            && can_pass_through_wall(world, direction, (pos, state), (neighbor_pos, neighbor))
        {
            if neighbor_fluid.is_source() {
                sources += 1;
            }
            highest = highest.max(neighbor_fluid.amount());
        }
    }

    if sources >= 2 && kind.can_convert_to_source(world) {
        let below = world.block_state(pos.below());
        if below.is_solid() || is_source_of(kind, below.fluid()) {
            return kind.source_state();
        }
    }

    let above_pos = pos.above();
    let above = world.block_state(above_pos);
    if kind.is_same(above.fluid())
        && can_pass_through_wall(world, Direction::Up, (pos, state), (above_pos, above))
    {
        return kind.flowing_state(8, true);
    }

    let amount = highest - kind.drop_off(world.dimension());
    if amount <= 0 {
        empty()
    } else {
        kind.flowing_state(amount, false)
    }
}

/// `canPassThroughWall`：两格的碰撞形状在相接的面上合起来没有堵死。
///
/// 官方先用 `==` 比较 `Shapes.block()` 和 `Shapes.empty()` 两个单例，结果的缓存也只是加速：
/// 合并面的判定给出相同的答案。这里的短路在 [`shape::merged_face_occludes`] 里。
fn can_pass_through_wall(
    world: &World,
    direction: Direction,
    (source_pos, source): (BlockPos, BlockState),
    (target_pos, target): (BlockPos, BlockState),
) -> bool {
    let empty_context = shape::CollisionContext::Empty;
    let target_shape = target.collision_boxes(world, target_pos, empty_context);
    let source_shape = source.collision_boxes(world, source_pos, empty_context);
    !shape::merged_face_occludes(&source_shape, &target_shape, direction)
}

/// `spreadTo`，加上 `LavaFluid` 的覆盖：岩浆往下碰到水，水变石头，岩浆不过去。
fn spread_to(
    world: &mut World,
    kind: Fluid,
    pos: BlockPos,
    state: BlockState,
    direction: Direction,
    target: FluidState,
) {
    if kind == Fluid::Lava && direction == Direction::Down && world.fluid_state(pos).is_water() {
        if state.is_a(BlockAncestor::LiquidBlock) {
            // 形成被拒绝时连嘶声也没有，水原样留着。
            // A vetoed form leaves the water and skips the fizz.
            if world.vetoes_form(pos, BlockState(blocks::STONE)) {
                return;
            }
            world.set_block_and_update(pos, BlockState(blocks::STONE));
        }
        // `LavaFluid.fizz`。
        world.level_event(1501, pos, 0);
        return;
    }
    if state.is_a(BlockAncestor::LiquidBlockContainer) {
        state.place_liquid(world, pos, target);
        return;
    }
    // `beforeDestroyingBlock`：水让方块掉落成物品（`Block.dropResources`），岩浆冲掉方块时嘶一声。
    // `beforeDestroyingBlock`: water drops the block as items (`Block.dropResources`); lava fizzes.
    //
    // 水流进已有的水方块是最常见的情况。液体方块没有战利品表（`noLootTable`），
    // `spawnAfterBreak` 也是空的，官方那次 `dropResources` 什么都不做，这里直接跳过。
    // Water flowing into existing water is the common case. A liquid block has no loot table
    // and an empty `spawnAfterBreak`, so vanilla's `dropResources` does nothing there; skip it.
    if !state.is_air() {
        match kind {
            Fluid::Water if state.is_a(BlockAncestor::LiquidBlock) => {}
            Fluid::Water => world.drop_resources(state, pos),
            Fluid::Lava => world.level_event(1501, pos, 0),
        }
    }
    world.set_block_and_update(pos, target.legacy_block());
}

/// `getSpread`：往四周流的目标，只留去口子最近的方向。下标是 `Direction` 的 id，
/// 按它从小到大就是官方 `EnumMap` 的顺序。
///
/// `getSpread`: where to flow sideways, keeping only the directions nearest to a hole.
/// Indexed by `Direction` id, whose order is vanilla's `EnumMap` order.
fn spread_targets(
    world: &World,
    kind: Fluid,
    pos: BlockPos,
    state: BlockState,
) -> [Option<FluidState>; 6] {
    let mut lowest = NO_SLOPE;
    let mut found: [Option<FluidState>; 6] = [None; 6];
    let mut slopes = SlopeSearch::new(world, kind, pos);
    for direction in Direction::HORIZONTAL {
        let test_pos = pos.relative(direction);
        let test = slopes.beside(direction);
        if !can_maybe_pass_through(world, kind, (pos, state), direction, (test_pos, test)) {
            continue;
        }
        let new = new_liquid(world, kind, test_pos, test);
        if !can_hold_specific_fluid(world, test_pos, test, new.fluid()) {
            continue;
        }
        // 比已有的最短距离还远的方向反正要丢掉，不用找到底。
        // A direction beyond the shortest distance so far is dropped anyway, so stop there.
        let distance = slopes.distance(direction, lowest);
        if distance < lowest {
            found = [None; 6];
        }
        if distance <= lowest {
            if can_be_replaced_with(test.fluid(), world, test_pos, new.fluid(), direction) {
                found[direction.id() as usize] = Some(new);
            }
            lowest = distance;
        }
    }
    found
}

/// 找坡最远能走到离中心几格：先往旁边一格，再走最多 4 格（[`Fluid::slope_find_distance`]）。
///
/// How far from the centre the slope search can get: one step aside plus at most 4 more.
const REACH: i32 = 5;
/// 位图一行几格。
const SIDE: i32 = 2 * REACH + 1;
/// 位图里中心那一格的下标。
const CENTER: i32 = REACH * SIDE + REACH;

/// `SpreadContext` 和 `getSlopeDistance`：一次 `getSpread` 里读过的方块、判过的口子和找坡。
///
/// 找下坡的路都在同一层，离中心不超过 [`REACH`]，所以每种判定是一张 11×11 的位图，
/// 第 `(z + 5) * 11 + x + 5` 位是相对中心 `(x, z)` 的格子。世界在这期间不变，记下来只是加速。
///
/// 官方从旁边那一格深度优先地走遍所有不马上回头的路，取到口子的最少步数。路上的判定只看
/// 相邻两格，最短的路又不会重复走一格，所以按步数一层一层地扩也得到同一个数，每格只扩一次。
///
/// Blocks read, holes judged and the slope search of one `getSpread`. Every path stays in one
/// layer within [`REACH`] of the centre, so each judgement is an 11×11 bitmap. Vanilla walks,
/// depth first, every path that does not turn straight back and keeps the fewest steps to a
/// hole. A step only depends on its two cells and a shortest path never repeats a cell, so
/// growing outwards one step at a time finds the same number while expanding each cell once.
struct SlopeSearch<'a, 'w> {
    world: &'a World<'w>,
    kind: Fluid,
    origin: BlockPos,
    states: [BlockState; (SIDE * SIDE) as usize],
    /// 读过方块、下面两张图有效的格子。
    read: u128,
    /// `canPassThrough` 里只看目标那一格的部分成立。
    enterable: u128,
    /// 碰撞形状是空的：两个这样的格子之间 `canPassThroughWall` 总成立。
    open: u128,
    /// 判过是不是口子的格子。
    judged: u128,
    holes: u128,
}

impl<'a, 'w> SlopeSearch<'a, 'w> {
    fn new(world: &'a World<'w>, kind: Fluid, origin: BlockPos) -> Self {
        Self {
            world,
            kind,
            origin,
            states: [BlockState::AIR; (SIDE * SIDE) as usize],
            read: 0,
            enterable: 0,
            open: 0,
            judged: 0,
            holes: 0,
        }
    }

    /// `cells` 里每一格往 `side` 挪一格。
    fn stepped(cells: u128, side: Direction) -> u128 {
        let step = Self::step(side);
        if step > 0 {
            cells << step
        } else {
            cells >> -step
        }
    }

    /// 往 `side` 走一格，下标变多少。
    fn step(side: Direction) -> i32 {
        let unit = BlockPos::new(0, 0, 0).relative(side);
        unit.z * SIDE + unit.x
    }

    fn pos(&self, at: i32) -> BlockPos {
        BlockPos::new(
            self.origin.x + at % SIDE - REACH,
            self.origin.y,
            self.origin.z + at / SIDE - REACH,
        )
    }

    /// 中心往 `side` 一格的方块。
    fn beside(&mut self, side: Direction) -> BlockState {
        self.read(Self::stepped(1 << CENTER, side));
        self.states[(CENTER + Self::step(side)) as usize]
    }

    /// 把 `cells` 里没读过的格子读进来。
    fn read(&mut self, cells: u128) {
        for at in bits(cells & !self.read) {
            let pos = self.pos(at);
            let state = self.world.block_state(pos);
            self.states[at as usize] = state;
            let bit = 1 << at;
            if !is_source_of(self.kind, state.fluid())
                && can_hold_fluid(self.world, pos, state, self.kind.flowing())
            {
                self.enterable |= bit;
            }
            let context = shape::CollisionContext::Empty;
            if state.collision_boxes(self.world, pos, context).is_empty() {
                self.open |= bit;
            }
        }
        self.read |= cells;
    }

    /// `cells`（都读过）里有没有 `isHole` 的格子。
    fn any_hole(&mut self, cells: u128) -> bool {
        if self.holes & cells != 0 {
            return true;
        }
        for at in bits(cells & !self.judged) {
            let pos = self.pos(at);
            let below_pos = pos.below();
            let below = self.world.block_state(below_pos);
            let top = (pos, self.states[at as usize]);
            self.judged |= 1 << at;
            if is_water_hole(self.world, self.kind, top, (below_pos, below)) {
                self.holes |= 1 << at;
                return true;
            }
        }
        false
    }

    /// 从中心往 `direction` 一格出发，不回头，几步能走到往下的口子：那一格自己是口子就是 0，
    /// 否则是 `getSlopeDistance`。超过 `limit` 步的一律当没找到。
    ///
    /// Steps from the cell beside the centre to a hole: 0 when that cell is one, else
    /// `getSlopeDistance`. Anything beyond `limit` counts as not found.
    fn distance(&mut self, direction: Direction, limit: i32) -> i32 {
        let mut edge = Self::stepped(1 << CENTER, direction);
        self.read(edge);
        if self.any_hole(edge) {
            return 0;
        }
        let limit = limit.min(self.kind.slope_find_distance(self.world.dimension()));
        let mut visited = edge;
        for pass in 1..=limit {
            let mut reached = 0;
            for side in Direction::HORIZONTAL {
                // 只有第一步需要管回头：之后上一格总是走过的。
                // Only the first step can turn back; later the previous cell is visited.
                if pass == 1 && side == direction.opposite() {
                    continue;
                }
                let targets = Self::stepped(edge, side) & !visited & !reached;
                self.read(targets);
                let targets = targets & self.enterable;
                let free = targets & self.open & Self::stepped(edge & self.open, side);
                reached |= free;
                for at in bits(targets & !free) {
                    let from = at - Self::step(side);
                    if can_pass_through_wall(
                        self.world,
                        side,
                        (self.pos(from), self.states[from as usize]),
                        (self.pos(at), self.states[at as usize]),
                    ) {
                        reached |= 1 << at;
                    }
                }
            }
            if reached == 0 {
                return NO_SLOPE;
            }
            if self.any_hole(reached) {
                return pass;
            }
            visited |= reached;
            edge = reached;
        }
        NO_SLOPE
    }
}

/// `cells` 里每个置位的下标，从小到大。
fn bits(mut cells: u128) -> impl Iterator<Item = i32> {
    std::iter::from_fn(move || {
        (cells != 0).then(|| {
            let at = cells.trailing_zeros();
            cells &= cells - 1;
            at as i32
        })
    })
}

/// `isWaterHole`：从 `top` 能流进下面的 `bottom`。
fn is_water_hole(
    world: &World,
    kind: Fluid,
    top: (BlockPos, BlockState),
    bottom: (BlockPos, BlockState),
) -> bool {
    if !can_pass_through_wall(world, Direction::Down, top, bottom) {
        return false;
    }
    let (bottom_pos, bottom_state) = bottom;
    kind.is_same(bottom_state.fluid())
        || can_hold_fluid(world, bottom_pos, bottom_state, kind.flowing())
}

/// `canMaybePassThrough`。
fn can_maybe_pass_through(
    world: &World,
    kind: Fluid,
    source: (BlockPos, BlockState),
    direction: Direction,
    test: (BlockPos, BlockState),
) -> bool {
    let (_, test_state) = test;
    !is_source_of(kind, test_state.fluid())
        && can_hold_any_fluid(test_state)
        && can_pass_through_wall(world, direction, source, test)
}

/// `isSourceBlockOfThisType`。
fn is_source_of(kind: Fluid, fluid: FluidState) -> bool {
    kind.is_same(fluid) && fluid.is_source()
}

/// `sourceNeighborCount`。
fn source_neighbor_count(world: &World, kind: Fluid, pos: BlockPos) -> usize {
    Direction::HORIZONTAL
        .into_iter()
        .filter(|&direction| is_source_of(kind, world.fluid_state(pos.relative(direction))))
        .count()
}

/// `canHoldAnyFluid`：流体能装进去，或者能冲掉。
///
/// `canHoldAnyFluid`: a fluid can fill the block or wash it away.
pub fn can_hold_any_fluid(state: BlockState) -> bool {
    state.is_a(BlockAncestor::LiquidBlockContainer)
        || state.is_tagged(block_tags::WASHED_AWAY_BY_FLUIDS)
}

/// `canHoldFluid`。
fn can_hold_fluid(world: &World, pos: BlockPos, state: BlockState, fluid: i32) -> bool {
    can_hold_any_fluid(state) && can_hold_specific_fluid(world, pos, state, fluid)
}

/// `canHoldSpecificFluid`：容器自己说了算，别的方块都行。流体自己流过来，不是玩家。
fn can_hold_specific_fluid(world: &World, pos: BlockPos, state: BlockState, fluid: i32) -> bool {
    !state.is_a(BlockAncestor::LiquidBlockContainer)
        || state.can_place_liquid(world, pos, fluid, false)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{BlockTicks, random::LegacyRandom, state::LEVEL, testing::TestLevel};

    /// 官方的 `getSlopeDistance`，照字面深度优先地走：和 [`SlopeSearch`] 比对用。
    ///
    /// Vanilla's `getSlopeDistance`, depth first to the letter; the reference for [`SlopeSearch`].
    fn slope_distance(
        world: &World,
        kind: Fluid,
        pos: BlockPos,
        pass: i32,
        from: Direction,
        holes: &mut HashMap<BlockPos, bool>,
    ) -> i32 {
        let state = world.block_state(pos);
        let mut lowest = NO_SLOPE;
        for direction in Direction::HORIZONTAL {
            if direction == from {
                continue;
            }
            let test_pos = pos.relative(direction);
            let test = world.block_state(test_pos);
            if !can_maybe_pass_through(world, kind, (pos, state), direction, (test_pos, test))
                || !can_hold_specific_fluid(world, test_pos, test, kind.flowing())
            {
                continue;
            }
            if is_hole(world, kind, test_pos, holes) {
                return pass;
            }
            if pass < kind.slope_find_distance(world.dimension()) {
                let next =
                    slope_distance(world, kind, test_pos, pass + 1, direction.opposite(), holes);
                lowest = lowest.min(next);
            }
        }
        lowest
    }

    fn is_hole(
        world: &World,
        kind: Fluid,
        pos: BlockPos,
        holes: &mut HashMap<BlockPos, bool>,
    ) -> bool {
        *holes.entry(pos).or_insert_with(|| {
            let below = pos.below();
            let top = (pos, world.block_state(pos));
            is_water_hole(world, kind, top, (below, world.block_state(below)))
        })
    }

    /// 官方的 `getSpread`。
    fn reference_targets(
        world: &World,
        kind: Fluid,
        pos: BlockPos,
        state: BlockState,
    ) -> [Option<FluidState>; 6] {
        let mut lowest = NO_SLOPE;
        let mut found = [None; 6];
        let mut holes = HashMap::new();
        for direction in Direction::HORIZONTAL {
            let test_pos = pos.relative(direction);
            let test = world.block_state(test_pos);
            if !can_maybe_pass_through(world, kind, (pos, state), direction, (test_pos, test)) {
                continue;
            }
            let new = new_liquid(world, kind, test_pos, test);
            if !can_hold_specific_fluid(world, test_pos, test, new.fluid()) {
                continue;
            }
            let distance = if is_hole(world, kind, test_pos, &mut holes) {
                0
            } else {
                slope_distance(world, kind, test_pos, 1, direction.opposite(), &mut holes)
            };
            if distance < lowest {
                found = [None; 6];
            }
            if distance <= lowest {
                if can_be_replaced_with(test.fluid(), world, test_pos, new.fluid(), direction) {
                    found[direction.id() as usize] = Some(new);
                }
                lowest = distance;
            }
        }
        found
    }

    /// 随机地形里每一格都和官方写法算出同样的目标：含水的半砖楼梯、栅栏、带偏移的形状、
    /// 海带这类容器都会出现，地面上零星有口子。
    ///
    /// Random terrain gives the same targets as vanilla's recursion for both fluids in both
    /// kinds of dimension, with waterlogged and offset shapes, liquid containers and holes.
    #[test]
    fn the_slope_search_agrees_with_vanillas_recursion() {
        let holders: Vec<BlockState> = (0..blocks::TOTAL_STATES)
            .map(BlockState)
            .filter(|&state| !state.is_air() && can_hold_any_fluid(state))
            .collect();
        let random = LegacyRandom::new(20_261_222);
        let center = BlockPos::new(3, 64, -2);
        let mut seen = [0_usize; 3];
        for round in 0..600 {
            let mut level = TestLevel::new();
            if round % 2 == 1 {
                level.dimension = &mc_bamboo_data::dimension::NETHER;
            }
            // 三种密度：空旷的地面、零星的障碍、挤满形状的格子。
            // Open ground, scattered obstacles, cells crowded with shapes.
            let crowded = [3, 25, 70][round % 3];
            let holes = [2, 6, 20][round / 3 % 3];
            for x in -7..=7 {
                for z in -7..=7 {
                    let pos = BlockPos::new(center.x + x, center.y, center.z + z);
                    let roll = random.next_int(100);
                    let state = if roll >= crowded {
                        BlockState::AIR
                    } else {
                        match roll % 5 {
                            0 => BlockState(blocks::STONE),
                            1 => BlockState::WATER.with(LEVEL, random.next_int(16)),
                            2 => BlockState(blocks::LAVA).with(LEVEL, random.next_int(16)),
                            _ => holders[random.next_int(holders.len() as i32) as usize],
                        }
                    };
                    level.set(pos, state);
                    let floor = if random.next_int(100) < holes {
                        match random.next_int(4) {
                            0 => BlockState::WATER,
                            1 => holders[random.next_int(holders.len() as i32) as usize],
                            _ => BlockState::AIR,
                        }
                    } else {
                        BlockState(blocks::STONE)
                    };
                    level.set(pos.below(), floor);
                }
            }
            let mut ticks = BlockTicks::new();
            let world = World::new(&mut level, &mut ticks);
            for kind in [Fluid::Water, Fluid::Lava] {
                for (x, z) in [(0, 0), (1, 0), (0, 1), (-1, -1), (2, -1)] {
                    let pos = BlockPos::new(center.x + x, center.y, center.z + z);
                    for state in [world.block_state(pos), kind.source_state().legacy_block()] {
                        let expected = reference_targets(&world, kind, pos, state);
                        assert_eq!(
                            spread_targets(&world, kind, pos, state),
                            expected,
                            "round {round} {kind:?} at {pos:?} from {state:?}"
                        );
                        seen[expected.iter().flatten().count().min(2)] += 1;
                    }
                }
            }
        }
        // 没有目标、只有一个方向、几个方向都要出现过，不然比对没有意义。
        // All three outcomes must have come up for the comparison to mean anything.
        assert!(seen.iter().all(|&count| count > 500), "{seen:?}");
    }
}
