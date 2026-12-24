//! 插件页：装了哪些、装新的、停用、删掉、改配置文件。盘上怎么动在 [`shelf`]，都是重启后才算数。
//! The plugin page: what is installed, adding, turning off, removing, and editing config files.
//! [`shelf`] does the work on disk, and all of it counts after a restart.

use std::path::Path;

use mc_bamboo_server::{
    plugin_words,
    shelf::{self, ConfigFile, Installed, Shelf, ShelfError},
    timeline::{Event, PluginChange},
};
use serde::Serialize;
use tokio::task;
use tracing::info;

use super::{Context, logs::Ran};
use crate::{
    host::{self, WHO},
    plugins::{PluginsView, interrupted, said},
    text::{Answer, Text, text},
};

/// 一个配置文件的内容。 / The content of a config file.
#[derive(Serialize)]
pub struct FileText {
    text: String,
    hash: String,
}

#[derive(Serialize)]
pub struct Saved {
    hash: String,
}

/// 运行时是服务端装载的结果，再和盘上现在的样子比一遍；没运行时只读扫描插件目录。
/// The server's load result while running, compared with what is on disk now; otherwise a
/// read-only scan of the plugin folder.
pub async fn list(cx: Context<'_>) -> Answer<PluginsView> {
    let server = cx.backend.server.with_plugins().await;
    let (server, directory) = match server {
        Some((server, directory)) => (Some(server), directory),
        None => (None, cx.backend.server.plugins_directory(cx.host).await?),
    };
    let backend = cx.backend.clone();
    task::spawn_blocking(move || {
        let shelf = Shelf::new(&directory);
        let disk = shelf.list().map_err(|error| {
            text!(
                "扫描插件目录失败：{error}",
                "Cannot scan the plugin folder: {error}"
            )
        })?;
        let running = server.is_some();
        let dev_restart = server
            .as_ref()
            .is_some_and(|server| server.dev_restart_available());
        // 没在跑时，盘上是什么样下次开服就是什么样。 / Stopped, what is on disk is what will load.
        let plugins = match server {
            Some(server) => shelf::pending(server.plugins(), disk),
            None => shelf::pending(disk.clone(), disk),
        };
        let cost = |id: &str| {
            if running {
                backend.plugins.ms_per_tick(id)
            } else {
                0.0
            }
        };
        let strays = plugin_words::strays(&directory);
        let view = PluginsView::new(running, dev_restart, &directory, plugins, strays, cost);
        Ok(view)
    })
    .await
    .map_err(interrupted)?
}

/// 装上看过的那个包。用户在系统的确认框里没答应时返回空的。
/// Install the package that was looked at. Empty when the user declined in the system dialog.
pub async fn install(cx: Context<'_>, token: String) -> Answer<Option<PluginsView>> {
    let expired = || {
        text!(
            "这个包放得太久，已经清掉了。重新选一次。",
            "This package was waiting for too long and is gone. Choose it again."
        )
    };
    let desk = &cx.backend.plugins;
    let draft = desk.draft(&token).ok_or_else(expired)?;
    if !host::confirm_install(cx.host, &draft).await {
        return Ok(None);
    }
    let done = {
        let _turn = desk.turn.lock().await;
        let held = cx.backend.server.hold_plugins(cx.host).await?;
        let (package, draft) = desk.take(&token, &held.directory).ok_or_else(expired)?;
        let shelf = Shelf::new(&held.directory);
        let (package, draft, done) = task::spawn_blocking(move || {
            let done = shelf.install(&package.path, &draft);
            (package, draft, done)
        })
        .await
        .map_err(interrupted)?;
        match done {
            Ok(done) => done,
            Err(error) => {
                if !matches!(error, ShelfError::PackageChanged) {
                    desk.put_back(package, draft);
                }
                return Err(said(error));
            }
        }
    };
    let Installed {
        id,
        version,
        replaced,
    } = done;
    info!(plugin = %id, %version, ?replaced, by = ?WHO, "installed a plugin; it loads at the next start");
    let (what, detail) = match replaced {
        Some(old) => (PluginChange::Updated, format!("{old} → {version}")),
        None => (PluginChange::Installed, version),
    };
    note(cx, id, what, Some(detail));
    list(cx).await.map(Some)
}

