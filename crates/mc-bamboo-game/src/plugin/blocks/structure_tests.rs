//! 模板：抓、放、转、裁、编成官方文件再读回来。
//! Structures: capturing, placing, turning, clipping and the round trip through vanilla files.
use std::sync::Arc;

use super::{
    place::Plan,
    template::Template,
    tests::{Dice, cuboid, flat, same},
    *,
};
use crate::command::place::{Placement, place_loaded};
use mc_bamboo_blocks::{
    archive::entity::read_entity_tree, entity::ChunkEntities, ticks::TickPriority,
};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::{Tag, parse_snbt};
use mc_bamboo_worldgen::structure::template::StructureTemplate;

const LO: [i32; 3] = [3, -61, 5];
const HI: [i32; 3] = [30, -38, 24];

fn spec(at: [i32; 3], flags: u32) -> abi::PlaceSpec {
    let [x, y, z] = at;
    abi::PlaceSpec {
        at: abi::BlockPos { x, y, z },
        flags: flags | abi::PLACE_NOW,
        ..Default::default()
    }
}

fn place(r: &mut Region, template: &Arc<Template>, spec: &abi::PlaceSpec) {
    Plan::new(template.clone(), spec).unwrap().run_now(r);
}

fn put(r: &mut Region, [x, y, z]: [i32; 3], state: u32) {
    entity_api::block_world(r, |world| {
        edit::set(world, BlockPos::new(x, y, z), state, edit::update_flags(0));
    });
}

fn data(r: &mut Region, [x, y, z]: [i32; 3], snbt: &str) {
    let tag = parse_snbt(snbt).unwrap();
    crate::region::block_entity_cell::write(r, BlockPos::new(x, y, z), &tag).unwrap();
}

fn summon(r: &mut Region, snbt: &str) {
    let rows = read_entity_tree(&parse_snbt(snbt).unwrap(), &mut 0)
        .unwrap()
        .unwrap();
    let home = rows[0].public.chunk_position();
    assert!(r.chunks.is_loaded(home));
    r.entities
        .insert_chunk(ChunkEntities::from_parts(rows, Vec::new()));
}

/// 一座小场地：随机的方块，几个带数据的，再加挂着、站着、骑着的实体。
/// A small arena: random blocks, a few with data, and entities hanging, standing and riding.
fn arena(r: &mut Region) {
    let mut dice = Dice(0x5bd1_e995);
    let states: Vec<u32> = [
        "minecraft:oak_stairs[facing=east,shape=inner_left]",
        "minecraft:oak_log[axis=x]",
        "minecraft:glowstone",
        "minecraft:red_bed[facing=west,part=head]",
        "minecraft:rail[shape=ascending_east]",
        "minecraft:stone",
        "minecraft:air",
        "minecraft:water[level=3]",
        "minecraft:lodestone",
    ]
    .into_iter()
    .map(Call::parse_state)
    .collect();
    for y in LO[1]..HI[1] {
        for z in LO[2]..HI[2] {
            for x in LO[0]..HI[0] {
                put(r, [x, y, z], states[dice.below(9) as usize]);
            }
        }
    }
    let [x, y, z] = LO;
    put(r, [x, y, z], blocks::STRUCTURE_VOID);
    put(r, [x + 4, y + 2, z + 4], blocks::CHEST);
    data(
        r,
        [x + 4, y + 2, z + 4],
        r#"{Items:[{Slot:3b,id:"minecraft:diamond",count:7}],CustomName:"Loot"}"#,
    );
    put(r, [x + 17, y + 8, z + 2], blocks::OAK_SIGN);
    data(
        r,
        [x + 17, y + 8, z + 2],
        r#"{front_text:{messages:["Red base","","",""]}}"#,
    );
    let at = |dx: f64, dy: f64, dz: f64| {
        let [x, y, z] = LO.map(f64::from);
        format!("[{}d,{}d,{}d]", x + dx, y + dy, z + dz)
    };
    let block =
        |dx: i32, dy: i32, dz: i32| format!("[I;{},{},{}]", LO[0] + dx, LO[1] + dy, LO[2] + dz);
    summon(
        r,
        &format!(
            r#"{{id:"minecraft:item_frame",Pos:{},Facing:5b,block_pos:{},
                Item:{{id:"minecraft:compass",count:1}},ItemRotation:3b}}"#,
            at(9.03125, 5.5, 6.5),
            block(9, 5, 6),
        ),
    );
    summon(
        r,
        &format!(
            r#"{{id:"minecraft:painting",Pos:{},facing:0b,block_pos:{},variant:"minecraft:kebab"}}"#,
            at(12.5, 5.5, 3.03125),
            block(12, 5, 3),
        ),
    );
    summon(
        r,
        &format!(
            r#"{{id:"minecraft:armor_stand",Pos:{},Rotation:[30f,0f],
                BukkitValues:{{"demo:role":"guard"}}}}"#,
            at(20.25, 3.0, 10.75),
        ),
    );
    summon(
        r,
        &format!(
            r#"{{id:"minecraft:oak_boat",Pos:{},Rotation:[90f,0f],
                Passengers:[{{id:"minecraft:pig",Pos:{}}}]}}"#,
            at(6.5, 1.0, 14.5),
            at(6.5, 1.2, 14.5),
        ),
    );
}

