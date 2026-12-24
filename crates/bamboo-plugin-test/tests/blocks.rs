//! 批量读方块：和逐格读一样，缺口、上限和复用缓冲都照约定。
//! Bulk block reads: the same as single reads, with the promised gaps, limits and reuse.
use bamboo_plugin::{Api, Blocks, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, World};
use std::{
    hint::black_box,
    sync::Mutex,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
    time::Instant,
};

static CHECKED: AtomicU32 = AtomicU32::new(0);
static GAPS: AtomicU32 = AtomicU32::new(0);
/// 远处那块读到了几格。 / Cells read in the box far away.
static FAR: AtomicU32 = AtomicU32::new(0);

/// 另一名玩家在这里，自己一座岛。 / Another player stands here on an island of their own.
const AWAY: abi::Location = abi::Location {
    dimension: 0,
    x: 4000.,
    y: 200.,
    z: 4000.,
};
static TIMES: Mutex<Vec<(&str, f64)>> = Mutex::new(Vec::new());

fn area(min: [i32; 3], size: [i32; 3]) -> abi::Area {
    let pos = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
    abi::Area {
        dimension: 0,
        min: pos(min),
        max: pos([min[0] + size[0], min[1] + size[1], min[2] + size[2]]),
    }
}

struct Reads(Api);
impl Reads {
    /// 几种选区都和逐格读对一遍。 / Compares boxes of several shapes with single reads.
    fn check(&self) -> Result<(), Status> {
        let api = self.0;
        let mut blocks = Blocks::default();
        for area in [
            area([-5, -70, -3], [20, 90, 18]),
            area([0, 0, 0], [32, 32, 32]),
            area([3, 310, 7], [1, 20, 1]),
            // 没加载的、一半出了视野的、别人岛里的。
            // Unloaded, partly out of view, and on somebody else's island.
            area([-3008, 60, 0], [64, 2, 64]),
            area([-200, 60, -16], [60, 8, 32]),
            area([3990, 60, 3990], [16, 4, 16]),
        ] {
            api.read_blocks(area, &mut blocks)?;
            let mut at = area.min;
            for (index, (pos, state)) in blocks.iter().enumerate() {
                assert_eq!((pos.x, pos.y, pos.z), (at.x, at.y, at.z), "{index}");
                assert_eq!(state, api.read_block(0, at).ok(), "{pos:?}");
                assert_eq!(state, blocks.get(pos));
                GAPS.fetch_add(u32::from(state.is_none()), SeqCst);
                CHECKED.fetch_add(1, SeqCst);
                FAR.fetch_add(u32::from(area.min.x == 3990 && state.is_some()), SeqCst);
                at.x += 1;
                if at.x == area.max.x {
                    (at.x, at.z) = (area.min.x, at.z + 1);
                }
                if at.z == area.max.z {
                    (at.z, at.y) = (area.min.z, at.y + 1);
                }
            }
            assert_eq!(at.y, area.max.y);
            assert_eq!(blocks.get(area.max), None);
            for far in [i32::MIN, i32::MAX] {
                let far = abi::BlockPos {
                    x: far,
                    y: far,
                    z: far,
                };
                assert_eq!(blocks.get(far), None);
            }
            let copied: Vec<_> = blocks.iter().map(|cell| cell.1).collect();
            assert_eq!(api.snapshot_blocks(area)?, copied);
        }
        // 超限和不像样的选区说得清楚，缓冲不留旧内容。
        // Boxes over the limit or without cells are told apart and leave no stale contents.
        for (area, refused) in [
            (area([0, 0, 0], [32, 33, 32]), Status::REFUSED),
            (area([0, 0, 0], [16 * 17, 1, 1]), Status::REFUSED),
            (area([0, 0, 0], [0, 1, 1]), Status::INVALID),
            (area([0, 0, 0], [-4, -4, 1]), Status::INVALID),
        ] {
            assert_eq!(api.read_blocks(area, &mut blocks), Err(refused));
            assert!(blocks.is_empty());
        }
        Ok(())
    }

