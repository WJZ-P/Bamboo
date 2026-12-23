//! 在这个进程里启动和停止服务端，并把状态变化推给界面。
//! Starts and stops the server inside this process and tells the UI about every change.

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mc_bamboo_game::ConsoleAnswer;
use mc_bamboo_server::{
    GAME_VERSION, PROTOCOL_VERSION, Server, ServerEvent, ServerHandle, SettingsInUse,
    dev_restart::Stopped,
    run_marker::{self, BadEnd},
    timeline::{Area, CrashReason, Event, Who},
};
use serde::Serialize;
use tokio::{
    net::TcpListener,
    sync::{Mutex, OwnedMutexGuard, broadcast::error::RecvError, oneshot},
    task::{self, JoinHandle, JoinSet},
    time::timeout,
};
use tracing::{info, warn};

use crate::{
    api::{self, Context},
    backend::Backend,
    host::{self, AppHandle, emit},
    live,
    settings::{self, Live, ServerSettings},
    text::{Answer, Text, text},
};

/// 服务端状态变化时发给界面的事件名。 / Sent to the UI whenever the server's state changes.
pub const STATE_EVENT: &str = "bamboo://state";

/// 启动时最多等世界打开这么久，过了就先显示运行中。
/// The longest a start waits for the world to open before it shows as running.
const WORLD_OPEN_WAIT: Duration = Duration::from_secs(30);

/// 命令最多等这么久：要等全部岛停下来，`save-all` 还要等落盘。
/// The longest wait for a command: it needs every island to pause, `save-all` the disk as well.
const COMMAND_WAIT: Duration = Duration::from_secs(60);
/// 存设置时最多等世界这么久用上它们。 / The longest a save waits for the world to take it up.
const TAKE_UP_WAIT: Duration = Duration::from_secs(10);

/// 正在运行的服务端。 / The running server.
struct RunningServer {
    /// 启动时选定的目录，整个运行期间（包括开发重启）保持不变。
    /// Chosen at the start and kept for the whole run, dev restarts included.
    plugins_directory: PathBuf,
    /// 这次运行用的设置，和文件里现在的一比就知道哪些要等重启。
    /// What this run uses; comparing it with the files tells what waits for a restart.
    settings: ServerSettings,
    /// 开发重启换一代时一起换。 / Replaced when a dev restart starts a new generation.
    handle: ServerHandle,
    stop: oneshot::Sender<()>,
    server_task: JoinHandle<Option<ProblemKind>>,
}

/// 见 [`ServerController::hold_plugins`]。 / See [`ServerController::hold_plugins`].
pub struct HeldPlugins<'a> {
    pub directory: PathBuf,
    pub running: bool,
    _slot: tokio::sync::MutexGuard<'a, Option<RunningServer>>,
}

/// 真正还在运行的服务端。世界线程崩溃时服务端会自己结束，这时还没有人调用 `stop`，
/// 那一项还留在 `running` 里，但已经不算运行了。
///
/// The server that really runs. When its world thread crashes it ends on its own; its entry may
/// still be there for a moment but no longer counts.
fn alive(running: &Option<RunningServer>) -> Option<&RunningServer> {
    running
        .as_ref()
        .filter(|server| !server.server_task.is_finished())
}

/// 服务器在哪一步。 / Where the server is in its life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    #[default]
    Stopped,
    Starting,
    Running,
    /// 在存盘。 / Saving.
    Stopping,
}

/// 上一次停得不正常。关掉界面再开还在，下次启动时清掉。
/// The last run ended badly. It is still here after the app was closed, until the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    kind: ProblemKind,
    at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProblemKind {
    /// 停下了，但有东西没存进盘里。 / Stopped with something not saved.
    Unsaved,
    /// 出错自己停了。 / Stopped because of a failure.
    Failed,
    /// 进程被杀、断电。 / The process was killed or the power went out.
    Killed,
}

impl From<BadEnd> for Problem {
    fn from(end: BadEnd) -> Self {
        Self {
            kind: match end.reason {
                CrashReason::Unsaved => ProblemKind::Unsaved,
                CrashReason::Error | CrashReason::Watchdog => ProblemKind::Failed,
                CrashReason::Killed => ProblemKind::Killed,
            },
            at_ms: end.at_ms,
        }
    }
}

/// 这个界面所在的宿主能做什么。 / What the host of this UI can do.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// `app` 是桌面窗口，`panel` 是网页面板。 / `app` is the desktop window, `panel` the web one.
    pub kind: &'static str,
    pub os: &'static str,
    /// 能用系统的文件管理器打开目录。 / Can show folders in the system file manager.
    pub open_folders: bool,
    /// 能弹系统的选文件窗口。 / Can show the system file picker.
    pub pick_files: bool,
}

/// 编译这个程序的系统，用界面认的名字。 / The system this was built for, as the UI names it.
pub const OS: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// 界面看到的状态。只有一份，改完当场推出去，所以推送的先后就是改动的先后。
/// What the UI sees. There is one copy and every change is sent before the lock is released, so
/// events arrive in the order things happened.
#[derive(Debug, Clone, Default)]
struct Status {
    state: State,
    address: Option<SocketAddr>,
    started_at_ms: Option<u64>,
    max_players: Option<u32>,
    problem: Option<Problem>,
    waiting: Vec<String>,
    restart_planned: bool,
}

impl Status {
    fn stopped(problem: Option<Problem>) -> Self {
        Self {
            problem,
            ..Self::default()
        }
    }

    fn snapshot(&self) -> ServerSnapshot {
        ServerSnapshot {
            state: self.state,
            address: self.address.map(|address| address.to_string()),
            lan_address: self.address.and_then(lan_address),
            started_at_ms: self.started_at_ms,
            max_players: self.max_players,
            problem: self.problem,
            waiting: self.waiting.clone(),
            restart_planned: self.restart_planned,
            host: host::INFO,
            bamboo_version: env!("CARGO_PKG_VERSION"),
            game_version: GAME_VERSION,
            protocol_version: PROTOCOL_VERSION,
        }
    }
}

