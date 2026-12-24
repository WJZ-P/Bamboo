//! `/function`、`/return`、`/schedule`（官方 `FunctionCommand`、`ReturnCommand`、
//! `ScheduleCommand`）。函数体的执行在 `datapack::exec`。
//!
//! `/function`, `/return` and `/schedule` (official `FunctionCommand`, `ReturnCommand`
//! and `ScheduleCommand`). Function bodies run in `datapack::exec`.

use std::sync::Arc;

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::{NbtPath, Tag};
use mc_bamboo_protocol::text::Component;

use crate::command::CommandWorld;
use crate::{
    command::{
        self,
        data_source::{self, Kind, Source},
        feedback::{self, CommandFail, fail, fail_with},
        select, source,
    },
    datapack::{
        self,
        exec::{self, Bound, Callback, TailMode, TailResult},
        library::{self, EntryKind, Function},
        schedule,
    },
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 官方给函数名、计划事件 id、包名这些参数挂了服务端补全（`SUGGEST_FUNCTION` 等），命令树里
/// 这些节点统一带 `minecraft:ask_server`；候选内容在 `datapack_suggestions` 里产生。
///
/// The official tree attaches server-side suggestions to function names, schedule ids
/// and pack names (`SUGGEST_FUNCTION` and friends), so those nodes all carry
/// `minecraft:ask_server`; `datapack_suggestions` produces the candidates.
pub(crate) const SUGGESTION: &str = "minecraft:ask_server";

/// 官方 `ComponentUtils.formatList`：各项之间是 `", "`。
///
/// Official `ComponentUtils.formatList`: entries are separated by `", "`.
pub(crate) fn format_list(entries: impl IntoIterator<Item = Component>) -> Component {
    let mut entries = entries.into_iter().peekable();
    let Some(first) = entries.next() else {
        return Component::text("");
    };
    if entries.peek().is_none() {
        return first;
    }
    let mut list = Component::text("").extra(first);
    for entry in entries {
        list = list.extra(Component::text(", ")).extra(entry);
    }
    list
}

/// 一个 `FunctionArgument` 解出来的东西：名字（不带 `#`）、是不是标签、函数表。
///
/// What one `FunctionArgument` resolves to: the name (without `#`), whether it is a tag,
/// and the functions.
pub(crate) struct Named {
    pub name: String,
    pub tag: bool,
    pub functions: Arc<[Arc<Function>]>,
}

/// 官方 `FunctionArgument.Result`：函数不存在报 `arguments.function.unknown`；标签不存在
/// 是空表（`ServerFunctionLibrary.getTag` 从不返回 null，所以 `tag.unknown` 实际报不出来）。
///
/// Official `FunctionArgument.Result`: a missing function is `arguments.function.unknown`;
/// a missing tag is the empty list (`ServerFunctionLibrary.getTag` never returns null, so
/// `tag.unknown` cannot actually be reported).
pub(crate) fn named(region: &Region, text: &str) -> Result<Named, CommandFail> {
    crate::advancement_rewards::with_library(region, |library| {
        if let Some(name) = text.strip_prefix('#') {
            return Ok(Named {
                name: name.to_owned(),
                tag: true,
                functions: library.tag(name),
            });
        }
        let function = library
            .function(text)
            .ok_or_else(|| fail_with("arguments.function.unknown", [text.to_owned().into()]))?;
        Ok(Named {
            name: text.to_owned(),
            tag: false,
            functions: Arc::from([Arc::clone(function)]),
        })
    })
}

fn argument(region: &Region, parsed: &ParsedCommand, name: &str) -> Result<Named, CommandFail> {
    let text = parsed
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    named(region, text)
}

/// 官方 `TagType.getName()`。
///
/// Official `TagType.getName()`.
fn type_name(tag: &Tag) -> &'static str {
    match tag {
        Tag::Byte(_) => "BYTE",
        Tag::Short(_) => "SHORT",
        Tag::Int(_) => "INT",
        Tag::Long(_) => "LONG",
        Tag::Float(_) => "FLOAT",
        Tag::Double(_) => "DOUBLE",
        Tag::ByteArray(_) => "BYTE[]",
        Tag::String(_) => "STRING",
        Tag::List(_) => "LIST",
        Tag::Compound(_) => "COMPOUND",
        Tag::IntArray(_) => "INT[]",
        Tag::LongArray(_) => "LONG[]",
    }
}

