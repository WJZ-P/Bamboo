//! 实体、战斗和死亡（1.4）。没写的方法返回 `UNAVAILABLE`。
//!
//! Entities, combat and death (1.4). Unwritten methods answer `UNAVAILABLE`.
use super::Call;
use mc_bamboo_plugin::EntitiesContext;

impl EntitiesContext for Call<'_, '_> {}
