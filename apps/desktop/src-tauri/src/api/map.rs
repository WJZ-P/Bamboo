//! 世界的俯视图。这里答有哪些瓦片；瓦片本身是图片，不走 JSON：桌面端是 `map_tile` 命令，
//! 网页面板是 `/map`。
//!
//! The world from above. This answers which tiles exist. The tiles are images and travel outside
//! JSON: the `map_tile` command on the desktop, `/map` in the panel.

use serde::Deserialize;
use serde_json::Value;

use super::Context;
use crate::text::{Answer, not_yet};

/// 要哪一块瓦片。 / Which tile.
#[derive(Debug, Clone, Deserialize)]
#[expect(dead_code, reason = "接口已定，还没接上")]
pub struct Tile {
    pub dim: String,
    /// 0 是 1 像素 1 格，1 是 4 格，2 是 16 格。 / 1, 4 or 16 blocks a pixel.
    pub level: u8,
    pub x: i32,
    pub z: i32,
    pub version: u64,
}

pub async fn index(_: Context<'_>, _dim: String) -> Answer<Value> {
    not_yet()
}

/// 一块 PNG；还没画好时是空的。 / A PNG, or nothing while it is still being drawn.
pub async fn tile(_: Context<'_>, _tile: Tile) -> Answer<Option<Vec<u8>>> {
    not_yet()
}
