//! 跑测试：官方 `GameTestTicker`、`GameTestRunner`、`GameTestInfo`、`ReportGameListener`、
//! `MultipleTestTracker`、`StructureGridSpawner`，以及 `TestInstanceBlockEntity` 放结构的那一半。
//!
//! 测试都在主控上推进：没有在跑的测试时 [`Tests::active`] 为假，主控一刻里什么也不做。
//! 有测试时每刻借测试所在维度跑一次 [`tick`]，时机对应官方
//! `MinecraftServer.tickServer` 里 `tickChildren` 之后的 `GameTestTicker.tick`。
//!
//! Running tests: vanilla `GameTestTicker`, `GameTestRunner`, `GameTestInfo`,
//! `ReportGameListener`, `MultipleTestTracker`, `StructureGridSpawner`, and the structure
//! placing half of `TestInstanceBlockEntity`. Tests advance on the master: with nothing running
//! [`Tests::active`] is false and the master does nothing. Otherwise it borrows the test dimension
//! once a tick to run [`tick`], matching vanilla's
//! `GameTestTicker.tick` after `tickChildren` in `MinecraftServer.tickServer`.

use std::{collections::BTreeMap, sync::Arc};

use mc_bamboo_blocks::{
    Aabb, BlockState, World,
    behaviour::misc::test_block,
    sky::Timelines,
    state::{TEST_BLOCK_MODE, TestBlockMode},
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, PerDim};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::{
    packet::play::TestInstanceData,
    text::{Color, Component, TranslateArg},
};

use super::registry::{Environment, EnvironmentRef, Instance, RuleValue, TestKind, WeatherKind};
use crate::{
    command::{CommandWorld, feedback, forceload},
    global::Global,
    inbound::PlayerId,
    region::{Region, block_entity_cell},
};

/// `GameTestBatchFactory.fromGameTestInfo()` 一批最多的测试数。
///
/// The most tests in one batch from `GameTestBatchFactory.fromGameTestInfo()`.
const BATCH_SIZE: usize = 50;

/// `StructureUtils.clearSpaceForStructure` 换空气的标志：`818`。
///
/// The flags `StructureUtils.clearSpaceForStructure` places air with: `818`.
const CLEAR_FLAGS: u32 = 818;

/// 全服的测试状态：官方 `GameTestTicker.SINGLETON` 和 `FailedTestTracker`。
///
/// Server-wide test state: vanilla `GameTestTicker.SINGLETON` and `FailedTestTracker`.
#[derive(Default)]
pub(crate) struct Tests {
    runner: Option<Runner>,
    /// 当前测试替换的维度属性。 / Per-level environment overrides of the current test.
    pub(crate) timelines: PerDim<Option<Timelines>>,
    /// `FailedTestTracker`：上一轮失败过的测试，`/test runfailed` 用。
    ///
    /// `FailedTestTracker`: the tests that failed last run, for `/test runfailed`.
    pub(crate) failed: Vec<(String, Arc<Instance>)>,
}

impl Tests {
    /// 有没有测试在跑；没有时主控每刻什么都不做。
    ///
    /// Whether tests are running; when not the master does nothing each tick.
    pub(crate) fn active(&self) -> bool {
        self.runner.is_some()
    }
}

/// 官方 `RetryOptions`。 / Vanilla `RetryOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retry {
    pub(crate) tries: i32,
    pub(crate) halt_on_failure: bool,
}

impl Retry {
    /// `RetryOptions.noRetries()`。
    pub(crate) const NONE: Self = Self {
        tries: 1,
        halt_on_failure: false,
    };

    fn unlimited(self) -> bool {
        self.tries < 1
    }

    fn has_retries(self) -> bool {
        self.tries != 1
    }

    fn has_tries_left(self, attempts: i32, successes: i32) -> bool {
        let failed = attempts != successes;
        let under = self.unlimited() || attempts < self.tries;
        under && (!failed || !self.halt_on_failure)
    }
}

/// 一个要跑的测试：注册名、定义，以及已有测试实例方块的位置（官方 `IN_PLACE`）。
///
/// A test to run: registered name, definition, and the position of an existing test instance
/// block (vanilla `IN_PLACE`).
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) name: String,
    pub(crate) instance: Arc<Instance>,
    /// 新测试的定义维度，或已有方块所在的维度。
    /// The declared dimension for a new test or the dimension of an existing block.
    pub(crate) dim: DimId,
    /// 已有测试实例方块的位置；`None` 时按网格新放。
    ///
    /// The existing test instance block; `None` places a new one on the grid.
    pub(crate) pos: Option<BlockPos>,
    /// 额外的旋转（`Rotation` 序号）。 / The extra rotation (`Rotation` ordinal).
    pub(crate) rotation: u8,
}

/// 一次运行的参数：官方 `GameTestRunner.Builder` 加上 `TestCommand.trackAndStartRunner`。
///
/// One run: vanilla `GameTestRunner.Builder` plus `TestCommand.trackAndStartRunner`.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub(crate) source: PlayerId,
    pub(crate) tests: Vec<Request>,
    pub(crate) retry: Retry,
    /// 来源脚下的格和每行个数（`StructureGridSpawner`）；`None` 时新测试不放（`NOT_SET`）。
    ///
    /// The source cell and tests per row (`StructureGridSpawner`); `None` leaves new tests
    /// unplaced (`NOT_SET`).
    pub(crate) grid: Option<(BlockPos, i32)>,
}

/// `GameTestTicker.clear`：停下当前的运行，不报告。
///
/// `GameTestTicker.clear`: stop the current run without reporting.
pub(crate) fn stop(global: &mut Global, world: &mut CommandWorld<'_>) {
    if let Some(mut runner) = global.game_tests.runner.take() {
        let dim = runner.batches[runner.current].dim;
        if runner.environment.is_some() {
            world.with_dim(dim, |region| {
                runner.end_environment(&mut Cx { global, region })
            });
        }
        runner.cancel_loads(global, dim);
    }
}

/// 开始一次运行（`trackAndStartRunner` → `GameTestRunner.start`）。之前的运行由调用方先停下。
///
/// Start a run (`trackAndStartRunner` → `GameTestRunner.start`). The caller stops any previous
/// run first.
pub(crate) fn start(global: &mut Global, world: &mut CommandWorld<'_>, run: Run) {
    let mut runner = Runner::new(run);
    if !runner.batches.is_empty() {
        runner.prepare_batch(global, world);
        global.game_tests.runner = Some(runner);
    }
}

/// 主控每刻一次：官方 `GameTestTicker.tick`。
///
/// Once per master tick: vanilla `GameTestTicker.tick`.
pub(crate) fn tick(global: &mut Global, world: &mut CommandWorld<'_>) {
    let Some(mut runner) = global.game_tests.runner.take() else {
        return;
    };
    let dim = runner.batches[runner.current].dim;
    if runner.environment.is_some() && world.has(dim) {
        world.with_dim(dim, |region| runner.tick_batch(&mut Cx { global, region }));
    }
    // 新加的测试（重跑、下一批）下一刻才推进，下一批可能在另一个维度。
    // New tests (reruns, the next batch) tick next time, possibly in another dimension.
    if runner.current < runner.batches.len() {
        if runner.environment.is_none() {
            runner.prepare_batch(global, world);
        }
        global.game_tests.runner = Some(runner);
    }
}

/// `TestCommand.createTestPositionAround`：在目标维度取来源那一列的地表高度，再往南 3 格。
/// Use the source column's surface in the target dimension, then move three blocks south.
pub(crate) fn grid_origin(region: &Region, base: BlockPos) -> BlockPos {
    let surface = region
        .chunks
        .column_height(
            mc_bamboo_world::chunk::HeightmapKind::WorldSurface,
            base.x,
            base.z,
        )
        .unwrap_or(base.y);
    BlockPos::new(base.x, surface, base.z.saturating_add(3))
}