impl Call<'_, '_> {
    fn parse_state(name: &str) -> u32 {
        queries::parse(name).unwrap() as u32
    }
}

/// 一片里的实体，去掉 UUID，按种类和位置排好。
/// Entities in a box without their UUIDs, sorted by type and place.
fn entities(r: &Region, lo: [i32; 3], hi: [i32; 3]) -> Vec<String> {
    let captured = Template::capture(r, cuboid(lo, hi), true).unwrap();
    let strip = |entry: &template::EntityData| {
        fn clean(fields: Vec<(String, Tag)>) -> Vec<(String, Tag)> {
            let fields: Vec<_> = fields
                .into_iter()
                .filter(|(key, _)| key != "UUID")
                .map(|(key, value)| match value {
                    Tag::Compound(inner) => (key, Tag::Compound(clean(inner))),
                    Tag::List(list) => {
                        let list = list.into_iter().map(|tag| match tag {
                            Tag::Compound(inner) => Tag::Compound(clean(inner)),
                            tag => tag,
                        });
                        (key, Tag::List(list.collect()))
                    }
                    value => (key, value),
                })
                .collect();
            fields
        }
        let fields = clean(template::unpacked(&entry.nbt).unwrap());
        template::sorted(Tag::Compound(fields)).to_snbt()
    };
    let mut all: Vec<_> = captured.entities.iter().map(strip).collect();
    all.sort();
    all
}

/// 一片里的方块和方块实体。 / Blocks and block entities of a box.
fn contents(r: &Region, lo: [i32; 3], hi: [i32; 3]) -> Vec<(u32, Option<Tag>)> {
    let mut all = Vec::new();
    for y in lo[1]..hi[1] {
        for z in lo[2]..hi[2] {
            for x in lo[0]..hi[0] {
                let pos = BlockPos::new(x, y, z);
                let data = template::cell_nbt(r, pos).map(|bytes| {
                    template::sorted(Tag::Compound(template::unpacked(&bytes).unwrap()))
                });
                all.push((r.chunks.block(pos).unwrap(), data));
            }
        }
    }
    all
}

