//! `/time`。语法和反馈跟官方 `TimeCommand` 一致。
//!
//! 时间标记和时间线缺省是核心包里的那几条；包改了时间线时按本世界冻结下来的时间线表找。
//!
//! `/time`. The grammar and feedback match official `TimeCommand`.
//!
//! The time markers and timelines default to the core pack's; when packs changed timelines they
//! come from this world's frozen timeline table.

use mc_bamboo_command::{ParsedCommand, Value, argument::suggest_identifier};
use mc_bamboo_core::DimId;
use mc_bamboo_data::{dimension::DimensionFacts, registries::world_clock, timeline::TimelineSet};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::feedback::{self, CommandFail, fail, fail_with},
    global::{Clock, Global},
    inbound::PlayerId,
    region::Region,
};

const ASK_SERVER: &str = "minecraft:ask_server";
const OVERWORLD: &str = "minecraft:overworld";
const THE_END: &str = "minecraft:the_end";
const DAY_PERIOD: i64 = 24_000;

/// 官方 `Timelines` 里挂在主世界时钟上、能执行的时间标记。
///
/// Time markers from official `Timelines` that can be executed on the overworld clock.
struct Marker {
    name: &'static str,
    ticks: i64,
    /// `show_in_commands`。不显示的标记仍然可以执行。
    ///
    /// `show_in_commands`. Hidden markers can still be executed.
    show: bool,
}

const MARKERS: &[Marker] = &[
    Marker {
        name: "minecraft:day",
        ticks: 1000,
        show: true,
    },
    Marker {
        name: "minecraft:noon",
        ticks: 6000,
        show: true,
    },
    Marker {
        name: "minecraft:night",
        ticks: 13000,
        show: true,
    },
    Marker {
        name: "minecraft:midnight",
        ticks: 18000,
        show: true,
    },
    Marker {
        name: "minecraft:wake_up_from_sleep",
        ticks: 0,
        show: false,
    },
    Marker {
        name: "minecraft:roll_village_siege",
        ticks: 18000,
        show: false,
    },
];

struct Timeline {
    name: &'static str,
    /// `None` 表示没有周期，官方 `Optional.empty()`。
    ///
    /// `None` means no period, official `Optional.empty()`.
    period: Option<i64>,
}

/// 注册表顺序跟官方 `minecraft:timeline` 一致，全部挂在主世界时钟上。
///
/// Registry order matches official `minecraft:timeline`. All of them use the overworld clock.
const TIMELINES: &[Timeline] = &[
    Timeline {
        name: "minecraft:day",
        period: Some(DAY_PERIOD),
    },
    Timeline {
        name: "minecraft:early_game",
        period: None,
    },
    Timeline {
        name: "minecraft:moon",
        period: Some(DAY_PERIOD * 8),
    },
    Timeline {
        name: "minecraft:villager_schedule",
        period: Some(DAY_PERIOD),
    },
];

pub(crate) const SUGGESTION: &str = ASK_SERVER;

struct MarkerInfo<'a> {
    name: &'a str,
    clock: &'a str,
    ticks: i64,
    period: Option<i64>,
    show: bool,
}

struct TimelineInfo<'a> {
    name: &'a str,
    clock: &'a str,
    period: Option<i64>,
}

fn markers(set: Option<&TimelineSet>) -> impl Iterator<Item = MarkerInfo<'_>> {
    let core = if set.is_none() { MARKERS } else { &[] };
    core.iter()
        .map(|marker| MarkerInfo {
            name: marker.name,
            clock: OVERWORLD,
            ticks: marker.ticks,
            period: Some(DAY_PERIOD),
            show: marker.show,
        })
        .chain(
            set.into_iter()
                .flat_map(|set| &set.timelines)
                .flat_map(|timeline| {
                    timeline.markers.iter().map(|marker| MarkerInfo {
                        name: &marker.key,
                        clock: &timeline.clock,
                        ticks: i64::from(marker.ticks),
                        period: timeline.period.map(i64::from),
                        show: marker.show_in_commands,
                    })
                }),
        )
}

