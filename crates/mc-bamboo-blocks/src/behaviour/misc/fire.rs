//! `FireBlock`、`SoulFireBlock` 和父类 `BaseFireBlock`。
//!
//! 火的蔓延和熄灭都在 `FireBlock.tick` 里：火放下时排一个 30 到 39 刻的计划刻，每次到期再排下一个。
//! 火没有方块物品，打火石和火焰弹用 [`can_be_placed_at`] 和 [`state_at`] 生火，见 `crate::item_use`。

use mc_bamboo_core::{Axis, BlockPos, Direction};
use mc_bamboo_data::{
    BlockAncestor, BlockTag,
    block_maps::FIRE_ODDS,
    blocks,
    dimension::{DimId, DimensionFacts},
    tags::block_tags,
};

use super::portal::{PortalShape, is_frame};
use crate::{
    behaviour::{Behaviour, Plain},
    context::Actor,
    state::{AGE_15, BlockState, EAST, NORTH, Property, SOUTH, SupportType, UP, WATERLOGGED, WEST},
    world::{UPDATE_NONE, World},
};

/// `FireBlock.MAX_AGE`。
const MAX_AGE: i32 = 15;
/// 火的计划刻最短的延迟，再随机加 0 到 9。
const FIRE_TICK_DELAY: i32 = 30;
const FIRE_TICK_DELAY_SPREAD: i32 = 10;
/// `checkBurnOut` 的六个方向和机会的分母，按官方的顺序：东、西、下、上、北、南。
const BURN_OUT_CHANCES: [(Direction, i32); 6] = [
    (Direction::East, 300),
    (Direction::West, 300),
    (Direction::Down, 250),
    (Direction::Up, 250),
    (Direction::North, 300),
    (Direction::South, 300),
];

/// `FireBlock`。
pub(super) struct Fire;

/// `DimensionType.infiniburn()`：火在这些方块上不灭。主世界 `#infiniburn_overworld`
/// （地狱岩、岩浆块），下界 `#infiniburn_nether`（同上），末地 `#infiniburn_end`（再加基岩）。
///
/// `DimensionType.infiniburn()`: fire never goes out on these blocks.
const fn infiniburn(dimension: &DimensionFacts) -> BlockTag {
    match dimension.dim {
        DimId::Overworld => block_tags::INFINIBURN_OVERWORLD,
        DimId::Nether => block_tags::INFINIBURN_NETHER,
        DimId::End => block_tags::INFINIBURN_END,
    }
}

/// `INCREASED_FIRE_BURNOUT` 为真时 `checkBurnOut` 的分母少 50，旁边的方块烧得更快。
///
/// `checkBurnOut`'s chance shrinks by 50 under `INCREASED_FIRE_BURNOUT`.
const INCREASED_BURNOUT_BONUS: i32 = -50;

/// `SoulFireBlock`。
pub(super) struct SoulFire;

/// `PROPERTY_BY_DIRECTION`：火没有朝下的面。
const fn side_property(side: Direction) -> Option<Property<bool>> {
    match side {
        Direction::North => Some(NORTH),
        Direction::East => Some(EAST),
        Direction::South => Some(SOUTH),
        Direction::West => Some(WEST),
        Direction::Up => Some(UP),
        Direction::Down => None,
    }
}

/// `getIgniteOdds(state)`。
fn ignite_odds(state: BlockState) -> i32 {
    if state.try_get(WATERLOGGED) == Some(true) {
        return 0;
    }
    let block = state.block_id() as i32;
    FIRE_ODDS
        .iter()
        .find(|&&(id, _, _)| id == block)
        .map_or(0, |&(_, ignite, _)| ignite)
}

/// `FireBlock.canBurn`。
fn can_burn(state: BlockState) -> bool {
    ignite_odds(state) > 0
}

/// `isValidFireLocation`：旁边有能烧的方块。
fn is_valid_location(world: &World, pos: BlockPos) -> bool {
    Direction::ALL
        .into_iter()
        .any(|side| can_burn(world.block_state(pos.relative(side))))
}

