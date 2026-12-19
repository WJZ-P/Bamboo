//! 真实 `World` 里，实体逻辑能看见本岛玩家：牛看向 / 走向拿小麦的人，
//! 经验球朝附近玩家加速。这里不用 `testing.rs` 的假世界。
//!
//! In a real `World`, entity logic sees the island's players: a cow looks at
//! and walks to a wheat-holding player, and an experience orb accelerates
//! toward a nearby player. No fake world from `testing.rs` is used.

use mc_bamboo_blocks::entity::{Entity, EntityKind, mob::goals::Goal};
use mc_bamboo_core::{ChunkPos, Hand, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::item::ItemStack;

use super::tests::{Harness, SPAWN_Y};

/// 已加载模式里实体只在「半径 2 的邻居都已交付」的区块上 tick；
/// 无限超平坦模式下 `ensure_loaded` 直接返回。两种模式都让场景可 tick。
///
/// In loaded mode entities tick only when the radius-2 neighbourhood of
/// their chunk has been delivered; `ensure_loaded` is a no-op in infinite
/// flat mode. Both modes therefore get a tickable scene.
fn ensure_ticking(server: &mut Harness) {
    let positions: Vec<ChunkPos> = (-2..=2)
        .flat_map(|x| (-2..=2).map(move |z| ChunkPos::new(x, z)))
        .collect();
    server.ensure_loaded(&positions);
}

/// 直接跑实体阶段，不牵扯区块发送和进服包序。
fn entity_tick(server: &mut Harness) {
    crate::drops::pickup_nearby(server.region());
    let (mut level, ticks) = server.region().block_level();
    let _ = mc_bamboo_blocks::run_entity_tick(&mut level, ticks);
}

/// 把一名玩家搬到指定位置，手里放指定物品。
fn place_player(server: &mut Harness, id: crate::inbound::PlayerId, position: Vec3, held: i32) {
    let region = server.region();
    let slot = {
        let player = region.players.get(&id).expect("玩家已进服");
        player.inventory.hand_slot(Hand::Main)
    };
    let player = region.players.get_mut(&id).expect("玩家已进服");
    player.set_position(&mut region.player_grid, position);
    player.inventory.slots[slot] = if held == 0 {
        ItemStack::empty()
    } else {
        ItemStack::new(held, 1)
    };
}

/// 只留下一个目标，排除牛的随机游走，让断言只反映「有没有看见玩家」。
fn keep_goal(server: &mut Harness, cow: i32, goal: Goal) {
    use mc_bamboo_blocks::entity::mob::goals::WrappedGoal;
    server
        .region()
        .entities
        .with_mut(cow, |entity| {
            let mob = entity.kind.mob_mut().expect("牛是生物");
            mob.goals.goals = vec![WrappedGoal {
                priority: 0,
                running: false,
                goal,
            }];
        })
        .expect("牛还在表里");
}

fn cow_goal(server: &mut Harness, cow: i32) -> Goal {
    let entity = server.region().entities.get(cow).expect("牛还在表里");
    entity.kind.mob().expect("牛是生物").goals.goals[0]
        .goal
        .clone()
}

#[test]
fn a_wheat_holding_player_makes_a_cow_look_and_walk_over() {
    let mut server = Harness::new(2);
    let client = server.join("Farmer");
    server.tick(); // 处理进服
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, items::WHEAT);

    let cow = server.spawn_entity(Entity::cow(Vec3::new(8.5, SPAWN_Y, 8.5)));
    keep_goal(
        &mut server,
        cow,
        Goal::Tempt {
            speed: 1.25,
            steering_item: false,
            player: None,
            calm_down: 0,
            scare: None,
        },
    );
    for _ in 0..30 {
        entity_tick(&mut server);
    }
    let goal = cow_goal(&mut server, cow);
    assert!(
        matches!(goal, Goal::Tempt { player: Some(uid), .. } if uid == client.id.0),
        "拿小麦的玩家应该成为牛的诱惑目标：{goal:?}"
    );
    let entity = server.region().entities.get(cow).expect("牛还在表里");
    let mob = entity.kind.mob().expect("牛是生物");
    assert!(
        entity.position.x > 8.6,
        "牛应该朝玩家走过去，实际 x = {}",
        entity.position.x
    );
    assert!(mob.y_head_rot != 0.0, "牛应该转头看着玩家");
}

