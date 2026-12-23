use super::super::tests::Client;
use super::stage::{Stage, stage};
use super::*;
use bamboo_plugin::{EventData, Slot, Status, abi};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::items;
use mc_bamboo_plugin::{Context as _, StacksContext as _, WindowCell};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientCommandKind, ContainerInput, HashedStack},
    text::Component,
};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering::SeqCst},
};

const OPEN: [u16; 2] = [abi::WINDOW_CLICK, abi::WINDOW_CLOSE];

fn cell(item: i32, count: i32, rule: u8) -> WindowCell {
    WindowCell {
        item: if count == 0 {
            ItemStack::empty()
        } else {
            ItemStack::new(item, count)
        },
        rule,
    }
}

/// 一行箱子：每种规则各两格，前一格有东西。 / One row: two slots per rule, the first one filled.
fn mixed() -> Vec<WindowCell> {
    let mut cells = vec![
        cell(items::DIAMOND, 5, abi::SLOT_LOCKED),
        cell(0, 0, abi::SLOT_LOCKED),
        cell(items::DIAMOND, 7, abi::SLOT_TAKE),
        cell(0, 0, abi::SLOT_TAKE),
        cell(items::DIAMOND, 9, abi::SLOT_PLACE),
        cell(0, 0, abi::SLOT_PLACE),
        cell(items::DIAMOND, 11, abi::SLOT_FREE),
        cell(0, 0, abi::SLOT_FREE),
    ];
    cells.push(cell(0, 0, abi::SLOT_LOCKED));
    cells
}

fn spec(cells: Vec<WindowCell>) -> mc_bamboo_plugin::Window {
    mc_bamboo_plugin::Window {
        title: Component::text("w"),
        kind: abi::WINDOW_CHEST,
        lock_inventory: false,
        report_inventory: true,
        settle_on_close: false,
        cells,
        user: 77,
    }
}

fn open(s: &mut Stage, c: &Client, plugin: usize, cells: Vec<WindowCell>) -> i32 {
    s.call(c, |api, p| api.open_window(plugin, p, spec(cells)))
        .unwrap()
}

fn click(s: &mut Stage, c: &Client, slot: i32, button: i32, input: ContainerInput) {
    let r = s.player_region(c);
    let (container_id, state_id) = r
        .menus
        .get(&c.id)
        .map_or((0, 0), |menu| (menu.container_id, menu.state_id));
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
    s.tick();
}

fn carried(s: &mut Stage, c: &Client) -> (i32, i32) {
    let r = s.player_region(c);
    r.menus.get(&c.id).map_or((0, 0), |menu| {
        let stack = menu.carried();
        if stack.is_empty() {
            (0, 0)
        } else {
            (stack.item, stack.count)
        }
    })
}

fn contents(s: &mut Stage, c: &Client) -> Vec<i32> {
    let r = s.player_region(c);
    crate::menu::window::held(&r.menus[&c.id])[1..]
        .iter()
        .map(|stack| if stack.is_empty() { 0 } else { stack.count })
        .collect()
}

const PICK: ContainerInput = ContainerInput::Pickup;

#[test]
fn slot_rules_decide_what_moves() {
    for threads in [0, 2] {
        let mut s = stage(threads, &OPEN, |_, _, _| Ok(()));
        let c = s.guest("Guest");
        s.give(&c, 36, items::DIAMOND, 20);
        open(&mut s, &c, 0, mixed());
        let all = s.total(items::DIAMOND);
        assert_eq!(all, 20 + 5 + 7 + 9 + 11);
        // 只看和只放的拿不起来。 / Locked and place-only slots do not give.
        for slot in [0, 4] {
            for (button, input) in [
                (0, PICK),
                (1, PICK),
                (0, ContainerInput::QuickMove),
                (8, ContainerInput::Swap),
                (40, ContainerInput::Swap),
                (0, ContainerInput::Throw),
                (1, ContainerInput::Throw),
            ] {
                click(&mut s, &c, slot, button, input);
                assert_eq!(carried(&mut s, &c), (0, 0), "{slot} {input:?}");
                assert_eq!(
                    contents(&mut s, &c)[slot as usize],
                    [5, 0, 0, 0, 9][slot as usize]
                );
            }
        }
        // 快捷栏第一格换到只看的格子里：不动。 / Swapping the hotbar into a locked slot is refused.
        click(&mut s, &c, 0, 0, ContainerInput::Swap);
        assert_eq!(s.slot(&c, 36), (items::DIAMOND, 20));
        // 拿起 20 个，往各格放。 / Pick up all twenty and try to put them down.
        click(&mut s, &c, 9 + 27, 0, PICK);
        assert_eq!(carried(&mut s, &c), (items::DIAMOND, 20));
        for slot in [0, 1, 3] {
            click(&mut s, &c, slot, 0, PICK);
            click(&mut s, &c, slot, 1, PICK);
            assert_eq!(carried(&mut s, &c), (items::DIAMOND, 20), "{slot}");
        }
        click(&mut s, &c, 4, 1, PICK);
        click(&mut s, &c, 5, 1, PICK);
        click(&mut s, &c, 7, 1, PICK);
        assert_eq!(contents(&mut s, &c), [5, 0, 7, 0, 10, 1, 11, 1, 0]);
        // 拿着同样的东西点只能拿的格子，把里面的叠到手上。 / Take-only gives onto a matching cursor.
        click(&mut s, &c, 2, 0, PICK);
        assert_eq!(carried(&mut s, &c), (items::DIAMOND, 24));
        // 双击收集只从能拿的格子收。 / A double click gathers from takeable slots only.
        click(&mut s, &c, 8, 0, ContainerInput::PickupAll);
        assert_eq!(contents(&mut s, &c), [5, 0, 0, 0, 10, 1, 0, 0, 0]);
        assert_eq!(carried(&mut s, &c), (items::DIAMOND, 36));
        // 拖动只落进能放的格子。 / A drag only lands in slots that take items.
        for (slot, button) in [(-999, 0), (0, 1), (1, 1), (3, 1), (5, 1), (7, 1), (-999, 2)] {
            click(&mut s, &c, slot, button, ContainerInput::QuickCraft);
        }
        assert_eq!(contents(&mut s, &c), [5, 0, 0, 0, 10, 19, 0, 18, 0]);
        // Shift 从背包进窗口，也只进能放的格子，不叠进只看的那格。
        // Shift from the inventory fills only slots that take items, not the locked icon.
        s.give(&c, 36, items::DIAMOND, 40);
        click(&mut s, &c, 9 + 27, 0, ContainerInput::QuickMove);
        assert_eq!(contents(&mut s, &c), [5, 0, 0, 0, 50, 19, 0, 18, 0]);
        assert_eq!(s.total(items::DIAMOND), all + 40);
        // 关掉：只看和只能拿的归插件，别的回背包。 / On close only the player's part returns.
        let id = s.window(&c).unwrap();
        s.request(&c, PlayRequest::ContainerClose { container_id: id });
        s.tick();
        assert_eq!(s.window(&c), None);
        assert_eq!(s.total(items::DIAMOND), all + 40 - 5);
    }
}

