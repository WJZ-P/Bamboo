//! 隐身的四位逐处查、名牌和列表次序、公告、聊天和告示牌的改写、停用后全部收回。
//! The four hiding bits place by place, name tags and list orders, edited announcements, chat and
//! signs, and everything withdrawn on disable.
use super::{
    super::tests::{Client, Frame, Harness, frames_with_id},
    *,
};
use bamboo_plugin::{Api, DataTarget, Event, EventData, NameTag, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{blocks, items, packets::play::clientbound as id};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, LastSeenUpdate, PlayerActionKind},
};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Mutex, MutexGuard},
};

/// 导出的插件一个进程只有一份，测试要排着来。 / An exported plugin has one instance per process.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|error| error.into_inner())
}

type Heard = Vec<(u32, u64, String)>;
static HEARD: Mutex<Heard> = Mutex::new(Vec::new());
static CLICKS: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());

fn heard() -> Heard {
    std::mem::take(&mut *HEARD.lock().unwrap())
}

struct Veil(Api);

impl Veil {
    /// 参数不对、人不在、不是那种事件。 / Bad arguments, absent players and the wrong callback.
    fn misuse(&self, who: abi::Handle) {
        let api = self.0;
        assert_eq!(api.set_hidden(who, 0x10), Err(Status::INVALID));
        let tag = |collision, prefix| NameTag {
            prefix: Some(prefix),
            collision: Some(collision),
            ..Default::default()
        };
        let json = r#""x""#;
        for bad in [tag(4, json), tag(0, "not json")] {
            assert_eq!(api.set_name_tag(who, Some(bad)), Err(Status::INVALID));
        }
        assert_eq!(api.set_hidden(0, 0), Err(Status::GONE));
        assert_eq!(api.set_sees_hidden(0, true), Err(Status::GONE));
        assert_eq!(api.set_name_tag(0, None), Err(Status::GONE));
        assert_eq!(api.set_tab_order(0, 1), Err(Status::GONE));
        assert_eq!(api.chat_recipients(&[who]), Err(Status::UNAVAILABLE));
        assert_eq!(api.chat_content(json), Err(Status::UNAVAILABLE));
        assert_eq!(api.set_event_text(json), Err(Status::UNAVAILABLE));
        assert_eq!(
            api.set_event_sign_lines([json; 4]),
            Err(Status::UNAVAILABLE)
        );
    }
}

