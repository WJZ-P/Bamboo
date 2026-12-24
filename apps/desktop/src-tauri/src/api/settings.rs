//! 设置的读和存。文件怎么读写、哪些值不行在 [`crate::settings`]。
//! Loading and saving settings; [`crate::settings`] reads and writes the files and knows which
//! values are allowed.

use tracing::warn;

use super::Context;
use crate::{
    controller::SavedSettings,
    host::server_directory,
    settings::{self, ServerSettings},
    text::{Answer, Text, text},
};

pub fn load(cx: Context<'_>) -> Answer<ServerSettings> {
    settings::load(cx.host)
}

pub fn current(cx: Context<'_>) -> Answer<ServerSettings> {
    settings::current(cx.host)
}

pub fn defaults(cx: Context<'_>) -> Answer<ServerSettings> {
    settings::defaults(cx.host)
}

pub fn damaged(cx: Context<'_>) -> Answer<Vec<&'static str>> {
    settings::damaged(cx.host)
}

/// `server.properties` 里手写的注释，照原样一行一条；文件不在就是没有。
/// The handwritten comments of `server.properties`, line by line; none without the file.
pub fn notes(cx: Context<'_>) -> Answer<Vec<String>> {
    settings::notes(&server_directory(cx.host)?)
}

/// 配置文件写坏时的出路：坏的改名留底，写一份默认的。只在停着时做。
///
/// The way out of damaged settings files: keep them under another name and write defaults.
/// Only while stopped.
pub async fn reset(cx: Context<'_>) -> Answer<Vec<String>> {
    let _guard = cx
        .backend
        .server
        .claim_stopped_world(text!(
            "请先停止服务器，再重新生成配置文件。",
            "Stop the server before making new settings files."
        ))
        .await?;
    let root = server_directory(cx.host)?;
    let kept = mc_bamboo_server::config_files::reset_damaged(&root)
        .map_err(|error| Text::from(error.to_string()))?;
    warn!(
        ?kept,
        "damaged settings files were kept and replaced with defaults"
    );
    Ok(kept)
}

pub async fn save(
    cx: Context<'_>,
    next: &ServerSettings,
    expected: &ServerSettings,
) -> Answer<SavedSettings> {
    cx.backend.server.save_settings(cx, next, expected).await
}
