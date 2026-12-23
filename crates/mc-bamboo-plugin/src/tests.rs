use super::*;
use abi::Status;
use std::cell::RefCell;

thread_local! { static CALLS: RefCell<Vec<(String, &'static str)>> = const { RefCell::new(Vec::new()) }; }

extern "C" fn event(_: *mut abi::EventHeader, _: u64) -> Status {
    Status::OK
}

fn record() -> String {
    let call = current_callback().unwrap();
    let id = call.0.clone();
    CALLS.with_borrow_mut(|calls| calls.push(call));
    id
}

unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
    let id = record();
    let listen = unsafe { (*host).listen.unwrap() };
    for (priority, cookie) in [(abi::HIGH, 10), (abi::LOW, 2), (abi::LOW, 1)] {
        let result = unsafe { listen(abi::BLOCK_PLACE, priority, 0, Some(event), cookie) };
        if result != Status::OK {
            return result;
        }
    }
    if id == "fail_load" {
        Status::INVALID
    } else {
        Status::OK
    }
}

extern "C" fn enable() -> Status {
    let id = record();
    if id == "fail_enable" {
        Status::PANICKED
    } else {
        Status::OK
    }
}

extern "C" fn disable() -> Status {
    if record() == "fail_disable" {
        Status::PANICKED
    } else {
        Status::OK
    }
}

const DESCRIPTOR: abi::PluginDescriptor = abi::PluginDescriptor {
    size: size_of::<abi::PluginDescriptor>() as u32,
    abi_major: abi::ABI_MAJOR,
    abi_minor: abi::ABI_MINOR,
    on_load: Some(load),
    on_enable: Some(enable),
    on_disable: Some(disable),
};

#[test]
fn abi_minor_and_prefix_size_checked_before_callbacks() {
    let mut loader = Loader::default();
    let short = 4u32;
    assert!(
        unsafe { loader.register("short", Path::new("."), (&raw const short).cast()) }.is_err()
    );
    let newer = abi::PluginDescriptor {
        abi_minor: abi::ABI_MINOR + 1,
        ..DESCRIPTOR
    };
    assert!(unsafe { loader.register("new", Path::new("."), &newer) }.is_err());
    assert!(loader.freeze().is_none());
}

#[test]
fn registration_is_transactional_and_disable_continues_in_reverse_order() {
    let mut loader = Loader::default();
    for id in ["first", "fail_load", "fail_enable", "fail_disable", "last"] {
        assert_eq!(
            unsafe { loader.register(id, Path::new("."), &DESCRIPTOR) }.is_ok(),
            id != "fail_load"
        );
    }
    let table = loader.freeze().unwrap();
    let listeners: Vec<_> = table
        .listeners()
        .iter()
        .map(|l| (l.plugin, l.user))
        .collect();
    assert_eq!(
        listeners,
        [
            (0, 2),
            (0, 1),
            (1, 2),
            (1, 1),
            (2, 2),
            (2, 1),
            (3, 2),
            (3, 1),
            (0, 10),
            (1, 10),
            (2, 10),
            (3, 10),
        ]
    );
    table.enable();
    table.enable();
    table.disable();
    table.disable();
    assert_eq!(
        table
            .plugins()
            .iter()
            .map(|p| p.disabled())
            .collect::<Vec<_>>(),
        [false, true, true, false]
    );
    CALLS.with_borrow_mut(|c| {
        let calls: Vec<_> = c.iter().map(|(id, cb)| (id.as_str(), *cb)).collect();
        assert_eq!(
            calls,
            [
                ("first", "on_load"),
                ("fail_load", "on_load"),
                ("fail_enable", "on_load"),
                ("fail_disable", "on_load"),
                ("last", "on_load"),
                ("first", "on_enable"),
                ("fail_enable", "on_enable"),
                ("fail_disable", "on_enable"),
                ("last", "on_enable"),
                ("last", "on_disable"),
                ("fail_disable", "on_disable"),
                ("first", "on_disable"),
            ]
        );
        c.clear();
    });
    assert!(current_callback().is_none());
    assert_eq!(
        unsafe { listen(abi::PLAYER_CHAT, abi::NORMAL, 0, Some(event), 0) },
        Status::NO_CONTEXT
    );
}

#[test]
fn returned_errors_are_counted_and_only_panics_disable() {
    unsafe extern "C" fn listener(header: *mut abi::EventHeader, _: u64) -> Status {
        CALLS.with_borrow_mut(|calls| calls.push(current_callback().unwrap()));
        // 卡在这里时，报告里要写得出是谁。 / A report must name it if it hung right here.
        let running = running_callbacks();
        assert!(
            running.contains(&("clumsy".into(), "BlockPlace", 1)),
            "{running:?}"
        );
        let header = unsafe { &mut *header };
        header.flags |= abi::CANCELLED;
        if CALLS.with_borrow(Vec::len) < 3 {
            Status::NOT_OWNED
        } else {
            Status::PANICKED
        }
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*host).listen.unwrap()(abi::BLOCK_PLACE, abi::NORMAL, 0, Some(listener), 0) }
    }
    let descriptor = abi::PluginDescriptor {
        on_load: Some(load),
        on_enable: Some(event_free),
        on_disable: Some(disable),
        ..DESCRIPTOR
    };
    extern "C" fn event_free() -> Status {
        Status::OK
    }
    let mut loader = Loader::default();
    unsafe { loader.register("clumsy", Path::new("."), &descriptor) }.unwrap();
    let table = loader.freeze().unwrap();
    table.enable();
    let plugin = table.plugins()[0].clone();
    let place = || {
        let mut event = abi::BlockPlace::default();
        assert_eq!(
            unsafe { table.dispatch(&mut event, &mut (), None) },
            Status::OK
        );
        event.header.flags & abi::CANCELLED != 0
    };
    assert!(
        place() && place(),
        "a veto stands although the listener failed afterwards"
    );
    assert!(!plugin.disabled());
    assert_eq!(plugin.errors(), 2);
    assert_eq!(plugin.last_error(), "BlockPlace: NOT_OWNED");
    assert!(!place(), "a panicked listener decides nothing");
    assert!(plugin.disabled());
    assert_eq!(plugin.failure().unwrap(), "BlockPlace panicked");
    assert_eq!(plugin.errors(), 2);
    place();
    assert!(
        running_callbacks()
            .iter()
            .all(|(plugin, ..)| plugin != "clumsy")
    );
    table.disable();
    CALLS.with_borrow_mut(|calls| {
        let calls: Vec<_> = calls.drain(..).map(|(_, callback)| callback).collect();
        assert_eq!(
            calls,
            ["BlockPlace", "BlockPlace", "BlockPlace", "on_disable"]
        );
    });
}