/// `with block|entity|storage <source>` 的数据源。三种来源的参数都叫 `source`，按值的
/// 类型分。
///
/// The data source of `with block|entity|storage <source>`. All three name their
/// argument `source`; the value's type tells them apart.
fn data_target(
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    value: &Value,
) -> Result<Source, CommandFail> {
    let mut target = Source {
        kind: Kind::Storage,
        block: None,
        entity: None,
        storage: None,
    };
    if let Some(selector) = value.as_entity() {
        target.kind = Kind::Entity;
        target.entity = Some(select::one_target(
            region,
            id,
            source::level(region, id),
            selector,
        )?);
    } else if let Some(coordinates) = value.as_block_pos() {
        target.kind = Kind::Block;
        target.block = Some(BlockPos::containing(source::position(
            coordinates,
            source::of(region, id),
        )));
    } else {
        target.storage = Some(
            value
                .as_str()
                .ok_or_else(|| fail("command.failed"))?
                .to_owned(),
        );
    }
    Ok(target)
}

/// 函数的参数：没有、内联的复合标签，或者 `with` 从数据源读（官方
/// `FunctionCustomExecutor.arguments`）。
///
/// The function arguments: none, an inline compound, or read from a data source by
/// `with` (official `FunctionCustomExecutor.arguments`).
fn arguments(
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<Option<Tag>, CommandFail> {
    if let Some(inline) = parsed.get("arguments").and_then(Value::as_nbt) {
        return Ok(Some(inline.clone()));
    }
    let Some(value) = parsed.get("source") else {
        return Ok(None);
    };
    let target = data_target(region, id, value)?;
    let whole = data_source::read_view_in(region, &target).map_err(fail)?;
    let Some(path_text) = parsed.get("path").and_then(Value::as_str) else {
        return Ok(Some(whole));
    };
    // 官方 `FunctionCommand.getArgumentTag`：路径要正好取到一个复合标签。
    // Official `FunctionCommand.getArgumentTag`: the path must select exactly one compound.
    let path = NbtPath::parse(path_text).map_err(|_| fail("command.failed"))?;
    let found = path.get(&whole);
    match found.as_slice() {
        [tag @ Tag::Compound(_)] => Ok(Some((*tag).clone())),
        [other] => Err(fail_with(
            "commands.function.error.argument_not_compound",
            [type_name(other).into()],
        )),
        [] => Err(fail_with(
            "arguments.nbtpath.nothing_found",
            [path
                .not_found_prefix(&whole)
                .unwrap_or(path_text)
                .to_owned()
                .into()],
        )),
        _ => Err(fail("commands.data.get.multiple")),
    }
}

/// 官方 `FunctionCommand.queueFunctions`。`original` 是发起命令的来源自己的回调
/// （`execute store` 才有）。
///
/// Official `FunctionCommand.queueFunctions`. `original` is the callback of the calling
/// source itself (present only under `execute store`).
fn queue(
    functions: &[Arc<Function>],
    arguments: Option<&Tag>,
    sender: Bound,
    returning: bool,
    original: Callback,
) -> Result<(), CommandFail> {
    let function_source = sender.silenced();
    // 官方 `decorateOutputIfNeeded`。
    let decorate = |function: &Arc<Function>, next: Callback| {
        if sender.silent {
            next
        } else {
            exec::signal(sender, Arc::clone(function), next)
        }
    };
    // 官方 `instantiateAndQueueFunctions`。
    let call = |function: &Arc<Function>, callback: Callback, return_parent: bool| {
        let body = function.instantiate(arguments).map_err(|failure| {
            fail_with(
                "commands.function.instantiationFailure",
                [function.id.to_string().into(), failure.message.into()],
            )
        })?;
        exec::queue_call(&function.id, body, function_source, callback, return_parent);
        Ok::<(), CommandFail>(())
    };
    if returning {
        // 官方 `queueFunctionsAsReturn`。
        let combined = exec::chain(original, exec::frame_callback());
        for function in functions {
            call(function, decorate(function, combined), true)?;
        }
        exec::queue_fallthrough();
        return Ok(());
    }
    // 官方 `queueFunctionsNoReturn`。
    if functions.len() == 1 || original == Callback::EMPTY {
        for function in functions {
            call(function, decorate(function, original), false)?;
        }
        return Ok(());
    }
    let (partial, sum) = exec::accumulator();
    for function in functions {
        call(function, decorate(function, partial), false)?;
    }
    exec::queue_total(sum, original);
    Ok(())
}

/// 官方 `FunctionCommand.FunctionCustomExecutor.runGuarded`。
///
/// Official `FunctionCommand.FunctionCustomExecutor.runGuarded`.
pub(crate) fn function(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    // 这条路在 `#tick` 里每刻要走很多遍，所以不分配：单个函数只加一次引用计数、借成一个
    // 元素的切片（不为它建 `Arc<[_]>`），名字不复制；反馈的文本组件只在来源不静默时才建
    // （函数里的来源都是静默的）。
    // `#tick` takes this path many times a tick, so it allocates nothing: a single
    // function costs one reference count and is borrowed as a one-element slice (no
    // `Arc<[_]>` is built for it), the name is not copied, and the feedback component is
    // only built for a source that is not silent (sources inside functions always are).
    let text = parsed
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let (single, tagged);
    let functions: &[Arc<Function>] = match text.strip_prefix('#') {
        Some(tag) => {
            tagged = crate::advancement_rewards::with_library(region, |library| library.tag(tag));
            &tagged
        }
        None => {
            single = crate::advancement_rewards::with_library(region, |library| {
                library.function(text).cloned()
            })
            .ok_or_else(|| fail_with("arguments.function.unknown", [text.to_owned().into()]))?;
            std::slice::from_ref(&single)
        }
    };
    if functions.is_empty() {
        let name = text.strip_prefix('#').unwrap_or(text).to_owned();
        return Err(fail_with(
            "commands.function.scheduled.no_functions",
            [name.into()],
        ));
    }
    let arguments = arguments(region, id, parsed)?;
    let sender = Bound::current(region, id);
    if !feedback::is_silent() {
        let message = match functions {
            [only] => Component::translate(
                "commands.function.scheduled.single",
                [only.id.to_string().into()],
            ),
            many => Component::translate(
                "commands.function.scheduled.multiple",
                [format_list(
                    many.iter()
                        .map(|function| Component::text(function.id.to_string())),
                )
                .into()],
            ),
        };
        feedback::success(region, id, message, true);
    }
    let mode = exec::tail_mode();
    exec::in_context(port, region, |port, region| {
        if !mode.wants_result {
            return queue(
                functions,
                arguments.as_ref(),
                sender,
                mode.returning,
                Callback::EMPTY,
            );
        }
        let (callback, slot) = exec::slot();
        if !mode.returning {
            // `execute store ... run function`：这里只排好调用（官方 `runGuarded` 对每个
            // 来源都先做这一段），`/execute` 等全部来源排完再依次就地跑完、把返回值交给
            // `store`（设计稿第 4 节）。
            // `execute store ... run function`: only queue the call here (vanilla
            // `runGuarded` does this part for every source first); `/execute` runs the
            // calls in place one by one after all sources and hands each return value to
            // `store` (design section 4).
            return exec::stage(slot, || {
                queue(functions, arguments.as_ref(), sender, false, callback)
            });
        }
        // `return run function` 下面挂着 `store`：就地跑完。
        // `return run function` with a `store` waiting: run it in place.
        let mut outcome = Ok(());
        exec::run_in_place(port, region, None, |_, _| {
            outcome = queue(
                functions,
                arguments.as_ref(),
                sender,
                mode.returning,
                callback,
            );
        });
        exec::publish_result(slot);
        outcome
    })
}

/// 官方 `ReturnCommand.ReturnValueCustomExecutor`。
///
/// Official `ReturnCommand.ReturnValueCustomExecutor`.
pub(crate) fn return_value(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    _id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let value = parsed
        .get("value")
        .and_then(Value::as_integer)
        .ok_or_else(|| fail("command.failed"))?;
    returned(region, true, value);
    Ok(())
}

/// 官方 `ReturnCommand.ReturnFailCustomExecutor`。
///
/// Official `ReturnCommand.ReturnFailCustomExecutor`.
pub(crate) fn return_fail(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    _id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    returned(region, false, 0);
    Ok(())
}

/// `sender.callback().onResult`、`frame.returnSuccess|Failure`、`frame.discard` 三步。
///
/// The three steps `sender.callback().onResult`, `frame.returnSuccess|Failure` and
/// `frame.discard`.
fn returned(region: &mut Region, success: bool, value: i32) {
    if exec::tail_mode().wants_result {
        exec::set_result(TailResult::Returned(success, value));
    }
    exec::frame_return(region, success, value);
    exec::discard_frame();
}

/// 官方 `ReturnCommand.ReturnFromCommandCustomModifier`：先丢掉当前帧剩下的命令，再以
/// 「返回」模式执行 `run` 后面的命令。
///
/// Official `ReturnCommand.ReturnFromCommandCustomModifier`: drop the rest of the current
/// frame, then run the command after `run` in return mode.
pub(crate) fn return_run(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    exec::discard_frame();
    let reparsed;
    let tail: &ParsedCommand = match (&parsed.run_parsed, parsed.run_command.as_deref()) {
        (Some(tail), _) => tail,
        (None, Some(line)) => {
            reparsed = command::region_commands(region)
                .graph
                .parse(line, source::level(region, id))
                .map_err(|failure| feedback::fail_parse(line, &failure.error, failure.cursor))?;
            &reparsed
        }
        (None, None) => return Err(fail("command.unknown.command")),
    };
    let custom = library::kind_of(tail) == EntryKind::Custom;
    let actions = &command::region_commands(region).actions;
    let action = actions.get(tail.action).copied().flatten();
    let mode = TailMode {
        returning: true,
        ..exec::tail_mode()
    };
    if !custom {
        exec::increment_cost();
    }
    feedback::take_result();
    let outcome = exec::with_tail_mode(mode, || {
        command::run_compiled(port, region, id, tail, action)
    });
    // `return run` 的帧当场就要返回值；只交给主控的全局类命令在岛上仍按 1 算（已知差异）。
    // The frame of `return run` needs its value now; a global command only handed to the
    // master still counts as 1 on the island (a known difference).
    feedback::take_pending();
    // `function`、`return`、`execute` 自己把结果交给帧；普通命令的结果在这里交：成功时是
    // 命令自己的返回值（没给时按 1），抛错时是 `(false, 0)`（官方 `ContextChain.runExecutable`）。
    // `function`, `return` and `execute` hand their result to the frame themselves; a
    // plain command's result is handed over here: its own return value on success (1 when
    // it gave none) and `(false, 0)` on an exception (official `ContextChain.runExecutable`).
    if !custom {
        let result = feedback::take_result();
        match &outcome {
            Ok(()) => exec::frame_return(region, true, result.unwrap_or(1)),
            Err(_) => exec::frame_return(region, false, 0),
        }
    }
    outcome
}

/// 官方 `ScheduleCommand.schedule`，`replace` 为真（缺省和 `replace` 字面量）。
///
/// Official `ScheduleCommand.schedule` with `replace` (the default and the `replace`
/// literal).
pub(crate) fn schedule_replace(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    schedule_function(global, region, id, parsed, true)
}

/// 官方 `ScheduleCommand.schedule`，`append`。
///
/// Official `ScheduleCommand.schedule` with `append`.
pub(crate) fn schedule_append(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    schedule_function(global, region, id, parsed, false)
}

fn schedule_function(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    replace: bool,
) -> Result<(), CommandFail> {
    let time = parsed
        .get("time")
        .and_then(Value::as_time)
        .ok_or_else(|| fail("command.failed"))?;
    if time == 0 {
        return Err(fail("commands.schedule.same_tick"));
    }
    let named = argument(region, parsed, "function")?;
    let tick_time = global.time().0 + i64::from(time);
    let (schedule_id, callback, key) = if named.tag {
        (
            format!("#{}", named.name),
            schedule::Callback::Tag(named.name.clone()),
            "commands.schedule.created.tag",
        )
    } else {
        if named.functions.iter().any(|function| function.is_macro()) {
            return Err(fail("commands.schedule.macro"));
        }
        (
            named.name.clone(),
            schedule::Callback::Function(named.name.clone()),
            "commands.schedule.created.function",
        )
    };
    let queue = &mut global.packs.schedule;
    if replace {
        queue.remove(&schedule_id);
    }
    queue.schedule(&schedule_id, tick_time, callback);
    let message = Component::translate(key, [named.name.into(), time.into(), tick_time.into()]);
    feedback::success(region, id, message, true);
    // 官方 `ScheduleCommand.schedule` 返回 `Math.floorMod(到期刻, Integer.MAX_VALUE)`。
    // Official `ScheduleCommand.schedule` returns `Math.floorMod(due tick, Integer.MAX_VALUE)`.
    feedback::set_result(tick_time.rem_euclid(i64::from(i32::MAX)) as i32);
    Ok(())
}

/// 官方 `ScheduleCommand.remove`。
///
/// Official `ScheduleCommand.remove`.
pub(crate) fn schedule_clear(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = parsed
        .get("function")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?
        .to_owned();
    let count = global.packs.schedule.remove(&name);
    if count == 0 {
        return Err(fail_with(
            "commands.schedule.cleared.failure",
            [name.into()],
        ));
    }
    let message = Component::translate(
        "commands.schedule.cleared.success",
        [(count as i32).into(), name.into()],
    );
    feedback::success(region, id, message, true);
    // 官方 `ScheduleCommand.remove` 返回取消的计划数。
    // Official `ScheduleCommand.remove` returns the number of schedules removed.
    feedback::set_count(count);
    Ok(())
}

/// 触发到期的计划事件（官方 `TimerQueue.tick`，在主世界 `tickTime` 把游戏时间加一之后）。
///
/// Fire due scheduled events (official `TimerQueue.tick`, right after the overworld's
/// `tickTime` advanced the game time).
pub(crate) fn tick_schedule(global: &mut Global, region: &mut Region) {
    // 多岛时到期的事件由 `World::deliver_due_functions` 发给各岛，不在主控上跑。
    // With several islands `World::deliver_due_functions` hands due events to the
    // islands; they do not run on the master.
    if global.functions_on_islands {
        return;
    }
    if !global.packs.schedule.has_due(global.time().0) {
        return;
    }
    // 这一刻到期的全部事件是一批，整份快照只在最后发布一次。触发的函数可能再排事件，
    // 所以每次只取一个。
    // Every event due this tick is one batch with a single full publish at the end. A
    // fired function may schedule more, so one event is taken at a time.
    datapack::exec::batch(&mut GlobalPort::Direct(global), region, |port, region| {
        loop {
            let GlobalPort::Direct(global) = port else {
                return;
            };
            let Some(functions) = pop_due(global) else {
                return;
            };
            datapack::run_all(port, region, &functions);
        }
    });
}

/// 取出下一个到期的计划事件要跑的函数（触发时才按名字查，官方 `FunctionCallback.handle`
/// / `FunctionTagCallback.handle`；函数已经不在了就是空表）。
///
/// Take the functions of the next due scheduled event (looked up by name when it fires,
/// official `FunctionCallback.handle` / `FunctionTagCallback.handle`; a function that is
/// gone gives the empty list).
pub(crate) fn pop_due(global: &mut Global) -> Option<Arc<[Arc<Function>]>> {
    let now = global.time().0;
    let callback = global.packs.schedule.pop_due(now)?;
    let library = &global.packs.data.functions;
    Some(match callback {
        schedule::Callback::Function(name) => library
            .function(&name)
            .map(|function| Arc::from([Arc::clone(function)]))
            .unwrap_or_else(|| Arc::from([])),
        schedule::Callback::Tag(name) => library.tag(&name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_official_ask_server_marker_is_unchanged() {
        assert_eq!(SUGGESTION, "minecraft:ask_server");
    }
}
