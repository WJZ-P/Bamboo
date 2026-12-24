//! 两个人在插件窗口、商人、箱子和工作台之间乱点，监听器在每一种回调里随机开窗、关窗、给、拿、
//! 改格子、掉东西、弄死人、拦下、报错，每一步都把全世界的东西数一遍。
//!
//! Two players click at random through plugin windows, merchants, chests and crafting tables while
//! listeners open, close, give, take, edit, drop, kill, refuse and fail inside every callback. The
//! whole world is counted after each step.
use super::super::tests::Client;
use super::stage::{Stage, stage};
use super::*;
use bamboo_plugin::{Api, Event, EventData, ItemCopy, Slot, Status, Tag, Trade, abi};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientCommandKind, ContainerInput, HashedStack},
};
use std::sync::{
    Mutex,
    atomic::{AtomicI64, AtomicUsize, Ordering::SeqCst},
};

static DICE: AtomicI64 = AtomicI64::new(1);
/// 回调套回调到第几层。 / How deep callbacks are nested.
static DEPTH: AtomicUsize = AtomicUsize::new(0);
/// 监听器几次里插手一次：太勤的话合成和交易总被打断。
/// One in how many events a listener meddles with; too often and no craft or trade completes.
static CALM: AtomicI64 = AtomicI64::new(3);
/// 插件给出去的减去收走的，按 [`worth`] 折算。 / What plugins gave minus what they took.
static LEDGER: Mutex<[i64; 4]> = Mutex::new([0; 4]);
static TRACE: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn roll(sides: i64) -> i64 {
    let next = DICE
        .load(SeqCst)
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    DICE.store(next, SeqCst);
    (next >> 33).rem_euclid(sides)
}

/// 各样事情真的发生过几次，免得改着改着其实什么都没点到。
/// How often each thing really happened, so the search cannot quietly stop reaching anything.
static REACHED: Mutex<std::collections::BTreeMap<&str, usize>> =
    Mutex::new(std::collections::BTreeMap::new());

fn reached(what: &'static str) {
    *REACHED.lock().unwrap().entry(what).or_default() += 1;
}

fn note(line: String) {
    TRACE.lock().unwrap().push(line);
}

/// 交易三个绿宝石换一颗钻石，合成一根原木换四块木板，所以按这个折算以后总数不变。
/// Three emeralds buy a diamond and a log makes four planks, so these sums never change.
fn worth(item: i32, count: i32) -> [i64; 4] {
    let mut all = [0; 4];
    let (at, each) = match item {
        items::EMERALD => (0, 1),
        items::DIAMOND => (0, 3),
        items::OAK_PLANKS => (1, 1),
        items::OAK_LOG => (1, 4),
        items::DIRT => (2, 1),
        items::SADDLE => (3, 1),
        _ => return all,
    };
    all[at] = each * i64::from(count);
    all
}

fn book(item: i32, count: i32) {
    let mut ledger = LEDGER.lock().unwrap();
    for (sum, more) in ledger.iter_mut().zip(worth(item, count)) {
        *sum += more;
    }
}

fn anything() -> (i32, i32) {
    let kinds = [
        (items::EMERALD, 64),
        (items::DIAMOND, 64),
        (items::OAK_PLANKS, 64),
        (items::OAK_LOG, 64),
        (items::DIRT, 64),
        (items::SADDLE, 1),
    ];
    let (item, most) = kinds[roll(6) as usize];
    (item, roll(most) as i32 + 1)
}

const RULES: [u8; 4] = [
    abi::SLOT_FREE,
    abi::SLOT_PLACE,
    abi::SLOT_TAKE,
    abi::SLOT_LOCKED,
];

/// 第三、四种格子里的归插件，放不计数的东西。 / The plugin's own slots hold uncounted items.
fn fill(api: Api, slot: usize, put: &mut Vec<(i32, i32)>) -> Result<Slot, Status> {
    let rule = RULES[slot % 4];
    let item = if rule & abi::SLOT_PLACE == 0 {
        Some(api.new_item(items::GOLD_INGOT, 5)?)
    } else if roll(6) == 0 {
        let (item, count) = anything();
        put.push((item, count));
        Some(api.new_item(item, count)?)
    } else {
        None
    };
    Ok(Slot { item, rule })
}