impl Plugin for Veil {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("veil", 0, 0)?;
        reg.event(abi::ANNOUNCEMENT, abi::NORMAL, false, 0)?;
        reg.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
        reg.event(abi::SIGN_EDIT, abi::NORMAL, false, 0)?;
        reg.event(abi::CUSTOM_CLICK, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let api = self.0;
        assert_eq!(
            api.set_event_text(r#""x""#).is_ok(),
            matches!(event.data, EventData::Announcement { .. })
        );
        match event.data {
            EventData::Announcement {
                kind, text, killer, ..
            } => {
                HEARD.lock().unwrap().push((kind, killer, text.to_owned()));
                if text.contains("Muted") {
                    event.set_cancelled(true);
                } else if text.contains("Star") {
                    assert_eq!(api.set_event_text("not json"), Err(Status::INVALID));
                    api.set_event_text(r#"{"text":"a star arrives"}"#)?;
                } else {
                    // 出错的监听器改的不算。 / Edits of a failing listener are dropped.
                    return Err(Status::REFUSED);
                }
                Ok(())
            }
            EventData::Chat(text) => {
                assert_eq!(
                    api.set_event_sign_lines([r#""a""#; 4]),
                    Err(Status::UNAVAILABLE)
                );
                if let Some(only) = text.strip_prefix("only ") {
                    api.chat_recipients(&[only.parse().map_err(|_| Status::INVALID)?])?;
                } else if text == "shout" {
                    api.chat_content(r#"{"text":"SHOUT"}"#)?;
                }
                Ok(())
            }
            EventData::SignEdit(_, _, _, lines) => {
                if lines[0] == "price" {
                    let line = r#"{"text":"$5","color":"gold"}"#;
                    api.set_event_sign_lines([line, r#""b""#, r#""c""#, r#""""#])?;
                }
                Ok(())
            }
            EventData::CustomClick(name, payload) => {
                let click = (name.to_owned(), payload.to_vec());
                CLICKS.lock().unwrap().push(click);
                Ok(())
            }
            _ => Err(Status::INVALID),
        }
    }

    fn on_command(&self, _: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let parts: Vec<_> = args.split(' ').collect();
        let number = |at: usize| parts[at].parse::<u64>().map_err(|_| Status::INVALID);
        let who = number(1)?;
        let done = match parts[0] {
            "stop" => return Err(Status::PANICKED),
            "misuse" => {
                self.misuse(who);
                Ok(())
            }
            "hide" => api.set_hidden(who, number(2)? as u32),
            "sees" => api.set_sees_hidden(who, number(2)? == 1),
            "order" => api.set_tab_order(who, number(2)? as i32),
            "untag" => api.set_name_tag(who, None),
            "tag" => {
                let prefix = format!("{{\"text\":\"{}\"}}", parts[2]);
                let rule = |at: usize| parts.get(at).and_then(|rule| rule.parse().ok());
                api.set_name_tag(
                    who,
                    Some(NameTag {
                        prefix: Some(&prefix),
                        collision: rule(3),
                        see_invisible: rule(4).map(|see: u8| see == 1),
                        ..Default::default()
                    }),
                )
            }
            "from" | "back" => {
                let target = DataTarget::uuid(abi::Uuid {
                    high: number(2)?,
                    low: number(3)?,
                });
                let done = if parts[0] == "from" {
                    api.hide_from(who, target)
                } else {
                    api.show_to(who, target)
                };
                assert_eq!(
                    api.is_hidden_from(who, target),
                    done.map(|()| parts[0] == "from")
                );
                done
            }
            _ => Err(Status::INVALID),
        };
        HEARD.lock().unwrap().push((0, 0, format!("{done:?}")));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Veil, static_when = test);

fn installed(threads: usize) -> Harness {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
        h.world.master.global.packs.commands = None;
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    let descriptor = bamboo_plugin_v1();
    unsafe { loader.register("veil", Path::new("."), descriptor) }.unwrap();
    h.world.install_plugins(loader.freeze().unwrap(), true);
    h
}

fn settle(h: &mut Harness, name: &str, x: f64) -> Client {
    let client = h.join_and_settle(name);
    h.move_to(&client, x, 8.5);
    h.receive_all_chunks(&client);
    client
}

fn console(h: &mut Harness, line: &str) {
    let sender = h.inbox_sender();
    sender.send(Inbound::ConsoleCommand(line.into())).unwrap();
    h.tick();
}

fn veil(h: &mut Harness, what: &str, who: &Client, rest: &str) {
    heard();
    let who = crate::plugin::handle(who.id);
    console(h, format!("veil {what} {who} {rest}").trim_end());
    let [(_, _, done)] = &heard()[..] else {
        panic!("正好一次");
    };
    assert_eq!(done, "Ok(())");
    // 主控这一刻应用，配对和名单下一刻跟上。 / Applied now; pairs and lists follow next tick.
    for _ in 0..2 {
        h.tick();
    }
}

fn hide(h: &mut Harness, who: &Client, what: u32) {
    veil(h, "hide", who, &what.to_string());
}

fn has(frames: &[Frame], kind: i32, text: &[u8]) -> bool {
    let mut of_kind = frames.iter().filter(|frame| frame.id == kind);
    of_kind.any(|frame| frame.body.windows(text.len()).any(|part| part == text))
}

fn run(h: &mut Harness, client: &Client, line: &str) -> Vec<Frame> {
    client.take_frames();
    h.request(client, PlayRequest::unsigned_command(line));
    h.tick();
    client.take_frames()
}

fn seen_by(h: &mut Harness, target: &Client, viewer: &Client) -> bool {
    let region = h.player_region(target);
    region.players[&target.id]
        .sync
        .seen_by()
        .iter()
        .any(|id| *id == viewer.id)
}

/// 停用插件，等宿主收回它留下的。 / Disable the plugin and let the host take back what it left.
fn finish(h: &mut Harness) {
    console(h, "veil stop 0");
    for _ in 0..3 {
        h.tick();
    }
}

/// 别人看得见、听得见他的那几种包。 / Packets by which others see or hear someone act.
const NOISE: [i32; 9] = [
    id::SOUND,
    id::SOUND_ENTITY,
    id::LEVEL_EVENT,
    id::LEVEL_PARTICLES,
    id::BLOCK_DESTRUCTION,
    id::BLOCK_EVENT,
    id::SWING_ANIMATION,
    id::TAKE_ITEM_ENTITY,
    id::ENTITY_EVENT,
];

fn use_block(h: &mut Harness, client: &Client, pos: BlockPos, item: ItemStack) {
    let region = h.player_region(client);
    let player = region.players.get_mut(&client.id).unwrap();
    player.inventory.selected = 0;
    player.inventory.slots[36] = item;
    h.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    h.tick();
}

/// 开箱、挖掘、破坏、放方块、摔落、挥手、捡东西、吹号角、受伤，旁边的人收到了哪几种动静。
/// Opens a chest, digs, breaks, places, falls, swings, picks up, blows a horn and gets hurt;
/// returns which kinds of noise the bystander received.
fn commotion(h: &mut Harness, alice: &Client, bob: &Client) -> BTreeSet<i32> {
    let chest = BlockPos::new(8, -60, 11);
    let rock = BlockPos::new(10, -60, 8);
    h.set_block(chest, blocks::CHEST);
    h.set_block(rock, blocks::STONE);
    h.move_to(alice, 8.5, 8.5);
    h.tick();
    bob.take_frames();
    let mut noise = BTreeSet::new();
    let mut listen = |h: &mut Harness, ticks: usize| {
        for _ in 0..ticks {
            h.tick();
        }
        noise.extend(bob.take_frames().iter().map(|frame| frame.id));
    };
    let use_on = |h: &mut Harness, pos, item| use_block(h, alice, pos, item);
    use_on(h, chest, ItemStack::empty());
    let region = h.player_region(alice);
    let container_id = region.menus[&alice.id].container_id;
    let openers = crate::container::open_count(&region.containers, chest);
    // 盖子没开，数的人数也是 0。 / The lid stays shut and the count stays at zero.
    let quiet = region.players[&alice.id].quiet();
    assert_eq!(openers, i32::from(!quiet), "箱子 {quiet}");
    listen(h, 7);
    h.request(alice, PlayRequest::ContainerClose { container_id });
    listen(h, 7);
    use_on(h, rock, ItemStack::new(items::DIRT, 1));
    listen(h, 2);

    let dig = |action, pos| PlayRequest::PlayerAction {
        action,
        pos,
        face: Direction::Up,
        sequence: 2,
    };
    let mode = |h: &mut Harness, mode| {
        let region = h.player_region(alice);
        region.players.get_mut(&alice.id).unwrap().game_mode = mode;
    };
    mode(h, GameMode::Survival);
    h.request(alice, dig(PlayerActionKind::StartDestroyBlock, rock));
    listen(h, 30);
    h.request(alice, dig(PlayerActionKind::AbortDestroyBlock, rock));
    listen(h, 2);
    mode(h, GameMode::Creative);
    h.request(
        alice,
        dig(PlayerActionKind::StartDestroyBlock, rock.above()),
    );
    h.request(alice, PlayRequest::Punch);
    listen(h, 3);
    mode(h, GameMode::Survival);

    let region = h.player_region(alice);
    let player = region.players.get_mut(&alice.id).unwrap();
    player.inventory.slots[36] = ItemStack::new(items::GOAT_HORN, 1);
    h.request(
        alice,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 3,
            yaw: 0.0,
            pitch: 0.0,
        },
    );
    listen(h, 2);
    // 从五格高处落下来。 / Falls from five blocks up.
    let region = h.player_region(alice);
    let high = mc_bamboo_core::Vec3::new(8.5, -55.0, 8.5);
    crate::player_move::place_player(region, alice.id, high);
    for down in 1..=5 {
        h.request(
            alice,
            PlayRequest::MovePlayer {
                position: Some(high.subtract(mc_bamboo_core::Vec3::new(0.0, f64::from(down), 0.0))),
                rotation: None,
                on_ground: down == 5,
                horizontal_collision: false,
            },
        );
        h.client_tick_end(alice);
        listen(h, 1);
    }
    // 地上的东西：对方看得见它，才轮到捡起动画。 / The item must be seen before it is taken.
    console(
        h,
        "summon item 8.5 -60 5.5 {Item:{id:\"minecraft:stone\",count:1}}",
    );
    listen(h, 3);
    h.move_to(alice, 8.5, 5.5);
    listen(h, 3);
    let region = h.player_region(alice);
    let slots = &region.players[&alice.id].inventory.slots;
    let picked = slots.iter().any(|slot| slot.item == items::STONE);
    assert_eq!(picked, !region.players[&alice.id].absent());
    crate::player_hurt::hurt_player(
        region,
        alice.id,
        mc_bamboo_blocks::entity::mob::DamageSource::environment(
            mc_bamboo_blocks::entity::mob::DamageKind::Generic,
        ),
        1.0,
        &mut None,
    );
    listen(h, 2);
    noise.retain(|kind| NOISE.contains(kind));
    noise
}

#[test]
fn a_hidden_body_makes_no_noise() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 12.5);
        assert!(seen_by(&mut h, &alice, &bob));
        let open = commotion(&mut h, &alice, &bob);
        for kind in NOISE {
            assert!(
                kind == id::ENTITY_EVENT || open.contains(&kind),
                "{kind} {open:?}"
            );
        }

        bob.take_frames();
        hide(&mut h, &alice, abi::HIDE_BODY);
        assert!(has(&bob.take_frames(), id::REMOVE_ENTITIES, &[1]));
        assert!(!seen_by(&mut h, &alice, &bob) && seen_by(&mut h, &bob, &alice));
        assert_eq!(commotion(&mut h, &alice, &bob), BTreeSet::new());
        // 自己照常听得见。 / He still hears himself.
        assert!(!frames_with_id(&alice.take_frames(), id::SOUND).is_empty());

        veil(&mut h, "sees", &bob, "1");
        assert!(seen_by(&mut h, &alice, &bob));
        // 盖子对谁都不动，别的他全看得见。 / Lids stay shut for all; he notices everything else.
        let mut noticed = open.clone();
        noticed.remove(&id::BLOCK_EVENT);
        assert_eq!(commotion(&mut h, &alice, &bob), noticed);
        veil(&mut h, "sees", &bob, "0");
        assert!(!seen_by(&mut h, &alice, &bob));
        // 开着箱子时隐掉、再现身，人数都跟着变。 / The count follows while a chest stays open.
        let chest = BlockPos::new(8, -60, 11);
        let openers = |h: &mut Harness| {
            let region = h.player_region(&alice);
            crate::container::open_count(&region.containers, chest)
        };
        hide(&mut h, &alice, 0);
        h.move_to(&alice, 8.5, 8.5);
        use_block(&mut h, &alice, chest, ItemStack::empty());
        assert_eq!(openers(&mut h), 1);
        hide(&mut h, &alice, abi::HIDE_BODY);
        assert_eq!(openers(&mut h), 0);
        hide(&mut h, &alice, 0);
        assert_eq!(openers(&mut h), 1);
        let container_id = h.player_region(&alice).menus[&alice.id].container_id;
        h.request(&alice, PlayRequest::ContainerClose { container_id });
        h.tick();
        assert_eq!(openers(&mut h), 0);
        hide(&mut h, &alice, abi::HIDE_BODY);
        // 停用就全部还原。 / Disabling restores everything.
        finish(&mut h);
        for _ in 0..3 {
            h.tick();
        }
        assert!(seen_by(&mut h, &alice, &bob));
        assert_eq!(h.player(&alice).vanish, 0);
        // 号角要冷却七秒。 / The horn has a seven second cooldown.
        for _ in 0..140 {
            h.tick();
        }
        assert_eq!(commotion(&mut h, &alice, &bob), open);
    }
}

#[test]
fn hidden_players_are_missing_from_lists_and_selectors() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let counts = std::sync::Arc::new(Mutex::new(Vec::new()));
        let told = counts.clone();
        h.world
            .watch_unlisted(move |players| told.lock().unwrap().push(players.len()));
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 648.5);
        for client in [&alice, &bob] {
            let region = h.player_region(client);
            let player = region.players.get_mut(&client.id).unwrap();
            player.permission_level = 2;
        }
        let uuid = *alice.uuid.as_bytes();
        bob.take_frames();

        // 只隐名单：身体还在，客户端得认得他，只是不列。
        // Lists only: his body is there, so the client still knows him, just unlisted.
        hide(&mut h, &alice, abi::HIDE_LISTED);
        let frames = bob.take_frames();
        assert!(has(
            &frames,
            id::PLAYER_INFO_UPDATE,
            &[&[0x08, 1][..], &uuid, &[0]].concat()
        ));
        assert!(frames_with_id(&frames, id::PLAYER_INFO_REMOVE).is_empty());
        assert_eq!(*counts.lock().unwrap(), [1]);

        hide(&mut h, &alice, abi::HIDE_LISTED | abi::HIDE_BODY);
        assert!(has(&bob.take_frames(), id::PLAYER_INFO_REMOVE, &uuid));
        assert!(frames_with_id(&alice.take_frames(), id::PLAYER_INFO_REMOVE).is_empty());
        // 之后的名单更新也不提他，延迟广播一样。 / Later list updates leave him out too.
        for _ in 0..620 {
            h.tick();
        }
        let frames = bob.take_frames();
        assert!(!has(&frames, id::PLAYER_INFO_UPDATE, &uuid));
        assert!(has(&frames, id::PLAYER_INFO_UPDATE, bob.uuid.as_bytes()));
        assert!(has(&alice.take_frames(), id::PLAYER_INFO_UPDATE, &uuid));

        let say = |h: &mut Harness, line: &str| run(h, &bob, line);
        let missed = |h: &mut Harness, line: &str| {
            has(&say(h, line), id::SYSTEM_CHAT, b"argument.entity.notfound")
        };
        assert!(missed(&mut h, "tp Alice ~ ~ ~"));
        assert!(missed(&mut h, &format!("tp {} ~ ~ ~", alice.uuid)));
        assert!(missed(&mut h, "tp @a[name=Alice] ~ ~ ~"));
        assert!(missed(&mut h, "tp @e[name=Alice] ~ ~ ~"));
        assert!(!has(&say(&mut h, "list"), id::SYSTEM_CHAT, b"Alice"));
        let suggest = |h: &mut Harness, client: &Client| {
            client.take_frames();
            h.request(
                client,
                PlayRequest::CommandSuggestion {
                    id: 1,
                    command: "/teleport ".into(),
                },
            );
            h.tick();
            h.tick();
            let frames = client.take_frames();
            assert!(!frames_with_id(&frames, id::COMMAND_SUGGESTIONS).is_empty());
            has(&frames, id::COMMAND_SUGGESTIONS, b"Alice")
        };
        assert!(!suggest(&mut h, &bob));
        // 自己找得到自己。 / He can still refer to himself.
        assert!(suggest(&mut h, &alice));
        assert!(has(&run(&mut h, &alice, "list"), id::SYSTEM_CHAT, b"Alice"));
        // 控制台什么都看得见。 / The console sees everyone.
        console(&mut h, "tag Alice add found");
        assert!(h.player(&alice).tags.iter().any(|tag| tag == "found"));
        // 手写的名字也一样：看不见他的人认不到他，照写的来。
        // Typed score holders too: whoever cannot see him gets just the name as typed.
        console(&mut h, "scoreboard objectives add typed dummy");
        say(&mut h, "scoreboard players set alice typed 1");
        console(&mut h, "scoreboard players set aLICE typed 2");
        let board = h.global().scoreboard();
        assert_eq!(board.score_value("alice", "typed"), Some(1));
        assert_eq!(board.score_value("Alice", "typed"), Some(2));
        // 名字写对了也看不出他在线。 / Even the exact name does not tell that he is online.
        let line = "scoreboard players set Alice typed 3";
        assert!(!has(&say(&mut h, line), id::SYSTEM_CHAT, b"/tell Alice"));
        assert!(has(
            &run(&mut h, &alice, line),
            id::SYSTEM_CHAT,
            b"/tell Alice"
        ));
        // 后来的人名单上也没有他；看得见的人一直有。 / Newcomers do not get him either.
        let late = settle(&mut h, "Late", 12.5);
        // 命令方块看不见他。 / A command block does not see him.
        console(
            &mut h,
            "setblock 10 -58 8 repeating_command_block{auto:1b,Command:\"tag @a add block\"}",
        );
        for _ in 0..3 {
            h.tick();
        }
        console(&mut h, "setblock 10 -58 8 air");
        assert!(h.player(&late).tags.iter().any(|tag| tag == "block"));
        assert!(!h.player(&alice).tags.iter().any(|tag| tag == "block"));
        assert!(!seen_by(&mut h, &alice, &late));
        assert!(h.global().tab_list(late.uuid).is_some_and(|list| {
            let holds = |who: &[u8]| list.windows(16).any(|part| part == who);
            holds(bob.uuid.as_bytes()) && !holds(&uuid)
        }));
        veil(&mut h, "sees", &bob, "1");
        assert!(has(&bob.take_frames(), id::PLAYER_INFO_UPDATE, &uuid));
        assert!(!missed(&mut h, "tp Alice ~ ~ ~"));
        assert!(has(&say(&mut h, "list"), id::SYSTEM_CHAT, b"Alice"));
        assert!(suggest(&mut h, &bob));

        // 按 UUID 记：走了再来还是隐身的。 / Kept by UUID: still hidden after rejoining.
        h.leave(&alice);
        h.tick();
        h.tick();
        late.take_frames();
        let again = h.join_uuid("Alice", alice.uuid);
        h.tick();
        h.tick();
        assert!(!has(&late.take_frames(), id::PLAYER_INFO_UPDATE, &uuid));
        assert_eq!(h.player(&again).vanish, 3);
        finish(&mut h);
        for _ in 0..3 {
            h.tick();
        }
        assert!(has(&late.take_frames(), id::PLAYER_INFO_UPDATE, &uuid));
        assert_eq!(counts.lock().unwrap().last(), Some(&0));
    }
}

#[test]
fn the_world_ignores_a_physically_hidden_player() {
    let _alone = alone();
    let mut h = installed(0);
    let alice = settle(&mut h, "Alice", 8.5);
    let bob = settle(&mut h, "Bob", 14.5);
    let feet = BlockPos::new(8, -60, 8);
    let plate = |h: &mut Harness| {
        h.move_to(&bob, 14.5, 8.5);
        h.set_block(feet, blocks::STONE_PRESSURE_PLATE);
        h.move_to(&alice, 8.6, 8.5);
        for _ in 0..3 {
            h.tick();
        }
        let pressed =
            h.player_region(&alice).chunks.block(feet) != Some(blocks::STONE_PRESSURE_PLATE);
        h.set_block(feet, blocks::AIR);
        pressed
    };
    let place = |h: &mut Harness| {
        h.move_to(&alice, 8.5, 8.5);
        h.tick();
        let region = h.player_region(&bob);
        let player = region.players.get_mut(&bob.id).unwrap();
        player.inventory.slots[36] = ItemStack::new(items::STONE, 1);
        h.move_to(&bob, 11.5, 8.5);
        h.request(
            &bob,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: feet.below(),
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        h.tick();
        let placed = h.player_region(&bob).chunks.block(feet) == Some(blocks::STONE);
        h.set_block(feet, blocks::AIR);
        placed
    };
    let push = |h: &mut Harness| {
        h.move_to(&alice, 8.5, 8.5);
        h.move_to(&bob, 9.5, 8.5);
        h.tick();
        let region = h.player_region(&alice);
        let player = region.players.get_mut(&alice.id).unwrap();
        player.motion.delta = Default::default();
        h.move_to(&bob, 8.8, 8.5);
        h.tick();
        h.player(&alice).motion.delta.x < 0.0
    };
    let asleep = |h: &mut Harness| {
        let region = h.player_region(&alice);
        region.sleep.read(&region.players).active
    };
    let hunted = |h: &mut Harness| {
        console(h, "difficulty normal");
        for client in [&alice, &bob] {
            let region = h.player_region(client);
            region.players.get_mut(&client.id).unwrap().game_mode = if client.id == alice.id {
                GameMode::Survival
            } else {
                GameMode::Creative
            };
        }
        h.move_to(&alice, 8.5, 8.5);
        console(h, "summon zombie 8.5 -60 14.5 {Tags:[\"z\"]}");
        for _ in 0..60 {
            h.tick();
        }
        let region = h.player_region(&alice);
        let hunted = region.entities.iter_public().any(|public| {
            let entity = region.entities.get(public.uid).unwrap();
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.target == Some(alice.id.0))
        });
        console(h, "kill @e[tag=z]");
        // 倒下的二十刻里尸体还挡着放方块。 / For twenty ticks the corpse still blocks placement.
        for _ in 0..25 {
            h.tick();
        }
        hunted
    };
    assert!(plate(&mut h) && !place(&mut h) && push(&mut h) && hunted(&mut h));
    assert_eq!(asleep(&mut h), 2);
    hide(&mut h, &alice, abi::HIDE_PHYSICAL);
    assert!(seen_by(&mut h, &alice, &bob), "身体照样看得见");
    assert!(!plate(&mut h), "压力板");
    assert!(place(&mut h), "放方块遮挡");
    assert!(!push(&mut h), "碰撞");
    assert!(!hunted(&mut h), "选敌");
    assert_eq!(asleep(&mut h), 1, "睡觉人数");
    finish(&mut h);
}

#[test]
fn announcements_are_asked_about_and_keep_hidden_players_quiet() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let bob = settle(&mut h, "Bob", 648.5);
        let alice = settle(&mut h, "Alice", 8.5);
        heard();
        bob.take_frames();
        let star = h.join("Star");
        h.tick();
        h.tick();
        let frames = bob.take_frames();
        assert!(has(&frames, id::SYSTEM_CHAT, b"a star arrives"));
        assert!(!has(&frames, id::SYSTEM_CHAT, b"multiplayer.player.joined"));
        assert!(!has(
            &star.take_frames(),
            id::SYSTEM_CHAT,
            b"a star arrives"
        ));
        let [(abi::ANNOUNCE_JOIN, 0, text)] = &heard()[..] else {
            panic!("进服一次");
        };
        assert!(text.contains("multiplayer.player.joined") && text.contains("Star"));
        let muted = h.join("Muted");
        h.tick();
        h.tick();
        assert!(!has(&bob.take_frames(), id::SYSTEM_CHAT, b"Muted"));
        h.leave(&muted);
        h.tick();
        h.tick();
        assert!(!has(&bob.take_frames(), id::SYSTEM_CHAT, b"Muted"));

