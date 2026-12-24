//! 任务：闭包自己带状态，不用编号，也不用另建一张表。
//! `user` 是任务节点的指针；宿主对一次性任务保证 call、retired 恰好来一个，停用时剩下的由名册统一释放。
//!
//! Tasks. A closure carries its own state, without ids or a table on the side. `user` points at the
//! job; for one-off tasks the host calls exactly one of call and retired, and whatever remains is
//! freed from the roster when the plugin is disabled.
use super::{
    core::{Core, check, discard, early, guard},
    error::{Error, Gone, Outcome, Result, blame},
    flow::Start,
    group::TaskGroup,
    id::{Dimension, PlayerId},
    island::{Entity, Island, World},
    player::Player,
    server::Server,
};
use crate::{Status, abi};
use std::{
    any::type_name,
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    marker::PhantomData,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

/// 循环任务跑完一次之后怎么办。 / What a repeating task does after a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// 到点再来。 / Run again when due.
    Again,
    /// 到此为止。 / Stop here.
    Stop,
}
/// 循环任务可以返回 `Next`，也可以什么都不返回表示一直循环。
/// Repeating tasks return `Next`, or nothing to go on forever.
#[diagnostic::on_unimplemented(
    message = "循环任务不能返回 `{Self}` / a repeating task cannot return `{Self}`",
    label = "什么都不返回，或者返回 `Next`、`Result<Next>` / return nothing, `Next` or `Result<Next>`"
)]
pub trait Turned {
    /// 统一成 [`Next`]。 / As a [`Next`].
    fn into_next(self) -> Result<Next>;
}
impl Turned for () {
    fn into_next(self) -> Result<Next> {
        Ok(Next::Again)
    }
}
impl Turned for Next {
    fn into_next(self) -> Result<Next> {
        Ok(self)
    }
}
impl Turned for Result<Next> {
    fn into_next(self) -> Result<Next> {
        self
    }
}
impl Turned for Result {
    fn into_next(self) -> Result<Next> {
        self.map(|()| Next::Again)
    }
}

pub(super) type Once = Box<dyn FnOnce(&'static Core, abi::Handle) -> Result + Send>;
type Repeat = Box<dyn FnMut(&'static Core, abi::Handle) -> Result<Next> + Send>;
type OnGone = Box<dyn FnOnce(&'static Core, Gone) -> Result + Send>;
enum Body {
    Once(Once),
    Repeat(Repeat),
}
pub(super) struct Job {
    core: &'static Core,
    name: &'static str,
    /// 循环任务在宿主那边的编号；一次性任务是 0。 / The host's id of a repeating task, else 0.
    timer: AtomicU64,
    cancelled: AtomicBool,
    group: Option<TaskGroup>,
    strikes: AtomicU32,
    body: Mutex<Option<Body>>,
    /// 多半没有。有些平台的锁第一次用要分配，没有就不碰。
    /// Mostly absent. On some platforms a lock allocates on first use, so none is made then.
    gone: Option<Mutex<Option<OnGone>>>,
}
impl Job {
    fn take_gone(&self) -> Option<OnGone> {
        self.gone.as_ref().and_then(take)
    }
    fn dropped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            || self.group.as_ref().is_some_and(TaskGroup::is_cancelled)
    }
}

/// 交给宿主、还没回来的东西，`user` 就是它的地址。按地址分片，各岛同时提交时很少抢同一把锁。
/// What was handed to the host and is not back yet, keyed by the address given as `user`. Sharded
/// by address, so islands submitting at once rarely meet on a lock.
pub(super) struct Roster<T: ?Sized>([Page<T>; 16]);
/// 独占缓存行，相邻两片不会互相拖慢。 / On its own cache lines, so shards do not slow each other.
#[repr(align(128))]
struct Page<T: ?Sized>(Mutex<Table<T>>);
type Table<T> = HashMap<u64, Arc<T>, BuildHasherDefault<ByAddress>>;
/// 键就是地址，本来就不重样，乘一次打散就够。
/// The keys are addresses and already distinct; one multiplication spreads them.
#[derive(Default)]
struct ByAddress(u64);
impl Hasher for ByAddress {
    fn write(&mut self, _: &[u8]) {
        unreachable!("the keys are u64")
    }
    fn write_u64(&mut self, address: u64) {
        self.0 = address.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(26);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}
impl<T: ?Sized> Default for Roster<T> {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Page(Mutex::default())))
    }
}
impl<T: ?Sized> Roster<T> {
    fn shard(&self, user: u64) -> MutexGuard<'_, Table<T>> {
        let page = &self.0[(user >> 7) as usize % 16];
        page.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn send(&self, item: Arc<T>) -> u64 {
        let user = Arc::as_ptr(&item).cast::<()>() as u64;
        self.shard(user).insert(user, item);
        user
    }
    pub(super) fn get(&self, user: u64) -> Option<Arc<T>> {
        self.shard(user).get(&user).cloned()
    }
    /// 取下来，还给调用的人在锁外释放。 / Takes it out for the caller to drop outside the lock.
    pub(super) fn finish(&self, user: u64) -> Option<Arc<T>> {
        self.shard(user).remove(&user)
    }
    pub(super) fn drain(&self) -> Vec<Arc<T>> {
        let mut all = Vec::new();
        for page in &self.0 {
            let mut page = page.0.lock().unwrap_or_else(|e| e.into_inner());
            all.extend(std::mem::take(&mut *page).into_values());
        }
        all
    }
}
impl Roster<Job> {
    /// 只在宿主确认不会再有回调之后调用。闭包当场释放，不管外面还有没有人留着句柄。
    /// Only once the host makes no more callbacks. Closures are freed now, whoever keeps a handle.
    pub(super) fn clear(&self) {
        for job in self.drain() {
            discard(take(&job.body));
            discard(job.take_gone());
        }
    }
}

