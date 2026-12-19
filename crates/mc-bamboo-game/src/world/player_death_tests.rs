//! 玩家死亡、掉落、重生、回血的岛上重放测试。
//!
//! 客户端包的逐字节对拍在 `mob-oracle`；这里核对 `Region` 里的状态、
//! `Harness` 上的包 ID 顺序，以及多岛时「在岛 A 死、重生点在岛 B」的搬运。

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{gamerules, items, packets::play::clientbound};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientCommandKind, GameEvent, GameMode, PlayRequest},
};

use super::{
    island_split_tests::{Scene, set_up, with_stack},
    tests::{Client, Harness, frames_with_id},
};

/// 把规则改成指定值（`GameRuleSet::assign` 的公开包装在 gamerules 模块里）。
fn rule(harness: &mut Harness, index: usize, value: &str) {
    harness.world.master.global.rules_mut().assign(index, value);
    harness.world.publish_global();
}

/// 让一名玩家死掉：`/kill @s` 走 `genericKill` 的完整死亡流程。
fn kill_self(scene: &mut Scene, client: &Client) {
    super::island_crossing_tests::make_op(scene, client);
    scene
        .server
        .request(client, PlayRequest::unsigned_command("kill @s".to_owned()));
    scene.server.tick();
}

#[test]
fn a_player_death_drops_inventory_experience_and_shows_the_death_screen() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    let _ = client.take_frames();
    {
        let region = server.region();
        let player = region.players.get_mut(&client.id).expect("玩家");
        player.game_mode = GameMode::Survival;
        player.experience.level = 9;
        player.experience.total = 123;
        // 留一包经验球让经验等级在下一刻变化（`/kill` 本身的死亡消息不会加经验）。
        player.inventory.slots[36] = ItemStack::new(items::STONE, 3);
    }
    server.request(&client, PlayRequest::unsigned_command("kill @s".to_owned()));
    server.tick();
    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::PLAYER_COMBAT_KILL).len(),
        1,
        "一次死亡一个死亡界面包"
    );
    let region = server.region();
    let player = &region.players[&client.id];
    assert!(player.dead);
    assert!(player.awaiting_respawn);
    assert_eq!(player.health.health, 0.0);
    assert!(player.experience.level >= 9, "死亡这一刻官方还没清经验");
    assert!(player.inventory.slots[36].is_empty(), "物品栏已掉空");
    assert!(player.last_death_location.is_some());
    let items = region
        .entities
        .iter_public()
        .filter(|public| {
            matches!(
                public.kind,
                mc_bamboo_blocks::entity::KindPublic::Item { .. }
            )
        })
        .count();
    let orbs = region
        .entities
        .iter_public()
        .filter(|public| {
            matches!(
                public.kind,
                mc_bamboo_blocks::entity::KindPublic::ExperienceOrb { .. }
            )
        })
        .count();
    assert_eq!(items, 1, "一件地面物品");
    assert!(orbs > 0, "等级 9 掉 63 点经验，拆成球");
}

/// 官方 `MinecraftServer.onGameRuleChanged`：`/gamerule immediate_respawn` 改动时
/// 给全部玩家发一个 `game_event(IMMEDIATE_RESPAWN, 1)`，进服时规则值进 login 包的
/// `showDeathScreen`；规则本身不让服务端自己重生。
///
/// Vanilla `MinecraftServer.onGameRuleChanged`: changing
/// `/gamerule immediate_respawn` broadcasts `game_event(IMMEDIATE_RESPAWN, 1)`
/// to everyone, and the login packet carries the value as `showDeathScreen`.
/// The rule itself never makes the server respawn on its own.
#[test]
fn the_immediate_respawn_rule_is_a_client_notification() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    let _ = client.take_frames();
    server.request(
        &client,
        PlayRequest::unsigned_command("gamerule immediate_respawn true".to_owned()),
    );
    server.tick();
    let frames = client.take_frames();
    let events = frames_with_id(&frames, clientbound::GAME_EVENT);
    let changed: Vec<_> = events
        .iter()
        .filter(|frame| {
            frame.body.first() == Some(&GameEvent::IMMEDIATE_RESPAWN)
                && frame.body.get(1..5) == Some(&1.0f32.to_be_bytes())
        })
        .collect();
    assert_eq!(changed.len(), 1, "规则改动通知了一次客户端");
    assert!(
        frames_with_id(&frames, clientbound::RESPAWN).is_empty(),
        "改规则没有让人重生"
    );
}

