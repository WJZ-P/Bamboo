//! 函数的执行器：官方 `ExecutionContext` 的移植。
//!
//! 一条顶层命令一个上下文。要执行的东西是队列里的任务，新排的任务插到队首（整体是深度
//! 优先），所以函数调用函数不占 Rust 的栈；队列和回调表放在线程局部里跨刻复用，稳态下
//! 不向分配器要内存。规则见 `docs/datapack-design.md` 第 4 节。
//!
//! The function executor: a port of official `ExecutionContext`.
//!
//! One context per top-level command. Work is a queue of tasks and newly queued tasks go
//! to the front (depth first overall), so functions calling functions use no Rust stack.
//! The queue and callback table live in a thread local and are reused across ticks, so
//! the steady state asks the allocator for nothing. See `docs/datapack-design.md`,
//! section 4.

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use mc_bamboo_protocol::text::Component;
use tracing::info;

use crate::{
    command::{
        self, feedback,
        source::{self, Source},
    },
    datapack::library::{Entry, EntryKind, Function},
    global::Global,
    inbound::PlayerId,
    region::Region,
};

/// 就地嵌套执行（`execute if function`、`execute store ... run function`）的层数上限。
/// 官方在这里不嵌套（它的 `/execute` 能挂起），所以没有对应的数；超过时按配额耗尽处理。
///
/// The nesting limit for in-place runs (`execute if function`, `execute store ... run
/// function`). The official code does not nest here (its `/execute` can suspend), so
/// there is no official number; going past it is treated as an exhausted quota.
const MAX_NESTING: u32 = 64;

/// 排任务时绑定的来源（官方 `UnboundEntryAction.bind(sender)`）。
///
/// The source bound to a task when it is queued (official
/// `UnboundEntryAction.bind(sender)`).
#[derive(Clone, Copy)]
pub(crate) struct Bound {
    pub id: PlayerId,
    pub source: Source,
    pub silent: bool,
}

impl Bound {
    /// 现在这一刻的来源（含 `/execute` 换过的位置和执行者）。
    ///
    /// The source as it is right now (with any `/execute` position and executor).
    pub(crate) fn current(region: &Region, id: PlayerId) -> Self {
        Self {
            id,
            source: source::of(region, id),
            silent: feedback::is_silent(),
        }
    }

    /// 官方 `withSuppressedOutput`。
    ///
    /// Official `withSuppressedOutput`.
    pub(crate) fn silenced(self) -> Self {
        Self {
            silent: true,
            ..self
        }
    }

    /// 以这个来源执行一段代码。
    ///
    /// Run some code as this source.
    pub(crate) fn enter<T>(self, f: impl FnOnce() -> T) -> T {
        source::with_override(self.id, self.source, || {
            feedback::with_silence(self.silent, f)
        })
    }
}

/// 官方 `CommandResultCallback`，用回调表里的下标表示；0 是 `EMPTY`。
///
/// Official `CommandResultCallback` as an index into the callback table; 0 is `EMPTY`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Callback(u32);

impl Callback {
    pub(crate) const EMPTY: Self = Self(0);
}

#[derive(Clone)]
enum Node {
    /// `FunctionCommand.decorateOutputIfNeeded`：先发 `commands.function.result`，再调下一个。
    ///
    /// `FunctionCommand.decorateOutputIfNeeded`: send `commands.function.result`, then
    /// call the next one.
    Signal {
        to: Bound,
        function: Arc<Function>,
        next: Callback,
    },
    /// `CommandResultCallback.chain`。
    Chain(Callback, Callback),
    /// 把结果记进一个槽，给就地嵌套执行的调用方读。
    ///
    /// Record the result in a slot for the caller of an in-place run.
    Slot(u32),
    /// `queueFunctionsNoReturn` 的累加器。
    ///
    /// The accumulator of `queueFunctionsNoReturn`.
    Sum(u32),
}

/// 官方 `Frame`：深度、返回值的去处、返回时丢弃从哪个深度起的任务。
///
/// Official `Frame`: its depth, where a return value goes, and from which depth tasks
/// are discarded on return.
#[derive(Clone, Copy)]
struct Frame {
    depth: u32,
    on_return: Callback,
    discard: u32,
}

const TOP_FRAME: Frame = Frame {
    depth: 0,
    on_return: Callback::EMPTY,
    discard: 0,
};

