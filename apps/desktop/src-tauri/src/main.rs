//! Bamboo 桌面控制台。
//!
//! 服务端直接跑在这个进程里。这里只负责把 `mc-bamboo-server` 的能力接到界面上，
//! 不写任何游戏逻辑。

// 发布版不弹控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod backend;
mod commands;
mod controller;
mod history;
mod host;
mod jobs;
mod live;
mod log_bridge;
mod metrics;
mod plugins;
mod settings;
mod text;

use mc_bamboo_server::logging::LogGuard;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager, RunEvent};

use crate::{
    backend::Backend,
    log_bridge::{LogHub, setup_logging},
};

fn main() {
    let logs = Arc::new(LogHub::default());
    let mut context = tauri::generate_context!();
    let portable = host::portable_root().expect("无法打开便携目录，请解压到可写的文件夹");
    let early_guard = portable
        .clone()
        .or_else(|| host::early_server_directory(context.config(), dirs::data_dir()))
        .map(|directory| log_or_leave(&directory, &logs));
    // Tauri otherwise creates WebView2 in LocalAppData before setup runs.
    let window = portable.as_ref().map(|root| {
        let config = &mut context.config_mut().app.windows[0];
        config.create = false;
        (config.clone(), root.join(".bamboo-webview"))
    });
    tauri::Builder::default()
        .manage(host::Portable(portable))
        .manage(Arc::new(Backend::new(Arc::clone(&logs))))
        .setup(move |app| {
            let guard = match early_guard {
                Some(guard) => guard,
                None => {
                    let directory =
                        settings::server_directory(app.handle()).map_err(std::io::Error::other)?;
                    log_or_leave(&directory, &logs)
                }
            };
            app.manage(guard);
            if let Some((config, data)) = window {
                tauri::WebviewWindowBuilder::from_config(app, &config)?
                    .data_directory(data)
                    .build()?;
            }
            backend::spawn_background(app.handle(), app.state::<Arc<Backend>>().inner());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::api,
            commands::map_tile,
            commands::pick_plugin,
            commands::open_plugins_dir,
            commands::open_server_dir,
            commands::open_connect_help,
            commands::change_plugins_dir,
        ])
        .build(context)
        .expect("Tauri 应用启动失败")
        .run(exit_handler());
}

/// 装日志。同一个服务器目录已经在别处开着时说一声就退出，不碰人家的文件。
/// Set up logging, or say so and leave when this server directory is already open elsewhere.
fn log_or_leave(directory: &Path, logs: &Arc<LogHub>) -> LogGuard {
    setup_logging(directory, logs).unwrap_or_else(|error| {
        eprintln!("{error}");
        // 双击打开的没有终端可看。 / Opened from an icon, there is no terminal to read.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Bamboo")
            .set_description(error.to_string())
            .show();
        std::process::exit(1)
    })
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
                        app.state::<Arc<Backend>>().server.shutdown().await;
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
        let guard = setup_logging(&directory, &hub).unwrap();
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
