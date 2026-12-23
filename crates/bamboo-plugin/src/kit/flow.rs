//! 多步流程写成一段 `async`：等几刻、去别的岛、等传送落地、后台算完再回来，都是一个 `.await`。
//!
//! 没有运行时也不轮询，每个 `.await` 就是把剩下的步骤投递成一个宿主任务。`Player`、`Server` 都不是
//! `Send`，拿着它们跨过 `.await` 编译不过，所以不会有人把上一刻的句柄用到下一刻。
//!
//! Multi-step flows as one `async` block: waiting, going to another island, landing a teleport and
//! coming back from background work are each an `.await`.
//!
//! There is no runtime and no polling: each `.await` hands the remaining steps to the host as a
//! task. `Player` and `Server` are not `Send`, so holding one across an `.await` does not compile
//! and no handle outlives its tick.
use super::{
    core::{Core, check, discard, guard},
    error::{Error, Gone, Outcome, Result, blame, located},
    group::TaskGroup,
    id::{Dimension, PlayerId},
    island::{Island, World},
    jobs::{
        At, Everywhere, Place, Roster, Schedule, Spot, Stop, Task, Timed, With, borrow, post,
        spawn, take, why,
    },
    math::LocationExt,
    player::Player,
    server::Server,
};
use crate::{Status, abi};
use std::{
    any::type_name,
    cell::Cell,
    future::Future,
    ops::Deref,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool, AtomicU8, AtomicU32, AtomicU64,
            Ordering::{AcqRel, Acquire, Relaxed, Release},
        },
    },
    task::{Context, Poll, Waker},
};

/// 流程里的插件状态，用起来就是 `&插件`。 / The plugin's state in a flow, used as `&plugin`.
pub struct Me<P>(Arc<P>);
impl<P> Clone for Me<P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<P> Deref for Me<P> {
    type Target = P;
    fn deref(&self) -> &P {
        &self.0
    }
}

type Steps = Pin<Box<dyn Future<Output = Result> + Send>>;
pub(super) struct Run {
    core: &'static Core,
    name: &'static str,
    owner: PlayerId,
    group: Option<TaskGroup>,
    strikes: AtomicU32,
    cancelled: AtomicBool,
    /// 这一步没办成的原因，0 是到了。 / Why the step failed, 0 when it arrived.
    lost: AtomicU8,
    /// 等信号的那一步是被叫醒的，不是等到时间。 / A signal ended the wait, not the clock.
    woken: AtomicBool,
    /// 宿主手里有一个指着它的任务，还没回来。只在持有 `body` 时改；没回来之前名册不能放掉它。
    /// The host holds a task pointing here that is not back yet. Changed only while `body` is held;
    /// the roster keeps this until it returns.
    waiting: AtomicBool,
    /// 宿主给这一步的值，一般是玩家句柄。 / The host's value for this step, usually a player.
    target: AtomicU64,
    /// 睡醒了回哪里。 / Where to go on after sleeping.
    place: Mutex<Spot>,
    /// 上面几项只在持有它的时候改。 / The fields above change only while this is held.
    body: Mutex<Option<Steps>>,
}
impl Run {
    fn lost(&self) -> Option<Gone> {
        match self.lost.load(Relaxed) {
            0 => None,
            code => Some(Gone::from_code(code)),
        }
    }
    fn dropped(&self) -> bool {
        self.cancelled.load(Acquire) || self.group.as_ref().is_some_and(TaskGroup::is_cancelled)
    }
}
impl Stop for Run {
    fn stop(&self) -> bool {
        if self.cancelled.swap(true, AcqRel) {
            return false;
        }
        let Ok(mut body) = self.body.try_lock() else {
            return false;
        };
        let rest = body.take();
        drop(body);
        let stopped = rest.is_some();
        discard(rest);
        stopped
    }
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Roster<Run> {
    /// 只在宿主确认不会再有回调之后调用。 / Only once the host makes no more callbacks.
    pub(super) fn clear(&self) {
        for run in self.drain() {
            discard(take(&run.body));
        }
    }
}

extern "C" fn step(target: abi::Handle, user: u64) -> Status {
    resume(unsafe { borrow(user) }, Ok(target))
}
extern "C" fn lost(_: abi::Handle, user: u64) -> Status {
    let run = unsafe { borrow::<Run>(user) };
    let why = why(run.core);
    resume(run, Err(why))
}
fn resume(run: Arc<Run>, arrived: Result<abi::Handle, Gone>) -> Status {
    let core = run.core;
    let mut body = lock(&run.body);
    run.waiting.store(false, Relaxed);
    run.lost
        .store(arrived.map_or_else(Gone::code, |_| 0), Relaxed);
    run.target.store(arrived.unwrap_or(0), Relaxed);
    let mut done = true;
    let _polling = Polling(POLLING.replace(Arc::as_ptr(&run)));
    let status = match body.as_mut() {
        Some(steps) if !run.dropped() => guard(
            core,
            run.name,
            &run.strikes,
            || match steps.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(result) => result,
                Poll::Pending if run.waiting.load(Relaxed) => {
                    done = false;
                    Ok(())
                }
                Poll::Pending => Err(Error::new(
                    "流程里只能 await Flow 自己的方法 / a flow only awaits the methods of Flow",
                )),
            },
            || core.handle(run.owner),
        ),
        _ => Status::OK,
    };
    run.target.store(0, Relaxed);
    if done {
        let rest = body.take();
        // 半路丢下一步没等的，那个任务还会回来，等它回来再放。
        // A step abandoned halfway still has its task out; that one lets go when it returns.
        let out = run.waiting.load(Relaxed);
        drop(body);
        if !out {
            core.flows.finish(Arc::as_ptr(&run) as u64);
        }
        discard(rest);
    }
    status
}
thread_local! {
    /// 这个线程正在推进的流程。 / The flow this thread is advancing.
    static POLLING: Cell<*const Run> = const { Cell::new(std::ptr::null()) };
}
/// 推进完放回外面那一层的。 / Puts the outer one back.
struct Polling(*const Run);
impl Drop for Polling {
    fn drop(&mut self) {
        POLLING.set(self.0);
    }
}

