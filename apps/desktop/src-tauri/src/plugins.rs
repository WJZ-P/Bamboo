//! 插件页的数据：运行时读服务端的快照，没运行时只读扫描 `plugins/` 目录。
//!
//! The plugin page's data: the server's snapshot while running, otherwise a read-only
//! scan of the `plugins/` directory.

use std::{
    borrow::Cow,
    fs, io,
    path::{Path, PathBuf},
};

use mc_bamboo_server::{
    PluginDependency, PluginFacts, PluginInfo, PluginSource, PluginState, SkipReason,
    plugin_words::Stray,
    shelf::{Compared, Draft, Pending},
};
use serde::Serialize;

use mc_bamboo_server::portable::{self, PLUGIN_LOCATION as LOCATION};

#[path = "plugins/desk.rs"]
mod desk;

pub use desk::{Desk, MAX_BYTES, Package, explain as said, interrupted};

use crate::text::Text;

/// 装插件之前要让人看到的话，界面和系统弹窗用同一段。
/// What everyone must read before installing a plugin; the UI and the system dialog share it.
pub const TRUST: Text = Text {
    zh: Cow::Borrowed(
        "原生插件等于让别人的程序在这台机器上运行：它和服务端权限一样，能读写服务端账号碰得到的所有文件，能联网。只装你信得过的作者的。",
    ),
    en: Cow::Borrowed(
        "A native plugin is someone else's program running on this machine. It has the same access as the server itself: every file its account can reach, and the network. Only install plugins from authors you trust.",
    ),
};

pub fn directory(server: &Path) -> Result<PathBuf, String> {
    if portable::marked(server).map_err(|e| e.to_string())? {
        return portable::plugins(server).map_err(|e| e.to_string());
    }
    match fs::read(server.join(LOCATION)) {
        Ok(bytes) => {
            let path: PathBuf =
                serde_json::from_slice(&bytes).map_err(|e| format!("读取插件目录设置失败：{e}"))?;
            if !path.is_absolute() {
                return Err("请选择绝对路径或恢复默认插件目录".into());
            }
            Ok(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            crate::host::default_plugins_directory(server)
        }
        Err(e) => Err(format!("读取插件目录设置失败：{e}")),
    }
}

#[cfg(any(feature = "desktop", test))]
pub fn save_directory(server: &Path, selected: Option<&Path>) -> Result<(), String> {
    let file = server.join(LOCATION);
    if let Some(path) = selected {
        if !path.is_absolute() || !path.is_dir() {
            return Err("请选择已存在的文件夹".into());
        }
        let stored = if portable::marked(server).map_err(|e| e.to_string())? {
            portable::relative_plugins(server, path).map_err(|e| e.to_string())?
        } else {
            path.to_owned()
        };
        let bytes = serde_json::to_vec(&stored).map_err(|e| format!("保存插件路径失败：{e}"))?;
        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, bytes).and_then(|()| fs::rename(tmp, file))
    } else {
        match fs::remove_file(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
    .map_err(|e| format!("保存插件目录设置失败：{e}"))
}

/// 插件从哪里来。 / Where a plugin came from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    /// `directory` 或 `archive`。 / `directory` or `archive`.
    kind: &'static str,
    path: String,
    /// zip 选中的目标三元组。 / The target triple chosen from a zip.
    target: Option<&'static str>,
}

/// 界面显示用的一个插件。 / One plugin as shown by the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginView {
    /// 相对 `plugins/` 的名字，删除用它。 / The name under `plugins/`, used to remove it.
    file: String,
    id: String,
    name: String,
    version: String,
    description: String,
    authors: Vec<String>,
    dependencies: Vec<PluginDependency>,
    abi: String,
    source: SourceView,
    /// `enabled`、`disabled`、`skipped` 或 `ready`（没运行时扫描到、启动时会装）。
    /// `enabled`, `disabled`, `skipped` or `ready` (scanned while stopped).
    state: &'static str,
    /// 跳过的原因分类，见 [`SkipReason`]。 / The skip category, see [`SkipReason`].
    reason: Option<&'static str>,
    /// 被跳过或被禁用的具体说明。 / Details of a skip or a disable.
    detail: Option<String>,
    facts: Option<PluginFacts>,
    targets: Vec<String>,
    commands: Vec<String>,
    permissions: Vec<String>,
    /// 登记的插件消息通道。 / Registered plugin message channels.
    channels: Vec<String>,
    /// 随插件的数据包 id。 / The bundled data pack id.
    datapack: Option<String>,
    /// 回调累计耗时的估算（纳秒），见 [`PluginInfo::callback_nanos`]。
    /// Estimated cumulative callback time, see [`PluginInfo::callback_nanos`].
    callback_nanos: u64,
    /// 回调次数，精确值。 / Number of callbacks, exact.
    callback_calls: u64,
    /// `run_async` 任务的耗时估算。 / Estimated `run_async` task time.
    async_nanos: u64,
    /// `run_async` 任务的次数。 / Number of `run_async` tasks.
    async_calls: u64,
    /// 回调返回错误的次数，插件没有因此停下。 / Callbacks that failed without stopping it.
    errors: u64,
    /// 最近一次出的错，没有时为空。 / The latest of those errors, or empty.
    last_error: String,
    ms_per_tick: f64,
    /// 登记了 `reload` 命令，改完配置不用重启。 / It has a `reload` command for its config.
    can_reload: bool,
    pending: Option<Pending>,
    pending_version: Option<String>,
}

