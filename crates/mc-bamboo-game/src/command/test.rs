//! `/test`：官方 `TestCommand`（专用服上注册的那部分，`export*` 只在开发环境注册，不做）。
//!
//! 测试的选法照 `TestFinder`：按注册名通配（`ResourceSelectorArgument`）、上一轮失败的
//! （`FailedTestTracker`）、最近的、看着的和附近的测试实例方块（`StructureUtils` 走 POI 找）。
//! 测试只在主世界跑：测试的 `dimension` 不是主世界时照官方找不到维度的路径报失败。
//!
//! `/test`: vanilla `TestCommand` (the part registered on a dedicated server; `export*` is only
//! registered in development and is not done). Tests are chosen as `TestFinder` does: by
//! registered-name wildcard (`ResourceSelectorArgument`), last run's failures
//! (`FailedTestTracker`), and the nearest, looked-at and nearby test instance blocks
//! (`StructureUtils` searches the POI). Tests only run in the overworld; a test whose
//! `dimension` is another one fails like vanilla's missing-level path.

use std::sync::Arc;

use mc_bamboo_blocks::{BlockState, World, world::UPDATE_ALL};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    packet::play::GameTestHighlightPos,
    text::{Color, Component, TranslateArg},
};

use super::{
    CommandWorld,
    feedback::{self, CommandFail, fail, fail_with},
    source,
};
use crate::{
    gametest::{
        registry::{Instance, Registry},
        runner::{self, Layout, Request, Retry, Run},
    },
    global::Global,
    inbound::PlayerId,
    region::{Region, block_entity_cell},
};

/// `StructureUtils.DEFAULT_TEST_RADIUS`：附近、看着和 `clearall` 的默认搜索半径。
///
/// `StructureUtils.DEFAULT_TEST_RADIUS`: the default search radius of nearby, looked-at and
/// `clearall`.
const DEFAULT_RADIUS: i32 = 250;

/// `TestFinder.Builder.nearest` 的搜索半径。 / The search radius of `TestFinder.Builder.nearest`.
const NEAREST_RADIUS: i32 = 15;

/// `TestCommand.TEST_POS_RANGE`... `/test create` 一边最长 48。 / The longest side of `/test create`.
const MAX_CREATE_SIZE: i32 = 48;

/// `run` 不带参数时每行的测试数。 / Tests per row when `run` gets no argument.
const DEFAULT_PER_ROW: i32 = 8;

fn registry(global: &Global) -> Arc<Registry> {
    global.packs.data.game_tests().clone()
}

fn int(parsed: &ParsedCommand, name: &str) -> Option<i32> {
    parsed.get(name).and_then(Value::as_integer)
}

fn boolean(parsed: &ParsedCommand, name: &str) -> Option<bool> {
    parsed.get(name).and_then(Value::as_bool)
}

/// 测试都在主世界的岛上跑。 / Tests run on the overworld island.
fn overworld<'a>(world: &'a mut CommandWorld<'_>) -> &'a mut Region {
    world.region_or_blank(DimId::Overworld)
}

