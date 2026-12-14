//! 随机刻：官方 `ServerLevel.tickChunk` 里和方块有关的部分。
//!
//! 每个被模拟的区块每刻先掷 `speed` 次天气的骰子，再在每个有随机刻方块的区块段里随机挑 `speed` 格，
//! 调用这一格的 `randomTick` 和它的流体的 `randomTick`。挑格子用的是 `Level.randValue` 那个线性同余，
//! 方块自己的逻辑用 `Level.random`，两个都在 [`LevelRandom`](crate::random::LevelRandom) 里。

use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, tags::block_tags};

use crate::{
    entity::{Entity, KindPublic, minecart::player_bounds, mob::MobType, store::home_section_key},
    fluid,
    interact::{InteractionResult, Outcome, finish},
    level::Level,
    lightning_rod::LIGHTNING_ROD_RADIUS,
    shape::Aabb,
    sky,
    state::{BlockState, LAYERS, LEVEL_CAULDRON},
    ticks::BlockTicks,
    weather::Precipitation,
    world::World,
};

/// 游戏规则 `random_tick_speed` 的默认值：每个区块段每刻挑几格。
///
/// 运行时的速度从 [`crate::Level::block_game_rules`] 读。这个常数只是默认值，
/// 必须和生成表里的 `GameRules.RANDOM_TICK_SPEED` 一样。
///
/// Runtime speed comes from [`crate::Level::block_game_rules`]. This constant is only the
/// default and must match the generated `GameRules.RANDOM_TICK_SPEED`.
pub const DEFAULT_RANDOM_TICK_SPEED: i32 = 3;
/// 每次掷骰子有这么多分之一的机会碰一下天气。
const PRECIPITATION_CHANCE: i32 = 48;
/// `getBlockRandomPos` 的 `yMask`：区块段的 16 层。
const SECTION_Y_MASK: i32 = 15;
/// `ServerLevel.tickThunder` 的雷击骰子。
const LIGHTNING_CHANCE: i32 = 100_000;

/// `ServerLevel.tickChunk(chunk, tickSpeed)`：一个区块这一刻的随机刻。
pub fn tick_chunk(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    chunk: ChunkPos,
    speed: i32,
) -> Outcome {
    let mut world = World::new(level, ticks);
    tick_chunk_in(&mut world, chunk, speed);
    finish(world, InteractionResult::Pass)
}

/// 一组区块按顺序各跑一次 [`tick_chunk`]，共用一个方块世界，效果攒到最后一起交回。
/// 取数顺序和逐个调 [`tick_chunk`] 相同；省掉的是每个区块各建一次世界、各收一次效果。
///
/// [`tick_chunk`] for each chunk in order, sharing one block world, with the
/// effects collected once at the end. The random draws are the same as calling
/// [`tick_chunk`] one by one; what is saved is building a world and collecting
/// effects per chunk.
pub fn tick_chunks(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    chunks: &[ChunkPos],
    speed: i32,
) -> Outcome {
    let mut world = World::new(level, ticks);
    for &chunk in chunks {
        tick_chunk_in(&mut world, chunk, speed);
    }
    finish(world, InteractionResult::Pass)
}

fn tick_chunk_in(world: &mut World, chunk: ChunkPos, speed: i32) {
    let origin = BlockPos::new(chunk.x << 4, 0, chunk.z << 4);
    roll_precipitation(world, origin, speed);
    if speed > 0 {
        // 官方逐段问 `isRandomlyTicking`。这里一次问出整个区块的答案：绝大多数区块段
        // 没有会随机刻的方块，逐段问就是每个区块每刻白查二十来次。
        let mut ticking = world.randomly_ticking_sections(chunk);
        if ticking == 0 {
            return;
        }
        let first = world.min_y() >> 4;
        let last = world.max_y() >> 4;
        while ticking != 0 {
            // 连续落在不刻的格子上时只借一次区块。命中就交还借用，余下的格子逐次
            // 读取，不能把方块或流体可能改写的状态提前取好。
            // Borrow the chunk across misses only. Release it on a hit and read
            // remaining picks individually so block and fluid writes are visible.
            let mut hit = None;
            world.with_block_reader(&mut |read| {
                let random = world.level().random();
                while ticking != 0 {
                    let section_y = first + ticking.trailing_zeros() as i32;
                    if section_y > last {
                        return;
                    }
                    let base = BlockPos::new(origin.x, section_y << 4, origin.z);
                    for remaining in (0..speed).rev() {
                        let pos = random.block_random_pos(base, SECTION_Y_MASK);
                        let state = read(pos);
                        if state.is_randomly_ticking() || state.is_fluid_randomly_ticking() {
                            hit = Some((pos, state, base, remaining));
                            return;
                        }
                    }
                    ticking &= ticking - 1;
                }
            });
            let Some((pos, state, base, remaining)) = hit else {
                break;
            };
            tick_state(world, pos, state);
            tick_section(world, base, remaining);
            let index = ticking.trailing_zeros();
            // 方块往上长或烧时要读新掩码，只保留还没走到的段。
            // Growth or fire can reach higher sections. Keep only the unvisited bits.
            ticking = world.randomly_ticking_sections(chunk) & ((u32::MAX << index) << 1);
        }
    }
}

