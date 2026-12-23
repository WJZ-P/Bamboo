//! 整段写和逐格写逐项对。 / Whole-section writes compared with per-cell writes, field by field.
use super::*;
use crate::store::ChunkStore;
use mc_bamboo_core::{ChunkPos, LightLayer};
use mc_bamboo_data::{blocks, facts, state_facts};

/// 每次跑都一样的随机数。 / Reproducible randomness.
struct Dice(u64);
impl Dice {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as u32 % limit
    }
    fn state(&mut self) -> u32 {
        loop {
            let state = self.below(blocks::TOTAL_STATES);
            // 洞穴空气和虚空空气写进空段时看先后，这里不比。
            // Cave and void air depend on order in empty sections and are left out.
            let odd_air = state_facts(state) & facts::AIR != 0 && state != blocks::AIR;
            if !has_block_entity(state) && !odd_air {
                return state;
            }
        }
    }
}

fn same(bulk: &ChunkStore, cells: &ChunkStore, note: &str) {
    for x in -1..=2 {
        for z in -1..=2 {
            let pos = ChunkPos::new(x, z);
            let (a, b) = (bulk.chunk(pos), cells.chunk(pos));
            assert_eq!(
                a.sky_light_sources(),
                b.sky_light_sources(),
                "{note} {pos:?}"
            );
            assert_eq!(
                a.randomly_ticking_sections(),
                b.randomly_ticking_sections(),
                "{note}"
            );
            for kind in HeightmapKind::ALL {
                assert_eq!(
                    a.heightmap(kind),
                    b.heightmap(kind),
                    "{note} {kind:?} {pos:?}"
                );
            }
            for (index, (a, b)) in a.sections().iter().zip(b.sections()).enumerate() {
                assert_eq!(a.packed(), b.packed(), "{note} section {index}");
                assert_eq!(a.block_hash(), b.block_hash(), "{note}");
                assert_eq!(a.block_count(), b.block_count(), "{note}");
                assert_eq!(a.fluid_count(), b.fluid_count(), "{note}");
                assert_eq!(a.is_randomly_ticking(), b.is_randomly_ticking(), "{note}");
                assert_eq!(
                    a.dangerous_path_neighbor_count(),
                    b.dangerous_path_neighbor_count()
                );
            }
        }
    }
}

fn same_light(bulk: &ChunkStore, cells: &ChunkStore, note: &str) {
    for x in -16..48 {
        for z in -16..48 {
            for y in -64..-8 {
                let pos = BlockPos::new(x, y, z);
                for layer in [LightLayer::Sky, LightLayer::Block] {
                    assert_eq!(
                        bulk.light_value(layer, pos),
                        cells.light_value(layer, pos),
                        "{note} {layer:?} {pos:?}"
                    );
                }
            }
        }
    }
}

impl Section {
    fn packed(&self) -> (Vec<u32>, Vec<u64>) {
        self.blocks.packed_for_disk()
    }
}

/// 随机的一段：几种状态、稀疏程度和形状都变。
/// A random section with varying palette size, density and shape.
fn target(dice: &mut Dice) -> Box<[u32; BLOCKS_PER_SECTION]> {
    let palette: Vec<u32> = (0..1 + dice.below(20))
        .map(|_| match dice.below(4) {
            0 => blocks::AIR,
            1 => blocks::STONE,
            _ => dice.state(),
        })
        .collect();
    let rate = [1, 2, 30, 900][dice.below(4) as usize];
    let whole = dice.below(3) == 0;
    let mut cells = Box::new([KEEP; BLOCKS_PER_SECTION]);
    let one = palette[0];
    for cell in cells.iter_mut() {
        if whole {
            *cell = one;
        } else if dice.below(rate) == 0 {
            *cell = palette[dice.below(palette.len() as u32) as usize];
        }
    }
    cells
}

#[test]
fn whole_sections_equal_single_cells() {
    for seed in 1..=if cfg!(debug_assertions) { 5 } else { 60 } {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let mut bulk = ChunkStore::flat();
        let mut single = bulk.clone();
        let mut edit = SectionEdit::default();
        for step in 0..14 {
            let pos = ChunkPos::new(dice.below(2) as i32, dice.below(2) as i32);
            let section_y = -4 + dice.below(3) as i32;
            let cells = target(&mut dice);
            let corner = BlockPos::new(pos.x << 4, section_y << 4, pos.z << 4);
            let section = &bulk.chunk(pos).sections()[(section_y + 4) as usize];
            let whole = (dice.below(2) == 0 && !cells.contains(&KEEP))
                .then(|| PalettedContainer::from_cells(&cells));
            let goal = match &whole {
                Some(whole) => SectionTarget::Whole(whole),
                None => SectionTarget::Cells(&cells),
            };
            let planned = edit.plan(section, goal);
            let expected = (0..4096u16)
                .filter(|&cell| {
                    let state = cells[usize::from(cell)];
                    state != KEEP && single.set_block(cell_pos(corner, cell), state)
                })
                .count();
            assert_eq!(edit.changes().len(), expected, "seed {seed} step {step}");
            assert_eq!(planned, expected != 0);
            let before = bulk.revision(pos);
            bulk.write_section(pos, section_y, &edit, whole.as_ref());
            assert_eq!(bulk.revision(pos) != before, planned);
            let note = format!("seed {seed} step {step}");
            same(&bulk, &single, &note);
            // 有时让光照落后几步，改之前的样子也要留对。
            // Sometimes let the light lag, so the kept history is exercised too.
            match dice.below(3) {
                0 => {
                    bulk.finish_light_updates();
                    single.finish_light_updates();
                    same_light(&bulk, &single, &note);
                }
                1 => {
                    bulk.run_light_updates(200);
                    single.run_light_updates(200);
                }
                _ => {}
            }
        }
        bulk.finish_light_updates();
        single.finish_light_updates();
        same_light(&bulk, &single, &format!("seed {seed} end"));
    }
}

#[test]
fn equal_sections_are_recognised_without_unpacking() {
    let mut cells = [blocks::AIR; BLOCKS_PER_SECTION];
    for (at, cell) in cells.iter_mut().enumerate() {
        *cell = [blocks::AIR, blocks::STONE, blocks::DIRT][at % 3];
    }
    let saved = PalettedContainer::from_cells(&cells);
    let mut live = saved.clone();
    // 改掉再改回来：种类表多一项，下标没动。 / Changed and changed back: one more palette entry.
    live.set(7, blocks::GLASS);
    assert!(!live.surely_equals(&saved));
    live.set(7, cells[7]);
    assert!(live.surely_equals(&saved) && saved.surely_equals(&live));
    let mut out = [0; BLOCKS_PER_SECTION];
    live.unpack(&mut out);
    assert_eq!(out, cells);
}

#[test]
fn air_over_an_empty_section_changes_nothing() {
    let store = ChunkStore::flat();
    let section = &store.chunk(ChunkPos::new(0, 0)).sections()[10];
    let mut edit = SectionEdit::default();
    let cave = PalettedContainer::blocks(blocks::CAVE_AIR);
    assert!(!edit.plan(section, SectionTarget::Whole(&cave)));
    assert!(!edit.plan(section, SectionTarget::Cells(&[blocks::CAVE_AIR; 4096])));
}
