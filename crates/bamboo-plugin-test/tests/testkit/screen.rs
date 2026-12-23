//! 插件做的事玩家都看得到。 / Players see what plugins do.
use crate::probed;
use bamboo_plugin_test::{Received, World, packets};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[test]
fn text_reaches_every_place_it_can_appear() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        // 等脚下的区块发到了，之后的改动才单独成包。
        // Once the chunk underfoot was sent, later changes come as packets of their own.
        world.tick(40);
        world.received(alice);
        world.run(alice, "probe:do bar Ready");
        world.run(alice, "probe:do title");
        let [x, _, z] = world.position(alice).unwrap().map(|v| v.floor() as i32);
        world.console(&format!("setblock {} -60 {z} stone", x + 1));
        world.tick(1);
        let received = world.received(alice);
        let has =
            |what: &dyn Fn(&Received) -> bool| assert!(received.iter().any(what), "{received:?}");
        has(&|r| matches!(r, Received::ActionBar(text) if text.plain() == "Ready"));
        has(&|r| matches!(r, Received::Title(text) if text.plain() == "Big"));
        has(&|r| matches!(r, Received::Subtitle(text) if text.plain() == "small"));
        has(&|r| {
            matches!(
                r,
                Received::TitleTimes {
                    fade_in: 1,
                    stay: 2,
                    fade_out: 3
                }
            )
        });
        has(&|r| matches!(r, Received::TitleCleared));
        // 没有类型的给原始包。 / Anything untyped comes raw.
        has(
            &|r| matches!(r, Received::Raw { id, body } if *id == packets::BLOCK_UPDATE && !body.0.is_empty()),
        );
        assert!(world.received(alice).is_empty());
    });
}

#[test]
fn boss_bars_change_in_place() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "probe:do boss");
        let bars = world.boss_bars(alice);
        assert_eq!(bars.len(), 1);
        assert_eq!(
            (bars[0].title.plain().as_str(), bars[0].progress),
            ("Dragon", 0.25)
        );
        assert_eq!((bars[0].color, bars[0].notches), ("red", 6));
        world.run(alice, "probe:do bossnext");
        let changed = world.boss_bars(alice);
        assert_eq!(
            (changed[0].title.plain().as_str(), changed[0].progress),
            ("Angry", 0.5)
        );
        assert_eq!((changed[0].id, changed[0].color), (bars[0].id, "red"));
        world.received(alice);
        world.run(alice, "probe:do bossgone");
        assert!(world.boss_bars(alice).is_empty());
        let received = world.received(alice);
        assert!(
            received.contains(&Received::BossBar {
                id: bars[0].id,
                bar: None
            }),
            "{received:?}"
        );
    });
}

#[test]
fn particles_sounds_cooldowns_effects_and_pushes() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.teleport(alice, [8.5, -60.0, 8.5]);
        world.received(alice);
        world.run(alice, "probe:do show");
        world.tick(2);
        let received = world.received(alice);
        let particles = |name: &str| {
            received.iter().find_map(|r| match r {
                Received::Particles {
                    name: n,
                    position,
                    count,
                    spread,
                    speed,
                    forced,
                } if *n == name => Some((*position, *count, *spread, *speed, *forced)),
                _ => None,
            })
        };
        let spread = [0.5, 0.25, 0.0];
        assert_eq!(
            particles("minecraft:flame"),
            Some(([1.25, -58.0, 3.5], 3, spread, 0.125, true))
        );
        assert_eq!(
            particles("minecraft:dust"),
            Some(([2.0, -58.0, 3.5], 300, spread, 0.125, false)),
            "options before the position must not confuse the reader"
        );
        let sound = |name: &str| {
            received.iter().find_map(|r| match r {
                Received::Sound {
                    name: n,
                    source,
                    volume,
                    pitch,
                    ..
                } if n == name => Some((*source, *volume, *pitch)),
                _ => None,
            })
        };
        assert_eq!(
            sound("minecraft:entity.pig.ambient"),
            Some(("player", 0.5, 1.5))
        );
        assert_eq!(sound("probe:ding"), Some(("block", 1.0, 1.0)));
        let stick = Received::Cooldown {
            group: "minecraft:stick".into(),
            ticks: 40,
        };
        assert!(received.contains(&stick), "{received:?}");
        assert!(received.iter().any(|r| matches!(
            r,
            Received::Effect {
                name: "minecraft:speed",
                amplifier: 1,
                ticks: 200,
                ..
            }
        )));
        assert!(received.iter().any(|r| matches!(
            r,
            Received::Velocity { velocity, .. } if (velocity[1] - 0.5).abs() < 0.01
        )));
    });
}

#[test]
fn teleports_and_explosions() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.received(alice);
        let [x, y, z] = world.position(alice).unwrap();
        world.run(alice, "probe:do warp");
        world.tick(1);
        assert_eq!(world.position(alice), Some([x + 3.0, y, z]));
        assert!(world.received(alice).iter().any(|r| matches!(
            r,
            Received::Teleport { position, yaw: 90.0, pitch: 10.0, relative: 0 } if position[0] == x + 3.0
        )));
        // 确认过传送，接着就能走。 / The teleport is confirmed, so walking works.
        assert!(world.walk(alice, [x + 3.0, y, z + 1.0]));
        assert!(world.explode([x + 3.0, y + 0.5, z + 3.0], 2.0, false));
        world.tick(1);
        assert!(world.received(alice).iter().any(|r| matches!(
            r,
            Received::Explosion { knockback: Some(push), .. } if push[2] < 0.0
        )));
    });
}

