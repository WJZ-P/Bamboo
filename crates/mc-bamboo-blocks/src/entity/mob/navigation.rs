//! 导航：官方 `PathNavigation` 加 `GroundPathNavigation`。
//!
//! 跟着路径走、卡住检测、超时、重算都在这里；真正的搜索在 [`super::path`]。
//! 精确模式下 `create_path` 当场同步算出路径，算的入口只有 [`find_path`] 一处，
//! 以后挪到独立的寻路阶段时从这里拆开。
//!
//! Navigation: vanilla `PathNavigation` plus `GroundPathNavigation`. The search itself
//! lives in [`super::path`]; [`find_path`] is the single seam for a later pathfinding phase.

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::{PathType, tags::block_tags, tags::fluid_tags};

use super::{
    path::{
        EvaluatorFlags, MultiTargetPathRequest, Path, PathMob, PathRequest, find_path_to_targets,
        find_path_with_random, max_y,
    },
    pathfinding::{self, Action, NavRequest, Replay},
};
use crate::{
    entity::{EntityUid, JavaRandom, ctx::BlockView},
    shape::CollisionContext,
};

/// 独立导航夹具只下达一次移动目标。固定位置时仅推进导航，不运行物理。
/// Set one move target or tick navigation alone while the mob is held in place.
#[cfg(feature = "oracle-samples")]
pub fn follow_for_oracle(
    view: &dyn BlockView,
    entity: &mut crate::entity::Entity,
    start: Option<(Vec3, f64)>,
) -> Option<bool> {
    entity.with_mob(|me, mob| {
        if let Some((target, speed)) = start {
            let _ = super::motion::update_fluid_interaction(me, mob, view, None);
            let nav = super::living::nav_mob_own(me, mob, view);
            return mob
                .navigation
                .move_to(view, nav.with_random(&mut me.random), target, speed);
        }
        let nav = super::living::nav_mob_own(me, mob, view);
        if let Some((wanted, speed)) = mob.navigation.tick(view, nav.with_random(&mut me.random)) {
            mob.mover
                .set_wanted_position(wanted.x, wanted.y, wanted.z, speed);
        }
        true
    })
}

/// 导航要看的生物状态，每次调用前从生物身上拍一份。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavMob {
    pub path: PathMob,
    /// `LivingEntity.getSpeed()`。
    pub speed: f32,
    /// `isInLiquid()`。
    pub in_liquid: bool,
    /// 这份导航的所有者是否是乘客。
    /// Whether the owner of this navigation is a passenger.
    pub passenger: bool,
    /// `getAttributeValue(FOLLOW_RANGE)`。
    pub follow_range: f64,
    pub game_time: i64,
    /// 这份导航（以及独立寻路阶段里挂起的请求）属于哪个实体。骑手借载具导航时
    /// 是**载具**的 uid，路径按载具的尺寸和位置算，请求也按载具记账。
    ///
    /// Which entity owns this navigation, and therefore any pending path request
    /// in the dedicated pathfinding phase. A controlling rider borrows the
    /// vehicle's navigation, so this is the vehicle's uid.
    pub owner_uid: EntityUid,
}

/// 飞行寻路需要借用实体随机源。只读快照仍能存入独立寻路队列。
/// Flying searches borrow the entity random. Only the snapshot goes into the queue.
pub struct NavInput<'a> {
    mob: &'a NavMob,
    random: Option<&'a mut JavaRandom>,
}

impl<'a> From<&'a NavMob> for NavInput<'a> {
    fn from(mob: &'a NavMob) -> Self {
        Self { mob, random: None }
    }
}

impl NavMob {
    /// 提供小型飞行生物在起点被堵时需要的随机源。
    /// Supply the random used when a small flier starts in an impassable cell.
    pub fn with_random<'a>(&'a self, random: &'a mut JavaRandom) -> NavInput<'a> {
        NavInput {
            mob: self,
            random: Some(random),
        }
    }
}