struct Step<'a, F> {
    run: &'a Arc<Run>,
    send: Option<F>,
}
impl<F> Future for Step<'_, F>
where
    F: FnOnce(&'static Core, abi::Task) -> Result<(), Status> + Unpin,
{
    type Output = Result;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result> {
        let run = self.run;
        // 别处轮询会在流程已经结束以后还投任务，那个任务就指着空地方了。
        // Polled elsewhere it could submit a task after the flow ended, pointing at nothing.
        if POLLING.get() != Arc::as_ptr(run) {
            return Poll::Ready(Err(Error::new(
                "`Flow` 只能在它自己的流程里 await / a `Flow` is awaited only within its own flow",
            )));
        }
        let waiting = run.waiting.load(Relaxed);
        let Some(send) = self.send.take() else {
            return match run.lost() {
                _ if waiting => Poll::Pending,
                None => Poll::Ready(Ok(())),
                Some(why) => Poll::Ready(Err(Error::gone(why))),
            };
        };
        if waiting {
            return Poll::Ready(Err(Error::new(
                "流程一次只能等一件事，`join`、`select` 里不能同时等两件 / a flow waits for one thing at a time, not two at once through `join` or `select`",
            )));
        }
        run.waiting.store(true, Relaxed);
        match send(run.core, host(run)) {
            Ok(()) => Poll::Pending,
            Err(status) => {
                run.waiting.store(false, Relaxed);
                Poll::Ready(Err(status.into()))
            }
        }
    }
}
fn host(run: &Arc<Run>) -> abi::Task {
    abi::Task {
        call: Some(step),
        retired: Some(lost),
        user: Arc::as_ptr(run) as u64,
    }
}

/// 流程里能做的事。
///
/// 目标下线、区块卸载、传送被拦下时 `.await` 返回错误，`?` 出去流程就结束；想补救就看
/// [`Error::why_gone`]。
///
/// What a flow can do.
///
/// When the target quits, the chunk unloads or a teleport is refused, the `.await` returns an error
/// and `?` ends the flow; look at [`Error::why_gone`] to recover.
pub struct Flow(Arc<Run>);
impl Flow {
    fn step<F>(&self, send: F) -> Step<'_, F>
    where
        F: FnOnce(&'static Core, abi::Task) -> Result<(), Status> + Unpin,
    {
        Step {
            run: &self.0,
            send: Some(send),
        }
    }
    fn place(&self) -> Spot {
        lock(&self.0.place).clone()
    }
    async fn post(&self, spot: Spot, delay: u32) -> Result {
        let send = move |core: &'static Core, task| post(core, &spot, delay, None, task);
        self.step(send).await
    }
    async fn go(&self, place: impl Place) -> Result {
        self.post(place.spot(), 1).await?;
        self.settle(place);
        Ok(())
    }
    /// 以后睡醒了都回这里。 / Sleeping comes back here from now on.
    fn settle(&self, place: impl Place) {
        *lock(&self.0.place) = place.spot();
    }
    /// 服务端。 / The server.
    pub fn server(&self) -> Server<'_> {
        Server::new(self.0.core)
    }
    /// 这一步所在的玩家。 / The player this step is with.
    #[track_caller]
    pub fn player(&self) -> Result<Player<'_>> {
        blame!({
            match (self.0.target.load(Relaxed), self.place()) {
                (handle @ 1.., Spot::Plan(plan)) if plan.kind == abi::TASK_PLAYER => {
                    let id = plan.uuid.into();
                    Ok(Player::known(self.server(), handle, id))
                }
                _ => Err(Error::new(
                    "这一步不在玩家的岛上，先 hop 到他那里 / this step is not with a player, hop to them first",
                )),
            }
        })
    }
    /// 这一步所在的岛。 / The island this step is on.
    #[track_caller]
    pub fn island(&self) -> Result<Island<'_>> {
        blame!({
            match self.place() {
                Spot::Plan(plan) if plan.kind != abi::TASK_GLOBAL => Ok(Island::new(self.server())),
                _ => Err(Error::new(
                    "这一步不在岛上，先 hop 或 hop_to 过去 / this step holds no island, hop or hop_to first",
                )),
            }
        })
    }
    /// 等这么多刻，还在原来的玩家或区块那里继续。
    /// Waits this many ticks and goes on with the same player or chunk.
    #[track_caller]
    pub fn sleep(&self, ticks: u32) -> impl Future<Output = Result> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result = async { self.post(self.place(), ticks.max(1)).await }.await;
            located(at, || done)
        }
    }
    /// 等人 [`Signal::raise`]，最多等这么多刻。被叫醒是 `true`，等到时间是 `false`；已经举着就不等。
    /// Waits until [`Signal::raise`], at most this many ticks: `true` when woken, `false` when the
    /// time is up. A signal already raised returns at once.
    #[track_caller]
    pub fn wait(&self, signal: &Signal, ticks: u32) -> impl Future<Output = Result<bool>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<bool> = async {
                if signal.is_raised() {
                    return Ok(true);
                }
                let (run, signal) = (self.0.clone(), signal.clone());
                self.step(move |core, _| signal.enlist(core, run, ticks.max(1)))
                    .await?;
                Ok(self.0.woken.load(Relaxed))
            }
            .await;
            located(at, || done)
        }
    }
    /// 去这名玩家的岛上，下一刻继续。 / Goes to this player's island, next tick.
    #[track_caller]
    pub fn hop(&self, player: PlayerId) -> impl Future<Output = Result<Player<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Player<'_>> = async {
                self.go(With(player)).await?;
                self.player()
            }
            .await;
            located(at, || done)
        }
    }
    /// 去拥有这个区块的岛上，坐标单位是区块；没加载是错误，要等它加载用 [`Self::load`]。
    /// Goes to the island owning this chunk. An unloaded chunk is an error; [`Self::load`] waits.
    #[track_caller]
    pub fn hop_to(
        &self,
        dim: Dimension,
        chunk: [i32; 2],
    ) -> impl Future<Output = Result<Island<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Island<'_>> = async {
                self.go(At(dim, chunk)).await?;
                self.island()
            }
            .await;
            located(at, || done)
        }
    }
    /// 回主控，谁的岛都不借。 / Back to the master, holding no island.
    #[track_caller]
    pub fn hop_global(&self) -> impl Future<Output = Result<Server<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Server<'_>> = async {
                self.go(Everywhere).await?;
                Ok(self.server())
            }
            .await;
            located(at, || done)
        }
    }
    /// 这一步借走整个世界，所有岛都等着，到下一个 `.await` 为止；之后回原来的玩家或区块。
    /// Borrows the whole world for this step while every island waits, until the next `.await`,
    /// which goes back to the same player or chunk.
    #[track_caller]
    pub fn hop_world(&self) -> impl Future<Output = Result<World<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<World<'_>> = async {
                self.post(Spot::World, 1).await?;
                Ok(World::new(self.server()))
            }
            .await;
            located(at, || done)
        }
    }
    /// 等这一片加载好，在拥有它的岛上继续。`radius` 按区块算，0 就这一块。只保证这一步里都在，要留着用
    /// [`Server::keep_loaded`]。`timeout` 刻还没好就是错误。
    ///
    /// Waits for these chunks to load and goes on with their island. The radius counts chunks, 0
    /// for this one. They are only sure to stay for this step; [`Server::keep_loaded`] keeps them.
    /// An error when they are not ready within `timeout` ticks.
    #[track_caller]
    pub fn load(
        &self,
        dim: Dimension,
        chunk: [i32; 2],
        radius: i32,
        timeout: u32,
    ) -> impl Future<Output = Result<Island<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Island<'_>> = async {
                let [x, z] = chunk;
                self.step(move |core, task| {
                    let f = core.host().when_loaded.ok_or(Status::TOO_OLD)?;
                    let (user, done, lost) = (task.user, task.call, task.retired);
                    let (dim, ticket) = (dim.handle(), std::ptr::null_mut());
                    check(unsafe { f(dim, x, z, radius, timeout, ticket, user, done, lost) })
                })
                .await?;
                self.settle(At(dim, chunk));
                self.island()
            }
            .await;
            located(at, || done)
        }
    }
    /// 传送这一步所在的玩家，落地以后在他的新位置继续；被拦下、等不到区块都是错误，人没动。
    /// Teleports the player of this step and goes on where they land. When it is refused or the
    /// chunk never comes this is an error and they have not moved.
    #[track_caller]
    pub fn teleport(
        &self,
        to: abi::Location,
        yaw: f32,
        pitch: f32,
    ) -> impl Future<Output = Result<Player<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Player<'_>> =
                async { self.teleport_with(to, yaw, pitch, 0).await }.await;
            located(at, || done)
        }
    }
    /// 同上，`flags` 是 `TELEPORT_*` 相加：连坐骑、连牵着的、在附近找能站的地方。
    /// As above with a sum of `TELEPORT_*`: with the vehicle, with leashed mobs, or somewhere safe
    /// nearby.
    #[track_caller]
    pub fn teleport_with(
        &self,
        to: abi::Location,
        yaw: f32,
        pitch: f32,
        flags: u32,
    ) -> impl Future<Output = Result<Player<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Player<'_>> = async {
                let who = abi::DataTarget::player(self.player()?.handle());
                self.step(move |core, task| {
                    let f = core.host().teleport.ok_or(Status::TOO_OLD)?;
                    check(unsafe {
                        f(
                            who,
                            to,
                            yaw,
                            pitch,
                            flags,
                            task.user,
                            task.call,
                            task.retired,
                        )
                    })
                })
                .await?;
                self.player()
            }
            .await;
            located(at, || done)
        }
    }
    /// 把 [`Player::capture`] 存下的写回这一步所在的玩家；带位置时等他落地。
    /// Puts back what [`Player::capture`] saved for the player of this step, landing included when
    /// it holds the position.
    #[track_caller]
    pub fn restore(&self, data: &[u8], parts: u32) -> impl Future<Output = Result<Player<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Player<'_>> = async {
                let who = self.player()?.handle();
                self.step(move |core, task| {
                    let f = core.host().restore_player.ok_or(Status::TOO_OLD)?;
                    let data = abi::Bytes::borrowed(data);
                    check(unsafe { f(who, data, parts, task.user, task.call, task.retired) })
                })
                .await?;
                self.player()
            }
            .await;
            located(at, || done)
        }
    }
    /// 分多刻放一份建筑，区块自己加载，放完在 `spec.at` 那座岛上继续。`structure` 来自
    /// [`Api::capture_structure`](crate::Api::capture_structure) 这类。
    ///
    /// Places a structure over several ticks, loading chunks as needed, and goes on with the island
    /// at `spec.at`. `structure` comes from
    /// [`Api::capture_structure`](crate::Api::capture_structure) and the like.
    #[track_caller]
    pub fn place_structure(
        &self,
        structure: abi::Handle,
        spec: abi::PlaceSpec,
    ) -> impl Future<Output = Result<Island<'_>>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<Island<'_>> = async {
                let dim = Dimension::from_handle(spec.dimension).ok_or(Status::INVALID)?;
                let api = self.0.core.api;
                // 当场放完的没有回头这一步。 / Placing at once would never come back here.
                let spec = abi::PlaceSpec {
                    flags: spec.flags & !abi::PLACE_NOW,
                    ..spec
                };
                let done = self.step(move |_, task| api.place_with(structure, spec, task));
                done.await?;
                let at = dim.at(spec.at.x.into(), 0., spec.at.z.into());
                self.settle(At(dim, at.chunk()));
                self.island()
            }
            .await;
            located(at, || done)
        }
    }
    /// 以控制台身份执行一条命令，等它做完，返回结果值，再回原来的地方。1.4 的 `run_command`，服务端
    /// 没接上时返回错误。
    ///
    /// Runs a command as the console, waits for it, returns its result and goes back to where this
    /// was. Uses 1.4 `run_command` and fails where the server does not provide it.
    #[track_caller]
    pub fn run_command(&self, line: &str) -> impl Future<Output = Result<i64>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<i64> = async {
                self.step(move |core, task| {
                    let f = core.host().run_command.ok_or(Status::TOO_OLD)?;
                    check(unsafe { f(0, 4, abi::Str::borrowed(line), task.user, task.call) })
                })
                .await?;
                // 这一步交来的是结果值，不是玩家。 / This step brought the result, not a player.
                let result = self.0.target.swap(0, Relaxed) as i64;
                self.sleep(1).await?;
                Ok(result)
            }
            .await;
            located(at, || done)
        }
    }
    /// 放到后台线程算，算完回到原来的玩家或区块那里。闭包里碰不到世界。
    /// Works on a background thread without world access, then goes back to the same player or
    /// chunk.
    #[track_caller]
    pub fn background<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = Result<T>> {
        let at = std::panic::Location::caller();
        async move {
            let done: Result<T> = async {
                let work: Box<dyn FnOnce() -> T + Send> = Box::new(work);
                let out = Arc::new(Mutex::new(None));
                let (put, spot, name) = (out.clone(), self.place(), self.0.name);
                let run = self.0.clone();
                self.step(move |core, task| {
                    // 后台线程只许投递，正好把剩下的步骤投回原来的地方。
                    // Background threads may only submit, which is just what the remaining steps need.
                    let body = move |core: &'static Core, _| {
                        *lock(&put) = Some(work());
                        let Err(status) = post(core, &spot, 1, None, task) else {
                            return Ok(());
                        };
                        // 投不回去也要让流程知道，不然它永远停在这一步。
                        // The flow must hear that it cannot go back, or it would stay at this step forever.
                        let why = match status {
                            Status::NO_CONTEXT => Gone::Stopping,
                            _ => Gone::Refused,
                        };
                        resume(run, Err(why));
                        Ok(())
                    };
                    spawn(core, name, None, Box::new(body)).map(drop)
                })
                .await?;
                let value = lock(&out).take();
                value.ok_or_else(|| {
                    Error::new("后台任务没有交回结果 / the background part returned nothing")
                })
            }
            .await;
            located(at, || done)
        }
    }
}