/// Apache `FilenameUtils.wildcardMatch(name, pattern)`（区分大小写）：`*` 配任意串，`?` 配
/// 一个字符。
///
/// Apache `FilenameUtils.wildcardMatch(name, pattern)` (case-sensitive): `*` matches any run,
/// `?` one character.
pub(crate) fn wildcard_match(name: &str, pattern: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let (mut n, mut p) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                n += 1;
                p += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// `ResourceSelectorArgument.getSelectedResources`：按注册表顺序选出和模式匹配的测试；一个都
/// 没有时报 `argument.resource_selector.not_found`。
///
/// `ResourceSelectorArgument.getSelectedResources`: the tests matching the pattern in registry
/// order; none reports `argument.resource_selector.not_found`.
fn selected(
    global: &Global,
    parsed: &ParsedCommand,
) -> Result<Vec<(String, Arc<Instance>)>, CommandFail> {
    let pattern = parsed
        .get("tests")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let found: Vec<_> = registry(global)
        .instances
        .iter()
        .filter(|(name, _)| wildcard_match(name, pattern))
        .cloned()
        .collect();
    if found.is_empty() {
        return Err(fail_with(
            "argument.resource_selector.not_found",
            [pattern.into(), "minecraft:test_instance".into()],
        ));
    }
    Ok(found)
}

/// `StructureUtils.findTestBlocks`：POI 里半径内的测试实例方块。
///
/// `StructureUtils.findTestBlocks`: the test instance blocks within the radius in the POI.
fn find_test_blocks(region: &Region, center: BlockPos, radius: i32) -> Vec<BlockPos> {
    let Some(kind) = mc_bamboo_world::poi::poi_for_state(blocks::TEST_INSTANCE_BLOCK) else {
        return Vec::new();
    };
    region.poi.find_all(
        |found| found == kind,
        |_| true,
        center,
        radius,
        mc_bamboo_world::poi::Occupancy::Any,
    )
}

/// 来源位置所在的格。 / The cell of the source position.
fn source_cell(region: &Region, id: PlayerId) -> BlockPos {
    BlockPos::containing(source::position_of(region, id))
}

/// 来源是玩家时，那名玩家的眼睛位置和朝向。
///
/// The eye position and rotation of the source player, when the source is one.
fn source_view(region: &Region, id: PlayerId) -> Option<(PlayerId, Vec3, f32, f32)> {
    let player = match source::of(region, id).entity {
        Some(source::Entity::Player(player)) => player,
        _ => return None,
    };
    let state = region.players.get(&player)?;
    let position = state.position();
    let eye = Vec3::new(position.x, position.y + state.eye_height(), position.z);
    Some((player, eye, state.yaw, state.pitch))
}

/// 已有测试实例方块的数据和几何。 / An existing test instance block's data and geometry.
fn block_layout(region: &Region, registry: &Registry, pos: BlockPos) -> Option<Layout> {
    let data = crate::test_block_editor::get(region, pos)?;
    let instance = data
        .test
        .as_deref()
        .and_then(|name| registry.instance(name));
    Some(runner::layout_of(pos, &data, instance.map(Arc::as_ref)))
}

/// `TestFinder.Builder.lookedAt` → `StructureUtils.lookedAtTestPos`：视线 250 格内穿过结构框的
/// 测试里离来源最近的那个。
///
/// `TestFinder.Builder.lookedAt` → `StructureUtils.lookedAtTestPos`: of the tests whose
/// structure box the 250-block line of sight crosses, the one nearest to the source.
fn looked_at(region: &Region, registry: &Registry, id: PlayerId) -> Vec<BlockPos> {
    let Some((_, eye, yaw, pitch)) = source_view(region, id) else {
        return Vec::new();
    };
    let look = crate::player_weapon::view_vector(pitch, yaw);
    let end = Vec3::new(
        eye.x + look.x * 250.0,
        eye.y + look.y * 250.0,
        eye.z + look.z * 250.0,
    );
    let origin = source_cell(region, id);
    let mut hits: Vec<BlockPos> = find_test_blocks(region, origin, DEFAULT_RADIUS)
        .into_iter()
        .filter(|&pos| {
            block_layout(region, registry, pos).is_some_and(|layout| {
                let (min, max) = layout.structure_box();
                segment_hits_box(eye, end, min, max)
            })
        })
        .collect();
    hits.sort_by_key(|pos| dist_sqr(*pos, origin));
    hits.truncate(1);
    hits
}

fn dist_sqr(a: BlockPos, b: BlockPos) -> i64 {
    let (dx, dy, dz) = (
        i64::from(a.x) - i64::from(b.x),
        i64::from(a.y) - i64::from(b.y),
        i64::from(a.z) - i64::from(b.z),
    );
    dx * dx + dy * dy + dz * dz
}

/// `AABB.clip(from, to).isPresent()`：线段碰不碰得到方块框（最大端加 1）。
///
/// `AABB.clip(from, to).isPresent()`: whether the segment reaches the block box (max end + 1).
fn segment_hits_box(from: Vec3, to: Vec3, min: BlockPos, max: BlockPos) -> bool {
    let low = [f64::from(min.x), f64::from(min.y), f64::from(min.z)];
    let high = [
        f64::from(max.x) + 1.0,
        f64::from(max.y) + 1.0,
        f64::from(max.z) + 1.0,
    ];
    let start = [from.x, from.y, from.z];
    let delta = [to.x - from.x, to.y - from.y, to.z - from.z];
    let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
    for axis in 0..3 {
        if delta[axis] == 0.0 {
            if start[axis] < low[axis] || start[axis] > high[axis] {
                return false;
            }
            continue;
        }
        let a = (low[axis] - start[axis]) / delta[axis];
        let b = (high[axis] - start[axis]) / delta[axis];
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter > exit {
            return false;
        }
    }
    true
}

/// 测试位置的找法：官方 `TestPosFinder`。 / How test positions are found: vanilla `TestPosFinder`.
#[derive(Debug, Clone, Copy)]
enum Positions {
    Nearest,
    LookedAt,
    Nearby,
    Radius(i32),
}

fn find_positions(
    region: &Region,
    registry: &Registry,
    id: PlayerId,
    how: Positions,
) -> Vec<BlockPos> {
    let origin = source_cell(region, id);
    match how {
        Positions::Nearest => {
            // `Stream.min(comparingInt(distManhattan))`：并列时留先遇到的。
            // `Stream.min(comparingInt(distManhattan))`: ties keep the first met.
            let mut best: Option<(i64, BlockPos)> = None;
            for pos in find_test_blocks(region, origin, NEAREST_RADIUS) {
                let distance = (i64::from(pos.x) - i64::from(origin.x)).abs()
                    + (i64::from(pos.y) - i64::from(origin.y)).abs()
                    + (i64::from(pos.z) - i64::from(origin.z)).abs();
                if best.is_none_or(|(known, _)| distance < known) {
                    best = Some((distance, pos));
                }
            }
            best.map(|(_, pos)| pos).into_iter().collect()
        }
        Positions::LookedAt => looked_at(region, registry, id),
        Positions::Nearby => find_test_blocks(region, origin, DEFAULT_RADIUS),
        Positions::Radius(radius) => find_test_blocks(region, origin, radius),
    }
}

/// `TestCommand.verifyStructureExists`。
fn structure_exists(region: &mut Region, id: PlayerId, structure: &str) -> bool {
    if region.global.templates.get(structure).is_some() {
        return true;
    }
    feedback::send_failure(
        region,
        id,
        &Component::translate(
            "commands.test.error.structure_not_found",
            [structure.into()],
        ),
    );
    false
}

/// 测试的维度不是主世界时照官方 `getLevel == null` 报失败。
///
/// A test outside the overworld fails like vanilla's `getLevel == null`.
fn dimension_ok(region: &mut Region, id: PlayerId, instance: &Instance) -> bool {
    if instance.dimension == "minecraft:overworld" {
        return true;
    }
    feedback::send_failure(
        region,
        id,
        &Component::text(format!(
            "Could not resolve level for dimension: {}",
            instance.dimension
        )),
    );
    false
}

/// `TestCommand.createGameTestInfo`：一格测试实例方块变成一个要跑的测试。
///
/// `TestCommand.createGameTestInfo`: one test instance block becomes a test to run.
fn request_at(
    region: &mut Region,
    registry: &Registry,
    id: PlayerId,
    pos: BlockPos,
) -> Option<Request> {
    let Some(data) = crate::test_block_editor::get(region, pos) else {
        feedback::send_failure(
            region,
            id,
            &Component::translate(
                "commands.test.error.test_instance_not_found.position",
                [pos.x.into(), pos.y.into(), pos.z.into()],
            ),
        );
        return None;
    };
    let found = data.test.as_deref().and_then(|name| {
        registry
            .instance(name)
            .map(|instance| (name.to_owned(), instance.clone()))
    });
    let Some((name, instance)) = found else {
        feedback::send_failure(
            region,
            id,
            &Component::translate(
                "commands.test.error.non_existant_test",
                [test_name(&data.test)],
            ),
        );
        return None;
    };
    if !dimension_ok(region, id, &instance) {
        return None;
    }
    // `be.getRotation()`：测试的旋转再转上方块数据的旋转。
    // `be.getRotation()`: the test's rotation turned by the block data's.
    let rotation = (instance.rotation + data.rotation) % 4;
    if !structure_exists(region, id, &instance.structure) {
        return None;
    }
    Some(Request {
        name,
        instance,
        pos: Some(pos),
        rotation,
    })
}

/// `TestInstanceBlockEntity.getTestName`：测试键的字面文本，没有时是 `INVALID_TEST_NAME`。
///
/// `TestInstanceBlockEntity.getTestName`: the test key as literal text, `INVALID_TEST_NAME`
/// without one.
fn test_name(test: &Option<String>) -> TranslateArg {
    match test {
        Some(name) => name.as_str().into(),
        None => Component::translate("test_instance_block.invalid_test", []).into(),
    }
}

/// `TestCommand.toGameTestInfo`：登记的测试变成要跑的测试（结构不存在的跳过）。
///
/// `TestCommand.toGameTestInfo`: registered tests become tests to run (skipping a missing
/// structure).
fn requests_of(
    region: &mut Region,
    id: PlayerId,
    tests: &[(String, Arc<Instance>)],
    rotation: u8,
) -> Vec<Request> {
    let mut out = Vec::with_capacity(tests.len());
    for (name, instance) in tests {
        if !structure_exists(region, id, &instance.structure) || !dimension_ok(region, id, instance)
        {
            continue;
        }
        out.push(Request {
            name: name.clone(),
            instance: instance.clone(),
            pos: None,
            rotation,
        });
    }
    out
}

/// `TestCommand.createTestPositionAround`：来源脚下那一列的 `WORLD_SURFACE` 高度，往南 3 格。
///
/// `TestCommand.createTestPositionAround`: the `WORLD_SURFACE` height of the source's column,
/// 3 blocks south.
fn test_position_around(region: &Region, id: PlayerId) -> BlockPos {
    let base = match source_view(region, id) {
        Some((player, ..)) => region.players.get(&player).map_or_else(
            || source_cell(region, id),
            |state| BlockPos::containing(state.position()),
        ),
        None => source_cell(region, id),
    };
    let surface = region
        .chunks
        .column_height(
            mc_bamboo_world::chunk::HeightmapKind::WorldSurface,
            base.x,
            base.z,
        )
        .unwrap_or(base.y);
    BlockPos::new(base.x, surface, base.z + 3)
}

/// `TestCommand.run`：停下之前的，没有测试时报 `no_tests`，否则清掉失败记录、报开跑并按网格放。
///
/// `TestCommand.run`: stop the previous run; with no tests report `no_tests`, otherwise forget
/// the failures, report the start and place on the grid.
fn run(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    positions: Option<Positions>,
    tests: &[(String, Arc<Instance>)],
    plan: Plan,
) -> Result<(), CommandFail> {
    let Plan {
        retry,
        rotation_steps,
        per_row,
    } = plan;
    let registry = registry(global);
    let region = overworld(world);
    runner::stop(global, region);
    let rotation = u8::try_from(rotation_steps)
        .ok()
        .filter(|steps| *steps < 4)
        .ok_or_else(|| fail("command.failed"))?;
    let mut requests = Vec::new();
    if let Some(how) = positions {
        for pos in find_positions(region, &registry, id, how) {
            requests.extend(request_at(region, &registry, id, pos));
        }
    }
    requests.extend(requests_of(region, id, tests, rotation));
    if requests.is_empty() {
        feedback::success(
            region,
            id,
            Component::translate("commands.test.no_tests", []),
            false,
        );
        feedback::set_result(0);
        return Ok(());
    }
    global.game_tests.failed.clear();
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.test.run.running",
            [(requests.len() as i32).into()],
        ),
        false,
    );
    let origin = test_position_around(region, id);
    runner::start(
        global,
        region,
        Run {
            source: id,
            tests: requests,
            retry,
            grid: Some((origin, per_row)),
        },
    );
    feedback::set_result(1);
    Ok(())
}