#[test]
fn extended_hook_bits_are_disjoint_and_bounded() {
    let mut bits = ExtendedHooks::default();
    for k in [128, 191, 193, 255] {
        bits.insert(k);
    }
    for k in 0..=u16::MAX {
        assert_eq!(bits.contains(k), matches!(k, 128 | 191 | 193 | 255));
    }
}

#[test]
fn frozen_event_ranges_include_only_committed_registrations() {
    unsafe extern "C" fn register(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let (id, _) = current_callback().unwrap();
        let listen = unsafe { (*host).listen.unwrap() };
        let kinds = if id == "broken" {
            [abi::PLAYER_CHAT, abi::PLAYER_CHAT]
        } else {
            [abi::BLOCK_PLACE, abi::PLAYER_JOIN]
        };
        for kind in kinds {
            let status = unsafe { listen(kind, abi::NORMAL, 0, Some(event), 0) };
            if status != Status::OK {
                return status;
            }
        }
        if id == "broken" {
            Status::INVALID
        } else {
            Status::OK
        }
    }

    let descriptor = abi::PluginDescriptor {
        on_load: Some(register),
        ..DESCRIPTOR
    };
    let mut loader = Loader::default();
    assert!(unsafe { loader.register("broken", Path::new("."), &descriptor) }.is_err());
    for id in ["first", "second"] {
        unsafe { loader.register(id, Path::new("."), &descriptor) }.unwrap();
    }
    let table = loader.freeze().unwrap();
    assert_eq!(
        table.hook_mask(),
        (1 << abi::PLAYER_JOIN) | (1 << abi::BLOCK_PLACE)
    );
    for kind in [abi::PLAYER_JOIN, abi::BLOCK_PLACE] {
        let selected: Vec<_> = table
            .listeners_for(kind)
            .iter()
            .map(|r| (r.kind, r.plugin))
            .collect();
        assert_eq!(selected, [(kind, 0), (kind, 1)]);
    }
    for kind in [
        abi::PLAYER_QUIT,
        abi::PLAYER_CHAT,
        abi::BLOCK_BREAK,
        abi::BLOCK_PLACE + 1,
        u16::MAX,
    ] {
        assert!(table.listeners_for(kind).is_empty());
    }
}

#[test]
fn static_example_uses_the_same_descriptor_and_registrar() {
    let root = tempfile::tempdir().unwrap();
    let mut loader = Loader::default();
    unsafe { loader.register("guard", root.path(), guard::bamboo_plugin_v1()) }.unwrap();
    let table = loader.freeze().unwrap();
    struct Registry;
    crate::plain_context!(Registry);
    impl Context for Registry {
        fn find_block(&self, name: &str) -> Result<abi::Handle, Status> {
            match name {
                "minecraft:gold_block" => Ok(17),
                _ => Err(Status::NOT_FOUND),
            }
        }
    }
    assert_eq!(
        table
            .commands()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["hello", "guard"]
    );
    table.enable_with(&mut Registry);
    table.disable();
    assert!(!table.plugins()[0].disabled());
}