#[test]
fn a_wrecked_arena_comes_back_whole() {
    let mut r = flat();
    arena(&mut r);
    let template = Arc::new(Template::capture(&r, cuboid(LO, HI), true).unwrap());
    let info = template.info();
    assert_eq!((info.block_entities, info.entities), (2, 4));
    let (before, stood) = (contents(&r, LO, HI), entities(&r, LO, HI));
    assert_eq!(stood.len(), 4);

    let [x, y, z] = LO;
    put(&mut r, [x + 4, y + 2, z + 4], blocks::AIR);
    data(
        &mut r,
        [x + 17, y + 8, z + 2],
        r#"{front_text:{messages:["scribble","","",""]}}"#,
    );
    for dx in 0..20 {
        put(&mut r, [x + dx, y + 9, z + 9], blocks::FIRE);
        let pos = BlockPos::new(x + dx, y + 9, z + 9);
        let fire = mc_bamboo_data::block_id_of_state(blocks::FIRE).unwrap();
        r.block_ticks.schedule(pos, fire, 3, TickPriority::Normal);
        r.block_ticks
            .schedule(pos.offset(0, 60, 0), fire, 3, TickPriority::Normal);
    }
    let standing: Vec<i32> = template::roots_in(
        &r,
        cuboid(LO, HI),
        BlockPos::new(LO[0], LO[1], LO[2]),
        BlockPos::new(HI[0], HI[1], HI[2]),
    );
    entity_api::block_world(&mut r, |world| world.remove_entity(standing[0]));
    summon(
        &mut r,
        &format!(
            r#"{{id:"minecraft:item",Pos:[{}d,{}d,{}d],Item:{{id:"minecraft:stick",count:1}}}}"#,
            x + 3,
            y + 3,
            z + 3
        ),
    );
    assert_ne!(contents(&r, LO, HI), before);
    assert_ne!(entities(&r, LO, HI), stood);

    let all = abi::PLACE_ENTITIES | abi::PLACE_CLEAR_ENTITIES;
    place(&mut r, &template, &spec(LO, all));
    for (index, pair) in before.iter().zip(contents(&r, LO, HI)).enumerate() {
        assert_eq!(*pair.0, pair.1, "cell {index}");
    }
    assert_eq!(entities(&r, LO, HI), stood);
    // 里面排着的刻没了，外面的还在。 / Ticks inside are gone, those outside stay.
    assert_eq!(r.block_ticks.pending().count(), 20);
    // 再贴一次，一段都不该动。 / Placing it again touches nothing.
    r.dirty.take();
    r.block_changes.changed.clear();
    let revisions: Vec<_> = (0..2)
        .map(|x| r.chunks.revision(mc_bamboo_core::ChunkPos::new(x, 0)))
        .collect();
    place(&mut r, &template, &spec(LO, 0));
    assert!(r.block_changes.changed.is_empty() && r.dirty.pending().is_empty());
    for (x, revision) in revisions.into_iter().enumerate() {
        let pos = mc_bamboo_core::ChunkPos::new(x as i32, 0);
        assert_eq!(r.chunks.revision(pos), revision);
    }
}

/// 展示框和画跟着转，骑着的跟着坐骑走。 / Frames and paintings turn along; riders follow their mount.
#[test]
fn hanging_and_riding_entities_turn_with_the_walls() {
    let mut source = flat();
    arena(&mut source);
    let template = Arc::new(Template::capture(&source, cuboid(LO, HI), true).unwrap());
    // 展示框朝东、画朝南，按旋转和镜像依次应该朝哪。
    // The frame faces east and the painting south; where they face after each turn.
    for (rotation, mirror, frame, painting) in [
        (0, 0, 5, 0),
        (1, 0, 3, 1),
        (2, 0, 4, 2),
        (3, 0, 2, 3),
        (0, 1, 5, 2),
        (0, 2, 4, 0),
        (1, 2, 2, 1),
    ] {
        let mut r = flat();
        let spec = abi::PlaceSpec {
            rotation,
            mirror,
            ..spec([40, -40, 40], abi::PLACE_ENTITIES)
        };
        place(&mut r, &template, &spec);
        let all = entities(&r, [0, -60, 0], [80, 0, 80]);
        let has = |text: String| all.iter().any(|entity| entity.contains(&text));
        assert!(
            has(format!("Facing:{frame}b")),
            "{rotation} {mirror} {all:?}"
        );
        assert!(
            has(format!("facing:{painting}b")),
            "{rotation} {mirror} {all:?}"
        );
        let pigs: Vec<_> = r
            .entities
            .iter_public()
            .filter(|public| public.vehicle.is_some())
            .map(|public| {
                let boat = r.entities.public_at(public.vehicle.unwrap()).unwrap();
                (
                    public.position.x - boat.position.x,
                    public.position.z - boat.position.z,
                )
            })
            .collect();
        assert_eq!(pigs, [(0.0, 0.0)], "{rotation} {mirror}");
    }
}

