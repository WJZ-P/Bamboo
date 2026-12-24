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
mod first_copy;
mod history;
mod host;
mod jobs;
mod live;
mod log_bridge;
mod metrics;
mod plugins;
mod private_file;
mod settings;
mod text;
mod tray;
mod window;

use mc_bamboo_server::logging::LogGuard;
use std::{
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

use crate::{
    backend::Backend,
    first_copy::Reply,
    log_bridge::{LogHub, setup_logging},
    window::Desk,
};

/// 第二次打开的那一份来叫时用。 / For when a second copy asks for the window.
static APP: OnceLock<AppHandle> = OnceLock::new();

fn main() {
    let logs = Arc::new(LogHub::default());
    let mut context = tauri::generate_context!();
    let portable = host::portable_root().expect("无法打开便携目录，请解压到可写的文件夹");
    let early_guard = portable
        .clone()
        .or_else(|| host::early_server_directory(context.config(), dirs::data_dir()))
        .map(|directory| log_or_leave(&directory, &logs));
    // 窗口都由 `window` 来建：记住的位置要先算好；便携版的 WebView2 也不能建在 LocalAppData 里。
    // `window` builds every window: its place has to be worked out first, and a portable copy must
    // not have Tauri create WebView2 in LocalAppData before setup runs.
    let config = &mut context.config_mut().app.windows[0];
    config.create = false;
    let config = config.clone();
    let web_data = portable.as_ref().map(|root| root.join(".bamboo-webview"));
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(tray::menu_bar);
    builder
        .manage(host::Portable(portable))
        .manage(Arc::new(Backend::new(Arc::clone(&logs))))
        .on_menu_event(|app, event| tray::chosen(app, event.id().as_ref()))
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                tray::close(window.app_handle());
            }
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => Desk::moved(window.app_handle()),
            WindowEvent::DragDrop(event) => Desk::dragged(window.app_handle(), event),
            _ => {}
        })
        .setup(move |app| {
            let directory =
                settings::server_directory(app.handle()).map_err(std::io::Error::other)?;
            let opened = early_guard.unwrap_or_else(|| log_or_leave(&directory, &logs));
            app.manage(opened);
            app.manage(Desk::new(directory, config, web_data));
            tray::build(app.handle());
            #[cfg(unix)]
            tray::leave_when_told(app.handle());
            window::open(app.handle())?;
            // 窗口建好才让第二份来叫：它在别的线程上建窗口要等主线程，主线程这时也在等它，就都卡死了。
            // Only now may a second copy call. It would build the window on another thread, waiting
            // for this one while this one waits for it.
            let _ = APP.set(app.handle().clone());
            backend::spawn_background(app.handle(), app.state::<Arc<Backend>>().inner());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::api,
            commands::map_tile,
            commands::pick_plugin,
            commands::dropped_plugin,
            commands::open_plugins_dir,
            commands::open_server_dir,
            commands::open_connect_help,
            commands::change_plugins_dir,
            tray::close_window,
            tray::page_state,
            tray::zoom,
        ])
        .build(context)
        .expect("Tauri 应用启动失败")
        .run(exit_handler());
}

/// 占住目录以后留着的东西，退出时收拾。 / What comes with the claimed directory, put away on exit.
struct Opened {
    logs: LogGuard,
    door: Mutex<Option<first_copy::Door>>,
}

/// 占住目录、装日志。同一个服务器目录已经在别的窗口开着时，把那个窗口拿到前面，自己退出；是网页面板
/// 或者命令行占着就说一声。都不碰人家的文件。
///
/// Claim the directory and set up logging. When another window has this server directory open, bring
/// that one to the front and leave; when a panel or a terminal has it, say so. Neither touches its
/// files.
fn log_or_leave(directory: &Path, logs: &Arc<LogHub>) -> Opened {
    let guard = setup_logging(directory, logs).unwrap_or_else(|error| {
        let say = match first_copy::call(directory) {
            Some(Reply::Shown) => std::process::exit(0),
            Some(Reply::Leaving) => "Bamboo 正在存盘退出，等它关好了再打开。\n\
                 Bamboo is still saving before it exits. Open it again once it is done."
                .to_owned(),
            None => error.to_string(),
        };
        eprintln!("{say}");
        // 双击打开的没有终端可看。 / Opened from an icon, there is no terminal to read.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Bamboo")
            .set_description(say)
            .show();
        std::process::exit(1)
    });
    let door = first_copy::listen(directory, || match APP.get() {
        Some(app) if app.state::<Desk>().leaving.load(Ordering::Acquire) => Reply::Leaving,
        Some(app) => {
            window::show(app);
            Reply::Shown
        }
        // 还在启动，窗口马上就有。 / Still starting; the window is on its way.
        None => Reply::Shown,
    });
    if let Err(error) = &door {
        tracing::warn!(
            "第二次打开时没法把窗口叫到前面 / a second copy cannot find this one: {error}"
        );
    }
    Opened {
        logs: guard,
        door: Mutex::new(door.ok()),
    }
}

/// 退出前先停服存盘。平时让事件循环接着转，网页还能显示「正在存盘」；窗口收起来时最后一个窗口也没了，
/// Tauri 会以为该退出，这时不走。
///
/// Stop and save the server before leaving. The event loop keeps turning meanwhile, so the page can
/// say that it is saving. Putting the window away leaves none, which Tauri takes for the end; it is
/// not.
fn exit_handler() -> impl FnMut(&AppHandle, RunEvent) {
    let mut requested = false;
    let drained = Arc::new(AtomicBool::new(false));
    move |handle, event| match event {
        RunEvent::ExitRequested {
            api, code: None, ..
        } if !requested => api.prevent_exit(),
        RunEvent::ExitRequested { api, code, .. } => {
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
        }
        // 点了程序坞里的图标。 / The icon in the Dock was clicked.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => window::show(handle),
        RunEvent::Exit => {
            // Mac 注销、关机、从程序坞退出时不问就到这里，只能在这里等存完盘。
            // Logging out, shutting down or quitting from the Dock on a Mac comes straight here;
            // this is the only place left to wait for the save.
            if !drained.load(Ordering::Acquire) {
                // 这时再打开一份，要告诉它正在存盘。 / A second copy opened now is told about the save.
                handle
                    .state::<Desk>()
                    .leaving
                    .store(true, Ordering::Release);
                let backend = Arc::clone(&handle.state::<Arc<Backend>>());
                tauri::async_runtime::block_on(backend.server.shutdown());
            }
            put_away(handle);
        }
        _ => {}
    }
}

/// Tauri 退出时走 `std::process::exit`，不跑析构：排着队的日志要先刷到磁盘，给第二份看的文件也要删掉。
/// Tauri exits through `std::process::exit`, which runs no destructors: write out the queued log
/// lines and remove the file left for a second copy.
fn put_away(handle: &AppHandle) {
    if let Some(opened) = handle.try_state::<Opened>() {
        opened.logs.flush();
        drop(window::lock(&opened.door).take());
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
