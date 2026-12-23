//! 类型化事件。事件类型就是 ABI 记录本身，字段直接可读；能不能取消、够得着什么写在类型上。
//! Typed events. An event's type is its ABI record, so fields read directly; whether it can be
//! cancelled and what is in reach are part of the type.
use super::{
    core::{Core, guard},
    error::Outcome,
    id::Dimension,
    island::{Island, Sight},
    player::{Blocks, Full, Looks, Mob, Nowhere, Placing, Player, Reach, Subject, Whole, Wire},
    server::Server,
};
use crate::{Status, abi, context::prefix};
use std::{cell::Cell, marker::PhantomData, ops::Deref, sync::atomic::AtomicU32};

/// 一种事件。由契约生成的表实现，插件不自己实现。
/// One kind of event, implemented by the table generated from the contract, never by plugins.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 不是一种事件 / is not an event",
    note = "处理函数写成 `fn(&self, e: On<PlayerJoin>)`，尖括号里是事件名 / write handlers as `fn(&self, e: On<PlayerJoin>)` with an event name in the angle brackets"
)]
pub trait EventType: Copy + Default + 'static {
    /// ABI 编号。 / ABI number.
    const KIND: u16;
    /// 日志里的名字。 / Name in the log.
    const NAME: &'static str;
    /// 回调里够得着的范围。 / What the callback can reach.
    type Reach: Reach;
    /// `Error::say` 的话说给谁听；没有发起玩家的事件说给日志。
    /// Who hears `Error::say`; events without a player tell the log.
    #[doc(hidden)]
    fn speaker(&self) -> abi::Handle;
}
/// 可以取消的事件。 / Events that can be cancelled.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 是只读通知，不能取消 / is a notification and cannot be cancelled",
    note = "想拦下这件事，请订阅它发生之前的那个事件 / to prevent this, listen to the event that comes before it"
)]
pub trait Cancel: EventType {}
/// 有发起玩家的事件。 / Events with an acting player.
#[diagnostic::on_unimplemented(message = "`{Self}` 没有发起玩家 / has no acting player")]
pub trait ByPlayer: EventType {
    /// 一定有玩家的是 `Player`，可能没有的是 `Option<Player>`。
    /// `Player` where there always is one, `Option<Player>` where there may be none.
    type Who<'a>;
    #[doc(hidden)]
    fn who<'a>(&self, server: Server<'a>) -> Self::Who<'a>;
}
/// 写着在哪个维度的事件。 / Events that name their dimension.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 没有 `dimension` 字段 / has no `dimension` field",
    note = "带位置的事件从位置里取：`e.to.dim()` / events with a location have it there: `e.to.dim()`"
)]
pub trait InDimension: EventType {
    #[doc(hidden)]
    fn dimension(&self) -> abi::Handle;
}
/// 订阅了不会改变实体并行度的事件。 / Events that keep entity ticks parallel.
#[diagnostic::on_unimplemented(
    message = "`app.on` 订阅不了 `{Self}` / `app.on` cannot listen to `{Self}`",
    note = "它是事件的话，订阅它会让每个岛的整个实体阶段改成单线程，确实需要就改用 `app.on_precise(..)` / if it is an event, listening to it makes every island tick its entities on one thread; use `app.on_precise(..)` if you really need it",
    note = "不是事件的话，处理函数写成 `fn(&self, e: On<PlayerJoin>)`，尖括号里是事件名 / otherwise write handlers as `fn(&self, e: On<PlayerJoin>)` with an event name in the angle brackets"
)]
pub trait Relaxed: EventType {}

/// 监听器可以改事件。 / A listener that may change the event.
pub struct Act;
/// 观察者只读。 / A read-only observer.
pub struct Look;
/// 能改结果的那一种。 / The kind that may change the outcome.
#[diagnostic::on_unimplemented(
    message = "观察者只能看最终结果，改不了 / observers see the final outcome and cannot change it",
    note = "要改结果，请用 `app.on(..)` 订阅 / listen with `app.on(..)` to change it"
)]
pub trait Acting {}
impl Acting for Act {}

