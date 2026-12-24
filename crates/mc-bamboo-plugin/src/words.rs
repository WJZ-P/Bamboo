//! 给服主看的话：插件为什么没装上、为什么停了、接下来怎么办，中英各一份。先说结果，再说怎么办。
//! 日志里给作者看的英文原文照旧，这里不重复。
//!
//! What the server owner reads: why a plugin did not load or stopped, and what to do about it, in
//! Chinese and English. The result comes first, the remedy second. The log keeps the original
//! detail for authors, which is not repeated here.
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use serde::Serialize;

use crate::{
    Plugin, abi,
    facts::PluginFacts,
    manifest::valid_id,
    report::{Entry, PluginInfo, PluginSource, PluginState, SkipReason, file_name},
};

/// 一句话的两种语言。 / One sentence in both languages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub zh: String,
    pub en: String,
}

impl Words {
    fn new(zh: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }

    /// 按客户端语言（`zh_cn`、`en_us`……）取一种。 / The one for a client language.
    pub fn for_language(&self, language: &str) -> &str {
        if language.starts_with("zh") || language.starts_with("lzh") {
            &self.zh
        } else {
            &self.en
        }
    }
}

/// 一个插件出了什么事、怎么办。 / What happened to a plugin and what to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub what: Words,
    pub remedy: Words,
}

impl Trouble {
    fn new(
        what: (impl Into<String>, impl Into<String>),
        remedy: (impl Into<String>, impl Into<String>),
    ) -> Self {
        Self {
            what: Words::new(what.0, what.1),
            remedy: Words::new(remedy.0, remedy.1),
        }
    }

    /// 连成一句。 / Both parts as one sentence.
    pub fn whole(&self) -> Words {
        Words::new(
            format!("{}。{}。", self.what.zh, self.remedy.zh),
            format!("{}. {}.", self.what.en, self.remedy.en),
        )
    }
}

/// `plugins/` 里不会被当成插件的东西。 / Something in `plugins/` that is not taken as a plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stray {
    pub file: String,
    pub why: StrayKind,
    /// 控制台和日志用的说法；界面照 `why` 自己拼。 / For the console and log; front ends word `why`.
    #[serde(skip)]
    pub trouble: Trouble,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StrayKind {
    /// Bukkit / Paper 的 `.jar`。
    Bukkit,
    /// 单独一个动态库，没有清单。 / A bare library without a manifest.
    Library,
    /// 插件在里面那一层文件夹里。 / The plugin is one folder further in.
    Folder,
    /// 组件（`.wasm`），该放进 `wasm_host` 的文件夹。 / A component, which belongs to `wasm_host`.
    Component,
}

/// 一个插件现在怎样。 / How one plugin is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// 在跑。 / Running.
    Running,
    /// 装上了，出错停用。 / Loaded and stopped by an error.
    Stopped,
    /// 没装上。 / Not loaded.
    NotLoaded,
    /// 服主自己关掉的，不是毛病。 / Turned off by the owner, which is no fault.
    TurnedOff,
}

/// `/plugins` 给管理员的一行。 / One row of `/plugins` for administrators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub standing: Standing,
    /// id 和版本；读不出清单的是文件名。 / Id and version, or the file name without a manifest.
    pub name: String,
    /// 在跑的没有。 / None while running.
    pub trouble: Option<Trouble>,
    /// 回调返回错误的次数和最近一次；插件没停。 / Errors that did not stop it, and the latest.
    pub errors: u64,
    pub last_error: String,
}

/// 三元组写成服主认得的名字。 / A target triple as owners know it.
fn platform(target: &str) -> String {
    let (cpu, rest) = target.split_once('-').unwrap_or((target, ""));
    let system = match rest {
        r if r.contains("windows") && r.contains("gnu") => "Windows (GNU)",
        r if r.contains("windows") => "Windows",
        r if r.contains("darwin") => "macOS",
        r if r.contains("linux") && r.contains("musl") => "Linux (musl)",
        r if r.contains("linux") => "Linux",
        _ => return target.to_owned(),
    };
    let cpu = match cpu {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{system} {cpu}")
}

/// 压缩包里的文件名；打不开就没有。 / File names in a zip, or none when it cannot be opened.
fn names_in(path: &Path) -> Option<Vec<String>> {
    let zip = zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(path).ok()?)).ok()?;
    Some(zip.file_names().map(str::to_owned).collect())
}

