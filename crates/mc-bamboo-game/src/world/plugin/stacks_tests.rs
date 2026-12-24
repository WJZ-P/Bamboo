use super::super::tests::Client;
use super::stage::{Stage, stage};
use super::*;
use bamboo_plugin::{EventData, Status, abi};
use mc_bamboo_blocks::entity::EntityKind;
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items, registries::menu};
use mc_bamboo_plugin::{Context as _, EntitiesContext as _, StacksContext as _};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ContainerInput, HashedStack},
};
use std::sync::{
    Mutex,
    atomic::{AtomicI32, AtomicUsize, Ordering::SeqCst},
};

fn sample(item: i32) -> ItemStack {
    ItemStack::new(item, 1)
}

fn block(s: &Stage, c: &Client, x: i32) -> BlockPos {
    BlockPos::containing(s.player(c).position()).offset(x, 0, 0)
}

fn at(pos: BlockPos) -> abi::DataTarget {
    let pos = abi::BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    };
    abi::DataTarget::block_entity(0, pos)
}

/// 方块容器里这种物品有几件。 / Copies of an item inside a block container.
fn stored(s: &mut Stage, c: &Client, pos: BlockPos, item: i32) -> i32 {
    let r = s.player_region(c);
    let Some(kind) = crate::command::slots::BlockContainer::at(r, pos) else {
        return 0;
    };
    (0..kind.slots() as i32)
        .map(|slot| kind.item(r, pos, slot))
        .filter(|stack| stack.item == item && !stack.is_empty())
        .map(|stack| stack.count)
        .sum()
}