#[test]
fn a_locked_inventory_only_receives() {
    let mut s = stage(0, &OPEN, |_, _, _| Ok(()));
    let c = s.guest("Guest");
    s.give(&c, 36, items::DIRT, 20);
    let mut window = spec(mixed());
    window.lock_inventory = true;
    s.call(&c, |api, p| api.open_window(0, p, window)).unwrap();
    for (button, input) in [
        (0, PICK),
        (0, ContainerInput::QuickMove),
        (1, ContainerInput::Throw),
        (3, ContainerInput::Swap),
    ] {
        click(&mut s, &c, 36, button, input);
        assert_eq!(s.slot(&c, 36), (items::DIRT, 20));
    }
    // 把锁住的东西换进窗口也不行。 / Swapping a locked item into the window fails as well.
    click(&mut s, &c, 7, 0, ContainerInput::Swap);
    assert_eq!(s.slot(&c, 36), (items::DIRT, 20));
    click(&mut s, &c, 6, 0, PICK);
    click(&mut s, &c, 37, 0, PICK);
    assert_eq!(s.slot(&c, 37), (items::DIAMOND, 11));
    click(&mut s, &c, 2, 0, ContainerInput::QuickMove);
    assert_eq!(s.total(items::DIAMOND), 5 + 7 + 9 + 11);
}

#[test]
fn clicks_reach_only_the_opener_and_can_be_refused() {
    type Click = (usize, i32, i32, i32, u32, u64);
    static SEEN: Mutex<Vec<Click>> = Mutex::new(Vec::new());
    static CLOSED: Mutex<Vec<(usize, u64, u32)>> = Mutex::new(Vec::new());
    static REFUSE: AtomicI32 = AtomicI32::new(0);
    for threads in [0, 2] {
        SEEN.lock().unwrap().clear();
        CLOSED.lock().unwrap().clear();
        REFUSE.store(0, SeqCst);
        let mut s = stage(threads, &OPEN, |_, plugin, e| {
            match e.data {
                EventData::WindowClick(v) => {
                    let row = (plugin, v.slot, v.input, v.button, v.region, v.user);
                    SEEN.lock().unwrap().push(row);
                    if REFUSE.load(SeqCst) != 0 {
                        e.set_cancelled(true);
                    }
                }
                EventData::WindowClose(v) => {
                    CLOSED.lock().unwrap().push((plugin, v.user, v.reason));
                }
                _ => {}
            }
            Ok(())
        });
        let c = s.guest("Guest");
        s.give(&c, 9, items::DIRT, 3);
        s.give(&c, 36, items::DIAMOND, 3);
        open(&mut s, &c, 1, mixed());
        click(&mut s, &c, 0, 1, PICK);
        click(&mut s, &c, 9, 0, ContainerInput::QuickMove);
        click(&mut s, &c, 36, 0, PICK);
        click(&mut s, &c, -999, 1, PICK);
        for (slot, button) in [(-999, 0), (7, 1), (-999, 2)] {
            click(&mut s, &c, slot, button, ContainerInput::QuickCraft);
        }
        let (pick, shift, drag) = (
            PICK as i32,
            ContainerInput::QuickMove as i32,
            ContainerInput::QuickCraft as i32,
        );
        assert_eq!(
            std::mem::take(&mut *SEEN.lock().unwrap()),
            [
                (1, 0, pick, 1, abi::CLICK_WINDOW, 77),
                (1, 9, shift, 0, abi::CLICK_INVENTORY, 77),
                (1, 0, pick, 0, abi::CLICK_INVENTORY, 77),
                (1, -1, pick, 1, abi::CLICK_OUTSIDE, 77),
                (1, 7, drag, 1, abi::CLICK_WINDOW, 77),
            ]
        );
        // 拦下的点击什么都不动。 / A refused click moves nothing.
        REFUSE.store(1, SeqCst);
        let (before, held) = (contents(&mut s, &c), carried(&mut s, &c));
        for (slot, button, input) in [
            (6, 0, PICK),
            (6, 0, ContainerInput::QuickMove),
            (6, 1, ContainerInput::Throw),
            (6, 2, ContainerInput::Swap),
            (-999, 0, PICK),
        ] {
            click(&mut s, &c, slot, button, input);
        }
        assert_eq!((contents(&mut s, &c), carried(&mut s, &c)), (before, held));
        assert_eq!(SEEN.lock().unwrap().len(), 5);
        s.call(&c, |api, p| api.close_window(0, p, None)).unwrap();
        assert_eq!(*CLOSED.lock().unwrap(), [(1, 77, abi::CLOSED_BY_PLUGIN)]);
    }
}

