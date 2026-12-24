//! 直接调用：叫错了、叫不到、互相叫、叫出事，都只算那一次；账本的权限。
//! Direct calls that are wrong, unanswered, circular or go bad only fail that one call; and who may
//! use a ledger.
use super::{
    super::{
        DISABLE, SERVICE, TASK,
        probe::{inside, loading, str},
    },
    *,
};
use crate::{HookTable, Loader};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Barrier, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

type Serve = fn(&str, &str) -> std::result::Result<String, Status>;

/// 三个插件，都在装载时发布一个和自己同名的服务，被调时跑 `SERVE` 里自己那份。
/// Three plugins that publish a service named after themselves while loading and run their entry of
/// `SERVE` when called.
const IDS: [&str; 3] = ["first", "second", "third"];
static SERVE: Mutex<[Option<Serve>; 3]> = Mutex::new([None; 3]);
/// 上面那张表是共用的，用它的测试一个一个来。 / The table above is shared, so its tests take turns.
static TURN: Mutex<()> = Mutex::new(());

unsafe extern "C" fn serve(
    caller: abi::Str,
    request: abi::Str,
    answer: abi::ServiceAnswerFn,
    output: *mut u8,
    user: u64,
) -> Status {
    let run = SERVE.lock().unwrap()[user as usize].unwrap();
    let (caller, request) = unsafe { (caller.as_str().unwrap(), request.as_str().unwrap()) };
    match run(caller, request) {
        Ok(text) => unsafe { answer(output, str(&text)) },
        Err(status) => status,
    }
}
unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
    let id = crate::current_callback().unwrap().0;
    let index = IDS.iter().position(|&other| other == id).unwrap();
    unsafe { provide_call(str(&id), 1, Some(serve), index as u64) }
}
extern "C" fn enable() -> Status {
    Status::OK
}

struct Table(HookTable, tempfile::TempDir);

fn table(serve: [Serve; 3], disable: abi::LifecycleFn) -> Table {
    table_in(tempfile::tempdir().unwrap(), serve, disable)
}
fn table_in(root: tempfile::TempDir, serve: [Serve; 3], disable: abi::LifecycleFn) -> Table {
    *SERVE.lock().unwrap() = serve.map(Some);
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(enable),
        on_disable: Some(disable),
    };
    for id in IDS {
        unsafe { loader.register(id, &root.path().join(id), &descriptor) }.unwrap();
    }
    Table(loader.freeze().unwrap(), root)
}

impl Table {
    fn enabled(serve: [Serve; 3]) -> Self {
        let table = table(serve, enable);
        table.0.enable();
        table
    }
    /// 在这个插件的这种回调里跑。 / Run inside this kind of callback of this plugin.
    fn as_plugin<T>(&self, plugin: usize, kind: usize, work: impl FnOnce() -> T) -> T {
        let mut result = None;
        let status = self.0.callback(plugin, kind, &mut (), None, || {
            result = Some(work());
            Status::OK
        });
        assert_eq!(status, Status::OK);
        result.unwrap()
    }
}

fn ask(name: &str, version: u32, request: &str) -> std::result::Result<String, Status> {
    let mut bytes = vec![0; 64];
    loop {
        let mut out = abi::TextBuffer {
            ptr: bytes.as_mut_ptr(),
            capacity: bytes.len(),
            len: 0,
        };
        match unsafe { call_service(str(name), version, str(request), &mut out) } {
            Status::OK => {
                bytes.truncate(out.len);
                return Ok(String::from_utf8(bytes).unwrap());
            }
            Status::TOO_SMALL => bytes.resize(out.len, 0),
            status => return Err(status),
        }
    }
}

fn echo(caller: &str, request: &str) -> std::result::Result<String, Status> {
    Ok(format!("{caller}:{request}"))
}