#[test]
fn dispatch_orders_listeners_and_isolates_monitor_writes() {
    thread_local! { static ORDER: RefCell<Vec<(String,u64,u16)>> = const {RefCell::new(Vec::new())}; }
    unsafe extern "C" fn listener(header: *mut abi::EventHeader, user: u64) -> Status {
        let header = unsafe { &mut *header };
        let plugin = current_callback().unwrap().0;
        ORDER.with_borrow_mut(|order| order.push((plugin, user, header.flags)));
        if user == 1 {
            header.flags |= abi::CANCELLED;
        }
        if user == 3 {
            header.flags = 0;
            header.kind = u16::MAX;
        }
        Status::OK
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let f = unsafe { (*host).listen.unwrap() };
        for (priority, flags, cookie) in [
            (abi::MONITOR, 0, 3),
            (abi::HIGH, abi::IGNORE_CANCELLED, 2),
            (abi::LOW, 0, 1),
        ] {
            let status = unsafe { f(abi::PLAYER_CHAT, priority, flags, Some(listener), cookie) };
            if status != Status::OK {
                return status;
            }
        }
        Status::OK
    }
    let mut loader = Loader::default();
    for id in ["alpha", "beta"] {
        unsafe {
            loader.register(
                id,
                Path::new("."),
                &abi::PluginDescriptor {
                    on_load: Some(load),
                    ..DESCRIPTOR
                },
            )
        }
        .unwrap();
    }
    let table = loader.freeze().unwrap();
    for _ in 0..2 {
        let mut e = abi::PlayerChat::default();
        e.header.kind = abi::PLAYER_CHAT;
        assert_eq!(unsafe { table.dispatch(&mut e, &mut (), None) }, Status::OK);
        assert_eq!(e.header.flags, abi::CANCELLED);
        assert_eq!(e.header.kind, abi::PLAYER_CHAT);
        ORDER.with_borrow_mut(|order| {
            assert_eq!(
                std::mem::take(order),
                [
                    ("alpha".into(), 1, 0),
                    ("beta".into(), 1, 1),
                    ("alpha".into(), 3, 1),
                    ("beta".into(), 3, 1)
                ]
            )
        });
    }
    let revoked = Lease::default();
    revoked.revoke();
    assert_eq!(
        unsafe { table.dispatch(&mut abi::PlayerChat::default(), &mut (), Some(&revoked)) },
        Status::OK
    );
    ORDER.with_borrow(|order| assert!(order.is_empty()));
    assert_eq!(unsafe { runtime::game_tick(&mut 0) }, Status::NO_CONTEXT);
}

#[test]
fn abandoning_a_ticket_revokes_context_and_retains_only_the_busy_plugin() {
    use std::sync::{Barrier, OnceLock, atomic::AtomicI32};
    static ENTERED: OnceLock<Barrier> = OnceLock::new();
    static RELEASE: OnceLock<Barrier> = OnceLock::new();
    static LATE: AtomicI32 = AtomicI32::new(-1);
    static LATE_LOG: AtomicI32 = AtomicI32::new(-1);
    fn log_invalid_text() -> Status {
        unsafe {
            log(
                abi::LOG_INFO,
                abi::Str {
                    ptr: std::ptr::null(),
                    len: 1,
                },
            )
        }
    }
    static STOPPED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn wait(_: *mut abi::EventHeader, _: u64) -> Status {
        ENTERED.get_or_init(|| Barrier::new(2)).wait();
        RELEASE.get_or_init(|| Barrier::new(2)).wait();
        LATE_LOG.store(log_invalid_text().0, Ordering::SeqCst);
        LATE.store(unsafe { runtime::game_tick(&mut 0) }.0, Ordering::SeqCst);
        Status::OK
    }
    unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        if current_callback().unwrap().0 == "busy" {
            unsafe { (*h).listen.unwrap()(abi::PLAYER_JOIN, abi::NORMAL, 0, Some(wait), 0) }
        } else {
            Status::OK
        }
    }
    extern "C" fn stop() -> Status {
        let add = if current_callback().unwrap().0 == "busy" {
            100
        } else {
            1
        };
        STOPPED.fetch_add(add, Ordering::SeqCst);
        Status::OK
    }
    let desc = abi::PluginDescriptor {
        on_load: Some(load),
        on_disable: Some(stop),
        ..DESCRIPTOR
    };
    let mut loader = Loader::default();
    for id in ["quiet", "busy"] {
        unsafe { loader.register(id, Path::new("."), &desc) }.unwrap();
    }
    let hooks = loader.freeze().unwrap();
    hooks.enable();
    let lease = Lease::default();
    std::thread::scope(|s| {
        s.spawn(|| unsafe {
            hooks.dispatch(&mut abi::PlayerJoin::default(), &mut (), Some(&lease))
        });
        ENTERED.get_or_init(|| Barrier::new(2)).wait();
        lease.revoke();
        hooks.disable();
        RELEASE.get_or_init(|| Barrier::new(2)).wait();
    });
    assert_eq!(LATE.load(Ordering::SeqCst), Status::NO_CONTEXT.0);
    assert_eq!(LATE_LOG.load(Ordering::SeqCst), Status::NO_CONTEXT.0);
    assert_eq!(log_invalid_text(), Status::NO_CONTEXT);
    assert_eq!(STOPPED.load(Ordering::SeqCst), 1);
}

