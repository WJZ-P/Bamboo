//! 物品、窗口和事件里的物品（1.4）。没写的方法返回 `UNAVAILABLE`。
//!
//! Items, windows and the items of events (1.4). Unwritten methods answer `UNAVAILABLE`.
use super::Call;
use mc_bamboo_plugin::StacksContext;

impl StacksContext for Call<'_, '_> {}