fn click(s: &mut Stage, c: &Client, slot: i32, button: i32, input: ContainerInput) {
    let r = s.player_region(c);
    let (container_id, state_id) = r
        .menus
        .get(&c.id)
        .map_or((0, 0), |menu| (menu.container_id, menu.state_id));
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

#[test]
fn giving_and_taking_accounts_for_every_item() {
    for threads in [0, 2] {
        let mut s = stage(threads, &[], |_, _, _| Ok(()));
        let c = s.guest("Guest");
        let me = |p| abi::DataTarget::player(p);
        s.give(&c, 45, items::DIAMOND, 60);
        s.give(&c, 5, items::DIRT, 1);
        s.call(&c, |api, p| {
            let gem = sample(items::DIAMOND);
            // 36 格，副手还能叠 4 个。 / Thirty-six slots and four more onto the off hand.
            assert_eq!(api.count_items(me(p), &gem), Ok((60, 36 * 64 + 4)));
            assert_eq!(api.give_item(me(p), &gem, 100, false, false), Ok(0));
            assert_eq!(api.count_items(me(p), &gem), Ok((160, 36 * 64 + 4 - 100)));
            // 名字不一样的不算同一种。 / A renamed stack is another kind.
            let mut named = gem.clone();
            named.added.push((
                mc_bamboo_data::registries::data_component_type::REPAIR_COST,
                vec![1],
            ));
            assert_eq!(api.count_items(me(p), &named).map(|(held, _)| held), Ok(0));
            assert_eq!(api.take_items(me(p), &named, 5, false), Ok(0));
            assert_eq!(api.take_items(me(p), &gem, 161, true), Ok(0));
            assert_eq!(api.take_items(me(p), &gem, 200, false), Ok(160));
            // 护甲格不给也不拿。 / Armor slots neither receive nor give.
            assert_eq!(api.take_items(me(p), &sample(items::DIRT), 1, false), Ok(0));
        });
        assert_eq!(s.total(items::DIAMOND), 0);
        // 只剩 10 个位置。 / Room for ten.
        for slot in 9..45 {
            s.give(&c, slot, items::DIRT, 64);
        }
        s.give(&c, 20, items::DIAMOND, 54);
        s.call(&c, |api, p| {
            let gem = sample(items::DIAMOND);
            assert_eq!(api.count_items(me(p), &gem), Ok((54, 10)));
            assert_eq!(api.give_item(me(p), &gem, 11, true, false), Ok(11));
            assert_eq!(api.count_items(me(p), &gem), Ok((54, 10)));
            assert_eq!(api.give_item(me(p), &gem, 13, false, false), Ok(3));
            assert_eq!(api.count_items(me(p), &gem), Ok((64, 0)));
            // 放不下的掉在脚边。 / The rest drops at the feet.
            assert_eq!(api.give_item(me(p), &gem, 130, false, true), Ok(0));
        });
        s.tick();
        assert_eq!(s.total(items::DIAMOND), 64 + 130);
        // 一件不放但要掉：全掉。 / All-or-nothing with drop puts everything on the ground.
        s.call(&c, |api, p| {
            assert_eq!(
                api.take_items(me(p), &sample(items::DIAMOND), 4, true),
                Ok(4)
            );
            assert_eq!(
                api.give_item(me(p), &sample(items::DIAMOND), 5, true, true),
                Ok(0)
            );
            assert_eq!(api.count_items(me(p), &sample(items::DIAMOND)), Ok((60, 4)));
        });
        s.tick();
        assert_eq!(s.total(items::DIAMOND), 60 + 130 + 5);
        s.call(&c, |api, p| {
            api.set_health(p, 0.0).unwrap();
            let gem = sample(items::DIAMOND);
            assert_eq!(
                api.give_item(me(p), &gem, 1, false, true),
                Err(Status::REFUSED)
            );
        });
    }
}

#[test]
fn block_containers_follow_their_own_slot_rules() {
    let mut s = stage(2, &[], |_, _, _| Ok(()));
    let c = s.guest("Guest");
    let far = s.guest("Remote");
    s.move_to(&far, 408.5, 8.5);
    s.receive_all_chunks(&far);
    let kinds = [
        (blocks::BARREL, items::DIAMOND, 27 * 64),
        (blocks::HOPPER, items::EGG, 5 * 16),
        // 熔炉：煤进材料格和燃料格，钻石只进材料格。 / Coal fits input and fuel, diamonds only input.
        (blocks::FURNACE, items::COAL, 128),
        (blocks::FURNACE, items::DIAMOND, 64),
        (blocks::BREWING_STAND, items::DIAMOND, 0),
        (blocks::SHULKER_BOX, items::SHULKER_BOX, 0),
        (blocks::CHISELED_BOOKSHELF, items::BOOK, 6),
        (blocks::CHISELED_BOOKSHELF, items::DIAMOND, 0),
    ];
    for (index, (state, item, room)) in kinds.into_iter().enumerate() {
        let pos = block(&s, &c, 1).offset(0, 1 + index as i32, 0);
        let r = s.player_region(&c);
        r.chunks.set_block(pos, state);
        crate::plugin::scoped(r, |_, api, _| {
            entity_block(api, pos, state);
        });
        s.tick();
        assert_eq!(
            s.player_region(&c).chunks.block(pos),
            Some(state),
            "{index}"
        );
        s.call(&c, |api, _| {
            let sample = sample(item);
            assert_eq!(api.count_items(at(pos), &sample), Ok((0, room)), "{index}");
            assert_eq!(
                api.give_item(at(pos), &sample, room + 3, false, false),
                Ok(3),
                "{index}"
            );
            assert_eq!(api.count_items(at(pos), &sample), Ok((room, 0)), "{index}");
            assert_eq!(api.take_items(at(pos), &sample, room + 1, true), Ok(0));
            assert_eq!(api.take_items(at(pos), &sample, room + 1, false), Ok(room));
        });
        assert_eq!(stored(&mut s, &c, pos, item), 0);
    }
    let pos = block(&s, &c, 1).offset(0, 1, 0);
    // 放不下的掉在容器上面。 / What does not fit drops on top of the container.
    s.call(&c, |api, _| {
        let gem = sample(items::DIAMOND);
        assert_eq!(
            api.give_item(at(pos), &gem, 27 * 64 + 5, false, true),
            Ok(0)
        );
    });
    assert_eq!(stored(&mut s, &c, pos, items::DIAMOND), 27 * 64);
    assert_eq!(s.total(items::DIAMOND), 5);
    // 整个世界借着时哪里都行，岛上只认自己的。 / The world scope reaches everything, an island its own.
    let gem = sample(items::DIAMOND);
    assert_eq!(
        s.call_world(|api| api.count_items(at(pos), &gem)),
        Ok((27 * 64, 0))
    );
    s.call(&far, |api, _| {
        assert_eq!(api.count_items(at(pos), &gem), Err(Status::NOT_OWNED));
        assert_eq!(
            api.give_item(at(pos), &gem, 1, false, false),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(
            api.take_items(
                abi::DataTarget::player(crate::plugin::handle(c.id)),
                &gem,
                1,
                false
            ),
            Err(Status::NOT_OWNED)
        );
    });
    s.call(&c, |api, p| {
        let nothing = at(pos.offset(0, 30, 0));
        assert_eq!(api.count_items(nothing, &gem), Err(Status::NOT_FOUND));
        assert_eq!(
            api.count_items(abi::DataTarget::entity(p), &gem),
            Err(Status::INVALID)
        );
    });
}

fn entity_block(api: &mut Call<'_, '_>, pos: BlockPos, state: u32) {
    let pos = abi::BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    };
    let _ = api.write_block(0, pos, 0);
    assert_eq!(api.write_block(0, pos, u64::from(state)), Status::OK);
}

/// 双箱从哪一半给都是一整个；开着的人马上看到，点的时候不多不少。
/// Either half of a double chest is the whole; two viewers and a plugin share it without loss.
#[test]
fn a_shared_double_chest_keeps_every_item() {
    use mc_bamboo_blocks::{
        BlockState,
        state::{CHEST_TYPE, ChestType, HORIZONTAL_FACING},
    };
    use mc_bamboo_core::Direction;
    type Change = (i32, i32, i32, i32, i32);
    static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());
    for threads in [0, 2] {
        CHANGES.lock().unwrap().clear();
        let mut s = stage(threads, &[abi::CONTAINER_CHANGE], |api, plugin, e| {
            if let EventData::ContainerChange(v) = e.data
                && plugin == 0
            {
                let row = (
                    v.slot,
                    v.before.id,
                    v.before.count,
                    v.after.id,
                    v.after.count,
                );
                CHANGES.lock().unwrap().push(row);
                // 0 是变之前，1 是变之后。 / Index zero is before, one after.
                for (index, item) in [v.before, v.after].into_iter().enumerate() {
                    let copy = api
                        .event_item_copy(index as u32)
                        .and_then(|copy| copy.info(api));
                    match copy {
                        Ok(copy) => assert_eq!((copy.id, copy.count), (item.id, item.count)),
                        Err(status) => assert_eq!((status, item.count), (Status::NOT_FOUND, 0)),
                    }
                }
                assert_eq!(e.set_cancelled(true), Status::INVALID);
                assert_eq!(api.set_event_item_copies(&[]), Err(Status::UNAVAILABLE));
            }
            Ok(())
        });
        let guests = [s.guest("Guest"), s.guest("Other")];
        let c = &guests[0];
        let pos = block(&s, c, 1).offset(0, 1, 0);
        let half = |kind: ChestType| {
            let chest = BlockState(blocks::CHEST);
            chest
                .with(HORIZONTAL_FACING, Direction::North)
                .with(CHEST_TYPE, kind)
                .0
        };
        let halves = [
            (pos, half(ChestType::Left)),
            (pos.offset(1, 0, 0), half(ChestType::Right)),
        ];
        let r = s.player_region(c);
        for (pos, state) in halves {
            r.chunks.set_block(pos, state);
        }
        let gem = sample(items::DIAMOND);
        s.call(c, |api, _| {
            assert_eq!(api.count_items(at(halves[0].0), &gem), Ok((0, 54 * 64)));
            assert_eq!(
                api.give_item(at(halves[1].0), &gem, 40 * 64, false, false),
                Ok(0)
            );
            assert_eq!(
                api.count_items(at(halves[0].0), &gem),
                Ok((40 * 64, 14 * 64))
            );
        });
        for c in &guests {
            assert!(crate::menu::open_block(s.player_region(c), c.id, pos));
        }
        assert!(CHANGES.lock().unwrap().is_empty());
        click(&mut s, &guests[0], 0, 0, ContainerInput::Pickup);
        click(&mut s, &guests[1], 0, 0, ContainerInput::Pickup);
        click(&mut s, &guests[1], 1, 0, ContainerInput::QuickMove);
        assert_eq!(
            std::mem::take(&mut *CHANGES.lock().unwrap()),
            [(0, items::DIAMOND, 64, 0, 0), (1, items::DIAMOND, 64, 0, 0)]
        );
        s.call(c, |api, _| {
            assert_eq!(api.take_items(at(pos), &gem, 100, true), Ok(100));
            assert_eq!(api.give_item(at(pos), &gem, 7, false, false), Ok(0));
        });
        click(&mut s, &guests[0], 53, 1, ContainerInput::Pickup);
        for c in &guests {
            let id = s.window(c).unwrap();
            s.request(c, PlayRequest::ContainerClose { container_id: id });
        }
        s.tick();
        let inside = stored(&mut s, c, halves[0].0, items::DIAMOND)
            + stored(&mut s, c, halves[1].0, items::DIAMOND);
        assert_eq!(
            s.total(items::DIAMOND) + i64::from(inside),
            40 * 64 - 100 + 7
        );
        assert_eq!(*CHANGES.lock().unwrap(), [(53, 0, 0, items::DIAMOND, 1)]);
    }
}