/// `ServerLevel.tickThunder(chunk)`：打雷时每个实体 ticking 区块掷一次骰子。
///
/// 命中后按 `findLightningTargetAround` 选落点：高度图、避雷针 POI、附近能看见天的活物。
/// 然后按 `SPAWN_MOBS` 和区域难度决定是不是骷髅陷阱，最后生成陷阱马和闪电。
/// 取数顺序照官方：`block_random_pos` → 没有避雷针且有活物时 `nextInt(list.size())` →
/// `nextDouble()`；新实体的构造随机数来自实体自己的随机源，不碰 `level.random`。
pub fn tick_thunder(level: &mut dyn Level, ticks: &mut BlockTicks, chunk: ChunkPos) -> Outcome {
    let mut world = World::new(level, ticks);
    tick_thunder_in(&mut world, chunk);
    finish(world, InteractionResult::Pass)
}

/// 一组区块按顺序各跑一次 [`tick_thunder`]，共用一个方块世界，效果攒到最后一起交回。
///
/// [`tick_thunder`] for each chunk in order, sharing one block world, with the
/// effects collected once at the end.
pub fn tick_thunder_chunks(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    chunks: &[ChunkPos],
) -> Outcome {
    let mut world = World::new(level, ticks);
    for &chunk in chunks {
        tick_thunder_in(&mut world, chunk);
    }
    finish(world, InteractionResult::Pass)
}

fn tick_thunder_in(world: &mut World, chunk: ChunkPos) {
    if world.is_raining() && world.is_thundering() {
        let origin = BlockPos::new(chunk.x << 4, 0, chunk.z << 4);
        if world.random().next_int(LIGHTNING_CHANCE) == 0 {
            let rolled = world.block_random_pos(origin, SECTION_Y_MASK);
            let target = lightning_target_around(world, rolled);
            if world.is_raining_at(target) {
                let effective = effective_difficulty(world, target);
                let trap = if world.block_game_rules().spawn_mobs {
                    let roll = world.random().next_double();
                    roll < f64::from(effective) * 0.01
                        && !world
                            .block_state(target.below())
                            .is_tagged(block_tags::LIGHTNING_RODS)
                } else {
                    false
                };
                if trap {
                    let position = Vec3::new(
                        f64::from(target.x),
                        f64::from(target.y),
                        f64::from(target.z),
                    );
                    let mut horse = Entity::by_mob_type(MobType::SkeletonHorse, position);
                    horse.with_mob(|_, mob| {
                        crate::entity::mob::skeleton_horse::set_trap(mob, true);
                        mob.age = 0;
                    });
                    world.spawn_entity(horse);
                }
                let position = Vec3::new(
                    f64::from(target.x) + 0.5,
                    f64::from(target.y),
                    f64::from(target.z) + 0.5,
                );
                let bolt = crate::entity::lightning::entity(position, trap);
                world.spawn_entity(bolt);
            }
        }
    }
}

