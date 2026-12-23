//! 1.4 的维度、规则、出生点、区块票、区域和合岛。
//! 1.4 dimensions, rules, spawn, chunk tickets, regions and island merging.
#![allow(clippy::too_many_arguments)]
use super::{
    anywhere::anywhere,
    args::{self, Receipt, Result, act, bits, check, one, rows, run, sized},
    fault::traced,
};
use crate::abi::{self, Handle, Status};

/// 一张票、一次等待最多这么大的半径，边长 65 块。 / Radius of one ticket or wait, 65 chunks across.
const RADIUS: i32 = 32;
/// 等区块最多等一小时。 / Chunk waits last at most an hour.
const PATIENCE: u32 = 72_000;
/// 一次最多合这么多人的岛。 / Players whose islands are borrowed together.
const TOGETHER: u32 = 8;

defaults! {
    /// 契约七里维度、规则、区块票、区域那几个，和十里的 `run_together`。
    /// The dimension, rule, ticket and region part of section 7, plus `run_together` of section 10.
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
pub(crate) unsafe extern "C" fn world_directory(out: *mut abi::TextBuffer) -> Status {
    unsafe {
        args::blob(out, || {
            // `on_load` 里还没有 `HookTable`，世界目录要由装载器带进来，和这一项一起接。
            // There is no `HookTable` during `on_load`; the loader has to carry the world directory,
            // wired up together with the rest.
            if crate::loading() {
                return args::loading(|_| Err(Status::UNAVAILABLE));
            }
            anywhere(|hooks, plugin| {
                let id = hooks.plugins()[plugin].id();
                hooks.regions().world_directory(id)
            })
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
    _user: u64,
) -> Status {
    traced!(args::status(args::loading(|_| {
        check(
            call.is_some()
                && usize::from(kind) < abi::EVENT_COUNT
                && priority <= abi::MONITOR
                && flags & !abi::IGNORE_CANCELLED == 0,
            (),
            "no function to call, or an event, priority or flag that does not exist",
        )?;
        // 先不登记：没有按区域筛的分发，登记了就会收到全服的事件。
        // Not registered yet: without dispatch by region it would receive the whole server's events.
        Err(Status::UNAVAILABLE)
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
    _slot: u64,
    call: Option<abi::MergeFn>,
    _user: u64,
) -> Status {
    traced!(args::status(args::loading(|_| {
        check(call.is_some(), (), "there is no function to call")?;
        Err(Status::UNAVAILABLE)
    })))
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            ASYNC, RETIRED, TASK,
            probe::{done, inside, judge, str, table},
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
        judge!(Some(RETIRED), passes { retire_reason(reason); } fails { retire_reason(null_mut()); });
        judge!(None, passes {
            listen_in(abi::BLOCK_BREAK, abi::NORMAL, abi::IGNORE_CANCELLED, Some(event), 0);
            on_islands_merged(3, Some(merge), 0);
            world_directory(buffer);
        } fails {
            listen_in(abi::EVENT_COUNT as u16, 0, 0, Some(event), 0);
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
}