/// 一次运行的重试和摆放：`RetryOptions`、`rotationSteps`、`testsPerRow`。
///
/// One run's retries and layout: `RetryOptions`, `rotationSteps`, `testsPerRow`.
#[derive(Debug, Clone, Copy)]
struct Plan {
    retry: Retry,
    rotation_steps: i32,
    per_row: i32,
}

/// `runWithRetryOptions` 的三个层次：次数、是否到失败为止。
///
/// The `runWithRetryOptions` levels: the count and whether to stop at a failure.
fn retry_of(parsed: &ParsedCommand) -> Retry {
    match int(parsed, "numberOfTimes") {
        Some(tries) => Retry {
            tries,
            halt_on_failure: boolean(parsed, "untilFailed").unwrap_or(false),
        },
        None => Retry::NONE,
    }
}

fn layout_of_run(parsed: &ParsedCommand) -> (i32, i32) {
    (
        int(parsed, "rotationSteps").unwrap_or(0),
        int(parsed, "testsPerRow").unwrap_or(DEFAULT_PER_ROW),
    )
}

/// `/test run <tests> [numberOfTimes [untilFailed [rotationSteps [testsPerRow]]]]`。
pub(super) fn run_selected(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let tests = selected(global, parsed)?;
    let (rotation, per_row) = layout_of_run(parsed);
    run(
        global,
        world,
        id,
        None,
        &tests,
        Plan {
            retry: retry_of(parsed),
            rotation_steps: rotation,
            per_row,
        },
    )
}