#[test]
fn only_items_read_while_closing_belong_to_the_plugin() {
    static FAIL: AtomicI32 = AtomicI32::new(0);
    static KEPT: AtomicI64 = AtomicI64::new(0);
    for threads in [0, 2] {
        let mut s = stage(threads, &OPEN, |api, _, e| {
            let EventData::WindowClose(v) = e.data else {
                return Ok(());
            };
            // 5 号空着，6 号是玩家的。 / Slot five is empty, six is the player's.
            assert_eq!(
                api.window_item(v.player, v.window, 5).err(),
                Some(Status::NOT_FOUND)
            );
            assert_eq!(
                api.window_item(v.player, v.window, 9).err(),
                Some(Status::INVALID)
            );
            assert_eq!(
                api.window_item(v.player, v.window + 1, 6).err(),
                Some(Status::NOT_FOUND)
            );
            let item = api.window_item(v.player, v.window, 6)?.info(api)?;
            // 再读一次还是同一份。 / Reading again is the same stack.
            assert_eq!(
                api.window_item(v.player, v.window, 6)?.info(api)?.count,
                item.count
            );
            // 关着的时候改不了也开不了新的。 / Nothing can be edited or opened meanwhile.
            let edit = api.set_window_slots(v.player, v.window, &[(6, Slot::EMPTY)]);
            assert_eq!(edit, Err(Status::NOT_FOUND));
            if FAIL.load(SeqCst) != 0 {
                return Err(Status::REFUSED);
            }
            KEPT.fetch_add(i64::from(item.count), SeqCst);
            Ok(())
        });
        let c = s.guest("Guest");
        for fail in [0, 1] {
            FAIL.store(fail, SeqCst);
            KEPT.store(0, SeqCst);
            open(&mut s, &c, 0, mixed());
            let before = s.total(items::DIAMOND);
            s.call(&c, |api, p| api.close_window(0, p, None)).unwrap();
            let kept = KEPT.load(SeqCst);
            assert_eq!(kept, if fail == 0 { 11 } else { 0 });
            assert_eq!(s.total(items::DIAMOND), before - 5 - 7 - kept);
        }
        s.world.plugins.as_ref().unwrap().hooks.disable();
    }
}

/// 每条会关窗的路：光标上有东西、窗口里有玩家放的东西，前后总数一样。
/// Every way a window closes, with a stack on the cursor and the player's items inside.
#[test]
fn no_way_of_closing_duplicates_or_loses_items() {
    static REASON: AtomicI32 = AtomicI32::new(-1);
    static LEAVING: AtomicBool = AtomicBool::new(false);
    static SAVED: Mutex<[i64; 2]> = Mutex::new([0; 2]);
    for threads in [0, 2] {
        for full in [false, true] {
            for how in [
                "client", "plugin", "id", "replaced", "chest", "death", "far", "nether", "leave",
                "stop", "disabled",
            ] {
                REASON.store(-1, SeqCst);
                LEAVING.store(how == "leave", SeqCst);
                let kinds = [abi::WINDOW_CLICK, abi::WINDOW_CLOSE, abi::PLAYER_QUIT];
                let mut s = stage(threads, &kinds, |api, plugin, e| {
                    if let EventData::WindowClick(v) = e.data {
                        assert!(v.slot != 1, "on purpose");
                    } else if let EventData::WindowClose(v) = e.data {
                        assert_eq!(plugin, 0);
                        REASON.store(v.reason as i32, SeqCst);
                    } else if plugin == 0 && LEAVING.load(SeqCst) {
                        // 退出事件时背包里已经是最后的样子，接着就存档。
                        // At the quit event the inventory is final and gets saved next.
                        let count = |id| {
                            let sample = api.new_item(id, 1)?;
                            let (held, _) =
                                api.count_items(abi::DataTarget::player(e.player), sample)?;
                            Ok::<_, Status>(i64::from(held))
                        };
                        *SAVED.lock().unwrap() = [count(items::DIAMOND)?, count(items::DIRT)?];
                    }
                    Ok(())
                });
                let c = s.guest("Guest");
                let far = s.guest("Remote");
                s.move_to(&far, 408.5, 8.5);
                s.receive_all_chunks(&far);
                let id = open(&mut s, &c, 0, mixed());
                click(&mut s, &c, 6, 0, PICK);
                click(&mut s, &c, 7, 1, PICK);
                assert_eq!(carried(&mut s, &c), (items::DIAMOND, 10));
                if full {
                    for slot in (9..46).filter(|slot| *slot != 40) {
                        s.give(&c, slot, items::DIRT, 64);
                    }
                }
                let (gems, dirt) = (s.total(items::DIAMOND), s.total(items::DIRT));
                let mut mine = 5 + 7;
                let mut reason = abi::CLOSED_GONE;
                match how {
                    "client" => {
                        s.request(&c, PlayRequest::ContainerClose { container_id: id });
                        reason = abi::CLOSED_BY_PLAYER;
                    }
                    "plugin" | "id" => {
                        let id = (how == "id").then_some(id);
                        s.call(&c, |api, p| api.close_window(0, p, id)).unwrap();
                        // 返回时已经退回来了。 / Everything is back by the time it returns.
                        assert_eq!(s.total(items::DIAMOND), gems - 12);
                        reason = abi::CLOSED_BY_PLUGIN;
                    }
                    "replaced" => {
                        open(&mut s, &c, 1, mixed());
                        mine -= 5 + 7 + 9 + 11;
                        reason = abi::CLOSED_REPLACED;
                    }
                    "chest" => {
                        let pos = BlockPos::containing(s.player(&c).position()).offset(1, 0, 0);
                        let r = s.player_region(&c);
                        r.chunks.set_block(pos, mc_bamboo_data::blocks::BARREL);
                        assert!(crate::menu::open_block(r, c.id, pos));
                        reason = abi::CLOSED_REPLACED;
                    }
                    "death" => {
                        s.call(&c, |api, p| api.set_health(p, 0.0)).unwrap();
                        for _ in 0..3 {
                            s.tick();
                        }
                        // 重生会清背包，留在里面的就没了。 / Respawning wipes what stayed inside.
                        let action = ClientCommandKind::PerformRespawn;
                        s.request(&c, PlayRequest::ClientCommand { action });
                        for _ in 0..8 {
                            s.tick();
                        }
                        assert!(!s.player(&c).health.is_dead_or_dying());
                    }
                    "far" | "nether" => {
                        s.request(&c, PlayRequest::unsigned_command(format!("go {how}")));
                        for _ in 0..64 {
                            s.tick();
                        }
                        assert_eq!(s.player(&c).dim.index() == 1, how == "nether");
                    }
                    "leave" => s.leave(&c),
                    "stop" => s.world.report_everyone_leaving(),
                    _ => {
                        // 回调里 panic，插件当场停用，下一刻窗口关掉。
                        // A panic in the callback disables the plugin; the window closes next tick.
                        click(&mut s, &c, 1, 1, PICK);
                        reason = u32::MAX;
                    }
                }
                s.tick();
                s.tick();
                let case = format!("{how}, full {full}, threads {threads}");
                let [gone, gone_dirt] = std::mem::take(&mut *SAVED.lock().unwrap());
                assert_eq!(s.total(items::DIRT) + gone_dirt, dirt, "{case}");
                if how == "leave" && !full {
                    // 放得下的都赶在存档前回了背包，没有掉在地上。
                    // Whatever fits made it into the inventory before the save, not onto the ground.
                    assert_eq!(gone, gems - mine, "{case}");
                }
                assert_eq!(s.total(items::DIAMOND) + gone, gems - mine, "{case}");
                assert_eq!(REASON.load(SeqCst), reason as i32, "{case}");
            }
        }
    }
}

