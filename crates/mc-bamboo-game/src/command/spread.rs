//! `/spreadplayers`：官方 `SpreadPlayersCommand`。
//!
//! 在以 `center` 为中心、半边长 `maxRange` 的正方形里随机放 N 个点（N 是目标数，按队伍分时是
//! 队伍数），反复把彼此近于 `spreadDistance` 的点推开、夹回正方形、给站不住的点重新随机，最多
//! 10000 轮；然后把目标逐个传到点所在方块的中心、`getSpawnY` 找到的落脚高度上。随机源照官方
//! `RandomSource.createThreadLocalInstance()`（每次不同的种子）。候选落点所在的区块没加载时，持票等区块交付后继续。
//!
//! `/spreadplayers`: official `SpreadPlayersCommand`. N random points (N is the number of
//! targets, or of teams when respecting teams) go into the square around `center` with
//! half side `maxRange`; for at most 10000 rounds points closer than `spreadDistance`
//! are pushed apart, clamped back into the square, and unsafe ones re-randomised; then
//! the targets are teleported one by one to the centre of each point's block at the
//! height `getSpawnY` finds. The random source follows official
//! `RandomSource.createThreadLocalInstance()` (a different seed each time). Wait for the candidate chunks before checking the ground.

use std::cell::Cell;

use mc_bamboo_blocks::{BlockState, entity::JavaRandom};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::tags::block_tags;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::{CommandWorld, command_world::Dims};
use crate::{
    command::execute::SpreadCallbacks,
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select::{self, Target},
        source,
    },
    inbound::PlayerId,
    region::Region,
};

/// 官方 `MAX_ITERATION_COUNT`。
///
/// Official `MAX_ITERATION_COUNT`.
const MAX_ITERATION_COUNT: i32 = 10_000;

/// `spreadPositions` 里「最近距离」的初值：`(double) Float.MAX_VALUE`。
///
/// The initial "closest distance" in `spreadPositions`: `(double) Float.MAX_VALUE`.
const FAR: f64 = f32::MAX as f64;

thread_local! {
    /// 对拍和测试固定的随机种子（`SingleThreadedRandomSource` 的种子）；没设时每次用不同的种子。
    ///
    /// The random seed (of the `SingleThreadedRandomSource`) pinned by oracles and tests;
    /// when unset each run uses a different seed.
    static PINNED: Cell<Option<i64>> = const { Cell::new(None) };
}

/// 固定下一次 `/spreadplayers` 的随机种子（对拍和测试用）。
///
/// Pin the random seed of the next `/spreadplayers` (for oracles and tests).
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn pin_random_seed(seed: i64) {
    PINNED.with(|cell| cell.set(Some(seed)));
}

/// 官方 `RandomSource.createThreadLocalInstance()`：`new SingleThreadedRandomSource(
/// io.netty.util.internal.ThreadLocalRandom.current().nextLong())`。Netty 4.2 每次 `current()`
/// 都新建一个，种子来自一个全局计数器和 `System.nanoTime()`，所以官方每次都不一样；这里也
/// 每次换一个种子。
///
/// Official `RandomSource.createThreadLocalInstance()`: `new SingleThreadedRandomSource(
/// io.netty.util.internal.ThreadLocalRandom.current().nextLong())`. Netty 4.2 builds a new
/// one on every `current()`, seeded from a global counter and `System.nanoTime()`, so
/// vanilla differs every time; so does this.
fn thread_local_random() -> JavaRandom {
    let seed = PINNED
        .with(Cell::take)
        .unwrap_or_else(crate::spawn_landing::thread_local_seed);
    JavaRandom::new(seed)
}

/// 官方 `SpreadPlayersCommand.Position`。
///
/// Official `SpreadPlayersCommand.Position`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Position {
    x: f64,
    z: f64,
}

/// 官方 `Mth.nextDouble(random, min, max)`。
///
/// Official `Mth.nextDouble(random, min, max)`.
fn next_double(random: &mut JavaRandom, min: f64, max: f64) -> f64 {
    if min >= max {
        min
    } else {
        random.next_double() * (max - min) + min
    }
}

/// 读一格方块；世界高度以外是空气（`VOID_AIR`）。
///
/// Read one block; outside the build height it is air (`VOID_AIR`).
fn block(region: &Region, pos: BlockPos) -> BlockState {
    BlockState(
        region
            .chunks
            .block(pos)
            .unwrap_or(mc_bamboo_data::blocks::AIR),
    )
}

