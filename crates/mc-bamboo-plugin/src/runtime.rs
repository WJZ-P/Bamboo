//! 回调期借用和分发。 / Call-scoped borrows and dispatch.
use super::{HookTable, Plugin, abi, fields};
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
    pub(super) fn revoked(&self) -> bool {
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
    /// 主控借用整个世界 / Master borrows the whole world.
    Exclusive,
    /// 维度、区块 X/Z / Dimension and chunk.
    At(Handle, i32, i32),
    /// 跟随 UUID / Follow a player UUID.
    Player(abi::Uuid),
    /// 跟随实体持久身份 / Follow a non-player entity UUID.
    Entity(abi::Uuid),
    /// 等待传送落地的连接 / The connection whose teleport landed.
    Arrival(abi::Uuid, Handle),
    /// 在主控报告请求已作废 / Report a void request on the master.
    Retired(RetireReason),
}

/// 任务为什么没能执行，数值和契约里 `RETIRED_*` 一致。
/// Why a task never ran, with the numbers of `RETIRED_*` in the contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RetireReason {
    /// 区块没加载。 / The chunk was not loaded.
    NotLoaded = 1,
    /// 玩家不在线。 / The player was offline.
    Offline = 2,
    /// 传送被拒绝，或者人死了。 / The teleport was refused, or the player had died.
    Refused = 3,
    /// 后来的另一次传送顶替了它。 / A later teleport took its place.
    Replaced = 4,
    /// 目的地一直没准备好。 / The destination was never ready.
    TimedOut = 5,
    /// 实体没了。 / The entity was gone.
    Gone = 6,
    /// 服务器正在关。 / The server is stopping.
    Stopping = 7,
}

const _: () = {
    assert!(RetireReason::NotLoaded as u8 == abi::RETIRED_NOT_LOADED);
    assert!(RetireReason::Offline as u8 == abi::RETIRED_OFFLINE);
    assert!(RetireReason::Refused as u8 == abi::RETIRED_REFUSED);
    assert!(RetireReason::Replaced as u8 == abi::RETIRED_REPLACED);
    assert!(RetireReason::TimedOut as u8 == abi::RETIRED_TIMEOUT);
    assert!(RetireReason::Gone as u8 == abi::RETIRED_GONE);
    assert!(RetireReason::Stopping as u8 == abi::RETIRED_STOPPING);
};

impl Target {
    fn retired(self) -> RetireReason {
        match self {
            Self::Retired(reason) => reason,
            Self::At(..) => RetireReason::NotLoaded,
            Self::Player(_) | Self::Arrival(..) => RetireReason::Offline,
            Self::Global | Self::Exclusive | Self::Entity(_) => RetireReason::Gone,
        }
    }
}

/// 一个插件用 `run_global` 这类接口排的任务和还没到的回执，最多这么多件在等。真有用处的远远到不了；写错的
/// 循环到这里停下，不会把服务器的内存吃光。
///
/// Most tasks from `run_global` and its kin and receipts one plugin may have waiting. Useful plugins stay far
/// below it; a runaway loop stops here instead of taking all of the server's memory.
pub const PENDING_TASKS: usize = 65_536;

/// 等待主控编号或派出的任务。 / Submitted task awaiting numbering or dispatch.
#[derive(Clone, Copy, Debug)]
pub struct Scheduled {
    timer: Handle,
    goal: bool,
    /// 占着 [`PENDING_TASKS`] 的一个名额。 / Holds one of the [`PENDING_TASKS`].
    counted: bool,
    /// 插件装载序 / Plugin index.
    pub(super) plugin: usize,
    /// 到期目标 / Target at execution.
    pub target: Target,
    /// 延时刻数 / Delay in ticks.
    pub delay: u32,
    /// 入口和不透明值 / Callbacks and cookie.
    task: abi::Task,
    /// 来自回执，办不成必须说一声，关服也一样。
    /// From a receipt, whose failure must be reported even at shutdown.
    promised: bool,
}

impl Scheduled {
    /// 这件事办不成了，`reason` 在退役回调里问得到。
    /// It will not be done; the retired callback can ask for `reason`.
    #[must_use]
    pub fn because(mut self, reason: RetireReason) -> Self {
        self.target = Target::Retired(reason);
        self
    }

    /// 两个回调必须来一个，不能丢。 / One of its two callbacks must arrive; it cannot be dropped.
    pub fn promised(&self) -> bool {
        self.promised
    }

    /// 提交它的插件，装载序。 / Load index of the plugin that submitted it.
    pub fn owner(&self) -> usize {
        self.plugin
    }
}

/// 交回后生效的插件区块票操作。 / Plugin chunk ticket change applied on hand-back.
#[derive(Clone, Copy, Debug)]
pub enum TicketChange {
    /// 申请一张新的加载票。 / Acquire one load ticket.
    Acquire {
        /// 本次运行的票句柄。 / Runtime ticket handle.
        ticket: Handle,
        /// 维度。 / Dimension.
        dim: Handle,
        /// 区块 X。 / Chunk X.
        x: i32,
        /// 区块 Z。 / Chunk Z.
        z: i32,
    },
    /// 释放自有票。 / Release an owned ticket.
    Release(Handle),
    /// 申请带半径和档位的票，记录里的 `ticket` 是它的句柄。
    /// Acquire a ticket with a radius and level; `ticket` in the record is its handle.
    Place(abi::ChunkTicket),
}

impl TicketChange {
    /// 票归属插件的装载序。 / Owning plugin's load index.
    pub fn owner(self) -> usize {
        let id = match self {
            Self::Acquire { ticket, .. }
            | Self::Release(ticket)
            | Self::Place(abi::ChunkTicket { ticket, .. }) => ticket,
        };
        ((id >> 32) as usize).saturating_sub(1)
    }
}

/// 同一次提交内的完整物品。 / Resolved stacks for a single atomic commit.
pub struct SlotChange {
    /// 目标槽号。 / Target slot.
    pub slot: i32,
    /// 期望的原值。 / Expected previous stack.
    pub expected: mc_bamboo_protocol::item::ItemStack,
    /// 成功时的新值。 / Replacement on success.
    pub replacement: mc_bamboo_protocol::item::ItemStack,
}