struct Cx<'a> {
    global: &'a mut Global,
    region: &'a mut Region,
}

/// 已有测试实例方块的几何：旋转是测试的旋转再转上方块数据里的旋转（`getRotation`），
/// 测试找不到时只用方块的；外扩和天空照测试，找不到时是 0 和假。
///
/// An existing test instance block's geometry: the rotation is the test's turned by the
/// block data's (`getRotation`), only the block's when the test is unknown; padding and sky
/// access follow the test, 0 and false when it is unknown.
pub(crate) fn layout_of(
    pos: BlockPos,
    data: &TestInstanceData,
    instance: Option<&Instance>,
) -> Layout {
    Layout {
        block: pos,
        size: data.size,
        rotation: (instance.map_or(0, |test| test.rotation) + data.rotation) % 4,
        padding: instance.map_or(0, |test| test.padding),
        sky_access: instance.is_some_and(|test| test.sky_access),
    }
}

/// 测试实例方块的几何：官方 `TestInstanceBlockEntity` 的结构位置、尺寸和边界。
///
/// A test instance block's geometry: vanilla `TestInstanceBlockEntity`'s structure position,
/// size and bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) block: BlockPos,
    /// 模板的原始尺寸。 / The template's untransformed size.
    pub(crate) size: [i32; 3],
    /// `getRotation`：测试的旋转叠上方块数据的旋转。
    ///
    /// `getRotation`: the test's rotation composed with the block data's.
    pub(crate) rotation: u8,
    pub(crate) padding: i32,
    pub(crate) sky_access: bool,
}

impl Layout {
    /// `getStructurePos`：方块往上一格、往南一格（`STRUCTURE_OFFSET = (0, 1, 1)`）。
    ///
    /// `getStructurePos`: one up and one south of the block (`STRUCTURE_OFFSET = (0, 1, 1)`).
    pub(crate) fn structure_pos(&self) -> BlockPos {
        BlockPos::new(self.block.x, self.block.y + 1, self.block.z + 1)
    }

    /// `getTransformedSize`：转 90° 或 270° 时交换 x 和 z。
    ///
    /// `getTransformedSize`: x and z swap for a 90° or 270° rotation.
    fn transformed_size(&self) -> [i32; 3] {
        let [x, y, z] = self.size;
        if self.rotation % 2 == 1 {
            [z, y, x]
        } else {
            [x, y, z]
        }
    }

    /// `getStructureBoundingBox`：结构占的格，两端都含。
    ///
    /// `getStructureBoundingBox`: the structure's cells, both ends inclusive.
    pub(crate) fn structure_box(&self) -> (BlockPos, BlockPos) {
        let min = self.structure_pos();
        let [x, y, z] = self.transformed_size();
        let max = BlockPos::new(min.x + x - 1, min.y + y - 1, min.z + z - 1);
        (
            BlockPos::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z)),
            BlockPos::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z)),
        )
    }

    /// `getTestBoundingBox`：结构框四面外扩 `padding`。
    ///
    /// `getTestBoundingBox`: the structure box inflated by `padding`.
    pub(crate) fn test_box(&self) -> (BlockPos, BlockPos) {
        let (min, max) = self.structure_box();
        let pad = self.padding;
        (
            BlockPos::new(min.x - pad, min.y - pad, min.z - pad),
            BlockPos::new(max.x + pad, max.y + pad, max.z + pad),
        )
    }

    /// `getStartCorner`：转过之后模板原点落到的格。
    ///
    /// `getStartCorner`: where the template origin lands after rotating.
    pub(crate) fn start_corner(&self) -> BlockPos {
        let pos = self.structure_pos();
        let [x, _, z] = self.size;
        match self.rotation % 4 {
            1 => BlockPos::new(pos.x + z - 1, pos.y, pos.z),
            2 => BlockPos::new(pos.x + x - 1, pos.y, pos.z + z - 1),
            3 => BlockPos::new(pos.x, pos.y, pos.z + x - 1),
            _ => pos,
        }
    }

    /// `GameTestHelper.absolutePos`：模板坐标按旋转转到世界坐标。
    ///
    /// `GameTestHelper.absolutePos`: a template position rotated into the world.
    fn absolute(&self, (x, y, z): (i32, i32, i32)) -> BlockPos {
        let origin = self.start_corner();
        let (dx, dz) = match self.rotation % 4 {
            1 => (-z, x),
            2 => (-x, -z),
            3 => (z, -x),
            _ => (x, z),
        };
        BlockPos::new(origin.x + dx, origin.y + y, origin.z + dz)
    }
}

fn aabb((min, max): (BlockPos, BlockPos), inflate: f64) -> Aabb {
    Aabb::new(
        f64::from(min.x) - inflate,
        f64::from(min.y) - inflate,
        f64::from(min.z) - inflate,
        f64::from(max.x) + 1.0 + inflate,
        f64::from(max.y) + 1.0 + inflate,
        f64::from(max.z) + 1.0 + inflate,
    )
}

/// 测试失败的原因：官方 `GameTestException` 的几个子类。
///
/// Why a test failed: vanilla's `GameTestException` subclasses.
#[derive(Debug, Clone, PartialEq)]
enum Failure {
    /// `GameTestAssertException(message, tick)`。
    Assert { message: Component, tick: i32 },
    /// `GameTestTimeoutException`。
    Timeout(Component),
    /// `UnknownGameTestException`：原因的消息。 / The cause's message.
    Unknown(String),
    /// `ExhaustedAttemptsException`：消息和最后一次的失败。
    ///
    /// `ExhaustedAttemptsException`: the message and the last failure.
    Exhausted(String, Option<Box<Failure>>),
}

impl Failure {
    /// `getDescription`。
    fn description(&self) -> Component {
        match self {
            Self::Assert { message, tick } => {
                Component::translate("test.error.tick", [message.clone().into(), (*tick).into()])
            }
            Self::Timeout(message) => message.clone(),
            Self::Unknown(message) => {
                Component::translate("test.error.unknown", [message.as_str().into()])
            }
            Self::Exhausted(message, _) => Component::text(message.clone()),
        }
    }

    /// `getMessage`：断言和超时是描述的 `getString()`。
    ///
    /// `getMessage`: the description's `getString()` for asserts and timeouts.
    fn message(&self) -> String {
        match self {
            Self::Unknown(message) | Self::Exhausted(message, _) => message.clone(),
            _ => plain(&self.description()),
        }
    }

    /// `Util.describeError`：有原因时取原因的，否则是自己的消息。
    ///
    /// `Util.describeError`: the cause's when there is one, otherwise the own message.
    fn describe(&self) -> String {
        match self {
            Self::Exhausted(_, Some(cause)) => cause.describe(),
            _ => self.message(),
        }
    }
}

/// `Component.getString()`：按服务端的语言表展开。
///
/// `Component.getString()` with the server language.
fn plain(component: &Component) -> String {
    let mut out = String::new();
    crate::command::rcon_text::append(component.tag(), &mut out);
    out
}

/// 官方 `ReportGameListener` 跨重跑共享的计数。
///
/// The counts vanilla's `ReportGameListener` shares across reruns.
#[derive(Debug, Clone, Copy, Default)]
struct Chain {
    attempts: i32,
    successes: i32,
}

