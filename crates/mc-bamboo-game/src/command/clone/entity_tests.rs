//! `/clone` 和方块实体：每一类都整份带过去，被盖掉、被搬走的那一份不留东西也不掉东西。
//!
//! `/clone` and block entities: every kind is carried over whole, and one that is overwritten
//! or moved away neither stays behind nor drops anything.

use std::collections::BTreeSet;

use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_data::{blocks, registries::block_entity_type as kinds};
use mc_bamboo_nbt::Tag;

use super::tests::{run, world};
use crate::{
    global::Global,
    inbound::PlayerId,
    region::{
        Region,
        block_entity_cell::{METADATA, read, write},
    },
};

/// 每一类方块实体一条，写的都是缺省值以外的内容。
///
/// One line per block entity type, each with something other than the defaults.
pub(crate) const FILLED: &[&str] = &[
    "furnace{lit_time_remaining:90s,lit_total_time:1600s,cooking_time_spent:12s,cooking_total_time:200s,Items:[{Slot:0b,id:\"minecraft:beef\",count:3}]}",
    "chest{CustomName:\"Loot\",Items:[{Slot:4b,id:\"minecraft:diamond\",count:7}]}",
    "trapped_chest{LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:42L}",
    "ender_chest",
    "jukebox[has_record=true]{RecordItem:{id:\"minecraft:music_disc_cat\",count:1},ticks_since_song_started:20L}",
    "dispenser{Items:[{Slot:1b,id:\"minecraft:arrow\",count:9}]}",
    "dropper{Items:[{Slot:2b,id:\"minecraft:stick\",count:2}]}",
    "oak_sign{is_waxed:1b,front_text:{messages:[\"one\",\"two\",\"\",\"\"],color:\"red\",has_glowing_text:1b},back_text:{messages:[\"back\",\"\",\"\",\"\"]}}",
    "oak_hanging_sign{front_text:{messages:[\"hang\",\"\",\"\",\"\"]}}",
    "spawner{Delay:77s,SpawnData:{entity:{id:\"minecraft:pig\"}},SpawnRange:9s}",
    "creaking_heart{creaking:[I;1,2,3,4]}",
    "brewing_stand{BrewTime:120s,Fuel:7b,Items:[{Slot:3b,id:\"minecraft:nether_wart\",count:5}]}",
    "enchanting_table{CustomName:\"Magic\"}",
    "end_portal",
    "beacon{primary_effect:\"minecraft:speed\",CustomName:\"Light\"}",
    "player_head{note_block_sound:\"minecraft:entity.cat.ambient\",custom_name:\"Head\"}",
    "daylight_detector",
    "hopper{TransferCooldown:5,Items:[{Slot:0b,id:\"minecraft:dirt\",count:64}]}",
    "comparator{OutputSignal:9}",
    "white_banner{patterns:[{pattern:\"minecraft:creeper\",color:\"red\"}]}",
    "structure_block{name:\"minecraft:hut\",mode:\"SAVE\",sizeX:3,sizeY:4,sizeZ:5,metadata:\"m\"}",
    "end_gateway{Age:300L,exit_portal:[I;10,20,30],ExactTeleport:1b}",
    "command_block{Command:\"say hi\",SuccessCount:3,TrackOutput:0b}",
    "red_shulker_box{Items:[{Slot:26b,id:\"minecraft:elytra\",count:1}]}",
    "conduit",
    "barrel{Items:[{Slot:0b,id:\"minecraft:cod\",count:1}]}",
    "smoker{lit_time_remaining:30s,lit_total_time:80s}",
    "blast_furnace{RecipesUsed:{\"minecraft:iron_ingot_from_blasting_raw_iron\":4}}",
    "lectern[has_book=true]{Page:1,Book:{id:\"minecraft:written_book\",count:1,components:{\"minecraft:written_book_content\":{title:\"T\",author:\"A\",pages:[\"p1\",\"p2\",\"p3\"]}}}}",
    "bell",
    "jigsaw{name:\"minecraft:a\",target:\"minecraft:b\",pool:\"minecraft:empty\",final_state:\"minecraft:stone\"}",
    "campfire{Items:[{Slot:0b,id:\"minecraft:beef\",count:1}],CookingTimes:[I;10,0,0,0],CookingTotalTimes:[I;600,0,0,0]}",
    "beehive{flower_pos:[I;1,2,3],bees:[{entity_data:{id:\"minecraft:bee\"},ticks_in_hive:5,min_ticks_in_hive:600}]}",
    "sculk_sensor{last_vibration_frequency:6}",
    "calibrated_sculk_sensor{last_vibration_frequency:7}",
    "sculk_catalyst{cursors:[{pos:[I;2,-60,2],charge:20}]}",
    "sculk_shrieker{warning_level:3}",
    "chiseled_bookshelf[slot_0_occupied=true]{last_interacted_slot:0,Items:[{Slot:0b,id:\"minecraft:book\",count:1}]}",
    "oak_shelf{align_items_to_bottom:1b,Items:[{Slot:1b,id:\"minecraft:apple\",count:2}]}",
    "suspicious_sand{item:{id:\"minecraft:emerald\",count:1}}",
    "decorated_pot{sherds:[\"minecraft:angler_pottery_sherd\",\"minecraft:brick\",\"minecraft:brick\",\"minecraft:brick\"],item:{id:\"minecraft:gold_ingot\",count:3}}",
    "crafter{crafting_ticks_remaining:3,triggered:1,disabled_slots:[I;2,5],Items:[{Slot:0b,id:\"minecraft:oak_log\",count:1}]}",
    "trial_spawner{total_mobs_spawned:2,spawn_data:{entity:{id:\"minecraft:zombie\"}}}",
    "vault{config:{key_item:{id:\"minecraft:stick\",count:1}},server_data:{state_updating_resumes_at:55L}}",
    "test_block{mode:\"log\",message:\"hello\",powered:1b}",
    "test_instance_block{data:{test:\"minecraft:x\",size:[I;1,1,1],rotation:\"none\",ignore_entities:0b,status:\"cleared\"}}",
    "copper_golem_statue{CustomName:\"Golem\"}",
    "potent_sulfur",
];

