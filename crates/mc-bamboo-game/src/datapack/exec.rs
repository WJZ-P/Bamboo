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

use mc_bamboo_command::ParsedCommand;
use mc_bamboo_protocol::text::Component;
use tracing::info;

use crate::{
    command::{
        self, CommandWorld, feedback,
        source::{self, Source},
    },
    datapack::library::{Entry, EntryKind, Function},
    global_port::GlobalPort,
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
    /// 输出换成了 `/debug function` 的追踪器（官方 `withSource(tracer)`）。
    ///
    /// The output is the `/debug function` tracer (vanilla `withSource(tracer)`).
    pub traced: bool,
    pub permission: Option<u8>,
    /// 是从函数里的一条命令绑来的，交给主控以后还认得出来。
    /// Bound from a command of a function, so the master can still tell after a hand-over.
    pub function: bool,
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
            traced: feedback::is_traced(),
            permission: source::bound_permission(id),
            function: in_function(),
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
            source::with_permission(self.id, self.permission, || {
                let outer = FUNCTION.replace(self.function);
                let result = feedback::with_output(self.silent, self.traced, f);
                FUNCTION.set(outer);
                result
            })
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

/// 追踪时一次函数调用要记的东西：函数名，以及要不要先单独打一行函数名（`/debug function`
/// 直接排的那几个）。
///
/// What a traced function call records: the function id, and whether the id is printed on
/// a line of its own first (the calls `/debug function` queues itself).
struct TracedCall {
    id: Box<str>,
    header: bool,
}

enum Task {
    /// 官方 `CallFunction`。没在追踪时 `trace` 是 `None`。
    ///
    /// Official `CallFunction`. `trace` is `None` unless tracing.
    Call {
        frame: Frame,
        body: Arc<[Entry]>,
        bound: Bound,
        on_return: Callback,
        return_parent: bool,
        trace: Option<Box<TracedCall>>,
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
    /// 给来源发一条成功反馈并通知 OP（`/debug function` 最后排的那个）。
    ///
    /// Send a success message to a source and inform operators (queued last by
    /// `/debug function`).
    Message {
        frame: Frame,
        to: Bound,
        message: Box<Component>,
    },
}

impl Task {
    fn frame(&self) -> Frame {
        match self {
            Self::Call { frame, .. }
            | Self::Body { frame, .. }
            | Self::Fallthrough { frame }
            | Self::Total { frame, .. }
            | Self::Message { frame, .. } => *frame,
        }
    }
}

struct Context {
    active: bool,
    direct: bool,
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
    /// 正在执行的那条函数命令（排队实现下才记）：排队的全局类命令靠它共享解析结果，
    /// 不用克隆。
    ///
    /// The function command being run (recorded under the queued port only): a queued
    /// global command shares its parse through this instead of cloning it.
    entry: Option<(Arc<[Entry]>, u32)>,
    /// 官方 `ExecutionContext.tracer`：`/debug function` 装上以后这个上下文里的命令都记下来。
    ///
    /// Official `ExecutionContext.tracer`: once `/debug function` installs it, every
    /// command of this context is recorded.
    tracer: Option<Box<super::trace::Tracer>>,
    /// 追踪时正在执行的那条函数命令（官方 `BuildContexts.commandInput`）。
    ///
    /// While tracing, the function command being run (official `BuildContexts.commandInput`).
    traced_input: String,
}

impl Context {
    const fn new() -> Self {
        Self {
            active: false,
            direct: false,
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
            entry: None,
            tracer: None,
            traced_input: String::new(),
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
        self.entry = None;
        // 官方 `ExecutionContext.close` → `Tracer.close`。
        // Official `ExecutionContext.close` → `Tracer.close`.
        if let Some(tracer) = self.tracer.take() {
            tracer.close();
            self.traced_input = String::new();
        }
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
    static MODE: Cell<TailMode> = const { Cell::new(TailMode { returning: false, wants_result: false, forked: false }) };
    static RESULT: Cell<TailResult> = const { Cell::new(TailResult::Plain) };
    static FUNCTION: Cell<bool> = const { Cell::new(false) };
    static PRIMARY: Cell<bool> = const { Cell::new(true) };
    static BATCH: Cell<Batch> = const { Cell::new(Batch::Off) };
}

/// 一批函数链（一刻的 `#load`、`#tick` 和计划事件）共用一次整份快照发布。
///
/// A batch of function chains (one tick's `#load`, `#tick` and scheduled events) shares
/// one full snapshot publish.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Batch {
    Off,
    Clean,
    Due,
}

/// 把 `f` 里的全部函数链当成一批：整份全局快照在这一批跑完以后发布一次（用户决定
/// 2026-11-28 第 3 条的「刻末一次性发布」），不再每条链末各发一次。这期间链和链之间靠
/// `Global::refresh_shared`（计分板 / 命令存储，只换引用）和别的全局类命令当场的整份发布
/// 保持可见，所以后面的函数读得到前面的写。
///
/// Treat every function chain inside `f` as one batch: the full global snapshot is
/// published once after the batch (user decision 2026-11-28, item 3: once at the end of
/// the tick) instead of once per chain. Meanwhile `Global::refresh_shared` (scoreboard /
/// command storage, references only) and the immediate full publish of other global
/// commands keep writes visible, so a later function reads what an earlier one wrote.
pub(crate) fn batch(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    f: impl FnOnce(&mut GlobalPort<'_>, &mut Region),
) {
    let outer = BATCH.with(|cell| cell.replace(Batch::Clean));
    f(port, region);
    let due = BATCH.with(|cell| cell.replace(outer)) == Batch::Due;
    if !due {
        return;
    }
    if outer != Batch::Off {
        // 嵌在另一批里：留给外面那一批发布。
        // Nested in another batch: leave the publish to the outer one.
        BATCH.with(|cell| cell.set(Batch::Due));
    } else if let GlobalPort::Direct(global) = port {
        global.publish(region);
    }
}

/// 这个岛是不是「主岛」（见 [`keeps_global`]）。只在多岛、岛自己跑函数时才会是假。
///
/// Whether this island is the primary one (see [`keeps_global`]). False only with several
/// islands running functions themselves.
pub(crate) fn as_island<T>(primary: bool, f: impl FnOnce() -> T) -> T {
    let before = PRIMARY.with(|cell| cell.replace(primary));
    let result = f();
    PRIMARY.with(|cell| cell.set(before));
    result
}

/// 排队实现下，这个来源的全局类命令要不要留下。多岛时每个岛都以服务器来源跑一遍 `#tick`。
/// 来源是从本岛选出的实体来的（它自己是实体，或者链按本岛的实体分过叉：
/// [`Source::island_bound`]）时，这些实体只在这个岛上，由这个岛留下；把各岛留下的加起来
/// 就是只有一个岛时的那些写。别的来源（链上没有按实体分叉）在每个岛上都一样，只留主岛
/// 那一份。
///
/// Under the queued port, whether a global command of this source is kept. With several
/// islands every island runs `#tick` as the server source. When the source comes from
/// entities selected on this island (it is an entity, or the chain forked over this
/// island's entities: [`Source::island_bound`]) those entities live on this island only
/// and this island keeps the command; the islands' kept writes add up to the writes of a
/// single island. Any other source (no fork over entities in the chain) is the same on
/// every island, so only the primary island keeps its commands.
pub(crate) fn keeps_global(region: &Region, id: PlayerId) -> bool {
    is_primary() || bound_here(region, id)
}

/// 见 [`as_island`]。 / See [`as_island`].
pub(crate) fn is_primary() -> bool {
    PRIMARY.with(Cell::get)
}

/// 这个来源是从本岛来的（见 [`keeps_global`]），别的岛不会有同一条命令。
///
/// Whether this source comes from this island (see [`keeps_global`]), so that no other island
/// has the same command.
pub(crate) fn bound_here(region: &Region, id: PlayerId) -> bool {
    let source = source::of(region, id);
    source.island_bound || source.entity.is_some()
}

/// 排队的全局类命令的解析结果：共享函数体里的那一条，或者 `run` 后面预解析的链尾。
///
/// The parse of a queued global command: the entry inside the shared function body, or
/// the pre-parsed tail after `run`.
#[derive(Clone)]
pub(crate) enum SharedCommand {
    Entry(Arc<[Entry]>, u32),
    Tail(Arc<ParsedCommand>),
}

impl SharedCommand {
    pub(crate) fn parsed(&self) -> &ParsedCommand {
        match self {
            Self::Entry(body, index) => &body[*index as usize].parsed,
            Self::Tail(parsed) => parsed,
        }
    }
}

/// 给一条要排队的命令找一份可以共享的解析结果：它是正在执行的函数命令本身，或者是那条
/// 命令 `run` 链上的某一层时只加引用计数；都不是（玩家直接敲的命令、执行期才解析的
/// 链尾）才克隆。
///
/// Find a shareable parse for a command about to be queued: when it is the function
/// command being run, or one layer down its `run` chain, only a reference count moves;
/// otherwise (a command typed by a player, a tail parsed at run time) it is cloned.
pub(crate) fn share(parsed: &ParsedCommand) -> SharedCommand {
    let found = context(|context| {
        let (body, index) = context.entry.as_ref()?;
        let top = &body.get(*index as usize)?.parsed;
        if std::ptr::eq(top, parsed) {
            return Some(SharedCommand::Entry(Arc::clone(body), *index));
        }
        let mut tail = top.run_parsed.as_ref();
        while let Some(layer) = tail {
            if std::ptr::eq(&**layer, parsed) {
                return Some(SharedCommand::Tail(Arc::clone(layer)));
            }
            tail = layer.run_parsed.as_ref();
        }
        None
    });
    found.unwrap_or_else(|| SharedCommand::Tail(Arc::new(parsed.clone())))
}

/// 正在执行的命令是不是函数里的一条。 / Whether the running command belongs to a function.
pub(crate) fn in_function() -> bool {
    FUNCTION.get() || context(|ctx| ctx.active && ctx.current.depth > 0)
}

/// 当前线程是否已经在执行外层命令队列。
/// Whether an outer command queue is already executing.
pub(crate) fn active() -> bool {
    context(|ctx| ctx.active)
}

pub(crate) fn direct() -> bool {
    context(|ctx| ctx.active && ctx.direct)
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
    /// 分叉后的失败不反馈。Forked failures do not report to the source.
    pub forked: bool,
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
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    queue: impl FnOnce(&mut GlobalPort<'_>, &mut CommandWorld<'_>) -> T,
) -> T {
    // 岛上跑的函数读不到权威的规则，读这一刻的快照（主控上两者相同）。
    // Functions on an island cannot read the authoritative rules, so the tick's snapshot
    // is read (the two are the same on the master).
    let limit = region
        .global
        .rules
        .int(mc_bamboo_data::gamerules::MAX_COMMAND_SEQUENCE_LENGTH)
        .max(1);
    let top = context(|context| {
        if context.active {
            return false;
        }
        context.active = true;
        context.direct = matches!(port, GlobalPort::Direct(_));
        context.quota = limit;
        context.limit = limit;
        true
    });
    if !top {
        return queue(port, region);
    }
    let _reset = Reset;
    let result = queue(port, region);
    drain(port, region, 0);
    // 函数链跑完：整份快照发布一次（用户决定 2026-11-28 第 3 条）；一刻的函数是一批
    // （[`batch`]），整批只发布一次。排队实现下没有权威副本可发布，改动交回时才落地。
    // The chain is done: publish the whole snapshot once (user decision 2026-11-28,
    // item 3); a tick's functions form one batch ([`batch`]) with a single publish. Under
    // the queued port there is nothing authoritative to publish; the changes land at
    // hand-back.
    if context(|context| context.publish_due) {
        if BATCH.with(Cell::get) != Batch::Off {
            // 在一批里：记下来，这一批跑完发布一次。
            // Inside a batch: note it and publish once after the batch.
            BATCH.with(|cell| cell.set(Batch::Due));
        } else if let GlobalPort::Direct(global) = port {
            global.publish(region);
        }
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

/// `execute … store … run function` 一个来源已经排好、还没跑的调用：官方
/// `FunctionCustomExecutor.runGuarded` 对每个来源先发反馈、读参数、实例化并把调用排进队列，
/// 所有来源都排完才轮到函数体。`slot` 收这次调用的返回值。
///
/// A call queued for one source of `execute … store … run function` that has not run yet:
/// vanilla `FunctionCustomExecutor.runGuarded` sends the feedback, reads the arguments,
/// instantiates and queues the call for every source before any body runs. `slot` receives
/// the call's return value.
pub(crate) struct StagedCall {
    tasks: Vec<Task>,
    slot: u32,
}

thread_local! {
    static STAGED: RefCell<Option<StagedCall>> = const { RefCell::new(None) };
}

/// 跑 `queue`，把它排进当前帧的任务拿出来留着，交给 [`take_staged`]。
///
/// Run `queue` and set aside the tasks it adds to the current frame for [`take_staged`].
pub(crate) fn stage<T>(slot: u32, queue: impl FnOnce() -> T) -> T {
    let mark = context(|context| context.pending.len());
    let result = queue();
    let tasks = context(|context| context.pending.split_off(mark.min(context.pending.len())));
    STAGED.with(|cell| *cell.borrow_mut() = Some(StagedCall { tasks, slot }));
    result
}

/// 链尾刚排好的调用；不是 `store … run function` 时是 `None`。
///
/// The call the tail just staged; `None` unless it was `store … run function`.
pub(crate) fn take_staged() -> Option<StagedCall> {
    STAGED.with(|cell| cell.borrow_mut().take())
}

/// 就地跑完一次排好的调用，再把返回值留给 `/execute ... store`（[`take_result`]）。
///
/// Run a staged call to completion in place, then leave its return value for
/// `/execute ... store` ([`take_result`]).
pub(crate) fn run_staged(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    call: StagedCall,
) {
    let StagedCall { tasks, slot } = call;
    run_in_place(port, region, None, |_, _| {
        context(|context| context.pending.extend(tasks));
    });
    publish_result(slot);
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
    id: &str,
    body: Arc<[Entry]>,
    bound: Bound,
    on_return: Callback,
    return_parent: bool,
) {
    context(|context| {
        let frame = context.current;
        // 只有追踪时才为函数名分配。 / The id is only allocated while tracing.
        let trace = context.tracer.as_ref().map(|_| {
            Box::new(TracedCall {
                id: id.into(),
                header: false,
            })
        });
        context.pending.push(Task::Call {
            frame,
            body,
            bound,
            on_return,
            return_parent,
            trace,
        });
    });
}

/// 这个上下文是不是已经在追踪（官方 `ExecutionControl.tracer() != null`）。
///
/// Whether this context is already traced (official `ExecutionControl.tracer() != null`).
pub(crate) fn tracing() -> bool {
    CONTEXT.with(|cell| {
        cell.try_borrow()
            .is_ok_and(|context| context.tracer.is_some())
    })
}

/// 给当前上下文装上追踪器（官方 `ExecutionControl.tracer(tracer)`）。
///
/// Install a tracer on the current context (official `ExecutionControl.tracer(tracer)`).
pub(crate) fn start_trace(tracer: super::trace::Tracer) {
    context(|context| context.tracer = Some(Box::new(tracer)));
}

/// `/debug function` 排的一次调用：`TraceCustomExecutor` 里那个先打函数名的 `CallFunction`，
/// 不返回父帧、回调为空。
///
/// One call queued by `/debug function`: the `CallFunction` inside `TraceCustomExecutor` that
/// prints the function id first, not returning the parent frame, with an empty callback.
pub(crate) fn queue_traced_call(id: &str, body: Arc<[Entry]>, bound: Bound) {
    context(|context| {
        let frame = context.current;
        context.pending.push(Task::Call {
            frame,
            body,
            bound,
            on_return: Callback::EMPTY,
            return_parent: false,
            trace: Some(Box::new(TracedCall {
                id: id.into(),
                header: true,
            })),
        });
    });
}

/// 在当前帧里排一条给 `to` 的成功反馈（通知 OP）。
///
/// Queue a success message to `to` (informing operators) in the current frame.
pub(crate) fn queue_message(to: Bound, message: Component) {
    context(|context| {
        let frame = context.current;
        context.pending.push(Task::Message {
            frame,
            to,
            message: Box::new(message),
        });
    });
}

/// 官方 `Tracer.sendSystemMessage`：来源的输出是追踪器时把消息记进去。没在追踪时返回假。
///
/// Vanilla `Tracer.sendSystemMessage`: record a message sent to a source whose output is
/// the tracer. Returns false when not tracing.
pub(crate) fn trace_message(message: &Component) -> bool {
    with_tracer(|tracer, _| tracer.system_message(message))
}

/// 官方 `TraceCallbacks.onError`（`CommandSourceStack.handleError` 先调它，分叉时也调）。
///
/// Official `TraceCallbacks.onError` (`CommandSourceStack.handleError` calls it first, even
/// when forked).
pub(crate) fn trace_error(message: &Component) {
    with_tracer(|tracer, _| tracer.on_error(message));
}

/// 官方 `ExecuteCommand.execute` 成功后的 `onReturn`：深度是当前帧的，命令是这一条函数命令。
///
/// The `onReturn` after a successful official `ExecuteCommand.execute`: the depth is the
/// current frame's and the command is this function command.
pub(crate) fn trace_return(result: i32) {
    with_tracer(|tracer, context| {
        tracer.on_return(context.0, context.1, result);
    });
}

/// 追踪时把追踪器、当前帧深度和当前命令交给 `f`。没在追踪（或上下文正被借着）时返回假。
///
/// While tracing, hand the tracer, the current frame depth and the current command to `f`.
/// Returns false when not tracing (or while the context is borrowed).
fn with_tracer(f: impl FnOnce(&mut super::trace::Tracer, (u32, &str))) -> bool {
    CONTEXT.with(|cell| {
        let Ok(mut context) = cell.try_borrow_mut() else {
            return false;
        };
        let context = &mut *context;
        let Some(tracer) = context.tracer.as_deref_mut() else {
            return false;
        };
        f(tracer, (context.current.depth, &context.traced_input));
        true
    })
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
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    isolated: Option<Callback>,
    queue: impl FnOnce(&mut GlobalPort<'_>, &mut CommandWorld<'_>),
) {
    let entered = context(|context| {
        if context.nesting >= MAX_NESTING {
            context.quota = 0;
            return None;
        }
        context.nesting += 1;
        Some((context.stack.len(), context.current, context.entry.clone()))
    });
    let Some((base, outer, entry)) = entered else {
        return;
    };
    // 这条命令之前排的任务本来就排在前面，先跑完。
    // Tasks this command queued earlier come first anyway, so run them now.
    drain(port, region, base);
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
    queue(port, region);
    drain(port, region, base);
    context(|context| {
        context.current = outer;
        context.entry = entry;
        context.nesting -= 1;
    });
}

/// 官方 `runCommandQueue`：把队列跑到只剩 `base` 个任务，或者配额用完。
///
/// Official `runCommandQueue`: run the queue down to `base` tasks or until the quota is
/// used up.
fn drain(port: &mut GlobalPort<'_>, region: &mut CommandWorld<'_>, base: usize) {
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
        run_task(port, region, task);
    }
}

fn run_task(port: &mut GlobalPort<'_>, region: &mut CommandWorld<'_>, task: Task) {
    match task {
        Task::Call {
            frame,
            body,
            bound,
            on_return,
            return_parent,
            trace,
        } => context(|context| {
            context.quota -= 1;
            // 官方 `CallFunction.execute`：调用方那一帧的深度。
            // Official `CallFunction.execute`: the depth of the caller's frame.
            if let (Some(trace), Some(tracer)) = (trace, context.tracer.as_deref_mut()) {
                if trace.header {
                    tracer.header(&trace.id);
                }
                tracer.on_call(frame.depth, &trace.id, body.len());
            }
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
            let queued = matches!(port, GlobalPort::Queued(_));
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
                // 官方 `BuildContexts.traceCommandStart`。
                // Official `BuildContexts.traceCommandStart`.
                if let Some(tracer) = context.tracer.as_deref_mut() {
                    let input = &body[index].parsed.input;
                    tracer.on_command(frame.depth, input);
                    context.traced_input.clone_from(input);
                }
                // 只有排队实现要共享解析结果；直接实现下省掉这次引用计数。
                // Only the queued port shares parses; the direct port skips the count.
                if queued {
                    context.entry = Some((Arc::clone(&body), index as u32));
                }
            });
            run_entry(port, region, bound, &body[index]);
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
        Task::Message {
            to,
            message,
            frame: _,
        } => to.enter(|| feedback::success(region, to.id, *message, true)),
    }
}

/// 执行函数里的一条命令。普通命令记一次开销（官方 `ExecuteCommand.execute`）；`function`、
/// `return`、`execute` 自己在里面记。出错时报给来源（函数里的来源是静默的，所以没有输出）。
///
/// Run one command of a function. A plain command costs one (official
/// `ExecuteCommand.execute`); `function`, `return` and `execute` account for themselves.
/// Errors go to the source (which is silent inside functions, so nothing is shown).
fn run_entry(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    bound: Bound,
    entry: &Entry,
) {
    if entry.kind == EntryKind::Plain {
        increment_cost();
    }
    // 排任务时的来源在哪个维度（`/execute in … run function`），就在哪个维度执行。
    // Run in the dimension the source was bound in (`/execute in … run function`).
    let dim = bound.source.dim.unwrap_or(region.current());
    let outcome = bound.enter(|| {
        with_tail_mode(TailMode::default(), || {
            region.with_dim(dim, |region| {
                if crate::structure_editor::defer_place(region, bound.id, &entry.parsed) {
                    return Ok(());
                }
                command::run_compiled(port, region, bound.id, &entry.parsed, entry.action)
            })
        })
    });
    match outcome {
        Err(failure) => {
            bound.enter(|| feedback::report(region, bound.id, &entry.parsed.input, &failure));
        }
        // 官方 `ExecuteCommand.execute` 成功后的 `onReturn`；没在追踪时不碰结果。
        // The `onReturn` after a successful official `ExecuteCommand.execute`; the result
        // is left alone unless tracing.
        Ok(()) if entry.kind == EntryKind::Plain && tracing() => {
            trace_return(feedback::take_result().unwrap_or(1));
        }
        Ok(()) => {}
    }
}