/// 插件页一次拿到的全部内容。 / Everything the plugin page reads at once.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginsView {
    /// 服务器在运行：列表是装载的结果；否则是只读扫描。
    /// The server is running: the list is the load result; otherwise a read-only scan.
    running: bool,
    /// 这次运行能做开发重启。 / This run can do a dev restart.
    dev_restart: bool,
    directory: String,
    plugins: Vec<PluginView>,
    restart_needed: bool,
    /// 没装上的（自己关掉的不算）加上出错停用的。
    /// Those that did not load, not counting turned off ones, and those that stopped working.
    trouble: usize,
    strays: Vec<Stray>,
}

impl PluginsView {
    pub fn new(
        running: bool,
        dev_restart: bool,
        directory: &Path,
        plugins: Vec<Compared>,
        strays: Vec<Stray>,
        ms_per_tick: impl Fn(&str) -> f64,
    ) -> Self {
        Self {
            running,
            dev_restart,
            directory: directory.display().to_string(),
            restart_needed: plugins.iter().any(|plugin| plugin.pending.is_some()),
            trouble: plugins.iter().map(troubles).sum(),
            plugins: plugins
                .into_iter()
                .map(|plugin| {
                    let mut view = PluginView::from(plugin.info);
                    view.ms_per_tick = ms_per_tick(&view.id);
                    view.file = plugin.file;
                    view.pending = plugin.pending;
                    view.pending_version = plugin.next;
                    view
                })
                .collect(),
            strays,
        }
    }
}

/// 一个插件和住在它里面的组件一共有几个出了毛病，和 `/plugins` 数的一样。
/// How many of a plugin and the components living in it are in trouble, counted as `/plugins` does.
fn troubles(plugin: &Compared) -> usize {
    let wrong = match plugin.info.state {
        PluginState::Disabled { .. } => true,
        PluginState::Skipped { reason, .. } => reason != SkipReason::TurnedOff,
        PluginState::Enabled | PluginState::Ready => false,
    };
    // 马上要没了的不用再催。 / One about to go needs no attention.
    if plugin.pending == Some(Pending::Remove) {
        return 0;
    }
    usize::from(wrong) + plugin.info.stopped_components
}

/// 选好了、还没装的包，界面上的 `PluginDraft`。
/// A chosen package that is not installed yet; `PluginDraft` in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftView {
    token: String,
    id: String,
    name: String,
    version: String,
    authors: Vec<String>,
    description: String,
    targets: Vec<String>,
    bytes: u64,
    sha256: String,
    problem: Option<&'static str>,
    detail: Option<String>,
    facts: Option<PluginFacts>,
    installable: bool,
    replaces: Option<String>,
    downgrade: bool,
    missing: Vec<String>,
    trust: Text,
}