impl Position {
    fn dist(self, other: Self) -> f64 {
        let dx = self.x - other.x;
        let dz = self.z - other.z;
        (dx * dx + dz * dz).sqrt()
    }

    fn length(self) -> f64 {
        (self.x * self.x + self.z * self.z).sqrt()
    }

    fn normalize(&mut self) {
        let length = self.length();
        self.x /= length;
        self.z /= length;
    }

    fn move_away(&mut self, other: Self) {
        self.x -= other.x;
        self.z -= other.z;
    }

    fn clamp(&mut self, min_x: f64, min_z: f64, max_x: f64, max_z: f64) -> bool {
        let mut changed = false;
        if self.x < min_x {
            self.x = min_x;
            changed = true;
        } else if self.x > max_x {
            self.x = max_x;
            changed = true;
        }
        if self.z < min_z {
            self.z = min_z;
            changed = true;
        } else if self.z > max_z {
            self.z = max_z;
            changed = true;
        }
        changed
    }

    fn randomize(
        &mut self,
        random: &mut JavaRandom,
        min_x: f64,
        min_z: f64,
        max_x: f64,
        max_z: f64,
    ) {
        self.x = next_double(random, min_x, max_x);
        self.z = next_double(random, min_z, max_z);
    }

    /// 官方 `getSpawnY`：从 `maxHeight + 1` 往下找第一个「下面不是空气、自己和上面是空气」的
    /// 位置；找不到时是 `maxHeight + 1`。
    ///
    /// Official `getSpawnY`: from `maxHeight + 1` downwards, the first spot with a non-air
    /// block below and air at and above it; `maxHeight + 1` when there is none.
    fn spawn_y(self, region: &Region, max_height: i32) -> i32 {
        // 世界顶上全是空气（`VOID_AIR`），从很高的地方往下数时直接跳到世界顶，结果一样；
        // `maxHeight + 1` 的溢出照官方回绕。
        // Above the world everything is air (`VOID_AIR`), so a search starting very high
        // jumps straight to the world top with the same result; `maxHeight + 1` wraps like
        // vanilla.
        let height = region.chunks.height();
        let top = i64::from(height.top_y());
        let x = self.x.floor() as i32;
        let z = self.z.floor() as i32;
        let air = |y: i64| match i32::try_from(y) {
            Ok(y) if i64::from(y) < top => block(region, BlockPos::new(x, y, z)).is_air(),
            _ => true,
        };
        let mut y = i64::from(max_height) + 1;
        let mut above = air(y);
        y -= 1;
        let mut here = air(y);
        if y > top {
            y = top;
            above = true;
            here = true;
        }
        while y > i64::from(height.min_y()) {
            y -= 1;
            let below = air(y);
            if !below && here && above {
                return i32::try_from(y + 1).unwrap_or(i32::MAX);
            }
            above = here;
            here = below;
        }
        max_height.wrapping_add(1)
    }

    /// 官方 `isSafe`：落脚方块低于 `maxHeight`、不是液体、在 `#entities_can_teleport_to` 里。
    ///
    /// Official `isSafe`: the block stood on is below `maxHeight`, not a liquid, and in
    /// `#entities_can_teleport_to`.
    fn is_safe(self, region: &Region, max_height: i32) -> bool {
        let pos = BlockPos::containing(Vec3::new(
            self.x,
            f64::from(self.spawn_y(region, max_height).wrapping_sub(1)),
            self.z,
        ));
        let state = block(region, pos);
        pos.y < max_height
            && !state.is_liquid()
            && state.is_tagged(block_tags::ENTITIES_CAN_TELEPORT_TO)
    }
}

/// 一个目标的队伍（官方 `getTeam()`；只有玩家算队伍，别的实体都归 `null`）。
///
/// A target's team (official `getTeam()`; only players count, other entities are `null`).
fn team_of(region: &Region, target: Target) -> Option<String> {
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .and_then(|player| region.global.scoreboard.team_of(&player.name))
            .map(str::to_owned),
        Target::World(_) => None,
    }
}

struct Area {
    min_x: f64,
    min_z: f64,
    max_x: f64,
    max_z: f64,
}

/// 只在距离收敛时等待区块，重试本轮不重抽点，也不额外消耗一次迭代。
/// Wait only after separation converges. Retrying this pass costs no draws or iterations.
pub(crate) struct Plan {
    center_x: f32,
    center_z: f32,
    distance: f64,
    area: Area,
    max_height: i32,
    teams: bool,
    targets: Vec<Target>,
    positions: Vec<Position>,
    random: JavaRandom,
    iteration: i32,
}

