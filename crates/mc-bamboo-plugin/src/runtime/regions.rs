//! 1.4 的维度、规则、出生点、区块票、区域和合岛。
//! 1.4 dimensions, rules, spawn, chunk tickets, regions and island merging.
#![allow(clippy::too_many_arguments)]
use super::{
    anywhere::anywhere,
    args::{self, Receipt, Result, act, bits, check, one, rows, run, sized},
    fault::traced,
    places,
};
use crate::{
    HookTable, Merge, Registration,
    abi::{self, Handle, Status},
};
use std::sync::atomic::Ordering;

/// 一张票、一次等待最多这么大的半径，边长 65 块。 / Radius of one ticket or wait, 65 chunks across.
const RADIUS: i32 = 32;
/// 等区块最多等一小时。 / Chunk waits last at most an hour.
const PATIENCE: u32 = 72_000;
/// 一次最多合这么多人的岛。 / Players whose islands are borrowed together.
const TOGETHER: u32 = 8;
/// 合岛时并出来的一个值最多这么长。 / Length limit of one value combined at a merge.
const MERGED: usize = 1 << 20;

defaults! {
    /// 契约七里维度、规则、区块票、区域那几个，和十里的 `run_together`。
    /// The dimension, rule, ticket and region part of section 7, plus `run_together` of
    /// section 10.
    pub trait RegionsContext(&mut self) {
        /// 读主控快照，任何回调。名字不认识返回 `NOT_FOUND`。
        /// Reads the master's snapshot in any callback; `NOT_FOUND` for an unknown name.
        fn game_rule(dim: Handle, name: &str) -> String;
        /// 排进主控队列。值不对返回 `INVALID`。 / Queued to the master; `INVALID` for a bad value.
        fn set_game_rule(dim: Handle, name: &str, value: &str) -> ();
        /// 读主控快照。 / Reads the master's snapshot.
        fn world_spawn() -> abi::SpawnPoint;
        /// 排进主控队列。 / Queued to the master.
        fn set_world_spawn(at: abi::SpawnPoint) -> ();
        /// `keep` 时票留给插件，否则回调返回就放。返回票。
        /// The ticket stays with the plugin when `keep`, else it ends with the callback.
        fn when_loaded(dim: Handle, x: i32, z: i32, radius: i32, timeout: u32, keep: bool, receipt: Receipt) -> Handle;
        /// `level` 是 `TICKET_*`。 / `level` is one of `TICKET_*`.
        fn acquire_chunk_ticket_at(plugin: usize, dim: Handle, x: i32, z: i32, radius: i32, level: u8, persist: bool) -> Handle;
        /// 自己的，连存档里找回来的。 / Own tickets, including those restored from the save.
        fn chunk_tickets(plugin: usize) -> Vec<abi::ChunkTicket>;
        /// 任何回调，下一刻生效。 / Any callback; effective next tick.
        fn watch_region(plugin: usize, area: abi::Area, flags: u32, user: u64) -> Handle;
        /// 只认自己的。 / Own regions only.
        fn unwatch_region(plugin: usize, region: Handle) -> ();
        /// 从 `low` 到 `high`（都含）碰不碰得到这个插件圈的区域，给 `listen_in` 筛事件。
        /// Whether `low` to `high`, both inclusive, touches one of this plugin's regions; filters
        /// `listen_in` events.
        fn in_region(plugin: usize, dim: Handle, low: abi::BlockPos, high: abi::BlockPos) -> bool;
        /// 微秒。 / Microseconds.
        fn island_time_left() -> u32;
        /// 只等这几个人的岛。 / Waits for these players' islands only.
        fn run_together(players: &[abi::Uuid], delay: u32, receipt: Receipt) -> ();
    }
}