#[test]
fn arguments_are_checked() {
    let mut count = 0u32;
    let count: *mut u32 = &mut count;
    let mut buffer = abi::TextBuffer::default();
    let buffer: *mut abi::TextBuffer = &mut buffer;
    let long = "x".repeat(MESSAGE + 1);
    let calls = |expected: Option<Status>| unsafe {
        for (status, inside) in [
            // 说得通的：没有这种货币、没人提供。 / Sensible ones: no such currency, nobody provides it.
            (share_currency(str("coins"), str("*")), Status::NOT_FOUND),
            (
                share_currency(str("coins"), str("wasm.shop")),
                Status::NOT_FOUND,
            ),
            (
                currency_top(str("coins"), 0, null_mut(), 0, count),
                Status::NOT_FOUND,
            ),
            (
                call_service(str("no.one"), 1, str(""), buffer),
                Status::NOT_FOUND,
            ),
            (share_currency(str("Coins"), str("*")), Status::INVALID),
            (
                share_currency(str("coins"), str("No Such")),
                Status::INVALID,
            ),
            (
                currency_top(str(""), 0, null_mut(), 0, count),
                Status::INVALID,
            ),
            (call_service(str("a"), 0, str(""), buffer), Status::INVALID),
            (
                call_service(str("a"), 1, str(&long), buffer),
                Status::INVALID,
            ),
        ] {
            assert_eq!(status, expected.unwrap_or(inside));
        }
        assert_eq!(
            currency_top(str("coins"), 0, null_mut(), 1, count),
            Status::INVALID
        );
        assert_eq!(
            call_service(str("a"), 1, str(""), null_mut()),
            Status::INVALID
        );
    };
    let provide = || unsafe {
        assert_eq!(
            provide_call(str("shop.price"), 0, Some(serve), 0),
            Status::INVALID
        );
        assert_eq!(provide_call(str("shop.price"), 1, None, 0), Status::INVALID);
        assert_eq!(
            provide_call(str("Shop"), 1, Some(serve), 0),
            Status::INVALID
        );
        assert_eq!(
            provide_call(str("shop.price"), 1, Some(serve), 0),
            Status::OK
        );
        for i in 0..40 {
            let status = provide_call(str(&format!("s{i}")), 1, Some(serve), 0);
            assert_eq!(status == Status::OK, i < 31, "{i}");
        }
        // 换掉自己的不占新名额。 / Replacing one's own takes no extra place.
        assert_eq!(
            provide_call(str("shop.price"), 2, Some(serve), 0),
            Status::OK
        );
    };
    calls(Some(Status::NO_CONTEXT));
    loading(|| {
        calls(Some(Status::NO_CONTEXT));
        provide();
    });
    for kind in [TASK, ASYNC, usize::from(abi::PRE_LOGIN)] {
        inside(kind, &mut (), || {
            calls(None);
            provide();
        });
    }
    // 会停住这条线程的只许在后台任务里。 / What blocks the thread is for background tasks only.
    for (kind, expected) in [
        (TASK, Status::NO_CONTEXT),
        (DISABLE, Status::NO_CONTEXT),
        (usize::from(abi::PRE_LOGIN), Status::NO_CONTEXT),
        (ASYNC, Status::NOT_FOUND),
    ] {
        inside(kind, &mut (), || unsafe {
            assert_eq!(sync_currency(str("coins")), expected);
        });
    }
}