/// `PathNavigation` 的状态。
#[derive(Debug, Clone, PartialEq)]
pub struct Navigation {
    pub path: Option<Path>,
    /// 换过几次路径对象。官方 `MoveToTargetSink.tick` 用 `if_acmpeq` 比的是路径对象
    /// 身份：导航换一条新 `Path` 对象时 +1，原地推进节点 / 裁剪不算。`MoveToTargetSink`
    /// 靠它判断要不要同步 `PATH` 记忆，省掉每刻整表克隆 + 深比较。
    ///
    /// How many times the path object was swapped. Vanilla `MoveToTargetSink.tick`
    /// compares path identity with `if_acmpeq`: this bumps only when navigation
    /// installs a new `Path` object, not when it advances/trims one in place.
    /// `MoveToTargetSink` uses it to decide whether to sync the `PATH` memory,
    /// avoiding a per-tick full clone plus deep comparison.
    pub path_version: u32,
    pub avoid_sun: bool,
    pub speed_modifier: f64,
    pub tick: i32,
    pub last_stuck_check: i32,
    pub last_stuck_check_pos: Vec3,
    pub timeout_cached_node: BlockPos,
    pub timeout_timer: i64,
    /// 绝对时刻（岛的时钟），合并时要平移。
    pub last_timeout_check: i64,
    pub timeout_limit: f64,
    pub max_distance_to_waypoint: f32,
    pub has_delayed_recomputation: bool,
    /// 绝对时刻（岛的时钟），合并时要平移。
    pub time_last_recompute: i64,
    pub flags: EvaluatorFlags,
    /// 两栖求值器已经跑过一次：生物的 `PathType.WATER` 代价从此是 0。
    ///
    /// The amphibious evaluator has run once: the mob's `PathType.WATER` malus is 0
    /// from then on.
    pub cleared_water_malus: bool,
    pub target_pos: Option<BlockPos>,
    pub reach_range: i32,
    pub max_visited_nodes_multiplier: f32,
    /// `PathFinder.maxVisitedNodes`。
    pub max_visited_nodes: i32,
    pub is_stuck: bool,
    pub required_path_length: f32,
    /// `WallClimberNavigation`：路径走完后直接朝 `path_to_position` 推三维坐标。
    ///
    /// `WallClimberNavigation`: after the path ends, push straight at `path_to_position`.
    pub wall_climber: bool,
    /// `Strider.StriderPathNavigation.isStableDestination`：这一格是岩浆也算稳定落点。
    ///
    /// `Strider.StriderPathNavigation.isStableDestination`: a lava cell is stable too.
    pub lava_stable: bool,
    /// `WallClimberNavigation.pathToPosition`。
    pub path_to_position: Option<BlockPos>,
    /// 独立寻路阶段（开关打开时）的挂起请求 / 下一刻结果 / 待办动作。
    /// 三样都只在开关打开时读写，缺省精确模式下恒为空，不存档、不同步。
    pub pending_request: Option<NavRequest>,
    pub replay: Option<Replay>,
    pub next_action: Option<Action>,
    /// 每只生物自己的请求序号；和 uid 一起组成全岛唯一序号。
    pub request_serial: u32,
    /// `stop()` 作废到哪个序号为止：小于等于它的结果到达时直接丢掉。
    ///
    /// Results at or below this serial are dropped: the request was cancelled by
    /// [`Navigation::stop`].
    pub stop_serial: u32,
}

impl Navigation {
    /// 构造函数：节点上限是 `floor(FOLLOW_RANGE 基础值 * 16)`。
    pub fn new(follow_range_base: f64) -> Self {
        Self {
            path: None,
            path_version: 0,
            avoid_sun: false,
            speed_modifier: 0.0,
            tick: 0,
            last_stuck_check: 0,
            last_stuck_check_pos: Vec3::default(),
            timeout_cached_node: BlockPos::new(0, 0, 0),
            timeout_timer: 0,
            last_timeout_check: 0,
            timeout_limit: 0.0,
            max_distance_to_waypoint: 0.5,
            has_delayed_recomputation: false,
            time_last_recompute: 0,
            flags: EvaluatorFlags::default(),
            cleared_water_malus: false,
            target_pos: None,
            reach_range: 0,
            max_visited_nodes_multiplier: 1.0,
            max_visited_nodes: mth::floor(follow_range_base * 16.0),
            is_stuck: false,
            required_path_length: 16.0,
            wall_climber: false,
            lava_stable: false,
            path_to_position: None,
            pending_request: None,
            replay: None,
            next_action: None,
            request_serial: 0,
            stop_serial: 0,
        }
    }

    /// 岛合并时把绝对时刻平移 `delta`。
    pub fn rebase(&mut self, delta: i64) {
        self.last_timeout_check = self.last_timeout_check.saturating_add(delta);
        self.time_last_recompute = self.time_last_recompute.saturating_add(delta);
    }

    /// `updatePathfinderMaxVisitedNodes`：跟随距离变了以后调。
    pub fn update_max_visited_nodes(&mut self, follow_range: f64) {
        self.max_visited_nodes = mth::floor_f32(self.max_path_length(follow_range) * 16.0);
    }

    fn max_path_length(&self, follow_range: f64) -> f32 {
        mth::java_max_f32(follow_range as f32, self.required_path_length)
    }

    pub fn is_done(&self) -> bool {
        self.path.as_ref().is_none_or(Path::is_done)
    }

    /// 换一条新路径对象并把版本号 +1。所有给 `self.path` 赋新对象的地方都走这里；
    /// 跟着路径走时的原地推进（`Path::advance`）和 `trim_path` 不算换对象，不调用它。
    ///
    /// Swaps in a new path object and bumps the version. Every place that assigns a
    /// new object to `self.path` goes through here; in-place advance (`Path::advance`)
    /// and `trim_path` are not swaps and do not call it.
    pub(super) fn set_path(&mut self, path: Option<Path>) {
        self.path = path;
        self.path_version = self.path_version.wrapping_add(1);
    }

    pub fn stop(&mut self) {
        self.set_path(None);
        // 挂起的请求和还没取走的结果一起作废；结果到达时按序号丢掉。
        self.pending_request = None;
        self.replay = None;
        self.next_action = None;
        self.stop_serial = self.request_serial;
    }

    pub fn can_float(&self) -> bool {
        self.flags.can_float
    }

    /// `WaterBoundPathNavigation` 的 `allowBreaching`；地面导航是 `None`。
    ///
    /// `WaterBoundPathNavigation.allowBreaching`; `None` for ground navigation.
    const fn water(&self) -> Option<bool> {
        self.flags.swim
    }