defaults! {
    /// 任何线程都能问的维度资料和运行状况，读已发布的快照。
    /// Dimension facts and metrics, readable on any thread from published snapshots.
    pub trait RegionsAnywhere(&self): Send + Sync {
        /// 注册名。 / Registry name.
        fn dimension_key(dim: Handle) -> String;
        /// 没有返回 `NOT_FOUND`。 / `NOT_FOUND` when there is none.
        fn find_dimension(key: &str) -> Handle;
        /// 全部维度。 / Every dimension.
        fn dimensions() -> Vec<Handle>;
        /// 资料。 / Its facts.
        fn dimension_info(dim: Handle) -> abi::DimensionInfo;
        /// 运行状况。 / How the server is doing.
        fn server_metrics() -> abi::ServerMetrics;
        /// `<世界>/data/bamboo_plugins/<插件 id>` 的绝对路径，`plugin` 是插件 id。目录由宿主锁好世界后
        /// 建，还没建过的当场建；世界不存盘返回 `UNAVAILABLE`。
        /// Absolute path of `<world>/data/bamboo_plugins/<plugin id>`, with `plugin` the id. The host
        /// creates it once the world is locked, or here on first use; `UNAVAILABLE` for a world
        /// that is not saved.
        fn world_directory(plugin: &str) -> String;
    }
}

pub(crate) unsafe extern "C" fn dimension_key(dim: Handle, out: *mut abi::TextBuffer) -> Status {
    unsafe {
        args::blob(out, || {
            anywhere(|hooks, _| hooks.regions().dimension_key(dim))
        })
    }
}
pub(crate) unsafe extern "C" fn find_dimension(key: abi::Str, out: *mut Handle) -> Status {
    unsafe {
        one(out, || {
            let key = args::name(key)?;
            anywhere(|hooks, _| hooks.regions().find_dimension(key))
        })
    }
}
pub(crate) unsafe extern "C" fn dimensions(
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            anywhere(|hooks, _| hooks.regions().dimensions())
        })
    }
}
pub(crate) unsafe extern "C" fn dimension_info(
    dim: Handle,
    out: *mut abi::DimensionInfo,
    size: u32,
) -> Status {
    unsafe {
        sized(out, size, || {
            anywhere(|hooks, _| hooks.regions().dimension_info(dim))
        })
    }
}
pub(crate) unsafe extern "C" fn server_metrics(out: *mut abi::ServerMetrics, size: u32) -> Status {
    unsafe {
        sized(out, size, || {
            anywhere(|hooks, _| hooks.regions().server_metrics())
        })
    }
}
#[cold]
fn unsaved() -> Status {
    crate::fail!(UNAVAILABLE, "this world is not saved")
}
pub(crate) unsafe extern "C" fn world_directory(out: *mut abi::TextBuffer) -> Status {
    unsafe {
        args::blob(out, || {
            // `on_load` 里还没有 `HookTable`，世界目录由装载器带进来。
            // There is no `HookTable` during `on_load`; the loader carries the world directory.
            let loading = args::loading(|frame| {
                let world = frame.world.as_deref().ok_or_else(unsaved)?;
                let path = crate::world_directory(world, frame.plugin.id());
                path.into_os_string()
                    .into_string()
                    .map_err(|_| crate::fail!(UNAVAILABLE, "the world directory is not UTF-8"))
            });
            match loading {
                Err(Status::NO_CONTEXT) => anywhere(|hooks, plugin| {
                    let id = hooks.plugins()[plugin].id();
                    hooks.regions().world_directory(id)
                }),
                answer => answer,
            }
        })
    }
}
pub(crate) unsafe extern "C" fn game_rule(
    dim: Handle,
    name: abi::Str,
    out: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(out, || {
            let name = args::name(name)?;
            run(|ctx, _| ctx.game_rule(dim, name))
        })
    }
}
pub(crate) unsafe extern "C" fn set_game_rule(
    dim: Handle,
    name: abi::Str,
    value: abi::Str,
) -> Status {
    act(|ctx, _| {
        let (name, value) = unsafe { (args::name(name)?, args::name(value)?) };
        ctx.set_game_rule(dim, name, value)
    })
}
pub(crate) unsafe extern "C" fn world_spawn(out: *mut abi::SpawnPoint) -> Status {
    unsafe { one(out, || run(|ctx, _| ctx.world_spawn())) }
}
pub(crate) extern "C" fn set_world_spawn(at: abi::SpawnPoint) -> Status {
    act(|ctx, _| ctx.set_world_spawn(args::spawn_point(at)?))
}

