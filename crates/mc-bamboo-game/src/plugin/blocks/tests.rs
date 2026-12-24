//! 按段的安静写和逐格写逐项对。 / Quiet section writes compared with per-cell writes, item by item.
use super::*;
use mc_bamboo_core::{ChunkPos, LightLayer};
use mc_bamboo_data::{blocks, facts, state_facts};
use mc_bamboo_world::{chunk::HeightmapKind, store::ChunkStore};

pub(super) fn flat() -> Region {
    let mut region = Region::new(2, 20, false);
    region.chunks = ChunkStore::flat();
    region
}

pub(super) fn call<T>(r: &mut Region, work: impl FnOnce(&mut Call<'_, '_>) -> T) -> T {
    let mut call = Call {
        local: None,
        access: Access::Island(r),
        now: 0,
        chat: None,
        damage: None,
        server: None,
        stacks: None,
        effects: Vec::new(),
    };
    let value = work(&mut call);
    assert!(call.effects.is_empty());
    value
}

pub(super) fn cuboid(min: [i32; 3], max: [i32; 3]) -> abi::Area {
    let at = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
    abi::Area {
        dimension: 0,
        min: at(min),
        max: at(max),
    }
}

pub(crate) fn named(name: &str) -> u32 {
    mc_bamboo_plugin::parse_state(name).unwrap() as u32
}

/// 逐格安静写，写完一起收尾。 / Quiet per-cell writes settled together at the end.
pub(crate) fn set_quietly(r: &mut Region, cells: impl IntoIterator<Item = (BlockPos, u32)>) {
    entity_api::block_world(r, |world| {
        for (pos, state) in cells {
            edit::set(world, pos, state, edit::update_flags(abi::EDIT_QUIET));
        }
    });
}

/// 每次跑都一样的随机数。 / Reproducible randomness.
pub(crate) struct Dice(pub u64);
impl Dice {
    pub fn below(&mut self, limit: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as u32 % limit
    }
    fn state(&mut self) -> u32 {
        const TOUCHY: [u32; 10] = [
            blocks::AIR,
            blocks::WATER,
            blocks::SAND,
            blocks::CHEST,
            blocks::LODESTONE,
            blocks::NETHER_PORTAL,
            blocks::GLOWSTONE,
            blocks::TORCH,
            blocks::FURNACE,
            blocks::REDSTONE_WIRE,
        ];
        loop {
            if self.below(2) == 0 {
                return TOUCHY[self.below(10) as usize];
            }
            let state = self.below(blocks::TOTAL_STATES);
            // 洞穴空气写进空段时看先后，这里不比。 / Cave air depends on order in empty sections.
            if state_facts(state) & facts::AIR == 0 {
                return state;
            }
        }
    }
}

const REACH: std::ops::RangeInclusive<i32> = -1..=2;

fn settle(r: &mut Region) {
    while r.chunks.has_pending_light_updates() {
        r.chunks.run_light_updates(1_000_000);
    }
}

