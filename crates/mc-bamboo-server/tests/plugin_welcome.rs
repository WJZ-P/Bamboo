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
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

// The native loader and registry caches live in this process. Never overlap
// worlds, even when the Rust test runner has multiple worker threads.
static WORLD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const WELCOME: &str = "bamboo_welcome";
const ESSENTIALS: &str = "bamboo_essentials";

fn install(root: &Path, plugin: &str) -> PathBuf {
    let source = env::var_os("BAMBOO_BUILT_PLUGINS")
        .filter(|value| !value.is_empty())
        .expect("set BAMBOO_BUILT_PLUGINS to the local output of tools/package-plugins.py");
    let plugins = root.join("plugins");
    let data = plugins.join(plugin);
    fs::create_dir_all(&data).unwrap();
    // Never point this server at an existing live server's plugins directory.
    let filename = format!("{plugin}.zip");
    fs::copy(Path::new(&source).join(&filename), plugins.join(filename)).unwrap();
    data
}

async fn start(root: &Path, plugin: &str) -> TestServer {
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
    assert_eq!(plugins[0].id, plugin);
    assert_eq!(plugins[0].state, PluginState::Enabled, "{plugins:?}");
    server
}

async fn shutdown(mut server: TestServer) {
    server.wait_for_players(&[]).await;
    server.shutdown_within(Duration::from_secs(60)).await;
}

async fn private_lines(player: &Player, mark: usize, prefix: &str) -> Vec<String> {
    // A command-suggestion barrier drains previous packets without a timing guess.
    player.settle().await;
    player
        .since::<SystemChat>(mark)
        .iter()
        .filter_map(|packet| {
            let text = packet.content.text()?.strip_prefix(prefix)?;
            assert!(!packet.overlay);
            Some(text.to_owned())
        })
        .collect()
}

async fn messages(player: &Player, mark: usize) -> Vec<String> {
    private_lines(player, mark, "[test] ").await
}

fn assert_saved(root: &Path, name: &str, key: &str, value: i8) {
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
    assert!(
        values.contains(&(key.to_owned(), Tag::Byte(value))),
        "{name}: {values:?}"
    );
}

#[tokio::test]
#[ignore = "requires a trusted bamboo_welcome.zip built locally with tools/package-plugins.py"]
async fn first_visit_survives_restart_and_replays_stay_private() {
    let _world = WORLD.lock().await;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let data = install(root, WELCOME);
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
    let server = start(root, WELCOME).await;
    let first = server.enter("Ada").await;
    assert_eq!(messages(&first, 0).await, ["hello Ada", "guide Ada"]);
    drop(first);
    shutdown(server).await;
    assert_saved(root, "Ada", "bamboo_welcome:first_join", 1);

    let server = start(root, WELCOME).await;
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
    shutdown(server).await;
    assert_saved(root, "Bob", "bamboo_welcome:first_join", 1);
}

async fn command(player: &Player, text: &str, expected: &str) {
    let mark = player.mark();
    player.send(&chat_command(text)).await;
    let lines = private_lines(player, mark, expected).await;
    assert_eq!(
        lines.len(),
        1,
        "{text}: expected {expected:?}, got {:?}",
        player.since::<SystemChat>(mark)
    );
}

#[tokio::test]
#[ignore = "requires a trusted bamboo_essentials.zip built locally with tools/package-plugins.py"]
async fn tpa_preference_survives_restart_and_only_filters_incoming_visits() {
    let _world = WORLD.lock().await;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    install(root, ESSENTIALS);
    let server = start(root, ESSENTIALS).await;
    let ada = server.enter("Ada").await;
    command(&ada, "tpatoggle off", "已关闭接收传送申请").await;
    drop(ada);
    shutdown(server).await;
    const KEY: &str = "bamboo_essentials:tpa_receiving";
    assert_saved(root, "Ada", KEY, 0);

    // Reverse join order: the saved setting follows Ada's UUID, not a session handle.
    let server = start(root, ESSENTIALS).await;
    let bob = server.enter("Bob").await;
    let ada = server.enter("Ada").await;
    let mark = ada.mark();
    command(&bob, "tpa Ada", "对方已关闭传送申请").await;
    assert!(private_lines(&ada, mark, "Bob 想传送").await.is_empty());

    let mark = bob.mark();
    command(&ada, "tpa Bob", "申请已发送").await;
    assert_eq!(private_lines(&bob, mark, "Ada 想传送").await.len(), 1);
    command(&bob, "tpdeny Ada", "已拒绝").await;
    command(&ada, "tpatoggle on", "已开启接收传送申请").await;
    let mark = ada.mark();
    command(&bob, "tpa Ada", "申请已发送").await;
    assert_eq!(private_lines(&ada, mark, "Bob 想传送").await.len(), 1);
    drop((ada, bob));
    shutdown(server).await;
    assert_saved(root, "Ada", KEY, 1);
}
