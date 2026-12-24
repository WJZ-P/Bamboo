//! Bamboo 服务端运行时。
//!
//! 这个 crate 不关心界面：命令行版和桌面版都通过 [`Server`] 启动服务端，
//! 再通过 [`ServerHandle`] 观察它的运行情况。
//!
//! 这里只有网络：accept、握手、登录、配置、连接任务和出站队列。
//! 游戏逻辑在世界线程上，见 `mc-bamboo-game`。

pub mod backup;
mod claim;
mod code_of_conduct;
mod config;
pub mod config_files;
mod connection;
mod console;
pub mod dev_restart;
mod event;
mod journal;
pub mod known_players;
mod lag;
mod lists;
#[cfg(feature = "oracle-samples")]
pub mod lists_oracle;
pub mod live;
pub mod log_files;
pub mod logging;
mod management;
mod network_plugins;
mod ops;
pub mod panel;
mod players;
mod plugin_watch;
pub mod portable;
mod query;
mod rate;
mod rcon;
mod roster;
pub mod run_marker;
mod server;
#[cfg(test)]
mod test_log;
mod tick_metrics;
pub mod timeline;
pub mod world_map;

pub use code_of_conduct::CodeOfConductError;
pub use config::{
    CLIENT_READ_TIMEOUT, DirectorMode, ForwardingMode, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE,
    ResourcePackInfo, ServerConfig,
};
pub use event::{PlayerInfo, ServerEvent};
pub use lag::{CostShare, HitchDetail, LagCause, LagDetail, LagReport, LaggyPlayer, MachineLoad};
pub use management::ManagementConfig;
pub use management::ManagementStartError;
#[cfg(feature = "oracle-samples")]
pub use management::management_sample;
/// 插件没装上的原因，写给服主看的说法。 / Why plugins did not load, in the owner's words.
pub use mc_bamboo_plugin::words as plugin_words;
pub use mc_bamboo_plugin::{
    PluginDependency, PluginFacts, PluginInfo, PluginSource, PluginState, SkipReason, shelf,
};
pub use mc_bamboo_protocol::{GAME_VERSION, PROTOCOL_VERSION};
pub use roster::{Roster, RosterChange, RosterError, saved_rosters};
pub use server::{Server, ServerHandle, SettingsInUse, StartError};
pub use tick_metrics::{TickMetrics, TickPhase, TickWindow};

/// Read-only preflight, propagating directory access failures.
pub fn try_scan_plugins(directory: &std::path::Path) -> std::io::Result<Vec<PluginInfo>> {
    mc_bamboo_plugin::try_scan(directory)
}