fn timelines(set: Option<&TimelineSet>) -> impl Iterator<Item = TimelineInfo<'_>> {
    let core = if set.is_none() { TIMELINES } else { &[] };
    core.iter()
        .map(|timeline| TimelineInfo {
            name: timeline.name,
            clock: OVERWORLD,
            period: timeline.period,
        })
        .chain(
            set.into_iter()
                .flat_map(|set| &set.timelines)
                .map(|timeline| TimelineInfo {
                    name: &timeline.key,
                    clock: &timeline.clock,
                    period: timeline.period.map(i64::from),
                }),
        )
}

/// 命令执行时用本世界这一代数据。 / Commands read this world's current generation.
fn world_set(global: &Global) -> Option<&TimelineSet> {
    global
        .packs
        .data
        .bound
        .registries
        .as_ref()
        .and_then(|registries| registries.timelines.as_deref())
}

pub(crate) fn suggest_markers(arguments: &[(String, Value)], lower: &str, out: &mut Vec<String>) {
    let clock = clock_name(arguments);
    let active = mc_bamboo_data::timeline::active();
    let set = active.as_ref().and_then(|world| world.timelines.as_deref());
    for marker in markers(set) {
        if marker.show && marker.clock == clock {
            suggest_identifier(marker.name, lower, out);
        }
    }
}

pub(crate) fn suggest_timelines(arguments: &[(String, Value)], lower: &str, out: &mut Vec<String>) {
    let clock = clock_name(arguments);
    let active = mc_bamboo_data::timeline::active();
    let set = active.as_ref().and_then(|world| world.timelines.as_deref());
    for timeline in timelines(set) {
        if timeline.clock == clock {
            suggest_identifier(timeline.name, lower, out);
        }
    }
}

fn notify_jump(global: &mut Global, clock: &str, previous: i64, time: i64) {
    let dim = if clock == THE_END {
        DimId::End
    } else {
        DimId::Overworld
    };
    crate::plugin::world_events::time(global, dim, previous, time);
}

pub(crate) fn set_time(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    let ticks = required_time(parsed)?;
    let previous = {
        let clock = clock_mut(global, name)?;
        if clock.total_ticks == i64::from(ticks) {
            return Err(fail_with(
                "commands.time.set.already_at_time",
                [name.into(), TranslateArg::from(ticks)],
            ));
        }
        let previous = clock.total_ticks;
        clock.set_total_ticks(i64::from(ticks));
        previous
    };
    notify_jump(global, name, previous, i64::from(ticks));
    publish(global, region, name);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.set.absolute",
            [TranslateArg::from(name), ticks.into()],
        ),
        true,
    );
    // 官方 `setTotalTicks` 返回设定的刻数。
    // Official `setTotalTicks` returns the ticks it set.
    feedback::set_result(ticks);
    Ok(())
}

pub(crate) fn add_time(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    let ticks = required_time(parsed)?;
    let (previous, total) = {
        let clock = clock_mut(global, name)?;
        let previous = clock.total_ticks;
        clock.add_ticks(i64::from(ticks));
        (previous, clock.total_ticks)
    };
    notify_jump(global, name, previous, total);
    publish(global, region, name);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.set.absolute",
            [TranslateArg::from(name), total.into()],
        ),
        true,
    );
    // 官方 `addTime` 返回加完以后的总刻数（`wrapTime`）。
    // Official `addTime` returns the total ticks afterwards (`wrapTime`).
    feedback::set_result(wrap_time(total));
    Ok(())
}

pub(crate) fn set_marker(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    let marker_name = required_text(parsed, "timemarker")?;
    let marker = markers(world_set(global))
        .find(|marker| marker.name == marker_name && marker.clock == name);
    let Some((ticks, period)) = marker.map(|marker| (marker.ticks, marker.period)) else {
        return Err(fail_with(
            "commands.time.no_time_marker_found",
            [marker_name.into(), name.into()],
        ));
    };
    let (previous, total) = {
        let clock = clock_mut(global, name)?;
        if occurs_at(clock.total_ticks, ticks, period) {
            return Err(fail_with(
                "commands.time.set.already_at_time_marker",
                [name.into(), marker_name.into()],
            ));
        }
        let previous = clock.total_ticks;
        clock.set_total_ticks(resolve_marker(previous, ticks, period));
        (previous, clock.total_ticks)
    };
    notify_jump(global, name, previous, total);
    publish(global, region, name);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.set.time_marker",
            [TranslateArg::from(name), marker_name.into()],
        ),
        true,
    );
    // 官方 `setTimeToTimeMarker` 返回跳到标记以后的总刻数。
    // Official `setTimeToTimeMarker` returns the total ticks after moving to the marker.
    feedback::set_result(wrap_time(total));
    Ok(())
}

