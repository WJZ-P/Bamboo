//! 开发指南「写测试」一节里的例子，原样跑一遍；`the_guide_shows_these_tests` 核对两边一字不差。
//! The examples of the guide's section on testing, run as printed;
//! `the_guide_shows_these_tests` checks that the two stay identical.
use bamboo_plugin::*;
use bamboo_plugin_test::*;

const VISITS: PersistentKey<i32> = PersistentKey::new("visits");
const ORDER: &str = r#"{
    "type": "minecraft:multi_action", "title": "Order",
    "inputs": [{"type": "minecraft:text", "key": "name", "label": "Name"}],
    "actions": [{"label": "Send", "action":
        {"type": "minecraft:dynamic/run_command", "template": "/shop:ordered $(name)"}}]
}"#;

/// 例子用的插件：`/shop` 开一个箱子菜单，`/order` 开一个对话框，还管着 x 大于等于 20 的方块。
/// The plugin of the examples: a chest menu, a dialog, and protection from x = 20 on.
struct Shop {
    api: Api,
    welcome: String,
}

impl Plugin for Shop {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        for (user, name) in ["shop", "order", "ordered", "visits", "fail"]
            .iter()
            .enumerate()
        {
            registrar.command(name, 0, user as u64)?;
        }
        for kind in [abi::PLAYER_JOIN, abi::BLOCK_BREAK, abi::WINDOW_CLICK] {
            registrar.event(kind, abi::NORMAL, false, 0)?;
        }
        let config = registrar.plugin_dir().join("welcome.txt");
        Ok(Self {
            api: registrar.api(),
            welcome: std::fs::read_to_string(config).unwrap_or_else(|_| "Welcome".into()),
        })
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let api = self.api;
        match event.data {
            EventData::Join => {
                let target = DataTarget::player(event.player);
                let visits = VISITS.get(api, target)?.unwrap_or(0) + 1;
                VISITS.set(api, target, &visits)?;
                api.message(event.player, &self.welcome)
            }
            EventData::Break(_, pos, _) if pos.x >= 20 => {
                event.set_cancelled(true);
                api.message(event.player, "Protected")
            }
            EventData::WindowClick(click) if click.slot == 13 => {
                let player = event.player;
                api.message(player, "Bought a compass")?;
                api.set_sidebar(player, Some("\"Shop\""), &["\"Coins: 90\""])?;
                let me = api.player(player)?;
                let at = abi::Location {
                    dimension: 0,
                    x: me.x,
                    y: me.y,
                    z: me.z,
                };
                api.sound_at(at, "minecraft:entity.villager.yes", 7, 1.0, 1.0, None)
            }
            _ => Ok(()),
        }
    }

    fn on_command(&self, player: abi::Handle, args: &str, user: u64) -> Result<(), Status> {
        let api = self.api;
        match user {
            0 => {
                let mut slots = vec![Slot::EMPTY; 27];
                let compass = api.registry_id(abi::REGISTRY_ITEM, "minecraft:compass")?;
                slots[13] = Slot::button(api.new_item(compass, 1)?);
                let window = Window {
                    title: "\"Shop\"",
                    kind: abi::WINDOW_CHEST,
                    flags: 0,
                    slots: &slots,
                    user: 0,
                };
                api.open_window(player, window).map(drop)
            }
            1 => api.show_dialog(player, ORDER),
            2 => api.message(player, &format!("Ordered by {args}")),
            3 => {
                let visits = VISITS.get(api, DataTarget::player(player))?.unwrap_or(0);
                api.message(player, &format!("Visit {visits}"))
            }
            _ => Err(Status::REFUSED),
        }
    }
}

export_plugin!(Shop, static_when = test);

#[test]
fn buying_from_the_menu() {
    World::both_modes("shop", bamboo_plugin_v1, |world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "/shop");
        assert_eq!(world.menu(alice).unwrap().title.plain(), "Shop");

        world.click_menu(alice, 13);
        world.expect_line(alice, "Bought a compass");
        assert_eq!(world.sidebar(alice).unwrap().lines[0].0, "Coins: 90");
        assert!(world.received(alice).iter().any(|packet| matches!(
            packet,
            Received::Sound { name, .. } if name == "minecraft:entity.villager.yes"
        )));

        world.run(alice, "/order");
        world.click_dialog(alice, "Send", &[("name", "Alice")]);
        world.expect_line(alice, "Ordered by Alice");
    });
}

