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
    for block in FILLED.iter().filter(|b| !b.starts_with("lectern")) {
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
    for block in FILLED.iter().filter(|b| !b.starts_with("lectern")) {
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
            "{Items:[{Slot:0b,id:\"minecraft:dirt\",count:5}]}"
        } else {
            "{CustomName:\"Golem\"}"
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
    for block in ["chest", "furnace", "barrel", "hopper", "crafter"] {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, block);
        let open = |region: &mut Region| crate::menu::open_block(region, id, FROM);
        let watching = |region: &mut Region| {
            crate::menu::tick(region);
            crate::lectern::tick(region);
            region.menus.contains_key(&id)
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