        let kill = |h: &mut Harness| {
            let region = h.player_region(&alice);
            let player = region.players.get_mut(&alice.id).unwrap();
            player.game_mode = GameMode::Survival;
            player.motion.mark_loaded();
            console(h, "kill Alice");
            h.tick();
            h.request(
                &alice,
                PlayRequest::ClientCommand {
                    action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
                },
            );
            h.tick();
        };
        heard();
        kill(&mut h);
        assert!(has(&bob.take_frames(), id::SYSTEM_CHAT, b"death.attack"));
        assert!(matches!(&heard()[..], [(abi::ANNOUNCE_DEATH, 0, _)]));
        let advance = |h: &mut Harness| {
            console(h, "advancement revoke Alice everything");
            console(h, "advancement grant Alice only minecraft:story/mine_stone");
            h.tick();
        };
        advance(&mut h);
        assert!(has(
            &bob.take_frames(),
            id::SYSTEM_CHAT,
            b"chat.type.advancement"
        ));
        assert!(matches!(&heard()[..], [(abi::ANNOUNCE_ADVANCEMENT, 0, _)]));

        // 岛自己跑着的时候死的：公告随这一刻的改动交回主控。
        // Dying while the island runs on its own: the message is handed back with the tick's changes.
        let burn = |h: &mut Harness| {
            let at = {
                let region = h.player_region(&alice);
                let player = region.players.get_mut(&alice.id).unwrap();
                player.health.health = 0.5;
                player.game_mode = GameMode::Survival;
                player.motion.mark_loaded();
                BlockPos::containing(player.position())
            };
            let (x, y, z) = (at.x, at.y, at.z);
            console(h, &format!("setblock {x} {y} {z} lava"));
            for _ in 0..20 {
                h.tick();
            }
            console(h, &format!("setblock {x} {y} {z} air"));
            h.request(
                &alice,
                PlayRequest::ClientCommand {
                    action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
                },
            );
            h.tick();
        };
        burn(&mut h);
        assert!(has(&bob.take_frames(), id::SYSTEM_CHAT, b"death.attack"));
        assert!(matches!(&heard()[..], [(abi::ANNOUNCE_DEATH, 0, _)]));