/// 官方 `GameTestInfo`。 / Vanilla `GameTestInfo`.
#[derive(Debug, Clone)]
struct Info {
    dim: DimId,
    name: String,
    instance: Arc<Instance>,
    extra_rotation: u8,
    chain: usize,
    pos: Option<BlockPos>,
    layout: Option<Layout>,
    data: TestInstanceData,
    tick: i32,
    started: bool,
    placed: bool,
    done: bool,
    error: Option<Failure>,
    /// `onEachTick` 排下的检查：下一个要跑的刻和截止（不含）。
    ///
    /// The checks `onEachTick` scheduled: the next tick to run and the end (exclusive).
    checks: Option<(i32, i32)>,
    started_at: Option<i64>,
    run_time: i64,
}

impl Info {
    fn new(request: &Request, chain: usize) -> Self {
        Self {
            dim: request.dim,
            name: request.name.clone(),
            instance: request.instance.clone(),
            extra_rotation: request.rotation,
            chain,
            pos: request.pos,
            layout: None,
            data: TestInstanceData {
                test: Some(request.name.clone()),
                size: [1, 1, 1],
                rotation: request.rotation,
                ignore_entities: false,
                status: 0,
                error_message: None,
            },
            tick: 0,
            started: false,
            placed: false,
            done: false,
            error: None,
            checks: None,
            started_at: None,
            run_time: 0,
        }
    }

    /// `copyReset`：同一个测试、同一个位置重新来过。
    ///
    /// `copyReset`: the same test at the same place, from scratch.
    fn copy_reset(&self) -> Self {
        let request = Request {
            dim: self.dim,
            name: self.name.clone(),
            instance: self.instance.clone(),
            pos: self.pos,
            rotation: self.extra_rotation,
        };
        Self::new(&request, self.chain)
    }

    fn required(&self) -> bool {
        self.instance.required
    }

    fn flaky(&self) -> bool {
        self.instance.max_attempts > 1 || self.instance.required_successes > 1
    }

    fn fail(&mut self, failure: Failure) {
        self.error = Some(failure);
    }

    fn assert(&mut self, message: Component) {
        let tick = self.tick;
        self.fail(Failure::Assert { message, tick });
    }
}

/// 一批测试：同一个环境和维度（`GameTestBatch`）。
///
/// One batch: the same environment and dimension (`GameTestBatch`).
#[derive(Debug, Clone)]
struct Batch {
    dim: DimId,
    environment: EnvironmentRef,
    index: usize,
    infos: Vec<usize>,
}

/// `StructureGridSpawner` 的一个维度。 / One dimension of `StructureGridSpawner`.
#[derive(Debug, Clone)]
struct Grid {
    first: BlockPos,
    next: BlockPos,
    per_row: i32,
    row_count: i32,
    /// 这一行占的范围（`AABB`，最大端不含）。 / This row's bounds (`AABB`, max exclusive).
    row: [f64; 6],
}

impl Grid {
    fn advance(&mut self, layout: Layout) {
        let (min, max) = layout.test_box();
        let bounds = [
            f64::from(min.x),
            f64::from(min.y),
            f64::from(min.z),
            f64::from(max.x) + 1.0,
            f64::from(max.y) + 1.0,
            f64::from(max.z) + 1.0,
        ];
        for axis in 0..3 {
            self.row[axis] = self.row[axis].min(bounds[axis]);
            self.row[axis + 3] = self.row[axis + 3].max(bounds[axis + 3]);
        }
        let x_size = (self.row[3] - self.row[0]) as i32;
        self.next.x += x_size + 5;
        self.row_count += 1;
        if self.row_count >= self.per_row {
            self.row_count = 0;
            let z_size = (self.row[5] - self.row[2]) as i32;
            self.next.z += z_size + 6;
            self.next.x = self.first.x;
            self.row = Grid::unit(self.next);
        }
    }

    fn unit(pos: BlockPos) -> [f64; 6] {
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        [x, y, z, x + 1.0, y + 1.0, z + 1.0]
    }
}

/// 环境的收尾动作：官方 `TestEnvironmentDefinition.Activation`，`setup` 记下的旧值。
///
/// An environment's teardown: vanilla `TestEnvironmentDefinition.Activation`, the old values
/// `setup` saved.
#[derive(Debug, Clone)]
enum Activation {
    /// `AllOf`：各部分的收尾，收尾时反序（`List.reversed`）。
    ///
    /// `AllOf`: each part's teardown, run in reverse (`List.reversed`).
    All(Vec<Activation>),
    /// `SetGameRules`：每条规则原来的值（`GameRuleMap`）。
    ///
    /// `SetGameRules`: each rule's previous value (`GameRuleMap`).
    Rules(Vec<(usize, String)>),
    /// `ClockTime`：时钟原来的总刻数。 / `ClockTime`: the clock's previous total ticks.
    Clock(String, i64),
    /// `SetDifficulty`：原来的难度。 / `SetDifficulty`: the previous difficulty.
    Difficulty(crate::world_state::Difficulty),
    /// `Weather`：原来的天气种类。 / `Weather`: the previous weather kind.
    Weather(WeatherKind),
    /// `Functions`：收尾函数。 / `Functions`: the teardown function.
    Function(Option<String>),
    /// 原来的属性系统，空值表示维度的默认层。
    /// The previous attribute system, or the dimension defaults when absent.
    Timelines(Option<Timelines>),
    Nothing,
}

/// 官方 `GameTestRunner` 加上 `TestCommand` 挂上的几个监听。
///
/// Vanilla `GameTestRunner` plus the listeners `TestCommand` attaches.
struct Runner {
    source: PlayerId,
    retry: Retry,
    infos: Vec<Info>,
    chains: Vec<Chain>,
    batches: Vec<Batch>,
    current: usize,
    /// `scheduledForRerun`。
    rerun: Vec<usize>,
    /// 汇总用的 `MultipleTestTracker`：所有测试，含重跑。
    ///
    /// The summary's `MultipleTestTracker`: every test, reruns included.
    tracked: Vec<usize>,
    origin: Option<(BlockPos, i32)>,
    grids: PerDim<Option<Grid>>,
    /// 本批等候的区块。中途取消只撤本批加的票，正常完成撤整个维度的票。
    /// Cancellation releases only our tickets. Completion clears the entire dimension.
    chunks: BTreeMap<ChunkPos, bool>,
    environment: Option<Activation>,
}

impl Runner {
    fn new(run: Run) -> Self {
        let mut runner = Self {
            source: run.source,
            retry: run.retry,
            infos: Vec::with_capacity(run.tests.len()),
            chains: Vec::with_capacity(run.tests.len()),
            batches: Vec::new(),
            current: 0,
            rerun: Vec::new(),
            tracked: Vec::new(),
            origin: run.grid,
            grids: PerDim::default(),
            chunks: BTreeMap::new(),
            environment: None,
        };
        for request in &run.tests {
            let chain = runner.chains.len();
            runner.chains.push(Chain::default());
            runner.infos.push(Info::new(request, chain));
        }
        let all: Vec<usize> = (0..runner.infos.len()).collect();
        runner.tracked = all.clone();
        runner.batches = runner.batch(&all);
        runner
    }

    /// `GameTestBatchFactory.fromGameTestInfo`：按环境和维度分组（先见先排），每组按 50 个切。
    ///
    /// `GameTestBatchFactory.fromGameTestInfo`: group by environment and dimension (first seen
    /// first), then split each group into fifties.
    fn batch(&self, infos: &[usize]) -> Vec<Batch> {
        let mut groups: Vec<(EnvironmentRef, DimId, Vec<usize>)> = Vec::new();
        for &index in infos {
            let dim = self.infos[index].dim;
            let instance = &self.infos[index].instance;
            let same = |environment: &EnvironmentRef| match (environment, &instance.environment) {
                (EnvironmentRef::Named(a), EnvironmentRef::Named(b)) => a == b,
                (EnvironmentRef::Inline(a), EnvironmentRef::Inline(b)) => Arc::ptr_eq(a, b),
                _ => false,
            };
            match groups
                .iter_mut()
                .find(|(environment, dimension, _)| same(environment) && *dimension == dim)
            {
                Some((_, _, members)) => members.push(index),
                None => groups.push((instance.environment.clone(), dim, vec![index])),
            }
        }
        let mut batches = Vec::new();
        for (environment, dim, members) in groups {
            for (index, chunk) in members.chunks(BATCH_SIZE).enumerate() {
                batches.push(Batch {
                    dim,
                    environment: environment.clone(),
                    index,
                    infos: chunk.to_vec(),
                });
            }
        }
        batches
    }

