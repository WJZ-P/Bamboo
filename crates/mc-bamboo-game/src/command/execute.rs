//! `/execute`：按官方 `ExecuteCommand` 改变执行上下文再执行链尾命令。
//!
//! `/execute`: change the execution context like official `ExecuteCommand`,
//! then run the chained command.

use std::borrow::Cow;

use mc_bamboo_command::{ChainStep, EntityAnchor, ParsedCommand, Value, wrap_degrees};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::{NbtPath, Tag};

mod relations;
use mc_bamboo_protocol::text::Component;

use crate::{
    command::{
        CommandWorld,
        command_world::{Dims, Sight},
        data_source::{self, Kind, Source},
        feedback::{self, CommandFail, fail, fail_with},
        function, predicate_view,
        select::{
            self, Target,
            picked::{self, Picked},
        },
        source, stopwatch,
    },
    datapack::{
        exec::{self, Bound, TailMode, TailResult},
        library::{self, EntryKind},
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// `/execute` 链上一步的最大体积（`ExecuteCommand.MAX_TEST_AREA`）。
const MAX_TEST_AREA: i64 = 32768;

/// `execute on` 的八种关系，顺序同官方 `createRelationOperations`。
///
/// The eight `execute on` relations, in the order of official `createRelationOperations`.
pub(crate) const RELATIONS: [&str; 8] = [
    "owner",
    "leasher",
    "target",
    "attacker",
    "vehicle",
    "controller",
    "origin",
    "passengers",
];

/// 一次执行上下文。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Context {
    source: PlayerId,
    position: Vec3,
    yaw: f32,
    pitch: f32,
    anchor: EntityAnchor,
    entity: Option<Target>,
    permission: u8,
    /// 见 [`source::Source::island_bound`]。
    ///
    /// See [`source::Source::island_bound`].
    bound: bool,
    /// 官方 `CommandSourceStack.getLevel()`：这个分支在哪个维度（`in`、`at` 会换）。
    ///
    /// Official `CommandSourceStack.getLevel()`: the dimension this branch is in (`in`
    /// and `at` change it).
    dim: mc_bamboo_core::DimId,
}

/// 一个条件算出来的东西。官方的条件分三种：只有真假的（`addConditional`）、
/// 数个数的（`createNumericConditionalHandler`）和 `blocks` 的「比对通过时的格数」。
/// 写在链中间时三种都只看 [`Verdict::holds`]，写在链尾时反馈各不相同。
///
/// What one condition evaluates to. Vanilla has three kinds: plain booleans
/// (`addConditional`), counts (`createNumericConditionalHandler`) and the matched block
/// count of `blocks`. Mid-chain all three reduce to [`Verdict::holds`]; as the tail of a
/// command each has its own feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Bool(bool),
    Count(i32),
    Region(Option<i32>),
}

impl Verdict {
    /// 链中间用的真假：数个数的是「大于零」，`blocks` 是「比对通过」。
    ///
    /// The mid-chain truth value: a count is "greater than zero", `blocks` is "matched".
    fn holds(self) -> bool {
        match self {
            Self::Bool(value) => value,
            Self::Count(count) => count > 0,
            Self::Region(count) => count.is_some(),
        }
    }

    /// 条件写在链尾、通过时命令的结果：数个数的 `if` 是个数（`blocks` 是比对通过的格数），
    /// 别的都是 1（官方 `addConditional` / `createNumericConditionalHandler`）。
    ///
    /// The command result of a passing condition at the tail: the count for a counting
    /// `if` (the matched block count for `blocks`), 1 otherwise (official
    /// `addConditional` / `createNumericConditionalHandler`).
    fn result(self, positive: bool) -> i32 {
        match (self, positive) {
            (Self::Count(count), true) | (Self::Region(Some(count)), true) => count,
            _ => 1,
        }
    }

    /// 条件写在链尾（后面没有 `run`）时的反馈：成功消息，或者要报的错误。
    ///
    /// The feedback when the condition ends the command (no `run`): the success
    /// message, or the error to report.
    fn tail(self, positive: bool) -> Result<Component, CommandFail> {
        let pass = || Component::translate("commands.execute.conditional.pass", []);
        let pass_count = |count: i32| {
            Component::translate("commands.execute.conditional.pass_count", [count.into()])
        };
        let failed = || fail("commands.execute.conditional.fail");
        let failed_count =
            |count: i32| fail_with("commands.execute.conditional.fail_count", [count.into()]);
        match (self, positive) {
            (Self::Bool(value), _) if value == positive => Ok(pass()),
            (Self::Bool(_), _) => Err(failed()),
            (Self::Count(count), true) if count > 0 => Ok(pass_count(count)),
            (Self::Count(_), true) => Err(failed()),
            (Self::Count(0), false) => Ok(pass()),
            (Self::Count(count), false) => Err(failed_count(count)),
            (Self::Region(Some(count)), true) => Ok(pass_count(count)),
            (Self::Region(None), true) => Err(failed()),
            (Self::Region(Some(count)), false) => Err(failed_count(count)),
            (Self::Region(None), false) => Ok(pass()),
        }
    }
}

/// 一个分支跑完链尾交给它的 `store` 回调的结果（官方 `CommandResultCallback.onResult`）。
///
/// What one branch hands its `store` callbacks after the tail (official
/// `CommandResultCallback.onResult`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Outcome {
    success: bool,
    result: i32,
    /// 这个分支是不是从本岛实体来的（[`source::Source::island_bound`]）：是的话写回全局
    /// 状态的 `store` 由这个岛留下。
    ///
    /// Whether this branch came from this island's entities
    /// ([`source::Source::island_bound`]): if so this island keeps a `store` into global
    /// state.
    bound: bool,
    /// 主控执行的编号和本岛是否已试算。
    /// The master execution token and whether the island previewed this result.
    pending: Option<feedback::Pending>,
}

thread_local! {
    /// 主控刚跑完的、带编号的那条 `Deferred` 的结果。同岛同刻的写按 `HeldKey` 连续落地，
    /// 它后面紧跟着同一个分支的 `Store`。
    ///
    /// The result of the tokened `Deferred` the master just ran. Writes of one island and
    /// tick land consecutively in `HeldKey` order, so the `Store` of the same branch
    /// follows right after it.
    static DEFERRED: std::cell::Cell<Option<(u64, bool, i32)>> =
        const { std::cell::Cell::new(None) };
}

/// 主控记下一条带编号的 `Deferred` 的真实结果。
///
/// The master records the real result of a tokened `Deferred`.
pub(crate) fn record_deferred(token: u64, success: bool, result: i32) {
    DEFERRED.with(|cell| cell.set(Some((token, success, result))));
}

impl Outcome {
    /// 命令由别的岛排给主控，这个岛不知道结果（[`feedback::mark_unknown`]）。
    /// Another island queued the command and this one never learns its result
    /// ([`feedback::mark_unknown`]).
    fn unknown(self) -> bool {
        self.pending.is_some_and(|pending| pending.token == 0)
    }

    /// 写回要用的结果：待定的换成主控记下的真实结果；还没有（岛自己重放排着的写时）就是
    /// `None`，这一次不写。
    ///
    /// The outcome to write back: a pending one is replaced by the real result the master
    /// recorded; `None` while there is none yet (an island replaying its held writes), and
    /// nothing is written then.
    fn resolved(self) -> Option<Self> {
        let Some(pending) = self.pending else {
            return Some(self);
        };
        let (recorded, success, result) = DEFERRED.with(std::cell::Cell::get)?;
        (recorded == pending.token).then_some(Self {
            success,
            result,
            pending: None,
            ..self
        })
    }
}

/// 一条绑到来源上的 `store`：官方 `storeValue` / `storeData` 用 `withCallback` 挂到来源上的
/// 回调。目标（计分项持有者、方块实体、实体）在走到 `store` 那一层时按当时的上下文解出来，
/// 之后每个分支跑完链尾命令都回调一次。
///
/// One `store` bound to a source: the callback official `storeValue` / `storeData` attach
/// with `withCallback`. Its targets (score holders, block entity, entity) are resolved in
/// the context of the `store` layer, and every branch calls it once after the tail runs.
#[derive(Debug, Clone)]
struct StoreBinding {
    /// `store result` 存返回值；`store success` 存「成功为 1，失败为 0」。
    ///
    /// `store result` stores the return value; `store success` stores 1 or 0.
    result: bool,
    target: StoreTarget,
    /// `store` 那一层在链上的下标和当时的上下文：排队实现下主控按它们重新解目标。
    ///
    /// The chain index of the `store` layer and its context: under the queued port the
    /// master resolves the target again from them.
    step: u32,
    context: Context,
    /// 排队实现下目标选择器选中的本岛实体，主控照用。
    /// Under the queued port, the island's entities the target selector found, for the master.
    picked: Picked,
}

#[derive(Debug, Clone)]
enum StoreTarget {
    /// `score <targets> <objective>`。`selected` 是持有者来自选择器（显示名跟着自动更新）。
    ///
    /// `score <targets> <objective>`. `selected` marks holders picked by a selector.
    Score {
        names: Vec<String>,
        selected: bool,
        objective: String,
    },
    /// 不写回世界，留给 [`run_for_result`]。 / Kept for [`run_for_result`] instead of the world.
    Report,
    /// `bossbar <id> value|max`。
    Bossbar { id: String, value: bool },
    /// `block|entity|storage <target> <path> <type> <scale>`。
    Data {
        source: Source,
        path: NbtPath,
        number: NumberKind,
        scale: f64,
    },
}

/// `store ... <type>` 的六种数值标签。
///
/// The six numeric tag types of `store ... <type>`.
#[derive(Debug, Clone, Copy)]
enum NumberKind {
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
}

impl NumberKind {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "byte" => Self::Byte,
            "short" => Self::Short,
            "int" => Self::Int,
            "long" => Self::Long,
            "float" => Self::Float,
            "double" => Self::Double,
            _ => return None,
        })
    }

    /// 官方构造器 `XTag.valueOf((x)(v * scale))`：Java 的 `(int)` / `(long)` 截断并夹到范围、
    /// NaN 是 0（和 Rust 的 `as` 一样）；`(short)` / `(byte)` 先到 `int` 再截掉高位。
    ///
    /// The official `XTag.valueOf((x)(v * scale))`: Java's `(int)` / `(long)` truncate and
    /// saturate with NaN as 0 (like Rust `as`); `(short)` / `(byte)` go through `int` and
    /// then drop the high bits.
    fn tag(self, value: i32, scale: f64) -> Tag {
        let scaled = f64::from(value) * scale;
        match self {
            Self::Byte => Tag::Byte((scaled as i32) as i8),
            Self::Short => Tag::Short((scaled as i32) as i16),
            Self::Int => Tag::Int(scaled as i32),
            Self::Long => Tag::Long(scaled as i64),
            Self::Float => Tag::Float(scaled as f32),
            Self::Double => Tag::Double(scaled),
        }
    }
}

/// 一个执行分支：上下文加上挂在它身上的 `store` 回调（外层先挂、先回调）。
///
/// One execution branch: its context and the `store` callbacks attached to it (outer
/// first, called first).
#[derive(Debug, Clone)]
struct Branch {
    context: Context,
    stores: Vec<StoreBinding>,
}

/// 执行一条 `/execute`。`ParsedCommand.chain` 是从外到内的各层重定向上下文。链本身在岛上
/// 跑（选择器、条件、位置都读岛和全局快照）；链尾的全局类命令和 `store` 的写回经 `port`。
///
/// Run one `/execute`. `ParsedCommand.chain` holds the redirect layers from the outside
/// in. The chain itself runs on the island (selectors, conditions and positions read the
/// island and the global snapshot); a global tail command and the `store` write-back go
/// through `port`.
pub(crate) fn execute_island(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    // 官方一条顶层命令一个 `ExecutionContext`：链上的 `if function` 和链尾的 `function`
    // 共用它的队列和配额。
    // Official: one `ExecutionContext` per top-level command; `if function` in the chain
    // and `function` at the tail share its queue and quota.
    exec::in_context(port, region, |port, region| {
        execute(port, region, source_id, parsed)
    })
}