    /// 每格多少纳秒，三轮取最快。 / Nanoseconds per block, the best of three rounds.
    fn measure(&self) -> Result<(), Status> {
        let api = self.0;
        let mut out = Vec::new();
        let mut time = |name, cells: usize, repeat: usize, work: &mut dyn FnMut()| {
            let best = (0..3)
                .map(|_| {
                    let start = Instant::now();
                    (0..repeat).for_each(|_| work());
                    start.elapsed().as_nanos() as f64 / (repeat * cells) as f64
                })
                .fold(f64::MAX, f64::min);
            out.push((name, best));
        };
        let (whole, part) = (area([0, 0, 0], [32, 32, 32]), area([5, 3, 6], [16, 16, 16]));
        let mut blocks = Blocks::default();
        time("host call, game_tick()", 1, 200_000, &mut || {
            black_box(api.game_tick().unwrap());
        });
        time("host call that fails", 1, 200_000, &mut || {
            black_box(api.read_block(9, black_box(part.min)).unwrap_err());
        });
        time("read_block, 16^3", 4096, 50, &mut || {
            for y in 3..19 {
                for z in 6..22 {
                    for x in 5..21 {
                        black_box(api.read_block(0, abi::BlockPos { x, y, z }).unwrap());
                    }
                }
            }
        });
        for (name, area, cells) in [
            ("read_blocks, 32^3 mixed", whole, 32_768),
            ("read_blocks, 16^3 mixed", part, 4096),
            (
                "read_blocks, 32^3 air",
                self::area([0, 128, 0], [32, 32, 32]),
                32_768,
            ),
        ] {
            time(name, cells, 300, &mut || {
                api.read_blocks(area, &mut blocks).unwrap();
                black_box(&blocks);
            });
        }
        time("snapshot_blocks, 16^3 mixed", 4096, 300, &mut || {
            black_box(api.snapshot_blocks(part).unwrap());
        });
        let [stone, dirt] = [
            api.find_block("minecraft:stone")?,
            api.find_block("minecraft:dirt")?,
        ];
        let mut turn = 0;
        time("write_block, 16^3 stone and dirt", 4096, 10, &mut || {
            turn += 1;
            for y in 200..216 {
                for z in 6..22 {
                    for x in 5..21 {
                        let state = if turn & 1 == 0 { stone } else { dirt };
                        api.write_block(0, abi::BlockPos { x, y, z }, state)
                            .unwrap();
                    }
                }
            }
        });
        time("write_block, unchanged", 4096, 10, &mut || {
            let state = if turn & 1 == 0 { stone } else { dirt };
            for y in 200..216 {
                for z in 6..22 {
                    for x in 5..21 {
                        api.write_block(0, abi::BlockPos { x, y, z }, state)
                            .unwrap();
                    }
                }
            }
        });
        TIMES.lock().unwrap().extend(out);
        Ok(())
    }
}
impl Plugin for Reads {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("reads", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_command(&self, player: u64, step: &str, _: u64) -> Result<(), Status> {
        match step {
            "world" => self.0.run_exclusive(1, 0),
            "away" => self.0.request_teleport(player, AWAY, 0., 0., 0),
            "measure" => self.measure(),
            _ => self.check(),
        }
    }
    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        self.check()
    }
}
bamboo_plugin::export_plugin!(Reads, static_when = test);

/// 放好 `layers` 层七种方块混着的地形。 / Lays out `layers` layers mixing seven blocks.
fn world(mode: Mode, root: &std::path::Path, layers: i32) -> (World, bamboo_plugin_test::Player) {
    let mut b = World::builder().mode(mode);
    unsafe { b.register("reads", root, bamboo_plugin_v1) };
    let mut w = b.build().unwrap();
    let player = w.join("Alex").unwrap();
    w.tick(3);
    let kinds = ["stone", "dirt", "oak_log", "glass", "sand", "gravel", "tnt"];
    for cell in 0..layers * 32 * 32 {
        let at = [cell & 31, cell >> 10, cell >> 5 & 31];
        let kind = (cell.wrapping_mul(40_503) >> 7) as usize % (kinds.len() + 2);
        if let Some(kind) = kinds.get(kind) {
            assert!(w.set_block(at, &format!("minecraft:{kind}")));
        }
    }
    (w, player)
}

#[test]
fn a_box_of_blocks_equals_single_reads_on_an_island_and_in_a_world_task() {
    let root = tempfile::tempdir().unwrap();
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let (mut w, player) = world(mode, root.path(), 6);
        let other = w.join("Steve").unwrap();
        w.tick(2);
        assert!(w.command(other, "reads away"));
        w.tick(40);
        // 逐刻同步的世界只有一座岛。 / The lockstep world is a single island.
        let apart = w.island(player) != w.island(other);
        assert_eq!(apart, mode != Mode::Lockstep);
        for step in ["island", "world"] {
            CHECKED.store(0, SeqCst);
            GAPS.store(0, SeqCst);
            FAR.store(0, SeqCst);
            assert!(w.command(player, &format!("reads {step}")));
            w.tick(4);
            assert_eq!(CHECKED.load(SeqCst), 89_764, "{mode:?} {step}");
            let far = if step == "world" || !apart { 1024 } else { 0 };
            assert_eq!(FAR.load(SeqCst), far, "{mode:?} {step}");
            // 世界高度以外的至少读不到。 / At least the cells outside the build height are gaps.
            assert!(GAPS.load(SeqCst) > 2000, "{mode:?} {step}");
        }
    }
}

/// `cargo test --release -p bamboo-plugin-test --test blocks -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn cost_per_block() {
    let root = tempfile::tempdir().unwrap();
    let (mut w, player) = world(Mode::Lockstep, root.path(), 32);
    assert!(w.command(player, "reads measure"));
    w.tick(2);
    let times = std::mem::take(&mut *TIMES.lock().unwrap());
    assert!(!times.is_empty());
    for (name, nanos) in times {
        println!("{name:<34}{nanos:>10.2} ns");
    }
}
