//! `/stopwatch` 和它背后的全服秒表，官方 `StopwatchCommand`、`Stopwatch`、`Stopwatches`。
//!
//! 秒表量的是**真实时间**（官方 `Util.getMillis()`，单调钟），不是游戏刻：暂停、卡顿都照走。
//! 每只秒表记「创建时刻」和「之前累计的毫秒数」，读数是两者之和。存档只写读数
//! （`data/minecraft/stopwatches.dat` 里 `stopwatches: {<id>: long}`），读回时把创建时刻
//! 重置成现在，所以关服期间不计时。
//!
//! `/stopwatch` and the server-wide stopwatches behind it: the official
//! `StopwatchCommand`, `Stopwatch` and `Stopwatches`. A stopwatch measures **real time**
//! (`Util.getMillis()`, a monotonic clock), not game ticks, so pauses and lag still count.
//! Each one keeps its creation time and the milliseconds accumulated before that; the
//! reading is their sum. Only the reading is saved (`stopwatches: {<id>: long}` in
//! `data/minecraft/stopwatches.dat`) and loading resets the creation time to now, so no
//! time passes while the server is down.

use std::{collections::BTreeMap, sync::OnceLock, time::Instant};

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

use crate::command::CommandWorld;
use crate::{
    command::feedback::{self, CommandFail, fail, fail_with},
    global::Global,
    inbound::PlayerId,
};

/// 官方 `Stopwatches.currentTime()` → `Util.getMillis()`：进程内单调的毫秒数。
///
/// The official `Stopwatches.currentTime()`, i.e. `Util.getMillis()`: monotonic
/// milliseconds within this process.
pub(crate) fn current_time() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    i64::try_from(elapsed).unwrap_or(i64::MAX)
}

/// 官方 `Stopwatch` record。
///
/// The official `Stopwatch` record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stopwatch {
    creation_time: i64,
    accumulated_elapsed_time: i64,
}

impl Stopwatch {
    fn started_at(creation_time: i64) -> Self {
        Self {
            creation_time,
            accumulated_elapsed_time: 0,
        }
    }

    /// `elapsedMilliseconds(currentTime)`，按 Java `long` 回绕。
    ///
    /// `elapsedMilliseconds(currentTime)`, wrapping like a Java `long`.
    fn elapsed_milliseconds(self, current_time: i64) -> i64 {
        self.accumulated_elapsed_time
            .wrapping_add(current_time.wrapping_sub(self.creation_time))
    }

    /// `elapsedSeconds(currentTime)`：毫秒数除以 `1000.0`。
    ///
    /// `elapsedSeconds(currentTime)`: the milliseconds divided by `1000.0`.
    pub(crate) fn elapsed_seconds(self, current_time: i64) -> f64 {
        self.elapsed_milliseconds(current_time) as f64 / 1000.0
    }
}

/// 官方 `Stopwatches`：标识符到秒表，全服一份。
///
/// The official `Stopwatches`: identifier to stopwatch, one map per server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Stopwatches {
    stopwatches: BTreeMap<String, Stopwatch>,
    /// 这一局改过表或者是从文件读回来的：官方 `setDirty` 之后哪怕表空了也要写一次空表。
    ///
    /// The table was changed this session or came from a file: after vanilla's
    /// `setDirty` an emptied table is still written once.
    touched: bool,
}

impl Stopwatches {
    pub(crate) fn get(&self, id: &str) -> Option<Stopwatch> {
        self.stopwatches.get(id).copied()
    }

    /// `add`：已经有同名秒表时返回 false，不覆盖。
    ///
    /// `add`: false, without overwriting, when the id is taken.
    fn add(&mut self, id: &str, stopwatch: Stopwatch) -> bool {
        if self.stopwatches.contains_key(id) {
            return false;
        }
        self.stopwatches.insert(id.to_owned(), stopwatch);
        self.touched = true;
        true
    }

    /// `update(id, old -> new Stopwatch(now))`：重新开始计时，累计清零。
    ///
    /// `update(id, old -> new Stopwatch(now))`: restart from zero.
    fn restart(&mut self, id: &str, current_time: i64) -> bool {
        match self.stopwatches.get_mut(id) {
            Some(stopwatch) => {
                *stopwatch = Stopwatch::started_at(current_time);
                self.touched = true;
                true
            }
            None => false,
        }
    }

    fn remove(&mut self, id: &str) -> bool {
        let removed = self.stopwatches.remove(id).is_some();
        self.touched |= removed;
        removed
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.stopwatches.is_empty()
    }

    /// 官方 `isDirty`：表不空就要存（读数一直在变），改过之后清空的表也要写一次。
    /// Bamboo 的存盘每次全量写，所以改过就一直写。
    ///
    /// The official `isDirty`: a non-empty map always needs saving, as readings keep
    /// changing, and a map emptied by a change is written too. Bamboo saves in full
    /// every time, so once touched it keeps being written.
    pub(crate) fn needs_saving(&self) -> bool {
        self.touched || !self.stopwatches.is_empty()
    }