/// 主控在交回时做一条排队的 `store` 写回（见 [`GlobalEffect::Store`]）：来源已经换成
/// `store` 那一层的上下文，按它重新解目标，再写这个分支的结果。函数里的来源是静默的，
/// 写不进去也不报。
///
/// The master performs one queued `store` write-back at hand-back (see
/// [`GlobalEffect::Store`]): the source is already the context of the `store` layer, so
/// the target is resolved again from it and the branch's outcome is written. Sources
/// inside functions are silent, so a failed write is not reported.
///
/// [`GlobalEffect::Store`]: crate::global_port::GlobalEffect::Store
pub(crate) fn apply_queued_store(
    global: &mut crate::global::Global,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    step: u32,
    outcome: Outcome,
    picked: &Picked,
) {
    let Some(store) = parsed.chain.get(step as usize) else {
        return;
    };
    let outcome = if global.is_shadow() {
        if outcome.pending.is_some_and(|pending| !pending.preview) {
            return;
        }
        outcome
    } else if let Some(actual) = outcome.resolved() {
        actual
    } else {
        return;
    };
    let context = starting_context(region, source_id);
    let port = GlobalPort::Direct(global);
    let binding = match region.with_dim(context.dim, |region| {
        picked::recall(picked, || bind_store(&port, region, parsed, store, context))
    }) {
        Ok(binding) => binding,
        Err(failure) => {
            feedback::report(region, source_id, &parsed.input, &failure);
            return;
        }
    };
    let GlobalPort::Direct(global) = port else {
        return;
    };
    region.with_dim(context.dim, |region| {
        apply_binding(global, region, &binding, outcome);
    });
}

fn execute(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    // 官方 `CommandResultCallback` 挂在本次执行的来源上；先丢掉上一条命令留下的返回值。
    // Official `CommandResultCallback` is attached to this execution's source; drop any
    // result left over from the previous command first.
    feedback::take_result();
    let branch = Branch {
        context: starting_context(region, source_id),
        stores: Vec::new(),
    };
    run_chain(port, region, source_id, parsed, branch, false)
}

fn starting_context(region: &CommandWorld<'_>, source_id: PlayerId) -> Context {
    let base = context_source(region, source_id);
    Context {
        source: source_id,
        position: base.position,
        yaw: base.yaw,
        pitch: base.pitch,
        anchor: base.anchor,
        entity: base.entity,
        permission: source::level(region, source_id),
        bound: base.island_bound || base.entity.is_some(),
        dim: base.dim.unwrap_or(region.current()),
    }
}

thread_local! {
    static REPORTED: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// 官方 `source.withCallback(…)`：跑完一条命令，把结果值交出来。有好几个分支时是最后一个的，
/// 没做成、函数没有 `/return` 都是 0。
///
/// Official `source.withCallback(..)`: run a command and hand back its result value: that of the
/// last branch when there are several, zero when it failed or its function did not `/return`.
pub(crate) fn run_for_result(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    action: Option<super::Action>,
) -> Result<i32, CommandFail> {
    exec::in_context(port, region, |port, region| {
        exec::take_result();
        feedback::take_result();
        if is_execute(parsed) {
            REPORTED.set(0);
            let context = starting_context(region, id);
            let report = StoreBinding {
                result: true,
                target: StoreTarget::Report,
                step: 0,
                context,
                picked: Picked::default(),
            };
            let branch = Branch {
                context,
                stores: vec![report],
            };
            run_chain(port, region, id, parsed, branch, false)?;
            return Ok(REPORTED.get());
        }
        let mode = TailMode {
            wants_result: true,
            ..TailMode::default()
        };
        exec::with_tail_mode(mode, || {
            crate::command::run_compiled(port, region, id, parsed, action)
        })?;
        if let Some(call) = exec::take_staged() {
            exec::run_staged(port, region, call);
        }
        Ok(match exec::take_result() {
            TailResult::Plain => feedback::take_result().unwrap_or(1),
            TailResult::Void => 0,
            TailResult::Returned(_, value) => value,
        })
    })
}

/// 从一个分支出发跑完一条链。`run execute ...` 在官方是重定向回命令树根、接着同一条链，
/// 所以内层从外层的分支（上下文、已挂的 `store`、是否已分叉）接着跑，而不是另起一条命令。
///
/// Run a chain from one branch. Official `run` redirects to the tree root and continues
/// the same chain, so a nested `run execute ...` carries on from the outer branch (its
/// context, attached `store` callbacks and forked state) instead of starting afresh.
fn run_chain(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    start: Branch,
    forked: bool,
) -> Result<(), CommandFail> {
    let mut branches = Cow::Borrowed(std::slice::from_ref(&start));
    let run_line = parsed.run_command.as_deref();
    let command_text = parsed.input.as_str();
    let end = parsed
        .chain
        .iter()
        .position(|step| step.kind == "run")
        .unwrap_or(parsed.chain.len());
    let steps = &parsed.chain[..end];
    // 条件写在链尾、后面没有 `run`：官方走条件节点自己的 `executes`，对每个来源报一次。
    // A condition at the tail with no `run`: vanilla runs the node's own `executes`,
    // once per source.
    let tail = if run_line.is_none() {
        steps
            .iter()
            .rev()
            .find(|step| is_layer_head(parsed, step))
            .filter(|step| matches!(step.kind.as_str(), "if" | "unless"))
    } else {
        None
    };
    // 官方 `ChainModifiers.isForked`：链上出现过分叉节点以后，后面的错误都不再报给来源，
    // 出错的那个来源只是被丢掉（`CommandSourceStack.handleError` 的 `forked`）。
    // Official `ChainModifiers.isForked`: once a fork node has appeared in the chain, later
    // errors are no longer reported and the failing source is simply dropped (the
    // `forked` flag of `CommandSourceStack.handleError`).
    let mut forked = forked;
    // 官方 `ChainModifiers.isReturn`：这条链在 `return run` 后面。
    // Official `ChainModifiers.isReturn`: this chain follows `return run`.
    let returning = exec::tail_mode().returning;
    let fork_limit = region
        .global
        .rules
        .int(mc_bamboo_data::gamerules::MAX_COMMAND_FORKS);
    for step in steps {
        if tail.is_some_and(|tail| std::ptr::eq(tail, step)) {
            // 官方 `BuildContexts.execute`：`return run` 后面的普通 `executes` 只对第一个来源
            // 执行，它的结果（失败时是 0）就是当前帧的返回值。
            // Official `BuildContexts.execute`: after `return run` a plain `executes` runs
            // for the first source only and its result (0 on failure) is the frame's
            // return value.
            // 每个分支各回调一次挂着的 `store`（官方 `ContextChain.runExecutable`）：成功是
            // `(true, 结果)`，失败是 `onFailure`，也就是 `(false, 0)`。
            // Every branch calls its attached `store` callbacks once (official
            // `ContextChain.runExecutable`): `(true, result)` on success, `onFailure`, that
            // is `(false, 0)`, on failure.
            let count = if returning { 1 } else { branches.len() };
            let wants_result = exec::tail_mode().wants_result;
            for branch in branches.iter().take(count) {
                let value = region.with_dim(branch.context.dim, |region| {
                    report_tail(region, parsed, step, branch.context, forked)
                });
                let outcome = Outcome {
                    success: value.is_some(),
                    result: value.unwrap_or(0),
                    bound: branch.context.bound,
                    pending: None,
                };
                for store in &branch.stores {
                    deliver_store(port, region, source_id, parsed, store, outcome);
                }
                if wants_result {
                    exec::set_result(TailResult::Returned(outcome.success, outcome.result));
                }
                if returning {
                    exec::frame_return(region, outcome.success, outcome.result);
                }
            }
            return Ok(());
        }
        // 一层里第二个及以后的字面量（`if` 后面的 `biome`、`on` 后面的关系名、`store` 后面的
        // 目标）只是这一步的参数，由这一层的第一个字面量处理。
        // Later literals in a layer (`biome` after `if`, the relation after `on`, the
        // target after `store`) are arguments of the step, handled by the layer's first
        // literal.
        if !is_layer_head(parsed, step) {
            continue;
        }
        if step.kind == "store" {
            // 官方 `BuildContexts.execute`：每个带修饰符的重定向记一次开销，`store` 也是。
            // Official `BuildContexts.execute`: every redirect with a modifier costs one,
            // `store` included.
            exec::increment_cost();
            // `store` 是普通重定向：每个来源挂上自己的回调，目标按这个来源解。
            // `store` is a plain redirect: each source gets its own callback, with targets
            // resolved against that source.
            let mut next = Vec::new();
            for mut branch in branches.into_owned() {
                match region.with_dim(branch.context.dim, |region| {
                    bind_store(port, region, parsed, step, branch.context)
                }) {
                    Ok(binding) => {
                        branch.stores.push(binding);
                        next.push(branch);
                    }
                    Err(failure) if forked => exec::trace_error(&failure.message),
                    Err(failure) => return Err(failure),
                }
            }
            branches = Cow::Owned(next);
            continue;
        }
        forked |= is_fork(parsed, step);
        if matches!(step.kind.as_str(), "if" | "unless")
            && layer_branch(parsed, step) == Some("function")
        {
            // 自定义修饰符：不在这里记开销，函数调用自己记。
            // A custom modifier: no cost here, the function calls count themselves.
            // 没有函数可跑（函数不存在、标签为空）：官方什么都不排，这条链到此为止。
            // No function to run (missing function, empty tag): the official code queues
            // nothing and the chain ends here.
            let Some(kept) = function_condition(port, region, parsed, step, branches.into_owned())
            else {
                return Ok(());
            };
            branches = Cow::Owned(kept);
            if branches.is_empty() {
                // 官方的 `Continuation` 拿着空的来源表：`return run` 后面排 `FallthroughTask`。
                // The official `Continuation` holds no sources: after `return run` it
                // queues a `FallthroughTask`.
                if returning {
                    exec::frame_return(region, false, 0);
                    exec::discard_frame();
                }
                return Ok(());
            }
            continue;
        }
        exec::increment_cost();
        // 单来源的普通条件只能保留或丢弃这一条来源。分叉上限为 1 时仍走通用检查。
        // A condition only keeps or discards a single source. Leave a limit of
        // one to the general fork check.
        if fork_limit > 1
            && matches!(step.kind.as_str(), "if" | "unless")
            && let [branch] = branches.as_ref()
        {
            let context = branch.context;
            if region
                .with_dim(context.dim, |region| {
                    condition_holds(region, parsed, step, context)
                })
                .unwrap_or(false)
            {
                continue;
            }
            branches = Cow::Borrowed(&[]);
        }
        let mut next = Vec::new();
        for branch in branches.iter() {
            match region.with_dim(branch.context.dim, |region| {
                apply_step(region, parsed, step, branch.context, command_text)
            }) {
                Ok(Some(contexts)) => {
                    // 官方 `BuildContexts.execute`：来源数到了 `max_command_forks` 整条链作废，
                    // 错误报给最初的来源（分叉模式下不报）。
                    // Official `BuildContexts.execute`: reaching `max_command_forks` voids
                    // the chain and reports to the original source (not in forked mode).
                    if (next.len() + contexts.len()) as i64 >= i64::from(fork_limit) {
                        if forked {
                            return Ok(());
                        }
                        return Err(fail_with("command.forkLimit", [fork_limit.into()]));
                    }
                    next.extend(contexts.into_iter().map(|context| Branch {
                        context,
                        stores: branch.stores.clone(),
                    }));
                }
                Ok(None) => {}
                // 官方 `BuildContexts.execute`：分叉模式下出错的来源被丢掉，其余来源继续。
                // Official `BuildContexts.execute`: in forked mode a failing source is
                // dropped and the others carry on.
                Err(failure) if forked => exec::trace_error(&failure.message),
                Err(failure) => return Err(failure),
            }
        }
        branches = Cow::Owned(next);
        if branches.is_empty() {
            // 官方 `command.execute.conditions.not_met`：条件失败不执行链尾命令。
            // Bamboo 的 `send_command_feedback` 关着时不发系统消息。
            // 官方 `BuildContexts.execute`：`return run` 后面的链没有来源剩下时排一个
            // `FallthroughTask`，当前帧返回失败。
            // Official `BuildContexts.execute`: when a chain after `return run` has no
            // source left it queues a `FallthroughTask` and the frame returns failure.
            if returning {
                exec::frame_return(region, false, 0);
                exec::discard_frame();
            }
            return Ok(());
        }
    }
    let Some(line) = run_line else {
        return Err(fail("command.unknown.command"));
    };
    // 链尾在解析这一行时已经解析好；只有它单独解析不了时才在这里按原文再试一次。
    // The tail was parsed together with the line; the text is parsed here only when the
    // tail did not parse on its own.
    let reparsed;
    let tail: &ParsedCommand = match &parsed.run_parsed {
        Some(tail) => tail,
        None => match super::region_commands(region).graph.parse(
            line,
            branches
                .first()
                .ok_or_else(|| fail("command.failed"))?
                .context
                .permission,
        ) {
            Ok(tail) => {
                reparsed = tail;
                &reparsed
            }
            Err(failure) => {
                let failure = feedback::fail_parse(line, &failure.error, failure.cursor);
                for _ in branches.iter() {
                    feedback::report(region, source_id, line, &failure);
                }
                return Ok(());
            }
        },
    };
    let custom = library::kind_of(tail) == EntryKind::Custom;
    // 链尾自己选到了实体（`data get entity @e[tag=boss,limit=1]`）：结果只有这个岛知道，由它写回。
    // The tail itself selected entities (`data get entity @e[tag=boss,limit=1]`): only this
    // island knows the result, so it writes it back.
    let own_tail = matches!(port, GlobalPort::Queued(_)) && picked::picks_entities(tail);
    let mode = TailMode {
        forked,
        returning,
        wants_result: branches.iter().any(|branch| !branch.stores.is_empty()),
    };
    // 官方 `BuildContexts.execute`：`return run` 后面的普通命令只对第一个来源执行，它的
    // 结果就是当前帧的返回值；`function` / `return` 这些自定义执行器对每个来源都执行。
    // Official `BuildContexts.execute`: after `return run` a plain command runs for the
    // first source only and its result is the frame's return value; custom executors
    // such as `function` / `return` run for every source.
    let count = if returning && !custom {
        1
    } else {
        branches.len()
    };
    // `store … run function` 每个来源先排好调用，全部来源排完再依次跑（官方
    // `FunctionCustomExecutor.runGuarded` 只排队）。
    // `store … run function` stages the call for every source first and runs them in order
    // afterwards (vanilla `FunctionCustomExecutor.runGuarded` only queues).
    let mut staged = Vec::new();
    for branch in branches.iter().take(count) {
        let context = branch.context;
        if is_execute(tail) {
            // 内层接着这条链跑，由内层每个分支各自回调这里挂着的 `store`；内层一个分支
            // 都没有就不回调（官方 `BuildContexts.execute` 的空来源）。非分叉时的错误报给来源。
            // The inner chain carries on from this branch and each inner branch calls
            // the attached `store` callbacks; no inner branch means no call (empty
            // sources in official `BuildContexts.execute`). Non-forked errors are reported.
            let nested = exec::with_tail_mode(mode, || {
                run_chain(port, region, source_id, tail, branch.clone(), forked)
            });
            if let Err(failure) = nested {
                feedback::report(region, context.source, line, &failure);
            }
            continue;
        }
        let overridden = base_source(region, context);
        if !custom {
            exec::increment_cost();
        }
        exec::take_result();
        feedback::take_result();
        feedback::take_pending();
        let ran = source::with_override(context.source, overridden, || {
            exec::with_tail_mode(mode, || {
                // 岛线程上碰到没有借到的维度：整条链尾交给主控（交回时落地，晚 ≤ 1 刻）。
                // A dimension the island thread did not get: hand the whole tail to the
                // master (it lands at hand-back, at most one tick late).
                if matches!(port, GlobalPort::Queued(_)) && !region.has(context.dim) {
                    return Some(defer_across(port, region, context.source, tail));
                }
                region.with_dim(context.dim, |region| {
                    run_action(port, region, branch, line, tail, forked)
                })
            })
        });
        let Some(ran) = ran else { continue };
        if let Some(call) = exec::take_staged() {
            staged.push((branch, call));
            continue;
        }
        // 官方 `ContextChain.runExecutable`：成功时 `onCommandComplete(true, result)`，
        // 抛错时 `onCommandComplete(false, 0)`，每个分支各回调一次。命令没给出真实返回值时
        // 按 1 算。
        // Official `ContextChain.runExecutable`: `onCommandComplete(true, result)` on
        // success and `(false, 0)` on an exception, once per branch. A command without an
        // explicit return value counts as 1.
        let (success, result) = match exec::take_result() {
            TailResult::Plain if ran => (true, feedback::take_result().unwrap_or(1)),
            TailResult::Plain => (false, 0),
            // 函数没有执行 `/return`：官方不调用回调，`store` 什么都不写。
            // The function ran no `/return`: the official callback is never called and
            // `store` writes nothing.
            TailResult::Void => continue,
            TailResult::Returned(success, value) => (success, value),
        };
        // 官方 `ExecuteCommand.execute` 成功后的 `onReturn`；自定义执行器没有这一步。
        // The `onReturn` after a successful official `ExecuteCommand.execute`; custom
        // executors have no such step.
        if success && !custom {
            exec::trace_return(result);
        }
        let outcome = Outcome {
            success,
            result,
            bound: context.bound || success && own_tail,
            pending: feedback::take_pending(),
        };
        for store in &branch.stores {
            deliver_store(port, region, source_id, parsed, store, outcome);
        }
        if returning && !custom {
            exec::frame_return(region, success, result);
        }
    }
    for (branch, call) in staged {
        exec::take_result();
        feedback::take_pending();
        exec::run_staged(port, region, call);
        // 函数没有执行 `/return`：官方不调用回调，`store` 什么都不写。
        // The function ran no `/return`: the official callback is never called and
        // `store` writes nothing.
        let TailResult::Returned(success, result) = exec::take_result() else {
            continue;
        };
        let outcome = Outcome {
            success,
            result,
            bound: branch.context.bound || success && own_tail,
            pending: feedback::take_pending(),
        };
        for store in &branch.stores {
            deliver_store(port, region, source_id, parsed, store, outcome);
        }
    }
    Ok(())
}

/// 岛线程上的链尾要去一个这里没有的维度（多维度设计稿 3.4「函数里的跨维度命令」）：连同
/// 当前的来源（含维度）排给主控，主控交回时在借了各个维度的世界上执行。返回值和别的只排队
/// 的命令一样待定，挂着 `store` 时记下编号。算执行成功。
///
/// A tail on an island thread heads for a dimension the island does not have (dimension
/// design 3.4, "cross-dimension commands in functions"): queue it with the current source
/// (dimension included) for the master, which runs it at hand-back on a world lending
/// every dimension. Like other queued commands its result is pending, with a token when a
/// `store` waits. Counts as success.
fn defer_across(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> bool {
    let GlobalPort::Queued(queue) = port else {
        return false;
    };
    if exec::keeps_global(region, source_id) {
        let token = exec::tail_mode()
            .wants_result
            .then(|| feedback::mark_pending(false));
        queue.push(crate::global_port::GlobalEffect::Deferred {
            bound: Bound::current(region, source_id),
            command: exec::share(parsed),
            action: crate::command::run_resolved,
            receiver: crate::command_block::QueuedOutput::bind(region, source_id, false),
            picked: Picked::default(),
            token,
        });
    } else if exec::tail_mode().wants_result {
        feedback::mark_unknown();
    }
    true
}

/// `run` 后面是不是又一条 `/execute`。
///
/// Whether the command after `run` is another `/execute`.
fn is_execute(tail: &ParsedCommand) -> bool {
    tail.input.split_whitespace().next() == Some("execute")
}

/// 官方 `ExecuteCommand.scheduleFunctionConditionsAndTest`：对每个来源把函数跑完，按返回值
/// 留下或者丢掉这个来源。官方把这些调用排进队列再继续这条链；这里就地跑完（设计稿
/// 第 4 节）。`if function` 是分叉节点，所以这里的错误都不报。
///
/// Official `ExecuteCommand.scheduleFunctionConditionsAndTest`: run the functions for
/// every source and keep or drop the source by the return value. The official code
/// queues the calls and continues the chain later; this runs them in place (design
/// section 4). `if function` is a fork node, so errors here are never reported.
fn function_condition(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    branches: Vec<Branch>,
) -> Option<Vec<Branch>> {
    let positive = step.kind == "if";
    let Some(Ok(named)) = parsed
        .step_value(step, "name")
        .and_then(Value::as_str)
        .map(|name| function::named(region, name))
    else {
        return None;
    };
    // 官方在实例化失败的那个函数处停下，前面已经实例化的照样跑。
    // The official code stops at the function that fails to instantiate and still runs
    // the ones before it.
    let bodies: Vec<_> = named
        .functions
        .iter()
        .map_while(|function| Some((&function.id, function.instantiate(None).ok()?)))
        .collect();
    if named.functions.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    for branch in branches {
        let context = branch.context;
        let bound = Bound {
            id: context.source,
            source: base_source(region, context),
            silent: true,
            traced: feedback::is_traced(),
            permission: source::bound_permission(context.source),
            function: false,
        };
        let (callback, slot) = exec::slot();
        exec::run_in_place(port, region, Some(callback), |_, _| {
            for (id, body) in &bodies {
                exec::queue_call(
                    id,
                    std::sync::Arc::clone(body),
                    bound,
                    exec::frame_callback(),
                    true,
                );
            }
            exec::queue_fallthrough();
        });
        // 没有结果（配额用完）时这个来源不留下。
        // Without a result (the quota ran out) the source is not kept.
        let passes = exec::slot_value(slot).is_some_and(|(_, value)| (value != 0) == positive);
        if passes {
            kept.push(branch);
        }
    }
    Some(kept)
}

/// 这一步是不是它那一层的第一个字面量。
///
/// Whether this step is the first literal of its layer.
fn is_layer_head(parsed: &ParsedCommand, step: &ChainStep) -> bool {
    parsed
        .chain
        .iter()
        .find(|other| other.level == step.level)
        .is_some_and(|head| std::ptr::eq(head, step))
}

/// 一层里第二个字面量：`if biome` 的 `biome`、`on vehicle` 的 `vehicle`。
///
/// The second literal of a layer: `biome` in `if biome`, `vehicle` in `on vehicle`.
fn layer_branch<'a>(parsed: &'a ParsedCommand, step: &ChainStep) -> Option<&'a str> {
    parsed
        .chain
        .iter()
        .filter(|other| other.level == step.level)
        .map(|other| other.kind.as_str())
        .nth(1)
}

