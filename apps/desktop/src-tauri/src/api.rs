//! 界面能调用的全部接口。桌面窗口和网页面板收到的是同一种请求，界面那一侧的类型在
//! `apps/desktop/src/api/`，按题目分的文件两边一一对应。
//!
//! 这里只有请求的样子、能不能同时做、转给谁；做事的代码在 `api/` 下各个文件里。
//!
//! Every request the UI can make. The desktop window and the web panel take the same ones. The
//! UI's side of the types is in `apps/desktop/src/api/`, split into the same files.
//!
//! This file only says what requests look like, which may overlap and who handles them; the work
//! happens in the files under `api/`.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    backend::Backend, controller::RestartWhen, host::AppHandle, live::Topic,
    settings::ServerSettings, text::Answer,
};

pub mod backups;
pub mod islands;
pub mod known_players;
pub mod logs;
pub mod map;
pub mod moderation;
pub mod performance;
pub mod players;
pub mod plugins;
pub mod settings;
pub mod timeline;
pub mod world;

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
    // server.ts
    GetSnapshot,
    StartServer {
        settings: Box<ServerSettings>,
    },
    /// `force` 是不等存盘、强制退出，只在正在停的时候有用。
    /// `force` quits without waiting for the save and only matters while stopping.
    StopServer {
        #[serde(default)]
        force: bool,
    },
    /// 停服存盘后按给定设置重新开服；`when_empty` 等没人了再做。
    /// Stop, save, and start again with these settings, once nobody is online for `when_empty`.
    RestartServer {
        settings: Box<ServerSettings>,
        #[serde(default)]
        when_empty: bool,
    },
    CancelRestart,
    /// 插件开发重启（存状态、重启、恢复），和控制台的 `plugins dev-restart` 同一条路。
    /// Restart for plugin development, the same path as `plugins dev-restart`.
    DevRestart,
    /// 这个窗口正在看哪些实况，每 10 秒说一次。 / The live data this window looks at.
    Watch {
        client: String,
        topics: Vec<Topic>,
    },

    // players.ts
    Players,
    KnownPlayers {
        query: String,
        cursor: Option<String>,
        limit: usize,
    },
    PlayerDetail {
        uuid: String,
    },
    PlayerInventory {
        uuid: String,
    },
    PlayerAction {
        uuids: Vec<String>,
        action: moderation::PlayerAction,
    },
    /// 管理名单，给了 `change` 就先改这一条。 / The admin lists, after applying `change`.
    Rosters {
        change: Option<mc_bamboo_server::RosterChange>,
    },

    // islands.ts
    SurveyIsland {
        id: u32,
    },

    // world.ts
    WorldInfo,
    ChangeWorld {
        change: world::WorldChange,
    },
    GameRules,
    Say {
        text: String,
        place: world::SayPlace,
        to: Option<Vec<String>>,
    },
    SaveWorld,

    // performance.ts
    /// 最近 60 秒的性能采样，打开界面时用它把曲线补齐。
    /// The last 60 seconds of samples, to fill the charts when the UI opens.
    RecentMetrics,
    LagReport,
    History {
        range: performance::HistoryRange,
        points: usize,
    },

    // timeline.ts
    Timeline {
        before: Option<u64>,
        limit: usize,
        kinds: Option<Vec<String>>,
    },

    // backups.ts
    Jobs,
    CancelJob {
        id: String,
    },
    ListBackups,
    BackupStatus,
    CreateBackup {
        world: String,
    },
    VerifyBackup {
        name: String,
    },
    DeleteBackup {
        name: String,
    },
    RestoreBackup {
        name: String,
        world: String,
    },
    RevealBackup {
        name: String,
    },

    // plugins.ts
    /// 插件列表：运行时是装载结果，没运行时只读扫描插件目录。
    /// The loaded plugins, or a read-only scan of the plugin directory while stopped.
    ListPlugins,
    InstallPlugin {
        token: String,
        /// 网页面板的管理令牌，再输一次才让装；桌面端弹系统的确认框，不用它。
        /// The web panel's token, entered once more. The desktop asks with a system dialog instead.
        #[serde(default)]
        #[cfg_attr(not(feature = "panel"), allow(dead_code))]
        key: Option<String>,
    },
    SetPlugin {
        id: String,
        on: bool,
    },
    RemovePlugin {
        file: String,
        keep_data: bool,
    },
    PluginFiles {
        id: String,
    },
    ReadPluginFile {
        id: String,
        name: String,
    },
    WritePluginFile {
        id: String,
        name: String,
        text: String,
        hash: String,
    },
    ReloadPlugin {
        id: String,
    },

    // settings.ts
    LoadSettings,
    /// 只读地看一眼配置文件现在的内容，设置页用它跟上命令改过的项。
    /// Read the settings files as they are, so the settings page follows changes by commands.
    CurrentSettings,
    /// 出厂设置：显示每一项的默认值，也用来恢复默认。
    /// The factory settings, shown as each default and used to restore them.
    DefaultSettings,
    /// 写坏的配置文件的名字，没坏时是空的。 / The names of damaged settings files.
    DamagedSettings,
    /// `server.properties` 里手写的注释，界面一存就没了，存之前要给人看。
    /// The handwritten comments of `server.properties`, which a save from the UI drops.
    SettingsNotes,
    /// 坏的配置文件改名留底，写出默认的，返回留底的文件名。
    /// Keep the damaged settings files, write defaults and return the kept names.
    ResetSettings,
    SaveSettings {
        settings: Box<ServerSettings>,
        expected: Box<ServerSettings>,
    },

    // logs.ts
    RecentLogs,
    /// 把一行命令交给服务器控制台执行，权限和命令行版的终端一样。
    /// Run one console line with the terminal's permissions.
    RunCommand {
        line: String,
    },
    LogDays,
    ReadLog {
        day: String,
        offset: usize,
        limit: usize,
        #[serde(default)]
        query: String,
    },
    CrashReports,
    ReadReport {
        name: String,
    },

    // map.ts
    MapIndex {
        dim: String,
    },
}