const ASK_AUTHOR: (&str, &str) = (
    "这是插件包自己的问题，请让作者修好重发",
    "The package itself is at fault, so ask its author for a fixed one",
);

fn manifest(info: &PluginInfo, detail: &str) -> Trouble {
    let archive = matches!(info.source, PluginSource::Archive { .. });
    // 读出了清单还怪它，就是名字的事：id 不合规矩，或者文件夹和它不一样。zip 叫什么都行。
    // A manifest that was read fails on a name only: the id itself, or a folder unlike it. A zip may
    // have any name.
    if !info.version.is_empty() {
        let id = &info.id;
        if !valid_id(id) {
            return Trouble::new(
                (
                    format!("插件的 id（{id}）不合规矩，只能用小写字母、数字和下划线"),
                    format!(
                        "The id of the plugin ({id}) may only use lowercase letters, digits and underscores"
                    ),
                ),
                ASK_AUTHOR,
            );
        }
        return Trouble::new(
            (
                format!("文件夹的名字和插件的 id（{id}）不一样"),
                format!("The folder is not named after the id of the plugin ({id})"),
            ),
            (
                format!("把文件夹改名成 {id}，再重启"),
                format!("Rename the folder to {id} and restart"),
            ),
        );
    }
    if archive {
        let Some(names) = names_in(info.source.path()) else {
            return Trouble::new(
                (
                    "这个文件不是压缩包，或者没下载完",
                    "This file is not a zip, or its download was cut short",
                ),
                (
                    "重新下载一次，再放进来重启",
                    "Download it again, put it back and restart",
                ),
            );
        };
        if !names.iter().any(|name| name == "plugin.toml") {
            let ends = |end: &str| names.iter().any(|name| name.ends_with(end));
            return if ends("/plugin.toml") {
                Trouble::new(
                    (
                        "压缩包里多包了一层文件夹，plugin.toml 不在最外层",
                        "Everything in the zip sits inside one extra folder, so plugin.toml is not at the top",
                    ),
                    (
                        "解开它，进到有 plugin.toml 的那一层，把里面的东西重新压成 zip",
                        "Unpack it, go to the folder holding plugin.toml and zip its contents again",
                    ),
                )
            } else if ends(".zip") {
                Trouble::new(
                    (
                        "这是几个插件的合集，不是一个插件",
                        "This is a bundle of several plugins, not one plugin",
                    ),
                    (
                        "解开它，把里面要用的 zip 放进 plugins/，再重启",
                        "Unpack it, put the zips you want into plugins/ and restart",
                    ),
                )
            } else {
                Trouble::new(
                    (
                        "这个压缩包不是 Bamboo 插件：里面没有 plugin.toml",
                        "This zip is not a Bamboo plugin: it has no plugin.toml",
                    ),
                    (
                        "确认下载的是给 Bamboo 做的插件，不是源码包",
                        "Make sure you downloaded a plugin made for Bamboo and not its source code",
                    ),
                )
            };
        }
    }
    let (line, key) = match PluginFacts::manifest(detail) {
        PluginFacts::Manifest { line, key } => (line, key),
        _ => (None, None),
    };
    let what = match (line, key.as_deref()) {
        (Some(line), Some("version")) => (
            format!("plugin.toml 第 {line} 行：version 要写成三段，例如 \"1.0.0\""),
            format!("plugin.toml line {line}: version needs three parts, such as \"1.0.0\""),
        ),
        (Some(line), Some(key)) => (
            format!("plugin.toml 第 {line} 行的 {key} 写错了"),
            format!("plugin.toml line {line}: {key} is not valid"),
        ),
        (Some(line), None) => (
            format!("plugin.toml 第 {line} 行写错了"),
            format!("plugin.toml line {line} is not valid"),
        ),
        (None, Some(key)) => (
            format!("plugin.toml 里少了 {key}"),
            format!("plugin.toml has no {key}"),
        ),
        (None, None) => (
            "plugin.toml 读不了".to_owned(),
            "plugin.toml cannot be read".to_owned(),
        ),
    };
    if archive {
        Trouble::new(what, ASK_AUTHOR)
    } else {
        Trouble::new(what, ("改好再重启", "Correct it and restart"))
    }
}

