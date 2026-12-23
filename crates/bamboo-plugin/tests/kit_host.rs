//! 不开世界，用一张假的宿主表核对：登记错误一次报全；控制台执行命令不会变成全服广播；任务和流程的
//! 闭包不管走哪条路，都恰好释放一次；等信号的一步不管谁先到都只走一次。
//!
//! Without a world, on a made-up host table: registration mistakes are all reported at once, a
//! command from the console is no broadcast, closures of tasks and flows are freed exactly once on
//! every path, and a step waiting for a signal goes on once whoever comes first.
use bamboo_plugin::{Status, kit::Gone, prelude::*};
use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
};

static ONE_HOST: Mutex<()> = Mutex::new(());
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TASKS: Mutex<Vec<abi::Task>> = Mutex::new(Vec::new());
static DROPPED: AtomicU32 = AtomicU32::new(0);
static GONE: AtomicU32 = AtomicU32::new(0);
static BOOM: AtomicBool = AtomicBool::new(false);
static HANDLES: Mutex<Vec<Task>> = Mutex::new(Vec::new());
static SENT: Mutex<Vec<abi::Handle>> = Mutex::new(Vec::new());
/// 打开过的窗口的旗标。 / Flags of the windows opened.
static WINDOWS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// 每条命令根节点的执行函数和它的 `user`。 / Each root's handler and its `user`.
static ROOTS: Mutex<Vec<(abi::ParsedCommandFn, u64)>> = Mutex::new(Vec::new());

extern "C" fn log(_: u8, line: abi::Str) -> Status {
    let line = unsafe { line.as_str() }.unwrap().to_owned();
    LOG.lock().unwrap().push(line);
    Status::OK
}
extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
    Status::OK
}
extern "C" fn permission_node(_: abi::Str, level: u8) -> Status {
    if level <= 4 {
        Status::OK
    } else {
        Status::INVALID
    }
}
extern "C" fn permission_tree(
    _: u8,
    nodes: *const abi::CommandTreeNode,
    _: *const abi::Str,
    _: usize,
) -> Status {
    let root = unsafe { &*nodes };
    let call = root.execute.unwrap();
    ROOTS.lock().unwrap().push((call, root.user));
    Status::OK
}
extern "C" fn message(to: abi::Handle, _: abi::Str, _: u8) -> Status {
    SENT.lock().unwrap().push(to);
    Status::OK
}
extern "C" fn run_global(_: u32, task: abi::Task) -> Status {
    TASKS.lock().unwrap().push(task);
    Status::OK
}
extern "C" fn schedule(_: abi::TaskPlan, task: abi::Task, id: *mut abi::Handle) -> Status {
    TASKS.lock().unwrap().push(task);
    unsafe { *id = 1 };
    Status::OK
}
extern "C" fn cancel_task(_: abi::Handle, done: *mut u8) -> Status {
    unsafe { *done = 1 };
    Status::OK
}
extern "C" fn open_window(_: abi::Handle, spec: *const abi::WindowSpec, id: *mut i32) -> Status {
    WINDOWS.lock().unwrap().push(unsafe { (*spec).flags });
    unsafe { *id = 1 };
    Status::OK
}

