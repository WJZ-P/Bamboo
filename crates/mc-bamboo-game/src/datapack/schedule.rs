//! `/schedule` 的事件队列（官方 `TimerQueue<MinecraftServer>`）。
//!
//! The event queue of `/schedule` (official `TimerQueue<MinecraftServer>`).

use std::collections::{BTreeMap, BTreeSet};

use mc_bamboo_nbt::Tag;

/// 到时间要跑什么（官方 `FunctionCallback` / `FunctionTagCallback`）。只记名字，触发时
/// 再查函数库，所以重载以后指向新版本。
///
/// What runs when the time comes (official `FunctionCallback` / `FunctionTagCallback`).
/// Only the name is kept and the library is consulted on trigger, so a reload is picked
/// up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Callback {
    Function(String),
    Tag(String),
}

impl Callback {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Function(_) => "minecraft:function",
            Self::Tag(_) => "minecraft:function_tag",
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Function(id) | Self::Tag(id) => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Event {
    id: String,
    callback: Callback,
}

/// 官方 `TimerQueue`：事件按（触发时间，序号）排序；同一个 id 在同一个时间只能有一个。
///
/// Official `TimerQueue`: events are ordered by (trigger time, sequence number), and one
/// id may have only one event at a given time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TimerQueue {
    queue: BTreeMap<(i64, u64), Event>,
    /// 官方 `events` 表的键：`(id, 触发时间)`。
    ///
    /// The keys of the official `events` table: `(id, trigger time)`.
    keys: BTreeSet<(String, i64)>,
    sequence: u64,
    /// 排过事件（或者从存档读到过事件）：存档时才写 `scheduled_events.dat`。
    ///
    /// An event was scheduled at some point (or read from the save): only then is
    /// `scheduled_events.dat` written.
    touched: bool,
}

impl TimerQueue {
    /// 官方 `TimerQueue.schedule`。
    ///
    /// Official `TimerQueue.schedule`.
    pub(crate) fn schedule(&mut self, id: &str, time: i64, callback: Callback) {
        if !self.keys.insert((id.to_owned(), time)) {
            return;
        }
        self.touched = true;
        self.sequence += 1;
        self.queue.insert(
            (time, self.sequence),
            Event {
                id: id.to_owned(),
                callback,
            },
        );
    }

    /// 官方 `TimerQueue.remove`：去掉这个 id 的全部事件，返回个数。
    ///
    /// Official `TimerQueue.remove`: drop every event of this id and return how many.
    pub(crate) fn remove(&mut self, id: &str) -> usize {
        // 官方数的是 `events.row(id)` 的大小，包括迟到事件留下的键（见 `pop_due`）。
        // The official count is the size of `events.row(id)`, including keys left behind
        // by late events (see `pop_due`).
        let count = self.keys.iter().filter(|(key, _)| key == id).count();
        self.queue.retain(|_, event| event.id != id);
        self.keys.retain(|(key, _)| key != id);
        count
    }