fn duplicate(info: &PluginInfo, all: &[PluginInfo]) -> Trouble {
    let file = |info: &PluginInfo| file_name(info.source.path());
    let same: Vec<_> = all
        .iter()
        .filter(|other| other.id == info.id && other.source != info.source)
        .collect();
    let used = same
        .iter()
        .find(|other| other.state.skipped() != Some(SkipReason::DuplicateId));
    if let Some(used) = used {
        // 选中的那份可能关着，或者自己装不上：这份照样轮不到。
        // The one chosen may be off or fail by itself; this one has no turn either way.
        if !matches!(used.state, PluginState::Enabled | PluginState::Ready) {
            return Trouble::new(
                (
                    format!(
                        "有版本更高的一份：{}（{}），这份不用",
                        file(used),
                        used.version
                    ),
                    format!(
                        "A newer copy goes before this one: {} ({})",
                        file(used),
                        used.version
                    ),
                ),
                ("这一份可以删掉", "This one can be deleted"),
            );
        }
        return Trouble::new(
            (
                format!("已经用了另一份：{}（{}）", file(used), used.version),
                format!("Another copy is in use: {} ({})", file(used), used.version),
            ),
            ("这一份可以删掉", "This one can be deleted"),
        );
    }
    let names: Vec<_> = same.into_iter().map(file).collect();
    let names = names.join(", ");
    Trouble::new(
        (
            format!("同一个插件放了不止一份，分不清用哪份，都没装。另外的是：{names}"),
            format!(
                "There is more than one copy of this plugin and none was loaded. Also there: {names}"
            ),
        ),
        (
            "只留一份，把旧的移出 plugins/，再重启",
            "Keep one, move the older ones out of plugins/ and restart",
        ),
    )
}

fn version(info: &PluginInfo, detail: &str) -> Trouble {
    let host = format!("{}.{}", abi::ABI_MAJOR, abi::ABI_MINOR);
    // 描述符的报错带着小版本，清单只有主版本。 / A descriptor names a minor version, a manifest does not.
    let needs = detail
        .strip_prefix("plugin ABI ")
        .and_then(|rest| rest.split(' ').next());
    let newer = match needs {
        Some(needs) => {
            let major = needs.split('.').next().and_then(|major| major.parse().ok());
            major.is_none_or(|major: u16| major >= abi::ABI_MAJOR)
        }
        None => info.abi.parse::<u16>().is_ok_and(|v| v > abi::ABI_MAJOR),
    };
    let needs = needs.map_or_else(|| format!("{}.x", info.abi), str::to_owned);
    let what = (
        format!("它要的插件接口是 {needs}，这个服务端是 {host}"),
        format!("It needs plugin interface {needs}, this server has {host}"),
    );
    if newer {
        Trouble::new(
            what,
            (
                "升级服务端，或者换一个旧一点的插件版本",
                "Update the server, or use an older version of the plugin",
            ),
        )
    } else {
        Trouble::new(
            what,
            (
                "插件太旧了，请找作者要新版",
                "The plugin is too old, so ask its author for a newer version",
            ),
        )
    }
}

