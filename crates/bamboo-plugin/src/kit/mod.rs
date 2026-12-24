//! 高层写法：类型化事件、闭包任务、声明式命令、文本、配置、菜单和存储。入口是
//! [`crate::prelude`]，旧的 [`crate::Plugin`] 和 [`crate::export_plugin!`] 照样能用，
//! 两种写法的插件能装在同一台服务器上。
//!
//! The high-level style: typed events, closure tasks, declarative commands, text, settings, menus
//! and storage. Start from [`crate::prelude`]. The older [`crate::Plugin`] and
//! [`crate::export_plugin!`] still work, and plugins of both styles share a server.
//!
//! ```
//! use bamboo_plugin::prelude::*;
//!
//! struct Hello {
//!     visits: Stored<u32>,
//! }
//! impl Hello {
//!     fn joined(&self, e: On<PlayerJoin>) -> Result {
//!         let count = self.visits.edit(e.player(), |n| {
//!             *n += 1;
//!             Ok(*n)
//!         })?;
//!         e.player().send(text(format!("第 {count} 次来")).gold())
//!     }
//!     fn died(&self, e: On<PlayerDeath>) -> Result {
//!         // 死亡时宿主只借出一部分状态，背包要推到下一刻再碰。
//!         e.player().defer(|_: &Self, player| player.set_food(20, 5.0))?;
//!         e.player().title(text("你死了").red(), "")
//!     }
//! }
//! impl Plugin for Hello {
//!     fn load(app: &mut App<Self>) -> Result<Self> {
//!         app.on(Self::joined);
//!         app.on(Self::died);
//!         app.on(|_: &Self, e: On<PlayerChat>| {
//!             if e.text() == "quiet" {
//!                 e.cancel();
//!             }
//!         });
//!         app.on_precise(|_: &Self, e: On<EntityRide>| e.cancel());
//!         app.command(cmd("wait").run(|_: &Self, player: Player| -> Result {
//!             player.flow(|_: Me<Self>, cx: Flow| async move {
//!                 cx.player()?.send("等一秒")?;
//!                 cx.sleep(20).await?;
//!                 cx.player()?.send("到点了")
//!             })?;
//!             Ok(())
//!         }));
//!         app.command(cmd("dice").arg(arg::int("sides").range(2..=100)).run(
//!             |_: &Self, call: Call, sides: i32| call.reply(format!("d{sides}")),
//!         ));
//!         Ok(Self { visits: app.stored("visits") })
//!     }
//! }
//! plugin!(Hello);
//! ```
mod app;
mod arg;
mod block;
mod coins;
mod command;
#[cfg(feature = "config")]
mod config;
mod core;
mod dialog;
mod disk;
mod edit;
mod error;
mod event;
mod flow;
mod group;
mod id;
mod island;
mod item;
mod jobs;
mod markup;
mod math;
mod menu;
mod messages;
mod near;
mod own;
mod player;
mod rcu;
mod saved;
mod server;
mod span;
mod store;
mod text;

pub use app::{App, Listen, Plugin, Priority};
#[doc(hidden)]
pub use app::{Kit, entries};
pub use arg::{Arg, Found, FromArg, Hints, Query, Target};
pub use block::{Block, Direction, Mirror, Turn};
pub use coins::Coins;
pub use command::{Call, Cmd, Command, Handler, IntoCommand, cmd};
#[cfg(feature = "config")]
pub use config::{Config, Live, Problem};
pub use dialog::Dialog;
pub use edit::Outcome as DeathOutcome;
pub use error::{Error, Gone, Outcome, Result, ResultExt};
pub use event::{ByPlayer, Cancel, EventType, InDimension, On, Relaxed, Seen, events};
pub use flow::{Flow, Me, Signal};
pub use group::{Players, TaskGroup};
pub use id::{Dimension, PlayerId};
pub use island::{Entity, Island, Region, Sight, Ticket, Watch, World};
pub use item::{Holder, Icon, ItemDef, Recipe, Stack};
pub use jobs::{
    At, Everywhere, Later, Next, Place, Schedule, Task, Timed, Together, Turned,
    Whole as WholeWorld, With, WithEntity,
};
pub use markup::{Markup, MarkupError};
pub use math::{BlockPosExt, LocationExt, Vec3};
pub use menu::{After, Button, Closed, Menu, Press, button, input, show};
pub use messages::Messages;
pub use near::Nearby;
pub use player::{
    Blocks, Full, Mob, Nowhere, Placing, Player, Reach, Seat, Sees, Subject, Whole, Wire,
};
pub use saved::{Saved, Snapshot};
pub use server::{Remote, Server};
pub use span::Span;
pub use store::{Cooldown, IslandState, PlayerMap, Stored};
pub use text::{Click, Color, Text, keybind, text, tr};

/// 写插件要用的全部名字，包括每一种事件：`use bamboo_plugin::prelude::*;`。
/// Every name a plugin needs, all events included: `use bamboo_plugin::prelude::*;`.
pub mod prelude {
    pub use super::{
        After, App, Block, BlockPosExt, Call, Click, Closed, Coins, Color, Cooldown, DeathOutcome,
        Dialog, Dimension, Direction, Entity, Error, Flow, Gone, Hints, Holder, Icon, Island,
        IslandState, ItemDef, LocationExt, Markup, Me, Menu, Messages, Next, On, Player, PlayerId,
        PlayerMap, Plugin, Press, Priority, Query, Recipe, Region, Result, ResultExt, Saved, Seat,
        Seen, Server, Signal, Span, Stack, Stored, Target, Task, TaskGroup, Text, Ticket, Turn,
        Vec3, Watch, World, button, cmd, event::events::*, input, keybind, show, text, tr,
    };
    #[cfg(feature = "config")]
    pub use super::{Config, Live, Problem};
    pub use crate::{PayError, PersistentKey, TitleTimes, abi, plugin};
    /// 命令参数，单独放一个模块免得撞名：`arg::int("页码")`。
    /// Command arguments, in a module of their own to avoid clashes: `arg::int("page")`.
    pub mod arg {
        pub use crate::kit::arg::{
            anyone, block_pos, dimension, duration, entities, flag, int, long, number, player,
            players, position, quoted, rest, word,
        };
    }
}

/// 文档里的例子都要能编译。 / Every example of the guide has to compile.
#[cfg(all(doctest, has_guide, feature = "config"))]
#[doc = include_str!("../../../../docs/plugin-kit.md")]
struct Guide;
