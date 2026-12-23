//! 写方块、模板、群系和地图（1.4）。没写的方法返回 `UNAVAILABLE`。
//! 任何线程都能问的那些实现 `BlocksAnywhere`，在 `World::install_plugins` 里用 `hooks.serve_blocks` 交进去。
//!
//! Block writes, structures, biomes and maps (1.4). Unwritten methods answer `UNAVAILABLE`.
//! What any thread may ask implements `BlocksAnywhere`, handed over by `hooks.serve_blocks` in
//! `World::install_plugins`.
use super::Call;
use mc_bamboo_plugin::BlocksContext;

impl BlocksContext for Call<'_, '_> {}