        hide(&mut h, &alice, abi::HIDE_ANNOUNCED);
        bob.take_frames();
        burn(&mut h);
        assert!(!has(&bob.take_frames(), id::SYSTEM_CHAT, b"death.attack"));
        assert_eq!(heard().len(), 1);
        kill(&mut h);
        advance(&mut h);
        let asked = heard();
        assert_eq!(asked.len(), 2, "插件照样问 {asked:?}");
        let quiet = |frames: &[Frame]| !has(frames, id::SYSTEM_CHAT, b"Alice");
        assert!(quiet(&bob.take_frames()));
        h.leave(&alice);
        h.tick();
        h.tick();
        let again = h.join_uuid("Alice", alice.uuid);
        h.tick();
        h.tick();
        assert!(quiet(&bob.take_frames()));
        veil(&mut h, "sees", &bob, "1");
        h.leave(&again);
        h.tick();
        h.tick();
        assert!(has(
            &bob.take_frames(),
            id::SYSTEM_CHAT,
            b"multiplayer.player.left"
        ));
        finish(&mut h);
    }
}

/// 日志里说给全服听的话。 / What the log says the whole server was told.
fn told(log: &str) -> Vec<&str> {
    log.lines()
        .filter_map(|line| line.split_once(" INFO mc_bamboo_game::chat: System chat: "))
        .map(|(_, line)| line)
        .collect()
}

