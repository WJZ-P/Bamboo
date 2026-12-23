use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi, export_plugin};
use mc_bamboo_core::sign::MAX_LINE_CHARS;

const REMOTE: abi::BlockPos = abi::BlockPos {
    x: 408,
    y: -61,
    z: 8,
};

struct Inspection(Api);

impl Plugin for Inspection {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
        registrar.event(abi::PLAYER_CHAT, abi::HIGH, false, 1)?;
        registrar.event(abi::USE_BLOCK, abi::NORMAL, false, 0)?;
        registrar.event(abi::PLAYER_QUIT, abi::NORMAL, false, 0)?;
        registrar.command("reward", 0, 0)?;
        Ok(Self(registrar.api()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
        match event.data {
            EventData::Chat(message) if user == 1 => {
                assert!(event.cancelled());
                event.set_cancelled(message != "let through");
            }
            EventData::Chat(_) => {
                let ownership = match self.0.read_block(0, REMOTE) {
                    Ok(_) => "owned",
                    Err(Status::NOT_OWNED) => "not owned",
                    Err(status) => return Err(status),
                };
                self.0.message(event.player, ownership)?;
                event.set_cancelled(true);
            }
            EventData::UseBlock(_) => {
                event.set_cancelled(true);
            }
            _ => {}
        }
        Ok(())
    }

    fn on_command(&self, player: abi::Handle, _: &str, _: u64) -> Result<(), Status> {
        self.0.title(player, "Reward", "For testing")?;
        self.0.set_inventory_slot(
            player,
            0,
            abi::Item {
                id: mc_bamboo_data::items::DIAMOND,
                count: 3,
            },
        )
    }
}

export_plugin!(Inspection, static_when = test);

#[test]
fn drives_inputs_and_observes_the_owners_output() {
    for (mode, ownership) in [(Mode::Lockstep, "owned"), (Mode::MultiIsland, "not owned")] {
        let mut builder = World::builder().mode(mode);
        unsafe { builder.register("inspect", env!("CARGO_MANIFEST_DIR"), bamboo_plugin_v1) };
        let mut world = builder.build().unwrap();
        let first = world.join("First").unwrap();
        let second = world.join("Second").unwrap();
        assert_eq!(
            world.island(first) != world.island(second),
            mode == Mode::MultiIsland
        );
        assert!(world.set_block([REMOTE.x, REMOTE.y, REMOTE.z], "minecraft:stone"));
        assert_eq!(
            world.block([REMOTE.x, REMOTE.y, REMOTE.z]).unwrap().name,
            "minecraft:stone"
        );
        world.take_output(first);
        world.take_events();

        let [x, y, z] = world.position(first).unwrap();
        assert!(world.move_player(first, [x + 1.0, y, z], true));
        assert!(world.click_block(first, [10, -61, 8], Face::Up, Click::Right));
        assert!(world.chat(first, "silence"));
        assert!(world.chat(first, "let through"));
        assert!(world.command(first, "/reward"));
        world.tick(2);

        assert_eq!(world.position(first), Some([x + 1.0, y, z]));
        assert_eq!(
            world.take_events(),
            [
                EventOutcome {
                    kind: abi::USE_BLOCK,
                    cancelled: true
                },
                EventOutcome {
                    kind: abi::PLAYER_CHAT,
                    cancelled: true
                },
                EventOutcome {
                    kind: abi::PLAYER_CHAT,
                    cancelled: false
                },
            ],
        );
        let output = world.take_output(first);
        // 插件给的钻石和捡到的一样算进度，所以还有一条「钻石！」的公告。
        // Diamonds from a plugin count like picked-up ones, so "Diamonds!" is announced as well.
        assert_eq!(output.len(), 5, "{output:?}");
        assert!(output.iter().any(|message| matches!(
            message,
            Output::SystemMessage { text, overlay: false }
                if text.json().contains("advancements.story.mine_diamond.title")
        )));
        for message in &output[..2] {
            assert!(
                matches!(message, Output::SystemMessage { text, overlay: false } if text.literal() == Some(ownership))
            );
        }
        assert!(output.iter().any(
            |message| matches!(message, Output::Title(text) if text.literal() == Some("Reward"))
        ));
        assert!(output.iter().any(|message| matches!(message, Output::Subtitle(text) if text.literal() == Some("For testing"))));
        assert_eq!(
            world.inventory_slot(first, 0),
            Some(Item {
                name: "minecraft:diamond",
                count: 3
            })
        );
        assert_eq!(world.inventory_slot(second, 0), None);
        assert!(world.leave(first));
        assert!(!world.leave(first));
        assert!(world.position(first).is_none());
        assert!(!world.chat(first, "stale"));
        assert!(!world.command(first, "/reward"));
        assert!(!world.click_block(first, [8, -61, 8], Face::Up, Click::Left));
        assert!(!world.submit_sign(first, [8, -60, 8], SignSide::Front, [""; 4]));
        world.tick(2);
        assert_eq!(
            world.take_events(),
            [EventOutcome {
                kind: abi::PLAYER_QUIT,
                cancelled: false
            }]
        );
        let rejoined = world.join("First").unwrap();
        assert_ne!(first, rejoined);
        assert!(world.island(second).is_some());
        assert!(world.island(rejoined).is_some());
        assert!(world.island(first).is_none());
        assert!(!World::builder().build().unwrap().leave(second));
    }
}

#[test]
fn sign_inputs_obey_packet_position_and_utf16_limits() {
    let mut world = World::builder().build().unwrap();
    let player = world.join("Writer").unwrap();
    let at = [9, -60, 8];
    let max = "竹".repeat(MAX_LINE_CHARS);
    let too_long = "🌱".repeat(MAX_LINE_CHARS / 2 + 1);
    assert!(world.submit_sign(player, at, SignSide::Front, [&max; 4]));
    assert!(!world.submit_sign(player, at, SignSide::Back, ["", "", "", &too_long]));
    assert!(!world.submit_sign(player, [0, 2048, 0], SignSide::Front, [""; 4]));
    assert!(!world.submit_sign(player, [-33_554_433, 0, 0], SignSide::Front, [""; 4]));
    let other = World::builder().build().unwrap();
    assert!(!other.submit_sign(player, at, SignSide::Front, [""; 4]));
}
