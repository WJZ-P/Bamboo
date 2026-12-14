use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_protocol::packet::{configuration::ResourcePackAction, play::PlayRequest};
use std::{path::Path, sync::Mutex};

struct Observer;
static SEEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());
impl Plugin for Observer {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::CLIENT_OPTIONS,
            abi::LOCALE_CHANGE,
            abi::RESOURCE_PACK_STATUS,
            abi::PLAYER_INPUT,
        ] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        assert_eq!(event.set_cancelled(true), Status::INVALID);
        let kind = match event.data {
            EventData::ClientOptions(v, language) => {
                assert_eq!(
                    (v.view_distance, v.model_customisation, language),
                    (-128, 0x3f, "zh_cn")
                );
                abi::CLIENT_OPTIONS
            }
            EventData::LocaleChange(previous, language) => {
                assert_eq!((previous, language), ("en_us", "zh_cn"));
                abi::LOCALE_CHANGE
            }
            EventData::ResourcePackStatus(v) => {
                assert_eq!((v.pack.high, v.pack.low, v.action), (7, 11, 1));
                abi::RESOURCE_PACK_STATUS
            }
            EventData::PlayerInput(v) => {
                assert_eq!((v.previous, v.flags), (0, 0x41));
                abi::PLAYER_INPUT
            }
            _ => unreachable!(),
        };
        SEEN.lock().unwrap().push(kind);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Observer, static_when = test);

#[test]
fn play_replies_are_read_only_and_only_effective_changes_notify() {
    let mut h = Harness::new(2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let c = h.join_and_settle("Pine");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("observer", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let mut next = h.player(&c).client.clone();
    next.language = "zh_cn".into();
    next.view_distance = i8::MIN;
    next.model_customisation = 0x3f;
    for _ in 0..2 {
        h.request(&c, PlayRequest::ClientInformation(next.clone()));
    }
    next.chat_colors = !next.chat_colors;
    h.request(&c, PlayRequest::ClientInformation(next.clone()));
    h.request(
        &c,
        PlayRequest::ResourcePack {
            id: uuid::Uuid::from_u64_pair(7, 11),
            action: ResourcePackAction::Declined,
        },
    );
    for flags in [0x80, 0xc1, 0x41] {
        h.request(&c, PlayRequest::PlayerInput { flags });
    }
    h.tick();
    assert_eq!(h.player(&c).client, next);
    assert_eq!(h.player(&c).sync.last_input_flags, 0x41);
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            abi::CLIENT_OPTIONS,
            abi::LOCALE_CHANGE,
            abi::CLIENT_OPTIONS,
            abi::RESOURCE_PACK_STATUS,
            abi::PLAYER_INPUT
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}

#[test]
fn a_committed_kick_reports_the_wire_reason_once_before_quit() {
    use mc_bamboo_protocol::text::Component;
    struct Departure;
    static ORDER: Mutex<Vec<(u16, abi::Handle)>> = Mutex::new(Vec::new());
    impl Plugin for Departure {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.event(abi::PLAYER_KICK, abi::NORMAL, false, 0)?;
            reg.event(abi::PLAYER_QUIT, abi::NORMAL, false, 0)?;
            Ok(Self)
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            let kind = match event.data {
                EventData::PlayerKick(reason) => {
                    assert_eq!(reason, b"\x08\x00\x03bye");
                    abi::PLAYER_KICK
                }
                EventData::Quit => abi::PLAYER_QUIT,
                _ => unreachable!(),
            };
            ORDER.lock().unwrap().push((kind, event.player));
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Departure, static_when = test);
    let mut h = Harness::new(2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("departure", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let kicked = h.join_and_settle("Ash");
    let left = h.join_and_settle("Elm");
    let links = &mut h.region().links;
    links.kick(kicked.id, &Component::text("bye"));
    links.kick(kicked.id, &Component::text("again"));
    assert!(kicked.is_closed());
    assert!(ORDER.lock().unwrap().is_empty());
    h.leave(&kicked);
    h.tick();
    h.leave(&left);
    h.tick();
    let first = crate::plugin::handle(kicked.id);
    assert_eq!(
        *ORDER.lock().unwrap(),
        [
            (abi::PLAYER_KICK, first),
            (abi::PLAYER_QUIT, first),
            (abi::PLAYER_QUIT, crate::plugin::handle(left.id))
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