#[test]
fn dropped_items_can_have_a_single_owner() {
    for threads in [0, 2] {
        let mut s = stage(threads, &[], |_, _, _| Ok(()));
        let c = s.guest("Guest");
        let spot = s.player(&c).position();
        let here = abi::Location {
            dimension: 0,
            x: spot.x,
            y: spot.y + 1.0,
            z: spot.z,
        };
        let (high, low) = s.player(&c).uuid.as_u64_pair();
        let own = abi::Uuid { high, low };
        let other = abi::Uuid { high: 1, low: 2 };
        let gem = ItemStack::new(items::DIAMOND, 3);
        let still = abi::Velocity::default();
        let (mine, theirs) = s.call(&c, |api, _| {
            let mine = api.drop_item(here, &gem, Some(still), Some(own)).unwrap();
            let theirs = api
                .drop_item(
                    here,
                    &ItemStack::new(items::EMERALD, 2),
                    Some(still),
                    Some(other),
                )
                .unwrap();
            let mut away = here;
            away.x = 4_000.5;
            assert_eq!(
                api.drop_item(away, &gem, None, None),
                Err(Status::NOT_OWNED)
            );
            away.dimension = 9;
            assert!(api.drop_item(away, &gem, None, None).is_err());
            // 太快的一刻要扫过几十亿格，世界会卡死。 / Too fast would sweep billions of blocks a tick.
            for (x, y) in [(10.5, 0.0), (0.0, -1e300)] {
                let fast = abi::Velocity { x, y, z: 0.0 };
                assert_eq!(
                    api.drop_item(here, &gem, Some(fast), None),
                    Err(Status::INVALID)
                );
            }
            (mine, theirs)
        });
        assert_ne!(mine, theirs);
        let target = |s: &mut Stage, entity: u64| {
            let r = s.player_region(&c);
            r.entities
                .get(entity as i32 - 1)
                .and_then(|e| match e.kind {
                    EntityKind::Item(ground) => ground.target,
                    _ => None,
                })
        };
        assert_eq!(target(&mut s, mine), Some(*s.player(&c).uuid.as_bytes()));
        for _ in 0..30 {
            s.tick();
        }
        let held = |s: &mut Stage, item| {
            s.call(&c, |api, p| {
                api.count_items(abi::DataTarget::player(p), &sample(item))
                    .unwrap()
                    .0
            })
        };
        assert_eq!(
            (held(&mut s, items::DIAMOND), held(&mut s, items::EMERALD)),
            (3, 0)
        );
        assert_eq!(s.total(items::EMERALD), 2);
    }
}