/// 官方条件节点的 `executes`：通过发成功反馈，否则把错误报给来源。
///
/// The `executes` of an official condition node: success feedback when it passes,
/// otherwise the error is reported to the source.
///
/// 返回命令的结果：通过时 `Some(1 或个数)`，失败（含出错）时 `None`。
///
/// Returns the command's result: `Some(1 or the count)` when it passes, `None` when it
/// fails (errors included).
fn report_tail(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
    forked: bool,
) -> Option<i32> {
    let positive = step.kind == "if";
    let outcome = evaluate(region, parsed, step, context)
        .and_then(|verdict| Ok((verdict.tail(positive)?, verdict.result(positive))));
    let overridden = base_source(region, context);
    source::with_override(context.source, overridden, || match outcome {
        Ok((message, value)) => {
            feedback::success(region, context.source, message, false);
            exec::trace_return(value);
            Some(value)
        }
        Err(failure) => {
            if forked {
                exec::trace_error(&failure.message);
            } else {
                feedback::report(region, context.source, &parsed.input, &failure);
            }
            None
        }
    })
}

/// 这一步在官方树里是不是 `fork` 节点：`as`、`at`、所有 `if` / `unless`、`on`、
/// `positioned as`、`rotated as`、`facing entity`。其余（`positioned <pos>`、`rotated <rot>`、
/// `facing <pos>`、`align`、`anchored`、`in`、`summon`、`store`）是普通重定向。
///
/// Whether this step is a `fork` node in the official tree: `as`, `at`, every `if` /
/// `unless`, `on`, `positioned as`, `rotated as` and `facing entity`. The rest are
/// plain redirects.
fn is_fork(parsed: &ParsedCommand, step: &ChainStep) -> bool {
    match step.kind.as_str() {
        "as" | "at" | "if" | "unless" | "on" => true,
        "positioned" | "rotated" => layer_branch(parsed, step) == Some("as"),
        "facing" => layer_branch(parsed, step) == Some("entity"),
        _ => false,
    }
}

/// 等待落点时保留已解析的写回目标，不重复执行链上的选择器和副作用。
/// Retain resolved stores without replaying selectors or side effects on the chain.
pub(crate) struct SpreadCallbacks {
    stores: Vec<StoreBinding>,
    pub(crate) forked: bool,
}
impl SpreadCallbacks {
    pub(crate) fn finish(
        &self,
        global: &mut crate::global::Global,
        world: &mut CommandWorld<'_>,
        result: Option<i32>,
    ) {
        let outcome = Outcome {
            success: result.is_some(),
            result: result.unwrap_or(0),
            bound: true,
            pending: None,
        };
        for store in &self.stores {
            world.with_dim(store.context.dim, |world| {
                apply_binding(global, world, store, outcome)
            });
        }
    }
}