/// 控制台记的是改写后的话，取消的不记，藏起来的人照记，每条恰好一次；关服时留在服里的人也一样。
/// The console reads the rewritten words, nothing when cancelled and hidden players as usual, each
/// exactly once; those still online at shutdown are no different.
#[test]
fn the_console_reads_what_plugins_make_of_announcements() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let bob = settle(&mut h, "Bob", 648.5);
        let check =
            |what: &str, h: &mut Harness, act: &mut dyn FnMut(&mut Harness), expected: &[&str]| {
                let ((), log) = super::command_name_tests::logged(|| {
                    act(h);
                    for _ in 0..3 {
                        h.tick();
                    }
                });
                assert_eq!(told(&log), expected, "{what}，{threads} 条线程");
            };
        let mut joined = Vec::new();
        for (name, line) in [
            ("Alice", &["Alice joined the game"][..]),
            ("Star", &["a star arrives"]),
            ("Muted", &[]),
        ] {
            check(name, &mut h, &mut |h| joined.push(h.join(name)), line);
        }
        let [alice, star, muted] = &joined[..] else {
            unreachable!()
        };
        h.receive_all_chunks(alice);
        let mut kill = |h: &mut Harness| {
            let region = h.player_region(alice);
            let player = region.players.get_mut(&alice.id).unwrap();
            player.game_mode = GameMode::Survival;
            player.motion.mark_loaded();
            console(h, "kill Alice");
            h.request(
                alice,
                PlayRequest::ClientCommand {
                    action: mc_bamboo_protocol::packet::play::ClientCommandKind::PerformRespawn,
                },
            );
        };
        let died = &["Alice was killed"][..];
        check("死亡", &mut h, &mut kill, died);
        hide(&mut h, alice, abi::HIDE_ANNOUNCED);
        check("藏起来死亡", &mut h, &mut kill, died);
        console(&mut h, "team add quiet");
        console(&mut h, "team join quiet Alice");
        console(
            &mut h,
            "team modify quiet deathMessageVisibility hideForOwnTeam",
        );
        check("只有一部分人看", &mut h, &mut kill, &[]);
        console(&mut h, "team modify quiet prefix \"[Q] \"");
        check(
            "藏起来离开",
            &mut h,
            &mut |h| h.leave(alice),
            &["[Q] Alice left the game"],
        );
        check(
            "改写离开",
            &mut h,
            &mut |h| h.leave(star),
            &["a star arrives"],
        );
        check("取消离开", &mut h, &mut |h| h.leave(muted), &[]);

        let stay = ["Star", "Muted"].map(|name| h.join(name));
        h.tick();
        let gone = h.join("Early");
        h.tick();
        let ((), log) = super::command_name_tests::logged(|| {
            // 世界还没处理他的离开就关服了。 / The server stops before handling this leave.
            gone.hang_up();
            assert!(h.world.shut_down().is_break());
            for client in [&bob].into_iter().chain(&stay) {
                client.hang_up();
            }
        });
        assert_eq!(
            told(&log),
            ["Early left the game", "Bob left the game", "a star arrives"],
            "关服，{threads} 条线程"
        );
    }
}

