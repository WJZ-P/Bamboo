//! 1.4 的共享货币、排行、等落盘和插件之间的直接调用。账本和名册在 `platform` 里，都不经过游戏层，
//! 所以没有对应的 `Context` 方法。
//!
//! 1.4 shared currencies, rankings, waiting for the disk and direct calls between plugins. Ledgers
//! and the registry live in `platform`. None of them reaches the game layer, so there are no
//! matching `Context` methods.
use super::{
    ASYNC, Active, SERVICE,
    anywhere::anywhere,
    args::{self, Result, check, rows},
    fault::{explain, no_context, traced},
    platform::{self, calls, check_name},
};
use crate::{
    Provided,
    abi::{self, Status},
    fail, manifest,
};

/// 请求和回答各最多这么长。 / Length of a request and of a reply.
const MESSAGE: usize = 262_144;

unsafe fn registered<'a>(name: abi::Str) -> Result<&'a str> {
    let name = unsafe { args::name(name) }?;
    check_name(name).map(|()| name)
}

pub(crate) unsafe extern "C" fn share_currency(name: abi::Str, plugin: abi::Str) -> Status {
    traced!(args::status(platform::anywhere(|f| {
        let name = unsafe { registered(name) }?;
        let plugin = unsafe { args::name(plugin) }?;
        let component = plugin.strip_prefix("wasm.").unwrap_or(plugin);
        check(
            plugin == "*" || manifest::valid_id(component),
            (),
            "that is neither a plugin id nor *",
        )?;
        f.hooks.frozen.platform.share_currency(f, name, plugin)
    })))
}
pub(crate) unsafe extern "C" fn currency_top(
    name: abi::Str,
    offset: u32,
    out: *mut abi::AccountRow,
    capacity: u32,
    count: *mut u32,
) -> Status {
    // 分页取的，后面还有人也不算装不下：最多交回 `capacity` 行。
    // Paged: more accounts after this page is not a short buffer, so return at most `capacity`.
    unsafe {
        rows(out, capacity, count, || {
            platform::anywhere(|f| {
                let name = registered(name)?;
                let limit = capacity.min(args::ROWS);
                f.hooks.frozen.platform.currency_top(f, name, offset, limit)
            })
        })
    }
}
pub(crate) unsafe extern "C" fn sync_currency(name: abi::Str) -> Status {
    // 等落盘会停住这条线程，岛和主控都停不起。
    // Waiting for the disk blocks this thread, which islands and the master cannot afford.
    traced!(args::status(args::kind(ASYNC).and_then(|()| {
        let name = unsafe { registered(name) }?;
        platform::anywhere(|f| f.hooks.frozen.platform.sync_currency(f, name))
    })))
}
pub(crate) unsafe extern "C" fn provide_call(
    name: abi::Str,
    version: u32,
    call: Option<abi::ServiceCallFn>,
    user: u64,
) -> Status {
    let offer = |plugin| -> Result<_> {
        let name = unsafe { registered(name) }?;
        let call = call
            .filter(|_| version != 0)
            .ok_or_else(|| fail!(INVALID, "the version is 0, or there is no function to call"))?;
        let offer = Provided {
            plugin,
            version,
            call,
            user,
        };
        Ok((name, offer))
    };
    // `on_load` 里和以后的回调里都能发布。 / Allowed during on_load and in later callbacks.
    traced!(args::status(if crate::loading() {
        args::loading(|frame| {
            let (name, offer) = offer(frame.index)?;
            if frame.offered.iter().any(|taken| taken == name) {
                return Err(calls::name_taken(name));
            }
            if frame.offers.len() >= calls::OFFERS && !frame.offers.contains_key(name) {
                return Err(calls::too_many());
            }
            frame.offers.insert(name.to_owned(), offer);
            Ok(())
        })
    } else {
        anywhere(|hooks, plugin| {
            let (name, offer) = offer(plugin)?;
            hooks.frozen.platform.provide_call(hooks, name, offer)
        })
    }))
}
pub(crate) unsafe extern "C" fn call_service(
    name: abi::Str,
    version: u32,
    request: abi::Str,
    reply: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(reply, || {
            platform::anywhere(|f| {
                let name = registered(name)?;
                let request = args::text(request, MESSAGE)?;
                check(version != 0, (), "the version is 0")?;
                let capacity = (*reply).capacity;
                if let Some(answer) = f.calls.fetch(name, version, request, capacity) {
                    return Ok(answer);
                }
                let answer = call(f, name, version, request)?;
                if answer.len() > capacity {
                    f.calls.keep(name, version, request, &answer);
                }
                Ok(answer)
            })
        })
    }
}

/// 在这条线程上、借着调用方的上下文叫对方。 / Call the provider on this thread with the caller's context.
fn call(f: &Active<'_>, name: &str, version: u32, request: &str) -> Result<String> {
    let offer = f
        .hooks
        .frozen
        .platform
        .provider_of(f.hooks, name, version)?;
    // 再深一层就超过八层了。 / One more level would exceed eight.
    if f.depth >= 8 {
        return Err(fail!(
            REFUSED,
            "plugins already call each other eight levels deep"
        ));
    }
    let context = f.context.try_borrow_mut();
    let mut context = context.map_err(|_| no_context(f))?;
    // 登录和服务器列表的回调手里是那次请求，被调的插件不能替调用方答复它。
    // Login and server list callbacks hold that request, which a called plugin must not answer.
    let mut nothing = ();
    let context = if f.world {
        &mut **context
    } else {
        &mut nothing
    };
    let mut reply = calls::Reply::new(MESSAGE);
    let (caller, request) = (
        abi::Str::borrowed(f.plugin.id()),
        abi::Str::borrowed(request),
    );
    let output = (&raw mut reply).cast();
    let status = f.hooks.labelled(
        offer.plugin,
        SERVICE,
        Some(name),
        context,
        f.lease,
        || unsafe { (offer.call)(caller, request, calls::Reply::answer, output, offer.user) },
    );
    match status {
        Status::OK => Ok(reply.into_text()),
        // 对方 panic 只停用对方；原样交回去，调用方一个 `?` 就把自己也停用了。`TOO_SMALL` 会被当成
        // 缓冲不够长。
        // A panic only disables the provider. Passed on as it is, one `?` would disable the caller
        // too, and `TOO_SMALL` would be taken for a short buffer.
        Status::PANICKED | Status::TOO_SMALL => Err(fail!(
            UNAVAILABLE,
            "the provider of {name} went wrong; its own log line says how"
        )),
        // 对方说的 `TOO_OLD` 也要带原因，不然会当成「缓冲不够长」。
        // `TOO_OLD` from the provider needs a reason too, or it passes for a short buffer.
        status => Err(explain(
            status,
            format_args!("the provider of {name} answered with this error"),
        )),
    }
}

#[cfg(test)]
mod tests;