/// 规则开着、客户端不发 PERFORM_RESPAWN：玩家保持死亡（官方客户端收到
/// `player_combat_kill` 才会自己发这个包，服务端不主动重生）。
/// 收到一次 PERFORM_RESPAWN 后正常重生；再发一次被忽略（血量 > 0）。
/// `keepInventory` 打开时物品栏、经验都原样留下。
///
/// With the rule on and no client PERFORM_RESPAWN, the player stays dead
/// (the official client sends that packet on `player_combat_kill`; the server
/// never respawns on its own). One PERFORM_RESPAWN respawns normally; a
/// second is ignored (health > 0). `keepInventory` keeps the inventory and XP.
#[test]
fn keep_inventory_and_immediate_respawn_wait_for_the_client_packet() {
    let mut server = Harness::new(2);
    rule(&mut server, gamerules::KEEP_INVENTORY, "true");
    rule(&mut server, gamerules::IMMEDIATE_RESPAWN, "true");
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    let _ = client.take_frames();
    {
        let region = server.region();
        let player = region.players.get_mut(&client.id).expect("玩家");
        player.game_mode = GameMode::Survival;
        player.experience.level = 5;
        player.inventory.slots[36] = ItemStack::new(items::STONE, 3);
    }
    server.request(&client, PlayRequest::unsigned_command("kill @s".to_owned()));
    server.tick();
    let dead_frames = client.take_frames();
    assert_eq!(
        frames_with_id(&dead_frames, clientbound::PLAYER_COMBAT_KILL).len(),
        1,
        "死亡界面包"
    );
    assert!(
        frames_with_id(&dead_frames, clientbound::RESPAWN).is_empty(),
        "规则开着也不能自己重生"
    );
    // 客户端不发就一直是死的：再多跑几刻也不会重生。
    for _ in 0..3 {
        server.tick();
        assert!(
            frames_with_id(&client.take_frames(), clientbound::RESPAWN).is_empty(),
            "没有 PERFORM_RESPAWN 就没有重生"
        );
    }
    let dead = &server.region().players[&client.id];
    assert!(dead.dead, "仍然死亡");
    assert!(dead.awaiting_respawn, "仍在等客户端的包");
    assert_eq!(dead.health.health, 0.0);

    let perform = || PlayRequest::ClientCommand {
        action: ClientCommandKind::PerformRespawn,
    };
    server.request(&client, perform());
    server.tick();
    let respawned = client.take_frames();
    assert_eq!(
        frames_with_id(&respawned, clientbound::RESPAWN).len(),
        1,
        "PERFORM_RESPAWN 触发一次重生"
    );
    {
        let region = server.region();
        let player = &region.players[&client.id];
        assert!(!player.dead, "已经重生");
        assert!(!player.awaiting_respawn);
        assert_eq!(player.health.health, 20.0);
        assert_eq!(player.experience.level, 5);
        assert_eq!(player.inventory.slots[36].item, items::STONE);
        assert_eq!(
            region
                .entities
                .iter_public()
                .filter(|public| matches!(
                    public.kind,
                    mc_bamboo_blocks::entity::KindPublic::Item { .. }
                ))
                .count(),
            0,
            "keepInventory 不掉落"
        );
    }
    // 已经重生后再发一次：官方 `handleClientCommand` 在血量 > 0 时直接忽略。
    server.request(&client, perform());
    server.tick();
    assert!(
        frames_with_id(&client.take_frames(), clientbound::RESPAWN).is_empty(),
        "血量大于 0 时 PERFORM_RESPAWN 被忽略"
    );
    assert!(!server.region().players[&client.id].dead, "还在存活状态");
}

