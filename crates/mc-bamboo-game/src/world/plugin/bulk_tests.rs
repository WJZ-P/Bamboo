//! 安静的整段写放进正在跑的世界里，和逐格写的那一份一刻一刻对：机器转着、箱子开着、光照算到一半、
//! 三个维度、世界的顶和底。
//! Whole-section quiet writes in a running world against per-cell ones, tick by tick: machines
//! running, a chest open, light halfway, all three dimensions, the top and bottom of the world.
use std::collections::BTreeMap;

use mc_bamboo_blocks::LevelRandom;
use mc_bamboo_core::{BlockPos, ChunkPos, Direction};
use mc_bamboo_plugin::{BlocksContext, abi};
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{
    super::tests::{Client, Harness, block_changes},
    *,
};
use crate::plugin::{
    self,
    blocks::tests::{Dice, named as state, same, set_quietly},
};

const NEAR: std::ops::RangeInclusive<i32> = -1..=2;

struct Stage {
    h: Harness,
    client: Client,
    dim: DimId,
}

impl Stage {
    fn new(dim: DimId) -> Self {
        let mut h = Harness::new_loaded_with_drive(3, crate::island::IslandDrive::Lockstep);
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
        }
        h.world.install_plugins(mc_bamboo_plugin::noop(), false);
        let client = h.join_and_settle("Builder");
        h.receive_all_chunks(&client);
        let mut stage = Self { h, client, dim };
        if dim != DimId::Overworld {
            for (x, z) in NEAR.flat_map(|x| NEAR.map(move |z| (x, z))) {
                stage.h.world.force_chunk_in(dim, ChunkPos::new(x, z), true);
            }
            for _ in 0..40 {
                stage.h.tick();
            }
        }
        let region = stage.region();
        region.random = LevelRandom::new(7);
        region.sound_seed_generator = LevelRandom::new(7);
        stage
    }

    fn region(&mut self) -> &mut Region {
        let id = self
            .h
            .world
            .islands
            .island_of_chunk_in(self.dim, ChunkPos::new(0, 0))
            .unwrap();
        &mut self.h.world.islands.get_mut(id).unwrap().region
    }

    fn call<T>(&mut self, work: impl FnOnce(&mut Call<'_, '_>) -> T) -> T {
        plugin::scoped(self.region(), |_, call, _| work(call)).unwrap()
    }

    /// 带通知放一格，机器才转得起来。 / Place with updates so that machines run.
    fn build(&mut self, x: i32, y: i32, z: i32, name: &str) {
        let cell = abi::BlockWrite {
            pos: abi::BlockPos { x, y, z },
            state: state(name).into(),
            ..Default::default()
        };
        let dim = self.dim.index() as u64;
        self.call(|call| call.write_blocks(dim, &[cell], abi::EDIT_ALL))
            .unwrap();
    }

    fn data(&mut self, x: i32, y: i32, z: i32, snbt: &str) {
        let tag = mc_bamboo_nbt::parse_snbt(snbt).unwrap();
        let pos = BlockPos::new(x, y, z);
        crate::region::block_entity_cell::write(self.region(), pos, &tag).unwrap();
    }

    fn furnish(&mut self, y: i32) {
        // 侦测器对着侦测器，一直响；旁边的粘性活塞跟着来回推。
        // Two observers watching each other never stop; the sticky piston beside them keeps moving.
        for z in [2, 9] {
            self.build(4, y, z, "minecraft:sticky_piston[facing=up]");
            self.build(4, y + 1, z, "minecraft:slime_block");
            self.build(3, y, z, "minecraft:observer[facing=west]");
            self.build(2, y, z, "minecraft:observer[facing=east]");
        }
        self.build(0, y, 0, "minecraft:chest[facing=north,type=left]");
        self.build(1, y, 0, "minecraft:chest[facing=north,type=right]");
        self.data(
            0,
            y,
            0,
            r#"{Items:[{Slot:0b,id:"minecraft:diamond",count:9}]}"#,
        );
        self.build(16, y, 8, "minecraft:chest");
        self.build(16, y + 1, 8, "minecraft:hopper");
        self.data(
            16,
            y + 1,
            8,
            r#"{Items:[{Slot:0b,id:"minecraft:stick",count:64}]}"#,
        );
        self.build(8, y + 3, 14, "minecraft:water");
        self.build(9, y + 5, 3, "minecraft:sand");
        self.build(12, y, 12, "minecraft:red_bed[facing=east,part=foot]");
        self.build(13, y, 12, "minecraft:red_bed[facing=east,part=head]");
        self.build(14, y, 5, "minecraft:oak_door[half=lower]");
        self.build(14, y + 1, 5, "minecraft:oak_door[half=upper]");
        self.build(6, y, 6, "minecraft:furnace");
        self.data(
            6,
            y,
            6,
            r#"{Items:[{Slot:0b,id:"minecraft:sand",count:9},{Slot:1b,id:"minecraft:coal",count:2}]}"#,
        );
        for x in 5..12 {
            self.build(x, y, 1, "minecraft:redstone_wire");
        }
        self.build(12, y, 1, "minecraft:redstone_torch");
    }

    fn entities(&mut self) -> Vec<String> {
        let mut all: Vec<_> = self
            .region()
            .entities
            .iter_public()
            .map(|e| format!("{:?} {:?}", e.kind, e.position))
            .collect();
        all.sort();
        all
    }
}

