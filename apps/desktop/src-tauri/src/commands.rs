//! 暴露给前端调用的命令。
//!
//! 这里不放业务逻辑，只把调用转给对应的模块。错误统一转成给用户看的字符串。

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::{
    controller::{ServerController, ServerSnapshot},
    log_bridge::{LogHub, LogLine},
    metrics::{MetricsHub, MetricsSample},
    plugins::{self, PluginsView},
    settings::{self, ServerSettings},
};

#[tauri::command]
pub async fn list_backups(
    app: AppHandle,
    controller: State<'_, ServerController>,
) -> Result<Vec<mc_bamboo_server::backup::BackupInfo>, String> {
    controller.list_backups(&app).await
}

#[tauri::command]
pub async fn create_backup(
    app: AppHandle,
    controller: State<'_, ServerController>,
    world: String,
) -> Result<mc_bamboo_server::backup::BackupInfo, String> {
    controller.create_backup(&app, world).await
}

#[tauri::command]
pub async fn verify_backup(
    app: AppHandle,
    controller: State<'_, ServerController>,
    name: String,
) -> Result<mc_bamboo_server::backup::BackupCheck, String> {
    controller.verify_backup(&app, name).await
}

#[tauri::command]
pub async fn restore_backup(
    app: AppHandle,
    controller: State<'_, ServerController>,
    name: String,
    world: String,
) -> Result<mc_bamboo_server::backup::RestoreInfo, String> {
    controller.restore_backup(&app, name, world).await
}

/// 管理名单，给了 `change` 就先改这一条。 / The admin lists, after applying `change`.
#[tauri::command]
pub async fn rosters(
    app: AppHandle,
    controller: State<'_, ServerController>,
    change: Option<mc_bamboo_server::RosterChange>,
) -> Result<serde_json::Value, String> {
    controller.rosters(&app, change).await
}

/// 写坏的配置文件的名字，没坏时是空的。 / The names of damaged settings files.
#[tauri::command]
pub fn damaged_settings(app: AppHandle) -> Result<Vec<&'static str>, String> {
    settings::damaged(&app)
}

/// 坏的配置文件改名留底，写出默认的，返回留底的文件名。
/// Keep the damaged settings files, write defaults and return the kept names.
#[tauri::command]
pub async fn reset_settings(
    app: AppHandle,
    controller: State<'_, ServerController>,
) -> Result<Vec<String>, String> {
    controller.reset_settings(&app).await
}

#[tauri::command]
pub async fn get_snapshot(
    controller: State<'_, ServerController>,
) -> Result<ServerSnapshot, String> {
    Ok(controller.snapshot().await)
}

#[tauri::command]
pub async fn start_server(
    app: AppHandle,
    controller: State<'_, ServerController>,
    settings: ServerSettings,
) -> Result<ServerSnapshot, String> {
    controller.start(&app, &settings).await
}

#[tauri::command]
pub async fn stop_server(
    app: AppHandle,
    controller: State<'_, ServerController>,
) -> Result<ServerSnapshot, String> {
    Ok(controller.stop(&app).await)
}

/// 停服存盘后按给定设置重新开服。
#[tauri::command]
pub async fn restart_server(
    app: AppHandle,
    controller: State<'_, ServerController>,
    settings: ServerSettings,
) -> Result<ServerSnapshot, String> {
    controller.restart(&app, &settings).await
}

/// 把一行命令交给服务器控制台执行，权限和命令行版的终端一样；输出走日志。
#[tauri::command]
pub async fn send_command(
    controller: State<'_, ServerController>,
    command: String,
) -> Result<(), String> {
    controller.send_command(&command).await
}

/// 插件列表：运行时是装载结果，没运行时只读扫描 `plugins/`。
#[tauri::command]
pub async fn list_plugins(
    app: AppHandle,
    controller: State<'_, ServerController>,
) -> Result<PluginsView, String> {
    controller.plugins(&app).await
}

/// 插件开发重启（存状态 → 重启 → 恢复），和控制台的 `plugins dev-restart` 同一条路。
#[tauri::command]
pub async fn dev_restart(controller: State<'_, ServerController>) -> Result<(), String> {
    controller.dev_restart().await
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

#[tauri::command]
pub fn load_settings(app: AppHandle) -> Result<ServerSettings, String> {
    settings::load(&app)
}

/// 只读地看一眼配置文件现在的内容，设置页用它跟上命令改过的项。
#[tauri::command]
pub fn current_settings(app: AppHandle) -> Result<ServerSettings, String> {
    settings::current(&app)
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    settings: ServerSettings,
    expected: ServerSettings,
) -> Result<settings::SaveResult, String> {
    settings::save(&app, &settings, &expected)
}

/// 出厂设置。界面用它显示每一项的默认值，也用来恢复默认。
#[tauri::command]
pub fn default_settings(app: AppHandle) -> Result<ServerSettings, String> {
    settings::defaults(&app)
}

#[tauri::command]
pub fn recent_logs(logs: State<'_, Arc<LogHub>>) -> Vec<LogLine> {
    logs.recent()
}

/// 最近 60 秒的性能采样，打开界面时用它把曲线补齐。
#[tauri::command]
pub fn recent_metrics(metrics: State<'_, Arc<MetricsHub>>) -> Vec<MetricsSample> {
    metrics.recent()
}
