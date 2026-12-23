//! 世界的俯视图，见 [`mc_bamboo_server::world_map`]。这里答有哪些瓦片；瓦片本身是图片，不走 JSON：
//! 桌面端是 `map_tile` 命令，网页面板是 `/map`。
//!
//! The world from above, see [`mc_bamboo_server::world_map`]. This answers which tiles exist. The
//! tiles are images and travel outside JSON: the `map_tile` command on the desktop, `/map` in the
//! panel.

use std::io;

use mc_bamboo_server::{
    ServerHandle, config_files,
    world_map::{Index, LEVELS, Place, WorldMap},
};
use serde::Deserialize;
use tokio::task;

use super::Context;
use crate::{
    host::server_directory,
    text::{Answer, Text, text},
};

/// 要哪一块瓦片，给的总是现在最新的那张。 / Which tile. The answer is always the latest picture.
#[derive(Debug, Clone, Deserialize)]
pub struct Tile {
    pub dim: String,
    /// 0 是 1 像素 1 格，1 是 4 格，2 是 16 格。 / 1, 4 or 16 blocks a pixel.
    pub level: usize,
    pub x: i32,
    pub z: i32,
}

pub async fn index(cx: Context<'_>, dim: String) -> Answer<Index> {
    look(cx, move |map, place| map.index(place, &dim)).await
}

/// 一块 PNG；还没画好时是空的。 / A PNG, or nothing while it is still being drawn.
pub async fn tile(cx: Context<'_>, tile: Tile) -> Answer<Option<Vec<u8>>> {
    let Tile { dim, level, x, z } = tile;
    if level >= LEVELS {
        return Err(text!(
            "地图没有第 {level} 级",
            "The map has no level {level}"
        ));
    }
    look(cx, move |map, place| map.tile(place, &dim, level, x, z)).await
}

async fn look<T: Send + 'static>(
    cx: Context<'_>,
    read: impl FnOnce(&WorldMap, Place<'_>) -> io::Result<T> + Send + 'static,
) -> Answer<T> {
    let root = server_directory(cx.host)?;
    let map = cx.backend.map.clone();
    // 设置里的世界名可能改了还没重启，开着时看正在跑的那个。
    // The settings may name a world for the next start; a running server shows its own.
    let server = &cx.backend.server;
    let world = |server: &ServerHandle| server.world().map(|(path, _)| path.to_owned());
    let running = match server.handle().await {
        Some(server) => Some(world(&server)),
        // 正在停的也算。 / So does one that is stopping.
        None => server.observe(world),
    };
    task::spawn_blocking(move || {
        let world = match &running {
            Some(Some(world)) => world.clone(),
            _ => {
                let files = config_files::read(&root).map_err(|error| {
                    text!(
                        "读取配置文件失败：{error}",
                        "Cannot read the settings: {error}"
                    )
                })?;
                config_files::world_dir(&root, &files)
            }
        };
        let place = Place {
            server_dir: &root,
            world_dir: &world,
            running: running.is_some(),
        };
        read(&map, place).map_err(Text::from)
    })
    .await
    .map_err(|error| text!("读取地图中断：{error}", "Reading the map failed: {error}"))?
}