/// 一面旗：举起来就叫醒所有在 [`Flow::wait`] 的流程，放下之前后来的也不用等。
/// 人到齐、对方确认、比赛结束这类「等到为止」用它，不用每刻去问。
///
/// A flag: raising it wakes every flow in [`Flow::wait`], and later ones do not wait until it is
/// lowered. For a full lobby, a confirmation or the end of a match, without asking every tick.
#[derive(Clone, Default)]
pub struct Signal(Arc<Mutex<Waiting>>);
#[derive(Default)]
struct Waiting {
    raised: bool,
    alarms: Vec<Arc<Alarm>>,
}
/// 等信号的一步。叫醒和到时间各是一个宿主任务，谁先到谁接着走。
/// One waiting step. The wake-up and the timeout are host tasks, and the first to arrive goes on.
pub(super) struct Alarm {
    run: Arc<Run>,
    signal: Signal,
    /// 已经接着走了。 / The step has gone on.
    done: AtomicBool,
    /// 举起来过，哪怕马上又放下。 / It was raised, even if lowered right after.
    rung: AtomicBool,
    /// 宿主手里还有几个任务指着它。 / How many host tasks still point at it.
    tasks: AtomicU8,
}
impl Signal {
    /// 放下的旗。 / A lowered flag.
    pub fn new() -> Self {
        Self::default()
    }
    /// 举起来，叫醒所有等着的，他们下一刻在各自的地方继续。插件自己起的线程里举，要等到各自的时限才醒。
    /// Raises it and wakes everyone waiting; they go on next tick where they were. Raised from a
    /// thread of your own, they only wake at their time limit.
    pub fn raise(&self) {
        let alarms = {
            let mut waiting = lock(&self.0);
            waiting.raised = true;
            std::mem::take(&mut waiting.alarms)
        };
        for alarm in alarms {
            alarm.wake();
        }
    }
    /// 放下，以后的又要等。 / Lowers it, so that later flows wait again.
    pub fn lower(&self) {
        lock(&self.0).raised = false;
    }
    /// 举着没有。 / Whether it is raised.
    pub fn is_raised(&self) -> bool {
        lock(&self.0).raised
    }
    fn enlist(&self, core: &'static Core, run: Arc<Run>, ticks: u32) -> Result<(), Status> {
        run.woken.store(false, Relaxed);
        let alarm = Arc::new(Alarm {
            run,
            signal: self.clone(),
            done: AtomicBool::new(false),
            rung: AtomicBool::new(false),
            tasks: AtomicU8::new(0),
        });
        core.alarms.send(alarm.clone());
        alarm.post(ticks)?;
        let mut waiting = lock(&self.0);
        if waiting.raised {
            // 刚刚才举起来。 / Raised just now.
            drop(waiting);
            alarm.wake();
        } else {
            waiting.alarms.push(alarm);
        }
        Ok(())
    }
}
impl Alarm {
    fn post(self: &Arc<Self>, ticks: u32) -> Result<(), Status> {
        self.tasks.fetch_add(1, AcqRel);
        let spot = lock(&self.run.place).clone();
        let task = abi::Task {
            call: Some(due),
            retired: Some(missed),
            user: Arc::as_ptr(self) as u64,
        };
        let posted = post(self.run.core, &spot, ticks, None, task);
        if posted.is_err() {
            self.release();
        }
        posted
    }
    fn wake(self: Arc<Self>) {
        self.rung.store(true, Release);
        if !self.done.load(Acquire) {
            // 投不出去也不要紧，到时间那个会来。 / If this cannot be sent, the timeout still comes.
            let _ = self.post(1);
        }
    }
    fn leave(self: &Arc<Self>) {
        lock(&self.signal.0)
            .alarms
            .retain(|other| !Arc::ptr_eq(other, self));
    }
    /// 宿主手里的一个任务用掉了。 / One host task is spent.
    fn release(self: &Arc<Self>) {
        if self.tasks.fetch_sub(1, AcqRel) == 1 {
            self.run.core.alarms.finish(Arc::as_ptr(self) as u64);
        }
    }
    fn arrive(self: Arc<Self>, arrived: Result<abi::Handle, Gone>) -> Status {
        self.leave();
        let late = self.done.swap(true, AcqRel);
        self.release();
        if late {
            return Status::OK;
        }
        let woken = self.rung.load(Acquire) || self.signal.is_raised();
        self.run.woken.store(woken, Relaxed);
        resume(self.run.clone(), arrived)
    }
}
impl Roster<Alarm> {
    pub(super) fn clear(&self) {
        for alarm in self.drain() {
            alarm.leave();
        }
    }
}
extern "C" fn due(target: abi::Handle, user: u64) -> Status {
    unsafe { borrow::<Alarm>(user) }.arrive(Ok(target))
}
extern "C" fn missed(_: abi::Handle, user: u64) -> Status {
    let alarm = unsafe { borrow::<Alarm>(user) };
    let why = why(alarm.run.core);
    alarm.arrive(Err(why))
}

