//! 对拍用的静态空插件。 / Static identity plugin for parity runs.
use super::*;
use std::sync::OnceLock;

static RUN: OnceLock<abi::RunGlobalFn> = OnceLock::new();
extern "C" fn event(_: *mut abi::EventHeader, _: u64) -> abi::Status {
    abi::Status::OK
}
unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> abi::Status {
    register(unsafe { &*h }, event, 0, true)
}
unsafe extern "C" fn load_parallel(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, event, 0, false)
}
unsafe extern "C" fn load_spawn_veto(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, veto, u64::from(abi::ENTITY_SPAWN), true)
}
unsafe extern "C" fn load_attack_veto(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(
        unsafe { &*h },
        veto,
        u64::from(abi::PLAYER_ATTACK_ENTITY),
        false,
    )
}
unsafe extern "C" fn load_negative(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, veto, u64::from(abi::PLAYER_CHAT), false)
}
unsafe extern "C" fn load_air_veto(
    h: *const abi::HostTable,
    _: *const abi::LoadInfo,
) -> abi::Status {
    register(unsafe { &*h }, veto, u64::from(abi::USE_AIR), false)
}
unsafe extern "C" fn veto(e: *mut abi::EventHeader, kind: u64) -> abi::Status {
    let e = unsafe { &mut *e };
    if u64::from(e.kind) == kind {
        e.flags |= abi::CANCELLED;
    }
    abi::Status::OK
}
fn register(
    host: &abi::HostTable,
    listener: abi::ListenerFn,
    cookie: u64,
    precise: bool,
) -> abi::Status {
    RUN.get_or_init(|| host.run_global.unwrap());
    for kind in abi::PLAYER_JOIN..abi::EVENT_COUNT as u16 {
        if !precise
            && if kind < 128 {
                (abi::PRECISE_ENTITY_EVENTS | abi::ORDERED_ENTITY_EVENTS | abi::ENTITY_TABLE_EVENTS)
                    & (1 << kind)
                    != 0
            } else {
                (abi::PRECISE_EXTENDED_EVENTS | abi::ORDERED_EXTENDED_EVENTS) & (1 << (kind - 128))
                    != 0
            }
        {
            continue;
        }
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

/// 空监听，保留配置的实体驱动。 / Identity listeners compatible with parallel entity ticks.
pub fn parallel_noop() -> HookTable {
    build(load_parallel)
}
/// 拒绝生成的精确驱动负对照。 / Negative control for the precise parity group.
pub fn spawn_veto_noop() -> HookTable {
    build(load_spawn_veto)
}
/// 拒绝玩家攻击的并行负对照。 / Negative control for the parallel parity group.
pub fn attack_veto_noop() -> HookTable {
    build(load_attack_veto)
}

/// 构造环境指定的对拍插件。 / Build the parity plugin selected for this process.
pub fn parity_from_env() -> Option<HookTable> {
    Some(match std::env::var("BAMBOO_TEST_PLUGIN").ok()?.as_str() {
        "noop" => parallel_noop(),
        "noop-precise" => noop(),
        "noop-cancel-spawn" => spawn_veto_noop(),
        "noop-cancel-attack" => attack_veto_noop(),
        "noop-cancel-air" => air_veto_noop(),
        "noop-cancel-chat" => cancelling_noop(),
        _ => return None,
    })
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
    let mut table = loader.freeze().unwrap();
    table.parity = true;
    table
}