    /// 官方 `pack` 过 `CODEC`：`{stopwatches: {<id>: 已经过的毫秒数}}`，键按 `TreeMap` 排序。
    ///
    /// The official `pack` through `CODEC`: `{stopwatches: {<id>: elapsed millis}}` with
    /// the keys in `TreeMap` order.
    pub(crate) fn to_tag(&self, current_time: i64) -> Tag {
        let entries = self
            .stopwatches
            .iter()
            .map(|(id, stopwatch)| {
                (
                    id.clone(),
                    Tag::Long(stopwatch.elapsed_milliseconds(current_time)),
                )
            })
            .collect();
        Tag::Compound(vec![("stopwatches".to_owned(), Tag::Compound(entries))])
    }

    /// 官方 `unpack`：每只秒表从现在重新起算，存档里的读数变成累计值。
    /// 形状不对的整份丢掉，和官方解码失败一样。
    ///
    /// The official `unpack`: every stopwatch restarts now with the saved reading as its
    /// accumulated time. A malformed tag is dropped whole, like a failed official decode.
    pub(crate) fn from_tag(tag: &Tag, current_time: i64) -> Self {
        let mut result = Self {
            touched: true,
            ..Self::default()
        };
        let Tag::Compound(root) = tag else {
            return result;
        };
        let Some((_, Tag::Compound(entries))) = root.iter().find(|(key, _)| key == "stopwatches")
        else {
            return result;
        };
        for (id, value) in entries {
            let Some(accumulated) = long_value(value) else {
                return Self::default();
            };
            result.stopwatches.insert(
                qualified(id),
                Stopwatch {
                    creation_time: current_time,
                    accumulated_elapsed_time: accumulated,
                },
            );
        }
        result
    }
}

/// `Codec.LONG`：任意数值标签。
fn long_value(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Byte(value) => Some(i64::from(*value)),
        Tag::Short(value) => Some(i64::from(*value)),
        Tag::Int(value) => Some(i64::from(*value)),
        Tag::Long(value) => Some(*value),
        Tag::Float(value) => Some(*value as i64),
        Tag::Double(value) => Some(*value as i64),
        _ => None,
    }
}

