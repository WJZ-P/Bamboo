//! 1.4 的共享货币、排行、落盘和插件之间的直接调用。现在只查参数，账本和名册那一侧由做经济的
//! 一路接在 `platform` 里；都不经过游戏层，所以没有对应的 `Context` 方法。
//!
//! 1.4 shared currencies, rankings, flushing and direct calls between plugins. Only arguments
//! are checked for now; the economy work wires them up in `platform`. None of them reaches the
//! game layer, so there are no matching `Context` methods.
use super::{
    ASYNC,
    anywhere::anywhere,
    args::{self, Result, check, rows},
    fault::traced,
    platform::{check_name, within},
};
use crate::{
    abi::{self, Status},
    manifest,
};

/// 请求和回答各最多这么长。 / Length of a request and of a reply.
const MESSAGE: usize = 262_144;

unsafe fn registered<'a>(name: abi::Str) -> Result<&'a str> {
    let name = unsafe { args::name(name) }?;
    check_name(name).map(|()| name)
}

pub(crate) unsafe extern "C" fn share_currency(name: abi::Str, plugin: abi::Str) -> Status {
    let answer = within(|_| {
        unsafe { registered(name) }?;
        let plugin = unsafe { args::name(plugin) }?;
        let component = plugin.strip_prefix("wasm.").unwrap_or(plugin);
        check(
            plugin == "*" || manifest::valid_id(component),
            (),
            "that is neither a plugin id nor *",
        )?;
        Err(Status::UNAVAILABLE)
    });
    traced!(args::status(answer.and_then(|answer| answer)))
}
pub(crate) unsafe extern "C" fn currency_top(
    name: abi::Str,
    _offset: u32,
    out: *mut abi::AccountRow,
    capacity: u32,
    count: *mut u32,
) -> Status {
    // 分页取的，后面还有人也不算装不下：接的时候最多交回 `capacity` 行。
    // Paged: more accounts after this page is not a short buffer, so return at most `capacity`.
    unsafe {
        rows(out, capacity, count, || {
            within(|_| {
                registered(name)?;
                Err(Status::UNAVAILABLE)
            })?
        })
    }
}
pub(crate) unsafe extern "C" fn sync_currency(name: abi::Str) -> Status {
    // 等落盘会停住这条线程，岛和主控都停不起。
    // Waiting for the disk blocks this thread, which islands and the master cannot afford.
    traced!(args::status(args::kind(ASYNC).and_then(|()| {
        unsafe { registered(name) }?;
        Err(Status::UNAVAILABLE)
    })))
}
pub(crate) unsafe extern "C" fn provide_call(
    name: abi::Str,
    version: u32,
    call: Option<abi::ServiceCallFn>,
    _user: u64,
) -> Status {
    let provide = || {
        unsafe { registered(name) }?;
        check(
            version != 0 && call.is_some(),
            (),
            "the version is 0, or there is no function to call",
        )?;
        Err(Status::UNAVAILABLE)
    };
    // `on_load` 里和以后的回调里都能发布。 / Allowed during on_load and in later callbacks.
    traced!(args::status(if crate::loading() {
        args::loading(|_| provide())
    } else {
        anywhere(|_, _| provide())
    }))
}
pub(crate) unsafe extern "C" fn call_service(
    name: abi::Str,
    version: u32,
    request: abi::Str,
    reply: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(reply, || -> Result<Vec<u8>> {
            within(|_| {
                registered(name)?;
                args::text(request, MESSAGE)?;
                check(version != 0, (), "the version is 0")?;
                Err(Status::UNAVAILABLE)
            })?
        })
    }
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{inside, judge, str},
        },
        *,
    };
    use std::ptr::null_mut;

    unsafe extern "C" fn serve(
        _: abi::Str,
        _: abi::Str,
        _: abi::ServiceAnswerFn,
        _: *mut u8,
        _: u64,
    ) -> Status {
        Status::OK
    }

    #[test]
    fn arguments_are_checked() {
        let mut count = 0u32;
        let count: *mut u32 = &mut count;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        judge!(Some(TASK), passes {
            share_currency(str("coins"), str("*"));
            share_currency(str("coins"), str("wasm.shop"));
            currency_top(str("coins"), 0, null_mut(), 0, count);
            provide_call(str("shop.price"), 1, Some(serve), 0);
            call_service(str("shop.price"), 1, str(""), buffer);
        } fails {
            share_currency(str("Coins"), str("*"));
            share_currency(str("coins"), str("No Such"));
            currency_top(str(""), 0, null_mut(), 0, count);
            currency_top(str("coins"), 0, null_mut(), 1, count);
            provide_call(str("shop.price"), 0, Some(serve), 0);
            provide_call(str("shop.price"), 1, None, 0);
            call_service(str("shop.price"), 0, str(""), buffer);
            call_service(str("shop.price"), 1, str(&"x".repeat(MESSAGE + 1)), buffer);
            call_service(str("shop.price"), 1, str(""), null_mut());
        });
        judge!(None, passes {
            provide_call(str("shop.price"), 1, Some(serve), 0);
        } fails {
            provide_call(str("shop.price"), 0, Some(serve), 0);
        });
        judge!(Some(ASYNC), passes { sync_currency(str("coins")); } fails { sync_currency(str("")); });
        inside(TASK, &mut (), || {
            let waited = unsafe { sync_currency(str("coins")) };
            assert_eq!(waited, Status::NO_CONTEXT);
        });
    }
}