/// `ServerLevel.findLightningTargetAround`：`MOTION_BLOCKING` 高度图 → 避雷针 POI →
/// 3 格外扩的竖直盒里随机挑一个活着的、能看见天的生活实体 → 高度图落点。
pub fn lightning_target_around(world: &World, rolled: BlockPos) -> BlockPos {
    let mut top = BlockPos::new(rolled.x, world.level().heightmap_y(rolled), rolled.z);
    if let Some(rod) = world.level().lightning_rod_near(top, LIGHTNING_ROD_RADIUS) {
        return rod;
    }
    let sky_top = BlockPos::new(top.x, world.max_y() + 1, top.z);
    let area = Aabb::new(
        f64::from(top.x) - 3.0,
        f64::from(top.y) - 3.0,
        f64::from(top.z) - 3.0,
        f64::from(sky_top.x + 1) + 3.0,
        f64::from(sky_top.y + 1) + 3.0,
        f64::from(sky_top.z + 1) + 3.0,
    );
    let mut candidates = Vec::new();
    world
        .level()
        .for_each_entity_in_section_order(area, &mut |public| {
            if !public.removed && matches!(&public.kind, KindPublic::Mob(mob) if mob.is_alive()) {
                let pos = public.block_position();
                if world.level().can_see_sky(pos) {
                    candidates.push((home_section_key(public.position), public.uid, pos));
                }
            }
        });
    let entity_count = candidates.len();
    world.level().for_each_player(&mut |player| {
        if player.alive && area.intersects(player_bounds(player)) {
            let pos = BlockPos::containing(player.position);
            if world.level().can_see_sky(pos) {
                candidates.push((home_section_key(player.position), player.uid, pos));
            }
        }
    });
    // 玩家和生物共用一次按段抽样；段内沿用区段查询的 uid 顺序。
    // Players and mobs share the sample in section order, using the section query's UID order within a section.
    if candidates.len() != entity_count {
        candidates.sort_unstable_by_key(|&(section, uid, _)| (section, uid));
    }
    if !candidates.is_empty() {
        let index = world.random().next_int(candidates.len() as i32) as usize;
        return candidates[index.min(candidates.len() - 1)].2;
    }
    if top.y == world.min_y() - 1 {
        top = top.above().above();
    }
    top
}

/// `DifficultyInstance.getEffectiveDifficulty()`：`ServerLevel.getCurrentDifficultyAt`。
fn effective_difficulty(world: &World, _pos: BlockPos) -> f32 {
    let clock = world.level().clock_ticks();
    let moon = world
        .level()
        .timelines()
        .moon_brightness_in(world.dimension(), clock);
    sky::effective_difficulty(world.difficulty_id(), clock, 0, moon)
}

/// `tickChunk` 开头的 `tickPrecipitation`：骰子掷中时挑一格看要不要结冰、积雪。
///
/// 晴天时只剩挑格子这一步，它会推进 `randValue`，后面挑的格子要和官方一样就不能省。
fn roll_precipitation(world: &mut World, origin: BlockPos, speed: i32) {
    for _ in 0..speed {
        if world.random().next_int(PRECIPITATION_CHANCE) == 0 {
            let pos = world.block_random_pos(origin, SECTION_Y_MASK);
            tick_precipitation(world, pos);
        }
    }
}

/// `ServerLevel.tickPrecipitation(pos)`，照官方顺序：结冰、积雪、炼药锅接雨接雪。
fn tick_precipitation(world: &mut World, pos: BlockPos) {
    let top = BlockPos::new(pos.x, world.level().heightmap_y(pos), pos.z);
    let below = top.below();
    // 官方只在 top 问一次 `getBiome`；`shouldFreeze` 和 `handlePrecipitation` 拿这个群系
    // 看 below 的温度，`shouldSnow` 看 top。
    // Vanilla asks `getBiome` once at top; `shouldFreeze` and `handlePrecipitation` use
    // that biome with below's temperature, `shouldSnow` with top's.
    let (below_facts, top_facts) = world.level().precipitation_facts_pair(top, below, top);
    if should_freeze(world, below, below_facts)
        && !world.vetoes_form(below, BlockState(blocks::ICE))
    {
        world.set_block_and_update(below, BlockState(blocks::ICE));
    }
    if !world.is_raining() {
        return;
    }
    let max_snow = world.block_game_rules().max_snow_accumulation_height;
    if max_snow > 0 && should_snow(world, top, top_facts) {
        let state = world.block_state(top);
        if state.is(blocks::SNOW) {
            let layers = state.get(LAYERS);
            if layers < max_snow.min(8) && !world.vetoes_form(top, state.with(LAYERS, layers + 1)) {
                // 官方还要 `pushEntitiesUp`，Bamboo 没有实体可以推。
                world.set_block_and_update(top, state.with(LAYERS, layers + 1));
            }
        } else if !world.vetoes_form(top, BlockState(blocks::SNOW)) {
            world.set_block_and_update(top, BlockState(blocks::SNOW));
        }
    }
    if below_facts.precipitation != Precipitation::None {
        handle_precipitation(world, below, below_facts.precipitation);
    }
}

