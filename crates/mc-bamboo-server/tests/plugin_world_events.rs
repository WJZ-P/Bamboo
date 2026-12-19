//! 从磁盘装载开发包编成的动态库，用真实连接对照取消前后的回包。
//! Load an SDK library from disk and compare packets with and without its vetoes.
mod common;

use common::{
    TestServer, frame,
    player::{Player, offline_uuid},
    wire::{
        AddEntity, ContainerSetSlot, MAIN_HAND, PlayerPosition, Pos, RemoveEntities,
        SwingAnimation, UP, chat_command, move_position, plain_stack_bytes, punch,
        set_carried_item, use_item,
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
        // Match the path used below even if the outer build uses a shared
        // CARGO_TARGET_DIR, and isolate parallel runs of the native fixture.
        .args(["build", "--offline", "--target-dir", "target"])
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

async fn player_events(player: &mut Player, guarded: bool) {
    let root = b"minecraft:story/root";
    for attempt in 0..=usize::from(guarded) {
        let mark = player.mark();
        player
            .send(&chat_command(
                "advancement grant @s only minecraft:story/root crafting_table",
            ))
            .await;
        player.settle().await;
        player.settle().await;
        assert_eq!(
            player.frames()[mark..]
                .iter()
                .any(|f| f.id == clientbound::UPDATE_ADVANCEMENTS
                    && f.body.windows(root.len()).any(|b| b == root)),
            !guarded || attempt != 0
        );
    }
    let mark = player.mark();
    player
        .send(&chat_command("effect give @s minecraft:speed 8"))
        .await;
    player.settle().await;
    assert_eq!(
        player.frames()[mark..].iter().any(|f| {
            if f.id != clientbound::UPDATE_MOB_EFFECT {
                return false;
            }
            let mut r = Reader::new(&f.body);
            r.varint().unwrap() == player.entity_id
                && r.varint().unwrap() == mc_bamboo_data::registries::mob_effect::SPEED
        }),
        !guarded
    );
    player.put_in_hotbar(1, items::OAK_SIGN, 1).await;
    player.send(&set_carried_item(1)).await;
    let mark = player.mark();
    let sequence = player.click(Pos::new(6, -61, 8), UP).await;
    player.expect_ack(sequence).await;
    assert!(
        player
            .block_at(Pos::new(6, -60, 8))
            .is_some_and(|state| state != blocks::AIR)
    );
    assert_eq!(
        player.frames()[mark..]
            .iter()
            .any(|f| f.id == clientbound::OPEN_SIGN_EDITOR),
        !guarded
    );

    player.put_in_hotbar(2, items::GOAT_HORN, 1).await;
    player.send(&set_carried_item(2)).await;
    let mark = player.mark();
    let sequence = player.next_sequence();
    player.send(&use_item(MAIN_HAND, sequence, 0., 0.)).await;
    player.expect_ack(sequence).await;
    let frames = player.frames();
    let mut timer = frames[mark..]
        .iter()
        .filter(|f| f.id == clientbound::COOLDOWN)
        .map(|f| {
            let mut r = Reader::new(&f.body);
            (r.string(256).unwrap(), r.varint().unwrap())
        });
    assert_eq!(
        timer.next(),
        Some(("minecraft:goat_horn", if guarded { 0 } else { 140 }))
    );
    player.send(&set_carried_item(0)).await;
    player.settle().await;
}

async fn leash_events(player: &mut Player, guarded: bool) {
    player.skip_received();
    player
        .send(&chat_command("summon minecraft:cow 9.5 -60 7.5 {NoAI:1b}"))
        .await;
    let cow = player
        .expect::<AddEntity>(|e| e.kind == entity_type::COW)
        .await;
    player.put_in_hotbar(3, items::LEAD, 1).await;
    player.send(&set_carried_item(3)).await;
    let mut interact = Vec::new();
    write_varint(&mut interact, serverbound::INTERACT);
    write_varint(&mut interact, cow.id);
    interact.extend_from_slice(&[0, 0, 0]);
    let links = |player: &Player, mark: usize| {
        player.frames()[mark..]
            .iter()
            .filter_map(|f| {
                if f.id != clientbound::SET_ENTITY_LINK {
                    return None;
                }
                let mut r = Reader::new(&f.body);
                (r.i32().unwrap() == cow.id).then(|| r.i32().unwrap())
            })
            .collect::<Vec<_>>()
    };
    for attempt in 0..=usize::from(guarded) {
        let mark = player.mark();
        player.send(&frame(&interact)).await;
        player.settle().await;
        player.settle().await;
        let holders = links(player, mark);
        assert_eq!(
            holders.contains(&player.entity_id),
            !guarded || attempt != 0,
            "{holders:?}"
        );
    }
    player.send(&set_carried_item(0)).await;
    let mark = player.mark();
    player.send(&frame(&interact)).await;
    player.settle().await;
    player.settle().await;
    assert_eq!(links(player, mark).contains(&0), !guarded);
    if guarded {
        let mark = player.mark();
        player
            .send(&chat_command(
                "tp @e[type=minecraft:cow,limit=1] -6.5 -60 7.5",
            ))
            .await;
        for _ in 0..4 {
            player.settle().await;
        }
        assert!(links(player, mark).contains(&0));
    }
}

async fn exercise(server: &TestServer, guarded: bool) {
    let mut player = server.enter("Pine").await;
    let observer = server.enter("Elm").await;
    player.settle().await;
    observer.settle().await;
    player_events(&mut player, guarded).await;
    leash_events(&mut player, guarded).await;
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
    let menu = Reader::new(&screen.body).varint().unwrap();
    let mut take = Vec::new();
    write_varint(&mut take, serverbound::CONTAINER_BUTTON_CLICK);
    write_varint(&mut take, menu);
    write_varint(&mut take, 3);
    let mark = player.mark();
    player.send(&frame(&take)).await;
    // A command barrier can precede the end-of-tick block broadcast.
    // Wait for the actual lectern update or the veto's inventory correction.
    player
        .wait_until("the lectern take result", |frames| {
            if guarded {
                frames[mark..].iter().any(|f| {
                    f.id == clientbound::CONTAINER_SET_CONTENT
                        && Reader::new(&f.body).varint().unwrap() == menu
                })
            } else {
                common::wire::replay_block(frames, lectern).is_some_and(|state| state != with_book)
            }
        })
        .await;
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
    let mut close = Vec::new();
    write_varint(&mut close, serverbound::CONTAINER_CLOSE);
    write_varint(&mut close, menu);
    player.send(&frame(&close)).await;
    active_events(&mut player, guarded).await;
    if guarded {
        species_events(&mut player).await;
    }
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
    for guarded in [false, true] {
        if guarded {
            install(root);
        }
        let config = ServerConfig {
            list_directory: root.clone(),
            world_dir: None,
            view_distance: 2,
            ..ServerConfig::default()
        };
        let mut server = TestServer::start(config).await;
        let plugins = server.handle.plugins();
        assert_eq!(plugins.len(), usize::from(guarded), "{plugins:?}");
        if guarded {
            assert_eq!(plugins[0].state, PluginState::Enabled);
            assert_eq!(
                plugins[0].abi,
                format!("{}.{}", abi::ABI_MAJOR, abi::ABI_MINOR)
            );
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
                abi::ADVANCEMENT_CRITERION,
                abi::ADVANCEMENT_DONE,
                abi::PLAYER_OPEN_SIGN,
                abi::PLAYER_ITEM_COOLDOWN,
                abi::PLAYER_LEASH_ENTITY,
                abi::PLAYER_UNLEASH_ENTITY,
                abi::ENTITY_UNLEASH,
                abi::ENTITY_POTION_EFFECT,
                abi::ENTITY_KNOCKBACK,
                abi::ENTITY_DROP_ITEM,
                abi::ENTITY_TOGGLE_GLIDE,
                abi::ENTITY_TOGGLE_SWIM,
                abi::ENTITY_INTERACT,
                abi::PLAYER_ITEM_FRAME_CHANGE,
                abi::PLAYER_NAME_ENTITY,
                abi::PLAYER_RIPTIDE,
                abi::PLAYER_ELYTRA_BOOST,
                abi::PLAYER_ARMOR_CHANGE,
                abi::PLAYER_SET_SPAWN,
                abi::PLAYER_STOP_USING_ITEM,
                abi::POTION_SPLASH,
                abi::LINGERING_POTION_SPLASH,
                abi::AREA_EFFECT_CLOUD_APPLY,
                abi::EXP_BOTTLE,
                abi::FIREWORK_EXPLODE,
                abi::ENTITY_PLACE,
                abi::SHEEP_DYE_WOOL,
                abi::SHEEP_REGROW_WOOL,
                abi::SLIME_SPLIT,
                abi::CREEPER_POWER,
                abi::PIG_ZAP,
                abi::STRIDER_TEMPERATURE_CHANGE,
                abi::BAT_TOGGLE_SLEEP,
                abi::PIGLIN_BARTER,
                abi::VILLAGER_CAREER_CHANGE,
                abi::VILLAGER_ACQUIRE_TRADE,
                abi::VILLAGER_REPLENISH_TRADE,
                abi::HORSE_JUMP,
                abi::ENTITY_ENTER_LOVE_MODE,
                abi::ENTITY_SPELL_CAST,
                abi::PLAYER_CHANGED_MAIN_HAND,
                abi::PLAYER_READY_ARROW,
                abi::PLAYER_VELOCITY,
                abi::PLAYER_FLOWER_POT_MANIPULATE,
            ] {
                assert!(dir.join(format!("received-{kind}")).exists(), "{kind}");
                let bit = fs::read(dir.join(format!("observed-{kind}"))).unwrap();
                let read_only = matches!(
                    kind,
                    abi::RESOURCE_PACK_STATUS
                        | abi::ADVANCEMENT_DONE
                        | abi::ENTITY_UNLEASH
                        | abi::PLAYER_ARMOR_CHANGE
                        | abi::PLAYER_CHANGED_MAIN_HAND
                        | abi::PLAYER_STOP_USING_ITEM
                );
                let retried = matches!(
                    kind,
                    abi::ADVANCEMENT_CRITERION
                        | abi::PLAYER_LEASH_ENTITY
                        | abi::ENTITY_TOGGLE_GLIDE
                        | abi::LINGERING_POTION_SPLASH
                );
                assert_eq!(
                    dir.join(format!("denied-{kind}")).exists(),
                    !read_only,
                    "{kind}"
                );
                assert_eq!(bit, [u8::from(!read_only && !retried)], "{kind}");
                println!("event {kind} cancelled={}", bit[0]);
            }
            for (item, min) in [(items::TRIDENT, 10), (items::GOAT_HORN, 0)] {
                let ticks = fs::read(dir.join(format!("stop-{item}"))).unwrap();
                assert!(i32::from_le_bytes(ticks.try_into().unwrap()) >= min);
            }
            for kind in [entity_type::CHICKEN, entity_type::ITEM_FRAME] {
                assert!(
                    dir.join(format!("drop-{kind}")).exists(),
                    "drop source {kind}"
                );
            }
            assert!(dir.join("stopped").exists());
        }
    }
}

async fn command(player: &Player, text: &str) {
    player.send(&chat_command(text)).await;
    player.settle().await;
}

async fn hold(player: &Player, stack: &str) {
    command(
        player,
        &format!("item replace entity @s weapon.mainhand with {stack}"),
    )
    .await;
}

async fn use_down(player: &mut Player) {
    let seq = player.next_sequence();
    player.send(&use_item(MAIN_HAND, seq, 0., 90.)).await;
    player.expect_ack(seq).await;
}

async fn active_events(player: &mut Player, guarded: bool) {
    use common::wire::{
        self, RELEASE_USE_ITEM, START_FALL_FLYING, START_SPRINTING, player_action, player_command,
    };
    command(player, "spawnpoint @s 8 -60 8").await;
    command(player, "setblock 11 -60 10 stone_pressure_plate").await;
    let plate = Pos::new(11, -60, 10);
    let idle = player.block_at(plate);
    command(
        player,
        "summon chicken 11.5 -60 10.5 {NoAI:1b,EggLayTime:2}",
    )
    .await;
    for _ in 0..4 {
        player.settle().await;
    }
    assert_eq!(player.block_at(plate) == idle, guarded);
    player.skip_received();
    command(player, "summon cow 8.5 -60 6.5 {NoAI:1b}").await;
    let cow = player
        .expect::<AddEntity>(|e| e.kind == entity_type::COW)
        .await;
    hold(player, r#"name_tag[custom_name='Maple']"#).await;
    let mut interact = Vec::new();
    write_varint(&mut interact, serverbound::INTERACT);
    write_varint(&mut interact, cow.id);
    interact.extend_from_slice(&[0, 0, 0]);
    player.send(&frame(&interact)).await;
    player.settle().await;
    let mut attack = Vec::new();
    write_varint(&mut attack, serverbound::ATTACK);
    write_varint(&mut attack, cow.id);
    player.send(&frame(&attack)).await;
    player.settle().await;

    hold(player, "item_frame").await;
    let mark = player.mark();
    let seq = player.click(Pos::new(6, -61, 7), UP).await;
    player.expect_ack(seq).await;
    for _ in 0..3 {
        player.settle().await;
    }
    let displays = player.since::<AddEntity>(mark);
    let display = displays
        .iter()
        .find(|e| e.kind == entity_type::ITEM_FRAME)
        .expect("frame on floor");
    hold(player, "stone").await;
    interact.clear();
    write_varint(&mut interact, serverbound::INTERACT);
    write_varint(&mut interact, display.id);
    interact.extend_from_slice(&[0, 0, 0]);
    player.send(&frame(&interact)).await;
    player.settle().await;
    command(player, "setblock 10 -60 9 rail").await;
    hold(player, "minecart").await;
    let mark = player.mark();
    let seq = player.click(Pos::new(10, -60, 9), UP).await;
    player.expect_ack(seq).await;
    for _ in 0..3 {
        player.settle().await;
    }
    assert_eq!(
        player
            .since::<AddEntity>(mark)
            .iter()
            .any(|e| e.kind == entity_type::MINECART),
        !guarded
    );

    player
        .send(&wire::play_client_information(
            2,
            common::ALL_MODEL_PARTS,
            wire::ARM_LEFT,
        ))
        .await;
    command(player, "setblock 9 -60 10 flower_pot").await;
    let pot = Pos::new(9, -60, 10);
    let empty = player.block_at(pot);
    assert_eq!(empty, Some(blocks::FLOWER_POT));
    hold(player, "poppy").await;
    let seq = player.click(pot, UP).await;
    player.expect_ack(seq).await;
    player.settle().await;
    assert_eq!(
        player.block_at(pot),
        if guarded {
            empty
        } else {
            Some(blocks::POTTED_POPPY)
        }
    );
    if guarded {
        hold(player, "diamond_spear[enchantments={lunge:1}]").await;
        for _ in 0..24 {
            player.settle().await;
        }
        let seq = player.next_sequence();
        const STAB: i32 = 8;
        player
            .send(&player_action(STAB, Pos::new(0, 0, 0), wire::DOWN, seq))
            .await;
        player.settle().await;
        command(player, "item replace entity @s weapon.offhand with arrow 3").await;
        hold(player, "bow").await;
        let mark = player.mark();
        use_down(player).await;
        for _ in 0..12 {
            player.settle().await;
        }
        let seq = player.next_sequence();
        player
            .send(&player_action(
                RELEASE_USE_ITEM,
                Pos::new(0, 0, 0),
                wire::DOWN,
                seq,
            ))
            .await;
        player.settle().await;
        assert!(
            !player
                .since::<AddEntity>(mark)
                .iter()
                .any(|e| e.kind == entity_type::ARROW)
        );
        command(player, "item replace entity @s weapon.offhand with air").await;
    }
    hold(player, "firework_rocket").await;
    let seq = player.click(Pos::new(10, -61, 7), UP).await;
    player.expect_ack(seq).await;
    for stack in [
        "experience_bottle",
        "splash_potion[potion_contents={potion:'minecraft:swiftness'}]",
        "lingering_potion[potion_contents={potion:'minecraft:swiftness'}]",
        "lingering_potion[potion_contents={potion:'minecraft:swiftness'}]",
    ] {
        hold(player, stack).await;
        use_down(player).await;
        for _ in 0..5 {
            player.settle().await;
        }
    }
    for _ in 0..12 {
        player.settle().await;
    }

    command(player, "item replace entity @s armor.chest with elytra").await;
    hold(player, "firework_rocket 3").await;
    player.send(&wire::client_tick_end()).await;
    player.send(&move_position(8.5, -59., 8.5, false)).await;
    player.settle().await;
    for _ in 0..=usize::from(guarded) {
        player
            .send(&player_command(player.entity_id, START_FALL_FLYING))
            .await;
        player.settle().await;
    }
    let mark = player.mark();
    use_down(player).await;
    for _ in 0..3 {
        player.settle().await;
    }
    assert_eq!(
        player
            .since::<AddEntity>(mark)
            .iter()
            .any(|e| e.kind == entity_type::FIREWORK_ROCKET),
        !guarded
    );
    player.send(&wire::client_tick_end()).await;
    player.send(&move_position(8.5, -60., 8.5, true)).await;
    player.settle().await;
    command(player, "fill 8 -60 8 8 -58 8 water").await;
    player
        .send(&player_command(player.entity_id, START_SPRINTING))
        .await;
    hold(player, "trident[enchantments={riptide:1}]").await;
    use_down(player).await;
    for _ in 0..13 {
        player.settle().await;
    }
    let seq = player.next_sequence();
    player
        .send(&player_action(
            RELEASE_USE_ITEM,
            Pos::new(0, 0, 0),
            wire::DOWN,
            seq,
        ))
        .await;
    player.settle().await;
}

async fn mob_interaction(player: &mut Player, kind: i32, summon: &str, held: &str) {
    hold(player, held).await;
    player.skip_received();
    command(player, summon).await;
    let target = player.expect::<AddEntity>(|e| e.kind == kind).await;
    let mut interact = Vec::new();
    write_varint(&mut interact, serverbound::INTERACT);
    write_varint(&mut interact, target.id);
    interact.extend_from_slice(&[0, 0, 0]);
    player.send(&frame(&interact)).await;
    player.settle().await;
}

async fn species_events(player: &mut Player) {
    command(player, "gamemode creative").await;
    command(player, "difficulty normal").await;
    command(player, "fill 8 -60 8 8 -58 8 air").await;
    mob_interaction(
        player,
        entity_type::SHEEP,
        "summon sheep 9.5 -60 8.5 {Color:0b,NoAI:1b}",
        "red_dye",
    )
    .await;
    mob_interaction(
        player,
        entity_type::COW,
        "summon cow 7.5 -60 9.5 {NoAI:1b}",
        "wheat",
    )
    .await;
    mob_interaction(player,entity_type::VILLAGER,r#"summon villager 9.5 -60 9.5 {NoAI:1b,VillagerDataFinalized:1b,VillagerData:{type:"minecraft:plains",profession:"minecraft:farmer",level:1}}"#,"stone").await;

    for text in [
        "summon bat 12 -57 8 {BatFlags:1b}",
        "summon strider 12 -60 5",
        "summon slime 14 -60 5 {NoAI:1b,Size:2}",
        "kill @e[type=slime]",
        "summon pig 16 -60 5 {NoAI:1b}",
        "summon creeper 16 -60 6 {NoAI:1b}",
        "summon lightning_bolt 16 -60 5",
        r#"summon piglin 5 -60 8 {IsImmuneToZombification:1b,equipment:{offhand:{id:"minecraft:gold_ingot",count:1}}}"#,
        "summon sheep 5 -60 18 {NoAI:1b,Color:11b}",
        "summon evoker 6 -60 18",
        "fill -6 -61 0 6 -61 8 grass_block",
        "time set 2400",
        r#"summon villager 0 -60 6 {VillagerDataFinalized:1b,VillagerData:{type:"minecraft:plains",profession:"minecraft:butcher",level:1}}"#,
        "fill 2 -60 3 4 -59 5 stone",
        "fill 3 -60 4 3 -59 4 air",
        "setblock 3 -60 3 composter",
        r#"summon villager 3.5 -60 4.5 {Xp:5,VillagerDataFinalized:1b,VillagerData:{type:"minecraft:plains",profession:"minecraft:farmer",level:1},Brain:{memories:{"minecraft:job_site":{value:{dimension:"minecraft:overworld",pos:[I;3,-60,3]}}}},Offers:{Recipes:[{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:apple",count:1},uses:5,maxUses:12}]}}"#,
    ] {
        command(player, text).await;
    }
    for i in 0..6 {
        command(
            player,
            &format!("summon sheep {} -60 3 {{Age:-20000,Sheared:1b}}", i - 6),
        )
        .await;
    }
    let mark = player.mark();
    command(player, "setblock 6 -61 7 air").await;
    command(player, "tick sprint 1600t").await;
    // 村民工作有 300 刻的检查间隔，按加速结束回报同步。
    // Villager work has a 300-tick check interval. Wait for the sprint report.
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            if player
                .since::<common::wire::SystemChat>(mark)
                .iter()
                .any(|s| {
                    s.content
                        .get("with")
                        .and_then(common::wire::Nbt::as_list)
                        .unwrap_or_default()
                        .iter()
                        .any(|arg| {
                            arg.get("translate").and_then(common::wire::Nbt::as_str)
                                == Some("commands.tick.sprint.report")
                        })
                })
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("tick sprint report");
    command(player,r#"summon horse 8.5 -60 7.5 {Tame:1b,NoAI:1b,equipment:{saddle:{id:"minecraft:saddle",count:1}}}"#).await;
    command(player, "ride @s mount @e[type=horse,limit=1]").await;
    let mut jump = Vec::new();
    for value in [serverbound::PLAYER_COMMAND, player.entity_id, 3, 80] {
        write_varint(&mut jump, value);
    }
    player.send(&frame(&jump)).await;
    player.settle().await;
}
