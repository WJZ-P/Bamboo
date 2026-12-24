//! 换掉有方块实体的方块：旧的那份跟着没了，掉不掉东西看标志（官方 `LevelChunk.setBlockState`）。
//!
//! Replacing a block that has a block entity: the old one goes with it, and the flags decide
//! whether it drops anything (vanilla `LevelChunk.setBlockState`).

use mc_bamboo_blocks::{
    BlockState,
    entity::KindPublic,
    world::{UPDATE_ALL, UPDATE_MOVE_BY_PISTON, World},
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;

use crate::{
    command::clone::{
        entity_tests::{FILLED, FROM, at, contents, fresh, leftovers, set},
        tests::run,
    },
    global::Global,
    inbound::PlayerId,
    region::Region,
};

fn name(block: &str) -> &str {
    block.split(['[', '{']).next().unwrap()
}

/// 地上的物品：种类和总数。
///
/// The items lying about: their kinds and total count.
fn dropped(region: &Region) -> Vec<(i32, i32)> {
    let mut items: Vec<_> = region
        .entities
        .ids()
        .into_iter()
        .filter_map(|uid| match &region.entities.public_at(uid)?.kind {
            KindPublic::Item { stack, .. } => Some((stack.item, stack.count)),
            _ => None,
        })
        .collect();
    items.sort_unstable();
    items
        .into_iter()
        .fold(Vec::new(), |mut sum, (item, count)| {
            match sum.last_mut() {
                Some((last, total)) if *last == item => *total += count,
                _ => sum.push((item, count)),
            }
            sum
        })
}

/// 走方块世界换掉一格，和活塞、生长、模板、插件一样。
///
/// Replace a cell through the block world, as pistons, growth, templates and plugins do.
fn place(region: &mut Region, id: PlayerId, pos: BlockPos, state: BlockState, flags: u32) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block(pos, state, flags);
        world.drain_effects()
    };
    crate::interaction::send_effects(region, Some(id), &effects);
}

/// 旧的没了以后再放同一种方块，和从没放过东西时一样。
///
/// The same block placed again afterwards is as empty as one that never held anything.
fn assert_starts_empty(
    (global, region, id): (&mut Global, &mut Region, PlayerId),
    pos: BlockPos,
    block: &str,
    how: &str,
) {
    assert_eq!(leftovers(region, pos), [""; 0], "{block} by {how}");
    let elsewhere = pos.offset(4, 0, 4);
    set(global, region, id, pos, name(block));
    set(global, region, id, elsewhere, name(block));
    assert_eq!(
        contents(region, pos),
        contents(region, elsewhere),
        "{block} by {how}"
    );
}