#[test]
fn ninth_nested_dispatch_is_rejected_and_outer_context_is_restored() {
    use std::sync::OnceLock;
    static HOOKS: OnceLock<HookTable> = OnceLock::new();
    static ENTERED: AtomicUsize = AtomicUsize::new(0);
    static REJECTED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn recurse(_: *mut abi::EventHeader, _: u64) -> Status {
        ENTERED.fetch_add(1, Ordering::Relaxed);
        let status = unsafe {
            HOOKS
                .get()
                .unwrap()
                .dispatch(&mut abi::PlayerJoin::default(), &mut (), None)
        };
        if status == Status::INVALID {
            REJECTED.fetch_add(1, Ordering::Relaxed);
        }
        Status::OK
    }
    unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*h).listen.unwrap()(abi::PLAYER_JOIN, abi::NORMAL, 0, Some(recurse), 0) }
    }
    let mut loader = Loader::default();
    unsafe {
        loader.register(
            "nested",
            Path::new("."),
            &abi::PluginDescriptor {
                on_load: Some(load),
                ..DESCRIPTOR
            },
        )
    }
    .unwrap();
    let hooks = HOOKS.get_or_init(|| loader.freeze().unwrap());
    assert_eq!(
        unsafe { hooks.dispatch(&mut abi::PlayerJoin::default(), &mut (), None) },
        Status::OK
    );
    assert_eq!(ENTERED.load(Ordering::Relaxed), 8);
    assert_eq!(REJECTED.load(Ordering::Relaxed), 1);
    assert!(current_callback().is_none());
}

#[cfg(debug_assertions)]
#[test]
fn entity_worker_cannot_enter_a_plugin_callback() {
    let hooks = noop();
    let worker = std::thread::Builder::new()
        .name("bamboo-entity-0".into())
        .spawn(move || unsafe { hooks.dispatch(&mut abi::PlayerJoin::default(), &mut (), None) })
        .unwrap();
    let panic = worker.join().expect_err("worker entered native code");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied());
    assert_eq!(message, Some("plugin callback on an entity worker"));
}

#[test]
fn forced_dismount_ignores_native_edits_to_the_reason_and_cancel_flag() {
    unsafe extern "C" fn try_veto(header: *mut abi::EventHeader, _: u64) -> Status {
        let event = unsafe { &mut *header.cast::<abi::EntityRide>() };
        event.can_cancel = 1;
        event.reason = abi::RIDE_VOLUNTARY;
        event.header.flags |= abi::CANCELLED;
        Status::OK
    }
    unsafe extern "C" fn listen_to_ride(
        host: *const abi::HostTable,
        _: *const abi::LoadInfo,
    ) -> Status {
        unsafe { (*host).listen.unwrap()(abi::ENTITY_RIDE, abi::NORMAL, 0, Some(try_veto), 0) }
    }
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        on_load: Some(listen_to_ride),
        ..DESCRIPTOR
    };
    unsafe { loader.register("rider", Path::new("."), &descriptor) }.unwrap();
    let table = loader.freeze().unwrap();
    for reason in [abi::RIDE_DIMENSION, abi::RIDE_VOLUNTARY] {
        let can_cancel = u8::from(reason == abi::RIDE_VOLUNTARY);
        let mut event = abi::EntityRide {
            header: abi::EventHeader {
                size: size_of::<abi::EntityRide>() as u32,
                kind: abi::ENTITY_RIDE,
                flags: 0,
            },
            player: 0,
            rider: 7,
            vehicle: 8,
            mounting: 0,
            can_cancel,
            reason,
        };
        assert_eq!(
            unsafe { table.dispatch(&mut event, &mut (), None) },
            Status::OK
        );
        assert_eq!(event.header.flags & abi::CANCELLED != 0, can_cancel == 1);
        assert_eq!((event.reason, event.can_cancel), (reason, can_cancel));
    }
}