fn missing_library(info: &PluginInfo) -> Trouble {
    let here = platform(crate::TARGET);
    let has: Vec<_> = info.targets.iter().map(|t| platform(t)).collect();
    let what = if has.is_empty() {
        (
            format!("里面没有给这台机器（{here}）的程序"),
            format!("It has no program for this machine ({here})"),
        )
    } else {
        (
            format!("它不支持这台机器：有 {}，没有 {here}", has.join("、")),
            format!(
                "It does not support this machine: it has {}, not {here}",
                has.join(", ")
            ),
        )
    };
    Trouble::new(
        what,
        (
            format!("请作者加上 {here}，或者用源码自己编一份"),
            format!("Ask its author to add {here}, or build it from source"),
        ),
    )
}

fn dependency(info: &PluginInfo, all: &[PluginInfo]) -> Trouble {
    let mut what = (Vec::new(), Vec::new());
    let (mut absent, mut old, mut broken) = (Vec::new(), Vec::new(), Vec::new());
    let mut off = Vec::new();
    for need in info.dependencies.iter().filter(|need| !need.optional) {
        let (id, requirement) = (&need.id, &need.requirement);
        let working =
            |info: &&PluginInfo| matches!(info.state, PluginState::Enabled | PluginState::Ready);
        // 同一个 id 有几份时，看在用的那份。 / Of several with one id, the one in use counts.
        let found = || all.iter().filter(|other| other.id == *id);
        let Some(there) = found().find(working).or_else(|| found().next()) else {
            what.0.push(format!("缺前置插件 {id}（要 {requirement}）"));
            what.1
                .push(format!("It needs the plugin {id} ({requirement})"));
            absent.push(id.as_str());
            continue;
        };
        let version = there.version.parse::<semver::Version>().ok();
        let wanted = requirement.parse::<semver::VersionReq>().ok();
        let fits = version
            .zip(wanted)
            .is_none_or(|(version, wanted)| wanted.matches(&version));
        if !fits {
            let has = &there.version;
            what.0
                .push(format!("前置插件 {id} 是 {has}，要 {requirement}"));
            what.1
                .push(format!("{id} is version {has}, it needs {requirement}"));
            old.push(id.as_str());
        } else if there.state.skipped() == Some(SkipReason::TurnedOff) {
            what.0.push(format!("前置插件 {id} 关着"));
            what.1.push(format!("{id}, which it needs, is turned off"));
            off.push(id.as_str());
        } else if !working(&there) {
            what.0.push(format!("前置插件 {id} 自己没装上"));
            what.1.push(format!("{id}, which it needs, did not load"));
            broken.push(id.as_str());
        }
    }
    if what.0.is_empty() {
        what.0.push("它要的前置插件没装上".to_owned());
        what.1.push("A plugin it needs did not load".to_owned());
    }
    let mut remedy = (Vec::new(), Vec::new());
    if !absent.is_empty() {
        remedy
            .0
            .push(format!("把 {} 也放进 plugins/", absent.join("、")));
        remedy
            .1
            .push(format!("put {} into plugins/ too", absent.join(", ")));
    }
    if !old.is_empty() {
        remedy
            .0
            .push(format!("把 {} 换成合适的版本", old.join("、")));
        remedy
            .1
            .push(format!("install a fitting version of {}", old.join(", ")));
    }
    if !off.is_empty() {
        let marks: Vec<_> = off.iter().map(|id| format!("plugins/{id}.off")).collect();
        remedy.0.push(format!(
            "打开 {}（删掉 {}）",
            off.join("、"),
            marks.join("、")
        ));
        remedy.1.push(format!(
            "turn {} on by deleting {}",
            off.join(", "),
            marks.join(", ")
        ));
    }
    if !broken.is_empty() || remedy.0.is_empty() {
        remedy.0.push("先解决前置插件的问题".to_owned());
        remedy.1.push("fix the plugin it needs first".to_owned());
    }
    let mut english = remedy.1.join(", ");
    english[..1].make_ascii_uppercase();
    Trouble::new(
        (what.0.join("；"), what.1.join("; ")),
        (
            format!("{}，再重启", remedy.0.join("，")),
            format!("{english} and restart"),
        ),
    )
}

