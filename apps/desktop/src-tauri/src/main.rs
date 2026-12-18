//! Bamboo 桌面控制台。
//!
//! 服务端直接跑在这个进程里。这里只负责把 `mc-bamboo-server` 的能力接到界面上，
//! 不写任何游戏逻辑。

// 发布版不弹控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod controller;
mod log_bridge;
mod metrics;
mod plugins;
mod settings;

use std::{path::Path, sync::Arc};

use mc_bamboo_server::{
    config_files::read,
    logging::{self, LogGuard, LogSetup},
};
use tauri::{AppHandle, Manager, RunEvent};
use tracing_subscriber::{EnvFilter, prelude::*};

use crate::{
    controller::ServerController,
    log_bridge::{LogHub, LogLayer},
    metrics::MetricsHub,
};

fn main() {
    let logs = Arc::new(LogHub::default());
    let context = tauri::generate_context!();
    let early_guard = settings::early_server_directory(context.config(), dirs::data_dir())
        .map(|directory| setup_logging(&directory, &logs));
    tauri::Builder::default()
        .manage(ServerController::default())
        .manage(Arc::clone(&logs))
        .manage(Arc::new(MetricsHub::default()))
        .setup(move |app| {
            let guard = match early_guard {
                Some(guard) => guard,
                None => {
                    let directory =
                        settings::server_directory(app.handle()).map_err(std::io::Error::other)?;
                    setup_logging(&directory, app.state::<Arc<LogHub>>().inner())
                }
            };
            app.manage(guard);
            log_bridge::spawn_forwarder(app.handle().clone(), app.state::<Arc<LogHub>>().inner());
            metrics::spawn_sampler(app.handle().clone(), app.state::<Arc<MetricsHub>>().inner());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::start_server,
            commands::stop_server,
            commands::send_command,
            commands::list_plugins,
            commands::dev_restart,
            commands::open_plugins_dir,
            commands::change_plugins_dir,
            commands::load_settings,
            commands::save_settings,
            commands::default_settings,
            commands::recent_logs,
            commands::recent_metrics,
        ])
        .build(context)
        .expect("Tauri 应用启动失败")
        .run(flush_logs_on_exit);
}

/// 装好三层订阅者：控制台、logs/latest.log、送到界面的 LogLayer；界面那一层和控制台
/// 同一份级别，文件可以单独设。和命令行版共用 `mc-bamboo-server::logging`。
///
/// Install the three layers: console, logs/latest.log, and the LogLayer feeding
/// the UI. The UI layer shares the console level; the file may have its own.
/// Everything comes from `mc-bamboo-server::logging`, shared with the CLI.
fn setup_logging(directory: &Path, hub: &Arc<LogHub>) -> LogGuard {
    let files = read(directory).unwrap_or_default();
    let LogSetup {
        console_writer,
        file_writer,
        console_directive,
        file_directive,
        guard,
    } = logging::setup(directory, &files.bamboo);
    tracing_subscriber::registry()
        .with(logging::console_layer(console_writer, &console_directive))
        .with(logging::file_layer(file_writer, &file_directive))
        .with(LogLayer::new(Arc::clone(hub)).with_filter(EnvFilter::new(&console_directive)))
        .init();
    guard
}

/// 应用退出前把还排着队的日志行刷到磁盘：Tauri 退出时走 `std::process::exit`，不跑析构。
///
/// Flush queued log lines before the app exits: Tauri exits through
/// `std::process::exit`, which runs no destructors.
fn flush_logs_on_exit(handle: &AppHandle, event: RunEvent) {
    if matches!(event, RunEvent::Exit)
        && let Some(guard) = handle.try_state::<LogGuard>()
    {
        guard.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_logging_filters_before_the_application_handle_exists() {
        if std::env::var_os("BAMBOO_TEST_DESKTOP_LOG").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("BAMBOO_TEST_DESKTOP_LOG", "1")
                .env_remove("RUST_LOG")
                .arg("--exact")
                .arg("tests::startup_logging_filters_before_the_application_handle_exists")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let root = std::env::temp_dir().join(format!("early-logging-{}", std::process::id()));
        let config = tauri::Config {
            identifier: "sample".to_owned(),
            ..Default::default()
        };
        let directory = settings::early_server_directory(&config, Some(root.clone())).unwrap();
        assert_eq!(directory, root.join("sample/server"));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("bamboo.toml"),
            "log_level = \"error\"\nlog_file_level = \"warn\"\n",
        )
        .unwrap();
        let hub = Arc::new(LogHub::default());
        let guard = setup_logging(&directory, &hub);
        tracing::info!("early info");
        tracing::warn!("early warning");
        tracing::error!("early error");
        guard.flush();
        let log = std::fs::read_to_string(directory.join("logs/latest.log")).unwrap();
        assert!(!log.contains("early info"), "{log}");
        assert!(
            log.contains("early warning") && log.contains("early error"),
            "{log}"
        );
        let lines = hub.recent();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            serde_json::to_value(&lines[0]).unwrap()["message"],
            "early error"
        );
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }
}