#[test]
fn callback_time_is_sampled_and_a_sampled_outer_excludes_unsampled_inner_calls() {
    use std::{
        sync::{OnceLock, atomic::AtomicBool},
        time::Duration,
    };
    static HOOKS: OnceLock<HookTable> = OnceLock::new();
    static SLOW: AtomicBool = AtomicBool::new(false);
    const INNER: Duration = Duration::from_millis(60);
    extern "C" fn outer(_: *mut abi::EventHeader, _: u64) -> Status {
        let hooks = HOOKS.get().unwrap();
        unsafe { hooks.dispatch(&mut abi::PlayerQuit::default(), &mut (), None) }
    }
    extern "C" fn inner(_: *mut abi::EventHeader, _: u64) -> Status {
        if SLOW.load(Ordering::Relaxed) {
            std::thread::sleep(INNER);
        }
        Status::OK
    }
    unsafe extern "C" fn load_outer(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*h).listen.unwrap()(abi::PLAYER_JOIN, abi::NORMAL, 0, Some(outer), 0) }
    }
    unsafe extern "C" fn load_inner(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*h).listen.unwrap()(abi::PLAYER_QUIT, abi::NORMAL, 0, Some(inner), 0) }
    }
    let mut loader = Loader::default();
    for (id, load) in [
        ("outer", load_outer as abi::LoadFn),
        ("inner", load_inner as abi::LoadFn),
    ] {
        let descriptor = abi::PluginDescriptor {
            on_load: Some(load),
            ..DESCRIPTOR
        };
        unsafe { loader.register(id, Path::new("."), &descriptor) }.unwrap();
    }
    let hooks = HOOKS.get_or_init(|| loader.freeze().unwrap());
    let timing = |index: usize| hooks.plugins()[index].timing();
    let join = || unsafe { hooks.dispatch(&mut abi::PlayerJoin::default(), &mut (), None) };
    let quit = || unsafe { hooks.dispatch(&mut abi::PlayerQuit::default(), &mut (), None) };

    // 内层先单独来一次（它的第 0 次抽中），外层的第 0 次抽中时内层是第 1 次、没抽中。
    // The inner plugin runs once alone (its sample 0); the outer's sample 0 then nests the
    // inner's unsampled call 1.
    assert_eq!(quit(), Status::OK);
    let (inner_before, _) = timing(1);
    SLOW.store(true, Ordering::Relaxed);
    assert_eq!(join(), Status::OK);
    SLOW.store(false, Ordering::Relaxed);
    let (outer_nanos, outer_calls) = timing(0);
    let (inner_nanos, inner_calls) = timing(1);
    assert_eq!((outer_calls, inner_calls), (1, 2), "counts stay exact");
    let inner_time = u64::try_from(INNER.as_nanos()).unwrap();
    assert!(
        outer_nanos < inner_time * TIMING_SAMPLE,
        "the sampled outer call excludes the slow inner call: {outer_nanos}"
    );
    assert_eq!(
        inner_nanos, inner_before,
        "an inner call timed only for the outer is not recorded as a sample"
    );

    // 之后每种回调每 32 次才再计一次时：中间的次数照记，估算不动。
    // Afterwards each kind is timed once in 32: counts move, the estimates do not.
    let calls = TIMING_SAMPLE - 1;
    for _ in 1..calls {
        assert_eq!(join(), Status::OK);
    }
    assert_eq!(timing(0), (outer_nanos, calls));
    assert_eq!(timing(1), (inner_nanos, calls + 1));

    // 内层的第 32 次抽中：它自己慢，记进它自己的估算，乘以抽样间隔。
    // The inner's call 32 is sampled: its own slow call is scaled into its estimate.
    SLOW.store(true, Ordering::Relaxed);
    assert_eq!(quit(), Status::OK);
    SLOW.store(false, Ordering::Relaxed);
    let (inner_after, inner_calls) = timing(1);
    assert_eq!(inner_calls, TIMING_SAMPLE + 1);
    assert!(inner_after - inner_nanos >= inner_time * TIMING_SAMPLE);
    assert_eq!(
        timing(0),
        (outer_nanos, calls),
        "the outer plugin is untouched"
    );
}