/// `FireBlock.getStateForPlacement(level, pos)`：悬空的火贴在能烧的方块上。
fn fire_state(world: &World, pos: BlockPos) -> BlockState {
    let below_pos = pos.below();
    let default = BlockState(blocks::FIRE);
    if can_burn(world.block_state(below_pos))
        || world.is_face_sturdy(below_pos, Direction::Up, SupportType::Full)
    {
        return default;
    }
    Direction::ALL.into_iter().fold(default, |state, side| {
        side_property(side).map_or(state, |property| {
            state.with(property, can_burn(world.block_state(pos.relative(side))))
        })
    })
}

/// `SoulFireBlock.canSurviveOnBlock`。
fn is_soul_fire_base(state: BlockState) -> bool {
    state.is_tagged(block_tags::SOUL_FIRE_BASE_BLOCKS)
}

/// `BaseFireBlock.getState`。
pub(crate) fn state_at(world: &World, pos: BlockPos) -> BlockState {
    if is_soul_fire_base(world.block_state(pos.below())) {
        BlockState(blocks::SOUL_FIRE)
    } else {
        fire_state(world, pos)
    }
}

/// `BaseFireBlock.canBePlacedAt`：空气里放得住火，或者这里能点亮一个空的传送门框架。
pub(crate) fn can_be_placed_at(world: &World, pos: BlockPos, forward: Direction) -> bool {
    world.block_state(pos).is_air()
        && (state_at(world, pos).can_survive(world, pos) || is_portal(world, pos, forward))
}

/// `BaseFireBlock.isPortal`：旁边有框架方块时，按朝向的左手轴优先找空框架。
///
/// `BaseFireBlock.isPortal`: when a frame block is beside the cell, look for an empty portal
/// along the facing's left-hand axis.
fn is_portal(world: &World, pos: BlockPos, forward: Direction) -> bool {
    if !in_portal_dimension(world) {
        return false;
    }
    // 官方在 `Direction.values()` 里碰到第一块框架才取轴。水平朝向用左手轴，竖直朝向
    // `Direction.Plane.HORIZONTAL.getRandomAxis`：`nextInt(2)`，0 是 X，1 是 Z。
    //
    // Official picks the axis at the first frame in `Direction.values()`. Horizontal facing uses
    // the left-hand axis. Vertical facing uses `Direction.Plane.HORIZONTAL.getRandomAxis`:
    // `nextInt(2)`, 0 is X and 1 is Z.
    let mut axis = None;
    for side in Direction::ALL {
        if is_frame(world.block_state(pos.relative(side))) {
            axis = Some(if forward.axis().is_horizontal() {
                forward.counter_clockwise().axis()
            } else if world.random().next_int(2) == 0 {
                Axis::X
            } else {
                Axis::Z
            });
            break;
        }
    }
    axis.is_some_and(|axis| PortalShape::find_empty(world, pos, axis).is_some())
}

/// `getStateWithAge`。
fn state_with_age(world: &World, pos: BlockPos, age: i32) -> BlockState {
    let state = state_at(world, pos);
    if state.is(blocks::FIRE) {
        state.with(AGE_15, age)
    } else {
        state
    }
}

/// `BaseFireBlock.playerWillDestroy`：玩家打掉火时先放一团灭火的烟。
fn extinguish_by_player(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    player: &Actor,
) -> BlockState {
    world.level_event(1009, pos, 0);
    Plain.player_will_destroy(state, world, pos, player)
}

/// `BaseFireBlock.inPortalDimension`：只有主世界和下界能点出下界传送门，按维度键判断。
///
/// `BaseFireBlock.inPortalDimension`: only the overworld and the Nether light portals.
fn in_portal_dimension(world: &World) -> bool {
    matches!(world.dimension().dim, DimId::Overworld | DimId::Nether)
}

