//! 发消息和踢人：人在别的岛上照样送到，不在线的和编造的编号当场说。
//! Messages and kicks reach players on other islands, and say so when nobody has the handle.
use bamboo_plugin::{Api, Event, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, World};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::SeqCst},
};

const AWAY: abi::Location = abi::Location {
    dimension: 0,
    x: 4000.,
    y: 200.,
    z: 4000.,
};
static OTHER: AtomicU64 = AtomicU64::new(0);
/// 哪种回调里问的，各得到什么答复。 / Which callback asked, and the answers it got.
type Told = (u64, Vec<Result<(), Status>>);
static TOLD: Mutex<Vec<Told>> = Mutex::new(Vec::new());

struct Talk(Api);
impl Talk {
    fn tell(&self, from: u64) {
        let (api, other) = (self.0, OTHER.load(SeqCst));
        let told = vec![
            api.message(other, &format!("hello from {from}")),
            api.message(0, &format!("everyone from {from}")),
            api.message(987_654, "nobody"),
            api.message(u64::MAX, "nobody"),
            api.kick(987_654, "nobody"),
            api.kick(0, "nobody"),
        ];
        TOLD.lock().unwrap().push((from, told));
    }
}
impl Plugin for Talk {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("talk", 0, 0)?;
        reg.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        // 进服那一刻就找得到人。 / Reachable from the moment of joining.
        self.0.message(event.player, "welcome")
    }
    fn on_command(&self, player: u64, step: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        match step {
            "away" => {
                OTHER.store(player, SeqCst);
                api.request_teleport(player, AWAY, 0., 0., 0)
            }
            "kick" => api.kick(OTHER.load(SeqCst), "goodbye"),
            _ => {
                self.tell(1);
                api.run_global(1, 2)?;
                api.run_exclusive(1, 3)
            }
        }
    }
    fn on_task(&self, _: u64, from: u64) -> Result<(), Status> {
        self.tell(from);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Talk, static_when = test);

#[test]
fn messages_reach_every_island_and_absent_players_are_reported() {
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut b = World::builder().mode(mode);
        unsafe { b.register("talk", root.path(), bamboo_plugin_v1) };
        let mut w = b.build().unwrap();
        let player = w.join("Alex").unwrap();
        let other = w.join("Steve").unwrap();
        w.tick(3);
        let heard = |w: &mut World, player| -> Vec<String> {
            w.take_output(player)
                .into_iter()
                .filter_map(|output| match output {
                    Output::SystemMessage { text, .. } => text.literal().map(str::to_owned),
                    _ => None,
                })
                .collect()
        };
        assert!(heard(&mut w, other).iter().any(|text| text == "welcome"));
        assert!(w.command(other, "talk away"));
        w.tick(40);
        heard(&mut w, other);

        let nobody = Err(Status::NOT_OWNED);
        for present in [true, false] {
            TOLD.lock().unwrap().clear();
            assert!(w.command(player, "talk now"));
            w.tick(4);
            let mut told = std::mem::take(&mut *TOLD.lock().unwrap());
            told.sort_by_key(|entry| entry.0);
            assert_eq!(told.iter().map(|t| t.0).collect::<Vec<_>>(), [1, 2, 3]);
            for (from, told) in told {
                let to_other = if present { Ok(()) } else { nobody };
                assert_eq!(
                    told,
                    [to_other, Ok(()), nobody, nobody, nobody, nobody],
                    "{mode:?} {from} {present}"
                );
            }
            if present {
                let heard = heard(&mut w, other);
                for from in 1..=3 {
                    for text in [
                        format!("hello from {from}"),
                        format!("everyone from {from}"),
                    ] {
                        assert!(heard.contains(&text), "{mode:?} {text}: {heard:?}");
                    }
                }
                assert!(w.command(player, "talk kick"));
                w.tick(5);
                // 断线由连接那边报回来，这里没有真连接。
                // The connection reports the disconnect; there is no real one here.
                w.leave(other);
                w.tick(2);
            }
        }
    }
}