#[test]
fn the_sidebar_is_read_as_shown() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        assert_eq!(world.sidebar(alice), None);
        world.run(alice, "probe:do sidebar one two three");
        let sidebar = world.sidebar(alice).unwrap();
        assert_eq!(sidebar.title.plain(), "Board");
        assert_eq!(sidebar.text(), ["one", "two", "three"]);
        world.run(alice, "probe:do sidebar one 2 three");
        assert_eq!(world.sidebar(alice).unwrap().text(), ["one", "2", "three"]);
        world.run(alice, "probe:do sidebar off");
        assert_eq!(world.sidebar(alice), None);
        world.run(alice, "probe:do scores");
        world.tick(1);
        let kills = world.sidebar(alice).unwrap();
        assert_eq!(kills.title.plain(), "Kills");
        assert_eq!(
            kills.lines,
            [("zed".to_owned(), 9), ("[R] Alice!".to_owned(), 3)]
        );
    });
}

#[test]
fn plugin_windows_open_and_answer_clicks() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "probe:do window");
        let shop = world.menu(alice).unwrap();
        assert_eq!(shop.title.plain(), "Shop");
        let compass = shop.find("compass").unwrap();
        assert_eq!(compass, 13);
        world.click_menu(alice, compass);
        assert_eq!(world.expect_line(alice, "slot"), "slot 13");
        assert_eq!(world.menu(alice).unwrap().cursor, None);
        world.close_screen(alice);
        world.tick(1);
        assert!(world.inventory(alice).is_empty());
    });
}

#[test]
fn dialogs_are_filled_in_and_sent() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "probe:do dialog");
        world.click_dialog(alice, "Say", &[("name", "Bob"), ("gift", "true")]);
        assert_eq!(world.expect_line(alice, "Bob"), "Bob x2 true large");
        assert_eq!(world.dialog(alice), None, "a click closes the dialog");
        world.run(alice, "probe:do dialog");
        world.click_dialog(alice, "Say", &[("count", "7"), ("size", "small")]);
        assert_eq!(world.expect_line(alice, "nobody"), "nobody x7 false small");
        world.run(alice, "probe:do dialog");
        for (label, input, expected) in [
            ("Buy", ("name", "x"), "no button \"Buy\", only [\"Say\"]"),
            ("Say", ("nmae", "x"), "no field \"nmae\""),
            ("Say", ("size", "huge"), "size is one of"),
            ("Say", ("count", "10"), "count goes from 1 to 9, not 10"),
        ] {
            let click = || world.click_dialog(alice, label, &[input]);
            let panic = catch_unwind(AssertUnwindSafe(click)).unwrap_err();
            let text = panic.downcast_ref::<String>().unwrap();
            assert!(text.contains(expected), "{text}");
        }
    });
}

#[test]
fn lists_and_visibility_differ_per_player() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        let bob = world.join_with("Bob", |join| join.beside(alice)).unwrap();
        world.tick(3);
        assert_eq!(world.listed(alice), ["Alice", "Bob"]);
        assert!(world.sees(alice, bob) && world.sees(bob, alice));
        world.run(alice, "probe:do hide Bob");
        world.tick(3);
        assert!(!world.sees(alice, bob));
        assert!(world.sees(bob, alice));
        let far = world
            .join_with("Far", |join| join.at([2000.5, -60.0, 8.5]))
            .unwrap();
        world.tick(3);
        assert!(!world.sees(far, bob));
        let [x, y, z] = world.position(bob).unwrap();
        let cow = world.spawn("cow", [x, y, z + 3.0]);
        world.tick(3);
        assert!(world.sees(bob, &cow) && !world.sees(far, &cow));
        world.leave(far);
        world.tick(2);
        assert!(!world.listed(alice).contains(&"Far".to_owned()));
    });
}

#[test]
fn lines_are_taken_once_and_run_leaves_them() {
    probed(|world| {
        let alice = world.join("Alice").unwrap();
        world.lines(alice);
        assert_eq!(world.run(alice, "probe:do say first"), ["first"]);
        assert_eq!(world.run(alice, "/probe:do say second"), ["second"]);
        assert!(world.heard(alice, "irs"));
        assert_eq!(world.lines(alice), ["first", "second"]);
        assert!(!world.heard(alice, "first"));
        assert!(world.lines(alice).is_empty());
        world.command(alice, "probe:do say third");
        world.command(alice, "probe:do say fourth");
        assert_eq!(world.expect_line(alice, "third"), "third");
        assert_eq!(world.lines(alice), ["fourth"]);
    });
}

/// 单独一个世界也能跑，不装插件。 / A world without plugins works too.
#[test]
fn a_bare_world_shows_vanilla_things() {
    let mut world = World::builder().build().unwrap();
    let alice = world.join("Alice").unwrap();
    world.lines(alice);
    world.console(
        "tellraw Alice [\"a\",{\"text\":\"b\"},{\"translate\":\"block.minecraft.stone\"}]",
    );
    assert_eq!(world.lines(alice), ["abStone"]);
}
