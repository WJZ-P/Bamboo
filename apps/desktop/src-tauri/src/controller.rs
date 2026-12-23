//! 在桌面应用进程里启动和停止服务端，并把状态变化推送给界面。

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use crate::host::{AppHandle, emit};
use mc_bamboo_server::{
    GAME_VERSION, PROTOCOL_VERSION, PlayerInfo, RosterChange, Server, ServerEvent, ServerHandle,
    dev_restart::Stopped,
};
use serde::Serialize;
use tokio::task::{self, JoinHandle};
use tokio::{
    net::TcpListener,
    sync::{Mutex, broadcast::error::RecvError, oneshot},
};
use tracing::{info, warn};

use crate::{metrics::MetricsSample, plugins::PluginsView, settings::ServerSettings};

/// 服务端状态变化时发给界面的事件名。
const STATE_EVENT: &str = "bamboo://state";
/// 在线玩家变化时发给界面的事件名。
const PLAYERS_EVENT: &str = "bamboo://players";

/// 启动时最多等世界打开这么久，过了就先显示运行中。
/// The longest a start waits for the world to open before it shows as running.
const WORLD_OPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// 改名单最多等世界线程这么久：正版服查一个没见过的名字要联网。
/// How long a list change waits for the world thread; looking up a new name goes online.
const ROSTER_WAIT: std::time::Duration = std::time::Duration::from_secs(45);

struct RunningServer {
    address: SocketAddr,
    /// 启动时选定的目录，整个运行期间（包括开发重启）保持不变。
    plugins_directory: PathBuf,
    started_at_ms: u64,
    max_players: u32,
    /// 和 started_at_ms 一起在 running 锁内更新。 / Replaced with the timestamp under one lock.
    handle: ServerHandle,
    stop: oneshot::Sender<()>,
    server_task: JoinHandle<()>,
}

/// 真正还在运行的服务端。世界线程崩溃时服务端会自己结束，这时还没有人调用 `stop`，
/// 那一项还留在 `running` 里，但已经不算运行了。
fn alive(running: &Option<RunningServer>) -> Option<&RunningServer> {
    running
        .as_ref()
        .filter(|server| !server.server_task.is_finished())
}

/// 界面显示用的玩家信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerView {
    name: String,
    uuid: String,
}

impl From<PlayerInfo> for PlayerView {
    fn from(player: PlayerInfo) -> Self {
        Self {
            name: player.name,
            uuid: player.uuid,
        }
    }
}

/// 某一时刻的服务端状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSnapshot {
    running: bool,
    address: Option<String>,
    /// 监听所有网卡时，这台机器的局域网地址（带端口）。 / LAN address when bound to every interface.
    lan_address: Option<String>,
    started_at_ms: Option<u64>,
    max_players: Option<u32>,
    players: Vec<PlayerView>,
    /// 上一次停下得不正常：没存完，或者出错自己停了。下次启动时清掉。
    /// The last run ended badly; cleared by the next start.
    problem: Option<Problem>,
    /// Bamboo 自己的版本，和 `--version` 打印的一样。
    bamboo_version: &'static str,
    game_version: &'static str,
    protocol_version: i32,
}

/// 服务器停下得不正常。 / The server did not stop cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Problem {
    /// 停下了，但有东西没存进盘里。 / Stopped with something not saved.
    Unsaved,
    /// 出错自己停了。 / Stopped because of a failure.
    Failed,
}

/// 上一次停得正不正常，运行的任务写，快照读。
/// How the last run ended: written by the server task, read by snapshots.
type LastProblem = Arc<std::sync::Mutex<Option<Problem>>>;