fn slots(count: usize, slot: Slot) -> Vec<Slot> {
    vec![slot; count]
}

fn window<'a>(slots: &'a [Slot], user: u64) -> bamboo_plugin::Window<'a> {
    bamboo_plugin::Window {
        title: r#""next""#,
        kind: abi::WINDOW_CHEST,
        flags: 0,
        slots,
        user,
    }
}

const FREE: Slot = Slot {
    item: None,
    rule: abi::SLOT_FREE,
};

/// 点击里开窗、关窗，关窗里再开窗。 / Opening and closing from click and close callbacks.
#[test]
fn windows_opened_inside_callbacks_wait_their_turn() {
    static NEXT: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    static CLOSED: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());
    for threads in [0, 2] {
        CLOSED.lock().unwrap().clear();
        let mut s = stage(threads, &OPEN, |api, _, e| {
            match e.data {
                EventData::WindowClick(v) => {
                    NEXT.lock().unwrap().clear();
                    match v.slot {
                        // 开两个，后一个算数，前一个里的东西还回来。 / Two opens: the latter counts.
                        7 => {
                            let item = api.new_item(items::EMERALD, 4)?;
                            let put = [Slot {
                                item: Some(item),
                                ..FREE
                            }];
                            for user in [1, 2] {
                                let mut cells = slots(9, FREE);
                                cells[0] = put[0];
                                let id = api.open_window(v.player, window(&cells, user))?;
                                // 还没换上去也能读能改。 / A waiting window reads and edits already.
                                assert_eq!(api.window_item(v.player, id, 0)?.info(api)?.count, 4);
                                api.set_window_slots(v.player, id, &[(1, put[0])])?;
                                NEXT.lock().unwrap().push(id);
                            }
                        }
                        5 => {
                            let id = api.open_window(v.player, window(&slots(9, FREE), 3))?;
                            api.close_window(v.player, Some(id))?;
                            assert_eq!(
                                api.close_window(v.player, Some(id)),
                                Err(Status::NOT_FOUND)
                            );
                        }
                        _ => {
                            api.close_window(v.player, Some(v.window))?;
                            assert_eq!(
                                api.window_item(v.player, v.window, 0).err(),
                                Some(Status::NOT_FOUND)
                            );
                        }
                    }
                }
                EventData::WindowClose(v) => {
                    CLOSED.lock().unwrap().push((v.user, v.reason));
                    let again = api.open_window(v.player, window(&slots(9, FREE), 9));
                    assert_eq!(again, Err(Status::REFUSED));
                    if matches!(v.user, 2 | 77) {
                        api.close_window(v.player, None)?;
                    }
                }
                _ => {}
            }
            Ok(())
        });
        let c = s.guest("Guest");
        s.give(&c, 36, items::DIAMOND, 20);
        let first = open(&mut s, &c, 0, mixed());
        let all = s.total(items::DIAMOND);
        // 先关掉的那次点击照做：拿起来的 11 个会退回背包。
        // The click that opens still happens: what it picks up goes back to the inventory.
        click(&mut s, &c, 5, 0, PICK);
        assert_eq!(s.window(&c), Some(first));
        assert_eq!(
            std::mem::take(&mut *CLOSED.lock().unwrap()),
            [(3, abi::CLOSED_BY_PLUGIN)]
        );
        click(&mut s, &c, 7, 0, ContainerInput::Swap);
        let next = NEXT.lock().unwrap()[1];
        assert_eq!(s.window(&c), Some(next));
        assert_eq!(
            std::mem::take(&mut *CLOSED.lock().unwrap()),
            [(1, abi::CLOSED_REPLACED), (77, abi::CLOSED_REPLACED)]
        );
        assert_eq!(s.total(items::DIAMOND), all - 12);
        assert_eq!(s.total(items::EMERALD), 16);
        // 自己关自己的那次点击不再做。 / A click whose callback closed the window does nothing.
        click(&mut s, &c, 0, 0, PICK);
        assert_eq!(s.window(&c), None);
        assert_eq!(
            std::mem::take(&mut *CLOSED.lock().unwrap()),
            [(2, abi::CLOSED_BY_PLUGIN)]
        );
        assert_eq!(s.total(items::EMERALD), 16);
        assert_eq!(s.total(items::DIAMOND), all - 12);
    }
}

