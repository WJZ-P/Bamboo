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
        predicate_view,
        select::{self, Target},
        source, stopwatch,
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

    /// 链尾条件通过时的返回值：数个数的 `if` 和 `if blocks` 返回个数，其余返回 1。
    ///
    /// The return value of a passing tail condition: counting `if` and `if blocks`
    /// return the count, everything else returns 1.
    fn tail_result(self, positive: bool) -> i32 {
        match (self, positive) {
            (Self::Count(count), true) | (Self::Region(Some(count)), true) => count,
            _ => 1,
        }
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

/// 执行一条 `/execute`。`ParsedCommand.chain` 是从外到内的各层重定向上下文。
pub(crate) fn execute_global(
    global: &mut crate::global::Global,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let mut port = GlobalPort::Direct(global);
    execute(&mut port, region, source_id, parsed)
}

fn execute(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    // 官方 `CommandResultCallback` 挂在本次执行的来源上；先丢掉上一条命令留下的返回值。
    // Official `CommandResultCallback` is attached to this execution's source; drop any
    // result left over from the previous command first.
    feedback::take_result();
    let base = context_source(region, source_id);
    let branch = Branch {
        context: Context {
            source: source_id,
            position: base.position,
            yaw: base.yaw,
            pitch: base.pitch,
            anchor: base.anchor,
            entity: base.entity,
            permission: source::level(region, source_id),
        },
        stores: Vec::new(),
    };
    run_chain(port, region, source_id, parsed, branch, false)
}

/// 从一个分支出发跑完一条链。`run execute ...` 在官方是重定向回命令树根、接着同一条链，
/// 所以内层从外层的分支（上下文、已挂的 `store`、是否已分叉）接着跑，而不是另起一条命令。
///
/// Run a chain from one branch. Official `run` redirects to the tree root and continues
/// the same chain, so a nested `run execute ...` carries on from the outer branch (its
/// context, attached `store` callbacks and forked state) instead of starting afresh.
fn run_chain(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    source_id: PlayerId,
    parsed: &ParsedCommand,
    start: Branch,
    forked: bool,
) -> Result<(), CommandFail> {
    let mut branches = vec![start];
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
    let mut forked = forked;
    for step in steps {
        if tail.is_some_and(|tail| std::ptr::eq(tail, step)) {
            for branch in &branches {
                let (success, result) = report_tail(region, parsed, step, branch.context, forked);
                for store in &branch.stores {
                    apply_store(port, region, store, success, result);
                }
            }
            return Ok(());
        }
        // 一层里第二个及以后的字面量（`if` 后面的 `biome`、`on` 后面的关系名）只是
        // 这一步的参数，由这一层的第一个字面量处理。
        // Later literals in a layer (`biome` after `if`, the relation after `on`) are
        // arguments of the step, handled by the layer's first literal.
        if !is_layer_head(parsed, step) {
            continue;
        }
        let mut next = Vec::new();
        if step.kind == "store" {
            // `store` 是普通重定向：每个来源挂上自己的回调，目标按这个来源解。
            // `store` is a plain redirect: each source gets its own callback, with targets
            // resolved against that source.
            for mut branch in branches {
                match bind_store(port, region, parsed, step, branch.context) {
                    Ok(binding) => {
                        branch.stores.push(binding);
                        next.push(branch);
                    }
                    Err(_) if forked => {}
                    Err(failure) => return Err(failure),
                }
            }
            branches = next;
            continue;
        }
        forked |= is_fork(parsed, step);
        for branch in branches {
            match apply_step(region, parsed, step, branch.context, command_text) {
                Ok(Some(contexts)) => next.extend(contexts.into_iter().map(|context| Branch {
                    context,
                    stores: branch.stores.clone(),
                })),
                Ok(None) => {}
                // 官方 `BuildContexts.execute`：分叉模式下出错的来源被丢掉，其余来源继续。
                // Official `BuildContexts.execute`: in forked mode a failing source is
                // dropped and the others carry on.
                Err(_) if forked => {}
                Err(failure) => return Err(failure),
            }
        }
        branches = next;
        if branches.is_empty() {
            // 官方 `command.execute.conditions.not_met`：条件失败不执行链尾命令。
            // Bamboo 的 `send_command_feedback` 关着时不发系统消息。
            return Ok(());
        }
    }
    let Some(line) = run_line else {
        return Err(fail("command.unknown.command"));
    };
    for branch in &branches {
        let context = branch.context;
        let inner = commands().graph.parse(line, context.permission);
        match inner {
            Ok(parsed_inner) if is_execute(line) => {
                // 内层接着这条链跑，由内层每个分支各自回调这里挂着的 `store`；内层一个分支
                // 都没有就不回调（官方 `BuildContexts.execute` 的空来源）。非分叉时的错误报给来源。
                // The inner chain carries on from this branch and each inner branch calls
                // the attached `store` callbacks; no inner branch means no call (empty
                // sources in official `BuildContexts.execute`). Non-forked errors are reported.
                if let Err(failure) = run_chain(
                    port,
                    region,
                    source_id,
                    &parsed_inner,
                    branch.clone(),
                    forked,
                ) {
                    feedback::report(region, context.source, line, &failure);
                }
            }
            Ok(parsed_inner) => {
                feedback::take_result();
                let overridden = base_source(region, context);
                let ran = source::with_override(context.source, overridden, || {
                    run_action(port, region, context, line, parsed_inner.clone(), forked)
                });
                // 官方 `ContextChain.runExecutable`：成功时 `onCommandComplete(true, result)`，
                // 抛错时 `onCommandComplete(false, 0)`，每个分支各回调一次。命令没给出
                // 真实返回值时按 1 算。
                // Official `ContextChain.runExecutable`: `onCommandComplete(true, result)` on
                // success and `(false, 0)` on an exception, once per branch. A command
                // without an explicit return value counts as 1.
                let result = if ran {
                    feedback::take_result().unwrap_or(1)
                } else {
                    0
                };
                for store in &branch.stores {
                    apply_store(port, region, store, ran, result);
                }
            }
            Err(failure) => feedback::report(
                region,
                source_id,
                line,
                &feedback::fail_parse(line, &failure.error, failure.cursor),
            ),
        }
    }
    Ok(())
}

/// `run` 后面是不是又一条 `/execute`。
///
/// Whether the command after `run` is another `/execute`.
fn is_execute(line: &str) -> bool {
    line.split_whitespace().next() == Some("execute")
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

/// 官方条件节点的 `executes`：通过发成功反馈，否则把错误报给来源。返回
/// `(成功, 返回值)`，交给挂在来源上的 `store`；失败是 `(false, 0)`。
///
/// The `executes` of an official condition node: success feedback when it passes,
/// otherwise the error is reported to the source. Returns `(success, result)` for the
/// `store` callbacks on the source; a failure is `(false, 0)`.
fn report_tail(
    region: &mut Region,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
    forked: bool,
) -> (bool, i32) {
    let positive = step.kind == "if";
    let outcome = evaluate(region, parsed, step, context).and_then(|verdict| {
        verdict
            .tail(positive)
            .map(|message| (message, verdict.tail_result(positive)))
    });
    let overridden = base_source(region, context);
    source::with_override(context.source, overridden, || match outcome {
        Ok((message, result)) => {
            feedback::success(region, context.source, message, false);
            (true, result)
        }
        Err(failure) => {
            if !forked {
                feedback::report(region, context.source, &parsed.input, &failure);
            }
            (false, 0)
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
    parsed: ParsedCommand,
    forked: bool,
) -> bool {
    let leaf = parsed.chain.is_empty();
    let action = commands()
        .actions
        .get(parsed.action)
        .and_then(|action| *action);
    let outcome = match action {
        Some(crate::command::Action::Island(action)) => {
            action(port, region, context.source, &parsed)
        }
        Some(crate::command::Action::Global(action)) => {
            match port {
                GlobalPort::Direct(global) => action(global, region, context.source, &parsed),
                GlobalPort::Queued(_) => {
                    // 排队实现把整条全局动作连同当前上下文一起交回主控。
                    // The queued port submits the whole action with this context.
                    port.submit(
                        region,
                        crate::global_port::GlobalEffect::Command {
                            source: context.source,
                            command: line.to_owned(),
                            parsed,
                            action,
                        },
                    );
                    Ok(())
                }
            }
        }
        None => Err(fail("command.failed")),
    };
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
                    let mut changed = context;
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
            let to = if let Some(coords) = value("pos").and_then(Value::as_vec3) {
                source::position(coords, base_source(region, context))
            } else {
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
                let targets = selection(region, context, selector)?;
                let Some(target) = targets.first().copied() else {
                    return Ok(Some(Vec::new()));
                };
                let (mut position, ..) = target_pose(region, target).unwrap_or_default();
                if anchor == EntityAnchor::Eyes {
                    position.y += eye_height(region, target);
                }
                position
            };
            let (yaw, pitch) = look_angles(base_source(region, context).anchor_position(), to);
            Ok(Some(vec![Context {
                yaw,
                pitch,
                ..context
            }]))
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
        // Bamboo 没有数据包函数：官方 `FunctionArgument.getFunctions` 对不存在的函数或
        // 函数标签抛这两个错误。
        // Bamboo has no data-pack functions: official `FunctionArgument.getFunctions`
        // throws these two errors for a missing function or function tag.
        "function" => Err(match text("name") {
            Ok(name) if name.starts_with('#') => fail_with(
                "arguments.function.tag.unknown",
                [name[1..].to_owned().into()],
            ),
            Ok(name) => fail_with("arguments.function.unknown", [name.to_owned().into()]),
            Err(failure) => failure,
        }),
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
        let score = match holder {
            mc_bamboo_command::ScoreHolderSpec::Text(name) => {
                board.score_value(name, objective).unwrap_or(0)
            }
            mc_bamboo_command::ScoreHolderSpec::Wildcard => 0,
            mc_bamboo_command::ScoreHolderSpec::Selector(_) => {
                return Err(fail("command.failed"));
            }
        };
        if let Some((min, max)) = value("range").and_then(Value::as_int_bounds) {
            score >= min.unwrap_or(i32::MIN) && score <= max.unwrap_or(i32::MAX)
        } else if let Some(other) = value("source").and_then(Value::as_score_holder) {
            let other_objective = value("sourceObjective")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("command.failed"))?;
            let other_score = match other {
                mc_bamboo_command::ScoreHolderSpec::Text(name) => {
                    board.score_value(name, other_objective).unwrap_or(0)
                }
                mc_bamboo_command::ScoreHolderSpec::Wildcard => 0,
                mc_bamboo_command::ScoreHolderSpec::Selector(_) => {
                    return Err(fail("command.failed"));
                }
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

/// 走到 `store` 那一层时，按这个来源把目标解出来（官方 `storeValue` / `storeData` 的
/// 重定向修饰器）：`score` 用 `ScoreHolderArgument.getNamesWithDefaultWildcard` 和
/// `ObjectiveArgument.getObjective`，`bossbar` 用 `BossBarCommands.getBossBar`，
/// `block|entity|storage` 用 `DataCommands` 的访问器。解不出来就是这一层的错误。
///
/// At the `store` layer, resolve the targets for this source (the redirect modifier of
/// official `storeValue` / `storeData`): `score` uses
/// `ScoreHolderArgument.getNamesWithDefaultWildcard` and `ObjectiveArgument.getObjective`,
/// `bossbar` uses `BossBarCommands.getBossBar`, and `block|entity|storage` use the
/// `DataCommands` accessors. A failure is this layer's error.
fn bind_store(
    port: &GlobalPort<'_>,
    region: &Region,
    parsed: &ParsedCommand,
    step: &ChainStep,
    context: Context,
) -> Result<StoreBinding, CommandFail> {
    // 回调要写 `Global`（计分板、命令存储、`/data` 的数据源都要它）；排队端口没有，
    // 和 main 一样报 `command.failed`，不能跑完链尾却静默不存。
    // The callback writes `Global` (scoreboard, command storage and the `/data` sources
    // all need it); the queued port has none, so report `command.failed` like main did
    // rather than run the tail and silently store nothing.
    if !matches!(port, GlobalPort::Direct(_)) {
        return Err(fail("command.failed"));
    }
    let layer = |kind: &str| has_literal(parsed, kind, step.level);
    let value = |name: &str| parsed.step_value(step, name);
    let text = |name: &str| {
        value(name)
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))
    };
    let target = if layer("score") {
        let spec = value("targets")
            .and_then(Value::as_score_holder)
            .ok_or_else(|| fail("command.failed"))?;
        let board = &region.global.scoreboard;
        let (names, selected) = match spec {
            mc_bamboo_command::ScoreHolderSpec::Wildcard => (board.tracked_players(), false),
            mc_bamboo_command::ScoreHolderSpec::Text(name) => (vec![name.clone()], false),
            mc_bamboo_command::ScoreHolderSpec::Selector(selector) => {
                let found = select::score_holders_with(
                    region,
                    board,
                    base_source(region, context),
                    context.permission,
                    selector,
                )?;
                (crate::scoreboard::holder_names(region, &found), true)
            }
        };
        if names.is_empty() {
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
        let GlobalPort::Direct(global) = port else {
            return Err(fail("command.failed"));
        };
        let id = text("id")?.to_owned();
        if global.boss_bars().bar(&id).is_none() {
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
    Ok(StoreBinding {
        result: layer("result"),
        target,
    })
}

/// 官方 `storeValue` / `storeData` 的回调体：`result` 存返回值，`success` 存 1 / 0。
/// 数据目标读出整条标签、按路径写进数值再写回；写不进去时官方吞掉异常，这里同样不报。
///
/// The callback body of official `storeValue` / `storeData`: `result` stores the return
/// value and `success` stores 1 or 0. A data target reads the whole tag, writes the number
/// at the path and writes the tag back; vanilla swallows a failed write, and so does this.
fn apply_store(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    store: &StoreBinding,
    success: bool,
    result: i32,
) {
    let GlobalPort::Direct(global) = port else {
        return;
    };
    let value = if store.result {
        result
    } else {
        i32::from(success)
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
                    display: auto.then(|| global.scoreboard().format_player_name(name)),
                };
                global
                    .scoreboard_mut()
                    .set_score(&holder, objective, value, region);
            }
        }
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
        }
        StoreTarget::Data {
            source,
            path,
            number,
            scale,
        } => {
            let Ok(mut root) = data_source::read(global, region, source) else {
                return;
            };
            let tag = number.tag(value, *scale);
            for leaf in path.get_mut(&mut root) {
                *leaf = tag.clone();
            }
            let _ = data_source::write(global, region, source, &root);
        }
    }
    global.publish(region);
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

    /// 排队端口拿不到 `Global`，`store` 存不进去：和 main 一样报 `command.failed`，
    /// 不能静默跑完链尾却什么都不存。
    ///
    /// The queued port has no `Global`, so `store` cannot write: report `command.failed`
    /// like main did instead of silently running the tail and storing nothing.
    #[test]
    fn a_store_on_the_queued_port_reports_instead_of_dropping() {
        let (_, mut region, id) = world_with("Kitten", 2);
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
            &mut region,
            id,
            &parsed,
        );
        assert!(outcome.is_err(), "storing is impossible on the queued port");
        assert_ne!(
            region.chunks.block(BlockPos::new(4, -60, 6)),
            Some(mc_bamboo_data::blocks::STONE),
            "the failing store layer stops the chain like main's error"
        );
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
}