fn problem_of(last: &LastProblem) -> Option<Problem> {
    *last
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set_problem(last: &LastProblem, problem: Option<Problem>) {
    *last
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = problem;
}

/// 持有运行中的服务端。同一时间最多只有一个。
/// `force_handle` 在第一次优雅停止期间留着句柄，让第二次按停止能强制退出。
#[derive(Default)]
pub struct ServerController {
    running: Arc<Mutex<Option<RunningServer>>>,
    force_handle: Mutex<Option<ServerHandle>>,
    problem: LastProblem,
    exiting: AtomicBool,
    // Held until an explicit stop has finished saving, even though the
    // running slot is already empty during the save.
    saving: Mutex<()>,
    backup: Arc<Mutex<()>>,
    verification: Arc<Mutex<()>>,
}

impl ServerController {
    /// Sample the active generation without keeping a server alive or
    /// waiting for startup/shutdown. The metrics thread only holds a weak ref.
    pub fn server_reader(&self) -> impl Fn(&mut MetricsSample) + Send + 'static {
        let source = Arc::downgrade(&self.running);
        move |sample| {
            let Some(source) = source.upgrade() else {
                return;
            };
            if let Ok(running) = source.try_lock()
                && let Some(running) = alive(&running)
            {
                sample.read_server(&running.handle);
            }
        }
    }

    pub async fn snapshot(&self) -> ServerSnapshot {
        self.snapshot_with(alive(&*self.running.lock().await))
    }

    fn snapshot_with(&self, running: Option<&RunningServer>) -> ServerSnapshot {
        snapshot_of(running, problem_of(&self.problem))
    }

    pub async fn start(
        &self,
        app: &AppHandle,
        settings: &ServerSettings,
    ) -> Result<ServerSnapshot, String> {
        self.launch(app, settings, None).await
    }

    /// `before` 是重启时停服没停干净留下的问题，开起来之后照样要让人看见。
    ///
    /// `before` is what went wrong in the stop of a restart; it must still be seen afterwards.
    async fn launch(
        &self,
        app: &AppHandle,
        settings: &ServerSettings,
        before: Option<Problem>,
    ) -> Result<ServerSnapshot, String> {
        let mut running = self.running.lock().await;
        if self.exiting.load(Ordering::Acquire) {
            return Err("应用正在退出".into());
        }
        if self.backup.try_lock().is_err() {
            return Err("正在备份或恢复世界，等它做完再开服。".into());
        }
        if self.force_handle.lock().await.is_some() {
            return Err("服务器正在存盘，请稍后再试。".into());
        }
        if alive(&running).is_some() {
            return Err("服务器已经在运行了".to_owned());
        }
        running.take();
        let (directory, files, settings) = launch_files(app, settings)?;
        let host = settings.host.trim();
        let listener = TcpListener::bind(format!("{host}:{}", settings.port))
            .await
            .map_err(|error| listen_error(host, settings.port, &error))?;
        let address = listener
            .local_addr()
            .map_err(|error| format!("读取监听地址失败：{error}"))?;
        let plugins = crate::plugins::directory(&directory)?;
        let max_players = settings.max_players;
        let mut config = settings.to_server_config(&files, &directory);
        config.plugins_directory = Some(plugins.clone());
        let mut server =
            Server::new(listener, config).map_err(|error| format!("服务器没能启动：{error}"))?;
        server.enable_tick_metrics();
        let handle = server.handle();

        let (stop, stopped) = oneshot::channel::<()>();
        let (ended, mut failed) = oneshot::channel::<()>();
        let host = app.clone();
        let slot = Arc::downgrade(&self.running);
        let problem = Arc::clone(&self.problem);
        set_problem(&problem, before);
        let rebuild = Rebuild {
            plugins: plugins.clone(),
            directory,
            settings,
        };
        let server_task = task::spawn(async move {
            let last = match serve(server, stopped, &slot, &host, rebuild).await {
                Stopped::Unsaved => Some(Problem::Unsaved),
                Stopped::Failed => Some(Problem::Failed),
                Stopped::Normal | Stopped::DevRestart(_) => None,
            };
            set_problem(&problem, last);
            // `launch` may still be waiting for the world with the slot locked.
            let _ = ended.send(());
            // An explicit stop already took the entry and publishes its own final state.
            if let Some(slot) = slot.upgrade() {
                let mut running = slot.lock().await;
                if running
                    .as_ref()
                    .is_some_and(|s| s.server_task.id() == task::id())
                {
                    running.take();
                    emit_state(&host, &snapshot_of(None, last));
                }
            }
        });

        // 等世界真的打开再说「已启动」：打不开的话直接给出原因。开得特别久的不一直等。
        // Say "started" only once the world is open, and give the reason when it does not. A
        // very slow world is not waited for forever.
        tokio::select! {
            biased;
            () = handle.world_opened() => {}
            _ = &mut failed => {
                set_problem(&self.problem, before);
                return Err(handle.world_failure().unwrap_or_else(|| {
                    "服务器没能启动。控制台里的红字写着原因。".into()
                }));
            }
            () = tokio::time::sleep(WORLD_OPEN_WAIT) => {}
        }

        info!("Bamboo is listening on {address} for Minecraft {GAME_VERSION}");
        *running = Some(RunningServer {
            address,
            plugins_directory: plugins,
            started_at_ms: now_ms(),
            max_players,
            handle,
            stop,
            server_task,
        });

        let snapshot = self.snapshot_with(alive(&running));
        emit_state(app, &snapshot);
        Ok(snapshot)
    }

    pub async fn stop(&self, app: &AppHandle) -> ServerSnapshot {
        // 先把运行项摘出来就放掉锁，别在 `.await` 等服务端时一直占着：
        // 第二次按停止要能进来触发强制退出。
        // Take the running entry and drop the lock before awaiting, so a second
        // stop press can get in and force quit while the first one waits.
        let mut slot = self.running.lock().await;
        if let Some(server) = slot.take() {
            let _saving = self.saving.lock().await;
            // 优雅停止期间留着句柄，供第二次按停止强制退出。
            *self.force_handle.lock().await = Some(server.handle);
            drop(slot);
            // 接收端已经结束时发送会失败，那也正是我们要的结果。
            finish_server(server.stop, server.server_task).await;
            // Keep the stop notification ordered before a subsequent start.
            slot = self.running.lock().await;
            *self.force_handle.lock().await = None;
            info!("Bamboo stopped");
        } else if !self.exiting.load(Ordering::Acquire)
            && let Some(handle) = self.force_handle.lock().await.as_ref()
        {
            // 第二次按停止：不再等存盘，强制退出。
            handle.force_stop();
            warn!("forcing the server to quit before the world finished saving");
        }

        let snapshot = self.snapshot_with(None);
        emit_state(app, &snapshot);
        drop(slot);
        snapshot
    }

    /// 停服存盘，再按这份设置开服。整个过程在后端做完，发起的页面中途关掉也会开回来。
    /// 设置有问题时先报错，不会停下正在跑的服务器。
    ///
    /// Stop, save and start again without relying on the requesting page. Settings that could
    /// not start are refused before the running server is touched.
    pub async fn restart(
        &self,
        app: &AppHandle,
        settings: &ServerSettings,
    ) -> Result<ServerSnapshot, String> {
        launch_files(app, settings)?;
        if alive(&*self.running.lock().await).is_none() {
            return Err("服务器没有在运行".into());
        }
        let before = self.stop(app).await.problem;
        self.launch(app, settings, before).await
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
            finish_server(server.stop, server.server_task).await;
            info!("Bamboo stopped before host exit");
        }
    }

    /// Only back up the configured world. Transfer the exclusion guard to the
    /// worker so even a disconnected UI cannot race a new start against a ZIP.
    pub async fn create_backup(
        &self,
        app: &AppHandle,
        world: String,
    ) -> Result<mc_bamboo_server::backup::BackupInfo, String> {
        let guard = self
            .claim_stopped_world("请先停止服务器，等存盘完成后再备份。")
            .await?;
        let root = crate::settings::server_directory(app)?;
        task::spawn_blocking(move || {
            let _guard = guard;
            mc_bamboo_server::backup::create_if_current(&root, Some(&world))
        })
        .await
        .map_err(|e| format!("备份任务中断：{e}"))?
        .map_err(|e| e.to_string())
    }

    /// 占住停着的世界：拿着返回的锁，开服、备份、恢复都进不来。
    ///
    /// Claim the stopped world: no start, backup or restore gets in while the guard lives.
    async fn claim_stopped_world(
        &self,
        still_running: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        let guard = Arc::clone(&self.backup)
            .try_lock_owned()
            .map_err(|_| "正在备份或恢复世界，请等它做完。")?;
        if self.exiting.load(Ordering::Acquire) {
            return Err("应用正在退出".into());
        }
        let running = self.running.lock().await;
        if alive(&running).is_some() || self.force_handle.lock().await.is_some() {
            return Err(still_running.into());
        }
        Ok(guard)
    }

    /// 用一份备份换掉现在的世界，旧世界改名留在旁边。`world` 是确认框里写给用户看的那个
    /// 世界，和设置里现在的对不上就不动。锁交给干活的线程，网页关掉也不会放开服的进来。
    ///
    /// Swap a backup in for the current world, which is kept under a new name. `world` is the
    /// one the user confirmed; a different current setting refuses. The guard moves into the
    /// worker, so closing the page lets no start in.
    pub async fn restore_backup(
        &self,
        app: &AppHandle,
        name: String,
        world: String,
    ) -> Result<mc_bamboo_server::backup::RestoreInfo, String> {
        let guard = self
            .claim_stopped_world("请先停止服务器，等存盘完成后再恢复。")
            .await?;
        let root = crate::settings::server_directory(app)?;
        let done = task::spawn_blocking(move || {
            let _guard = guard;
            mc_bamboo_server::backup::restore(&root, &name, Some(&world))
        })
        .await
        .map_err(|e| format!("恢复任务中断：{e}"))?
        .map_err(|e| e.to_string())?;
        info!(world = %done.world, kept = ?done.kept, "world restored from a backup");
        Ok(done)
    }

    pub async fn list_backups(
        &self,
        app: &AppHandle,
    ) -> Result<Vec<mc_bamboo_server::backup::BackupInfo>, String> {
        let root = crate::settings::server_directory(app)?;
        task::spawn_blocking(move || mc_bamboo_server::backup::list(&root))
            .await
            .map_err(|e| format!("查询备份中断：{e}"))?
            .map_err(|e| e.to_string())
    }

    /// A read-only check can run on a live server. Serialize only checks,
    /// never stop/commands, even if the requesting tab is closed.
    pub async fn verify_backup(
        &self,
        app: &AppHandle,
        name: String,
    ) -> Result<mc_bamboo_server::backup::BackupCheck, String> {
        let guard = Arc::clone(&self.verification)
            .try_lock_owned()
            .map_err(|_| "正在校验另一份备份，请稍后重试。")?;
        let root = crate::settings::server_directory(app)?;
        task::spawn_blocking(move || {
            let _guard = guard;
            mc_bamboo_server::backup::verify(&root, &name)
        })
        .await
        .map_err(|e| format!("校验任务中断：{e}"))?
        .map_err(|e| e.to_string())
    }

    /// 四份管理名单。运行时问世界线程，先改 `change` 这一条；停着时只读看文件，改不了。
    ///
    /// The four admin lists. A running server applies `change` first; a stopped one only shows
    /// what the files hold.
    pub async fn rosters(
        &self,
        app: &AppHandle,
        change: Option<RosterChange>,
    ) -> Result<serde_json::Value, String> {
        let handle = alive(&*self.running.lock().await).map(|server| server.handle.clone());
        let Some(handle) = handle else {
            if change.is_some() {
                return Err("服务器没有在运行，启动之后才能改名单。".into());
            }
            let root = crate::settings::server_directory(app)?;
            return task::spawn_blocking(move || {
                let files = mc_bamboo_server::config_files::read(&root)
                    .map_err(|error| format!("读取配置文件失败：{error}"))?;
                Ok(mc_bamboo_server::saved_rosters(&root, &files))
            })
            .await
            .map_err(|error| format!("读取名单中断：{error}"))?;
        };
        if let Some(change) = &change {
            info!(?change, "changing an admin list from the panel");
        }
        match tokio::time::timeout(ROSTER_WAIT, handle.rosters(change)).await {
            Ok(Err(error)) if error == "Server stopped" => {
                Err("服务器正在停止，名单没有改。".into())
            }
            Ok(result) => result,
            Err(_) => {
                Err("服务器太忙，还没有回应。过一会儿重新打开这一页，看看改好了没有。".into())
            }
        }
    }

    /// 配置文件写坏时的出路：坏的改名留底，写一份默认的。只在停着时做。
    ///
    /// The way out of damaged settings files: keep them under another name and write defaults.
    /// Only while stopped.
    pub async fn reset_settings(&self, app: &AppHandle) -> Result<Vec<String>, String> {
        let _guard = self
            .claim_stopped_world("请先停止服务器，再重新生成配置文件。")
            .await?;
        let root = crate::settings::server_directory(app)?;
        let kept = mc_bamboo_server::config_files::reset_damaged(&root)
            .map_err(|error| error.to_string())?;
        warn!(
            ?kept,
            "damaged settings files were kept and replaced with defaults"
        );
        Ok(kept)
    }

    /// 把界面上输入的一行命令交给运行中的服务端，当成控制台输入执行。
    /// 先在日志里回显一行 `> 命令`，界面和 `logs/latest.log` 里都看得到发过什么；
    /// 命令自己的输出由世界线程打进日志。
    ///
    /// Run one line typed in the UI as server-console input. The line is echoed
    /// to the log as `> command` first, so both the UI and `logs/latest.log` show
    /// what was sent; the command's own feedback is logged by the world thread.
    pub async fn send_command(&self, command: &str) -> Result<(), String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("命令是空的".to_owned());
        }
        if command.contains(['\r', '\n']) {
            return Err("一次只能发一行命令".to_owned());
        }
        let running = self.running.lock().await;
        let Some(server) = alive(&running) else {
            return Err("服务器没有在运行，命令发不出去".to_owned());
        };
        info!("> {command}");
        if server.handle.console_command(command) {
            Ok(())
        } else {
            Err("服务器正在停止，命令没有送到".to_owned())
        }
    }

    #[cfg(feature = "desktop")]
    pub async fn plugins_directory(&self, app: &AppHandle) -> Result<PathBuf, String> {
        if let Some(server) = alive(&*self.running.lock().await) {
            return Ok(server.plugins_directory.clone());
        }
        crate::plugins::directory(&crate::settings::server_directory(app)?)
    }

    /// 插件页的内容：运行时是服务端发现和装载的结果，没运行时只读扫描 `plugins/`。
    ///
    /// The plugin page: the server's discovery and load result while running, otherwise a
    /// read-only scan of `plugins/`.
    pub async fn plugins(&self, app: &AppHandle) -> Result<PluginsView, String> {
        let running = self.running.lock().await;
        Ok(match alive(&running) {
            Some(server) => {
                let handle = &server.handle;
                PluginsView::new(
                    true,
                    handle.dev_restart_available(),
                    &server.plugins_directory,
                    handle.plugins(),
                )
            }
            None => {
                drop(running);
                let directory =
                    crate::plugins::directory(&crate::settings::server_directory(app)?)?;
                let scanned = task::spawn_blocking({
                    let directory = directory.clone();
                    move || mc_bamboo_server::try_scan_plugins(&directory)
                })
                .await
                .map_err(|error| format!("扫描插件任务中断：{error}"))?
                .map_err(|error| format!("扫描插件目录失败：{error}"))?;
                PluginsView::new(false, false, &directory, scanned)
            }
        })
    }

    #[cfg(feature = "desktop")]
    pub async fn set_plugins_directory(
        &self,
        app: &AppHandle,
        selected: Option<PathBuf>,
    ) -> Result<(), String> {
        let running = self.running.lock().await;
        if alive(&running).is_some() {
            return Err("请先停止服务器再更换插件目录".into());
        }
        crate::plugins::save_directory(
            &crate::settings::server_directory(app)?,
            selected.as_deref(),
        )
    }

    /// 插件开发重启：和在控制台输入 `plugins dev-restart` 同一条路。
    /// A plugin dev restart: the same path as typing `plugins dev-restart` on the console.
    pub async fn dev_restart(&self) -> Result<(), String> {
        let running = self.running.lock().await;
        let Some(server) = alive(&running) else {
            return Err("服务器没有在运行".to_owned());
        };
        let handle = &server.handle;
        if !handle.dev_restart_available() {
            return Err("没有装上的插件，不需要开发重启".to_owned());
        }
        info!("> {}", mc_bamboo_server::dev_restart::COMMAND);
        if handle.request_dev_restart() {
            Ok(())
        } else {
            Err("服务器正在停止，开发重启没有送到".to_owned())
        }
    }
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
fn launch_files(
    app: &AppHandle,
    settings: &ServerSettings,
) -> Result<
    (
        PathBuf,
        mc_bamboo_server::config_files::ConfigFiles,
        ServerSettings,
    ),
    String,