/// 一片区块。 / A square of chunks.
fn square(x: i32, z: i32, radius: i32) -> Result<()> {
    args::chunk(x, z)?;
    check(
        (0..=RADIUS).contains(&radius),
        (),
        "the radius is not between 0 and 32",
    )
}
pub(crate) unsafe extern "C" fn when_loaded(
    dim: Handle,
    x: i32,
    z: i32,
    radius: i32,
    timeout: u32,
    ticket: *mut Handle,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        square(x, z, radius)?;
        check(
            (1..=PATIENCE).contains(&timeout),
            (),
            "the timeout is not between 1 and 72,000 ticks",
        )?;
        let ticket = unsafe { ticket.as_mut() };
        let held = Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.when_loaded(dim, x, z, radius, timeout, ticket.is_some(), receipt)
        })?;
        if let Some(ticket) = ticket {
            *ticket = held;
        }
        Ok(())
    })
}
pub(crate) unsafe extern "C" fn acquire_chunk_ticket_at(
    dim: Handle,
    x: i32,
    z: i32,
    radius: i32,
    level: u8,
    persist: u8,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            square(x, z, radius)?;
            check(
                level <= abi::TICKET_ENTITIES,
                (),
                "there is no such TICKET_* level",
            )?;
            let persist = args::switch(persist)?;
            run(|ctx, plugin| {
                ctx.acquire_chunk_ticket_at(plugin, dim, x, z, radius, level, persist)
            })
        })
    }
}
pub(crate) unsafe extern "C" fn chunk_tickets(
    out: *mut abi::ChunkTicket,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            run(|ctx, plugin| ctx.chunk_tickets(plugin))
        })
    }
}

pub(crate) unsafe extern "C" fn watch_region(
    area: abi::Area,
    flags: u32,
    user: u64,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            let (area, _) = args::area(area)?;
            let known = abi::WATCH_CROSSING | abi::WATCH_ASK | abi::WATCH_LISTEN_ONLY;
            let flags = bits(flags, known)?;
            // 只圈范围的不报进出，两样写在一起说不通。
            // A listen-only region reports no crossings, so the two contradict each other.
            check(
                flags == abi::WATCH_LISTEN_ONLY
                    || flags != 0 && flags & abi::WATCH_LISTEN_ONLY == 0,
                (),
                "no WATCH_* flag, or WATCH_LISTEN_ONLY together with another",
            )?;
            run(|ctx, plugin| ctx.watch_region(plugin, area, flags, user))
        })
    }
}
pub(crate) extern "C" fn unwatch_region(region: Handle) -> Status {
    act(|ctx, plugin| ctx.unwatch_region(plugin, region))
}
pub(crate) unsafe extern "C" fn listen_in(
    kind: u16,
    priority: u8,
    flags: u8,
    call: Option<abi::ListenerFn>,
    user: u64,
) -> Status {
    traced!(args::status(args::loading(|frame| {
        // 进出区域本来就只报给圈的人，照平常的登记。
        // Crossings already go to the region's owner only, so they register as usual.
        let within = kind != abi::REGION_CROSS;
        let call = call.ok_or_else(|| crate::fail!(INVALID, "there is no function to call"))?;
        check(
            places::located(kind)
                && priority <= abi::MONITOR
                && flags & !abi::IGNORE_CANCELLED == 0,
            (),
            "an event without a position, or a priority or flag that does not exist",
        )?;
        let registration = Registration {
            plugin: frame.index,
            kind,
            priority,
            flags,
            call,
            user,
            within,
        };
        let pending = frame
            .registrations
            .as_mut()
            .ok_or_else(|| crate::fail!(NO_CONTEXT, "listeners are registered in on_load"))?;
        pending.push(registration);
        Ok(())
    })))
}
pub(crate) unsafe extern "C" fn island_time_left(micros: *mut u32) -> Status {
    unsafe { one(micros, || run(|ctx, _| ctx.island_time_left())) }
}