/// 链尾命令通过共用的动作表执行；来源由 `source::with_override` 换成当前上下文。
/// 返回分支是否成功；等待区块时，回调随分支一起延后。
/// Return branch success, deferring callbacks with branches waiting for chunks.
fn run_action(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    branch: &Branch,
    line: &str,
    parsed: &ParsedCommand,
    forked: bool,
) -> Option<bool> {
    let context = branch.context;
    let leaf = parsed.chain.is_empty();
    let action = super::region_commands(region)
        .actions
        .get(parsed.action)
        .and_then(|action| *action);
    // 全局类的链尾：直接实现下当场执行（只动计分板 / 命令存储的换引用，别的整份发布），
    // 排队实现下连同当前上下文一起交回主控。
    // A global tail runs at once under the direct port (scoreboard / storage writes swap
    // references, anything else publishes in full); the queued port hands it to the master
    // together with this context.
    let outcome = if matches!(action, Some(super::Action::Spread)) {
        super::settle::settle(region, parsed, action);
        match super::spread::start(region, context.source, parsed, || {
            Some(SpreadCallbacks {
                stores: branch.stores.clone(),
                forked,
            })
        }) {
            Ok(false) => return None,
            other => other.map(|_| ()),
        }
    } else {
        crate::command::run_compiled(port, region, context.source, parsed, action)
    };
    if let Err(failure) = outcome {
        // 官方 `ExecuteCommand.execute`：`sender.handleError(e, modifiers.isForked(), ...)`。
        // Official `ExecuteCommand.execute`: `sender.handleError(e, modifiers.isForked(), ...)`.
        if forked {
            exec::trace_error(&failure.message);
        } else {
            feedback::report(region, context.source, line, &failure);
        }
        Some(false)
    } else {
        if leaf {
            crate::base_command_block::branch_succeeded(region, context.source);
        }
        Some(true)
    }
}

/// 执行链上的一步；`None` 表示这一分支被条件挡掉。
fn apply_step(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
    _command_text: &str,
) -> Result<Option<Vec<Context>>, CommandFail> {
    let value = |name: &str| parsed.step_value(step, name);
    match step.kind.as_str() {
        "as" => {
            let selector = value("targets")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let targets = selection(region, context, selector)?;
            Ok(Some(
                targets
                    .into_iter()
                    .map(|entity| Context {
                        entity: Some(entity),
                        bound: true,
                        ..context
                    })
                    .collect(),
            ))
        }
        "at" | "positioned" | "rotated" if value("targets").is_some() => {
            let selector = value("targets")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let targets = selection(region, context, selector)?;
            let mut out = Vec::new();
            for target in targets {
                if let Some(pose) = target_pose(region, target) {
                    let mut changed = Context {
                        bound: true,
                        ..context
                    };
                    if step.kind != "rotated" {
                        changed.position = pose.0;
                    }
                    if step.kind != "positioned" {
                        changed.yaw = pose.1;
                        changed.pitch = pose.2;
                    }
                    // 官方 `at` 是 `withLevel(实体所在的维度).withPosition(...).withRotation(...)`；
                    // `positioned as`、`rotated as` 不换维度。
                    // Official `at` is `withLevel(the entity's level).withPosition(...)
                    // .withRotation(...)`; `positioned as` and `rotated as` keep the level.
                    if step.kind == "at" {
                        changed.dim = region.dim_of(target).unwrap_or(context.dim);
                    }
                    out.push(changed);
                }
            }
            Ok(Some(out))
        }
        // 官方 `positioned over`：把 Y 换成该高度图在 (`floor(x)`, `floor(z)`) 的高度，
        // 区块没加载报 `argument.pos.unloaded`。
        // Official `positioned over`: replace Y with the heightmap height at
        // (`floor(x)`, `floor(z)`); an unloaded chunk reports `argument.pos.unloaded`.
        "positioned" if value("heightmap").is_some() => {
            let heightmap = value("heightmap")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let pos = BlockPos::containing(context.position);
            let ground = region.ground(context.dim, pos);
            if !ground.chunks.is_loaded(pos.chunk()) {
                return Err(fail("argument.pos.unloaded"));
            }
            let kind = mc_bamboo_data::heightmaps::TYPES
                .iter()
                .find(|kind| kind.name.eq_ignore_ascii_case(heightmap))
                .and_then(mc_bamboo_world::chunk::HeightmapKind::of_type)
                .ok_or_else(|| fail("command.failed"))?;
            let height = if super::blocks::outside_horizontal_bounds(pos) {
                crate::spawn_landing::search_from(region).level_flags().1 + 1
            } else {
                ground
                    .chunks
                    .column_height(kind, pos.x, pos.z)
                    .ok_or_else(|| fail("argument.pos.unloaded"))?
            };
            let mut changed = context;
            changed.position.y = f64::from(height);
            Ok(Some(vec![changed]))
        }
        "positioned" => {
            let coords = value("pos")
                .and_then(Value::as_vec3)
                .ok_or_else(|| fail("command.failed"))?;
            let mut changed = context;
            changed.position = source::position(coords, base_source(region, context));
            changed.anchor = EntityAnchor::Feet;
            Ok(Some(vec![changed]))
        }
        "rotated" => {
            let rotation = value("rot")
                .and_then(Value::as_rotation)
                .ok_or_else(|| fail("command.failed"))?;
            let (yaw, pitch) = rotation.resolve(context.yaw, context.pitch);
            Ok(Some(vec![Context {
                yaw: wrap_degrees(yaw),
                pitch: pitch.clamp(-90.0, 90.0),
                ..context
            }]))
        }
        "facing" => {
            let from = base_source(region, context).anchor_position();
            if let Some(coords) = value("pos").and_then(Value::as_vec3) {
                let to = source::position(coords, base_source(region, context));
                let (yaw, pitch) = look_angles(from, to);
                return Ok(Some(vec![Context {
                    yaw,
                    pitch,
                    ..context
                }]));
            }
            let selector = step
                .arguments
                .iter()
                .find(|(name, _)| name == "targets")
                .and_then(|(_, value)| Value::as_entity(value))
                .ok_or_else(|| fail("command.failed"))?;
            let anchor = step
                .arguments
                .iter()
                .find(|(name, _)| name == "anchor")
                .and_then(|(_, value)| Value::as_entity_anchor(value))
                .unwrap_or(context.anchor);
            // 官方 `facing entity` 是 `fork`：每个目标一个上下文。
            // Official `facing entity` is a `fork`: one context per target.
            let targets = selection(region, context, selector)?;
            Ok(Some(
                targets
                    .into_iter()
                    .map(|target| {
                        let (mut to, ..) = target_pose(region, target).unwrap_or_default();
                        if anchor == EntityAnchor::Eyes {
                            to.y += eye_height(region, target);
                        }
                        let (yaw, pitch) = look_angles(from, to);
                        Context {
                            yaw,
                            pitch,
                            bound: true,
                            ..context
                        }
                    })
                    .collect(),
            ))
        }
        "align" => {
            let axes = value("axes")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let mut changed = context;
            for axis in axes.chars() {
                let coordinate = match axis {
                    'x' => &mut changed.position.x,
                    'y' => &mut changed.position.y,
                    _ => &mut changed.position.z,
                };
                *coordinate = coordinate.floor();
            }
            Ok(Some(vec![changed]))
        }
        "anchored" => {
            let anchor = value("anchor")
                .and_then(Value::as_entity_anchor)
                .ok_or_else(|| fail("command.failed"))?;
            Ok(Some(vec![Context { anchor, ..context }]))
        }
        // 官方 `CommandSourceStack.withLevel`：换到那个维度，位置的 x、z 乘
        // `DimensionType.getTeleportationScale(旧, 新)`（旧维度的缩放 ÷ 新维度的）。
        // Official `CommandSourceStack.withLevel`: switch to that dimension and
        // scale x and z by `DimensionType.getTeleportationScale(old, new)`.
        "in" => {
            let dimension = value("dimension")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let Some(target) = mc_bamboo_core::DimId::from_key(dimension) else {
                return Err(fail("argument.dimension.invalid"));
            };
            let current = context.dim;
            if target == current {
                return Ok(Some(vec![context]));
            }
            #[cfg_attr(not(test), allow(unused_mut))]
            let mut scale = mc_bamboo_data::dimension::DimensionFacts::of(current).coordinate_scale
                / mc_bamboo_data::dimension::DimensionFacts::of(target).coordinate_scale;
            #[cfg(test)]
            if crate::dimension_change::broken(crate::dimension_change::TransitBreak::NoScale) {
                scale = 1.0;
            }
            let position = Vec3::new(
                context.position.x * scale,
                context.position.y,
                context.position.z * scale,
            );
            Ok(Some(vec![Context {
                position,
                dim: target,
                ..context
            }]))
        }
        "if" | "unless" => Ok(Some(if condition_holds(region, parsed, step, context)? {
            vec![context]
        } else {
            Vec::new()
        })),
        "on" => relation(region, context, layer_branch(parsed, step)),
        // 官方 `spawnEntityAndRedirect`：按实体类型造一个实体，设为来源实体。
        // Official `spawnEntityAndRedirect`: spawn one entity of the type and make
        // it the source entity.
        "summon" => {
            let entity_type = value("entity")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let entity = super::summon::spawn_for_execute(
                region,
                context.source,
                entity_type,
                context.position,
            )?;
            Ok(Some(vec![Context {
                entity: Some(Target::World(entity)),
                bound: true,
                ..context
            }]))
        }
        "data" | "block" | "entity" | "storage" if is_data_or_store_target(parsed, step.level) => {
            Ok(Some(vec![context]))
        }
        other => Err(fail_with_text(other)),
    }
}

/// 官方 `expandOneToOneEntityRelation` / `expandOneToManyEntityRelation`：来源没有实体时
/// 结果是空的，整条链在这里停下。有实体时按关系名解出一个或多个实体，各自成为一条分支。
///
/// Official `expandOneToOneEntityRelation` / `expandOneToManyEntityRelation`: with no
/// source entity the result is empty and the chain stops here. Otherwise the relation
/// resolves to one or more entities, each a branch.
fn relation(
    region: &impl Dims,
    context: Context,
    name: Option<&str>,
) -> Result<Option<Vec<Context>>, CommandFail> {
    if name.is_none_or(|name| !RELATIONS.contains(&name)) {
        return Err(fail("command.failed"));
    }
    let Some(entity) = context.entity else {
        return Ok(Some(Vec::new()));
    };
    let targets = relations::targets(region, entity, name.unwrap_or_default());
    Ok(Some(
        targets
            .into_iter()
            .map(|related| Context {
                entity: Some(related),
                bound: true,
                ..context
            })
            .collect(),
    ))
}

fn condition_holds(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<bool, CommandFail> {
    let verdict = evaluate(region, parsed, step, context)?;
    Ok(verdict.holds() == (step.kind == "if"))
}

/// `if biome <pos> <biome>`：`ResourceOrTagArgument.Result.test(level.getBiome(pos))`。
///
/// `if biome <pos> <biome>`: `ResourceOrTagArgument.Result.test(level.getBiome(pos))`.
fn biome_matches(sight: Sight<'_>, pos: BlockPos, wanted: &str) -> Result<bool, CommandFail> {
    let ground = sight.under(pos);
    let pos = super::blocks::loaded_block(ground, pos)?;
    let biome = predicate_view::biome_at(ground, pos).ok_or_else(|| fail("command.failed"))?;
    Ok(match wanted.strip_prefix('#') {
        Some(tag) => sight
            .hat
            .global
            .data
            .tag_snapshot
            .find("minecraft:worldgen/biome", tag)
            .is_some_and(|ids| ids.contains(&biome)),
        None => mc_bamboo_loot::biome_id(wanted) == Some(biome),
    })
}

/// 官方 `ExecuteCommand.isChunkLoaded`：`getChunkNow != null`（这里对应区块在表里）、
/// `getFullStatus() == FullChunkStatus.ENTITY_TICKING`（`ChunkLevel.fullStatus` 里
/// 等价于加载票等级 ≤ 31）、`areEntitiesLoaded`。Bamboo 交付时已安装实体；
/// 完整状态取加载档与已交付邻域，不使用模拟距离。
///
/// Official `ExecuteCommand.isChunkLoaded`: `getChunkNow != null` (the chunk is in the
/// store), `getFullStatus() == ENTITY_TICKING` (ticket level ≤ 31 in
/// `ChunkLevel.fullStatus`), and `areEntitiesLoaded`. Bamboo installs entities on
/// delivery; full status uses the loading tier and delivered neighbours, not simulation.
fn chunk_loaded(region: &Region, pos: BlockPos) -> bool {
    let chunk = pos.chunk();
    region.chunks.is_loaded(chunk) && region.tick_levels.has_entity_ticking_status(chunk)
}

/// 官方 `DimensionArgument.getDimension(c, "dimension") == source.getLevel()`：三个原版维度
/// 和来源所在的维度比；其它名字照官方报 `argument.dimension.invalid`。
///
/// Official `DimensionArgument.getDimension(c, "dimension") == source.getLevel()`: the
/// three vanilla dimensions compare with the source's dimension; any other name is
/// `argument.dimension.invalid` as in vanilla.
fn dimension_matches(name: &str, current: mc_bamboo_core::DimId) -> Result<bool, CommandFail> {
    match mc_bamboo_core::DimId::iter().find(|dim| dim.key() == name) {
        Some(dim) => Ok(dim == current),
        None => Err(fail_with(
            "argument.dimension.invalid",
            [name.to_owned().into()],
        )),
    }
}

/// 官方 `ExecuteCommand` 的 `biome`、`loaded`、`dimension`、`predicate`、`function`、
/// `stopwatch`、`items`、`slots` 八个条件；不是这几个时返回 `None`。
///
/// The `biome`, `loaded`, `dimension`, `predicate`, `function`, `stopwatch`, `items` and
/// `slots` conditions of official `ExecuteCommand`, or `None` for any other branch.
fn named_condition(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Option<Result<Verdict, CommandFail>> {
    let value = |name: &str| parsed.step_value(step, name);
    let text = |name: &str| {
        value(name)
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))
    };
    let position = |name: &str| block(region, value(name), context);
    Some(match layer_branch(parsed, step)? {
        "biome" => position("pos")
            .and_then(|pos| biome_matches(region.sight(context.dim), pos, text("biome")?))
            .map(Verdict::Bool),
        "loaded" => position("pos")
            .map(|pos| Verdict::Bool(chunk_loaded(region.ground(context.dim, pos), pos))),
        "dimension" => text("dimension")
            .and_then(|name| dimension_matches(name, context.dim))
            .map(Verdict::Bool),
        "predicate" => match value("predicate") {
            Some(Value::Nbt(tag)) => {
                predicate_view::test(region, context.position, context.entity, tag)
            }
            Some(Value::String(name)) => {
                predicate_view::test_named(region, context.position, context.entity, name)
            }
            _ => Err(fail("command.failed")),
        }
        .map(Verdict::Bool),
        // 官方 `if|unless function <名字>` 没有 `executes`，写在链尾的命令解析就不通过
        // （`ContextChain.tryFlatten`），走不到这里；链中间的走 `function_condition`。
        // Official `if|unless function <name>` has no `executes`, so a command ending
        // there fails to parse (`ContextChain.tryFlatten`) and never gets here; mid-chain
        // it goes through `function_condition`.
        "function" => Err(fail("command.unknown.command")),
        "stopwatch" => text("id")
            .and_then(|id| {
                let range = value("range")
                    .and_then(Value::as_double_bounds)
                    .ok_or_else(|| fail("command.failed"))?;
                stopwatch_matches(region, id, range)
            })
            .map(Verdict::Bool),
        // `ExecuteCommand.countItems` / `countSlots`：按槽位来源数个数或物品数量。
        // `ExecuteCommand.countItems` / `countSlots`: count slots or item counts.
        "items" | "slots" => slots_condition(region, parsed, step, context),
        _ => return None,
    })
}

