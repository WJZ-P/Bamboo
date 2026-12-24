//! 用内存中的超平坦世界测试插件：真的世界、真的装载器，玩家是假的，不开端口。
//!
//! 第一个测试：
//!
//! Test plugins in an in-memory superflat world: a real world and the real loader with fake
//! players and no network port. A first test:
//!
//! ```
//! # mod greeter {
//! #     use bamboo_plugin::{Api, Plugin, Registrar, Status, abi::Handle, export_plugin};
//! #     struct Greeter(Api);
//! #     impl Plugin for Greeter {
//! #         fn on_load(registrar: &Registrar) -> Result<Self, Status> {
//! #             registrar.command("hello", 0, 0)?;
//! #             Ok(Self(registrar.api()))
//! #         }
//! #         fn on_enable(&self) -> Status { Status::OK }
//! #         fn on_disable(&self) -> Status { Status::OK }
//! #         fn on_command(&self, player: Handle, name: &str, _: u64) -> Result<(), Status> {
//! #             self.0.message(player, &format!("Hello, {name}!"))
//! #         }
//! #     }
//! #     export_plugin!(Greeter);
//! # }
//! # use greeter::bamboo_plugin_v1;
//! use bamboo_plugin_test::World;
//!
//! // 在测试里就是 `#[test] fn greets() { .. }` 的内容。 / The body of a `#[test]` function.
//! World::both_modes("greeter", bamboo_plugin_v1, |world| {
//!     let alice = world.join("Alice").unwrap();
//!     assert_eq!(world.run(alice, "/hello Bamboo"), ["Hello, Bamboo!"]);
//! });
//! ```
//!
//! - 动作（[`World::chat`]、[`World::attack`]、[`World::click_menu`]……）排在下一刻，
//!   [`World::tick`] 以后才有结果。[`World::run`]、[`World::console`]、[`World::walk`] 这些自己会推进。
//! - 旧方法返回 `bool`：没送出去是 `false`，原因印在测试输出里。没有返回值的动作送不出去就让测试
//!   失败并说明原因，比如玩家已经被踢了，见 [`World::kicked`]。
//! - 看结果：[`World::lines`] 是聊天栏，[`World::received`] 是全部收到的东西，[`World::state`]
//!   是玩家现在的样子，[`World::menu`]、[`World::sidebar`] 是屏幕。
//! - 插件返回错误或 panic，测试就失败，说明哪个插件、哪个回调、哪次宿主调用没做成。要测的就是出错时用
//!   [`World::expect_failures`]。
//! - 插件卡住不回来，30 秒以后测试失败，见 [`WorldBuilder::hang_limit`]。
//! - 测试可以放心并行：用同一个插件的测试自动排队，不同插件的同时跑。链接进来的插件在一个进程里只有
//!   一份实例，所以同一个插件做不到同时进两个世界；要真的并行，用每个测试一个进程的运行器。
//!
//! Actions such as [`World::chat`], [`World::attack`] and [`World::click_menu`] are queued for the
//! next tick and show results after [`World::tick`]; [`World::run`], [`World::console`] and
//! [`World::walk`] tick by themselves. Methods returning `bool` answer `false` when a request
//! could not be sent and print why; actions without a result fail the test instead, for instance
//! when the player was kicked, see [`World::kicked`]. Look at results with [`World::lines`] (the chat box),
//! [`World::received`] (everything received), [`World::state`] (the player now) and
//! [`World::menu`] or [`World::sidebar`] (the screen). A plugin that returns an error or panics
//! fails the test, naming the plugin, callback and failed host call; [`World::expect_failures`]
//! is for tests about failing. A plugin that never returns fails it after 30 seconds, see
//! [`WorldBuilder::hang_limit`]. Tests are safe to run in parallel: those sharing a plugin queue
//! by themselves, others run at the same time. A linked plugin has one instance per process and
//! cannot be in two worlds at once; use a runner with one process per test for true parallelism.

mod builder;
mod claims;
mod core;
mod engine;
mod logs;
mod output;
mod players;
mod received;
mod screen;
mod stage;
mod state;
mod view;
mod wire;
mod world;

pub use builder::{Entry, WorldBuilder};
pub use logs::Log;
use mc_bamboo_core::BlockPos;
pub use mc_bamboo_core::{Hand, sign::SignTextSlot as SignSide};
/// [`Received::Raw`] 里的编号。 / The ids of [`Received::Raw`].
pub use mc_bamboo_data::packets::play::clientbound as packets;
pub use mc_bamboo_protocol::packet::play::{ContainerInput, PlayRequest};
pub use output::{Output, Text};
pub use players::{Join, MenuClick};
pub use received::{Body, Received};
pub use screen::{BossBar, Menu, Score, Sidebar};
pub use stage::DimensionView;
pub use state::{Dimension, Effect, Entity, GameMode, Listing, PlayerState, Stack, Target};
pub use world::World;