/// 某一时刻的服务端状态，界面上的 `ServerSnapshot` 和它一一对应。
/// The server at one moment; matches `ServerSnapshot` in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSnapshot {
    state: State,
    address: Option<String>,
    /// 监听所有网卡时，这台机器的局域网地址（带端口）。 / LAN address when bound to every interface.
    lan_address: Option<String>,
    started_at_ms: Option<u64>,
    max_players: Option<u32>,
    problem: Option<Problem>,
    /// 改过、要重启才用得上的设置项。 / Settings saved but not in use until a restart.
    waiting: Vec<String>,
    /// 已经安排「没人时重启」。 / A restart is set for when nobody is online.
    restart_planned: bool,
    host: HostInfo,
    /// Bamboo 自己的版本，和 `--version` 打印的一样。
    bamboo_version: &'static str,
    game_version: &'static str,
    protocol_version: i32,
}

/// 重启是现在就做，还是等没人在线。 / Restart now, or once nobody is online.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartWhen {
    Now,
    Empty,
}

/// 持有运行中的服务端。同一时间最多只有一个。
/// `force_handle` 在优雅停止期间留着句柄，让强制退出用。
///
/// Holds the running server, one at most. `force_handle` keeps its handle during a graceful stop
/// so that it can still be forced to quit.
#[derive(Default)]
pub struct ServerController {
    running: Mutex<Option<RunningServer>>,
    status: std::sync::Mutex<Status>,
    force_handle: Mutex<Option<ServerHandle>>,
    exiting: AtomicBool,
    // Held until an explicit stop has finished saving, even though the
    // running slot is already empty during the save.
    saving: Mutex<()>,
    /// 存设置和用上设置一次只做一份，算哪些要重启时也不插进来。
    /// Saving settings and taking them up happens one at a time, and so does working out what
    /// waits for a restart.
    settings: Mutex<()>,
    backup: Arc<Mutex<()>>,
    verification: Arc<Mutex<()>>,
}

impl ServerController {
    pub fn snapshot(&self) -> ServerSnapshot {
        self.status().snapshot()
    }

    /// 刚打开界面：上一次没有好好停下的话，运行标记里还写着。大事记打开之后再调，被杀掉的
    /// 那种是它认出来的。
    ///
    /// The app has just opened: a last run that ended badly is still written in the run marker.
    /// Call this after opening the timeline, which is what recognises a killed one.
    pub fn recall(&self, host: &AppHandle) {
        let Ok(directory) = host::server_directory(host) else {
            return;
        };
        if let Some(end) = run_marker::bad_end(&directory) {
            self.update(host, |status| {
                if status.state == State::Stopped {
                    status.problem = Some(end.into());
                }
            });
        }
    }

    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 改状态并推给每个窗口。 / Change the state and tell every window.
    fn update(&self, host: &AppHandle, change: impl FnOnce(&mut Status)) -> ServerSnapshot {
        let mut status = self.status();
        change(&mut status);
        let snapshot = status.snapshot();
        if let Err(error) = emit(host, STATE_EVENT, snapshot.clone()) {
            warn!(%error, "failed to send the server state to the window");
        }
        snapshot
    }

    #[cfg(feature = "desktop")]
    pub fn state(&self) -> State {
        self.status().state
    }

    pub fn is_running(&self) -> bool {
        self.status().state == State::Running
    }

    /// 正在运行的服务端；停着、正在启动或停止时是空的，不等。
    /// The running server, or nothing (without waiting) while stopped, starting or stopping.
    pub async fn handle(&self) -> Option<ServerHandle> {
        if !self.is_running() {
            return None;
        }
        alive(&*self.running.lock().await).map(|server| server.handle.clone())
    }

    /// 世界还在它手里的服务端：正在运行的，或者正在停、还在存盘的。
    /// The server that still has the world: running, or stopping and not done saving.
    pub async fn holding_world(&self) -> Option<ServerHandle> {
        match self.handle().await {
            Some(server) => Some(server),
            // 停服先放好这一份才让出 `running`，中间没有空当。
            // A stop sets this before it gives up `running`, so there is no gap in between.
            None => self.force_handle.lock().await.clone(),
        }
    }

    /// 给采样线程看一眼正在运行的服务端。不等锁：开关服的当口这一秒就空着。
    /// A look at the running server for the sampling thread. It never waits: a second that falls
    /// on a start or stop stays empty.
    pub fn observe<T>(&self, read: impl FnOnce(&ServerHandle) -> T) -> Option<T> {
        let running = self.running.try_lock().ok()?;
        alive(&running).map(|server| read(&server.handle))
    }

    /// 正在运行的服务端和它的插件目录。 / The running server and its plugin directory.
    pub async fn with_plugins(&self) -> Option<(ServerHandle, PathBuf)> {
        let running = self.running.lock().await;
        alive(&running).map(|server| (server.handle.clone(), server.plugins_directory.clone()))
    }

