use std::sync::mpsc::{Receiver, channel};

use super::*;
use crate::{
    admin::{AdminMessage, NameAndId, Note, Noted, NotedArea},
    command::test_support::Scene,
    management::{
        roster::{Change, Changed, List, Refusal, Rosters, Subject},
        tests::{kicked_with, scene},
    },
};
use mc_bamboo_data::packets::play::clientbound;

/// 世界线程收到请求以后做的事。 / What the world thread does with a request.
fn run(scene: &mut Scene, message: Inbound) {
    for (_, sink) in &scene.players {
        sink.take_frames();
    }
    let Inbound::Panel(ask) = message else {
        panic!("这里只有界面的请求");
    };
    match ask.0 {
        Kind::Work(_, work) => work(
            &mut scene.global,
            &mut CommandWorld::single(&mut scene.region),
        ),
        Kind::Look(reply) => reply(View::of(&scene.global)),
        Kind::Rules(reply) => reply(rule_values(&scene.global)),
        Kind::Save(_) | Kind::Carried(..) => unreachable!("要真的世界"),
    }
    scene.region.links.flush();
    scene.received = scene
        .players
        .iter()
        .map(|(_, sink)| sink.take_frames())
        .collect();
}

fn asked<T: Send + 'static>(
    scene: &mut Scene,
    ask: impl FnOnce(Box<dyn FnOnce(T) + Send>) -> Inbound,
) -> T {
    let (send, answer) = channel();
    let message = ask(Box::new(move |value| send.send(value).unwrap()));
    run(scene, message);
    answer.recv().unwrap()
}

fn roster(scene: &mut Scene, change: Change) -> Result<(Rosters, Option<Changed>), Refusal> {
    asked(scene, |reply| rosters(Some(change), reply))
}

fn act(scene: &mut Scene, to: &[usize], action: PlayerAction) -> Outcome {
    let to = to.iter().map(|&index| uuid(scene, index)).collect();
    asked(scene, |reply| player_action(to, action, reply))
}

fn world(scene: &mut Scene, change: WorldChange) -> WorldChanged {
    asked(scene, |reply| change_world(change, reply))
}

fn uuid(scene: &Scene, index: usize) -> Uuid {
    scene.region.players[&scene.id(index)].uuid
}

fn written(scene: &mut Scene) -> Receiver<AdminMessage> {
    let (send, messages) = channel();
    scene.global.admin_messages = Some(send);
    messages
}

fn noted(scene: &mut Scene) -> Receiver<Note> {
    let (send, notes) = channel();
    scene.global.notes = Some(Box::new(move |note| send.send(note).unwrap()));
    notes
}

fn add(list: List, who: Subject) -> Change {
    Change::Add {
        list,
        who,
        reason: None,
        until_ms: None,
    }
}

fn named(name: &str, proxied: bool) -> Subject {
    Subject::Name {
        name: name.into(),
        proxied,
    }
}

/// 四份名单一次看全；加、删各走一遍，存盘标记和踢人都跟上，真改了才说改了。
///
/// One view of all four lists; adding and removing marks the file and kicks, and only real changes
/// are reported.
#[test]
fn the_players_page_changes_one_entry_and_gets_every_list_back() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let steve = uuid(&scene, 1);

    let (view, changed) = roster(&mut scene, add(List::Operators, Subject::Id(steve))).unwrap();
    assert_eq!(view.operators[0].name, "Steve");
    assert_eq!(view.operators[0].level, 4);
    assert_eq!(
        changed,
        Some(Changed::Entry {
            list: List::Operators,
            add: true,
            name: "Steve".into()
        })
    );
    assert!(scene.region.admin_changes.ops);

    let ban = Change::Add {
        list: List::Bans,
        who: named("alex", false),
        reason: Some("偷东西 @a".into()),
        until_ms: Some(4_102_444_800_000),
    };
    let (view, _) = roster(&mut scene, ban).unwrap();
    assert_eq!(view.bans[0].name, "Alex");
    assert_eq!(view.bans[0].ban.reason.as_deref(), Some("偷东西 @a"));
    assert_eq!(view.bans[0].ban.source, "Server");
    assert_eq!(view.bans[0].ban.expires_at_ms, Some(4_102_444_800_000));
    let stored = &scene.global.admin.player_bans[&view.bans[0].id].entry;
    let expires = crate::admin::ban_date(4_102_444_800_000);
    assert_eq!(stored.expires, Some(expires));
    assert_eq!(
        kicked_with(&scene, 0).as_deref(),
        Some("multiplayer.disconnect.banned")
    );

    let notch = crate::command::admin::offline_uuid("Notch");
    for expected in [true, false] {
        let (view, changed) =
            roster(&mut scene, add(List::Whitelist, named("Notch", false))).unwrap();
        assert_eq!(view.whitelist[0].id, notch);
        assert!(!view.whitelist_on);
        assert_eq!(changed.is_some(), expected);
    }

    let remove = Change::Remove {
        list: List::Operators,
        id: steve,
    };
    let (view, changed) = roster(&mut scene, remove.clone()).unwrap();
    assert!(view.operators.is_empty() && scene.global.admin.ops.is_empty());
    assert!(changed.is_some());
    assert_eq!(roster(&mut scene, remove).unwrap().1, None);
}