/// 能叫停的东西：任务和流程。 / What can be stopped: tasks and flows.
pub(super) trait Stop: Send + Sync {
    fn stop(&self) -> bool;
}
impl Stop for Job {
    fn stop(&self) -> bool {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return false;
        }
        // 正在跑的时候锁被占着，跑完由回调自己收尾。
        // The lock is taken while it runs, and the callback cleans up when done.
        let Ok(mut body) = self.body.try_lock() else {
            return false;
        };
        let rest = body.take();
        drop(body);
        let stopped = rest.is_some();
        discard(rest);
        discard(self.take_gone());
        stopped
    }
}
/// 已经提交的任务或流程。丢掉它不影响任务；要能取消就留着，任何线程都可以取消。一次撤一批用
/// [`TaskGroup`]。
///
/// A submitted task or flow. Dropping it leaves the task running; keep it to cancel from any
/// thread. To withdraw many at once use a [`TaskGroup`].
#[derive(Clone)]
pub struct Task(Arc<dyn Stop>);
impl Task {
    pub(super) fn new(job: Arc<dyn Stop>) -> Self {
        Self(job)
    }
    /// 取消。返回 `false` 表示已经跑过、正在跑或早就取消了。取消不会触发 `gone`。
    /// Cancels it. `false` means it already ran, is running or was cancelled before. Cancelling
    /// does not call `gone`.
    pub fn cancel(&self) -> bool {
        self.0.stop()
    }
}