#[test]
fn a_call_runs_at_once_with_what_the_caller_has() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    static RUNS: AtomicU32 = AtomicU32::new(0);
    fn long(caller: &str, request: &str) -> std::result::Result<String, Status> {
        RUNS.fetch_add(1, Ordering::Relaxed);
        let mut tick = 0;
        // 世界线程上借得到世界，后台任务里借不到。 / The world is there exactly when the caller has it.
        let world = unsafe { super::super::game_tick(&mut tick) } == Status::OK;
        assert_eq!(crate::current_callback().unwrap().0, "second");
        Ok(format!("{caller} {world} {}", request.repeat(100)))
    }
    let table = Table::enabled([echo, long, echo]);
    for (kind, world) in [(TASK, true), (ASYNC, false)] {
        RUNS.store(0, Ordering::Relaxed);
        table.as_plugin(0, kind, || {
            // 答复比缓冲长：留着，再问一次直接给，不会叫对方两次。
            // The answer exceeds the buffer: it is kept and handed over without calling twice.
            let expected = format!("first {world} {}", "ab".repeat(100));
            assert_eq!(ask("second", 1, "ab"), Ok(expected.clone()));
            assert_eq!(RUNS.load(Ordering::Relaxed), 1);
            // 取走了就没了，下一次是新的一次。 / Once taken it is gone; the next is a new call.
            assert_eq!(ask("second", 1, "ab"), Ok(expected));
            assert_eq!(RUNS.load(Ordering::Relaxed), 2);
            let mut out = abi::TextBuffer::default();
            unsafe {
                assert_eq!(
                    call_service(str("second"), 1, str("x"), &mut out),
                    Status::TOO_SMALL
                );
                assert_eq!(
                    call_service(str("second"), 1, str("y"), &mut out),
                    Status::TOO_SMALL
                );
                assert_eq!(
                    call_service(str("second"), 1, str("x"), &mut out),
                    Status::TOO_SMALL
                );
            }
            assert_eq!(RUNS.load(Ordering::Relaxed), 4);
            assert!(ask("second", 1, "x").is_ok() && ask("second", 1, "y").is_ok());
            assert_eq!(RUNS.load(Ordering::Relaxed), 4);
        });
        // 只留到这次回调结束。 / Kept until this callback ends.
        table.as_plugin(0, kind, || {
            let mut out = abi::TextBuffer::default();
            unsafe { call_service(str("second"), 1, str("z"), &mut out) };
        });
        let before = RUNS.load(Ordering::Relaxed);
        table.as_plugin(0, kind, || ask("second", 1, "z").unwrap());
        assert_eq!(RUNS.load(Ordering::Relaxed), before + 1);
    }
    table.as_plugin(0, TASK, || {
        assert_eq!(ask("second", 2, ""), Err(Status::TOO_OLD));
        assert_eq!(ask("third", 1, "hi"), Ok("first:hi".into()));
        // 自己的也能调。 / One's own service works as well.
        assert_eq!(ask("first", 1, ""), Ok("first:".into()));
    });
}

#[test]
fn circular_calls_end_at_eight_levels() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fn deeper(_: &str, request: &str) -> std::result::Result<String, Status> {
        let level: u32 = request.parse().unwrap();
        let next = if level.is_multiple_of(2) {
            "first"
        } else {
            "second"
        };
        match ask(next, 1, &(level + 1).to_string()) {
            Ok(text) => Ok(text),
            Err(status) => {
                assert_eq!(status, Status::REFUSED);
                Ok(level.to_string())
            }
        }
    }
    let table = Table::enabled([deeper, deeper, echo]);
    // 后台任务不借世界，层数一样要数，不然栈会爆。
    // Background tasks have no world but count levels all the same, or the stack would overflow.
    for kind in [TASK, ASYNC, usize::from(abi::PRE_LOGIN)] {
        for _ in 0..3 {
            let deepest = table.as_plugin(2, kind, || ask("first", 1, "1"));
            assert_eq!(deepest, Ok("7".into()));
        }
    }
    assert!(table.0.plugins().iter().all(|plugin| !plugin.disabled()));
}