/// 开关白名单和 `/whitelist on` 走同一条写回的路；本来就开着的不再写。
/// The whitelist switch is written back like `/whitelist on`, and not again when already on.
#[test]
fn the_whitelist_switch_is_written_back_once() {
    let mut scene = scene(&[("Alex", 0)]);
    let messages = written(&mut scene);
    let (view, changed) = roster(&mut scene, Change::Whitelist(true)).unwrap();
    assert!(view.whitelist_on);
    assert_eq!(changed, Some(Changed::Whitelist(true)));
    assert_eq!(roster(&mut scene, Change::Whitelist(true)).unwrap().1, None);
    let stored = AdminMessage::StoreProperty {
        key: "white-list",
        value: "true".into(),
    };
    assert_eq!(messages.try_iter().collect::<Vec<_>>(), [stored]);
}

/// 正版服上很久没来、档案缓存里已经没有的人：管理端口照官方删不掉，这里按 UUID 删得掉。
///
/// Someone the profile cache of an online-mode server forgot: the management port follows
/// vanilla and removes nothing, this removes by UUID.
#[test]
fn a_forgotten_player_can_still_be_removed_from_every_list() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.region.online_mode = true;
    let gone = NameAndId {
        uuid: Uuid::from_u128(7),
        name: "Gone".into(),
    };
    scene.global.admin.whitelist_player(gone.clone());
    scene.global.admin.op_player(gone.clone(), 2);
    let ban = roster::ban_entry(&scene.region, "Gone".into(), None, None);
    scene.global.admin.ban_player(gone.uuid, ban.clone());
    scene.global.admin.ban_ip("192.0.2.7".into(), ban);

    let argument = serde_json::json!([{"id": gone.uuid.to_string()}]);
    let left = crate::management::call(
        &mut scene.global,
        &mut scene.region,
        "bans/remove",
        &argument,
    );
    assert_eq!(
        left.unwrap().as_array().unwrap().len(),
        1,
        "vanilla keeps it"
    );

    for list in [List::Whitelist, List::Operators, List::Bans] {
        let remove = Change::Remove {
            list,
            id: gone.uuid,
        };
        roster(&mut scene, remove).unwrap();
    }
    let (view, _) = roster(&mut scene, Change::PardonIp("192.0.2.7".into())).unwrap();
    assert!(view.whitelist.is_empty() && view.operators.is_empty());
    assert!(view.bans.is_empty() && view.ip_bans.is_empty());
    let changes = scene.region.admin_changes;
    assert!(changes.ops && changes.whitelist && changes.player_bans && changes.ip_bans);
}