/// 官方 `ExecuteCommand.checkStopwatch`：秒表不存在报 `commands.stopwatch.does_not_exist`，
/// 否则拿此刻的秒数比 `MinMaxBounds.Doubles.matches`（`min > 值` 或 `max < 值` 才不过，
/// NaN 两边都不拦）。秒表表从岛上的全局快照读，读数按真实时间算，和快照新旧无关。
///
/// The official `ExecuteCommand.checkStopwatch`: a missing stopwatch is
/// `commands.stopwatch.does_not_exist`; otherwise the current seconds go through
/// `MinMaxBounds.Doubles.matches`, which fails only on `min > value` or `max < value`
/// (NaN passes both). The table comes from the island's global snapshot; readings use
/// real time, so the snapshot's age does not matter.
fn stopwatch_matches(
    region: &Region,
    id: &str,
    range: mc_bamboo_command::NumberBounds<f64>,
) -> Result<bool, CommandFail> {
    let id = stopwatch::qualified(id);
    let watch = region
        .global
        .stopwatches
        .get(&id)
        .ok_or_else(|| stopwatch::does_not_exist(&id))?;
    let seconds = watch.elapsed_seconds(stopwatch::current_time());
    Ok(!range.min.is_some_and(|min| min > seconds) && !range.max.is_some_and(|max| max < seconds))
}

/// `if|unless items|slots <source> <slots> [item_predicate]`。
/// 官方两种条件都是 `createNumericConditionalHandler`，结果是数值 `Verdict::Count`；
/// 链中间按「大于零」判真假，链尾按 `pass_count` / `fail_count` 反馈。
///
/// `if|unless items|slots <source> <slots> [item_predicate]`. Both official
/// conditions use `createNumericConditionalHandler`, so the result is a numeric
/// `Verdict::Count`: mid-chain it is true when greater than zero, at the tail it
/// reports `pass_count` / `fail_count`.
fn slots_condition(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Verdict, CommandFail> {
    let value = |name: &str| parsed.step_value(step, name);
    let is_items = layer_branch(parsed, step) == Some("items");
    let Some(Value::SlotSource(slots)) = value("slots") else {
        return Err(fail("command.failed"));
    };
    let ids = &slots.ids;
    let predicate = if is_items {
        Some(
            value("item_predicate")
                .and_then(Value::as_item_predicate)
                .ok_or_else(|| fail("command.failed"))?,
        )
    } else {
        None
    };
    let source = value("source").ok_or_else(|| fail("command.failed"))?;
    // `countItems` 数 `itemCopies` 里满足条件的件数之和，`countSlots` 数 `size()`；用到
    // `contents` 时两者都是物品里那些容器的格。
    // `countItems` sums the counts of `itemCopies` passing the test, `countSlots` takes
    // `size()`; with `contents` both are the slots of the containers inside the items.
    let tally = |stack: &mc_bamboo_protocol::item::ItemStack| match predicate {
        None => 1,
        Some(predicate) if predicate.test(stack) => stack.count,
        _ => 0,
    };
    // `COMMAND_SLOT_SOURCE` 的 `THIS_ENTITY`：`source:"this"` 的范围读执行者。
    // `THIS_ENTITY` of `COMMAND_SLOT_SOURCE`: `source:"this"` ranges read the executor.
    let executor = if slots.reads_executor() {
        base_source(region, context)
            .entity
            .map(|executor| crate::command::slots::entity_items(region.holder(executor), executor))
    } else {
        None
    };
    let count = |view: &std::collections::BTreeMap<i32, mc_bamboo_protocol::item::ItemStack>| {
        if slots.uses_tree() {
            slots
                .item_copies(view, executor.as_ref())
                .iter()
                .map(tally)
                .fold(0i32, i32::wrapping_add)
        } else {
            slots
                .matching_ids(view)
                .iter()
                .filter_map(|id| view.get(id))
                .map(tally)
                .fold(0i32, i32::wrapping_add)
        }
    };
    let mut total: i32 = 0;
    if let Some(selector) = Value::as_entity(source) {
        // `EntityItemAccessor.getSlots` 把每个实体的 `SlotCollection` 拼起来。
        // `EntityItemAccessor.getSlots` concatenates each entity's `SlotCollection`.
        let targets = selection(region, context, selector)?;
        if targets.is_empty() {
            return Err(fail("argument.entity.notfound.entity"));
        }
        for target in targets {
            if is_items {
                crate::command::slots::unpack_vehicle(region.region_of(target), target, ids);
            }
            let view = crate::command::slots::entity_items(region.holder(target), target);
            total = total.wrapping_add(count(&view));
        }
    } else if Value::as_block_pos(source).is_some() {
        let pos = block(region, Some(source), context)?;
        super::blocks::loaded_block(region.ground(context.dim, pos), pos)?;
        total = count(&crate::command::slots::block_items(
            region.ground_mut(pos),
            pos,
            ids,
            predicate.is_some() || slots.is_filtered() || slots.uses_tree(),
            super::slots::BlockRole::Source,
        )?);
    } else {
        return Err(fail("command.failed"));
    }
    Ok(Verdict::Count(total))
}

/// 官方 `checkRegions` 比完方块状态再比方块实体：源格有方块实体时，目标格也得有，类型、
/// 组件和 `saveCustomOnly` 都相同。完整存档去掉坐标以后正好是这三样。源格没有就不比。
///
/// Vanilla `checkRegions` compares block entities after the states: when the source cell has
/// one, the target needs one too, with the same type, components and `saveCustomOnly`. The
/// full save without its coordinates is exactly those three. Nothing is compared when the
/// source has none.
fn same_block_entity(from: &Region, source: BlockPos, to: &Region, target: BlockPos) -> bool {
    use crate::region::block_entity_cell;
    let Some(kind) = block_entity_cell::type_name(from, source) else {
        return true;
    };
    if block_entity_cell::type_name(to, target) != Some(kind) {
        return false;
    }
    let (Ok(left), Ok(right)) = (
        block_entity_cell::read(from, source),
        block_entity_cell::read(to, target),
    ) else {
        return false;
    };
    let unplaced = |tag: Tag| match tag {
        Tag::Compound(entries) => Tag::Compound(
            entries
                .into_iter()
                .filter(|(key, _)| !matches!(key.as_str(), "x" | "y" | "z"))
                .collect(),
        ),
        other => other,
    };
    same_tag(&unplaced(left), &unplaced(right))
}

/// `Tag.equals`：复合标签不看键的先后，其余照值和类型比。
///
/// `Tag.equals`: compounds ignore key order, everything else compares value and type.
fn same_tag(left: &Tag, right: &Tag) -> bool {
    match (left, right) {
        (Tag::Compound(left), Tag::Compound(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| {
                    right
                        .iter()
                        .find(|(other, _)| other == key)
                        .is_some_and(|(_, other)| same_tag(value, other))
                })
        }
        (Tag::List(left), Tag::List(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_tag(left, right))
        }
        _ => left == right,
    }
}

/// 算出一个条件的结果，不管它写在链中间还是链尾。
///
/// Evaluate one condition, whether it sits mid-chain or at the tail.
fn evaluate(
    region: &mut CommandWorld<'_>,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Verdict, CommandFail> {
    if let Some(verdict) = named_condition(region, parsed, step, context) {
        return verdict;
    }
    let value = |name: &str| parsed.step_value(step, name);
    let passed = if let Some(coords) = value("pos").and_then(Value::as_block_pos) {
        let pos = BlockPos::containing(source::position(coords, base_source(region, context)));
        if let Some(predicate) = value("block").and_then(Value::as_block_predicate) {
            let ground = region.ground(context.dim, pos);
            let state = ground
                .chunks
                .block(pos)
                .map(mc_bamboo_blocks::BlockState)
                .unwrap_or(mc_bamboo_blocks::BlockState(0));
            predicate.matches(state, || {
                crate::region::block_entity_cell::read(ground, pos).ok()
            })
        } else {
            region.ground(context.dim, pos).chunks.block(pos).is_some()
        }
    } else if value("start").is_some() {
        let from = block(region, value("start"), context)?;
        let to = block(region, value("end"), context)?;
        let destination = block(region, value("destination"), context)?;
        let masked = has_literal(parsed, "masked", step.level);
        let volume = volume(from, to)?;
        // 官方 `BoundingBox.fromCorners(start, end)`：从两角的最小角开始数；目标盒的
        // 最小角就是 `destination`。
        // Official `BoundingBox.fromCorners(start, end)` counts from the minimum corner;
        // the destination box's minimum corner is `destination` itself.
        let corner = BlockPos::new(from.x.min(to.x), from.y.min(to.y), from.z.min(to.z));
        // 两个盒平常各在一块地上，跨了几块地时才逐格去找。
        // Each box normally lies on one ground; only one spanning several looks per block.
        let grounds = |corner: BlockPos| {
            region.grounds_near(
                context.dim,
                corner,
                corner.offset(volume.0 - 1, volume.1 - 1, volume.2 - 1),
            )
        };
        let (sources, targets) = (grounds(corner), grounds(destination));
        fn ground_at<'r>(
            world: &'r CommandWorld<'_>,
            context: Context,
            grounds: &[&'r Region],
            pos: BlockPos,
        ) -> &'r Region {
            match grounds {
                &[only] => only,
                _ => world.ground(context.dim, pos),
            }
        }
        let mut count = Some(0);
        'outer: for x in 0..volume.0 {
            for y in 0..volume.1 {
                for z in 0..volume.2 {
                    let source_pos = corner.offset(x, y, z);
                    let target_pos = destination.offset(x, y, z);
                    let source_ground = ground_at(region, context, &sources, source_pos);
                    let left = source_ground.chunks.block(source_pos);
                    // 官方 `skipAir`：源方块是空气时不比较也不计数。
                    // Official `skipAir`: an air source block is neither compared nor counted.
                    if masked && left.is_some_and(|state| state == 0) {
                        continue;
                    }
                    let target_ground = ground_at(region, context, &targets, target_pos);
                    if left != target_ground.chunks.block(target_pos)
                        || !same_block_entity(source_ground, source_pos, target_ground, target_pos)
                    {
                        count = None;
                        break 'outer;
                    }
                    count = count.map(|count| count + 1);
                }
            }
        }
        return Ok(Verdict::Region(count));
    } else if let Some(selector) = value("entities").and_then(Value::as_entity) {
        let targets = selection(region, context, selector)?;
        return Ok(Verdict::Count(
            i32::try_from(targets.len()).unwrap_or(i32::MAX),
        ));
    } else if !has_literal(parsed, "data", step.level)
        && let Some(holder) = value("target").and_then(Value::as_score_holder)
    {
        let objective = value("targetObjective")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))?;
        let board = &region.global.scoreboard;
        // 官方 `checkScore`：`getPlayerScoreInfo` 为空（没有分数）时条件不成立，不按 0 算。
        // Official `checkScore`: a null `getPlayerScoreInfo` (no score) fails the
        // condition instead of counting as 0.
        let score_of = |name: &str, objective: &str| {
            let holder = crate::scoreboard::typed_holder(region, board, context.source, name);
            board.score_value(&holder, objective)
        };
        let score = match holder {
            mc_bamboo_command::ScoreHolderSpec::Text(name) => score_of(name, objective),
            mc_bamboo_command::ScoreHolderSpec::Wildcard => Some(0),
            mc_bamboo_command::ScoreHolderSpec::Selector(_) => {
                return Err(fail("command.failed"));
            }
        };
        if let Some((min, max)) = value("range").and_then(Value::as_int_bounds) {
            score.is_some_and(|score| {
                score >= min.unwrap_or(i32::MIN) && score <= max.unwrap_or(i32::MAX)
            })
        } else if let Some(other) = value("source").and_then(Value::as_score_holder) {
            let other_objective = value("sourceObjective")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let other_score = match other {
                mc_bamboo_command::ScoreHolderSpec::Text(name) => score_of(name, other_objective),
                mc_bamboo_command::ScoreHolderSpec::Wildcard => Some(0),
                mc_bamboo_command::ScoreHolderSpec::Selector(_) => {
                    return Err(fail("command.failed"));
                }
            };
            let (Some(score), Some(other_score)) = (score, other_score) else {
                return Ok(Verdict::Bool(false));
            };
            let op = parsed
                .chain
                .iter()
                .filter(|link| link.level == step.level)
                .map(|link| link.kind.as_str())
                .find(|name| matches!(*name, "<" | "<=" | "=" | ">=" | ">"));
            match op {
                Some("<") => score < other_score,
                Some("<=") => score <= other_score,
                Some(">") => score > other_score,
                Some(">=") => score >= other_score,
                _ => score == other_score,
            }
        } else {
            return Err(fail("command.failed"));
        }
    } else if value("source").is_some() && has_literal(parsed, "data", step.level) {
        let source = nbt_source(region, parsed, step, context)?;
        let root = data_source::read_view_in(region, &source).map_err(fail)?;
        let path_text = value("path")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))?;
        let path = NbtPath::parse(path_text).map_err(|_| fail("command.failed"))?;
        // 官方 `NbtPath.countMatching`。
        return Ok(Verdict::Count(
            i32::try_from(path.get(&root).len()).unwrap_or(i32::MAX),
        ));
    } else {
        return Err(fail("command.failed"));
    };
    Ok(Verdict::Bool(passed))
}

