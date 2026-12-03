//! 数据包：发现、`pack.mcmeta`、启用列表、资源查找、函数源文件和标签文件。
//!
//! 这里处理包的逻辑和文件读写，不认识命令树和世界。调用方（`mc-bamboo-game`）把这里的结果
//! 编译成自己的内部表示。规则照官方 26.3 的 `PackRepository`、`Pack`、
//! `MultiPackResourceManager`、`CommandFunction.fromLines`、`TagLoader`。
//!
//! Data packs: discovery, `pack.mcmeta`, the enabled list, resource lookup, function
//! sources and tag files.
//!
//! Pack logic and file access live here; this crate knows neither the command tree
//! nor the world. The caller (`mc-bamboo-game`) compiles the results into its own
//! representation. The rules follow official 26.3 `PackRepository`, `Pack`,
//! `MultiPackResourceManager`, `CommandFunction.fromLines` and `TagLoader`.

mod archive;
pub mod create;
mod directory;
pub mod format;
pub mod function;
pub mod ident;
pub mod meta;
pub mod repository;
pub mod resources;
pub mod tags;

pub use format::{Compatibility, DATA_PACK_FORMAT, PackFormat};
pub use meta::PackMeta;
pub use repository::{Pack, PackConfig, PackSource, Repository, Sources, VANILLA};
pub use resources::{Resource, ResourceManager};