/// 乱点：任意格、任意键、旧版本号、别的窗口号，回调里随机拦、开、关，丢东西也随机拦。
/// Garbage clicks on any slot with any button, stale state and wrong windows, while callbacks
/// randomly refuse, open and close and throws are refused at random.
#[test]
fn random_clicks_never_change_the_totals() {
    static DICE: AtomicI64 = AtomicI64::new(1);
    fn roll(sides: i64) -> i64 {
        let next = DICE
            .load(SeqCst)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        DICE.store(next, SeqCst);
        (next >> 33).rem_euclid(sides)
    }
    for threads in [0, 2] {
        for seed in 0..3 {
            DICE.store(seed + 1, SeqCst);
            let kinds = [abi::WINDOW_CLICK, abi::WINDOW_CLOSE, abi::ITEM_DROP];
            let mut s = stage(threads, &kinds, |api, _, e| {
                match e.data {
                    EventData::WindowClick(v) => match roll(12) {
                        0 => _ = e.set_cancelled(true),
                        1 => _ = api.open_window(v.player, window(&slots(9, FREE), 1))?,
                        2 => api.close_window(v.player, None)?,
                        3 => return Err(Status::REFUSED),
                        _ => {}
                    },
                    EventData::ItemDrop(_) => _ = e.set_cancelled(roll(2) == 0),
                    _ => {}
                }
                Ok(())
            });
            let guests = [s.guest("Guest"), s.guest("Other")];
            for c in &guests {
                for (slot, item, count) in [
                    (9, items::DIAMOND, 64),
                    (10, items::DIRT, 33),
                    (36, items::DIAMOND, 5),
                    (37, items::DIAMOND_SWORD, 1),
                    (45, items::DIRT, 12),
                    (20, items::BUNDLE, 1),
                ] {
                    s.give(c, slot, item, count);
                }
            }
            let kinds = [
                items::DIAMOND,
                items::DIRT,
                items::DIAMOND_SWORD,
                items::BUNDLE,
            ];
            let mut before = kinds.map(|item| s.total(item));
            for step in 0..700 {
                let c = &guests[roll(2) as usize];
                if s.window(c).is_none() {
                    let rules = [
                        abi::SLOT_FREE,
                        abi::SLOT_PLACE,
                        abi::SLOT_FREE,
                        abi::SLOT_LOCKED,
                    ];
                    let cells = (0..27).map(|slot| cell(0, 0, rules[slot % 4])).collect();
                    open(&mut s, c, 0, cells);
                }
                let r = s.player_region(c);
                let menu = &r.menus[&c.id];
                let (id, state) = (menu.container_id, menu.state_id);
                let id = if roll(30) == 0 { roll(200) as i32 } else { id };
                let state = if roll(4) == 0 {
                    roll(5000) as i32
                } else {
                    state
                };
                let input = [
                    PICK,
                    PICK,
                    ContainerInput::QuickMove,
                    ContainerInput::Swap,
                    ContainerInput::Clone,
                    ContainerInput::Throw,
                    ContainerInput::QuickCraft,
                    ContainerInput::QuickCraft,
                    ContainerInput::PickupAll,
                ][roll(9) as usize];
                let slot = match roll(12) {
                    0 => -999,
                    1 => roll(65536) as i32 - 32768,
                    _ => roll(63) as i32,
                };
                let button = if roll(15) == 0 {
                    roll(256) as i32 - 128
                } else {
                    roll(9) as i32
                };
                send(&mut s, c, id, state, slot, button, input);
                let mut now = kinds.map(|item| s.total(item));
                // 收纳袋会把东西吃进去，袋里的也算。 / Items may have moved into a bundle.
                for (at, item) in kinds.iter().enumerate() {
                    now[at] += bundled(&s, *item);
                }
                if step == 0 {
                    before = now;
                }
                assert_eq!(
                    now, before,
                    "seed {seed} step {step} {slot} {button} {input:?}"
                );
            }
            for c in &guests {
                s.call(c, |api, p| api.close_window(0, p, None)).unwrap();
            }
            let now: Vec<_> = kinds
                .iter()
                .map(|&item| s.total(item) + bundled(&s, item))
                .collect();
            assert_eq!(now, before);
        }
    }
}

/// 收纳袋里装着的。 / What bundles hold.
fn bundled(s: &Stage, item: i32) -> i64 {
    s.stacks()
        .iter()
        .filter(|stack| stack.item == items::BUNDLE)
        .flat_map(mc_bamboo_protocol::components::bundle::item_copies)
        .filter(|stack| stack.item == item)
        .map(|stack| i64::from(stack.count))
        .sum()
}

#[test]
fn an_anvil_window_reads_what_is_typed() {
    let mut s = stage(0, &OPEN, |_, _, _| Ok(()));
    let c = s.guest("Guest");
    let mut window = spec(vec![
        cell(items::PAPER, 1, abi::SLOT_LOCKED),
        cell(0, 0, abi::SLOT_LOCKED),
        cell(items::PAPER, 1, abi::SLOT_LOCKED),
    ]);
    window.kind = abi::WINDOW_ANVIL;
    let id = s.call(&c, |api, p| api.open_window(0, p, window)).unwrap();
    s.request(
        &c,
        PlayRequest::RenameItem {
            name: "hello".into(),
        },
    );
    s.tick();
    s.call(&c, |api, p| {
        assert_eq!(api.window_text(0, p, id).as_deref(), Ok("hello"));
        assert_eq!(api.window_text(1, p, id), Err(Status::NOT_FOUND));
        assert_eq!(api.window_text(0, p, id + 1), Err(Status::NOT_FOUND));
    });
    click(&mut s, &c, 2, 0, PICK);
    assert_eq!(carried(&mut s, &c), (0, 0));
    let id = open(&mut s, &c, 0, mixed());
    s.call(&c, |api, p| {
        assert_eq!(api.window_text(0, p, id), Err(Status::INVALID));
    });
}