pub(super) struct Start {
    pub owner: PlayerId,
    pub spot: Spot,
    pub delay: u32,
    pub group: Option<TaskGroup>,
}
pub(super) fn start<P: 'static, O: Outcome, F, T>(
    core: &'static Core,
    at: Start,
    f: F,
) -> Result<Task>
where
    F: FnOnce(Me<P>, Flow) -> T,
    T: Future<Output = O> + Send + 'static,
{
    let me = core.plugin_arc::<P>()?;
    let run = Arc::new(Run {
        core,
        name: type_name::<F>(),
        owner: at.owner,
        group: at.group,
        strikes: AtomicU32::new(0),
        cancelled: AtomicBool::new(false),
        lost: AtomicU8::new(0),
        woken: AtomicBool::new(false),
        waiting: AtomicBool::new(false),
        target: AtomicU64::new(0),
        place: Mutex::new(at.spot.clone()),
        body: Mutex::new(None),
    });
    let steps = f(Me(me), Flow(run.clone()));
    let first = Arc::downgrade(&run);
    *lock(&run.body) = Some(Box::pin(async move {
        // 还没走第一步人就下线了，那就一步都不跑。
        // The player left before the first step, so none runs.
        if let Some(why) = first.upgrade().and_then(|run| run.lost()) {
            return Err(Error::gone(why));
        }
        steps.await.into_result()
    }));
    let user = core.flows.send(run.clone());
    if let Err(status) = post(core, &at.spot, at.delay, None, host(&run)) {
        core.flows.finish(user);
        discard(take(&run.body));
        return Err(status.into());
    }
    Ok(Task::new(run))
}