#[test]
fn an_empty_handed_player_does_not_tempt_a_cow() {
    let mut server = Harness::new(2);
    let client = server.join("Farmer");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let cow = server.spawn_entity(Entity::cow(Vec3::new(8.5, SPAWN_Y, 8.5)));
    keep_goal(
        &mut server,
        cow,
        Goal::Tempt {
            speed: 1.25,
            steering_item: false,
            player: None,
            calm_down: 0,
            scare: None,
        },
    );
    for _ in 0..30 {
        entity_tick(&mut server);
    }
    let goal = cow_goal(&mut server, cow);
    assert!(
        matches!(goal, Goal::Tempt { player: None, .. }),
        "空手不该引诱牛：{goal:?}"
    );
    let entity = server.region().entities.get(cow).expect("牛还在表里");
    assert!(
        entity.position.x <= 8.6,
        "牛没有理由朝玩家走：x = {}",
        entity.position.x
    );
}

#[test]
fn a_cow_looks_at_a_nearby_player() {
    let mut server = Harness::new(2);
    let client = server.join("Watcher");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(11.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let cow = server.spawn_entity(Entity::cow(Vec3::new(8.5, SPAWN_Y, 8.5)));
    keep_goal(
        &mut server,
        cow,
        Goal::LookAtPlayer {
            look_distance: 6.0,
            probability: 1.0,
            look_at: None,
            look_time: 0,
        },
    );
    for _ in 0..4 {
        entity_tick(&mut server);
    }
    let goal = cow_goal(&mut server, cow);
    assert!(
        matches!(goal, Goal::LookAtPlayer { look_at: Some(uid), .. } if uid == client.id.0),
        "附近的玩家应该成为注视目标：{goal:?}"
    );
}

#[test]
fn an_experience_orb_accelerates_toward_a_nearby_player() {
    let mut server = Harness::new(2);
    let client = server.join("Collector");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let orb = server.spawn_entity(Entity::experience_orb(
        Vec3::new(8.5, SPAWN_Y + 1.0, 8.5),
        7,
    ));
    entity_tick(&mut server);
    let entity = server.region().entities.get(orb).expect("经验球还在表里");
    let EntityKind::ExperienceOrb(state) = &entity.kind else {
        panic!("实体种类应该是经验球");
    };
    assert_eq!(state.following, Some(client.id.0), "经验球应该跟随这名玩家");
    assert!(
        entity.delta.x > 0.0,
        "经验球应该朝 +x 的玩家加速，实际 delta.x = {}",
        entity.delta.x
    );
}

/// 并行驱动的算阶段用另一份只读视图，也必须带上同一份玩家名单。
#[test]
fn the_parallel_compute_phase_sees_the_same_players() {
    let mut server = Harness::new(2);
    let client = server.join("Collector");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let orb = server.spawn_entity(Entity::experience_orb(
        Vec3::new(8.5, SPAWN_Y + 1.0, 8.5),
        7,
    ));
    crate::interaction::parallel_entity_ticks(1, server.region(), None);
    let entity = server.region().entities.get(orb).expect("经验球还在表里");
    let EntityKind::ExperienceOrb(state) = &entity.kind else {
        panic!("实体种类应该是经验球");
    };
    assert_eq!(state.following, Some(client.id.0), "并行算阶段也要看见玩家");
    assert!(entity.delta.x > 0.0, "并行算阶段也要朝玩家加速");
}

#[test]
fn a_spectator_does_not_attract_an_experience_orb() {
    use mc_bamboo_protocol::packet::play::GameMode;

    let mut server = Harness::new(2);
    let client = server.join("Ghost");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家已进服")
        .game_mode = GameMode::Spectator;

    let orb = server.spawn_entity(Entity::experience_orb(
        Vec3::new(8.5, SPAWN_Y + 1.0, 8.5),
        7,
    ));
    entity_tick(&mut server);
    let entity = server.region().entities.get(orb).expect("经验球还在表里");
    let EntityKind::ExperienceOrb(state) = &entity.kind else {
        panic!("实体种类应该是经验球");
    };
    assert_eq!(state.following, None, "旁观者不该被跟随");
}

#[test]
fn pickup_sees_an_orb_enter_reach_during_entity_movement() {
    for threads in [0, 2] {
        let mut server = Harness::new(2);
        let client = server.join("Collector");
        server.tick();
        ensure_ticking(&mut server);
        let at = Vec3::new(12.5, SPAWN_Y, 8.5);
        place_player(&mut server, client.id, at, 0);
        let orb = server.spawn_entity(Entity::experience_orb(
            Vec3::new(10.8, SPAWN_Y + 1.0, 8.5),
            7,
        ));
        server.region().entities.with_mut(orb, |orb| {
            orb.delta = Vec3::new(0.4, 0.0, 0.0);
        });
        crate::interaction::run_entity_ticks(threads, server.region(), None);
        assert_eq!(server.player(&client).experience.total, 7);
        assert!(server.region().entities.get(orb).is_none());
    }
}

#[test]
fn death_screen_leaves_drops_and_experience_for_the_respawned_player() {
    use mc_bamboo_protocol::packet::play::{ClientCommandKind, GameMode, PlayRequest};

    let mut server = Harness::new(2);
    let client = server.join_and_settle("Fisher");
    ensure_ticking(&mut server);
    let p = server.region().players.get_mut(&client.id).unwrap();
    p.game_mode = GameMode::Survival;
    p.permission_level = 4;
    p.is_op = true;
    p.health.invulnerable_time = 0;
    server.request(&client, PlayRequest::unsigned_command("kill Fisher"));
    server.tick();
    assert!(server.player(&client).dead);

    let at = server.player(&client).position();
    let fish = server.spawn_entity(Entity::ground_item_with_delta(
        at,
        ItemStack::new(items::COD, 2),
        Vec3::default(),
    ));
    let orb = server.spawn_entity(Entity::experience_orb(at, 7));
    // Pair both before the pickup pass so a spurious pickup packet is observable too.
    crate::entity_tracking::sync(server.region());
    server.region().links.flush();
    let added = client.take_frames();
    for uid in [fish, orb] {
        assert!(frame_index(&added, ADD_ENTITY, uid).is_some());
    }
    server.tick();
    let player = server.player(&client);
    assert!(player.dead);
    assert_eq!(
        (
            player.inventory.held(Hand::Main).count,
            player.experience.total,
            player.take_xp_delay
        ),
        (0, 0, 0)
    );
    let frames = client.take_frames();
    for uid in [fish, orb] {
        assert!(server.region().entities.get(uid).is_some());
        assert!(frame_index(&frames, TAKE_ITEM_ENTITY, uid).is_none());
    }

    server.request(
        &client,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    server.tick();
    assert!(!server.player(&client).dead);
    // A respawn may choose another position in the spawn radius. Return to the drops.
    crate::player_move::place_player(server.region(), client.id, at);
    server.tick();
    let player = server.player(&client);
    assert_eq!(
        player.inventory.held(Hand::Main),
        &ItemStack::new(items::COD, 2)
    );
    assert_eq!(player.experience.total, 7);
    for uid in [fish, orb] {
        assert!(server.region().entities.get(uid).is_none());
    }
}

#[test]
fn a_dead_player_does_not_take_the_living_neighbors_drops() {
    for threads in [0, 2] {
        let mut server = Harness::new(2);
        let fallen = server.join_and_settle("Fallen");
        let neighbor = server.join_and_settle("Neighbor");
        ensure_ticking(&mut server);
        let at = Vec3::new(12.5, SPAWN_Y, 8.5);
        place_player(&mut server, fallen.id, at, 0);
        place_player(&mut server, neighbor.id, at, 0);
        let p = server.region().players.get_mut(&fallen.id).unwrap();
        p.health.health = 0.0;
        let seed = p.random.state();
        let fish = server.spawn_entity(Entity::ground_item_with_delta(
            at,
            ItemStack::new(items::COD, 2),
            Vec3::default(),
        ));
        let orb = server.spawn_entity(Entity::experience_orb(at, 7));
        crate::entity_tracking::sync(server.region());
        crate::interaction::run_entity_ticks(threads, server.region(), None);
        let player = server.player(&neighbor);
        assert_eq!(
            player.inventory.held(Hand::Main),
            &ItemStack::new(items::COD, 2)
        );
        assert_eq!(player.experience.total, 7);
        assert_eq!(server.player(&fallen).random.state(), seed);
        server.region().links.flush();
        let frames = neighbor.take_frames();
        for (uid, count) in [(fish, 2), (orb, 1)] {
            let taken = frame_index(&frames, TAKE_ITEM_ENTITY, uid).unwrap();
            assert_eq!(take_fields(&frames[taken]), (uid, neighbor.id.0, count));
        }
    }
}

#[test]
fn an_orb_on_the_player_grants_experience_and_disappears() {
    let mut server = Harness::new(2);
    let client = server.join("Collector");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let orb = server.spawn_entity(Entity::experience_orb(at, 7));
    // 先走一次第 6 阶段，让客户端认识这颗球；捡起包只发给配对过的玩家。
    // Run phase 6 first so the client knows the orb; pickups reach paired players only.
    crate::entity_tracking::sync(server.region());
    crate::drops::pickup_nearby(server.region());
    let player = server.player(&client);
    assert_eq!(player.experience.level, 1);
    assert_eq!(player.experience.total, 7);
    assert_eq!(player.take_xp_delay, 2);
    assert!(
        server.region().entities.get(orb).is_none(),
        "count 归零的球当场离表"
    );
    server.region().links.flush();
    let frames = client.take_frames();
    let added = frame_index(&frames, ADD_ENTITY, orb).expect("配对时发 add_entity");
    let taken = frame_index(&frames, TAKE_ITEM_ENTITY, orb).expect("拾取要发捡起包");
    assert!(added < taken, "捡起包在 add_entity 之后");
    assert_eq!(take_fields(&frames[taken]), (orb, client.id.0, 1));
}

/// 官方 `ChunkMap.addEntity` 当场配对，所以客户端收到的捡起包总是跟在 `add_entity` 后面。
/// 这里配对在第 6 阶段：同一刻生成（或从别的维度到达）、配对之前就被捡走的球，谁都没收到过
/// `add_entity`，捡起包也就一个都不发（`LivingEntity.take` 只发给 `seenBy`，捡起者本人不例外）。
/// 经验照加，球照样消失，之后的同步也不会再把它介绍给客户端。
///
/// Vanilla `ChunkMap.addEntity` pairs on the spot, so a client's pickup packet
/// always follows its `add_entity`. Here pairing runs in phase 6: an orb
/// spawned (or arrived from another dimension) and taken before pairing never
/// reached anybody with `add_entity`, so no pickup packet goes out either
/// (`LivingEntity.take` sends to `seenBy` only, the taker included). The
/// experience is still granted, the orb still goes, and later syncs never
/// introduce it.
#[test]
fn an_orb_taken_before_pairing_sends_no_pickup_for_an_unknown_entity() {
    let mut server = Harness::new(2);
    let client = server.join("Collector");
    server.tick();
    ensure_ticking(&mut server);
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);
    // 先证明玩家看得见这一带：同一区块、跟随范围（8 格）以外的一颗球在第 6 阶段配对。
    // First prove the player sees the area: an orb in the same chunk, beyond the
    // 8-block follow range, pairs in phase 6.
    let paired = server.spawn_entity(Entity::experience_orb(Vec3::new(2.5, SPAWN_Y, 2.5), 1));
    crate::entity_tracking::sync(server.region());
    server.region().links.flush();
    let frames = client.take_frames();
    assert!(
        frame_index(&frames, ADD_ENTITY, paired).is_some(),
        "看得见的球在第 6 阶段配对"
    );

    let orb = server.spawn_entity(Entity::experience_orb(at, 7));
    crate::drops::pickup_nearby(server.region());
    assert_eq!(server.player(&client).experience.total, 7, "经验照加");
    assert!(
        server.region().entities.get(orb).is_none(),
        "捡走的球当场离表"
    );
    // 走完这一刻：球被删掉，第 6 阶段不再配对它。
    // Finish the tick: the orb is dropped and phase 6 never pairs it.
    server.tick();
    server.region().links.flush();
    let frames = client.take_frames();
    assert_eq!(
        frame_index(&frames, TAKE_ITEM_ENTITY, orb),
        None,
        "客户端不认识的球不发捡起包"
    );
    assert_eq!(
        frame_index(&frames, ADD_ENTITY, orb),
        None,
        "已经捡走的球不再介绍给客户端"
    );
    assert_eq!(server.player(&client).experience.total, 7);
}

const ADD_ENTITY: i32 = mc_bamboo_data::packets::play::clientbound::ADD_ENTITY;
const TAKE_ITEM_ENTITY: i32 = mc_bamboo_data::packets::play::clientbound::TAKE_ITEM_ENTITY;

/// 第一个编号为 `entity` 的 `packet` 帧的下标。两种包的第一个 varint 都是实体编号。
///
/// Index of the first `packet` frame naming `entity`; both packets start with the entity id.
fn frame_index(frames: &[super::tests::Frame], packet: i32, entity: i32) -> Option<usize> {
    frames.iter().position(|frame| {
        frame.id == packet
            && mc_bamboo_protocol::codec::Reader::new(&frame.body)
                .varint()
                .ok()
                == Some(entity)
    })
}

/// `take_item_entity` 的三个 varint：物品实体、捡起者、数量。
fn take_fields(frame: &super::tests::Frame) -> (i32, i32, i32) {
    let mut reader = mc_bamboo_protocol::codec::Reader::new(&frame.body);
    let mut next = || reader.varint().expect("三个 varint");
    (next(), next(), next())
}

#[test]
fn the_pickup_cooldown_blocks_a_second_orb_until_it_expires() {
    let mut server = Harness::new(2);
    let client = server.join("Collector");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);

    let first = server.spawn_entity(Entity::experience_orb(at, 7));
    crate::drops::pickup_nearby(server.region());
    assert!(
        server.region().entities.get(first).is_none(),
        "捡走的球当场离表"
    );
    let _ = client.take_frames();

    let second = server.spawn_entity(Entity::experience_orb(at, 3));
    crate::drops::pickup_nearby(server.region());
    assert_eq!(
        server.player(&client).experience.total,
        7,
        "冷却中不该加经验"
    );
    assert!(!server.region().entities.get(second).unwrap().removed);
    crate::drops::pickup_nearby(server.region());
    assert_eq!(
        server.player(&client).experience.total,
        10,
        "第二刻冷却归零"
    );
    assert!(
        server.region().entities.get(second).is_none(),
        "捡走的球当场离表"
    );
}