pub async fn set(cx: Context<'_>, id: String, on: bool) -> Answer<PluginsView> {
    let name = id.clone();
    change(cx, move |shelf, _| shelf.set_on(&name, on)).await?;
    info!(plugin = %id, on, by = ?WHO, "switched a plugin for the next start");
    let what = if on {
        PluginChange::On
    } else {
        PluginChange::Off
    };
    note(cx, id, what, None);
    list(cx).await
}

pub async fn remove(cx: Context<'_>, file: String, keep_data: bool) -> Answer<PluginsView> {
    let removed = change(cx, move |shelf, running| {
        shelf.remove(&file, keep_data, running)
    })
    .await?;
    info!(plugin = %removed.id, version = %removed.version, keep_data, by = ?WHO, "removed a plugin");
    let version = Some(removed.version).filter(|version| !version.is_empty());
    note(cx, removed.id, PluginChange::Removed, version);
    list(cx).await
}

pub async fn files(cx: Context<'_>, id: String) -> Answer<Vec<ConfigFile>> {
    look(cx, move |shelf| shelf.files(&id)).await
}

pub async fn read_file(cx: Context<'_>, id: String, name: String) -> Answer<FileText> {
    let (text, hash) = look(cx, move |shelf| shelf.read(&id, &name)).await?;
    Ok(FileText { text, hash })
}

pub async fn write_file(
    cx: Context<'_>,
    id: String,
    name: String,
    text: String,
    hash: String,
) -> Answer<Saved> {
    let hash = change(cx, move |shelf, _| {
        let saved = shelf.write(&id, &name, &text, &hash)?;
        // 只说改了哪个，内容里可能有密钥。 / Only which one: the content may hold secrets.
        info!(plugin = %id, file = %name, by = ?WHO, "edited a plugin's config file");
        Ok(saved)
    })
    .await?;
    Ok(Saved { hash })
}

/// 让插件重读配置，就是在控制台打 `<id>:reload`。
/// Have a plugin read its config again, the same as typing `<id>:reload` in the console.
pub async fn reload(cx: Context<'_>, id: String) -> Answer<Ran> {
    let server = cx.backend.server.handle().await;
    let known = server.is_some_and(|server| {
        server
            .plugins()
            .iter()
            .any(|plugin| plugin.id == id && plugin.commands.iter().any(|name| name == "reload"))
    });
    if !known {
        return Err(text!(
            "这个插件没在运行，或者不支持重读配置。重启服务器后生效。",
            "This plugin is not running or cannot read its config again. Restart the server \
             instead."
        ));
    }
    super::logs::run_command(cx, &format!("{id}:reload")).await
}

fn note(cx: Context<'_>, id: String, what: PluginChange, detail: Option<String>) {
    let event = Event::Plugin {
        by: WHO,
        plugin: id,
        what,
        detail,
    };
    cx.backend.note(cx.host, &event);
}

async fn look<T: Send + 'static>(
    cx: Context<'_>,
    work: impl FnOnce(&Shelf) -> Result<T, ShelfError> + Send + 'static,
) -> Answer<T> {
    let directory = cx.backend.server.plugins_directory(cx.host).await?;
    on_disk(&directory, work).await
}

/// 动盘上的东西：一次一件，这期间服务器不开也不停。
/// Change something on disk: one at a time, with the server neither starting nor stopping.
async fn change<T: Send + 'static>(
    cx: Context<'_>,
    work: impl FnOnce(&Shelf, bool) -> Result<T, ShelfError> + Send + 'static,
) -> Answer<T> {
    let _turn = cx.backend.plugins.turn.lock().await;
    let held = cx.backend.server.hold_plugins(cx.host).await?;
    let running = held.running;
    on_disk(&held.directory, move |shelf| work(shelf, running)).await
}

async fn on_disk<T: Send + 'static>(
    directory: &Path,
    work: impl FnOnce(&Shelf) -> Result<T, ShelfError> + Send + 'static,
) -> Answer<T> {
    let shelf = Shelf::new(directory);
    task::spawn_blocking(move || work(&shelf))
        .await
        .map_err(interrupted)?
        .map_err(|error| -> Text { said(error) })
}