pub(crate) unsafe extern "C" fn run_together(
    players: *const abi::Uuid,
    count: u32,
    delay: u32,
    user: u64,
    call: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        let players = unsafe { args::list(players, count, TOGETHER) }?;
        check(!players.is_empty(), (), "there are no players")?;
        Receipt::give(plugin, user, call, retired, |receipt| {
            ctx.run_together(players, delay, receipt)
        })
    })
}
pub(crate) unsafe extern "C" fn retire_reason(out: *mut u8) -> Status {
    unsafe {
        one(out, || {
            args::kind(super::RETIRED)?;
            super::retire_reason()
                .map(|reason| reason as u8)
                .ok_or(Status::UNAVAILABLE)
        })
    }
}
pub(crate) unsafe extern "C" fn on_islands_merged(
    slot: u64,
    call: Option<abi::MergeFn>,
    user: u64,
) -> Status {
    traced!(args::status(args::loading(|frame| {
        let call = call.ok_or_else(|| crate::fail!(INVALID, "there is no function to call"))?;
        // 一个槽只有一种并法。 / One slot has one way to be combined.
        check(
            frame.merges.iter().all(|merge| merge.slot != slot),
            (),
            "this slot already has a way to be merged",
        )?;
        frame.merges.push(Merge {
            plugin: frame.index,
            slot,
            call,
            user,
        });
        Ok(())
    })))
}

/// 这条记录里有没有哪一处在 `plugin` 圈的区域里，爆炸、活塞这类带格子列表的把列表也算上。
/// Whether any position of this record is inside a region of `plugin`, including the cell list of
/// explosions, pistons and the like.
///
/// # Safety
/// `event` 指向一份完整的 `kind` 记录。 / `event` points to a whole record of `kind`.
pub(super) unsafe fn reaches(
    kind: u16,
    event: *const u8,
    plugin: usize,
    ctx: &mut dyn super::Context,
) -> bool {
    let mut dimension = 0;
    let here = unsafe {
        places::any(kind, event, |dim, low, high| {
            dimension = dim;
            ctx.in_region(plugin, dim, low, high).unwrap_or(false)
        })
    };
    if here {
        return true;
    }
    let cells: Vec<_> = (0..ctx.event_block_count().unwrap_or(0))
        .filter_map(|index| ctx.event_block(index))
        .collect();
    let mut inside = |low, high| ctx.in_region(plugin, dimension, low, high).unwrap_or(false);
    let edge = |pick: fn(i32, i32) -> i32| {
        cells.iter().copied().reduce(|a, b| abi::BlockPos {
            x: pick(a.x, b.x),
            y: pick(a.y, b.y),
            z: pick(a.z, b.z),
        })
    };
    // 整片都不沾边的，不用一格格问。 / Skip the cells when even their bounds touch nothing.
    match (edge(i32::min), edge(i32::max)) {
        (Some(low), Some(high)) => inside(low, high) && cells.iter().any(|&at| inside(at, at)),
        _ => false,
    }
}

impl HookTable {
    /// 给插件 `plugin` 编一个新的区块票句柄，编完了是 `None`。
    /// A new chunk ticket handle for `plugin`, `None` once they run out.
    pub fn next_ticket(&self, plugin: usize) -> Option<Handle> {
        let owner = u32::try_from(plugin).ok()?.checked_add(1)?;
        let serials = &self.plugins().get(plugin)?.next_ticket;
        let serial = u32::try_from(serials.fetch_add(1, Ordering::Relaxed)).ok()?;
        Some((u64::from(owner) << 32) | u64::from(serial.checked_add(1)?))
    }

