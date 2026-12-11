use bamboo_plugin::{Event, Plugin, Registrar, Status, abi};
use mc_bamboo_plugin::{SLOW_WINDOW, TIMING_SAMPLE};
use std::{path::Path, time::Duration};

use super::super::tests::Harness;

/// 每次生长回调睡 1 ms。 / Sleeps 1 ms in every growth callback.
struct Sleepy;
const NAP: Duration = Duration::from_millis(1);

impl Plugin for Sleepy {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::BLOCK_GROW, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, _: &mut Event<'_>, _: u64) -> Result<(), Status> {
        std::thread::sleep(NAP);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Sleepy, static_when = test);

/// 岛每 32 刻结一窗，窗里抽中回调的实测和进剖析器，不放大；没满一窗时不记。
/// An island closes a window every 32 ticks with the unscaled sampled sum.
#[test]
fn an_island_window_records_the_sampled_callback_time() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("sleepy", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let grow = || abi::BlockGrow {
        header: abi::EventHeader {
            size: size_of::<abi::BlockGrow>() as u32,
            kind: abi::BLOCK_GROW,
            flags: 0,
        },
        ..Default::default()
    };
    // 第 0 次和第 32 次抽中。 / Calls 0 and 32 are sampled.
    for _ in 0..=TIMING_SAMPLE {
        crate::plugin::scoped(region, |session, call, lease| unsafe {
            session.hooks.dispatch(&mut grow(), call, lease)
        });
    }
    for _ in 1..SLOW_WINDOW {
        region.advance_tick();
    }
    assert!(region.profiler.plugin_window(0).is_none());
    region.advance_tick();
    let window = region.profiler.plugin_window(0).unwrap();
    let nap = u64::try_from(NAP.as_nanos()).unwrap();
    assert_eq!(window.count(), 1);
    let sum = u64::try_from(window.sum()).unwrap();
    assert!(
        (2 * nap..2 * nap * TIMING_SAMPLE).contains(&sum),
        "two sampled naps, unscaled: {sum}"
    );
    for _ in 0..SLOW_WINDOW {
        region.advance_tick();
    }
    let window = region.profiler.plugin_window(0).unwrap();
    assert_eq!(window.count(), 2);
    assert_eq!(
        u64::try_from(window.sum()).unwrap(),
        sum,
        "the next window is empty"
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