    /// 要动插件目录时拿着：这期间开不了服，也不会正好停下。
    /// Held while the plugin folder is changed: the server neither starts nor stops meanwhile.
    pub async fn hold_plugins(&self, host: &AppHandle) -> Answer<HeldPlugins<'_>> {
        let running = self.running.lock().await;
        // 退出时服务端在存盘，这里却看不到它了。 / On exit the server is saving but no longer seen here.
        if self.exiting.load(Ordering::Acquire) {
            return Err(text!("应用正在退出", "The app is closing"));
        }
        let server = alive(&running);
        // 正在停的也算在跑：插件关服时还要往自己的目录里写。
        // One that is stopping counts as running, since plugins still write as they stop.
        let busy = server.is_some() || self.force_handle.lock().await.is_some();
        let directory = match server {
            Some(server) => server.plugins_directory.clone(),
            None => crate::plugins::directory(&host::server_directory(host)?)?,
        };
        Ok(HeldPlugins {
            directory,
            running: busy,
            _slot: running,
        })
    }

    pub async fn start(
        &self,
        cx: Context<'_>,
        settings: &ServerSettings,
    ) -> Answer<ServerSnapshot> {
        self.launch(cx, settings, None, host::WHO).await
    }

    /// `before` 是重启时停服没停干净留下的问题，开起来之后照样要让人看见。
    ///
    /// `before` is what went wrong in the stop of a restart; it must still be seen afterwards.
    async fn launch(
        &self,
        cx: Context<'_>,
        settings: &ServerSettings,
        before: Option<Problem>,
        who: Who,
    ) -> Answer<ServerSnapshot> {
        let mut running = self.running.lock().await;
        if self.exiting.load(Ordering::Acquire) {
            return Err(text!("应用正在退出", "The app is closing"));
        }
        if self.backup.try_lock().is_err() {
            return Err(text!(
                "正在备份或恢复世界，等它做完再开服。",
                "A backup or restore is running. Start the server when it is done."
            ));
        }
        if self.force_handle.lock().await.is_some() {
            return Err(text!(
                "服务器正在存盘，请稍后再试。",
                "The server is still saving. Try again in a moment."
            ));
        }
        if alive(&running).is_some() {
            return Err(text!("服务器已经在运行了", "The server is already running"));
        }
        running.take();
        let launch = launch_files(cx.host, settings)?;
        let last = self.status().problem;
        self.update(cx.host, |status| {
            *status = Status {
                state: State::Starting,
                problem: before,
                ..Status::default()
            };
        });
        match open(cx, launch, who).await {
            Ok((server, address)) => {
                info!("Bamboo is listening on {address} for Minecraft {GAME_VERSION}");
                let max_players = server.settings.max_players;
                *running = Some(server);
                Ok(self.update(cx.host, |status| {
                    status.state = State::Running;
                    status.address = Some(address);
                    status.started_at_ms = Some(now_ms());
                    status.max_players = Some(max_players);
                }))
            }
            Err(error) => {
                // 开到一半崩掉的，运行标记里写着；别的缘故没开起来，那里还是原来的问题。
                // A crash on the way up is in the run marker; after any other failure it still
                // has the earlier problem.
                let directory = host::server_directory(cx.host).ok();
                let kept = directory.and_then(|directory| run_marker::bad_end(&directory));
                let problem = kept.map(Problem::from).or(before).or(last);
                self.update(cx.host, |status| *status = Status::stopped(problem));
                Err(error)
            }
        }
    }

    /// 停服，等存完盘。`force` 是正在停的时候不再等，直接退出。
    /// Stop and wait for the save. `force` gives up on a save that is going on and quits.
    pub async fn stop(&self, cx: Context<'_>, force: bool) -> ServerSnapshot {
        if force {
            if !self.exiting.load(Ordering::Acquire)
                && let Some(handle) = self.force_handle.lock().await.as_ref()
            {
                handle.force_stop();
                warn!("forcing the server to quit before the world finished saving");
            }
            return self.snapshot();
        }
        self.stop_for(cx, host::WHO).await
    }

    async fn stop_for(&self, cx: Context<'_>, who: Who) -> ServerSnapshot {
        // 先把运行项摘出来就放掉锁，别在 `.await` 等服务端时一直占着。
        // Take the running entry and drop the lock before waiting for the server.
        let mut slot = self.running.lock().await;
        let Some(server) = slot.take() else {
            return self.snapshot();
        };
        let _saving = self.saving.lock().await;
        server.handle.stopped_by(who);
        *self.force_handle.lock().await = Some(server.handle);
        self.update(cx.host, |status| {
            status.state = State::Stopping;
            status.restart_planned = false;
        });
        drop(slot);
        // 接收端已经结束时发送会失败，那也正是我们要的结果。
        let problem = finish_server(server.stop, server.server_task).await;
        // Keep the stop notification ordered before a subsequent start.
        let _slot = self.running.lock().await;
        *self.force_handle.lock().await = None;
        info!("Bamboo stopped");
        self.update(cx.host, |status| *status = Status::stopped(problem))
    }

    /// 停服存盘，再按这份设置开服。整个过程在后端做完，发起的页面中途关掉也会开回来。
    /// 设置有问题时先报错，不会停下正在跑的服务器。等没人时再做的，最后一个人走了就做。
    ///
    /// Stop, save and start again without relying on the requesting page. Settings that could
    /// not start are refused before the running server is touched. A restart that waits for an
    /// empty server happens when the last player leaves.
    pub async fn restart(
        &self,
        cx: Context<'_>,
        settings: &ServerSettings,
        when: RestartWhen,
    ) -> Answer<ServerSnapshot> {
        if when == RestartWhen::Now {
            return self.restart_for(cx, settings, host::WHO).await;
        }
        launch_files(cx.host, settings)?;
        let Some(server) = self.handle().await else {
            return Err(not_running());
        };
        let planned = self.update(cx.host, |status| status.restart_planned = true);
        // 记下之后再看一眼人数，刚好在这之前走掉的最后一个人才不会漏掉。
        // Count after planning, or a last player leaving in between would be missed.
        if server.online_players().is_empty() {
            restart_if_planned(cx.host, cx.backend);
        }
        Ok(planned)
    }

    async fn restart_for(
        &self,
        cx: Context<'_>,
        settings: &ServerSettings,
        who: Who,
    ) -> Answer<ServerSnapshot> {
        launch_files(cx.host, settings)?;
        if self.handle().await.is_none() {
            return Err(not_running());
        }
        let before = self.stop_for(cx, who.clone()).await.problem;
        self.launch(cx, settings, before, who).await
    }

    pub fn cancel_restart(&self, cx: Context<'_>) -> ServerSnapshot {
        self.update(cx.host, |status| status.restart_planned = false)
    }

    /// 最后一个人走了，做之前安排好的重启。没人看着，没开起来就记成出错停下。
    /// The last player left: do the restart that was planned. Nobody is watching, so a failed one
    /// shows as a server that stopped because of a failure.
    async fn planned_restart(&self, cx: Context<'_>) {
        // 有人抢先停了服，没有什么要重启的。 / Someone stopped it first: nothing to restart.
        if self.handle().await.is_none() {
            return;
        }
        let result = match settings::current(cx.host) {
            Ok(settings) => self.restart_for(cx, &settings, Who::Auto).await,
            Err(error) => Err(error),
        };
        let Err(error) = result else {
            return;
        };
        warn!("没人时重启没有做成：{error}");
        let mut down = false;
        self.update(cx.host, |status| {
            status.restart_planned = false;
            down = status.state == State::Stopped;
            if down {
                status.problem = Some(Problem::now(ProblemKind::Failed));
            }
        });
        if down {
            stayed_down(cx).await;
        }
    }

    /// 存设置；开着服时能马上用上的当场用上。同时改几次、和命令同时改，都一次一次来。
    /// Save settings, and take up at once what a running server can. Several saves at the same time,
    /// or a save and a command, happen one after the other.
    pub async fn save_settings(
        &self,
        cx: Context<'_>,
        next: &ServerSettings,
        expected: &ServerSettings,
    ) -> Answer<SavedSettings> {
        let _alone = self.settings.lock().await;
        let running = self.in_use().await;
        // 在读文件之前看：命令先写文件、后改这一份，所以这里有的文件里一定有，不会拿旧文件的值去
        // 盖掉刚下的命令。
        // Looked at before the files are read: a command writes the file first and this second, so
        // whatever is here is in the file too and an old value never undoes a new command.
        let used = running.as_ref().map(|(_, used)| used.clone());
        let result = settings::save(cx.host, next, expected)?;
        if !result.saved {
            return Ok(SavedSettings {
                saved: false,
                settings: result.settings,
                applied: Vec::new(),
                waiting: Vec::new(),
            });
        }
        for (what, from, to) in result.before.changes(&result.settings) {
            let event = Event::Changed {
                by: host::WHO,
                area: Area::Settings,
                what,
                from,
                to,
            };
            cx.backend.note(cx.host, &event);
        }
        let mut settings = result.settings;
        let mut applied = Vec::new();
        let mut waiting = Vec::new();
        if let (Some((server, _)), Some(used)) = (running, used) {
            let changes = used.live_changes(&settings);
            take_up(&server, &changes).await;
            // 等的时候可能又有命令改过；以文件现在的样子为准。
            // A command may have changed something meanwhile. What the files hold now is what
            // counts.
            settings = settings::current(cx.host).unwrap_or(settings);
            waiting = self.show_waiting(cx, &settings).await;
            let before = result.before.differing(&settings);
            applied = changes
                .iter()
                .map(|change| change.field.to_owned())
                .filter(|field| !waiting.contains(field))
                .collect();
            // 只给界面看的，存下就用上了。 / For the UI only, so saving it is enough.
            applied.extend(before.into_iter().filter(|field| field == "publicAddress"));
            cx.backend.world.touch();
        }
        Ok(SavedSettings {
            saved: true,
            settings,
            applied,
            waiting,
        })
    }

    /// 正在运行的服务端和它现在用着的设置。
    /// The running server and the settings it uses now.
    async fn in_use(&self) -> Option<(ServerHandle, ServerSettings)> {
        let running = self.running.lock().await;
        let server = alive(&running)?;
        let taken_up = server.handle.settings_in_use();
        let settings = server.settings.with_in_use(&taken_up.borrow());
        Some((server.handle.clone(), settings))
    }

    /// 和文件里的一比，哪些要等重启，记进状态。 / What of the files waits for a restart, shown.
    async fn show_waiting(&self, cx: Context<'_>, saved: &ServerSettings) -> Vec<String> {
        let Some((_, used)) = self.in_use().await else {
            return Vec::new();
        };
        let waiting = used.waiting_for(saved);
        let max_players = Some(used.max_players);
        let shown = {
            let status = self.status();
            status.waiting == waiting && status.max_players == max_players
        };
        if !shown {
            self.update(cx.host, |status| {
                if status.state == State::Running {
                    status.waiting.clone_from(&waiting);
                    status.max_players = max_players;
                }
            });
        }
        waiting
    }

    /// 命令和管理协议也会改设置：每改一次重新算一遍哪些要等重启。
    /// Commands and the management protocol change settings too: work out again what waits for a
    /// restart each time they do.
    async fn follow_settings(&self, cx: Context<'_>, server: &ServerHandle) {
        let mut changes = server.settings_in_use();
        loop {
            {
                let _alone = self.settings.lock().await;
                match settings::current(cx.host) {
                    Ok(saved) => drop(self.show_waiting(cx, &saved).await),
                    Err(error) => warn!("算不出哪些设置要等重启：{error}"),
                }
            }
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// Closing the host is never the second press of “stop”. Wait for a
    /// pending save or archive and do not hold the running lock across join:
    /// the finishing task also takes it to retire its generation.
    pub async fn shutdown(&self) {
        self.exiting.store(true, Ordering::Release);
        let _backup = self.backup.lock().await;
        let running = self.running.lock().await.take();
        let _saving = self.saving.lock().await;
        if let Some(server) = running {
            server.handle.stopped_by(host::EXIT);
            finish_server(server.stop, server.server_task).await;
            info!("Bamboo stopped before host exit");
        }
    }

    /// 占住停着的世界：拿着返回的锁，开服、备份、恢复都进不来。
    ///
    /// Claim the stopped world: no start, backup or restore gets in while the guard lives.
    pub async fn claim_stopped_world(&self, still_running: Text) -> Answer<OwnedMutexGuard<()>> {
        let guard = Arc::clone(&self.backup).try_lock_owned().map_err(|_| {
            text!(
                "正在备份或恢复世界，请等它做完。",
                "A backup or restore is already running. Wait for it to finish."
            )
        })?;
        if self.exiting.load(Ordering::Acquire) {
            return Err(text!("应用正在退出", "The app is closing"));
        }
        let running = self.running.lock().await;
        if alive(&running).is_some() || self.force_handle.lock().await.is_some() {
            return Err(still_running);
        }
        Ok(guard)
    }

    /// 一次只检查一份备份，不挡着停服和命令。 / One backup check at a time; stops and commands go on.
    pub fn claim_verification(&self) -> Answer<OwnedMutexGuard<()>> {
        Arc::clone(&self.verification)
            .try_lock_owned()
            .map_err(|_| {
                text!(
                    "正在校验另一份备份，请稍后重试。",
                    "Another backup is being checked. Try again in a moment."
                )
            })
    }

    /// 停着的世界正在备份或恢复。 / The stopped world is being backed up or restored.
    pub fn world_claimed(&self) -> bool {
        self.backup.try_lock().is_err()
    }

    /// 把界面上输入的一行命令交给运行中的服务端，当成控制台输入执行，等它做完、带回它的输出。
    /// 先在日志里回显一行 `> 命令`，界面和 `logs/latest.log` 里都看得到发过什么；
    /// 命令自己的输出由世界线程打进日志，同时交回来。
    ///
    /// Run one line typed in the UI as server-console input. The line is echoed
    /// to the log as `> command` first, so both the UI and `logs/latest.log` show
    /// what was sent; the command's own feedback is logged by the world thread and also returned.
    pub async fn run_command(&self, command: &str) -> Answer<ConsoleAnswer> {
        let command = command.trim();
        if command.is_empty() {
            return Err(text!("命令是空的", "The command is empty"));
        }
        if command.contains(['\r', '\n']) {
            return Err(text!(
                "一次只能发一行命令",
                "Commands are sent one line at a time"
            ));
        }
        let server = self.handle().await.ok_or_else(not_running)?;
        info!("> {command}");
        match timeout(COMMAND_WAIT, server.console_request(command)).await {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) => Err(text!(
                "服务器正在停止，命令没有做完",
                "The server is stopping; the command was not carried out"
            )),
            Err(_) => Err(text!(
                "命令送到了，但一分钟还没做完。结果会出现在日志里。",
                "The command arrived but is not done after a minute. Its result will show in the \
                 log."
            )),
        }
    }

    pub async fn plugins_directory(&self, app: &AppHandle) -> Answer<PathBuf> {
        if let Some((_, directory)) = self.with_plugins().await {
            return Ok(directory);
        }
        Ok(crate::plugins::directory(&host::server_directory(app)?)?)
    }

    #[cfg(feature = "desktop")]
    pub async fn set_plugins_directory(
        &self,
        app: &AppHandle,
        selected: Option<PathBuf>,
    ) -> Answer<()> {
        let running = self.running.lock().await;
        if alive(&running).is_some() {
            return Err(text!(
                "请先停止服务器再更换插件目录",
                "Stop the server before changing the plugin folder"
            ));
        }
        Ok(crate::plugins::save_directory(
            &host::server_directory(app)?,
            selected.as_deref(),
        )?)
    }

    /// 插件开发重启：和在控制台输入 `plugins dev-restart` 同一条路。
    /// A plugin dev restart: the same path as typing `plugins dev-restart` on the console.
    pub async fn dev_restart(&self) -> Answer<()> {
        let server = self.handle().await.ok_or_else(not_running)?;
        if !server.dev_restart_available() {
            return Err(text!(
                "没有装上的插件，不需要开发重启",
                "No plugin is loaded, so there is nothing to restart for"
            ));
        }
        info!("> {}", mc_bamboo_server::dev_restart::COMMAND);
        server.stopped_by(host::WHO);
        if server.request_dev_restart() {
            Ok(())
        } else {
            Err(text!(
                "服务器正在停止，开发重启没有送到",
                "The server is stopping; the restart did not reach it"
            ))
        }
    }
}