pub(crate) fn pause(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    set_paused(global, region, id, parsed, true)
}

pub(crate) fn resume(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    set_paused(global, region, id, parsed, false)
}

pub(crate) fn set_rate(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    let rate = parsed
        .get("rate")
        .and_then(Value::as_float)
        .ok_or_else(|| fail("command.failed"))?;
    {
        let clock = clock_mut(global, name)?;
        if clock.rate.to_bits() == rate.to_bits() {
            return Err(fail_with(
                "commands.time.rate.already_same",
                [name.into(), TranslateArg::from(rate)],
            ));
        }
        clock.set_rate(rate);
    }
    publish(global, region, name);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.rate",
            [TranslateArg::from(name), rate.into()],
        ),
        true,
    );
    // 官方 `setRate` 返回 1。
    // Official `setRate` returns 1.
    feedback::set_result(1);
    Ok(())
}

pub(crate) fn query_time(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    let total = clock_ref(global, name)?.total_ticks;
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.query.absolute",
            [TranslateArg::from(name), total.into()],
        ),
        false,
    );
    feedback::set_result(wrap_time(total));
    Ok(())
}

pub(crate) fn query_gametime(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = parsed;
    feedback::success(
        region,
        id,
        Component::translate("commands.time.query.gametime", [global.time().0.into()]),
        false,
    );
    feedback::set_result(wrap_time(global.time().0));
    Ok(())
}

pub(crate) fn query_timeline(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let (timeline, total) = timeline_total(global, parsed, region.current())?;
    let current = match timeline.period {
        Some(period) => total % period,
        None => total,
    };
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.query.timeline",
            [TranslateArg::from(timeline.name), current.into()],
        ),
        false,
    );
    feedback::set_result(wrap_time(current));
    Ok(())
}

pub(crate) fn query_repetition(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let (timeline, total) = timeline_total(global, parsed, region.current())?;
    let count = timeline
        .period
        .map(|period| (total / period) as i32)
        .unwrap_or(0);
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.time.query.timeline.repetitions",
            [
                TranslateArg::from(timeline.name),
                TranslateArg::from(i64::from(count)),
            ],
        ),
        false,
    );
    feedback::set_result(wrap_time(i64::from(count)));
    Ok(())
}

fn timeline_total<'a>(
    global: &'a Global,
    parsed: &ParsedCommand,
    dim: DimId,
) -> Result<(TimelineInfo<'a>, i64), CommandFail> {
    let name = clock_for(&parsed.arguments, dim)?;
    let timeline_name = required_text(parsed, "timeline")?;
    let timeline = timelines(world_set(global))
        .find(|timeline| timeline.name == timeline_name)
        .ok_or_else(|| fail("command.failed"))?;
    if name != timeline.clock {
        return Err(fail_with(
            "commands.time.wrong_timeline_for_clock",
            [timeline.name.into(), name.into()],
        ));
    }
    let total = clock_ref(global, name)?.total_ticks;
    Ok((timeline, total))
}

fn set_paused(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    paused: bool,
) -> Result<(), CommandFail> {
    let name = clock_for(&parsed.arguments, region.current())?;
    {
        let clock = clock_mut(global, name)?;
        if clock.paused == paused {
            let key = if paused {
                "commands.time.pause.already_paused"
            } else {
                "commands.time.pause.already_running"
            };
            return Err(fail_with(key, [TranslateArg::from(name)]));
        }
        clock.set_paused(paused);
    }
    publish(global, region, name);
    let key = if paused {
        "commands.time.pause"
    } else {
        "commands.time.resume"
    };
    feedback::success(
        region,
        id,
        Component::translate(key, [TranslateArg::from(name)]),
        true,
    );
    // 官方 `setPaused` 返回 1。
    // Official `setPaused` returns 1.
    feedback::set_result(1);
    Ok(())
}

