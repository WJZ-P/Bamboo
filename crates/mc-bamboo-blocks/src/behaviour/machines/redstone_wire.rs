//! `RedstoneWireBlock` 和官方的 `DefaultRedstoneWireEvaluator`。
//!
//! 实验性的 `ExperimentalRedstoneWireEvaluator` 不做，默认那套就是原版的行为。
//!
//! 算自己的输入时要先把自己的信号关掉，不然导线的功率会绕回自己身上，
//! 官方用方块实例上的 `shouldSignal` 标记做这件事，见 [`World::wire_block_signal`]。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, BlockAncestor, BlockClass, blocks};

use crate::{
    behaviour::{Behaviour, common::default_state},
    context::{PlaceContext, UseContext},
    interact::InteractionResult,
    state::{
        BlockState, EAST_REDSTONE, FACING, HORIZONTAL_FACING, NORTH_REDSTONE, POWER, Property,
        RedstoneSide, SOUTH_REDSTONE, SupportType, WEST_REDSTONE,
    },
    wire_memo::{WireInputs, wire_candidate},
    world::{UPDATE_CLIENTS, World},
};

/// `RedstoneWireBlock`。
pub(super) struct RedstoneWire;

/// `PROPERTY_BY_DIRECTION`。
const fn side_property(direction: Direction) -> Property<RedstoneSide> {
    match direction {
        Direction::North => NORTH_REDSTONE,
        Direction::East => EAST_REDSTONE,
        Direction::South => SOUTH_REDSTONE,
        Direction::West => WEST_REDSTONE,
        Direction::Up | Direction::Down => panic!("redstone wire only connects sideways"),
    }
}

/// `RedstoneSide.isConnected`。
fn is_connected(state: BlockState, direction: Direction) -> bool {
    state.get(side_property(direction)) != RedstoneSide::None
}

/// `isCross`。
fn is_cross(state: BlockState) -> bool {
    Direction::HORIZONTAL
        .into_iter()
        .all(|direction| is_connected(state, direction))
}

/// `isDot`。
fn is_dot(state: BlockState) -> bool {
    !Direction::HORIZONTAL
        .into_iter()
        .any(|direction| is_connected(state, direction))
}

/// `crossState`：四面都连着，官方放下时从它开始算。
fn cross_state(wire: BlockState) -> BlockState {
    let mut state = wire.default_state();
    for direction in Direction::HORIZONTAL {
        state = state.with(side_property(direction), RedstoneSide::Side);
    }
    state
}

/// `canSurviveOn`。支撑面按传进来的状态算，不重新读这一格。
/// 形状更新带来的邻居状态可能比世界里的旧，官方用的就是传来的那个。
/// Support comes from the given state, not a fresh read.
/// A shape update can carry a neighbour that is older than the world. Official uses that state.
fn survives_on(world: &World, pos: BlockPos, below: BlockState) -> bool {
    world.is_state_face_sturdy(below, pos, Direction::Up, SupportType::Full)
        || below.is(blocks::HOPPER)
}

/// 现读下面一格。`canSurvive` 和连线看的是这一刻的世界。
/// Reads the block below now. `canSurvive` and the connections use the live world.
fn can_survive_on(world: &World, pos: BlockPos) -> bool {
    survives_on(world, pos, world.block_state(pos))
}

/// `shouldRedstoneWireConnectTo`，官方的 `direction` 是空时这里是 `None`。
fn should_connect_to(state: BlockState, direction: Option<Direction>) -> bool {
    match state.class() {
        BlockClass::RedstoneWireBlock => true,
        BlockClass::ObserverBlock => direction == Some(state.get(FACING)),
        BlockClass::RepeaterBlock => {
            let facing = state.get(HORIZONTAL_FACING);
            direction == Some(facing) || direction == Some(facing.opposite())
        }
        _ => state.is_signal_source() && direction.is_some(),
    }
}