#[test]
fn cooldowns_experience_and_wear() {
    static WORN: Mutex<Vec<(u16, u8, i32)>> = Mutex::new(Vec::new());
    static KEEP: AtomicI32 = AtomicI32::new(0);
    let kinds = [
        abi::PLAYER_ITEM_DAMAGE,
        abi::PLAYER_ITEM_BREAK,
        abi::EXPERIENCE_CHANGE,
    ];
    let mut s = stage(2, &kinds, |_, plugin, e| {
        match e.data {
            EventData::PlayerItemDamage(v) if plugin == 0 => {
                WORN.lock()
                    .unwrap()
                    .push((abi::PLAYER_ITEM_DAMAGE, v.hand, v.original));
            }
            EventData::PlayerItemBreak(v) if plugin == 0 => {
                WORN.lock()
                    .unwrap()
                    .push((abi::PLAYER_ITEM_BREAK, v.hand, 0));
            }
            _ => {}
        }
        e.set_cancelled(KEEP.load(SeqCst) != 0);
        Ok(())
    });
    let c = s.guest("Guest");
    let far = s.guest("Remote");
    s.move_to(&far, 408.5, 8.5);
    s.receive_all_chunks(&far);
    let stranger = crate::plugin::handle(far.id);
    s.give(&c, 36, items::DIAMOND_SWORD, 1);
    s.give(&c, 20, items::DIAMOND_PICKAXE, 1);
    s.give(&c, 21, items::STICK, 1);
    s.call(&c, |api, p| {
        assert_eq!(api.cooldown(p, "minecraft:ender_pearl"), Ok(0));
        api.set_cooldown(p, "ender_pearl", 40).unwrap();
        api.set_cooldown(p, "arena:dash", 15).unwrap();
        assert_eq!(api.cooldown(p, "minecraft:ender_pearl"), Ok(40));
        assert_eq!(api.set_cooldown(p, "Bad Name", 5), Err(Status::INVALID));
        assert_eq!(api.cooldown(p, "Bad Name"), Err(Status::INVALID));
        assert_eq!(api.set_cooldown(stranger, "a", 5), Err(Status::NOT_OWNED));
        assert_eq!(api.cooldown(stranger, "a"), Err(Status::NOT_OWNED));
    });
    s.tick();
    s.call(&c, |api, p| {
        assert_eq!(api.cooldown(p, "ender_pearl"), Ok(39));
        api.set_cooldown(p, "ender_pearl", 0).unwrap();
        assert_eq!(api.cooldown(p, "ender_pearl"), Ok(0));
        assert_eq!(api.cooldown(p, "arena:dash"), Ok(14));
        // 7 点经验正好一级，再扣回去。 / Seven points make one level and come off again.
        api.give_experience(p, 7).unwrap();
        assert_eq!(api.experience(p).unwrap().level, 1);
        api.give_experience(p, -7).unwrap();
        assert_eq!(api.experience(p).unwrap().level, 0);
        KEEP.store(1, SeqCst);
        assert_eq!(api.give_experience(p, 7), Err(Status::REFUSED));
        assert_eq!(api.give_experience(stranger, 7), Err(Status::NOT_OWNED));
        api.damage_item(p, 0, 5).unwrap();
        KEEP.store(0, SeqCst);
        api.damage_item(p, 0, 5).unwrap();
        api.damage_item(p, 20, 3).unwrap();
        api.damage_item(p, 20, 100_000).unwrap();
        assert_eq!(api.damage_item(p, 20, 1), Err(Status::NOT_FOUND));
        assert_eq!(api.damage_item(p, 21, 1), Err(Status::INVALID));
        assert_eq!(api.damage_item(p, 50, 1), Err(Status::INVALID));
        assert_eq!(api.damage_item(stranger, 0, 1), Err(Status::NOT_OWNED));
    });
    assert_eq!(s.slot(&c, 20), (0, 0));
    let sword = &s.player(&c).inventory.slots[36];
    assert_eq!(mc_bamboo_blocks::durability::damage_of(sword).unwrap(), 5);
    let stored = u8::MAX;
    assert_eq!(
        std::mem::take(&mut *WORN.lock().unwrap()),
        [
            (abi::PLAYER_ITEM_DAMAGE, 0, 5),
            (abi::PLAYER_ITEM_DAMAGE, 0, 5),
            (abi::PLAYER_ITEM_DAMAGE, stored, 3),
            (abi::PLAYER_ITEM_DAMAGE, stored, 100_000),
            (abi::PLAYER_ITEM_BREAK, stored, 0),
        ]
    );
}