/// 官方 `ServerClockManager.modifyClock`：改哪个时钟就只发哪个，流速按
/// 全局的 `advance_time` 规则算。
///
/// Official `ServerClockManager.modifyClock`: send only the changed clock,
/// with a rate derived from the global `advance_time` rule.
fn publish(global: &Global, region: &mut Region, name: &str) {
    let Some(clock) = global.clock_named(name).copied() else {
        return;
    };
    let advance_time = global.rules().bool(mc_bamboo_data::gamerules::ADVANCE_TIME);
    if name == THE_END {
        region.broadcast_clock(global.time(), world_clock::THE_END, clock, advance_time);
    } else {
        region.broadcast_time(global.time(), clock, advance_time);
    }
}

fn clock_name(arguments: &[(String, Value)]) -> &str {
    named_clock(arguments).unwrap_or(OVERWORLD)
}

/// 命令里写的时钟。
///
/// The clock written in the command.
fn named_clock(arguments: &[(String, Value)]) -> Option<&str> {
    arguments
        .iter()
        .find(|(name, _)| name == "clock")
        .and_then(|(_, value)| value.as_str())
}

/// 这条命令改 / 查的时钟：写了就是它，没写是来源所在维度的缺省时钟（官方
/// `TimeCommand.getDefaultClock`：`source.getLevel()` 的 `DimensionType.defaultClock()`，没有
/// 时报 `commands.time.no_default_clock`，参数是维度类型的名字）。
///
/// The clock this command changes or reads: the written one, otherwise the default
/// clock of the source's dimension (official `TimeCommand.getDefaultClock`:
/// `DimensionType.defaultClock()` of `source.getLevel()`, failing with
/// `commands.time.no_default_clock` and the dimension type's name when there is none).
fn clock_for(arguments: &[(String, Value)], dim: DimId) -> Result<&str, CommandFail> {
    if let Some(name) = named_clock(arguments) {
        return Ok(name);
    }
    if super::command_world::broken(super::command_world::DimBreak::TimeOverworldClock) {
        return Ok(OVERWORLD);
    }
    DimensionFacts::of(dim).default_clock.ok_or_else(|| {
        fail_with(
            "commands.time.no_default_clock",
            [TranslateArg::from(dim.key())],
        )
    })
}

fn clock_mut<'a>(global: &'a mut Global, name: &str) -> Result<&'a mut Clock, CommandFail> {
    global
        .clock_named_mut(name)
        .ok_or_else(|| fail("command.failed"))
}

fn clock_ref<'a>(global: &'a Global, name: &str) -> Result<&'a Clock, CommandFail> {
    global
        .clock_named(name)
        .ok_or_else(|| fail("command.failed"))
}

fn required_time(parsed: &ParsedCommand) -> Result<i32, CommandFail> {
    parsed
        .get("time")
        .and_then(Value::as_time)
        .ok_or_else(|| fail("command.failed"))
}

fn required_text<'a>(parsed: &'a ParsedCommand, name: &str) -> Result<&'a str, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))
}

/// 官方 `TimeCommand.wrapTime`：`Math.toIntExact(ticks % Integer.MAX_VALUE)`（余数随被除数的符号）。
///
/// Official `TimeCommand.wrapTime`: `Math.toIntExact(ticks % Integer.MAX_VALUE)` (the
/// remainder takes the dividend's sign).
fn wrap_time(ticks: i64) -> i32 {
    (ticks % i64::from(i32::MAX)) as i32
}

/// 官方 `ClockTimeMarker.occursAt`：没有周期时比总刻数，有周期时比周期内的刻。
///
/// Official `ClockTimeMarker.occursAt`: the total ticks without a period, the ticks within the
/// period otherwise.
fn occurs_at(total: i64, ticks: i64, period: Option<i64>) -> bool {
    match period {
        Some(period) => ticks == total % period,
        None => ticks == total,
    }
}

/// 官方 `ClockTimeMarker.resolveTimeToMoveTo`：没有周期时直接跳到标记的刻；有周期时往前走到
/// 下一次出现（`durationToNext`）。
///
/// Official `ClockTimeMarker.resolveTimeToMoveTo`: straight to the marker's ticks without a
/// period, else forward to its next occurrence (`durationToNext`).
fn resolve_marker(total: i64, ticks: i64, period: Option<i64>) -> i64 {
    let Some(period) = period else {
        return ticks;
    };
    let from = total % period;
    let duration = ticks - from;
    let step = if duration > 0 {
        duration
    } else {
        period + duration
    };
    total.wrapping_add(step)
}