/// 逐格写一遍，次序和按段的一样：一块一块，一段一段。
/// The same cells one by one, in section order: chunk by chunk, section by section.
fn write_singly(r: &mut Region, mut cells: Vec<(BlockPos, u32)>) {
    cells.sort_by_key(|(pos, _)| (pos.chunk(), pos.y >> 4, pos.y, pos.z, pos.x));
    // 一口气写完再收尾：开着的大箱子两半一起换掉时，菜单在都换完以后才关，和按段写一样。
    // In one go: a menu open on a double chest closes once both halves are gone, as with sections.
    set_quietly(r, cells);
}

#[test]
fn quiet_edits_in_a_running_world_equal_single_writes() {
    const KINDS: [&str; 16] = [
        "minecraft:air",
        "minecraft:stone",
        "minecraft:glowstone",
        "minecraft:water",
        "minecraft:sand",
        "minecraft:chest",
        "minecraft:hopper",
        "minecraft:red_bed[part=head]",
        "minecraft:oak_door[half=upper]",
        "minecraft:redstone_block",
        "minecraft:redstone_wire",
        "minecraft:sticky_piston[facing=up,extended=true]",
        "minecraft:lectern",
        "minecraft:grass_block",
        "minecraft:tinted_glass",
        "minecraft:observer[facing=east]",
    ];
    for dim in DimId::ALL {
        let mut stages = [Stage::new(dim), Stage::new(dim)];
        let height = stages[0].region().chunks.height();
        // 测试地形的地面在最低层上面四格。 / The test terrain is four layers deep.
        let floor = height.min_y() + 4;
        stages.iter_mut().for_each(|s| s.furnish(floor));
        if dim == DimId::Overworld {
            for s in &mut stages {
                s.h.move_to(&s.client, 1.5, 2.5);
                let click = PlayRequest::UseItemOn {
                    hand: mc_bamboo_core::Hand::Main,
                    pos: BlockPos::new(0, floor, 0),
                    face: Direction::Up,
                    cursor: (0.5, 0.5, 0.5),
                    inside: false,
                    world_border_hit: false,
                    sequence: 1,
                };
                s.h.request(&s.client, click);
                s.h.tick();
                let open = crate::container::open_count(
                    &s.region().containers,
                    BlockPos::new(0, floor, 0),
                );
                assert_eq!(open, 1, "the chest is open");
            }
        }
        for seed in 1..=if cfg!(debug_assertions) { 2 } else { 12 } {
            let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
            for step in 0..12 {
                let note = format!("{dim} seed {seed} step {step}");
                let size = [20, 20, 20].map(|most| 1 + dice.below(most) as i32);
                let top = height.max_y() + 1;
                let y = match dice.below(4) {
                    0 => top - 1 - dice.below(size[1] as u32 + 2) as i32,
                    1 => floor - 6 + dice.below(4) as i32,
                    _ => floor + dice.below(12) as i32,
                };
                let min = [dice.below(26) as i32 - 8, y, dice.below(26) as i32 - 8];
                let corner = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
                let area = abi::Area {
                    dimension: dim.index() as u64,
                    min: corner(min),
                    max: corner(std::array::from_fn(|i| min[i] + size[i])),
                };
                let few: Vec<u32> = (0..3)
                    .map(|_| state(KINDS[dice.below(16) as usize]))
                    .collect();
                let sparse = dice.below(3);
                let count = size.iter().product::<i32>();
                let states: Vec<u64> = (0..count)
                    .map(|_| match (sparse, dice.below(4)) {
                        (0, _) => few[0].into(),
                        (_, 0) => abi::BLOCK_UNCHANGED,
                        (_, 1) => state(KINDS[dice.below(16) as usize]).into(),
                        (_, _) => few[dice.below(3) as usize].into(),
                    })
                    .collect();
                let changed =
                    stages[0].call(|call| call.write_area(area, &states, abi::EDIT_QUIET));
                let cells: Vec<_> = states
                    .iter()
                    .enumerate()
                    .filter(|&(_, &state)| state != abi::BLOCK_UNCHANGED)
                    .map(|(i, &state)| {
                        let (i, [x, _, z]) = (i as i32, size);
                        let pos =
                            BlockPos::new(min[0] + i % x, min[1] + i / (x * z), min[2] + i / x % z);
                        (pos, state as u32)
                    })
                    .collect();
                let region = stages[1].region();
                let differs = |&&(pos, state): &&(BlockPos, u32)| {
                    region.chunks.block(pos).is_some_and(|old| old != state)
                };
                assert_eq!(
                    changed,
                    Ok(cells.iter().filter(differs).count() as u32),
                    "{note}"
                );
                write_singly(region, cells);
                for _ in 0..dice.below(3) + 1 {
                    let [a, b] = &mut stages;
                    a.h.tick();
                    b.h.tick();
                    same(a.region(), b.region(), &note);
                    assert_eq!(a.entities(), b.entities(), "{note}");
                    let seen = |s: &Stage| -> BTreeMap<_, _> {
                        let changes = block_changes(&s.client.take_frames());
                        changes
                            .into_iter()
                            .map(|(pos, state)| ((pos.x, pos.y, pos.z), state))
                            .collect()
                    };
                    assert_eq!(seen(a), seen(b), "{note}");
                    let open = |s: &mut Stage| {
                        let pos = BlockPos::new(0, floor, 0);
                        crate::container::open_count(&s.region().containers, pos)
                    };
                    assert_eq!(open(a), open(b), "{note}");
                }
            }
        }
        let [a, b] = &mut stages;
        for s in [&mut *a, &mut *b] {
            for _ in 0..200 {
                s.h.tick();
            }
            s.region().chunks.finish_light_updates();
        }
        let (a, b) = (a.region(), b.region());
        same(a, b, "at the end");
        for (x, z) in (-16..48).flat_map(|x| (-16..48).map(move |z| (x, z))) {
            for y in (floor - 4..floor + 48).chain(height.max_y() - 40..height.max_y() + 1) {
                let pos = BlockPos::new(x, y, z);
                for layer in [
                    mc_bamboo_core::LightLayer::Sky,
                    mc_bamboo_core::LightLayer::Block,
                ] {
                    let light = |r: &Region| r.chunks.light_value(layer, pos);
                    assert_eq!(light(a), light(b), "{dim} {layer:?} {pos:?}");
                }
            }
        }
    }
}