fn column(position: &Position) -> Option<ChunkPos> {
    let x = position.x.floor() as i32;
    let z = position.z.floor() as i32;
    // Level.getBlockState 检查 ChunkPos.isValid，范围比世界边界大。
    // Level.getBlockState checks ChunkPos.isValid, which extends beyond the world border.
    let chunk = BlockPos::new(x, 0, z).chunk();
    (chunk.x.abs().max(chunk.z.abs()) <= 2_097_061).then_some(chunk)
}

impl Plan {
    pub(crate) fn chunks(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.positions.iter().filter_map(column)
    }

    fn spread(&mut self, region: &Region) -> Option<(bool, f64)> {
        let random = &mut self.random;
        let distance = self.distance;
        let area = &self.area;
        let positions = &mut self.positions;
        let mut moved = true;
        let mut closest = FAR;
        while self.iteration < MAX_ITERATION_COUNT && moved {
            moved = false;
            closest = FAR;
            for index in 0..positions.len() {
                let position = positions[index];
                let mut neighbours = 0;
                let mut push = Position::default();
                for (other_index, other) in positions.iter().enumerate() {
                    if index == other_index {
                        continue;
                    }
                    let dist = position.dist(*other);
                    closest = closest.min(dist);
                    if dist < distance {
                        neighbours += 1;
                        push.x += other.x - position.x;
                        push.z += other.z - position.z;
                    }
                }
                if neighbours > 0 {
                    push.x /= f64::from(neighbours);
                    push.z /= f64::from(neighbours);
                    if push.length() > 0.0 {
                        push.normalize();
                        positions[index].move_away(push);
                    } else {
                        positions[index]
                            .randomize(random, area.min_x, area.min_z, area.max_x, area.max_z);
                    }
                    moved = true;
                }
                if positions[index].clamp(area.min_x, area.min_z, area.max_x, area.max_z) {
                    moved = true;
                }
            }
            if !moved {
                if positions
                    .iter()
                    .filter_map(column)
                    .any(|p| !region.chunks.is_loaded(p))
                {
                    return None;
                }
                for position in positions.iter_mut() {
                    if column(position).is_none() || !position.is_safe(region, self.max_height) {
                        position.randomize(random, area.min_x, area.min_z, area.max_x, area.max_z);
                        moved = true;
                    }
                }
            }
            self.iteration += 1;
        }
        if closest == FAR {
            closest = 0.0;
        }
        Some((self.iteration < MAX_ITERATION_COUNT, closest))
    }
}

/// 官方 `setPlayerPositions`：按目标顺序取点（按队伍分时同队共用第一次给这支队伍的点），
/// 传送到方块中心和落脚高度，保留各自的朝向；返回每个点到别的点的最近距离的平均值。
///
/// Official `setPlayerPositions`: points are taken in target order (with teams, a team
/// shares the point first given to it), each target teleports to the block centre at the
/// landing height keeping its rotation; returns the mean of each point's distance to its
/// nearest other point.
fn place(
    region: &mut CommandWorld<'_>,
    targets: &[Target],
    positions: &[Position],
    max_height: i32,
    teams: bool,
) -> f64 {
    let mut total = 0.0;
    let mut next = 0;
    let mut assigned: Vec<(Option<String>, usize)> = Vec::new();
    for &target in targets {
        let index = if teams {
            let team = team_of(region.holder(target), target);
            match assigned.iter().find(|(known, _)| *known == team) {
                Some(&(_, index)) => index,
                None => {
                    assigned.push((team, next));
                    next += 1;
                    next - 1
                }
            }
        } else {
            next += 1;
            next - 1
        };
        let Some(&position) = positions.get(index) else {
            continue;
        };
        let landing = Vec3::new(
            position.x.floor() + 0.5,
            f64::from(position.spawn_y(region, max_height)),
            position.z.floor() + 0.5,
        );
        // 官方 `teleportTo(来源的维度, …)`：别的维度的目标跨维度送过来。
        // Official `teleportTo(the source's level, …)`: targets elsewhere cross over.
        crate::command::teleport_keeping_rotation_into(region, target, landing);
        let mut nearest = f64::MAX;
        for (other_index, other) in positions.iter().enumerate() {
            if other_index != index {
                nearest = nearest.min(position.dist(*other));
            }
        }
        total += nearest;
    }
    if targets.len() < 2 {
        0.0
    } else {
        total / targets.len() as f64
    }
}

