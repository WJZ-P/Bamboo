//! `/debug` 和 `/perf` 在每轮循环开头的那一步，见 [`crate::command::profiling`]。
//!
//! The per-loop step of `/debug` and `/perf`, see [`crate::command::profiling`].

use std::time::Instant;

use super::{HOME_REGION, World};
use crate::island::Borrow;

impl World {
    /// 官方 `runServer` 每轮开头：`/perf` 的结束和开始、`/debug` 的延迟开始，以及取回写完的
    /// `/perf` 报告。都没在用时只看几个字段。
    ///
    /// The start of each vanilla `runServer` loop: `/perf` stops and starts, the delayed
    /// `/debug` start, and finished `/perf` reports. Only a few fields are read when idle.
    pub(super) fn tick_profilers(&mut self) {
        let global = &mut self.master.global;
        if !global.profilers.active() {
            return;
        }
        let ticks = global.server_ticks();
        let stopped = global.profilers.begin_tick(Instant::now(), ticks);
        let saved = global.profilers.take_saved();
        let message = stopped.as_ref().map(|s| (s.source, s.message.clone()));
        if let Some(stopped) = stopped {
            let dir = self.master.world_dir.as_deref();
            let server_dir = dir
                .and_then(|dir| dir.parent())
                .map(|dir| dir.to_path_buf());
            let level = dir
                .and_then(|dir| dir.file_name())
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            self.master
                .global
                .profilers
                .save_report(stopped, server_dir, level);
        }
        if message.is_none() && saved.is_empty() {
            return;
        }
        self.run_or_hold(Box::new(move |world| {
            world.on_master(HOME_REGION, Borrow::All, |_, region| {
                crate::command::profiling::send_perf_messages(region, message, saved);
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::packets::play::clientbound;
    use mc_bamboo_protocol::packet::play::PlayRequest;

    use crate::world::tests::Harness;

    fn chat_keys(client: &crate::world::tests::Client) -> Vec<String> {
        let keys = [
            "commands.perf.started",
            "commands.perf.stopped",
            "commands.perf.reportFailed",
            "commands.debug.started",
            "commands.debug.stopped",
        ];
        client
            .take_frames()
            .iter()
            .filter(|frame| frame.id == clientbound::SYSTEM_CHAT)
            .filter_map(|frame| {
                keys.iter()
                    .find(|key| frame.body.windows(key.len()).any(|w| w == key.as_bytes()))
                    .map(|key| (*key).to_owned())
            })
            .collect()
    }

    #[test]
    fn a_world_loop_runs_perf_and_debug_and_reports_back_to_the_player() {
        let mut server = Harness::new(2);
        let client = server.join("Owner");
        server.tick();
        client.take_frames();
        server
            .world
            .islands
            .region
            .players
            .get_mut(&client.id)
            .unwrap()
            .permission_level = 4;
        server.request(&client, PlayRequest::unsigned_command("perf start"));
        server.request(&client, PlayRequest::unsigned_command("debug start"));
        server.tick();
        assert_eq!(
            chat_keys(&client),
            ["commands.perf.started", "commands.debug.started"]
        );
        server.tick();
        server.tick();
        server.request(&client, PlayRequest::unsigned_command("perf stop"));
        server.request(&client, PlayRequest::unsigned_command("debug stop"));
        server.tick();
        // `/debug stop` 当场回；`/perf` 在下一轮开头停下，测试世界不存档，报告写不了。
        // `/debug stop` answers at once; `/perf` stops at the next loop, and the unsaved test
        // world cannot hold the report.
        assert_eq!(chat_keys(&client), ["commands.debug.stopped"]);
        let mut keys = Vec::new();
        for _ in 0..200 {
            server.tick();
            keys.extend(chat_keys(&client));
            if keys.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            keys,
            ["commands.perf.stopped", "commands.perf.reportFailed"]
        );
        assert!(!server.world.master.global.profilers.active());
    }
}