enum Task {
    /// 官方 `CallFunction`。
    Call {
        frame: Frame,
        body: Arc<[Entry]>,
        bound: Bound,
        on_return: Callback,
        return_parent: bool,
    },
    /// 函数体从 `index` 起剩下的命令（官方 `ContinuationTask` 加它排出来的那一条）。
    ///
    /// The rest of a function body from `index` (official `ContinuationTask` plus the
    /// entry it queues).
    Body {
        frame: Frame,
        body: Arc<[Entry]>,
        index: usize,
        bound: Bound,
    },
    /// 官方 `FallthroughTask`。
    Fallthrough { frame: Frame },
    /// `queueFunctionsNoReturn` 末尾那个把累加结果交出去的任务。
    ///
    /// The task at the end of `queueFunctionsNoReturn` that hands the sum over.
    Total {
        frame: Frame,
        sum: u32,
        callback: Callback,
    },
}

impl Task {
    fn frame(&self) -> Frame {
        match self {
            Self::Call { frame, .. }
            | Self::Body { frame, .. }
            | Self::Fallthrough { frame }
            | Self::Total { frame, .. } => *frame,
        }
    }
}

struct Context {
    active: bool,
    /// 队首在尾部。
    ///
    /// The front of the queue is the end of the vector.
    stack: Vec<Task>,
    /// 官方 `newTopCommands`：一个任务执行期间新排的，执行完按顺序插到队首。
    ///
    /// Official `newTopCommands`: tasks queued while one runs, moved to the front in
    /// order afterwards.
    pending: Vec<Task>,
    nodes: Vec<Node>,
    slots: Vec<Option<(bool, i32)>>,
    sums: Vec<(bool, i32)>,
    quota: i32,
    limit: i32,
    current: Frame,
    nesting: u32,
    /// 这条链里有命令把整份快照的发布推迟到了链尾。
    ///
    /// Some command of this chain deferred the full snapshot publish to the end.
    publish_due: bool,
    /// 配额用完已经报过了。
    ///
    /// The exhausted quota has been reported.
    stopped: bool,
}

impl Context {
    const fn new() -> Self {
        Self {
            active: false,
            stack: Vec::new(),
            pending: Vec::new(),
            nodes: Vec::new(),
            slots: Vec::new(),
            sums: Vec::new(),
            quota: 0,
            limit: 0,
            current: TOP_FRAME,
            nesting: 0,
            publish_due: false,
            stopped: false,
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.stack.clear();
        self.pending.clear();
        self.nodes.clear();
        self.slots.clear();
        self.sums.clear();
        self.current = TOP_FRAME;
        self.nesting = 0;
        self.publish_due = false;
        self.stopped = false;
    }

    /// 官方 `pushNewCommands`。
    fn flush(&mut self) {
        while let Some(task) = self.pending.pop() {
            self.stack.push(task);
        }
    }

    /// 官方 `discardAtDepthOrHigher`（深度 0 的帧是整个清空，结果一样）。
    ///
    /// Official `discardAtDepthOrHigher` (a depth-0 frame clears everything, which is
    /// the same thing).
    fn discard(&mut self, depth: u32) {
        while self
            .stack
            .last()
            .is_some_and(|task| task.frame().depth >= depth)
        {
            self.stack.pop();
        }
    }

    fn add(&mut self, node: Node) -> Callback {
        self.nodes.push(node);
        Callback(self.nodes.len() as u32)
    }
}

thread_local! {
    static CONTEXT: RefCell<Context> = const { RefCell::new(Context::new()) };
    static MODE: Cell<TailMode> = const { Cell::new(TailMode { returning: false, wants_result: false }) };
    static RESULT: Cell<TailResult> = const { Cell::new(TailResult::Plain) };
}

fn context<T>(f: impl FnOnce(&mut Context) -> T) -> T {
    CONTEXT.with(|cell| f(&mut cell.borrow_mut()))
}

/// 官方 `ChainModifiers` 里对链尾命令有影响的两位，由 `/execute` 和 `return run` 在执行
/// 链尾前设好。
///
/// The two `ChainModifiers` bits that matter to a tail command, set by `/execute` and
/// `return run` before the tail runs.
#[derive(Clone, Copy, Default)]
pub(crate) struct TailMode {
    /// 官方 `isReturn`：链尾的结果要当作当前帧的返回值。
    ///
    /// Official `isReturn`: the tail's result is the return value of the current frame.
    pub returning: bool,
    /// 链尾后面有 `store`：`function` 要就地跑完并把返回值交出来。
    ///
    /// A `store` follows the tail: `function` must run in place and hand its return
    /// value back.
    pub wants_result: bool,
}

pub(crate) fn tail_mode() -> TailMode {
    MODE.with(Cell::get)
}

pub(crate) fn with_tail_mode<T>(mode: TailMode, f: impl FnOnce() -> T) -> T {
    let before = MODE.with(|cell| cell.replace(mode));
    let result = f();
    MODE.with(|cell| cell.set(before));
    result
}

/// 链尾命令交给 `/execute ... store` 的结果。
///
/// What a tail command hands to `/execute ... store`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TailResult {
    /// 普通命令：成功与否看动作的返回值。
    ///
    /// A plain command: success is the action's own result.
    Plain,
    /// 函数跑完了但没有执行 `/return`：官方不调用回调，`store` 不写。
    ///
    /// The function finished without `/return`: the official callback is never called,
    /// so `store` writes nothing.
    Void,
    Returned(bool, i32),
}

