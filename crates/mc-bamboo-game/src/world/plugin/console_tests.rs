use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use std::{path::Path, sync::Mutex};

use super::super::{Inbound, tests::Harness};

struct Console;
static OBSERVED: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

impl Plugin for Console {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::CONSOLE_COMMAND, abi::NORMAL, false, 0)?;
        reg.monitor(abi::CONSOLE_COMMAND, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if matches!(event.data, EventData::ConsoleCommand("stop")) {
            event.set_cancelled(true);
        }
        Ok(())
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::ConsoleCommand(input) = event.data else {
            return Err(Status::INVALID);
        };
        assert_eq!(event.player, 0);
        OBSERVED
            .lock()
            .unwrap()
            .push((input.to_owned(), event.cancelled()));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Console, static_when = test);

#[test]
fn console_preprocessing_sees_invalid_input_and_can_veto_stop() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("console", Path::new("."), bamboo_plugin_v1())
                .unwrap()
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        for line in ["//invalid", "/stop"] {
            h.inbox_sender()
                .send(Inbound::ConsoleCommand(line.to_owned()))
                .unwrap();
            h.tick();
        }
        assert_eq!(
            std::mem::take(&mut *OBSERVED.lock().unwrap()),
            [("/invalid".to_owned(), false), ("stop".to_owned(), true)]
        );
        assert!(!h.world.master.global.admin.stop_requested);
        h.world.plugins.as_ref().unwrap().hooks.disable();
    }
}