    fn hold_chunk(&mut self, global: &mut Global, dim: DimId, pos: ChunkPos) {
        self.chunks.entry(pos).or_insert_with(|| {
            let added = global.forced_in_mut(dim).insert(pos);
            if added {
                forceload::request(global, dim, pos, true);
            }
            added
        });
    }

    fn cancel_loads(&mut self, global: &mut Global, dim: DimId) {
        for (pos, added) in std::mem::take(&mut self.chunks) {
            if added && global.forced_in_mut(dim).remove(&pos) {
                forceload::request(global, dim, pos, false);
            }
        }
    }

    /// `StructureGridSpawner` 每个维度有自己的网格。先等地表高度，再等各结构和屏障的区块
    /// 交付，避免在尚未挂载的维度里写入临时区域。
    ///
    /// Each dimension has its own grid. Wait for the surface, then for the structures and
    /// barriers to load, so nothing is written to a stand-in for an unmounted dimension.
    fn prepare_batch(&mut self, global: &mut Global, world: &mut CommandWorld<'_>) {
        let dim = self.batches[self.current].dim;
        if self.grids[dim].is_none()
            && let Some((base, per_row)) = self.origin
            && self.batches[self.current]
                .infos
                .iter()
                .any(|&i| self.infos[i].pos.is_none())
        {
            self.hold_chunk(global, dim, base.chunk());
            if !world.has(dim) || !world.region_or_blank(dim).chunks.is_loaded(base.chunk()) {
                return;
            }
            let first = grid_origin(world.region_or_blank(dim), base);
            self.grids[dim] = Some(Grid {
                first,
                next: first,
                per_row,
                row_count: 0,
                row: Grid::unit(first),
            });
        }
        for n in 0..self.batches[self.current].infos.len() {
            let index = self.batches[self.current].infos[n];
            let info = &mut self.infos[index];
            if info.layout.is_some() {
                continue;
            }
            let in_place = info.pos.is_some();
            let Some(pos) = info
                .pos
                .or_else(|| self.grids[dim].as_ref().map(|grid| grid.next))
            else {
                continue;
            };
            info.pos = Some(pos);
            info.data.size =
                global
                    .packs
                    .templates
                    .get(&info.instance.structure)
                    .map_or([1, 1, 1], |found| {
                        let (x, y, z) = found.template().size;
                        [x, y, z]
                    });
            let layout = layout_of(pos, &info.data, Some(&info.instance));
            info.layout = Some(layout);
            if !in_place && let Some(grid) = &mut self.grids[dim] {
                grid.advance(layout);
            }
            let (min, max) = layout.test_box();
            let (min, max) = (min.offset(-1, 0, -1).chunk(), max.offset(1, 0, 1).chunk());
            for x in min.x..=max.x {
                for z in min.z..=max.z {
                    self.hold_chunk(global, dim, ChunkPos::new(x, z));
                }
            }
        }
        if world.has(dim) {
            world.with_dim(dim, |region| {
                if self.chunks.keys().all(|&pos| region.chunks.is_loaded(pos)) {
                    self.run_batch(&mut Cx { global, region });
                }
            });
        }
    }

    /// `runBatch`。
    fn run_batch(&mut self, cx: &mut Cx<'_>) {
        for n in 0..self.batches[self.current].infos.len() {
            let index = self.batches[self.current].infos[n];
            self.prepare(cx, index);
            self.start_execution(index);
        }
        let batch = &self.batches[self.current];
        self.environment = Some(Self::activate(cx, &batch.environment));
        // `TestBatchSummaryDisplayer.testBatchStarting`。
        let name = batch.environment.registered_name();
        feedback::success(
            cx.region,
            self.source,
            Component::translate(
                "commands.test.batch.starting",
                [name.into(), TranslateArg::from(batch.index as i32)],
            ),
            true,
        );
    }

    /// `GameTestRunner$1.testCompleted`：这一批结束后才能切换维度和环境。
    /// Finish the entire batch before changing dimension and environment.
    fn tick_batch(&mut self, cx: &mut Cx<'_>) {
        for n in 0..self.batches[self.current].infos.len() {
            let index = self.batches[self.current].infos[n];
            self.tick_info(cx, index);
        }
        let batch = &self.batches[self.current];
        if batch.infos.iter().any(|&index| !self.infos[index].done) {
            return;
        }
        forceload::clear(cx.global, batch.dim);
        self.chunks.clear();
        self.end_environment(cx);
        self.current += 1;
        if self.current == self.batches.len() && !self.rerun.is_empty() {
            let scheduled = std::mem::take(&mut self.rerun);
            self.batches = self.batch(&scheduled);
            self.current = 0;
        }
    }

    /// `rerunTest`：复制一份排进重跑。
    /// Schedule a copy for a rerun.
    fn rerun_test(&mut self, index: usize) {
        let copy = self.infos[index].copy_reset();
        let copy_index = self.infos.len();
        self.infos.push(copy);
        // `TestSummaryDisplayer.testAddedForRerun` → `addTestToTrack`。
        self.tracked.push(copy_index);
        self.rerun.push(copy_index);
    }

    /// `startExecution(1)`：等 `setup_ticks + 1` 刻再开始。
    ///
    /// `startExecution(1)`: wait `setup_ticks + 1` ticks before starting.
    fn start_execution(&mut self, index: usize) {
        let info = &mut self.infos[index];
        info.tick = -(info.instance.setup_ticks.saturating_add(2));
    }

    /// `prepareTestStructure`：放测试实例方块、写数据，再放结构。
    ///
    /// `prepareTestStructure`: place the test instance block, write its data, then the structure.
    fn prepare(&mut self, cx: &mut Cx<'_>, index: usize) {
        let Some(pos) = self.infos[index].pos else {
            return;
        };
        set_block(
            cx.region,
            pos,
            BlockState(blocks::TEST_INSTANCE_BLOCK),
            UPDATE_ALL,
        );
        if block_entity_cell::type_name(cx.region, pos) != Some("minecraft:test_instance_block") {
            return;
        }
        crate::test_block_editor::set(cx.region, pos, &self.infos[index].data);
        self.place_structure(cx, index);
    }

    /// `GameTestInfo.placeStructure`。
    fn place_structure(&mut self, cx: &mut Cx<'_>, index: usize) {
        if self.infos[index].placed {
            return;
        }
        let Some(layout) = self.infos[index].layout else {
            return;
        };
        let structure = self.infos[index].instance.structure.clone();
        if !place_template(cx.region, &layout, &structure) {
            let name = self.infos[index].name.clone();
            self.infos[index].assert(Component::translate(
                "test.error.structure.failure",
                [name.as_str().into()],
            ));
        }
        self.infos[index].placed = true;
        encase(cx.region, &layout);
        // `ReportGameListener.testStructureLoaded`。
        let chain = self.infos[index].chain;
        self.chains[chain].attempts += 1;
    }