fn failed(info: &PluginInfo, detail: &str) -> Trouble {
    let id = &info.id;
    if let Some(status) = detail.strip_prefix("on_load returned ") {
        return if status == "PANICKED" {
            Trouble::new(
                ("它一启动就崩溃了", "It crashed while starting"),
                (
                    "把 logs/latest.log 发给作者",
                    "Send its author logs/latest.log",
                ),
            )
        } else {
            Trouble::new(
                (
                    format!("它没能启动（{status}），多半是配置写错了"),
                    format!("It could not start ({status}), most likely because of its settings"),
                ),
                (
                    format!(
                        "看日志里 plugin::{id} 开头的那几行，改好 plugins/{id}/ 里的配置再重启"
                    ),
                    format!(
                        "Read the log lines starting with plugin::{id}, correct its files in plugins/{id}/ and restart"
                    ),
                ),
            )
        };
    }
    // glibc 的装载器写的是「version `GLIBC_2.39' not found」。
    // The glibc loader writes "version `GLIBC_2.39' not found".
    if let Some((_, rest)) = detail.split_once("version `GLIBC_") {
        let needs = rest.split('\'').next().unwrap_or_default();
        return Trouble::new(
            (
                format!("它要 glibc {needs}，这个系统的比它旧"),
                format!("It needs glibc {needs} and this system has an older one"),
            ),
            (
                "请作者在 Ubuntu 22.04 上重新编译，或者把系统升级到更新的版本",
                "Ask its author to build it on Ubuntu 22.04, or update this system",
            ),
        );
    }
    if detail.contains("bamboo_plugin_v1") || detail.contains("GetProcAddress") {
        return Trouble::new(
            (
                "里面的程序不是 Bamboo 插件：找不到入口 bamboo_plugin_v1",
                "The program inside is not a Bamboo plugin: it has no entry bamboo_plugin_v1",
            ),
            ASK_AUTHOR,
        );
    }
    Trouble::new(
        ("系统打不开它的程序", "The system cannot open its program"),
        (
            format!(
                "它多半不是给 {} 编的，或者缺别的动态库；把日志里 {id} 那一行发给作者",
                platform(crate::TARGET)
            ),
            format!(
                "It was most likely not built for {} or lacks another library; send its author the log line about {id}",
                platform(crate::TARGET)
            ),
        ),
    )
}

/// 服主自己关掉的，或者说了要删却没删成的。
/// Turned off by the owner, or marked for removal without that having worked.
fn turned_off(info: &PluginInfo, detail: &str) -> Trouble {
    let id = &info.id;
    if detail.ends_with(".off") {
        return Trouble::new(
            ("你把它关掉了", "You turned it off"),
            (
                format!("想再用就删掉 plugins/{id}.off，再重启"),
                format!("To use it again, delete plugins/{id}.off and restart"),
            ),
        );
    }
    Trouble::new(
        (
            "说好要删掉它，但是没删成，所以没有装",
            "It was to be removed, which did not work, so it was not loaded",
        ),
        (
            format!("看看 plugins/ 里的文件能不能删，再重启；不想删了就去掉 plugins/{id}.remove"),
            format!(
                "Check that the files in plugins/ can be deleted and restart, or delete plugins/{id}.remove to keep it"
            ),
        ),
    )
}

/// 回调的名字说成在做什么；事件用它自己的名字。
/// What a callback was doing in plain words; events keep their names.
fn doing(callback: &str) -> (String, String) {
    let (zh, en) = match callback {
        "command" => ("执行命令", "running a command"),
        "suggestion" => ("补全命令", "completing a command"),
        "task" | "async task" => ("执行自己排的任务", "running a task of its own"),
        "on_enable" => ("启用", "starting to work"),
        "on_disable" => ("收尾", "shutting down"),
        "permission" => ("检查权限", "checking a permission"),
        event => {
            return (format!("处理 {event} "), format!("handling {event}"));
        }
    };
    (zh.to_owned(), en.to_owned())
}

