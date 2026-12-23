//! 玩家、名单和只给一个人看的反馈（1.4）。没写的方法返回 `UNAVAILABLE`。
//! 任何线程都能问的那些实现 `PlayersAnywhere`，在 `World::install_plugins` 里用 `hooks.serve_players` 交进去。
//!
//! Players, the roster and per-player feedback (1.4). Unwritten methods answer `UNAVAILABLE`.
//! What any thread may ask implements `PlayersAnywhere`, handed over by `hooks.serve_players` in
//! `World::install_plugins`.
use super::Call;
use mc_bamboo_plugin::PlayersContext;

impl PlayersContext for Call<'_, '_> {}