    /// `GameTestInfo.tick`。
    fn tick_info(&mut self, cx: &mut Cx<'_>, index: usize) {
        if self.infos[index].done {
            return;
        }
        if !self.infos[index].placed {
            self.infos[index].assert(Component::translate(
                "test.error.ticking_without_structure",
                [],
            ));
        }
        if self.infos[index].layout.is_none() {
            self.infos[index].assert(Component::translate("test.error.missing_block_entity", []));
        }
        if self.infos[index].error.is_some() {
            self.finish(cx, index);
        } else {
            self.tick_internal(cx, index);
        }
        if self.infos[index].done {
            if self.infos[index].error.is_some() {
                self.test_failed(cx, index);
            } else {
                self.test_passed(cx, index);
            }
        }
    }

    /// `GameTestInfo.tickInternal`。
    fn tick_internal(&mut self, cx: &mut Cx<'_>, index: usize) {
        let info = &mut self.infos[index];
        info.tick += 1;
        if info.tick < 0 {
            return;
        }
        if !info.started {
            self.start_test(cx, index);
        }
        while let Some((next, end)) = self.infos[index].checks
            && next <= self.infos[index].tick
        {
            self.infos[index].checks = (next + 1 < end).then_some((next + 1, end));
            if let Err(failure) = self.check_blocks(cx, index) {
                self.infos[index].fail(failure);
            }
        }
        let info = &mut self.infos[index];
        if info.tick > info.instance.max_ticks {
            let max_ticks = info.instance.max_ticks;
            info.fail(Failure::Timeout(Component::translate(
                "test.error.timeout.no_result",
                [max_ticks.into()],
            )));
        }
    }

    /// `startTest`：标成运行中，跑测试本体。
    ///
    /// `startTest`: mark running, then run the test itself.
    fn start_test(&mut self, cx: &mut Cx<'_>, index: usize) {
        let now = cx.region.now_millis();
        let info = &mut self.infos[index];
        info.started = true;
        info.started_at = Some(now);
        info.data.status = 1;
        if let Some(pos) = info.pos {
            crate::test_block_editor::set(cx.region, pos, &info.data);
        }
        let kind = info.instance.kind.clone();
        match kind {
            TestKind::Function(function) => {
                // 专用服的 `test_function` 注册表只有内置的 `always_pass`。
                // A dedicated server's `test_function` registry holds only the built-in
                // `always_pass`.
                if function == "minecraft:always_pass" {
                    self.succeed(cx, index);
                } else {
                    self.infos[index].fail(Failure::Unknown(format!(
                        "Trying to access missing test function: {function}"
                    )));
                }
            }
            TestKind::BlockBased => {
                if let Err(failure) = self.start_blocks(cx, index) {
                    self.infos[index].fail(failure);
                }
            }
        }
    }

    /// `BlockBasedTestInstance.run`：触发唯一的开始方块，然后每刻检查一次。
    ///
    /// `BlockBasedTestInstance.run`: trigger the single start block, then check every tick.
    fn start_blocks(&mut self, cx: &mut Cx<'_>, index: usize) -> Result<(), Failure> {
        let starts = self.find_blocks(cx.region, index, TestBlockMode::Start);
        let tick = self.infos[index].tick;
        let mode_error = |key: &str| Failure::Assert {
            message: Component::translate(key, [mode_name(TestBlockMode::Start).into()]),
            tick,
        };
        let start = match starts.as_slice() {
            [] => return Err(mode_error("test_block.error.missing")),
            [start] => *start,
            _ => return Err(mode_error("test_block.error.too_many")),
        };
        with_world(cx.region, |world| {
            let state = world.block_state(start);
            test_block::trigger(state, world, start);
        });
        if test_block_mode(cx.region, start) == Some(TestBlockMode::Start) {
            crate::test_block_editor::log(cx.region, start);
        }
        let end = self.infos[index].instance.max_ticks;
        if tick < end {
            self.infos[index].checks = Some((tick, end));
        }
        Ok(())
    }

    /// `BlockBasedTestInstance` 每刻的检查。 / The per-tick check of `BlockBasedTestInstance`.
    fn check_blocks(&mut self, cx: &mut Cx<'_>, index: usize) -> Result<(), Failure> {
        let tick = self.infos[index].tick;
        let accepts = self.find_blocks(cx.region, index, TestBlockMode::Accept);
        if accepts.is_empty() {
            return Err(Failure::Assert {
                message: Component::translate(
                    "test_block.error.missing",
                    [mode_name(TestBlockMode::Accept).into()],
                ),
                tick,
            });
        }
        if accepts.iter().any(|&pos| triggered(cx.region, pos)) {
            self.succeed(cx, index);
        }
        for pos in self.find_blocks(cx.region, index, TestBlockMode::Fail) {
            if triggered(cx.region, pos) {
                let message = test_block_message(cx.region, pos);
                return Err(Failure::Assert {
                    message: Component::text(message),
                    tick,
                });
            }
        }
        for pos in self.find_blocks(cx.region, index, TestBlockMode::Log) {
            if triggered(cx.region, pos) {
                crate::test_block_editor::log(cx.region, pos);
                with_world(cx.region, |world| {
                    let state = world.block_state(pos);
                    test_block::reset(state, world, pos);
                });
            }
        }
        Ok(())
    }

    /// `findTestBlocks`：结构里（模板坐标，x 最快、再 y、再 z）这种模式的测试方块。
    ///
    /// `findTestBlocks`: the structure's test blocks of this mode (template order: x fastest,
    /// then y, then z).
    fn find_blocks(&self, region: &Region, index: usize, mode: TestBlockMode) -> Vec<BlockPos> {
        let Some(layout) = self.infos[index].layout else {
            return Vec::new();
        };
        let [sx, sy, sz] = layout.size;
        let mut found = Vec::new();
        for z in 0..sz {
            for y in 0..sy {
                for x in 0..sx {
                    let pos = layout.absolute((x, y, z));
                    if test_block_mode(region, pos) == Some(mode) {
                        found.push(pos);
                    }
                }
            }
        }
        found
    }

    /// `GameTestInfo.succeed`：还没出错时收尾，并清掉结构框外扩一格里的非玩家实体。
    ///
    /// `GameTestInfo.succeed`: finish when no error yet and remove non-player entities in the
    /// structure box inflated by one.
    fn succeed(&mut self, cx: &mut Cx<'_>, index: usize) {
        if self.infos[index].error.is_some() {
            return;
        }
        self.finish(cx, index);
        if let Some(layout) = self.infos[index].layout {
            remove_entities(cx.region, aabb(layout.structure_box(), 1.0));
        }
    }

    /// `GameTestInfo.finish`。
    fn finish(&mut self, cx: &mut Cx<'_>, index: usize) {
        let now = cx.region.now_millis();
        let info = &mut self.infos[index];
        if !info.done {
            info.done = true;
            if let Some(started) = info.started_at {
                info.run_time = now.saturating_sub(started);
            }
        }
    }

    /// 测试通过时各个监听依次做的事：`ReportGameListener`、`TestSummaryDisplayer`、批次的
    /// `GameTestRunner$1`。
    ///
    /// What the listeners do in turn when a test passes: `ReportGameListener`,
    /// `TestSummaryDisplayer`, then the batch's `GameTestRunner$1`.
    fn test_passed(&mut self, cx: &mut Cx<'_>, index: usize) {
        let chain = self.infos[index].chain;
        self.chains[chain].successes += 1;
        let Chain {
            attempts,
            successes,
        } = self.chains[chain];
        let name = self.infos[index].name.clone();
        if self.retry.has_retries() {
            self.handle_retry(cx, index, true);
        } else if !self.infos[index].flaky() {
            let text = format!(
                "{name} passed! ({}ms / {}gameticks)",
                self.infos[index].run_time, self.infos[index].tick
            );
            self.report_passed(cx, index, &text);
        } else if successes >= self.infos[index].instance.required_successes {
            let text = format!("{name} passed {successes} times of {attempts} attempts.");
            self.report_passed(cx, index, &text);
        } else {
            say(
                cx.region,
                Color::Green,
                &format!("Flaky test {name} succeeded, attempt: {attempts} successes: {successes}"),
            );
            self.rerun_test(index);
        }
        self.show_summary(cx);
        if let Some(layout) = self.infos[index].layout {
            remove_barriers(cx.region, &layout);
        }
    }

