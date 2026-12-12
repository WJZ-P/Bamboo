//! 从磁盘装载开发包编成的动态库，用真实连接对照取消前后的回包。
//! Load an SDK library from disk and compare packets with and without its vetoes.
mod common;

use common::{
    TestServer, frame,
    player::offline_uuid,
    wire::{
        AddEntity, ContainerSetSlot, PlayerPosition, Pos, RemoveEntities, SwingAnimation, UP,
        chat_command, move_position, plain_stack_bytes, punch,
    },
};
use mc_bamboo_data::{
    blocks, items,
    packets::play::{clientbound, serverbound},
    registries::entity_type,
};
use mc_bamboo_plugin::{PluginState, abi};
use mc_bamboo_protocol::codec::{Reader, write_varint};
use mc_bamboo_server::ServerConfig;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

struct Sandbox(PathBuf);

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn install(root: &Path) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../bamboo-plugin")
        .canonicalize()
        .unwrap();
    let build = root.join("fixture");
    fs::create_dir(&build).unwrap();
    fs::write(
        build.join("lib.rs"),
        include_str!("fixtures/native_events.rs"),
    )
    .unwrap();
    fs::write(
        build.join("Cargo.toml"),
        format!(
            r#"
[workspace]
[package]
name="guard"
version="1.0.0"
edition="2024"
[lib]
path="lib.rs"
crate-type=["cdylib"]
[dependencies]
bamboo-plugin={{path={:?}}}
"#,
            sdk.display().to_string()
        ),
    )
    .unwrap();
    fs::copy(sdk.join("../../Cargo.lock"), build.join("Cargo.lock")).unwrap();
    let output = Command::new(env!("CARGO"))
        .args(["build", "--offline"])
        .current_dir(&build)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dir = root.join("plugins/guard");
    let lib = dir.join("lib").join(mc_bamboo_plugin::TARGET);
    fs::create_dir_all(&lib).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        "id='guard'\nname='Guard'\nversion='1.0.0'\nabi=1\n",
    )
    .unwrap();
    let file = format!(
        "{}guard{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    fs::copy(build.join("target/debug").join(&file), lib.join(&file)).unwrap();
    println!("loaded fixture path {}", lib.join(file).display());
}

