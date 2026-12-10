//! 由岛持有的插件状态。 / State owned by the calling island.
use crate::{Api, Status};
use serde::{Serialize, de::DeserializeOwned};
use std::marker::PhantomData;

/// 每个插件自行分配槽号。新岛取缺省值，合岛保留接收岛的值，命令临时拼岛后原样恢复。
/// Slots are private to the plugin. New islands start with the default, merges keep the survivor's value,
/// and temporary command borrows restore every island's original state.
pub struct IslandLocal<T> {
    slot: u64,
    marker: PhantomData<fn() -> T>,
}
impl<T> IslandLocal<T> {
    /// 绑定本插件中的稳定槽号。 / Bind a stable slot in this plugin.
    pub const fn new(slot: u64) -> Self {
        Self {
            slot,
            marker: PhantomData,
        }
    }
}
impl<T: Default + Serialize + DeserializeOwned> IslandLocal<T> {
    /// 读本岛的值。 / Read this island's value.
    pub fn get(&self, api: Api) -> Result<T, Status> {
        match api.island_value(self.slot) {
            Err(Status::NOT_FOUND) => Ok(T::default()),
            Ok(json) => serde_json::from_str(&json).map_err(|_| Status::INVALID),
            Err(status) => Err(status),
        }
    }
    /// 写本岛的值。 / Write this island's value.
    pub fn set(&self, api: Api, value: &T) -> Result<(), Status> {
        let json = serde_json::to_string(value).map_err(|_| Status::INVALID)?;
        api.set_island_value(self.slot, &json)
    }
}