/// 走到 `store` 那一层时，按这个来源把目标解出来（官方 `storeValue` / `storeData` 的
/// 重定向修饰器）：`score` 用 `ScoreHolderArgument.getNamesWithDefaultWildcard` 和
/// `ObjectiveArgument.getObjective`，`bossbar` 用 `BossBarCommands.getBossBar`，
/// `block|entity|storage` 用 `DataCommands` 的访问器。解不出来就是这一层的错误。
/// 排队实现下岛上看不到 Boss 栏，存不存在由主控重新解的时候查。
///
/// At the `store` layer, resolve the targets for this source (the redirect modifier of
/// official `storeValue` / `storeData`): `score` uses
/// `ScoreHolderArgument.getNamesWithDefaultWildcard` and `ObjectiveArgument.getObjective`,
/// `bossbar` uses `BossBarCommands.getBossBar`, and `block|entity|storage` use the
/// `DataCommands` accessors. A failure is this layer's error. Under the queued port the
/// island cannot see boss bars; the master checks the bar when it resolves again.
fn bind_store(
    port: &GlobalPort<'_>,
    region: &impl Dims,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<StoreBinding, CommandFail> {
    let layer = |kind: &str| has_literal(parsed, kind, step.level);
    let value = |name: &str| parsed.step_value(step, name);
    let text = |name: &str| {
        value(name)
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))
    };
    let mut picked = Picked::default();
    let target = if layer("score") {
        let spec = value("targets")
            .and_then(Value::as_score_holder)
            .ok_or_else(|| fail("command.failed"))?;
        let board = &region.here().global.scoreboard;
        // 只选玩家的选择器在这个岛上选不到人：别的岛上可能有，先挂上，主控重选。
        // A players-only selector found nobody on this island; other islands may have some, so
        // attach it and let the master select again.
        let mut elsewhere = false;
        let (names, selected) = match spec {
            mc_bamboo_command::ScoreHolderSpec::Wildcard => (board.tracked_players(), false),
            mc_bamboo_command::ScoreHolderSpec::Text(name) => {
                let name = crate::scoreboard::typed_holder(region, board, context.source, name);
                (vec![name.into_owned()], false)
            }
            mc_bamboo_command::ScoreHolderSpec::Selector(selector) => {
                let find = || {
                    let found = select::score_holders_with(
                        region,
                        board,
                        base_source(region, context),
                        select::Reach::of(region, context.source, context.permission),
                        selector,
                    )?;
                    Ok(super::command_world::holder_names(region, &found))
                };
                let names = if matches!(port, GlobalPort::Queued(_)) {
                    let (found, remembered, missing) = picked::remember(find);
                    picked = remembered;
                    elsewhere = missing && (context.bound || exec::is_primary());
                    if elsewhere { Vec::new() } else { found? }
                } else {
                    find()?
                };
                (names, true)
            }
        };
        if names.is_empty() && !elsewhere {
            return Err(fail("argument.entity.notfound.entity"));
        }
        let objective = text("objective")?;
        if !board.objective_exists(objective) {
            return Err(fail_with(
                "arguments.objective.notFound",
                [objective.to_owned().into()],
            ));
        }
        StoreTarget::Score {
            names,
            selected,
            objective: objective.to_owned(),
        }
    } else if layer("bossbar") {
        let id = text("id")?.to_owned();
        if let GlobalPort::Direct(global) = port
            && global.boss_bars().bar(&id).is_none()
        {
            return Err(fail_with("commands.bossbar.unknown", [id.into()]));
        }
        StoreTarget::Bossbar {
            id,
            value: layer("value"),
        }
    } else {
        let path = NbtPath::parse(text("path")?).map_err(|_| fail("command.failed"))?;
        let number = parsed
            .chain
            .iter()
            .filter(|other| other.level == step.level)
            .find_map(|other| NumberKind::named(&other.kind))
            .ok_or_else(|| fail("command.failed"))?;
        let scale = value("scale")
            .and_then(Value::as_double)
            .ok_or_else(|| fail("command.failed"))?;
        StoreTarget::Data {
            source: store_nbt_source(region, parsed, step, context)?,
            path,
            number,
            scale,
        }
    };
    let index = parsed
        .chain
        .iter()
        .position(|other| std::ptr::eq(other, step))
        .unwrap_or_default();
    Ok(StoreBinding {
        result: layer("result"),
        target,
        step: u32::try_from(index).unwrap_or(u32::MAX),
        context,
        picked: if context.bound {
            picked.unless_players()
        } else {
            picked
        },
    })
}

/// 一个分支跑完链尾，把结果交给它挂着的一条 `store`。直接实现当场写。排队实现照数据包
/// 的规矩：写到本岛方块 / 实体上的当场真写；写到全局状态（计分板、Boss 栏、命令存储）的
/// 先写进岛自己的快照（同一刻后面的命令读得到），再把「链、`store` 那一步、这个结果」
/// 交给主控在权威副本上重做，按 `keeps_global` 只留一份；写给自己选中的实体的，每个岛各留一份。
///
/// One branch hands its outcome to one attached `store`. The direct port writes at
/// once. The queued port follows the data pack rules: a write to this island's block or
/// entity really happens here; a write to global state (scoreboard, boss bar, command
/// storage) goes into the island's own snapshot (later commands of the tick read it) and
/// "the chain, the `store` step, this outcome" is handed to the master to replay on the
/// authoritative copy, kept once per `keeps_global`, or by every island for the entities it
/// selected itself.
fn deliver_store(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    store: &StoreBinding,
    outcome: Outcome,
) {
    let queue = match port {
        GlobalPort::Direct(global) => {
            region.with_dim(store.context.dim, |region| {
                apply_binding(global, region, store, outcome);
            });
            return;
        }
        GlobalPort::Queued(queue) => queue,
    };
    let local = matches!(
        &store.target,
        StoreTarget::Data { source, .. } if matches!(source.kind, Kind::Block | Kind::Entity)
    );
    // 试算只改写时复制的目标。方块和实体可能引起连锁副作用，只写一次。
    // Preview only copy-on-write targets. Block and entity writes can cascade and
    // must run exactly once.
    let mut outcome = outcome;
    if let Some(pending) = &mut outcome.pending {
        pending.preview &= !local && !matches!(store.target, StoreTarget::Bossbar { .. });
    }
    if outcome.pending.is_none_or(|pending| pending.preview) {
        crate::global::with_shadow(region, !local, |global, region| {
            region.with_dim(store.context.dim, |region| {
                apply_binding(global, region, store, outcome);
            });
        });
        if local {
            return;
        }
    }
    // 主控重新解目标时要的是 `store` 那一层的来源。
    // The master resolves the target again from the source of the `store` layer.
    let own = !store.picked.is_empty() && !outcome.unknown();
    let bound = source::with_override(source_id, base_source(region, store.context), || {
        (outcome.bound || own || exec::keeps_global(region, source_id))
            .then(|| Bound::current(region, source_id))
    });
    if let Some(bound) = bound {
        queue.push(crate::global_port::GlobalEffect::Store {
            bound,
            command: exec::share(parsed),
            step: store.step,
            outcome,
            picked: store.picked.clone(),
        });
    }
}

/// 官方 `storeValue` / `storeData` 的回调体：`result` 存返回值，`success` 存 1 / 0。
/// 数据目标读出整条标签、按路径写进数值再写回；写不进去时官方吞掉异常，这里同样不报。
///
/// The callback body of official `storeValue` / `storeData`: `result` stores the return
/// value and `success` stores 1 or 0. A data target reads the whole tag, writes the number
/// at the path and writes the tag back; vanilla swallows a failed write, and so does this.
fn apply_binding(
    global: &mut crate::global::Global,
    region: &mut CommandWorld<'_>,
    store: &StoreBinding,
    outcome: Outcome,
) {
    let value = if store.result {
        outcome.result
    } else {
        i32::from(outcome.success)
    };
    match &store.target {
        StoreTarget::Score {
            names,
            selected,
            objective,
        } => {
            for name in names {
                // 显示名自动更新只对选择器选出来的持有者生效（`ScoreHolder.forNameOnly` 没有显示名）。
                // Display auto-update applies only to holders picked by a selector.
                let auto = *selected && global.scoreboard().auto_updates(name);
                let holder = crate::scoreboard::Holder {
                    name: name.clone(),
                    display: auto
                        .then(|| {
                            crate::scoreboard::holder_display(region, global.scoreboard(), name)
                        })
                        .flatten(),
                };
                global
                    .scoreboard_mut()
                    .set_score(&holder, objective, value, region);
            }
            global.refresh_shared(region);
        }
        StoreTarget::Report => REPORTED.set(value),
        StoreTarget::Bossbar {
            id,
            value: is_value,
        } => {
            let bars = global.boss_bars_mut();
            if *is_value {
                bars.set_value(id, value, region);
            } else {
                bars.set_max(id, value, region);
            }
            global.publish(region);
        }
        StoreTarget::Data {
            source,
            path,
            number,
            scale,
        } => {
            let Ok(mut root) = data_source::read_in(global, region, source) else {
                return;
            };
            let tag = number.tag(value, *scale);
            for leaf in path.get_mut(&mut root) {
                *leaf = tag.clone();
            }
            let _ = data_source::write_in(global, region, source, &root);
            global.refresh_shared(region);
        }
    }
}