/// 一次事件。解引用就是 ABI 记录，字段直接读：`e.pos`、`e.to.x`。
/// One event. It dereferences to the ABI record, so read fields directly: `e.pos`, `e.to.x`.
pub struct On<'a, E, M = Act> {
    record: &'a E,
    pub(super) cancelled: &'a Cell<bool>,
    pub(super) server: Server<'a>,
    mode: PhantomData<M>,
}
/// 观察者收到的事件：看得到最终取消状态，改不了。
/// The event an observer receives: the final verdict is visible and fixed.
pub type Seen<'a, E> = On<'a, E, Look>;

impl<E, M> Clone for On<'_, E, M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<E, M> Copy for On<'_, E, M> {}
impl<E, M> Deref for On<'_, E, M> {
    type Target = E;
    fn deref(&self) -> &E {
        self.record
    }
}
// 约束写在方法上而不是 impl 上：用错时编译器报的才是上面那几句。
// Bounds sit on the methods, not the impl, so misuse reports the messages above.
impl<'a, E: EventType, M> On<'a, E, M> {
    /// 已经被取消。 / Already cancelled.
    pub fn is_cancelled(self) -> bool {
        self.cancelled.get()
    }
    /// 服务端。 / The server.
    pub fn server(self) -> Server<'a> {
        self.server
    }
    /// 发起玩家，能做的事由这种事件的范围决定。可能没有玩家的事件给 `Option`。
    /// The acting player, able to do what this event's reach allows. An `Option` for events that
    /// may have none.
    pub fn player(self) -> E::Who<'a>
    where
        E: ByPlayer,
    {
        self.record.who(self.server)
    }
    /// 在哪个维度。 / The dimension it happens in.
    pub fn dim(self) -> Dimension
    where
        E: InDimension,
    {
        Dimension::from_handle(self.record.dimension()).unwrap_or_default()
    }
    /// 所在的岛，方块、实体、背包都能同步读写。 / The island, fully readable and writable.
    pub fn island(self) -> Island<'a>
    where
        E::Reach: Whole,
    {
        Island::new(self.server)
    }
    /// 只读地看方块。 / Reads blocks.
    pub fn sight(self) -> Sight<'a>
    where
        E::Reach: Looks,
    {
        Sight::new(self.server)
    }
    /// 拦下这件事。处理函数后来返回 `Err` 也照样拦下。
    /// Prevents it, even when the handler returns `Err` afterwards.
    pub fn cancel(self)
    where
        E: Cancel,
        M: Acting,
    {
        self.cancelled.set(true);
    }
    /// 放行，覆盖前面监听器的取消。 / Allows it, overriding earlier listeners.
    pub fn allow(self)
    where
        E: Cancel,
        M: Acting,
    {
        self.cancelled.set(false);
    }
}