/// `/test runmultiple <tests> [amount]`：`createMultipleCopies(amount)` 把整份选择重复几遍。
///
/// `/test runmultiple <tests> [amount]`: `createMultipleCopies(amount)` repeats the whole
/// selection.
pub(super) fn run_multiple(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let tests = selected(global, parsed)?;
    let amount = int(parsed, "amount").unwrap_or(1).max(0) as usize;
    let copies: Vec<_> = (0..amount).flat_map(|_| tests.iter().cloned()).collect();
    run(
        global,
        world,
        id,
        None,
        &copies,
        Plan {
            retry: Retry::NONE,
            rotation_steps: 0,
            per_row: DEFAULT_PER_ROW,
        },
    )
}

/// `/test runclosest`。
pub(super) fn run_closest(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    run(
        global,
        world,
        id,
        Some(Positions::Nearest),
        &[],
        Plan {
            retry: retry_of(parsed),
            rotation_steps: 0,
            per_row: DEFAULT_PER_ROW,
        },
    )
}

/// `/test runthat`。
pub(super) fn run_that(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    run(
        global,
        world,
        id,
        Some(Positions::LookedAt),
        &[],
        Plan {
            retry: retry_of(parsed),
            rotation_steps: 0,
            per_row: DEFAULT_PER_ROW,
        },
    )
}