/// 世界线程崩了也照样说谁离开了，已经说过的不再说。
/// A world thread that crashed still says who left, and nobody twice.
#[test]
fn a_crashed_world_still_says_who_left() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        let [early, bob] = ["Early", "Bob"].map(|name| h.join_and_settle(name));
        let ((), log) = super::command_name_tests::logged(|| {
            early.hang_up();
            h.tick();
            let crash = std::panic::AssertUnwindSafe(move || {
                let _world = h;
                std::panic::resume_unwind(Box::new("crash"));
            });
            assert!(std::panic::catch_unwind(crash).is_err());
            bob.hang_up();
        });
        assert_eq!(
            told(&log),
            ["Early left the game", "Bob left the game"],
            "{threads} 条线程"
        );
    }
}

/// 控制台看到的命令反馈里，名字带着换行也冒充不了别的日志；控制符写成转义。
/// A line break in a name cannot pass for another log line in feedback the console gets, and
/// control characters are escaped.
#[test]
fn feedback_cannot_forge_log_lines() {
    let _alone = alone();
    let mut h = installed(0);
    settle(&mut h, "Alice", 8.5);
    for line in [
        "team add red",
        "team join red Alice",
        r#"team modify red prefix "a\nforged \u001b[2J""#,
    ] {
        console(&mut h, line);
    }
    let ((), log) = super::command_name_tests::logged(|| console(&mut h, "tag Alice add one"));
    assert!(log.contains("forged"), "{log}");
    assert!(!log.contains('\u{1b}'), "{log:?}");
    assert!(log.lines().all(|line| line.contains(" INFO ")), "{log}");
}

fn chat(h: &mut Harness, client: &Client, text: &str) {
    h.request(
        client,
        PlayRequest::Chat {
            message: text.into(),
            signature: None,
            time_millis: 0,
            salt: 0,
            last_seen: LastSeenUpdate::EMPTY,
        },
    );
    h.tick();
    h.tick();
}

#[test]
fn chat_may_pick_recipients_and_the_shown_body() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 648.5);
        let carol = settle(&mut h, "Carol", 10.5);
        let clear = || {
            for client in [&alice, &bob, &carol] {
                client.take_frames();
            }
        };
        clear();
        let line = format!("only {}", crate::plugin::handle(bob.id));
        chat(&mut h, &alice, &line);
        let got = [&alice, &bob, &carol].map(|c| has(&c.take_frames(), id::PLAYER_CHAT, b"only "));
        assert_eq!(got, [true, true, false]);
        chat(&mut h, &alice, "shout");
        for client in [&alice, &bob, &carol] {
            let frames = client.take_frames();
            assert!(has(&frames, id::PLAYER_CHAT, b"shout"));
            assert!(has(&frames, id::PLAYER_CHAT, b"SHOUT"));
        }
        // 名单上没有他的客户端收到签名聊天会断开，换成没有签名的一句。
        // A client that does not list him would disconnect on signed chat; it gets an unsigned line.
        hide(&mut h, &alice, abi::HIDE_LISTED | abi::HIDE_BODY);
        clear();
        chat(&mut h, &alice, "psst");
        assert!(has(&alice.take_frames(), id::PLAYER_CHAT, b"psst"));
        for client in [&bob, &carol] {
            let frames = client.take_frames();
            assert!(frames_with_id(&frames, id::PLAYER_CHAT).is_empty());
            assert!(has(&frames, id::DISGUISED_CHAT, b"psst"));
            assert!(has(&frames, id::DISGUISED_CHAT, b"Alice"));
        }
        finish(&mut h);
    }
}

