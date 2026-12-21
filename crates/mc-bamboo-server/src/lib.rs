//! Bamboo 服务端运行时。
//!
//! 这个 crate 不关心界面：命令行版和桌面版都通过 [`Server`] 启动服务端，
//! 再通过 [`ServerHandle`] 观察它的运行情况。
//!
//! 这里只有网络：accept、握手、登录、配置、连接任务和出站队列。
//! 游戏逻辑在世界线程上，见 `mc-bamboo-game`。

pub mod backup;
mod code_of_conduct;
mod config;
pub mod config_files;
mod connection;
mod console;
pub mod dev_restart;
mod event;
mod lists;
#[cfg(feature = "oracle-samples")]
pub mod lists_oracle;
pub mod logging;
mod management;
mod ops;
mod players;
pub mod portable;
mod query;
mod rate;
mod rcon;
mod server;
mod tick_metrics;

pub use code_of_conduct::CodeOfConductError;
pub use config::{
    CLIENT_READ_TIMEOUT, DirectorMode, ForwardingMode, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE,
    ResourcePackInfo, ServerConfig,
};
pub use event::{PlayerInfo, ServerEvent};
pub use management::ManagementConfig;
pub use management::ManagementStartError;
#[cfg(feature = "oracle-samples")]
pub use management::management_sample;
pub use mc_bamboo_plugin::{PluginDependency, PluginInfo, PluginSource, PluginState, SkipReason};
pub use mc_bamboo_protocol::{GAME_VERSION, PROTOCOL_VERSION};
pub use server::{Server, ServerHandle, StartError};
pub use tick_metrics::{TickMetrics, TickPhase, TickWindow};

/// 只读扫描 `plugins/` 目录，不装载、不解压、不写文件；服务器没在运行时给界面看。
/// Read-only scan of a `plugins/` directory without loading, extracting or writing; for
/// a UI while the server is stopped.
pub fn scan_plugins(directory: &std::path::Path) -> Vec<PluginInfo> {
    mc_bamboo_plugin::scan(directory)
}

/// Read-only preflight, propagating directory access failures.
pub fn try_scan_plugins(directory: &std::path::Path) -> std::io::Result<Vec<PluginInfo>> {
    mc_bamboo_plugin::try_scan(directory)
}