macro_rules! events {
    ($($name:ident $kind:ident $reach:ident cancel=$cancel:ident player=$player:ident precise=$precise:ident dim=$dim:ident str[$($text:ident)*] bytes[$($data:ident)*];)*) => {
        $(
            impl EventType for abi::$name {
                const KIND: u16 = abi::$kind;
                const NAME: &'static str = stringify!($name);
                type Reach = $reach;
                fn speaker(&self) -> abi::Handle { events!(@speaker $player self) }
            }
            events!(@cancel $cancel $name);
            events!(@player $player $name $reach);
            events!(@precise $precise $name);
            events!(@dim $dim $name);
            events!(@views $name [$($text)*] [$($data)*]);
        )*
        /// 全部事件的记录类型。 / The record types of every event.
        pub mod events { $(pub use crate::abi::$name;)* }
    };
    (@speaker never $this:ident) => { 0 };
    (@speaker $_:ident $this:ident) => { $this.player };
    (@cancel yes $name:ident) => { impl Cancel for abi::$name {} };
    (@cancel no $name:ident) => {};
    (@player always $name:ident $reach:ident) => {
        impl ByPlayer for abi::$name {
            type Who<'a> = Player<'a, $reach>;
            fn who<'a>(&self, server: Server<'a>) -> Player<'a, $reach> {
                Player::new(server, self.player)
            }
        }
    };
    (@player maybe $name:ident $reach:ident) => {
        impl ByPlayer for abi::$name {
            type Who<'a> = Option<Player<'a, $reach>>;
            fn who<'a>(&self, server: Server<'a>) -> Option<Player<'a, $reach>> {
                (self.player != 0).then(|| Player::new(server, self.player))
            }
        }
    };
    (@player never $name:ident $reach:ident) => {};
    (@precise yes $name:ident) => {};
    (@precise no $name:ident) => { impl Relaxed for abi::$name {} };
    (@dim no $name:ident) => {};
    (@dim yes $name:ident) => {
        impl InDimension for abi::$name {
            fn dimension(&self) -> abi::Handle { self.dimension }
        }
    };
    (@views $name:ident [] []) => {};
    (@views $name:ident [$($text:ident)*] [$($data:ident)*]) => {
        impl<'a, M> On<'a, abi::$name, M> {
            $(
                #[doc = concat!("文本字段 `", stringify!($text), "`。 / The text field `", stringify!($text), "`.")]
                pub fn $text(self) -> &'a str {
                    // 宿主保证视图在回调期间有效；不是 UTF-8 时当成空串。
                    // The host keeps the view valid for the callback; invalid UTF-8 reads empty.
                    unsafe { self.record.$text.as_str() }.unwrap_or("")
                }
            )*
            $(
                #[doc = concat!("字节字段 `", stringify!($data), "`。 / The byte field `", stringify!($data), "`.")]
                pub fn $data(self) -> &'a [u8] {
                    unsafe { self.record.$data.as_slice() }.unwrap_or(&[])
                }
            )*
        }
    };
}
include!("event_table.rs");

/// 登记时放进 `user` 的指针指向它，回调里不查表、不加锁。
/// What `user` points at once registered, so callbacks look nothing up and take no lock.
pub(super) struct Bound<F> {
    pub core: &'static Core,
    pub handler: F,
    pub name: &'static str,
    pub strikes: AtomicU32,
}

pub(super) unsafe extern "C" fn listener<P, E, M, F, O>(
    event: *mut abi::EventHeader,
    user: u64,
) -> Status
where
    P: 'static,
    E: EventType,
    M: 'static,
    F: Fn(&P, On<'_, E, M>) -> O + Send + Sync + 'static,
    O: Outcome,
{
    let bound = unsafe { &*(user as *const Bound<F>) };
    let core = bound.core;
    let Some(plugin) = (unsafe { core.plugin_unchecked::<P>() }) else {
        return Status::NO_CONTEXT;
    };
    // 记录在整个分发期间有效。更旧的宿主给的可能短一些，后加的字段给缺省值。
    // The record stays valid during dispatch. An older host may give a shorter one, whose later
    // fields read as defaults.
    let header = unsafe { event.read() };
    if header.kind != E::KIND {
        return Status::INVALID;
    }
    let shorter;
    let record = if (header.size as usize) < size_of::<E>() {
        shorter = unsafe { prefix::<E>(event.cast(), header.size as usize) };
        &shorter
    } else {
        unsafe { &*event.cast::<E>() }
    };
    let before = header.flags & abi::CANCELLED != 0;
    let cancelled = Cell::new(before);
    let status = guard(
        core,
        bound.name,
        &bound.strikes,
        || {
            let event = On {
                record,
                cancelled: &cancelled,
                server: Server::new(core),
                mode: PhantomData,
            };
            (bound.handler)(plugin, event).into_result()
        },
        || record.speaker(),
    );
    if cancelled.get() != before {
        unsafe { (*event).flags = header.flags ^ abi::CANCELLED };
    }
    status
}