fn stopped(id: &str, reason: &str) -> Trouble {
    let send = (
        "它的命令和保护现在都不起作用。重启会再试一次；还是这样就把 logs/latest.log 发给作者",
        "Its commands and protections do nothing now. A restart tries again; if it happens again, send its author logs/latest.log",
    );
    if let Some(callback) = reason.strip_suffix(" panicked") {
        let (zh, en) = doing(callback);
        return Trouble::new(
            (
                format!("它在{zh}时崩溃，已经停用"),
                format!("It crashed while {en} and was turned off"),
            ),
            send,
        );
    }
    if let Some(callback) = reason.strip_prefix("the component stopped in ") {
        let (zh, en) = doing(callback);
        return Trouble::new(
            (
                format!("这个组件在{zh}时出错或者超时，已经停用"),
                format!("This component failed or ran too long while {en} and was turned off"),
            ),
            (
                format!("它的命令和保护现在都不起作用。重启会再试一次；原因在日志里 {id} 那几行"),
                format!(
                    "Its commands and protections do nothing now. A restart tries again; the log lines about {id} say why"
                ),
            ),
        );
    }
    Trouble::new(
        (
            "没能启用，已经停用",
            "It could not start working and was turned off",
        ),
        (
            format!("看日志里 plugin::{id} 开头的那几行，多半是配置写错了；改好再重启"),
            format!(
                "Read the log lines starting with plugin::{id}, most likely its settings are wrong; correct them and restart"
            ),
        ),
    )
}

/// `info` 没装上或停用的原因；`all` 是同一次发现的全部插件，缺前置、重复要对着看。会读插件包，
/// 不要在世界线程上调。
/// Why `info` did not load or stopped. `all` holds every plugin of the same discovery, needed for
/// dependencies and duplicates. Reads the package, so keep it off the world thread.
pub fn trouble(info: &PluginInfo, all: &[PluginInfo]) -> Option<Trouble> {
    Some(match &info.state {
        PluginState::Enabled | PluginState::Ready => return None,
        PluginState::Disabled { reason } => stopped(&info.id, reason),
        PluginState::Skipped { reason, detail } => match reason {
            SkipReason::Manifest => manifest(info, detail),
            SkipReason::DuplicateId => duplicate(info, all),
            SkipReason::Abi => version(info, detail),
            SkipReason::MissingLibrary => missing_library(info),
            SkipReason::Dependency => dependency(info, all),
            SkipReason::Cycle => Trouble::new(
                (
                    "它和别的插件互相要求对方先装，绕成了一圈",
                    "It and other plugins each need another one of them first",
                ),
                ASK_AUTHOR,
            ),
            SkipReason::LoadFailed => failed(info, detail),
            SkipReason::TurnedOff => turned_off(info, detail),
        },
    })
}

fn has_manifest(dir: &Path) -> bool {
    dir.join("plugin.toml").is_file()
}

/// `plugins/` 里放错的东西；只列名字，不打开文件。
/// Things that do not belong in `plugins/`; only names are read, no file is opened.
pub fn strays(plugins: &Path) -> Vec<Stray> {
    let mut strays: Vec<_> = fs::read_dir(plugins)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let file = file_name(&path);
            let (why, trouble) = stray(&path, &file)?;
            Some(Stray { file, why, trouble })
        })
        .collect();
    strays.sort_by(|a, b| a.file.cmp(&b.file));
    // 放错一整个 Paper 服的 plugins 时别刷屏。 / Do not flood the log with a whole Paper folder.
    strays.truncate(20);
    strays
}

