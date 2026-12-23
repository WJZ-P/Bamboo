//! 1.4 的维度、规则、出生点、区块票、区域，和几座岛一起办事。
//! 1.4 dimensions, rules, spawn, chunk tickets, regions and work across islands.
use crate::{
    Api, Registrar, Status,
    abi::{self, Handle, Uuid},
    context::{list, name, read, result, rows, sized},
};

/// 任何线程都能问的。 / Readable on any thread.
impl Api {
    /// 维度的注册名，如 `minecraft:the_nether`。 / A dimension's registry name.
    pub fn dimension_key(self, dim: Handle) -> Result<String, Status> {
        let f = self.0.dimension_key.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(dim, out) })
    }
    /// 按注册名找维度，没有是 `NOT_FOUND`。 / Find a dimension by registry name.
    pub fn find_dimension(self, key: &str) -> Result<Handle, Status> {
        let f = self.0.find_dimension.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(key), out) })
    }
    /// 全部维度。 / Every dimension.
    pub fn dimensions(self) -> Result<Vec<Handle>, Status> {
        let f = self.0.dimensions.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(out, n, count) })
    }
    /// 高度范围、海平面、有没有天光、坐标比例、难度和种子。
    /// Height range, sea level, skylight, coordinate scale, difficulty and seed.
    pub fn dimension_info(self, dim: Handle) -> Result<abi::DimensionInfo, Status> {
        let f = self.0.dimension_info.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(dim, out, size) })
    }
    /// TPS、每刻耗时、人数、岛数；`stale` 是 1 时服务器卡住了，数字是旧的。
    /// TPS, tick times, players and islands; when `stale` is 1 the server hangs and these are old.
    pub fn server_metrics(self) -> Result<abi::ServerMetrics, Status> {
        let f = self.0.server_metrics.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(out, size) })
    }
    /// 跟着这个世界走的数据目录，绝对路径；备份、恢复、换世界都带着它，领地、余额这类放这里。
    /// `on_load` 里只能读，目录可能还没有；`on_enable` 起能写。世界不存盘是 `UNAVAILABLE`。
    ///
    /// Your data directory inside this world as an absolute path. Backups, restores and world
    /// changes carry it, so claims and balances belong here. During `on_load` only read, it may not
    /// exist yet; write from `on_enable` on. `UNAVAILABLE` for a world that is not saved.
    pub fn world_directory(self) -> Result<std::path::PathBuf, Status> {
        let f = self.0.world_directory.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(out) }).map(Into::into)
    }
}

impl Api {
    /// 游戏规则的值，写成文字（`true`、`3`）；名字不认识是 `NOT_FOUND`。
    /// A game rule's value as text (`true`, `3`); `NOT_FOUND` for an unknown name.
    pub fn game_rule(self, dim: Handle, rule: &str) -> Result<String, Status> {
        let f = self.0.game_rule.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(dim, abi::Str::borrowed(rule), out) })
    }
    /// 排队改一条游戏规则，值不对是 `INVALID`。现在三个维度共用一份。
    /// Queue a game rule change; `INVALID` for a bad value. All dimensions share one set for now.
    pub fn set_game_rule(self, dim: Handle, rule: &str, value: &str) -> Result<(), Status> {
        let f = self.0.set_game_rule.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, abi::Str::borrowed(rule), abi::Str::borrowed(value)) })
    }
    /// 世界出生点。 / The world spawn.
    pub fn world_spawn(self) -> Result<abi::SpawnPoint, Status> {
        let f = self.0.world_spawn.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 排队改世界出生点。 / Queue a new world spawn.
    pub fn set_world_spawn(self, at: abi::SpawnPoint) -> Result<(), Status> {
        let f = self.0.set_world_spawn.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(at) })
    }
}