/// `BaseFireBlock.onPlace`：点燃传送门框架，或者放不住时灭掉。
fn on_place(state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
    if old.is_same_block(state) {
        return;
    }
    let portal = in_portal_dimension(world)
        .then(|| PortalShape::find_empty(world, pos, Axis::X))
        .flatten();
    // 世界方块事件拒绝生成传送门时，这团火当普通的火处理：放得住就留着。
    // A vetoed portal leaves this as ordinary fire, kept where it can survive.
    let portal = portal.filter(|shape| {
        let (min, max) = shape.bounds();
        !world.vetoes_portal(None, min, max, crate::block_hooks::PortalReason::Fire)
    });
    if let Some(shape) = portal {
        shape.create_portal_blocks(world);
    } else if !state.can_survive(world, pos) {
        world.remove_block(pos);
    }
}

/// `getFireTickDelay`：30 到 39 刻。
fn fire_tick_delay(world: &World) -> i32 {
    FIRE_TICK_DELAY + world.random().next_int(FIRE_TICK_DELAY_SPREAD)
}

/// `FireBlock.getBurnOdds`：含水的方块不会烧掉。
fn burn_odds(state: BlockState) -> i32 {
    if state.try_get(WATERLOGGED) == Some(true) {
        return 0;
    }
    let block = state.block_id() as i32;
    FIRE_ODDS
        .iter()
        .find(|&&(id, _, _)| id == block)
        .map_or(0, |&(_, _, burn)| burn)
}

/// `getIgniteOdds(level, pos)`：空气格旁边最容易点着的方块的点着概率。
fn ignite_odds_at(world: &World, pos: BlockPos) -> i32 {
    if !world.is_empty_block(pos) {
        return 0;
    }
    Direction::ALL
        .into_iter()
        .map(|side| ignite_odds(world.block_state(pos.relative(side))))
        .fold(0, i32::max)
}

/// 火在 `FireBlock.tick` 里自己熄灭（站不住、雨浇、烧尽）。世界方块事件拒绝时火留着，
/// 这一刻其余的流程和熄灭了一样照走，随机数的取法不变。
///
/// Fire going out inside `FireBlock.tick`. A vetoed fade keeps the fire; the rest of the
/// tick runs as if it went out, drawing the same random numbers.
fn go_out(world: &mut World, pos: BlockPos) {
    if !world.vetoes_fade(pos, BlockState::AIR) {
        world.remove_block(pos);
    }
}

/// `checkBurnOut`：旁边的方块按 `burnOdds` 烧掉，有时烧成火。
///
/// 世界方块事件在取完这一次的随机数之后、改方块之前；拒绝时这一格不烧，取数顺序和不拒绝时相同。
/// The world block event comes after this burn's draws and before the write, so a veto
/// keeps the block without changing the draw order.
fn check_burn_out(world: &mut World, fire: BlockPos, pos: BlockPos, chance: i32, age: i32) {
    let odds = burn_odds(world.block_state(pos));
    if world.random().next_int(chance) >= odds {
        return;
    }
    let old = world.block_state(pos);
    let ignited = if world.random().next_int(age + 10) < 5 && !world.is_raining_at(pos) {
        let new_age = (age + world.random().next_int(5) / 4).min(MAX_AGE);
        Some(state_with_age(world, pos, new_age))
    } else {
        None
    };
    if world.watches(crate::block_hooks::BURN)
        && world.vetoes(crate::block_hooks::BlockChange::Burn {
            fire,
            pos,
            previous: old,
            proposed: ignited.unwrap_or(BlockState::AIR),
        })
    {
        return;
    }
    // 拒绝点燃时这格 TNT 不烧，留着。 / A refused prime keeps the TNT unburnt.
    let tnt = old.is_a(BlockAncestor::TntBlock);
    if tnt
        && world.block_game_rules().tnt_explodes
        && world.vetoes_prime(None, pos, crate::block_hooks::PrimeCause::Fire)
    {
        return;
    }
    if let Some(fire) = ignited {
        world.set_block_and_update(pos, fire);
    } else {
        world.remove_block(pos);
    }
    if tnt {
        // `TntBlock.prime`：方块已经 `removeBlock` 了，这里只生成实体并放点燃声。
        // `TntBlock.prime`: the block is already `removeBlock`ed. This only spawns the entity
        // and plays the primed sound.
        world.spawn_tnt(pos, None);
    }
}