/// 存设置的结果，界面上的 `SettingsResult` 和它一一对应。
/// How saving went; matches `SettingsResult` in the UI.
#[derive(Debug, Serialize)]
pub struct SavedSettings {
    /// 没存：别处改过同样的项，`settings` 是文件现在的内容。
    /// Not saved because the same items changed elsewhere; `settings` is what the files hold.
    pub saved: bool,
    pub settings: ServerSettings,
    /// 开着服时已经用上的。 / Already in use by the running server.
    pub applied: Vec<String>,
    /// 要等重启的。 / In use after a restart.
    pub waiting: Vec<String>,
}

/// 交给世界，等它用上、写回文件。等不到的照样会用上，只是先算作要等重启，用上了再改过来。
///
/// Hand them to the world and wait until they are in use and written back. What takes too long is
/// still taken up; it shows as waiting for a restart until then.
async fn take_up(server: &ServerHandle, changes: &[Live]) {
    if changes.is_empty() {
        return;
    }
    let mut in_use = server.settings_in_use();
    let before = in_use.borrow().clone();
    let values = changes
        .iter()
        .map(|change| (change.name, change.value.clone()));
    let taking = async {
        let Ok(applied) = server.apply_settings(values.collect()).await else {
            return;
        };
        // 紧跟着又有命令改了同一项时，看到的已经是命令的值：不一样了就算写过。世界没照办的（极限
        // 模式的难度）不写回，没有什么好等。
        // Right after this a command may change the same one, and its value is what shows: any
        // difference counts as written. What the world did not follow, the difficulty of a hardcore
        // one, is not written back, so there is nothing to wait for.
        let written = |used: &SettingsInUse| {
            applied.iter().all(|(name, value)| {
                let change = changes.iter().find(|change| change.name == *name);
                change.is_none_or(|change| {
                    let now = used.get(change.key);
                    change.value != *value
                        || now == Some(&value.property())
                        || now != before.get(change.key)
                })
            })
        };
        let _ = in_use.wait_for(written).await;
    };
    if tokio::time::timeout(TAKE_UP_WAIT, taking).await.is_err() {
        warn!("the world is too busy to take up the new settings yet");
    }
}