#[test]
fn a_damaged_mending_item_uses_the_orb_before_experience() {
    use mc_bamboo_data::{items, registries::data_component_type as kinds};
    use mc_bamboo_loot::enchantment_id;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    let mut server = Harness::new(2);
    let client = server.join("Mender");
    server.tick();
    ensure_ticking(&mut server);
    let _ = client.take_frames();
    let at = Vec3::new(12.5, SPAWN_Y, 8.5);
    place_player(&mut server, client.id, at, 0);
    {
        let region = server.region();
        let player = region.players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        let mut patch = ComponentPatch::new();
        patch.put(kinds::DAMAGE, PatchEntry::Set(ComponentValue::Damage(100)));
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(
                enchantment_id("minecraft:mending").unwrap(),
                1,
            )])),
        );
        let (added, removed) = patch.to_opaque();
        player.inventory.slots[slot] = ItemStack {
            item: items::DIAMOND_SWORD,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        };
    }

    let orb = server.spawn_entity(Entity::experience_orb(at, 7));
    crate::drops::pickup_nearby(server.region());
    assert_eq!(server.player(&client).experience.total, 0, "经验全用来修补");
    assert!(
        server.region().entities.get(orb).is_none(),
        "捡走的球当场离表"
    );
    let player = server.player(&client);
    let slot = player.inventory.hand_slot(Hand::Main);
    let patch = player.inventory.slots[slot].patch();
    match patch.get(kinds::DAMAGE) {
        Some(ComponentValue::Damage(value)) => assert_eq!(*value, 86, "7 点经验 ×2 修 14 点"),
        other => panic!("修补后 damage 组件不对：{other:?}"),
    }
}
