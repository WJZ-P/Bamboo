use super::{
    super::tests::{Harness, body_of},
    *,
};
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use mc_bamboo_data::packets::play::clientbound::{PLAYER_INFO_UPDATE, TAB_LIST};
use mc_bamboo_protocol::{
    codec::Reader,
    packet::play::{PlayerInfoUpdate, TabList},
    text::Component,
};

struct Tab(Api);

impl Plugin for Tab {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.command("tabtest", 0, 0)?;
        Ok(Self(registrar.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let (header, footer, name) = if args.trim() == "clear" {
            (None, None, None)
        } else {
            (Some(r#""Header""#), Some(r#""Footer""#), Some(r#""Alias""#))
        };
        self.0.set_tab_header_footer(player, header, footer)?;
        self.0.set_tab_display_name(player, name)
    }
}

mod lockstep {
    use super::Tab;
    bamboo_plugin::export_plugin!(Tab, static_when = test);
}
mod mixed {
    use super::Tab;
    bamboo_plugin::export_plugin!(Tab, static_when = test);
}

#[test]
fn tab_updates_target_headers_and_keep_display_names_for_joiners() {
    for (threads, descriptor) in [
        (0, lockstep::bamboo_plugin_v1()),
        (2, mixed::bamboo_plugin_v1()),
    ] {
        let dir = super::super::datapack_tests::WorldDir::new("tab-plugin");
        let mut h = Harness::new_islands(2, threads);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe { loader.register("tab", dir.root(), descriptor).unwrap() };
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let alice = h.join_and_settle("Alice");
        let bob = h.join_and_settle("Bob");
        h.move_to(&bob, 640.5, 8.5);
        h.receive_all_chunks(&bob);
        assert_ne!(
            h.world.islands.island_of_player(alice.id),
            h.world.islands.island_of_player(bob.id)
        );

        for clear in [false, true] {
            alice.take_frames();
            bob.take_frames();
            let (argument, header, footer, alias) = if clear {
                ("clear", "", "", None)
            } else {
                ("set", "Header", "Footer", Some("Alias"))
            };
            h.request(
                &bob,
                PlayRequest::unsigned_command(format!("tabtest {argument}")),
            );
            h.tick();
            let want = body_of(crate::links::encode_frames(&TabList {
                header: &Component::text(header),
                footer: &Component::text(footer),
            }));
            for (client, expected_headers) in [(&alice, 0), (&bob, 1)] {
                let frames = client.take_frames();
                let headers: Vec<_> = frames.iter().filter(|frame| frame.id == TAB_LIST).collect();
                assert_eq!(headers.len(), expected_headers);
                if let Some(frame) = headers.first() {
                    assert_eq!(frame.body, want);
                }
                let names: Vec<_> = frames
                    .iter()
                    .filter(|frame| {
                        frame.id == PLAYER_INFO_UPDATE
                            && frame.body.first() == Some(&PlayerInfoUpdate::UPDATE_DISPLAY_NAME)
                    })
                    .collect();
                assert_eq!(names.len(), 1);
                let mut reader = Reader::new(&names[0].body[1..]);
                assert_eq!(reader.varint().unwrap(), 1);
                assert_eq!(reader.uuid().unwrap(), bob.uuid);
                assert_eq!(reader.bool().unwrap(), alias.is_some());
                let mut expected = Vec::new();
                if let Some(name) = alias {
                    Component::text(name).write(&mut expected);
                }
                assert_eq!(reader.rest(), expected);
            }
            let joiner = h.join(if clear { "AfterClear" } else { "AfterSet" });
            let mut joined = Vec::new();
            for _ in 0..100 {
                h.tick();
                joined.extend(joiner.take_frames());
                if joined.iter().any(|frame| frame.id == PLAYER_INFO_UPDATE) {
                    break;
                }
            }
            assert!(joined.iter().any(|frame| frame.id == PLAYER_INFO_UPDATE));
            assert_eq!(
                joined.iter().any(|frame| {
                    frame.id == PLAYER_INFO_UPDATE
                        && frame.body[0] == PlayerInfoUpdate::ALL_ACTIONS
                        && frame.body.windows(5).any(|part| part == b"Alias")
                }),
                !clear
            );
        }
    }
}