/// 加不了的人要说出来，名单不动；没见过的名字不在世界线程上等 Mojang；已有的管理员不改等级；
/// 过期的封禁不列。
///
/// Someone who cannot be added is an error and changes nothing, the world thread does not wait for
/// Mojang over an unknown name, an existing operator keeps the level, and expired bans are not
/// listed.
#[test]
fn unknown_names_are_refused_and_existing_operators_keep_their_level() {
    let mut scene = scene(&[("Alex", 0)]);
    let alex = uuid(&scene, 0);
    let refused = roster(&mut scene, add(List::Whitelist, named("Notch", true)));
    assert_eq!(refused.unwrap_err(), Refusal::NeverJoined);
    let refused = roster(&mut scene, add(List::Bans, Subject::Id(Uuid::from_u128(5))));
    assert_eq!(refused.unwrap_err(), Refusal::UnknownId);
    scene.region.online_mode = true;
    scene.global.profile_lookup = Some(Box::new(|_| panic!("世界线程不联网")));
    let refused = roster(&mut scene, add(List::Operators, named("Notch", false)));
    assert_eq!(refused.unwrap_err(), Refusal::AskMojang);
    assert_eq!(scene.region.admin_changes, Default::default());

    let known = NameAndId {
        uuid: Uuid::from_u128(9),
        name: "Known".into(),
    };
    let found = Subject::Found(known.clone());
    let (view, _) = roster(&mut scene, add(List::Whitelist, found)).unwrap();
    assert_eq!(view.whitelist[0].name, "Known");
    assert_eq!(scene.global.admin.known_player("known"), Some(known));

    let helper = NameAndId {
        uuid: alex,
        name: "Alex".into(),
    };
    scene.global.admin.op_player(helper, 2);
    let (view, changed) = roster(&mut scene, add(List::Operators, named("Alex", false))).unwrap();
    assert_eq!((view.operators[0].level, changed), (2, None));

    let late = roster::ban_entry(&scene.region, "Late".into(), None, Some(1));
    scene.global.admin.ban_player(Uuid::from_u128(3), late);
    let (view, _) = asked(&mut scene, |reply| rosters(None, reply)).unwrap();
    assert!(view.bans.is_empty());
}

/// 时间只往前走，正好在那一刻时不动；天数接着算。
/// Time only moves forward and keeps the day count; being there already changes nothing.
#[test]
fn a_time_of_day_is_the_next_one_to_come() {
    let mut scene = scene(&[("Alex", 0)]);
    let changed = world(&mut scene, WorldChange::Time(6000));
    let first = changed.after.time;
    assert_eq!(first.rem_euclid(24_000), 6000);
    assert!(first >= changed.before.time);
    assert_eq!(world(&mut scene, WorldChange::Time(6000)).after.time, first);
    let next = world(&mut scene, WorldChange::Time(1000)).after.time;
    assert_eq!(next, first + 19_000);
}

/// 难度和默认模式一重启就照 `server.properties` 来，所以改了要写回去；规则、天气、边界、出生点
/// 跟着存档走。
///
/// Difficulty and default mode follow `server.properties` at every start, so they are written
/// back; rules, weather, border and spawn live in the save.
#[test]
fn the_world_changes_and_only_the_properties_are_written_back() {
    let mut scene = scene(&[("Alex", 0)]);
    let messages = written(&mut scene);
    let after = world(&mut scene, WorldChange::Difficulty(Difficulty::Hard)).after;
    assert_eq!(after.difficulty, Difficulty::Hard);
    let after = world(&mut scene, WorldChange::DefaultMode(GameMode::Adventure)).after;
    assert_eq!(after.default_mode, GameMode::Adventure);
    world(&mut scene, WorldChange::Difficulty(Difficulty::Hard));
    let stored: Vec<_> = messages
        .try_iter()
        .map(|message| match message {
            AdminMessage::StoreProperty { key, value } => (key, value),
            other => panic!("{other:?}"),
        })
        .collect();
    let expected = [("difficulty", "hard"), ("gamemode", "adventure")];
    assert_eq!(stored, expected.map(|(key, value)| (key, value.to_owned())));

    let changed = world(&mut scene, WorldChange::Weather(Sky::Thunder));
    assert_eq!(changed.before.weather, Sky::Clear);
    assert_eq!(changed.after.weather, Sky::Thunder);
    assert!(changed.after.weather_left.is_some());

    let rule = RULES
        .iter()
        .position(|rule| rule.name == "keep_inventory")
        .unwrap();
    let changed = world(&mut scene, WorldChange::Rule(rule, true.into()));
    assert_eq!(changed.rule, Some((false.into(), true.into())));
    assert_eq!(asked(&mut scene, rules)[rule], true.into());

    let spawn = BlockPos::new(10, 70, -20);
    let after = world(&mut scene, WorldChange::Spawn(DimId::Overworld, spawn)).after;
    assert_eq!(after.spawn, (DimId::Overworld, spawn));

    let border = |size, ticks| WorldChange::Border {
        dim: DimId::Overworld,
        size,
        center: [8.0, -8.0],
        ticks,
    };
    let now = world(&mut scene, border(100.0, 0)).after.borders[0];
    assert_eq!((now.center, now.size, now.left), ([8.0, -8.0], 100.0, 0));
    let now = world(&mut scene, border(50.0, 200)).after.borders[0];
    assert_eq!((now.size, now.target, now.left), (100.0, 50.0, 200));
    // 缩到一半改主意，要停在现在这么大。 / Changing one's mind on the way stops it right here.
    let now = world(&mut scene, border(100.0, 0)).after.borders[0];
    assert_eq!((now.target, now.left), (100.0, 0));
    assert_eq!(messages.try_iter().count(), 0, "这几项跟着存档走");
}