type Entry = extern "C" fn() -> *const abi::PluginDescriptor;
/// 装上插件，返回描述符和装载的状态。 / Loads a plugin and returns its descriptor and the result.
fn load(entry: Entry) -> (&'static abi::PluginDescriptor, Status) {
    load_at(entry, "/tmp")
}
fn load_at(entry: Entry, dir: &str) -> (&'static abi::PluginDescriptor, Status) {
    let host = abi::HostTable {
        size: size_of::<abi::HostTable>() as u32,
        abi_minor: abi::ABI_MINOR,
        log: Some(log),
        listen: Some(listen),
        permission_node: Some(permission_node),
        permission_tree: Some(permission_tree),
        message: Some(message),
        run_global: Some(run_global),
        schedule: Some(schedule),
        cancel_task: Some(cancel_task),
        open_window: Some(open_window),
        ..Default::default()
    };
    let info = abi::LoadInfo {
        size: size_of::<abi::LoadInfo>() as u32,
        plugin_dir: abi::Str::borrowed(dir),
    };
    let descriptor = unsafe { &*entry() };
    let status = unsafe { descriptor.on_load.unwrap()(&host, &info) };
    (descriptor, status)
}
fn alone() -> MutexGuard<'static, ()> {
    let guard = ONE_HOST.lock().unwrap_or_else(|e| e.into_inner());
    LOG.lock().unwrap().clear();
    ROOTS.lock().unwrap().clear();
    // 上一条测试没过时可能留着任务。 / A test that failed may have left tasks behind.
    TASKS.lock().unwrap().clear();
    guard
}

mod bad {
    use super::*;
    struct Bad;
    impl Plugin for Bad {
        fn load(app: &mut App<Self>) -> Result<Self> {
            app.permission("shop.use", 9);
            app.command(cmd("领地").run(|_: &Self, _: Call| {}));
            app.command(
                cmd("top").sub(
                    cmd("wide")
                        .whole_world()
                        .run(|_: &Self, _: World, _: Call| {}),
                ),
            );
            app.command(
                cmd("buy")
                    .arg(arg::int("count").or(1))
                    .arg(arg::word("item"))
                    .run(|_: &Self, _: Call, _: i32, _: String| {}),
            );
            app.command(cmd("fine").run(|_: &Self, _: Call| {}));
            Ok(Self)
        }
    }
    plugin!(Bad, static_when = test);
}

#[test]
fn every_bad_registration_is_named_in_one_go() {
    let _guard = alone();
    let (_, status) = load(bad::bamboo_plugin_v1);
    assert_eq!(status, Status::INVALID);
    let log = LOG.lock().unwrap().join("\n");
    for part in [
        "permission shop.use: INVALID (",
        "command /top: /top wide: `whole_world`",
        "command /buy: /buy [count] <item>: 可选参数后面不能再有必填参数",
    ] {
        assert!(log.contains(part), "missing {part}: {log}");
    }
    assert!(!log.contains("/fine") && !log.contains("领地"), "{log}");
}

mod talk {
    use super::*;
    struct Talk;
    impl Plugin for Talk {
        fn load(app: &mut App<Self>) -> Result<Self> {
            app.command(cmd("say").run(|_: &Self, call: Call| call.reply(text("你好").red())));
            app.command(cmd("me").run(|_: &Self, player: Player| player.send("你好")));
            Ok(Self)
        }
    }
    plugin!(Talk, static_when = test);
}
/// 旧模板从控制台执行 `/hello` 会全服广播。
/// With the old template, `/hello` from the console went to everyone online.
#[test]
fn the_console_hears_the_reply_and_nobody_else_does() {
    let _guard = alone();
    let (plugin, status) = load(talk::bamboo_plugin_v1);
    assert_eq!(status, Status::OK);
    for (call, user) in ROOTS.lock().unwrap().drain(..) {
        let args = abi::CommandArguments::default();
        assert_eq!(unsafe { call(0, args, user) }, Status::OK);
    }
    assert_eq!(*LOG.lock().unwrap(), ["你好", "这条命令只能由玩家执行。"]);
    assert!(SENT.lock().unwrap().is_empty());
    assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
}

