use std::time::{Duration, Instant};

use super::super::{datapack_tests::WorldDir, tests::Harness};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::{codec::Reader, packet::play::PlayRequest};

#[path = "../../../../../tools/mc-bamboo-plugin-example/examples/network/plugin.rs"]
mod example;

#[test]
fn network_example_registers_echoes_and_returns_to_the_player() {
    let dir = WorldDir::new("network-example");
    let mut h = Harness::new_islands(2, 2);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("network", dir.root(), example::bamboo_plugin_v1())
            .unwrap()
    };
    let hooks = loader.freeze().unwrap();
    assert!(hooks.tracks_channel("network", "echo"));
    assert!(!hooks.tracks_channel("unregistered", "echo"));
    h.world.install_plugins(hooks, false);
    let client = h.join("Echo");
    h.tick();
    let read_payload = |body: &[u8]| {
        let mut r = Reader::new(body);
        (r.string(32767).unwrap().to_owned(), r.rest().to_vec())
    };
    assert!(
        client
            .take_frames()
            .iter()
            .any(|f| f.id == clientbound::CUSTOM_PAYLOAD
                && read_payload(&f.body)
                    == ("minecraft:register".into(), b"network:echo".to_vec()))
    );
    h.confirm_teleport(&client);
    h.load_player(&client);
    for (control, expect_echo) in [
        ("minecraft:register", true),
        ("minecraft:unregister", false),
    ] {
        for (channel, data) in [
            (control, &b"unknown:unused\0network:echo"[..]),
            ("network:echo", &[0, 255, 2][..]),
        ] {
            h.request(
                &client,
                PlayRequest::CustomPayload {
                    channel: channel.into(),
                    data: data.to_vec(),
                },
            );
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut echo = false;
        loop {
            h.tick();
            let frames = client.take_frames();
            echo |= frames.iter().any(|f| {
                f.id == clientbound::CUSTOM_PAYLOAD
                    && read_payload(&f.body) == ("network:echo".into(), vec![0, 255, 2])
            });
            if super::tests::has_message(&frames, "Byte sum: 257") {
                break;
            }
            assert!(Instant::now() < deadline, "missing player continuation");
            std::thread::yield_now();
        }
        assert_eq!(echo, expect_echo);
    }
    h.shut_down();
}