impl DraftView {
    pub fn new(token: String, draft: Draft) -> Self {
        Self {
            token,
            installable: draft.installable(),
            id: draft.id,
            name: draft.name,
            version: draft.version,
            authors: draft.authors,
            description: draft.description,
            targets: draft.targets,
            bytes: draft.bytes,
            sha256: draft.sha256,
            problem: draft.problem.map(reason_code),
            detail: draft.detail,
            facts: draft.facts,
            replaces: draft.replaces,
            downgrade: draft.downgrade,
            missing: draft.missing,
            trust: TRUST,
        }
    }
}

fn reason_code(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::Manifest => "manifest",
        SkipReason::DuplicateId => "duplicateId",
        SkipReason::Abi => "abi",
        SkipReason::MissingLibrary => "missingLibrary",
        SkipReason::Dependency => "dependency",
        SkipReason::Cycle => "cycle",
        SkipReason::LoadFailed => "loadFailed",
        SkipReason::TurnedOff => "turnedOff",
    }
}

impl From<PluginInfo> for PluginView {
    fn from(info: PluginInfo) -> Self {
        let file = info.file();
        let source = match &info.source {
            PluginSource::Directory { path } => SourceView {
                kind: "directory",
                path: path.display().to_string(),
                target: None,
            },
            PluginSource::Archive { path, target } => SourceView {
                kind: "archive",
                path: path.display().to_string(),
                target: Some(target),
            },
        };
        let (state, reason, detail) = match info.state {
            PluginState::Enabled => ("enabled", None, None),
            PluginState::Ready => ("ready", None, None),
            PluginState::Disabled { reason } => ("disabled", None, Some(reason)),
            PluginState::Skipped { reason, detail } => {
                ("skipped", Some(reason_code(reason)), Some(detail))
            }
        };
        Self {
            file,
            can_reload: info.commands.iter().any(|name| name == "reload"),
            id: info.id,
            name: info.name,
            version: info.version,
            description: info.description,
            authors: info.authors,
            dependencies: info.dependencies,
            abi: info.abi,
            source,
            state,
            reason,
            detail,
            facts: info.facts,
            targets: info.targets,
            commands: info.commands,
            permissions: info.permissions,
            channels: info.channels,
            datapack: info.datapack,
            callback_nanos: info.callback_nanos,
            callback_calls: info.callback_calls,
            async_nanos: info.async_nanos,
            async_calls: info.async_calls,
            errors: info.errors,
            last_error: info.last_error,
            ms_per_tick: 0.0,
            pending: None,
            pending_version: None,
        }
    }
}

/// 用系统的文件管理器打开目录，不存在就先建好。
/// Open a directory in the system file manager, creating it first.
#[cfg(feature = "desktop")]
pub fn open_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|error| format!("创建目录失败：{error}"))?;
    let program: &[&str] = if cfg!(windows) {
        &["explorer"]
    } else {
        SYSTEM_OPEN
    };
    open_with(program, path.as_os_str()).map_err(|error| format!("打不开目录：{error}"))
}

/// 用系统的缺省浏览器打开网址。只传写死的地址，不接收界面给的。
/// Open a web page in the default browser. Only for fixed addresses, never one from the UI.
#[cfg(feature = "desktop")]
pub fn open_url(url: &str) -> Result<(), String> {
    // explorer 对带 `#` 的网址不可靠，Windows 上走系统的协议处理。
    let program: &[&str] = if cfg!(windows) {
        &["rundll32", "url.dll,FileProtocolHandler"]
    } else {
        SYSTEM_OPEN
    };
    open_with(program, url.as_ref()).map_err(|error| format!("打不开浏览器：{error}"))
}

