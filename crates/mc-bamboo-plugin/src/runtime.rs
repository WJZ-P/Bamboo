//! 回调期借用和分发。 / Call-scoped borrows and dispatch.
use super::{HookTable, Plugin, abi};
use abi::{Handle, Status};
use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, Ordering},
};

/// 一次派工的权限；主控判死时撤销，迟回的线程不能继续访问。
/// Admission for one dispatch, revoked when the master abandons its ticket.
#[derive(Default)]
pub struct Lease(AtomicBool);
impl Lease {
    /// 判死立即生效。 / Revoke this dispatch.
    pub fn revoke(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    fn revoked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 命令的冻结登记。 / Frozen command registration.
#[derive(Clone)]
pub struct Command {
    /// 根字面量 / Root literal.
    pub name: String,
    /// 权限等级 / Permission level.
    pub level: u8,
    /// 装载序 / Load index.
    pub plugin: usize,
    /// 原生入口 / Native entry.
    pub call: abi::CommandFn,
    /// 插件自有值 / Plugin cookie.
    pub user: u64,
}

/// 按到期时的位置解析。 / Resolve ownership when the task is due.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// 主控 / Master.
    Global,
    /// 维度、区块 X/Z / Dimension and chunk.
    At(Handle, i32, i32),
    /// 跟随 UUID / Follow a player UUID.
    Player(abi::Uuid),
}

/// 等待主控编号或派出的任务。 / Submitted task awaiting numbering or dispatch.
#[derive(Clone, Copy, Debug)]
pub struct Scheduled {
    /// 插件装载序 / Plugin index.
    pub(super) plugin: usize,
    /// 到期目标 / Target at execution.
    pub target: Target,
    /// 延时刻数 / Delay in ticks.
    pub delay: u32,
    /// 入口和不透明值 / Callbacks and cookie.
    task: abi::Task,
}

/// 游戏层为一次回调实际持有的资源。 / Resources borrowed by one game callback.
pub trait Context {
    /// 读取玩家物品栏格 / Read a player inventory slot.
    fn inventory_slot(&mut self, _: abi::Handle, _: i32) -> Result<abi::Item, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置玩家物品栏格 / Set a player inventory slot.
    fn set_inventory_slot(&mut self, _: abi::Handle, _: i32, _: abi::Item) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 玩家资料和名字 / Owned player info and name.
    fn player(&self, _: Handle) -> Result<(abi::PlayerInfo, &str), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 投递消息，零句柄广播 / Deliver a message, zero broadcasts.
    fn message(&mut self, _: Handle, _: &str, _: bool) -> Status {
        Status::NO_CONTEXT
    }
    /// 读方块 / Read an owned block.
    fn read_block(&self, _: Handle, _: abi::BlockPos) -> Result<Handle, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 修改方块 / Set an owned block.
    fn write_block(&mut self, _: Handle, _: abi::BlockPos, _: Handle) -> Status {
        Status::NOT_OWNED
    }
    /// 按名字取默认状态 / Resolve a default state.
    fn find_block(&self, _: &str) -> Result<Handle, Status> {
        Err(Status::NOT_FOUND)
    }
    /// 状态的注册名 / Registry name of a state.
    fn block_name(&self, _: Handle) -> Result<&str, Status> {
        Err(Status::NOT_FOUND)
    }
    /// 主控刻或其快照 / Master tick or its snapshot.
    fn tick(&self) -> i64 {
        0
    }
    /// 向主控提交任务 / Submit a task to the master.
    fn schedule(&mut self, _: Scheduled) -> Status {
        Status::NO_CONTEXT
    }
}
impl Context for () {}

struct Active<'a> {
    context: RefCell<&'a mut dyn Context>,
    lease: Option<&'a Lease>,
    plugin: &'a Plugin,
    index: usize,
    callback: &'static str,
    depth: u8,
}