    /// `GroundPathNavigation.canUpdatePath` / `WaterBoundPathNavigation.canUpdatePath`。
    fn can_update_path(&self, mob: &NavMob) -> bool {
        if self.flags.amphibious {
            // `AmphibiousPathNavigation.canUpdatePath` 恒真。
            return true;
        }
        if self.flags.fly {
            // `FlyingPathNavigation.canUpdatePath`：会浮水且在水里，或者不是乘客。
            // `FlyingPathNavigation.canUpdatePath`: floating in liquid, or not a passenger.
            return (self.can_float() && mob.in_liquid) || !mob.passenger;
        }
        match self.water() {
            Some(allow_breaching) => allow_breaching || mob.in_liquid,
            None => mob.path.on_ground || mob.in_liquid || mob.passenger,
        }
    }

    /// `moveTo(x, y, z, speed)`。
    pub fn move_to<'a>(
        &mut self,
        view: &dyn BlockView,
        input: impl Into<NavInput<'a>>,
        at: Vec3,
        speed: f64,
    ) -> bool {
        let input = input.into();
        let mob = input.mob;
        // 开关打开时，这条动作随请求一起挂起；下一刻结果到了才真正开始走。
        if pathfinding::Config::of(&view.block_game_rules()).enabled {
            self.next_action = Some(Action::MoveTo { speed });
        }
        let path = self.create_path(view, input, BlockPos::containing(at), 1);
        if path.is_some() {
            self.next_action = None;
        }
        self.move_to_path(view, mob, path, speed)
    }

    /// `moveTo(entity, speed)`：`GroundPathNavigation` 也走地面搜索，终点是实体的方块坐标。
    /// `reach` 由调用方按官方 `createPath(entity, reach)` 给；近战目标是 0。
    pub fn move_to_entity<'a>(
        &mut self,
        view: &dyn BlockView,
        input: impl Into<NavInput<'a>>,
        entity_pos: Vec3,
        speed: f64,
        reach: i32,
    ) -> bool {
        let input = input.into();
        let mob = input.mob;
        // 这是三参数的 `moveTo(entity, reach, speed)`：`WallClimberNavigation` 只改写了
        // 两参数版本（找不到路径也返回真），三参数版本走基类，空路径就返回假、不改速度。
        // 蜘蛛的目标（`MeleeAttackGoal.tick`）只调三参数版本；`createPath` 照样记下目标方块。
        // This is the three-argument `moveTo(entity, reach, speed)`. `WallClimberNavigation`
        // only overrides the two-argument form (which succeeds without a path); the
        // three-argument form is the base one: a null path returns false and keeps the
        // speed. Spider goals (`MeleeAttackGoal.tick`) only call this form, and
        // `createPath` still records the destination block.
        if pathfinding::Config::of(&view.block_game_rules()).enabled {
            self.next_action = Some(Action::MoveToEntity { speed });
        }
        let path = self.create_path(view, input, BlockPos::containing(entity_pos), reach);
        if path.is_some() {
            self.next_action = None;
        }
        path.is_some() && self.move_to_path(view, mob, path, speed)
    }

    /// `moveTo(Path, speed)`。
    pub fn move_to_path(
        &mut self,
        view: &dyn BlockView,
        mob: &NavMob,
        path: Option<Path>,
        speed: f64,
    ) -> bool {
        let Some(path) = path else {
            // 独立寻路阶段：请求还挂着，沿旧路走或原地等，别把旧路径清掉。
            if self.pending_request.is_some() {
                return false;
            }
            self.set_path(None);
            return false;
        };
        if !path.same_as(self.path.as_ref()) {
            self.set_path(Some(path));
        }
        if self.is_done() {
            return false;
        }
        self.trim_path(view, mob.path.position);
        if self.path.as_ref().is_none_or(|path| path.node_count() == 0) {
            return false;
        }
        self.speed_modifier = speed;
        let temp = self.temp_mob_pos(view, mob);
        self.last_stuck_check = self.tick;
        self.last_stuck_check_pos = temp;
        true
    }

    /// `GroundPathNavigation.createPath(BlockPos, int)`。
    pub fn create_path<'a>(
        &mut self,
        view: &dyn BlockView,
        input: impl Into<NavInput<'a>>,
        pos: BlockPos,
        reach: i32,
    ) -> Option<Path> {
        let input = input.into();
        let mob = input.mob;
        if self.wall_climber {
            // `WallClimberNavigation.createPath`：先记下目标方块。
            // `WallClimberNavigation.createPath` records the destination first.
            self.path_to_position = Some(pos);
        }
        // `WaterBoundPathNavigation` 不覆盖 `createPath`：不查加载，也不找地面。
        // `AmphibiousPathNavigation` 同样用基类实现。飞行导航也一样。
        // `WaterBoundPathNavigation` keeps the base `createPath`: no loaded check and no
        // surface search. `AmphibiousPathNavigation` and `FlyingPathNavigation` do the same.
        if self.water().is_some() || self.flags.amphibious || self.flags.fly {
            let max_path_length = self.max_path_length(mob.follow_range);
            return self.create_path_to(view, input, pos, reach, max_path_length);
        }
        if !view.is_loaded(pos) {
            return None;
        }
        let pos = find_surface_position(view, pos);
        let max_path_length = self.max_path_length(mob.follow_range);
        self.create_path_to(view, input, pos, reach, max_path_length)
    }

    /// [`Self::create_path`]，但独立寻路阶段打开时也当场搜：调用方要立刻知道能不能到
    /// （`VillagerMakeLove.takeVacantBed` 的 `canReach`），等一刻会把结果判成「到不了」。
    ///
    /// [`Self::create_path`], but searched on the spot even with the separate pathfinding
    /// phase on: the caller needs reachability now (`VillagerMakeLove.takeVacantBed`'s
    /// `canReach`), and waiting a tick would read as unreachable.
    pub fn create_path_now(
        &mut self,
        view: &dyn BlockView,
        mob: &NavMob,
        pos: BlockPos,
        reach: i32,
    ) -> Option<Path> {
        if self.water().is_some() || self.flags.amphibious || self.flags.fly {
            let max_path_length = self.max_path_length(mob.follow_range);
            return self.create_path_inner(view, mob.into(), pos, reach, max_path_length, false);
        }
        if !view.is_loaded(pos) {
            return None;
        }
        let pos = find_surface_position(view, pos);
        let max_path_length = self.max_path_length(mob.follow_range);
        self.create_path_inner(view, mob.into(), pos, reach, max_path_length, false)
    }

    /// `PathNavigation.createPath(Set<BlockPos>, int)`：`GroundPathNavigation` 不覆写它，
    /// 不找地表，直接把全部候选终点交给一次多目标 A\* 搜索。
    ///
    /// `PathNavigation.createPath(Set<BlockPos>, int)`: not overridden by
    /// `GroundPathNavigation`, so no surface search is performed and all candidate goals
    /// go into one multi-target A\* search.
    pub fn create_path_to_targets(
        &mut self,
        view: &dyn BlockView,
        mob: &NavMob,
        targets: &[BlockPos],
        reach: i32,
    ) -> Option<Path> {
        if targets.is_empty() {
            return None;
        }
        if mob.path.position.y < f64::from(view.min_y()) {
            return None;
        }
        if !self.can_update_path(mob) {
            return None;
        }
        if let Some(path) = &self.path
            && !path.is_done()
            && self
                .target_pos
                .is_some_and(|target| targets.contains(&target))
        {
            return Some(path.clone());
        }
        let max_path_length = self.max_path_length(mob.follow_range);
        let request = MultiTargetPathRequest {
            mob: mob.path,
            flags: self.flags,
            targets,
            max_distance_from_start: max_path_length,
            reach_range: reach,
            max_visited_nodes: self.max_visited_nodes,
            max_visited_nodes_multiplier: self.max_visited_nodes_multiplier,
        };
        if self.flags.amphibious {
            self.cleared_water_malus = true;
        }
        let path = find_path_to_targets(view, &request);
        if let Some(path) = &path {
            self.target_pos = Some(path.target);
            self.reach_range = reach;
            self.reset_stuck_timeout();
        }
        path
    }

    /// `PathNavigation.createPath(BlockPos, reachRange, maxPathLength)`：`GroundPathNavigation`
    /// 没有覆写这一个，所以不找地表，路径长度上限由调用方给（长跳用 8）。
    ///
    /// `PathNavigation.createPath(BlockPos, reachRange, maxPathLength)`, which
    /// `GroundPathNavigation` does not override: no surface search, and the caller gives
    /// the path length cap (8 for long jumps).
    pub fn create_path_within(
        &mut self,
        view: &dyn BlockView,
        mob: &NavMob,
        pos: BlockPos,
        reach: i32,
        max_path_length: f32,
    ) -> Option<Path> {
        self.create_path_to(view, mob.into(), pos, reach, max_path_length)
    }

    /// `PathNavigation.createPath(Set, regionOffset, offsetUpward, reach, maxPathLength)`。
    fn create_path_to(
        &mut self,
        view: &dyn BlockView,
        input: NavInput<'_>,
        pos: BlockPos,
        reach: i32,
        max_path_length: f32,
    ) -> Option<Path> {
        self.create_path_inner(view, input, pos, reach, max_path_length, true)
    }

    fn create_path_inner(
        &mut self,
        view: &dyn BlockView,
        input: NavInput<'_>,
        pos: BlockPos,
        reach: i32,
        max_path_length: f32,
        allow_defer: bool,
    ) -> Option<Path> {
        let mob = input.mob;
        if mob.path.position.y < f64::from(view.min_y()) {
            return None;
        }
        if !self.can_update_path(mob) {
            return None;
        }
        if let Some(path) = &self.path
            && !path.is_done()
            && self.target_pos == Some(pos)
        {
            return Some(path.clone());
        }
        let request = PathRequest {
            fly_start: None,
            mob: mob.path,
            flags: self.flags,
            target: pos,
            max_distance_from_start: max_path_length,
            reach_range: reach,
            max_visited_nodes: self.max_visited_nodes,
            max_visited_nodes_multiplier: self.max_visited_nodes_multiplier,
        };
        // `AmphibiousNodeEvaluator.prepare` 把生物的水代价设成 0，`done` 只还原另外两种，
        // 所以第一次寻路之后水代价就一直是 0（见 [`Mob::pathfinding_malus`]）。
        // `AmphibiousNodeEvaluator.prepare` zeroes the mob's water malus and `done` only
        // restores the other two, so it stays 0 after the first search (see
        // [`Mob::pathfinding_malus`]).
        if self.flags.amphibious {
            self.cleared_water_malus = true;
        }
        // 独立寻路阶段打开时，把搜索换成一条挂起请求；下一刻结果到了再由
        // [`pathfinding::install`] 或下一次 `create_path` 取走。
        if allow_defer && pathfinding::Config::of(&view.block_game_rules()).enabled {
            let hint = self.next_action;
            return self.deferred_path(view, request, input, hint);
        }
        let path = find_path_with_random(view, &request, input.random).0;
        if let Some(path) = &path {
            self.target_pos = Some(path.target);
            self.reach_range = reach;
            self.reset_stuck_timeout();
        }
        path
    }

    /// 独立寻路阶段：把请求挂起，或者取走上一刻已经算好的结果。
    ///
    /// 结果的目标点和这次的请求一致才交付；目标换了就丢掉旧结果、重新挂请求。
    /// 返回 `None` 表示「这一刻还没有路径」，调用点按官方「没有路径」处理。
    fn deferred_path(
        &mut self,
        view: &dyn BlockView,
        mut request: PathRequest,
        input: NavInput<'_>,
        hint: Option<Action>,
    ) -> Option<Path> {
        let at = request.target;
        if let Some(replay) = self.replay.take() {
            // 检查结果的调用点是在重试同一个检查：目标方块可能已经挪了半格，
            // 仍然按当时存下的目标点交付；`move_to` 则要求目标一致。
            let retry = matches!(replay.action, Action::Inspect(_)) && hint == Some(replay.action);
            if !replay.consumed && (replay.at == at || retry) {
                if replay.path.is_some() {
                    self.target_pos = Some(replay.at);
                    self.reach_range = request.reach_range;
                    self.reset_stuck_timeout();
                }
                return replay.path;
            }
        }
        // 走到这里说明没有可用的结果（目标换了，旧结果已经丢掉），重新挂请求。
        if self
            .pending_request
            .as_ref()
            .is_some_and(|pending| pending.at == at)
        {
            return None;
        }
        self.request_serial = self.request_serial.wrapping_add(1);
        let action = self
            .next_action
            .take()
            .unwrap_or(Action::Inspect(pathfinding::Use::Ignore));
        if let Some(random) = input.random {
            request.prepare_fly_start(view, random);
        }
        self.pending_request = Some(NavRequest {
            request,
            nav: *input.mob,
            action,
            at,
            local_serial: self.request_serial,
        });
        None
    }

    /// 这一刻是不是有一条请求还挂在阶段里（结果还没到）。
    /// 调用点用它在「等待」时跳过依赖结果的后续语句。
    pub fn awaiting(&self) -> bool {
        self.pending_request.is_some()
    }

    /// 已经交付、还没被取走的结果的目标点。
    /// 自己挑目标点的调用点用它在下一刻复用原来的目标，不重抽随机数。
    pub fn replay_target(&self) -> Option<BlockPos> {
        self.replay
            .as_ref()
            .filter(|replay| !replay.consumed)
            .map(|replay| replay.at)
    }

    /// 有没有已经交付、还没消费的结果。
    pub fn has_replay(&self) -> bool {
        self.replay.as_ref().is_some_and(|replay| !replay.consumed)
    }

    /// 已经交付、还没消费的结果对应的动作。
    pub fn replay_action(&self) -> Option<Action> {
        self.replay
            .as_ref()
            .filter(|replay| !replay.consumed)
            .map(|replay| replay.action)
    }

    /// 显式登记「结果到了以后做什么」。`move_to*` 自己登记，其余检查结果的调用点用这个。
    pub fn set_next_action(&mut self, action: Action) {
        self.next_action = Some(action);
    }

    pub(crate) fn reset_stuck_timeout(&mut self) {
        self.timeout_cached_node = BlockPos::new(0, 0, 0);
        self.timeout_timer = 0;
        self.timeout_limit = 0.0;
        self.is_stuck = false;
    }

    /// `PathNavigation.tick`。返回要交给 `MoveControl.setWantedPosition` 的位置和速度。
    pub fn tick<'a>(
        &mut self,
        view: &dyn BlockView,
        input: impl Into<NavInput<'a>>,
    ) -> Option<(Vec3, f64)> {
        let input = input.into();
        let mob = input.mob;
        if self.wall_climber && self.is_done() {
            // `WallClimberNavigation.tick` 走完路径的那一支。
            // The finished-path branch of `WallClimberNavigation.tick`.
            return self.wall_climb_target(mob);
        }
        self.tick += 1;
        if self.has_delayed_recomputation {
            self.recompute_path(view, input);
        }
        if self.is_done() {
            return None;
        }
        let width = mob.path.width;
        if self.can_update_path(mob) {
            self.follow_the_path(view, mob);
        } else if let Some(path) = &mut self.path
            && !path.is_done()
        {
            let temp = temp_mob_pos(view, mob, self.flags);
            let next = path.next_entity_pos(width);
            if temp.y > next.y
                && !mob.path.on_ground
                && mth::floor(temp.x) == mth::floor(next.x)
                && mth::floor(temp.z) == mth::floor(next.z)
            {
                path.advance();
            }
        }
        if self.is_done() {
            return None;
        }
        let next = self.path.as_ref()?.next_entity_pos(width);
        // `WaterBoundPathNavigation.getGroundY` 原样返回 `target.y`。
        // `WaterBoundPathNavigation.getGroundY` returns `target.y` unchanged; so does
        // `FlyingPathNavigation`, which never calls `getGroundY` at all.
        let y = if self.water().is_some() || self.flags.amphibious || self.flags.fly {
            next.y
        } else {
            ground_y(view, next)
        };
        Some((Vec3::new(next.x, y, next.z), self.speed_modifier))
    }

    fn temp_mob_pos(&self, view: &dyn BlockView, mob: &NavMob) -> Vec3 {
        temp_mob_pos(view, mob, self.flags)
    }

    /// `WallClimberNavigation.tick` 的 `else` 分支：路径走完后朝目标方块推三维坐标。
    /// 目标已经在 `width` 以内（或目标在上方且同一列已经够近）时清掉目标。
    ///
    /// The `else` branch of `WallClimberNavigation.tick`: push at the destination in
    /// 3D once the path is done, and clear it when the mob is close enough.
    fn wall_climb_target(&mut self, mob: &NavMob) -> Option<(Vec3, f64)> {
        let destination = self.path_to_position?;
        let width = f64::from(mob.path.width);
        let position = mob.path.position;
        let inside = |x: i32, y: i32, z: i32| {
            let dx = f64::from(x) + 0.5 - position.x;
            let dy = f64::from(y) + 0.5 - position.y;
            let dz = f64::from(z) + 0.5 - position.z;
            dx * dx + dy * dy + dz * dz < width * width
        };
        let at_destination = inside(destination.x, destination.y, destination.z);
        let same_column = inside(destination.x, mth::floor(position.y), destination.z);
        if at_destination || (position.y > f64::from(destination.y) && same_column) {
            self.path_to_position = None;
            return None;
        }
        Some((
            Vec3::new(
                f64::from(destination.x),
                f64::from(destination.y),
                f64::from(destination.z),
            ),
            self.speed_modifier,
        ))
    }

    fn follow_the_path(&mut self, view: &dyn BlockView, mob: &NavMob) {
        let temp = self.temp_mob_pos(view, mob);
        let width = mob.path.width;
        self.max_distance_to_waypoint = if width > 0.75 {
            width / 2.0
        } else {
            0.75 - width / 2.0
        };
        let Some(path) = &mut self.path else {
            return;
        };
        let next = path.next_node_pos();
        let position = mob.path.position;
        let dx = (position.x - (f64::from(next.x) + 0.5)).abs();
        let dy = (position.y - f64::from(next.y)).abs();
        let dz = (position.z - (f64::from(next.z) + 0.5)).abs();
        let limit = f64::from(self.max_distance_to_waypoint);
        // `getMaxVerticalDistanceToWaypoint`：地面 1，水里 0.5。
        // `getMaxVerticalDistanceToWaypoint`: 1 on the ground, 0.5 in water.
        let vertical = if self.flags.swim.is_some() { 0.5 } else { 1.0 };
        let close = dx < limit && dz < limit && dy < vertical;
        if close
            || (can_cut_corner(path.next_node().path_type)
                // `Frog.FrogPathNavigation.canCutCorner`：水边不抄近路。
                // `Frog.FrogPathNavigation.canCutCorner`: no shortcuts at the water border.
                && !(self.flags.frog && path.next_node().path_type == PathType::WaterBorder)
                && should_target_next_node_in_direction(view, mob, path, temp, self.flags))
        {
            path.advance();
        }
        self.do_stuck_detection(mob, temp);
    }

    fn do_stuck_detection(&mut self, mob: &NavMob, temp: Vec3) {
        if self.tick - self.last_stuck_check > 100 {
            let speed = if mob.speed >= 1.0 {
                mob.speed
            } else {
                mob.speed * mob.speed
            };
            let threshold = speed * 100.0 * 0.25;
            if temp.distance_to_sqr(self.last_stuck_check_pos) < f64::from(threshold * threshold) {
                self.is_stuck = true;
                self.stop();
            } else {
                self.is_stuck = false;
            }
            self.last_stuck_check = self.tick;
            self.last_stuck_check_pos = temp;
        }
        if let Some(path) = &self.path
            && !path.is_done()
        {
            let next = path.next_node_pos();
            let now = mob.game_time;
            if next == self.timeout_cached_node {
                self.timeout_timer += now - self.last_timeout_check;
            } else {
                self.timeout_cached_node = next;
                let centre = Vec3::new(
                    f64::from(next.x) + 0.5,
                    f64::from(next.y),
                    f64::from(next.z) + 0.5,
                );
                let distance = temp.distance_to_sqr(centre).sqrt();
                self.timeout_limit = if mob.speed > 0.0 {
                    distance / f64::from(mob.speed) * 20.0
                } else {
                    0.0
                };
            }
            if self.timeout_limit > 0.0 && self.timeout_timer as f64 > self.timeout_limit * 3.0 {
                self.reset_stuck_timeout();
                self.stop();
            }
            self.last_timeout_check = now;
        }
    }

    /// 路径尚未结束时，用剩余节点数作半径，从生物与末节点的中点量到方块中心。
    /// Measure from the mob/end-node midpoint to the block centre using remaining nodes as radius.
    pub fn should_recompute_path(&self, position: Vec3, changed: BlockPos) -> bool {
        if self.has_delayed_recomputation {
            return false;
        }
        let Some(path) = self.path.as_ref().filter(|path| !path.is_done()) else {
            return false;
        };
        let Some(end) = path.end_node() else {
            return false;
        };
        let mid = Vec3::new(
            (position.x + f64::from(end.x)) * 0.5,
            (position.y + f64::from(end.y)) * 0.5,
            (position.z + f64::from(end.z)) * 0.5,
        );
        let radius = (path.node_count() - path.next_index()) as f64;
        let center = Vec3::new(
            f64::from(changed.x) + 0.5,
            f64::from(changed.y) + 0.5,
            f64::from(changed.z) + 0.5,
        );
        center.distance_to_sqr(mid) < radius * radius
    }

    /// `recomputePath`：方块变了以后的延迟重算。
    pub fn recompute_path<'a>(&mut self, view: &dyn BlockView, input: impl Into<NavInput<'a>>) {
        let input = input.into();
        let mob = input.mob;
        if mob.game_time - self.time_last_recompute > 20 && self.can_update_path(mob) {
            if let Some(target) = self.target_pos {
                self.set_path(None);
                if pathfinding::Config::of(&view.block_game_rules()).enabled {
                    self.next_action = Some(Action::Recompute);
                }
                let new_path = self.create_path(view, input, target, self.reach_range);
                self.set_path(new_path);
                self.time_last_recompute = mob.game_time;
                self.has_delayed_recomputation = false;
            }
        } else {
            self.has_delayed_recomputation = true;
        }
    }

    /// `PathNavigation.trimPath`：炼药锅格子上抬一格。
    fn trim_path(&mut self, view: &dyn BlockView, feet: Vec3) {
        let Some(path) = &mut self.path else {
            return;
        };
        for index in 0..path.node_count() {
            let node = path.nodes[index];
            let next = path.nodes.get(index + 1).copied();
            if view
                .block_state(node.pos())
                .is_tagged(block_tags::CAULDRONS)
            {
                let mut moved = node;
                moved.y += 1;
                path.nodes[index] = moved;
                if let Some(next) = next
                    && node.y >= next.y
                {
                    let mut lifted = node;
                    lifted.x = next.x;
                    lifted.y = node.y + 1;
                    lifted.z = next.z;
                    path.nodes[index + 1] = lifted;
                }
            }
        }
        if self.avoid_sun
            && !view.can_see_sky(BlockPos::containing(feet.add(Vec3::new(0.0, 0.5, 0.0))))
            && let Some(first_sunny) = path
                .nodes
                .iter()
                .position(|node| view.can_see_sky(node.pos()))
        {
            path.nodes.truncate(first_sunny);
        }
    }

    /// `isStableDestination`：下面一格是实心渲染的。
    pub fn is_stable_destination(view: &dyn BlockView, pos: BlockPos) -> bool {
        view.block_state(pos.below()).is_solid_render()
    }

    /// `isStableDestination` 的虚分派：`WaterBoundPathNavigation` 只要求这一格不是实心渲染。
    ///
    /// The virtual `isStableDestination`: `WaterBoundPathNavigation` only wants the cell
    /// itself not to be solid-render.
    pub fn stable_destination(&self, view: &dyn BlockView, pos: BlockPos) -> bool {
        if self.flags.fly {
            // `FlyingPathNavigation.isStableDestination`：`entityCanStandOn`，这里用实心
            // 碰撞形状近似。飞行的闲逛目标不走它。
            // `FlyingPathNavigation.isStableDestination`: `entityCanStandOn`, approximated
            // here with a solid collision shape. The flying wander goal does not use it.
            return view.block_state(pos).is_solid();
        }
        if self.flags.amphibious {
            // `AmphibiousPathNavigation.isStableDestination`：下面不是空气。
            return !view.block_state(pos.below()).is_air();
        }
        if self.water().is_some() {
            !view.block_state(pos).is_solid_render()
        } else {
            (self.lava_stable && view.block_state(pos).is(mc_bamboo_data::blocks::LAVA))
                || Self::is_stable_destination(view, pos)
        }
    }
}