/// `getConnectingSide`。
fn connecting_side(
    world: &World,
    pos: BlockPos,
    direction: Direction,
    can_connect_up: bool,
) -> RedstoneSide {
    // 和官方一样，旁边那一格只读一次，后面的支撑和面的判断都用它；上下两格只在要看时才读。
    // Like vanilla, the side block is read once and reused; the blocks above and
    // below it are read only when the check reaches them.
    let relative_pos = pos.relative(direction);
    let relative = world.block_state(relative_pos);
    if can_connect_up {
        let placeable_above = relative.is_a(BlockAncestor::TrapDoorBlock)
            || survives_on(world, relative_pos, relative);
        if placeable_above && should_connect_to(world.block_state(relative_pos.above()), None) {
            let sturdy = world.is_state_face_sturdy(
                relative,
                relative_pos,
                direction.opposite(),
                SupportType::Full,
            );
            return if sturdy {
                RedstoneSide::Up
            } else {
                RedstoneSide::Side
            };
        }
    }
    if should_connect_to(relative, Some(direction))
        || !relative.is_redstone_conductor()
            && should_connect_to(world.block_state(relative_pos.below()), None)
    {
        RedstoneSide::Side
    } else {
        RedstoneSide::None
    }
}

/// 上面一格不导电时，线才能顺着墙往上连。
fn can_connect_up(world: &World, pos: BlockPos) -> bool {
    !world.block_state(pos.above()).is_redstone_conductor()
}

/// `getMissingConnections`。
fn with_missing_connections(state: BlockState, world: &World, pos: BlockPos) -> BlockState {
    let up = can_connect_up(world, pos);
    let mut state = state;
    for direction in Direction::HORIZONTAL {
        if !is_connected(state, direction) {
            let side = connecting_side(world, pos, direction, up);
            state = state.with(side_property(direction), side);
        }
    }
    state
}

/// `getConnectionState`：只连一面的线也要画成一条直线，没有连接的十字点算点。
fn connection_state(state: BlockState, world: &World, pos: BlockPos) -> BlockState {
    let was_dot = is_dot(state);
    let plain = state.default_state().with(POWER, state.get(POWER));
    let mut updated = with_missing_connections(plain, world, pos);
    if was_dot && is_dot(updated) {
        return updated;
    }
    let north_south_empty =
        !is_connected(updated, Direction::North) && !is_connected(updated, Direction::South);
    let east_west_empty =
        !is_connected(updated, Direction::East) && !is_connected(updated, Direction::West);
    if north_south_empty {
        updated = updated.with(WEST_REDSTONE, connected_or_side(updated, Direction::West));
        updated = updated.with(EAST_REDSTONE, connected_or_side(updated, Direction::East));
    }
    if east_west_empty {
        updated = updated.with(NORTH_REDSTONE, connected_or_side(updated, Direction::North));
        updated = updated.with(SOUTH_REDSTONE, connected_or_side(updated, Direction::South));
    }
    updated
}

/// 已经连着时保持原样，没有连着时补一段平的。
fn connected_or_side(state: BlockState, direction: Direction) -> RedstoneSide {
    if is_connected(state, direction) {
        state.get(side_property(direction))
    } else {
        RedstoneSide::Side
    }
}