/// `/test runthese`。
pub(super) fn run_these(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    run(
        global,
        world,
        id,
        Some(Positions::Nearby),
        &[],
        Plan {
            retry: retry_of(parsed),
            rotation_steps: 0,
            per_row: DEFAULT_PER_ROW,
        },
    )
}

/// `/test runfailed [onlyRequiredTests] ...`：`FailedTestTracker.getLastFailedTests`。
pub(super) fn run_failed(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let only_required = boolean(parsed, "onlyRequiredTests").unwrap_or(false);
    let tests: Vec<_> = global
        .game_tests
        .failed
        .iter()
        .filter(|(_, instance)| !only_required || instance.required)
        .cloned()
        .collect();
    let (rotation, per_row) = layout_of_run(parsed);
    run(
        global,
        world,
        id,
        None,
        &tests,
        Plan {
            retry: retry_of(parsed),
            rotation_steps: rotation,
            per_row,
        },
    )
}

/// `/test verify <tests>`：每个测试四个旋转各跑 100 遍，遇到失败就停。
///
/// `/test verify <tests>`: every test 100 times in each of the four rotations, halting at a
/// failure.
pub(super) fn verify(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let tests = selected(global, parsed)?;
    let region = overworld(world);
    runner::stop(global, region);
    let base = requests_of(region, id, &tests, 0);
    global.game_tests.failed.clear();
    let mut requests = Vec::with_capacity(base.len() * 400);
    for request in &base {
        for rotation in 0..4 {
            for _ in 0..100 {
                requests.push(Request {
                    rotation,
                    ..request.clone()
                });
            }
        }
    }
    if requests.is_empty() {
        feedback::success(
            region,
            id,
            Component::translate("commands.test.no_tests", []),
            false,
        );
        feedback::set_result(0);
        return Ok(());
    }
    let origin = test_position_around(region, id);
    runner::start(
        global,
        region,
        Run {
            source: id,
            tests: requests,
            retry: Retry {
                tries: 1,
                halt_on_failure: true,
            },
            grid: Some((origin, 10)),
        },
    );
    feedback::set_result(1);
    Ok(())
}

/// `/test stop`：`GameTestTicker.clear`，不报告。 / `GameTestTicker.clear`, no report.
pub(super) fn stop(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    _id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    runner::stop(global, overworld(world));
    feedback::set_result(1);
    Ok(())
}

/// `TestInstanceBlockEntity.resetTest`：撤掉屏障、清错误标记、重放结构；成功时把状态改回
/// `cleared` 并告诉来源。
///
/// `TestInstanceBlockEntity.resetTest`: drop the barriers, clear the error markers, place the
/// structure again; on success set the status back to `cleared` and tell the source.
pub(crate) fn reset_test(region: &mut Region, registry: &Registry, id: PlayerId, pos: BlockPos) {
    let Some(mut data) = crate::test_block_editor::get(region, pos) else {
        return;
    };
    let instance = data
        .test
        .as_deref()
        .and_then(|name| registry.instance(name))
        .cloned();
    let layout = runner::layout_of(pos, &data, instance.as_deref());
    runner::remove_barriers(region, &layout);
    clear_error_markers(region, pos);
    let placed = instance
        .as_ref()
        .is_some_and(|test| runner::place_template(region, &layout, &test.structure));
    if placed {
        let message =
            Component::translate("test_instance_block.reset_success", [test_name(&data.test)])
                .color(Color::Green);
        feedback::send_system(region, id, &message);
    }
    data.status = 0;
    crate::test_block_editor::set(region, pos, &data);
}

