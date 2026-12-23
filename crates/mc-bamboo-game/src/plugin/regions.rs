//! 维度、规则、区块票、区域和合岛（1.4）。没写的方法返回 `UNAVAILABLE`。
//! 任何线程都能问的那些实现 `RegionsAnywhere`，在 `World::install_plugins` 里用 `hooks.serve_regions` 交进去。
//!
//! Dimensions, rules, chunk tickets, regions and island merging (1.4). Unwritten methods answer `UNAVAILABLE`.
//! What any thread may ask implements `RegionsAnywhere`, handed over by `hooks.serve_regions` in
//! `World::install_plugins`.
use super::Call;
use mc_bamboo_plugin::RegionsContext;

impl RegionsContext for Call<'_, '_> {}