/// `getIncomingWireSignal`：同一层的线和隔着方块上下一格的线里最强的一根，减一。
///
/// 和官方一样每个邻居只读一次；头顶那一格只在邻居导电时才要看，中间不写世界，
/// 所以读到一次就记住。
///
/// Like vanilla, each neighbour is read once; the block above is only needed
/// when a neighbour conducts and nothing writes in between, so it is read at
/// most once.
fn incoming_wire_signal(world: &World, pos: BlockPos) -> i32 {
    let wire_power = |state: BlockState| {
        if state.is(blocks::REDSTONE_WIRE) {
            state.get(POWER)
        } else {
            0
        }
    };
    let mut above_conducts = None;
    let mut strongest = 0;
    for direction in Direction::HORIZONTAL {
        let neighbor_pos = pos.relative(direction);
        let neighbor = world.block_state(neighbor_pos);
        strongest = strongest.max(wire_power(neighbor));
        if neighbor.is_redstone_conductor() {
            let above_conducts = *above_conducts
                .get_or_insert_with(|| world.block_state(pos.above()).is_redstone_conductor());
            if !above_conducts {
                strongest = strongest.max(wire_power(world.block_state(neighbor_pos.above())));
            }
        } else {
            strongest = strongest.max(wire_power(world.block_state(neighbor_pos.below())));
        }
    }
    (strongest - 1).max(0)
}

/// `calculateTargetStrength`。
fn target_strength(world: &mut World, pos: BlockPos) -> i32 {
    let block_signal = world.wire_block_signal(pos);
    if block_signal == 15 {
        block_signal
    } else {
        block_signal.max(incoming_wire_signal(world, pos))
    }
}

/// [`target_strength`] 里不随线的功率变的部分，要在导线的信号关着时调用。
///
/// 线待不住，或者看到的信号存在方块实体里（比较器、唱片机这些，不写方块也会变）时不能记，
/// 返回 `None`。
///
/// The part of [`target_strength`] that does not follow wire power, called with wire signals
/// off. `None` when the wire does not survive here or a signal it reads lives in a block
/// entity (comparators, jukeboxes and the like), which can change without a block write.
fn read_wire_inputs(world: &World, pos: BlockPos) -> Option<WireInputs> {
    if !can_survive_on(world, pos.below()) {
        return None;
    }
    let hidden = |state: BlockState| state.is_signal_source() && state.has_block_entity();
    let mut block_signal = 0;
    'sides: for direction in Direction::ALL {
        let beside_pos = pos.relative(direction);
        let beside = world.block_state(beside_pos);
        if hidden(beside) {
            return None;
        }
        block_signal = block_signal.max(beside.signal(world, beside_pos, direction));
        if beside.is_redstone_conductor() {
            for through in Direction::ALL {
                let source_pos = beside_pos.relative(through);
                let source = world.block_state(source_pos);
                if hidden(source) {
                    return None;
                }
                block_signal = block_signal.max(source.direct_signal(world, source_pos, through));
                if block_signal >= 15 {
                    break 'sides;
                }
            }
        }
        if block_signal >= 15 {
            break;
        }
    }
    let mut wires = 0;
    if block_signal < 15 {
        let is_wire = |index: usize| {
            world
                .block_state(wire_candidate(pos, index))
                .is(blocks::REDSTONE_WIRE)
        };
        let above_conducts = world.block_state(pos.above()).is_redstone_conductor();
        for (side, direction) in Direction::HORIZONTAL.into_iter().enumerate() {
            let conducts = world
                .block_state(pos.relative(direction))
                .is_redstone_conductor();
            for (row, looked_at) in [true, conducts && !above_conducts, !conducts]
                .into_iter()
                .enumerate()
            {
                let index = row * 4 + side;
                if looked_at && is_wire(index) {
                    wires |= 1 << index;
                }
            }
        }
    }
    Some(WireInputs {
        block_signal: block_signal.min(15) as u8,
        wires,
    })
}

/// 用记下的输入算 [`target_strength`]：只剩那几根线的功率要读。
///
/// [`target_strength`] from known inputs: only the power of those wires is left to read.
fn strength_from(world: &World, pos: BlockPos, inputs: WireInputs) -> i32 {
    let mut strongest = 0;
    let mut wires = inputs.wires;
    while wires != 0 {
        let at = wire_candidate(pos, wires.trailing_zeros() as usize);
        wires &= wires - 1;
        strongest = strongest.max(world.block_state(at).get(POWER));
    }
    i32::from(inputs.block_signal).max(strongest - 1)
}