/// 能不能和别的请求同时做。网页面板可能开着好几个标签页，按这个排队。
/// Whether a request can run beside others. The web panel may have several tabs open and queues
/// by this.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "panel"), allow(dead_code))]
pub enum Access {
    /// 随时可以：只是看，或者交给世界线程按自己的顺序做。
    /// At any time: it only reads, or the world thread orders it by itself.
    Free,
    /// 动文件、动服务器开关的，排队一个个来。
    /// Touches files or the server's life; one at a time.
    InTurn,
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
            | Self::Watch { .. }
            // 强制退出要能打断正在等存盘的那一次停止。
            // Forcing must cut into the stop that is still waiting for the save.
            | Self::StopServer { force: true }
            | Self::Players
            | Self::KnownPlayers { .. }
            | Self::PlayerDetail { .. }
            | Self::PlayerInventory { .. }
            | Self::PlayerAction { .. }
            | Self::Rosters { .. }
            | Self::SurveyIsland { .. }
            | Self::WorldInfo
            | Self::ChangeWorld { .. }
            | Self::GameRules
            | Self::Say { .. }
            | Self::SaveWorld
            | Self::RecentMetrics
            | Self::LagReport
            | Self::History { .. }
            | Self::Timeline { .. }
            | Self::Jobs
            | Self::CancelJob { .. }
            | Self::ListBackups
            | Self::BackupStatus
            | Self::RevealBackup { .. }
            | Self::ListPlugins
            | Self::PluginFiles { .. }
            | Self::ReadPluginFile { .. }
            | Self::ReloadPlugin { .. }
            | Self::CurrentSettings
            | Self::DefaultSettings
            | Self::DamagedSettings
            | Self::SettingsNotes
            | Self::RecentLogs
            | Self::RunCommand { .. }
            | Self::LogDays
            | Self::ReadLog { .. }
            | Self::CrashReports
            | Self::ReadReport { .. }
            | Self::MapIndex { .. } => Access::Free,
            Self::StopServer { force: false }
            | Self::RestartServer {
                when_empty: true, ..
            }
            | Self::CancelRestart
            | Self::DevRestart
            // 这几件自己开后台任务，请求本身很快。 / These start a job and return at once.
            | Self::CreateBackup { .. }
            | Self::VerifyBackup { .. }
            | Self::RestoreBackup { .. }
            | Self::DeleteBackup { .. }
            | Self::InstallPlugin { .. }
            | Self::SetPlugin { .. }
            | Self::RemovePlugin { .. }
            | Self::WritePluginFile { .. }
            | Self::LoadSettings
            | Self::ResetSettings
            | Self::SaveSettings { .. } => Access::InTurn,
            Self::StartServer { .. }
            | Self::RestartServer {
                when_empty: false, ..
            } => Access::Long,
        }
    }
}