    /// 测试失败时各个监听依次做的事，`FailedTestTracker` 记下这个测试。
    ///
    /// What the listeners do in turn when a test fails; `FailedTestTracker` remembers it.
    fn test_failed(&mut self, cx: &mut Cx<'_>, index: usize) {
        let chain = self.infos[index].chain;
        let Chain {
            attempts,
            successes,
        } = self.chains[chain];
        let info = &self.infos[index];
        let name = info.name.clone();
        if !info.flaky() {
            let failure = info.error.clone();
            if let Some(failure) = failure {
                self.report_failure(cx, index, &failure);
            }
            if self.retry.has_retries() {
                self.handle_retry(cx, index, false);
            }
        } else {
            let instance = info.instance.clone();
            let mut text = format!(
                "Flaky test {name} failed, attempt: {attempts}/{}",
                instance.max_attempts
            );
            if instance.required_successes > 1 {
                text.push_str(&format!(
                    ", successes: {successes} ({} required)",
                    instance.required_successes
                ));
            }
            say(cx.region, Color::Yellow, &text);
            if instance.max_attempts - attempts + successes >= instance.required_successes {
                self.rerun_test(index);
            } else {
                let message = format!(
                    "Not enough successes: {successes} out of {attempts} attempts. Required successes: {}. max attempts: {}.",
                    instance.required_successes, instance.max_attempts
                );
                let cause = self.infos[index].error.clone().map(Box::new);
                self.report_failure(cx, index, &Failure::Exhausted(message, cause));
            }
        }
        self.show_summary(cx);
        let instance = self.infos[index].instance.clone();
        let failed = &mut cx.global.game_tests.failed;
        if !failed.iter().any(|(known, _)| *known == name) {
            failed.push((name, instance));
        }
    }

    /// `handleRetry`。
    fn handle_retry(&mut self, cx: &mut Cx<'_>, index: usize, passed: bool) {
        let Chain {
            attempts,
            successes,
        } = self.chains[self.infos[index].chain];
        let mut head = format!(
            "[Run: {attempts:4}, Ok: {successes:4}, Fail: {:4}",
            attempts - successes
        );
        if !self.retry.unlimited() {
            head.push_str(&format!(", Left: {:4}", self.retry.tries - attempts));
        }
        head.push(']');
        let tail = format!(
            "{} {}! {}ms",
            self.infos[index].name,
            if passed { "passed" } else { "failed" },
            self.infos[index].run_time
        );
        let text = format!("{head:<53}{tail}");
        if passed {
            self.report_passed(cx, index, &text);
        } else {
            say(cx.region, Color::Red, &text);
        }
        if self.retry.has_tries_left(attempts, successes) {
            self.rerun_test(index);
        }
    }

    /// `ReportGameListener.reportPassed`：方块标成完成，全服说一声。
    ///
    /// `ReportGameListener.reportPassed`: mark the block finished and tell everyone.
    fn report_passed(&mut self, cx: &mut Cx<'_>, index: usize, text: &str) {
        let info = &mut self.infos[index];
        info.data.status = 2;
        if let Some(pos) = info.pos {
            crate::test_block_editor::set(cx.region, pos, &info.data);
        }
        say(cx.region, Color::Green, text);
    }

    /// `ReportGameListener.reportFailure`：方块记下错误，全服说一声。
    ///
    /// `ReportGameListener.reportFailure`: record the error on the block and tell everyone.
    fn report_failure(&mut self, cx: &mut Cx<'_>, index: usize, failure: &Failure) {
        let info = &mut self.infos[index];
        let shown = match failure {
            Failure::Assert { .. } => failure.description(),
            _ => Component::text(failure.describe()),
        };
        info.data.status = 2;
        info.data.error_message = Some(shown);
        if let Some(pos) = info.pos {
            crate::test_block_editor::set(cx.region, pos, &info.data);
        }
        let mut text = failure.message();
        if let Failure::Exhausted(_, Some(cause)) = failure {
            text.push_str(" cause: ");
            text.push_str(&cause.describe());
        }
        let (prefix, color) = if info.required() {
            ("", Color::Red)
        } else {
            ("(optional)", Color::Yellow)
        };
        let line = format!("{prefix}{} failed! {text}", info.name);
        say(cx.region, color, &line);
    }

    /// `TestSummaryDisplayer.showTestSummaryIfAllDone`。
    fn show_summary(&mut self, cx: &mut Cx<'_>) {
        if !self.tracked.iter().all(|&index| self.infos[index].done) {
            return;
        }
        let total = self.tracked.len() as i32;
        let failed = |required: bool| {
            self.tracked
                .iter()
                .filter(|&&index| {
                    let info = &self.infos[index];
                    info.error.is_some() && info.required() == required
                })
                .count() as i32
        };
        let (required, optional) = (failed(true), failed(false));
        feedback::success(
            cx.region,
            self.source,
            Component::translate("commands.test.summary", [total.into()]),
            true,
        );
        if required > 0 {
            feedback::send_failure(
                cx.region,
                self.source,
                &Component::translate("commands.test.summary.failed", [required.into()]),
            );
        } else {
            feedback::success(
                cx.region,
                self.source,
                Component::translate("commands.test.summary.all_required_passed", [])
                    .color(Color::Green),
                true,
            );
        }
        if optional > 0 {
            feedback::send_system(
                cx.region,
                self.source,
                &Component::translate("commands.test.summary.optional_failed", [optional.into()]),
            );
        }
    }

    /// `TestEnvironmentDefinition.activate`：按定义改世界，记下旧值。
    ///
    /// `TestEnvironmentDefinition.activate`: change the world as defined and save the old
    /// values.
    fn activate(cx: &mut Cx<'_>, environment: &EnvironmentRef) -> Activation {
        let registry = cx.global.packs.data.game_tests().clone();
        activate(cx, &registry, environment)
    }

    /// `endCurrentEnvironment`：`Activation.teardown`。
    ///
    /// `endCurrentEnvironment`: `Activation.teardown`.
    fn end_environment(&mut self, cx: &mut Cx<'_>) {
        if let Some(activation) = self.environment.take() {
            teardown(cx, activation);
        }
    }
}