    /// 官方 `TimerQueue.tick` 的一步：取出一个到期的事件。
    ///
    /// One step of official `TimerQueue.tick`: take one due event.
    pub(crate) fn pop_due(&mut self, now: i64) -> Option<Callback> {
        let (&key, _) = self.queue.first_key_value()?;
        if key.0 > now {
            return None;
        }
        let event = self.queue.remove(&key)?;
        // 官方这里是 `events.remove(event.id, currentTick)`：用的是当前时间而不是事件的
        // 触发时间。两者只在事件迟到时不同（读档后时间跳过了它），那时这个键留在表里，
        // 同一个 id 再排到同一个时间会被当成重复。照样做。
        // The official code calls `events.remove(event.id, currentTick)`, with the
        // current time rather than the event's trigger time. They differ only for late
        // events (time jumped past them after loading); the key then stays behind and
        // rescheduling the same id at that time counts as a duplicate. Kept as is.
        self.keys.remove(&(event.id, now));
        Some(event.callback)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// 有没有到期的事件。每刻问一次，没有时不用为计划事件借世界。
    ///
    /// Whether an event is due. Asked every tick; without one the world need not be
    /// borrowed for scheduled events.
    pub(crate) fn has_due(&self, now: i64) -> bool {
        self.queue
            .first_key_value()
            .is_some_and(|(key, _)| key.0 <= now)
    }

    /// 官方 `TimerQueue.getEventsIds`：`events.rowKeySet()`，去重的全部事件 id。
    /// 存档里迟到的事件也留在 `keys` 里，和官方一样照样列进补全。
    ///
    /// Official `TimerQueue.getEventsIds`: `events.rowKeySet()`, every event id once.
    /// Keys left behind by late events after a load stay in `keys` and are listed too,
    /// just as in vanilla.
    pub(crate) fn event_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.keys.iter().map(|(id, _)| id.clone()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub(crate) fn touched(&self) -> bool {
        self.touched
    }

    /// 官方 `TimerQueue.CODEC`（`Packed`）：`{events: [{trigger_time, id, callback: {type, id}}]}`，
    /// 按（触发时间，序号）排序。
    ///
    /// Official `TimerQueue.CODEC` (`Packed`): `{events: [{trigger_time, id, callback:
    /// {type, id}}]}`, sorted by (trigger time, sequence number).
    pub(crate) fn to_tag(&self) -> Tag {
        let events = self
            .queue
            .iter()
            .map(|(&(time, _), event)| {
                Tag::Compound(vec![
                    ("trigger_time".to_owned(), Tag::Long(time)),
                    ("id".to_owned(), Tag::String(event.id.clone())),
                    (
                        "callback".to_owned(),
                        Tag::Compound(vec![
                            (
                                "type".to_owned(),
                                Tag::String(event.callback.type_name().to_owned()),
                            ),
                            ("id".to_owned(), Tag::String(event.callback.id().to_owned())),
                        ]),
                    ),
                ])
            })
            .collect();
        Tag::Compound(vec![("events".to_owned(), Tag::List(events))])
    }

    /// 读回官方格式；认不出来的事件跳过。
    ///
    /// Read the official format back; unrecognised events are skipped.
    pub(crate) fn from_tag(tag: &Tag) -> Self {
        let mut queue = Self::default();
        let Some(Tag::List(events)) = field(tag, "events") else {
            return queue;
        };
        for event in events {
            let (Some(Tag::Long(time)), Some(Tag::String(id)), Some(callback)) = (
                field(event, "trigger_time"),
                field(event, "id"),
                field(event, "callback"),
            ) else {
                continue;
            };
            let (Some(Tag::String(kind)), Some(Tag::String(target))) =
                (field(callback, "type"), field(callback, "id"))
            else {
                continue;
            };
            let callback = match kind.as_str() {
                "minecraft:function" | "function" => Callback::Function(target.clone()),
                "minecraft:function_tag" | "function_tag" => Callback::Tag(target.clone()),
                _ => continue,
            };
            queue.schedule(id, *time, callback);
        }
        queue
    }
}

fn field<'a>(tag: &'a Tag, name: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(id: &str) -> Callback {
        Callback::Function(id.to_owned())
    }

    #[test]
    fn events_fire_by_time_then_by_insertion() {
        let mut queue = TimerQueue::default();
        queue.schedule("a:late", 30, function("a:late"));
        queue.schedule("a:first", 20, function("a:first"));
        queue.schedule("a:second", 20, function("a:second"));
        assert_eq!(queue.pop_due(19), None);
        assert_eq!(queue.pop_due(20), Some(function("a:first")));
        assert_eq!(queue.pop_due(20), Some(function("a:second")));
        assert_eq!(queue.pop_due(20), None);
        assert_eq!(queue.pop_due(31), Some(function("a:late")));
        assert!(queue.is_empty());
    }

    #[test]
    fn the_same_id_and_time_is_scheduled_once_and_remove_counts_all_times() {
        let mut queue = TimerQueue::default();
        queue.schedule("a:f", 10, function("a:f"));
        queue.schedule("a:f", 10, function("a:f"));
        queue.schedule("a:f", 12, function("a:f"));
        queue.schedule("#a:t", 10, Callback::Tag("a:t".to_owned()));
        assert_eq!(queue.remove("a:f"), 2);
        assert_eq!(queue.remove("a:f"), 0);
        assert_eq!(queue.pop_due(10), Some(Callback::Tag("a:t".to_owned())));
    }

    #[test]
    fn the_saved_form_round_trips_in_order() {
        let mut queue = TimerQueue::default();
        queue.schedule("a:b", 7, function("a:b"));
        queue.schedule("#a:t", 5, Callback::Tag("a:t".to_owned()));
        queue.schedule("a:a", 7, function("a:a"));
        let mut read = TimerQueue::from_tag(&queue.to_tag());
        assert_eq!(read.pop_due(9), Some(Callback::Tag("a:t".to_owned())));
        assert_eq!(read.pop_due(9), Some(function("a:b")));
        assert_eq!(read.pop_due(9), Some(function("a:a")));
    }

    #[test]
    fn has_due_only_reports_events_that_are_ready() {
        let mut queue = TimerQueue::default();
        assert!(!queue.has_due(100));
        queue.schedule("a:later", 30, function("a:later"));
        queue.schedule("a:first", 20, function("a:first"));
        assert!(!queue.has_due(19));
        assert!(queue.has_due(20));
        assert!(queue.has_due(25));
        assert_eq!(queue.pop_due(20), Some(function("a:first")));
        // 取走 20 的事件后，只剩 30 的，29 还不到期。
        // After the 20 event is taken only the 30 one is left, so 29 is not due yet.
        assert!(!queue.has_due(20));
        assert!(!queue.has_due(29));
        assert!(queue.has_due(30));
    }

    #[test]
    fn touched_starts_false_and_turns_on_when_scheduled_or_loaded() {
        let mut queue = TimerQueue::default();
        assert!(!queue.touched());
        queue.schedule("a:f", 10, function("a:f"));
        assert!(queue.touched());
        // 从存档读到事件也算 touched：写盘时要把它们接着写回去。
        // Reading events from a save also marks it touched: they are written back.
        let saved = TimerQueue::from_tag(&queue.to_tag());
        assert!(saved.touched());
        // 一个空存档不写盘：官方的空 TimerQueue 也不是 dirty。
        // An empty save is not written: the official empty TimerQueue is not dirty.
        let empty = Tag::Compound(vec![("events".to_owned(), Tag::List(vec![]))]);
        assert!(!TimerQueue::from_tag(&empty).touched());
    }
}
