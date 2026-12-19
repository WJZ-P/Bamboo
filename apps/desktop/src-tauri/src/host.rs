//! Native paths and event dispatch. The headless binary supplies its own host.
use crate::settings::OLD_SETTINGS_FILE;
use std::{fs, path::PathBuf};
pub use tauri::{AppHandle, async_runtime::spawn};
use tauri::{Emitter, Manager};
const SERVER_SUBDIRECTORY: &str = "server";

pub fn emit(
    app: &AppHandle,
    name: &str,
    value: impl serde::Serialize + Clone,
) -> Result<(), tauri::Error> {
    app.emit(name, value)
}

/// 启动前按桌面默认路径找服务器目录。自定义应用目录仍交给运行时解析。
/// Resolve the default desktop path before startup. Let the runtime handle directory overrides.
pub(crate) fn early_server_directory(
    config: &tauri::Config,
    data: Option<PathBuf>,
) -> Option<PathBuf> {
    if config.app.app_directories_override.is_some() {
        return None;
    }
    Some(data?.join(&config.identifier).join(SERVER_SUBDIRECTORY))
}

/// APP 自己的数据目录下面的 `server/`，命令行版用 `--server-dir` 指到这里即可共用。
pub fn server_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("找不到应用数据目录：{error}"))?
        .join(SERVER_SUBDIRECTORY);
    fs::create_dir_all(&directory).map_err(|error| format!("创建服务器目录失败：{error}"))?;
    Ok(directory)
}

pub fn old_settings_path(app: &AppHandle) -> Result<Option<PathBuf>, String> {
    let directory = app
        .path()
        .app_config_dir()
        .map_err(|error| format!("找不到配置目录：{error}"))?;
    Ok(Some(directory.join(OLD_SETTINGS_FILE)))
}