/// `TestInstanceBlockEntity.runTest`：界面上的「运行」。没有登记的测试、或者结构放不下时告诉
/// 玩家；否则清错误标记、停下当前的运行、忘掉上一轮的失败，告诉玩家开始了，再按方块数据的
/// 旋转就地跑这一个测试，来源是控制台（`createCommandSourceStack`），不重试。
///
/// `TestInstanceBlockEntity.runTest`: the screen's "run". Without a registered test, or when the
/// structure cannot be placed, tell the player; otherwise clear the error markers, stop the
/// current run, forget last run's failures, tell the player it started, then run this one test
/// in place with the block data's rotation, sourced from the console (`createCommandSourceStack`)
/// without retries.
pub(crate) fn run_test_block(
    global: &mut Global,
    region: &mut Region,
    registry: &Registry,
    player: PlayerId,
    pos: BlockPos,
) {
    let Some(data) = crate::test_block_editor::get(region, pos) else {
        return;
    };
    let tell = |region: &mut Region, key: &str| {
        let content =
            Component::translate(key, [pos.x.into(), pos.y.into(), pos.z.into()]).color(Color::Red);
        crate::chat::send_system_message(region, player, &content, false);
    };
    let found = data.test.as_deref().and_then(|name| {
        registry
            .instance(name)
            .map(|instance| (name.to_owned(), instance.clone()))
    });
    let Some((name, instance)) = found else {
        tell(region, "test_instance_block.error.no_test");
        return;
    };
    let layout = runner::layout_of(pos, &data, Some(&instance));
    if !runner::place_template(region, &layout, &instance.structure) {
        tell(region, "test_instance_block.error.no_test_structure");
        return;
    }
    clear_error_markers(region, pos);
    runner::stop(global, region);
    global.game_tests.failed.clear();
    let content = Component::translate("test_instance_block.starting", [name.as_str().into()]);
    crate::chat::send_system_message(region, player, &content, false);
    runner::start(
        global,
        region,
        Run {
            source: super::console::SOURCE,
            tests: vec![Request {
                name,
                instance,
                pos: Some(pos),
                rotation: data.rotation,
            }],
            retry: Retry::NONE,
            grid: None,
        },
    );
}

/// `clearErrorMarkers`：方块实体里的 `errors` 清空。 / Empty the block entity's `errors`.
fn clear_error_markers(region: &mut Region, pos: BlockPos) {
    let Ok(Tag::Compound(mut entries)) = block_entity_cell::read(region, pos) else {
        return;
    };
    let before = entries.len();
    entries.retain(|(name, _)| name != "errors");
    if entries.len() != before {
        let _ = block_entity_cell::set_data(region, pos, &Tag::Compound(entries));
    }
}

fn reset(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    how: Positions,
) -> Result<(), CommandFail> {
    let registry = registry(global);
    let region = overworld(world);
    runner::stop(global, region);
    let mut count = 0;
    for pos in find_positions(region, &registry, id, how) {
        if request_at(region, &registry, id, pos).is_some() {
            reset_test(region, &registry, id, pos);
            count += 1;
        }
    }
    if count == 0 {
        // 官方这里抛的是 `CLEAR_NO_TESTS`。 / Vanilla throws `CLEAR_NO_TESTS` here.
        return Err(fail("commands.test.clear.error.no_tests"));
    }
    feedback::success(
        region,
        id,
        Component::translate("commands.test.reset.success", [count.into()]),
        true,
    );
    feedback::set_result(count);
    Ok(())
}

/// `/test resetclosest`。
pub(super) fn reset_closest(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    reset(global, world, id, Positions::Nearest)
}

/// `/test resetthat`。
pub(super) fn reset_that(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    reset(global, world, id, Positions::LookedAt)
}

/// `/test resetthese`。
pub(super) fn reset_these(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    reset(global, world, id, Positions::Nearby)
}

/// `TestCommand.clear`：清空测试框、撤屏障、拆掉测试实例方块（不掉落）。
///
/// `TestCommand.clear`: empty the test box, drop the barriers and destroy the test instance
/// block (no drops).
fn clear(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    how: Positions,
) -> Result<(), CommandFail> {
    let registry = registry(global);
    let region = overworld(world);
    runner::stop(global, region);
    let mut count = 0;
    for pos in find_positions(region, &registry, id, how) {
        let Some(layout) = block_layout(region, &registry, pos) else {
            continue;
        };
        runner::clear_space(region, layout.test_box());
        runner::remove_barriers(region, &layout);
        runner::with_world(region, |world| {
            world.destroy_block(pos, false, 512);
        });
        count += 1;
    }
    if count == 0 {
        return Err(fail("commands.test.clear.error.no_tests"));
    }
    feedback::success(
        region,
        id,
        Component::translate("commands.test.clear.success", [count.into()]),
        true,
    );
    feedback::set_result(count);
    Ok(())
}

/// `/test clearthat`。
pub(super) fn clear_that(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    clear(global, world, id, Positions::LookedAt)
}

/// `/test clearthese`。
pub(super) fn clear_these(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    clear(global, world, id, Positions::Nearby)
}

/// `/test clearall [radius]`：半径默认 250，限制在 0..=1024。
///
/// `/test clearall [radius]`: radius 250 by default, clamped to 0..=1024.
pub(super) fn clear_all(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let radius = int(parsed, "radius").map_or(DEFAULT_RADIUS, |radius| radius.clamp(0, 1024));
    clear(global, world, id, Positions::Radius(radius))
}