/// `GroundPathNavigation.getTempMobPos`；`WaterBoundPathNavigation` 取 `getY(0.5)`。
fn temp_mob_pos(view: &dyn BlockView, mob: &NavMob, flags: EvaluatorFlags) -> Vec3 {
    let position = mob.path.position;
    if flags.fly {
        // `FlyingPathNavigation.getTempMobPos`：直接用实体坐标。
        // `FlyingPathNavigation.getTempMobPos`: the entity position as-is.
        return position;
    }
    if flags.swim.is_some() || flags.amphibious {
        // `AmphibiousPathNavigation.getTempMobPos` 和 `WaterBoundPathNavigation` 一样取
        // `getY(0.5)`。
        let y = position.y + f64::from(mob.path.height) * 0.5;
        return Vec3::new(position.x, y, position.z);
    }
    let can_float = flags.can_float;
    Vec3::new(
        position.x,
        f64::from(surface_y(view, mob, can_float)),
        position.z,
    )
}

fn surface_y(view: &dyn BlockView, mob: &NavMob, can_float: bool) -> i32 {
    let position = mob.path.position;
    if mob.path.in_floatable_fluid && can_float {
        let block_y = mth::floor(position.y);
        let mut y = block_y;
        let at = |y: i32| BlockPos::new(mth::floor(position.x), y, mth::floor(position.z));
        let mut state = view.block_state(at(y));
        let mut count = 0;
        while state.fluid().is_tagged(fluid_tags::ENTITY_FLOATABLE) {
            y += 1;
            state = view.block_state(at(y));
            count += 1;
            if count > 16 {
                return block_y;
            }
        }
        return y;
    }
    mth::floor(position.y + 0.5)
}