fn survival_with_kept_inventory() -> (Harness, Client) {
    let mut server = Harness::new(2);
    rule(&mut server, gamerules::KEEP_INVENTORY, "true");
    let client = server.join_and_settle("Kitten");
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.permission_level = 4;
    player.game_mode = GameMode::Survival;
    (server, client)
}

#[test]
fn death_interrupts_the_last_bite_even_when_inventory_is_kept() {
    use mc_bamboo_core::Hand;
    let (mut server, client) = survival_with_kept_inventory();
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.health.food.food_level = 10;
    player.inventory.slots[36] = ItemStack::new(items::BREAD, 2);
    let eat = |sequence| PlayRequest::UseItem {
        hand: Hand::Main,
        sequence,
        yaw: 0.,
        pitch: 0.,
    };
    let completed = |frames: &[super::tests::Frame]| {
        frames
            .iter()
            .any(|f| f.id == clientbound::ENTITY_EVENT && f.body.len() == 5 && f.body[4] == 9)
    };
    server.request(&client, eat(1));
    for _ in 0..31 {
        server.tick();
    }
    assert_eq!(
        server.player(&client).use_item.as_ref().unwrap().remaining,
        1
    );
    client.take_frames();
    server.request(&client, PlayRequest::unsigned_command("kill @s"));
    server.tick();
    let player = server.player(&client);
    assert!(player.dead && player.awaiting_respawn);
    assert!(player.use_item.is_none());
    assert_eq!(player.inventory.slots[36].count, 2);
    assert_eq!(player.health.food.food_level, 10);
    assert!(!completed(&client.take_frames()));

    server.request(&client, eat(2));
    server.tick();
    assert!(server.player(&client).use_item.is_none());
    assert!(
        client
            .take_frames()
            .iter()
            .any(|f| f.id == clientbound::BLOCK_CHANGED_ACK && f.body == [2])
    );
    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    assert!(!server.player(&client).dead);
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .health
        .food
        .food_level = 10;
    server.request(&client, eat(3));
    for _ in 0..32 {
        server.tick();
    }
    assert_eq!(server.player(&client).inventory.slots[36].count, 1);
    assert_eq!(server.player(&client).health.food.food_level, 15);
    assert!(completed(&client.take_frames()));
}

#[test]
fn late_use_packets_do_not_spend_kept_items_on_the_death_screen() {
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_data::blocks;
    let (mut server, client) = survival_with_kept_inventory();
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.inventory.slots[36] = ItemStack::new(items::STONE, 2);
    let off = player.inventory.hand_slot(Hand::Off);
    player.inventory.slots[off] = ItemStack::new(items::EGG, 2);
    let ground = BlockPos::containing(player.position()).offset(1, -1, 0);
    server.request(&client, PlayRequest::unsigned_command("kill @s"));
    server.tick();
    assert!(server.player(&client).dead);
    client.take_frames();
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: ground,
            face: Direction::Up,
            cursor: (0.5, 1., 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Off,
            sequence: 2,
            yaw: 0.,
            pitch: 0.,
        },
    );
    server.tick();
    let player = server.player(&client);
    assert_eq!(
        (
            player.inventory.slots[36].count,
            player.inventory.slots[off].count
        ),
        (2, 2)
    );
    assert_eq!(
        server.region().chunks.block(ground.above()),
        Some(blocks::AIR)
    );
    let frames = client.take_frames();
    assert_eq!(frames_with_id(&frames, clientbound::BLOCK_UPDATE).len(), 2);
    assert!(
        frames
            .iter()
            .any(|f| f.id == clientbound::BLOCK_CHANGED_ACK && f.body == [2])
    );
}

