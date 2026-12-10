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
    let mut table = loader.freeze().unwrap();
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
fn static_example_uses_the_same_descriptor_and_registrar() {
    let root = tempfile::tempdir().unwrap();
    let mut loader = Loader::default();
    unsafe { loader.register("guard", root.path(), guard::bamboo_plugin_v1()) }.unwrap();
    let mut table = loader.freeze().unwrap();
    table.enable();
    table.disable();
    assert!(!table.plugins()[0].disabled());
}