/// 爆炸列表：前一个监听器收窄后，后一个读到收窄后的列表；观察监听器和失败返回的修改不提交；
/// 不在列表里或重复的格被拒绝。
///
/// Explosion edits: a later listener reads the narrowed list; monitor and failed edits are
/// discarded; cells outside the list or repeated are refused.
#[test]
fn explosion_edits_commit_per_accepted_listener() {
    thread_local! { static SEEN: RefCell<Vec<(u64, Vec<i32>)>> = const { RefCell::new(Vec::new()) }; }
    static HOST: std::sync::OnceLock<(abi::EventBlocksFn, abi::SetEventBlocksFn)> =
        std::sync::OnceLock::new();
    fn pos(x: i32) -> abi::BlockPos {
        abi::BlockPos { x, y: 64, z: 0 }
    }
    unsafe extern "C" fn listener(_: *mut abi::EventHeader, user: u64) -> Status {
        let (read, write) = *HOST.get().unwrap();
        let mut count = 0;
        assert_eq!(
            unsafe { read(std::ptr::null_mut(), 0, &mut count) },
            Status::TOO_OLD
        );
        let mut cells = vec![abi::BlockPos::default(); count as usize];
        assert_eq!(
            unsafe { read(cells.as_mut_ptr(), count, &mut count) },
            Status::OK
        );
        SEEN.with_borrow_mut(|seen| seen.push((user, cells.iter().map(|p| p.x).collect())));
        let outside = [pos(99)];
        assert_eq!(unsafe { write(outside.as_ptr(), 1) }, Status::INVALID);
        let twice = [cells[0], cells[0]];
        assert_eq!(unsafe { write(twice.as_ptr(), 2) }, Status::INVALID);
        // 每个监听器都去掉第一格；失败返回的那一个不算数。
        let status = unsafe { write(cells[1..].as_ptr(), count - 1) };
        if user == 2 {
            return Status::PANICKED;
        }
        status
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let host = unsafe { &*host };
        HOST.get_or_init(|| (host.event_blocks.unwrap(), host.set_event_blocks.unwrap()));
        // 失败的监听器会停用自己的插件，所以每个插件只登记一个。
        // A failing listener disables its plugin, so each plugin registers one.
        let (priority, cookie) = match current_callback().unwrap().0.as_str() {
            "a" => (abi::LOW, 1),
            "b" => (abi::NORMAL, 2),
            "c" => (abi::HIGH, 3),
            _ => (abi::MONITOR, 4),
        };
        unsafe { host.listen.unwrap()(abi::BLOCK_EXPLODE, priority, 0, Some(listener), cookie) }
    }
    struct Blast {
        cells: Vec<abi::BlockPos>,
        pending: Option<Vec<abi::BlockPos>>,
    }
    crate::plain_context!(Blast);
    impl Context for Blast {
        fn event_block_count(&self) -> Result<usize, Status> {
            Ok(self.pending.as_ref().unwrap_or(&self.cells).len())
        }
        fn event_block(&self, index: usize) -> Option<abi::BlockPos> {
            self.pending
                .as_ref()
                .unwrap_or(&self.cells)
                .get(index)
                .copied()
        }
        fn set_event_blocks(&mut self, kept: &[abi::BlockPos]) -> Status {
            let current = self.pending.as_ref().unwrap_or(&self.cells);
            let same = |a: &abi::BlockPos, b: &abi::BlockPos| (a.x, a.y, a.z) == (b.x, b.y, b.z);
            for (i, p) in kept.iter().enumerate() {
                if !current.iter().any(|c| same(c, p)) || kept[..i].iter().any(|c| same(c, p)) {
                    return Status::INVALID;
                }
            }
            self.pending = Some(kept.to_vec());
            Status::OK
        }
        fn finish_block_listener(&mut self, accept: bool) {
            if let Some(kept) = self.pending.take().filter(|_| accept) {
                self.cells = kept;
            }
        }
    }
    let mut loader = Loader::default();
    for id in ["a", "b", "c", "d"] {
        unsafe {
            loader.register(
                id,
                Path::new("."),
                &abi::PluginDescriptor {
                    on_load: Some(load),
                    ..DESCRIPTOR
                },
            )
        }
        .unwrap();
    }
    let table = loader.freeze().unwrap();
    let mut ctx = Blast {
        cells: (0..5).map(pos).collect(),
        pending: None,
    };
    let mut event = abi::BlockExplode::default();
    event.header.kind = abi::BLOCK_EXPLODE;
    assert_eq!(
        unsafe { table.dispatch_listed(&mut event, &mut ctx, None) },
        Status::OK
    );
    assert_eq!(ctx.cells.iter().map(|p| p.x).collect::<Vec<_>>(), [2, 3, 4]);
    SEEN.with_borrow(|seen| {
        assert_eq!(
            *seen,
            [
                (1, vec![0, 1, 2, 3, 4]),
                (2, vec![1, 2, 3, 4]),
                (3, vec![1, 2, 3, 4]),
                (4, vec![2, 3, 4]),
            ]
        )
    });
}

/// 只有抽中的回调把未放大的自身耗时记给上下文，下标是插件的装载序。
/// Only sampled callbacks charge their unscaled exclusive time, by load index.
#[test]
fn sampled_callbacks_charge_the_island_context() {
    struct Charges(Vec<(usize, u64)>);
    crate::plain_context!(Charges);
    impl Context for Charges {
        fn charge(&mut self, plugin: usize, nanos: u64) {
            self.0.push((plugin, nanos));
        }
    }
    extern "C" fn sleepy(_: *mut abi::EventHeader, _: u64) -> Status {
        std::thread::sleep(std::time::Duration::from_millis(2));
        Status::OK
    }
    unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*h).listen.unwrap()(abi::PLAYER_JOIN, abi::NORMAL, 0, Some(sleepy), 0) }
    }
    unsafe extern "C" fn idle(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        Status::OK
    }
    let mut loader = Loader::default();
    for (id, load) in [("idle", idle as abi::LoadFn), ("sleepy", load)] {
        let descriptor = abi::PluginDescriptor {
            on_load: Some(load),
            ..DESCRIPTOR
        };
        unsafe { loader.register(id, Path::new("."), &descriptor) }.unwrap();
    }
    let hooks = loader.freeze().unwrap();
    let mut charges = Charges(Vec::new());
    for _ in 0..=TIMING_SAMPLE {
        unsafe { hooks.dispatch(&mut abi::PlayerJoin::default(), &mut charges, None) };
    }
    assert_eq!(charges.0.len(), 2, "calls 0 and 32 are sampled");
    for &(plugin, nanos) in &charges.0 {
        assert_eq!(plugin, 1);
        assert!((2_000_000..2_000_000 * TIMING_SAMPLE).contains(&nanos));
    }
    let (estimate, calls) = hooks.plugins()[1].timing();
    assert_eq!(calls, TIMING_SAMPLE + 1);
    assert_eq!(
        estimate,
        charges.0.iter().map(|&(_, n)| n).sum::<u64>() * TIMING_SAMPLE
    );
}

