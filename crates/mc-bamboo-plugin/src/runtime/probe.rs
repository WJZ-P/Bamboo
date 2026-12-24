//! 1.4 入口的测试台。空上下文里，参数查过了的调用走到游戏层，得到 `UNAVAILABLE`；没查过的停在
//! 门口，得到 `INVALID`；没有回调帧的是 `NO_CONTEXT`。
//!
//! Test bench for the 1.4 entry points. With an empty context a call that passes the checks
//! reaches the game layer and answers `UNAVAILABLE`, one that fails them stops at the door with
//! `INVALID`, and without a callback frame everything is `NO_CONTEXT`.
use super::*;
use crate::Loader;
use std::path::Path;

unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
    Status::OK
}
extern "C" fn lifecycle() -> Status {
    Status::OK
}

/// 一个什么都不做的插件。 / A plugin that does nothing.
pub(super) fn table() -> HookTable {
    let descriptor = abi::PluginDescriptor {
        size: size_of::<abi::PluginDescriptor>() as u32,
        abi_major: abi::ABI_MAJOR,
        abi_minor: abi::ABI_MINOR,
        on_load: Some(load),
        on_enable: Some(lifecycle),
        on_disable: Some(lifecycle),
    };
    let mut loader = Loader::default();
    unsafe { loader.register("probe", Path::new("."), &descriptor) }.unwrap();
    loader.freeze().unwrap()
}

/// 在这一种回调里跑，像插件那样。 / Run inside this kind of callback, as a plugin would.
pub(super) fn inside(kind: usize, ctx: &mut dyn Context, work: impl FnOnce()) {
    table().callback(0, kind, ctx, None, || {
        work();
        Status::OK
    });
}

/// 在 `on_load` 里跑。 / Run during `on_load`.
pub(super) fn loading(work: impl FnOnce()) {
    let frame = crate::load_frame(
        "probe",
        ".",
        abi::ABI_MINOR,
        lifecycle,
        lifecycle,
        None,
        0,
        false,
        None,
        None,
    );
    crate::invoke(frame, || {
        work();
        Status::OK
    });
}

pub(super) type Case<'a> = (&'static str, &'a dyn Fn() -> Status);

/// `$place` 是 `NAMES` 下标或 `on_load`。 / `$place` is an index of `NAMES` or `on_load`.
macro_rules! judge {
    ($place:expr, passes { $($good:expr;)* } fails { $($bad:expr;)* }) => {
        $crate::runtime::probe::weigh(
            $place,
            &[$((stringify!($good), &|| unsafe { $good })),*],
            &[$((stringify!($bad), &|| unsafe { $bad })),*],
        )
    };
}
pub(super) use judge;

/// `None` 是 `on_load`。 / `None` is `on_load`.
pub(super) fn weigh(place: Option<usize>, passes: &[Case<'_>], fails: &[Case<'_>]) {
    for (what, call) in passes {
        assert_eq!(call(), Status::NO_CONTEXT, "no callback: {what}");
    }
    let run = || {
        for (what, call) in passes {
            assert_eq!(call(), Status::UNAVAILABLE, "passes: {what}");
        }
        for (what, call) in fails {
            assert_eq!(call(), Status::INVALID, "fails: {what}");
        }
    };
    match place {
        Some(kind) => inside(kind, &mut (), run),
        None => loading(run),
    }
}

pub(super) unsafe extern "C" fn done(_: Handle, _: u64) -> Status {
    Status::OK
}

pub(super) fn str(value: &str) -> abi::Str {
    abi::Str::borrowed(value)
}