/// `/test create <id> [width [height depth]]`：放一个空测试、清出结构框，结构框最底下一层铺
/// 基岩（`betweenClosed(structurePos, structurePos + (w - 1, 0, d - 1))`）。
///
/// `/test create <id> [width [height depth]]`: place an empty test, clear the structure box and
/// lay bedrock on its bottom layer (`betweenClosed(structurePos, structurePos + (w - 1, 0,
/// d - 1))`).
pub(super) fn create(
    _global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = parsed
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?
        .to_owned();
    let width = int(parsed, "width").unwrap_or(5);
    let height = int(parsed, "height").unwrap_or(width);
    let depth = int(parsed, "depth").unwrap_or(width);
    if width > MAX_CREATE_SIZE || height > MAX_CREATE_SIZE || depth > MAX_CREATE_SIZE {
        return Err(fail_with(
            "commands.test.error.too_large",
            [MAX_CREATE_SIZE.into()],
        ));
    }
    let region = overworld(world);
    let pos = test_position_around(region, id);
    let data = mc_bamboo_protocol::packet::play::TestInstanceData {
        test: Some(name.clone()),
        size: [width, height, depth],
        rotation: 0,
        ignore_entities: false,
        status: 0,
        error_message: None,
    };
    let layout = runner::layout_of(pos, &data, None);
    // `StructureUtils.createNewEmptyTest`。
    runner::clear_space(region, layout.structure_box());
    set_block(region, pos, BlockState(blocks::TEST_INSTANCE_BLOCK));
    crate::test_block_editor::set(region, pos, &data);
    let base = layout.structure_pos();
    for x in base.x..base.x + width {
        for z in base.z..base.z + depth {
            set_block(
                region,
                BlockPos::new(x, base.y, z),
                BlockState(blocks::BEDROCK),
            );
        }
    }
    feedback::success(
        region,
        id,
        Component::translate("commands.test.create.success", [name.as_str().into()]),
        true,
    );
    feedback::set_result(1);
    Ok(())
}

fn set_block(region: &mut Region, pos: BlockPos, state: BlockState) {
    runner::with_world(region, |world| {
        world.set_block(pos, state, UPDATE_ALL);
    });
}

/// `/test pos [var]`：看着的那格相对所在测试结构的位置，可复制成 Java 代码，并高亮这一格。
///
/// `/test pos [var]`: the looked-at cell's position relative to its test structure, copyable as
/// Java code, with the cell highlighted.
pub(super) fn pos(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let registry = registry(global);
    let var = parsed
        .get("var")
        .and_then(Value::as_str)
        .unwrap_or("pos")
        .to_owned();
    let region = overworld(world);
    let (player, eye, yaw, pitch) =
        source_view(region, id).ok_or_else(|| fail("permissions.requires.player"))?;
    // `player.pick(10, 0, false)`：方块轮廓，不算流体；没打中时是射线终点那格。
    // `player.pick(10, 0, false)`: block outlines, no fluids; a miss is the ray end's cell.
    let look = crate::player_weapon::view_vector(pitch, yaw);
    let end = Vec3::new(
        eye.x + look.x * 10.0,
        eye.y + look.y * 10.0,
        eye.z + look.z * 10.0,
    );
    let main_hand = region.players.get(&player).map_or(0, |state| {
        let held = state.inventory.held(mc_bamboo_core::Hand::Main);
        if held.is_empty() { 0 } else { held.item }
    });
    let target = {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        world
            .clip_outline(eye, end, main_hand)
            .map_or_else(|| BlockPos::containing(end), |hit| hit.pos)
    };
    let containing = |radius| {
        find_test_blocks(region, target, radius)
            .into_iter()
            .find(|&found| {
                block_layout(region, &registry, found).is_some_and(|layout| {
                    let (min, max) = layout.structure_box();
                    (min.x..=max.x).contains(&target.x)
                        && (min.y..=max.y).contains(&target.y)
                        && (min.z..=max.z).contains(&target.z)
                })
            })
    };
    let found = containing(15)
        .or_else(|| containing(DEFAULT_RADIUS))
        .ok_or_else(|| {
            fail_with(
                "commands.test.error.no_test_containing_pos",
                [target.x.into(), target.y.into(), target.z.into()],
            )
        })?;
    let data = crate::test_block_editor::get(region, found)
        .ok_or_else(|| fail("commands.test.error.test_instance_not_found"))?;
    let layout = runner::layout_of(found, &data, None);
    let base = layout.structure_pos();
    let relative = BlockPos::new(target.x - base.x, target.y - base.y, target.z - base.z);
    let text = format!("{}, {}, {}", relative.x, relative.y, relative.z);
    let name = data.test.clone().unwrap_or_default();
    let copy = format!("final BlockPos {var} = new BlockPos({text});");
    let coordinates = Component::translate(
        "commands.test.coordinates",
        [relative.x.into(), relative.y.into(), relative.z.into()],
    )
    .with_entry("bold", Tag::Byte(1))
    .color(Color::Green)
    .hover_show_text(Component::translate("commands.test.coordinates.copy", []))
    .with_entry(
        "click_event",
        Tag::Compound(vec![
            (
                "action".to_owned(),
                Tag::String("copy_to_clipboard".to_owned()),
            ),
            ("value".to_owned(), Tag::String(copy)),
        ]),
    );
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.test.relative_position",
            [name.as_str().into(), coordinates.into()],
        ),
        false,
    );
    region.links.send(
        player,
        &GameTestHighlightPos {
            absolute: target,
            relative,
        },
    );
    feedback::set_result(1);
    Ok(())
}