#[test]
fn loot_tables_roll_with_a_seed() {
    let mut s = stage(0, &[], |_, _, _| Ok(()));
    let c = s.guest("Guest");
    let spot = s.player(&c).position();
    let here = abi::Location {
        dimension: 0,
        x: spot.x,
        y: spot.y,
        z: spot.z,
    };
    s.call(&c, |api, p| {
        let chest = "minecraft:chests/simple_dungeon";
        let first = api.roll_loot(chest, here, p, None, 42).unwrap();
        assert!(!first.is_empty());
        assert_eq!(api.roll_loot(chest, here, p, None, 42).unwrap(), first);
        let random: Vec<_> = (0..4)
            .map(|_| api.roll_loot(chest, here, 0, None, 0).unwrap())
            .collect();
        assert!(random.windows(2).any(|pair| pair[0] != pair[1]));
        // 精准采集的镐子才掉石头。 / Only a silk touch tool drops stone.
        let block = "minecraft:blocks/grass_block";
        assert_eq!(
            api.roll_loot(block, here, 0, None, 0).unwrap()[0].item,
            items::DIRT
        );
        assert_eq!(
            api.roll_loot("no:table", here, 0, None, 1),
            Err(Status::NOT_FOUND)
        );
        let mut away = here;
        away.x = 4_000.5;
        assert_eq!(
            api.roll_loot(chest, away, 0, None, 1),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(
            api.roll_loot(chest, here, 99_999, None, 1),
            Err(Status::NOT_OWNED)
        );
    });
}

#[test]
fn outside_a_world_and_an_event_nothing_works() {
    let mut s = stage(0, &[], |_, _, _| Ok(()));
    let c = s.guest("Guest");
    let gem = sample(items::DIAMOND);
    s.call(&c, |api, _| {
        // 不在物品事件里。 / Not inside an item event.
        assert_eq!(api.event_item_copy(0), Err(Status::UNAVAILABLE));
        assert_eq!(api.event_grid(0), Err(Status::UNAVAILABLE));
        assert_eq!(api.set_event_result(None), Err(Status::UNAVAILABLE));
        assert_eq!(
            api.set_event_item_copies(Vec::new()),
            Err(Status::UNAVAILABLE)
        );
    });
    let snapshot = GlobalSnapshot::default();
    let mut api = Call::global(0, snapshot);
    let p = crate::plugin::handle(c.id);
    let me = abi::DataTarget::player(p);
    let refused = api.give_item(me, &gem, 1, false, false).unwrap_err();
    assert_ne!(refused, Status::OK);
    assert_eq!(api.take_items(me, &gem, 1, false), Err(refused));
    assert_eq!(api.count_items(me, &gem), Err(refused));
    assert_eq!(api.set_cooldown(p, "a", 1), Err(refused));
    assert_eq!(api.cooldown(p, "a"), Err(refused));
    assert_eq!(api.give_experience(p, 1), Err(refused));
    assert_eq!(api.damage_item(p, 0, 1), Err(refused));
    assert_eq!(api.close_window(0, p, None), Err(refused));
    assert!(
        api.drop_item(abi::Location::default(), &gem, None, None)
            .is_err()
    );
    assert!(
        api.roll_loot("a", abi::Location::default(), 0, None, 0)
            .is_err()
    );
}

/// 打开和关掉都说得出是哪个菜单、在哪。 / Opening and closing name the menu and where it is.
#[test]
fn container_events_name_the_place() {
    type Row = (u16, i32, i32, u64, [i32; 3], u64);
    static SEEN: Mutex<Vec<Row>> = Mutex::new(Vec::new());
    for threads in [0, 2] {
        SEEN.lock().unwrap().clear();
        let kinds = [abi::CONTAINER_OPEN, abi::CONTAINER_CLOSE];
        let mut s = stage(threads, &kinds, |_, plugin, e| {
            if plugin == 0 {
                SEEN.lock().unwrap().push(match e.data {
                    EventData::ContainerOpen(v) => (
                        abi::CONTAINER_OPEN,
                        v.menu_type,
                        v.container,
                        v.dimension,
                        [v.pos.x, v.pos.y, v.pos.z],
                        v.entity,
                    ),
                    EventData::ContainerClose(v) => (
                        abi::CONTAINER_CLOSE,
                        0,
                        v.container,
                        v.dimension,
                        [v.pos.x, v.pos.y, v.pos.z],
                        v.entity,
                    ),
                    _ => unreachable!(),
                });
            }
            Ok(())
        });
        let c = s.guest("Guest");
        let pos = block(&s, &c, 1).offset(0, 1, 0);
        for (state, kind) in [
            (blocks::BARREL, menu::GENERIC_9X3),
            (blocks::CRAFTING_TABLE, menu::CRAFTING),
            (blocks::FURNACE, menu::FURNACE),
        ] {
            s.call(&c, |api, _| entity_block(api, pos, state));
            let r = s.player_region(&c);
            assert!(
                crate::menu::station::try_open(r, c.id, pos)
                    || crate::menu::open_block(r, c.id, pos),
                "{state} {:?}",
                r.chunks.block(pos)
            );
            let id = s.window(&c).unwrap();
            s.request(&c, PlayRequest::ContainerClose { container_id: id });
            s.tick();
            let place = [pos.x, pos.y, pos.z];
            assert_eq!(
                std::mem::take(&mut *SEEN.lock().unwrap()),
                [
                    (abi::CONTAINER_OPEN, kind, id, 0, place, 0),
                    (abi::CONTAINER_CLOSE, 0, id, 0, place, 0),
                ]
            );
        }
    }
}

/// 换成品：预览换、取走换，Shift 连着做一件不漏，材料照扣。
/// Replaced results: in the preview and when taken, and Shift never slips one past the plugin.
#[test]
fn replaced_results_stay_replaced_while_shift_crafting() {
    static MODE: AtomicUsize = AtomicUsize::new(0);
    static GRID: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());
    for threads in [0, 2] {
        for (mode, planks, gems, logs) in [
            // 0 不管，1 预览里换，2 取走时换，3 取走时清空，4 预览里清空。
            // 0 leaves it, 1 replaces previews, 2 replaces takes, 3 clears takes, 4 clears previews.
            (0, 20, 0, 0),
            (1, 0, 10, 0),
            (2, 0, 10, 0),
            (3, 0, 0, 5),
            (4, 0, 0, 5),
        ] {
            MODE.store(mode, SeqCst);
            let kinds = [abi::PREPARE_RESULT, abi::CRAFT_RESULT];
            let mut s = stage(threads, &kinds, |api, plugin, e| {
                let taking = matches!(e.data, EventData::CraftResult(_));
                if plugin == 0 {
                    let cell = api.event_grid(0)?.info(api)?;
                    GRID.lock().unwrap().push((cell.id, cell.count));
                    assert_eq!(api.event_grid(1).err(), Some(Status::NOT_FOUND));
                    assert_eq!(api.event_item_copy(0)?.info(api)?.count, 4);
                }
                let replace = match (MODE.load(SeqCst), taking) {
                    (1, false) | (2, true) => Some(api.new_item(items::DIAMOND, 2)?),
                    (3, true) | (4, false) => None,
                    _ => return Ok(()),
                };
                if plugin == 1 {
                    // 返回错误的不算数。 / An error discards the edit.
                    api.set_event_result(Some(api.new_item(items::DIRT, 64)?))?;
                    return Err(Status::REFUSED);
                }
                api.set_event_result(replace)
            });
            let c = s.guest("Guest");
            let r = s.player_region(&c);
            crate::menu::station::set_crafting_input(r, c.id, 1, ItemStack::new(items::OAK_LOG, 5));
            click(&mut s, &c, 0, 0, ContainerInput::QuickMove);
            let now = [
                items::OAK_PLANKS,
                items::DIAMOND,
                items::OAK_LOG,
                items::DIRT,
            ];
            assert_eq!(
                now.map(|item| s.total(item)),
                [planks, gems, logs, 0],
                "mode {mode}"
            );
            assert!(
                GRID.lock()
                    .unwrap()
                    .iter()
                    .all(|cell| cell.0 == items::OAK_LOG)
            );
        }
    }
}