#[test]
fn signs_take_components_and_clicks_reach_the_named_plugin() {
    let _alone = alone();
    let mut h = installed(0);
    let alice = settle(&mut h, "Alice", 8.5);
    let pos = BlockPos::new(10, -60, 8);
    h.set_block(pos, blocks::OAK_SIGN);
    let edit = |h: &mut Harness, first: &str| {
        let region = h.player_region(&alice);
        let mut content = region.chunks.sign(pos).unwrap();
        content.editor = Some(*alice.uuid.as_bytes());
        region.chunks.set_sign(pos, content);
        h.request(
            &alice,
            PlayRequest::SignUpdate {
                pos,
                lines: [first.into(), "2".into(), "3".into(), "4".into()],
                slot: mc_bamboo_core::sign::SignTextSlot::Front,
            },
        );
        h.tick();
        let mut content = h.player_region(&alice).chunks.sign(pos).unwrap();
        let text = content.text_mut(mc_bamboo_core::sign::SignTextSlot::Front);
        format!("{:?}", text.messages)
    };
    let written = edit(&mut h, "price");
    assert!(written.contains("$5") && written.contains("gold") && !written.contains("\"4\""));
    let written = edit(&mut h, "plain");
    assert!(written.contains("plain") && written.contains("\"4\""));

    for name in ["veil:buy", "other:buy", "minecraft:x"] {
        let action = mc_bamboo_protocol::packet::dialog::CustomClickAction {
            id: name.into(),
            payload: (name == "veil:buy").then_some(mc_bamboo_nbt::Tag::Int(7)),
        };
        h.request(&alice, PlayRequest::CustomClickAction(action));
    }
    h.tick();
    let clicks = std::mem::take(&mut *CLICKS.lock().unwrap());
    assert_eq!(clicks, [("veil:buy".to_owned(), vec![3, 0, 0, 0, 7])]);
    finish(&mut h);
}

/// 客户端那边的队伍：按包重放，走错一步就像官方客户端那样抛错。
/// Teams as a client holds them, replayed from packets; a wrong step fails as it would there.
#[derive(Default)]
struct Teams(std::collections::BTreeMap<String, (Vec<u8>, BTreeSet<String>)>);

impl Teams {
    fn of(&self, who: &str) -> Option<&str> {
        let mut teams = self
            .0
            .iter()
            .filter(|(_, (_, members))| members.contains(who));
        let found = teams.next().map(|(name, _)| name.as_str());
        assert!(teams.next().is_none(), "一人只能在一队");
        found
    }

    fn look(&self, who: &str) -> String {
        let look = self.of(who).map(|team| self.0[team].0.clone());
        String::from_utf8_lossy(&look.unwrap_or_default()).into_owned()
    }

    fn replay(&mut self, frames: &[Frame]) {
        for frame in frames_with_id(frames, id::SET_PLAYER_TEAM) {
            let mut at = 0;
            let body = &frame.body;
            let varint = |at: &mut usize| {
                let mut value = 0;
                for shift in 0.. {
                    let byte = body[*at];
                    *at += 1;
                    value |= usize::from(byte & 0x7f) << (7 * shift);
                    if byte < 0x80 {
                        return value;
                    }
                }
                unreachable!()
            };
            let string = |at: &mut usize| {
                let len = varint(at);
                *at += len;
                String::from_utf8(body[*at - len..*at].to_vec()).unwrap()
            };
            let name = string(&mut at);
            let action = body[at];
            at += 1;
            // 成员列表在最后，参数当一整段看。 / Members come last; parameters stay one blob.
            let players = |from: usize| -> (usize, Vec<String>) {
                for start in from..body.len() {
                    let mut at = start;
                    let count = usize::from(body[at]);
                    at += 1;
                    let mut names = Vec::new();
                    while names.len() < count && at < body.len() {
                        let len = usize::from(body[at]);
                        let Some(text) = body.get(at + 1..at + 1 + len) else {
                            break;
                        };
                        names.push(String::from_utf8_lossy(text).into_owned());
                        at += 1 + len;
                    }
                    let known = |name: &String| ["Alice", "Bob", "Carol"].contains(&&**name);
                    if at == body.len() && names.len() == count && names.iter().all(known) {
                        return (start, names);
                    }
                }
                panic!("没有成员列表")
            };
            match action {
                0 => {
                    let (end, names) = players(at);
                    let look = body[at..end].to_vec();
                    let old = self.0.insert(name.clone(), (look, BTreeSet::new()));
                    assert!(old.is_none(), "队伍已经有了");
                    self.join(&name, names);
                }
                1 => assert!(self.0.remove(&name).is_some(), "没有这一队"),
                2 => self.0.get_mut(&name).unwrap().0 = body[at..].to_vec(),
                3 => self.join(&name, players(at).1),
                4 => {
                    for who in players(at).1 {
                        assert_eq!(self.of(&who), Some(&*name), "不在这一队，客户端会断开");
                        self.0.get_mut(&name).unwrap().1.remove(&who);
                    }
                }
                _ => unreachable!(),
            }
        }
    }

    fn join(&mut self, team: &str, names: Vec<String>) {
        for who in names {
            for (_, members) in self.0.values_mut() {
                members.remove(&who);
            }
            self.0.get_mut(team).expect("没有这一队").1.insert(who);
        }
    }
}