/// 理由、话里的选择器、斜杠和格式都只是字；离线的人进 `failed`，别人照样办。
/// Selectors, slashes and formatting in what is typed are just text, and people who left end up in
/// `failed` without stopping the rest.
#[test]
fn words_never_turn_into_commands_and_missing_people_do_not_stop_the_rest() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let (alex, steve) = (uuid(&scene, 0), uuid(&scene, 1));
    let words = "/op Alex\n@a \"§c";
    let outcome = act(&mut scene, &[0], PlayerAction::Message(words.into()));
    assert_eq!(outcome.done[0].name, "Alex");
    assert_eq!(scene.packets(0, clientbound::DISGUISED_CHAT).count(), 1);
    assert_eq!(scene.packets(1, clientbound::DISGUISED_CHAT).count(), 0);
    assert!(scene.global.admin.ops.is_empty());

    let nobody = Uuid::from_u128(99);
    let kick = PlayerAction::Kick(words.into());
    let outcome = asked(&mut scene, |reply| {
        player_action(vec![nobody, steve], kick, reply)
    });
    assert_eq!(outcome.failed, [(nobody, Why::Offline)]);
    assert_eq!(outcome.done[0].uuid, steve);
    assert!(kicked_with(&scene, 1).unwrap().contains("/op Alex"));
    // 踢了、还没走完离开那一步的人不算在线了。 / Kicked and about to leave is no longer online.
    let mode = PlayerAction::Mode(GameMode::Spectator);
    let outcome = act(&mut scene, &[0, 1], mode);
    assert_eq!(outcome.failed, [(steve, Why::Offline)]);
    let player = &scene.region.players[&scene.id(0)];
    assert_eq!(player.game_mode, GameMode::Spectator);
    assert_eq!(player.permission_level, 0);

    let to = PlayerAction::Teleport(Destination::Player(nobody));
    let outcome = act(&mut scene, &[0], to);
    assert_eq!(outcome.failed, [(alex, Why::NoPlace)]);
    let at = Vec3::new(30.5, 80.0, -4.5);
    let to = PlayerAction::Teleport(Destination::Place(DimId::Overworld, at));
    assert_eq!(act(&mut scene, &[0], to).failed, []);
    assert_eq!(scene.region.players[&scene.id(0)].position(), at);
}

/// 超平坦世界存的出生点高度只是占位，「回出生点」要落在地面上，不能从半空摔下去；出生点上盖了东西
/// 就站到它上面。
///
/// The height a superflat world keeps for its spawn is a placeholder: going back to spawn lands on
/// the ground, not in the air above it, and on top of whatever was built there.
#[test]
fn going_back_to_spawn_lands_on_the_ground() {
    let mut scene = scene(&[("Alex", 0)]);
    let spawn = scene.global.state().spawn.pos;
    assert_eq!(spawn.y, 0);
    let land = |scene: &mut Scene| {
        let to = PlayerAction::Teleport(Destination::Spawn);
        assert_eq!(act(scene, &[0], to).failed, []);
        scene.region.players[&scene.id(0)].position()
    };
    let ground = Vec3::new(8.5, -60.0, 8.5);
    assert_eq!(land(&mut scene), ground);

    for y in -60..=5 {
        let at = BlockPos::new(spawn.x, y, spawn.z);
        assert!(
            scene
                .region
                .chunks
                .set_block(at, mc_bamboo_data::blocks::STONE)
        );
    }
    assert_eq!(land(&mut scene), Vec3::new(8.5, 6.0, 8.5));
}