#[test]
fn a_merchant_window_takes_payment_and_gives_the_result() {
    static SEEN: Mutex<Vec<(usize, u64, i32, i32)>> = Mutex::new(Vec::new());
    static REFUSE: AtomicI32 = AtomicI32::new(0);
    for threads in [0, 2] {
        SEEN.lock().unwrap().clear();
        REFUSE.store(0, SeqCst);
        let kinds = [abi::PLAYER_TRADE, abi::WINDOW_CLOSE];
        let mut s = stage(threads, &kinds, |_, plugin, e| {
            if let EventData::PlayerTrade(v) = e.data {
                assert_eq!(v.merchant, 0);
                SEEN.lock().unwrap().push((plugin, v.user, v.index, v.uses));
                e.set_cancelled(REFUSE.load(SeqCst) != 0);
            }
            Ok(())
        });
        let c = s.guest("Guest");
        s.give(&c, 36, items::EMERALD, 30);
        s.give(&c, 37, items::BOOK, 2);
        let trade = |second: i32, uses| mc_bamboo_plugin::Trade {
            first: ItemStack::new(items::EMERALD, 3),
            second: if second == 0 {
                ItemStack::empty()
            } else {
                ItemStack::new(items::BOOK, second)
            },
            result: ItemStack::new(items::DIAMOND, 1),
            max_uses: uses,
            experience: 0,
        };
        let offers = vec![trade(0, 4), trade(1, 9)];
        let title = Component::text("m");
        let id = s
            .call(&c, |api, p| api.open_merchant(1, p, title, offers, 55))
            .unwrap();
        assert_eq!(s.window(&c), Some(id));
        s.request(&c, PlayRequest::SelectTrade { slot: 0 });
        s.tick();
        assert_eq!(s.total(items::EMERALD), 30);
        // 拦下：钱货都不动。 / Refused: neither side moves.
        REFUSE.store(1, SeqCst);
        click(&mut s, &c, 2, 0, PICK);
        assert_eq!((s.total(items::EMERALD), s.total(items::DIAMOND)), (30, 0));
        REFUSE.store(0, SeqCst);
        SEEN.lock().unwrap().clear();
        click(&mut s, &c, 2, 0, PICK);
        assert_eq!((s.total(items::EMERALD), s.total(items::DIAMOND)), (27, 1));
        // 只有开窗的插件看得到 `user`。 / Only the opening plugin sees `user`.
        assert_eq!(*SEEN.lock().unwrap(), [(0, 0, 0, 0), (1, 55, 0, 0)]);
        // Shift 连着换，换满次数就停。 / Shift trades until the offer is used up.
        click(&mut s, &c, 2, 0, ContainerInput::QuickMove);
        assert_eq!((s.total(items::EMERALD), s.total(items::DIAMOND)), (18, 4));
        click(&mut s, &c, 2, 0, ContainerInput::QuickMove);
        assert_eq!((s.total(items::EMERALD), s.total(items::DIAMOND)), (18, 4));
        // 两种付款。 / Two payments.
        s.request(&c, PlayRequest::SelectTrade { slot: 1 });
        s.tick();
        click(&mut s, &c, 2, 0, ContainerInput::QuickMove);
        assert_eq!(
            (
                s.total(items::EMERALD),
                s.total(items::BOOK),
                s.total(items::DIAMOND)
            ),
            (12, 0, 6)
        );
        s.request(&c, PlayRequest::SelectTrade { slot: 0 });
        s.tick();
        s.request(&c, PlayRequest::ContainerClose { container_id: id });
        s.tick();
        assert_eq!(s.window(&c), None);
        assert_eq!((s.total(items::EMERALD), s.total(items::DIAMOND)), (12, 6));
    }
}

/// 两个人各开一个窗口互相照着改，像面对面交易。 / Two mirrored windows, as in a trade screen.
#[test]
fn two_mirrored_windows_keep_every_item() {
    static WINDOWS: Mutex<Vec<(u64, i32)>> = Mutex::new(Vec::new());
    for threads in [0, 2] {
        let mut s = stage(threads, &OPEN, |_, _, _| Ok(()));
        let guests = [s.guest("Guest"), s.guest("Other")];
        for (c, item) in guests.iter().zip([items::DIAMOND, items::EMERALD]) {
            s.give(c, 36, item, 40);
            let mut cells = vec![cell(0, 0, abi::SLOT_FREE); 4];
            cells.resize(9, cell(0, 0, abi::SLOT_LOCKED));
            let id = open(&mut s, c, 0, cells);
            WINDOWS
                .lock()
                .unwrap()
                .push((crate::plugin::handle(c.id), id));
        }
        let windows = std::mem::take(&mut *WINDOWS.lock().unwrap());
        for c in &guests {
            click(&mut s, c, 36, 0, ContainerInput::QuickMove);
        }
        // 把对方放的照样子摆出来，只看。 / Show the other side's offer as locked copies.
        s.call(&guests[0], |api, _| {
            for (at, &(p, id)) in windows.iter().enumerate() {
                let (other, from) = windows[1 - at];
                let stack = api.window_item(0, other, from, 0).unwrap();
                let show = WindowCell {
                    item: stack,
                    rule: abi::SLOT_LOCKED,
                };
                api.set_window_slots(0, p, id, vec![(5, show)]).unwrap();
            }
        });
        click(&mut s, &guests[0], 5, 0, ContainerInput::QuickMove);
        assert_eq!(s.total(items::EMERALD), 80);
        for c in &guests {
            s.call(c, |api, p| api.close_window(0, p, None)).unwrap();
        }
        assert_eq!(s.total(items::DIAMOND), 40);
        assert_eq!(s.total(items::EMERALD), 40);
    }
}