pub(crate) const FROM: BlockPos = BlockPos::new(5, -57, 5);
const TO: BlockPos = BlockPos::new(11, -57, 11);

pub(crate) fn fresh() -> (Global, Region, PlayerId) {
    let (global, mut region, id) = world();
    global.publish(&mut region);
    (global, region, id)
}

pub(crate) fn at(pos: BlockPos) -> String {
    format!("{} {} {}", pos.x, pos.y, pos.z)
}

/// 去掉坐标的整份标签，按键名排好。
///
/// The whole tag without its position, sorted by key.
pub(crate) fn contents(region: &Region, pos: BlockPos) -> Option<Vec<(String, Tag)>> {
    let Tag::Compound(mut entries) = read(region, pos).ok()? else {
        return None;
    };
    entries.retain(|(key, _)| key == "id" || !METADATA.contains(&key.as_str()));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Some(entries)
}

/// 客户端看得到的那一份：告示牌的字，或者 update tag。
///
/// What clients see: a sign's text or the update tag.
fn shown(region: &Region, pos: BlockPos) -> (Option<String>, Option<Vec<u8>>) {
    (
        region.chunks.sign(pos).map(|sign| format!("{sign:?}")),
        region.chunks.update_tag(pos).map(<[u8]>::to_vec),
    )
}

/// 这一格除方块以外还剩下什么。
///
/// What the cell still holds besides its block.
pub(crate) fn leftovers(region: &Region, pos: BlockPos) -> Vec<&'static str> {
    let chunk = region.chunks.chunk(pos.chunk());
    let (x, z) = (pos.x as usize & 15, pos.z as usize & 15);
    [
        ("container", region.containers.contains_key(&pos)),
        ("item data", region.block_items.contains_key(&pos)),
        ("command", region.command_blocks.contains_key(&pos)),
        ("book", region.lecterns.books.contains_key(&pos)),
        ("live", region.block_entities.find_dyn(pos).is_some()),
        ("kept", chunk.preserved_block_entity(x, pos.y, z).is_some()),
        ("sign", chunk.sign(x, pos.y, z).is_some()),
        ("update tag", chunk.update_tag(x, pos.y, z).is_some()),
    ]
    .into_iter()
    .filter_map(|(name, there)| there.then_some(name))
    .collect()
}

pub(crate) fn set(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    block: &str,
) {
    run(
        global,
        region,
        id,
        &format!("setblock {} {block} strict", at(pos)),
    );
    assert_ne!(region.chunks.block(pos), Some(blocks::AIR), "{block}");
    // 没写过内容的方块实体还没算过 update tag，补上空的那份再比。
    // A block entity has no update tag before anything is written to it; work out the empty one.
    if !block.contains('{')
        && let Ok(tag) = read(region, pos)
    {
        write(region, pos, &tag).unwrap();
    }
}