#[test]
fn a_ban_takes_the_reason_the_time_and_the_address_along() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0), ("Other", 0)]);
    let ids = [scene.id(0), scene.id(1), scene.id(2)];
    for (id, ip) in ids.into_iter().zip(["192.0.2.1", "192.0.2.1", "192.0.2.2"]) {
        scene.region.peer_ips.insert(id, ip.into());
    }
    let ban = PlayerAction::Ban {
        reason: "作弊".into(),
        until_ms: Some(4_102_444_800_000),
        with_ip: true,
    };
    act(&mut scene, &[0], ban);
    let kicked = [0, 1, 2].map(|index| kicked_with(&scene, index).is_some());
    assert_eq!(kicked, [true, true, false]);
    let (view, _) = asked(&mut scene, |reply| rosters(None, reply)).unwrap();
    assert_eq!(view.bans[0].name, "Alex");
    assert_eq!(view.ip_bans[0].ip, "192.0.2.1");
    assert_eq!(view.bans[0].ban, view.ip_bans[0].ban);
}

/// 大号小号在同一个 IP 上，一起连 IP 封：两个号都要封上，不能因为前一个的 IP 封禁先把后一个断开
/// 就漏掉他。
///
/// Two accounts on one IP banned together with it: both end up banned, although the ban on the IP
/// disconnects the second one too.
#[test]
fn everyone_named_is_banned_even_on_one_address() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    for id in [scene.id(0), scene.id(1)] {
        scene.region.peer_ips.insert(id, "192.0.2.1".into());
    }
    let ban = PlayerAction::Ban {
        reason: String::new(),
        until_ms: None,
        with_ip: true,
    };
    let outcome = act(&mut scene, &[0, 1], ban);
    assert_eq!((outcome.done.len(), outcome.failed), (2, vec![]));
    let (view, _) = asked(&mut scene, |reply| rosters(None, reply)).unwrap();
    assert_eq!((view.bans.len(), view.ip_bans.len()), (2, 1));
}

/// 极限模式的难度改不动，也不能拿「困难」盖掉文件里存的。
/// A hardcore world keeps its difficulty and leaves the saved one in the file alone.
#[test]
fn a_hardcore_world_does_not_write_its_difficulty_over_the_saved_one() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.global.state_mut().hardcore = true;
    scene.global.set_difficulty(Difficulty::Hard);
    let messages = written(&mut scene);
    let values = vec![("difficulty", "easy".into())];
    let applied = asked(&mut scene, |reply| apply_settings(values, reply));
    assert_eq!(applied, [("difficulty", "hard".into())]);
    let after = world(&mut scene, WorldChange::Difficulty(Difficulty::Easy)).after;
    assert_eq!(after.difficulty, Difficulty::Hard);
    assert_eq!(messages.try_iter().count(), 0);
}

#[test]
fn a_frozen_world_does_not_claim_that_time_runs() {
    let mut scene = scene(&[("Alex", 4)]);
    assert!(asked(&mut scene, look).time_running);
    scene.run("tick freeze");
    scene.global.tick_rate.tick();
    assert!(!asked(&mut scene, look).time_running);
    scene.run("tick unfreeze");
    scene.global.tick_rate.tick();
    assert!(asked(&mut scene, look).time_running);
}

