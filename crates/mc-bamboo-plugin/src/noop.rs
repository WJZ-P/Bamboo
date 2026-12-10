//! 对拍用的静态空插件。 / Static identity plugin for parity runs.
use super::*;
use std::sync::OnceLock;

static RUN: OnceLock<abi::RunGlobalFn> = OnceLock::new();
extern "C" fn event(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    abi::Status::OK
}
unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
    register(unsafe { &*h }, event, 0)
}
unsafe extern "C" fn load_negative(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, veto, u64::from(abi::PLAYER_CHAT))
}
unsafe extern "C" fn load_air_veto(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, veto, u64::from(abi::USE_AIR))
}
unsafe extern "C" fn veto(e: *mut abi::EventHeader, kind: u64) -> abi::Status {
    let e = unsafe { &mut *e };
    if u64::from(e.kind) == kind {
        e.flags |= abi::CANCELLED;
    }
    abi::Status::OK
}
fn register(host: &abi::HostTable, listener: abi::ListenerFn, cookie: u64) -> abi::Status {
    RUN.get_or_init(|| host.run_global.unwrap());
    for kind in abi::PLAYER_JOIN..abi::EVENT_COUNT as u16 {
        let status = unsafe { host.listen.unwrap()(kind, abi::NORMAL, 0, Some(listener), cookie) };
        if status != abi::Status::OK {
            return status;
        }
    }
    abi::Status::OK
}
extern "C" fn repeat(_: u64, _: u64) -> abi::Status {
    enable()
}
extern "C" fn enable() -> abi::Status {
    unsafe {
        RUN.get().unwrap()(
            1,
            abi::Task {
                call: Some(repeat),
                retired: None,
                user: 0,
            },
        )
    }
}
extern "C" fn disable() -> abi::Status {
    abi::Status::OK
}
/// 仅在显式选择时构造，登记走与动态库相同的路径。
/// Construct only when requested, through the same registration path as a native library.
pub fn noop() -> HookTable {
    build(load)
}
/// 故意取消聊天的同一个空插件，用来检查对拍能抓住变化。
/// Negative control for the parity gate: cancel chat in the same identity plugin.
pub fn cancelling_noop() -> HookTable {
    build(load_negative)
}
/// 取消对空气使用，用于校验交互门槛。 / Veto air use for the interaction parity control.
pub fn air_veto_noop() -> HookTable {
    build(load_air_veto)
}

fn build(on_load: abi::LoadFn) -> HookTable {
    let descriptor = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(on_load),
        on_enable: Some(enable),
        on_disable: Some(disable),
    };
    let mut loader = Loader::default();
    unsafe { loader.register("noop", Path::new("."), &descriptor) }
        .expect("static noop descriptor");
    loader.freeze().unwrap()
}