pub(crate) fn same(a: &Region, b: &Region, note: &str) {
    let ticks = |r: &Region| {
        let blocks: Vec<_> = r.block_ticks.pending().collect();
        let fluids: Vec<_> = r.block_ticks.pending_fluids().collect();
        (blocks, fluids)
    };
    assert_eq!(ticks(a), ticks(b), "{note} ticks");
    assert_eq!(a.poi.snapshot(), b.poi.snapshot(), "{note} poi");
    assert_eq!(a.dirty.pending(), b.dirty.pending(), "{note} dirty");
    let changed = |r: &Region| {
        r.block_changes
            .changed
            .iter()
            .map(|p| (p.x, p.y, p.z))
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(changed(a), changed(b), "{note} sent");
    assert_eq!(a.block_changes.lodestones, b.block_changes.lodestones);
    for x in REACH {
        for z in REACH {
            let pos = ChunkPos::new(x, z);
            let (ca, cb) = (a.chunks.chunk(pos), b.chunks.chunk(pos));
            for kind in HeightmapKind::ALL {
                assert_eq!(ca.heightmap(kind), cb.heightmap(kind), "{note} {kind:?}");
            }
            for (sa, sb) in ca.sections().iter().zip(cb.sections()) {
                assert_eq!(sa.block_hash(), sb.block_hash(), "{note} {pos:?}");
                assert_eq!(sa.block_count(), sb.block_count(), "{note} {pos:?}");
            }
            let entities: Vec<_> = ca.block_entities().collect();
            assert_eq!(entities, cb.block_entities().collect::<Vec<_>>(), "{note}");
            for entity in entities {
                let at = BlockPos::new(
                    (x << 4) + entity.x as i32,
                    entity.y,
                    (z << 4) + entity.z as i32,
                );
                let read = crate::region::block_entity_cell::read;
                assert_eq!(read(a, at), read(b, at), "{note} {at:?}");
            }
        }
    }
}

fn same_light(a: &Region, b: &Region, note: &str) {
    for x in -16..48 {
        for z in -16..48 {
            for y in -64..0 {
                let pos = BlockPos::new(x, y, z);
                for layer in [LightLayer::Sky, LightLayer::Block] {
                    assert_eq!(
                        a.chunks.light_value(layer, pos),
                        b.chunks.light_value(layer, pos),
                        "{note} {layer:?} {pos:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn quiet_edits_equal_single_writes() {
    for seed in 1..=if cfg!(debug_assertions) { 3 } else { 20 } {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let (mut bulk, mut single) = (flat(), flat());
        for step in 0..8 {
            let note = format!("seed {seed} step {step}");
            let min = [0, 0, 0].map(|_| dice.below(20) as i32);
            let min = [min[0] - 4, min[1] - 66, min[2] - 4];
            let size = [24, 24, 24].map(|most| 1 + dice.below(most) as i32);
            let max: [i32; 3] = std::array::from_fn(|i| min[i] + size[i]);
            let area = cuboid(min, max);
            let pos = |i: usize| {
                let (x, z) = (size[0] as usize, size[2] as usize);
                BlockPos::new(
                    min[0] + (i % x) as i32,
                    min[1] + (i / (x * z)) as i32,
                    min[2] + (i / x % z) as i32,
                )
            };
            let cells = size.iter().product::<i32>() as usize;
            let now = |r: &Region, i| r.chunks.block(pos(i)).unwrap_or(u32::MAX);
            // 已经排着的刻留着，方块换掉也不动。 / Ticks already scheduled stay as they are.
            for r in [&mut bulk, &mut single] {
                r.block_ticks.schedule(
                    pos(0),
                    1,
                    5 + step,
                    mc_bamboo_blocks::ticks::TickPriority::Normal,
                );
            }
            let states: Vec<Handle> = match dice.below(3) {
                0 => {
                    let state = u64::from(dice.state());
                    let only: Vec<Handle> = (dice.below(2) == 0)
                        .then(|| u64::from(now(&single, dice.below(cells as u32) as usize)))
                        .into_iter()
                        .filter(|&s| s != u64::from(u32::MAX))
                        .collect();
                    let expected: Vec<Handle> = (0..cells)
                        .map(|i| {
                            let old = u64::from(now(&single, i));
                            if only.is_empty() || only.contains(&old) {
                                state
                            } else {
                                abi::BLOCK_UNCHANGED
                            }
                        })
                        .collect();
                    let changed = call(&mut bulk, |c| c.fill_blocks(area, state, &only, 0));
                    let differs = |&(i, &s): &(usize, &Handle)| {
                        let old = u64::from(now(&single, i));
                        s != abi::BLOCK_UNCHANGED && old != u64::from(u32::MAX) && s != old
                    };
                    let count = expected.iter().enumerate().filter(differs).count();
                    assert_eq!(changed, Ok(count as u32), "{note}");
                    expected
                }
                kind => {
                    let few: Vec<Handle> = (0..4).map(|_| u64::from(dice.state())).collect();
                    let states: Vec<Handle> = (0..cells)
                        .map(|_| match dice.below(6) {
                            0 => abi::BLOCK_UNCHANGED,
                            1 => u64::from(dice.state()),
                            _ => few[dice.below(4) as usize],
                        })
                        .collect();
                    if kind == 1 {
                        call(&mut bulk, |c| c.write_area(area, &states, 0)).unwrap();
                    } else {
                        let list: Vec<_> = states
                            .iter()
                            .enumerate()
                            .map(|(i, &state)| abi::BlockWrite {
                                pos: position(pos(i)),
                                reserved: 0,
                                state,
                            })
                            .collect();
                        for part in list.chunks(4096) {
                            call(&mut bulk, |c| c.write_blocks(0, part, 0)).unwrap();
                        }
                    }
                    states
                }
            };
            for (i, &state) in states.iter().enumerate() {
                if state != abi::BLOCK_UNCHANGED {
                    entity_api::block_world(&mut single, |world| {
                        edit::set(world, pos(i), state as u32, edit::update_flags(0));
                    });
                }
            }
            same(&bulk, &single, &note);
            // 光照有时拖着没算完就接着写。 / Sometimes write on while light still lags.
            match dice.below(3) {
                0 => [(), ()],
                1 => [&mut bulk, &mut single].map(|r| {
                    r.chunks.run_light_updates(500);
                }),
                _ => [&mut bulk, &mut single].map(settle),
            };
        }
        settle(&mut bulk);
        settle(&mut single);
        same_light(&bulk, &single, &format!("seed {seed}"));
    }
}