/// 周围 3×6×3（往上多四层）的空气格按概率点着，越往上越难。
fn spread(world: &mut World, pos: BlockPos, age: i32) {
    for dx in -1..=1 {
        for dz in -1..=1 {
            for dy in -1..=4 {
                if (dx, dy, dz) == (0, 0, 0) {
                    continue;
                }
                let rate = if dy > 1 { 100 + (dy - 1) * 100 } else { 100 };
                spread_to(world, pos, pos.offset(dx, dy, dz), rate, age);
            }
        }
    }
}

fn spread_to(world: &mut World, fire: BlockPos, target: BlockPos, rate: i32, age: i32) {
    let ignite = ignite_odds_at(world, target);
    if ignite <= 0 {
        return;
    }
    let odds = (ignite + 40 + world.difficulty_id() * 7) / (age + 30);
    // 官方先取 `nextInt(rate)`，再看目标格附近在不在下雨，两项都过了才放火。
    if odds > 0
        && world.random().next_int(rate) <= odds
        && !(world.is_raining() && world.is_near_rain(target))
    {
        let spread_age = (age + world.random().next_int(5) / 4).min(MAX_AGE);
        let state = state_with_age(world, target, spread_age);
        if world.watches(crate::block_hooks::IGNITE)
            && world.vetoes(crate::block_hooks::BlockChange::Ignite {
                fire,
                pos: target,
                previous: world.block_state(target),
                proposed: state,
            })
        {
            return;
        }
        world.set_block_and_update(target, state);
    }
}

impl Fire {
    /// `FireBlock.tick` 里火还在的部分：慢慢变老、烧掉旁边的方块、往外蔓延。
    /// 返回 `false` 表示火灭了，官方在这里返回。下雨灭火在调用方先判。
    fn burn(state: BlockState, world: &mut World, pos: BlockPos, infiniburn: bool) -> bool {
        let age = state.get(AGE_15);
        let new_age = (age + world.random().next_int(3) / 2).min(MAX_AGE);
        if age != new_age {
            world.set_block(pos, state.with(AGE_15, new_age), UPDATE_NONE);
        }
        if infiniburn {
            return true;
        }
        if !is_valid_location(world, pos) {
            if !world.is_face_sturdy(pos.below(), Direction::Up, SupportType::Full) || age > 3 {
                go_out(world, pos);
            }
            return false;
        }
        let burnt_out = age == MAX_AGE
            && world.random().next_int(4) == 0
            && !can_burn(world.block_state(pos.below()));
        if burnt_out {
            go_out(world, pos);
        }
        !burnt_out
    }
}

impl Behaviour for Fire {
    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        world.is_face_sturdy(pos.below(), Direction::Up, SupportType::Full)
            || is_valid_location(world, pos)
    }

    /// `FireBlock.tick`：先排下一次，再烧。不灭的方块按维度的 `infiniburn` 标签查；
    /// `increased_fire_burnout` 见 [`World::increased_fire_burnout`]。
    ///
    /// `FireBlock.tick`. The never-extinguishing base follows the dimension's
    /// `infiniburn` tag; see [`World::increased_fire_burnout`] for the burnout bonus.
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        world.causing(crate::block_hooks::Cause::Fire, |world| {
            burn_on(state, world, pos);
        });
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _direction: Direction,
        _neighbor_pos: BlockPos,
        _neighbor: BlockState,
    ) -> BlockState {
        if state.can_survive(world, pos) {
            state_with_age(world, pos, state.get(AGE_15))
        } else {
            BlockState::AIR
        }
    }

    /// `BaseFireBlock.onPlace` 之后不管火还在不在都排一个刻，换 `age` 时也一样。
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        on_place(state, world, pos, old);
        world.schedule_tick(pos, state.block(), fire_tick_delay(world));
    }

    fn player_will_destroy(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        player: &Actor,
    ) -> BlockState {
        extinguish_by_player(state, world, pos, player)
    }

    fn spawn_destroy_by_entity_particles(
        &self,
        _state: BlockState,
        _world: &mut World,
        _pos: BlockPos,
        _by_player: bool,
    ) {
    }
}