#[test]
fn a_bow_release_queued_after_lethal_damage_does_not_fire() {
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_protocol::packet::play::PlayerActionKind;
    let (mut server, client) = survival_with_kept_inventory();
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.inventory.slots[36] = ItemStack::new(items::BOW, 1);
    player.inventory.slots[37] = ItemStack::new(items::ARROW, 5);
    server.request(
        &client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.,
            pitch: 0.,
        },
    );
    for _ in 0..20 {
        server.tick();
    }
    assert!(server.player(&client).weapon_use.is_some());
    // Both requests run before the next updateUsingItem tick.
    server.request(&client, PlayRequest::unsigned_command("kill @s"));
    server.request(
        &client,
        PlayRequest::PlayerAction {
            action: PlayerActionKind::ReleaseUseItem,
            pos: BlockPos::new(0, 0, 0),
            face: Direction::Down,
            sequence: 0,
        },
    );
    server.tick();
    let player = server.player(&client);
    assert!(player.dead);
    assert!(player.weapon_use.is_none());
    assert_eq!(player.inventory.slots[37].count, 5);
    assert_eq!(player.inventory.slots[36], ItemStack::new(items::BOW, 1));
}

#[test]
fn perform_respawn_sends_the_official_sequence_in_order() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    let _ = client.take_frames();
    {
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家")
            .game_mode = GameMode::Survival;
    }
    server.request(&client, PlayRequest::unsigned_command("kill @s".to_owned()));
    server.tick();
    let _ = client.take_frames();
    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    let ids = client.take_ids();
    let first = ids
        .iter()
        .position(|id| *id == clientbound::RESPAWN)
        .expect("重生包");
    let expected = [
        clientbound::RESPAWN,
        clientbound::PLAYER_POSITION,
        clientbound::SET_DEFAULT_SPAWN_POSITION,
        clientbound::CHANGE_DIFFICULTY,
        clientbound::SET_EXPERIENCE,
        clientbound::POST_EFFECTS,
        clientbound::INITIALIZE_BORDER,
        clientbound::SET_TIME,
        clientbound::SET_DEFAULT_SPAWN_POSITION,
        clientbound::GAME_EVENT,
        clientbound::TICKING_STATE,
        clientbound::TICKING_STEP,
        clientbound::ENTITY_EVENT,
        clientbound::COMMANDS,
        clientbound::SET_ENTITY_DATA,
        clientbound::SET_EQUIPMENT,
        clientbound::CONTAINER_SET_CONTENT,
        clientbound::SET_HELD_SLOT,
        clientbound::PLAYER_ABILITIES,
    ];
    assert_eq!(&ids[first..first + expected.len()], &expected);
    let region = server.region();
    let player = &region.players[&client.id];
    assert!(!player.dead);
    assert_eq!(player.health.health, 20.0);
    assert_eq!(
        region
            .player_grid
            .near(player.position().x, player.position().z, 1.0)
            .count(),
        1
    );
}

#[test]
fn vanishing_curse_items_are_removed_without_dropping() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    let _ = client.take_frames();
    {
        let player = server.region().players.get_mut(&client.id).expect("玩家");
        player.game_mode = GameMode::Survival;
        player.inventory.slots[36] = crate::player_death::vanishing_stack(items::DIAMOND_SWORD);
        player.inventory.slots[37] = ItemStack::new(items::STONE, 1);
    }
    server.request(&client, PlayRequest::unsigned_command("kill @s".to_owned()));
    server.tick();
    let region = server.region();
    let dropped: Vec<_> = region
        .entities
        .iter_public()
        .filter(|public| {
            matches!(
                public.kind,
                mc_bamboo_blocks::entity::KindPublic::Item { .. }
            )
        })
        .collect();
    assert_eq!(dropped.len(), 1, "只有没有诅咒的那件掉出来");
}