fn stray(path: &Path, file: &str) -> Option<(StrayKind, Trouble)> {
    if path.is_dir() {
        let inner = || {
            fs::read_dir(path)
                .ok()?
                .flatten()
                .take(64)
                .find(|e| has_manifest(&e.path()))
        };
        return (!file.starts_with('.') && !has_manifest(path))
            .then(inner)
            .flatten()
            .map(|inner| {
                let inner = inner.file_name().to_string_lossy().into_owned();
                let trouble = Trouble::new(
                    (
                        "插件在更里面一层文件夹里，没有装",
                        "The plugin is one folder further in and was not loaded",
                    ),
                    (
                        format!("把里面的 {inner} 文件夹直接放进 plugins/，再重启"),
                        format!("Move the folder {inner} straight into plugins/ and restart"),
                    ),
                );
                (StrayKind::Folder, trouble)
            });
    }
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "jar" => (
                StrayKind::Bukkit,
                Trouble::new(
                    (
                        "这是 Bukkit / Paper 的插件，Bamboo 装不了",
                        "This is a Bukkit / Paper plugin, which Bamboo cannot run",
                    ),
                    (
                        "找一个给 Bamboo 做的同类插件，把它移走",
                        "Look for a similar plugin made for Bamboo and move this one away",
                    ),
                ),
            ),
            "so" | "dll" | "dylib" => (
                StrayKind::Library,
                Trouble::new(
                    (
                        "只有插件的程序，缺 plugin.toml，没有装",
                        "This is only the program of a plugin, without plugin.toml, and was not loaded",
                    ),
                    (
                        "放进来的应该是作者发布的 zip",
                        "Use the zip its author publishes instead",
                    ),
                ),
            ),
            "wasm" => (
                StrayKind::Component,
                Trouble::new(
                    (
                        "组件插件不直接放在 plugins/ 里，没有装",
                        "Component plugins do not go straight into plugins/, so it was not loaded",
                    ),
                    (
                        "先装 wasm_host.zip，再把这个文件放进 plugins/wasm_host/plugins/，重启",
                        "Install wasm_host.zip, put this file into plugins/wasm_host/plugins/ and restart",
                    ),
                ),
            ),
            _ => return None,
        },
    )
}

/// 装载时想好的话。读包的活只在那时做一次，之后谁来问都不碰盘。
/// The words worked out while loading. Packages are read once then, and never when asked later.
#[derive(Default)]
pub(crate) struct Told {
    troubles: Box<[Option<Trouble>]>,
    strays: Box<[Stray]>,
}

impl Told {
    pub fn new(entries: &[Entry], strays: Vec<Stray>) -> Self {
        let all: Vec<_> = entries.iter().map(|entry| entry.info.clone()).collect();
        Self {
            troubles: all.iter().map(|info| trouble(info, &all)).collect(),
            strays: strays.into(),
        }
    }
}

fn live_row(plugin: &Plugin, version: &str) -> Row {
    let trouble = plugin
        .disabled()
        .then(|| stopped(plugin.id(), &plugin.failure().unwrap_or_default()));
    let name = if version.is_empty() {
        plugin.id().to_owned()
    } else {
        format!("{} {version}", plugin.id())
    };
    Row {
        standing: match trouble {
            Some(_) => Standing::Stopped,
            None => Standing::Running,
        },
        name,
        trouble,
        errors: plugin.errors(),
        last_error: plugin.last_error(),
    }
}

/// 静态登记的没有报告，只有活着的这些。 / Static registration has no report, only live plugins.
pub(crate) fn live_rows(plugins: &[std::sync::Arc<Plugin>]) -> Vec<Row> {
    plugins.iter().map(|plugin| live_row(plugin, "")).collect()
}

pub(crate) fn rows(entries: &[Entry], told: &Told) -> Vec<Row> {
    let mut rows = Vec::new();
    for (entry, trouble) in entries.iter().zip(&told.troubles) {
        let info = &entry.info;
        if let Some(plugin) = &entry.live {
            rows.push(live_row(plugin, &info.version));
            rows.extend(entry.components.iter().map(|guest| live_row(guest, "")));
            continue;
        }
        let name = if info.version.is_empty() {
            file_name(info.source.path())
        } else {
            format!("{} {}", info.id, info.version)
        };
        rows.push(Row {
            standing: match info.state.skipped() {
                Some(SkipReason::TurnedOff) => Standing::TurnedOff,
                _ => Standing::NotLoaded,
            },
            name,
            trouble: trouble.clone(),
            errors: 0,
            last_error: String::new(),
        });
    }
    rows
}

