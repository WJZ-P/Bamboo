//! 组件适配器。服务端给每个加载成功的组件分配独立的 `wasm.<id>` 身份。
//! Each successful component registration has a distinct server identity. Listeners,
//! commands, tasks, permission checks and lifecycle callbacks execute under its owner.
//! A fault discards the instance it happened in; repeated ones disable that component while the
//! adapter and its peers keep running.

mod clock;
mod convert;
mod exports;
mod guest;
mod host;
mod imports;
mod kv;
mod limits;
mod restart;
mod state;
mod stats;
mod wasi;

/// 由契约生成的宿主侧绑定。 / Host bindings generated from the contract.
#[allow(missing_docs, clippy::too_many_arguments)]
pub(crate) mod wit {
    wasmtime::component::bindgen!({ path: "../wit/1.4.0", world: "plugin" });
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