/// 下一步在哪里跑。 / Where the next step runs.
#[derive(Clone)]
pub enum Spot {
    /// 主控、区块、玩家或实体。 / The master, a chunk, a player or an entity.
    Plan(abi::TaskPlan),
    /// 整个世界，所有岛都等着。 / The whole world, with every island waiting.
    World,
    /// 把这几个人的岛合在一起。 / The islands of these players joined.
    Together(Arc<[abi::Uuid]>),
}
/// 把一次性任务交给宿主。走不占计时器名额的老入口；取消由节点自己处理，到期空跑一次。
/// Hands a one-off task to the host through the entry points that take no timer. Cancelling is up
/// to the job, which then runs empty when due.
pub(super) fn post(
    core: &Core,
    spot: &Spot,
    delay: u32,
    remote: Option<abi::Handle>,
    task: abi::Task,
) -> Result<(), Status> {
    let host = core.host();
    let plan = match spot {
        Spot::Plan(plan) => abi::TaskPlan { delay, ..*plan },
        Spot::World => {
            let run = host.run_exclusive.ok_or(Status::TOO_OLD)?;
            return check(unsafe { run(delay, task) });
        }
        Spot::Together(all) => {
            let run = host.run_together.ok_or(Status::TOO_OLD)?;
            let (all, count) = (all.as_ptr(), all.len() as u32);
            return check(unsafe { run(all, count, delay, task.user, task.call, task.retired) });
        }
    };
    if let Some(remote) = remote {
        let run = host.remote_schedule.ok_or(Status::TOO_OLD)?;
        return check(unsafe { run(remote, plan, task) });
    }
    let status = unsafe {
        match plan.kind {
            abi::TASK_GLOBAL => host.run_global.map(|f| f(delay, task)),
            abi::TASK_PLAYER => host.run_on_player.map(|f| f(plan.uuid, delay, task)),
            abi::TASK_ENTITY => host.run_on_entity.map(|f| f(plan.uuid, delay, task)),
            _ => host
                .run_at
                .map(|f| f(plan.dimension, plan.chunk_x, plan.chunk_z, delay, task)),
        }
    };
    check(status.unwrap_or(Status::TOO_OLD))
}
/// 把一个闭包交给后台线程。 / Hands a closure to a background thread.
pub(super) fn spawn(
    core: &'static Core,
    name: &'static str,
    group: Option<TaskGroup>,
    body: Once,
) -> Result<Arc<Job>, Status> {
    let job = hire(core, name, Body::Once(body), None, group);
    let user = core.jobs.send(job.clone());
    let task = abi::Task {
        call: Some(call),
        retired: None,
        user,
    };
    let run = core.host().run_async.ok_or(Status::TOO_OLD);
    if let Err(status) = run.and_then(|run| check(unsafe { run(task) })) {
        core.jobs.finish(user);
        return Err(status);
    }
    Ok(job)
}
fn hire(
    core: &'static Core,
    name: &'static str,
    body: Body,
    gone: Option<OnGone>,
    group: Option<TaskGroup>,
) -> Arc<Job> {
    Arc::new(Job {
        core,
        name,
        timer: AtomicU64::new(0),
        cancelled: AtomicBool::new(false),
        group,
        strikes: AtomicU32::new(0),
        body: Mutex::new(Some(body)),
        gone: gone.map(|gone| Mutex::new(Some(gone))),
    })
}

pub(super) fn take<T>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}
/// `user` 是名册里还留着的那一份。 / `user` is the one the roster still holds.
pub(super) unsafe fn borrow<T>(user: u64) -> Arc<T> {
    unsafe {
        Arc::increment_strong_count(user as *const T);
        Arc::from_raw(user as *const T)
    }
}
extern "C" fn call(target: abi::Handle, user: u64) -> Status {
    let job = unsafe { borrow::<Job>(user) };
    let core = job.core;
    let finish = || {
        let timer = job.timer.load(Ordering::Relaxed);
        if timer != 0 {
            let _ = core.api.cancel_task(timer);
        }
        core.jobs.finish(user);
        discard(job.take_gone());
    };
    let mut slot = job.body.lock().unwrap_or_else(|e| e.into_inner());
    if job.dropped() || slot.is_none() {
        let rest = slot.take();
        drop(slot);
        finish();
        discard(rest);
        return Status::OK;
    }
    let speaker = || target;
    match slot.take() {
        Some(Body::Once(run)) => {
            drop(slot);
            finish();
            guard(core, job.name, &job.strikes, || run(core, target), speaker)
        }
        Some(Body::Repeat(mut run)) => {
            let mut next = Next::Again;
            let turn = || {
                next = run(core, target).inspect_err(|error| {
                    // 话已经说给玩家听了，这个循环就算完；真正的故障记日志，下次照跑。
                    // Once the line is spoken the loop is done; real failures are logged and the
                    // next run still comes.
                    if error.spoken().is_some() {
                        next = Next::Stop;
                    }
                })?;
                Ok(())
            };
            let status = guard(core, job.name, &job.strikes, turn, speaker);
            if status == Status::PANICKED || next == Next::Stop || job.dropped() {
                drop(slot);
                finish();
                discard(run);
            } else {
                *slot = Some(Body::Repeat(run));
            }
            status
        }
        None => Status::OK,
    }
}
extern "C" fn retired(_: abi::Handle, user: u64) -> Status {
    let job = unsafe { borrow::<Job>(user) };
    let core = job.core;
    core.jobs.finish(user);
    let dropped = job.dropped();
    job.cancelled.store(true, Ordering::Release);
    discard(take(&job.body));
    match job.take_gone() {
        // 取消过的不算没办成。 / A cancelled task did not fail.
        Some(gone) if !dropped => {
            let why = why(core);
            guard(core, job.name, &job.strikes, || gone(core, why), || 0)
        }
        rest => {
            discard(rest);
            Status::OK
        }
    }
}
pub(super) fn why(core: &Core) -> Gone {
    let why = Gone::from_code(core.api.retire_reason().unwrap_or(0));
    if why == Gone::Stopping {
        core.stopping.store(true, Ordering::Relaxed);
    }
    why
}

