use super::{super::tests::Harness, *};
use bamboo_plugin::{Api, BossBarEdit, Plugin, Registrar, Status, abi};
use mc_bamboo_data::packets::play::clientbound::BOSS_EVENT;
use mc_bamboo_protocol::codec::Reader;

struct Boss<const OTHER: bool>(Api);

impl<const OTHER: bool> Plugin for Boss<OTHER> {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.command(if OTHER { "otherboss" } else { "bosstest" }, 0, 0)?;
        Ok(Self(registrar.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        use BossBarEdit::*;
        let edit = |edit| self.0.edit_boss_bar("timer", edit);
        match args.trim() {
            "make" => {
                assert_eq!(self.0.boss_bar("timer"), Err(Status::NOT_FOUND));
                edit(Create(r#""Timer""#))?;
                edit(Viewer(player, true))?;
                assert_eq!(self.0.boss_bar("timer"), Err(Status::NOT_FOUND));
                Ok(())
            }
            "update" => {
                let old = self.0.boss_bar("timer")?;
                assert_eq!((old.color, old.style, old.progress), (6, 0, 0.0));
                assert_eq!(old.title, "Timer");
                assert_eq!(old.players.len(), 1);
                assert_eq!(edit(Progress(f32::NAN)), Err(Status::INVALID));
                edit(Title(r#""Countdown""#))?;
                edit(Progress(0.625))?;
                edit(Color(1))?;
                edit(Style(2))
            }
            "hide" => {
                let old = self.0.boss_bar("timer")?;
                assert_eq!((old.color, old.style, old.progress), (1, 2, 0.625));
                assert_eq!(old.title, "Countdown");
                edit(Viewer(player, false))
            }
            "show" => edit(Viewer(player, true)),
            "remove" => edit(Remove),
            // 主动停用自己。 / Asks to be disabled.
            "disable" => Err(Status::PANICKED),
            _ => Err(Status::INVALID),
        }
    }
}

mod lockstep {
    use super::Boss;
    bamboo_plugin::export_plugin!(Boss<false>, static_when = test);
}
mod mixed {
    use super::Boss;
    bamboo_plugin::export_plugin!(Boss<false>, static_when = test);
}
mod other_lockstep {
    use super::Boss;
    bamboo_plugin::export_plugin!(Boss<true>, static_when = test);
}
mod other_mixed {
    use super::Boss;
    bamboo_plugin::export_plugin!(Boss<true>, static_when = test);
}

#[test]
fn boss_bars_keep_owner_and_viewer_isolation_and_are_removed_on_disable() {
    for (threads, descriptor, other) in [
        (
            0,
            lockstep::bamboo_plugin_v1(),
            other_lockstep::bamboo_plugin_v1(),
        ),
        (
            2,
            mixed::bamboo_plugin_v1(),
            other_mixed::bamboo_plugin_v1(),
        ),
    ] {
        let dir = super::super::datapack_tests::WorldDir::new("boss-plugin");
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader.register("boss", dir.root(), descriptor).unwrap();
            loader.register("otherboss", dir.root(), other).unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let alice = h.join_and_settle("Alice");
        let bob = h.join_and_settle("Bob");
        h.move_to(&bob, 640.5, 8.5);
        h.receive_all_chunks(&bob);
        assert_ne!(
            h.world.islands.island_of_player(alice.id),
            h.world.islands.island_of_player(bob.id)
        );
        alice.take_frames();
        bob.take_frames();
        let mut boss = None;
        let mut other_boss = None;
        for (command, receive_other, actions) in [
            ("bosstest make", false, &[0][..]),
            ("otherboss make", true, &[0]),
            ("bosstest update", false, &[3, 2, 4, 4]),
            ("bosstest hide", false, &[1]),
            ("bosstest show", false, &[0]),
            ("bosstest remove", false, &[1]),
            ("bosstest make", false, &[0]),
            ("bosstest disable", false, &[1]),
            ("otherboss remove", true, &[1]),
        ] {
            let (sender, excluded) = if receive_other {
                (&alice, &bob)
            } else {
                (&bob, &alice)
            };
            h.request(sender, PlayRequest::unsigned_command(command));
            h.tick();
            let frames = sender.take_frames();
            let found: Vec<_> = frames
                .iter()
                .filter(|frame| frame.id == BOSS_EVENT)
                .map(|frame| {
                    let mut reader = Reader::new(&frame.body);
                    (reader.uuid().unwrap(), reader.varint().unwrap())
                })
                .collect();
            assert_eq!(
                found.iter().map(|&(_, action)| action).collect::<Vec<_>>(),
                actions,
                "{command}"
            );
            let expected_id = if receive_other {
                &mut other_boss
            } else {
                &mut boss
            };
            for (id, _) in found {
                assert_eq!(id, *expected_id.get_or_insert(id));
            }
            if command == "bosstest remove" {
                boss = None;
            }
            assert!(
                excluded
                    .take_frames()
                    .iter()
                    .all(|frame| frame.id != BOSS_EVENT)
            );
        }
        assert_ne!(boss, other_boss);
    }
}