pub(crate) fn take_result() -> TailResult {
    RESULT.with(|cell| cell.replace(TailResult::Plain))
}

/// 链尾命令自己给出结果（`return <value>` 在 `execute store` 下面）。
///
/// A tail command reports its own result (`return <value>` under `execute store`).
pub(crate) fn set_result(result: TailResult) {
    RESULT.with(|cell| cell.set(result));
}

/// 官方 `ExecutionContext.incrementCost`。没有上下文时（玩家直接敲的普通命令）不计。
///
/// Official `ExecutionContext.incrementCost`. Nothing is counted without a context (a
/// plain command typed by a player).
pub(crate) fn increment_cost() {
    context(|context| {
        if context.active {
            context.quota -= 1;
        }
    });
}

/// 在一条函数链里时把整份全局快照的发布推迟到链尾，返回真；不在链里返回假（调用方当场
/// 发布）。
///
/// Inside a function chain, defer the full global snapshot publish to the end of the chain
/// and return true; outside one return false (the caller publishes at once).
pub(crate) fn defer_publish() -> bool {
    context(|context| {
        if context.active {
            context.publish_due = true;
        }
        context.active
    })
}

/// 结束时把上下文清空，即使中途 panic。
///
/// Clears the context at the end, even after a panic.
struct Reset;

impl Drop for Reset {
    fn drop(&mut self) {
        context(Context::reset);
    }
}

/// 官方 `Commands.executeCommandInContext`：已经在一个上下文里就只排任务；否则新建上下文，
/// 排完把队列跑空。
///
/// Official `Commands.executeCommandInContext`: inside a context this only queues;
/// otherwise it creates a context, queues, and runs the queue dry.
pub(crate) fn in_context<T>(
    global: &mut Global,
    region: &mut Region,
    queue: impl FnOnce(&mut Global, &mut Region) -> T,
) -> T {
    let limit = global
        .rules()
        .int(mc_bamboo_data::gamerules::MAX_COMMAND_SEQUENCE_LENGTH)
        .max(1);
    let top = context(|context| {
        if context.active {
            return false;
        }
        context.active = true;
        context.quota = limit;
        context.limit = limit;
        true
    });
    if !top {
        return queue(global, region);
    }
    let _reset = Reset;
    let result = queue(global, region);
    drain(global, region, 0);
    // 函数链跑完：整份快照发布一次（用户决定 2026-11-28 第 3 条）。
    // The chain is done: publish the whole snapshot once (user decision 2026-11-28,
    // item 3).
    if context(|context| context.publish_due) {
        global.publish(region);
    }
    result
}

/// 加一个回调：函数返回时给 `to` 发 `commands.function.result`，再调 `next`。
///
/// Add a callback: on return send `commands.function.result` to `to`, then call `next`.
pub(crate) fn signal(to: Bound, function: Arc<Function>, next: Callback) -> Callback {
    context(|context| context.add(Node::Signal { to, function, next }))
}

/// 官方 `CommandResultCallback.chain`。
///
/// Official `CommandResultCallback.chain`.
pub(crate) fn chain(first: Callback, second: Callback) -> Callback {
    match (first, second) {
        (Callback::EMPTY, other) | (other, Callback::EMPTY) => other,
        _ => context(|context| context.add(Node::Chain(first, second))),
    }
}