/// `new HashSet<BlockPos>` 的遍历顺序，官方按它更新七格的邻居。
///
/// 七项放得下默认的 16 个桶，不会扩容。同一个桶里是加入的顺序，所以用稳定排序。
fn java_hash_order(positions: &mut [BlockPos]) {
    positions.sort_by_key(|pos| {
        let hash = pos
            .y
            .wrapping_add(pos.z.wrapping_mul(31))
            .wrapping_mul(31)
            .wrapping_add(pos.x);
        (hash ^ ((hash as u32) >> 16) as i32) & 15
    });
}

/// `DefaultRedstoneWireEvaluator.updatePowerStrength`。
fn update_power_strength(state: BlockState, world: &mut World, pos: BlockPos) {
    let target = target_strength(world, pos);
    set_power_strength(state, world, pos, target);
}

/// [`update_power_strength`] 算出 `target` 之后的部分。
fn set_power_strength(state: BlockState, world: &mut World, pos: BlockPos, target: i32) {
    if state.get(POWER) == target {
        return;
    }
    if world.block_state(pos) == state {
        world.set_block(pos, state.with(POWER, target), UPDATE_CLIENTS);
    }
    let mut to_update = [pos; 7];
    for (slot, direction) in to_update[1..].iter_mut().zip(Direction::ALL) {
        *slot = pos.relative(direction);
    }
    java_hash_order(&mut to_update);
    for at in to_update {
        world.update_neighbors_at(at, state.block());
    }
}

/// `checkCornerChangeAt`。
fn check_corner_change_at(wire: BlockState, world: &mut World, pos: BlockPos) {
    if !world.block_state(pos).is_same_block(wire) {
        return;
    }
    world.update_neighbors_at(pos, wire.block());
    for direction in Direction::ALL {
        world.update_neighbors_at(pos.relative(direction), wire.block());
    }
}

/// `updateNeighborsOfNeighboringWires`。
fn update_neighbors_of_neighboring_wires(wire: BlockState, world: &mut World, pos: BlockPos) {
    for direction in Direction::HORIZONTAL {
        check_corner_change_at(wire, world, pos.relative(direction));
    }
    for direction in Direction::HORIZONTAL {
        let target = pos.relative(direction);
        if world.block_state(target).is_redstone_conductor() {
            check_corner_change_at(wire, world, target.above());
        } else {
            check_corner_change_at(wire, world, target.below());
        }
    }
}

/// `updatesOnShapeChange`：右键改了形状后，告诉连接变了的导电方块。
fn updates_on_shape_change(world: &mut World, pos: BlockPos, old: BlockState, new: BlockState) {
    for direction in Direction::HORIZONTAL {
        let relative_pos = pos.relative(direction);
        if is_connected(old, direction) != is_connected(new, direction)
            && world.block_state(relative_pos).is_redstone_conductor()
        {
            world.update_neighbors_at_except_from_facing(
                relative_pos,
                new.block(),
                direction.opposite(),
            );
        }
    }
}