/// 打开文件所在的文件夹并选中它。 / Open the folder of a file with the file selected.
#[cfg(feature = "desktop")]
pub fn select_file(path: &Path) -> std::io::Result<()> {
    // 相对路径各家都不认。 / None of them takes a relative path.
    let path = std::path::absolute(path)?;
    #[cfg(target_os = "macos")]
    return open_with(&["open", "-R"], path.as_os_str());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer 自己拆命令行，引号只能包住路径，不能包住整个参数。
        // explorer splits the command line itself: only the path may be quoted, not the argument.
        let mut target = std::ffi::OsString::from("/select,\"");
        target.push(&path);
        target.push("\"");
        std::process::Command::new("explorer")
            .raw_arg(target)
            .spawn()
            .map(drop)
    }
    // 多数桌面的文件管理器认这个接口；没有的就只打开文件夹。
    // Most desktops' file managers answer this call; where none does, just open the folder.
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let shown = std::process::Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--reply-timeout=5000",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{}", file_uri(&path)))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if shown.is_ok_and(|status| status.success()) {
            return Ok(());
        }
        open_with(SYSTEM_OPEN, path.parent().unwrap_or(&path).as_os_str())
    }
}

/// `file://` 地址，字母数字和 `/-_.~` 之外的都转义：逗号在 `dbus-send` 里是分隔符。
/// A `file://` address with everything but letters, digits and `/-_.~` escaped, since a comma
/// separates items for `dbus-send`.
#[cfg(all(feature = "desktop", unix, any(test, not(target_os = "macos"))))]
fn file_uri(path: &Path) -> String {
    use std::{fmt::Write, os::unix::ffi::OsStrExt};
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(byte.into());
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri
}

#[cfg(feature = "desktop")]
const SYSTEM_OPEN: &[&str] = if cfg!(target_os = "macos") {
    &["open"]
} else {
    &["xdg-open"]
};