#[test]
fn peaceful_and_food_regeneration_follow_the_official_interval() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server.tick();
    server.world.master.global.state_mut().difficulty = crate::world_state::Difficulty::Peaceful;
    server.world.publish_global();
    {
        let player = server.region().players.get_mut(&client.id).expect("玩家");
        player.game_mode = GameMode::Survival;
        player.health.health = 10.0;
        player.health.food.food_level = 20;
        player.health.food.saturation = 5.0;
        player.health.food.exhaustion = 0.0;
    }
    // 官方 tickCount 每 20 刻回 1 血（tick 数从 1 开始，第 20 刻触发），
    // 满饥饿 + 饱和度每 10 刻再回 min(sat,6)/6。
    for _ in 0..10 {
        crate::player_hurt::tick(server.region());
    }
    let player = &server.region().players[&client.id];
    assert_eq!(player.health.food.tick_timer, 0, "第 10 刻触发回血后归零");
    assert!(player.health.health > 10.0, "饱和度回血生效");
}

#[test]
fn starvation_damages_a_hungry_player_after_eighty_ticks() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家")
        .permission_level = 4;
    server
        .world
        .master
        .global
        .set_difficulty(crate::world_state::Difficulty::Normal);
    server.world.publish_global();
    server.tick();
    {
        let player = server.region().players.get_mut(&client.id).expect("玩家");
        player.game_mode = GameMode::Survival;
        player.health.health = 20.0;
        player.health.food.food_level = 0;
        player.health.food.saturation = 0.0;
        player.health.food.exhaustion = 0.0;
        player.health.food.tick_timer = 79;
        // 官方 `ServerPlayer.tickRegeneration` 只在和平难度补饥饿；普通难度
        // 不补，foodLevel 会一直为 0 直到饿到掉血。
        player.health.damage_cooldown = 0;
    }
    crate::player_hurt::tick(server.region());
    let player = &server.region().players[&client.id];
    assert!(player.health.health < 20.0, "第 80 刻造成一点饥饿伤害");
    assert_eq!(player.health.food.tick_timer, 0);
}

/// 在岛 A 死、重生点在岛 B：掉落留在 A，玩家随重生点搬到 B。
#[test]
fn a_death_on_island_a_with_a_spawn_on_island_b_relocates_the_player() {
    with_stack(|| {
        let mut scene = set_up(21, Harness::new_islands(2, 0));
        let client = scene.clients[0].1.clone();
        let (here, there) = (scene.centers[0], scene.centers[1]);
        assert_ne!(
            scene.server.world.islands.island_of_chunk(here),
            scene.server.world.islands.island_of_chunk(there),
            "两个不同的岛"
        );
        {
            let region =
                super::island_split_tests::region_of_player(&mut scene.server.world, client.id);
            let player = region.players.get_mut(&client.id).expect("玩家");
            player.game_mode = GameMode::Survival;
            player.respawn = Some(crate::world_state::RespawnData::of(
                mc_bamboo_core::DimId::Overworld,
                BlockPos::new(there.x * 16 + 8, -59, there.z * 16 + 8),
                0.0,
                0.0,
            ));
            // `/spawnpoint` 设的强制点（两格能重生就直接落在上面）。
            player.respawn_forced = true;
            player.inventory.slots[36] = ItemStack::new(items::STONE, 1);
        }
        kill_self(&mut scene, &client);
        {
            let start = scene
                .server
                .world
                .islands
                .island_of_player(client.id)
                .expect("在岛上");
            let region = scene
                .server
                .world
                .islands
                .get_mut(start)
                .expect("岛")
                .region
                .players
                .get(&client.id)
                .expect("玩家");
            assert!(region.dead, "死亡界面等着重生");
            assert!(region.awaiting_respawn);
        }
        scene.server.request(
            &client,
            PlayRequest::ClientCommand {
                action: ClientCommandKind::PerformRespawn,
            },
        );
        for _ in 0..4 {
            scene.server.tick();
        }
        let world = &scene.server.world;
        let end = world
            .islands
            .island_of_player(client.id)
            .expect("重生后还在世界里");
        assert_eq!(
            Some(end),
            world.islands.island_of_chunk(there),
            "玩家搬到了重生点所在的岛"
        );
        let region = &world.islands.get(end).expect("岛").region;
        let player = &region.players[&client.id];
        assert!(!player.dead);
        assert!(
            (player.position().x - f64::from(there.x * 16 + 8) - 0.5).abs() < 0.001,
            "落在重生点中心"
        );
        // 掉落物留在死时所在的岛。
        let start = world.islands.island_of_chunk(here).expect("岛 A");
        let drops = world
            .islands
            .get(start)
            .expect("岛 A")
            .region
            .entities
            .iter_public()
            .any(|public| {
                matches!(
                    public.kind,
                    mc_bamboo_blocks::entity::KindPublic::Item { .. }
                )
            });
        assert!(drops, "掉落物留在岛 A");
        scene.server.world.assert_island_invariants();
    });
}