/// 换大了的成品放不下：能放的放，多的不给，已有的一件不少。
/// A replacement too big for the inventory: nothing already held is lost or duplicated.
#[test]
fn a_replaced_result_in_a_full_inventory_loses_nothing() {
    let mut s = stage(0, &[abi::CRAFT_RESULT], |api, plugin, _| {
        if plugin == 0 {
            api.set_event_result(Some(api.new_item(items::DIAMOND, 64)?))?;
        }
        Ok(())
    });
    let c = s.guest("Guest");
    for slot in 9..45 {
        s.give(&c, slot, items::DIRT, 64);
    }
    s.give(&c, 9, items::DIAMOND, 50);
    s.give(&c, 10, items::OAK_PLANKS, 40);
    let r = s.player_region(&c);
    crate::menu::station::set_crafting_input(r, c.id, 1, ItemStack::new(items::OAK_LOG, 5));
    click(&mut s, &c, 0, 0, ContainerInput::QuickMove);
    assert_eq!(s.total(items::DIRT), 34 * 64);
    let (gems, logs) = (s.total(items::DIAMOND), s.total(items::OAK_LOG));
    assert_eq!(logs, 4);
    assert_eq!(gems, 50 + 64);
}

/// 掉落和合成器的成品换成更长、带组件的一串：每一件都出来，不多不少。
/// Block drops and crafter results replaced by a longer list with components: all of it appears.
#[test]
fn replaced_event_items_all_appear() {
    use mc_bamboo_blocks::{BlockState, TickPriority, state::ORIENTATION};
    for threads in [0, 2] {
        let kinds = [abi::BLOCK_DROP_ITEM, abi::CRAFTER_CRAFT];
        let mut s = stage(threads, &kinds, |api, plugin, _| {
            if plugin == 1 {
                // 前一个插件换好的，后一个看得到。 / The second plugin sees the first one's list.
                assert_eq!(api.event_item_copy(0)?.info(api)?.id, items::DIAMOND_SWORD);
                assert_eq!(api.event_item_copy(3).err(), Some(Status::NOT_FOUND));
                api.set_event_item_copies(&[])?;
                return Err(Status::REFUSED);
            }
            let sword = api.new_item(items::DIAMOND_SWORD, 1)?;
            sword.set_damage(api, 7)?;
            let gems = api.new_item(items::DIAMOND, 5)?;
            api.set_event_item_copies(&[sword, gems, gems])
        });
        let c = s.guest("Guest");
        let pos = block(&s, &c, 3).offset(0, 2, 0);
        let player = c.id;
        let r = s.player_region(&c);
        r.chunks.set_block(pos, blocks::DIRT);
        let empty = ItemStack::empty();
        let dirt = BlockState(blocks::DIRT);
        crate::block_drops::drop_broken_block(r, dirt, pos, player, &empty, None);
        let made = [items::DIAMOND, items::DIAMOND_SWORD, items::DIRT];
        assert_eq!(made.map(|item| s.total(item)), [10, 1, 0]);
        let sword = s
            .stacks()
            .into_iter()
            .find(|stack| stack.item == items::DIAMOND_SWORD);
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(&sword.unwrap()),
            Some(7)
        );

        s.call(&c, |api, _| {
            api.write_block(0, at(pos).pos, 0);
            let state = u64::from(BlockState(blocks::CRAFTER).0);
            assert_eq!(api.write_block(0, at(pos).pos, state), Status::OK);
            let log = sample(items::OAK_LOG);
            assert_eq!(api.give_item(at(pos), &log, 1, true, false), Ok(0));
        });
        let r = s.player_region(&c);
        let state = BlockState(r.chunks.block(pos).unwrap());
        assert!(
            state.is_a(mc_bamboo_data::BlockAncestor::CrafterBlock),
            "{:?}",
            state.get(ORIENTATION)
        );
        r.block_ticks
            .schedule(pos, state.block_id(), 0, TickPriority::Normal);
        s.tick();
        assert_eq!(made.map(|item| s.total(item)), [20, 2, 0]);
        assert_eq!(s.total(items::OAK_PLANKS), 0);
        assert_eq!(stored(&mut s, &c, pos, items::OAK_LOG), 0);
    }
}