/// `/spreadplayers <center> <spreadDistance> <maxRange> [under <maxHeight>] <respectTeams> <targets>`。
pub(crate) fn start(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    callbacks: impl FnOnce() -> Option<SpreadCallbacks>,
) -> Result<bool, CommandFail> {
    let from = source::of(region, id);
    let center = parsed
        .get("center")
        .and_then(Value::as_vec2)
        .ok_or_else(|| fail("command.failed"))?;
    // `Vec2Argument.getVec2`：两个坐标按来源位置解开，再转成 `float`。
    // `Vec2Argument.getVec2`: both coordinates resolve against the source position and
    // become `float`s.
    let center_x = center[0].get(from.position.x) as f32;
    let center_z = center[1].get(from.position.z) as f32;
    let distance = parsed
        .get("spreadDistance")
        .and_then(Value::as_float)
        .ok_or_else(|| fail("command.failed"))?;
    let range = parsed
        .get("maxRange")
        .and_then(Value::as_float)
        .ok_or_else(|| fail("command.failed"))?;
    // 没写 `under` 时是 `getMaxY() + 1`。
    // Without `under` it is `getMaxY() + 1`.
    let max_height = parsed
        .get("maxHeight")
        .and_then(Value::as_integer)
        .unwrap_or(region.chunks.height().top_y());
    let teams = parsed
        .get("respectTeams")
        .and_then(Value::as_bool)
        .ok_or_else(|| fail("command.failed"))?;
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::targets(region, id, source::level(region, id), selector)?;
    let min_y = region.chunks.height().min_y();
    if max_height < min_y {
        return Err(fail_with(
            "commands.spreadplayers.failed.invalid.height",
            [max_height.into(), min_y.into()],
        ));
    }
    let mut random = thread_local_random();
    let area = Area {
        min_x: f64::from(center_x - range),
        min_z: f64::from(center_z - range),
        max_x: f64::from(center_x + range),
        max_z: f64::from(center_z + range),
    };
    let count = if teams {
        let mut seen: Vec<Option<String>> = Vec::new();
        for &target in &targets {
            let team = team_of(region.holder(target), target);
            if !seen.contains(&team) {
                seen.push(team);
            }
        }
        seen.len()
    } else {
        targets.len()
    };
    let mut positions = vec![Position::default(); count];
    for position in &mut positions {
        position.randomize(&mut random, area.min_x, area.min_z, area.max_x, area.max_z);
    }
    let mut plan = Plan {
        center_x,
        center_z,
        distance: f64::from(distance),
        area,
        max_height,
        teams,
        targets,
        positions,
        random,
        iteration: 0,
    };
    if let Some(result) = plan.advance(region, id) {
        feedback::set_result(result?);
        return Ok(true);
    }
    crate::structure_editor::defer_spread(region, id, parsed, plan, callbacks());
    Ok(false)
}

impl Plan {
    /// 返回完成时的命令结果，尚缺区块则留到下一次交付。
    /// Return the command result when complete, or wait for another chunk delivery.
    pub(crate) fn advance(
        &mut self,
        region: &mut CommandWorld<'_>,
        id: PlayerId,
    ) -> Option<Result<i32, CommandFail>> {
        let (settled, closest) = self.spread(region)?;
        let count = self.positions.len();
        let Self {
            center_x,
            center_z,
            teams,
            max_height,
            ..
        } = *self;
        let count_arg = i32::try_from(count).unwrap_or(i32::MAX);
        if !settled {
            let key = if teams {
                "commands.spreadplayers.failed.teams"
            } else {
                "commands.spreadplayers.failed.entities"
            };
            return Some(Err(fail_with(
                key,
                [
                    count_arg.into(),
                    center_x.into(),
                    center_z.into(),
                    TranslateArg::from(crate::command::java_fixed(closest, 2)),
                ],
            )));
        }
        let average = place(region, &self.targets, &self.positions, max_height, teams);
        let key = if teams {
            "commands.spreadplayers.success.teams"
        } else {
            "commands.spreadplayers.success.entities"
        };
        feedback::success(
            region,
            id,
            Component::translate(
                key,
                [
                    count_arg.into(),
                    center_x.into(),
                    center_z.into(),
                    TranslateArg::from(crate::command::java_fixed(average, 2)),
                ],
            ),
            true,
        );
        Some(Ok(count_arg))
    }
}

#[cfg(test)]
mod tests;
