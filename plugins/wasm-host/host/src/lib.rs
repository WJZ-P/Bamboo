//! 把沙箱里的组件插件当作一个原生插件跑在 Bamboo 里。
//!
//! 本库以 `wasm_host` 这个 id 被原生宿主装载，再从自己的 `plugins/` 目录装载每个 `.wasm`
//! 组件（下称 guest）。guest 的监听器、命令和任务都登记在 `wasm_host` 名下，由本库转到
//! 对应的 guest 实例。任何一个 guest 出错只停用它自己：原生回调总是返回成功，`wasm_host`
//! 和其余 guest 照常工作。
//!
//! Runs sandboxed component plugins inside Bamboo as one native plugin.
//!
//! The native host loads this library under the id `wasm_host`; it then loads every `.wasm`
//! component (a guest) from its own `plugins/` directory. Guest listeners, commands and
//! tasks are registered under `wasm_host` and routed here to the right guest instance. A
//! failing guest disables only itself: native callbacks always report success, so
//! `wasm_host` and the other guests keep working.

mod clock;
mod convert;
mod guest;
mod host;
mod imports;
mod limits;
mod state;
mod stats;
mod wasi;

/// 由契约生成的宿主侧绑定。 / Host bindings generated from the contract.
#[allow(missing_docs, clippy::too_many_arguments)]
pub(crate) mod wit {
    wasmtime::component::bindgen!({ path: "../wit/1.3.0", world: "plugin" });
}

use mc_bamboo_plugin_abi as abi;

static DESCRIPTOR: abi::PluginDescriptor = abi::PluginDescriptor {
    size: size_of::<abi::PluginDescriptor>() as u32,
    abi_major: abi::ABI_MAJOR,
    abi_minor: abi::ABI_MINOR,
    on_load: Some(host::on_load),
    on_enable: Some(host::on_enable),
    on_disable: Some(host::on_disable),
};

/// 原生插件入口。 / The native plugin entry point.
#[unsafe(no_mangle)]
pub extern "C" fn bamboo_plugin_v1() -> *const abi::PluginDescriptor {
    &DESCRIPTOR
}

/// 可选的统计入口，不属于冻结的函数表：把各 guest 的状态和取实例的累计数字写成一段 JSON。
/// 缓冲不够时在 `len` 里写需要的长度并返回 `TOO_OLD`。
///
/// Optional statistics entry outside the frozen table: writes every guest's state and
/// borrowing totals as JSON. When the buffer is too small it stores the needed length in
/// `len` and returns `TOO_OLD`.
///
/// # Safety
/// `out` 必须为空或指向一个有效的缓冲描述。 / `out` must be null or a valid buffer record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bamboo_plugin_stats_v1(out: *mut abi::TextBuffer) -> abi::Status {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return abi::Status::INVALID;
    };
    let Ok(text) = std::panic::catch_unwind(stats::render) else {
        return abi::Status::PANICKED;
    };
    let fits = text.len() <= out.capacity && (text.is_empty() || !out.ptr.is_null());
    out.len = text.len();
    if !fits {
        return abi::Status::TOO_OLD;
    }
    unsafe { core::ptr::copy_nonoverlapping(text.as_ptr(), out.ptr, text.len()) };
    abi::Status::OK
}