/// 处理请求要用到的东西，两种宿主各自持有。 / What requests work on, owned by either host.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub host: &'a AppHandle,
    pub backend: &'a Arc<Backend>,
}

pub async fn run(cx: Context<'_>, request: Request) -> Answer<Value> {
    use Request::*;
    let server = &cx.backend.server;
    Ok(match request {
        GetSnapshot => json!(server.snapshot()),
        StartServer { settings } => json!(server.start(cx, &settings).await?),
        StopServer { force } => json!(server.stop(cx, force).await),
        RestartServer {
            settings,
            when_empty,
        } => {
            let when = if when_empty {
                RestartWhen::Empty
            } else {
                RestartWhen::Now
            };
            json!(server.restart(cx, &settings, when).await?)
        }
        CancelRestart => json!(server.cancel_restart(cx)),
        DevRestart => json!(server.dev_restart().await?),
        Watch { client, topics } => json!(cx.backend.watchers.renew(client, topics)),

        Players => json!(players::list(cx)),
        KnownPlayers {
            query,
            cursor,
            limit,
        } => json!(known_players::list(cx, query, cursor, limit).await?),
        PlayerDetail { uuid } => json!(known_players::detail(cx, uuid).await?),
        PlayerInventory { uuid } => json!(players::inventory(cx, uuid).await?),
        PlayerAction { uuids, action } => json!(moderation::act(cx, uuids, action).await?),
        Rosters { change } => json!(moderation::rosters(cx, change).await?),

        SurveyIsland { id } => json!(islands::survey(cx, id).await?),

        WorldInfo => json!(world::info(cx).await?),
        ChangeWorld { change } => json!(world::change(cx, change).await?),
        GameRules => json!(world::rules(cx).await?),
        Say { text, place, to } => json!(world::say(cx, text, place, to).await?),
        SaveWorld => json!(world::save(cx).await?),

        RecentMetrics => json!(cx.backend.metrics.recent()),
        LagReport => json!(cx.backend.metrics.lag()),
        History { range, points } => json!(performance::history(cx, range, points).await?),

        Timeline {
            before,
            limit,
            kinds,
        } => json!(timeline::page(cx, before, limit, kinds).await?),

        Jobs => json!(cx.backend.jobs.list()),
        CancelJob { id } => json!(cx.backend.jobs.cancel(&id)?),
        ListBackups => json!(backups::list(cx).await?),
        BackupStatus => json!(backups::status(cx).await?),
        CreateBackup { world } => json!(backups::create(cx, world).await?),
        VerifyBackup { name } => json!(backups::verify(cx, name).await?),
        DeleteBackup { name } => json!(backups::delete(cx, name).await?),
        RestoreBackup { name, world } => json!(backups::restore(cx, name, world).await?),
        RevealBackup { name } => json!(backups::reveal(cx, name).await?),

        ListPlugins => json!(plugins::list(cx).await?),
        InstallPlugin { token, .. } => json!(plugins::install(cx, token).await?),
        SetPlugin { id, on } => json!(plugins::set(cx, id, on).await?),
        RemovePlugin { file, keep_data } => json!(plugins::remove(cx, file, keep_data).await?),
        PluginFiles { id } => json!(plugins::files(cx, id).await?),
        ReadPluginFile { id, name } => json!(plugins::read_file(cx, id, name).await?),
        WritePluginFile {
            id,
            name,
            text,
            hash,
        } => json!(plugins::write_file(cx, id, name, text, hash).await?),
        ReloadPlugin { id } => json!(plugins::reload(cx, id).await?),

        LoadSettings => json!(settings::load(cx)?),
        CurrentSettings => json!(settings::current(cx)?),
        DefaultSettings => json!(settings::defaults(cx)?),
        DamagedSettings => json!(settings::damaged(cx)?),
        SettingsNotes => json!(settings::notes(cx)?),
        ResetSettings => json!(settings::reset(cx).await?),
        SaveSettings { settings, expected } => {
            json!(settings::save(cx, &settings, &expected).await?)
        }

        RecentLogs => json!(cx.backend.logs.recent()),
        RunCommand { line } => json!(logs::run_command(cx, &line).await?),
        LogDays => json!(logs::days(cx).await?),
        ReadLog {
            day,
            offset,
            limit,
            query,
        } => json!(logs::read(cx, day, offset, limit, query).await?),
        CrashReports => json!(logs::reports(cx).await?),
        ReadReport { name } => json!(logs::read_report(cx, name).await?),

        MapIndex { dim } => json!(map::index(cx, dim).await?),
    })
}
