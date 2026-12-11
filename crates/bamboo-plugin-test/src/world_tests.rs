use super::*;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi, export_plugin};

/// 拒绝耕地湿度变化、爆炸、活塞推动、TNT 点燃和音符盒奏响。
/// Refuses moisture changes, explosions, pistons, TNT priming and note blocks.
struct Freeze;

impl Plugin for Freeze {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::MOISTURE_CHANGE,
            abi::BLOCK_EXPLODE,
            abi::PISTON_MOVE,
            abi::TNT_PRIME,
            abi::NOTE_PLAY,
        ] {
            registrar.event(kind, abi::NORMAL, false, 0)?;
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
        if matches!(
            event.data,
            EventData::MoistureChange(_)
                | EventData::BlockExplode(_)
                | EventData::PistonMove(..)
                | EventData::TntPrime(abi::TntPrime {
                    cause: abi::PRIME_REDSTONE,
                    entity: 0,
                    ..
                })
                | EventData::NotePlay(abi::NotePlay {
                    player: 0,
                    instrument: 0,
                    note: 0,
                    ..
                })
        ) {
            assert_eq!(event.set_cancelled(true), Status::OK);
        }
        Ok(())
    }
}

export_plugin!(Freeze, static_when = test);

const SURFACE: i32 = -61;

/// 有没有插件时，强制随机刻、引爆和红石信号的结果分别是拒绝和放行。
/// The forced random tick, explosion and redstone signal, with and without the refusing plugin.
#[test]
fn drives_random_ticks_explosions_and_pistons() {
    for refuse in [false, true] {
        let mut builder = World::builder();
        if refuse {
            unsafe { builder.register("freeze", env!("CARGO_MANIFEST_DIR"), bamboo_plugin_v1) };
        }
        let mut world = builder.build().unwrap();
        world.join("Builder").unwrap();
        world.take_events();
        let above = SURFACE + 1;

        // 水边的干耕地随机刻变湿。 / Dry farmland beside water gets wet on a random tick.
        assert!(world.set_block([20, SURFACE, 20], "minecraft:farmland"));
        assert!(world.set_block([21, SURFACE, 20], "minecraft:water"));
        let dry = world.block([20, SURFACE, 20]).unwrap();
        assert!(world.random_tick([20, SURFACE, 20]));
        let farmland = world.block([20, SURFACE, 20]).unwrap();
        assert_eq!(farmland.name, "minecraft:farmland");
        assert_eq!(farmland == dry, refuse);

        // 石头堆上引爆。 / A blast on a stone pile.
        for x in 30..33 {
            assert!(world.set_block([x, above, 20], "minecraft:stone"));
        }
        assert!(world.explode([31.5, f64::from(above) + 0.5, 20.5], 4.0, false));
        let stone = (30..33)
            .filter(|&x| world.block([x, above, 20]).unwrap().name == "minecraft:stone")
            .count();
        assert_eq!(stone == 3, refuse, "{stone} stones left");

        // 朝北的活塞后面接上红石块，下一刻推动前面的石头。
        // A north-facing piston powered from behind pushes the stone next tick.
        assert!(world.set_block([40, above, 21], "minecraft:piston"));
        assert!(world.set_block([40, above, 20], "minecraft:stone"));
        assert!(world.power([40, above, 22], true));
        world.tick(3);
        let pushed = world.block([40, above, 19]).unwrap().name == "minecraft:stone";
        assert_eq!(pushed, !refuse);

        // TNT 旁边接上红石块。 / A redstone block beside TNT.
        assert!(world.set_block([50, above, 20], "minecraft:tnt"));
        assert!(world.power([51, above, 20], true));
        let tnt = world.block([50, above, 20]).unwrap().name == "minecraft:tnt";
        assert_eq!(tnt, refuse);

        // 空气上方的音符盒（竖琴、音调 0）旁边接上红石块。
        // A redstone block beside a note block (harp, note 0) over air.
        assert!(world.set_block([60, above + 1, 20], "minecraft:note_block"));
        assert!(world.power([61, above + 1, 20], true));

        let events = world.take_events();
        if refuse {
            let kinds: Vec<_> = events.iter().map(|e| (e.kind, e.cancelled)).collect();
            assert_eq!(
                kinds,
                [
                    (abi::MOISTURE_CHANGE, true),
                    (abi::BLOCK_EXPLODE, true),
                    (abi::PISTON_MOVE, true),
                    (abi::TNT_PRIME, true),
                    (abi::NOTE_PLAY, true),
                ]
            );
        } else {
            assert!(events.is_empty());
        }
        assert!(!world.explode([0.0, 0.0, 0.0], f32::NAN, false));
        assert!(!world.explode([0.0, 1e12, 0.0], 4.0, false));
        assert!(!world.power([0, 400, 0], true));
        assert!(!world.random_tick([40_000_000, 0, 0]));
    }
}