#[test]
fn a_provider_going_bad_only_fails_the_call() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fn bad(_: &str, request: &str) -> std::result::Result<String, Status> {
        Err(Status(request.parse().unwrap()))
    }
    let table = Table::enabled([echo, bad, echo]);
    table.as_plugin(0, TASK, || {
        for status in [Status::REFUSED, Status::BUSY, Status::NOT_FOUND] {
            assert_eq!(ask("second", 1, &status.0.to_string()), Err(status));
        }
        // 这两个原样交回去会被当成别的意思。 / Passed on as they are, these would mean something else.
        let too_small = Status::TOO_SMALL.0.to_string();
        assert_eq!(ask("second", 1, &too_small), Err(Status::UNAVAILABLE));
        let panicked = Status::PANICKED.0.to_string();
        assert_eq!(ask("second", 1, &panicked), Err(Status::UNAVAILABLE));
        // panic 过的停用了，别人照常。 / The one that panicked is disabled, everyone else goes on.
        assert_eq!(ask("second", 1, "0"), Err(Status::NOT_FOUND));
        assert_eq!(ask("third", 1, "hi"), Ok("first:hi".into()));
        // 它占着的名字可以接过来。 / Its name is free to take over.
        unsafe {
            assert_eq!(
                provide_call(str("third"), 3, Some(serve), 0),
                Status::REFUSED
            );
            assert_eq!(provide_call(str("second"), 3, Some(serve), 0), Status::OK);
        }
        assert_eq!(ask("second", 3, "new"), Ok("first:new".into()));
    });
    let disabled: Vec<_> = table.0.plugins().iter().map(|p| p.disabled()).collect();
    assert_eq!(disabled, [false, true, false]);
}

#[test]
fn two_islands_are_served_at_the_same_time() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    static BOTH: Barrier = Barrier::new(2);
    fn meet(caller: &str, _: &str) -> std::result::Result<String, Status> {
        // 两边都进来了才放行：有一把全局锁的话就卡死在这里。
        // Lets go once both are inside; one global lock would hang here.
        BOTH.wait();
        // 被调的时候还能发布、撤掉、再调别人。 / A call may itself publish, withdraw and call others.
        assert_eq!(
            unsafe { provide_call(str("extra"), 1, Some(serve), 1) },
            Status::OK
        );
        assert!(ask("third", 1, "x").is_ok());
        Ok(caller.to_owned())
    }
    let table = Table::enabled([echo, meet, echo]);
    std::thread::scope(|scope| {
        for (plugin, id) in [(0, "first"), (2, "third")] {
            let table = &table;
            scope.spawn(move || {
                for _ in 0..200 {
                    let answer = table.as_plugin(plugin, TASK, || ask("second", 1, ""));
                    assert_eq!(answer.as_deref(), Ok(id));
                }
            });
        }
    });
}

thread_local! { static SEEN: RefCell<Vec<(String, std::result::Result<String, Status>)>> = const { RefCell::new(Vec::new()) }; }

#[test]
fn services_answer_until_their_own_plugin_stops() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    extern "C" fn disable() -> Status {
        let id = crate::current_callback().unwrap().0;
        for other in IDS.into_iter().filter(|&other| other != id) {
            SEEN.with_borrow_mut(|seen| seen.push((format!("{id}>{other}"), ask(other, 1, ""))));
        }
        Status::OK
    }
    let table = table([echo, echo, echo], disable);
    // 还没启用的叫不到。 / Not before it is enabled.
    let early = table.as_plugin(0, TASK, || ask("second", 1, ""));
    assert_eq!(early, Err(Status::UNAVAILABLE));
    table.0.enable();
    table.0.disable();
    let gone = Err(Status::UNAVAILABLE);
    let seen = SEEN.take();
    let seen: Vec<_> = seen
        .iter()
        .map(|(who, answer)| (who.as_str(), answer.clone()))
        .collect();
    assert_eq!(
        seen,
        [
            ("third>first", Ok("third:".into())),
            ("third>second", Ok("third:".into())),
            ("second>first", Ok("second:".into())),
            ("second>third", gone.clone()),
            ("first>second", gone.clone()),
            ("first>third", gone),
        ]
    );
}