/// `Identifier.toString()`：没写命名空间时是 `minecraft:`。
///
/// `Identifier.toString()`: a missing namespace is `minecraft:`.
pub(crate) fn qualified(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

fn id_argument(parsed: &ParsedCommand) -> Result<String, CommandFail> {
    parsed
        .get("id")
        .and_then(Value::as_str)
        .map(qualified)
        .ok_or_else(|| fail("command.failed"))
}

/// `ERROR_DOES_NOT_EXIST`。
pub(crate) fn does_not_exist(id: &str) -> CommandFail {
    fail_with("commands.stopwatch.does_not_exist", [id.to_owned().into()])
}

/// `/stopwatch create <id>`，官方 `createStopwatch`。
///
/// `/stopwatch create <id>`, the official `createStopwatch`.
pub(crate) fn create(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let id = id_argument(parsed)?;
    if !global
        .stopwatches
        .add(&id, Stopwatch::started_at(current_time()))
    {
        return Err(fail_with(
            "commands.stopwatch.already_exists",
            [id.clone().into()],
        ));
    }
    global.publish(region);
    let message = Component::translate("commands.stopwatch.create.success", [id.into()]);
    feedback::success(region, source, message, true);
    Ok(())
}

/// `/stopwatch query <id> [scale]`，官方 `queryStopwatch`：返回值是 `(int)(秒数 * scale)`。
///
/// `/stopwatch query <id> [scale]`, the official `queryStopwatch`: the result is
/// `(int)(seconds * scale)`.
pub(crate) fn query(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let id = id_argument(parsed)?;
    let scale = parsed
        .get("scale")
        .and_then(Value::as_double)
        .unwrap_or(1.0);
    let stopwatch = global
        .stopwatches
        .get(&id)
        .ok_or_else(|| does_not_exist(&id))?;
    let seconds = stopwatch.elapsed_seconds(current_time());
    let message = Component::translate("commands.stopwatch.query", [id.into(), seconds.into()]);
    feedback::success(region, source, message, true);
    // Java 的 `(int) double`：截断并夹到 `int` 范围，NaN 是 0；Rust 的 `as` 相同。
    // Java's `(int) double` truncates and saturates, with NaN as 0, exactly like `as`.
    feedback::set_result((seconds * scale) as i32);
    Ok(())
}

/// `/stopwatch restart <id>`，官方 `restartStopwatch`。
///
/// `/stopwatch restart <id>`, the official `restartStopwatch`.
pub(crate) fn restart(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let id = id_argument(parsed)?;
    if !global.stopwatches.restart(&id, current_time()) {
        return Err(does_not_exist(&id));
    }
    global.publish(region);
    let message = Component::translate("commands.stopwatch.restart.success", [id.into()]);
    feedback::success(region, source, message, true);
    Ok(())
}

/// `/stopwatch remove <id>`，官方 `removeStopwatch`。
///
/// `/stopwatch remove <id>`, the official `removeStopwatch`.
pub(crate) fn remove(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let id = id_argument(parsed)?;
    if !global.stopwatches.remove(&id) {
        return Err(does_not_exist(&id));
    }
    global.publish(region);
    let message = Component::translate("commands.stopwatch.remove.success", [id.into()]);
    feedback::success(region, source, message, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_is_the_accumulated_time_plus_the_time_since_creation() {
        let stopwatch = Stopwatch {
            creation_time: 1_000,
            accumulated_elapsed_time: 250,
        };
        assert_eq!(stopwatch.elapsed_milliseconds(3_000), 2_250);
        assert_eq!(stopwatch.elapsed_seconds(3_000), 2.25);
    }

    #[test]
    fn add_restart_and_remove_follow_the_official_map() {
        let mut all = Stopwatches::default();
        assert!(all.add("minecraft:a", Stopwatch::started_at(0)));
        assert!(!all.add("minecraft:a", Stopwatch::started_at(5)));
        assert!(all.restart("minecraft:a", 700));
        assert_eq!(
            all.get("minecraft:a").unwrap().elapsed_milliseconds(900),
            200
        );
        assert!(!all.restart("minecraft:b", 0));
        assert!(all.remove("minecraft:a"));
        assert!(!all.remove("minecraft:a"));
        assert!(all.is_empty());
    }

    #[test]
    fn saving_keeps_the_reading_and_loading_restarts_the_clock() {
        let mut all = Stopwatches::default();
        all.add("minecraft:b", Stopwatch::started_at(100));
        all.add("bamboo:a", Stopwatch::started_at(400));
        let tag = all.to_tag(1_000);
        assert_eq!(
            tag,
            Tag::Compound(vec![(
                "stopwatches".to_owned(),
                Tag::Compound(vec![
                    ("bamboo:a".to_owned(), Tag::Long(600)),
                    ("minecraft:b".to_owned(), Tag::Long(900)),
                ])
            )])
        );
        let loaded = Stopwatches::from_tag(&tag, 50_000);
        assert_eq!(
            loaded
                .get("minecraft:b")
                .unwrap()
                .elapsed_milliseconds(50_500),
            1_400
        );
        assert!(Stopwatches::from_tag(&Tag::Int(1), 0).is_empty());
    }

    /// 存档里的读数是任意 `long`：官方 `elapsedMilliseconds` 按 Java `long` 回绕，
    /// 不能在存盘或 `query` 时溢出 panic。
    ///
    /// A saved reading is any `long`: the official `elapsedMilliseconds` wraps like a Java
    /// `long`, so saving or querying must not panic on overflow.
    #[test]
    fn a_huge_saved_reading_wraps_like_a_java_long() {
        let tag = Tag::Compound(vec![(
            "stopwatches".to_owned(),
            Tag::Compound(vec![("minecraft:a".to_owned(), Tag::Long(i64::MAX))]),
        )]);
        let loaded = Stopwatches::from_tag(&tag, 0);
        assert_eq!(
            loaded.to_tag(5),
            Tag::Compound(vec![(
                "stopwatches".to_owned(),
                Tag::Compound(vec![("minecraft:a".to_owned(), Tag::Long(i64::MIN + 4))]),
            )])
        );
    }

    fn placed(region: &crate::region::Region) -> bool {
        region
            .chunks
            .block(mc_bamboo_core::BlockPos::new(4, -60, 6))
            == Some(mc_bamboo_data::blocks::STONE)
    }

    #[test]
    fn commands_drive_the_table_and_execute_reads_it() {
        use crate::command::{on_command, tests::world_with};
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let run = |global: &mut Global, region: &mut crate::region::Region, line: &str| {
            on_command(global, region, id, line, None);
        };
        run(&mut global, &mut region, "stopwatch create a");
        assert!(global.stopwatches.get("minecraft:a").is_some());
        assert!(global.stopwatches.needs_saving());
        run(
            &mut global,
            &mut region,
            "execute if stopwatch a ..-1 run setblock 4 -60 6 stone",
        );
        assert!(!placed(&region), "a fresh stopwatch is not below zero");
        run(
            &mut global,
            &mut region,
            "execute if stopwatch minecraft:a 0.. run setblock 4 -60 6 stone",
        );
        assert!(placed(&region), "a fresh stopwatch reads at least zero");
        run(
            &mut global,
            &mut region,
            "execute store result storage minecraft:t v int 1 run stopwatch query a 0",
        );
        assert_eq!(
            global.command_storage.get("minecraft:t"),
            Tag::Compound(vec![("v".to_owned(), Tag::Int(0))]),
            "scale 0 makes the query return 0"
        );
        run(&mut global, &mut region, "stopwatch restart a");
        run(&mut global, &mut region, "stopwatch remove a");
        assert!(global.stopwatches.get("minecraft:a").is_none());
        assert!(
            global.stopwatches.needs_saving(),
            "an emptied table is written once"
        );
    }
}
