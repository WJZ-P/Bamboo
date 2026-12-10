//! 对拍用的静态空插件。 / Static identity plugin for parity runs.
use super::*;
use std::sync::OnceLock;

static RUN: OnceLock<abi::RunGlobalFn> = OnceLock::new();
extern "C" fn event(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    abi::Status::OK
}
unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
    let host = unsafe { &*h };
    RUN.get_or_init(|| host.run_global.unwrap());
    for kind in abi::PLAYER_JOIN..=abi::BLOCK_PLACE {
        let status = unsafe { host.listen.unwrap()(kind, abi::NORMAL, 0, Some(event), 0) };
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
    static DESCRIPTOR: abi::PluginDescriptor = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(enable),
        on_disable: Some(disable),
    };
    let mut loader = Loader::default();
    unsafe { loader.register("noop", Path::new("."), &DESCRIPTOR) }
        .expect("static noop descriptor");
    loader.freeze().unwrap()
}