fn activate(
    cx: &mut Cx<'_>,
    registry: &super::registry::Registry,
    environment: &EnvironmentRef,
) -> Activation {
    let Some(environment) = registry.environment(environment) else {
        return Activation::Nothing;
    };
    match environment.as_ref() {
        Environment::AllOf(parts) => Activation::All(
            parts
                .iter()
                .map(|part| activate(cx, registry, part))
                .collect(),
        ),
        Environment::GameRules(rules) => {
            // `GameRuleMap.of()` 先记下每条规则原来的值，再 `setAll`。
            // `GameRuleMap.of()` saves every rule's value first, then `setAll`.
            let mut saved = Vec::with_capacity(rules.len());
            for (name, _) in rules {
                if let Some(index) = mc_bamboo_data::gamerules::find(name) {
                    saved.push((index, cx.global.rules().serialize(index)));
                }
            }
            for (name, value) in rules {
                let Some(index) = mc_bamboo_data::gamerules::find(name) else {
                    continue;
                };
                let text = match value {
                    RuleValue::Bool(flag) => flag.to_string(),
                    RuleValue::Int(number) => number.to_string(),
                };
                set_rule(cx, index, &text);
            }
            Activation::Rules(saved)
        }
        Environment::ClockTime { clock, time } => {
            let Some(previous) = cx.global.clock_named(clock).map(|clock| clock.total_ticks) else {
                return Activation::Nothing;
            };
            set_clock(cx, clock, i64::from(*time));
            Activation::Clock(clock.clone(), previous)
        }
        Environment::Difficulty(ordinal) => {
            let previous = cx.global.state().difficulty;
            let difficulty = crate::world_state::Difficulty::ALL
                .get(usize::from(*ordinal))
                .copied()
                .unwrap_or(crate::world_state::Difficulty::Normal);
            set_difficulty(cx, difficulty);
            Activation::Difficulty(previous)
        }
        Environment::Weather(kind) => {
            let weather = cx.global.state().weather;
            let previous = if weather.thundering {
                WeatherKind::Thunder
            } else if weather.raining {
                WeatherKind::Rain
            } else {
                WeatherKind::Clear
            };
            apply_weather(cx, *kind);
            Activation::Weather(previous)
        }
        Environment::Functions { setup, teardown } => {
            if let Some(name) = setup {
                run_function(cx, name);
            }
            Activation::Function(teardown.clone())
        }
        Environment::Timelines(names) => {
            // 包时间线按本世界的表找下标，读表要绑着这个世界。
            // Pack timelines are looked up in this world's table, which needs the world bound.
            let layers = {
                let _bound = cx.global.bind_data();
                Timelines::for_test(cx.region.facts, names)
            };
            let previous = cx.global.game_tests.timelines[cx.region.dim].replace(layers);
            cx.global.publish(cx.region);
            Activation::Timelines(previous)
        }
    }
}

fn teardown(cx: &mut Cx<'_>, activation: Activation) {
    match activation {
        Activation::All(parts) => {
            for part in parts.into_iter().rev() {
                teardown(cx, part);
            }
        }
        Activation::Rules(saved) => {
            for (index, before) in saved {
                set_rule(cx, index, &before);
            }
        }
        Activation::Clock(name, ticks) => set_clock(cx, &name, ticks),
        Activation::Difficulty(difficulty) => set_difficulty(cx, difficulty),
        Activation::Weather(kind) => {
            // `ServerLevel.resetWeatherCycle` 再 `Type.apply`。
            // `ServerLevel.resetWeatherCycle`, then `Type.apply`.
            let mut weather = cx.global.state().weather;
            weather.rain_time = 0;
            weather.raining = false;
            weather.thunder_time = 0;
            weather.thundering = false;
            set_weather(cx, weather);
            apply_weather(cx, kind);
        }
        Activation::Timelines(previous) => {
            cx.global.game_tests.timelines[cx.region.dim] = previous;
            cx.global.publish(cx.region);
        }
        Activation::Function(Some(name)) => run_function(cx, &name),
        Activation::Function(None) | Activation::Nothing => {}
    }
}

/// `ServerClockManager.setTotalTicks`，再把新时间发给客户端。
///
/// `ServerClockManager.setTotalTicks`, then send the new time to clients.
fn set_clock(cx: &mut Cx<'_>, name: &str, ticks: i64) {
    let Some(clock) = cx.global.clock_named_mut(name) else {
        return;
    };
    clock.set_total_ticks(ticks);
    crate::command::time::publish(cx.global, cx.region, name);
}

/// `MinecraftServer.setDifficulty(difficulty, true)`：不看锁定，改完广播难度包。
///
/// `MinecraftServer.setDifficulty(difficulty, true)`: ignore the lock and broadcast the
/// difficulty packet.
fn set_difficulty(cx: &mut Cx<'_>, difficulty: crate::world_state::Difficulty) {
    cx.global.set_difficulty(difficulty);
    let frames = cx.global.difficulty_frames();
    cx.region.links.broadcast(&frames);
}

/// `Weather.Type.apply` → `MinecraftServer.setWeatherParameters`：晴天 100000 刻，雨和雷暴
/// 下 100000 刻。
///
/// `Weather.Type.apply` → `MinecraftServer.setWeatherParameters`: clear for 100000 ticks,
/// rain and thunder for 100000 ticks.
fn apply_weather(cx: &mut Cx<'_>, kind: WeatherKind) {
    let (clear, rain, raining, thundering) = match kind {
        WeatherKind::Clear => (100_000, 0, false, false),
        WeatherKind::Rain => (0, 100_000, true, false),
        WeatherKind::Thunder => (0, 100_000, true, true),
    };
    let mut weather = cx.global.state().weather;
    weather.clear_time = clear;
    weather.rain_time = rain;
    weather.thunder_time = rain;
    weather.raining = raining;
    weather.thundering = thundering;
    set_weather(cx, weather);
}

fn set_weather(cx: &mut Cx<'_>, weather: crate::world_state::Weather) {
    let previous = cx.global.state().weather;
    cx.global.state_mut().weather = weather;
    crate::plugin::world_events::weather(cx.global, previous);
}

/// `Functions.run`：以游戏循环来源（权限 2、静默）跑这个函数；函数不存在时只记日志。
///
/// `Functions.run`: run the function as the game loop source (level 2, silent); a missing
/// function is only logged.
fn run_function(cx: &mut Cx<'_>, name: &str) {
    let Some(function) = cx.global.packs.data.functions.function(name).cloned() else {
        tracing::warn!("Test Batch failed for non-existent function {name}");
        return;
    };
    crate::datapack::run_all(
        &mut crate::global_port::GlobalPort::Direct(cx.global),
        cx.region,
        &[function],
    );
}

fn set_rule(cx: &mut Cx<'_>, index: usize, text: &str) -> bool {
    match cx.global.rules_mut().assign(index, text) {
        crate::gamerules::Assignment::Updated(_) => {
            cx.global.publish(cx.region);
            crate::gamerules::on_rule_changed(cx.global, cx.region, index);
            true
        }
        _ => false,
    }
}

/// `TestBlockMode.getDisplayName`。
fn mode_name(mode: TestBlockMode) -> Component {
    let key = match mode {
        TestBlockMode::Start => "test_block.mode.start",
        TestBlockMode::Log => "test_block.mode.log",
        TestBlockMode::Fail => "test_block.mode.fail",
        TestBlockMode::Accept => "test_block.mode.accept",
    };
    Component::translate(key, [])
}

fn test_block_mode(region: &Region, pos: BlockPos) -> Option<TestBlockMode> {
    let state = BlockState(region.chunks.block(pos)?);
    (state.block().default_state == blocks::TEST_BLOCK).then(|| state.get(TEST_BLOCK_MODE))
}

fn triggered(region: &mut Region, pos: BlockPos) -> bool {
    with_world(region, |world| world.is_test_block_triggered(pos))
}

