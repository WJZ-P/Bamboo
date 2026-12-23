//! 设置的读和存。文件怎么读写、哪些值不行在 [`crate::settings`]。
//! Loading and saving settings; [`crate::settings`] reads and writes the files and knows which
//! values are allowed.

use serde::Serialize;
use tracing::warn;

use super::Context;
use crate::{
    host::server_directory,
    settings::{self, ServerSettings},
    text::{Answer, Text, text},
};

/// 界面上的 `SettingsResult` 和它一一对应。 / Matches `SettingsResult` in the UI.
#[derive(Debug, Serialize)]
pub struct Saved {
    /// 没存：别处改过同样的项，`settings` 是文件现在的内容。
    /// Not saved because the same items changed elsewhere; `settings` is what the files hold.
    saved: bool,
    settings: ServerSettings,
    /// 开着服时已经用上的。 / Already in use by the running server.
    applied: Vec<String>,
    /// 要等重启的。 / In use after a restart.
    waiting: Vec<String>,
}

pub fn load(cx: Context<'_>) -> Answer<ServerSettings> {
    Ok(settings::load(cx.host)?)
}

pub fn current(cx: Context<'_>) -> Answer<ServerSettings> {
    Ok(settings::current(cx.host)?)
}

pub fn defaults(cx: Context<'_>) -> Answer<ServerSettings> {
    Ok(settings::defaults(cx.host)?)
}

pub fn damaged(cx: Context<'_>) -> Answer<Vec<&'static str>> {
    Ok(settings::damaged(cx.host)?)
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
) -> Answer<Saved> {
    let result = settings::save(cx.host, next, expected)?;
    let waiting = if result.saved {
        cx.backend.server.settings_saved(cx, &result.settings).await
    } else {
        Vec::new()
    };
    Ok(Saved {
        saved: result.saved,
        settings: result.settings,
        applied: Vec::new(),
        waiting,
    })
}
