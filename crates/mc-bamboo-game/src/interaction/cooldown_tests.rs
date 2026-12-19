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