/// `TestBlockEntity.getMessage`。
fn test_block_message(region: &Region, pos: BlockPos) -> String {
    match block_entity_cell::read(region, pos) {
        Ok(mc_bamboo_nbt::Tag::Compound(entries)) => entries
            .into_iter()
            .find_map(|(key, value)| match value {
                mc_bamboo_nbt::Tag::String(text) if key == "message" => Some(text),
                _ => None,
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// `ReportGameListener.say`：给每个在线玩家发一行带颜色的文字。
///
/// `ReportGameListener.say`: one coloured line to every online player.
fn say(region: &mut Region, color: Color, text: &str) {
    let line = Component::text(text.to_owned()).color(color);
    let frames = crate::links::encode_frames(&mc_bamboo_protocol::packet::play::SystemChat {
        content: &line,
        overlay: false,
    });
    crate::chat::broadcast_system_message(region, &frames, None);
}

pub(crate) fn with_world<T>(region: &mut Region, work: impl FnOnce(&mut World<'_>) -> T) -> T {
    let (result, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let result = work(&mut world);
        (result, world.into_effects())
    };
    crate::interaction::send_effects(region, None, &effects);
    result
}

fn set_block(region: &mut Region, pos: BlockPos, state: BlockState, flags: u32) {
    with_world(region, |world| {
        world.set_block(pos, state, flags);
    });
}

/// 删掉范围里的非玩家实体。 / Remove the non-player entities in the box.
fn remove_entities(region: &mut Region, area: Aabb) {
    with_world(region, |world| {
        for uid in world.entity_ids_in(area) {
            world.remove_entity(uid);
        }
    });
}

/// `TestInstanceBlockEntity.placeStructure()`：清空测试框、清实体、放模板。模板不存在时
/// 什么也不做，返回假。
///
/// `TestInstanceBlockEntity.placeStructure()`: clear the test box and its entities, then place
/// the template. Returns false, doing nothing, when the template is missing.
pub(crate) fn place_template(region: &mut Region, layout: &Layout, structure: &str) -> bool {
    let Some(found) = region.global.templates.get(structure) else {
        return false;
    };
    let template = found.template().clone();
    clear_space(region, layout.test_box());
    remove_entities(region, aabb(layout.test_box(), 0.0));
    let options = crate::command::place::Placement {
        mirror: 0,
        rotation: layout.rotation,
        strict: false,
        integrity: 1.0,
        seed: 0,
        ignore_entities: false,
    };
    crate::command::place::place_loaded(
        region,
        crate::command::console::SOURCE,
        &template,
        layout.start_corner(),
        &options,
    )
}

/// `StructureUtils.clearSpaceForStructure`：框里全换成空气，每格再更新邻居。
///
/// `StructureUtils.clearSpaceForStructure`: air everywhere in the box, then neighbour updates
/// per cell.
pub(crate) fn clear_space(region: &mut Region, (min, max): (BlockPos, BlockPos)) {
    with_world(region, |world| {
        for z in min.z..=max.z {
            for y in min.y..=max.y {
                for x in min.x..=max.x {
                    let pos = BlockPos::new(x, y, z);
                    world.set_block(pos, BlockState(blocks::AIR), CLEAR_FLAGS);
                    world.update_neighbors_at(pos, BlockState(blocks::AIR).block());
                }
            }
        }
    });
    remove_entities(region, aabb((min, max), 0.0));
}

/// `processStructureBoundary`：结构框外面一圈（四周和底面，顶面只在不要天空时）。
///
/// `processStructureBoundary`: the shell around the structure box (sides and floor, the roof
/// only without sky access).
fn boundary(layout: &Layout, mut visit: impl FnMut(BlockPos)) {
    let (min, max) = layout.structure_box();
    let (min, max) = (
        BlockPos::new(min.x - 1, min.y - 1, min.z - 1),
        BlockPos::new(max.x + 1, max.y + 1, max.z + 1),
    );
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let side = x == min.x || x == max.x || z == min.z || z == max.z || y == min.y;
                let top = y == max.y;
                if side || (top && !layout.sky_access) {
                    visit(BlockPos::new(x, y, z));
                }
            }
        }
    }
}

/// `encaseStructure`：外壳上不是测试实例方块的格换成屏障。
///
/// `encaseStructure`: barriers on the shell wherever there is no test instance block.
pub(crate) fn encase(region: &mut Region, layout: &Layout) {
    let mut cells = Vec::new();
    boundary(layout, |pos| cells.push(pos));
    with_world(region, |world| {
        for pos in cells {
            if world.block_state(pos).block().default_state != blocks::TEST_INSTANCE_BLOCK {
                world.set_block(pos, BlockState(blocks::BARRIER), UPDATE_ALL);
            }
        }
    });
}

/// `removeBarriers`：外壳上的屏障换回空气。
///
/// `removeBarriers`: barriers on the shell back to air.
pub(crate) fn remove_barriers(region: &mut Region, layout: &Layout) {
    let mut cells = Vec::new();
    boundary(layout, |pos| cells.push(pos));
    with_world(region, |world| {
        for pos in cells {
            if world.block_state(pos).block().default_state == blocks::BARRIER {
                world.set_block(pos, BlockState(blocks::AIR), UPDATE_ALL);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(rotation: u8) -> Layout {
        Layout {
            block: BlockPos::new(10, 64, 20),
            size: [3, 2, 5],
            rotation,
            padding: 0,
            sky_access: false,
        }
    }

    /// 结构从方块往上一格、往南一格开始；转 90° 时 x、z 尺寸互换，起点按官方
    /// `getStartCorner` 挪到转后的模板原点。
    ///
    /// The structure starts one up and one south of the block; a 90° turn swaps the x and z
    /// sizes, and the start corner moves to the rotated template origin like vanilla
    /// `getStartCorner`.
    #[test]
    fn the_layout_follows_the_vanilla_geometry() {
        let plain = layout(0);
        assert_eq!(plain.structure_pos(), BlockPos::new(10, 65, 21));
        assert_eq!(
            plain.structure_box(),
            (BlockPos::new(10, 65, 21), BlockPos::new(12, 66, 25))
        );
        assert_eq!(plain.start_corner(), BlockPos::new(10, 65, 21));
        let turned = layout(1);
        assert_eq!(
            turned.structure_box(),
            (BlockPos::new(10, 65, 21), BlockPos::new(14, 66, 23))
        );
        assert_eq!(turned.start_corner(), BlockPos::new(14, 65, 21));
        // 转过之后模板的每一格都落在结构框里。
        // Every template cell lands inside the structure box after turning.
        for rotation in 0..4 {
            let layout = layout(rotation);
            let (min, max) = layout.structure_box();
            for z in 0..5 {
                for x in 0..3 {
                    let pos = layout.absolute((x, 0, z));
                    assert!(
                        (min.x..=max.x).contains(&pos.x) && (min.z..=max.z).contains(&pos.z),
                        "rotation {rotation}: {pos:?}"
                    );
                }
            }
        }
    }

    /// `RetryOptions.hasTriesLeft`：次数用完或出错且要求停下时不再重跑。
    ///
    /// `RetryOptions.hasTriesLeft`: no rerun once tries run out, or after a failure when told
    /// to halt.
    #[test]
    fn retries_follow_retry_options() {
        let twice = Retry {
            tries: 2,
            halt_on_failure: false,
        };
        assert!(twice.has_tries_left(1, 1));
        assert!(twice.has_tries_left(1, 0));
        assert!(!twice.has_tries_left(2, 2));
        let until_failed = Retry {
            tries: 0,
            halt_on_failure: true,
        };
        assert!(until_failed.has_tries_left(50, 50));
        assert!(!until_failed.has_tries_left(3, 2));
        assert!(!Retry::NONE.has_retries());
    }

    /// 失败的文字照官方异常：断言是 `test.error.tick`，超时是本身的描述，未知错误带原因。
    ///
    /// Failure texts follow the vanilla exceptions: asserts wrap `test.error.tick`, timeouts
    /// are their own description, unknown errors carry the cause.
    #[test]
    fn failure_messages_follow_the_vanilla_exceptions() {
        let assert = Failure::Assert {
            message: Component::text("Boom"),
            tick: 3,
        };
        assert_eq!(assert.message(), "Boom on tick 3");
        let timeout = Failure::Timeout(Component::translate(
            "test.error.timeout.no_result",
            [20.into()],
        ));
        assert_eq!(timeout.message(), "Didn't succeed or fail within 20 ticks");
        let unknown = Failure::Unknown("Trying to access missing test function: a:b".into());
        assert_eq!(
            plain(&unknown.description()),
            "Unknown internal error: Trying to access missing test function: a:b"
        );
        let exhausted = Failure::Exhausted("Not enough".into(), Some(Box::new(assert)));
        assert_eq!(exhausted.describe(), "Boom on tick 3");
    }
}