#[test]
fn a_name_is_held_by_one_plugin_whichever_way_it_was_published() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let table = Table::enabled([echo, echo, echo]);
    let platform = &table.0.frozen.platform;
    let with = |plugin: usize, work: &dyn Fn(&Active<'_>)| {
        table.as_plugin(plugin, TASK, || super::super::active(|f| work(f.unwrap())));
    };
    with(0, &|f| {
        assert_eq!(
            platform.register_service(f, "second", 1),
            Err(Status::REFUSED)
        );
        assert_eq!(platform.register_service(f, "first", 1), Ok(()));
        assert_eq!(platform.register_service(f, "mail", 4), Ok(()));
        // 只能直接调的也查得到是谁、第几版。 / One that is only called directly is found as well.
        assert_eq!(
            platform.service_provider(f, "third").as_deref(),
            Ok("third")
        );
        assert_eq!(platform.service_version(f, "third"), Ok(1));
        assert_eq!(
            platform.unregister_service(f, "third"),
            Err(Status::NOT_FOUND)
        );
    });
    with(1, &|f| {
        let status = unsafe { provide_call(str("mail"), 1, Some(serve), 1) };
        assert_eq!(status, Status::REFUSED);
        assert_eq!(platform.unregister_service(f, "second"), Ok(()));
        assert_eq!(ask("second", 1, ""), Err(Status::NOT_FOUND));
    });
    // 装载时撞了名字，后来的当场就知道。 / A clash while loading is reported to the later one at once.
    unsafe extern "C" fn clash(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { provide_call(str("first"), 1, Some(serve), 0) }
    }
    let mut loader = Loader::default();
    let descriptor = |load| abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(enable),
        on_disable: Some(enable),
    };
    let directory = std::path::Path::new(".");
    unsafe {
        loader
            .register("first", directory, &descriptor(load))
            .unwrap();
        let error = loader.register("other", directory, &descriptor(clash));
        assert!(error.unwrap_err().contains("REFUSED"));
    }
}

#[test]
fn only_the_provider_and_those_it_lets_may_pay() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let who = abi::Uuid { high: 0, low: 7 };
    let table = Table::enabled([echo, echo, echo]);
    let platform = &table.0.frozen.platform;
    let with = |plugin: usize, kind: usize, work: &dyn Fn(&Active<'_>)| {
        table.as_plugin(plugin, kind, || super::super::frame(|f| work(f.unwrap())));
    };
    with(0, TASK, &|f| {
        platform.open_currency(f, "coins", 2).unwrap();
        platform.deposit(f, "coins", who, 100, 1).unwrap();
    });
    with(1, TASK, &|f| {
        assert_eq!(
            platform.deposit(f, "coins", who, 1, 1),
            Err(Status::REFUSED)
        );
        assert_eq!(platform.transaction_id(f, "coins", 1), Err(Status::REFUSED));
        assert_eq!(
            platform.share_currency(f, "coins", "second"),
            Err(Status::REFUSED)
        );
        assert_eq!(platform.balance(f, "coins", who), Ok(100));
    });
    with(0, TASK, &|_| unsafe {
        assert_eq!(share_currency(str("coins"), str("second")), Status::OK);
    });
    // 后台任务里也能记，同一个号和提供者的互不相干。
    // Works from a background task too, and the same number is separate from the provider's.
    with(1, ASYNC, &|f| {
        assert_eq!(platform.withdraw(f, "coins", who, 30, 1), Ok(2));
        assert_eq!(platform.transaction_id(f, "coins", 1), Ok(2));
        assert_eq!(unsafe { sync_currency(str("coins")) }, Status::OK);
    });
    let file = table.1.path().join("first/ledger/first/coins.jsonl");
    let file = std::fs::read_to_string(file).unwrap();
    assert!(file.contains("\"by\":\"second\""), "{file}");
    with(2, TASK, &|f| {
        assert_eq!(
            platform.deposit(f, "coins", who, 1, 1),
            Err(Status::REFUSED)
        );
    });
    with(0, TASK, &|f| {
        platform.share_currency(f, "coins", "*").unwrap();
        assert_eq!(platform.transaction_id(f, "coins", 1), Ok(1));
    });
    with(2, TASK, &|f| {
        platform.deposit(f, "coins", who, 1, 1).unwrap();
        assert_eq!(platform.currency_supply(f, "coins"), Ok(71));
        let mut row = [abi::AccountRow::default(); 2];
        let mut count = 9;
        let status = unsafe { currency_top(str("coins"), 0, row.as_mut_ptr(), 2, &mut count) };
        assert_eq!((status, count, row[0].balance), (Status::OK, 1, 71));
    });
    // 被直接调进来的也用自己的名义，等盘只许后台任务自己来。
    // Someone called directly acts in its own name, and only the background task itself may wait.
    table.0.labelled(1, SERVICE, None, &mut (), None, || {
        assert_eq!(unsafe { sync_currency(str("coins")) }, Status::NO_CONTEXT);
        Status::OK
    });
    // 关服写完、放开文件，同一进程马上能再打开。
    // Shutdown writes everything and releases the file, so the same process can open it at once.
    table.0.disable();
    let Table(old, root) = table;
    let again = table_in(root, [echo, echo, echo], enable);
    again.0.enable();
    again.as_plugin(0, TASK, || {
        super::super::active(|f| {
            let (f, platform) = (f.unwrap(), &again.0.frozen.platform);
            platform.open_currency(f, "coins", 2).unwrap();
            assert_eq!(platform.currency_supply(f, "coins"), Ok(71));
        });
    });
    drop(old);
}