/// 一组 1.4 的游戏侧方法，每个都缺省返回 `UNAVAILABLE`；`then` 里的照抄。
/// One group of 1.4 game methods, each defaulting to `UNAVAILABLE`; `then` is copied as is.
macro_rules! defaults {
    ($(#[$doc:meta])* pub trait $name:ident(&mut self) {
        $($(#[$note:meta])* fn $method:ident($($arg:ident: $kind:ty),* $(,)?) -> $answer:ty;)*
    } $(then {$($rest:tt)*})?) => {
        $(#[$doc])*
        pub trait $name {
            $(
                $(#[$note])*
                fn $method(&mut self, $($arg: $kind),*) -> std::result::Result<$answer, Status> {
                    let _ = ($($arg,)*);
                    Err(Status::UNAVAILABLE)
                }
            )*
            $($($rest)*)?
        }
    };
    ($(#[$doc:meta])* pub trait $name:ident(&self): Send + Sync {
        $($(#[$note:meta])* fn $method:ident($($arg:ident: $kind:ty),* $(,)?) -> $answer:ty;)*
    }) => {
        $(#[$doc])*
        pub trait $name: Send + Sync {
            $(
                $(#[$note])*
                fn $method(&self, $($arg: $kind),*) -> std::result::Result<$answer, Status> {
                    let _ = ($($arg,)*);
                    Err(Status::UNAVAILABLE)
                }
            )*
        }
    };
}

mod anywhere;
mod args;
pub(super) mod blocks;
pub(super) mod entities;
pub(super) mod ledger;
mod places;
pub(super) mod players;
#[cfg(test)]
mod probe;
pub(super) mod regions;
mod remote;
pub(super) mod server;
pub(super) mod stacks;
pub(super) use anywhere::Sources;
pub use args::Receipt;
pub use blocks::{BlocksAnywhere, BlocksContext, ChunkReader, MapRect};
pub use entities::EntitiesContext;
pub use players::{PlayersAnywhere, PlayersContext, ResourcePack};
pub use regions::{RegionsAnywhere, RegionsContext};
pub use server::{NameTagLayer, ServerAnywhere, ServerContext};
pub use stacks::{StacksContext, Trade, Window, WindowCell};

/// 1.4 的几组一样都不实现，给测试和不碰世界的上下文用。
/// Leaves every 1.4 group unimplemented, for tests and contexts without a world.
#[macro_export]
macro_rules! plain_context {
    ($($name:ty),* $(,)?) => {$(
        impl $crate::PlayersContext for $name {}
        impl $crate::EntitiesContext for $name {}
        impl $crate::StacksContext for $name {}
        impl $crate::BlocksContext for $name {}
        impl $crate::RegionsContext for $name {}
        impl $crate::ServerContext for $name {}
    )*};
}
plain_context!(());

/// 游戏层为一次回调实际持有的资源。1.4 起的方法按主题分在六个上级 trait 里。
/// Resources borrowed by one game callback. Methods since 1.4 live in the six supertraits.
pub trait Context:
    PlayersContext + EntitiesContext + StacksContext + BlocksContext + RegionsContext + ServerContext
{
    /// None retires a removed goal. False skips this turn without dropping the timer.
    fn goal_due(&mut self, _: usize, _: Handle, _: Handle) -> Option<bool> {
        None
    }

    /// 当前借用的资源类别。 / Actual borrow kind.
    fn context_kind(&self) -> Result<u8, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 只读归属检查。 / Check ownership without loading.
    fn owns_chunk(&mut self, _: Handle, _: i32, _: i32) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 已持有的选区内玩家。 / Owned players in a bounded box.
    fn players_in(&mut self, _: abi::Area) -> Result<Vec<Handle>, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 已持有的选区内非玩家实体。 / Snapshot non-player entities in a bounded box.
    fn entities_in(
        &mut self,
        _: abi::Area,
        _: Option<i32>,
    ) -> Result<Vec<abi::EntitySubject>, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// Geometry only. Never load or borrow another island to resolve a hit.
    fn raycast_entity(
        &mut self,
        _: abi::Location,
        _: abi::Location,
        _: Handle,
    ) -> Result<abi::EntityHit, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 测试可达性.
    fn can_navigate_to(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: abi::Location,
        _: i32,
    ) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 开始寻路.
    fn navigate_to(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: abi::Location,
        _: f64,
        _: i32,
        _: u32,
    ) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查看导航进度.
    fn navigation(&mut self, _: usize, _: abi::Handle) -> Result<abi::NavigationInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取路径节点.
    fn navigation_node(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: u32,
    ) -> Result<abi::BlockPos, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 停止插件导航.
    fn stop_navigation(&mut self, _: usize, _: abi::Handle) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 暂停插件导航.
    fn pause_navigation(&mut self, _: usize, _: abi::Handle) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 恢复插件导航.
    fn resume_navigation(&mut self, _: usize, _: abi::Handle) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 调整行进速度.
    fn set_navigation_speed(&mut self, _: usize, _: abi::Handle, _: f64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置返航点.
    fn set_home(&mut self, _: usize, _: abi::Handle, _: abi::Location) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取返航点.
    fn home(&mut self, _: usize, _: abi::Handle) -> Result<abi::Location, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 删除返航点.
    fn clear_home(&mut self, _: usize, _: abi::Handle) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 发起返航.
    fn return_home(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: f64,
        _: i32,
        _: u32,
    ) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 朝向坐标.
    fn look_at(&mut self, _: usize, _: abi::Handle, _: abi::Location) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 请求跳跃.
    fn mob_jump(&mut self, _: usize, _: abi::Handle) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 注册自定义 AI 目标.
    fn add_goal(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: u8,
        _: u32,
        _: abi::Task,
    ) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取自定义目标.
    fn goal(&mut self, _: usize, _: abi::Handle, _: u64) -> Result<abi::GoalInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 启停自定义目标.
    fn set_goal_enabled(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: u64,
        _: bool,
    ) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 调整目标优先级.
    fn set_goal_priority(&mut self, _: usize, _: abi::Handle, _: u64, _: u8) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 移除自定义目标.
    fn remove_goal(&mut self, _: usize, _: abi::Handle, _: u64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 统计本插件目标.
    fn goal_count(&mut self, _: usize, _: abi::Handle) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 清除本插件的目标.
    fn clear_goals(&mut self, _: usize, _: abi::Handle) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取世界时钟.
    fn world_clock(&mut self, _: abi::Handle) -> Result<abi::ClockInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置绝对时间.
    fn set_world_time(&mut self, _: abi::Handle, _: i64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 增减世界时间.
    fn add_world_time(&mut self, _: abi::Handle, _: i64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置时间流速.
    fn set_clock_rate(&mut self, _: abi::Handle, _: f32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 暂停或恢复时钟.
    fn set_clock_paused(&mut self, _: abi::Handle, _: bool) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取主世界天气.
    fn world_weather(&mut self, _: abi::Handle) -> Result<abi::WeatherInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 修改天气.
    fn set_weather(&mut self, _: abi::Handle, _: u8, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取世界边界.
    fn world_border(&mut self, _: abi::Handle) -> Result<abi::BorderInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 移动边界中心.
    fn set_border_center(&mut self, _: abi::Handle, _: f64, _: f64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 调整边界直径.
    fn set_border_size(&mut self, _: abi::Handle, _: f64, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置越界伤害.
    fn set_border_damage(&mut self, _: abi::Handle, _: f64, _: f64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置边界警告.
    fn set_border_warning(&mut self, _: abi::Handle, _: i32, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 对单名玩家隐藏目标.
    fn hide_from(&mut self, _: usize, _: abi::Handle, _: abi::DataTarget) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 撤销本插件的隐藏.
    fn show_to(&mut self, _: usize, _: abi::Handle, _: abi::DataTarget) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询合并的隐藏状态.
    fn is_hidden_from(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: abi::DataTarget,
    ) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询自身隐藏标记.
    fn is_hidden_by_me(
        &mut self,
        _: usize,
        _: abi::Handle,
        _: abi::DataTarget,
    ) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 统计本插件隐藏目标.
    fn hidden_count(&mut self, _: usize, _: abi::Handle) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 还原本插件隐藏的目标.
    fn clear_hidden(&mut self, _: usize, _: abi::Handle) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取基础值和生效值 / Read base, effective value, default, bounds and modifier count.
    fn attribute(&mut self, _: abi::DataTarget, _: i32) -> Result<abi::AttributeInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置基础值 / Set the persistent base value.
    fn set_attribute_base(&mut self, _: abi::DataTarget, _: i32, _: f64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 还原基础值 / Restore the default base without removing modifiers.
    fn reset_attribute_base(&mut self, _: abi::DataTarget, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取自己的临时修饰符 / Read a temporary modifier owned by this plugin.
    fn attribute_modifier(
        &mut self,
        _: usize,
        _: abi::DataTarget,
        _: i32,
        _: &str,
    ) -> Result<abi::AttributeModifier, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 添加或替换自己的临时修饰符 / Upsert an owned transient modifier.
    fn set_attribute_modifier(
        &mut self,
        _: usize,
        _: abi::DataTarget,
        _: i32,
        _: &str,
        _: abi::AttributeModifier,
    ) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 移除自己的临时修饰符 / Remove one owned transient modifier.
    fn remove_attribute_modifier(
        &mut self,
        _: usize,
        _: abi::DataTarget,
        _: i32,
        _: &str,
    ) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 清除自己在一项属性上的加成 / Clear owned modifiers on one attribute and return the count.
    fn clear_attribute_modifiers(
        &mut self,
        _: usize,
        _: abi::DataTarget,
        _: i32,
    ) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询生物装备槽掉率 / Read a mob equipment drop chance.
    fn equipment_drop_chance(&mut self, _: Handle, _: i32) -> Result<f32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置生物装备槽掉率 / Set a mob equipment drop chance.
    fn set_equipment_drop_chance(&mut self, _: Handle, _: i32, _: f32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 重置生物装备槽掉率 / Reset the slot to the vanilla default.
    fn reset_equipment_drop_chance(&mut self, _: Handle, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取生物行为标志 / Read the mob behavior bit mask.
    fn mob_flags(&mut self, _: Handle) -> Result<u32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 切换一项生物行为 / Set one mob behavior flag.
    fn set_mob_flag(&mut self, _: Handle, _: u32, _: bool) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取氧气值 / Read air supply.
    fn air_supply(&mut self, _: abi::DataTarget) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置氧气值 / Set air supply.
    fn set_air_supply(&mut self, _: abi::DataTarget, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取冻结刻数 / Read frozen ticks.
    fn freeze_ticks(&mut self, _: abi::DataTarget) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置冻结刻数 / Set frozen ticks.
    fn set_freeze_ticks(&mut self, _: abi::DataTarget, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取剩余燃烧刻数 / Read fire ticks.
    fn fire_ticks(&mut self, _: abi::DataTarget) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置剩余燃烧刻数 / Set fire ticks.
    fn set_fire_ticks(&mut self, _: abi::DataTarget, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取伤害冷却 / Read damage cooldown.
    fn damage_cooldown(&mut self, _: abi::DataTarget) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置伤害冷却 / Set damage cooldown.
    fn set_damage_cooldown(&mut self, _: abi::DataTarget, _: i32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取吸收生命值 / Read absorption.
    fn absorption(&mut self, _: abi::DataTarget) -> Result<f32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置吸收生命值 / Set absorption.
    fn set_absorption(&mut self, _: abi::DataTarget, _: f32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取累计摔落距离 / Read fall distance.
    fn fall_distance(&mut self, _: abi::DataTarget) -> Result<f64, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置累计摔落距离 / Set fall distance.
    fn set_fall_distance(&mut self, _: abi::DataTarget, _: f64) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询是否着地 / Check whether the target is grounded.
    fn is_grounded(&mut self, _: abi::DataTarget) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取受伤动画剩余刻数 / Read remaining hurt animation ticks.
    fn hurt_ticks(&mut self, _: abi::DataTarget) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取上次伤害比较值 / Read the last damage used by the cooldown check.
    fn last_damage(&mut self, _: abi::DataTarget) -> Result<f32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取眼睛位置 / Read eye coordinates.
    fn eye_location(&mut self, _: abi::DataTarget) -> Result<abi::Location, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取世界坐标碰撞箱 / Read world-space bounds.
    fn entity_bounds(&mut self, _: abi::DataTarget) -> Result<abi::EntityBounds, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询饥饿消耗度 / Read player food exhaustion.
    fn player_exhaustion(&mut self, _: Handle) -> Result<f32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置饥饿消耗度 / Set player food exhaustion.
    fn set_player_exhaustion(&mut self, _: Handle, _: f32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取当前伤害 / Read current damage before mitigation.
    fn event_damage(&mut self) -> Result<f32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 修改当前伤害 / Stage damage before mitigation.
    fn set_event_damage(&mut self, _: f32) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 查询此次伤害的来源 / Read the current damage source.
    fn damage_source(&mut self) -> Result<abi::DamageInfo, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 比较全部前值后一次写入。 / Compare all slots before applying any edit.
    fn commit_slots(&mut self, _: abi::DataTarget, _: &[SlotChange]) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }

    /// 查询在线玩家的权限。 / Check a player's permission.
    fn has_permission(&self, _: Handle, _: &str) -> Result<bool, Status> {
        Err(Status::UNAVAILABLE)
    }

    /// 装饰当前聊天，使用内联聊天类型。 / Decorate this chat with an inline type.
    fn chat_decorate_inline(&mut self, _: &str, _: &str, _: &str) -> Status {
        Status::UNAVAILABLE
    }

    /// 读自有 Boss 栏。 / Read an owned boss bar.
    fn boss_bar_read(&self, _: usize, _: &str) -> Result<String, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 提交自有 Boss 栏改动。 / Submit a change to an owned boss bar.
    fn boss_bar_write(
        &mut self,
        _: usize,
        _: u8,
        _: &str,
        _: u32,
        _: Handle,
        _: &str,
    ) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }

    /// 设置列表页眉页脚。 / Set tab header and footer.
    fn tab_header_footer(&mut self, _: Handle, _: &str, _: &str) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 设置列表显示名。 / Set tab display name.
    fn tab_display_name(&mut self, _: Handle, _: &str) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }

    /// 读计分板快照。 / Read the scoreboard snapshot.
    fn scoreboard_read(&self, _: u8, _: &str, _: &str, _: u8) -> Result<String, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 将计分板写入交给主控。 / Submit a scoreboard write to the master.
    fn scoreboard_write(&mut self, _: u8, _: &str, _: &str, _: i32, _: &str) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }

    /// 请求替换当前聊天。 / Request a replacement for the current chat message.
    fn chat_replace(&mut self, _: &str, _: bool) -> Status {
        Status::UNAVAILABLE
    }
    /// 请求当前聊天的装饰。 / Request a decoration for the current chat message.
    fn chat_decorate(&mut self, _: &str, _: &str, _: &str) -> Status {
        Status::UNAVAILABLE
    }
    /// 在当前监听器返回后提交或撤销聊天修改。 / Commit or discard chat edits after a listener returns.
    fn finish_chat_listener(&mut self, _: bool, _: &mut u16) {}

    /// 当前事件格列表的格数（爆炸、骨粉、海绵）。 / Number of cells in the current event's list.
    fn event_block_count(&self) -> Result<usize, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 当前事件格列表的第 `index` 格，含本监听器尚未提交的修改。
    /// Cell `index` of the current event's list, including this listener's pending edit.
    fn event_block(&self, _: usize) -> Option<abi::BlockPos> {
        None
    }
    /// 把事件格列表收窄成给出的格，监听器返回后才生效。
    /// Narrow the event's cell list; takes effect when the listener returns.
    fn set_event_blocks(&mut self, _: &[abi::BlockPos]) -> Status {
        Status::UNAVAILABLE
    }
    /// 当前事件的可改数值，含本监听器尚未提交的修改。
    /// The current event's editable amount, including this listener's pending edit.
    fn event_amount(&self) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 改当前事件的可改数值，监听器返回后才生效。
    /// Replace the editable amount; takes effect when the listener returns.
    fn set_event_amount(&mut self, _: i32) -> Status {
        Status::UNAVAILABLE
    }
    /// 当前事件的物品列表长度，含本监听器尚未提交的修改。
    /// Length of the current event's item list, including this listener's pending edit.
    fn event_item_count(&self) -> Result<usize, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 当前事件物品列表的第 `index` 项。 / Item `index` of the current event's list.
    fn event_item(&self, _: usize) -> Option<abi::Item> {
        None
    }
    /// 替换当前事件的物品列表，监听器返回后才生效。
    /// Replace the item list; takes effect when the listener returns.
    fn set_event_items(&mut self, _: &[abi::Item]) -> Status {
        Status::UNAVAILABLE
    }
    /// 在当前监听器返回后提交或撤销格列表和数值修改。 / Commit or discard list and amount edits.
    fn finish_block_listener(&mut self, _: bool) {}
    fn finish_damage_listener(&mut self, _: bool) {}

    /// 发送给持有的玩家 / Send to an owned player.
    fn send_payload(&mut self, _: Handle, _: &str, _: &[u8]) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 查询该玩家公告的通道 / Query the player's advertised channels.
    fn player_channel(&mut self, _: Handle, _: &str) -> Result<bool, Status> {
        Err(Status::NOT_OWNED)
    }

    /// 提交网络监听器的本次修改。 / Stage network listener edits.
    fn network_reply(&mut self, _: &str) -> Status {
        Status::NO_CONTEXT
    }

    /// 提交插件票操作。 / Submit a plugin ticket change.
    fn chunk_ticket(&mut self, _: TicketChange) -> Status {
        Status::UNAVAILABLE
    }
    /// 独占上下文的世界统计。 / Counts from an exclusively borrowed world.
    fn world_stats(&mut self) -> Result<abi::WorldStats, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取完整方块实体 NBT / Read full block entity NBT.
    fn read_block_entity(&mut self, _: Handle, _: abi::BlockPos) -> Result<Vec<u8>, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 通过方块实体编解码写入 NBT / Apply NBT through the block entity codec.
    fn write_block_entity(&mut self, _: Handle, _: abi::BlockPos, _: &[u8]) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取方块容器格 / Read a block container slot.
    fn container_slot(&mut self, _: Handle, _: abi::BlockPos, _: i32) -> Result<abi::Item, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 写入方块容器格 / Write a block container slot.
    fn set_container_slot(
        &mut self,
        _: Handle,
        _: abi::BlockPos,
        _: i32,
        _: abi::Item,
    ) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取插值后的群系 / Read the interpolated biome.
    fn biome(&mut self, _: Handle, _: abi::BlockPos) -> Result<u32, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取指定高度图的首个空闲 Y / Read the first free Y for the given heightmap.
    fn heightmap(&mut self, _: Handle, _: i32, _: i32, _: u8) -> Result<i32, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 按持久身份查本岛实体 / Look up a local entity by UUID.
    fn entity_by_uuid(&mut self, _: abi::Uuid) -> Result<Handle, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 按运行时编号查本岛实体 / Look up a local entity by runtime ID.
    fn entity_by_id(&mut self, _: i32) -> Result<Handle, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取实体身份、类型和位置 / Read entity identity, type and position.
    fn entity_subject(&mut self, _: Handle) -> Result<abi::EntitySubject, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取实体速度 / Read entity velocity.
    fn entity_velocity(&mut self, _: Handle) -> Result<abi::Velocity, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置实体速度 / Set entity velocity.
    fn set_entity_velocity(&mut self, _: Handle, _: abi::Velocity) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 移动本岛实体 / Move an entity within its island.
    fn set_entity_position(&mut self, _: Handle, _: abi::Location) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 转换本岛实体类型 / Convert the type of a local entity.
    fn set_entity_type(&mut self, _: Handle, _: i32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 打开只读虚拟箱。 / Open a read-only chest for one player.
    fn open_chest(
        &mut self,
        _: usize,
        _: Handle,
        _: &str,
        _: Vec<mc_bamboo_protocol::item::ItemStack>,
        _: u64,
    ) -> Result<i32, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 读取本插件窗口标记。 / Identify an owned window.
    fn chest_user(&mut self, _: usize, _: Handle, _: i32) -> Result<u64, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 完成本插件窗口的一次点击。 / Resolve one owned chest click.
    fn finish_chest(&mut self, _: usize, _: Handle, _: i32, _: &str) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 给本岛玩家显示内联对话框 / Show an inline dialog to one owned player.
    fn show_dialog(&mut self, _: Handle, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 生物是否启用原版 AI / Whether vanilla AI is enabled.
    fn entity_ai(&mut self, _: Handle) -> Result<bool, Status> {
        Err(Status::NOT_OWNED)
    }
    /// A snapshot only. The all-zero record represents no current target.
    fn entity_target(&mut self, _: Handle) -> Result<abi::AttackTarget, Status> {
        Err(Status::UNAVAILABLE)
    }
    /// Resolve in the actor's current dimension. None explicitly clears the target.
    fn change_entity_target(&mut self, _: Handle, _: Option<abi::Uuid>) -> Result<(), Status> {
        Err(Status::UNAVAILABLE)
    }
    /// 切换单个生物的原版 AI / Toggle vanilla AI on one mob.
    fn set_entity_ai(&mut self, _: Handle, _: bool) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取活体生命值 / Read a living entity's health.
    fn entity_health(&mut self, _: Handle) -> Result<f32, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置活体生命值 / Set a living entity's health.
    fn set_entity_health(&mut self, _: Handle, _: f32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取自定义名的文本组件 / Read the custom name as a JSON text component.
    fn entity_name(&mut self, _: Handle) -> Result<String, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 写入自定义名，空串清除 / Set a JSON text component or clear it with an empty string.
    fn set_entity_name(&mut self, _: Handle, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取标签字符串数组 / Read the tags as a JSON array of strings.
    fn entity_tags(&mut self, _: Handle) -> Result<String, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 添加或删除标签 / Add or remove a tag.
    fn set_entity_tag(&mut self, _: Handle, _: &str, _: u8) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 在本岛生成实体 / Spawn an entity on this island.
    fn spawn_entity(&mut self, _: i32, _: abi::Location) -> Result<Handle, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 永久移除本岛实体 / Permanently remove a local entity.
    fn remove_entity(&mut self, _: Handle) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 上坐骑，零载具表示下坐骑 / Mount a vehicle or dismount with a zero vehicle.
    fn ride_entity(&mut self, _: Handle, _: Handle) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取本插件本岛的独立随机源 / Draw from this plugin's island random stream.
    fn island_random(&mut self, _: usize) -> Result<u64, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 读取本岛插件槽 / Read a slot from this plugin's island storage.
    fn island_value(&mut self, _: usize, _: u64) -> Result<String, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 写入本岛插件槽 / Write a slot in this plugin's island storage.
    fn set_island_value(&mut self, _: usize, _: u64, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }

    /// 将传送及回执交给玩家岛。 / Submit a teleport and its completion to the owning island.
    fn request_teleport(
        &mut self,
        _: Handle,
        _: abi::Location,
        _: f32,
        _: f32,
        _: Scheduled,
    ) -> Status {
        Status::NOT_OWNED
    }
    /// 生命值 / health points.
    fn health(&mut self, _: abi::Handle) -> Result<f32, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置生命值 / Set health points.
    fn set_health(&mut self, _: abi::Handle, _: f32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 饥饿及饱和度 / Food and saturation.
    fn food(&mut self, _: abi::Handle) -> Result<abi::Food, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置饥饿及饱和度 / Set food and saturation.
    fn set_food(&mut self, _: abi::Handle, _: abi::Food) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 等级、经验值及进度 / Level, total experience and progress.
    fn experience(&mut self, _: abi::Handle) -> Result<abi::Experience, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置经验 / Set experience.
    fn set_experience(&mut self, _: abi::Handle, _: abi::Experience) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 设置游戏模式 / Set game mode.
    fn set_game_mode(&mut self, _: abi::Handle, _: u8) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 查当前效果 / Read an active effect.
    fn effect(&mut self, _: abi::Handle, _: i32) -> Result<abi::MobEffect, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 施加效果 / Apply a status effect.
    fn add_effect(&mut self, _: abi::Handle, _: abi::MobEffect) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 移除效果 / Remove a status effect.
    fn remove_effect(&mut self, _: abi::Handle, _: i32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 踢出玩家 / Disconnect a player.
    fn kick(&mut self, _: abi::Handle, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 发送标题与副标题 / Send title and subtitle.
    fn title(&mut self, _: abi::Handle, _: &str, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 发送动作栏 / Show action bar text.
    fn action_bar(&mut self, _: abi::Handle, _: &str) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 在玩家位置播放声音 / Play a sound at the player.
    fn sound(&mut self, _: abi::Handle, _: i32, _: f32, _: f32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 在玩家位置显示粒子 / Show particles at the player.
    fn particles(&mut self, _: abi::Handle, _: &str, _: i32) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 复制当前岛的完整格内容。 / Copy an owned inventory slot.
    fn copy_slot(
        &mut self,
        _: abi::DataTarget,
        _: i32,
    ) -> Result<mc_bamboo_protocol::item::ItemStack, Status> {
        Err(Status::NOT_OWNED)
    }
    /// 覆盖当前岛的格。 / Replace an owned inventory slot.
    fn write_slot(
        &mut self,
        _: abi::DataTarget,
        _: i32,
        _: &mc_bamboo_protocol::item::ItemStack,
    ) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 借看对象存档里各插件的字段。 / Look at the plugin fields in the object's save.
    fn look_persistent(
        &mut self,
        _: abi::DataTarget,
        _: &mut fields::Look<'_>,
    ) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
    /// 就地改对象存档里各插件的字段，真改了才标记存档。
    /// Edit the plugin fields in the object's save in place, marking it only when they changed.
    fn edit_persistent(
        &mut self,
        _: abi::DataTarget,
        _: &mut fields::Edit<'_>,
    ) -> Result<(), Status> {
        Err(Status::NOT_OWNED)
    }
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
    /// 读一整块长方体，按 y、z、x 排（x 最快），读不到的格子写 `Handle::MAX`。`out` 正好一格
    /// 一个。
    /// Read a box in y, z, x order (x fastest) with `Handle::MAX` for cells that cannot be read.
    /// `out` holds exactly one entry per cell.
    fn read_blocks(
        &self,
        area: abi::Area,
        out: &mut [std::mem::MaybeUninit<Handle>],
    ) -> Result<(), Status> {
        let (lo, hi) = (area.min, area.max);
        let mut cells = out.iter_mut();
        for y in lo.y..hi.y {
            for z in lo.z..hi.z {
                for x in lo.x..hi.x {
                    let state = match self.read_block(area.dimension, abi::BlockPos { x, y, z }) {
                        Ok(state) => state,
                        Err(Status::NOT_OWNED) => Handle::MAX,
                        Err(status) => return Err(status),
                    };
                    cells.next().ok_or(Status::INVALID)?.write(state);
                }
            }
        }
        Ok(())
    }
    /// 修改方块 / Set an owned block.
    fn write_block(&mut self, _: Handle, _: abi::BlockPos, _: Handle) -> Status {
        Status::NOT_OWNED
    }
    /// 主控刻或其快照 / Master tick or its snapshot.
    fn tick(&self) -> i64 {
        0
    }
    /// 向主控提交任务 / Submit a task to the master.
    fn schedule(&mut self, _: Scheduled) -> Status {
        Status::NO_CONTEXT
    }
    /// 抽中计时的一次回调的自身耗时（纳秒，未放大），记给回调所在的岛。只在抽中时调用。
    /// Exclusive nanoseconds of one sampled callback, unscaled, charged to its island.
    fn charge(&mut self, _plugin: usize, _nanos: u64) {}
}
impl Context for () {}

pub(super) mod combat;
pub(super) mod extensions;
pub(super) mod fault;
pub(super) mod items;
pub(super) mod platform;
pub(super) mod queries;
pub(super) mod timers;

use fault::{early, failed, traced};

struct Active<'a> {
    hooks: &'a HookTable,
    world: bool,
    context: RefCell<&'a mut dyn Context>,
    items: RefCell<items::ItemCopies>,
    lease: Option<&'a Lease>,
    plugin: &'a Plugin,
    index: usize,
    callback: &'static str,
    depth: u8,
    /// 这一层在计时：自己抽中了，或者外层在计时（内层的耗时要从外层扣掉）。
    /// This frame is timed: sampled itself, or the outer frame is timed and needs the
    /// inner time to subtract.
    timing: bool,
    /// 嵌套进来的回调用掉的纳秒，从本层的计时里扣掉。只在本层计时时累计。
    /// Nanoseconds spent in nested callbacks; accumulated only while this frame is timed.
    nested: Cell<u64>,
    /// 直接调别的插件用的。 / For calling other plugins directly.
    calls: platform::calls::Nested,
    /// 最后一次没做成的宿主调用。 / The last host call that failed.
    fault: Cell<Option<fault::Fault>>,
    /// 正在跑 `retired` 时，任务没执行的原因。 / Why the task never ran, while in `retired`.
    retired: Cell<Option<RetireReason>>,
}

impl Active<'_> {
    /// 补全只看得到请求本身，连任务也不能排；从里面调的服务也一样。
    /// A suggestion only sees its request and cannot even schedule a task, nor can the services
    /// called from it.
    fn suggesting(&self) -> bool {
        self.calls.suggesting
    }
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
fn frame<R>(f: impl FnOnce(Option<&Active<'_>>) -> R) -> R {
    ACTIVE.with(|slot| f(unsafe { slot.get().as_ref() }))
}
fn active<R>(f: impl FnOnce(Option<&Active<'_>>) -> R) -> R {
    frame(|s| f(s.filter(|s| s.world)))
}
pub(super) extern "C" fn current_component() -> u32 {
    frame(|f| {
        f.and_then(|v| v.plugin.component)
            .map_or(u32::MAX, |c| c.index)
    })
}

/// 正在调宿主的是第几个插件，不在回调里就没有。
/// Which plugin is calling the host; none outside a callback.
pub fn caller() -> Option<usize> {
    frame(|f| f.map(|f| f.index))
}

/// 当前 `retired` 回调的任务为什么没执行；别的回调里没有。
/// Why the task of the current `retired` callback never ran; none in other callbacks.
pub fn retire_reason() -> Option<RetireReason> {
    frame(|f| f?.retired.get())
}

struct Restore(*const Active<'static>);
impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

/// 给致命信号的处理函数用：只读指针，不分配。 / For fatal signal handlers: reads pointers only.
pub(super) fn name_current(tell: &mut dyn FnMut(&str, &'static str)) -> bool {
    frame(|s| s.map(|s| tell(&s.plugin.id, s.callback))).is_some()
}

pub(super) fn current() -> Option<(String, &'static str)> {
    frame(|s| s.map(|s| (s.plugin.id.clone(), s.callback)))
}

pub(super) fn with_logger(write: impl FnOnce(&Plugin) -> Status) -> Option<Status> {
    frame(|s| {
        s.map(|s| {
            if s.lease.is_some_and(Lease::revoked) {
                return Status::NO_CONTEXT;
            }
            write(s.plugin)
        })
    })
}
/// 借出这次回调的上下文做一次宿主调用；没做成就记下是哪个函数。
/// Run one host call with the context of this callback, recording the function if it fails.
fn context<F: FnOnce(&mut dyn Context, usize) -> Status>(f: F) -> Status {
    let status = borrow(f).unwrap_or_else(|status| status);
    if status != Status::OK {
        return failed(std::any::type_name::<F>(), status);
    }
    status
}
/// 借出这次回调的上下文，借不到时说明原因；记下是哪个函数归调用的那层管。
/// Lend the context of this callback, or explain why not; recording the function is up to the caller.
fn borrow<T>(f: impl FnOnce(&mut dyn Context, usize) -> T) -> Result<T, Status> {
    frame(|s| {
        let s = s.ok_or(Status::NO_CONTEXT)?;
        if !s.world || s.lease.is_some_and(Lease::revoked) {
            return Err(fault::no_context(s));
        }
        let mut ctx = s
            .context
            .try_borrow_mut()
            .map_err(|_| fault::no_context(s))?;
        Ok(f(*ctx, s.index))
    })
}
/// 先看给没给结果的位置，再做事：没给的话什么都不能动。
/// Check for a place to put the result before doing anything: without one nothing may change.
unsafe fn fill<T, F: FnOnce(&mut dyn Context, usize) -> Result<T, Status>>(
    out: *mut T,
    f: F,
) -> Status {
    context(|ctx, plugin| {
        if out.is_null() {
            return no_output();
        }
        unsafe { output(out, f(ctx, plugin)) }
    })
}
#[cold]
fn no_output() -> Status {
    crate::fail!(INVALID, "the output pointer is null")
}
#[cold]
fn no_task() -> Status {
    crate::fail!(INVALID, "the task has no function to call")
}
pub(super) unsafe extern "C" fn network_reply(input: abi::Str) -> Status {
    traced!(frame(|f| {
        let Some(f) =
            f.filter(|f| !f.world && !f.suggesting() && !f.lease.is_some_and(Lease::revoked))
        else {
            return crate::fail!(
                NO_CONTEXT,
                "only a login or server list callback that is still awaited can reply"
            );
        };
        if input.len > 98301 {
            return crate::fail!(INVALID, "the reply is {} bytes, over 98301", input.len);
        }
        let Some(text) = (unsafe { input.as_str() }) else {
            return crate::fail!(INVALID, "text is not valid UTF-8");
        };
        f.context
            .try_borrow_mut()
            .map_or(Status::NO_CONTEXT, |mut c| c.network_reply(text))
    }))
}
const COMMAND: usize = abi::EVENT_COUNT;
const SUGGESTION: usize = COMMAND + 1;
const TASK: usize = SUGGESTION + 1;
const RETIRED: usize = TASK + 1;
pub(super) const ENABLE: usize = RETIRED + 1;
pub(super) const DISABLE: usize = ENABLE + 1;
const PERMISSION: usize = DISABLE + 1;
pub(super) const ASYNC: usize = PERMISSION + 1;
const CHUNK_VIEW: usize = ASYNC + 1;
const MERGE: usize = CHUNK_VIEW + 1;
const SERVICE: usize = MERGE + 1;
pub(super) const CALLBACK_COUNT: usize = SERVICE + 1;
pub(super) const NAMES: [&str; CALLBACK_COUNT] = [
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
    "EntitySpawn",
    "EntityRemove",
    "EntityHurt",
    "EntityDeath",
    "PlayerAttackEntity",
    "ChunkDelivered",
    "ChunkReclaimed",
    "WeatherChange",
    "TimeJump",
    "WorldSave",
    "DatapackReload",
    "HeldSlotChange",
    "ItemConsume",
    "InventoryDrag",
    "CraftResult",
    "EntityTame",
    "EntityBreed",
    "ProjectileHit",
    "TargetChange",
    "EntityRide",
    "ConsoleCommand",
    "PreLogin",
    "ServerListPing",
    "PluginMessage",
    "BlockExplode",
    "PistonMove",
    "FluidFlow",
    "BlockBurn",
    "FireSpread",
    "BlockGrow",
    "BlockSpread",
    "LeavesDecay",
    "BlockForm",
    "BlockFade",
    "EntityChangeBlock",
    "BlockFertilize",
    "MoistureChange",
    "SpongeAbsorb",
    "CauldronLevelChange",
    "BlockTeleport",
    "BlockIgnite",
    "TntPrime",
    "StructureGrow",
    "FluidLevelChange",
    "BlockDispense",
    "FurnaceBurn",
    "BlockCook",
    "Brew",
    "InventoryMoveItem",
    "NotePlay",
    "BellRing",
    "BlockReceiveGameEvent",
    "BlockExp",
    "PortalCreate",
    "BlockDropItem",
    "CookStart",
    "FurnaceExtract",
    "BrewingFuel",
    "InventoryPickupItem",
    "BlockDispenseArmor",
    "BlockShearEntity",
    "CrafterCraft",
    "CompostItem",
    "SpawnerSpawn",
    "BeaconEffect",
    "BlockDispenseLoot",
    "VaultChangeState",
    "EntityReceiveGameEvent",
    "BlockDamage",
    "BlockDamageAbort",
    "BlockCanBuild",
    "PlayerHarvestBlock",
    "PlayerShearEntity",
    "PlayerFish",
    "PlayerBedEnter",
    "PlayerBedLeave",
    "ExplosionPrime",
    "EntityPortal",
    "PlayerToggle",
    "PlayerSwapHands",
    "PlayerItemDamage",
    "PlayerItemBreak",
    "EntityPickupItem",
    "EntityTeleport",
    "EntityCombust",
    "ItemDespawn",
    "ItemMerge",
    "EntityResurrect",
    "PlayerItemMend",
    "InventoryCreative",
    "PlayerAnimation",
    "EnchantItem",
    "TradeSelect",
    "PlayerTrade",
    "StonecutterSelect",
    "LoomSelect",
    "PrepareResult",
    "RecipeDiscover",
    "RecipeBookClick",
    "PrepareEnchant",
    "LecternTake",
    "BookEdit",
    "PlayerMove",
    "InventorySearch",
    "ClientOptions",
    "LocaleChange",
    "ResourcePackStatus",
    "PlayerInput",
    "PlayerJump",
    "PlayerKick",
    "AdvancementCriterion",
    "AdvancementDone",
    "PlayerOpenSign",
    "PlayerItemCooldown",
    "PlayerLeashEntity",
    "PlayerUnleashEntity",
    "EntityUnleash",
    "EntityPotionEffect",
    "EntityKnockback",
    "EntityDropItem",
    "EntityToggleGlide",
    "EntityToggleSwim",
    "EntityInteract",
    "PlayerItemFrameChange",
    "PlayerNameEntity",
    "PlayerRiptide",
    "PlayerElytraBoost",
    "PlayerArmorChange",
    "PlayerSetSpawn",
    "PlayerStopUsingItem",
    "PotionSplash",
    "LingeringPotionSplash",
    "AreaEffectCloudApply",
    "ExpBottle",
    "FireworkExplode",
    "EntityPlace",
    "SheepDyeWool",
    "SheepRegrowWool",
    "SlimeSplit",
    "CreeperPower",
    "PigZap",
    "StriderTemperatureChange",
    "BatToggleSleep",
    "PiglinBarter",
    "VillagerCareerChange",
    "VillagerAcquireTrade",
    "VillagerReplenishTrade",
    "HorseJump",
    "EntityEnterLoveMode",
    "EntitySpellCast",
    "PlayerChangedMainHand",
    "PlayerReadyArrow",
    "PlayerVelocity",
    "PlayerFlowerPotManipulate",
    "PlayerHealthChange",
    "PlayerAbsorptionChange",
    "PlayerAirChange",
    "PlayerFreezeChange",
    "PlayerBurningChange",
    "PlayerLevelChange",
    "PlayerSaturationChange",
    "PlayerExhaustionChange",
    "PlayerGroundChange",
    "PlayerHandChange",
    "PlayerAttributeChange",
    "EntityHealthChange",
    "EntityAirChange",
    "EntityFreezeChange",
    "EntityBurningChange",
    "EntityGroundChange",
    "EntityAggressionChange",
    "EntityBabyChange",
    "EntityWaterChange",
    "EntityArrowCountChange",
    "EntityStingerCountChange",
    "EntityFlagsChange",
    "EntityEquipmentChange",
    "EntityAttributeChange",
    "EntityDrops",
    "EntityDamaged",
    "EntityLoaded",
    "CustomClick",
    "WindowClick",
    "WindowClose",
    "PlayerDying",
    "Announcement",
    "LoginVerdict",
    "ContainerChange",
    "BlockChanges",
    "RegionCross",
    "command",
    "suggestion",
    "task",
    "retired",
    "on_enable",
    "on_disable",
    "permission",
    "async task",
    "chunk view",
    "on_islands_merged",
    "service call",
];
pub(super) fn busy(p: &Plugin) -> Option<&'static str> {
    active_callbacks(p).next().map(|(name, _)| name)
}

/// 还没回来的回调和个数。 / Callbacks still inside, with their counts.
pub(super) fn active_callbacks(p: &Plugin) -> impl Iterator<Item = (&'static str, usize)> + '_ {
    NAMES
        .into_iter()
        .enumerate()
        .map(|(kind, name)| (name, p.meters.active(kind)))
        .filter(|&(_, count)| count != 0)
}

/// 只给相关插件的事件：区域、窗口、自定义点击是哪个插件的就给哪个，实体载入要看有没有它的持久键，
/// 方块变化要看它登记了哪些原因。走 [`HookTable::dispatch`] 编译不过，免得一个插件收到另一个
/// 插件的点击、又把 `user` 当成自己的。
///
/// Events only the concerned plugins receive: the owner of a region, window or custom click, those
/// whose persistent keys an entity carries, those that asked for a cause of block changes. They do
/// not compile through [`HookTable::dispatch`], so no plugin mistakes another's `user` for its own.
pub const fn addressed(kind: u16) -> bool {
    matches!(
        kind,
        abi::ENTITY_LOADED
            | abi::CUSTOM_CLICK
            | abi::WINDOW_CLICK
            | abi::WINDOW_CLOSE
            | abi::BLOCK_CHANGES
            | abi::REGION_CROSS
    )
}

impl HookTable {
    /// 权限提供者注册后，所有在线玩家查询先问它；它没有意见、出错或已停用时按缺省等级算。
    /// The registered provider is asked first for every online player; the default level decides
    /// when it abstains, fails or is disabled.
    pub fn allows(
        &self,
        player: Handle,
        uuid: abi::Uuid,
        name: &str,
        level: u8,
        dimension: Handle,
        key: &str,
    ) -> bool {
        self.ask_provider(player, uuid, name, level, dimension, key)
            .unwrap_or_else(|| {
                self.permission_level(key)
                    .is_some_and(|needed| level >= needed)
            })
    }

    /// 只问权限提供者。没有提供者，或者它没有意见、出错、已停用，都是 `None`：调用方按缺省等级算。
    /// Ask the provider alone. `None` without one, or when it abstains, fails or is disabled; the
    /// caller then falls back to the default level.
    pub fn ask_provider(
        &self,
        player: Handle,
        uuid: abi::Uuid,
        name: &str,
        level: u8,
        dimension: Handle,
        key: &str,
    ) -> Option<bool> {
        let provider = self.frozen.provider.as_ref()?;
        let subject = abi::PermissionSubject {
            player,
            uuid,
            name: abi::Str::borrowed(name),
            level,
            dimension,
        };
        let mut answer = 0;
        let status = self.labelled(
            provider.owner,
            PERMISSION,
            Some(key),
            &mut (),
            None,
            || unsafe {
                (provider.call)(
                    &subject,
                    abi::Str::borrowed(key),
                    provider.user,
                    &mut answer,
                )
            },
        );
        // 没有意见、出错、已经停用，都按登记的缺省等级算。
        // An abstaining, failing or disabled provider leaves it to the registered default level.
        (status == Status::OK && answer != abi::PERMISSION_DEFAULT).then_some(answer == 1)
    }

    /// 有过提供者，已经停用了。 / There was a provider and it is disabled.
    pub fn provider_gone(&self) -> bool {
        let provider = self.frozen.provider.as_ref();
        provider.is_some_and(|provider| self.frozen.plugins[provider.owner].disabled())
    }

    /// 缺省的最低 OP 等级。 / The registered default OP level.
    pub fn permission_level(&self, key: &str) -> Option<u8> {
        self.frozen.permissions.get(key).copied()
    }

    /// 是否需要为插件发布权限名单。 / Whether plugins need an online permission roster.
    pub fn has_permissions(&self) -> bool {
        !self.frozen.permissions.is_empty()
            || self.frozen.provider.is_some()
            || self
                .frozen
                .trees
                .iter()
                .any(|tree| tree.nodes.iter().any(|node| node.permission.is_some()))
    }

    pub(super) fn callback(
        &self,
        index: usize,
        kind: usize,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
        call: impl FnOnce() -> Status,
    ) -> Status {
        self.labelled(index, kind, None, ctx, lease, call)
    }

    /// 同 [`Self::callback`]，`label` 在日志里指明是哪条命令、哪个节点。
    /// As [`Self::callback`]; `label` tells which command or node in the log.
    fn labelled(
        &self,
        index: usize,
        kind: usize,
        label: Option<&str>,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
        call: impl FnOnce() -> Status,
    ) -> Status {
        assert_callback_thread();
        let plugin = &self.frozen.plugins[index];
        if plugin.disabled() && kind != DISABLE {
            return Status::NO_CONTEXT;
        }
        // 不借世界的回调也能调别的插件的服务，一样要数层数。
        // Callbacks without a world can call other plugins' services too, so they count as well.
        let (depth, outer_timing, outer_world, outer_stopping, outer_suggesting) = frame(|s| {
            s.map_or((1, false, false, false, false), |s| {
                let calls = &s.calls;
                (
                    s.depth + 1,
                    s.timing,
                    s.world,
                    calls.stopping,
                    calls.suggesting,
                )
            })
        });
        let stopping = kind == DISABLE || kind == SERVICE && outer_stopping;
        let suggesting = kind == SERVICE && outer_suggesting;
        if depth > 8 {
            tracing::error!(
                plugin = plugin.id(),
                callback = NAMES[kind],
                "plugin callback depth exceeds eight"
            );
            return Status::INVALID;
        }
        let slot = &plugin.meters.mine()[kind];
        let count = &slot.active;
        count.fetch_add(1, Ordering::SeqCst);
        struct Count<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for Count<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let _count = Count(count);
        if lease.is_some_and(Lease::revoked)
            || self.frozen.stopped.load(Ordering::SeqCst) && !stopping
        {
            return Status::NO_CONTEXT;
        }
        // 抽样计时：抽中的记进本插件；外层在计时时也要计，只为从外层扣掉，不记进本插件。
        // 这样外层抽中的那次自身耗时总是完整扣掉了内层，各插件的估算互不污染。
        // Sampled timing: a sampled call is recorded for this plugin; while the outer frame
        // is timed this one is timed too, only so the outer can subtract it. A sampled
        // outer call thus always excludes its inner calls, and estimates never mix.
        let sampled = slot.count();
        let timing = sampled || outer_timing;
        let frame = Active {
            hooks: self,
            // 被调的服务用的是调用方借到的东西。 / A called service has what its caller borrowed.
            world: (kind != SERVICE || outer_world)
                && kind != ASYNC
                && kind != CHUNK_VIEW
                && kind != usize::from(abi::PRE_LOGIN)
                && kind != usize::from(abi::LOGIN_VERDICT)
                && kind != usize::from(abi::SERVER_LIST_PING),
            context: RefCell::new(ctx),
            items: RefCell::default(),
            lease,
            plugin,
            index,
            callback: NAMES[kind],
            depth,
            timing,
            nested: Cell::new(0),
            fault: Cell::new(None),
            retired: Cell::new(None),
            calls: platform::calls::Nested::new(stopping, suggesting),
        };
        let restore = Restore(ACTIVE.replace((&raw const frame).cast()));
        let start = timing.then(std::time::Instant::now);
        let result = call();
        drop(restore);
        if let Some(start) = start {
            let spent = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
            if sampled {
                let own = spent.saturating_sub(frame.nested.get());
                slot.sample(own);
                frame.context.borrow_mut().charge(index, own);
            }
            if outer_timing {
                self::frame(|outer| {
                    if let Some(outer) = outer {
                        outer.nested.set(outer.nested.get().saturating_add(spent));
                    }
                });
            }
        }
        plugin.settle(kind, label, result, frame.fault.take())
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
        const { assert!(!addressed(E::KIND), "use dispatch_to for this event") };
        unsafe { self.dispatch_with(event, ctx, lease, |_, _| true, |_, _, _| {}) }
    }

    /// 同 [`Self::dispatch`]，由 `to` 逐个决定。它收到监听器所属插件的装载序和将要交出去的那份
    /// 记录：返回 `false` 就跳过；也可以改这份记录，只有这个插件看得到，比如把别人的 `user` 抹掉。
    /// [`addressed`] 里的事件只能走这里。
    ///
    /// As [`Self::dispatch`], with `to` deciding per listener. It receives the load index of the
    /// listening plugin and the copy about to be handed over: return `false` to skip it, or edit
    /// the copy for that plugin alone, for instance to blank another plugin's `user`. Events in
    /// [`addressed`] can only be sent this way.
    ///
    /// # Safety
    /// 事件中的视图在分发期间有效，包括 `to` 换上的。 / Views in the event, and any `to` puts in, stay valid for dispatch.
    pub unsafe fn dispatch_to<E: Event>(
        &self,
        to: impl Fn(usize, &mut E) -> bool,
        event: &mut E,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) -> Status {
        let to = |listener: &crate::Registration, copy: &mut E| to(listener.plugin, copy);
        unsafe { self.dispatch_with(event, ctx, lease, to, |_, _, _| {}) }
    }

    /// 聊天额外提交由本次监听器提出的替换或装饰。 / Commit replacement or decoration requested by each chat listener.
    ///
    /// # Safety
    /// 正文视图在分发期间有效。 / The body view must remain valid for dispatch.
    pub unsafe fn dispatch_chat(
        &self,
        event: &mut abi::PlayerChat,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) -> Status {
        unsafe {
            self.dispatch_with(
                event,
                ctx,
                lease,
                |_, _| true,
                |ctx, accept, flags| ctx.finish_chat_listener(accept, flags),
            )
        }
    }

    /// 带格列表的事件（爆炸、骨粉、海绵）只采纳可写监听器成功返回时的列表修改。
    /// Events with a cell list commit list edits from accepted listeners only.
    ///
    /// # Safety
    /// 事件中的视图在分发期间有效。 / Views in the event must remain valid for dispatch.
    pub unsafe fn dispatch_listed<E: Event>(
        &self,
        event: &mut E,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) -> Status {
        const { assert!(!addressed(E::KIND), "use dispatch_to for this event") };
        unsafe {
            self.dispatch_with(
                event,
                ctx,
                lease,
                |_, _| true,
                |ctx, accept, _| ctx.finish_block_listener(accept),
            )
        }
    }

    unsafe fn dispatch_with<E: Event>(
        &self,
        event: &mut E,
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
        to: impl Fn(&crate::Registration, &mut E) -> bool,
        mut finish: impl FnMut(&mut dyn Context, bool, &mut u16),
    ) -> Status {
        let kind = E::KIND;
        // 种类是编译期的常量，没有坐标的事件不会有按区域听的登记。
        // The kind is a compile-time constant; events without coordinates have no such listener.
        let located = const { places::located(E::KIND) };
        let mut flags = event.header().flags;
        for listener in self.listeners_for(kind) {
            if flags & abi::CANCELLED != 0 && listener.flags & abi::IGNORE_CANCELLED != 0 {
                continue;
            }
            if located
                && listener.within
                && !unsafe {
                    regions::reaches(kind, (&raw const *event).cast(), listener.plugin, ctx)
                }
            {
                continue;
            }
            let mut copy = *event;
            *copy.header() = abi::EventHeader {
                kind,
                size: size_of::<E>() as u32,
                flags,
            };
            if !to(listener, &mut copy) {
                continue;
            }
            let status = self.callback(listener.plugin, usize::from(kind), ctx, lease, || unsafe {
                (listener.call)((&raw mut copy).cast(), listener.user)
            });
            if status == Status::INVALID && active(|s| s.is_some_and(|s| s.depth >= 8)) {
                return status;
            }
            if kind == abi::ENTITY_RIDE
                && !event.can_cancel()
                && copy.header().flags & abi::CANCELLED != 0
            {
                tracing::debug!(
                    plugin = listener.plugin,
                    "ignored cancellation of forced dismount"
                );
            }
            let accept = status == Status::OK && listener.priority != abi::MONITOR;
            // 返回错误的监听器已经设好的取消位照算，它改过的数值和列表不算；panic 的都不算。
            // A listener that returned an error keeps its veto but not its other edits; one
            // that panicked keeps neither.
            if status != Status::PANICKED && listener.priority != abi::MONITOR && event.can_cancel()
            {
                flags = copy.header().flags & abi::CANCELLED;
            }
            if matches!(kind, abi::PLAYER_HURT | abi::ENTITY_HURT) {
                ctx.finish_damage_listener(accept);
            }
            // 种类是编译期的常量，别的事件这三行什么都不剩。
            // The kind is a compile-time constant; other events compile these three to nothing.
            if const { entities::edits(E::KIND) } {
                ctx.finish_entity_edits(kind, accept);
            }
            if const { stacks::edits(E::KIND) } {
                // 收走窗口里的东西不算修改，最后一级的监听器也能收。
                // Collecting from a closing window is no edit, so a monitor may do it as well.
                let accept = accept || kind == abi::WINDOW_CLOSE && status == Status::OK;
                ctx.finish_item_edits(kind, accept);
            }
            if const { server::edits(E::KIND) } {
                ctx.finish_server_edits(kind, accept);
            }
            finish(ctx, accept, &mut flags);
        }
        event.header().flags = flags;
        #[cfg(feature = "test-observer")]
        if let Some(observer) = &self.observer {
            observer(kind, flags & abi::CANCELLED != 0);
        }
        Status::OK
    }

    /// 已登记的根命令 / Registered command roots.
    pub fn commands(&self) -> &[Command] {
        &self.frozen.commands
    }

    /// 执行一条已解析命令 / Execute a registered command.
    pub fn command(
        &self,
        index: usize,
        sender: Handle,
        args: &str,
        ctx: &mut dyn Context,
    ) -> Status {
        let Some(cmd) = self.frozen.commands.get(index) else {
            return Status::NOT_FOUND;
        };
        self.labelled(cmd.plugin, COMMAND, Some(&cmd.name), ctx, None, || unsafe {
            (cmd.call)(sender, abi::Str::borrowed(args), cmd.user)
        })
    }
    /// 冻结的参数命令树。 / Frozen parameter command trees.
    pub fn command_trees(&self) -> &[super::CommandTree] {
        &self.frozen.trees
    }

    /// 执行一个参数节点。 / Execute a parameter command node.
    pub fn parsed_command(
        &self,
        tree: usize,
        node: usize,
        sender: Handle,
        args: &[super::Argument],
        ctx: &mut dyn Context,
    ) -> Status {
        let Some(tree) = self.frozen.trees.get(tree) else {
            return Status::NOT_FOUND;
        };
        let Some(node) = tree.nodes.get(node) else {
            return Status::NOT_FOUND;
        };
        let Some(call) = node.execute else {
            return Status::NOT_FOUND;
        };
        let name = tree.nodes.first().map(|root| root.name.as_str());
        self.labelled(tree.plugin, COMMAND, name, ctx, None, || {
            super::command::with_arguments(args, |args| unsafe { call(sender, args, node.user) })
        })
    }

    /// 在补全线程上调用插件，整个调用期间无宿主上下文。 / Run a suggestion on its worker without a host context.
    pub fn suggest(
        &self,
        tree: usize,
        node: usize,
        input: &super::SuggestionInput,
        values: &mut Vec<String>,
    ) {
        let tree = &self.frozen.trees[tree];
        let node = &tree.nodes[node];
        let Some(call) = node.suggest else {
            return;
        };
        let plugin = &self.frozen.plugins[tree.plugin];
        let slot = &plugin.meters.mine()[SUGGESTION];
        let count = &slot.active;
        count.fetch_add(1, Ordering::SeqCst);
        if !self.frozen.stopped.load(Ordering::SeqCst) && !plugin.disabled() {
            // 补全线程上没有外层回调，只看自己抽没抽中。
            // No outer callback on the suggestion worker; only this call's sample matters.
            let start = slot.count().then(std::time::Instant::now);
            let (status, fault) =
                self.suggesting(tree.plugin, || input.call(call, node.suggest_user, values));
            if let Some(start) = start {
                slot.sample(u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX));
            }
            let name = tree.nodes.first().map(|root| root.name.as_str());
            if plugin.settle(SUGGESTION, name, status, fault) != Status::OK {
                values.clear();
            }
        }
        count.fetch_sub(1, Ordering::SeqCst);
    }

    /// 在补全线程上替这个插件跑：世界碰不到，哪条线程都能问的照常，也说得出没做成的是哪个宿主函数。
    /// Run for this plugin on a suggestion worker: the world stays out of reach, what any thread may
    /// ask still works, and the host call that failed can be named.
    fn suggesting(
        &self,
        index: usize,
        call: impl FnOnce() -> Status,
    ) -> (Status, Option<fault::Fault>) {
        let mut nowhere = ();
        let frame = Active {
            hooks: self,
            world: false,
            context: RefCell::new(&mut nowhere),
            items: RefCell::default(),
            lease: None,
            plugin: &self.frozen.plugins[index],
            index,
            callback: NAMES[SUGGESTION],
            depth: 1,
            timing: false,
            nested: Cell::new(0),
            fault: Cell::new(None),
            retired: Cell::new(None),
            calls: platform::calls::Nested::new(false, true),
        };
        let restore = Restore(ACTIVE.replace((&raw const frame).cast()));
        let status = call();
        drop(restore);
        (status, frame.fault.take())
    }

    /// Allocate a bounded entity timer. The opaque token also distinguishes a
    /// removed goal from a later registration with the same user ID.
    pub fn goal_timer(
        &self,
        plugin: usize,
        uuid: abi::Uuid,
        interval: u32,
        mut task: abi::Task,
    ) -> Result<(Scheduled, u64), Status> {
        if !(1..=1200).contains(&interval) || task.call.is_none() {
            return Err(Status::INVALID);
        }
        let timer = self
            .frozen
            .plugins
            .get(plugin)
            .ok_or(Status::INVALID)?
            .timers
            .reserve(interval)?;
        task.retired = None;
        Ok((
            Scheduled {
                timer,
                plugin,
                goal: true,
                counted: false,
                target: Target::Entity(uuid),
                delay: 1,
                task,
                promised: false,
            },
            timer,
        ))
    }
    /// Release a reservation if the goal could not be attached.
    pub fn discard_goal_timer(&self, task: Scheduled) {
        if task.goal
            && let Some(plugin) = self.frozen.plugins.get(task.plugin)
        {
            plugin.timers.remove(task.timer)
        }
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
        let Some(plugin) = self.frozen.plugins.get(task.plugin) else {
            return;
        };
        if task.counted {
            plugin.settled();
        }
        let period = if task.timer == 0 {
            0
        } else {
            let Some(period) = plugin.timers.begin(task.timer, retired) else {
                return;
            };
            period
        };
        let call = if retired {
            task.task.retired
        } else {
            task.task.call
        };
        let Some(call) = call else { return };
        let run = if task.goal {
            let Some(winner) = ctx.goal_due(task.plugin, player, task.timer) else {
                plugin.timers.remove(task.timer);
                return;
            };
            winner
        } else {
            true
        };
        // 周期任务这一次没做成也接着排下一次。 / A failed run does not end a repeating task.
        if run {
            let kind = if retired { RETIRED } else { TASK };
            self.callback(task.plugin, kind, ctx, lease, || {
                if retired {
                    frame(|f| f.map(|f| f.retired.set(Some(task.target.retired()))));
                }
                unsafe { call(player, task.task.user) }
            });
        }
        if period != 0 {
            let valid = !plugin.disabled()
                && !self.frozen.stopped.load(Ordering::SeqCst)
                && !lease.is_some_and(Lease::revoked)
                && ctx.tick().checked_add(i64::from(period)).is_some();
            if !valid
                || !plugin.timers.pending(task.timer)
                || ctx.schedule(Scheduled {
                    delay: period,
                    counted: false,
                    ..task
                }) != Status::OK
            {
                plugin.timers.remove(task.timer);
            }
        }
    }
    pub(super) fn lifecycle_context(
        &self,
        index: usize,
        enable: bool,
        ctx: &mut dyn Context,
        call: abi::LifecycleFn,
    ) -> Status {
        self.callback(
            index,
            if enable { ENABLE } else { DISABLE },
            ctx,
            None,
            || unsafe {
                if let Some(c) = self.frozen.plugins[index].component {
                    (c.lifecycle)(c.index, u8::from(enable))
                } else {
                    call()
                }
            },
        )
    }
}

mod sealed {
    pub trait Sealed {}
}
impl sealed::Sealed for abi::PlayerFish {}
impl Event for abi::PlayerFish {
    const KIND: u16 = abi::PLAYER_FISH;
    fn header(&mut self) -> &mut abi::EventHeader {
        &mut self.header
    }
    fn can_cancel(&self) -> bool {
        self.state != abi::FISH_FAILED_ATTEMPT
    }
}
impl sealed::Sealed for abi::EntityRide {}
impl Event for abi::EntityRide {
    const KIND: u16 = abi::ENTITY_RIDE;
    fn header(&mut self) -> &mut abi::EventHeader {
        &mut self.header
    }
    fn can_cancel(&self) -> bool {
        self.can_cancel != 0
    }
}
impl sealed::Sealed for abi::RegionCross {}
impl Event for abi::RegionCross {
    const KIND: u16 = abi::REGION_CROSS;
    fn header(&mut self) -> &mut abi::EventHeader {
        &mut self.header
    }
    fn can_cancel(&self) -> bool {
        self.can_cancel != 0
    }
}
/// 可分发的 ABI 记录。 / Dispatchable ABI records.
pub trait Event: sealed::Sealed + Copy {
    /// 契约种类 / Contract kind.
    const KIND: u16;
    /// 此次事件是否接受否决。 / Whether this transition accepts a veto.
    fn can_cancel(&self) -> bool {
        abi::cancellable(Self::KIND)
    }
    /// 共同前缀 / Common header.
    fn header(&mut self) -> &mut abi::EventHeader;
}
macro_rules! events {
    ($($name:ident: $kind:ident),*) => {$(
        impl sealed::Sealed for abi::$name {}
        impl Event for abi::$name { const KIND:u16=abi::$kind; fn header(&mut self)-> &mut abi::EventHeader { &mut self.header } }
    )*}
}
events!(PluginMessage:PLUGIN_MESSAGE,ConsoleCommand:CONSOLE_COMMAND,PlayerJoin:PLAYER_JOIN,PlayerQuit:PLAYER_QUIT,PlayerChat:PLAYER_CHAT,PlayerCommand:PLAYER_COMMAND,BlockBreak:BLOCK_BREAK,BlockPlace:BLOCK_PLACE,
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
ItemPickup:ITEM_PICKUP,
EntitySpawn:ENTITY_SPAWN,
EntityRemove:ENTITY_REMOVE,
EntityHurt:ENTITY_HURT,
EntityDeath:ENTITY_DEATH,
PlayerAttackEntity:PLAYER_ATTACK_ENTITY,
ChunkDelivered:CHUNK_DELIVERED,
ChunkReclaimed:CHUNK_RECLAIMED,
WeatherChange:WEATHER_CHANGE,
TimeJump:TIME_JUMP,
WorldSave:WORLD_SAVE,
HeldSlotChange:HELD_SLOT_CHANGE,
ItemConsume:ITEM_CONSUME,
InventoryDrag:INVENTORY_DRAG,
CraftResult:CRAFT_RESULT,
EntityTame:ENTITY_TAME,
EntityBreed:ENTITY_BREED,
ProjectileHit:PROJECTILE_HIT,
TargetChange:TARGET_CHANGE,

DatapackReload:DATAPACK_RELOAD,
BlockExplode:BLOCK_EXPLODE,
PistonMove:PISTON_MOVE,
FluidFlow:FLUID_FLOW,
BlockBurn:BLOCK_BURN,
FireSpread:FIRE_SPREAD,
BlockGrow:BLOCK_GROW,
BlockSpread:BLOCK_SPREAD,
LeavesDecay:LEAVES_DECAY,
BlockForm:BLOCK_FORM,
BlockFade:BLOCK_FADE,
EntityChangeBlock:ENTITY_CHANGE_BLOCK,
BlockFertilize:BLOCK_FERTILIZE,
MoistureChange:MOISTURE_CHANGE,
SpongeAbsorb:SPONGE_ABSORB,
CauldronLevelChange:CAULDRON_LEVEL_CHANGE,
BlockTeleport:BLOCK_TELEPORT,
BlockIgnite:BLOCK_IGNITE,
TntPrime:TNT_PRIME,
StructureGrow:STRUCTURE_GROW,
FluidLevelChange:FLUID_LEVEL_CHANGE,
BlockDispense:BLOCK_DISPENSE,
FurnaceBurn:FURNACE_BURN,
BlockCook:BLOCK_COOK,
Brew:BREW,
InventoryMoveItem:INVENTORY_MOVE_ITEM,
NotePlay:NOTE_PLAY,
BellRing:BELL_RING,
BlockReceiveGameEvent:BLOCK_RECEIVE_GAME_EVENT,
BlockExp:BLOCK_EXP,
PortalCreate:PORTAL_CREATE,
BlockDropItem:BLOCK_DROP_ITEM,
CookStart:COOK_START,
FurnaceExtract:FURNACE_EXTRACT,
BrewingFuel:BREWING_FUEL,
InventoryPickupItem:INVENTORY_PICKUP_ITEM,
BlockDispenseArmor:BLOCK_DISPENSE_ARMOR,
BlockShearEntity:BLOCK_SHEAR_ENTITY,
CrafterCraft:CRAFTER_CRAFT,
CompostItem:COMPOST_ITEM,
SpawnerSpawn:SPAWNER_SPAWN,
BeaconEffect:BEACON_EFFECT,
BlockDispenseLoot:BLOCK_DISPENSE_LOOT,
VaultChangeState:VAULT_CHANGE_STATE,
EntityReceiveGameEvent:ENTITY_RECEIVE_GAME_EVENT,
BlockDamage:BLOCK_DAMAGE,
BlockDamageAbort:BLOCK_DAMAGE_ABORT,
BlockCanBuild:BLOCK_CAN_BUILD,
PlayerHarvestBlock:PLAYER_HARVEST_BLOCK,
PlayerShearEntity:PLAYER_SHEAR_ENTITY,
PlayerBedEnter:PLAYER_BED_ENTER,
PlayerBedLeave:PLAYER_BED_LEAVE,
ExplosionPrime:EXPLOSION_PRIME,
EntityPortal:ENTITY_PORTAL,
PlayerToggle:PLAYER_TOGGLE,
PlayerSwapHands:PLAYER_SWAP_HANDS,
PlayerItemDamage:PLAYER_ITEM_DAMAGE,
PlayerItemBreak:PLAYER_ITEM_BREAK,
EntityPickupItem:ENTITY_PICKUP_ITEM,
EntityTeleport:ENTITY_TELEPORT,
EntityCombust:ENTITY_COMBUST,
ItemDespawn:ITEM_DESPAWN,
ItemMerge:ITEM_MERGE,
EntityResurrect:ENTITY_RESURRECT,
PlayerItemMend:PLAYER_ITEM_MEND,
InventoryCreative:INVENTORY_CREATIVE,
PlayerAnimation:PLAYER_ANIMATION,
EnchantItem:ENCHANT_ITEM,
TradeSelect:TRADE_SELECT,
PlayerTrade:PLAYER_TRADE,
StonecutterSelect:STONECUTTER_SELECT,
LoomSelect:LOOM_SELECT,
PrepareResult:PREPARE_RESULT,
RecipeDiscover:RECIPE_DISCOVER,
RecipeBookClick:RECIPE_BOOK_CLICK,
PrepareEnchant:PREPARE_ENCHANT,
LecternTake:LECTERN_TAKE,
BookEdit:BOOK_EDIT,
PlayerMove:PLAYER_MOVE,
InventorySearch:INVENTORY_SEARCH,
ClientOptions:CLIENT_OPTIONS,
LocaleChange:LOCALE_CHANGE,
ResourcePackStatus:RESOURCE_PACK_STATUS,
PlayerInput:PLAYER_INPUT,
PlayerJump:PLAYER_JUMP,
PlayerKick:PLAYER_KICK,
AdvancementCriterion:ADVANCEMENT_CRITERION,
AdvancementDone:ADVANCEMENT_DONE,
PlayerOpenSign:PLAYER_OPEN_SIGN,
PlayerItemCooldown:PLAYER_ITEM_COOLDOWN,
PlayerLeashEntity:PLAYER_LEASH_ENTITY,
PlayerUnleashEntity:PLAYER_UNLEASH_ENTITY,
EntityUnleash:ENTITY_UNLEASH,
EntityPotionEffect:ENTITY_POTION_EFFECT,
EntityKnockback:ENTITY_KNOCKBACK,
EntityDropItem:ENTITY_DROP_ITEM,
EntityToggleGlide:ENTITY_TOGGLE_GLIDE,
EntityToggleSwim:ENTITY_TOGGLE_SWIM,
EntityInteract:ENTITY_INTERACT,
PlayerItemFrameChange:PLAYER_ITEM_FRAME_CHANGE,
PlayerNameEntity:PLAYER_NAME_ENTITY,
PlayerRiptide:PLAYER_RIPTIDE,
PlayerElytraBoost:PLAYER_ELYTRA_BOOST,
PlayerArmorChange:PLAYER_ARMOR_CHANGE,
PlayerSetSpawn:PLAYER_SET_SPAWN,
PlayerStopUsingItem:PLAYER_STOP_USING_ITEM,
PotionSplash:POTION_SPLASH,
LingeringPotionSplash:LINGERING_POTION_SPLASH,
AreaEffectCloudApply:AREA_EFFECT_CLOUD_APPLY,
ExpBottle:EXP_BOTTLE,
FireworkExplode:FIREWORK_EXPLODE,
EntityPlace:ENTITY_PLACE,
SheepDyeWool:SHEEP_DYE_WOOL,
SheepRegrowWool:SHEEP_REGROW_WOOL,
SlimeSplit:SLIME_SPLIT,
CreeperPower:CREEPER_POWER,
PigZap:PIG_ZAP,
StriderTemperatureChange:STRIDER_TEMPERATURE_CHANGE,
BatToggleSleep:BAT_TOGGLE_SLEEP,
PiglinBarter:PIGLIN_BARTER,
VillagerCareerChange:VILLAGER_CAREER_CHANGE,
VillagerAcquireTrade:VILLAGER_ACQUIRE_TRADE,
VillagerReplenishTrade:VILLAGER_REPLENISH_TRADE,
HorseJump:HORSE_JUMP,
EntityEnterLoveMode:ENTITY_ENTER_LOVE_MODE,
EntitySpellCast:ENTITY_SPELL_CAST,
PlayerChangedMainHand:PLAYER_CHANGED_MAIN_HAND,
PlayerReadyArrow:PLAYER_READY_ARROW,
PlayerVelocity:PLAYER_VELOCITY,
PlayerFlowerPotManipulate:PLAYER_FLOWER_POT_MANIPULATE,
PlayerHealthChange:PLAYER_HEALTH_CHANGE,
PlayerAbsorptionChange:PLAYER_ABSORPTION_CHANGE,
PlayerAirChange:PLAYER_AIR_CHANGE,
PlayerFreezeChange:PLAYER_FREEZE_CHANGE,
PlayerBurningChange:PLAYER_BURNING_CHANGE,
PlayerLevelChange:PLAYER_LEVEL_CHANGE,
PlayerSaturationChange:PLAYER_SATURATION_CHANGE,
PlayerExhaustionChange:PLAYER_EXHAUSTION_CHANGE,
PlayerGroundChange:PLAYER_GROUND_CHANGE,
PlayerHandChange:PLAYER_HAND_CHANGE,
PlayerAttributeChange:PLAYER_ATTRIBUTE_CHANGE,
EntityHealthChange:ENTITY_HEALTH_CHANGE,
EntityAirChange:ENTITY_AIR_CHANGE,
EntityFreezeChange:ENTITY_FREEZE_CHANGE,
EntityBurningChange:ENTITY_BURNING_CHANGE,
EntityGroundChange:ENTITY_GROUND_CHANGE,
EntityAggressionChange:ENTITY_AGGRESSION_CHANGE,
EntityBabyChange:ENTITY_BABY_CHANGE,
EntityWaterChange:ENTITY_WATER_CHANGE,
EntityArrowCountChange:ENTITY_ARROW_COUNT_CHANGE,
EntityStingerCountChange:ENTITY_STINGER_COUNT_CHANGE,
EntityFlagsChange:ENTITY_FLAGS_CHANGE,
EntityEquipmentChange:ENTITY_EQUIPMENT_CHANGE,
EntityAttributeChange:ENTITY_ATTRIBUTE_CHANGE,
EntityDrops:ENTITY_DROPS,
EntityDamaged:ENTITY_DAMAGED,
EntityLoaded:ENTITY_LOADED,
CustomClick:CUSTOM_CLICK,
WindowClick:WINDOW_CLICK,
WindowClose:WINDOW_CLOSE,
PlayerDying:PLAYER_DYING,
Announcement:ANNOUNCEMENT,
LoginVerdict:LOGIN_VERDICT,
ContainerChange:CONTAINER_CHANGE,
BlockChanges:BLOCK_CHANGES);

unsafe fn output<T>(out: *mut T, value: Result<T, Status>) -> Status {
    if out.is_null() {
        return no_output();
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
    unsafe { bytes_out(out, value.map(str::as_bytes)) }
}
unsafe fn bytes_out(out: *mut abi::TextBuffer, value: Result<&[u8], Status>) -> Status {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return no_output();
    };
    let value = match value {
        Ok(v) => v,
        Err(e) => return e,
    };
    unsafe { copy_to_buffer(value, out.ptr, out.capacity, &mut out.len) }
}

unsafe fn copy_to_buffer(value: &[u8], ptr: *mut u8, capacity: usize, len: &mut usize) -> Status {
    *len = value.len();
    if capacity < value.len() {
        return Status::TOO_OLD;
    }
    if !value.is_empty() {
        if ptr.is_null() {
            return crate::fail!(INVALID, "the buffer pointer is null");
        }
        unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), ptr, value.len()) };
    }
    Status::OK
}
pub(super) unsafe extern "C" fn player_info(p: Handle, out: *mut abi::PlayerInfo) -> Status {
    unsafe { fill(out, |c, _| c.player(p).map(|v| v.0)) }
}
pub(super) unsafe extern "C" fn player_name(p: Handle, out: *mut abi::TextBuffer) -> Status {
    context(|c, _| unsafe { text(out, c.player(p).map(|v| v.1)) })
}
pub(super) unsafe extern "C" fn message(p: Handle, s: abi::Str, json: u8) -> Status {
    context(|c, _| match unsafe { s.as_str() } {
        Some(s) if json <= 1 => c.message(p, s, json == 1),
        _ => crate::fail!(
            INVALID,
            "the text is not valid UTF-8, or json is not 0 or 1"
        ),
    })
}
pub(super) unsafe extern "C" fn chat_replace(content: abi::Str, json: u8) -> Status {
    context(|ctx, _| match unsafe { content.as_str() } {
        Some(content) if json <= 1 => ctx.chat_replace(content, json == 1),
        _ => crate::fail!(
            INVALID,
            "the text is not valid UTF-8, or json is not 0 or 1"
        ),
    })
}
pub(super) unsafe extern "C" fn chat_decorate(
    chat_type: abi::Str,
    sender: abi::Str,
    target: abi::Str,
) -> Status {
    context(
        |ctx, _| match unsafe { (chat_type.as_str(), sender.as_str(), target.as_str()) } {
            (Some(chat_type), Some(sender), Some(target)) => {
                ctx.chat_decorate(chat_type, sender, target)
            }
            _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
        },
    )
}
pub(super) unsafe extern "C" fn read_block(d: Handle, p: abi::BlockPos, o: *mut Handle) -> Status {
    unsafe { fill(o, |c, _| c.read_block(d, p)) }
}
pub(super) unsafe extern "C" fn write_block(d: Handle, p: abi::BlockPos, v: Handle) -> Status {
    context(|c, _| c.write_block(d, p, v))
}
// 方块编在程序里，查它们不要上下文，装载时、任何线程上都行。
// Blocks are compiled in. Looking them up needs no context and works while loading and on any
// thread.
pub(super) unsafe extern "C" fn find_block(n: abi::Str, o: *mut Handle) -> Status {
    traced!(match unsafe { n.as_str() } {
        Some(n) => unsafe { output(o, super::states::find(n)) },
        None => crate::fail!(INVALID, "the text is not valid UTF-8"),
    })
}
pub(super) unsafe extern "C" fn block_name(v: Handle, o: *mut abi::TextBuffer) -> Status {
    traced!(unsafe { text(o, super::states::name(v)) })
}
pub(super) unsafe extern "C" fn game_tick(o: *mut i64) -> Status {
    unsafe { fill(o, |c, _| Ok(c.tick())) }
}
/// 关服以后排的任务没有机会执行了。 / Tasks submitted during shutdown would never run.
#[cold]
fn stopping() -> Status {
    crate::fail!(
        NO_CONTEXT,
        "the server is stopping, so the task would never run"
    )
}
/// 答应插件以后回头叫它一次，占一个名额；关服以后和名额用完时不答应。
/// Promise the plugin one callback later, taking a place; refused on shutdown and at the limit.
fn promise(f: &Active<'_>) -> Result<(), Status> {
    admit(f.hooks, f.plugin)
}
fn admit(hooks: &HookTable, plugin: &Plugin) -> Result<(), Status> {
    if hooks.frozen.executor.closed() {
        return Err(stopping());
    }
    if plugin.pending.fetch_add(1, Ordering::Relaxed) >= PENDING_TASKS {
        plugin.settled();
        return Err(crate::fail!(
            REFUSED,
            "this plugin already has {PENDING_TASKS} tasks waiting; does a task schedule more than one successor?"
        ));
    }
    Ok(())
}
fn schedule(target: Target, delay: u32, task: abi::Task) -> Status {
    frame(|f| {
        let Some(f) = f else {
            return Status::NO_CONTEXT;
        };
        if f.lease.is_some_and(Lease::revoked) || f.suggesting() {
            return fault::no_context(f);
        }
        if task.call.is_none() {
            return no_task();
        }
        if !f.world && !matches!(target, Target::Global | Target::At(..) | Target::Player(_)) {
            return crate::fail!(
                NO_CONTEXT,
                "outside the world only run_global, run_at and run_on_player can be used"
            );
        }
        if let Err(status) = promise(f) {
            return status;
        }
        let task = Scheduled {
            timer: 0,
            goal: false,
            counted: true,
            plugin: f.index,
            target,
            delay: delay.max(1),
            task,
            promised: false,
        };
        let status = if !f.world {
            f.hooks.return_to_world(task)
        } else if let Ok(mut ctx) = f.context.try_borrow_mut() {
            ctx.schedule(task)
        } else {
            fault::no_context(f)
        };
        if status != Status::OK {
            f.plugin.settled();
        }
        status
    })
}

fn channel_context(
    channel: abi::Str,
    work: impl FnOnce(&mut dyn Context, &str) -> Status,
) -> Status {
    context(|ctx, plugin| {
        let Some(channel) = (unsafe { channel.as_str() }) else {
            return crate::fail!(INVALID, "the channel name is not valid UTF-8");
        };
        let registered =
            active(|f| f.is_some_and(|f| f.hooks.channel_owners(channel).contains(&plugin)));
        if !registered {
            return crate::fail!(
                NOT_OWNED,
                "this plugin did not register channel {channel:?} in on_load"
            );
        }
        work(ctx, channel)
    })
}
pub(super) unsafe extern "C" fn send_payload(
    player: Handle,
    channel: abi::Str,
    data: abi::Bytes,
) -> Status {
    channel_context(channel, |ctx, channel| {
        if data.len > mc_bamboo_protocol::packet::play::CLIENTBOUND_PAYLOAD_LIMIT {
            return Status::INVALID;
        }
        let Some(bytes) = (unsafe { data.as_slice() }) else {
            return crate::fail!(INVALID, "the data pointer is null");
        };
        ctx.send_payload(player, channel, bytes)
            .err()
            .unwrap_or(Status::OK)
    })
}
pub(super) unsafe extern "C" fn player_channel(
    player: Handle,
    channel: abi::Str,
    out: *mut u8,
) -> Status {
    channel_context(channel, |ctx, channel| unsafe {
        output(out, ctx.player_channel(player, channel).map(u8::from))
    })
}
pub(super) unsafe extern "C" fn event_blocks(
    out: *mut abi::BlockPos,
    capacity: u32,
    count: *mut u32,
) -> Status {
    if count.is_null() {
        return early!(INVALID, "the count pointer is null");
    }
    context(|ctx, _| {
        let len = match ctx.event_block_count() {
            Ok(len) => len,
            Err(status) => return status,
        };
        let Ok(total) = u32::try_from(len) else {
            return Status::INVALID;
        };
        unsafe { count.write(total) };
        if capacity < total {
            return Status::TOO_OLD;
        }
        if len > 0 && out.is_null() {
            return no_output();
        }
        for index in 0..len {
            let Some(pos) = ctx.event_block(index) else {
                return Status::INVALID;
            };
            unsafe { out.add(index).write(pos) };
        }
        Status::OK
    })
}
pub(super) unsafe extern "C" fn set_event_blocks(
    blocks: *const abi::BlockPos,
    count: u32,
) -> Status {
    context(|ctx, _| {
        let len = match ctx.event_block_count() {
            Ok(len) => len,
            Err(status) => return status,
        };
        let count = count as usize;
        if count > len || (count > 0 && blocks.is_null()) {
            return crate::fail!(
                INVALID,
                "a null list, or {count} entries where the event has {len}"
            );
        }
        let kept = if count == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(blocks, count) }
        };
        ctx.set_event_blocks(kept)
    })
}
pub(super) unsafe extern "C" fn event_amount(out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.event_amount()) }
}
pub(super) extern "C" fn set_event_amount(value: i32) -> Status {
    context(|ctx, _| ctx.set_event_amount(value))
}
pub(super) unsafe extern "C" fn event_items(
    out: *mut abi::Item,
    capacity: u32,
    count: *mut u32,
) -> Status {
    if count.is_null() {
        return early!(INVALID, "the count pointer is null");
    }
    context(|ctx, _| {
        let len = match ctx.event_item_count() {
            Ok(len) => len,
            Err(status) => return status,
        };
        let Ok(total) = u32::try_from(len) else {
            return Status::INVALID;
        };
        unsafe { count.write(total) };
        if capacity < total {
            return Status::TOO_OLD;
        }
        if len > 0 && out.is_null() {
            return no_output();
        }
        for index in 0..len {
            let Some(item) = ctx.event_item(index) else {
                return Status::INVALID;
            };
            unsafe { out.add(index).write(item) };
        }
        Status::OK
    })
}
pub(super) unsafe extern "C" fn set_event_items(items: *const abi::Item, count: u32) -> Status {
    context(|ctx, _| {
        let len = match ctx.event_item_count() {
            Ok(len) => len,
            Err(status) => return status,
        };
        let count = count as usize;
        if count > len || (count > 0 && items.is_null()) {
            return crate::fail!(
                INVALID,
                "a null list, or {count} entries where the event has {len}"
            );
        }
        let next = if count == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(items, count) }
        };
        ctx.set_event_items(next)
    })
}
pub(super) extern "C" fn run_async(task: abi::Task) -> Status {
    traced!(frame(|f| {
        let Some(f) = f else {
            return Status::NO_CONTEXT;
        };
        if f.lease.is_some_and(Lease::revoked) || f.suggesting() {
            return fault::no_context(f);
        }
        let Some(call) = task.call else {
            return no_task();
        };
        let hooks = f.hooks.clone();
        let index = f.index;
        f.hooks
            .submit_async(index, move || {
                hooks.callback(index, ASYNC, &mut (), None, || unsafe {
                    call(0, task.user)
                });
            })
            .err()
            .unwrap_or(Status::OK)
    }))
}

pub(super) extern "C" fn request_teleport(
    player: Handle,
    location: abi::Location,
    yaw: f32,
    pitch: f32,
    task: abi::Task,
) -> Status {
    context(|c, plugin| {
        if task.call.is_none() || task.retired.is_none() {
            return crate::fail!(
                INVALID,
                "a teleport needs both a call and a retired function"
            );
        }
        if active(|f| f.is_some_and(|f| f.hooks.frozen.executor.closed())) {
            return stopping();
        }
        let uuid = match c.player(player) {
            Ok((info, _)) => info.uuid,
            Err(code) => return code,
        };
        c.request_teleport(
            player,
            location,
            yaw,
            pitch,
            Scheduled {
                timer: 0,
                goal: false,
                counted: false,
                plugin,
                target: Target::Arrival(uuid, player),
                delay: 1,
                task,
                promised: false,
            },
        )
    })
}
pub(super) extern "C" fn run_global(d: u32, t: abi::Task) -> Status {
    traced!(schedule(Target::Global, d, t))
}
pub(super) extern "C" fn run_at(dim: Handle, x: i32, z: i32, d: u32, t: abi::Task) -> Status {
    traced!(schedule(Target::At(dim, x, z), d, t))
}
pub(super) extern "C" fn run_on_player(p: abi::Uuid, d: u32, t: abi::Task) -> Status {
    traced!(schedule(Target::Player(p), d, t))
}

pub(super) unsafe extern "C" fn health(player: abi::Handle, out: *mut f32) -> Status {
    unsafe { fill(out, |c, _| c.health(player)) }
}
pub(super) unsafe extern "C" fn set_health(player: abi::Handle, value: f32) -> Status {
    context(|c, _| {
        c.set_health(player, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn food(player: abi::Handle, out: *mut abi::Food) -> Status {
    unsafe { fill(out, |c, _| c.food(player)) }
}
pub(super) unsafe extern "C" fn set_food(player: abi::Handle, value: abi::Food) -> Status {
    context(|c, _| {
        c.set_food(player, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn experience(
    player: abi::Handle,
    out: *mut abi::Experience,
) -> Status {
    unsafe { fill(out, |c, _| c.experience(player)) }
}
pub(super) unsafe extern "C" fn set_experience(
    player: abi::Handle,
    value: abi::Experience,
) -> Status {
    context(|c, _| {
        c.set_experience(player, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn set_game_mode(player: abi::Handle, mode: u8) -> Status {
    context(|c, _| {
        c.set_game_mode(player, mode)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn effect(
    player: abi::Handle,
    effect: i32,
    out: *mut abi::MobEffect,
) -> Status {
    unsafe { fill(out, |c, _| c.effect(player, effect)) }
}
pub(super) unsafe extern "C" fn add_effect(player: abi::Handle, value: abi::MobEffect) -> Status {
    context(|c, _| {
        c.add_effect(player, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn remove_effect(player: abi::Handle, effect: i32) -> Status {
    context(|c, _| {
        c.remove_effect(player, effect)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn kick(player: abi::Handle, reason: abi::Str) -> Status {
    context(|c, _| {
        let Some(reason) = (unsafe { reason.as_str() }) else {
            return crate::fail!(INVALID, "the reason is not valid UTF-8");
        };
        c.kick(player, reason).map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn title(
    player: abi::Handle,
    title: abi::Str,
    subtitle: abi::Str,
) -> Status {
    context(|c, _| {
        let Some(title) = (unsafe { title.as_str() }) else {
            return crate::fail!(INVALID, "the title is not valid UTF-8");
        };
        let Some(subtitle) = (unsafe { subtitle.as_str() }) else {
            return crate::fail!(INVALID, "the subtitle is not valid UTF-8");
        };
        c.title(player, title, subtitle)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn action_bar(player: abi::Handle, message: abi::Str) -> Status {
    context(|c, _| {
        let Some(message) = (unsafe { message.as_str() }) else {
            return crate::fail!(INVALID, "the message is not valid UTF-8");
        };
        c.action_bar(player, message)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn sound(
    player: abi::Handle,
    sound: i32,
    volume: f32,
    pitch: f32,
) -> Status {
    context(|c, _| {
        c.sound(player, sound, volume, pitch)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn particles(
    player: abi::Handle,
    options: abi::Str,
    count: i32,
) -> Status {
    context(|c, _| {
        let Some(options) = (unsafe { options.as_str() }) else {
            return crate::fail!(INVALID, "the particle options is not valid UTF-8");
        };
        c.particles(player, options, count)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn inventory_slot(
    player: abi::Handle,
    slot: i32,
    out: *mut abi::Item,
) -> Status {
    unsafe { fill(out, |c, _| c.inventory_slot(player, slot)) }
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
pub(super) extern "C" fn run_on_entity(uuid: abi::Uuid, delay: u32, task: abi::Task) -> Status {
    traced!(schedule(Target::Entity(uuid), delay, task))
}
pub(super) unsafe extern "C" fn entity_by_uuid(uuid: abi::Uuid, out: *mut Handle) -> Status {
    unsafe { fill(out, |c, _| c.entity_by_uuid(uuid)) }
}
pub(super) unsafe extern "C" fn entity_by_id(id: i32, out: *mut Handle) -> Status {
    unsafe { fill(out, |c, _| c.entity_by_id(id)) }
}
pub(super) unsafe extern "C" fn entity_subject(
    entity: Handle,
    out: *mut abi::EntitySubject,
) -> Status {
    unsafe { fill(out, |c, _| c.entity_subject(entity)) }
}
pub(super) unsafe extern "C" fn entity_velocity(entity: Handle, out: *mut abi::Velocity) -> Status {
    unsafe { fill(out, |c, _| c.entity_velocity(entity)) }
}
pub(super) unsafe extern "C" fn set_entity_velocity(
    entity: Handle,
    value: abi::Velocity,
) -> Status {
    context(|c, _| {
        c.set_entity_velocity(entity, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn set_entity_position(
    entity: Handle,
    location: abi::Location,
) -> Status {
    context(|c, _| {
        c.set_entity_position(entity, location)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn set_entity_type(entity: Handle, kind: i32) -> Status {
    context(|c, _| {
        c.set_entity_type(entity, kind)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn chest_user(
    player: Handle,
    container: i32,
    out: *mut u64,
) -> Status {
    unsafe { fill(out, |c, index| c.chest_user(index, player, container)) }
}
pub(super) unsafe extern "C" fn finish_chest(
    player: Handle,
    container: i32,
    command: abi::Str,
) -> Status {
    context(|c, index| {
        let Some(cmd) = (unsafe { command.as_str() }) else {
            return crate::fail!(INVALID, "the command is not valid UTF-8");
        };
        c.finish_chest(index, player, container, cmd)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn show_dialog(player: Handle, json: abi::Str) -> Status {
    context(|c, _| {
        let Some(json) = (unsafe { json.as_str() }) else {
            return crate::fail!(INVALID, "the JSON is not valid UTF-8");
        };
        c.show_dialog(player, json)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn entity_ai(entity: Handle, enabled: *mut u8) -> Status {
    unsafe { fill(enabled, |c, _| c.entity_ai(entity).map(u8::from)) }
}
pub(super) unsafe extern "C" fn set_entity_ai(entity: Handle, enabled: u8) -> Status {
    context(|c, _| {
        if enabled > 1 {
            return crate::fail!(INVALID, "enabled is {enabled}, not 0 or 1");
        }
        c.set_entity_ai(entity, enabled == 1)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn entity_target(
    entity: Handle,
    out: *mut abi::AttackTarget,
) -> Status {
    unsafe { fill(out, |c, _| c.entity_target(entity)) }
}
pub(super) unsafe extern "C" fn set_entity_target(entity: Handle, target: abi::Uuid) -> Status {
    context(|c, _| {
        c.change_entity_target(entity, Some(target))
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn clear_entity_target(entity: Handle) -> Status {
    context(|c, _| {
        c.change_entity_target(entity, None)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn entity_health(entity: Handle, out: *mut f32) -> Status {
    unsafe { fill(out, |c, _| c.entity_health(entity)) }
}
pub(super) unsafe extern "C" fn set_entity_health(entity: Handle, value: f32) -> Status {
    context(|c, _| {
        c.set_entity_health(entity, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn entity_name(entity: Handle, out: *mut abi::TextBuffer) -> Status {
    context(|c, _| unsafe { text(out, c.entity_name(entity).as_deref().map_err(|e| *e)) })
}
pub(super) unsafe extern "C" fn set_entity_name(entity: Handle, value: abi::Str) -> Status {
    context(|c, _| {
        let Some(value) = (unsafe { value.as_str() }) else {
            return crate::fail!(INVALID, "the text is not valid UTF-8");
        };
        c.set_entity_name(entity, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn entity_tags(entity: Handle, out: *mut abi::TextBuffer) -> Status {
    context(|c, _| unsafe { text(out, c.entity_tags(entity).as_deref().map_err(|e| *e)) })
}
pub(super) unsafe extern "C" fn set_entity_tag(
    entity: Handle,
    name: abi::Str,
    present: u8,
) -> Status {
    context(|c, _| {
        let Some(name) = (unsafe { name.as_str() }) else {
            return crate::fail!(INVALID, "the name is not valid UTF-8");
        };
        c.set_entity_tag(entity, name, present)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn spawn_entity(
    kind: i32,
    location: abi::Location,
    out: *mut Handle,
) -> Status {
    unsafe { fill(out, |c, _| c.spawn_entity(kind, location)) }
}
pub(super) unsafe extern "C" fn remove_entity(entity: Handle) -> Status {
    context(|c, _| c.remove_entity(entity).map_or_else(|s| s, |()| Status::OK))
}
pub(super) unsafe extern "C" fn ride_entity(entity: Handle, vehicle: Handle) -> Status {
    context(|c, _| {
        c.ride_entity(entity, vehicle)
            .map_or_else(|s| s, |()| Status::OK)
    })
}
pub(super) unsafe extern "C" fn island_random(out: *mut u64) -> Status {
    unsafe { fill(out, |c, plugin| c.island_random(plugin)) }
}
pub(super) unsafe extern "C" fn island_value(slot: u64, out: *mut abi::TextBuffer) -> Status {
    context(|c, plugin| unsafe {
        text(out, c.island_value(plugin, slot).as_deref().map_err(|e| *e))
    })
}
pub(super) unsafe extern "C" fn set_island_value(slot: u64, value: abi::Str) -> Status {
    context(|c, plugin| {
        let Some(value) = (unsafe { value.as_str() }) else {
            return crate::fail!(INVALID, "the text is not valid UTF-8");
        };
        c.set_island_value(plugin, slot, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}

pub(super) unsafe extern "C" fn read_block_entity(
    dim: Handle,
    pos: abi::BlockPos,
    out: *mut abi::ByteBuffer,
) -> Status {
    context(|c, _| {
        let Some(out) = (unsafe { out.as_mut() }) else {
            return no_output();
        };
        match c.read_block_entity(dim, pos) {
            Ok(value) => unsafe { copy_to_buffer(&value, out.ptr, out.capacity, &mut out.len) },
            Err(status) => status,
        }
    })
}

pub(super) unsafe extern "C" fn write_block_entity(
    dim: Handle,
    pos: abi::BlockPos,
    value: abi::Bytes,
) -> Status {
    context(|c, _| {
        let Some(bytes) = (unsafe { value.as_slice() }) else {
            return crate::fail!(INVALID, "the data pointer is null");
        };
        c.write_block_entity(dim, pos, bytes)
            .map_or_else(|s| s, |()| Status::OK)
    })
}

pub(super) unsafe extern "C" fn container_slot(
    dim: Handle,
    pos: abi::BlockPos,
    slot: i32,
    out: *mut abi::Item,
) -> Status {
    unsafe { fill(out, |c, _| c.container_slot(dim, pos, slot)) }
}

pub(super) unsafe extern "C" fn set_container_slot(
    dim: Handle,
    pos: abi::BlockPos,
    slot: i32,
    value: abi::Item,
) -> Status {
    context(|c, _| {
        c.set_container_slot(dim, pos, slot, value)
            .map_or_else(|s| s, |()| Status::OK)
    })
}

pub(super) unsafe extern "C" fn biome(dim: Handle, pos: abi::BlockPos, out: *mut u32) -> Status {
    unsafe { fill(out, |c, _| c.biome(dim, pos)) }
}

pub(super) unsafe extern "C" fn heightmap(
    dim: Handle,
    x: i32,
    z: i32,
    kind: u8,
    out: *mut i32,
) -> Status {
    unsafe { fill(out, |c, _| c.heightmap(dim, x, z, kind)) }
}

pub(super) extern "C" fn run_exclusive(delay: u32, task: abi::Task) -> Status {
    traced!(schedule(Target::Exclusive, delay, task))
}

pub(super) unsafe extern "C" fn acquire_chunk_ticket(
    dim: Handle,
    x: i32,
    z: i32,
    out: *mut Handle,
) -> Status {
    unsafe {
        fill(out, |ctx, _| {
            if !(-1_875_000..1_875_000).contains(&x) || !(-1_875_000..1_875_000).contains(&z) {
                return Err(crate::fail!(
                    NOT_OWNED,
                    "chunk {x}, {z} is outside the world"
                ));
            }
            let ticket = active(|frame| {
                let frame = frame?;
                frame.hooks.next_ticket(frame.index)
            })
            .ok_or_else(|| crate::fail!(REFUSED, "this plugin has used up its ticket numbers"))?;
            match ctx.chunk_ticket(TicketChange::Acquire { ticket, dim, x, z }) {
                Status::OK => Ok(ticket),
                failed => Err(failed),
            }
        })
    }
}

pub(super) extern "C" fn release_chunk_ticket(ticket: Handle) -> Status {
    context(|ctx, plugin| {
        if ticket >> 32 != plugin as u64 + 1 || ticket as u32 == 0 {
            return Status::NOT_OWNED;
        }
        ctx.chunk_ticket(TicketChange::Release(ticket))
    })
}

pub(super) unsafe extern "C" fn world_stats(out: *mut abi::WorldStats) -> Status {
    unsafe { fill(out, |ctx, _| ctx.world_stats()) }
}

pub(super) unsafe extern "C" fn scoreboard_read(
    query: u8,
    id: abi::Str,
    argument: abi::Str,
    slot: u8,
    out: *mut abi::TextBuffer,
) -> Status {
    context(|ctx, _| match unsafe { (id.as_str(), argument.as_str()) } {
        (Some(id), Some(argument)) => {
            let value = ctx.scoreboard_read(query, id, argument, slot);
            unsafe { text(out, value.as_deref().map_err(|status| *status)) }
        }
        _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
    })
}

pub(super) unsafe extern "C" fn scoreboard_write(
    operation: u8,
    id: abi::Str,
    argument: abi::Str,
    number: i32,
    component: abi::Str,
) -> Status {
    context(
        |ctx, _| match unsafe { (id.as_str(), argument.as_str(), component.as_str()) } {
            (Some(id), Some(argument), Some(component)) => ctx
                .scoreboard_write(operation, id, argument, number, component)
                .err()
                .unwrap_or(Status::OK),
            _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
        },
    )
}

pub(super) unsafe extern "C" fn tab_header_footer(
    player: Handle,
    header: abi::Str,
    footer: abi::Str,
) -> Status {
    context(
        |ctx, _| match unsafe { (header.as_str(), footer.as_str()) } {
            (Some(header), Some(footer)) => ctx
                .tab_header_footer(player, header, footer)
                .err()
                .unwrap_or(Status::OK),
            _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
        },
    )
}

pub(super) unsafe extern "C" fn tab_display_name(player: Handle, name: abi::Str) -> Status {
    context(|ctx, _| match unsafe { name.as_str() } {
        Some(name) => ctx
            .tab_display_name(player, name)
            .err()
            .unwrap_or(Status::OK),
        None => crate::fail!(INVALID, "the text is not valid UTF-8"),
    })
}

pub(super) unsafe extern "C" fn boss_bar_read(id: abi::Str, out: *mut abi::TextBuffer) -> Status {
    context(|ctx, owner| match unsafe { id.as_str() } {
        Some(id) => {
            let value = ctx.boss_bar_read(owner, id);
            unsafe { text(out, value.as_deref().map_err(|status| *status)) }
        }
        None => crate::fail!(INVALID, "the text is not valid UTF-8"),
    })
}

pub(super) unsafe extern "C" fn boss_bar_write(
    operation: u8,
    id: abi::Str,
    value: u32,
    player: Handle,
    title: abi::Str,
) -> Status {
    context(
        |ctx, owner| match unsafe { (id.as_str(), title.as_str()) } {
            (Some(id), Some(title)) => ctx
                .boss_bar_write(owner, operation, id, value, player, title)
                .err()
                .unwrap_or(Status::OK),
            _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
        },
    )
}

pub(super) unsafe extern "C" fn chat_decorate_inline(
    definition: abi::Str,
    sender: abi::Str,
    target: abi::Str,
) -> Status {
    context(
        |ctx, _| match unsafe { (definition.as_str(), sender.as_str(), target.as_str()) } {
            (Some(definition), Some(sender), Some(target)) => {
                ctx.chat_decorate_inline(definition, sender, target)
            }
            _ => crate::fail!(INVALID, "the text is not valid UTF-8"),
        },
    )
}

pub(super) unsafe extern "C" fn has_permission(
    player: Handle,
    node: abi::Str,
    out: *mut u8,
) -> Status {
    context(|ctx, _| {
        let Some(node) = (unsafe { node.as_str() }) else {
            return crate::fail!(INVALID, "the permission node is not valid UTF-8");
        };
        if !super::valid_permission_key(node) {
            return crate::fail!(INVALID, "{node:?} is not a permission node");
        }
        unsafe { output(out, ctx.has_permission(player, node).map(u8::from)) }
    })
}
