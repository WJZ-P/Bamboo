//! Native paths and event dispatch. The headless binary supplies its own host.
use crate::{
    controller::{HostInfo, OS, STATE_EVENT},
    live::PLAYERS_EVENT,
    plugins,
    settings::OLD_SETTINGS_FILE,
    text::{Answer, text},
    tray, window,
};
use mc_bamboo_server::{shelf::Draft, timeline::Who};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub use tauri::{AppHandle, async_runtime::spawn};
use tauri::{Emitter, Manager};
const SERVER_SUBDIRECTORY: &str = "server";

/// 从这里做的事，大事记里记在桌面窗口名下。 / Who the timeline names for what is done here.
pub const WHO: Who = Who::App;
/// 程序退出时停的服记在谁名下。 / Who stops the server when the program exits.
pub const EXIT: Who = Who::App;

pub const INFO: HostInfo = HostInfo {
    kind: "app",
    os: OS,
    open_folders: true,
    pick_files: true,
};

pub fn emit(
    app: &AppHandle,
    name: &str,
    value: impl serde::Serialize + Clone,
) -> Result<(), tauri::Error> {
    if [STATE_EVENT, PLAYERS_EVENT].contains(&name) {
        tray::changed(app);
    }
    if listened(app) {
        app.emit(name, value)?;
    }
    Ok(())
}

/// 有没有界面在听推送。窗口收起来时网页已经关了。
/// Whether any UI listens for events. While the window is put away its page is closed.
pub fn listened(app: &AppHandle) -> bool {
    app.get_webview_window(window::LABEL).is_some()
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

/// Resolve once, before both logging and window construction. Never import
/// AppData settings into a portable server or fall back there on a write error.
pub(crate) struct Portable(pub Option<PathBuf>);

pub(crate) fn portable_root() -> std::io::Result<Option<PathBuf>> {
    let root = if cfg!(windows) {
        Some(
            std::env::current_exe()?
                .parent()
                .ok_or_else(|| std::io::Error::other("找不到程序目录"))?
                .to_path_buf(),
        )
    } else {
        mc_bamboo_server::portable::root()?
    };
    if let Some(path) = &root {
        for dir in ["plugins", "backups", "logs"] {
            fs::create_dir_all(mc_bamboo_server::portable::local_path(
                path,
                Path::new(dir),
            )?)?;
        }
    }
    Ok(root)
}

pub fn server_directory(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(path) = &app.state::<Portable>().0 {
        return Ok(path.clone());
    }
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("找不到应用数据目录：{error}"))?
        .join(SERVER_SUBDIRECTORY);
    fs::create_dir_all(&directory).map_err(|error| format!("创建服务器目录失败：{error}"))?;
    Ok(directory)
}

/// 把一份备份交给用户：在文件夹里选中它。 / Hand a backup over by selecting it in its folder.
pub fn hand_over(server: &Path, name: &str) -> Answer<Option<String>> {
    let path = mc_bamboo_server::backup::path(server, name)?;
    plugins::select_file(&path)
        .map_err(|error| text!("打不开文件夹：{error}", "Cannot open the folder: {error}"))?;
    Ok(None)
}

/// 装插件之前弹系统的确认框，网页里的代码点不了它。
/// Ask with a system dialog before a plugin is installed; code in the page cannot press it.
pub async fn confirm_install(app: &AppHandle, draft: &Draft) -> bool {
    // 名字和作者是包里写的，换行、太长都不许，免得把后面的警告挤没了。
    // The package chose these words; no line breaks and no great length, or they could push the
    // warning out of sight.
    let short = |text: &str| {
        let line = text.chars().map(|c| if c.is_control() { ' ' } else { c });
        line.take(80).collect::<String>()
    };
    let (id, version) = (short(&draft.id), short(&draft.version));
    let authors = short(&draft.authors.join(", "));
    let sha256 = &draft.sha256;
    let trust = plugins::TRUST;
    let (zh, en) = (trust.zh, trust.en);
    let mut question = text!(
        "{zh}\n\n插件：{id} {version}\n作者（自己写的，没有核实）：{authors}\nSHA-256：{sha256}",
        "{en}\n\nPlugin: {id} {version}\nAuthors (as they say, not verified): {authors}\nSHA-256: {sha256}"
    );
    if let Some(old) = draft.replaces.as_deref().filter(|_| draft.downgrade) {
        question
            .zh
            .to_mut()
            .push_str(&format!("\n\n这是降级：现在装着的是 {old}。"));
        question
            .en
            .to_mut()
            .push_str(&format!("\n\nThis is a downgrade from {old}."));
    }
    let yes = text!("我信得过，安装", "I trust it, install");
    tray::confirm(app, question, yes).await
}

/// 桌面端随程序放插件，不放在用户配置目录。
pub fn default_plugins_directory(_: &Path) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("定位 Bamboo 失败：{e}"))?;
    Ok(exe.with_file_name("plugins"))
}

pub fn old_settings_path(app: &AppHandle) -> Result<Option<PathBuf>, String> {
    if app.state::<Portable>().0.is_some() {
        return Ok(None);
    }
    let directory = app
        .path()
        .app_config_dir()
        .map_err(|error| format!("找不到配置目录：{error}"))?;
    Ok(Some(directory.join(OLD_SETTINGS_FILE)))
}
