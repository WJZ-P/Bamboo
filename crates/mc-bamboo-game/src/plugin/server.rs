//! 命令、权限、公告、隐身和名牌（1.4）。没写的方法返回 `UNAVAILABLE`。
//! 任何线程都能问的那些实现 `ServerAnywhere`，在 `World::install_plugins` 里用 `hooks.serve_server` 交进去。
//!
//! Commands, permissions, announcements, hiding and name tags (1.4). Unwritten methods answer `UNAVAILABLE`.
//! What any thread may ask implements `ServerAnywhere`, handed over by `hooks.serve_server` in
//! `World::install_plugins`.
use super::Call;
use mc_bamboo_plugin::ServerContext;

impl ServerContext for Call<'_, '_> {}