/// `store ... block|entity|storage` 的参数名是 `target`（官方 `ArgProvider.wrap`）。
fn store_nbt_source(
    region: &impl Dims,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Source, CommandFail> {
    let value = |name: &str| parsed.step_value(step, name);
    let target = value("target").ok_or_else(|| fail("command.failed"))?;
    let mut out = Source {
        kind: Kind::Storage,
        block: None,
        entity: None,
        storage: None,
    };
    if let Some(coords) = Value::as_block_pos(target) {
        out.kind = Kind::Block;
        out.block = Some(BlockPos::containing(source::position(
            coords,
            base_source(region, context),
        )));
    } else if let Some(selector) = Value::as_entity(target) {
        out.kind = Kind::Entity;
        out.entity = Some(
            select::targets_with(
                region,
                base_source(region, context),
                select::Reach::granted(region, context.source),
                selector,
            )?
            .into_iter()
            .next()
            .ok_or_else(|| fail("argument.entity.notfound.entity"))?,
        );
    } else if let Some(id) = Value::as_str(target) {
        out.kind = Kind::Storage;
        out.storage = Some(id.to_owned());
    } else {
        return Err(fail("command.failed"));
    }
    Ok(out)
}

/// 官方 `if/unless data` 与 `store ... block|entity|storage` 的数据源解析。
fn nbt_source(
    region: &impl Dims,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Source, CommandFail> {
    let value = |name: &str| parsed.step_value(step, name);
    let mut out = Source {
        kind: Kind::Storage,
        block: None,
        entity: None,
        storage: None,
    };
    if let Some(coords) = value("source").and_then(Value::as_block_pos) {
        out.kind = Kind::Block;
        out.block = Some(BlockPos::containing(source::position(
            coords,
            base_source(region, context),
        )));
    } else if let Some(selector) = value("source").and_then(Value::as_entity) {
        out.kind = Kind::Entity;
        out.entity = Some(
            select::targets_with(
                region,
                base_source(region, context),
                select::Reach::granted(region, context.source),
                selector,
            )?
            .into_iter()
            .next()
            .ok_or_else(|| fail("argument.entity.notfound.entity"))?,
        );
    } else if let Some(id) = value("source").and_then(Value::as_str) {
        out.kind = Kind::Storage;
        out.storage = Some(id.to_owned());
    } else {
        return Err(fail("command.failed"));
    }
    Ok(out)
}

/// `store ... block|entity|storage` 的层里那几个字面量只是参数前缀，不是执行步骤。
fn is_data_or_store_target(parsed: &ParsedCommand, level: usize) -> bool {
    parsed.chain.iter().any(|step| {
        step.level == level
            && matches!(
                step.kind.as_str(),
                "data" | "store" | "result" | "success" | "block" | "entity" | "storage"
            )
    })
}

pub(super) fn has_literal(parsed: &ParsedCommand, name: &str, level: usize) -> bool {
    parsed
        .chain
        .iter()
        .any(|step| step.level == level && step.kind == name)
}

fn fail_with_text(_text: &str) -> CommandFail {
    fail("command.failed")
}

/// 把执行上下文翻译成动作会读到的 `Source`。
/// 当前上下文的 `source::Source` 形状，只给坐标解析用。
fn context_source(region: &impl Dims, id: PlayerId) -> source::Source {
    source::of(region, id)
}

fn base_source(region: &impl Dims, context: Context) -> source::Source {
    source::Source {
        position: context.position,
        yaw: context.yaw,
        pitch: context.pitch,
        anchor: context.anchor,
        eye_height: if context.anchor == EntityAnchor::Eyes {
            context
                .entity
                .map_or(0.0, |target| eye_height(region, target))
        } else {
            0.0
        },
        entity: context.entity,
        island_bound: context.bound,
        dim: Some(context.dim),
    }
}

fn selection(
    region: &impl Dims,
    context: Context,
    selector: &mc_bamboo_command::EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    // 选择器从当前上下文的位置和执行者出发；`select::targets` 目前按来源 ID 取上下文，
    // 所以这里用一个临时入口逐项过滤，避免把当前上下文写回玩家表。
    let temporary = base_source(region, context);
    let reach = select::Reach::of(region, context.source, context.permission);
    select::targets_with(region, temporary, reach, selector)
}

fn target_pose(region: &impl Dims, target: Target) -> Option<(Vec3, f32, f32)> {
    let region = region.holder(target);
    match target {
        Target::Player(id) => {
            let player = region.players.get(&id)?;
            Some((player.position(), player.yaw, player.pitch))
        }
        Target::World(uid) => {
            let public = region.entities.public_at(uid)?;
            let pitch = match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => mob.x_rot,
                _ => 0.0,
            };
            Some((public.position, public.yaw, pitch))
        }
    }
}

/// 目标的眼高（`Entity.getEyeHeight()`）；`/rotate` 的锚点也用它。
///
/// The target's eye height (`Entity.getEyeHeight()`); `/rotate` anchors use it too.
pub(crate) fn eye_height(region: &impl Dims, target: Target) -> f64 {
    let region = region.holder(target);
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map_or(0.0, |player| player.eye_height()),
        Target::World(uid) => region
            .entities
            .get(uid)
            .map_or(0.0, |entity| f64::from(entity.eye_height())),
    }
}

fn block(
    region: &impl Dims,
    value: Option<&Value>,
    context: Context,
) -> Result<BlockPos, CommandFail> {
    let coords = value
        .and_then(Value::as_block_pos)
        .ok_or_else(|| fail("command.failed"))?;
    Ok(BlockPos::containing(source::position(
        coords,
        base_source(region, context),
    )))
}

fn volume(from: BlockPos, to: BlockPos) -> Result<(i32, i32, i32), CommandFail> {
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let dz = i64::from(to.z) - i64::from(from.z);
    let size = (dx.abs() + 1)
        .saturating_mul(dy.abs() + 1)
        .saturating_mul(dz.abs() + 1);
    if size > MAX_TEST_AREA {
        return Err(fail("command.execute.blocks.toobig"));
    }
    Ok((
        (dx.unsigned_abs() + 1) as i32,
        (dy.unsigned_abs() + 1) as i32,
        (dz.unsigned_abs() + 1) as i32,
    ))
}

fn look_angles(from: Vec3, to: Vec3) -> (f32, f32) {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dz = to.z - from.z;
    let horizontal = (dx * dx + dz * dz).sqrt();
    let yaw = wrap_degrees((-(dz.atan2(dx) * 180.0 / std::f64::consts::PI)) as f32 - 90.0);
    let pitch = wrap_degrees((-(dy.atan2(horizontal) * 180.0 / std::f64::consts::PI)) as f32);
    (yaw, pitch)
}

#[cfg(test)]
mod tests {
    use super::{BlockPos, GlobalPort, Target, Vec3, execute};
    use crate::command::{commands, on_command, tests::world_with};