/// 死亡掉落也能换成更长的一串，组件照给的来；报错的监听器白改。
/// Death drops can grow into a longer list with components; a failing listener changes nothing.
#[test]
fn replaced_death_drops_keep_their_components() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{DamageKind, MobType},
    };
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    for threads in [0, 2] {
        ASKED.store(0, SeqCst);
        let mut s = stage(threads, &[abi::ENTITY_DROPS], |api, plugin, _| {
            ASKED.fetch_add(1, SeqCst);
            let first = api.event_item_copy(0)?.info(api)?.id;
            if plugin == 1 {
                assert_eq!(first, items::DIAMOND_SWORD);
                assert_eq!(api.event_item_copy(3).err(), Some(Status::NOT_FOUND));
                api.set_event_item_copies(&[])?;
                return Err(Status::REFUSED);
            }
            assert_eq!(first, items::PORKCHOP);
            let sword = api.new_item(items::DIAMOND_SWORD, 1)?;
            sword.set_damage(api, 7)?;
            let gems = api.new_item(items::DIAMOND, 5)?;
            api.set_event_item_copies(&[sword, gems, gems])
        });
        let c = s.guest("Guest");
        let mut pig = Entity::by_mob_type(
            MobType::Pig,
            s.player(&c).position().add(Vec3::new(3.0, 0.0, 0.0)),
        );
        pig.with_mob(|_, mob| mob.no_ai = true);
        let pig = s.player_region(&c).entities.spawn(pig);
        let target = abi::DataTarget::entity(crate::plugin::handle(crate::PlayerId(pig)));
        let spec = abi::DamageSpec {
            damage_type: DamageKind::MobAttack.registry_id().unwrap(),
            ..Default::default()
        };
        let dealt = s.call(&c, |api, _| api.damage(0, target, 100.0, spec));
        assert!(dealt.unwrap() > 0.0);
        for _ in 0..30 {
            s.tick();
        }
        assert_eq!(ASKED.load(SeqCst), 2);
        let made = [items::DIAMOND, items::DIAMOND_SWORD, items::PORKCHOP];
        assert_eq!(made.map(|item| s.total(item)), [10, 1, 0]);
        let stacks = s.stacks();
        let sword = stacks
            .iter()
            .find(|stack| stack.item == items::DIAMOND_SWORD);
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(sword.unwrap()),
            Some(7)
        );
    }
}