/// 十二种朝向都和官方 `/place template` 放出来的比，文件也绕一圈。
/// All twelve orientations against vanilla `/place template`, through the file format as well.
#[test]
fn every_orientation_matches_the_vanilla_placement() {
    let mut source = flat();
    arena(&mut source);
    let captured = Arc::new(Template::capture(&source, cuboid(LO, HI), true).unwrap());
    let file = captured.encode().unwrap();
    let vanilla = StructureTemplate::parse(&file).unwrap();
    let decoded = Arc::new(Template::decode(&file).unwrap());
    let summary = |t: &Template| {
        let info = t.info();
        (info.blocks, info.block_entities, info.entities)
    };
    assert_eq!(summary(&captured), summary(&decoded));
    let mut raw = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&file[..]), &mut raw).unwrap();
    assert_eq!(summary(&Template::decode(&raw).unwrap()), summary(&decoded));

    let at = [10, -50, 9];
    let (lo, hi) = ([-20, -52, -20], [40, -25, 40]);
    for rotation in 0..4 {
        for mirror in 0..3 {
            let note = format!("rotation {rotation} mirror {mirror}");
            let mut expected = flat();
            let options = Placement {
                mirror,
                rotation,
                strict: true,
                integrity: 1.0,
                seed: 1,
                ignore_entities: false,
            };
            let pos = BlockPos::new(at[0], at[1], at[2]);
            assert!(place_loaded(
                &mut expected,
                PlayerId(1),
                &vanilla,
                pos,
                &options
            ));
            for template in [&captured, &decoded] {
                let mut placed = flat();
                let spec = abi::PlaceSpec {
                    rotation,
                    mirror,
                    ..spec(at, abi::PLACE_ENTITIES)
                };
                place(&mut placed, template, &spec);
                let (ours, theirs) = (contents(&placed, lo, hi), contents(&expected, lo, hi));
                for (cell, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
                    assert_eq!(ours.0, theirs.0, "{note} cell {cell}");
                }
                let mut turned = entities(&placed, lo, hi);
                assert_eq!(turned.len(), 4, "{note}");
                // 官方不改乘客的位置，这里跟着坐骑走，所以不比。
                // Vanilla leaves riders where they were saved; ours follow, so they are left out.
                turned.retain(|entity| !entity.contains("Passengers"));
                let mut theirs = entities(&expected, lo, hi);
                theirs.retain(|entity| !entity.contains("Passengers"));
                assert_eq!(turned.len(), 3);
                if rotation == 0 && mirror == 0 {
                    assert_eq!(turned, theirs, "{note}");
                }
                for (ours, theirs) in turned.iter().zip(&theirs) {
                    if ours.contains("armor_stand") {
                        assert_eq!(ours, theirs, "{note}");
                    }
                }
            }
        }
    }
}

/// 对着整段抄的和逐格取的两条路写出来一样；裁剪和跳过空气也对。
/// Copying whole sections and sampling cells agree, as do clipping and skipping air.
#[test]
fn clips_and_air_are_honoured_on_both_paths() {
    let mut source = flat();
    arena(&mut source);
    let template = Arc::new(Template::capture(&source, cuboid(LO, HI), false).unwrap());
    let clip = ([5, -60, -100], [22, -41, 11]);
    for at in [
        LO,
        [LO[0] + 1, LO[1], LO[2] - 16],
        [LO[0] - 16, LO[1], LO[2]],
    ] {
        for flags in [0, abi::PLACE_SKIP_AIR, abi::PLACE_CLIP] {
            let (mut placed, mut expected) = (flat(), flat());
            for r in [&mut placed, &mut expected] {
                put(r, [at[0] + 6, at[1] + 6, at[2] + 3], blocks::GOLD_BLOCK);
            }
            let corner = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
            let spec = abi::PlaceSpec {
                clip_min: corner(clip.0),
                clip_max: corner(clip.1),
                ..spec(at, flags)
            };
            place(&mut placed, &template, &spec);
            for (cell, (state, nbt)) in contents(&source, LO, HI).into_iter().enumerate() {
                let size = [0, 1, 2].map(|i| (HI[i] - LO[i]) as usize);
                let to = [
                    at[0] + (cell % size[0]) as i32,
                    at[1] + (cell / (size[0] * size[2])) as i32,
                    at[2] + (cell / size[0] % size[2]) as i32,
                ];
                let clipped = flags == abi::PLACE_CLIP
                    && (0..3).any(|i| !(clip.0[i]..clip.1[i]).contains(&to[i]));
                let skipped = flags == abi::PLACE_SKIP_AIR && state == blocks::AIR;
                if clipped || skipped || state == blocks::STRUCTURE_VOID {
                    continue;
                }
                put(&mut expected, to, state);
                if let Some(nbt) = nbt {
                    let pos = BlockPos::new(to[0], to[1], to[2]);
                    crate::region::block_entity_cell::write(&mut expected, pos, &nbt).unwrap();
                }
            }
            same(&placed, &expected, &format!("at {at:?} flags {flags}"));
        }
    }
}