/// 闭包各捕获一个，析构时计数。 / Captured once per closure and counted when dropped.
struct Witness;
impl Drop for Witness {
    fn drop(&mut self) {
        DROPPED.fetch_add(1, Relaxed);
    }
}
mod lab {
    use super::*;
    /// 启用时提交三样东西：带 `gone` 的一次性任务、循环任务、两步的流程，共四个闭包。
    /// Submits a one-off task with `gone`, a repeating one and a flow of two steps: four closures.
    struct Lab;
    impl Plugin for Lab {
        fn load(_: &mut App<Self>) -> Result<Self> {
            Ok(Self)
        }
        fn enable(&self, server: Server) -> Result {
            let [a, b, c, d] = [Witness, Witness, Witness, Witness];
            let once = server
                .global()
                .gone(move |_: &Self, _, why: Gone| {
                    let _ = &a;
                    assert_eq!(why, Gone::Vanished);
                    GONE.fetch_add(1, Relaxed);
                })
                .run(move |_: &Self, _| {
                    let _ = &b;
                    assert!(!BOOM.load(Relaxed), "broken");
                })?;
            let turns = server.global().every(1, move |_: &Self, _| {
                let _ = &c;
                Next::Stop
            })?;
            let steps = server.flow(move |_: Me<Self>, cx: Flow| async move {
                let _keep = d;
                cx.sleep(1).await
            })?;
            HANDLES.lock().unwrap().extend([once, turns, steps]);
            Ok(())
        }
    }
    plugin!(Lab, static_when = test);
}
/// 把宿主手里的任务都回掉，直到没有新的。 / Answers every task the host holds until none is left.
fn drive(retire: bool) -> Vec<Status> {
    let mut all = Vec::new();
    // 这张假表没有时间，等着重试的任务会马上又来，所以要有个头。
    // This host has no time, so a task waiting to retry is due at once: there has to be an end.
    for _ in 0..100 {
        let round = std::mem::take(&mut *TASKS.lock().unwrap());
        if round.is_empty() {
            return all;
        }
        for task in round {
            let call = if retire { task.retired } else { task.call };
            all.push(unsafe { call.unwrap()(0, task.user) });
        }
    }
    panic!("tasks keep submitting tasks")
}

#[test]
fn closures_are_released_exactly_once_on_every_path() {
    let _guard = alone();
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Path {
        Finished,
        Cancelled,
        Retired,
        Panicked,
        Disabled,
    }
    use Path::*;
    for path in [Finished, Cancelled, Retired, Panicked, Disabled] {
        let (plugin, status) = load(lab::bamboo_plugin_v1);
        assert_eq!(status, Status::OK, "{path:?}");
        let before = [&DROPPED, &GONE].map(|n| n.load(Relaxed));
        assert_eq!(unsafe { plugin.on_enable.unwrap()() }, Status::OK);
        let dropped = || DROPPED.load(Relaxed) - before[0];
        assert_eq!(dropped(), 0, "{path:?}");
        BOOM.store(path == Panicked, Relaxed);
        let mut calls = Vec::new();
        match path {
            Finished | Panicked => {
                calls = drive(false);
                assert_eq!(dropped(), 4, "{path:?}");
            }
            Cancelled => {
                let handles = std::mem::take(&mut *HANDLES.lock().unwrap());
                assert!(handles.iter().all(Task::cancel));
                // 取消当场就放，不用等宿主到点。 / Freed on the spot, not when the host gets to it.
                assert_eq!(dropped(), 4);
                assert!(!handles.iter().any(Task::cancel));
                calls = drive(false);
            }
            Retired => {
                calls = drive(true);
                assert_eq!(dropped(), 4);
            }
            Disabled => TASKS.lock().unwrap().clear(),
        }
        assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
        assert_eq!(dropped(), 4, "{path:?}");
        // 句柄留得比插件久也没关系。 / Handles may outlive the plugin.
        HANDLES.lock().unwrap().clear();
        assert_eq!(dropped(), 4, "{path:?}");
        let gone = GONE.load(Relaxed) - before[1];
        assert_eq!(gone, u32::from(path == Retired), "{path:?}");
        let bad: Vec<_> = calls.iter().filter(|s| **s != Status::OK).collect();
        match path {
            Panicked => assert_eq!(bad, [&Status::PANICKED]),
            _ => assert!(bad.is_empty(), "{path:?} {bad:?}"),
        }
    }
    let log = LOG.lock().unwrap();
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("broken"), "{log:?}");
}