/// 一个插件在测试里出的错。 / What went wrong with a plugin during a test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginFailure {
    /// 插件 id。 / Plugin id.
    pub plugin: String,
    /// 被停用的原因：panic 了，或者没能启用。 / Why it was disabled: a panic or a failed enable.
    pub disabled: Option<String>,
    /// 回调返回错误的次数。 / How many callbacks returned an error.
    pub errors: u64,
    /// 最近记下的一次：哪个回调、什么状态、哪次宿主调用。
    /// The latest one recorded: callback, status and failed host call.
    pub last_error: String,
}

impl std::fmt::Display for PluginFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "plugin `{}`", self.plugin)?;
        if let Some(reason) = &self.disabled {
            write!(f, " was disabled: {reason}")?;
        }
        if self.errors > 0 {
            let and = if self.disabled.is_some() { ", and" } else { "" };
            let times = if self.errors == 1 { "error" } else { "errors" };
            write!(
                f,
                "{and} returned {} {times}, latest: {}",
                self.errors, self.last_error
            )?;
        }
        Ok(())
    }
}

/// 测试世界的组织方式。 / Arrangement of the test world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// 单岛齐步推进。 / Advance a single island in lockstep.
    #[default]
    Lockstep,
    /// 每名玩家相隔 400 格出生，各有一个独立的岛，仍按刻齐步推进。
    /// Spawn each player 400 blocks apart on separate islands and advance in lockstep.
    MultiIsland,
    /// 同 [`Mode::MultiIsland`]，但各岛分给这么多个线程同时跑，插件回调会并发进入。
    /// 线程数为零时等同 `MultiIsland`。
    /// Like [`Mode::MultiIsland`], with the islands ticked concurrently by this many
    /// threads, so plugin callbacks run in parallel. Zero threads equals `MultiIsland`.
    ParallelIslands(usize),
}

impl Mode {
    fn multi_island(self) -> bool {
        self != Self::Lockstep
    }
    fn island_threads(self) -> usize {
        match self {
            Self::ParallelIslands(threads) => threads,
            _ => 0,
        }
    }
}

/// 一名假玩家的句柄，只能在创建它的世界使用。 / A fake player handle scoped to its world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Player {
    world: u64,
    index: usize,
}

/// 一次完成分发的事件。 / An event after its listeners have run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventOutcome {
    /// 对应 SDK 的事件常量。 / The corresponding SDK event constant.
    pub kind: u16,
    /// 宿主最终采用的取消位。 / The final cancellation flag accepted by the host.
    pub cancelled: bool,
}

/// 读取到的方块状态。 / A block state read from the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockState {
    /// 方块注册名。 / Block registry name.
    pub name: &'static str,
    /// 当前游戏版本的状态编号。 / State ID in the current game version.
    pub id: u32,
}

impl BlockState {
    /// 带全部属性的写法，如 `minecraft:oak_log[axis=x]`；[`World::set_block`] 收同样的写法。
    /// Written with every property, such as `minecraft:oak_log[axis=x]`, as [`World::set_block`]
    /// takes it.
    pub fn text(&self) -> String {
        mc_bamboo_plugin::format_state(self.id.into()).unwrap_or_else(|_| self.name.to_owned())
    }

    /// 一个属性的值。 / The value of one property.
    pub fn property(&self, name: &str) -> Option<String> {
        let text = self.text();
        let (_, properties) = text.strip_suffix(']')?.split_once('[')?;
        let mut pairs = properties
            .split(',')
            .filter_map(|pair| pair.split_once('='));
        pairs
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_owned())
    }
}

/// 非空物品栏格子的内容。 / Contents of a nonempty inventory slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// 物品注册名。 / Item registry name.
    pub name: &'static str,
    /// 物品数量。 / Stack size.
    pub count: i32,
}

/// 点中的方块面。 / Face of a clicked block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// 下表面。 / Bottom.
    Down,
    /// 上表面。 / Top.
    Up,
    /// 北面。 / North.
    North,
    /// 南面。 / South.
    South,
    /// 西面。 / West.
    West,
    /// 东面。 / East.
    East,
}

/// 对方块执行的按键操作。 / Block click action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// 开始挖掘。 / Start digging.
    Left,
    /// 用主手交互。 / Interact with the main hand.
    Right,
}

/// 与网络包中的方块坐标范围一致。 / Coordinates representable by the packed protocol position.
fn packet_pos([x, y, z]: [i32; 3]) -> Option<BlockPos> {
    ((-33_554_432..33_554_432).contains(&x)
        && (-2048..2048).contains(&y)
        && (-33_554_432..33_554_432).contains(&z))
    .then(|| BlockPos::new(x, y, z))
}

/// 世界边界和主世界建筑高度以内的格。 / A cell inside the border and overworld build height.
fn overworld_pos([x, y, z]: [i32; 3]) -> Option<BlockPos> {
    ((-29_999_984..29_999_984).contains(&x)
        && (-64..320).contains(&y)
        && (-29_999_984..29_999_984).contains(&z))
    .then(|| BlockPos::new(x, y, z))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod world_tests;