/// `Biome.shouldFreeze(level, pos)`：暖得下雨不结冰，方块光太亮不结冰，必须是一格水源，
/// 而且四边也都是水（官方要求水块四周有水）。
fn should_freeze(world: &World, pos: BlockPos, facts: crate::weather::PrecipitationFacts) -> bool {
    if facts.warm_enough_to_rain || !in_world(world, pos) || world.block_light(pos) >= 10 {
        return false;
    }
    let state = world.block_state(pos);
    if !state.fluid().is_water() || !state.is_a(BlockAncestor::LiquidBlock) {
        return false;
    }
    [pos.west(), pos.east(), pos.north(), pos.south()]
        .into_iter()
        .all(|at| world.is_water_at(at))
}

/// `Biome.shouldSnow(level, pos)`：只有雪群系、方块光暗、空气或雪层、雪层放得住。
fn should_snow(world: &World, pos: BlockPos, facts: crate::weather::PrecipitationFacts) -> bool {
    if facts.precipitation != Precipitation::Snow || !in_world(world, pos) {
        return false;
    }
    if world.block_light(pos) >= 10 {
        return false;
    }
    let state = world.block_state(pos);
    if !state.is_air() && !state.is(blocks::SNOW) {
        return false;
    }
    BlockState(blocks::SNOW).can_survive(world, pos)
}

use crate::block_hooks::CauldronReason;

/// `Block.handlePrecipitation`：只有空锅和分层锅会接，别的方块是空实现。
fn handle_precipitation(world: &mut World, pos: BlockPos, kind: Precipitation) {
    let chance = match kind {
        Precipitation::Rain => 0.05_f32,
        Precipitation::Snow => 0.1_f32,
        Precipitation::None => return,
    };
    // `CauldronBlock.shouldHandlePrecipitation` 和 `LayeredCauldronBlock` 的第一件事都是取数。
    let state = world.block_state(pos);
    if !state.is(blocks::CAULDRON)
        && !state.is(blocks::WATER_CAULDRON)
        && !state.is(blocks::POWDER_SNOW_CAULDRON)
    {
        return;
    }
    if world.random().next_float() >= chance {
        return;
    }
    if state.is(blocks::CAULDRON) {
        let filled = if kind == Precipitation::Rain {
            BlockState(blocks::WATER_CAULDRON)
        } else {
            BlockState(blocks::POWDER_SNOW_CAULDRON)
        };
        if world.vetoes_cauldron(None, pos, state, filled, CauldronReason::NaturalFill) {
            return;
        }
        world.set_block_and_update(pos, filled);
        // `CauldronBlock.handlePrecipitation`：`gameEvent(null, BLOCK_CHANGE, pos)`，没有受影响状态。
        // `CauldronBlock.handlePrecipitation`: `gameEvent(null, BLOCK_CHANGE, pos)`, no state.
        cauldron_changed(world, pos, None);
        return;
    }
    let level = state.get(LEVEL_CAULDRON);
    let layered = if kind == Precipitation::Rain {
        state.is(blocks::WATER_CAULDRON)
    } else {
        state.is(blocks::POWDER_SNOW_CAULDRON)
    };
    if level < 3 && layered {
        let filled = state.cycle(LEVEL_CAULDRON);
        if world.vetoes_cauldron(None, pos, state, filled, CauldronReason::NaturalFill) {
            return;
        }
        world.set_block_and_update(pos, filled);
        // `LayeredCauldronBlock.handlePrecipitation`：`gameEvent(BLOCK_CHANGE, pos, Context.of(新状态))`。
        // `LayeredCauldronBlock.handlePrecipitation`: `BLOCK_CHANGE` with the new state.
        cauldron_changed(world, pos, Some(filled));
    }
}

/// 炼药锅接到雨雪之后没有来源的 `BLOCK_CHANGE`。
///
/// The sourceless `BLOCK_CHANGE` after a cauldron catches rain or snow.
fn cauldron_changed(world: &mut World, pos: BlockPos, affected_state: Option<BlockState>) {
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        crate::game_event::dispatch::EventContext {
            affected_state,
            ..Default::default()
        },
    );
}