#[cfg(feature = "desktop")]
fn open_with(program: &[&str], target: &std::ffi::OsStr) -> std::io::Result<()> {
    let mut child = std::process::Command::new(program[0])
        .args(&program[1..])
        .arg(target)
        .spawn()?;
    // 打开的程序自己会退出，收一下它的退出状态，不留僵尸进程。
    // The opener exits on its own; reap it so no zombie is left.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn directory_override_and_reset_leave_plugins_alone() {
        let root = std::env::temp_dir().join(format!("bamboo-dir-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let custom = root.join("我的 plugins");
        fs::create_dir(&custom).unwrap();
        let default = crate::host::default_plugins_directory(&root).unwrap();
        assert_eq!(directory(&root).unwrap(), default);
        save_directory(&root, Some(&custom)).unwrap();
        assert!(save_directory(&root, Some(Path::new("relative"))).is_err());
        assert_eq!(directory(&root).unwrap(), custom);
        save_directory(&root, None).unwrap();
        assert_eq!(directory(&root).unwrap(), default);
        fs::remove_dir(custom).unwrap();
        fs::remove_dir(root).unwrap();
    }

    fn info(state: PluginState, source: PluginSource) -> PluginInfo {
        PluginInfo {
            id: "demo".into(),
            name: "Demo".into(),
            version: "1.2.0".into(),
            description: String::new(),
            authors: vec!["A".into()],
            dependencies: vec![PluginDependency {
                id: "common".into(),
                requirement: ">=1".into(),
                optional: true,
            }],
            abi: "1.1".into(),
            source,
            state,
            commands: vec!["demo".into()],
            permissions: vec!["demo.use".into()],
            channels: vec!["demo:sync".into()],
            datapack: Some("plugin/demo".into()),
            callback_nanos: 1_500,
            callback_calls: 3,
            errors: 0,
            last_error: String::new(),
            stopped_components: 0,
            async_nanos: 64_000,
            async_calls: 2,
            stats: String::new(),
            facts: None,
            targets: vec!["x86_64-unknown-linux-gnu".into()],
            digest: "a".into(),
        }
    }

    #[cfg(all(feature = "desktop", unix))]
    #[test]
    fn a_file_address_escapes_what_would_split_it() {
        let uri = file_uri(Path::new("/srv/我 a,b/x-1_2.zip"));
        assert_eq!(uri, "file:///srv/%E6%88%91%20a%2Cb/x-1_2.zip");
    }

    #[test]
    fn views_spell_states_and_reasons_for_the_page() {
        let dir = PathBuf::from("/srv/plugins/demo");
        let view = serde_json::to_value(PluginView::from(info(
            PluginState::Skipped {
                reason: SkipReason::MissingLibrary,
                detail: "missing library".into(),
            },
            PluginSource::Archive {
                path: dir.with_extension("zip"),
                target: "x86_64-unknown-linux-gnu",
            },
        )))
        .unwrap();
        assert_eq!(view["state"], "skipped");
        assert_eq!(view["reason"], "missingLibrary");
        assert_eq!(view["detail"], "missing library");
        assert_eq!(view["source"]["kind"], "archive");
        assert_eq!(view["source"]["target"], "x86_64-unknown-linux-gnu");
        assert_eq!(view["callbackNanos"], 1_500);
        assert_eq!(view["channels"][0], "demo:sync");
        assert_eq!(
            view["dependencies"][0],
            serde_json::json!({
                "id": "common", "requirement": ">=1", "optional": true
            })
        );
        assert_eq!(view["datapack"], "plugin/demo");
        assert_eq!(view["asyncNanos"], 64_000);
        assert_eq!(view["asyncCalls"], 2);

        let view = serde_json::to_value(PluginView::from(info(
            PluginState::Disabled {
                reason: "on_enable returned 1".into(),
            },
            PluginSource::Directory { path: dir },
        )))
        .unwrap();
        assert_eq!(view["state"], "disabled");
        assert!(view["reason"].is_null());
        assert_eq!(view["detail"], "on_enable returned 1");
        assert_eq!(view["source"]["kind"], "directory");
        assert!(view["source"]["target"].is_null());

        let all = serde_json::to_value(PluginsView::new(
            false,
            false,
            Path::new("/srv/plugins"),
            Vec::new(),
            Vec::new(),
            |_| 0.0,
        ))
        .unwrap();
        assert_eq!(all["running"], false);
        assert_eq!(all["devRestart"], false);
        assert_eq!(all["plugins"], serde_json::json!([]));
        assert_eq!(all["restartNeeded"], false);
        assert_eq!(all["trouble"], 0);
    }

    #[test]
    fn the_page_counts_trouble_and_knows_when_to_restart() {
        let skipped = |reason| PluginState::Skipped {
            reason,
            detail: String::new(),
        };
        let compared = |state, pending| Compared {
            info: info(
                state,
                PluginSource::Archive {
                    path: "/srv/plugins/demo-1.zip".into(),
                    target: "x86_64-unknown-linux-gnu",
                },
            ),
            pending,
            file: "demo.zip".into(),
            next: Some("1.3.0".into()),
        };
        let failed = PluginState::Disabled {
            reason: "on_command panicked".into(),
        };
        let view = |plugins| {
            let path = Path::new("/srv/plugins");
            let view = PluginsView::new(true, true, path, plugins, Vec::new(), |_| 1.5);
            serde_json::to_value(view).unwrap()
        };
        let all = view(vec![
            compared(PluginState::Enabled, Some(Pending::Update)),
            compared(skipped(SkipReason::TurnedOff), None),
            compared(skipped(SkipReason::Abi), None),
            compared(skipped(SkipReason::Abi), Some(Pending::Remove)),
            compared(failed.clone(), None),
        ]);
        assert_eq!(all["trouble"], 2);
        assert_eq!(all["restartNeeded"], true);
        let first = &all["plugins"][0];
        assert_eq!(first["file"], "demo.zip");
        assert_eq!(first["pending"], "update");
        assert_eq!(first["pendingVersion"], "1.3.0");
        assert_eq!(first["msPerTick"], 1.5);
        assert_eq!(first["canReload"], false);
        assert_eq!(view(vec![compared(failed, None)])["restartNeeded"], false);
        // 组件不单独列，停了也得数上。 / Components are not listed but count when they stop.
        let mut host = compared(PluginState::Enabled, None);
        host.info.stopped_components = 2;
        assert_eq!(view(vec![host])["trouble"], 2);
    }
}
