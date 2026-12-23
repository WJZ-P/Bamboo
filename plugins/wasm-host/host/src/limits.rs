//! 写死的资源上限。数值都记在 `docs/plugin-api.md` 的组件插件一节，没有配置项。
//! Fixed resource limits, all documented in the component plugin section of
//! `docs/plugin-api.md`; none is configurable.
use std::time::Duration;

/// 一个 `.wasm` 文件最大多少字节。 / Largest accepted `.wasm` file.
pub(crate) const COMPONENT_BYTES: u64 = 32 << 20;
/// 配置文件最大多少字节。 / Largest accepted configuration file.
pub(crate) const CONFIG_BYTES: u64 = 1 << 20;
/// 每个实例的线性内存上限。 / Linear memory limit per instance.
pub(crate) const MEMORY_BYTES: usize = 64 << 20;
/// 每张表的元素上限。 / Element limit per table.
pub(crate) const TABLE_ELEMENTS: usize = 100_000;
/// 一个组件实例里最多有多少个核心实例、表和内存。 / Core instances, tables and memories per component instance.
pub(crate) const CORE_INSTANCES: usize = 32;
/// 见上。 / See above.
pub(crate) const TABLES: usize = 32;
/// 见上。 / See above.
pub(crate) const MEMORIES: usize = 4;
/// guest 的调用栈上限。 / Guest call stack limit.
pub(crate) const WASM_STACK: usize = 256 << 10;
/// 传给导入的一段文本或一个列表最多多少字节。 / Largest text or list passed to an import.
pub(crate) const INPUT_BYTES: usize = 1 << 20;
/// 一行日志最多多少字节，超出的截掉。 / Log lines are cut at this many bytes.
pub(crate) const LOG_LINE_BYTES: usize = 4096;
/// 每个 guest 每秒最多写多少行日志，超出的丢弃。 / Log lines per guest per second; extras are dropped.
pub(crate) const LOG_LINES_PER_SECOND: u32 = 100;
/// 每个 guest 最多有多少个还没执行的任务。 / Pending tasks per guest.
pub(crate) const PENDING_TASKS: usize = 4096;
/// 每个 guest 最多持有多少张区块加载票。 / Chunk tickets per guest.
pub(crate) const CHUNK_TICKETS: usize = 256;
/// 每个 guest 最多登记多少个监听器、命令和命令节点回调。 / Listeners, commands and node callbacks per guest.
pub(crate) const REGISTRATIONS: usize = 4096;
/// 最多装多少个 guest。 / Most guests loaded at once.
pub(crate) const GUESTS: usize = 1024;
/// 同一线程上 guest 调用最多嵌套几层。 / Deepest guest nesting on one thread.
pub(crate) const GUEST_DEPTH: u32 = 4;

/// 事件、任务和命令回调的预算，毫秒。 / Budget of event, task and command callbacks in milliseconds.
pub(crate) const CALL_BUDGET_MS: u64 = 5;
/// 装载、启用、停用和实例化的预算，毫秒。 / Budget of load, enable, disable and instantiation.
pub(crate) const LIFECYCLE_BUDGET_MS: u64 = 50;
/// 一次调用的墙上时间硬上限，毫秒，和预算无关。只兜底：机器被别的程序占满时，线程可能上百毫秒
/// 分不到 CPU，那不是 guest 的错。
/// Hard wall-clock cap of one call in milliseconds, whatever its budget. Only a backstop: on a
/// machine kept busy by other programs a thread can go a hundred milliseconds without CPU,
/// which is not the guest's fault.
pub(crate) const WALL_CAP_MS: u64 = 2000;
/// 顶层调用等一个空闲实例最多等多久。 / Longest wait of a top-level call for a free instance.
pub(crate) const ACQUIRE_WAIT: Duration = Duration::from_millis(5);
/// 登录检查等一个空闲实例最多等多久。跳过它等于放行，而它不占世界的线程，等得起；比宿主给一次
/// 检查的 10 秒短，来得及说清是谁没查成。
/// Longest wait of a login check. Skipping one would let the player in, and it holds no world
/// thread, so it can wait; shorter than the host's 10 seconds so the reason still gets through.
pub(crate) const LOGIN_WAIT: Duration = Duration::from_secs(5);
/// 每个 guest 的跳过警告最少隔多久一条。 / Minimum spacing of skip warnings per guest.
pub(crate) const SKIP_WARNING_EVERY: Duration = Duration::from_secs(60);