/// `getGroundY`：下面是空气时原样，否则落到下面那格碰撞形状的顶上。
fn ground_y(view: &dyn BlockView, at: Vec3) -> f64 {
    let pos = BlockPos::containing(at);
    if view.block_state(pos.below()).is_air() {
        at.y
    } else {
        static_floor_level(view, pos)
    }
}

/// `WalkNodeEvaluator.getFloorLevel(BlockGetter, BlockPos)`。
pub(crate) fn static_floor_level(view: &dyn BlockView, pos: BlockPos) -> f64 {
    let below = pos.below();
    let state = view.block_state(below);
    let shape = collision_boxes(view, state, below, CollisionContext::Empty);
    f64::from(below.y) + max_y(&shape)
}

fn collision_boxes(
    view: &dyn BlockView,
    state: crate::BlockState,
    pos: BlockPos,
    context: CollisionContext,
) -> crate::shape::Boxes {
    let piston = state
        .is(mc_bamboo_data::blocks::MOVING_PISTON)
        .then(|| view.moving_piston_shape(pos))
        .flatten();
    // Only the shulker-box branch of block_collision_boxes consults the
    // block entity. Ordinary changes compare two static shapes.
    let shulker = state
        .is_a(mc_bamboo_data::BlockAncestor::ShulkerBoxBlock)
        .then(|| view.shulker_box_shape(pos))
        .flatten();
    crate::shape::block_collision_boxes(state, pos, context, piston.as_deref(), shulker)
}