impl Problem {
    fn now(kind: ProblemKind) -> Self {
        Self {
            kind,
            at_ms: now_ms(),
        }
    }
}

fn not_running() -> Text {
    text!("服务器没有在运行", "The server is not running")
}

/// 按核对过的设置把服务端开起来，等世界真的打开再返回；打不开直接给出原因。开得特别久的
/// 不一直等。
///
/// Start the server from checked settings and return once its world is open, or with the reason
/// it could not. A very slow world is not waited for forever.
async fn open(cx: Context<'_>, launch: Launch, who: Who) -> Answer<(RunningServer, SocketAddr)> {
    let Launch {
        directory,
        files,
        settings,
    } = launch;
    let host = settings.host.trim();
    let listener = TcpListener::bind(format!("{host}:{}", settings.port))
        .await
        .map_err(|error| listen_error(host, settings.port, &error))?;
    let address = listener.local_addr().map_err(|error| {
        text!(
            "读取监听地址失败：{error}",
            "Cannot read the listening address: {error}"
        )
    })?;
    let plugins = crate::plugins::directory(&directory)?;
    let mut config = settings.to_server_config(&files, &directory);
    config.plugins_directory = Some(plugins.clone());
    let mut server = Server::new(listener, config).map_err(|error| {
        text!(
            "服务器没能启动：{error}",
            "The server could not start: {error}"
        )
    })?;
    server.enable_tick_metrics();
    server.started_by(who);
    let handle = server.handle();

    let (stop, stopped) = oneshot::channel::<()>();
    let (ended, mut failed) = oneshot::channel::<()>();
    let rebuild = Rebuild {
        plugins: plugins.clone(),
        directory,
        settings: settings.clone(),
    };
    let app = cx.host.clone();
    let backend = Arc::clone(cx.backend);
    let server_task = task::spawn(async move {
        let kind = match serve(server, stopped, &app, &backend, rebuild).await {
            Stopped::Unsaved => Some(ProblemKind::Unsaved),
            Stopped::Failed => Some(ProblemKind::Failed),
            Stopped::Normal | Stopped::DevRestart(_) => None,
        };
        // `launch` may still be waiting for the world with the slot locked.
        let _ = ended.send(());
        // An explicit stop already took the entry and publishes its own final state.
        let controller = &backend.server;
        let mut running = controller.running.lock().await;
        if running
            .as_ref()
            .is_some_and(|server| server.server_task.id() == task::id())
        {
            running.take();
            controller.update(&app, |status| {
                *status = Status::stopped(kind.map(Problem::now));
            });
        }
        kind
    });

    tokio::select! {
        biased;
        () = handle.world_opened() => {}
        _ = &mut failed => {
            return Err(handle.world_failure().map_or_else(
                || text!(
                    "服务器没能启动。控制台里的红字写着原因。",
                    "The server could not start. The red lines in the console say why."
                ),
                Text::from,
            ));
        }
        () = tokio::time::sleep(WORLD_OPEN_WAIT) => {}
    }
    let running = RunningServer {
        plugins_directory: plugins,
        settings,
        handle,
        stop,
        server_task,
    };
    Ok((running, address))
}

