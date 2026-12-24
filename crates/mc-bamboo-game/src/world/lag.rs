//! 世界这一头的「为什么卡」：每刻记一笔，窗口关上时把主控手里的情况凑给 [`LagWatch`]。
//!
//! The world's side of "why is it lagging": note every tick, and when a window closes hand
//! [`LagWatch`] what the master knows.

use std::time::Instant;

use mc_bamboo_core::DimId;
use mc_bamboo_world::director::RegionId;

use super::World;
use crate::lag::{self, LagEvent, LagPlace, LagWatch, Tick};

impl World {
    /// 跟不上的时候把证据交给 `send`。它在世界线程上被调用，不能等待也不能做 IO。
    /// Hand evidence to `send` whenever the world falls behind. It is called on the world
    /// thread and must neither block nor do IO.
    pub fn watch_lag(&mut self, send: impl FnMut(LagEvent) + Send + 'static) {
        self.master.lag = Some(Box::new(LagWatch::new(Box::new(send))));
    }

    /// 插件把谁从名单里隐掉了，每次变化交给 `send` 一份全的。
    /// Hand `send` everyone plugins hide from lists, in full, on every change.
    pub fn watch_unlisted(
        &mut self,
        send: impl Fn(std::collections::HashSet<uuid::Uuid>) + Send + 'static,
    ) {
        self.unlisted_listener = Some(Box::new(send));
    }

    /// 主控刚跑完一刻。 / The master has just finished a tick.
    pub(super) fn watch_tick(&mut self, expected: Instant, started: Instant, finished: Instant) {
        let functions = crate::datapack::take_functions_spent();
        self.profiler().note_functions(functions);
        let between = std::mem::take(&mut self.master.between_ticks);
        let Some(mut lag) = self.master.lag.take() else {
            return;
        };
        if self.master.paused || self.master.sprinting_this_tick {
            lag.restart();
        } else {
            let tick = Tick {
                expected,
                started,
                finished,
                waited: self.master.island_wait,
                between,
                interval: self.master.global.tick_rate.interval,
            };
            if lag.tick(&tick, || self.profiler().times_of_ended_tick()) {
                let ticks = lag.ticks();
                let scene = self.lag_scene(finished, ticks);
                lag.close(finished, &scene, &|id| self.lag_place(id));
            }
        }
        self.master.lag = Some(lag);
    }

    fn lag_scene(&self, now: Instant, ticks: u32) -> lag::Scene {
        let away = self
            .islands
            .away_ids()
            .into_iter()
            .filter_map(|id| {
                let away = self.islands.away(id)?;
                Some((id, now.saturating_duration_since(away.dispatched)))
            })
            .collect();
        let hosts = || self.master.host.iter();
        lag::Scene {
            away,
            generating: hosts()
                .map(|host| host.compute_in_pool() + host.compute_backlog())
                .sum(),
            online: self.master.global.latencies(),
            disks: hosts()
                .filter_map(|host| host.io())
                .map(mc_bamboo_storage::chunk_io::ChunkIo::disk_load)
                .collect(),
            server_plugins: self.plugins.as_ref().map_or_else(Vec::new, |session| {
                crate::plugin::take_thread_estimates(&session.hooks, ticks)
            }),
        }
    }

    /// 岛 `from` 刚并进 `into`。 / Island `from` has just been merged into `into`.
    pub(super) fn lag_islands_merged(&mut self, into: RegionId, from: RegionId) {
        if let Some(mut lag) = self.master.lag.take() {
            lag.merged(into, from, || self.lag_place(into));
            self.master.lag = Some(lag);
        }
    }