#[test]
fn wrong_owners_places_and_arguments_are_refused() {
    let mut s = stage(2, &OPEN, |_, _, _| Ok(()));
    let c = s.guest("Guest");
    let far = s.guest("Remote");
    s.move_to(&far, 408.5, 8.5);
    s.receive_all_chunks(&far);
    let stranger = crate::plugin::handle(far.id);
    let id = open(&mut s, &c, 0, mixed());
    s.call(&c, |api, p| {
        // 别的岛上的人。 / A player on another island.
        assert_eq!(
            api.open_window(0, stranger, spec(mixed())),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(api.close_window(0, stranger, None), Err(Status::NOT_OWNED));
        assert_eq!(api.window_item(0, stranger, id, 0), Err(Status::NOT_OWNED));
        let title = Component::text("m");
        assert_eq!(
            api.open_merchant(0, stranger, title.clone(), Vec::new(), 0),
            Err(Status::NOT_OWNED)
        );
        // 别的插件的窗口：读不了、改不了，关得掉。 / Another plugin's window can only be closed.
        assert_eq!(api.window_item(1, p, id, 0), Err(Status::NOT_FOUND));
        let edit = vec![(0, cell(0, 0, abi::SLOT_FREE))];
        assert_eq!(
            api.set_window_slots(1, p, id, edit.clone()),
            Err(Status::NOT_FOUND)
        );
        // 坏格子整批不改。 / One bad slot refuses the whole batch.
        let mut bad = edit;
        bad.push((9, cell(0, 0, abi::SLOT_FREE)));
        assert_eq!(api.set_window_slots(0, p, id, bad), Err(Status::INVALID));
        assert_eq!(api.window_item(0, p, id, 0).unwrap().count, 5);
        assert_eq!(api.window_item(0, p, id, -1), Err(Status::INVALID));
        // 第一种付款超过一组收不了。 / A first payment above one stack cannot be charged.
        let offer = mc_bamboo_plugin::Trade {
            first: ItemStack::new(items::EGG, 17),
            second: ItemStack::empty(),
            result: ItemStack::new(items::DIAMOND, 1),
            max_uses: 1,
            experience: 0,
        };
        assert_eq!(
            api.open_merchant(0, p, title, vec![offer], 0),
            Err(Status::INVALID)
        );
        assert_eq!(api.close_window(0, p, Some(id + 7)), Err(Status::NOT_FOUND));
        api.close_window(1, p, Some(id)).unwrap();
        assert_eq!(api.window_item(0, p, id, 0), Err(Status::NOT_FOUND));
    });
    // 死人开不了。 / The dead cannot open one.
    s.call(&c, |api, p| {
        api.set_health(p, 0.0).unwrap();
        assert_eq!(api.open_window(0, p, spec(mixed())), Err(Status::REFUSED));
    });
}

/// `InventoryClick` 里关掉箱子或自己的窗口：这一下不做，客户端收到真的背包。
/// Closing a chest or one's own window inside `InventoryClick` voids the click and resyncs.
#[test]
fn closing_inside_an_inventory_click_voids_it() {
    let mut s = stage(2, &[abi::INVENTORY_CLICK], |api, plugin, e| {
        if plugin == 0 {
            api.close_window(e.player, None)?;
        }
        Ok(())
    });
    let c = s.guest("Guest");
    let pos = BlockPos::containing(s.player(&c).position()).offset(1, 0, 0);
    s.give(&c, 9, items::DIAMOND, 20);
    for own in [true, false] {
        if own {
            open(&mut s, &c, 0, vec![cell(0, 0, abi::SLOT_FREE); 27]);
        } else {
            let r = s.player_region(&c);
            r.chunks.set_block(pos, mc_bamboo_data::blocks::BARREL);
            assert!(crate::menu::open_block(r, c.id, pos));
        }
        c.take_frames();
        click(&mut s, &c, 27, 0, ContainerInput::QuickMove);
        assert_eq!(s.window(&c), None);
        assert_eq!(s.slot(&c, 9), (items::DIAMOND, 20));
        let content = mc_bamboo_data::packets::play::clientbound::CONTAINER_SET_CONTENT;
        assert!(
            c.take_frames().iter().any(|frame| frame.id == content),
            "{own}"
        );
    }
}

/// 开着窗口时自动存盘，接着服务器崩了：玩家重进拿回自己放的和光标上的，插件放进来的和它读过的
/// 不给，插件那边可能有记录，再给就是两份。窗口带「关窗才入账」时读过的照还。
///
/// An autosave with the window open, then a crash: on rejoining the player gets back what he put in
/// and what was on his cursor, but nothing the plugin put in or has read, since the plugin may have
/// it on record and that would make two. A window that settles on close returns what was read.
#[test]
fn a_crash_with_a_window_open_returns_the_players_items_once() {
    use super::super::tests::{D6TempDir, Harness};
    let tmp = D6TempDir::new("crash-with-a-window-open");
    let world = || {
        super::stage::stage_on(
            || Harness::new_islands_with_save(2, &tmp.0, 2),
            &OPEN,
            |_, _, _| Ok(()),
        )
    };
    let save = |s: &mut Stage, c: &Client| {
        let uuid = s.player(c).uuid;
        s.world.save_all_players();
        // 开头等写盘写完。 / Starts by waiting for the write.
        s.tick();
        let file = crate::save_session::load_player_bytes(&tmp.0, uuid.as_bytes());
        (uuid, file.unwrap())
    };
    let gold = items::GOLD_INGOT;
    for (read, full, settle) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let mut s = world();
        let c = s.guest("Guest");
        s.give(&c, 36, items::DIAMOND, 20);
        s.give(&c, 37, items::DIRT, 64);
        s.give(&c, 38, gold, 6);
        let id = s
            .call(&c, |api, p| {
                let mut window = spec(mixed());
                window.settle_on_close = settle;
                api.open_window(0, p, window)
            })
            .unwrap();
        // 6 号格是插件给的 11 颗，玩家再放 3 颗；土放进空格 40 块，光标上留 24 块。
        // Slot six holds eleven of the plugin's diamonds and three more go on top; forty dirt go
        // into an empty slot and twenty-four stay on the cursor.
        click(&mut s, &c, 36, 0, PICK);
        for _ in 0..3 {
            click(&mut s, &c, 6, 1, PICK);
        }
        click(&mut s, &c, 36, 0, PICK);
        click(&mut s, &c, 38, 0, ContainerInput::QuickMove);
        click(&mut s, &c, 37, 0, PICK);
        for _ in 0..40 {
            click(&mut s, &c, 7, 1, PICK);
        }
        assert_eq!(contents(&mut s, &c), [5, 0, 7, 0, 9, 6, 14, 40, 0]);
        if read {
            let item = s.call(&c, |api, p| api.window_item(0, p, id, 7)).unwrap();
            assert_eq!(item.count, 40);
            // 插件自己放的 11 颗读不读都是它的。 / The plugin's own eleven stay its own either way.
            let item = s.call(&c, |api, p| api.window_item(0, p, id, 6)).unwrap();
            assert_eq!(item.count, 14);
        }
        if full {
            for slot in (9..46).filter(|slot| *slot != 36) {
                s.give(&c, slot, items::STONE, 64);
            }
        }
        let (uuid, file) = save(&mut s, &c);
        // 没崩：照常关窗，各还各的，再存就没有这一项了。
        // Without a crash the window closes as usual and the next save has no such entry.
        s.call(&c, |api, p| api.close_window(0, p, None)).unwrap();
        assert_eq!(s.total(items::DIRT), 64);
        assert!(crate::menu::window::outside_items(s.player_region(&c), c.id).is_empty());
        drop(s);

        let mut s = world();
        let c = s.join_uuid_with_files("Guest", uuid, Some(file), None);
        for _ in 0..4 {
            s.tick();
        }
        let recorded = read && !settle;
        let at = format!("read {read} full {full} settle {settle}");
        let dirt = if recorded { 24 } else { 64 };
        assert_eq!(s.total(items::DIRT), dirt, "{at}");
        // 钻石一读，这一种就全算插件知道了，玩家放进去的 3 颗也不还。
        // Reading the diamonds marks the whole kind as known, the player's three included.
        let diamonds = if recorded { 17 } else { 20 };
        assert_eq!(s.total(items::DIAMOND), diamonds, "{at}");
        assert_eq!(s.total(gold), 6, "{at}");
        let held = s
            .player(&c)
            .inventory
            .slots
            .iter()
            .filter(|stack| stack.item == items::DIRT)
            .map(|stack| stack.count)
            .sum::<i32>();
        assert_eq!(i64::from(held), if full { 0 } else { dirt });
        // 还过以后再存再进，不会再来一份。 / Saving and joining again brings no second copy.
        let (uuid, file) = save(&mut s, &c);
        drop(s);
        let mut s = world();
        s.join_uuid_with_files("Guest", uuid, Some(file), None);
        s.tick();
        assert_eq!(s.total(items::DIRT), i64::from(held));
    }
}

