//! Bamboo 桌面控制台。
//!
//! 服务端直接跑在这个进程里。这里只负责把 `mc-bamboo-server` 的能力接到界面上，
//! 不写任何游戏逻辑。

// 发布版不弹控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod controller;
mod host;
mod log_bridge;
mod metrics;
mod plugins;
mod settings;

use mc_bamboo_server::logging::LogGuard;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, Manager, RunEvent};

use crate::{
    controller::ServerController,
    log_bridge::{LogHub, setup_logging},
    metrics::MetricsHub,
};

fn main() {
    let logs = Arc::new(LogHub::default());
    let mut context = tauri::generate_context!();
    let portable = host::portable_root().expect("无法打开便携目录，请解压到可写的文件夹");
    let early_guard = portable
        .clone()
        .or_else(|| host::early_server_directory(context.config(), dirs::data_dir()))
        .map(|directory| setup_logging(&directory, &logs));
    // Tauri otherwise creates WebView2 in LocalAppData before setup runs.
    let window = portable.as_ref().map(|root| {
        let config = &mut context.config_mut().app.windows[0];
        config.create = false;
        (config.clone(), root.join(".bamboo-webview"))
    });
    tauri::Builder::default()
        .manage(host::Portable(portable))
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
            if let Some((config, data)) = window {
                tauri::WebviewWindowBuilder::from_config(app, &config)?
                    .data_directory(data)
                    .build()?;
            }
            log_bridge::spawn_forwarder(app.handle().clone(), app.state::<Arc<LogHub>>().inner());
            metrics::spawn_sampler(
                app.handle().clone(),
                app.state::<Arc<MetricsHub>>().inner(),
                app.state::<ServerController>().server_reader(),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::list_backups,
            commands::create_backup,
            commands::verify_backup,
            commands::restore_backup,
            commands::rosters,
            commands::damaged_settings,
            commands::reset_settings,
            commands::start_server,
            commands::restart_server,
            commands::stop_server,
            commands::send_command,
            commands::list_plugins,
            commands::dev_restart,
            commands::open_plugins_dir,
            commands::open_server_dir,
            commands::open_connect_help,
            commands::change_plugins_dir,
            commands::load_settings,
            commands::current_settings,
            commands::save_settings,
            commands::default_settings,
            commands::recent_logs,
            commands::recent_metrics,
        ])
        .build(context)
        .expect("Tauri 应用启动失败")
        .run(exit_handler());
}

/// Keep the runtime alive while the world saves. Waiting synchronously on
/// Tauri's event loop would block the worker tasks that notify the window.
fn exit_handler() -> impl FnMut(&AppHandle, RunEvent) {
    let mut requested = false;
    let drained = Arc::new(AtomicBool::new(false));
    move |handle, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if !drained.load(Ordering::Acquire) {
                api.prevent_exit();
                if !requested {
                    requested = true;
                    let app = handle.clone();
                    let ready = Arc::clone(&drained);
                    tauri::async_runtime::spawn(async move {
                        app.state::<ServerController>().shutdown().await;
                        ready.store(true, Ordering::Release);
                        app.exit(code.unwrap_or(0));
                    });
                }
            }
        } else {
            flush_logs_on_exit(handle, event);
        }
    }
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
    fn desktop_plugins_stay_next_to_the_executable() {
        let directory = host::default_plugins_directory(&std::env::temp_dir()).unwrap();
        assert_eq!(
            directory,
            std::env::current_exe().unwrap().with_file_name("plugins")
        );
    }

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
        let directory = host::early_server_directory(&config, Some(root.clone())).unwrap();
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
