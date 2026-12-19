//! Opt in only with the local output of tools/package-plugins.py. Exercises
//! the native ZIP loader, real loopback login, player saves and a restart.
mod common;

use common::{
    TestServer,
    player::{Player, offline_uuid},
    wire::{SystemChat, chat_command},
};
use mc_bamboo_nbt::{Accounter, Compression, DEFAULT_QUOTA, Tag, read_compressed};
use mc_bamboo_plugin::PluginState;
use mc_bamboo_server::ServerConfig;
use std::{env, fs, path::Path, time::Duration};

fn install(root: &Path) {
    let source = env::var_os("BAMBOO_BUILT_PLUGINS")
        .filter(|value| !value.is_empty())
        .expect("set BAMBOO_BUILT_PLUGINS to the local output of tools/package-plugins.py");
    let plugins = root.join("plugins");
    let data = plugins.join("bamboo_welcome");
    fs::create_dir_all(&data).unwrap();
    // Never point this server at an existing live server's plugins directory.
    let filename = "bamboo_welcome.zip";
    fs::copy(Path::new(&source).join(filename), plugins.join(filename)).unwrap();
    fs::write(
        data.join("config.toml"),
        r#"
welcome = ["[test] hello {player}"]
first_join = ["[test] guide {player}"]
rules = ["[test] first rule", "[test] second rule {player}"]
rules_per_page = 1
"#,
    )
    .unwrap();
}

async fn start(root: &Path) -> TestServer {
    let server = TestServer::start(ServerConfig {
        list_directory: root.to_owned(),
        world_dir: Some(root.join("world")),
        online_mode: false,
        view_distance: 2,
        ..ServerConfig::default()
    })
    .await;
    let plugins = server.handle.plugins();
    assert_eq!(plugins.len(), 1, "{plugins:?}");
    assert_eq!(plugins[0].id, "bamboo_welcome");
    assert_eq!(plugins[0].state, PluginState::Enabled, "{plugins:?}");
    server
}

async fn messages(player: &Player, mark: usize) -> Vec<String> {
    // A command-suggestion barrier drains previous packets without a timing guess.
    player.settle().await;
    player
        .since::<SystemChat>(mark)
        .iter()
        .filter_map(|packet| {
            let text = packet.content.text()?.strip_prefix("[test] ")?;
            assert!(!packet.overlay);
            Some(text.to_owned())
        })
        .collect()
}

fn assert_saved(root: &Path, name: &str) {
    let path = root
        .join("world/players/data")
        .join(format!("{}.dat", offline_uuid(name)));
    let data = fs::read(path).unwrap();
    let (_, fields) =
        read_compressed(&data, Compression::Gzip, Accounter::new(DEFAULT_QUOTA)).unwrap();
    let (_, Tag::Compound(values)) = fields
        .iter()
        .find(|(key, _)| key == "BukkitValues")
        .unwrap()
    else {
        panic!("missing player persistent data");
    };
    assert!(values.contains(&("bamboo_welcome:first_join".to_owned(), Tag::Byte(1))));
}

#[tokio::test]
#[ignore = "requires a trusted bamboo_welcome.zip built locally with tools/package-plugins.py"]
async fn first_visit_survives_restart_and_replays_stay_private() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    install(root);
    let mut server = start(root).await;
    let first = server.enter("Ada").await;
    assert_eq!(messages(&first, 0).await, ["hello Ada", "guide Ada"]);
    drop(first);
    server.wait_for_players(&[]).await;
    server.shutdown_within(Duration::from_secs(60)).await;
    drop(server);
    assert_saved(root, "Ada");

    let mut server = start(root).await;
    let returning = server.enter("Ada").await;
    assert_eq!(messages(&returning, 0).await, ["hello Ada"]);
    let mark = returning.mark();
    let new_player = server.enter("Bob").await;
    assert_eq!(messages(&new_player, 0).await, ["hello Bob", "guide Bob"]);
    assert!(messages(&returning, mark).await.is_empty());
    for (cmd, expected) in [
        ("welcome first", "guide Ada"),
        ("rules 2", "second rule Ada"),
    ] {
        let sender = returning.mark();
        let observer = new_player.mark();
        returning.send(&chat_command(cmd)).await;
        assert_eq!(messages(&returning, sender).await, [expected]);
        assert!(messages(&new_player, observer).await.is_empty());
    }
    drop((returning, new_player));
    server.wait_for_players(&[]).await;
    server.shutdown_within(Duration::from_secs(60)).await;
    assert_saved(root, "Bob");
}