> {
    // 界面也会校验，但设置文件是用户可以手改的，这里再拦一次。
    settings.validate()?;
    // 名单目录用 APP 自己的数据目录，不用前端传来的展示字符串。
    let directory = crate::settings::server_directory(app)?;
    let files = mc_bamboo_server::config_files::read(&directory)
        .map_err(|error| format!("读取配置文件失败：{error}"))?;
    let settings = settings.with_command_writes(&files);
    if ServerSettings::from_files(&files, &directory.display().to_string()) != settings {
        return Err("服务器配置已有更新。请到设置页点「重新读取」，核对后再启动。".into());
    }
    Ok((directory, files, settings))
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
    slot: &Weak<Mutex<Option<RunningServer>>>,
    app: &AppHandle,
    rebuild: Rebuild,
) -> Stopped {
    loop {
        let outcome = run_generation(server, &mut stopped, app).await;
        let Stopped::DevRestart(restart) = outcome else {
            return outcome;
        };
        let files = match mc_bamboo_server::config_files::read(&rebuild.directory) {
            Ok(files) => files,
            Err(error) => {
                warn!(%error, "plugin dev restart: cannot read the config files, stopping");
                return Stopped::Failed;
            }
        };
        let mut config = rebuild
            .settings
            .with_command_writes(&files)
            .to_server_config(&files, &rebuild.directory);
        config.plugins_directory = Some(rebuild.plugins.clone());
        match restart.into_server(config) {
            Ok(mut next) => {
                next.enable_tick_metrics();
                let Some(slot) = slot.upgrade() else {
                    return Stopped::Normal;
                };
                let mut running = slot.lock().await;
                let Some(current) = running
                    .as_mut()
                    .filter(|s| s.server_task.id() == task::id())
                else {
                    // A stop took the server while this generation was being assembled.
                    return Stopped::Normal;
                };
                current.handle = next.handle();
                current.started_at_ms = next_start(current.started_at_ms, now_ms());
                emit_state(app, &snapshot_of(Some(current), None));
                info!("plugin dev restart: the server restarted in this process");
                server = next;
            }
            Err(error) => {
                warn!(%error, "plugin dev restart: the new configuration is invalid, stopping");
                return Stopped::Failed;
            }
        }
    }
}