fn in_world(world: &World, pos: BlockPos) -> bool {
    world.is_inside_build_height(pos.y)
}

/// 一个区块段里挑 `speed` 格做随机刻。返回有没有哪一格真的跑了方块或流体的随机刻。
///
/// 每格读状态都要等前一格的随机刻跑完（它可能改了这一格）。试过先挑好四格一起读，
/// 噪声地形上反而多了约 16% 指令：挑中的格子大多不随机刻，批量的簿记比省下的等待多。
/// 这里和下面的 [`tick_one`] 强制内联进区块循环，省掉每格两次调用。
///
/// Pick `speed` cells in one section and random-tick them. Returns whether any cell
/// actually ran a block or fluid random tick.
///
/// Each read waits for the cell before it to finish its random tick (that may change
/// this cell). Picking four cells first and reading them together cost about 16% more
/// instructions on noise terrain: most picked cells do not random-tick, and the batch
/// bookkeeping outweighed the waits it saved. This and [`tick_one`] are forced inline
/// into the chunk loop, which drops two calls per cell.
#[inline(always)]
fn tick_section(world: &mut World, origin: BlockPos, speed: i32) -> bool {
    let mut ran = false;
    for _ in 0..speed {
        let pos = world.block_random_pos(origin, SECTION_Y_MASK);
        ran |= tick_one(world, pos);
    }
    ran
}

/// 选中的一格：方块的 `randomTick`，再是开始时那个状态的流体的 `randomTick`。
/// 返回有没有跑随机刻。
/// The picked cell: the block's `randomTick`, then the `randomTick` of the fluid of the
/// state it started with. Returns whether a random tick ran.
#[inline(always)]
fn tick_one(world: &mut World, pos: BlockPos) -> bool {
    let state = world.block_state(pos);
    tick_state(world, pos, state)
}

/// [`tick_one`] 读到状态以后的部分。返回有没有跑随机刻。
/// The part of [`tick_one`] after the state is read. Returns whether a random tick ran.
#[inline(always)]
fn tick_state(world: &mut World, pos: BlockPos, state: BlockState) -> bool {
    let block = state.is_randomly_ticking();
    if block {
        state.random_tick(world, pos);
    }
    let fluid = state.is_fluid_randomly_ticking();
    if fluid {
        fluid::random_tick(world, pos, state.fluid());
    }
    block || fluid
}

/// 只对 `pos` 这一格做一次随机刻，和 `tickChunk` 选中这一格时做的事相同。oracle 用它逐个方块比较。
pub fn random_tick(level: &mut dyn Level, ticks: &mut BlockTicks, pos: BlockPos) -> Outcome {
    let mut world = World::new(level, ticks);
    tick_one(&mut world, pos);
    finish(world, InteractionResult::Pass)
}