/// 1.4 能改内容的事件：每个监听器返回以后问一次采不采纳，出错的和旁观的都不采纳。
/// Editable 1.4 events: after each listener the context is asked once whether to keep its edits;
/// a failed or monitoring listener keeps none.
#[test]
fn staged_edits_are_settled_after_every_listener() {
    #[derive(Default)]
    struct Settled(Vec<(&'static str, u16, bool)>);
    impl crate::PlayersContext for Settled {}
    impl crate::BlocksContext for Settled {}
    impl crate::RegionsContext for Settled {}
    impl crate::EntitiesContext for Settled {
        fn finish_entity_edits(&mut self, kind: u16, accept: bool) {
            self.0.push(("entity", kind, accept));
        }
    }
    impl crate::StacksContext for Settled {
        fn finish_item_edits(&mut self, kind: u16, accept: bool) {
            self.0.push(("item", kind, accept));
        }
    }
    impl crate::ServerContext for Settled {
        fn finish_server_edits(&mut self, kind: u16, accept: bool) {
            self.0.push(("server", kind, accept));
        }
    }
    impl Context for Settled {}
    extern "C" fn listener(_: *mut abi::EventHeader, fails: u64) -> Status {
        if fails == 1 {
            Status::INVALID
        } else {
            Status::OK
        }
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let listen = unsafe { (*host).listen.unwrap() };
        for kind in [
            abi::PLAYER_DEATH,
            abi::ENTITY_DROPS,
            abi::ANNOUNCEMENT,
            abi::PLAYER_JOIN,
        ] {
            for (priority, fails) in [(abi::LOW, 1), (abi::NORMAL, 0), (abi::MONITOR, 0)] {
                let status = unsafe { listen(kind, priority, 0, Some(listener), fails) };
                assert_eq!(status, Status::OK);
            }
        }
        Status::OK
    }
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        on_load: Some(load),
        ..DESCRIPTOR
    };
    unsafe { loader.register("edits", Path::new("."), &descriptor) }.unwrap();
    let table = loader.freeze().unwrap();
    let mut seen = Settled::default();
    unsafe {
        table.dispatch(&mut abi::PlayerDeath::default(), &mut seen, None);
        table.dispatch(&mut abi::EntityDrops::default(), &mut seen, None);
        table.dispatch(&mut abi::Announcement::default(), &mut seen, None);
        table.dispatch(&mut abi::PlayerJoin::default(), &mut seen, None);
    }
    let each = |group, kind| [false, true, false].map(|accept| (group, kind, accept));
    let expected: Vec<_> = [
        each("entity", abi::PLAYER_DEATH),
        each("item", abi::ENTITY_DROPS),
        each("server", abi::ANNOUNCEMENT),
    ]
    .concat();
    assert_eq!(seen.0, expected);
}

#[test]
fn a_crossing_is_only_refused_when_it_may_be() {
    extern "C" fn refuse(header: *mut abi::EventHeader, _: u64) -> Status {
        let event = unsafe { &mut *header.cast::<abi::RegionCross>() };
        event.can_cancel = 1;
        event.header.flags |= abi::CANCELLED;
        Status::OK
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        unsafe { (*host).listen.unwrap()(abi::REGION_CROSS, abi::NORMAL, 0, Some(refuse), 0) }
    }
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        on_load: Some(load),
        ..DESCRIPTOR
    };
    unsafe { loader.register("gate", Path::new("."), &descriptor) }.unwrap();
    let table = loader.freeze().unwrap();
    for can_cancel in [0, 1] {
        let mut event = abi::RegionCross {
            can_cancel,
            ..Default::default()
        };
        unsafe { table.dispatch_to(|_, _| true, &mut event, &mut (), None) };
        assert_eq!(event.header.flags & abi::CANCELLED != 0, can_cancel == 1);
        assert_eq!(event.can_cancel, can_cancel);
    }
}