/// 任务在哪里跑，决定闭包第二个参数是什么。
/// Where a task runs, which decides the closure's second parameter.
pub trait Place: Clone + Send + 'static {
    /// 闭包拿到的上下文。 / What the closure receives.
    type Here<'a>;
    #[doc(hidden)]
    fn here<'a>(&self, core: &'static Core, target: abi::Handle) -> Self::Here<'a>;
    #[doc(hidden)]
    fn spot(&self) -> Spot;
}
/// 能定时重复的地方。 / Places that can repeat.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 只能跑一次，不能循环 / runs once and cannot repeat",
    note = "整个世界的任务会让所有岛等着，要重复就在里面再投下一次 / whole-world tasks make every island wait; submit the next one from inside to repeat"
)]
pub trait Timed: Place {}

/// 主控上，不借任何岛。 / On the master, holding no island.
#[derive(Clone, Copy)]
pub struct Everywhere;
/// 跟着玩家走，跨岛、换维度都行。 / With a player, across islands and dimensions.
#[derive(Clone, Copy)]
pub struct With(pub(super) PlayerId);
/// 到时候拥有这个区块的岛。 / On the island owning this chunk when due.
#[derive(Clone, Copy)]
pub struct At(pub(super) Dimension, pub(super) [i32; 2]);
/// 跟着实体走。 / With an entity.
#[derive(Clone, Copy)]
pub struct WithEntity(abi::Uuid);
/// 整个世界。 / The whole world.
#[derive(Clone, Copy)]
pub struct Whole;
/// 几名玩家的岛合在一起。 / The joined islands of a few players.
#[derive(Clone)]
pub struct Together(Arc<[abi::Uuid]>);

fn plan(kind: u8, uuid: abi::Uuid) -> Spot {
    Spot::Plan(abi::TaskPlan {
        kind,
        uuid,
        ..Default::default()
    })
}
impl Place for Everywhere {
    type Here<'a> = Server<'a>;
    fn here<'a>(&self, core: &'static Core, _: abi::Handle) -> Server<'a> {
        Server::new(core)
    }
    fn spot(&self) -> Spot {
        plan(abi::TASK_GLOBAL, Default::default())
    }
}
impl Place for With {
    type Here<'a> = Player<'a>;
    fn here<'a>(&self, core: &'static Core, target: abi::Handle) -> Player<'a> {
        Player::known(Server::new(core), target, self.0)
    }
    fn spot(&self) -> Spot {
        plan(abi::TASK_PLAYER, self.0.uuid())
    }
}
impl Place for WithEntity {
    type Here<'a> = Entity<'a>;
    fn here<'a>(&self, core: &'static Core, target: abi::Handle) -> Entity<'a> {
        Entity::new(Island::new(Server::new(core)), target)
    }
    fn spot(&self) -> Spot {
        plan(abi::TASK_ENTITY, self.0)
    }
}
impl Place for At {
    type Here<'a> = Island<'a>;
    fn here<'a>(&self, core: &'static Core, _: abi::Handle) -> Island<'a> {
        Island::new(Server::new(core))
    }
    fn spot(&self) -> Spot {
        Spot::Plan(abi::TaskPlan {
            kind: abi::TASK_CHUNK,
            dimension: self.0.handle(),
            chunk_x: self.1[0],
            chunk_z: self.1[1],
            ..Default::default()
        })
    }
}
impl Place for Whole {
    type Here<'a> = World<'a>;
    fn here<'a>(&self, core: &'static Core, _: abi::Handle) -> World<'a> {
        World::new(Server::new(core))
    }
    fn spot(&self) -> Spot {
        Spot::World
    }
}
impl Place for Together {
    type Here<'a> = Island<'a>;
    fn here<'a>(&self, core: &'static Core, _: abi::Handle) -> Island<'a> {
        Island::new(Server::new(core))
    }
    fn spot(&self) -> Spot {
        Spot::Together(self.0.clone())
    }
}
impl Timed for Everywhere {}
impl Timed for With {}
impl Timed for WithEntity {}
impl Timed for At {}