/// 等区块、留区块。半径按区块算，0 就一块，最大 32。
/// Waiting for chunks and keeping them. Radii count chunks, 0 for one chunk and 32 at most.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Status};
/// # const DIG: u64 = 1;
/// # fn dig(api: Api, dim: u64, x: i32, z: i32) -> Result<(), Status> {
/// // 到齐以后在拥有它们的岛上 on_task(_, DIG)，30 秒没到齐是 on_retired(DIG)。
/// api.when_loaded(dim, x >> 4, z >> 4, 1, 600, DIG)
/// # }
/// ```
impl Api {
    /// 整片到齐后在拥有它的岛上 `on_task`，已经加载着的也算；`timeout` 刻没到齐是 `on_retired`。
    /// 回调返回以后就不再替你留着。
    ///
    /// Run `on_task` on the owning island once the square is loaded, even if it already is;
    /// `on_retired` after `timeout` ticks. The chunks are let go when the callback returns.
    pub fn when_loaded(
        self,
        dim: Handle,
        x: i32,
        z: i32,
        radius: i32,
        timeout: u32,
        user: u64,
    ) -> Result<(), Status> {
        let none = std::ptr::null_mut();
        self.wait_loaded([x, z, radius], dim, timeout, none, user)
    }
    /// 同 [`Self::when_loaded`]，但票归你：返回票号，用完自己 [`Self::release_chunk_ticket`]。
    /// As [`Self::when_loaded`], but the ticket is yours: release it with
    /// [`Self::release_chunk_ticket`].
    pub fn when_loaded_and_hold(
        self,
        dim: Handle,
        x: i32,
        z: i32,
        radius: i32,
        timeout: u32,
        user: u64,
    ) -> Result<Handle, Status> {
        let mut ticket = 0;
        self.wait_loaded([x, z, radius], dim, timeout, &mut ticket, user)?;
        Ok(ticket)
    }
    fn wait_loaded(
        self,
        [x, z, radius]: [i32; 3],
        dim: Handle,
        timeout: u32,
        ticket: *mut Handle,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.when_loaded.ok_or(Status::TOO_OLD)?;
        let task = self.task(user);
        let (call, retired) = (task.call, task.retired);
        result(unsafe { f(dim, x, z, radius, timeout, ticket, user, call, retired) })
    }
    /// 带半径和档位的区块票，`level` 是 `TICKET_*`；`persist` 时重启后还在。
    /// A chunk ticket with a radius and a `TICKET_*` level; with `persist` it survives a restart.
    pub fn acquire_chunk_ticket_at(
        self,
        dim: Handle,
        x: i32,
        z: i32,
        radius: i32,
        level: u8,
        persist: bool,
    ) -> Result<Handle, Status> {
        let f = self.0.acquire_chunk_ticket_at.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, x, z, radius, level, persist.into(), out) })
    }
    /// 自己的全部票，重启前留下的也在。 / All your tickets, including those kept over a restart.
    pub fn chunk_tickets(self) -> Result<Vec<abi::ChunkTicket>, Status> {
        let f = self.0.chunk_tickets.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(out, n, count) })
    }
}

/// 区域。圈一片地，玩家进出时来 `RegionCross`；不用自己监听移动。
/// Regions. Mark a box and get `RegionCross` when players enter or leave, without listening to moves.
impl Api {
    /// 圈一片，多大都行，下一刻生效。`flags` 是 `WATCH_*`；`WATCH_ASK` 时进出之前先问，能拦。
    /// Mark a box of any size, effective next tick. `flags` holds `WATCH_*`; `WATCH_ASK` asks before
    /// the crossing so it can be refused.
    pub fn watch_region(self, area: abi::Area, flags: u32, user: u64) -> Result<Handle, Status> {
        let f = self.0.watch_region.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(area, flags, user, out) })
    }
    /// 撤掉自己圈的一片。 / Remove one of your regions.
    pub fn unwatch_region(self, region: Handle) -> Result<(), Status> {
        let f = self.0.unwatch_region.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(region) })
    }
}

impl Api {
    /// 这座岛这一刻还剩多少微秒，分几刻做的活照着它停手。
    /// Microseconds left in this island's tick, so long work knows when to pause.
    pub fn island_time_left(self) -> Result<u32, Status> {
        let f = self.0.island_time_left.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 到期时把这几名玩家（最多 8 名）的岛合在一起，`on_task` 里能同时动他们，别的岛照跑；有人不在线
    /// 是 `on_retired`。
    ///
    /// When due, join the islands of up to 8 players so `on_task` can touch them all while other
    /// islands keep running; `on_retired` when someone is offline.
    pub fn run_together(self, players: &[Uuid], delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_together.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(players)?;
        let task = self.task(user);
        result(unsafe { f(ptr, count, delay, user, task.call, task.retired) })
    }
    /// 只在 `on_retired` 里：为什么没办成，`RETIRED_*`。 / In `on_retired` only: why, as `RETIRED_*`.
    pub fn retire_reason(self) -> Result<u8, Status> {
        let f = self.0.retire_reason.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
}

impl Registrar {
    /// 同 [`Self::event`]，但只有发生在自己 [`Api::watch_region`] 圈过的地方才来，只能用在带坐标的
    /// 事件上；保护插件用它，圈外一点开销都没有。优先级给 `MONITOR` 时走 `on_monitor`。
    ///
    /// As [`Self::event`], but only for events with a position inside your
    /// [`Api::watch_region`] boxes; protection plugins cost nothing outside them. `MONITOR` priority
    /// goes to `on_monitor`.
    pub fn listen_in(
        &self,
        kind: u16,
        priority: u8,
        ignore_cancelled: bool,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.api.0.listen_in.ok_or(Status::TOO_OLD)?;
        let entries = self.api.1;
        let call = if priority == abi::MONITOR {
            entries.monitor
        } else {
            entries.event
        };
        result(unsafe { f(kind, priority, ignore_cancelled.into(), Some(call), user) })
    }
    /// 两座岛合并时，这个槽两边的值交给 `on_islands_merged` 并成一个；没登记的槽留接收岛的。
    /// When islands merge, hand both values of this slot to `on_islands_merged`; other slots keep
    /// the receiving island's value.
    pub fn on_islands_merged(&self, slot: u64, user: u64) -> Result<(), Status> {
        let f = self.api.0.on_islands_merged.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(slot, Some(self.api.1.merge), user) })
    }
}