/// 开服要用的东西，都核对过。 / What a start needs, already checked.
struct Launch {
    directory: PathBuf,
    files: mc_bamboo_server::config_files::ConfigFiles,
    settings: ServerSettings,
}

/// 开服前核对界面给的设置，返回服务器目录、里面的两份配置文件和开服用的设置。
///
/// 以这两份文件为底：界面上没有的官方项（远程控制台、资源包等）和 `bamboo.toml` 的高级项都从
/// 文件来，和命令行版同一套规则；再盖上界面的值。白名单开关和挂机时限例外：开服期间的命令会
/// 改写它们，以文件为准。
///
/// Check the settings before a launch and return the server directory, its two files and the
/// settings to start with. The files are the base: official keys without UI and the advanced
/// `bamboo.toml` keys come from there, by the CLI's rules; the UI values go on top. The whitelist
/// switch and the idle timeout follow the file, because commands rewrite them while running.
fn launch_files(host: &AppHandle, settings: &ServerSettings) -> Answer<Launch> {
    // 界面也会校验，但设置文件是用户可以手改的，这里再拦一次。
    settings.validate()?;
    // 名单目录用 APP 自己的数据目录，不用前端传来的展示字符串。
    let directory = host::server_directory(host)?;
    let files = mc_bamboo_server::config_files::read(&directory).map_err(|error| {
        text!(
            "读取配置文件失败：{error}",
            "Cannot read the settings: {error}"
        )
    })?;
    let settings = settings.with_command_writes(&files);
    if ServerSettings::from_files(&files, &directory.display().to_string()) != settings {
        return Err(text!(
            "服务器配置已有更新。请到设置页点「重新读取」，核对后再启动。",
            "The settings files have changed. Reload them on the settings page and check them \
             before starting."
        ));
    }
    Ok(Launch {
        directory,
        files,
        settings,
    })
}

/// 进程内重起时重新组装配置要用的东西。 / What an in-process restart rebuilds the config from.
struct Rebuild {
    plugins: PathBuf,
    settings: ServerSettings,
    directory: PathBuf,
}

/// 跑服务端；插件开发重启时在本进程里换一代：重读配置文件，监听套接字照用，库拷到新路径
/// 再装（旧映像留在内存里，只限开发用）。
///
/// Run the server; on a plugin dev restart start a new generation in this process: reread
/// the config files, keep the listener, and load fresh library copies (old images stay
/// mapped; development only).
async fn serve(
    mut server: Server,
    mut stopped: oneshot::Receiver<()>,
    app: &AppHandle,
    backend: &Arc<Backend>,
    rebuild: Rebuild,
) -> Stopped {
    let cx = Context { host: app, backend };
    let mut settings = rebuild.settings;
    loop {
        let in_use = server.handle().settings_in_use();
        let outcome = run_generation(server, &mut stopped, app, backend).await;
        let Stopped::DevRestart(restart) = outcome else {
            return outcome;
        };
        let files = match mc_bamboo_server::config_files::read(&rebuild.directory) {
            Ok(files) => files,
            Err(error) => {
                warn!(%error, "plugin dev restart: cannot read the config files, stopping");
                stayed_down(cx).await;
                return Stopped::Failed;
            }
        };
        // 这一代开着服时用上的，下一代接着用。 / What this generation took up goes on.
        settings = settings.with_in_use(&in_use.borrow());
        let mut config = settings.to_server_config(&files, &rebuild.directory);
        config.plugins_directory = Some(rebuild.plugins.clone());
        match restart.into_server(config) {
            Ok(mut next) => {
                next.enable_tick_metrics();
                next.started_by(host::WHO);
                let controller = &backend.server;
                let mut running = controller.running.lock().await;
                let Some(current) = running
                    .as_mut()
                    .filter(|server| server.server_task.id() == task::id())
                else {
                    // A stop took the server while this generation was being assembled.
                    return Stopped::Normal;
                };
                current.handle = next.handle();
                current.settings.clone_from(&settings);
                controller.update(app, |status| {
                    let before = status.started_at_ms.unwrap_or_default();
                    status.started_at_ms = Some(next_start(before, now_ms()));
                });
                info!("plugin dev restart: the server restarted in this process");
                server = next;
            }
            Err(error) => {
                warn!(%error, "plugin dev restart: the new configuration is invalid, stopping");
                stayed_down(cx).await;
                return Stopped::Failed;
            }
        }
    }
}