/// `/test locate <tests>`：250 格内属于选中测试的测试实例方块，每个一行可点击传送。
///
/// `/test locate <tests>`: the test instance blocks within 250 blocks running a selected test,
/// one clickable teleport line each.
pub(super) fn locate(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let tests = selected(global, parsed)?;
    let registry = registry(global);
    let region = overworld(world);
    feedback::send_system(
        region,
        id,
        &Component::translate("commands.test.locate.started", []),
    );
    let origin = source_cell(region, id);
    let mut count = 0;
    for pos in find_test_blocks(region, origin, DEFAULT_RADIUS) {
        let Some(data) = crate::test_block_editor::get(region, pos) else {
            continue;
        };
        if !data
            .test
            .as_deref()
            .is_some_and(|name| tests.iter().any(|(known, _)| known == name))
        {
            continue;
        }
        let instance = data
            .test
            .as_deref()
            .and_then(|name| registry.instance(name));
        let layout = runner::layout_of(pos, &data, instance.map(Arc::as_ref));
        // `getRotation().rotate(NORTH)`：北转上旋转；往那边走 3 格，面朝反方向。
        // `getRotation().rotate(NORTH)`: north turned by the rotation; 3 blocks that way,
        // facing back.
        let (dx, dz, yaw) = match layout.rotation {
            0 => (0, -3, 0),
            1 => (3, 0, 90),
            2 => (0, 3, 180),
            _ => (-3, 0, -90),
        };
        let command = format!(
            "/execute in minecraft:overworld run tp @s {} {} {} {yaw} 0",
            pos.x + dx,
            pos.y,
            pos.z + dz
        );
        let (ox, oz) = (origin.x - pos.x, origin.z - pos.z);
        let squared = (ox.wrapping_mul(ox)).wrapping_add(oz.wrapping_mul(oz)) as f32;
        let distance = squared.sqrt().floor() as i32;
        let coordinates = Component::translate(
            "chat.coordinates",
            [pos.x.into(), pos.y.into(), pos.z.into()],
        )
        .extra(Component::text(" ->[overworld]"));
        let wrapped = Component::translate("chat.square_brackets", [coordinates.into()])
            .color(Color::Green)
            .suggest_command(&command)
            .hover_show_text(Component::translate("chat.coordinates.tooltip", []));
        feedback::success(
            region,
            id,
            Component::translate(
                "commands.test.locate.found",
                [wrapped.into(), distance.to_string().as_str().into()],
            ),
            false,
        );
        count += 1;
    }
    if count == 0 {
        return Err(fail("commands.test.error.no_test_instances"));
    }
    feedback::success(
        region,
        id,
        Component::translate("commands.test.locate.done", [count.into()]),
        true,
    );
    feedback::set_result(count);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_follow_filename_utils() {
        assert!(wildcard_match("minecraft:always_pass", "minecraft:*"));
        assert!(wildcard_match(
            "minecraft:always_pass",
            "minecraft:always_pas?"
        ));
        assert!(wildcard_match("minecraft:always_pass", "*pass"));
        assert!(wildcard_match(
            "minecraft:always_pass",
            "minecraft:always_pass"
        ));
        assert!(!wildcard_match("minecraft:always_pass", "minecraft:always"));
        assert!(!wildcard_match("minecraft:always_pass", "MINECRAFT:*"));
        assert!(wildcard_match("a:b", "*:*"));
        assert!(!wildcard_match("a:b", "?"));
    }

    #[test]
    fn a_segment_meets_a_box_like_aabb_clip() {
        let min = BlockPos::new(0, 0, 0);
        let max = BlockPos::new(2, 2, 2);
        assert!(segment_hits_box(
            Vec3::new(-5.0, 1.5, 1.5),
            Vec3::new(5.0, 1.5, 1.5),
            min,
            max
        ));
        assert!(!segment_hits_box(
            Vec3::new(-5.0, 5.0, 1.5),
            Vec3::new(5.0, 5.0, 1.5),
            min,
            max
        ));
        assert!(!segment_hits_box(
            Vec3::new(-5.0, 1.5, 1.5),
            Vec3::new(-1.0, 1.5, 1.5),
            min,
            max
        ));
    }
}