impl Behaviour for RedstoneWire {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let cross = cross_state(default_state(block));
        Some(connection_state(cross, world, ctx.clicked_pos()))
    }

    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        can_survive_on(world, pos.below())
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        if direction == Direction::Down {
            return if survives_on(world, neighbor_pos, neighbor) {
                state
            } else {
                BlockState::AIR
            };
        }
        if direction == Direction::Up {
            return connection_state(state, world, pos);
        }
        let property = side_property(direction);
        let side = connecting_side(world, pos, direction, can_connect_up(world, pos));
        if (side != RedstoneSide::None) == is_connected(state, direction) && !is_cross(state) {
            return state.with(property, side);
        }
        let cross = cross_state(state).with(POWER, state.get(POWER));
        connection_state(cross.with(property, side), world, pos)
    }

    fn update_indirect_neighbour_shapes(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        flags: u32,
        limit: u32,
    ) {
        for direction in Direction::HORIZONTAL {
            let beside = pos.relative(direction);
            if !is_connected(state, direction) || world.block_state(beside).is_same_block(state) {
                continue;
            }
            for wire_pos in [beside.below(), beside.above()] {
                if world.block_state(wire_pos).is_same_block(state) {
                    let neighbor_pos = wire_pos.relative(direction.opposite());
                    let neighbor = world.block_state(neighbor_pos);
                    world.neighbor_shape_changed(
                        direction.opposite(),
                        wire_pos,
                        neighbor_pos,
                        neighbor,
                        flags,
                        limit,
                    );
                }
            }
        }
    }

    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if old.is_same_block(state) {
            return;
        }
        update_power_strength(state, world, pos);
        for direction in Direction::VERTICAL {
            world.update_neighbors_at(pos.relative(direction), state.block());
        }
        update_neighbors_of_neighboring_wires(state, world, pos);
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        for direction in Direction::ALL {
            world.update_neighbors_at(pos.relative(direction), state.block());
        }
        update_power_strength(state, world, pos);
        update_neighbors_of_neighboring_wires(state, world, pos);
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        if let Some(target) = world.wire_strength(pos, read_wire_inputs, strength_from) {
            // 记下输入的格子线都待得住，见 [`read_wire_inputs`]。
            // Inputs exist only where the wire survives.
            debug_assert_eq!(target, target_strength(world, pos));
            set_power_strength(state, world, pos, target);
        } else if state.can_survive(world, pos) {
            update_power_strength(state, world, pos);
        } else {
            // 官方先 `dropResources` 再 `removeBlock`。
            // Vanilla calls `dropResources` before `removeBlock`.
            world.drop_resources(state, pos);
            world.remove_block(pos);
        }
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if !is_cross(state) && !is_dot(state) {
            return InteractionResult::Pass;
        }
        let pos = ctx.clicked_pos();
        let toggled = if is_cross(state) {
            state.default_state()
        } else {
            cross_state(state)
        };
        let updated = connection_state(toggled.with(POWER, state.get(POWER)), world, pos);
        if updated == state {
            return InteractionResult::Pass;
        }
        world.set_block_and_update(pos, updated);
        updates_on_shape_change(world, pos, state, updated);
        InteractionResult::Success
    }

    fn own_signal(&self, state: BlockState, _world: &World, _pos: BlockPos) -> i32 {
        state.get(POWER)
    }

    fn signal(&self, state: BlockState, world: &World, pos: BlockPos, direction: Direction) -> i32 {
        if !world.wire_should_signal() || direction == Direction::Down {
            return 0;
        }
        let power = state.own_signal(world, pos);
        // 往上和连着的那几面才输出，所以一根直线不会给旁边的方块充能。
        if power == 0
            || direction != Direction::Up
                && !is_connected(connection_state(state, world, pos), direction.opposite())
        {
            return 0;
        }
        power
    }

    fn direct_signal(
        &self,
        state: BlockState,
        world: &World,
        pos: BlockPos,
        direction: Direction,
    ) -> i32 {
        if world.wire_should_signal() {
            state.signal(world, pos, direction)
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::{BlockTicks, random::LegacyRandom, run_scheduled_ticks, testing::TestLevel};

    const SIDE: i32 = 9;
    const HEIGHT: i32 = 5;

    /// 线、信号源、导体和不导电的方块各占几成；带方块实体的信号源也在里面。
    ///
    /// Wires, signal sources, conductors and non-conductors, including sources whose signal
    /// lives in a block entity.
    const PARTS: [u32; 24] = [
        blocks::REDSTONE_WIRE,
        blocks::REDSTONE_WIRE,
        blocks::REDSTONE_WIRE,
        blocks::REDSTONE_WIRE,
        blocks::REDSTONE_WIRE,
        blocks::REDSTONE_WIRE,
        blocks::STONE,
        blocks::STONE,
        blocks::STONE,
        blocks::GLASS,
        blocks::OAK_SLAB,
        blocks::REDSTONE_LAMP,
        blocks::REDSTONE_TORCH,
        blocks::REDSTONE_WALL_TORCH,
        blocks::REPEATER,
        blocks::REPEATER,
        blocks::COMPARATOR,
        blocks::OBSERVER,
        blocks::LEVER,
        blocks::REDSTONE_BLOCK,
        blocks::HOPPER,
        blocks::PISTON,
        blocks::STICKY_PISTON,
        blocks::IRON_TRAPDOOR,
    ];

    fn random_part(random: &LegacyRandom) -> BlockState {
        let block = BlockState(PARTS[random.next_int(PARTS.len() as i32) as usize]).block();
        let next = mc_bamboo_data::blocks::BLOCKS
            .iter()
            .map(|other| other.first_state)
            .filter(|&first| first > block.first_state)
            .min()
            .expect("后面还有方块");
        let states = (next - block.first_state) as i32;
        BlockState(block.first_state + random.next_int(states) as u32)
    }

    fn random_cell(random: &LegacyRandom) -> BlockPos {
        BlockPos::new(
            random.next_int(SIDE) - SIDE / 2,
            64 + random.next_int(HEIGHT),
            random.next_int(SIDE) - SIDE / 2,
        )
    }

    /// 随便搭一堆红石，再随便放、拆几十次并跑计划刻，返回写方块的完整次序和随机种子。
    ///
    /// Random redstone, poked at random and ticked. Returns every block write in order and
    /// the final random seed.
    fn run(seed: i64) -> (Vec<(BlockPos, BlockState)>, i64, usize) {
        let random = LegacyRandom::new(seed);
        let mut level = TestLevel::new();
        for x in -SIDE..=SIDE {
            for z in -SIDE..=SIDE {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        // 先铺一层满是线的地面，线才连得起来、来回传得远。
        // A floor full of wires, so signals travel and ripple.
        for x in -SIDE / 2..=SIDE / 2 {
            for z in -SIDE / 2..=SIDE / 2 {
                if random.next_int(3) != 0 {
                    let wire = BlockState(blocks::REDSTONE_WIRE);
                    level.set(BlockPos::new(x, 64, z), wire);
                }
            }
        }
        for _ in 0..random.next_int(160) {
            level.set(random_cell(&random), random_part(&random));
        }
        let mut ticks = BlockTicks::new();
        let mut powers = 0;
        for now in 1..=40 {
            let at = random_cell(&random);
            let state = match random.next_int(3) {
                0 => BlockState::AIR,
                1 => BlockState(blocks::REDSTONE_BLOCK),
                _ => random_part(&random),
            };
            World::new(&mut level, &mut ticks).set_block_and_update(at, state);
            run_scheduled_ticks(&mut level, &mut ticks, now);
        }
        for &(_, state) in &level.writes {
            powers += usize::from(state.is(blocks::REDSTONE_WIRE));
        }
        (
            std::mem::take(&mut level.writes),
            level.random.source().seed(),
            powers,
        )
    }

    /// 随机搭的红石里，记下输入和每次重算写出同一串方块。
    ///
    /// Random redstone writes the same blocks in the same order with and without the memo.
    #[test]
    fn remembered_inputs_change_no_write() {
        let mut powers = 0;
        for seed in 0..120 {
            crate::wire_memo::OFF.set(true);
            let expected = run(seed);
            crate::wire_memo::OFF.set(false);
            let actual = run(seed);
            assert_eq!(actual.0, expected.0, "seed {seed}");
            assert_eq!(actual.1, expected.1, "seed {seed}");
            powers += actual.2;
        }
        // 线真的在来回变，比对才有意义。
        // The comparison only means something when wires really change.
        assert!(powers > 20_000, "{powers}");
    }
}