#[cfg(test)]
#[test]
fn sparse_sections_consume_the_same_draws_as_an_upward_scan() {
    use crate::testing::TestLevel;

    let chunk = ChunkPos::new(0, 0);
    let origin = BlockPos::new(0, 0, 0);
    let run = |scan: bool| {
        let mut level = TestLevel::new();
        for y in [-64, 16, 304] {
            level.set(BlockPos::new(3, y, 6), BlockState(blocks::GRASS_BLOCK));
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for speed in [0, 1, 3, 32, 128] {
            if scan {
                roll_precipitation(&mut world, origin, speed);
                for sy in (world.min_y() >> 4)..=(world.max_y() >> 4) {
                    if world.level().is_randomly_ticking_section(chunk, sy) {
                        tick_section(&mut world, BlockPos::new(0, sy << 4, 0), speed);
                    }
                }
            } else {
                tick_chunk_in(&mut world, chunk, speed);
            }
        }
        (
            world.random().seed(),
            std::array::from_fn::<_, 8, _>(|_| world.block_random_pos(origin, SECTION_Y_MASK)),
        )
    };
    assert_eq!(run(false), run(true));
}

#[cfg(test)]
#[test]
fn growth_activates_the_next_section_before_drawing_again() {
    use crate::{random::LevelRandom, state::AGE_15, testing::TestLevel};

    let origin = BlockPos::new(0, 0, 0);
    let (seed, pos, draws) = (0..1024)
        .find_map(|seed| {
            let draws = LevelRandom::new(seed);
            if (0..3).any(|_| draws.source().next_int(PRECIPITATION_CHANCE) == 0) {
                return None;
            }
            let pos = draws.block_random_pos(origin, SECTION_Y_MASK);
            (pos.y == 15).then_some((seed, pos, draws))
        })
        .unwrap();
    let mut level = TestLevel::new();
    level.random = LevelRandom::new(seed);
    level.set(pos, BlockState(blocks::SUGAR_CANE).with(AGE_15, 15));
    let mut ticks = BlockTicks::new();
    tick_chunk(&mut level, &mut ticks, pos.chunk(), 3);
    assert!(level.get(pos.above()).is(blocks::SUGAR_CANE));
    // 原段还剩两格，新长出来的那段要抽三格。
    // Two picks remain in the original section and three in the newly active one.
    for _ in 0..5 {
        draws.block_random_pos(origin, SECTION_Y_MASK);
    }
    assert_eq!(
        level.random.block_random_pos(origin, SECTION_Y_MASK),
        draws.block_random_pos(origin, SECTION_Y_MASK)
    );
}

#[cfg(test)]
mod precipitation_tests {
    use super::*;
    use crate::{BlockTicks, game_event::GameEvent, testing::TestLevel};

    /// 掷中 `chance` 的雨落进锅里：空锅变一层水锅、发没有状态的 `BLOCK_CHANGE`；一层水锅
    /// 涨到两层、`BLOCK_CHANGE` 带新状态。三层的锅不变，也不发事件。
    ///
    /// Rain that passes the `chance` roll: an empty cauldron becomes a one-level water
    /// cauldron with a stateless `BLOCK_CHANGE`; one level rises to two with the new state.
    /// A full cauldron stays put and posts nothing.
    #[test]
    fn rain_in_a_cauldron_posts_block_change() {
        let pos = BlockPos::new(0, 64, 0);
        let one = BlockState(blocks::WATER_CAULDRON);
        let two = one.with(LEVEL_CAULDRON, 2);
        let full = one.with(LEVEL_CAULDRON, 3);
        for (before, after, affected) in [
            (BlockState(blocks::CAULDRON), one, None),
            (one, two, Some(two)),
            (full, full, None),
        ] {
            // 找一个第一次 `nextFloat` 小于 0.05 的种子，让雨一定落进去。
            // Find a seed whose first `nextFloat` is below 0.05 so the rain lands.
            let seed = (0_i64..)
                .find(|&seed| crate::LegacyRandom::new(seed).next_float() < 0.05)
                .expect("a seed that catches rain");
            let mut level = TestLevel::new();
            level.set(pos, before);
            level.random().source().set_seed(seed);
            level.enable_game_event_log();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            handle_precipitation(&mut world, pos, Precipitation::Rain);
            assert_eq!(world.block_state(pos), after);
            drop(world);
            let events: Vec<_> = level
                .take_game_event_log()
                .into_iter()
                .map(|(event, at, context)| (event, at, context.affected_state))
                .collect();
            let expected = if before == after {
                Vec::new()
            } else {
                vec![(
                    GameEvent::BlockChange,
                    crate::world::block_center_public(pos),
                    affected,
                )]
            };
            assert_eq!(events, expected, "{before:?}");
        }
    }
}

#[cfg(test)]
mod thunder_tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};
    use mc_bamboo_data::blocks;

    /// 有避雷针时 `findLightningTargetAround` 直接返回，不取活物列表的 `nextInt`；
    /// 雷击那一次只消耗 `nextInt(100000)`、`block_random_pos` 和 `nextDouble()`。
    #[test]
    fn rod_skips_the_living_entity_draw() {
        let mut level = TestLevel::new();
        level.set(BlockPos::new(0, 63, 0), BlockState(blocks::LIGHTNING_ROD));
        let before = level.random().source().seed();
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        let top = BlockPos::new(0, 64, 0);
        assert_eq!(
            world.level().lightning_rod_near(top, LIGHTNING_ROD_RADIUS),
            Some(BlockPos::new(0, 64, 0))
        );
        let _ = world.random().next_int(LIGHTNING_CHANCE);
        let _ = world.block_random_pos(BlockPos::new(0, 0, 0), SECTION_Y_MASK);
        let _ = world.random().next_double();
        let expected = world.level().random().source().seed();
        assert_ne!(before, expected);
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    use crate::{BlockTicks, LevelRandom, state::AGE_15, testing::TestLevel};

    /// 逐段走掩码里的段，每段之后按 `tick` 交回的新掩码只跳过已经走过的段。
    /// Walk the sections in the mask, skipping only visited heights of the mask `tick`
    /// returns after each section.
    fn tick_sections(first: i32, last: i32, mut mask: u32, mut tick: impl FnMut(i32) -> u32) {
        while mask != 0 {
            let index = mask.trailing_zeros();
            let section_y = first + index as i32;
            if section_y > last {
                break;
            }
            mask = tick(section_y) & u32::MAX.checked_shl(index + 1).unwrap_or(0);
        }
    }

    /// 原来的写法：每段之后都重查掩码。
    /// The previous way: refresh the mask after every section.
    fn tick_chunk_refreshing_every_section(world: &mut World, chunk: ChunkPos, speed: i32) {
        let origin = BlockPos::new(chunk.x << 4, 0, chunk.z << 4);
        roll_precipitation(world, origin, speed);
        let (first, last) = (world.min_y() >> 4, world.max_y() >> 4);
        tick_sections(
            first,
            last,
            world.randomly_ticking_sections(chunk),
            |section_y| {
                let section_origin = BlockPos::new(origin.x, section_y << 4, origin.z);
                tick_section(world, section_origin, speed);
                world.randomly_ticking_sections(chunk)
            },
        );
    }

    /// 跑完之后的方块和两条随机序列。
    /// Blocks and both random sequences after a run.
    fn outcome(level: &TestLevel) -> (Vec<(BlockPos, BlockState)>, i64, BlockPos) {
        let mut blocks: Vec<_> = level.blocks_snapshot().into_iter().collect();
        blocks.sort_unstable_by_key(|&(pos, _)| (pos.x, pos.y, pos.z));
        let next_pick = level.random.block_random_pos(BlockPos::new(0, 0, 0), 15);
        (blocks, level.random.source().seed(), next_pick)
    }

    /// 一个区块段顶上一株长满的仙人掌往上长进空着的那一段，那一段就开始有随机刻；
    /// 草方块盖在仙人掌旁边，一部分压在石头下面。速度调到每段两万格，几乎每格都会挑到。
    /// 跳过没跑过随机刻的段的掩码，和每段都重查的结果逐格、逐个随机数相同，
    /// 而且上面那一段真的跑过（新长出的仙人掌也长了岁数）。
    ///
    /// A full-grown cactus at the top of one section grows into the empty section above,
    /// which then starts random ticking; grass lies around it, partly under stone. At
    /// twenty thousand picks per section nearly every cell is picked. Skipping the mask
    /// lookup after sections where nothing ticked gives the same blocks and the same
    /// random numbers as refreshing it after every section, and the upper section did
    /// run (the new cactus aged).
    #[test]
    fn skipped_mask_lookups_match_refreshing_every_section() {
        let chunk = ChunkPos::new(0, 0);
        let cactus = BlockPos::new(5, 79, 9);
        let build = || {
            let mut level = TestLevel::new();
            level.random = LevelRandom::new(20_261_214);
            for x in 0..16 {
                for z in 0..16 {
                    level.set(BlockPos::new(x, 70, z), BlockState(blocks::DIRT));
                    let top = if (x + z) % 3 == 0 {
                        blocks::DIRT
                    } else {
                        blocks::GRASS_BLOCK
                    };
                    level.set(BlockPos::new(x, 71, z), BlockState(top));
                    if x % 4 == 0 {
                        level.set(BlockPos::new(x, 72, z), BlockState(blocks::STONE));
                    }
                }
            }
            level.set(cactus.below(), BlockState(blocks::SAND));
            level.set(cactus, BlockState(blocks::CACTUS).with(AGE_15, 15));
            level
        };
        let run = |skipping: bool| {
            let mut level = build();
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                for _ in 0..2 {
                    if skipping {
                        tick_chunk_in(&mut world, chunk, 20_000);
                    } else {
                        tick_chunk_refreshing_every_section(&mut world, chunk, 20_000);
                    }
                }
            }
            outcome(&level)
        };
        let skipping = run(true);
        assert_eq!(skipping, run(false));
        let grown = skipping.0.iter().find(|&&(pos, _)| pos == cactus.above());
        assert!(
            grown.is_some_and(|&(_, state)| state.is(blocks::CACTUS) && state.get(AGE_15) > 0),
            "the cactus grew into the next section and aged there: {grown:?}"
        );
    }
}