impl<T: Timed> Schedule<'_, T> {
    /// 从这里开始一段流程，等待、归组照前面写的。目标没了流程自己会看到错误，所以不和 `gone` 一起用。
    /// Starts a flow here with the delay and group given before. The flow itself sees an error when
    /// its target is gone, so this does not combine with `gone`.
    #[track_caller]
    pub fn flow<P: 'static, O: Outcome, F, S>(self, f: F) -> Result<Task>
    where
        F: FnOnce(Me<P>, Flow) -> S,
        S: Future<Output = O> + Send + 'static,
    {
        blame!({
            let (core, at) = self.into_flow()?;
            start(core, at, f)
        })
    }
}
impl Server<'_> {
    /// 从主控开始的流程。 / A flow starting on the master.
    #[track_caller]
    pub fn flow<P: 'static, O: Outcome, F, T>(self, f: F) -> Result<Task>
    where
        F: FnOnce(Me<P>, Flow) -> T,
        T: Future<Output = O> + Send + 'static,
    {
        blame!(self.global().flow(f))
    }
}
impl<R> Player<'_, R> {
    /// 跟着这名玩家的流程，下一刻从他的岛上开始。
    /// A flow with this player, starting next tick on their island.
    #[track_caller]
    pub fn flow<P: 'static, O: Outcome, F, T>(self, f: F) -> Result<Task>
    where
        F: FnOnce(Me<P>, Flow) -> T,
        T: Future<Output = O> + Send + 'static,
    {
        blame!(self.server.with(self.id()).flow(f))
    }
}