/// 当前帧的返回值的去处（官方 `Frame.returnValueConsumer`）。
///
/// Where the current frame's return value goes (official `Frame.returnValueConsumer`).
pub(crate) fn frame_callback() -> Callback {
    context(|context| context.current.on_return)
}

/// 新开一个累加器，返回「往里加」的回调和它的编号。
///
/// Open an accumulator; returns the callback that adds to it and its number.
pub(crate) fn accumulator() -> (Callback, u32) {
    context(|context| {
        context.sums.push((false, 0));
        let sum = context.sums.len() as u32 - 1;
        (context.add(Node::Sum(sum)), sum)
    })
}

/// 新开一个槽，返回「写进槽」的回调和它的编号。
///
/// Open a slot; returns the callback that writes to it and its number.
pub(crate) fn slot() -> (Callback, u32) {
    context(|context| {
        context.slots.push(None);
        let slot = context.slots.len() as u32 - 1;
        (context.add(Node::Slot(slot)), slot)
    })
}

pub(crate) fn slot_value(slot: u32) -> Option<(bool, i32)> {
    context(|context| context.slots.get(slot as usize).copied().flatten())
}

/// 把链尾函数的结果留给 `/execute ... store`。
///
/// Leave a tail function's result for `/execute ... store`.
pub(crate) fn publish_result(slot: u32) {
    let result = match slot_value(slot) {
        Some((success, value)) => TailResult::Returned(success, value),
        None => TailResult::Void,
    };
    RESULT.with(|cell| cell.set(result));
}

/// 在当前帧里排一次函数调用（官方 `CallFunction.bind(sender)`）。
///
/// Queue one function call in the current frame (official `CallFunction.bind(sender)`).
pub(crate) fn queue_call(
    body: Arc<[Entry]>,
    bound: Bound,
    on_return: Callback,
    return_parent: bool,
) {
    context(|context| {
        let frame = context.current;
        context.pending.push(Task::Call {
            frame,
            body,
            bound,
            on_return,
            return_parent,
        });
    });
}

/// 在当前帧里排一个 `FallthroughTask`。
///
/// Queue a `FallthroughTask` in the current frame.
pub(crate) fn queue_fallthrough() {
    context(|context| {
        let frame = context.current;
        context.pending.push(Task::Fallthrough { frame });
    });
}

pub(crate) fn queue_total(sum: u32, callback: Callback) {
    context(|context| {
        let frame = context.current;
        context.pending.push(Task::Total {
            frame,
            sum,
            callback,
        });
    });
}

/// 官方 `Frame.returnSuccess` / `returnFailure`：把结果交给当前帧。没有上下文时（玩家
/// 直接敲 `/return`）顶层帧的回调是空的，什么都不发生。
///
/// Official `Frame.returnSuccess` / `returnFailure`: hand a result to the current frame.
/// Without a context (a player typing `/return`) the top frame's callback is empty and
/// nothing happens.
pub(crate) fn frame_return(region: &mut Region, success: bool, value: i32) {
    let callback = frame_callback();
    fire(region, callback, success, value);
}

/// 官方 `Frame.discard`：丢掉当前帧里还没执行的任务。
///
/// Official `Frame.discard`: drop the tasks of the current frame that have not run.
pub(crate) fn discard_frame() {
    context(|context| {
        let depth = context.current.discard;
        context.discard(depth);
    });
}

fn fire(region: &mut Region, callback: Callback, success: bool, value: i32) {
    if callback == Callback::EMPTY {
        return;
    }
    let node = context(|context| context.nodes.get(callback.0 as usize - 1).cloned());
    match node {
        Some(Node::Signal { to, function, next }) => {
            let message = Component::translate(
                "commands.function.result",
                [function.id.to_string().into(), value.into()],
            );
            to.enter(|| feedback::success(region, to.id, message, true));
            fire(region, next, success, value);
        }
        Some(Node::Chain(first, second)) => {
            fire(region, first, success, value);
            fire(region, second, success, value);
        }
        Some(Node::Slot(slot)) => context(|context| {
            if let Some(entry) = context.slots.get_mut(slot as usize) {
                *entry = Some((success, value));
            }
        }),
        Some(Node::Sum(sum)) => context(|context| {
            if let Some(entry) = context.sums.get_mut(sum as usize) {
                *entry = (true, entry.1.wrapping_add(value));
            }
        }),
        None => {}
    }
}