/// 插件收走、换掉、再放进来以后，算玩家的件数还是对的。
/// The player's share stays right after the plugin takes, swaps and adds items.
#[test]
fn edits_keep_the_players_share_apart() {
    let mut s = stage(0, &OPEN, |_, _, _| Ok(()));
    let c = s.guest("Guest");
    s.give(&c, 36, items::DIRT, 30);
    let id = open(&mut s, &c, 0, vec![cell(0, 0, abi::SLOT_FREE); 9]);
    let share = |s: &mut Stage| -> i32 {
        crate::menu::window::outside_items(s.player_region(&c), c.id)
            .iter()
            .map(|stack| stack.count)
            .sum()
    };
    let edit = |s: &mut Stage, slot, count, rule| {
        s.call(&c, |api, p| {
            api.set_window_slots(0, p, id, vec![(slot, cell(items::DIRT, count, rule))])
        })
        .unwrap();
    };
    click(&mut s, &c, 36, 0, ContainerInput::QuickMove);
    assert_eq!(share(&mut s), 30);
    // 插件加 12 块，再收走 10 块：先算收玩家的。 / Twelve added, then ten taken off the player's.
    edit(&mut s, 1, 12, abi::SLOT_FREE);
    assert_eq!(share(&mut s), 30);
    edit(&mut s, 0, 20, abi::SLOT_FREE);
    assert_eq!(share(&mut s), 20);
    // 锁上的归插件。 / A locked slot belongs to the plugin.
    edit(&mut s, 0, 20, abi::SLOT_LOCKED);
    assert_eq!(share(&mut s), 0);
    edit(&mut s, 1, 0, abi::SLOT_FREE);
    // 收干净以后重新算。 / Once cleared, counting starts afresh.
    s.give(&c, 36, items::DIRT, 5);
    click(&mut s, &c, 36, 0, ContainerInput::QuickMove);
    assert_eq!(share(&mut s), 5);
}

/// `InventoryClick` 里弄死了人：背包已经掉过了，手里的东西不能再放进去，不然重生时就没了。
/// Killed inside `InventoryClick`: the inventory has dropped already, so the cursor must not go
/// into it, where respawning would wipe it.
#[test]
fn dying_inside_an_inventory_click_loses_nothing() {
    static KILL: AtomicBool = AtomicBool::new(false);
    for threads in [0, 2] {
        KILL.store(false, SeqCst);
        let mut s = stage(threads, &[abi::INVENTORY_CLICK], |api, plugin, e| {
            if plugin == 0 && KILL.load(SeqCst) {
                api.set_health(e.player, 0.0)?;
            }
            Ok(())
        });
        let c = s.guest("Guest");
        s.give(&c, 9, items::DIAMOND, 20);
        click(&mut s, &c, 9, 0, PICK);
        KILL.store(true, SeqCst);
        click(&mut s, &c, 20, 0, PICK);
        KILL.store(false, SeqCst);
        let action = ClientCommandKind::PerformRespawn;
        s.request(&c, PlayRequest::ClientCommand { action });
        for _ in 0..8 {
            s.tick();
        }
        assert!(!s.player(&c).health.is_dead_or_dying());
        assert_eq!(s.total(items::DIAMOND), 20);
    }
}