fn can_cut_corner(path_type: PathType) -> bool {
    path_type != PathType::FireInNeighbor
        && path_type != PathType::DamagingInNeighbor
        && path_type != PathType::WalkableDoor
}

/// 只有碰撞体改变才通知导航。按槽位前进，重算时无需复制整份路径名单。
/// Only collider changes notify navigators. Advance by slot without copying the list.
pub(crate) fn block_changed(
    world: &mut crate::World<'_>,
    pos: BlockPos,
    old: crate::BlockState,
    new: crate::BlockState,
) {
    if !world.chunk_ticks_blocks(pos.chunk()) {
        return;
    }
    let before = collision_boxes(world, old, pos, CollisionContext::Empty);
    let after = collision_boxes(world, new, pos, CollisionContext::Empty);
    if before == after
        || !crate::shape::join_is_not_empty(&before, &after, crate::shape::BooleanOp::NotSame)
    {
        return;
    }
    let mut next = 0;
    while let Some((index, row)) = world
        .level_mut()
        .entities_table_mut()
        .take_next_navigator(next, pos)
    {
        let (mut entity, reusable) = row.into_entity_reusing();
        entity.with_mob(|me, mob| {
            let nav = super::living::nav_mob_own(me, mob, world);
            mob.navigation.recompute_path(world, &nav);
        });
        world
            .level_mut()
            .entities_table_mut()
            .restore_navigator(index, entity.split_reusing(reusable));
        next = index + 1;
    }
}

