//! 桌面窗口的命令。界面的请求都走 [`api`]，和网页面板同一份；这里另有几个只有桌面端才有的，
//! 打开文件夹、选目录这些。
//!
//! Commands of the desktop window. The UI's requests all go through [`api`], shared with the web
//! panel; the rest exist only on the desktop, like opening folders.

use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use crate::{
    api, controller::ServerController, log_bridge::LogHub, metrics::MetricsHub, plugins, settings,
};

/// 界面的一个请求。 / One request of the UI.
#[tauri::command]
pub async fn api(app: AppHandle, request: api::Request) -> Result<serde_json::Value, String> {
    let context = api::Context {
        host: &app,
        server: &app.state::<ServerController>(),
        logs: &app.state::<Arc<LogHub>>(),
        metrics: &app.state::<Arc<MetricsHub>>(),
    };
    api::run(context, request).await
}

/// 取消选择保留原目录；恢复默认只移除路径设置。
#[tauri::command]
pub async fn change_plugins_dir(
    app: AppHandle,
    controller: State<'_, ServerController>,
    reset: bool,
) -> Result<bool, String> {
    let selected = if reset {
        None
    } else {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("选择插件目录");
        if let Ok(path) = controller.plugins_directory(&app).await
            && path.is_dir()
        {
            dialog = dialog.set_directory(path);
        }
        let Some(folder) = dialog.pick_folder().await else {
            return Ok(false);
        };
        Some(folder.path().to_owned())
    };
    controller.set_plugins_directory(&app, selected).await?;
    Ok(true)
}

/// 用系统的文件管理器打开当前插件目录。
#[tauri::command]
pub async fn open_plugins_dir(
    app: AppHandle,
    controller: State<'_, ServerController>,
) -> Result<(), String> {
    plugins::open_directory(&controller.plugins_directory(&app).await?)
}

/// 用系统的文件管理器打开服务器目录：配置、世界、日志和备份都在里面。
#[tauri::command]
pub async fn open_server_dir(app: AppHandle) -> Result<(), String> {
    plugins::open_directory(&settings::server_directory(&app)?)
}

/// 网站上的「朋友连不上怎么办」，和 `src/lib/links.ts` 里是同一个地址。
const CONNECT_HELP_URL: &str = "https://wjz-p.github.io/Bamboo/docs/running.html#%E6%9C%8B%E5%8F%8B%E8%BF%9E%E4%B8%8D%E4%B8%8A%E6%80%8E%E4%B9%88%E5%8A%9E";

/// 在系统浏览器里打开连不上时的排查步骤。桌面窗口自己不跳转到外部网页。
#[tauri::command]
pub fn open_connect_help() -> Result<(), String> {
    plugins::open_url(CONNECT_HELP_URL)
}