/// 熔炉的手点和配方书摆料都报；工作台的格子和成品不算容器。
/// Furnace clicks and recipe book placement are reported; a crafting table is no storage.
#[test]
fn furnaces_report_changes_from_clicks_and_the_recipe_book() {
    use mc_bamboo_recipes::{RecipeDisplays, RecipeManager};
    static CHANGES: Mutex<Vec<(i32, i32, i32)>> = Mutex::new(Vec::new());
    let mut s = stage(2, &[abi::CONTAINER_CHANGE], |api, plugin, e| {
        if let EventData::ContainerChange(v) = e.data
            && plugin == 0
        {
            CHANGES
                .lock()
                .unwrap()
                .push((v.slot, v.before.count, v.after.count));
            // 事件里关掉窗口也没事。 / Closing the window inside is fine.
            api.close_window(v.player, None)?;
        }
        Ok(())
    });
    let c = s.guest("Guest");
    let pos = block(&s, &c, 1).offset(0, 1, 0);
    s.call(&c, |api, _| entity_block(api, pos, blocks::FURNACE));
    s.give(&c, 36, items::COAL, 9);
    s.give(&c, 37, items::RAW_IRON, 9);
    let open = |s: &mut Stage| {
        let r = s.player_region(&c);
        assert!(crate::menu::station::try_open(r, c.id, pos));
    };
    open(&mut s);
    click(&mut s, &c, 30, 0, ContainerInput::QuickMove);
    assert_eq!(std::mem::take(&mut *CHANGES.lock().unwrap()), [(1, 0, 9)]);
    assert_eq!(s.window(&c), None);
    open(&mut s);
    let id = s.window(&c).unwrap();
    let recipe = "minecraft:iron_ingot_from_smelting_raw_iron";
    let index = RecipeManager::global().index(recipe).unwrap();
    let display = RecipeDisplays::global().ids_of(index).start as i32;
    let r = s.player_region(&c);
    let known = RecipeManager::global().recipe(recipe).unwrap();
    crate::recipe_book::add_recipes(r, c.id, [known]);
    crate::menu::on_place_recipe(r, c.id, id, display, true);
    assert_eq!(std::mem::take(&mut *CHANGES.lock().unwrap()), [(0, 0, 9)]);
    assert_eq!(s.window(&c), None);
    assert_eq!(stored(&mut s, &c, pos, items::RAW_IRON), 9);
    assert_eq!(s.total(items::RAW_IRON) + s.total(items::COAL), 0);
}

/// 数字给到头：不溢出、不多给，放不下的如实报回来。
/// Numbers at their limits: no overflow, nothing extra, and what did not fit is reported.
#[test]
fn extreme_numbers_stay_exact() {
    let mut s = stage(2, &[abi::EXPERIENCE_CHANGE], |_, _, _| Ok(()));
    let c = s.guest("Guest");
    s.give(&c, 20, items::DIAMOND_PICKAXE, 1);
    let chest = block(&s, &c, 1);
    s.player_region(&c).chunks.set_block(chest, blocks::BARREL);
    let sword = sample(items::DIAMOND_SWORD);
    let left = s.call(&c, |api, p| {
        let me = abi::DataTarget::player(p);
        api.damage_item(p, 20, 3).unwrap();
        api.damage_item(p, 20, i32::MAX).unwrap();
        assert_eq!(api.damage_item(p, 20, 1), Err(Status::NOT_FOUND));
        for points in [i32::MAX, i32::MAX, i32::MIN, i32::MIN, 7] {
            api.give_experience(p, points).unwrap();
        }
        assert_eq!(api.experience(p).unwrap().level, 1);
        api.set_cooldown(p, "a:b", i32::MAX).unwrap();
        assert!(api.cooldown(p, "a:b").unwrap() > 1_000_000);
        // 每件占一格的：36 格放满，最多再掉 1024 件，余下的报回来。
        // One per slot: 36 fit, at most 1024 more drop, and the rest is reported.
        assert_eq!(
            api.give_item(me, &sword, 1_000_000, true, false),
            Ok(1_000_000)
        );
        assert_eq!(api.count_items(me, &sword), Ok((0, 36)));
        let left = api.give_item(me, &sword, 1_000_000, false, true).unwrap();
        assert_eq!(left, 1_000_000 - 36 - 1024);
        assert_eq!(
            api.give_item(at(chest), &sword, 1_000_000, false, false),
            Ok(1_000_000 - 27)
        );
        assert_eq!(api.take_items(at(chest), &sword, 1_000_000, true), Ok(0));
        assert_eq!(api.take_items(at(chest), &sword, 1_000_000, false), Ok(27));
        left
    });
    assert_eq!(s.total(items::DIAMOND_SWORD), i64::from(1_000_000 - left));
}