unsafe extern "C" fn nothing(_: u64, _: u64) -> Status {
    Status::OK
}
/// 被调时排一个任务，把结果说回去。 / Schedules a task when called and tells the result.
fn schedules(_: &str, _: &str) -> std::result::Result<String, Status> {
    let task = abi::Task {
        call: Some(nothing),
        retired: None,
        user: 0,
    };
    let schedule = crate::HOST.run_global.unwrap();
    Ok(unsafe { schedule(1, task) }.to_string())
}

/// 收下任务的世界。 / A world that accepts tasks.
struct Game;
impl crate::Context for Game {
    fn schedule(&mut self, _: crate::Scheduled) -> Status {
        Status::OK
    }
}
impl crate::EntitiesContext for Game {}
impl crate::StacksContext for Game {}
impl crate::BlocksContext for Game {}
impl crate::RegionsContext for Game {}
impl crate::ServerContext for Game {}
impl crate::PlayersContext for Game {}

#[test]
fn tasks_from_a_service_follow_the_rules_of_its_provider() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    static LAST: Mutex<Option<std::result::Result<String, Status>>> = Mutex::new(None);
    extern "C" fn disable() -> Status {
        if crate::current_callback().unwrap().0 == "third" {
            *LAST.lock().unwrap() = Some(ask("second", 1, ""));
        }
        Status::OK
    }
    let table = table([echo, schedules, echo], disable);
    table.0.enable();
    let (none, ok) = (Status::NO_CONTEXT.to_string(), Status::OK.to_string());
    let waiting = |plugin: usize| table.0.plugins()[plugin].pending.load(Ordering::Relaxed);
    let through = |kind| {
        let mut said = None;
        table.0.callback(0, kind, &mut Game, None, || {
            said = Some(ask("second", 1, ""));
            Status::OK
        });
        said.unwrap()
    };
    for kind in [TASK, ASYNC] {
        let before = waiting(1);
        assert_eq!(through(kind), Ok(ok.clone()));
        assert_eq!((waiting(0), waiting(1)), (0, before + 1));
    }
    // 提供者的名额满了，排不进去的是它。 / A provider out of places is the one turned away.
    let pending = &table.0.plugins()[1].pending;
    let before = pending.swap(super::super::PENDING_TASKS, Ordering::Relaxed);
    assert_eq!(through(TASK), Ok(Status::REFUSED.to_string()));
    pending.store(before, Ordering::Relaxed);
    // 补全里排不了任务，绕到别的插件里也排不了。
    // A suggestion cannot schedule, not even by way of another plugin.
    let (status, _) = table.0.suggesting(0, || {
        assert_eq!(ask("second", 1, ""), Ok(none.clone()));
        Status::OK
    });
    assert_eq!(status, Status::OK);
    // 关服以后也一样。 / Nor can anything once the server stops.
    table.0.disable_with(&mut Game);
    assert_eq!(LAST.lock().unwrap().take(), Some(Ok(none)));
    assert_eq!(waiting(1), before);
}

