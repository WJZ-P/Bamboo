//! Right-clicks must respect the same cooldown groups and durations sent to the client.
use super::*;
use mc_bamboo_protocol::packet::play::Cooldown;

fn equip(server: &mut Harness, client: &Client, hand: Hand, stack: ItemStack) {
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.game_mode = GameMode::Survival;
    let slot = player.inventory.hand_slot(hand);
    player.inventory.slots[slot] = stack;
}

fn use_item(server: &mut Harness, client: &Client, hand: Hand, sequence: i32) {
    server.request(
        client,
        PlayRequest::UseItem {
            hand,
            sequence,
            yaw: 45.0,
            pitch: -30.0,
        },
    );
}

fn custom(item: i32, group: &str) -> ItemStack {
    let mut stack = ItemStack::new(item, 3);
    let mut value = Vec::new();
    ComponentValue::UseCooldown {
        seconds: 0.25,
        cooldown_group: Some(group.to_owned()),
    }
    .write(&mut value);
    stack.added.push((kinds::USE_COOLDOWN, value));
    stack
}

fn timer(group: &str, duration: i32) -> Frame {
    frame_of(&Cooldown {
        group: group.into(),
        duration,
    })
}

#[test]
fn use_on_waits_for_a_shared_cooldown_and_still_corrects_the_predicted_blocks() {
    let (mut server, client) = settled();
    let group = "test:build";
    equip(&mut server, &client, Hand::Main, custom(items::EGG, group));
    equip(&mut server, &client, Hand::Off, custom(items::STONE, group));
    use_item(&mut server, &client, Hand::Main, 1);
    server.request(&client, use_item_on(Hand::Off, GROUND, Direction::Up, 2));
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    assert_eq!(server.player(&client).inventory.held(Hand::Off).count, 3);
    assert_eq!(
        block_frames(&client),
        [
            update(GROUND, blocks::GRASS_BLOCK),
            update(ABOVE, blocks::AIR),
            ack(2)
        ]
    );
    for _ in 0..4 {
        server.tick();
    }
    server.request(&client, use_item_on(Hand::Off, GROUND, Direction::Up, 3));
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::STONE));
    assert_eq!(server.player(&client).inventory.held(Hand::Off).count, 2);
}

#[test]
fn a_cooling_carrot_can_neither_be_planted_nor_start_the_eating_fallback() {
    for soil in [blocks::STONE, blocks::FARMLAND] {
        let (mut server, client) = settled();
        set_block(&mut server, GROUND, soil);
        equip(
            &mut server,
            &client,
            Hand::Main,
            ItemStack::new(items::CARROT, 2),
        );
        let player = player_mut(&mut server, &client);
        player.health.food.food_level = 15;
        player.cooldowns.add(items::CARROT, None, 1);
        click_top(&server, &client, GROUND, 1);
        server.tick();
        assert!(server.player(&client).use_item.is_none());
        assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
        assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 2);

        click_top(&server, &client, GROUND, 2);
        server.tick();
        if soil == blocks::FARMLAND {
            assert_eq!(block_at(&mut server, ABOVE), Some(blocks::CARROTS));
            assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 1);
        } else {
            assert!(server.player(&client).use_item.is_some());
        }
    }
}

#[test]
fn a_cooling_stack_still_operates_buttons_and_chests_but_cannot_sneak_place() {
    use mc_bamboo_blocks::state::{ATTACH_FACE, AttachFace, POWERED};
    let (mut server, client) = settled();
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::STONE, 3),
    );
    player_mut(&mut server, &client)
        .cooldowns
        .add(items::STONE, None, 3);
    let button = BlockState(blocks::STONE_BUTTON).with(ATTACH_FACE, AttachFace::Floor);
    set_block(&mut server, ABOVE, button.0);
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    assert!(state_at(&mut server, ABOVE).get(POWERED));

    set_block(&mut server, ABOVE, blocks::CHEST);
    press_shift(&mut server, &client);
    click_top(&server, &client, ABOVE, 2);
    server.tick();
    assert_eq!(block_at(&mut server, TWO_ABOVE), Some(blocks::AIR));
    assert!(frames_with_id(&client.take_frames(), clientbound::OPEN_SCREEN).is_empty());
    player_mut(&mut server, &client).sync.shift_key_down = false;
    click_top(&server, &client, ABOVE, 3);
    server.tick();
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::OPEN_SCREEN).len(),
        1
    );
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 3);
}