    /// 岛 `id` 在哪个维度、上面有谁。 / Where island `id` is and who is on it.
    fn lag_place(&self, id: RegionId) -> LagPlace {
        // 先看它在不在外面：碰一个正在跑的岛会 panic。
        // Ask first whether it is away: touching a running island panics.
        let (dim, players) = if let Some(away) = self.islands.away(id) {
            (away.dim, self.islands.players_away_on(id).to_vec())
        } else if let Some(island) = self.islands.get(id) {
            let region = &island.region;
            (region.dim, region.players.keys().copied().collect())
        } else {
            (DimId::Overworld, Vec::new())
        };
        let mut names: Vec<String> = players
            .into_iter()
            .filter_map(|player| self.master.global.online_name(player))
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        LagPlace::area(dim, names)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mc_bamboo_world::director::HOME_REGION;

    use super::*;
    use crate::inbound::Inbound;
    use crate::island::IslandTestHook;
    use crate::world::island_hybrid_tests::{bounded, console, island_of_group, prepare, scene};
    use crate::world::island_split_tests::Scene;
    use crate::world::tests::Harness;

    /// 岛还在外面跑的时候关窗口：说得出是哪一片、上面是谁，不去碰那个岛；它回来以后细看
    /// 一刻，指出挤在一处的牛。
    /// Closing a window while the island is still out names its area and players without
    /// touching it; once back it is surveyed and the crowd of cows is located.
    #[test]
    fn a_stuck_island_is_named_while_away_and_surveyed_once_back() {
        bounded(|| {
            let mut scene = scene(54, 4);
            for _ in 0..3 {
                scene.server.tick();
            }
            prepare(&mut scene);
            let victim = island_of_group(&mut scene, 1);
            let center = scene.centers[1];
            let (x, z) = (center.x * 16 + 4, center.z * 16 + 4);
            for _ in 0..50 {
                console(&scene, &format!("summon cow {x} -60 {z}"));
            }
            scene.server.tick();
            scene.server.tick();

            let (send, events) = std::sync::mpsc::channel();
            scene.server.world.watch_lag(move |event| {
                let _ = send.send(event);
            });
            let step = Duration::from_millis(50);
            // 假的刻钟：从很久以后开始，跳过开服那一段。
            // A made-up clock that starts far ahead, past the settling time.
            let mut now = Instant::now() + Duration::from_secs(60);
            let mut tick = |scene: &mut Scene| {
                scene.server.tick();
                scene.server.world.watch_tick(now, now, now + step / 10);
                now += step;
            };
            tick(&mut scene);
            for _ in 0..420 {
                tick(&mut scene);
            }
            events.try_iter().for_each(drop);
            scene.server.world.stall_island(victim, 1, 130);
            for _ in 0..130 {
                tick(&mut scene);
            }
            let slow: Vec<_> = events
                .try_iter()
                .filter_map(|event| match event {
                    LagEvent::Slow(evidence) => Some(evidence),
                    _ => None,
                })
                .collect();
            let LagPlace::Area {
                dimension,
                players,
                player_count,
            } = &slow.first().expect("报了").place
            else {
                panic!("{slow:?}")
            };
            assert_eq!(*dimension, "minecraft:overworld");
            assert!(
                *player_count > 0 && players.len() == *player_count,
                "{slow:?}"
            );

            // 岛回来以后还在卡的那一段里被细看一遍。
            // Back while still counted as lagging, the island is surveyed.
            let mut found = None;
            for _ in 0..3 {
                tick(&mut scene);
                found = found.or_else(|| {
                    let lag = scene.server.world.master.lag.as_mut()?;
                    lag.take_found(victim)
                });
            }
            let (entities, _) = found.expect("细看过");
            assert!(entities >= 50, "{entities}");
        });
    }

    /// 不分岛的世界在自己的线程上跑，卡了一样细看。
    /// A world kept in one piece runs on a thread of its own and is surveyed just the same.
    #[test]
    fn a_world_in_one_piece_is_surveyed_too() {
        bounded(|| {
            let mut server = Harness::new_with_island_threads(2, true, 1);
            server.join_and_settle("Kitten");
            for _ in 0..50 {
                let summon = "summon cow 4 -60 4".to_owned();
                let sent = server.inbox_sender().send(Inbound::ConsoleCommand(summon));
                assert!(sent.is_ok());
            }
            server.tick();
            server.tick();
            let (send, events) = std::sync::mpsc::channel();
            server.world.watch_lag(move |event| {
                let _ = send.send(event);
            });
            // 假的刻钟，跳过开服那一段。 / A made-up clock, past the settling time.
            let mut now = Instant::now();
            server.world.watch_tick(now, now, now);
            now += Duration::from_secs(60);
            let home = server.world.islands.get_mut(HOME_REGION).unwrap();
            home.test_hook = Some(IslandTestHook::Lag(Duration::from_millis(60)));
            let evidence = loop {
                server.tick();
                now += Duration::from_millis(80);
                server.world.watch_tick(now, now, now);
                let slow = events.try_iter().find_map(|event| match event {
                    LagEvent::Slow(evidence) => Some(evidence),
                    _ => None,
                });
                if let Some(evidence) = slow {
                    break evidence;
                }
            };
            assert!(
                matches!(evidence.place, LagPlace::Area { .. }),
                "{evidence:?}"
            );
            assert_eq!(evidence.island, Some(HOME_REGION));
            assert!(evidence.entities >= 50, "细看过：{evidence:?}");
            assert!(
                evidence.on_cpu.is_some(),
                "量过自己的 CPU 时间：{evidence:?}"
            );
        });
    }
}