#[test]
fn blocks_past_twenty_are_protected() {
    World::both_modes("shop", bamboo_plugin_v1, |world| {
        let guest = world
            .join_with("Guest", |join| join.at([19.5, -60.0, 8.5]))
            .unwrap();
        world.set_block([18, -60, 8], "oak_log[axis=x]");
        world.set_block([20, -60, 8], "chest[facing=west]");
        world.put([20, -60, 8], 0, "diamond", 3);
        world.give(guest, "diamond_axe[enchantments={efficiency:5}]", 1);

        assert!(world.break_block(guest, [18, -60, 8]));
        assert!(!world.break_block(guest, [20, -60, 8]));
        assert_eq!(world.lines(guest).last().unwrap(), "Protected");
        assert_eq!(world.container([20, -60, 8])[&0].count, 3);
    });
}

#[test]
fn visits_survive_a_restart() {
    let mut world = World::builder()
        .plugin("shop", bamboo_plugin_v1)
        .file("welcome.txt", "Hi there")
        .build()
        .unwrap();
    let alice = world.join("Alice").unwrap();
    world.expect_line(alice, "Hi there");
    world.leave(alice);
    world.tick(2);

    world.restart();
    let alice = world.join("Alice").unwrap();
    assert_eq!(world.run(alice, "/visits").last().unwrap(), "Visit 2");
}

#[test]
fn far_apart_players_run_at_the_same_time() {
    let mut world = World::builder()
        .mode(Mode::ParallelIslands(2))
        .plugin("shop", bamboo_plugin_v1)
        .build()
        .unwrap();
    let alice = world.join("Alice").unwrap();
    let bob = world.join("Bob").unwrap();
    assert_ne!(world.island(alice), world.island(bob));
    let carol = world.join_with("Carol", |join| join.beside(alice)).unwrap();
    assert_eq!(world.island(alice), world.island(carol));
}

#[test]
fn a_refused_command_is_reported() {
    let mut world = World::open("shop", bamboo_plugin_v1);
    let alice = world.join("Alice").unwrap();
    world.run(alice, "/fail");
    let failures = world.expect_failures();
    assert_eq!(failures[0].errors, 1);
}

#[test]
fn writing_on_a_sign() {
    let mut world = World::open("shop", bamboo_plugin_v1);
    let alice = world.join("Alice").unwrap();
    let sign = [9, -60, 8];
    world.set_block(sign, "oak_sign");
    world.click_block(alice, sign, Face::Up, Click::Right);
    world.tick(1);
    assert!(world.submit_sign(alice, sign, SignSide::Front, ["竹林", "欢迎光临", "", ""]));
    world.tick(1);
    let text = world.block_entity(sign).unwrap();
    assert!(text.to_string().contains("欢迎光临"), "{text}");
}

/// 指南「写测试」一节的每个 Rust 代码块都在这个文件或模板里。
/// Every Rust block of the guide's section is in this file or in the template.
#[test]
fn the_guide_shows_these_tests() {
    let trimmed = |text: &str| -> Vec<String> {
        let lines = text.lines().map(|line| line.trim().to_owned());
        lines.filter(|line| !line.is_empty()).collect()
    };
    let guide = include_str!("../../../docs/plugin-guide.md");
    let section = guide.split("\n## 写测试\n").nth(1).unwrap();
    let section = section.split("\n## ").next().unwrap();
    let sources = [
        trimmed(include_str!("guide.rs")),
        trimmed(include_str!("../../../tools/plugin-template/src/lib.rs")),
    ];
    let blocks: Vec<_> = section.split("```rust\n").skip(1).collect();
    assert_eq!(blocks.len(), 7);
    for block in blocks {
        let block = block.split("```").next().unwrap();
        let lines = trimmed(block);
        let shown = |source: &Vec<String>| source.windows(lines.len()).any(|w| w == lines);
        assert!(sources.iter().any(shown), "not run by any test:\n{block}");
    }
}