pub(crate) fn told_strays(told: &Told) -> &[Stray] {
    &told.strays
}

/// 汇总成一句；全好时第二项为假。服主自己关掉的单独提一句，不算没装上。
/// One line for all; the flag is false when all is well. Those the owner turned off are mentioned
/// apart and are not failures.
pub fn summary(rows: &[Row]) -> (Words, bool) {
    let (off, rows): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|row| row.standing == Standing::TurnedOff);
    let names = |rows: &[&Row], between: &str| {
        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        names.join(between)
    };
    let mut resting = (String::new(), String::new());
    if !off.is_empty() {
        resting.0 = format!("关着 {} 个：{}", off.len(), names(&off, "、"));
        resting.1 = format!("{} turned off: {}", off.len(), names(&off, ", "));
        if rows.is_empty() {
            let words = Words::new(
                format!("插件：{}", resting.0),
                format!("Plugins: {}", resting.1),
            );
            return (words, false);
        }
        resting = (format!("。另外{}", resting.0), format!(". {}", resting.1));
    }
    let bad: Vec<_> = rows
        .iter()
        .filter(|row| row.standing != Standing::Running)
        .collect();
    if bad.is_empty() {
        let words = Words::new(
            format!(
                "插件：{} 个都装上了：{}{}",
                rows.len(),
                names(&rows, "、"),
                resting.0
            ),
            format!(
                "Plugins: all {} loaded: {}{}",
                rows.len(),
                names(&rows, ", "),
                resting.1
            ),
        );
        return (words, false);
    }
    let list = |english: bool| {
        let one = |row: &&&Row| {
            let what = row.trouble.as_ref().map(|trouble| &trouble.what);
            match (what, english) {
                (Some(what), false) => format!("{}（{}）", row.name, what.zh),
                (Some(what), true) => format!("{} ({})", row.name, what.en),
                (None, _) => row.name.clone(),
            }
        };
        let list: Vec<_> = bad.iter().map(one).collect();
        list.join(if english { "; " } else { "；" })
    };
    let words = Words::new(
        format!(
            "插件：{} 个里有 {} 个没装上：{}{}。在控制台输入 plugins 看怎么办",
            rows.len(),
            bad.len(),
            list(false),
            resting.0
        ),
        format!(
            "Plugins: {} of {} did not load: {}{}. Type plugins in the console to see what to do",
            bad.len(),
            rows.len(),
            list(true),
            resting.1
        ),
    );
    (words, true)
}

/// 全进程停用过几次。每刻只读这一个数，变了才去找是谁。
/// Plugins stopped in this process. A tick reads only this and looks for who when it moved.
static STOPS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn note_stop() {
    STOPS.fetch_add(1, Ordering::Release);
}

/// 哪些停用已经告诉过管理员。 / Which stopped plugins administrators have been told about.
pub(crate) struct News {
    seen: AtomicUsize,
    told: Box<[AtomicBool]>,
}

impl News {
    pub fn new(plugins: usize) -> Self {
        Self {
            seen: AtomicUsize::new(0),
            told: (0..plugins).map(|_| AtomicBool::new(false)).collect(),
        }
    }

    pub fn take(&self, plugins: &[std::sync::Arc<Plugin>]) -> Vec<(String, Trouble)> {
        let stops = STOPS.load(Ordering::Acquire);
        if stops == self.seen.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.seen.store(stops, Ordering::Relaxed);
        plugins
            .iter()
            .zip(&self.told)
            .filter(|(plugin, told)| plugin.disabled() && !told.swap(true, Ordering::Relaxed))
            .map(|(plugin, _)| {
                let reason = plugin.failure().unwrap_or_default();
                (plugin.id().to_owned(), stopped(plugin.id(), &reason))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