/// 飞行的捷径射线还会被流体挡住，水中只看碰撞形状。
/// Flight shortcuts also hit fluids. Swimming only checks colliders.
fn clear_for_movement(
    view: &dyn BlockView,
    mob: &NavMob,
    start: Vec3,
    stop: Vec3,
    fly: bool,
) -> bool {
    let to = Vec3::new(stop.x, stop.y + f64::from(mob.path.height) * 0.5, stop.z);
    if !fly {
        return view.clip_collider(start, to, mob.path.context).is_none();
    }
    crate::world::traverse_blocks(start, to, |pos| {
        let state = view.block_state(pos);
        let boxes = collision_boxes(view, state, pos, mob.path.context);
        crate::shape::clip(&boxes, start, to, pos)
            .or_else(|| crate::world::clip_any(state.fluid(), pos, start, to))
    })
    .is_none()
}

fn should_target_next_node_in_direction(
    view: &dyn BlockView,
    mob: &NavMob,
    path: &Path,
    temp: Vec3,
    flags: EvaluatorFlags,
) -> bool {
    if path.next_index() + 1 >= path.node_count() {
        return false;
    }
    let bottom_centre = |pos: BlockPos| {
        Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        )
    };
    let next = bottom_centre(path.next_node_pos());
    if temp.distance_to_sqr(next).partial_cmp(&(2.0 * 2.0)) != Some(std::cmp::Ordering::Less) {
        return false;
    }
    let direct = flags.swim.is_some() || flags.fly || (flags.amphibious && mob.in_liquid);
    if direct
        && clear_for_movement(
            view,
            mob,
            temp,
            path.next_entity_pos(mob.path.width),
            flags.fly,
        )
    {
        return true;
    }
    let after = bottom_centre(path.nodes[path.next_index() + 1].pos());
    let to_next = next.subtract(temp);
    let to_after = after.subtract(temp);
    let next_length = to_next.length_sqr();
    let after_length = to_after.length_sqr();
    let after_closer = after_length < next_length;
    let next_very_close = next_length < 0.5;
    if !after_closer && !next_very_close {
        return false;
    }
    let a = to_after.normalize();
    let b = to_next.normalize();
    a.x * b.x + a.y * b.y + a.z * b.z < 0.0
}

/// `GroundPathNavigation.findSurfacePosition`。
pub(super) fn find_surface_position(view: &dyn BlockView, pos: BlockPos) -> BlockPos {
    let min_y = view.min_y();
    let max_y = view.max_y();
    let mut pos = pos;
    if view.block_state(pos).is_air() {
        let mut cursor = pos.below();
        while cursor.y >= min_y && view.block_state(cursor).is_air() {
            cursor = cursor.below();
        }
        if cursor.y >= min_y {
            return cursor.above();
        }
        cursor = BlockPos::new(pos.x, pos.y + 1, pos.z);
        while cursor.y <= max_y && view.block_state(cursor).is_air() {
            cursor = cursor.above();
        }
        pos = cursor;
    }
    if view.block_state(pos).is_solid() {
        let mut cursor = pos.above();
        while cursor.y <= max_y && view.block_state(cursor).is_solid() {
            cursor = cursor.above();
        }
        return cursor;
    }
    pos
}