/// 为了重启停下，却没能再开起来：记进大事记，提醒留到下次开服。
/// Stopped in order to restart, but did not come back: recorded in the timeline, and shown until
/// the next start.
async fn stayed_down(cx: Context<'_>) {
    if let Ok(timeline) = cx.backend.timeline(cx.host) {
        let timeline = timeline.clone();
        let _ = task::spawn_blocking(move || timeline.stayed_down()).await;
    }
}

/// 游戏端口监听不了时，说清是哪个端口、多半是什么原因、去哪改；其余情况留系统原文。
///
/// Why the game port cannot be opened and where to change it; anything else keeps the system's
/// own wording.
fn listen_error(host: &str, port: u16, error: &std::io::Error) -> Text {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::AddrInUse => text!(
            "端口 {port} 已被占用，可能另一个 Bamboo 或 Minecraft 服务端还开着。\
             先关掉它，或者到设置里换一个端口。",
            "Port {port} is already in use, perhaps by another Bamboo or Minecraft server. \
             Close it, or pick another port in the settings."
        ),
        ErrorKind::AddrNotAvailable => text!(
            "这台机器没有 {host} 这个地址。请到设置里把监听地址改成 0.0.0.0，\
             公网 IP 和域名不用填在这里。",
            "This machine has no address {host}. Set the listening address to 0.0.0.0 in the \
             settings; public IPs and domain names do not go there."
        ),
        ErrorKind::PermissionDenied => text!(
            "系统不让使用端口 {port}：它可能被系统保留，1024 以下的端口还要管理员权限。\
             请到设置里换一个端口。",
            "The system refuses port {port}: it may be reserved, and ports below 1024 need \
             administrator rights. Pick another port in the settings."
        ),
        _ => text!(
            "无法监听 {host}:{port}：{error}",
            "Cannot listen on {host}:{port}: {error}"
        ),
    }
}

/// 让服务端停下，等它存完，返回哪里没停好。
/// Tell the server to stop, wait for its save and return what went wrong.
async fn finish_server(
    stop: oneshot::Sender<()>,
    task: JoinHandle<Option<ProblemKind>>,
) -> Option<Problem> {
    let _ = stop.send(());
    let kind = task.await.unwrap_or_else(|error| {
        warn!(%error, "server task ended abnormally");
        Some(ProblemKind::Failed)
    });
    kind.map(Problem::now)
}

/// 问系统出门走哪块网卡。UDP 的 connect 只选路由，不发包；公网或虚拟网段的地址不给出，免得误导。
/// Ask the OS which interface routes outward; connecting a UDP socket sends nothing.
fn lan_address(listening: SocketAddr) -> Option<String> {
    if !listening.ip().is_unspecified() {
        return None;
    }
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    // 192.0.2.0/24 是文档保留网段。
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(own) if own.ip().is_private() => {
            Some(format!("{}:{}", own.ip(), listening.port()))
        }
        _ => None,
    }
}

/// 跑一代服务端，推实况的任务跟着它生灭。
/// Run one generation of the server; the tasks that push live data live and die with it.
async fn run_generation(
    server: Server,
    stopped: &mut oneshot::Receiver<()>,
    app: &AppHandle,
    backend: &Arc<Backend>,
) -> Stopped {
    let handle = server.handle();
    let mut events = handle.subscribe();
    let mut following = JoinSet::new();
    following.spawn(live::follow(
        app.clone(),
        Arc::clone(backend),
        handle.clone(),
    ));
    following.spawn(api::world::follow(
        app.clone(),
        Arc::clone(backend),
        handle.clone(),
    ));
    {
        let (app, backend, handle) = (app.clone(), Arc::clone(backend), handle.clone());
        following.spawn(async move {
            let cx = Context {
                host: &app,
                backend: &backend,
            };
            backend.server.follow_settings(cx, &handle).await;
        });
    }
    let serving = server.run_until_stopped(async {
        let _ = stopped.await;
    });
    tokio::pin!(serving);
    loop {
        tokio::select! {
            outcome = &mut serving => return outcome,
            event = events.recv() => match event {
                Ok(ServerEvent::PlayerLeft(_) | ServerEvent::LoginEnded(_))
                | Err(RecvError::Lagged(_)) => {
                    if handle.online_players().is_empty() {
                        restart_if_planned(app, backend);
                    }
                }
                Ok(ServerEvent::PlayerJoined(_)) => {}
                Err(RecvError::Closed) => return serving.await,
            },
        }
    }
}

/// 有安排好的重启就在后台做：它要先停下这个服务端，不能在服务端自己的任务里等。
/// Do a planned restart in the background: it stops this server first, so the server's own task
/// must not wait for it.
fn restart_if_planned(app: &AppHandle, backend: &Arc<Backend>) {
    if !std::mem::take(&mut backend.server.status().restart_planned) {
        return;
    }
    let (app, backend) = (app.clone(), Arc::clone(backend));
    task::spawn(async move {
        let cx = Context {
            host: &app,
            backend: &backend,
        };
        backend.server.planned_restart(cx).await;
    });
}

