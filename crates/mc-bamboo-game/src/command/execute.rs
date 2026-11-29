//! `/execute`：按官方 `ExecuteCommand` 改变执行上下文再执行链尾命令。
//!
//! `/execute`: change the execution context like official `ExecuteCommand`,
//! then run the chained command.

use mc_bamboo_command::{ChainStep, EntityAnchor, ParsedCommand, Value, wrap_degrees};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_nbt::{NbtPath, Tag};

mod relations;
use mc_bamboo_protocol::text::Component;

use crate::{
    command::{
        commands,
        data_source::{self, Kind, Source},
        feedback::{self, CommandFail, fail, fail_with},
        function, predicate_view,
        select::{self, Target},
        source,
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

/// 链尾命令执行完以后要写回的结果。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Outcome {
    result: i32,
    success: i32,
    /// 链尾是函数时它的返回值（结果，成功与否）。官方对每个来源各回调一次，最后一次的
    /// 值留下。
    ///
    /// The return value (result, success) when the tail is a function. The official
    /// callback fires once per source and the last value stays.
    returned: Option<(i32, i32)>,
    /// 跑了链尾的来源里有没有本岛实体来的（[`source::Source::island_bound`]）：有的话
    /// 写回全局状态的 `store` 由这个岛留下。
    ///
    /// Whether any source that ran the tail came from this island's entities
    /// ([`source::Source::island_bound`]): if so this island keeps a `store` into global
    /// state.
    bound: bool,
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
    region: &mut Region,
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

/// 主控在交回时做一条排队的 `store` 写回（见 [`GlobalEffect::Store`]）。函数里的来源是
/// 静默的，写不进去也不报。
///
/// The master performs one queued `store` write-back at hand-back (see
/// [`GlobalEffect::Store`]). Sources inside functions are silent, so a failed write is
/// not reported.
///
/// [`GlobalEffect::Store`]: crate::global_port::GlobalEffect::Store
pub(crate) fn apply_queued_store(
    global: &mut crate::global::Global,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    step: u32,
    outcome: Outcome,
) {
    let Some(store) = parsed.chain.get(step as usize) else {
        return;
    };
    let mut port = GlobalPort::Direct(global);
    if let Err(failure) = apply_store(&mut port, region, source_id, parsed, store, outcome) {
        feedback::report(region, source_id, &parsed.input, &failure);
    }
}

fn execute(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let base = context_source(region, source_id);
    let mut contexts = vec![Context {
        source: source_id,
        position: base.position,
        yaw: base.yaw,
        pitch: base.pitch,
        anchor: base.anchor,
        entity: base.entity,
        permission: source::level(region, source_id),
        bound: base.island_bound || base.entity.is_some(),
    }];
    let mut stores: Vec<&ChainStep> = Vec::new();
    let run_line = parsed.run_command.as_deref();
    let command_text = parsed.input.as_str();
    let steps = parsed
        .chain
        .iter()
        .take_while(|step| step.kind != "run")
        .collect::<Vec<_>>();
    // 条件写在链尾、后面没有 `run`：官方走条件节点自己的 `executes`，对每个来源报一次。
    // A condition at the tail with no `run`: vanilla runs the node's own `executes`,
    // once per source.
    let tail = if run_line.is_none() {
        steps
            .iter()
            .rev()
            .find(|step| is_layer_head(parsed, step))
            .filter(|step| matches!(step.kind.as_str(), "if" | "unless"))
            .copied()
    } else {
        None
    };
    // 官方 `ChainModifiers.isForked`：链上出现过分叉节点以后，后面的错误都不再报给来源，
    // 出错的那个来源只是被丢掉（`CommandSourceStack.handleError` 的 `forked`）。
    // Official `ChainModifiers.isForked`: once a fork node has appeared in the chain, later
    // errors are no longer reported and the failing source is simply dropped (the
    // `forked` flag of `CommandSourceStack.handleError`).
    let mut forked = false;
    // 官方 `ChainModifiers.isReturn`：这条链在 `return run` 后面。
    // Official `ChainModifiers.isReturn`: this chain follows `return run`.
    let returning = exec::tail_mode().returning;
    let fork_limit = region
        .global
        .rules
        .int(mc_bamboo_data::gamerules::MAX_COMMAND_FORKS);
    for step in steps {
        if matches!(step.kind.as_str(), "result" | "success") {
            stores.push(step);
        }
        if tail.is_some_and(|tail| std::ptr::eq(tail, step)) {
            // 官方 `BuildContexts.execute`：`return run` 后面的普通 `executes` 只对第一个来源
            // 执行，它的结果（失败时是 0）就是当前帧的返回值。
            // Official `BuildContexts.execute`: after `return run` a plain `executes` runs
            // for the first source only and its result (0 on failure) is the frame's
            // return value.
            // 每个来源的回调（`store`、外层 `store … run` 等着的结果）收下它的结果；失败是
            // `onFailure`，也就是 (假, 0)（官方 `ExecutionCommandSource.resultConsumer`）。
            // Each source's callback (`store`, or an outer `store ... run` waiting for the
            // result) receives its result; a failure is `onFailure`, that is (false, 0)
            // (official `ExecutionCommandSource.resultConsumer`).
            let count = if returning { 1 } else { contexts.len() };
            let wants_result = exec::tail_mode().wants_result;
            for context in contexts.iter().take(count) {
                let value = report_tail(region, parsed, step, *context, forked);
                let (success, result) = (value.is_some(), value.unwrap_or(0));
                let outcome = Outcome {
                    returned: Some((result, i32::from(success))),
                    bound: context.bound,
                    ..Outcome::default()
                };
                for store in &stores {
                    apply_store(port, region, source_id, parsed, store, outcome)?;
                }
                if wants_result {
                    exec::set_result(TailResult::Returned(success, result));
                }
                if returning {
                    exec::frame_return(region, success, result);
                }
            }
            return Ok(());
        }
        // 一层里第二个及以后的字面量（`if` 后面的 `biome`、`on` 后面的关系名）只是
        // 这一步的参数，由这一层的第一个字面量处理。
        // Later literals in a layer (`biome` after `if`, the relation after `on`) are
        // arguments of the step, handled by the layer's first literal.
        if !is_layer_head(parsed, step) && !matches!(step.kind.as_str(), "result" | "success") {
            continue;
        }
        if matches!(
            step.kind.as_str(),
            "store"
                | "result"
                | "success"
                | "score"
                | "bossbar"
                | "matches"
                | "="
                | "<"
                | "<="
                | ">"
                | ">="
        ) || (matches!(
            step.kind.as_str(),
            "block" | "entity" | "storage" | "int" | "short" | "long" | "float" | "double" | "byte"
        ) && !stores.is_empty())
        {
            // 官方 `BuildContexts.execute`：每个带修饰符的重定向记一次开销，`store` 也是。
            // Official `BuildContexts.execute`: every redirect with a modifier costs one,
            // `store` included.
            if step.kind == "store" {
                exec::increment_cost();
            }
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
            let Some(kept) = function_condition(port, region, parsed, step, contexts) else {
                return Ok(());
            };
            contexts = kept;
            if contexts.is_empty() {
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
        let mut next = Vec::new();
        for context in contexts {
            match apply_step(region, parsed, step, context, command_text) {
                Ok(Some(branches)) => {
                    // 官方 `BuildContexts.execute`：来源数到了 `max_command_forks` 整条链作废，
                    // 错误报给最初的来源（分叉模式下不报）。
                    // Official `BuildContexts.execute`: reaching `max_command_forks` voids
                    // the chain and reports to the original source (not in forked mode).
                    if (next.len() + branches.len()) as i64 >= i64::from(fork_limit) {
                        if forked {
                            return Ok(());
                        }
                        return Err(fail_with("command.forkLimit", [fork_limit.into()]));
                    }
                    next.extend(branches);
                }
                Ok(None) => {}
                // 官方 `BuildContexts.execute`：分叉模式下出错的来源被丢掉，其余来源继续。
                // Official `BuildContexts.execute`: in forked mode a failing source is
                // dropped and the others carry on.
                Err(_) if forked => {}
                Err(failure) => return Err(failure),
            }
        }
        contexts = next;
        if contexts.is_empty() {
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
        None => match commands().graph.parse(line, contexts[0].permission) {
            Ok(tail) => {
                reparsed = tail;
                &reparsed
            }
            Err(failure) => {
                let failure = feedback::fail_parse(line, &failure.error, failure.cursor);
                for _ in &contexts {
                    feedback::report(region, source_id, line, &failure);
                }
                return Ok(());
            }
        },
    };
    let custom = library::kind_of(tail) == EntryKind::Custom;
    let mode = TailMode {
        returning,
        wants_result: !stores.is_empty(),
    };
    // 官方 `BuildContexts.execute`：`return run` 后面的普通命令只对第一个来源执行，它的
    // 结果就是当前帧的返回值；`function` / `return` 这些自定义执行器对每个来源都执行。
    // Official `BuildContexts.execute`: after `return run` a plain command runs for the
    // first source only and its result is the frame's return value; custom executors
    // such as `function` / `return` run for every source.
    let count = if returning && !custom {
        1
    } else {
        contexts.len()
    };
    let mut outcome = Outcome {
        bound: contexts.iter().take(count).any(|context| context.bound),
        ..Outcome::default()
    };
    let mut reported = false;
    for context in contexts.iter().take(count) {
        let overridden = base_source(region, *context);
        if !custom {
            exec::increment_cost();
        }
        exec::take_result();
        let ran = source::with_override(context.source, overridden, || {
            exec::with_tail_mode(mode, || {
                run_action(port, region, *context, line, tail, forked)
            })
        });
        match exec::take_result() {
            TailResult::Plain => {
                reported = true;
                if ran {
                    outcome.success += 1;
                    outcome.result += 1;
                }
            }
            // 函数没有执行 `/return`：官方不调用回调，`store` 什么都不写。
            // The function ran no `/return`: the official callback is never called and
            // `store` writes nothing.
            TailResult::Void => {}
            TailResult::Returned(success, value) => {
                reported = true;
                outcome.returned = Some((value, i32::from(success)));
            }
        }
        if returning && !custom {
            exec::frame_return(region, ran, i32::from(ran));
        }
    }
    if reported {
        for store in stores {
            apply_store(port, region, source_id, parsed, store, outcome)?;
        }
    }
    Ok(())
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
    region: &mut Region,
    parsed: &ParsedCommand,
    step: &ChainStep,
    contexts: Vec<Context>,
) -> Option<Vec<Context>> {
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
        .map_while(|function| function.instantiate(None).ok())
        .collect();
    if named.functions.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    for context in contexts {
        let bound = Bound {
            id: context.source,
            source: base_source(region, context),
            silent: true,
        };
        let (callback, slot) = exec::slot();
        exec::run_in_place(port, region, Some(callback), |_, _| {
            for body in &bodies {
                exec::queue_call(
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
            kept.push(context);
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
    region: &mut Region,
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
            Some(value)
        }
        Err(failure) => {
            if !forked {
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

/// 链尾命令通过共用的动作表执行；来源由 `source::with_override` 换成当前上下文。
/// 返回这个分支是不是执行成功。
fn run_action(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    context: Context,
    line: &str,
    parsed: &ParsedCommand,
    forked: bool,
) -> bool {
    let leaf = parsed.chain.is_empty();
    let action = commands()
        .actions
        .get(parsed.action)
        .and_then(|action| *action);
    // 全局类的链尾：直接实现下当场执行（只动计分板 / 命令存储的换引用，别的整份发布），
    // 排队实现下连同当前上下文一起交回主控。
    // A global tail runs at once under the direct port (scoreboard / storage writes swap
    // references, anything else publishes in full); the queued port hands it to the master
    // together with this context.
    let outcome = crate::command::run_compiled(port, region, context.source, parsed, action);
    if let Err(failure) = outcome {
        // 官方 `ExecuteCommand.execute`：`sender.handleError(e, modifiers.isForked(), ...)`。
        // Official `ExecuteCommand.execute`: `sender.handleError(e, modifiers.isForked(), ...)`.
        if !forked {
            feedback::report(region, context.source, line, &failure);
        }
        false
    } else {
        if leaf {
            crate::minecart_command::record_success(context.source);
        }
        true
    }
}

/// 执行链上的一步；`None` 表示这一分支被条件挡掉。
fn apply_step(
    region: &mut Region,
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
            if !region.chunks.is_loaded(pos.chunk()) {
                return Err(fail("argument.pos.unloaded"));
            }
            let kind = mc_bamboo_data::heightmaps::TYPES
                .iter()
                .find(|kind| kind.name.eq_ignore_ascii_case(heightmap))
                .and_then(mc_bamboo_world::chunk::HeightmapKind::of_type)
                .ok_or_else(|| fail("command.failed"))?;
            let height = if outside_horizontal_bounds(pos) {
                crate::spawn_landing::search_from(region).level_flags().1 + 1
            } else {
                region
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
        "in" => {
            let dimension = value("dimension")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            if dimension != crate::region::DIMENSION {
                return Err(fail("argument.dimension.invalid"));
            }
            Ok(Some(vec![context]))
        }
        "if" | "unless" => conditional(region, parsed, step, context),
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
    region: &Region,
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

fn conditional(
    region: &mut Region,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Option<Vec<Context>>, CommandFail> {
    let verdict = evaluate(region, parsed, step, context)?;
    if verdict.holds() != (step.kind == "if") {
        return Ok(Some(Vec::new()));
    }
    // 官方 `expect(..., ...)`：`if/unless entity` 用 `getOptionalEntities` 判真假，
    // 命中与否只保留原上下文一次，不为每个实体分叉。
    Ok(Some(vec![context]))
}

/// 官方 `BlockPosArgument.getLoadedBlockPos`：先查 `level.hasChunkAt`（没加载报
/// `argument.pos.unloaded`），再查 `level.isInWorldBounds`（水平 ±3000 万或高度出界报
/// `argument.pos.outofworld`）。
///
/// Official `BlockPosArgument.getLoadedBlockPos`: first `level.hasChunkAt`
/// (`argument.pos.unloaded`), then `level.isInWorldBounds` (horizontal ±30M or build
/// height → `argument.pos.outofworld`).
fn loaded_block(region: &Region, pos: BlockPos) -> Result<BlockPos, CommandFail> {
    if !region.chunks.is_loaded(pos.chunk()) {
        return Err(fail("argument.pos.unloaded"));
    }
    if outside_horizontal_bounds(pos) || region.chunks.block(pos).is_none() {
        return Err(fail("argument.pos.outofworld"));
    }
    Ok(pos)
}

fn outside_horizontal_bounds(pos: BlockPos) -> bool {
    !(-30_000_000..30_000_000).contains(&pos.x) || !(-30_000_000..30_000_000).contains(&pos.z)
}

/// `if biome <pos> <biome>`：`ResourceOrTagArgument.Result.test(level.getBiome(pos))`。
///
/// `if biome <pos> <biome>`: `ResourceOrTagArgument.Result.test(level.getBiome(pos))`.
fn biome_matches(region: &Region, pos: BlockPos, wanted: &str) -> Result<bool, CommandFail> {
    let pos = loaded_block(region, pos)?;
    let biome = predicate_view::biome_at(region, pos).ok_or_else(|| fail("command.failed"))?;
    Ok(match wanted.strip_prefix('#') {
        Some(tag) => mc_bamboo_loot::tag_ids("minecraft:worldgen/biome", tag)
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

/// 官方 `DimensionArgument.getDimension(c, "dimension") == source.getLevel()`。Bamboo 只有
/// 主世界：另外两个原版维度存在但不是当前世界，判 false；其它名字照官方报
/// `argument.dimension.invalid`。
///
/// Official `DimensionArgument.getDimension(c, "dimension") == source.getLevel()`. Bamboo
/// has only the overworld: the other two vanilla dimensions exist but are not the current
/// level, so they test false; any other name is `argument.dimension.invalid` as in vanilla.
fn dimension_matches(name: &str) -> Result<bool, CommandFail> {
    match name {
        crate::region::DIMENSION => Ok(true),
        "minecraft:the_nether" | "minecraft:the_end" => Ok(false),
        other => Err(fail_with(
            "argument.dimension.invalid",
            [other.to_owned().into()],
        )),
    }
}

/// 官方 `ExecuteCommand` 的 `biome`、`loaded`、`dimension`、`predicate`、`function`、
/// `stopwatch`、`items`、`slots` 八个条件；不是这几个时返回 `None`。
///
/// The `biome`, `loaded`, `dimension`, `predicate`, `function`, `stopwatch`, `items` and
/// `slots` conditions of official `ExecuteCommand`, or `None` for any other branch.
fn named_condition(
    region: &mut Region,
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
            .and_then(|pos| biome_matches(region, pos, text("biome")?))
            .map(Verdict::Bool),
        "loaded" => position("pos").map(|pos| Verdict::Bool(chunk_loaded(region, pos))),
        "dimension" => text("dimension")
            .and_then(dimension_matches)
            .map(Verdict::Bool),
        "predicate" => value("predicate")
            .and_then(Value::as_nbt)
            .ok_or_else(|| fail("command.failed"))
            .and_then(|tag| predicate_view::test(region, context.position, context.entity, tag))
            .map(Verdict::Bool),
        // 官方 `if|unless function <名字>` 没有 `executes`，写在链尾的命令解析就不通过
        // （`ContextChain.tryFlatten`），走不到这里；链中间的走 `function_condition`。
        // Official `if|unless function <name>` has no `executes`, so a command ending
        // there fails to parse (`ContextChain.tryFlatten`) and never gets here; mid-chain
        // it goes through `function_condition`.
        "function" => Err(fail("command.unknown.command")),
        // Bamboo 没有 `/stopwatch`，秒表表永远是空的：官方 `checkStopwatch` 报不存在。
        // Bamboo has no `/stopwatch`, so no stopwatch ever exists: official
        // `checkStopwatch` reports it as missing.
        "stopwatch" => Err(match text("id") {
            Ok(id) => fail_with("commands.stopwatch.does_not_exist", [id.to_owned().into()]),
            Err(failure) => failure,
        }),
        // `ExecuteCommand.countItems` / `countSlots`：按槽位来源数个数或物品数量。
        // `ExecuteCommand.countItems` / `countSlots`: count slots or item counts.
        "items" | "slots" => slots_condition(region, parsed, step, context),
        _ => return None,
    })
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
    region: &mut Region,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<Verdict, CommandFail> {
    let value = |name: &str| parsed.step_value(step, name);
    let is_items = layer_branch(parsed, step) == Some("items");
    let Some(Value::SlotSource(ids)) = value("slots") else {
        return Err(fail("command.failed"));
    };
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
    let count = |view: &_| match predicate {
        Some(predicate) => crate::command::slots::count_items(view, ids, predicate),
        None => crate::command::slots::count_slots(view, ids),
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
            let view = crate::command::slots::entity_slots(region, target);
            total = total.wrapping_add(count(&view));
        }
    } else if Value::as_block_pos(source).is_some() {
        let pos = loaded_block(region, block(region, Some(source), context)?)?;
        total = count(&crate::command::slots::block_slots(
            region,
            pos,
            ids,
            predicate.is_some(),
        )?);
    } else {
        return Err(fail("command.failed"));
    }
    Ok(Verdict::Count(total))
}

/// 算出一个条件的结果，不管它写在链中间还是链尾。
///
/// Evaluate one condition, whether it sits mid-chain or at the tail.
fn evaluate(
    region: &mut Region,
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
            let state = region
                .chunks
                .block(pos)
                .map(mc_bamboo_blocks::BlockState)
                .unwrap_or(mc_bamboo_blocks::BlockState(0));
            predicate.test(state)
        } else {
            region.chunks.block(pos).is_some()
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
        let mut count = Some(0);
        'outer: for x in 0..volume.0 {
            for y in 0..volume.1 {
                for z in 0..volume.2 {
                    let source_pos = corner.offset(x, y, z);
                    let target_pos = destination.offset(x, y, z);
                    let left = region.chunks.block(source_pos);
                    // 官方 `skipAir`：源方块是空气时不比较也不计数。
                    // Official `skipAir`: an air source block is neither compared nor counted.
                    if masked && left.is_some_and(|state| state == 0) {
                        continue;
                    }
                    if left != region.chunks.block(target_pos) {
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
        let score = match holder {
            mc_bamboo_command::ScoreHolderSpec::Text(name) => board.score_value(name, objective),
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
                mc_bamboo_command::ScoreHolderSpec::Text(name) => {
                    board.score_value(name, other_objective)
                }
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
        let root = data_source::read_view(&region.global, region, &source).map_err(fail)?;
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

fn apply_store(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    store: &ChainStep,
    outcome: Outcome,
) -> Result<(), CommandFail> {
    let value = match (outcome.returned, store.kind == "result") {
        (Some((result, _)), true) => result,
        (Some((_, success)), false) => success,
        // 官方 `CommandResultCallback` 对每个分叉单独回调：链尾 `setblock`
        // 返回 1，最后一个成功分支把 1 写进目标。
        (None, true) => 1.min(outcome.result),
        // `success` 对每个分叉回调「本分支成功数 1」，同样是最后一次写 1。
        (None, false) => 1.min(outcome.success),
    };
    let score_layer = parsed.chain.iter().find(|step| step.kind == "score");
    if let GlobalPort::Queued(queue) = port {
        // 排队实现：写回交回时由主控做。写到本岛的方块 / 实体上的每个岛都留；写到全局
        // 状态（计分板、Boss 栏、命令存储）上的按 `keeps_global` 只留一份。
        // Queued port: the master writes at hand-back. A write to this island's block or
        // entity is always kept; one to global state (scoreboard, boss bar, command
        // storage) is kept once, per `keeps_global`.
        let local = score_layer.is_none()
            && parsed
                .chain
                .iter()
                .find(|step| {
                    matches!(
                        step.kind.as_str(),
                        "block" | "entity" | "storage" | "bossbar"
                    )
                })
                .is_some_and(|step| matches!(step.kind.as_str(), "block" | "entity"));
        // 先在岛上做：方块 / 实体是真的写进去（就到此为止）；全局状态写进岛自己的快照，
        // 同一刻里后面的命令读得到，权威副本由主控重做。
        // Apply on the island first: a block or entity is really written (and that is
        // all); global state goes into the island's own snapshot for later commands of
        // the tick, and the master replays it on the authoritative copy.
        crate::global::with_shadow(region, !local, |global, region| {
            let mut port = GlobalPort::Direct(global);
            apply_store(&mut port, region, source_id, parsed, store, outcome)
        })?;
        let step = parsed
            .chain
            .iter()
            .position(|step| std::ptr::eq(step, store));
        if let Some(step) = step
            && !local
            && (outcome.bound || exec::keeps_global(region, source_id))
        {
            queue.push(crate::global_port::GlobalEffect::Store {
                bound: Bound::current(region, source_id),
                command: exec::share(parsed),
                step: step as u32,
                outcome,
            });
        }
        return Ok(());
    }
    if let Some(layer) = score_layer {
        let GlobalPort::Direct(global) = port else {
            return Err(fail("command.failed"));
        };
        let holder = layer
            .arguments
            .iter()
            .find(|(name, _)| name == "targets" || name == "target")
            .and_then(|(_, value)| Value::as_score_holder(value))
            .ok_or_else(|| fail("command.failed"))?;
        let objective = layer
            .arguments
            .iter()
            .find(|(name, _)| name == "objective")
            .and_then(|(_, value)| Value::as_str(value))
            .ok_or_else(|| fail("command.failed"))?;
        let names = match holder {
            mc_bamboo_command::ScoreHolderSpec::Wildcard => global.scoreboard().tracked_players(),
            mc_bamboo_command::ScoreHolderSpec::Text(text) => vec![text.clone()],
            mc_bamboo_command::ScoreHolderSpec::Selector(_) => {
                return Err(fail("command.failed"));
            }
        };
        for name in names {
            global.scoreboard_mut().set_score(
                &crate::scoreboard::Holder {
                    name,
                    display: None,
                },
                objective,
                value,
                region,
            );
        }
        global.publish(region);
        return Ok(());
    }
    let bossbar = parsed
        .chain
        .iter()
        .skip_while(|step| step.level <= store.level)
        .find(|step| step.kind == "bossbar");
    if let Some(layer) = bossbar {
        if !matches!(port, GlobalPort::Direct(_)) {
            return Err(fail("command.failed"));
        }
        let id = layer
            .arguments
            .iter()
            .find(|(name, _)| name == "id")
            .and_then(|(_, value)| Value::as_str(value))
            .ok_or_else(|| fail("command.failed"))?;
        let _ = id;
        return Ok(());
    }
    let GlobalPort::Direct(global) = port else {
        return Err(fail("command.failed"));
    };
    let layer = parsed
        .chain
        .iter()
        .find(|step| matches!(step.kind.as_str(), "block" | "entity" | "storage"))
        .ok_or_else(|| fail("command.failed"))?;
    let path_text = layer
        .arguments
        .iter()
        .find(|(name, _)| name == "path")
        .and_then(|(_, value)| Value::as_str(value))
        .ok_or_else(|| fail("command.failed"))?;
    let path = NbtPath::parse(path_text).map_err(|_| fail("command.failed"))?;
    let target = store_nbt_source(
        region,
        parsed,
        layer,
        Context {
            source: source_id,
            position: Vec3::default(),
            yaw: 0.0,
            pitch: 0.0,
            anchor: EntityAnchor::Feet,
            entity: None,
            permission: 0,
            bound: false,
        },
    )?;
    let mut root = data_source::read(global, region, &target).map_err(fail)?;
    let number = Tag::Int(value);
    for leaf in path.get_mut(&mut root) {
        *leaf = number.clone();
    }
    data_source::write(global, region, &target, &root).map_err(fail)?;
    Ok(())
}

/// `store ... block|entity|storage` 的参数名是 `target`（官方 `ArgProvider.wrap`）。
fn store_nbt_source(
    region: &Region,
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
            select::targets_with(region, base_source(region, context), 4, selector)?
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
    region: &Region,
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
            select::targets_with(region, base_source(region, context), 4, selector)?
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

fn has_literal(parsed: &ParsedCommand, name: &str, level: usize) -> bool {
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
fn context_source(region: &Region, id: PlayerId) -> source::Source {
    source::of(region, id)
}

fn base_source(region: &Region, context: Context) -> source::Source {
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
    }
}

fn selection(
    region: &Region,
    context: Context,
    selector: &mc_bamboo_command::EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    // 选择器从当前上下文的位置和执行者出发；`select::targets` 目前按来源 ID 取上下文，
    // 所以这里用一个临时入口逐项过滤，避免把当前上下文写回玩家表。
    let temporary = base_source(region, context);
    select::targets_with(region, temporary, context.permission, selector)
}

fn target_pose(region: &Region, target: Target) -> Option<(Vec3, f32, f32)> {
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

fn eye_height(region: &Region, target: Target) -> f64 {
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map_or(0.0, crate::player::Player::eye_height),
        Target::World(uid) => region
            .entities
            .get(uid)
            .map_or(0.0, |entity| f64::from(entity.eye_height())),
    }
}

fn block(
    region: &Region,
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
    use super::{BlockPos, Target, Vec3};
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