/// 还没提交的任务。 / A task not submitted yet.
#[must_use = "要用 `run` 或 `every` 才会提交 / submit it with `run` or `every`"]
pub struct Schedule<'a, T: Place> {
    core: &'static Core,
    place: T,
    delay: u32,
    remote: Option<abi::Handle>,
    group: Option<TaskGroup>,
    gone: Option<OnGone>,
    lent: PhantomData<&'a ()>,
}
impl<T: Place> Schedule<'_, T> {
    pub(super) fn new(core: &'static Core, place: T, remote: Option<abi::Handle>) -> Self {
        Self {
            core,
            place,
            delay: 1,
            remote,
            group: None,
            gone: None,
            lent: PhantomData,
        }
    }
    /// 等多少刻再跑，最少一刻，缺省一刻。 / How many ticks to wait, one by default and at least.
    pub fn after(mut self, ticks: u32) -> Self {
        self.delay = ticks.max(1);
        self
    }
    /// 归到一组，`group.cancel()` 时一起撤掉。
    /// Joins a group, to be withdrawn by `group.cancel()`.
    pub fn group(mut self, group: &TaskGroup) -> Self {
        self.group = Some(group.clone());
        self
    }
    /// 玩家下线、区块卸载时改跑这个，第三个参数是原因。
    /// Runs this instead when the player quits or the chunk unloads; the third parameter tells why.
    pub fn gone<P: 'static, O: Outcome>(
        mut self,
        f: impl FnOnce(&P, Server<'_>, Gone) -> O + Send + 'static,
    ) -> Self {
        self.gone = Some(Box::new(move |core, why| {
            f(core.plugin()?, Server::new(core), why).into_result()
        }));
        self
    }
    pub(super) fn into_flow(self) -> Result<(&'static Core, Start)> {
        let spot = self.place.spot();
        let owner = match &spot {
            Spot::Plan(plan) if plan.kind == abi::TASK_PLAYER => plan.uuid.into(),
            _ => PlayerId::NOBODY,
        };
        if self.gone.is_some() || self.remote.is_some() {
            return Err(Error::new(
                "流程不能带 gone，也不能从自己的线程开始 / a flow takes no `gone` and does not start on your own thread",
            ));
        }
        let start = Start {
            owner,
            spot,
            delay: self.delay,
            group: self.group,
        };
        Ok((self.core, start))
    }
    /// 提交一次性任务。 / Submits a one-off task.
    #[track_caller]
    pub fn run<P: 'static, O: Outcome, F>(self, f: F) -> Result<Task>
    where
        F: FnOnce(&P, T::Here<'_>) -> O + Send + 'static,
    {
        blame!({
            let place = self.place.clone();
            let body: Once = Box::new(move |core, target| {
                f(core.plugin()?, place.here(core, target)).into_result()
            });
            self.submit(type_name::<F>(), body)
        })
    }
    pub(super) fn submit(self, name: &'static str, body: Once) -> Result<Task> {
        let core = self.core;
        let job = hire(core, name, Body::Once(body), self.gone, self.group);
        let user = core.jobs.send(job.clone());
        if let Err(status) = post(
            core,
            &self.place.spot(),
            self.delay,
            self.remote,
            host(user),
        ) {
            core.jobs.finish(user);
            return Err(match status {
                Status::NO_CONTEXT if !core.seated() => early(),
                Status::NO_CONTEXT if core.stopping.load(Ordering::Relaxed) => {
                    Error::gone(Gone::Stopping)
                }
                status => status.into(),
            });
        }
        Ok(Task(job))
    }
    /// 提交循环任务，先等 [`Self::after`] 那么久，以后每 `ticks` 刻一次。闭包是 `FnMut`，倒计时之类的
    /// 状态直接捕获进去改。返回 `Err(Error::say(..))` 说完就停；别的错误只记日志，下次照跑。
    ///
    /// Submits a repeating task: first after [`Self::after`], then every `ticks`. The closure is
    /// `FnMut`, so a countdown is just a captured variable. `Err(Error::say(..))` speaks and stops;
    /// other errors are logged and the next run still comes.
    #[track_caller]
    pub fn every<P: 'static, O: Turned, F>(self, ticks: u32, mut f: F) -> Result<Task>
    where
        F: FnMut(&P, T::Here<'_>) -> O + Send + 'static,
        T: Timed,
    {
        blame!({
            let core = self.core;
            let Spot::Plan(plan) = self.place.spot() else {
                return Err(Status::INVALID.into());
            };
            if self.remote.is_some() {
                return Err(Error::new(
                    "从自己的线程只能投一次性任务，到了那边再 every / only one-off tasks from your own threads; repeat once there",
                ));
            }
            let place = self.place;
            let body: Repeat = Box::new(move |core, target| {
                f(core.plugin()?, place.here(core, target)).into_next()
            });
            let name = type_name::<F>();
            let job = hire(core, name, Body::Repeat(body), self.gone, self.group);
            let user = core.jobs.send(job.clone());
            let plan = abi::TaskPlan {
                delay: self.delay,
                period: ticks.max(1),
                ..plan
            };
            // 从后台线程投时，头一次可能在编号写好之前就到，让它在这把锁上等着。
            // Submitted from a background thread, the first run may come before the id is in place;
            // it waits on this lock.
            let slot = job.body.lock().unwrap_or_else(|e| e.into_inner());
            let schedule = core.host().schedule.ok_or(Status::TOO_OLD);
            let mut timer = 0;
            let status = schedule.and_then(|f| check(unsafe { f(plan, host(user), &mut timer) }));
            job.timer.store(timer, Ordering::Relaxed);
            drop(slot);
            if let Err(status) = status {
                core.jobs.finish(user);
                return Err(status.into());
            }
            Ok(Task(job))
        })
    }
}
fn host(user: u64) -> abi::Task {
    abi::Task {
        call: Some(call),
        retired: Some(retired),
        user,
    }
}

impl<'a> Server<'a> {
    pub(super) fn schedule<T: Place>(self, place: T) -> Schedule<'a, T> {
        Schedule::new(self.core, place, None)
    }
    /// 主控上的任务：全局定时、广播、计分板。 / On the master: timers, broadcasts, scoreboards.
    pub fn global(self) -> Schedule<'a, Everywhere> {
        self.schedule(Everywhere)
    }
    /// 跟着这名玩家的任务，在他所在的岛上跑。 / With this player, on their island.
    pub fn with(self, player: PlayerId) -> Schedule<'a, With> {
        self.schedule(With(player))
    }
    /// 跟着这只实体的任务，在它所在的岛上跑。 / With this entity, on its island.
    pub fn with_entity(self, uuid: abi::Uuid) -> Schedule<'a, WithEntity> {
        self.schedule(WithEntity(uuid))
    }
    /// 在拥有这个区块的岛上跑，坐标单位是区块。 / On the island owning this chunk.
    pub fn at(self, dim: Dimension, chunk: [i32; 2]) -> Schedule<'a, At> {
        self.schedule(At(dim, chunk))
    }
    /// 借走整个世界跑一次，所有岛都停下来等，越短越好。
    /// Borrows the whole world once while every island waits; keep it short.
    pub fn whole_world(self) -> Schedule<'a, Whole> {
        self.schedule(Whole)
    }
    /// 把这几名玩家（最多 8 名）的岛合在一起跑一次，别的岛照走，用来面对面交易。用
    /// [`Island::player_here`] 取出每个人；有人不在线走 `gone`。
    ///
    /// Joins the islands of up to 8 players for one run while the others go on, for face-to-face
    /// trades. Get each with [`Island::player_here`]; `gone` runs when someone is offline.
    pub fn together(self, players: impl IntoIterator<Item = PlayerId>) -> Schedule<'a, Together> {
        self.schedule(Together(players.into_iter().map(PlayerId::uuid).collect()))
    }
    /// 放到后台线程算，算完用 [`Later::then`] 回到世界。闭包里碰不到世界。
    /// Works on a background thread without world access; [`Later::then`] comes back.
    pub fn background<P: 'static, T: Send + 'static>(
        self,
        work: impl FnOnce(&P) -> T + Send + 'static,
    ) -> Later<'a, P, T> {
        Later {
            server: self,
            work: Box::new(work),
            group: None,
        }
    }
}