#[test]
fn the_table_covers_every_block_entity_type() {
    let mut covered = BTreeSet::from(["minecraft:piston"]);
    for block in FILLED {
        let (mut global, mut region, id) = fresh();
        set(&mut global, &mut region, id, FROM, block);
        let state = BlockState(region.chunks.block(FROM).unwrap());
        covered.insert(kinds::name_of(state.block().block_entity_type.unwrap()).unwrap());
        // 写的内容真的在方块实体里。
        // What the line wrote is really in the block entity.
        if let Some(nbt) = block.split_once('{') {
            let key = nbt.1.split(':').next().unwrap();
            let found = contents(&region, FROM).unwrap();
            assert!(
                found.iter().any(|(name, _)| name == key),
                "{block}: {found:?}"
            );
        }
    }
    let all: BTreeSet<_> = kinds::NAMES.iter().copied().collect();
    assert_eq!(covered, all);
}

#[test]
fn every_kind_is_copied_whole_in_every_mode() {
    let modes = [
        "",
        " replace force",
        " masked",
        " replace move",
        " filtered #bamboo_none move",
        " strict",
        " strict masked move",
    ];
    let mut wrong = Vec::new();
    for block in FILLED {
        let name = block.split(['[', '{']).next().unwrap();
        for mode in modes {
            let (mut global, mut region, id) = fresh();
            set(&mut global, &mut region, id, FROM, block);
            let (tag, seen) = (contents(&region, FROM), shown(&region, FROM));
            let mode = mode.replace("#bamboo_none", name);
            let head = if mode.starts_with(" strict") {
                " strict"
            } else {
                ""
            };
            let tail = mode.trim_start_matches(" strict");
            run(
                &mut global,
                &mut region,
                id,
                &format!("clone {0} {0} {1}{head}{tail}", at(FROM), at(TO)),
            );
            if contents(&region, TO) != tag {
                wrong.push(format!(
                    "{name}{mode}: {:?}, expected {tag:?}",
                    contents(&region, TO)
                ));
            } else if shown(&region, TO) != seen {
                wrong.push(format!("{name}{mode}: clients see something else"));
            }
            if mode.contains("move") {
                assert_eq!(region.chunks.block(FROM), Some(blocks::AIR), "{name}{mode}");
                let left = leftovers(&region, FROM);
                if !left.is_empty() {
                    wrong.push(format!("{name}{mode}: source keeps {left:?}"));
                }
            } else if contents(&region, FROM) != tag {
                wrong.push(format!("{name}{mode}: source changed"));
            }
            crate::lectern::tick(&mut region);
            if region.entities.ids().into_iter().next().is_some() {
                wrong.push(format!("{name}{mode}: dropped something"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// 盖在有内容的方块实体上：旧的那份整个没了，不掉东西；空的盖上去就是空的。
///
/// Over a filled block entity: the old one is gone whole without drops, and an empty copy is
/// empty.
#[test]
fn what_was_in_the_destination_goes_away() {
    for block in FILLED {
        let name = block.split(['[', '{']).next().unwrap();
        // 讲台和唱片机的空状态和有东西的状态不同，这里连状态一起换成空的。
        // An empty lectern or jukebox has another state too, which `name` alone gives.
        for source in [name, "stone"] {
            let (mut global, mut region, id) = fresh();
            set(&mut global, &mut region, id, FROM, source);
            set(&mut global, &mut region, id, TO, block);
            let (tag, seen) = (contents(&region, FROM), shown(&region, FROM));
            run(
                &mut global,
                &mut region,
                id,
                &format!("clone {0} {0} {1}", at(FROM), at(TO)),
            );
            assert_eq!(contents(&region, TO), tag, "{source} over {block}");
            assert_eq!(shown(&region, TO), seen, "{source} over {block}");
            if source == "stone" {
                assert_eq!(leftovers(&region, TO), [""; 0], "stone over {block}");
            }
            crate::lectern::tick(&mut region);
            assert!(
                region.entities.ids().into_iter().next().is_none(),
                "{block}"
            );
        }
    }
}

/// 源和目标重叠着搬：每一格读的都是搬之前的内容。
///
/// Moving onto an overlapping range: every cell reads what was there before the move.
#[test]
fn an_overlapping_move_shifts_every_block_entity() {
    let picked = [
        FILLED.iter().find(|b| b.starts_with("lectern")).unwrap(),
        FILLED.iter().find(|b| b.starts_with("brewing")).unwrap(),
        FILLED.iter().find(|b| b.starts_with("oak_sign")).unwrap(),
        FILLED.iter().find(|b| b.starts_with("chest")).unwrap(),
    ];
    let (mut global, mut region, id) = fresh();
    let cell = |x: i32| FROM.offset(x, 0, 0);
    for (x, block) in picked.iter().enumerate() {
        set(&mut global, &mut region, id, cell(x as i32), block);
    }
    let tags: Vec<_> = (0..4).map(|x| contents(&region, cell(x))).collect();
    run(
        &mut global,
        &mut region,
        id,
        &format!(
            "clone {} {} {} replace move",
            at(cell(0)),
            at(cell(3)),
            at(cell(1))
        ),
    );
    assert_eq!(leftovers(&region, cell(0)), [""; 0]);
    for (x, tag) in tags.iter().enumerate() {
        assert_eq!(&contents(&region, cell(x as i32 + 1)), tag, "{x}");
    }
    crate::lectern::tick(&mut region);
    assert!(region.entities.ids().into_iter().next().is_none());
}

/// 双箱：两半各自的内容和左右都对。
///
/// A double chest: each half keeps its contents and side.
#[test]
fn both_halves_of_a_double_chest_are_copied() {
    for mode in ["", " replace move", " strict"] {
        let (mut global, mut region, id) = fresh();
        let halves = [("right", "stone"), ("left", "dirt")];
        for (x, (side, item)) in (0..).zip(halves) {
            let block = format!(
                "chest[facing=south,type={side}]{{Items:[{{Slot:0b,id:\"minecraft:{item}\",count:9}}]}}"
            );
            set(&mut global, &mut region, id, FROM.offset(x, 0, 0), &block);
        }
        let seen = |region: &Region, at: BlockPos| {
            [0, 1].map(|x| {
                let pos = at.offset(x, 0, 0);
                (region.chunks.block(pos), contents(region, pos))
            })
        };
        let before = seen(&region, FROM);
        run(
            &mut global,
            &mut region,
            id,
            &format!(
                "clone {} {} {}{mode}",
                at(FROM),
                at(FROM.offset(1, 0, 0)),
                at(TO)
            ),
        );
        assert_eq!(seen(&region, TO), before, "{mode}");
    }
}

/// 没有建模的键（插件写的数据）跟着走，坐标换成新的那一格。
///
/// Keys the codec does not model (plugin data) follow, and the position is the new cell's.
#[test]
fn unknown_keys_follow_with_the_new_position() {
    let (mut global, mut region, id) = fresh();
    set(
        &mut global,
        &mut region,
        id,
        FROM,
        "bell{PublicBukkitValues:{\"a:b\":7}}",
    );
    run(
        &mut global,
        &mut region,
        id,
        &format!("clone {0} {0} {1}", at(FROM), at(TO)),
    );
    let Ok(Tag::Compound(tag)) = read(&region, TO) else {
        panic!("a bell has a block entity");
    };
    let field = |name: &str| tag.iter().find(|(key, _)| key == name).map(|(_, tag)| tag);
    assert_eq!(
        field("PublicBukkitValues"),
        Some(&Tag::Compound(vec![("a:b".to_owned(), Tag::Int(7))]))
    );
    assert_eq!(
        [field("x"), field("y"), field("z")],
        [&Tag::Int(TO.x), &Tag::Int(TO.y), &Tag::Int(TO.z)].map(Some)
    );
}

/// 目标旁边的比较器在内容放进去以后重读（官方 `setChanged`）。
///
/// A comparator beside the destination reads again once the contents are in (`setChanged`).
#[test]
fn a_comparator_beside_the_copy_reads_the_contents() {
    for mode in ["", " strict"] {
        let (mut global, mut region, id) = fresh();
        let beside = TO.offset(1, 0, 0);
        run(
            &mut global,
            &mut region,
            id,
            &format!("setblock {} stone", at(beside.below())),
        );
        set(
            &mut global,
            &mut region,
            id,
            beside,
            "comparator[facing=west]",
        );
        let barrel = "barrel{Items:[{Slot:0b,id:\"minecraft:dirt\",count:64}]}";
        set(&mut global, &mut region, id, FROM, barrel);
        run(
            &mut global,
            &mut region,
            id,
            &format!("clone {0} {0} {1}{mode}", at(FROM), at(TO)),
        );
        assert!(
            region
                .block_ticks
                .has_scheduled_tick(beside, BlockState(blocks::COMPARATOR).block_id()),
            "{mode}"
        );
    }
}

/// 开着的容器被盖掉、搬走：官方的方块实体换了，菜单下一刻关掉，新的那份不算有人开着。
///
/// An open container that is overwritten or moved: vanilla's block entity is another one, so
/// the menu closes by the next tick and nobody holds the new one open.
#[test]
fn an_open_menu_closes_when_its_block_entity_is_replaced() {
    let lectern = FILLED.iter().find(|b| b.starts_with("lectern")).unwrap();
    for block in [
        "chest",
        "furnace",
        "barrel",
        "ender_chest",
        "brewing_stand",
        "hopper",
        lectern,
    ] {
        // 盖在同一种方块上；和重叠着搬，被开着的那格先清空再放上同一种方块。
        // Over the same block; and an overlapping move, where the open cell is cleared and the
        // same block placed again.
        for (line, open) in [
            (format!("clone {0} {0} {1}", at(FROM), at(TO)), TO),
            (
                format!(
                    "clone {} {} {} replace move",
                    at(FROM),
                    at(FROM.offset(1, 0, 0)),
                    at(FROM.offset(1, 0, 0))
                ),
                FROM.offset(1, 0, 0),
            ),
        ] {
            let (mut global, mut region, id) = fresh();
            for pos in [FROM, FROM.offset(1, 0, 0), TO] {
                set(&mut global, &mut region, id, pos, block);
            }
            let reads = block.starts_with("lectern");
            let opened = if reads {
                crate::lectern::open(&mut region, id, open)
            } else {
                crate::menu::open_block(&mut region, id, open)
            };
            assert!(opened, "{block}");
            let watching = |region: &Region| {
                region.menus.contains_key(&id) || crate::lectern::menu_open(region, id)
            };
            // 先确认菜单不会自己关。
            // First make sure the menu does not close by itself.
            crate::menu::tick(&mut region);
            crate::lectern::tick(&mut region);
            assert!(watching(&region), "{block}");
            run(&mut global, &mut region, id, &line);
            crate::menu::tick(&mut region);
            crate::lectern::tick(&mut region);
            assert!(!watching(&region), "{block}: {line}");
            assert_eq!(crate::container::open_count(&region.containers, open), 0);
        }
    }
}

/// 两个维度之间搬。
///
/// Moving between dimensions.
#[test]
fn block_entities_cross_dimensions() {
    use crate::world::command_dims_tests::{region_holding, run as send, world_with_nether};

    // 命令之后还跑了一刻，试炼刷怪笼和宝库会自己重置。
    // A tick runs after the command, in which trial spawners and vaults reset themselves.
    let resets = |block: &&&str| block.starts_with("trial") || block.starts_with("vault");
    for block in FILLED.iter().filter(|block| !resets(block)) {
        let (mut server, client) = world_with_nether();
        let source = BlockPos::new(2, 100, 2);
        send(
            &mut server,
            &client,
            &format!(
                "execute in the_nether run setblock {} {block} strict",
                at(source)
            ),
        );
        let nether = region_holding(&mut server, DimId::Nether, source.chunk());
        let tag = contents(nether, source);
        assert!(tag.is_some(), "{block}");
        send(
            &mut server,
            &client,
            &format!(
                "clone from the_nether {0} {0} to overworld {1} strict replace move",
                at(source),
                at(TO)
            ),
        );
        let nether = region_holding(&mut server, DimId::Nether, source.chunk());
        assert_eq!(leftovers(nether, source), [""; 0], "{block}");
        let overworld = region_holding(&mut server, DimId::Overworld, TO.chunk());
        let copied = contents(overworld, TO);
        // 冷却、龄期那一刻里也走了，只比键。
        // Cooldowns and ages moved on in that tick too, so compare the keys.
        let keys = |tag: &Option<Vec<(String, Tag)>>| {
            tag.as_ref()
                .map(|tag| tag.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>())
        };
        assert_eq!(keys(&copied), keys(&tag), "{block}");
    }
}