mod waiting {
    use super::*;
    pub static FLAG: Mutex<Option<Signal>> = Mutex::new(None);
    pub static WOKEN: Mutex<Vec<bool>> = Mutex::new(Vec::new());
    struct Waiting;
    impl Plugin for Waiting {
        fn load(_: &mut App<Self>) -> Result<Self> {
            Ok(Self)
        }
        fn enable(&self, server: Server) -> Result {
            let flag = Signal::new();
            *FLAG.lock().unwrap() = Some(flag.clone());
            let (keep, group) = (Witness, TaskGroup::new());
            server
                .global()
                .group(&group)
                .flow(move |_: Me<Self>, cx: Flow| async move {
                    let _keep = keep;
                    let woken = cx.wait(&flag, 100).await?;
                    WOKEN.lock().unwrap().push(woken);
                    Ok(())
                })?;
            GROUPS.lock().unwrap().push(group);
            Ok(())
        }
    }
    plugin!(Waiting, static_when = test);
}
static GROUPS: Mutex<Vec<TaskGroup>> = Mutex::new(Vec::new());

/// 叫醒的任务和到时间的任务都在宿主手里，按不同次序回来，流程都只往下走一次，节点都放干净。
/// The wake-up and the timeout are both with the host; in whatever order they return, the flow goes
/// on once and everything is freed.
#[test]
fn a_waiting_flow_goes_on_once_whoever_comes_first() {
    let _guard = alone();
    let take = || std::mem::take(&mut *TASKS.lock().unwrap());
    let run = |task: abi::Task| unsafe { task.call.unwrap()(0, task.user) };
    let retire = |task: abi::Task| unsafe { task.retired.unwrap()(0, task.user) };
    // 每轮：举不举旗、先回哪一个、归的组撤没撤、关服前还回不回、最后听到什么。
    // Each round: raise or not, which returns first, group cancelled, returned before the stop, and
    // what is heard.
    for (raise, ring_first, cancel, answered, heard) in [
        (true, true, false, true, vec![true]),
        (true, false, false, true, vec![true]),
        (false, false, false, true, vec![false]),
        (true, true, true, true, vec![]),
        (true, true, false, false, vec![]),
        (false, false, false, false, vec![]),
    ] {
        let (plugin, status) = load(waiting::bamboo_plugin_v1);
        assert_eq!(status, Status::OK);
        let before = DROPPED.load(Relaxed);
        assert_eq!(unsafe { plugin.on_enable.unwrap()() }, Status::OK);
        take()
            .into_iter()
            .for_each(|task| assert_eq!(run(task), Status::OK));
        let timeout = take();
        assert_eq!(timeout.len(), 1);
        let flag = waiting::FLAG.lock().unwrap().take().unwrap();
        if raise {
            flag.raise();
            flag.lower();
        }
        let ring = take();
        assert_eq!(ring.len(), usize::from(raise));
        let group = GROUPS.lock().unwrap().pop().unwrap();
        if cancel {
            group.cancel();
        }
        if answered {
            let order = match ring_first {
                true => [ring, timeout],
                false => [timeout, ring],
            };
            for task in order.into_iter().flatten() {
                assert_eq!(run(task), Status::OK);
            }
            assert_eq!(DROPPED.load(Relaxed) - before, 1);
        }
        assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
        assert_eq!(DROPPED.load(Relaxed) - before, 1);
        assert_eq!(std::mem::take(&mut *waiting::WOKEN.lock().unwrap()), heard);
        assert!(take().is_empty());
    }
    // 人没了，两个都作废：流程看到错误，也只走一次。
    // The player is gone and both retire: the flow sees an error, and only once.
    let (plugin, _) = load(waiting::bamboo_plugin_v1);
    let before = DROPPED.load(Relaxed);
    assert_eq!(unsafe { plugin.on_enable.unwrap()() }, Status::OK);
    take()
        .into_iter()
        .for_each(|task| assert_eq!(run(task), Status::OK));
    waiting::FLAG.lock().unwrap().take().unwrap().raise();
    let both = take();
    assert_eq!(both.len(), 2);
    both.into_iter()
        .for_each(|task| assert_eq!(retire(task), Status::OK));
    assert_eq!(DROPPED.load(Relaxed) - before, 1);
    assert!(waiting::WOKEN.lock().unwrap().is_empty());
    assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
}