    #[test]
    fn positioned_over_reads_the_chosen_map_even_above_build_height() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        use mc_bamboo_data::blocks::{OAK_LEAVES, STONE, WATER};
        let column = |y| BlockPos::new(4, y, 6);
        for (y, state) in [(-58, STONE), (-57, WATER), (-55, OAK_LEAVES)] {
            assert!(region.chunks.set_block(column(y), state));
        }
        for (map, y) in [
            ("ocean_floor", -54),
            ("motion_blocking_no_leaves", -56),
            ("motion_blocking", -54),
            ("world_surface", -54),
        ] {
            on_command(
                &mut global,
                &mut region,
                id,
                &format!(
                    "execute positioned 4 500 6 positioned over {map} run setblock ~1 ~ ~ stone"
                ),
                None,
            );
            let placed = column(y).offset(1, 0, 0);
            assert_eq!(region.chunks.block(placed), Some(STONE), "{map}");
            region.chunks.set_block(placed, mc_bamboo_data::blocks::AIR);
        }
        assert!(
            commands()
                .graph
                .parse("execute positioned over world_surface_wg run say nope", 2)
                .is_err()
        );
    }

    #[test]
    fn item_conditions_read_block_slots_and_ground_items() {
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;
        let chest = BlockPos::new(2, -60, 2);
        let (mut global, mut region, id) = world_with("Kitten", 2);
        assert!(region.chunks.set_block(chest, blocks::CHEST));
        crate::container::entry_in(
            &mut region.containers,
            chest,
            crate::container::ContainerKind::Chest,
        )
        .slots[0] = ItemStack::new(items::DIAMOND, 3);
        for (condition, x) in [
            ("if slots block 2 -60 2 container.26", 4),
            ("if items block 2 -60 2 container.0 diamond", 5),
            ("unless items block 2 -60 2 container.0 stick", 6),
        ] {
            on_command(
                &mut global,
                &mut region,
                id,
                &format!("execute {condition} run setblock {x} -60 6 stone"),
                None,
            );
            assert_eq!(
                region.chunks.block(BlockPos::new(x, -60, 6)),
                Some(blocks::STONE)
            );
        }
        let item = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::ground_item(
                Vec3::new(4.0, -60.0, 6.0),
                ItemStack::new(items::DIAMOND, 3),
            ));
        let view = crate::command::slots::entity_slots(&region, Target::World(item));
        assert_eq!(view.get(&0).unwrap().count, 3);
    }

    #[test]
    fn execute_chain_is_parsed_layer_by_layer() {
        let graph = &commands().graph;
        for line in [
            "execute as @e at @s run tp ~ ~1 ~",
            "execute positioned 8 0 8 run setblock 8 -60 8 stone",
            "execute if block 8 -60 8 stone run say yes",
        ] {
            let parsed = graph
                .parse(line, 2)
                .unwrap_or_else(|error| panic!("{line}: {error:?}"));
            assert!(parsed.run_command.is_some(), "{line}");
            assert!(parsed.chain.iter().any(|step| step.kind == "run"), "{line}");
        }
    }

    #[test]
    fn chain_layers_have_their_own_arguments() {
        let parsed = commands()
            .graph
            .parse("execute positioned 4 1 6 run setblock 4 -60 6 stone", 2)
            .unwrap_or_else(|error| panic!("{error:?}"));
        let positioned = parsed
            .chain
            .iter()
            .find(|step| step.kind == "positioned")
            .expect("positioned 层");
        assert!(parsed.step_value(positioned, "pos").is_some());
        let setblock = parsed
            .chain
            .iter()
            .find(|step| step.kind == "setblock")
            .expect("setblock 层");
        assert!(parsed.step_value(setblock, "pos").is_some());
    }

    #[test]
    fn positioned_run_places_a_block_from_the_new_position() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute positioned 4 -60 6 run setblock ~ ~ ~ stone",
            None,
        );
        assert_eq!(
            region
                .chunks
                .block(mc_bamboo_core::BlockPos::new(4, -60, 6)),
            Some(mc_bamboo_data::blocks::STONE)
        );
    }

    #[test]
    fn if_block_false_does_not_run_the_tail() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let pos = mc_bamboo_core::BlockPos::new(4, -60, 6);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute if block 4 -60 6 stone run setblock 4 -60 6 stone",
            None,
        );
        assert_ne!(
            region.chunks.block(pos),
            Some(mc_bamboo_data::blocks::STONE)
        );
    }

    #[test]
    fn store_success_score_writes_after_all_branches() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let mut player = crate::player::Player::new(
            crate::inbound::PlayerId(2),
            uuid::Uuid::from_u128(2),
            "Mochi".to_owned(),
            mc_bamboo_protocol::packet::play::GameMode::Creative,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            mc_bamboo_core::Vec3::new(10.5, -60.0, 8.5),
        );
        player.permission_level = 2;
        region.insert_player(player);
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard objectives add result dummy",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store success score #total result as @a run say hi",
            None,
        );
        assert_eq!(
            global.scoreboard().score_value("#total", "result"),
            Some(1),
            "官方每个分叉各自回调一次成功数 1，最后一次写入 1"
        );
    }

    #[test]
    fn store_result_storage_writes_the_command_result() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store result storage minecraft:test Value int 1 run setblock 4 -60 6 stone",
            None,
        );
        assert!(
            global
                .command_storage
                .get("minecraft:test")
                .to_pretty_snbt()
                .contains("1"),
            "store result 写回 NBT"
        );
    }

    /// 官方 `/trigger` 把新分数作为命令返回值，`execute store result` 存的是它而不是 1。
    ///
    /// Official `/trigger` returns the new score, and `execute store result` stores that
    /// instead of 1.
    #[test]
    fn store_result_uses_the_trigger_return_value() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard objectives add t trigger",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard players enable Kitten t",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store result storage minecraft:test Value int 1 run trigger t add 5",
            None,
        );
        assert_eq!(
            global.command_storage.get("minecraft:test"),
            mc_bamboo_nbt::Tag::Compound(vec![("Value".to_owned(), mc_bamboo_nbt::Tag::Int(5),)]),
            "the new score 5 is stored, not the default 1"
        );
        // `set` 返回写入的值本身。
        // `set` returns the written value itself.
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard players enable Kitten t",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store result storage minecraft:test Result int 1 run trigger t set -7",
            None,
        );
        assert_eq!(
            global.command_storage.get("minecraft:test"),
            mc_bamboo_nbt::Tag::Compound(vec![
                ("Value".to_owned(), mc_bamboo_nbt::Tag::Int(5)),
                ("Result".to_owned(), mc_bamboo_nbt::Tag::Int(-7)),
            ]),
        );
    }

    #[test]
    fn if_data_checks_the_storage_path() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:test {Value:1}",
            None,
        );
        global.publish(&mut region);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute if data storage minecraft:test Value run setblock 4 -60 6 stone",
            None,
        );
        assert_eq!(
            region
                .chunks
                .block(mc_bamboo_core::BlockPos::new(4, -60, 6)),
            Some(mc_bamboo_data::blocks::STONE)
        );
    }

    #[test]
    fn unless_data_with_a_missing_path_still_runs() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute unless data storage minecraft:test Missing run setblock 4 -60 6 stone",
            None,
        );
        assert_eq!(
            region
                .chunks
                .block(mc_bamboo_core::BlockPos::new(4, -60, 6)),
            Some(mc_bamboo_data::blocks::STONE)
        );
    }

    /// 跑一条命令，返回 (4, -60, 6) 有没有变成石头。
    ///
    /// Run one command and report whether (4, -60, 6) turned into stone.
    fn places_stone(line: &str) -> bool {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(&mut global, &mut region, id, line, None);
        region
            .chunks
            .block(mc_bamboo_core::BlockPos::new(4, -60, 6))
            == Some(mc_bamboo_data::blocks::STONE)
    }

    #[test]
    fn if_predicate_tests_the_source_entity_and_position() {
        const TAIL: &str = " run setblock 4 -60 6 stone";
        for (condition, expected) in [
            (
                r#"if predicate {type:"entity_properties",entity:"this",predicate:{entity_type:"player"}}"#,
                true,
            ),
            (
                r#"unless predicate {type:"entity_properties",entity:"this",predicate:{entity_type:"player"}}"#,
                false,
            ),
            (
                r#"if predicate {type:"entity_properties",entity:"this",predicate:{"type_specific/lightning":{}}}"#,
                false,
            ),
            (
                r#"if predicate {type:"location_check",predicate:{fluid:{fluids:"minecraft:empty"}}}"#,
                true,
            ),
            (
                r#"if predicate {type:"entity_scores",entity:"this",scores:{missing:1}}"#,
                false,
            ),
        ] {
            assert_eq!(
                places_stone(&format!("execute {condition}{TAIL}")),
                expected,
                "{condition}"
            );
        }
    }

    #[test]
    fn world_conditions_follow_the_single_overworld() {
        const TAIL: &str = " run setblock 4 -60 6 stone";
        for (condition, expected) in [
            ("if dimension minecraft:overworld", true),
            ("if dimension minecraft:the_nether", false),
            ("unless dimension minecraft:the_end", true),
            ("if loaded 4 -60 6", true),
            ("unless loaded 4 -60 6", false),
            ("if biome 4 -60 6 #minecraft:is_nether", false),
            // 分叉节点上的错误不报给来源，这一支只是被丢掉。
            // An error on a fork node is not reported; the branch is just dropped.
            ("if stopwatch minecraft:nope 0..", false),
            ("unless function minecraft:nope", false),
        ] {
            assert_eq!(
                places_stone(&format!("execute {condition}{TAIL}")),
                expected,
                "{condition}"
            );
        }
    }

    #[test]
    fn masked_blocks_skip_air_sources() {
        // 源区域全是空气：`masked` 一格都不比，照官方算比对通过（0 格）。
        // The source region is all air: `masked` compares nothing, which vanilla counts
        // as a match of zero blocks.
        assert!(places_stone(
            "execute if blocks 2 -60 2 3 -60 3 8 -60 8 masked run setblock 4 -60 6 stone"
        ));
        assert!(!places_stone(
            "execute unless blocks 2 -60 2 3 -60 3 8 -60 8 masked run setblock 4 -60 6 stone"
        ));
    }

    #[test]
    fn as_and_at_fork_over_entities() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let cow_a = region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(2.5, -60.0, 2.5),
        ));
        let cow_b = region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(6.5, -60.0, 6.5),
        ));
        on_command(
            &mut global,
            &mut region,
            id,
            "execute as @e[type=cow] at @s run setblock ~ ~ ~ stone",
            None,
        );
        for uid in [cow_a, cow_b] {
            let pos = mc_bamboo_core::BlockPos::containing(
                region.entities.public_at(uid).expect("牛还在").position,
            );
            assert_eq!(
                region.chunks.block(pos),
                Some(mc_bamboo_data::blocks::STONE),
                "每头牛脚下都放了一块石头"
            );
        }
    }

    fn two_cows(region: &mut crate::region::Region) -> [i32; 2] {
        [2.5, 6.5].map(|xz| {
            region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
                mc_bamboo_core::Vec3::new(xz, -60.0, xz),
            ))
        })
    }

    /// 官方 `ContextChain.runExecutable`：分叉后每个分支都回调一次 `store`，失败的分支
    /// 回调 `(false, 0)`。第二头牛放石头失败（那一格已经是石头），最后写进去的是 0。
    ///
    /// Official `ContextChain.runExecutable`: after a fork every branch calls the `store`
    /// once and a failing branch calls `(false, 0)`. The second cow fails (the block is
    /// already stone), so the last write is 0.
    #[test]
    fn store_before_a_fork_is_called_once_per_branch() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        two_cows(&mut region);
        for line in [
            "scoreboard objectives add result dummy",
            "execute store success score #total result as @e[type=cow] run setblock 4 -60 6 stone",
        ] {
            on_command(&mut global, &mut region, id, line, None);
        }
        assert_eq!(global.scoreboard().score_value("#total", "result"), Some(0));
    }

    /// 官方 `run` 重定向回命令树根，`run execute ...` 和外层是同一条链：内层每个分支都
    /// 回调外层的 `store`，内层一个分支都没有就不回调。
    ///
    /// Official `run` redirects to the tree root, so `run execute ...` continues the outer
    /// chain: every inner branch calls the outer `store`, and no inner branch means no call.
    #[test]
    fn a_nested_execute_calls_the_outer_store_once_per_inner_branch() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard objectives add result dummy",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store result score #none result run execute as @e[type=cow] run setblock 4 -60 6 stone",
            None,
        );
        assert_eq!(
            global.scoreboard().score_value("#none", "result"),
            None,
            "no inner branch, no callback"
        );
        two_cows(&mut region);
        on_command(
            &mut global,
            &mut region,
            id,
            "execute store success score #total result run execute as @e[type=cow] run setblock 4 -60 6 stone",
            None,
        );
        assert_eq!(
            global.scoreboard().score_value("#total", "result"),
            Some(0),
            "the second cow's failing setblock is the last callback"
        );
    }

    /// 排队端口：`store` 先写进岛自己的快照（同一刻后面的命令读得到），再把这一条交给
    /// 主控在权威副本上重做，交回以后权威副本里也有这个值；链尾照常执行。
    ///
    /// Queued port: `store` first writes the island's own snapshot (later commands of the
    /// tick read it), then hands the write to the master to replay on the authoritative
    /// copy, which holds the value after hand-back; the tail runs as usual.
    #[test]
    fn a_store_on_the_queued_port_is_handed_to_the_master() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let parsed = commands()
            .graph
            .parse(
                "execute store result storage minecraft:t v int 1 run setblock 4 -60 6 stone",
                4,
            )
            .unwrap_or_else(|_| panic!("parses"));
        let mut queue = Vec::new();
        let outcome = execute(
            &mut GlobalPort::Queued(&mut queue),
            &mut crate::command::CommandWorld::single(&mut region),
            id,
            &parsed,
        );
        assert!(outcome.is_ok());
        assert_eq!(
            region.chunks.block(BlockPos::new(4, -60, 6)),
            Some(mc_bamboo_data::blocks::STONE),
            "the tail ran"
        );
        let stored =
            mc_bamboo_nbt::Tag::Compound(vec![("v".to_owned(), mc_bamboo_nbt::Tag::Int(1))]);
        assert_eq!(
            region.global.command_storage.get("minecraft:t"),
            stored,
            "the island snapshot reads the write"
        );
        assert!(
            queue
                .iter()
                .any(|effect| matches!(effect, crate::global_port::GlobalEffect::Store { .. })),
            "the write is handed to the master"
        );
        crate::global_port::apply_all(
            &mut global,
            &mut crate::command::CommandWorld::single(&mut region),
            queue,
        );
        assert_eq!(global.command_storage.get("minecraft:t"), stored);
    }

    /// 排队端口上链尾是只交给主控的全局类命令（`weather`、`time query`）：岛上拿不到返回值，
    /// `store` 不在岛上写，交给主控用主控跑出来的真实返回值写（不是隐含的 1）。
    ///
    /// On the queued port with a tail global command that is only handed to the master
    /// (`weather`, `time query`): the island has no result, so `store` writes nothing on
    /// the island and the master writes the real result it ran (not the implicit 1).
    #[test]
    fn a_queued_tail_stores_the_result_the_master_runs() {
        let (mut global, mut region, id) = world_with("Kitten", 4);
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard objectives add result dummy",
            None,
        );
        for (line, expected) in [
            (
                "execute store result score #weather result run weather clear 123",
                123,
            ),
            (
                "execute store result score #time result run time query gametime",
                0,
            ),
            (
                "execute store success score #rain result run weather rain",
                1,
            ),
        ] {
            let holder = line.split_whitespace().nth(4).unwrap_or_default();
            let parsed = commands()
                .graph
                .parse(line, 4)
                .unwrap_or_else(|_| panic!("{line} parses"));
            let mut queue = Vec::new();
            let outcome = execute(
                &mut GlobalPort::Queued(&mut queue),
                &mut crate::command::CommandWorld::single(&mut region),
                id,
                &parsed,
            );
            assert!(outcome.is_ok(), "{line}");
            assert_eq!(
                region.global.scoreboard.score_value(holder, "result"),
                None,
                "{line}: the island cannot know the result"
            );
            crate::global_port::apply_all(
                &mut global,
                &mut crate::command::CommandWorld::single(&mut region),
                queue,
            );
            assert_eq!(
                global.scoreboard().score_value(holder, "result"),
                Some(expected),
                "{line}"
            );
        }
    }

    /// `store` 写在分叉之后，`@s` 按每头牛自己解：第一头 1，第二头 0。
    ///
    /// A `store` after the fork resolves `@s` per cow: the first gets 1, the second 0.
    #[test]
    fn store_after_a_fork_binds_each_branch_target() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let cows = two_cows(&mut region);
        for line in [
            "scoreboard objectives add result dummy",
            "execute as @e[type=cow] store success score @s result run setblock 4 -60 6 stone",
        ] {
            on_command(&mut global, &mut region, id, line, None);
        }
        let mut scores: Vec<i32> = crate::scoreboard::holder_names(
            &region,
            &cows.map(crate::command::select::Target::World),
        )
        .iter()
        .map(|name| {
            global
                .scoreboard()
                .score_value(name, "result")
                .unwrap_or(-1)
        })
        .collect();
        scores.sort_unstable();
        assert_eq!(scores, [0, 1]);
    }

    /// `store ... double 0.5` 按类型和倍数写；`/data get <path> <scale>` 把
    /// `floor(值 * scale)` 作为返回值。
    ///
    /// `store ... double 0.5` honours the type and scale; `/data get <path> <scale>`
    /// returns `floor(value * scale)`.
    #[test]
    fn store_data_uses_the_type_and_scale() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        for line in [
            "scoreboard objectives add result dummy",
            "execute store result storage minecraft:t v double 0.5 run setblock 4 -60 6 stone",
            "execute store result score #total result run data get storage minecraft:t v 10",
        ] {
            on_command(&mut global, &mut region, id, line, None);
        }
        assert_eq!(
            global.command_storage.get("minecraft:t"),
            mc_bamboo_nbt::Tag::Compound(vec![("v".to_owned(), mc_bamboo_nbt::Tag::Double(0.5))])
        );
        assert_eq!(global.scoreboard().score_value("#total", "result"), Some(5));
    }

    /// 官方 `facing entity <targets> <anchor>` 是 `fork`：每个目标一个上下文，各自朝向它。
    ///
    /// Official `facing entity <targets> <anchor>` is a `fork`: one context per target,
    /// each facing it.
    #[test]
    fn facing_entity_forks_over_every_target() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        for x in [2.5, 6.5] {
            region.entities.spawn(mc_bamboo_blocks::entity::Entity::cow(
                mc_bamboo_core::Vec3::new(x, -60.0, 2.5),
            ));
        }
        on_command(
            &mut global,
            &mut region,
            id,
            "scoreboard objectives add x dummy",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute facing entity @e[type=cow] feet run scoreboard players add #faced x 1",
            None,
        );
        assert_eq!(global.scoreboard().score_value("#faced", "x"), Some(2));
    }
}