#[test]
fn failures_name_the_function_and_the_reason() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fn old(_: &str, _: &str) -> std::result::Result<String, Status> {
        Err(Status::TOO_OLD)
    }
    let table = Table::enabled([echo, old, echo]);
    let who = abi::Uuid { high: 0, low: 7 };
    let said = |plugin, kind, work: &dyn Fn() -> Status, words: &[&str]| {
        table.as_plugin(plugin, kind, || {
            assert_ne!(work(), Status::OK);
            let fault = super::super::frame(|f| f.unwrap().fault.take()).unwrap();
            let fault = fault.to_string();
            assert!(words.iter().all(|word| fault.contains(word)), "{fault}");
        });
    };
    let host = &crate::HOST;
    let (open, deposit, withdraw) = (
        host.open_currency.unwrap(),
        host.deposit.unwrap(),
        host.withdraw.unwrap(),
    );
    let mut out = 0;
    let out: *mut u64 = &mut out;
    let call = |name: &str, version| {
        let mut bytes = [0; 8];
        let mut reply = abi::TextBuffer {
            ptr: bytes.as_mut_ptr(),
            capacity: 8,
            len: 0,
        };
        unsafe { call_service(str(name), version, str(""), &mut reply) }
    };
    unsafe {
        table.as_plugin(0, TASK, || {
            assert_eq!(open(str("coins"), 2), Status::OK);
            assert_eq!(deposit(str("coins"), who, 5, 1, out), Status::OK);
        });
        for kind in [TASK, ASYNC] {
            let coins = || str("coins");
            said(
                0,
                kind,
                &|| withdraw(coins(), who, 6, 2, out),
                &["withdraw", "REFUSED", "less than 6"],
            );
            said(
                0,
                kind,
                &|| deposit(coins(), who, 6, 1, out),
                &["deposit", "already used"],
            );
            said(
                1,
                kind,
                &|| deposit(coins(), who, 6, 1, out),
                &["deposit", "not let second"],
            );
            said(
                1,
                kind,
                &|| share_currency(coins(), str("*")),
                &["share_currency", "only the provider"],
            );
            said(0, kind, &|| call("no.one", 1), &["call_service", "no.one"]);
            said(
                0,
                kind,
                &|| call("third", 4),
                &["call_service", "TOO_OLD", "version 1, not 4"],
            );
            said(
                0,
                kind,
                &|| call("second", 1),
                &["call_service", "TOO_OLD", "answered"],
            );
            said(
                0,
                kind,
                &|| provide_call(str("third"), 1, Some(serve), 0),
                &["provide_call", "another plugin"],
            );
        }
        said(
            0,
            ASYNC,
            &|| sync_currency(str("gems")),
            &["sync_currency", "gems"],
        );
        // 账本先关了，还没收完的后台任务说得出为什么。
        // A background task outliving the ledger can tell why it failed.
        table.0.frozen.platform.close();
        said(
            0,
            ASYNC,
            &|| deposit(str("coins"), who, 6, 9, out),
            &["deposit", "UNAVAILABLE", "closed"],
        );
    }
}