mod chest {
    use super::*;
    struct Chest;
    impl Plugin for Chest {
        fn load(app: &mut App<Self>) -> Result<Self> {
            app.command(
                cmd("put").run(|_: &Self, player: Player| {
                    Menu::chest("", 1).put(0, input()).open(player)
                }),
            );
            app.command(
                cmd("look").run(|_: &Self, player: Player| Menu::chest("", 1).open(player)),
            );
            Ok(Self)
        }
    }
    plugin!(Chest, static_when = test);
}
/// 能放东西的菜单崩服也不吞东西；只看的菜单锁住背包。
/// A menu that takes items loses none in a crash, and one that only shows locks the inventory.
#[test]
fn menus_open_with_what_they_need() {
    let _guard = alone();
    let (plugin, status) = load(chest::bamboo_plugin_v1);
    assert_eq!(status, Status::OK);
    for (call, user) in ROOTS.lock().unwrap().drain(..) {
        let args = abi::CommandArguments::default();
        assert_eq!(unsafe { call(5, args, user) }, Status::OK);
    }
    let flags = std::mem::take(&mut *WINDOWS.lock().unwrap());
    assert_eq!(
        flags,
        [abi::WINDOW_SETTLE_ON_CLOSE, abi::WINDOW_LOCK_INVENTORY]
    );
    assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
}

mod stuck {
    use super::*;
    pub static FINE: AtomicBool = AtomicBool::new(false);
    struct Stuck(Saved<Vec<i32>>);
    impl Plugin for Stuck {
        fn load(app: &mut App<Self>) -> Result<Self> {
            let list = app.saved::<Vec<i32>>("list")?;
            Ok(Self(list))
        }
        fn enable(&self, _: Server) -> Result {
            self.0.edit(|list| {
                list.push(4);
                Ok(())
            })?;
            match FINE.load(Relaxed) {
                true => Ok(()),
                false => Err(Error::say("还缺东西")),
            }
        }
    }
    plugin!(Stuck, static_when = test);
}
/// 没启用成的插件等不到 `on_disable`，改过的要当场写完；说给人听的话也算没启用成。
/// A plugin that fails to enable never sees `on_disable`, so its changes are written at once. A
/// spoken line counts as failing too.
#[test]
fn a_failed_enable_still_saves_what_changed() {
    let _guard = alone();
    let dir = tempfile::tempdir().unwrap();
    let (plugin, status) = load_at(stuck::bamboo_plugin_v1, dir.path().to_str().unwrap());
    assert_eq!(status, Status::OK);
    assert_ne!(unsafe { plugin.on_enable.unwrap()() }, Status::OK);
    let saved = std::fs::read_to_string(dir.path().join("list.json")).unwrap();
    assert_eq!(serde_json::from_str::<Vec<i32>>(&saved).unwrap(), [4]);
}
/// 后台任务用不了时当场写，不会没完没了地重试。
/// Without background tasks it writes on the spot rather than retrying forever.
#[test]
fn saving_works_without_background_tasks() {
    let _guard = alone();
    let dir = tempfile::tempdir().unwrap();
    let (plugin, _) = load_at(stuck::bamboo_plugin_v1, dir.path().to_str().unwrap());
    stuck::FINE.store(true, Relaxed);
    assert_eq!(unsafe { plugin.on_enable.unwrap()() }, Status::OK);
    stuck::FINE.store(false, Relaxed);
    let file = dir.path().join("list.json");
    assert!(!file.exists());
    assert_eq!(drive(false), [Status::OK]);
    assert!(file.exists());
    assert_eq!(unsafe { plugin.on_disable.unwrap()() }, Status::OK);
}