/// 击杀归属：先被牛打一下，再 `/kill`，死亡消息走 `.player` 两个参数；
/// 归属过期后退回单参数。逐字节对拍在 `mob-oracle` 的
/// `player_death_credit_*` 场景，这里核对运行时状态。
#[test]
fn kill_credit_expires_after_one_hundred_ticks() {
    let mut server = Harness::new(2);
    let client = server.join_and_settle("Kitten");
    {
        let player = server.region().players.get_mut(&client.id).expect("玩家");
        player.permission_level = 4;
        player.game_mode = GameMode::Survival;
    }
    server.tick();
    let _ = client.take_frames();

    // 用正式受伤链路打 1 点（非玩家生物作造成者）。
    let cow = server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::Entity::cow(
            mc_bamboo_core::Vec3::new(2.5, 64.0, 0.5),
        ));
    let mut source = mc_bamboo_blocks::entity::mob::DamageSource::environment(
        mc_bamboo_blocks::entity::mob::DamageKind::MobAttack,
    );
    source.attacker = Some(cow);
    source.direct = Some(cow);
    source.position = Some(mc_bamboo_core::Vec3::new(2.5, 64.0, 0.5));
    let mut random = Some(server.region().players[&client.id].random);
    crate::player_hurt::hurt_player(server.region(), client.id, source, 1.0, &mut random);
    assert!(server.region().players[&client.id].hurt_by_mob.is_some());
    assert_eq!(server.region().players[&client.id].combat_entries.len(), 1);

    // 101 刻后 `lastHurtByMob` 过期；战斗中 `CombatTracker` 的空闲阈值
    // 是 300 刻（`in_combat` 为真），所以一起跑到 302 刻。
    for _ in 0..302 {
        crate::player_hurt::tick(server.region());
    }
    assert!(server.region().players[&client.id].hurt_by_mob.is_none());
    assert!(
        server.region().players[&client.id]
            .combat_entries
            .is_empty()
    );
}

/// `FALL_VARIANTS`：`fallDistance > 5` 且没有击杀归属时走
/// `death.fell.accident.generic`，否则退回 `death.attack.fall`。
#[test]
fn fall_death_message_follows_the_fall_variants_branch() {
    use mc_bamboo_protocol::text::Component;
    let victim = Component::text("Kitten");
    let uuid = [0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0];
    let fall = |distance| crate::player_death::CombatEntry {
        kind: mc_bamboo_blocks::entity::mob::DamageKind::Fall,
        attacker_id: None,
        attacker: None,
        weapon: None,
        damage: 100.0,
        fall_distance: distance,
        fall_location: None,
    };
    let name = crate::player_death::victim_component("Kitten", uuid);
    let long = crate::player_death::death_message(&[fall(8.0)], &name, None, None);
    assert!(format!("{long:?}").contains("death.fell.accident.generic"));
    let short = crate::player_death::death_message(&[fall(2.0)], &name, None, None);
    assert!(format!("{short:?}").contains("death.attack.fall"));
    let _ = victim;
}