// The web UI uses this as a generation ID as well as the uptime origin.
fn next_start(previous: u64, now: u64) -> u64 {
    now.max(previous.saturating_add(1))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_server::ServerConfig;
    use tokio::task::yield_now;

    use super::*;

    /// 一个已经停了的服务端留下的那一项，或者一个还在运行的。
    async fn entry(server_task: JoinHandle<Option<ProblemKind>>) -> RunningServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server::new(listener, ServerConfig::default()).unwrap();
        RunningServer {
            plugins_directory: PathBuf::from("plugins"),
            settings: ServerSettings::default(),
            handle: server.handle(),
            stop: oneshot::channel().0,
            server_task,
        }
    }

    /// 等到有人放手才结束的任务，用来当还在运行的服务端。
    /// A task that ends when its sender is dropped, standing in for a running server.
    fn running_task() -> (oneshot::Sender<()>, JoinHandle<Option<ProblemKind>>) {
        let (hold, wait) = oneshot::channel();
        let task = task::spawn(async {
            let _ = wait.await;
            None
        });
        (hold, task)
    }

    async fn ended_task() -> JoinHandle<Option<ProblemKind>> {
        let task = task::spawn(async { None });
        while !task.is_finished() {
            yield_now().await;
        }
        task
    }

    #[test]
    fn restart_timestamp_advances_even_if_the_clock_stalls_or_moves_backwards() {
        assert_eq!(next_start(123, 123), 124);
        assert_eq!(next_start(123, 120), 124);
        assert_eq!(next_start(123, 456), 456);
    }

    #[tokio::test]
    async fn host_exit_waits_for_the_save_and_allows_the_task_to_retire() {
        let controller = Arc::new(ServerController::default());
        let retiring = controller.clone();
        let (stop, signal) = oneshot::channel();
        let (saving, started) = oneshot::channel();
        let (saved, finish) = oneshot::channel();
        let task = task::spawn(async move {
            signal.await.unwrap();
            saving.send(()).unwrap();
            finish.await.unwrap();
            // The real task checks the generation under this lock on return.
            assert!(retiring.running.lock().await.is_none());
            None
        });
        let mut instance = entry(task).await;
        instance.stop = stop;
        *controller.running.lock().await = Some(instance);
        let exiting = controller.clone();
        let exit = task::spawn(async move { exiting.shutdown().await });
        started.await.unwrap();
        assert!(!exit.is_finished());
        assert!(controller.exiting.load(Ordering::Acquire));
        saved.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), exit)
            .await
            .unwrap()
            .unwrap();
        assert!(controller.running.lock().await.is_none());
        controller.shutdown().await;
    }

    #[tokio::test]
    async fn host_exit_waits_for_an_archive_or_an_already_started_save() {
        for backup in [true, false] {
            let controller = ServerController::default();
            let lock = if backup {
                &*controller.backup
            } else {
                &controller.saving
            };
            let in_progress = lock.lock().await;
            let exit = controller.shutdown();
            tokio::pin!(exit);
            tokio::select! {
                biased;
                _ = &mut exit => panic!("exited during pending save"),
                _ = yield_now() => {}
            }
            drop(in_progress);
            exit.await;
        }
    }

    #[tokio::test]
    async fn commands_are_refused_without_a_running_server() {
        let controller = ServerController::default();
        assert!(controller.run_command("list").await.is_err());
        assert!(controller.run_command("   ").await.is_err());

        // 自己结束了的服务端也不算运行，命令同样发不出去。
        controller.status().state = State::Running;
        *controller.running.lock().await = Some(entry(ended_task().await).await);
        assert!(controller.run_command("list").await.is_err());

        // 多行输入不收：控制台一次只执行一行。
        let (_hold, task) = running_task();
        *controller.running.lock().await = Some(entry(task).await);
        assert!(controller.run_command("say a\nstop").await.is_err());
    }

    /// 端口真的被占时，提示里要有端口号、可能的原因和去哪改，而不是系统原文。
    ///
    /// A port that is really taken names the port, the likely cause and where to change it.
    #[tokio::test]
    async fn a_taken_port_says_which_one_and_where_to_change_it() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();
        let error = TcpListener::bind(("127.0.0.1", port)).await.unwrap_err();
        let text = listen_error("127.0.0.1", port, &error).to_string();
        for expected in [
            &format!("端口 {port} 已被占用"),
            &format!("Port {port} is already in use"),
            "另一个 Bamboo",
            "设置里换一个端口",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("os error"), "{text}");

        // 把公网 IP 填进监听地址：192.0.2.0/24 是文档保留网段，哪台机器都没有。
        let error = TcpListener::bind(("192.0.2.1", 0)).await.unwrap_err();
        let text = listen_error("192.0.2.1", 25565, &error).to_string();
        assert!(
            text.contains("192.0.2.1") && text.contains("0.0.0.0"),
            "{text}"
        );
    }

    #[test]
    fn lan_address_is_only_offered_when_every_interface_listens() {
        assert_eq!(lan_address("127.0.0.1:25565".parse().unwrap()), None);
        assert_eq!(lan_address("192.168.1.5:25565".parse().unwrap()), None);
        if let Some(address) = lan_address("0.0.0.0:25565".parse().unwrap()) {
            assert!(address.ends_with(":25565") && !address.starts_with("0.0.0.0"));
        }
    }

    #[tokio::test]
    async fn server_that_ended_on_its_own_does_not_count_as_running() {
        let (_hold, task) = running_task();
        assert!(alive(&Some(entry(task).await)).is_some());
        assert!(alive(&Some(entry(ended_task().await).await)).is_none());
    }

    #[test]
    fn a_stopped_server_forgets_its_address_but_keeps_the_problem() {
        let problem = Problem::now(ProblemKind::Unsaved);
        let mut status = Status {
            state: State::Running,
            address: Some("127.0.0.1:25565".parse().unwrap()),
            waiting: vec!["motd".into()],
            ..Status::default()
        };
        let view = serde_json::to_value(status.snapshot()).unwrap();
        assert_eq!(view["state"], "running");
        assert_eq!(view["waiting"], serde_json::json!(["motd"]));
        status = Status::stopped(Some(problem));
        let view = serde_json::to_value(status.snapshot()).unwrap();
        assert_eq!(
            (&view["state"], &view["address"]),
            (&"stopped".into(), &serde_json::Value::Null)
        );
        assert_eq!(view["problem"]["kind"], "unsaved");
        assert!(view["problem"]["atMs"].as_u64().unwrap() > 0);
    }
}