#[test]
fn name_tags_compose_with_teams_without_touching_the_scoreboard() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 648.5);
        let mut teams = Teams::default();
        let watch = |h: &mut Harness, teams: &mut Teams| {
            h.tick();
            h.tick();
            teams.replay(&bob.take_frames());
        };
        bob.take_frames();
        veil(&mut h, "tag", &alice, "VIP");
        veil(&mut h, "tag", &bob, "VIP");
        watch(&mut h, &mut teams);
        assert!(teams.look("Alice").contains("VIP"));
        assert_eq!(teams.of("Alice"), teams.of("Bob"), "内容一样共用一队");
        veil(&mut h, "tag", &bob, "MOD");
        watch(&mut h, &mut teams);
        assert_ne!(teams.of("Alice"), teams.of("Bob"));

        // 真队伍缺省就看得见隐身队友，队员各不相同时整队照真队伍显示。
        // A real team sees invisible teammates by default, so differing members leave it whole.
        for line in [
            "team add red",
            "team modify red prefix \"RED\"",
            "team join red Alice",
            "team join red Bob",
        ] {
            console(&mut h, line);
        }
        watch(&mut h, &mut teams);
        assert_eq!(
            (teams.of("Alice"), teams.of("Bob")),
            (Some("red"), Some("red"))
        );
        console(&mut h, "team modify red seeFriendlyInvisibles false");
        watch(&mut h, &mut teams);
        let look = teams.look("Alice");
        assert!(look.contains("VIP") && look.contains("RED"), "{look:?}");
        assert!(look.find("VIP") < look.find("RED"));
        assert_ne!(teams.of("Alice"), teams.of("Bob"));
        assert!(
            teams.of("Alice").unwrap().starts_with("red"),
            "列表照旧按队排"
        );
        // 后来的人收到同样的样子，存档里的计分板没动。
        // A newcomer gets the same view, and the saved scoreboard is untouched.
        let mut fresh = Teams::default();
        let board = h.global().scoreboard().clone();
        let frames = board.join_frames();
        fresh.replay(&super::super::harness::split_frames(&frames));
        assert_eq!(fresh.look("Alice"), look);
        assert_eq!(board.team_of("Alice"), Some("red"));
        assert_eq!(board.team_count(), 1);

        console(&mut h, "team leave Alice");
        watch(&mut h, &mut teams);
        assert!(!teams.look("Alice").contains("RED") && teams.look("Alice").contains("VIP"));
        console(&mut h, "team join red Alice");
        console(&mut h, "team remove red");
        watch(&mut h, &mut teams);
        assert!(teams.look("Alice").contains("VIP"));
        veil(&mut h, "untag", &alice, "");
        watch(&mut h, &mut teams);
        assert_eq!(teams.of("Alice"), None);

        // 碰撞规则服务端也认。 / The server honours the collision rule too.
        veil(&mut h, "tag", &alice, "VIP 1");
        watch(&mut h, &mut teams);
        assert!(!h.global().scoreboard().holders_can_push("Bob", "Alice"));
        assert!(h.global().scoreboard().holders_can_push("Bob", "Carol"));
        // 没有名牌的人照旧看真队伍。 / Someone without a tag still follows his real team.
        for line in [
            "team add solo",
            "team modify solo collisionRule never",
            "team join solo Carol",
        ] {
            console(&mut h, line);
        }
        assert!(!h.global().scoreboard().holders_can_push("Bob", "Carol"));
        console(&mut h, "team remove solo");
        h.leave(&alice);
        watch(&mut h, &mut teams);
        assert_eq!(teams.of("Alice"), None);
        finish(&mut h);
        h.tick();
        watch(&mut h, &mut teams);
        assert_eq!((teams.of("Bob"), teams.0.len()), (None, 0));
        assert!(!h.global().scoreboard().has_name_tags());
    }
}

#[test]
fn list_orders_and_hiding_by_uuid() {
    let _alone = alone();
    for threads in [0, 2] {
        let mut h = installed(threads);
        let alice = settle(&mut h, "Alice", 8.5);
        let bob = settle(&mut h, "Bob", 12.5);
        veil(&mut h, "misuse", &alice, "");
        bob.take_frames();
        veil(&mut h, "order", &alice, "7");
        let row = |order: u8| [&[0x40, 1][..], alice.uuid.as_bytes(), &[order]].concat();
        assert!(has(&bob.take_frames(), id::PLAYER_INFO_UPDATE, &row(7)));
        veil(&mut h, "order", &alice, "7");
        assert!(
            !has(&bob.take_frames(), id::PLAYER_INFO_UPDATE, &row(7)),
            "没变不发"
        );

        let (high, low) = alice.uuid.as_u64_pair();
        // 他自己不能藏自己。 / Nobody can be hidden from himself.
        heard();
        let own = crate::plugin::handle(alice.id);
        h.request(
            &alice,
            PlayRequest::unsigned_command(format!("veil from {own} {high} {low}")),
        );
        h.tick();
        assert_eq!(heard()[0].2, format!("{:?}", Err::<(), _>(Status::INVALID)));
        let me = crate::plugin::handle(bob.id);
        let by_uuid = |h: &mut Harness, what: &str| {
            let line = format!("veil {what} {me} {high} {low}");
            h.request(&bob, PlayRequest::unsigned_command(&line));
            for _ in 0..3 {
                h.tick();
            }
        };
        assert!(seen_by(&mut h, &alice, &bob));
        by_uuid(&mut h, "from");
        assert!(!seen_by(&mut h, &alice, &bob));
        // 不在线也藏得住：回来还是看不见。 / It also holds while he is offline.
        h.leave(&alice);
        h.tick();
        let again = h.join_uuid("Alice", alice.uuid);
        h.confirm_teleport(&again);
        h.load_player(&again);
        h.receive_all_chunks(&again);
        h.move_to(&again, 8.5, 8.5);
        h.tick();
        h.tick();
        assert!(seen_by(&mut h, &bob, &again));
        assert!(!seen_by(&mut h, &again, &bob));
        by_uuid(&mut h, "back");
        assert!(seen_by(&mut h, &again, &bob));
        veil(&mut h, "order", &again, "3");
        bob.take_frames();
        finish(&mut h);
        h.tick();
        h.tick();
        assert!(has(&bob.take_frames(), id::PLAYER_INFO_UPDATE, &row(0)));
    }
}
