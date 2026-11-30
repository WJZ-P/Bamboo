//! 暴露给前端调用的命令。
//!
//! 这里不放业务逻辑，只把调用转给对应的模块。错误统一转成给用户看的字符串。

use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::{
    controller::{ServerController, ServerSnapshot},
    log_bridge::{LogHub, LogLine},
    metrics::{MetricsHub, MetricsSample},
    settings::{self, PerformancePreset, PerformancePresets, ServerSettings},
};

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

/// 把一行命令交给服务器控制台执行，权限和命令行版的终端一样；输出走日志。
#[tauri::command]
pub async fn send_command(
    controller: State<'_, ServerController>,
    command: String,
) -> Result<(), String> {
    controller.send_command(&command).await
}

#[tauri::command]
pub fn load_settings(app: AppHandle) -> Result<ServerSettings, String> {
    settings::load(&app)
}

#[tauri::command]
pub fn save_settings(app: AppHandle, settings: ServerSettings) -> Result<(), String> {
    settings::save(&app, &settings)
}

/// 出厂设置。界面用它显示每一项的默认值，也用来恢复默认。
#[tauri::command]
pub fn default_settings(app: AppHandle) -> Result<ServerSettings, String> {
    settings::defaults(&app)
}

/// 一键性能模式的推荐值和恢复原版精确模式的值。
#[tauri::command]
pub fn performance_presets() -> PerformancePresets {
    settings::performance_presets()
}

/// 以已保存的设置为基准套用预设，只改八项；界面随后照常调 `save_settings`。
#[tauri::command]
pub fn merge_performance_preset(
    saved: ServerSettings,
    preset: PerformancePreset,
) -> ServerSettings {
    settings::merge_performance_preset(&saved, preset)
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