/// 后台任务，还差一个回到世界的续作。 / Background work still lacking its way back.
#[must_use = "要用 `then` 或 `then_with` 才会提交 / submit it with `then` or `then_with`"]
pub struct Later<'a, P, T> {
    server: Server<'a>,
    work: Box<dyn FnOnce(&P) -> T + Send>,
    group: Option<TaskGroup>,
}
impl<P: 'static, T: Send + 'static> Later<'_, P, T> {
    /// 归到一组，撤掉以后算完了也不再回来。
    /// Joins a group; once withdrawn it never comes back, even if the work is done.
    pub fn group(mut self, group: &TaskGroup) -> Self {
        self.group = Some(group.clone());
        self
    }
    /// 算完在主控上继续。 / Continues on the master.
    #[track_caller]
    pub fn then<O: Outcome>(
        self,
        f: impl FnOnce(&P, Server<'_>, T) -> O + Send + 'static,
    ) -> Result<Task> {
        blame!(self.back(Everywhere, f))
    }
    /// 算完在这名玩家的岛上继续；玩家下线了就算了。
    /// Continues on this player's island, or not at all once they left.
    #[track_caller]
    pub fn then_with<O: Outcome>(
        self,
        player: PlayerId,
        f: impl FnOnce(&P, Player<'_>, T) -> O + Send + 'static,
    ) -> Result<Task> {
        blame!(self.back(With(player), f))
    }
    /// 算完在拥有这个区块的岛上继续；没加载就算了。
    /// Continues on the island owning this chunk, or not at all when it is unloaded.
    #[track_caller]
    pub fn then_at<O: Outcome>(
        self,
        dim: Dimension,
        chunk: [i32; 2],
        f: impl FnOnce(&P, Island<'_>, T) -> O + Send + 'static,
    ) -> Result<Task> {
        blame!(self.back(At(dim, chunk), f))
    }
    fn back<L: Place, O: Outcome, F>(self, place: L, f: F) -> Result<Task>
    where
        F: FnOnce(&P, L::Here<'_>, T) -> O + Send + 'static,
    {
        let (work, group) = (self.work, self.group.clone());
        let body: Once = Box::new(move |core, _| {
            let value = work(core.plugin()?);
            let mut back = Server::new(core).schedule(place);
            back.group = group;
            back.run(move |plugin: &P, here: L::Here<'_>| f(plugin, here, value))
                .map(|_| ())
                .map_err(|error| match error.status() {
                    // 后台线程上只有关服时才投不回去。
                    // From a background thread only a stop makes this impossible.
                    Some(Status::NO_CONTEXT) => Error::gone(Gone::Stopping),
                    _ => error,
                })
        });
        let job = spawn(self.server.core, type_name::<F>(), self.group, body)?;
        Ok(Task(job))
    }
}

/// 这几个在任何回调里都行。 / These work in every callback.
impl<'a, R> Player<'a, R> {
    /// 过这么多刻，在他届时所在的岛上跑一次；下线就算了。
    /// Runs once after this many ticks on whatever island they are on, or not if they left.
    #[track_caller]
    pub fn after<P: 'static, O: Outcome, F>(self, ticks: u32, f: F) -> Result<Task>
    where
        F: FnOnce(&P, Player<'_>) -> O + Send + 'static,
    {
        blame!(self.server.with(self.id()).after(ticks).run(f))
    }
    /// 只借到部分状态的回调用它推到下一刻，那时能同步读写整个玩家。
    /// Continues next tick with the whole player, for callbacks that borrow only a part.
    #[track_caller]
    pub fn defer<P: 'static, O: Outcome, F>(self, f: F) -> Result<Task>
    where
        F: FnOnce(&P, Player<'_>) -> O + Send + 'static,
    {
        blame!(self.after(1, f))
    }
    /// 每隔这么多刻跑一次，直到返回 [`Next::Stop`]、取消或下线。
    /// Runs every this many ticks until [`Next::Stop`], cancellation or quitting.
    #[track_caller]
    pub fn every<P: 'static, O: Turned, F>(self, ticks: u32, f: F) -> Result<Task>
    where
        F: FnMut(&P, Player<'_>) -> O + Send + 'static,
    {
        blame!(self.server.with(self.id()).after(ticks).every(ticks, f))
    }
}