/// 游戏端口监听不了时，说清是哪个端口、多半是什么原因、去哪改；其余情况留系统原文。
///
/// Why the game port cannot be opened and where to change it; anything else keeps the system's
/// own wording.
fn listen_error(host: &str, port: u16, error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::AddrInUse => format!(
            "端口 {port} 已被占用，可能另一个 Bamboo 或 Minecraft 服务端还开着。\
             先关掉它，或者到「设置 → 基本」换一个端口。"
        ),
        ErrorKind::AddrNotAvailable => format!(
            "这台机器没有 {host} 这个地址。请到「设置 → 基本」把监听地址改成 0.0.0.0，\
             公网 IP 和域名不用填在这里。"
        ),
        ErrorKind::PermissionDenied => format!(
            "系统不让使用端口 {port}：它可能被系统保留，1024 以下的端口还要管理员权限。\
             请到「设置 → 基本」换一个端口。"
        ),
        _ => format!("无法监听 {host}:{port}：{error}"),
    }
}

async fn finish_server(stop: oneshot::Sender<()>, task: JoinHandle<()>) {
    let _ = stop.send(());
    if let Err(error) = task.await {
        warn!(%error, "server task ended abnormally");
    }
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

fn snapshot_of(running: Option<&RunningServer>, problem: Option<Problem>) -> ServerSnapshot {
    ServerSnapshot {
        running: running.is_some(),
        address: running.map(|server| server.address.to_string()),
        lan_address: running.and_then(|server| lan_address(server.address)),
        started_at_ms: running.map(|server| server.started_at_ms),
        max_players: running.map(|server| server.max_players),
        players: running
            .map(|server| {
                let mut players = server.handle.online_players();
                players.sort_by(|left, right| left.name.cmp(&right.name));
                players.into_iter().map(PlayerView::from).collect()
            })
            .unwrap_or_default(),
        problem,
        bamboo_version: env!("CARGO_PKG_VERSION"),
        game_version: GAME_VERSION,
        protocol_version: PROTOCOL_VERSION,
    }
}

// Scope the subscription to one run: an old player event cannot overtake the next snapshot.
async fn run_generation(
    server: Server,
    stopped: &mut oneshot::Receiver<()>,
    app: &AppHandle,
) -> Stopped {
    let handle = server.handle();
    let mut events = handle.subscribe();
    let serving = server.run_until_stopped(async {
        let _ = stopped.await;
    });
    tokio::pin!(serving);
    loop {
        tokio::select! {
            outcome = &mut serving => return outcome,
            event = events.recv() => match event {
                Ok(ServerEvent::PlayerJoined(_) | ServerEvent::PlayerLeft(_)) | Err(RecvError::Lagged(_)) => emit_players(app, &handle),
                Err(RecvError::Closed) => return serving.await,
            },
        }
    }
}

// The web UI uses this as a generation ID as well as the uptime origin.
fn next_start(previous: u64, now: u64) -> u64 {
    now.max(previous.saturating_add(1))
}

fn emit_players(app: &AppHandle, handle: &ServerHandle) {
    let mut players = handle.online_players();
    players.sort_by(|left, right| left.name.cmp(&right.name));
    let players: Vec<PlayerView> = players.into_iter().map(PlayerView::from).collect();
    if let Err(error) = emit(app, PLAYERS_EVENT, players) {
        warn!(%error, "failed to send the player list to the window");
    }
}

fn emit_state(app: &AppHandle, snapshot: &ServerSnapshot) {
    if let Err(error) = emit(app, STATE_EVENT, snapshot) {
        warn!(%error, "failed to send the server state to the window");
    }
}

fn now_ms() -> u64 {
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
    async fn entry(server_task: JoinHandle<()>) -> RunningServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = Server::new(listener, ServerConfig::default()).unwrap();
        RunningServer {
            address,
            plugins_directory: PathBuf::from("plugins"),
            started_at_ms: 0,
            max_players: 20,
            handle: server.handle(),
            stop: oneshot::channel().0,
            server_task,
        }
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
        let running = controller.running.clone();
        let (stop, signal) = oneshot::channel();
        let (saving, started) = oneshot::channel();
        let (saved, finish) = oneshot::channel();
        let task = task::spawn(async move {
            signal.await.unwrap();
            saving.send(()).unwrap();
            finish.await.unwrap();
            // The real task checks the generation under this lock on return.
            assert!(running.lock().await.is_none());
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
        assert!(!controller.snapshot().await.running);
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
        assert!(controller.send_command("list").await.is_err());
        assert!(controller.send_command("   ").await.is_err());

        // 自己结束了的服务端也不算运行，命令同样发不出去。
        let ended = task::spawn(async {});
        while !ended.is_finished() {
            yield_now().await;
        }
        *controller.running.lock().await = Some(entry(ended).await);
        assert!(controller.send_command("list").await.is_err());

        // 多行输入不收：控制台一次只执行一行。
        let (_keep_running, wait) = oneshot::channel::<()>();
        *controller.running.lock().await = Some(
            entry(task::spawn(async {
                let _ = wait.await;
            }))
            .await,
        );
        assert!(controller.send_command("say a\nstop").await.is_err());
    }

    /// 端口真的被占时，提示里要有端口号、可能的原因和去哪改，而不是系统原文。
    ///
    /// A port that is really taken names the port, the likely cause and where to change it.
    #[tokio::test]
    async fn a_taken_port_says_which_one_and_where_to_change_it() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();
        let error = TcpListener::bind(("127.0.0.1", port)).await.unwrap_err();
        let text = listen_error("127.0.0.1", port, &error);
        assert!(text.contains(&format!("端口 {port} 已被占用")), "{text}");
        assert!(
            text.contains("另一个 Bamboo") && text.contains("设置 → 基本"),
            "{text}"
        );
        assert!(!text.contains("os error"), "{text}");

        // 把公网 IP 填进监听地址：192.0.2.0/24 是文档保留网段，哪台机器都没有。
        let error = TcpListener::bind(("192.0.2.1", 0)).await.unwrap_err();
        let text = listen_error("192.0.2.1", 25565, &error);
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
        let (_keep_running, wait) = oneshot::channel::<()>();
        let running = Some(
            entry(task::spawn(async {
                let _ = wait.await;
            }))
            .await,
        );
        assert!(snapshot_of(alive(&running), None).running);

        let ended = task::spawn(async {});
        while !ended.is_finished() {
            yield_now().await;
        }
        let running = Some(entry(ended).await);
        assert!(!snapshot_of(alive(&running), None).running);
    }
}