thread_local! { static ACTIVE: Cell<*const Active<'static>> = const { Cell::new(std::ptr::null()) }; }

// 实体工作池的线程名在创建时固定，每条线程只判断一次。
// Entity workers keep their assigned name for life; classify each thread once.
#[cfg(debug_assertions)]
thread_local! {
    static ENTITY_WORKER: bool = std::thread::current().name().is_some_and(|n| n.starts_with("bamboo-entity-"));
}

pub(super) fn assert_callback_thread() {
    #[cfg(debug_assertions)]
    ENTITY_WORKER.with(|worker| debug_assert!(!worker, "plugin callback on an entity worker"));
}

// 指针只在同步调用内安装，恢复守卫覆盖提前返回和展开；外部无法拿到该指针。
// Installed only for the synchronous call; the guard restores it even on unwind.
fn active<R>(f: impl FnOnce(Option<&Active<'_>>) -> R) -> R {
    ACTIVE.with(|slot| f(unsafe { slot.get().as_ref() }))
}
struct Restore(*const Active<'static>);
impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

pub(super) fn current() -> Option<(String, &'static str)> {
    active(|s| s.map(|s| (s.plugin.id.clone(), s.callback)))
}

pub(super) fn with_logger(write: impl FnOnce(&Plugin) -> Status) -> Option<Status> {
    active(|s| {
        s.map(|s| {
            if s.lease.is_some_and(Lease::revoked) {
                return Status::NO_CONTEXT;
            }
            write(s.plugin)
        })
    })
}
fn context(f: impl FnOnce(&mut dyn Context, usize) -> Status) -> Status {
    active(|s| {
        let Some(s) = s else {
            return Status::NO_CONTEXT;
        };
        if s.lease.is_some_and(Lease::revoked) {
            return Status::NO_CONTEXT;
        }
        let Ok(mut ctx) = s.context.try_borrow_mut() else {
            return Status::NO_CONTEXT;
        };
        f(*ctx, s.index)
    })
}
const COMMAND: usize = abi::EVENT_COUNT;
const TASK: usize = COMMAND + 1;
const RETIRED: usize = TASK + 1;
const ENABLE: usize = RETIRED + 1;
const DISABLE: usize = ENABLE + 1;
pub(super) const CALLBACK_COUNT: usize = DISABLE + 1;
const NAMES: [&str; CALLBACK_COUNT] = [
    "PlayerJoin",
    "PlayerQuit",
    "PlayerChat",
    "PlayerCommand",
    "BlockBreak",
    "BlockPlace",
    "BucketFill",
    "BucketEmpty",
    "UseBlock",
    "UseAir",
    "UseEntity",
    "SignEdit",
    "MoveBlock",
    "MoveChunk",
    "PlayerTeleport",
    "ChangeDimension",
    "PlayerRespawn",
    "ChangeGameMode",
    "PlayerDeath",
    "PlayerHurt",
    "FoodChange",
    "ExperienceChange",
    "InventoryClick",
    "ContainerOpen",
    "ContainerClose",
    "ItemDrop",
    "ItemPickup",
    "command",
    "task",
    "retired",
    "on_enable",
    "on_disable",
];
pub(super) fn busy(p: &Plugin) -> Option<&'static str> {
    p.active
        .iter()
        .zip(NAMES)
        .find(|(v, _)| v.load(Ordering::SeqCst) != 0)
        .map(|(_, name)| name)
}
impl HookTable {
    fn callback(
        &self,
        index: usize,
        kind: usize,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
        call: impl FnOnce() -> Status,
    ) -> Status {
        assert_callback_thread();
        let plugin = &self.plugins[index];
        if plugin.disabled() {
            return Status::NO_CONTEXT;
        }
        let depth = active(|s| s.map_or(1, |s| s.depth + 1));
        if depth > 8 {
            tracing::error!(
                plugin = plugin.id(),
                callback = NAMES[kind],
                "plugin callback depth exceeds eight"
            );
            return Status::INVALID;
        }
        let count = &plugin.active[kind];
        count.fetch_add(1, Ordering::SeqCst);
        struct Count<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for Count<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _count = Count(count);
        if lease.is_some_and(Lease::revoked)
            || self.stopped.load(Ordering::SeqCst) && kind != DISABLE
        {
            return Status::NO_CONTEXT;
        }
        let frame = Active {
            context: RefCell::new(ctx),
            lease,
            plugin,
            index,
            callback: NAMES[kind],
            depth,
        };
        let _restore = Restore(ACTIVE.replace((&raw const frame).cast()));
        let result = call();
        plugin.result(NAMES[kind], result);
        result
    }

    /// 按冻结的顺序分发，每个监听器只可改取消位。 / Dispatch in frozen order, committing only cancellation.
    ///
    /// # Safety
    /// 事件中的文本视图必须指向在分发期间有效的 UTF-8。 / Text views must remain valid UTF-8 for dispatch.
    pub unsafe fn dispatch<E: Event>(
        &self,
        event: &mut E,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) -> Status {
        let kind = E::KIND;
        let mut flags = event.header().flags;
        for listener in self.listeners_for(kind) {
            if flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
                continue;
            }
            let mut copy = *event;
            *copy.header() = abi::EventHeader {
                kind,
                size: size_of::<E>() as u32,
                flags,
            };
            let status = self.callback(listener.plugin, usize::from(kind), ctx, lease, || unsafe {
                (listener.call)((&raw mut copy).cast(), listener.user)
            });
            if status == Status::INVALID && active(|s| s.is_some_and(|s| s.depth >= 8)) {
                return status;
            }
            if status == Status::OK && abi::cancellable(kind) && listener.priority != abi::MONITOR {
                flags = copy.header().flags & abi::CANCELLED;
            }
        }
        event.header().flags = flags;
        Status::OK
    }

    /// 已登记的根命令 / Registered command roots.
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// 执行一条已解析命令 / Execute a registered command.
    pub fn command(
        &self,
        index: usize,
        sender: Handle,
        args: &str,
        ctx: &mut dyn Context,
    ) -> Status {
        let Some(cmd) = self.commands.get(index) else {
            return Status::NOT_FOUND;
        };
        self.callback(cmd.plugin, COMMAND, ctx, None, || unsafe {
            (cmd.call)(sender, abi::Str::borrowed(args), cmd.user)
        })
    }
    /// 调用任务或目标消失回调。 / Run a task or its retired callback.
    pub fn task(
        &self,
        task: Scheduled,
        player: Handle,
        retired: bool,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) {
        let call = if retired {
            task.task.retired
        } else {
            task.task.call
        };
        if let Some(call) = call
            && task.plugin < self.plugins.len()
        {
            self.callback(
                task.plugin,
                if retired { RETIRED } else { TASK },
                ctx,
                lease,
                || unsafe { call(player, task.task.user) },
            );
        }
    }
    pub(super) fn lifecycle_context(
        &self,
        index: usize,
        enable: bool,
        ctx: &mut dyn Context,
        call: abi::LifecycleFn,
    ) {
        self.callback(
            index,
            if enable { ENABLE } else { DISABLE },
            ctx,
            None,
            || unsafe { call() },
        );
    }
}

mod sealed {
    pub trait Sealed {}
}
/// 可分发的 ABI 记录。 / Dispatchable ABI records.
pub trait Event: sealed::Sealed + Copy {
    /// 契约种类 / Contract kind.
    const KIND: u16;
    /// 共同前缀 / Common header.
    fn header(&mut self) -> &mut abi::EventHeader;
}
macro_rules! events {
    ($($name:ident: $kind:ident),*) => {$(
        impl sealed::Sealed for abi::$name {}
        impl Event for abi::$name { const KIND:u16=abi::$kind; fn header(&mut self)-> &mut abi::EventHeader { &mut self.header } }
    )*}
}
events!(PlayerJoin:PLAYER_JOIN,PlayerQuit:PLAYER_QUIT,PlayerChat:PLAYER_CHAT,PlayerCommand:PLAYER_COMMAND,BlockBreak:BLOCK_BREAK,BlockPlace:BLOCK_PLACE,
BucketFill:BUCKET_FILL,
BucketEmpty:BUCKET_EMPTY,
UseBlock:USE_BLOCK,
UseAir:USE_AIR,
UseEntity:USE_ENTITY,
SignEdit:SIGN_EDIT,
MoveBlock:MOVE_BLOCK,
MoveChunk:MOVE_CHUNK,
PlayerTeleport:PLAYER_TELEPORT,
ChangeDimension:CHANGE_DIMENSION,
PlayerRespawn:PLAYER_RESPAWN,
ChangeGameMode:CHANGE_GAME_MODE,
PlayerDeath:PLAYER_DEATH,
PlayerHurt:PLAYER_HURT,
FoodChange:FOOD_CHANGE,
ExperienceChange:EXPERIENCE_CHANGE,
InventoryClick:INVENTORY_CLICK,
ContainerOpen:CONTAINER_OPEN,
ContainerClose:CONTAINER_CLOSE,
ItemDrop:ITEM_DROP,
ItemPickup:ITEM_PICKUP);

unsafe fn output<T>(out: *mut T, value: Result<T, Status>) -> Status {
    if out.is_null() {
        return Status::INVALID;
    }
    match value {
        Ok(value) => {
            unsafe { out.write(value) };
            Status::OK
        }
        Err(status) => status,
    }
}
unsafe fn text(out: *mut abi::TextBuffer, value: Result<&str, Status>) -> Status {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return Status::INVALID;
    };
    let value = match value {
        Ok(v) => v,
        Err(e) => return e,
    };
    out.len = value.len();
    if out.capacity < value.len() {
        return Status::TOO_OLD;
    }
    if !value.is_empty() {
        if out.ptr.is_null() {
            return Status::INVALID;
        }
        unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out.ptr, value.len()) };
    }
    Status::OK
}
pub(super) unsafe extern "C" fn player_info(p: Handle, out: *mut abi::PlayerInfo) -> Status {
    context(|c, _| unsafe { output(out, c.player(p).map(|v| v.0)) })
}
pub(super) unsafe extern "C" fn player_name(p: Handle, out: *mut abi::TextBuffer) -> Status {
    context(|c, _| unsafe { text(out, c.player(p).map(|v| v.1)) })
}
pub(super) unsafe extern "C" fn message(p: Handle, s: abi::Str, json: u8) -> Status {
    context(|c, _| match unsafe { s.as_str() } {
        Some(s) if json <= 1 => c.message(p, s, json == 1),
        _ => Status::INVALID,
    })
}
pub(super) unsafe extern "C" fn read_block(d: Handle, p: abi::BlockPos, o: *mut Handle) -> Status {
    context(|c, _| unsafe { output(o, c.read_block(d, p)) })
}
pub(super) unsafe extern "C" fn write_block(d: Handle, p: abi::BlockPos, v: Handle) -> Status {
    context(|c, _| c.write_block(d, p, v))
}
pub(super) unsafe extern "C" fn find_block(n: abi::Str, o: *mut Handle) -> Status {
    context(|c, _| match unsafe { n.as_str() } {
        Some(n) => unsafe { output(o, c.find_block(n)) },
        None => Status::INVALID,
    })
}
pub(super) unsafe extern "C" fn block_name(v: Handle, o: *mut abi::TextBuffer) -> Status {
    context(|c, _| unsafe { text(o, c.block_name(v)) })
}
pub(super) unsafe extern "C" fn game_tick(o: *mut i64) -> Status {
    context(|c, _| unsafe { output(o, Ok(c.tick())) })
}
fn schedule(target: Target, delay: u32, task: abi::Task) -> Status {
    context(|c, plugin| {
        if task.call.is_none() {
            Status::INVALID
        } else {
            c.schedule(Scheduled {
                plugin,
                target,
                delay: delay.max(1),
                task,
            })
        }
    })
}
pub(super) extern "C" fn run_global(d: u32, t: abi::Task) -> Status {
    schedule(Target::Global, d, t)
}
pub(super) extern "C" fn run_at(dim: Handle, x: i32, z: i32, d: u32, t: abi::Task) -> Status {
    schedule(Target::At(dim, x, z), d, t)
}
pub(super) extern "C" fn run_on_player(p: abi::Uuid, d: u32, t: abi::Task) -> Status {
    schedule(Target::Player(p), d, t)
}

pub(super) unsafe extern "C" fn inventory_slot(
    player: abi::Handle,
    slot: i32,
    out: *mut abi::Item,
) -> Status {
    context(|c, _| unsafe { output(out, c.inventory_slot(player, slot)) })
}
pub(super) unsafe extern "C" fn set_inventory_slot(
    player: abi::Handle,
    slot: i32,
    value: abi::Item,
) -> Status {
    context(|c, _| {
        c.set_inventory_slot(player, slot, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