/// `/setblock` 和 `/fill`：不掉东西的那几种模式里旧内容直接没了。
///
/// `/setblock` and `/fill`: in the modes that drop nothing the old contents are simply gone.
#[test]
fn commands_leave_nothing_of_the_old_block_entity() {
    let mut wrong = Vec::new();
    for block in FILLED {
        for line in [
            "setblock P stone",
            "setblock P stone replace",
            "setblock P stone strict",
            "fill P P stone",
            "fill P P stone strict",
            "fill P P stone outline",
            "fill P P stone hollow",
            "fill P P stone replace #K",
        ] {
            let (mut global, mut region, id) = fresh();
            set(&mut global, &mut region, id, FROM, block);
            let line = line.replace('P', &at(FROM)).replace("#K", name(block));
            run(&mut global, &mut region, id, &line);
            assert_eq!(region.chunks.block(FROM), Some(blocks::STONE), "{line}");
            crate::lectern::tick(&mut region);
            let (left, items) = (leftovers(&region, FROM), dropped(&region));
            if left.is_empty() && items.is_empty() {
                assert_starts_empty((&mut global, &mut region, id), FROM, block, &line);
            } else {
                wrong.push(format!("{line} over {}: {left:?} {items:?}", name(block)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// 会掉东西的换法：掉一次，之后什么也不留。
///
/// Replacements that do drop: once, and nothing stays.
#[test]
fn other_replacements_drop_the_contents_once() {
    // 活塞推掉、生长盖掉、模板盖掉（`placeInWorld` 的 2 | 16）、插件换掉。
    // Pushed away by a piston, overgrown, covered by a template (2 | 16), swapped by a plugin.
    let flags = [
        ("piston", UPDATE_ALL | UPDATE_MOVE_BY_PISTON),
        ("growth", UPDATE_ALL),
        ("template", 2 | 16),
        ("plugin", 2),
    ];
    let mut wrong = Vec::new();
    for block in FILLED {
        let mut seen = None;
        for (how, flags) in flags {
            let (mut global, mut region, id) = fresh();
            set(&mut global, &mut region, id, FROM, block);
            place(&mut region, id, FROM, BlockState(blocks::STONE), flags);
            crate::lectern::tick(&mut region);
            let (left, items) = (leftovers(&region, FROM), dropped(&region));
            if left.is_empty() {
                assert_starts_empty((&mut global, &mut region, id), FROM, block, how);
            } else {
                wrong.push(format!("{how} over {}: {left:?}", name(block)));
            }
            assert_eq!(*seen.get_or_insert_with(|| items.clone()), items, "{block}");
            // 换掉以后再换一次不会再掉。
            // Replacing it once more drops nothing further.
            assert_eq!(dropped(&region), items, "{block}");
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));

    let count = |block: &str| {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, block);
        place(&mut region, id, FROM, BlockState(blocks::AIR), UPDATE_ALL);
        crate::lectern::tick(&mut region);
        dropped(&region).iter().map(|(_, count)| count).sum::<i32>()
    };
    let of = |kind: &str| *FILLED.iter().find(|b| b.starts_with(kind)).unwrap();
    assert_eq!(count(of("chest")), 7);
    assert_eq!(count(of("furnace")), 3);
    assert_eq!(count(of("jukebox")), 1);
    assert_eq!(count(of("lectern")), 1);
    assert_eq!(count(of("red_shulker_box")), 0);
}

/// 爆炸炸掉的箱子掉一次东西，原地再放一个箱子是空的。
///
/// A chest blown up drops its contents once, and a chest placed there again is empty.
#[test]
fn an_exploded_chest_does_not_come_back_filled() {
    let (mut global, mut region, id) = fresh();
    let chest = "chest{Items:[{Slot:0b,id:\"minecraft:netherite_ingot\",count:9}]}";
    set(&mut global, &mut region, id, FROM, chest);
    run(
        &mut global,
        &mut region,
        id,
        &format!("summon minecraft:tnt {} {{fuse:1}}", at(FROM.above())),
    );
    for tick in 1..=3 {
        region.start_clock(crate::global::GameTime(tick));
        crate::interaction::run_entity_ticks(0, &mut region, None);
    }
    assert_eq!(region.chunks.block(FROM), Some(blocks::AIR));
    assert_starts_empty((&mut global, &mut region, id), FROM, chest, "explosion");
}

/// 潜影盒带着东西掉下来：物品从战利品表里抄内容，要赶在内容跟着方块没掉之前。
///
/// A shulker box drops with what is in it: the loot table copies the contents, which has to
/// happen before they go away with the block.
#[test]
fn a_shulker_box_drops_with_its_contents() {
    let boxed = "red_shulker_box{Items:[{Slot:26b,id:\"minecraft:elytra\",count:1}]}";
    for how in ["destroy", "explosion", "piston"] {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, boxed);
        let line = match how {
            "destroy" => format!("setblock {} air destroy", at(FROM)),
            "explosion" => format!("summon minecraft:tnt {} {{fuse:1}}", at(FROM.above())),
            _ => {
                let piston = at(FROM.offset(-1, 0, 0));
                run(
                    &mut global,
                    &mut region,
                    id,
                    &format!("setblock {piston} piston[facing=east]"),
                );
                format!("setblock {} redstone_block", at(FROM.offset(-2, 0, 0)))
            }
        };
        run(&mut global, &mut region, id, &line);
        crate::interaction::run_block_events(&mut region);
        if how == "explosion" {
            for tick in 1..=3 {
                region.start_clock(crate::global::GameTime(tick));
                crate::interaction::run_entity_ticks(0, &mut region, None);
            }
        }
        assert!(!region.containers.contains_key(&FROM), "{how}");
        let boxes: Vec<_> = region
            .entities
            .ids()
            .into_iter()
            .filter_map(|uid| match &region.entities.public_at(uid)?.kind {
                KindPublic::Item { stack, .. } => Some(format!("{:?}", stack.patch())),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 1, "{how}: {boxes:?}");
        let elytra = format!("item: {}", mc_bamboo_data::items::ELYTRA);
        assert!(boxes[0].contains(&elytra), "{how}: {boxes:?}");
    }
}

/// 换成用同一种方块实体的另一种方块：官方照样是新的一个，旧的内容、名字和没建模的键都不留。
///
/// Another block using the same block entity type: vanilla still makes a new entity, so nothing
/// of the old contents, name or unmodelled keys stays.
#[test]
fn another_block_of_the_same_entity_type_starts_empty() {
    let mut wrong = Vec::new();
    for (from, to) in [
        (
            "chest{Items:[{Slot:4b,id:\"minecraft:diamond\",count:7}],K:1b}",
            "copper_chest",
        ),
        (
            "copper_chest{Items:[{Slot:4b,id:\"minecraft:diamond\",count:7}],K:1b}",
            "chest",
        ),
        (
            "red_shulker_box{Items:[{Slot:26b,id:\"minecraft:elytra\",count:1}],K:1b}",
            "blue_shulker_box",
        ),
        (
            "oak_shelf{align_items_to_bottom:1b,Items:[{Slot:1b,id:\"minecraft:apple\",count:2}],K:1b}",
            "birch_shelf",
        ),
        (
            "campfire{Items:[{Slot:0b,id:\"minecraft:beef\",count:1}],K:1b}",
            "soul_campfire",
        ),
        (
            "beehive{bees:[{entity_data:{id:\"minecraft:bee\"},ticks_in_hive:5,min_ticks_in_hive:600}],K:1b}",
            "bee_nest",
        ),
        (
            "white_banner{patterns:[{pattern:\"minecraft:creeper\",color:\"red\"}],K:1b}",
            "red_banner",
        ),
        (
            "player_head{note_block_sound:\"minecraft:entity.cat.ambient\",K:1b}",
            "zombie_head",
        ),
        (
            "oak_sign{front_text:{messages:[\"one\",\"\",\"\",\"\"]},K:1b}",
            "birch_sign",
        ),
        (
            "command_block{Command:\"say hi\",K:1b}",
            "chain_command_block",
        ),
        (
            "suspicious_sand{item:{id:\"minecraft:emerald\",count:1},K:1b}",
            "suspicious_gravel",
        ),
    ] {
        for (how, flags) in [("strict", None), ("plugin", Some(UPDATE_ALL))] {
            let (mut global, mut region, id) = fresh();
            let elsewhere = FROM.offset(4, 0, 4);
            set(&mut global, &mut region, id, elsewhere, to);
            set(&mut global, &mut region, id, FROM, from);
            let state = BlockState(region.chunks.block(elsewhere).unwrap());
            match flags {
                None => set(&mut global, &mut region, id, FROM, to),
                Some(flags) => place(&mut region, id, FROM, state, flags),
            }
            let (left, new) = (contents(&region, FROM), contents(&region, elsewhere));
            if left != new {
                wrong.push(format!("{} to {to} by {how}: {left:?}", name(from)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// 命令方块的编辑界面换种类：官方把旧的方块实体放回去，没建模的键也留着。
///
/// The command block editor changing the kind: vanilla puts the old block entity back, keys the
/// codec does not model included.
#[test]
fn the_command_block_editor_keeps_the_block_entity() {
    let (mut global, mut region, id) = fresh();
    let block = "command_block{Command:\"say hi\",K:1b}";
    set(&mut global, &mut region, id, FROM, block);
    crate::command_block::on_set(
        &mut region,
        id,
        crate::command_block::CommandBlockEdit {
            pos: FROM,
            command: "say hi".to_owned(),
            mode: mc_bamboo_protocol::packet::play::CommandBlockMode::Sequence,
            track_output: true,
            conditional: false,
            automatic: false,
        },
    );
    let state = region.chunks.block(FROM).map(BlockState);
    assert!(state.unwrap().is(blocks::CHAIN_COMMAND_BLOCK));
    let found = contents(&region, FROM).unwrap();
    assert!(found.iter().any(|(key, _)| key == "K"), "{found:?}");
}

/// 铜箱子氧化、刮锈：方块实体留着，东西也留着。
///
/// A copper chest that weathers or is scraped keeps its block entity and what is in it.
#[test]
fn a_weathering_copper_chest_keeps_its_items() {
    let (mut global, mut region, id) = fresh();
    for (from, to) in [
        ("copper_chest", "exposed_copper_chest"),
        ("exposed_copper_chest", "waxed_exposed_copper_chest"),
        ("copper_golem_statue", "exposed_copper_golem_statue"),
    ] {
        let nbt = if from.ends_with("chest") {
            "{K:1b,Items:[{Slot:0b,id:\"minecraft:dirt\",count:5}]}"
        } else {
            "{K:1b,CustomName:\"Golem\"}"
        };
        set(&mut global, &mut region, id, FROM, &format!("{from}{nbt}"));
        let before = contents(&region, FROM);
        for line in ["setblock P B", "setblock P B strict", "fill P P B"] {
            let line = line.replace('P', &at(FROM)).replace('B', to);
            run(&mut global, &mut region, id, &line);
            assert_eq!(contents(&region, FROM), before, "{line}");
            run(
                &mut global,
                &mut region,
                id,
                &format!("setblock {} {from}", at(FROM)),
            );
        }
        assert_eq!(dropped(&region), []);
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock {} air", at(FROM)),
        );
    }
}

/// 官方菜单的 `stillValid` 认方块实体对象：同一刻换掉又放回同一种方块，菜单也要关，
/// 开合人数从零算起；之后重新打开的不受影响。
///
/// Vanilla's `stillValid` checks the block entity object: replaced and put back within one tick,
/// the menu still closes and openers count from zero; one opened afterwards is unaffected.
#[test]
fn a_menu_closes_when_its_block_is_swapped_and_put_back() {
    let lectern = *FILLED.iter().find(|b| b.starts_with("lectern")).unwrap();
    for block in ["chest", "furnace", "barrel", "hopper", "crafter", lectern] {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, block);
        let open = |region: &mut Region| {
            if block == lectern {
                crate::lectern::open(region, id, FROM)
            } else {
                crate::menu::open_block(region, id, FROM)
            }
        };
        let watching = |region: &mut Region| {
            crate::menu::tick(region);
            crate::lectern::tick(region);
            region.menus.contains_key(&id) || crate::lectern::menu_open(region, id)
        };
        assert!(open(&mut region), "{block}");
        assert!(watching(&mut region), "{block}");
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock {} air", at(FROM)),
        );
        set(&mut global, &mut region, id, FROM, block);
        assert_eq!(crate::container::open_count(&region.containers, FROM), 0);
        assert!(!watching(&mut region), "{block}");

        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock {} air", at(FROM)),
        );
        set(&mut global, &mut region, id, FROM, block);
        assert!(open(&mut region), "{block}");
        assert!(watching(&mut region), "{block}");
    }
}

/// `/setblock`、`/fill` 盖掉有书的讲台不掉书，`destroy` 和别的换法掉一本。
///
/// `/setblock` and `/fill` over a lectern with a book drop none; `destroy` and other ways drop
/// one.
#[test]
fn only_a_destroyed_lectern_drops_its_book() {
    let lectern = *FILLED.iter().find(|b| b.starts_with("lectern")).unwrap();
    for (line, books) in [
        ("setblock P stone", 0),
        ("setblock P stone replace", 0),
        ("setblock P stone strict", 0),
        ("setblock P stone destroy", 1),
        ("fill P P stone", 0),
        ("fill P P stone replace", 0),
        ("fill P P stone strict", 0),
        ("fill P P stone outline", 0),
        ("fill P P stone hollow", 0),
        ("fill P P stone destroy", 1),
        ("clone Q Q P", 0),
        ("clone Q Q P strict", 0),
    ] {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, lectern);
        let line = line
            .replace('P', &at(FROM))
            .replace('Q', &at(FROM.offset(3, 0, 0)));
        run(&mut global, &mut region, id, &line);
        crate::lectern::tick(&mut region);
        let found: i32 = dropped(&region)
            .iter()
            .filter(|(item, _)| *item == mc_bamboo_data::items::WRITTEN_BOOK)
            .map(|(_, count)| count)
            .sum();
        assert_eq!(found, books, "{line}");
        assert!(!region.lecterns.books.contains_key(&FROM), "{line}");
    }
}

/// 只把 `has_book` 改成假：方块没换，官方的方块实体和书都留着，不掉；改回来还能读。
///
/// Only turning `has_book` off keeps the block, so vanilla keeps the block entity and its book:
/// nothing drops, and turning it back on shows the book again.
#[test]
fn a_lectern_told_it_has_no_book_keeps_it() {
    let lectern = *FILLED.iter().find(|b| b.starts_with("lectern")).unwrap();
    let (mut global, mut region, id) = fresh();
    set(&mut global, &mut region, id, FROM, lectern);
    let before = contents(&region, FROM);
    for block in ["lectern[has_book=false]", "lectern[has_book=true]"] {
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock {} {block}", at(FROM)),
        );
        crate::lectern::tick(&mut region);
        assert_eq!(dropped(&region), [], "{block}");
        assert_eq!(contents(&region, FROM), before, "{block}");
    }
    // `LecternBlockEntity.preRemoveSideEffects` 看 `HAS_BOOK`：假的时候书跟着没了。
    // `LecternBlockEntity.preRemoveSideEffects` checks `HAS_BOOK`: when false the book is lost.
    run(
        &mut global,
        &mut region,
        id,
        &format!("setblock {} lectern[has_book=false]", at(FROM)),
    );
    place(&mut region, id, FROM, BlockState(blocks::STONE), UPDATE_ALL);
    crate::lectern::tick(&mut region);
    assert_eq!(dropped(&region), []);
    assert_eq!(leftovers(&region, FROM), [""; 0]);
}
