//! 测试世界本身：推进、重启、关闭，和插件出错的账。
//! The test world itself: ticking, restarting, closing, and the account of plugin errors.

use crate::{
    EventOutcome, Log, Mode, Player, PluginFailure, WorldBuilder,
    builder::{Entry, Kept},
    claims::Claim,
    core::{Connected, Core},
    engine::{Engine, Failure, Progress},
    logs,
};
use mc_bamboo_plugin::HookTable;
use mc_bamboo_protocol::packet::play::PlayRequest;
use std::{
    cell::{Ref, RefCell, RefMut},
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// 进程内的测试世界。退出作用域时关服、停用插件；插件在测试里出过错的话，这时让测试失败。
///
/// An in-process test world. Leaving scope shuts it down and disables the plugins, and fails the
/// test if a plugin erred meanwhile.
pub struct World {
    pub(crate) id: u64,
    core: RefCell<Option<Box<Core>>>,
    /// 旧写法的世界没有，在调用的线程上推进。 / Absent for older worlds, ticked by the caller.
    engine: Option<Engine>,
    pub(crate) hooks: Option<HookTable>,
    builder: WorldBuilder,
    root: Arc<tempfile::TempDir>,
    directories: Vec<PathBuf>,
    events: Arc<Mutex<Vec<EventOutcome>>>,
    report: Option<mc_bamboo_plugin::Report>,
    claim: Option<Claim>,
    sink: logs::Sink,
    captured: bool,
    pub(crate) strict: bool,
    /// 重启之前出的错。 / Errors from before a restart.
    past: RefCell<Vec<PluginFailure>>,
    /// 已经认下的：错误次数和停用没有。 / Accepted so far: error count and disabling.
    accepted: RefCell<HashMap<String, (u64, bool)>>,
    /// 多岛时下一名新玩家放在第几个位置。 / Position index of the next new player.
    pub(crate) placed: usize,
}

/// [`WorldBuilder`] 交来的零件。 / What the builder hands over.
pub(crate) struct Parts {
    pub(crate) builder: WorldBuilder,
    pub(crate) core: Core,
    pub(crate) hooks: Option<HookTable>,
    pub(crate) report: Option<mc_bamboo_plugin::Report>,
    pub(crate) engine: Option<Engine>,
    pub(crate) claim: Option<Claim>,
    pub(crate) root: Arc<tempfile::TempDir>,
    pub(crate) directories: Vec<PathBuf>,
    pub(crate) events: Arc<Mutex<Vec<EventOutcome>>>,
    pub(crate) sink: logs::Sink,
    pub(crate) captured: bool,
    pub(crate) strict: bool,
}

impl World {
    /// 创建用于静态登记和配置的构建器。 / Create a builder for registration and configuration.
    pub fn builder() -> WorldBuilder {
        WorldBuilder::default()
    }

    /// 装上一个插件，开一个单岛世界。要多岛、放配置、装几个插件时用 [`Self::builder`]。
    ///
    /// Open a single-island world with one plugin. Use [`Self::builder`] for several islands,
    /// configuration files or more plugins.
    #[track_caller]
    pub fn open(id: &str, entry: Entry) -> Self {
        let world = Self::builder().plugin(id, entry).build();
        world.unwrap_or_else(|error| panic!("{error}"))
    }

    /// 装上一个插件，在单岛和多岛里各跑一遍 `test`，每遍都是新世界。
    /// Run `test` with one plugin on a single island and again on several, each in a new world.
    #[track_caller]
    pub fn both_modes(id: &str, entry: Entry, test: impl FnMut(&mut World)) {
        Self::builder().plugin(id, entry).both_modes(test);
    }

    pub(crate) fn assemble(parts: Parts) -> Self {
        static NEXT_WORLD: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT_WORLD.fetch_add(1, Ordering::Relaxed),
            core: RefCell::new(Some(Box::new(parts.core))),
            engine: parts.engine,
            hooks: parts.hooks,
            builder: parts.builder,
            root: parts.root,
            directories: parts.directories,
            events: parts.events,
            report: parts.report,
            claim: parts.claim,
            sink: parts.sink,
            captured: parts.captured,
            strict: parts.strict,
            past: RefCell::default(),
            accepted: RefCell::default(),
            placed: 0,
        }
    }

    pub(crate) fn builder_ref(&self) -> &WorldBuilder {
        &self.builder
    }

    pub(crate) fn sink(&self) -> &logs::Sink {
        &self.sink
    }

    pub(crate) fn mode(&self) -> Mode {
        self.builder.mode
    }

    pub(crate) fn core(&self) -> Ref<'_, Core> {
        Ref::map(self.core.borrow(), |core| {
            core.as_deref().expect("the world is running")
        })
    }

    pub(crate) fn core_mut(&self) -> RefMut<'_, Core> {
        RefMut::map(self.core.borrow_mut(), |core| {
            core.as_deref_mut().expect("the world is running")
        })
    }

    /// 在世界线程上做一件可能进到插件里的事。`what` 是卡死时报错里的那半句。
    /// Do something that may enter plugin code on the world thread. `what` completes the message
    /// should it hang.
    #[track_caller]
    pub(crate) fn drive<R: Send + 'static>(
        &mut self,
        what: &str,
        job: impl FnOnce(&mut Core, &Progress) -> R + Send + 'static,
    ) -> R {
        let Some(engine) = &self.engine else {
            return job(&mut self.core_mut(), &Progress::default());
        };
        let taken = self.core.borrow_mut().take();
        let mut core = taken.expect("the world is running");
        let limit = self.builder.hang_limit_value();
        let inside = inside(self.hooks.as_ref());
        let done = engine.run(limit, inside, move |progress| {
            match catch_unwind(AssertUnwindSafe(|| job(&mut core, progress))) {
                Ok(result) => Ok((core, result)),
                Err(panic) => {
                    // 半途停下的世界不能再正常关闭。 / A world stopped midway cannot close.
                    std::mem::forget(core);
                    Err(panic)
                }
            }
        });
        match done {
            Ok(Ok((core, result))) => {
                *self.core.borrow_mut() = Some(core);
                result
            }
            Ok(Err(panic)) | Err(Failure::Panicked(panic)) => {
                self.abandon();
                resume_unwind(panic)
            }
            Err(Failure::Stuck) => panic!("{}", self.stuck(what)),
        }
    }

    /// 插件还在那个回不来的世界里，别再给别的世界。
    /// The plugins are still in a world that is not coming back; keep them from others.
    fn abandon(&mut self) {
        if let Some(claim) = self.claim.take() {
            claim.abandon();
        }
    }

    /// 世界卡死了：说清楚是谁，插件也别再借给别的世界。
    /// The world hangs: name the culprit and keep its plugins from other worlds.
    fn stuck(&mut self, what: &str) -> String {
        self.abandon();
        let running = self.hooks.iter().flat_map(HookTable::running);
        let running = mc_bamboo_plugin::describe(running);
        let limit = self.builder.hang_limit_value();
        let culprit = if running.is_empty() {
            "No plugin callback is running, so the world itself is stuck".to_owned()
        } else {
            format!("Not returned yet: {running}")
        };
        format!(
            "the world hung for {limit:?} while {what}. {culprit}. Usual causes: a lock held while \
             calling the host, an endless loop, or waiting in a callback for something only the \
             next tick does. For a callback that is merely slow, raise `WorldBuilder::hang_limit`"
        )
    }

    /// 同步推进指定刻数，收集玩家输出，确认区块批次和传送。
    /// Advance the given number of ticks synchronously, collecting output and acknowledging
    /// batches and teleports.
    #[track_caller]
    pub fn tick(&mut self, ticks: usize) {
        self.drive("ticking", move |core, progress| {
            for _ in 0..ticks {
                core.tick();
                progress.step();
            }
        });
    }

    /// 一直推进到 `done` 成立，最多 `ticks` 刻，返回用了几刻；等不到就让测试失败，`what` 写等的是什么。
    /// Tick until `done` holds, at most `ticks` times, and return how many it took. Fails the test
    /// otherwise; `what` says what was awaited.
    #[track_caller]
    pub fn wait_until(
        &mut self,
        what: &str,
        ticks: usize,
        mut done: impl FnMut(&mut World) -> bool,
    ) -> usize {
        for passed in 0..=ticks {
            if done(self) {
                return passed;
            }
            if passed < ticks {
                self.tick(1);
            }
        }
        panic!("{what}: still not so after {ticks} ticks{}", self.trouble());
    }

    /// 推进到插件的后台任务（`run_async`）都做完、结果也回到了世界。
    /// Tick until the plugins' background tasks (`run_async`) are done and back in the world.
    #[track_caller]
    pub fn settle_background(&mut self) {
        let deadline = Instant::now() + self.builder.hang_limit_value();
        while let Some(waiting) = self.hooks.as_ref().map(HookTable::background)
            && waiting > 0
        {
            if Instant::now() >= deadline {
                let running =
                    mc_bamboo_plugin::describe(self.hooks.iter().flat_map(|h| h.running()));
                panic!("{waiting} background tasks did not finish; running: {running}");
            }
            self.tick(1);
            // 这里等的是别的线程，不是刻。 / This waits for other threads, not for ticks.
            std::thread::sleep(Duration::from_millis(1));
        }
        // 回到世界的那一步在下一刻执行。 / What came back runs in the next tick.
        self.tick(1);
    }

    /// 关服再开，存档、插件目录、OP 和封禁都留着。所有玩家下线，要重新 `join`。
    ///
    /// Shut the server down and start it again, keeping the save, plugin directories, operators
    /// and bans. Every player is gone and has to `join` again.
    #[track_caller]
    pub fn restart(&mut self) {
        assert!(
            self.strict,
            "`restart` needs plugins installed with `WorldBuilder::plugin`"
        );
        let admin = self.core().harness.admin();
        let mut players = std::mem::take(&mut self.core_mut().players);
        let failed = self.close();
        assert!(failed.is_none(), "{}", failed.unwrap_or_default());
        self.past.replace(self.failures());
        self.accepted.borrow_mut().clear();
        let next = self.builder.clone().open(Some(Kept {
            root: self.root.clone(),
            claim: self.claim.take(),
            admin,
        }));
        let mut next = next.unwrap_or_else(|error| panic!("after the restart: {error}"));
        for player in &mut players {
            player.client = None;
        }
        next.core_mut().players = players;
        std::mem::swap(&mut next.id, &mut self.id);
        next.past = std::mem::take(&mut self.past);
        next.placed = self.placed;
        next.sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .splice(
                0..0,
                std::mem::take(&mut *self.sink.lock().unwrap_or_else(PoisonError::into_inner)),
            );
        self.hooks = None;
        *self = next;
    }

    /// 这个插件的数据目录。 / A plugin's data directory.
    #[track_caller]
    pub fn directory(&self, plugin: &str) -> &Path {
        let index = self.builder.plugin_ids().position(|id| id == plugin);
        let index = index.unwrap_or_else(|| panic!("no plugin `{plugin}` in this world"));
        &self.directories[index]
    }

    /// 插件写的日志，和宿主提到这些插件的日志，按时间排。测试失败时它们也在输出里。
    /// What the plugins logged and what the host logged about them, in order. A failing test
    /// prints them as well.
    #[track_caller]
    pub fn logs(&self) -> Vec<Log> {
        assert!(
            self.captured,
            "logs are not captured: this process installed its own tracing subscriber first, or \
             the plugins were added with `register`"
        );
        self.sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 出过错或被停用的插件，不含 [`Self::expect_failures`] 已经认下的。
    /// Plugins that erred or were disabled, without what [`Self::expect_failures`] accepted.
    pub fn failures(&self) -> Vec<PluginFailure> {
        let accepted = self.accepted.borrow();
        let mut found = self.past.borrow().clone();
        for plugin in self.hooks.iter().flat_map(|hooks| hooks.plugins()) {
            let (errors, disabled) = (plugin.errors(), plugin.disabled());
            let (known, known_disabled) = accepted.get(plugin.id()).copied().unwrap_or_default();
            if errors > known || disabled && !known_disabled {
                found.push(PluginFailure {
                    plugin: plugin.id().to_owned(),
                    disabled: (disabled && !known_disabled).then(|| self.why_disabled(plugin)),
                    errors: errors - known,
                    last_error: plugin.last_error(),
                });
            }
        }
        found
    }

    /// 宿主只记「哪个回调 panic 了」，panic 说了什么在插件的日志里。
    /// The host only keeps which callback panicked; what the panic said is in the plugin's log.
    fn why_disabled(&self, plugin: &mc_bamboo_plugin::Plugin) -> String {
        let reason = plugin.failure().unwrap_or_else(|| "no reason given".into());
        let lines = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        let mut own = lines
            .iter()
            .rev()
            .filter(|line| line.own && line.plugin == plugin.id());
        match own.find(|line| line.text.starts_with("panicked at")) {
            Some(line) => format!("{reason}: {}", line.text),
            None => reason,
        }
    }

    /// 测的就是插件出错：取出到现在为止的错误并认下，之后再出错仍然让测试失败。
    /// 一个错误都没有时测试失败。
    ///
    /// The test is about a plugin failing: take the errors so far and accept them. Later ones
    /// still fail the test, and so does calling this when there are none.
    #[track_caller]
    pub fn expect_failures(&self) -> Vec<PluginFailure> {
        let failures = self.failures();
        assert!(!failures.is_empty(), "no plugin has failed");
        self.past.borrow_mut().clear();
        let mut accepted = self.accepted.borrow_mut();
        for plugin in self.hooks.iter().flat_map(|hooks| hooks.plugins()) {
            accepted.insert(plugin.id().to_owned(), (plugin.errors(), plugin.disabled()));
        }
        failures
    }

    /// 等不到东西时常常是插件出了错，把它接在报错后面。
    /// Something that never came is often a plugin that erred; append that to the message.
    pub(crate) fn trouble(&self) -> String {
        let failures = self.failures();
        if failures.is_empty() {
            return String::new();
        }
        let list: Vec<_> = failures.iter().map(ToString::to_string).collect();
        format!("; {}", list.join("; "))
    }

    /// 从目录装载的插件的状态快照，和服务端控制台、桌面端看到的是同一份。静态登记的世界
    /// 返回空表。
    /// Status snapshot of directory-loaded plugins, as the server console and the desktop
    /// see it. Empty for statically registered worlds.
    pub fn plugins(&self) -> Vec<mc_bamboo_plugin::PluginInfo> {
        self.report
            .as_ref()
            .map(mc_bamboo_plugin::Report::snapshot)
            .unwrap_or_default()
    }

    /// 取走已分发事件的结果，按分发完成顺序排列。
    /// Drain outcomes of dispatched events in completion order.
    pub fn take_events(&mut self) -> Vec<EventOutcome> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    pub(crate) fn owns(&self, player: Player) -> bool {
        player.world == self.id
    }

    /// 这名玩家的把手属于这个世界。 / Whether this player's handle is from this world.
    #[track_caller]
    pub(crate) fn player(&self, player: Player) -> Ref<'_, Connected> {
        assert!(self.owns(player), "this player joined another world");
        Ref::map(self.core(), |core| &core.players[player.index])
    }

    /// 送出请求；没送成时返回原因。 / Send a request, or say why it could not be sent.
    pub(crate) fn try_send(&self, player: Player, request: PlayRequest) -> Result<(), String> {
        if !self.owns(player) {
            return Err("this player joined another world".into());
        }
        let mut core = self.core_mut();
        let Core {
            harness, players, ..
        } = &mut *core;
        let connected = &mut players[player.index];
        if let PlayRequest::MovePlayer {
            position: Some(_),
            on_ground,
            ..
        } = request
        {
            connected.still = 0;
            connected.on_ground = on_ground;
        }
        let sent = connected
            .client
            .as_ref()
            .is_some_and(|client| harness.request(client, request));
        if sent {
            return Ok(());
        }
        let alive = connected
            .client
            .as_ref()
            .is_some_and(|client| !client.is_closed());
        let (used, limit) = harness.backlog();
        Err(if alive && used >= limit {
            format!("{used} requests are waiting already; tick the world between them")
        } else {
            connected.gone()
        })
    }

    /// 送不出去时返回假，把原因印进测试输出。 / False when it cannot be sent, printing why.
    pub(crate) fn send(&self, player: Player, request: PlayRequest) -> bool {
        let sent = self.try_send(player, request);
        if let Err(reason) = &sent {
            println!("request not sent: {reason}");
        }
        sent.is_ok()
    }

    /// 送不出去时让测试失败。 / Fail the test when it cannot be sent.
    #[track_caller]
    pub(crate) fn must(&self, player: Player, request: PlayRequest) {
        if let Err(reason) = self.try_send(player, request) {
            panic!("{reason}");
        }
    }

    /// 关掉世界，已经关了就什么都不做。返回没关成的原因。
    /// Close the world unless it already is. Returns why it could not close.
    fn close(&mut self) -> Option<String> {
        let core = self.core.get_mut().take()?;
        let Some(engine) = &self.engine else {
            drop(core);
            return None;
        };
        let limit = self.builder.hang_limit_value();
        let inside = inside(self.hooks.as_ref());
        match engine.run(limit, inside, move |_| drop(core)) {
            Ok(()) => None,
            Err(Failure::Stuck) => Some(self.stuck("shutting down")),
            Err(Failure::Panicked(_)) => {
                self.abandon();
                Some("the world panicked while shutting down".into())
            }
        }
    }
}

/// 有没有插件的回调还没回来。 / Whether a plugin callback is still out.
fn inside(hooks: Option<&HookTable>) -> impl Fn() -> bool {
    move || hooks.is_some_and(|hooks| hooks.running().next().is_some())
}

impl Drop for World {
    fn drop(&mut self) {
        let hung = self.close();
        logs::detach(&self.sink);
        if !self.strict {
            return;
        }
        let mut complaints: Vec<_> = hung.into_iter().collect();
        if !self.builder.allow_failures {
            complaints.extend(self.failures().iter().map(ToString::to_string));
        }
        if complaints.is_empty() {
            return;
        }
        let complaints = complaints.join("\n");
        if std::thread::panicking() {
            println!("also during this test: {complaints}");
        } else {
            panic!(
                "{complaints}\nIf the test is about this failure, call `world.expect_failures()`; \
                 `WorldBuilder::allow_failures` turns the check off"
            );
        }
    }
}