    /// 合岛时问插件一个槽留什么。没答上来是 `None`，留接收岛的。
    /// Ask a plugin what one slot keeps when islands merge; `None` when it gave no answer and the
    /// receiving island's value stays.
    pub fn merge_slot(&self, merge: Merge, kept: &str, dropped: &str) -> Option<String> {
        let mut bytes = vec![0u8; (kept.len() + dropped.len()).max(256)];
        let mut len = 0;
        // 岛正拼到一半，什么都借不出去。 / The islands are half joined; there is nothing to lend.
        let status = self.callback(merge.plugin, super::MERGE, &mut (), None, || {
            loop {
                let mut out = abi::TextBuffer {
                    ptr: bytes.as_mut_ptr(),
                    capacity: bytes.len(),
                    len: 0,
                };
                let status = unsafe {
                    (merge.call)(
                        merge.slot,
                        abi::Str::borrowed(kept),
                        abi::Str::borrowed(dropped),
                        &mut out,
                        merge.user,
                    )
                };
                if status == Status::TOO_SMALL && out.len > bytes.len() && out.len <= MERGED {
                    bytes.resize(out.len, 0);
                    continue;
                }
                len = out.len;
                return if status == Status::OK && len > bytes.len() {
                    Status::INVALID
                } else {
                    status
                };
            }
        });
        if status != Status::OK {
            return None;
        }
        bytes.truncate(len);
        String::from_utf8(bytes).ok()
    }
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            ASYNC, RETIRED, TASK,
            probe::{done, inside, judge, loading, str, table},
        },
        *,
    };
    use std::{
        ptr::null_mut,
        sync::{Arc, Mutex},
    };

    unsafe extern "C" fn event(_: *mut abi::EventHeader, _: u64) -> Status {
        Status::OK
    }
    unsafe extern "C" fn merge(
        _: u64,
        _: abi::Str,
        _: abi::Str,
        _: *mut abi::TextBuffer,
        _: u64,
    ) -> Status {
        Status::OK
    }

    #[test]
    fn arguments_are_checked_before_the_game_sees_them() {
        let area = abi::Area {
            dimension: 0,
            min: abi::BlockPos::default(),
            max: abi::BlockPos { x: 1, y: 1, z: 1 },
        };
        let empty = abi::Area {
            max: area.min,
            ..area
        };
        let spawn = abi::SpawnPoint::default();
        let lost = abi::SpawnPoint {
            pitch: f32::NAN,
            ..spawn
        };
        let players = [abi::Uuid::default(); 9];
        let (mut handle, mut number, mut count, mut reason) = (0u64, 0u32, 0u32, 0u8);
        let handle: *mut Handle = &mut handle;
        let number: *mut u32 = &mut number;
        let count: *mut u32 = &mut count;
        let reason: *mut u8 = &mut reason;
        let (mut info, mut metrics, mut at) = Default::default();
        let info: *mut abi::DimensionInfo = &mut info;
        let metrics: *mut abi::ServerMetrics = &mut metrics;
        let at: *mut abi::SpawnPoint = &mut at;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        let both = (Some(done as abi::TaskFn), Some(done as abi::TaskFn));
        judge!(Some(TASK), passes {
            dimension_key(0, buffer);
            find_dimension(str("minecraft:the_end"), handle);
            dimensions(null_mut(), 0, count);
            dimension_info(0, info, 48);
            server_metrics(metrics, 64);
            world_directory(buffer);
            game_rule(0, str("keep_inventory"), buffer);
            set_game_rule(0, str("keep_inventory"), str("true"));
            world_spawn(at);
            set_world_spawn(spawn);
            when_loaded(0, 0, 0, 0, 1, null_mut(), 0, both.0, both.1);
            when_loaded(0, 0, 0, 32, 72_000, handle, 0, both.0, both.1);
            acquire_chunk_ticket_at(0, 0, 0, 2, 2, 1, handle);
            chunk_tickets(null_mut(), 0, count);
            watch_region(area, abi::WATCH_CROSSING | abi::WATCH_ASK, 0, handle);
            watch_region(area, abi::WATCH_LISTEN_ONLY, 0, handle);
            unwatch_region(1);
            island_time_left(number);
            run_together(players.as_ptr(), 8, 0, 0, both.0, both.1);
        } fails {
            dimension_key(0, null_mut());
            find_dimension(str(""), handle);
            dimensions(null_mut(), 1, count);
            dimension_info(0, info, 0);
            server_metrics(null_mut(), 64);
            world_directory(null_mut());
            game_rule(0, str(""), buffer);
            set_game_rule(0, str("keep_inventory"), str(""));
            set_world_spawn(lost);
            when_loaded(0, 0, 0, 33, 1, null_mut(), 0, both.0, both.1);
            when_loaded(0, 0, 0, 0, 0, null_mut(), 0, both.0, both.1);
            when_loaded(0, 0, 0, 0, 1, null_mut(), 0, both.0, None);
            when_loaded(0, 1_875_000, 0, 0, 1, null_mut(), 0, both.0, both.1);
            acquire_chunk_ticket_at(0, 0, 0, 0, 3, 0, handle);
            acquire_chunk_ticket_at(0, 0, 0, -1, 0, 0, handle);
            acquire_chunk_ticket_at(0, 0, 0, 0, 0, 2, handle);
            watch_region(empty, abi::WATCH_CROSSING, 0, handle);
            watch_region(area, 0, 0, handle);
            watch_region(area, abi::WATCH_ASK | abi::WATCH_LISTEN_ONLY, 0, handle);
            watch_region(area, 8, 0, handle);
            run_together(players.as_ptr(), 0, 0, 0, both.0, both.1);
            run_together(players.as_ptr(), 9, 0, 0, both.0, both.1);
            run_together(players.as_ptr(), 1, 0, 0, None, both.1);
        });
        inside(RETIRED, &mut (), || unsafe {
            assert_eq!(retire_reason(null_mut()), Status::INVALID);
            // 探针没经过 `HookTable::task`，没有原因可说；有原因的见 `retired_callbacks_can_ask_why`。
            // The probe skips `HookTable::task` and has no reason; for real ones see
            // `retired_callbacks_can_ask_why`.
            assert_eq!(retire_reason(reason), Status::UNAVAILABLE);
        });
        loading(|| unsafe {
            let listening =
                |kind| listen_in(kind, abi::NORMAL, abi::IGNORE_CANCELLED, Some(event), 0);
            assert_eq!(listening(abi::BLOCK_BREAK), Status::OK);
            assert_eq!(listening(abi::REGION_CROSS), Status::OK);
            assert_eq!(on_islands_merged(3, Some(merge), 0), Status::OK);
        });
        judge!(None, passes { world_directory(buffer); } fails {
            listen_in(abi::EVENT_COUNT as u16, 0, 0, Some(event), 0);
            listen_in(abi::PLAYER_CHAT, 0, 0, Some(event), 0);
            listen_in(abi::BLOCK_BREAK, abi::MONITOR + 1, 0, Some(event), 0);
            listen_in(abi::BLOCK_BREAK, 0, 2, Some(event), 0);
            listen_in(abi::BLOCK_BREAK, 0, 0, None, 0);
            on_islands_merged(3, None, 0);
            world_directory(null_mut());
        });
        inside(TASK, &mut (), || unsafe {
            // 只在 `retired` 里和只在 `on_load` 里的，在普通任务里都没有。
            // Things for `retired` and `on_load` only do not exist in an ordinary task.
            assert_eq!(retire_reason(reason), Status::NO_CONTEXT);
            let listening = listen_in(abi::BLOCK_BREAK, 0, 0, Some(event), 0);
            assert_eq!(listening, Status::NO_CONTEXT);
        });
    }

    #[test]
    fn snapshots_answer_without_an_island() {
        struct World;
        impl RegionsAnywhere for World {
            fn dimensions(&self) -> Result<Vec<Handle>> {
                Ok(vec![0, 1, 2])
            }
            fn dimension_key(&self, dim: Handle) -> Result<String> {
                (dim == 2)
                    .then(|| "minecraft:the_end".to_owned())
                    .ok_or(Status::NOT_FOUND)
            }
        }
        let table = table();
        let seen = Mutex::new(Vec::new());
        let ask = || unsafe {
            let mut out = [9; 3];
            let mut count = 0;
            let status = dimensions(out.as_mut_ptr(), 3, &mut count);
            seen.lock().unwrap().push((status, out));
            let mut bytes = [0; 32];
            let mut text = abi::TextBuffer {
                ptr: bytes.as_mut_ptr(),
                capacity: 32,
                len: 0,
            };
            if status == Status::OK {
                assert_eq!(dimension_key(2, &mut text), Status::OK);
                assert_eq!(&bytes[..text.len], b"minecraft:the_end");
                assert_eq!(dimension_key(7, &mut text), Status::NOT_FOUND);
            }
            Status::OK
        };
        ask();
        table.callback(0, ASYNC, &mut (), None, ask);
        table.serve_regions(Arc::new(World));
        // 后台任务、补全线程和普通回调都一样。 / Background tasks, suggestions and callbacks alike.
        table.callback(0, ASYNC, &mut (), None, ask);
        table.callback(0, TASK, &mut (), None, ask);
        table.suggesting(0, ask);
        ask();
        let seen = seen.into_inner().unwrap();
        let none = [9; 3];
        let all = [0, 1, 2];
        assert_eq!(
            seen,
            [
                (Status::NO_CONTEXT, none),
                (Status::UNAVAILABLE, none),
                (Status::OK, all),
                (Status::OK, all),
                (Status::OK, all),
                (Status::NO_CONTEXT, none),
            ]
        );
    }

    /// 只有 x 在 0–15 的格子是自己的。 / Only cells with x from 0 to 15 are the plugin's.
    #[derive(Default)]
    struct Ground {
        cells: Vec<abi::BlockPos>,
    }
    impl RegionsContext for Ground {
        fn in_region(
            &mut self,
            plugin: usize,
            dim: Handle,
            low: abi::BlockPos,
            high: abi::BlockPos,
        ) -> Result<bool> {
            Ok((plugin, dim) == (0, 0) && high.x >= 0 && low.x < 16)
        }
    }
    impl super::super::PlayersContext for Ground {}
    impl super::super::EntitiesContext for Ground {}
    impl super::super::StacksContext for Ground {}
    impl super::super::BlocksContext for Ground {}
    impl super::super::ServerContext for Ground {}
    impl super::super::Context for Ground {
        fn event_block_count(&self) -> Result<usize> {
            Ok(self.cells.len())
        }
        fn event_block(&self, index: usize) -> Option<abi::BlockPos> {
            self.cells.get(index).copied()
        }
    }

    static HEARD: Mutex<Vec<(u16, u64)>> = Mutex::new(Vec::new());
    static WHY: Mutex<Vec<(u64, Status, u8)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn hear(event: *mut abi::EventHeader, user: u64) -> Status {
        HEARD.lock().unwrap().push((unsafe { (*event).kind }, user));
        Status::OK
    }
    unsafe extern "C" fn why(_: Handle, user: u64) -> Status {
        let mut reason = 0;
        let status = unsafe { retire_reason(&mut reason) };
        WHY.lock().unwrap().push((user, status, reason));
        Status::OK
    }
    /// 0 号槽写得比缓冲长，1 号报错，别的接起来。
    /// Slot 0 outgrows the buffer, slot 1 fails and the others are joined.
    unsafe extern "C" fn combine(
        slot: u64,
        kept: abi::Str,
        dropped: abi::Str,
        out: *mut abi::TextBuffer,
        user: u64,
    ) -> Status {
        let (kept, dropped) = unsafe { (kept.as_str().unwrap(), dropped.as_str().unwrap()) };
        let text = match slot {
            0 => "x".repeat(5000),
            1 => return Status::REFUSED,
            _ => format!("{kept}+{dropped}#{user}"),
        };
        let out = unsafe { &mut *out };
        out.len = text.len();
        if text.len() > out.capacity {
            return Status::TOO_SMALL;
        }
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out.ptr, text.len()) };
        Status::OK
    }
    unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe {
            let listen = |kind, user| listen_in(kind, abi::NORMAL, 0, Some(hear), user);
            assert_eq!(listen(abi::BLOCK_BREAK, 1), Status::OK);
            assert_eq!(listen(abi::BLOCK_EXPLODE, 2), Status::OK);
            assert_eq!(listen(abi::ENTITY_DROPS, 3), Status::OK);
            assert_eq!(listen(abi::REGION_CROSS, 4), Status::OK);
            for slot in 0..3 {
                assert_eq!(on_islands_merged(slot, Some(combine), 7), Status::OK);
            }
            assert_eq!(on_islands_merged(2, Some(combine), 7), Status::INVALID);
            let mut bytes = [0; 512];
            let mut path = abi::TextBuffer {
                ptr: bytes.as_mut_ptr(),
                capacity: 512,
                len: 0,
            };
            assert_eq!(world_directory(&mut path), Status::OK);
            let path = std::path::Path::new(str::from_utf8(&bytes[..path.len]).unwrap());
            assert!(path.is_absolute() && path.ends_with("a world/data/bamboo_plugins/ground"));
        }
        Status::OK
    }
    extern "C" fn lifecycle() -> Status {
        Status::OK
    }

    fn ground() -> HookTable {
        let descriptor = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(lifecycle),
            on_disable: Some(lifecycle),
        };
        let mut loader = crate::Loader::default();
        let here = std::path::Path::new(".");
        loader.set_world(std::path::Path::new("a world"));
        unsafe { loader.register("ground", here, &descriptor) }.unwrap();
        loader.freeze().unwrap()
    }

    #[test]
    fn bounded_listeners_hear_their_regions_only() {
        let hooks = ground();
        // 全服的监听位里没有它们，别的岛不受影响。
        // They stay out of the server-wide bits, so other islands do not notice.
        assert_eq!(hooks.hook_mask(), 0);
        assert!(!hooks.extended_hooks().contains(abi::ENTITY_DROPS));
        assert!(hooks.extended_hooks().contains(abi::REGION_CROSS));
        assert!(hooks.listens(abi::BLOCK_BREAK) && !hooks.listens(abi::BLOCK_PLACE));
        let [scope] = hooks.scoped_hooks() else {
            panic!("one plugin listens inside regions")
        };
        assert_eq!(
            (scope.plugin, scope.low),
            (0, 1 << abi::BLOCK_BREAK | 1 << abi::BLOCK_EXPLODE)
        );
        assert!(scope.high.contains(abi::ENTITY_DROPS));

        let mut ground = Ground::default();
        let at = |x| abi::BlockPos { x, y: 0, z: 0 };
        for (dimension, x) in [(0, 3), (0, 16), (1, 3), (0, -1)] {
            let mut event = abi::BlockBreak {
                dimension,
                pos: at(x),
                ..Default::default()
            };
            unsafe { hooks.dispatch(&mut event, &mut ground, None) };
        }
        assert_eq!(*HEARD.lock().unwrap(), [(abi::BLOCK_BREAK, 1)]);
        HEARD.lock().unwrap().clear();
        // 炸点在外面，炸到的格子有一格在里面才算。
        // The blast starts outside and counts only once one of its cells is inside.
        for cells in [vec![], vec![at(-3), at(40)], vec![at(40), at(15)]] {
            ground.cells = cells;
            let mut event = abi::BlockExplode {
                location: abi::Location {
                    x: 30.,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe { hooks.dispatch_listed(&mut event, &mut ground, None) };
        }
        assert_eq!(*HEARD.lock().unwrap(), [(abi::BLOCK_EXPLODE, 2)]);
    }

    #[test]
    fn merging_asks_the_plugin_and_grows_the_buffer() {
        let hooks = ground();
        let ask = |slot: usize| hooks.merge_slot(hooks.merges()[slot], "a", "b");
        assert_eq!(ask(0).unwrap().len(), 5000);
        assert_eq!(ask(1), None);
        assert_eq!(ask(2).as_deref(), Some("a+b#7"));
        let plugin = &hooks.plugins()[0];
        assert!(!plugin.disabled());
        assert_eq!(plugin.errors(), 1);
    }

    #[test]
    fn retired_callbacks_can_ask_why() {
        use super::super::{RetireReason, Target};
        let hooks = table();
        let receipt = |user| Receipt::bare(user, why);
        let uuid = abi::Uuid::default();
        let run = |task, retired| hooks.task(task, 0, retired, &mut (), None);
        run(receipt(1).schedule(Target::At(0, 0, 0), 1), true);
        run(receipt(2).schedule(Target::Player(uuid), 1), true);
        run(receipt(3).schedule(Target::Entity(uuid), 1), true);
        run(
            receipt(4).schedule(Target::Retired(RetireReason::Refused), 1),
            true,
        );
        let late = receipt(5).schedule(Target::At(0, 0, 0), 1);
        run(late.because(RetireReason::TimedOut), true);
        // 办成的那边问不到。 / Success has no reason to ask for.
        run(receipt(6).schedule(Target::Global, 1), false);
        assert_eq!(
            *WHY.lock().unwrap(),
            [
                (1, Status::OK, abi::RETIRED_NOT_LOADED),
                (2, Status::OK, abi::RETIRED_OFFLINE),
                (3, Status::OK, abi::RETIRED_GONE),
                (4, Status::OK, abi::RETIRED_REFUSED),
                (5, Status::OK, abi::RETIRED_TIMEOUT),
                (6, Status::NO_CONTEXT, 0),
            ]
        );
    }
}