#[test]
fn an_addressed_event_reaches_only_its_plugin_and_each_sees_its_own_copy() {
    thread_local! { static SEEN: RefCell<Vec<(String, u64)>> = const { RefCell::new(Vec::new()) }; }
    fn saw(user: u64) {
        let plugin = current_callback().unwrap().0;
        SEEN.with_borrow_mut(|seen| seen.push((plugin, user)));
    }
    extern "C" fn click(header: *mut abi::EventHeader, _: u64) -> Status {
        let event = unsafe { &mut *header.cast::<abi::WindowClick>() };
        saw(event.user);
        event.header.flags |= abi::CANCELLED;
        Status::OK
    }
    extern "C" fn trade(header: *mut abi::EventHeader, _: u64) -> Status {
        saw(unsafe { &*header.cast::<abi::PlayerTrade>() }.user);
        Status::OK
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let listen = unsafe { (*host).listen.unwrap() };
        for (kind, call) in [
            (abi::WINDOW_CLICK, click as abi::ListenerFn),
            (abi::PLAYER_TRADE, trade),
        ] {
            let status = unsafe { listen(kind, abi::NORMAL, 0, Some(call), 0) };
            assert_eq!(status, Status::OK);
        }
        Status::OK
    }
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        on_load: Some(load),
        ..DESCRIPTOR
    };
    for id in ["alpha", "beta"] {
        unsafe { loader.register(id, Path::new("."), &descriptor) }.unwrap();
    }
    let table = loader.freeze().unwrap();
    let seen = || SEEN.with_borrow_mut(std::mem::take);

    for (owner, id) in [(0, "alpha"), (1, "beta")] {
        let mut event = abi::WindowClick {
            user: 1,
            ..Default::default()
        };
        unsafe { table.dispatch_to(|plugin, _| plugin == owner, &mut event, &mut (), None) };
        assert_eq!(seen(), [(id.to_owned(), 1)]);
        assert_eq!(event.header.flags, abi::CANCELLED);
    }
    let mut event = abi::WindowClick::default();
    unsafe { table.dispatch_to(|_, _| false, &mut event, &mut (), None) };
    assert_eq!((seen(), event.header.flags), (vec![], 0));

    // 大家都收得到，但 `user` 只给开窗的那个。 / Everyone hears of it, only the owner sees `user`.
    let mut event = abi::PlayerTrade {
        user: 7,
        ..Default::default()
    };
    let own = |plugin, copy: &mut abi::PlayerTrade| {
        if plugin != 1 {
            copy.user = 0;
        }
        true
    };
    unsafe { table.dispatch_to(own, &mut event, &mut (), None) };
    assert_eq!(seen(), [("alpha".to_owned(), 0), ("beta".to_owned(), 7)]);
    assert_eq!(event.user, 7);
}

#[test]
fn the_default_level_decides_when_the_provider_abstains_fails_or_is_disabled() {
    unsafe extern "C" fn provider(
        _: *const abi::PermissionSubject,
        node: abi::Str,
        _: u64,
        out: *mut u8,
    ) -> Status {
        let (answer, status) = match unsafe { node.as_str() }.unwrap() {
            "yes.admin" => (1, Status::OK),
            "no.open" => (0, Status::OK),
            // 出错时写了什么都不算。 / Whatever a failing call wrote does not count.
            "fails.open" => (0, Status::INVALID),
            "fails.admin" => (1, Status::INVALID),
            "panics.open" => (0, Status::PANICKED),
            _ => (abi::PERMISSION_DEFAULT, Status::OK),
        };
        unsafe { out.write(answer) };
        status
    }
    unsafe extern "C" fn load(host: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        let host = unsafe { &*host };
        for (node, level) in [
            ("yes.admin", 4),
            ("no.open", 0),
            ("fails.open", 0),
            ("fails.admin", 4),
            ("panics.open", 0),
            ("maybe.open", 0),
            ("maybe.admin", 3),
        ] {
            let node = abi::Str::borrowed(node);
            assert_eq!(
                unsafe { host.permission_node.unwrap()(node, level) },
                Status::OK
            );
        }
        unsafe { host.permission_provider.unwrap()(Some(provider), 0) }
    }
    let mut loader = Loader::default();
    let descriptor = abi::PluginDescriptor {
        on_load: Some(load),
        ..DESCRIPTOR
    };
    unsafe { loader.register("ranks", Path::new("."), &descriptor) }.unwrap();
    let table = loader.freeze().unwrap();
    let allows = |level, node| table.allows(1, abi::Uuid::default(), "Alex", level, 0, node);
    // 答了就听它的，和等级无关。 / A plain answer wins over the level.
    assert!(allows(0, "yes.admin"));
    assert!(!allows(4, "no.open"));
    for node in ["maybe.open", "fails.open"] {
        assert!(allows(0, node), "{node}");
    }
    assert!(!allows(2, "maybe.admin"));
    assert!(allows(3, "maybe.admin"));
    assert!(!allows(3, "fails.admin"));
    assert!(!allows(4, "maybe.unregistered"));
    assert!(!table.plugins()[0].disabled());
    // 停用以后不再问它，全按缺省等级。 / Once disabled it is not asked again.
    assert!(allows(0, "panics.open"));
    assert!(table.plugins()[0].disabled());
    assert!(!allows(0, "yes.admin"));
    assert!(allows(0, "no.open"));
}

#[test]
fn callback_names_follow_the_event_numbers() {
    let name = |kind: u16| runtime::NAMES[usize::from(kind)];
    for (kind, expected) in [
        (abi::ENTITY_ATTRIBUTE_CHANGE, "EntityAttributeChange"),
        (abi::ENTITY_DROPS, "EntityDrops"),
        (abi::PLAYER_DYING, "PlayerDying"),
        (abi::LOGIN_VERDICT, "LoginVerdict"),
        (abi::REGION_CROSS, "RegionCross"),
    ] {
        assert_eq!(name(kind), expected);
    }
    assert_eq!(runtime::NAMES[abi::EVENT_COUNT], "command");
    assert_eq!(runtime::NAMES[runtime::ASYNC], "async task");
}