#[test]
fn bad_files_and_places_are_turned_away() {
    let bad = |file: &[u8]| Template::decode(file).err();
    let named = |snbt: &str| {
        let mut bytes = Vec::new();
        parse_snbt(snbt).unwrap().write_named("", &mut bytes);
        bytes
    };
    let palette = r#"palette:[{id:"minecraft:stone"}],entities:[]"#;
    assert_eq!(bad(b"\x0a"), Some(Status::INVALID));
    assert_eq!(bad(b"\x1f\x8bnot gzip"), Some(Status::INVALID));
    assert_eq!(bad(&named("{}")), Some(Status::INVALID));
    let newer = format!("{{size:[1,1,1],blocks:[],{palette},DataVersion:999999}}");
    assert_eq!(bad(&named(&newer)), Some(Status::TOO_OLD));
    let stray = format!("{{size:[1,1,1],blocks:[{{pos:[0,0,0],state:4}}],{palette}}}");
    assert_eq!(bad(&named(&stray)), Some(Status::INVALID));
    let vast = format!("{{size:[100000,384,100000],blocks:[],{palette}}}");
    assert_eq!(bad(&named(&vast)), Some(Status::REFUSED));
    let fine =
        format!("{{size:[2,1,1],blocks:[{{pos:[1,0,0],state:0}}],{palette},DataVersion:5023}}");
    let template = Arc::new(Template::decode(&named(&fine)).unwrap());
    assert_eq!(template.info().blocks, 1);
    // 文件里没写的格不动。 / Cells the file leaves out are not touched.
    let mut r = flat();
    put(&mut r, [0, 0, 0], blocks::GOLD_BLOCK);
    place(&mut r, &template, &spec([0, 0, 0], 0));
    let block = |x| r.chunks.block(BlockPos::new(x, 0, 0));
    assert_eq!(
        (block(0), block(1)),
        (Some(blocks::GOLD_BLOCK), Some(blocks::STONE))
    );
    let refused = |spec: &abi::PlaceSpec| Plan::new(template.clone(), spec).err();
    assert_eq!(refused(&spec([30_000_000, 0, 0], 0)), Some(Status::INVALID));
    let nowhere = abi::PlaceSpec {
        dimension: 9,
        ..Default::default()
    };
    assert_eq!(refused(&nowhere), Some(Status::NOT_OWNED));
}

/// 归一个区块、身子却在下一个区块的实体（宽的画就是），不会被下一个区块清掉；原来在那里的会。
/// An entity filed under one chunk whose position is in the next, as wide paintings are, survives
/// the clearing of that next chunk, unlike what stood there before.
#[test]
fn placed_entities_outlive_the_clearing_next_door() {
    let stand = r#"{pos:[17.5d,1d,3.5d],blockPos:[15,1,3],nbt:{id:"minecraft:armor_stand",Pos:[17.5d,1d,3.5d]}}"#;
    let file =
        format!("{{size:[32,4,16],blocks:[],palette:[],entities:[{stand}],DataVersion:5023}}");
    let mut bytes = Vec::new();
    parse_snbt(&file).unwrap().write_named("", &mut bytes);
    let template = Arc::new(Template::decode(&bytes).unwrap());
    let mut r = flat();
    let all = abi::PLACE_ENTITIES | abi::PLACE_CLEAR_ENTITIES;
    for _ in 0..3 {
        place(&mut r, &template, &spec([0, 0, 0], all));
        assert_eq!(entities(&r, [0, 0, 0], [32, 4, 16]).len(), 1);
    }
}

#[test]
fn a_plugin_has_its_own_shelf_with_a_limit() {
    let shelves = template::Structures::default();
    let r = flat();
    let small = || Template::capture(&r, cuboid([0, 0, 0], [1, 1, 1]), false).unwrap();
    let first = shelves.insert(0, small()).unwrap();
    for _ in 1..256 {
        shelves.insert(0, small()).unwrap();
    }
    assert_eq!(shelves.insert(0, small()), Err(Status::REFUSED));
    let other = shelves.insert(1, small()).unwrap();
    assert_eq!(shelves.get(1, first).err(), Some(Status::NOT_FOUND));
    shelves.remove(0, first).unwrap();
    assert_eq!(shelves.remove(0, first), Err(Status::NOT_FOUND));
    shelves.insert(0, small()).unwrap();
    // 第一次编的留给紧跟着的第二次。 / The first encoding is kept for the call right after it.
    assert_eq!(shelves.encode(1, other), shelves.encode(1, other));
    shelves.reclaim(|plugin| plugin == 1);
    assert_eq!(shelves.get(1, other).err(), Some(Status::NOT_FOUND));
}