/// 坏掉的存档不能说成还没有世界。 / A damaged save must not pass for no world at all.
#[test]
fn a_damaged_save_is_not_taken_for_no_world() {
    let root = std::env::temp_dir().join(format!("bamboo-panel-save-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    assert_eq!(saved(&root), Ok(None));
    std::fs::write(root.join("level.dat"), b"broken").unwrap();
    let damaged = saved(&root);
    std::fs::remove_file(root.join("level.dat")).unwrap();
    std::fs::create_dir(root.join("region")).unwrap();
    let old = saved(&root);
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!((damaged, old), (Err(Unreadable), Err(Unreadable)));
}

/// `/execute in` 换到别的维度去改，照样写明是谁。
/// Changing another dimension through `/execute in` still says who did it.
#[test]
fn a_change_in_another_dimension_is_noted_too() {
    let mut scene = scene(&[("Alex", 4)]);
    let notes = noted(&mut scene);
    let id = scene.id(0);
    let mut end = Region::new(2, 1, false);
    end.dim = DimId::End;
    let mut world = CommandWorld::lent([&mut scene.region, &mut end], DimId::Overworld);
    let line = "execute in minecraft:the_end run worldborder set 500";
    crate::command::console::on_console_command_in(&mut scene.global, &mut world, line);
    let mut port = crate::global_port::GlobalPort::Direct(&mut scene.global);
    let line = "execute in minecraft:the_end run worldborder set 400";
    crate::command::run_prefixed(&mut port, &mut world, id, line);
    let by: Vec<_> = notes
        .try_iter()
        .map(|note| note.by.map(|player| player.name))
        .collect();
    assert_eq!(by, [None, Some("Alex".to_owned())]);
}

#[test]
fn words_reach_everyone_or_only_those_asked_for() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let steve = uuid(&scene, 1);
    let places = [
        (SayPlace::Chat, clientbound::DISGUISED_CHAT),
        (SayPlace::Title, clientbound::SET_TITLE_TEXT),
        (SayPlace::Bar, clientbound::SET_ACTION_BAR_TEXT),
    ];
    for (place, packet) in places {
        let reached = asked(&mut scene, |reply| say("晚安".into(), place, None, reply));
        assert_eq!(reached, 2);
        assert_eq!(scene.packets(0, packet).count(), 1, "{place:?}");
        let to = Some(vec![steve, Uuid::from_u128(99)]);
        let reached = asked(&mut scene, |reply| say("晚安".into(), place, to, reply));
        assert_eq!(reached, 1);
        assert_eq!(scene.packets(0, packet).count(), 0, "{place:?}");
        assert_eq!(scene.packets(1, packet).count(), 1, "{place:?}");
    }
}

/// 几项设置一起改：能用的都用上并写回，坏的那项跳过。没配管理端口也一样。
/// Several settings at once: those that work are in use and written back, a bad one is skipped,
/// and none of it needs a management port.
#[test]
fn settings_apply_without_a_management_port() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.global.management = None;
    let messages = written(&mut scene);
    let values = vec![
        ("max_players", 7.into()),
        ("motd", "新名字 § \\u0041".into()),
        ("no_such_setting", true.into()),
        ("allow_flight", true.into()),
    ];
    let applied = asked(&mut scene, |reply| apply_settings(values, reply));
    let names: Vec<_> = applied.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["max_players", "motd", "allow_flight"]);
    assert_eq!(applied[0].1, SettingValue::Int(7));
    assert!(scene.global.properties.allow_flight);
    let mut stored = Vec::new();
    let mut network = None;
    for message in messages.try_iter() {
        match message {
            AdminMessage::StoreProperty { key, value } => stored.push((key, value)),
            AdminMessage::Network(settings) => network = Some(settings),
            other => panic!("{other:?}"),
        }
    }
    let expected = [
        ("max-players", "7"),
        ("motd", "新名字 § \\u0041"),
        ("allow-flight", "true"),
    ];
    assert_eq!(stored, expected.map(|(key, value)| (key, value.to_owned())));
    let network = network.unwrap();
    assert_eq!(
        (network.max_players, network.motd.as_str()),
        (7, "新名字 § \\u0041")
    );
}