async fn exercise(server: &TestServer, guarded: bool) {
    let mut player = server.enter("Pine").await;
    let observer = server.enter("Elm").await;
    player.settle().await;
    observer.settle().await;
    let mark = observer.mark();
    player.send(&punch()).await;
    player.settle().await;
    observer.settle().await;
    assert_eq!(
        observer
            .since::<SwingAnimation>(mark)
            .iter()
            .filter(|s| s.entity == player.entity_id)
            .count(),
        usize::from(!guarded)
    );

    let mark = player.mark();
    player.put_in_hotbar(0, items::STONE, 7).await;
    player.settle().await;
    let slots = player.since::<ContainerSetSlot>(mark);
    assert_eq!(
        slots
            .iter()
            .any(|s| s.slot == 36 && s.stack == plain_stack_bytes(0, 0)),
        guarded,
        "{slots:?}"
    );

    let mut response = Vec::new();
    write_varint(&mut response, serverbound::RESOURCE_PACK);
    response.extend_from_slice(Uuid::from_u64_pair(7, 11).as_bytes());
    write_varint(&mut response, 3);
    player.send(&frame(&response)).await;
    let mark = player.mark();
    player.send(&move_position(8.625, -60.0, 8.5, true)).await;
    player.settle().await;
    let corrections = player.since::<PlayerPosition>(mark);
    assert_eq!(corrections.len(), usize::from(guarded));
    if guarded {
        let p = &corrections[0];
        assert_eq!((p.x, p.y, p.z), (8.5, -60.0, 8.5));
    }

    let torch = Pos::new(10, -60, 8);
    for command in [
        "gamemode survival",
        "setblock 10 -60 8 minecraft:torch",
        "setblock 8 -60 10 minecraft:lectern[has_book=true]",
    ] {
        player.send(&chat_command(command)).await;
    }
    player.settle().await;
    assert_eq!(
        player.block_at(torch),
        Some(blocks::TORCH),
        "{:?}",
        player.since::<common::wire::SystemChat>(mark)
    );
    let sequence = player.break_block(torch).await;
    player.expect_ack(sequence).await;
    assert_eq!(
        player.block_at(torch),
        Some(if guarded { blocks::TORCH } else { blocks::AIR })
    );

    let lectern = Pos::new(8, -60, 10);
    let with_book = player.block_at(lectern).unwrap();
    assert_ne!(with_book, blocks::AIR);
    let sequence = player.click(lectern, UP).await;
    player.expect_ack(sequence).await;
    let screen = player
        .frames()
        .into_iter()
        .find(|f| f.id == clientbound::OPEN_SCREEN)
        .expect("lectern menu");
    let mut take = Vec::new();
    write_varint(&mut take, serverbound::CONTAINER_BUTTON_CLICK);
    write_varint(&mut take, Reader::new(&screen.body).varint().unwrap());
    write_varint(&mut take, 3);
    player.send(&frame(&take)).await;
    player.settle().await;
    assert_eq!(player.block_at(lectern) == Some(with_book), guarded);

    // 到期前留十刻让跟踪器发出生成包，取走延迟排除玩家拾取。
    // Leave ten ticks for tracking before expiry and exclude player pickup.
    player.skip_received();
    player.send(&chat_command(r#"summon minecraft:item 5.5 -60 8.5 {Age:5990s,PickupDelay:32767s,Item:{id:"minecraft:stone",count:3}}"#)).await;
    let item = player
        .expect::<AddEntity>(|e| e.kind == entity_type::ITEM && e.x == 5.5)
        .await;
    let mark = player.mark();
    for _ in 0..15 {
        player.settle().await;
    }
    assert_eq!(
        player
            .since::<RemoveEntities>(mark)
            .iter()
            .any(|r| r.ids.contains(&item.id)),
        !guarded
    );
    assert_eq!(player.tracked(item.id).is_some(), guarded);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "构建原生夹具并监听环回端口 / Builds a native fixture and binds loopback ports"]
async fn native_world_callbacks_and_cancellations() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-tmp");
    fs::create_dir_all(&base).unwrap();
    let root = base.join(format!("native-events-{}", Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let sandbox = Sandbox(root);
    let root = &sandbox.0;
    fs::write(
        root.join("ops.json"),
        format!(
            r#"[{{"uuid":"{}","name":"Pine","level":4}}]"#,
            offline_uuid("Pine")
        ),
    )
    .unwrap();
    for (port, guarded) in [(39387, false), (39388, true)] {
        if guarded {
            install(root);
        }
        let config = ServerConfig {
            list_directory: root.clone(),
            world_dir: None,
            view_distance: 2,
            ..ServerConfig::default()
        };
        let mut server = TestServer::start_on_port(Some(0), config, port).await;
        let plugins = server.handle.plugins();
        assert_eq!(plugins.len(), usize::from(guarded), "{plugins:?}");
        if guarded {
            assert_eq!(plugins[0].state, PluginState::Enabled);
            assert_eq!(plugins[0].abi, "1.2");
        }
        exercise(&server, guarded).await;
        let final_plugins = server.handle.plugins();
        server.shutdown().await;
        if guarded {
            assert_eq!(final_plugins[0].state, PluginState::Enabled);
            let dir = root.join("plugins/guard");
            for kind in [
                abi::BLOCK_DAMAGE,
                abi::ITEM_DESPAWN,
                abi::INVENTORY_CREATIVE,
                abi::PLAYER_ANIMATION,
                abi::LECTERN_TAKE,
                abi::PLAYER_MOVE,
                abi::RESOURCE_PACK_STATUS,
            ] {
                assert!(dir.join(format!("received-{kind}")).exists(), "{kind}");
                let bit = fs::read(dir.join(format!("observed-{kind}"))).unwrap();
                assert_eq!(bit, [u8::from(kind != abi::RESOURCE_PACK_STATUS)], "{kind}");
                println!("event {kind} cancelled={}", bit[0]);
            }
            assert!(dir.join("stopped").exists());
        }
    }
}