/// 就地把 `queue` 排的任务跑完再返回。`isolated` 给出时先开一个新帧（官方
/// `IsolatedCall`），帧的返回值交给它。
///
/// Run the tasks `queue` adds to completion before returning. With `isolated` a new
/// frame is opened first (official `IsolatedCall`) and its return value goes there.
pub(crate) fn run_in_place(
    global: &mut Global,
    region: &mut Region,
    isolated: Option<Callback>,
    queue: impl FnOnce(&mut Global, &mut Region),
) {
    let entered = context(|context| {
        if context.nesting >= MAX_NESTING {
            context.quota = 0;
            return None;
        }
        context.nesting += 1;
        Some((context.stack.len(), context.current))
    });
    let Some((base, outer)) = entered else {
        return;
    };
    // 这条命令之前排的任务本来就排在前面，先跑完。
    // Tasks this command queued earlier come first anyway, so run them now.
    drain(global, region, base);
    if let Some(on_return) = isolated {
        context(|context| {
            let depth = outer.depth + 1;
            context.current = Frame {
                depth,
                on_return,
                discard: depth,
            };
        });
    }
    queue(global, region);
    drain(global, region, base);
    context(|context| {
        context.current = outer;
        context.nesting -= 1;
    });
}

/// 官方 `runCommandQueue`：把队列跑到只剩 `base` 个任务，或者配额用完。
///
/// Official `runCommandQueue`: run the queue down to `base` tasks or until the quota is
/// used up.
fn drain(global: &mut Global, region: &mut Region, base: usize) {
    loop {
        let task = context(|context| {
            context.flush();
            if context.stack.len() <= base {
                return None;
            }
            if context.quota <= 0 {
                // 只报一次：报完把队列清掉，外层的循环看到空队列自然停下。
                // Report once: clearing the queue lets the outer loops stop on their own.
                if !context.stopped {
                    info!(
                        "Command execution stopped due to limit (executed {} commands)",
                        context.limit
                    );
                    context.stopped = true;
                }
                context.stack.clear();
                return None;
            }
            context.stack.pop()
        });
        let Some(task) = task else {
            return;
        };
        run_task(global, region, task);
    }
}

fn run_task(global: &mut Global, region: &mut Region, task: Task) {
    match task {
        Task::Call {
            frame,
            body,
            bound,
            on_return,
            return_parent,
        } => context(|context| {
            context.quota -= 1;
            let depth = frame.depth + 1;
            let discard = if return_parent { frame.discard } else { depth };
            if !body.is_empty() {
                context.pending.push(Task::Body {
                    frame: Frame {
                        depth,
                        on_return,
                        discard,
                    },
                    body,
                    index: 0,
                    bound,
                });
            }
        }),
        Task::Body {
            frame,
            body,
            index,
            bound,
        } => {
            context(|context| {
                if index + 1 < body.len() {
                    context.stack.push(Task::Body {
                        frame,
                        body: Arc::clone(&body),
                        index: index + 1,
                        bound,
                    });
                }
                context.current = frame;
            });
            run_entry(global, region, bound, &body[index]);
        }
        Task::Fallthrough { frame } => {
            fire(region, frame.on_return, false, 0);
            context(|context| context.discard(frame.discard));
        }
        Task::Total {
            sum,
            callback,
            frame: _,
        } => {
            let total = context(|context| context.sums.get(sum as usize).copied());
            if let Some((true, value)) = total {
                fire(region, callback, true, value);
            }
        }
    }
}

/// 执行函数里的一条命令。普通命令记一次开销（官方 `ExecuteCommand.execute`）；`function`、
/// `return`、`execute` 自己在里面记。出错时报给来源（函数里的来源是静默的，所以没有输出）。
///
/// Run one command of a function. A plain command costs one (official
/// `ExecuteCommand.execute`); `function`, `return` and `execute` account for themselves.
/// Errors go to the source (which is silent inside functions, so nothing is shown).
fn run_entry(global: &mut Global, region: &mut Region, bound: Bound, entry: &Entry) {
    if entry.kind == EntryKind::Plain {
        increment_cost();
    }
    let outcome = bound.enter(|| {
        with_tail_mode(TailMode::default(), || {
            command::run_compiled(global, region, bound.id, &entry.parsed, entry.action)
        })
    });
    if let Err(failure) = outcome {
        bound.enter(|| feedback::report(region, bound.id, &entry.parsed.input, &failure));
    }
}