fn open_window(api: Api, player: u64) -> Result<(), Status> {
    let mut put = Vec::new();
    let slots = (0..18)
        .map(|slot| fill(api, slot, &mut put))
        .collect::<Result<Vec<_>, _>>()?;
    let opened = api.open_window(
        player,
        bamboo_plugin::Window {
            title: r#""w""#,
            kind: abi::WINDOW_CHEST,
            flags: roll(4) as u8,
            slots: &slots,
            user: 1,
        },
    );
    note(format!("  open {opened:?} {put:?}"));
    // 先记账再开也一样：没开成就没给。 / Refused means nothing was handed over.
    opened?;
    for (item, count) in put {
        book(item, count);
    }
    Ok(())
}

fn open_merchant(api: Api, player: u64) -> Result<(), Status> {
    let offer = Trade {
        first: api.new_item(items::EMERALD, 3)?,
        second: None,
        result: api.new_item(items::DIAMOND, 1)?,
        max_uses: 40,
        experience: roll(3) as i32,
    };
    let opened = api.open_merchant(player, r#""m""#, &[offer], 2);
    note(format!("  merchant {opened:?}"));
    if opened.is_ok() {
        reached("merchant");
    }
    opened.map(|_| ())
}

/// 随便做一件事，结果如何都照实记账。 / Do one thing and book whatever it reports.
fn meddle(api: Api, player: u64, window: i32) -> Result<(), Status> {
    let whom = abi::DataTarget::player(player);
    match roll(13) {
        0 | 1 => open_window(api, player),
        2 => open_merchant(api, player),
        3 => {
            let closed = api.close_window(player, None);
            note(format!("  close {closed:?}"));
            closed
        }
        4 => api.close_window(player, Some(window)),
        5 => {
            let (item, _) = anything();
            let count = roll(200) as i32 + 1;
            let left = api.give_item(whom, api.new_item(item, 1)?, count, roll(4) as u8)?;
            note(format!("  gave {item} {count}, left {left}"));
            book(item, count - left);
            Ok(())
        }
        6 => {
            let (item, count) = anything();
            let taken = api.take_items(whom, api.new_item(item, 1)?, count, roll(2) as u8)?;
            note(format!("  took {item} {taken}"));
            book(item, -taken);
            Ok(())
        }
        7 | 8 => {
            let slot = [0, 1, 4, 5][roll(4) as usize];
            let old = match api.window_item(player, window, slot) {
                Ok(old) => Some(old.info(api)?),
                Err(Status::NOT_FOUND) => None,
                Err(error) => return Err(error),
            };
            let mut put = Vec::new();
            let cell = fill(api, slot as usize, &mut put)?;
            let edited = api.set_window_slots(player, window, &[(slot, cell)]);
            note(format!("  edit {slot} {edited:?} {put:?}"));
            edited?;
            reached("edit");
            if let Some(old) = old {
                book(old.id, -old.count);
            }
            for (item, count) in put {
                book(item, count);
            }
            Ok(())
        }
        9 => {
            let (item, count) = anything();
            let at = api.player(player)?;
            let at = abi::Location {
                dimension: at.dimension,
                x: at.x,
                y: at.y,
                z: at.z,
            };
            api.drop_item(at, api.new_item(item, count)?, None, None)?;
            note(format!("  dropped {item} {count}"));
            book(item, count);
            Ok(())
        }
        10 if roll(12) == 0 => {
            note("  kill".into());
            api.set_health(player, 0.0)
        }
        _ => Ok(()),
    }
}

/// 带名字的一堆：和原来的不能叠。 / A named stack, which does not merge with plain ones.
fn named(api: Api, item: i32, count: i32) -> Result<ItemCopy, Status> {
    let copy = api.new_item(item, count)?;
    copy.set_component(api, "minecraft:custom_name", &Tag::String("odd".into()))?;
    Ok(copy)
}

fn listen(api: Api, plugin: usize, e: &mut Event<'_>) -> Result<(), Status> {
    if DEPTH.fetch_add(1, SeqCst) >= 3 {
        DEPTH.fetch_sub(1, SeqCst);
        return Ok(());
    }
    let done = (|| {
        let player = e.player;
        let shown = format!("{:?}", e.data);
        note(format!(
            " to {plugin}: {}",
            shown.split_once("}, ").map_or(&*shown, |(_, rest)| rest)
        ));
        match e.data {
            // 木板也能做按钮、压力板，那些没法折算，一律拦下。
            // Planks also make buttons and plates, which have no fixed worth here, so refuse those.
            EventData::CraftResult(v) if v.item != items::OAK_PLANKS => {
                e.set_cancelled(true);
                return Ok(());
            }
            EventData::PrepareResult(v) if v.item == items::OAK_PLANKS && roll(2) == 0 => {
                return api.set_event_result(Some(named(api, items::OAK_PLANKS, 4)?));
            }
            EventData::CraftResult(v) if v.item == items::OAK_PLANKS => {
                reached("craft");
                if roll(3) == 0 {
                    return api.set_event_result(Some(named(api, items::OAK_PLANKS, 4)?));
                }
                if roll(6) == 0 {
                    return api.set_event_result(None);
                }
            }
            EventData::WindowClose(v) => {
                let mut read = Vec::new();
                for slot in [0, 1, 4, 5] {
                    if roll(3) == 0
                        && let Ok(item) = api.window_item(player, v.window, slot)
                    {
                        read.push(item.info(api)?);
                    }
                }
                note(format!("  closing {} reason {}", v.window, v.reason));
                if roll(3) != 0 {
                    // 关着的窗口读一格就算收走，所以不把编号给它。
                    // Reading a closing window collects the slot, so its number stays out of this.
                    _ = meddle(api, player, 0);
                }
                if roll(3) == 0 {
                    return Err(Status::REFUSED);
                }
                note(format!("  collected {read:?}"));
                for item in read {
                    reached("collect");
                    book(item.id, -item.count);
                }
                return Ok(());
            }
            _ => {}
        }
        let calm = CALM.load(SeqCst);
        if roll(calm * 2) == 0 {
            e.set_cancelled(true);
        } else if let EventData::PlayerTrade(_) = e.data {
            reached("trade");
        }
        if roll(calm) == 0 {
            let window = match e.data {
                EventData::WindowClick(v) => v.window,
                _ => 0,
            };
            _ = meddle(api, player, window);
        }
        if roll(calm * 3) == 0 {
            return Err(Status::REFUSED);
        }
        Ok(())
    })();
    DEPTH.fetch_sub(1, SeqCst);
    done
}

/// 每一种容器一个，箱子是双箱。 / One of each container, the chest a double one.
fn furnish(s: &mut Stage, c: &Client) -> Vec<BlockPos> {
    use mc_bamboo_blocks::BlockState;
    let base = BlockPos::containing(s.player(c).position());
    let r = s.player_region(c);
    let mut put = |x, z, state: u32| {
        let pos = base.offset(x, 0, z);
        r.chunks.set_block(pos, state);
        pos
    };
    let chest = BlockState(blocks::CHEST);
    let half = |kind| {
        use mc_bamboo_blocks::state::CHEST_TYPE;
        chest.with(CHEST_TYPE, kind).0
    };
    use mc_bamboo_blocks::state::ChestType;
    vec![
        put(1, 1, half(ChestType::Left)),
        put(2, 1, half(ChestType::Right)),
        put(-1, 1, blocks::BARREL),
        put(1, -1, blocks::CRAFTING_TABLE),
        put(-1, -1, blocks::SHULKER_BOX),
        put(0, 2, blocks::DISPENSER),
    ]
}

fn count(s: &mut Stage, c: &Client, places: &[BlockPos]) -> [i64; 4] {
    let mut all = s.stacks();
    let r = s.player_region(c);
    for &pos in places {
        if let Some(kind) = crate::command::slots::BlockContainer::at(r, pos) {
            all.extend((0..kind.slots() as i32).map(|slot| kind.item(r, pos, slot)));
        }
    }
    let mut sums = [0; 4];
    for stack in all.iter().filter(|stack| !stack.is_empty()) {
        for (sum, more) in sums.iter_mut().zip(worth(stack.item, stack.count)) {
            *sum += more;
        }
    }
    sums
}

fn click(s: &mut Stage, c: &Client) {
    let r = s.player_region(c);
    let (id, state, size) = r.menus.get(&c.id).map_or((0, 0, 46), |menu| {
        (menu.container_id, menu.state_id, menu.slot_count())
    });
    let container_id = if roll(40) == 0 { roll(200) as i32 } else { id };
    let state_id = if roll(4) == 0 {
        roll(5000) as i32
    } else {
        state
    };
    let input = [
        ContainerInput::Pickup,
        ContainerInput::Pickup,
        ContainerInput::QuickMove,
        ContainerInput::QuickMove,
        ContainerInput::Swap,
        ContainerInput::Clone,
        ContainerInput::Throw,
        ContainerInput::QuickCraft,
        ContainerInput::QuickCraft,
        ContainerInput::PickupAll,
    ][roll(10) as usize];
    let slot = match roll(14) {
        0 => -999,
        1 => roll(65536) as i32 - 32768,
        2..=5 => roll(6) as i32,
        _ => roll(size as i64) as i32,
    };
    let button = match roll(15) {
        0 => roll(256) as i32 - 128,
        1 => 40,
        2..=7 => roll(2) as i32,
        _ => roll(9) as i32,
    };
    send(s, c, container_id, state_id, slot, button, input);
}

fn send(
    s: &mut Stage,
    c: &Client,
    container_id: i32,
    state_id: i32,
    slot: i32,
    button: i32,
    input: ContainerInput,
) {
    note(format!(
        "click {} window {container_id} state {state_id} slot {slot} {button} {input:?}",
        c.id.0
    ));
    s.request(
        c,
        PlayRequest::ContainerClick {
            container_id,
            state_id,
            slot: slot as i16,
            button: button as i8,
            input,
            changed_slots: Default::default(),
            carried: HashedStack::Empty,
        },
    );
}

/// 接下来几步想点什么：摆木头合成、拿成品、和商人成交。纯乱点几乎碰不到这些。
/// What to click over the next steps: lay out logs and take the result, or trade. Clicks at random
/// hardly ever get there.
fn plan(s: &mut Stage, c: &Client) -> Vec<(i32, i32, ContainerInput)> {
    let take = [
        (0, ContainerInput::Pickup),
        (0, ContainerInput::QuickMove),
        (roll(9) as i32, ContainerInput::Swap),
        (40, ContainerInput::Swap),
        (roll(2) as i32, ContainerInput::Throw),
    ][roll(5) as usize];
    let r = s.player_region(c);
    let logs = r.players[&c.id].inventory.slots[9..45]
        .iter()
        .position(|stack| stack.item == items::OAK_LOG && !stack.is_empty());
    let menu = r.menus.get(&c.id);
    if menu.is_some_and(|menu| menu.merchant.is_some()) {
        s.request(c, PlayRequest::SelectTrade { slot: 0 });
        return vec![(2, take.0, take.1)];
    }
    // 自己的背包从 9 号开始，工作台是 10 号。 / Storage starts at 9, at 10 in a crafting table.
    let storage = match menu {
        None => 9,
        Some(menu) if menu.slot_count() == 46 && menu.station.is_some() => 10,
        Some(_) => return Vec::new(),
    };
    let Some(logs) = logs else { return Vec::new() };
    let logs = logs as i32 + storage;
    let mut steps = vec![(0, take.0, take.1), (0, take.0, take.1)];
    steps.push((logs, 0, ContainerInput::Pickup));
    steps.extend(vec![(1, 1, ContainerInput::Pickup); roll(3) as usize + 1]);
    steps.push((logs, 0, ContainerInput::Pickup));
    steps
}

fn run(threads: usize, seed: i64, steps: usize) {
    DICE.store(seed * 7919 + 1, SeqCst);
    DEPTH.store(0, SeqCst);
    CALM.store([3, 30][(seed % 2) as usize], SeqCst);
    *LEDGER.lock().unwrap() = [0; 4];
    TRACE.lock().unwrap().clear();
    let kinds = [
        abi::WINDOW_CLICK,
        abi::WINDOW_CLOSE,
        abi::INVENTORY_CLICK,
        abi::INVENTORY_DRAG,
        abi::CONTAINER_OPEN,
        abi::CONTAINER_CLOSE,
        abi::CONTAINER_CHANGE,
        abi::ITEM_DROP,
        abi::PLAYER_TRADE,
        abi::TRADE_SELECT,
        abi::PREPARE_RESULT,
        abi::CRAFT_RESULT,
    ];
    let mut s = stage(threads, &kinds, listen);
    let guests = [s.guest("Guest"), s.guest("Other")];
    let places = furnish(&mut s, &guests[0]);
    for c in &guests {
        for (slot, item, count) in [
            (9, items::DIAMOND, 64),
            (10, items::DIRT, 33),
            (11, items::EMERALD, 64),
            (12, items::OAK_LOG, 40),
            (36, items::EMERALD, 7),
            (37, items::SADDLE, 1),
            (45, items::DIRT, 12),
        ] {
            s.give(c, slot, item, count);
        }
    }
    let mut plans = [Vec::new(), Vec::new()];
    let start = count(&mut s, &guests[0], &places);
    for step in 0..steps {
        let who = roll(2) as usize;
        let c = &guests[who];
        note(format!("step {step}"));
        if s.player(c).health.is_dead_or_dying() {
            if roll(3) == 0 {
                note(format!("respawn {}", c.id.0));
                let action = ClientCommandKind::PerformRespawn;
                s.request(c, PlayRequest::ClientCommand { action });
            }
        } else if let Some((slot, button, input)) = plans[who].pop().filter(|_| roll(12) != 0) {
            let r = s.player_region(c);
            let (id, state) = r
                .menus
                .get(&c.id)
                .map_or((0, 0), |menu| (menu.container_id, menu.state_id));
            send(&mut s, c, id, state, slot, button, input);
        } else {
            match roll(19) {
                0 => {
                    let pos = places[roll(places.len() as i64) as usize];
                    note(format!("block {pos:?} for {}", c.id.0));
                    let r = s.player_region(c);
                    crate::menu::open_block(r, c.id, pos);
                }
                1 | 2 => {
                    let player = crate::plugin::handle(c.id);
                    let r = s.player_region(c);
                    let slots = (0..9)
                        .map(|slot| mc_bamboo_plugin::WindowCell {
                            item: ItemStack::empty(),
                            rule: RULES[slot % 4],
                        })
                        .collect();
                    let window = mc_bamboo_plugin::Window {
                        title: mc_bamboo_protocol::text::Component::text("w"),
                        kind: abi::WINDOW_CHEST,
                        lock_inventory: roll(4) == 0,
                        report_inventory: true,
                        settle_on_close: false,
                        cells: slots,
                        user: 3,
                    };
                    note(format!("window for {}", c.id.0));
                    let plugin = roll(2) as usize;
                    crate::plugin::scoped(r, |_, call, _| {
                        use mc_bamboo_plugin::StacksContext as _;
                        call.open_window(plugin, player, window)
                    });
                }
                3 => {
                    let container_id = s.window(c).unwrap_or(0);
                    note(format!("client closes {container_id} of {}", c.id.0));
                    s.request(c, PlayRequest::ContainerClose { container_id });
                }
                4 => s.request(c, PlayRequest::SelectTrade { slot: 0 }),
                5 => {
                    let offer = mc_bamboo_plugin::Trade {
                        first: ItemStack::new(items::EMERALD, 3),
                        second: ItemStack::empty(),
                        result: ItemStack::new(items::DIAMOND, 1),
                        max_uses: 40,
                        experience: 1,
                    };
                    note(format!("merchant for {}", c.id.0));
                    let player = crate::plugin::handle(c.id);
                    crate::plugin::scoped(s.player_region(c), |_, call, _| {
                        use mc_bamboo_plugin::StacksContext as _;
                        let title = mc_bamboo_protocol::text::Component::text("m");
                        call.open_merchant(roll(2) as usize, player, title, vec![offer], 2)
                    });
                    plans[who] = plan(&mut s, c);
                }
                6 | 7 => plans[who] = plan(&mut s, c),
                _ => click(&mut s, c),
            }
        }
        if step % 40 == 0 && !s.player(c).health.is_dead_or_dying() {
            for (item, count) in [(items::OAK_LOG, 9), (items::EMERALD, 15)] {
                let r = s.player_region(c);
                let inventory = &mut r.players.get_mut(&c.id).unwrap().inventory;
                let left = inventory.receive(ItemStack::new(item, count), false);
                book(item, count - left.count.max(0));
            }
        }
        s.tick();
        let ledger = *LEDGER.lock().unwrap();
        let now = count(&mut s, &guests[0], &places);
        let want: Vec<_> = start.iter().zip(ledger).map(|(a, b)| a + b).collect();
        if now[..] != want[..] {
            let trace = TRACE.lock().unwrap();
            let from = trace.len().saturating_sub(40);
            panic!(
                "threads {threads} seed {seed} step {step}: {now:?} instead of {want:?}\n{}",
                trace[from..].join("\n")
            );
        }
        if step % 50 == 0 {
            TRACE.lock().unwrap().clear();
        }
    }
}

#[test]
fn meddling_listeners_never_change_the_totals() {
    REACHED.lock().unwrap().clear();
    for threads in [0, 2] {
        for seed in 0..4 {
            run(threads, seed, 600);
        }
    }
    let all = REACHED.lock().unwrap().clone();
    println!("{all:?}");
    for what in ["merchant", "trade", "craft", "edit", "collect"] {
        assert!(all.contains_key(what), "{what} never happened: {all:?}");
    }
}

/// 找新问题时手动多跑一些。 / More seeds, run by hand when hunting.
#[test]
#[ignore = "long search, run by hand"]
fn meddling_listeners_long_search() {
    let from: i64 = std::env::var("SEED").map_or(100, |seed| seed.parse().unwrap());
    for seed in from..from + 300 {
        run((seed / 2 % 2 * 2) as usize, seed, 600);
    }
    println!("{:?}", REACHED.lock().unwrap());
}
