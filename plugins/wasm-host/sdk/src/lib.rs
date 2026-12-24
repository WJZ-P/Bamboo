//! Bamboo 组件插件的 guest SDK，对应契约 `bamboo:plugin@1.4.0`。
//!
//! 一个组件就是一个插件。宿主按需为它创建多个互不共享内存的实例，`Plugin::load` 在每个
//! 实例上各跑一次，`enable` 和 `disable` 只在其中一个实例上跑。清单里要写明用哪种实例：
//! [`Manifest::pooled`] 的各岛并行跑，全服共用的数据放 [`Shared`]、[`Counter`]；
//! [`Manifest::single`] 的只有一份内存，同一时间只跑一个回调。
//!
//! Guest SDK for Bamboo component plugins (`bamboo:plugin@1.4.0`).
//!
//! One component is one plugin. The host creates several instances with separate memories
//! on demand: `Plugin::load` runs once per instance while `enable` and `disable` run on one
//! of them. The manifest must say which kind it wants: with [`Manifest::pooled`] islands run in
//! parallel and server-wide data belongs in [`Shared`] and [`Counter`]; [`Manifest::single`] has
//! one memory and runs one callback at a time.

/// 由契约生成的导入、导出和记录类型。 / Imports, exports and records generated from the contract.
#[allow(clippy::too_many_arguments, missing_docs)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../wit/1.4.0",
        world: "plugin",
        pub_export_macro: true,
        export_macro_name: "export_world",
        default_bindings_module: "bamboo_wasm::bindings",
        additional_derives: [PartialEq, Default],
    });
}

/// Shared numeric constants and record names, derived from the C contract.
pub mod abi;
pub mod api;
pub use api::{
    BossBar, BossBarEdit, MapRect, NameTag, Objective, ResourcePack, ScoreboardEdit, Slot, Team,
    TitleTimes, Trade, Window,
};
mod chunk;
mod command;
mod event;
mod guest;
mod nbt;
mod persistent;
mod shared;

pub use bindings::{
    AccountInfo, AccountRow, Area, AttackTarget, AttributeInfo, BlockFacts as BlockInfo, BlockHit,
    BlockPos, BlockWrite, BorderInfo, ChunkTicket, ClockInfo, CollisionBounds as EntityBounds,
    CommandArgument, CommandSource as SenderInfo, CommandTarget, DamageInfo, DamageSpec,
    DataTarget, DimensionDetails as DimensionInfo, EntityHit, EntitySubject, FoodView, GoalInfo,
    Item, Location, MobEffect, ModifierValue as AttributeModifier, NavigationInfo, Offer,
    ParticlePoint, PermissionSubjectV2 as PermissionSubject, PlaceSpec, PlayerDetails,
    PlayerPose as PlayerView, PlayerRef, ServerHealth as ServerMetrics, SpawnPoint,
    StructureDetails as StructureInfo, SuggestionRequest, TaskPlan, Uuid, Velocity, WeatherInfo,
    WindowEdit, WindowSlot, WindowSpec, WorldCounts, XpView,
};
pub use chunk::ChunkCopy;
pub use command::{ArgumentKind, Arguments, CommandNode, CommandScope, Suggestions};
pub use event::{Event, EventData, kind};
#[doc(hidden)]
pub use guest::Adapter;
pub use guest::{Manifest, Plugin, Registrar};
pub use nbt::{Compound, Tag};
pub use persistent::{IslandLocal, ItemCopy, PersistentKey, PersistentValue};
pub use shared::{Counter, Shared, kv};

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
    /// 缓冲不够长；宿主自己会重试，组件一般见不到。
    /// The buffer is too short; the host retries, so a component rarely sees this.
    pub const TOO_SMALL: Self = Self(9);
    /// 现在忙，稍后再试。 / Busy, try again later.
    pub const BUSY: Self = Self(10);
    /// 目标已经离开。 / The target has left.
    pub const GONE: Self = Self(11);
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

/// 导出组件的全部入口。清单在 [`Plugin::MANIFEST`] 里，没写明用哪种实例时编译不过。
/// Export every entry point of the component. The manifest lives in [`Plugin::MANIFEST`]; one that
/// does not say which kind of instances it wants fails to compile.
///
/// ```compile_fail,E0080
/// use bamboo_wasm::{Manifest, Plugin, Registrar, Status};
/// struct Undecided;
/// impl Plugin for Undecided {
///     const MANIFEST: Manifest = Manifest::new("undecided", "1.0.0");
///     fn load(_: &str, _: &Registrar) -> Result<Self, Status> {
///         Ok(Self)
///     }
/// }
/// bamboo_wasm::export!(Undecided);
/// # fn main() {}
/// ```
#[macro_export]
macro_rules! export {
    ($plugin:ty) => {
        #[doc(hidden)]
        type __BambooGuest = $crate::Adapter<$plugin>;
        const _: () = ::core::assert!(
            <$plugin as $crate::Plugin>::MANIFEST.decided(),
            "say in the manifest how instances work: `.pooled()` runs islands in parallel, each \
             instance with its own memory, so a Mutex, static or field is NOT shared between them \
             (use Shared, Counter or kv for that); `.single()` keeps one memory and runs one \
             callback at a time"
        );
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
