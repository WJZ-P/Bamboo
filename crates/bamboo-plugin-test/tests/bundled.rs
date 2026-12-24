//! Exercise the actual ZIP loader and all bundled plugins in a single game.
//! Build with tools/package-plugins.py before running this ignored test.
use bamboo_plugin::abi;
use bamboo_plugin_test::{Click, Face, Output, Player, World};
use mc_bamboo_plugin::PluginState;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn start(plugins: &Path) -> World {
    let mut builder = World::builder();
    // SAFETY: The caller explicitly opts into loading the locally built SDK plugins.
    unsafe { builder.plugin_directory(plugins) };
    let world = builder.build().unwrap();
    let report = world.plugins();
    assert_eq!(report.len(), 5, "{report:?}");
    let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/catalog.json");
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(catalog).unwrap()).unwrap();
    for plugin in &report {
        assert_eq!(plugin.state, PluginState::Enabled, "{plugin:?}");
        let entry = entries.iter().find(|e| e["id"] == plugin.id).unwrap();
        assert_eq!(entry["version"], plugin.version);
        assert_eq!(entry["abi"], plugin.abi);
        assert_eq!(entry["name"], plugin.name);
        assert!(
            plugin
                .authors
                .iter()
                .any(|author| entry["author"] == *author)
        );
        let listed: std::collections::BTreeSet<_> = entry["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|command| {
                command
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .trim_start_matches('/')
            })
            .collect();
        assert_eq!(listed, plugin.commands.iter().map(String::as_str).collect());
    }
    world
}

fn expect(world: &mut World, player: Player, text: &str) {
    let output = world.take_output(player);
    assert!(
        output
            .iter()
            .any(|m| matches!(m, Output::SystemMessage { text: body, .. }
        if body.literal().is_some_and(|s| s.contains(text)))),
        "{text:?} missing: {output:?}, reports: {:?}",
        world.plugins()
    );
}

fn command(world: &mut World, player: Player, command: &str, expected: &str) {
    world.take_output(player);
    assert!(world.command(player, command));
    world.tick(10);
    expect(world, player, expected);
}

#[test]
#[ignore = "loads native ZIPs built by tools/package-plugins.py"]
fn shipped_archives_coexist_and_claims_survive_restart() {
    let source = PathBuf::from(
        env::var_os("BAMBOO_BUILT_PLUGINS")
            .expect("point BAMBOO_BUILT_PLUGINS at the local build output"),
    );
    let server = tempfile::tempdir().unwrap();
    let plugins = server.path().join("plugins");
    fs::create_dir(&plugins).unwrap();
    for id in [
        "bamboo_essentials",
        "bamboo_lands",
        "bamboo_menus",
        "bamboo_welcome",
        "wasm_host",
    ] {
        let file = format!("{id}.zip");
        fs::copy(source.join(&file), plugins.join(file)).unwrap();
    }

    let mut world = start(&plugins);
    let owner = world.join("Ada").unwrap();
    let visitor = world.join("Max").unwrap();
    expect(&mut world, owner, "Ada");
    assert!(world.command(owner, "/menu"));
    world.tick(2);
    let packets = world.take_output(owner);
    assert!(
        packets
            .iter()
            .any(|p| matches!(p, Output::OpenScreen{title,..} if title.json().contains("Ada")))
    );
    let (window, state) = packets
        .iter()
        .find_map(|p| match p {
            Output::MenuContent {
                container,
                state,
                slots,
                ..
            } if slots.len() == 63 => Some((*container, *state)),
            _ => None,
        })
        .expect("three rows and player inventory");
    assert!(world.click_slot(
        owner,
        window,
        state,
        14,
        0,
        bamboo_plugin_test::ContainerInput::Pickup
    ));
    world.tick(2);
    let packets = world.take_output(owner);
    let (window, state) = packets
        .iter()
        .find_map(|p| match p {
            Output::MenuContent {
                container, state, ..
            } if *container != window => Some((*container, *state)),
            _ => None,
        })
        .expect("shortcuts");
    assert!(world.click_slot(
        owner,
        window,
        state,
        14,
        0,
        bamboo_plugin_test::ContainerInput::Pickup
    ));
    world.tick(2);
    expect(&mut world, owner, "公共资源");
    command(&mut world, visitor, "/rules", "公共资源");
    command(&mut world, visitor, "/welcome first", "新人提示");
    command(&mut world, visitor, "/tpatoggle off", "已关闭接收");
    command(&mut world, owner, "/tpa Max", "对方已关闭");
    command(&mut world, visitor, "/tpatoggle on", "已开启接收");
    command(&mut world, owner, "/sethome", "已设置家");
    command(&mut world, owner, "/res pos1", "已选第 1 点");
    let home = world.position(owner).unwrap();
    let other = [home[0] + 3.0, home[1], home[2]];
    assert!(world.move_player(owner, other, true));
    world.tick(2);
    command(&mut world, owner, "/res pos2", "已选第 2 点");
    command(&mut world, owner, "/res create Orchard", "已创建领地");
    command(
        &mut world,
        owner,
        "/res interact Orchard deny",
        "访客右键：禁止",
    );
    command(&mut world, owner, "/home", "已到达");
    assert_eq!(world.position(owner), Some(home));
    command(&mut world, owner, "/back", "已到达");
    assert_eq!(world.position(owner), Some(other));
    drop(world);

    let mut world = start(&plugins);
    let owner = world.join("Ada").unwrap();
    let visitor = world.join("Max").unwrap();
    command(&mut world, owner, "/res list", "Orchard");
    command(&mut world, visitor, "/res info Orchard", "访客右键：禁止");
    let target = [
        home[0].floor() as i32 + 1,
        home[1].floor() as i32 - 1,
        home[2].floor() as i32,
    ];
    assert!(world.set_block(target, "minecraft:stone_button"));
    let unpressed = world.block(target).unwrap();
    world.take_events();
    assert!(world.click_block(visitor, target, Face::Up, Click::Right));
    world.tick(2);
    assert!(
        world
            .take_events()
            .iter()
            .any(|e| e.kind == abi::USE_BLOCK && e.cancelled)
    );
    assert_eq!(world.block(target), Some(unpressed));
    assert!(world.set_block(target, "minecraft:stone"));
    world.take_events();
    assert!(world.click_block(visitor, target, Face::Up, Click::Left));
    world.tick(2);
    assert!(
        world
            .take_events()
            .iter()
            .any(|e| e.kind == abi::BLOCK_BREAK && e.cancelled)
    );
    assert_eq!(world.block(target).unwrap().name, "minecraft:stone");
    command(&mut world, owner, "/res trust Orchard Max", "已授权 Max");
    assert!(world.click_block(visitor, target, Face::Up, Click::Left));
    world.tick(2);
    assert_eq!(world.block(target).unwrap().name, "minecraft:air");
    command(&mut world, owner, "/res untrust Orchard Max", "已撤销");
    assert!(
        world
            .plugins()
            .iter()
            .all(|p| p.state == PluginState::Enabled)
    );
}
