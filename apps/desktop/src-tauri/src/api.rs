//! 界面能调用的全部接口。桌面窗口和网页面板收到的是同一种请求，加接口只改这里。
//!
//! 这里不放业务逻辑，只把请求转给对应的模块。错误统一是给用户看的字符串。
//!
//! Every request the UI can make. The desktop window and the web panel take the same ones, so
//! adding a request only changes this file. No logic lives here: requests go to the module that
//! handles them, and errors are text for the user.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    controller::ServerController,
    host::AppHandle,
    log_bridge::LogHub,
    metrics::MetricsHub,
    settings::{self, ServerSettings},
};

/// 一个请求：`{ "method": 名字, "args": { 参数 } }`，没有参数时省略 `args`。
/// One request, `{ "method": name, "args": { ... } }`, without `args` when it takes none.
#[derive(Deserialize)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    tag = "method",
    content = "args"
)]
pub enum Request {
    GetSnapshot,
    RecentLogs,
    /// 最近 60 秒的性能采样，打开界面时用它把曲线补齐。
    /// The last 60 seconds of samples, to fill the charts when the UI opens.
    RecentMetrics,
    /// 插件列表：运行时是装载结果，没运行时只读扫描插件目录。
    /// The loaded plugins, or a read-only scan of the plugin directory while stopped.
    ListPlugins,
    ListBackups,
    CreateBackup {
        world: String,
    },
    VerifyBackup {
        name: String,
    },
    RestoreBackup {
        name: String,
        world: String,
    },
    /// 管理名单，给了 `change` 就先改这一条。 / The admin lists, after applying `change`.
    Rosters {
        change: Option<mc_bamboo_server::RosterChange>,
    },
    /// 写坏的配置文件的名字，没坏时是空的。 / The names of damaged settings files.
    DamagedSettings,
    /// 坏的配置文件改名留底，写出默认的，返回留底的文件名。
    /// Keep the damaged settings files, write defaults and return the kept names.
    ResetSettings,
    LoadSettings,
    /// 只读地看一眼配置文件现在的内容，设置页用它跟上命令改过的项。
    /// Read the settings files as they are, so the settings page follows changes by commands.
    CurrentSettings,
    /// 出厂设置：显示每一项的默认值，也用来恢复默认。
    /// The factory settings, shown as each default and used to restore them.
    DefaultSettings,
    SaveSettings {
        settings: Box<ServerSettings>,
        expected: Box<ServerSettings>,
    },
    StartServer {
        settings: Box<ServerSettings>,
    },
    StopServer,
    /// 停服存盘后按给定设置重新开服。 / Stop, save, and start again with these settings.
    RestartServer {
        settings: Box<ServerSettings>,
    },
    /// 把一行命令交给服务器控制台执行，权限和命令行版的终端一样；输出走日志。
    /// Run one console line with the terminal's permissions; its output goes to the log.
    SendCommand {
        command: String,
    },
    /// 插件开发重启（存状态、重启、恢复），和控制台的 `plugins dev-restart` 同一条路。
    /// Restart for plugin development, the same path as `plugins dev-restart`.
    DevRestart,
}

/// 能不能和别的请求同时做。网页面板可能开着好几个标签页，按这个排队。
/// Whether a request can run beside others. The web panel may have several tabs open and queues
/// by this.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "panel"), allow(dead_code))]
pub enum Access {
    /// 只读，随时可以。 / Reads only, at any time.
    Read,
    /// 会改东西，排队一个个来。 / Changes something, one at a time.
    Change,
    /// 要很久。前面有别的事就直接告诉用户，不排队：等轮到时提要求的那一页可能早关了。
    /// Takes long. Refused rather than queued behind another job: the page that asked may be
    /// gone by its turn.
    Long,
}

impl Request {
    #[cfg_attr(not(feature = "panel"), allow(dead_code))]
    pub fn access(&self) -> Access {
        match self {
            Self::GetSnapshot
            | Self::RecentLogs
            | Self::RecentMetrics
            | Self::ListPlugins
            | Self::ListBackups
            | Self::VerifyBackup { .. }
            | Self::Rosters { .. }
            | Self::DamagedSettings
            | Self::CurrentSettings
            | Self::DefaultSettings => Access::Read,
            Self::LoadSettings
            | Self::ResetSettings
            | Self::SaveSettings { .. }
            | Self::StopServer
            | Self::SendCommand { .. }
            | Self::DevRestart => Access::Change,
            Self::CreateBackup { .. }
            | Self::RestoreBackup { .. }
            | Self::StartServer { .. }
            | Self::RestartServer { .. } => Access::Long,
        }
    }
}

/// 处理请求要用到的东西，两种宿主各自持有。 / What requests work on, owned by either host.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub host: &'a AppHandle,
    pub server: &'a ServerController,
    pub logs: &'a LogHub,
    pub metrics: &'a MetricsHub,
}

pub async fn run(context: Context<'_>, request: Request) -> Result<Value, String> {
    let Context {
        host,
        server,
        logs,
        metrics,
    } = context;
    use Request::*;
    Ok(match request {
        GetSnapshot => json!(server.snapshot().await),
        RecentLogs => json!(logs.recent()),
        RecentMetrics => json!(metrics.recent()),
        ListPlugins => json!(server.plugins(host).await?),
        ListBackups => json!(server.list_backups(host).await?),
        CreateBackup { world } => json!(server.create_backup(host, world).await?),
        VerifyBackup { name } => json!(server.verify_backup(host, name).await?),
        RestoreBackup { name, world } => json!(server.restore_backup(host, name, world).await?),
        Rosters { change } => server.rosters(host, change).await?,
        DamagedSettings => json!(settings::damaged(host)?),
        ResetSettings => json!(server.reset_settings(host).await?),
        LoadSettings => json!(settings::load(host)?),
        CurrentSettings => json!(settings::current(host)?),
        DefaultSettings => json!(settings::defaults(host)?),
        SaveSettings { settings, expected } => json!(settings::save(host, &settings, &expected)?),
        StartServer { settings } => json!(server.start(host, &settings).await?),
        StopServer => json!(server.stop(host).await),
        RestartServer { settings } => json!(server.restart(host, &settings).await?),
        SendCommand { command } => {
            server.send_command(&command).await?;
            Value::Null
        }
        DevRestart => {
            server.dev_restart().await?;
            Value::Null
        }
    })
}
