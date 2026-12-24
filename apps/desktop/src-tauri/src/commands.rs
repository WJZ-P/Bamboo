//! 桌面窗口的命令。界面的请求都走 [`api`]，和网页面板同一份；这里另有几个只有桌面端才有的，
//! 打开文件夹、选文件这些，还有不走 JSON 的地图瓦片。
//!
//! Commands of the desktop window. The UI's requests all go through [`api`], shared with the web
//! panel; the rest exist only on the desktop, like opening folders and picking files, plus the
//! map tiles that travel outside JSON.

use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
    sync::Arc,
};

use serde_json::Value;
use tauri::{AppHandle, Manager, State, ipc::Response};
use tokio::task;

use crate::{
    api::{self, Context, map::Tile},
    backend::Backend,
    host,
    plugins::{self, DraftView, MAX_BYTES, Package, interrupted},
    text::{Answer, text},
    window::Desk,
};

type Shared<'a> = State<'a, Arc<Backend>>;

fn context<'a>(host: &'a AppHandle, backend: &'a Shared<'_>) -> Context<'a> {
    Context { host, backend }
}

/// 界面的一个请求。 / One request of the UI.
#[tauri::command]
pub async fn api(app: AppHandle, backend: Shared<'_>, request: api::Request) -> Answer<Value> {
    api::run(context(&app, &backend), request).await
}

/// 一块地图瓦片，PNG；还没画好时是空的。 / A map tile as PNG, empty while it is being drawn.
#[tauri::command]
pub async fn map_tile(app: AppHandle, backend: Shared<'_>, tile: Tile) -> Answer<Response> {
    let png = api::map::tile(context(&app, &backend), tile).await?;
    Ok(Response::new(png.unwrap_or_default()))
}

/// 弹选文件窗口挑一个插件包，查一遍，装不装由用户再点一次。没选是空的。
/// Pick a plugin package and check it; the user decides whether to install it. Null when none
/// was picked.
#[tauri::command]
pub async fn pick_plugin(app: AppHandle, backend: Shared<'_>) -> Answer<Option<DraftView>> {
    let english = app.state::<Desk>().english();
    let (title, kind) = if english {
        ("Choose a plugin package", "Plugin package")
    } else {
        ("选择插件包", "插件包")
    };
    let dialog = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(kind, &["zip"]);
    let Some(chosen) = dialog.pick_file().await else {
        return Ok(None);
    };
    look(&app, &backend, chosen.path().to_owned())
        .await
        .map(Some)
}

/// 拖进窗口的第几个文件，和选的一样查一遍。 / A file dropped on the window, checked the same way.
#[tauri::command]
pub async fn dropped_plugin(
    app: AppHandle,
    backend: Shared<'_>,
    number: usize,
) -> Answer<DraftView> {
    let path = app.state::<Desk>().dropped(number).ok_or(text!(
        "没有拖进来这个文件。",
        "No such file was dropped here."
    ))?;
    look(&app, &backend, path).await
}

async fn look(app: &AppHandle, backend: &Backend, from: PathBuf) -> Answer<DraftView> {
    let package = Package::expect(backend.server.plugins_directory(app).await?).await?;
    let to = package.path.clone();
    // 边抄边数，不信文件自己说的大小。 / Count while copying instead of trusting the stated size.
    let copied = task::spawn_blocking(move || {
        let mut from = File::open(from)?.take(MAX_BYTES + 1);
        io::copy(&mut from, &mut File::create_new(to)?)
    })
    .await
    .map_err(interrupted)?
    .map_err(|error| {
        text!(
            "读不了这个文件：{error}",
            "This file cannot be read: {error}"
        )
    })?;
    if copied > MAX_BYTES {
        let most = MAX_BYTES >> 20;
        return Err(text!(
            "这个文件太大了，插件包最大 {most} MB。",
            "This file is too large; a plugin package is {most} MB at most."
        ));
    }
    let (token, draft) = backend.plugins.look(package).await?;
    Ok(DraftView::new(token, draft))
}

/// 取消选择保留原目录；恢复默认只移除路径设置。
#[tauri::command]
pub async fn change_plugins_dir(app: AppHandle, backend: Shared<'_>, reset: bool) -> Answer<bool> {
    let server = &backend.server;
    let selected = if reset {
        None
    } else {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("选择插件目录");
        if let Ok(path) = server.plugins_directory(&app).await
            && path.is_dir()
        {
            dialog = dialog.set_directory(path);
        }
        let Some(folder) = dialog.pick_folder().await else {
            return Ok(false);
        };
        Some(folder.path().to_owned())
    };
    server.set_plugins_directory(&app, selected).await?;
    Ok(true)
}

/// 用系统的文件管理器打开当前插件目录。
#[tauri::command]
pub async fn open_plugins_dir(app: AppHandle, backend: Shared<'_>) -> Answer<()> {
    let directory = backend.server.plugins_directory(&app).await?;
    Ok(plugins::open_directory(&directory)?)
}

/// 用系统的文件管理器打开服务器目录：配置、世界、日志和备份都在里面。
#[tauri::command]
pub async fn open_server_dir(app: AppHandle) -> Answer<()> {
    Ok(plugins::open_directory(&host::server_directory(&app)?)?)
}

/// 网站上的「朋友连不上怎么办」，和 `src/lib/links.ts` 里是同一个地址。
const CONNECT_HELP_URL: &str = "https://wjz-p.github.io/Bamboo/docs/running.html#%E6%9C%8B%E5%8F%8B%E8%BF%9E%E4%B8%8D%E4%B8%8A%E6%80%8E%E4%B9%88%E5%8A%9E";

/// 在系统浏览器里打开连不上时的排查步骤。桌面窗口自己不跳转到外部网页。
#[tauri::command]
pub fn open_connect_help() -> Answer<()> {
    Ok(plugins::open_url(CONNECT_HELP_URL)?)
}
