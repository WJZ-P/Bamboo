//! 插件页：装了哪些、装新的、停用、删掉、改配置文件。目录和清单怎么读在 [`crate::plugins`]。
//! The plugin page: what is installed, adding, turning off, removing, and editing config files.
//! [`crate::plugins`] reads the directory and the manifests.

use serde_json::Value;
use tokio::task;

use super::Context;
use crate::{
    host::server_directory,
    plugins::{self, PluginsView},
    text::{Answer, not_yet, text},
};

/// 运行时是服务端发现和装载的结果，没运行时只读扫描 `plugins/`。
///
/// The server's discovery and load result while running, otherwise a read-only scan of
/// `plugins/`.
pub async fn list(cx: Context<'_>) -> Answer<PluginsView> {
    if let Some((server, directory)) = cx.backend.server.with_plugins().await {
        return Ok(PluginsView::new(
            true,
            server.dev_restart_available(),
            &directory,
            server.plugins(),
        ));
    }
    let directory = plugins::directory(&server_directory(cx.host)?)?;
    let scanned = task::spawn_blocking({
        let directory = directory.clone();
        move || mc_bamboo_server::try_scan_plugins(&directory)
    })
    .await
    .map_err(|error| {
        text!(
            "扫描插件任务中断：{error}",
            "The plugin scan failed: {error}"
        )
    })?
    .map_err(|error| {
        text!(
            "扫描插件目录失败：{error}",
            "Cannot scan the plugin folder: {error}"
        )
    })?;
    Ok(PluginsView::new(false, false, &directory, scanned))
}

pub async fn install(_: Context<'_>, _token: String) -> Answer<Value> {
    not_yet()
}

pub async fn set(_: Context<'_>, _id: String, _on: bool) -> Answer<Value> {
    not_yet()
}

pub async fn remove(_: Context<'_>, _id: String, _keep_data: bool) -> Answer<Value> {
    not_yet()
}

pub async fn files(_: Context<'_>, _id: String) -> Answer<Value> {
    not_yet()
}

pub async fn read_file(_: Context<'_>, _id: String, _name: String) -> Answer<Value> {
    not_yet()
}

pub async fn write_file(
    _: Context<'_>,
    _id: String,
    _name: String,
    _text: String,
    _hash: String,
) -> Answer<Value> {
    not_yet()
}