fn burn_on(state: BlockState, world: &mut World, pos: BlockPos) {
    world.schedule_tick(pos, state.block(), fire_tick_delay(world));
    if !world.can_spread_fire_around(pos) {
        return;
    }
    if !state.can_survive(world, pos) {
        go_out(world, pos);
    }
    let infiniburn = world
        .block_state(pos.below())
        .is_tagged(infiniburn(world.dimension()));
    // `FireBlock.tick` 的雨熄分支在变老之前：`nextFloat() < 0.2 + age * 0.03`。
    let age = state.get(AGE_15);
    if !infiniburn
        && world.is_raining()
        && world.is_near_rain(pos)
        && world.random().next_float() < 0.2 + age as f32 * 0.03
    {
        go_out(world, pos);
        return;
    }
    if !Fire::burn(state, world, pos, infiniburn) {
        return;
    }
    let age = state.get(AGE_15);
    let bonus = if world.increased_fire_burnout(pos) {
        INCREASED_BURNOUT_BONUS
    } else {
        0
    };
    for (side, chance) in BURN_OUT_CHANCES {
        check_burn_out(world, pos, pos.relative(side), chance + bonus, age);
    }
    spread(world, pos, age);
}

impl Behaviour for SoulFire {
    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        is_soul_fire_base(world.block_state(pos.below()))
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _direction: Direction,
        _neighbor_pos: BlockPos,
        _neighbor: BlockState,
    ) -> BlockState {
        if state.can_survive(world, pos) {
            state.default_state()
        } else {
            BlockState::AIR
        }
    }

    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        on_place(state, world, pos, old);
    }

    fn player_will_destroy(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        player: &Actor,
    ) -> BlockState {
        extinguish_by_player(state, world, pos, player)
    }

    fn spawn_destroy_by_entity_particles(
        &self,
        _state: BlockState,
        _world: &mut World,
        _pos: BlockPos,
        _by_player: bool,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::dimension::{END, NETHER, OVERWORLD};

    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// 每个维度的标签就是事实表里的 `infiniburn`；基岩只在末地的标签里。
    ///
    /// Each dimension's tag is its `infiniburn`; bedrock is only in the End's.
    #[test]
    fn infiniburn_follows_the_dimension() {
        for dimension in DimensionFacts::all() {
            assert_eq!(infiniburn(dimension).name, dimension.infiniburn);
        }
        let bedrock = BlockState(blocks::BEDROCK);
        assert!(bedrock.is_tagged(infiniburn(&END)));
        assert!(!bedrock.is_tagged(infiniburn(&OVERWORLD)));
        assert!(!bedrock.is_tagged(infiniburn(&NETHER)));
        assert!(BlockState(blocks::NETHERRACK).is_tagged(infiniburn(&NETHER)));
    }

    /// 基岩上一团老火、旁边没有能烧的：主世界里 `isValidFireLocation` 不成立就灭，
    /// 末地的基岩不灭火。
    ///
    /// An old fire on bedrock with nothing to burn goes out in the overworld but keeps
    /// burning in the End.
    #[test]
    fn fire_never_goes_out_on_end_bedrock() {
        let pos = BlockPos::new(0, 65, 0);
        for (dimension, burning) in [(&OVERWORLD, false), (&END, true)] {
            let mut level = TestLevel::new();
            level.dimension = dimension;
            level.set(pos.below(), BlockState(blocks::BEDROCK));
            let fire = BlockState(blocks::FIRE).with(AGE_15, MAX_AGE);
            level.set(pos, fire);
            let mut ticks = BlockTicks::new();
            Fire.tick(fire, &mut World::new(&mut level, &mut ticks), pos);
            assert_eq!(
                level.get(pos).is(blocks::FIRE),
                burning,
                "{}",
                dimension.key
            );
        }
    }
}
