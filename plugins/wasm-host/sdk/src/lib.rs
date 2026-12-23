//! Bamboo 组件插件的 guest SDK，对应契约 `bamboo:plugin@1.3.0`。
//!
//! 一个组件就是一个插件。宿主按需为它创建多个互不共享内存的实例，`Plugin::load` 在每个
//! 实例上各跑一次，`enable` 和 `disable` 只在其中一个实例上跑。要在回调之间共享内存里的
//! 可变状态，在清单里声明 [`Manifest::single`]。
//!
//! Guest SDK for Bamboo component plugins (`bamboo:plugin@1.3.0`).
//!
//! One component is one plugin. The host creates several instances with separate memories
//! on demand: `Plugin::load` runs once per instance while `enable` and `disable` run on one
//! of them. Declare [`Manifest::single`] to share mutable in-memory state across callbacks.

/// 由契约生成的导入、导出和记录类型。 / Imports, exports and records generated from the contract.
#[allow(clippy::too_many_arguments, missing_docs)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../wit/1.3.0",
        world: "plugin",
        pub_export_macro: true,
        export_macro_name: "export_world",
        default_bindings_module: "bamboo_wasm::bindings",
        additional_derives: [PartialEq],
    });
}

/// Shared numeric constants and record names, derived from the C contract.
pub mod abi;
pub mod api;
pub use api::{BossBar, BossBarEdit, Objective, ScoreboardEdit, Team};
mod command;
mod event;
mod guest;
mod nbt;
mod persistent;

pub use bindings::{
    AccountInfo, Area, AttackTarget, AttributeInfo, BlockPos, BorderInfo, ClockInfo,
    CollisionBounds as EntityBounds, CommandArgument, CommandTarget, DamageInfo, DataTarget,
    EntityHit, EntitySubject, FoodView, GoalInfo, Item, Location, MobEffect,
    ModifierValue as AttributeModifier, NavigationInfo, PermissionSubject, PlayerDetails,
    SuggestionRequest, TaskPlan, Uuid, Velocity, WeatherInfo, WorldCounts, XpView,
};
pub use command::{ArgumentKind, Arguments, CommandNode, CommandScope, Suggestions};
pub use event::{Event, EventData, kind};
#[doc(hidden)]
pub use guest::Adapter;
pub use guest::{Manifest, Plugin, Registrar};
pub use nbt::{Compound, Tag};
pub use persistent::{IslandLocal, ItemCopy, PersistentKey, PersistentValue};

/// 结果码，数值和 C ABI 的 `Status` 相同。 / Result code numbered as the C ABI `Status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status(pub i32);

impl Status {
    /// 成功。 / Success.
    pub const OK: Self = Self(0);
    /// 回调 panic。 / A callback panicked.
    pub const PANICKED: Self = Self(1);
    /// 当前不在允许这个调用的回调里。 / Not inside a callback that allows this call.
    pub const NO_CONTEXT: Self = Self(2);
    /// 目标不归当前线程。 / The target is not owned by the calling thread.
    pub const NOT_OWNED: Self = Self(3);
    /// 目标不存在。 / The target does not exist.
    pub const NOT_FOUND: Self = Self(4);
    /// 参数无效。 / Invalid argument.
    pub const INVALID: Self = Self(5);
    /// 宿主太旧。 / The host is too old.
    pub const TOO_OLD: Self = Self(6);
    /// 当前事件或状态不提供这项能力。 / Not available for this event or state.
    pub const UNAVAILABLE: Self = Self(7);
    /// 宿主拒绝。 / Refused by the host.
    pub const REFUSED: Self = Self(8);
}

/// 日志级别。 / Log levels.
pub mod log {
    /// 错误。 / Error.
    pub const ERROR: u8 = 0;
    /// 警告。 / Warning.
    pub const WARN: u8 = 1;
    /// 信息。 / Information.
    pub const INFO: u8 = 2;
    /// 调试。 / Debug.
    pub const DEBUG: u8 = 3;
    /// 跟踪。 / Trace.
    pub const TRACE: u8 = 4;
}

/// 监听器优先级，从先到后。 / Listener priorities in call order.
pub mod priority {
    /// 最先。 / First.
    pub const LOWEST: u8 = 0;
    /// 较先。 / Early.
    pub const LOW: u8 = 1;
    /// 缺省。 / Default.
    pub const NORMAL: u8 = 2;
    /// 较后。 / Late.
    pub const HIGH: u8 = 3;
    /// 最后一个能改事件的。 / The last one able to change the event.
    pub const HIGHEST: u8 = 4;
    /// 只读观察，取消位和事件修改都不采用。 / Read-only; flags and edits are dropped.
    pub const MONITOR: u8 = 5;
}

/// 事件标志里的「已取消」位。 / The cancelled bit of the event flags.
pub const CANCELLED: u16 = 1;

/// 导出组件的全部入口。清单在 [`Plugin::MANIFEST`] 里。
/// Export every entry point of the component; the manifest lives in [`Plugin::MANIFEST`].
#[macro_export]
macro_rules! export {
    ($plugin:ty) => {
        #[doc(hidden)]
        type __BambooGuest = $crate::Adapter<$plugin>;
        $crate::bindings::export_world!(__BambooGuest with_types_in $crate::bindings);
    };
}

/// Registry kinds used by the name, ID and tag lookups.
pub mod registry {
    pub const ITEM: u8 = 1;
    pub const BLOCK: u8 = 2;
    pub const ENTITY_TYPE: u8 = 3;
    pub const EFFECT: u8 = 4;
    pub const SOUND: u8 = 5;
    pub const BIOME: u8 = 6;
    pub const ATTRIBUTE: u8 = 7;
    pub const DAMAGE_TYPE: u8 = 8;
}
/// Callback scopes returned by api::context_kind.
pub mod scope {
    pub const GLOBAL: u8 = 1;
    pub const ISLAND: u8 = 2;
    pub const WORLD: u8 = 3;
    pub const SUBJECT: u8 = 4;
    pub const ENTITY: u8 = 5;
    pub const BLOCKS: u8 = 6;
    pub const PLACING: u8 = 7;
}

/// Target kinds for TaskPlan. The player and entity targets follow the UUID.
pub mod task {
    pub const GLOBAL: u8 = 1;
    pub const CHUNK: u8 = 2;
    pub const PLAYER: u8 = 3;
    pub const ENTITY: u8 = 4;
}