/// 人发的命令改了东西，大事记里要有一句是谁；没改成、前后一样的不记。
/// A command sent by someone leaves a line saying who; one that fails or changes nothing does not.
#[test]
fn commands_leave_a_note_with_who_sent_them() {
    let mut scene = scene(&[("Alex", 4)]);
    let notes = noted(&mut scene);
    let alex = NameAndId {
        uuid: uuid(&scene, 0),
        name: "Alex".into(),
    };
    for line in [
        "gamerule keep_inventory true",
        "gamerule keep_inventory true",
        "difficulty hard",
        "weather rain",
        "whitelist add Notch",
        "worldborder set 500",
        "setidletimeout 5",
    ] {
        scene.run(line);
    }
    let notes: Vec<Note> = notes.try_iter().collect();
    assert!(notes.iter().all(|note| note.by.as_ref() == Some(&alex)));
    let changed = |area, what, from: &str, to: &str| Noted::Changed {
        area,
        what,
        from: from.into(),
        to: to.into(),
    };
    let expected = [
        changed(NotedArea::Rule, "minecraft:keep_inventory", "false", "true"),
        changed(NotedArea::World, "difficulty", "easy", "hard"),
        changed(NotedArea::World, "weather", "clear", "rain"),
        Noted::Roster {
            list: List::Whitelist,
            add: true,
            name: "Notch".into(),
        },
        changed(
            NotedArea::World,
            "border",
            "minecraft:overworld 59999968 0 0",
            "minecraft:overworld 500 0 0",
        ),
        changed(NotedArea::Settings, "playerIdleTimeout", "0", "5"),
    ];
    let whats: Vec<Noted> = notes.into_iter().map(|note| note.what).collect();
    assert_eq!(whats, expected);
}

/// 踢人的包送出去以后，那边的「离开」随时会记；封禁得赶在前面，大事记里才是先封、后离开。
/// Once the kick is on its way, the player's leaving may be recorded at any moment. The ban has to
/// come first for the timeline to show both in order.
#[test]
fn a_ban_is_known_before_the_player_is_disconnected() {
    let ban = || PlayerAction::Ban {
        reason: String::new(),
        until_ms: None,
        with_ip: false,
    };
    type Ask = Box<dyn Fn(Uuid, Box<dyn FnOnce() + Send>) -> Inbound>;
    let asks: [Ask; 2] = [
        Box::new(move |alex, told| player_action(vec![alex], ban(), move |_| told())),
        Box::new(|alex, told| {
            let change = add(List::Bans, Subject::Id(alex));
            rosters(Some(change), move |_| told())
        }),
    ];
    for ask in asks {
        let mut scene = scene(&[("Alex", 0)]);
        let sink = scene.players[0].1.clone();
        let (send, answer) = channel();
        let told = move || send.send(sink.take_frames().len()).unwrap();
        let message = ask(uuid(&scene, 0), Box::new(told));
        run(&mut scene, message);
        assert_eq!(answer.recv().unwrap(), 0, "答复之前什么都没送出去");
        assert!(kicked_with(&scene, 0).is_some());
    }
    let mut scene = scene(&[("Alex", 4), ("Steve", 0)]);
    let sink = scene.players[1].1.clone();
    let (send, answer) = channel();
    scene.global.notes = Some(Box::new(move |_| {
        send.send(sink.take_frames().len()).unwrap();
    }));
    scene.run("ban Steve");
    assert_eq!(answer.recv().unwrap(), 0);
    assert!(kicked_with(&scene, 1).is_some());
}

#[test]
fn the_weather_left_follows_the_vanilla_countdown() {
    let parts = |raining, thundering, clear_time, rain_time, thunder_time| WeatherParts {
        raining,
        thundering,
        clear_time,
        rain_time,
        thunder_time,
    };
    for (weather, advances, expected) in [
        (
            parts(false, false, 900, 1, 1),
            true,
            (Sky::Clear, Some(900)),
        ),
        (
            parts(false, true, 0, 300, 20),
            true,
            (Sky::Clear, Some(300)),
        ),
        (parts(true, false, 0, 300, 20), true, (Sky::Rain, Some(20))),
        (
            parts(true, true, 0, 300, 700),
            true,
            (Sky::Thunder, Some(300)),
        ),
        (parts(true, false, 0, 300, 20), false, (Sky::Rain, None)),
        (parts(false, false, 0, 0, 0), true, (Sky::Clear, None)),
    ] {
        assert_eq!(weather_now(&weather, advances), expected, "{weather:?}");
    }
}