#[test]
fn a_cooling_powder_snow_bucket_can_fill_a_cauldron_but_not_place_snow() {
    use mc_bamboo_blocks::state::LEVEL_CAULDRON;
    let (mut server, client) = settled();
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::POWDER_SNOW_BUCKET, 1),
    );
    player_mut(&mut server, &client)
        .cooldowns
        .add(items::POWDER_SNOW_BUCKET, None, 2);
    click_top(&server, &client, GROUND, 1);
    server.tick();
    assert_eq!(block_at(&mut server, ABOVE), Some(blocks::AIR));
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main).item,
        items::POWDER_SNOW_BUCKET
    );
    set_block(&mut server, ABOVE, blocks::CAULDRON);
    click_top(&server, &client, ABOVE, 2);
    server.tick();
    assert_eq!(
        state_at(&mut server, ABOVE),
        BlockState(blocks::POWDER_SNOW_CAULDRON).with(LEVEL_CAULDRON, 3)
    );
    assert_eq!(
        server.player(&client).inventory.held(Hand::Main).item,
        items::BUCKET
    );
}

#[test]
fn a_gliding_players_rocket_passes_to_the_chest_without_launching() {
    let (mut server, client) = settled();
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::FIREWORK_ROCKET, 3),
    );
    set_block(&mut server, ABOVE, blocks::CHEST);
    player_mut(&mut server, &client).sync.set_fall_flying(true);
    click_top(&server, &client, ABOVE, 1);
    server.tick();
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::OPEN_SCREEN).len(),
        1
    );
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 3);
}

#[test]
fn wind_charge_sends_one_start_and_one_end_even_when_clicked_twice() {
    let (mut server, client) = settled();
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::WIND_CHARGE, 3),
    );
    use_item(&mut server, &client, Hand::Main, 1);
    use_item(&mut server, &client, Hand::Main, 2);
    server.tick();
    let frames = client.take_frames();
    assert_eq!(
        frames_with_id(&frames, clientbound::COOLDOWN),
        [&timer("minecraft:wind_charge", 10)]
    );
    assert!(frames.contains(&ack(2)));
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 2);
    for _ in 0..9 {
        server.tick();
    }
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::COOLDOWN),
        [&timer("minecraft:wind_charge", 0)]
    );
}

#[test]
fn thrown_items_share_their_cooldown_across_hands_but_plain_snowballs_still_repeat() {
    let (mut server, client) = settled();
    let group = "test:throw";
    equip(&mut server, &client, Hand::Main, custom(items::EGG, group));
    equip(
        &mut server,
        &client,
        Hand::Off,
        custom(items::SNOWBALL, group),
    );
    use_item(&mut server, &client, Hand::Main, 1);
    use_item(&mut server, &client, Hand::Off, 2);
    server.tick();
    let player = server.player(&client);
    assert_eq!(player.inventory.held(Hand::Main).count, 2);
    assert_eq!(player.inventory.held(Hand::Off).count, 3);
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::COOLDOWN),
        [&timer(group, 5)]
    );
    for _ in 0..4 {
        server.tick();
    }
    use_item(&mut server, &client, Hand::Off, 3);
    server.tick();
    assert_eq!(server.player(&client).inventory.held(Hand::Off).count, 2);
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::SNOWBALL, 3),
    );
    use_item(&mut server, &client, Hand::Main, 4);
    use_item(&mut server, &client, Hand::Main, 5);
    server.tick();
    assert_eq!(server.player(&client).inventory.held(Hand::Main).count, 1);
}

#[test]
fn chorus_fruit_waits_for_the_eating_cooldown_before_starting_again() {
    let (mut server, client) = settled();
    equip(
        &mut server,
        &client,
        Hand::Main,
        ItemStack::new(items::CHORUS_FRUIT, 2),
    );
    use_item(&mut server, &client, Hand::Main, 1);
    for _ in 0..32 {
        server.tick();
    }
    let player = server.player(&client);
    assert!(player.use_item.is_none());
    assert_eq!(player.inventory.held(Hand::Main).count, 1);
    assert_eq!(player.cooldowns.remaining(items::CHORUS_FRUIT, None), 19);
    assert_eq!(
        frames_with_id(&client.take_frames(), clientbound::COOLDOWN),
        [&timer("minecraft:chorus_fruit", 20)]
    );
    use_item(&mut server, &client, Hand::Main, 2);
    server.tick();
    assert!(client.take_frames().contains(&ack(2)));
    assert!(server.player(&client).use_item.is_none());
    for _ in 0..18 {
        server.tick();
    }
    use_item(&mut server, &client, Hand::Main, 3);
    server.tick();
    assert_eq!(
        server.player(&client).use_item.as_ref().unwrap().item,
        items::CHORUS_FRUIT
    );
}
