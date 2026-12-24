//! 分刻放置和世界的其余部分怎么配合：区块正在卸载、存盘、停用、关服、一直加载不出来。
//! How placements over several ticks meet the rest of the world: chunks being unloaded, saving,
//! disabling, shutdown and chunks that never load.
use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicU64, Ordering},
};

use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{
    super::{
        datapack_tests::WorldDir,
        tests::{Client, Harness},
    },
    *,
};

struct Layer(Api);
static STRUCTURE: AtomicU64 = AtomicU64::new(0);
/// 收到的回执：号码，做成了没有。 / Receipts: the number and whether it was done.
static RECEIPTS: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
/// 一个描述符同时只能给一个世界用。 / One descriptor serves one live world at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

impl Plugin for Layer {
    fn on_load(r: &Registrar) -> Result<Self, Status> {
        r.command("lay", 0, 0)?;
        Ok(Self(r.api()))
    }
    fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        let numbers: Vec<i32> = args.split(' ').filter_map(|n| n.parse().ok()).collect();
        let at = |x, y, z| abi::BlockPos { x, y, z };
        match numbers[..] {
            // 抓一片 40×3×40 的金块。 / Capture 40x3x40 of gold.
            [] => {
                let area = abi::Area {
                    dimension: 0,
                    min: at(-10, -50, -10),
                    max: at(30, -47, 30),
                };
                let gold = self.0.find_block("minecraft:gold_block")?;
                self.0.fill_blocks(area, gold, &[], abi::EDIT_QUIET)?;
                let structure = self.0.capture_structure(area, false)?;
                STRUCTURE.store(structure, Ordering::SeqCst);
                Ok(())
            }
            // 出错停用，和插件自己写错一样。 / Fail and be disabled, as after a plugin bug.
            [_] => panic!("disabled on purpose"),
            [x, z, user, ref height @ ..] if height.len() < 2 => {
                let spec = abi::PlaceSpec {
                    at: at(x, height.first().copied().unwrap_or(-40), z),
                    ..Default::default()
                };
                let structure = STRUCTURE.load(Ordering::SeqCst);
                self.0.place_structure(structure, spec, user as u64)
            }
            // 一次排好几份，位置见 `spot`。 / Several at once, where `spot` says.
            [first, last, _, _, _] => (first..last).try_for_each(|user| {
                let (x, z) = spot(user);
                let spec = abi::PlaceSpec {
                    at: at(x, -40, z),
                    ..Default::default()
                };
                let structure = STRUCTURE.load(Ordering::SeqCst);
                self.0.place_structure(structure, spec, user as u64)
            }),
            _ => {
                let cells = [abi::BlockWrite {
                    pos: at(3, -55, 3),
                    state: 1,
                    ..Default::default()
                }];
                self.0.show_blocks(player, 0, &cells)
            }
        }
    }
    fn on_task(&self, _: u64, user: u64) -> Result<(), Status> {
        RECEIPTS.lock().unwrap().push((user, true));
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        RECEIPTS.lock().unwrap().push((user, false));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Layer, static_when = test);

fn spot(user: i32) -> (i32, i32) {
    (user % 12 * 55 - 300, user / 12 * 70)
}

struct Site {
    h: Harness,
    client: Client,
    _turn: MutexGuard<'static, ()>,
}

fn site(mut h: Harness) -> Site {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    RECEIPTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    let directory = std::path::Path::new(".");
    // SAFETY: The descriptor comes from the statically linked test plugin.
    unsafe { loader.register("layer", directory, bamboo_plugin_v1()) }.unwrap();
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let client = h.join_and_settle("Builder");
    let mut site = Site {
        h,
        client,
        _turn: turn,
    };
    site.command("lay");
    site
}

impl Site {
    fn command(&mut self, line: &str) {
        self.h
            .request(&self.client, PlayRequest::unsigned_command(line));
        self.h.tick();
    }
    fn walk(&mut self, x: f64, z: f64) {
        self.h.move_to(&self.client, x, z);
        self.h.receive_all_chunks(&self.client);
    }
    fn receipt(&mut self, user: u64) -> Option<bool> {
        for _ in 0..600 {
            let mine = |r: &&(u64, bool)| r.0 == user;
            if let Some(&(_, done)) = RECEIPTS.lock().unwrap().iter().find(mine) {
                return Some(done);
            }
            self.h.tick();
        }
        None
    }
    /// 没有留下票和活。 / No tickets or work left behind.
    fn idle(&self) -> bool {
        let placings = &self.h.world.placings;
        placings.jobs.is_empty() && placings.held.is_empty()
    }
    fn gold(&self, x: i32, z: i32) -> usize {
        let block = |pos| {
            let mut islands = self.h.world.islands.iter();
            islands.find_map(|island| island.region.chunks.block(pos))
        };
        (0..40 * 40 * 3)
            .map(|i| BlockPos::new(x + i % 40, -40 + i / 1600, z + i / 40 % 40))
            .filter(|&pos| block(pos) == Some(blocks::GOLD_BLOCK))
            .count()
    }
}

/// 在卸载的每个阶段放下去，都要写进去、存下来、再回来还在。
/// Placed at every stage of an unload, it is written, saved and there on return.
#[test]
fn chunks_being_unloaded_are_written_and_saved() {
    for threads in [0, 2] {
        let dir = WorldDir::new(&format!("placing-unload-{threads}"));
        let mut s = site(Harness::new_islands_with_save(2, dir.root(), threads));
        for wait in [0, 1, 2, 3, 5, 9, 30] {
            let (x, z) = (1000 + wait * 160, 500);
            s.walk(f64::from(x), f64::from(z));
            s.h.move_to(&s.client, 8.5, 8.5);
            for _ in 0..wait {
                s.h.tick();
            }
            s.command(&format!("lay {} {} {wait}", x - 20, z - 20));
            assert_eq!(s.receipt(wait as u64), Some(true), "{threads} {wait}");
            for _ in 0..1000 {
                s.h.tick();
                if s.gold(x - 20, z - 20) == 0 {
                    break;
                }
            }
            assert!(s.idle());
            assert_eq!(s.gold(x - 20, z - 20), 0, "still loaded");
            s.walk(f64::from(x), f64::from(z));
            assert_eq!(s.gold(x - 20, z - 20), 4800, "{threads} {wait}");
        }
    }
}

/// 近处的光照算到一半时去远处放，那里要建一座新岛。
/// Placing far away, which creates an island, while the light nearby is halfway through a round.
#[test]
fn a_new_island_can_be_made_in_the_middle_of_a_light_round() {
    let mut s = site(Harness::new_islands(4, 0));
    let mut caught = false;
    for user in 0..8 {
        let state = [blocks::GLOWSTONE, blocks::STONE][user as usize & 1];
        let region = s.h.player_region(&s.client);
        for (x, z) in (0..12 * 12).map(|i| (i % 12 * 8 - 48, i / 12 * 8 - 48)) {
            for y in (-20..100).step_by(6) {
                region.chunks.set_block(BlockPos::new(x, y, z), state);
            }
        }
        s.h.tick();
        caught |= !s.h.world_region().chunks.ready_to_split();
        s.command(&format!("lay {} 3000 {user}", 3000 + user * 1000));
    }
    assert!(caught, "the light was never halfway");
    for user in 0..8 {
        assert_eq!(s.receipt(user as u64), Some(true));
    }
}

#[test]
fn a_placement_that_gets_nowhere_is_retired() {
    let mut s = site(Harness::new_islands(2, 0));
    s.command("lay 2000 0 1");
    assert!(!s.idle());
    // 当作已经等了一分钟。 / Pretend a minute has passed.
    s.h.world.plugins.as_ref().unwrap().blocks.take();
    for job in &mut s.h.world.placings.jobs {
        job.stall();
    }
    s.h.world.placings.clock += 2 * placing::PATIENCE;
    assert_eq!(s.receipt(1), Some(false));
    assert!(s.idle());
    s.command("lay 2000 0 2");
    assert_eq!(s.receipt(2), Some(true));
}

#[test]
fn disabling_the_plugin_ends_everything_it_had() {
    for threads in [0, 2] {
        let mut s = site(Harness::new_islands(2, threads));
        s.command("lay 1 1");
        s.h.tick();
        assert!(s.h.player(&s.client).ghosts.is_some());
        for user in 1..=6 {
            s.command(&format!("lay 2000 0 {user}"));
        }
        assert!(!s.idle());
        let session = s.h.world.plugins.clone().unwrap();
        assert!(session.blocks.keeps(0, STRUCTURE.load(Ordering::SeqCst)));
        s.command("lay 1");
        assert!(session.hooks.plugins()[0].disabled());
        let told = RECEIPTS.lock().unwrap().len();
        for _ in 0..60 {
            s.h.tick();
        }
        assert!(s.idle());
        assert!(told < 6, "all were done before");
        // 停用以后不再叫它。 / It is not called any more once disabled.
        assert_eq!(RECEIPTS.lock().unwrap().len(), told);
        assert!(s.h.player(&s.client).ghosts.is_none());
        assert!(!session.blocks.keeps(0, STRUCTURE.load(Ordering::SeqCst)));
        let far = mc_bamboo_core::ChunkPos::new(125, 0);
        let loaded = |s: &Site| {
            let mut islands = s.h.world.islands.iter();
            islands.any(|island| island.region.chunks.is_loaded(far))
        };
        for _ in 0..1000 {
            s.h.tick();
            if !loaded(&s) {
                break;
            }
        }
        assert!(!loaded(&s), "a ticket was left behind");
    }
}

#[test]
fn shutdown_retires_what_is_left_and_keeps_what_was_written() {
    for threads in [0, 2] {
        let dir = WorldDir::new(&format!("placing-stop-{threads}"));
        let mut s = site(Harness::new_islands_with_save(2, dir.root(), threads));
        s.command("lay 1000 0 1");
        assert_eq!(s.receipt(1), Some(true));
        for user in 2..6 {
            s.command(&format!("lay {} 0 {user}", 1000 + user * 300));
        }
        s.h.shut_down();
        let mut receipts = RECEIPTS.lock().unwrap().clone();
        receipts.sort_unstable();
        let users: Vec<u64> = receipts.iter().map(|r| r.0).collect();
        assert_eq!(users, [1, 2, 3, 4, 5], "{receipts:?}");
        assert!(!receipts[4].1);
        assert!(s.idle());
        drop(s);
        let mut s = site(Harness::new_islands_with_save(2, dir.root(), threads));
        s.walk(1020., 20.);
        assert_eq!(s.gold(1000, 0), 4800);
    }
}

/// 前面的把名额全占着、一直没轮到的，不算卡住。
/// One that never got its turn because others hold every slot is not stuck.
#[test]
fn waiting_for_a_turn_is_not_giving_up() {
    let mut s = site(Harness::new_islands(2, 0));
    s.command("lay 2000 0 1");
    // 第一次占满名额，岛那边一直没有回音。 / The first holds every slot and hears nothing back.
    let real = s.h.world.placings.jobs[0].fill_window();
    s.command("lay 3000 0 2");
    assert!(s.h.world.placings.jobs[1].untouched());
    for _ in 0..8 {
        s.h.world.placings.clock += placing::PATIENCE / 2;
        s.h.world.placings.jobs[0].moved = s.h.world.placings.clock;
        s.h.tick();
        assert_eq!(s.h.world.placings.jobs.len(), 2);
        assert!(s.h.world.placings.jobs[1].untouched());
    }
    s.h.world.placings.jobs[0].empty_window(real);
    assert_eq!((s.receipt(1), s.receipt(2)), (Some(true), Some(true)));
    for _ in 0..8 {
        s.h.tick();
    }
    assert!(s.idle());
}

/// 几十份请求一起来，有的盖着有的，人还在它们之间来回跑、岛合了又拆：每份恰好一个回执，票都放掉。
/// Dozens at once, some overlapping, while a player runs between them and islands merge and split:
/// one receipt each, everything written, no ticket left.
#[test]
fn dozens_at_once_across_moving_islands_settle_once_each() {
    for threads in [0, 2] {
        let mut s = site(Harness::new_islands(2, threads));
        let other = s.h.join_and_settle("Other");
        let spots: Vec<(i32, i32)> = (0..60).map(spot).collect();
        for first in (0..60).step_by(12) {
            s.command(&format!("lay {first} {} 0 0 0", first + 12));
            let far = f64::from(spots[first as usize / 2].0);
            s.h.move_to(&other, far, 100.0 + f64::from(first));
        }
        for step in 0..30 {
            s.h.move_to(&other, f64::from(step * 40 - 300), 150.0);
            s.h.tick();
        }
        for user in 0..spots.len() {
            assert_eq!(s.receipt(user as u64), Some(true), "{threads} {user}");
        }
        for _ in 0..12 {
            s.h.tick();
        }
        assert!(s.idle());
        let mut users: Vec<_> = RECEIPTS.lock().unwrap().iter().map(|r| r.0).collect();
        users.sort_unstable();
        assert_eq!(users, (0..spots.len() as u64).collect::<Vec<_>>());
        for (x, z) in [spots[3], spots[31], spots[59]] {
            s.walk(f64::from(x) + 20.0, f64::from(z) + 20.0);
            assert_eq!(s.gold(x, z), 4800, "{threads} {x} {z}");
        }
    }
}

/// 拿着活、或者正要叫 `done` 的岛卡死被判死：恰好一个回执，票不漏，原地还能再放。
/// The island holding work, or about to call `done`, hangs and is declared dead: one receipt, no
/// ticket left behind, and the same ground can be used again.
#[test]
fn an_island_declared_dead_leaves_one_receipt_and_no_tickets() {
    let mut lost = 0;
    for wait in 0..12 {
        let mut s = site(Harness::new_islands(2, 2));
        s.command("lay 2000 0 1");
        let chunk = mc_bamboo_core::ChunkPos::new(125, 0);
        let at = |s: &Site| {
            s.h.world
                .islands
                .island_of_chunk_in(DimId::Overworld, chunk)
        };
        for _ in 0..200 {
            if at(&s).is_some() {
                break;
            }
            s.h.tick();
        }
        for _ in 0..wait {
            s.h.tick();
        }
        let Some(island) = at(&s) else { continue };
        s.h.world.stall_island(island, 1, u64::MAX);
        s.h.tick();
        let by = s.h.world.master.island_dead_timeout + std::time::Duration::from_secs(1);
        if !s.h.world.age_island(island, by) {
            continue;
        }
        for _ in 0..4 {
            s.h.tick();
        }
        assert_eq!(s.h.world.master.hybrid.death.deaths.len(), 1);
        s.h.world.placings.clock += 2 * placing::PATIENCE;
        let answer = s.receipt(1);
        assert!(answer.is_some(), "wait {wait}: no receipt at all");
        lost += u32::from(answer == Some(false));
        for _ in 0..12 {
            s.h.tick();
        }
        assert!(s.idle(), "wait {wait}");
        assert_eq!(RECEIPTS.lock().unwrap().len(), 1, "wait {wait}");
        s.command("lay 2000 0 2");
        assert_eq!(s.receipt(2), Some(true), "wait {wait}");
        s.h.world.release_stalls_for_test();
    }
    assert!(lost > 0, "no island died with work");
}

/// 一格多少纳秒、一百万格多少刻、一局只改几百格多少，发布构建里单独跑。
/// Cost per cell, ticks per million cells and a round that changed a few hundred cells; run alone
/// in a release build.
#[test]
#[ignore = "单独测量 / Isolated measurement"]
fn block_edit_benchmark() {
    use mc_bamboo_plugin::{BlocksContext, Context};
    use std::time::Instant;

    let mut s = site(Harness::new_loaded(8));
    let at = |[x, y, z]: [i32; 3]| abi::BlockPos { x, y, z };
    let area = |min: [i32; 3], size: [i32; 3]| abi::Area {
        dimension: 0,
        min: at(min),
        max: at(std::array::from_fn(|i| min[i] + size[i])),
    };
    // 等光照算完，返回比空转多花的毫秒和刻数。
    // Wait for the light to settle; returns milliseconds beyond idle ticks and the tick count.
    let settle = |s: &mut Site, idle: f64| {
        let (mut spent, mut ticks) = (0., 0);
        loop {
            let busy = s.h.world_region().chunks.has_pending_light_updates();
            let start = Instant::now();
            s.h.tick();
            spent += start.elapsed().as_secs_f64() * 1e3 - idle;
            s.client.discard_frames();
            ticks += 1;
            if !busy {
                return (spent, ticks);
            }
        }
    };
    settle(&mut s, 0.);
    let start = Instant::now();
    for _ in 0..200 {
        s.h.tick();
    }
    let idle = start.elapsed().as_secs_f64() * 1e3 / 200.;
    println!("idle tick {idle:.3} ms");

    let names = [
        blocks::STONE,
        blocks::AIR,
        blocks::GLOWSTONE,
        blocks::OAK_PLANKS,
        blocks::GLASS,
    ];
    let mut seed = 7u64;
    let mut noise = |count: usize| -> Vec<u64> {
        (0..count)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                u64::from(names[(seed >> 20) as usize % names.len()])
            })
            .collect()
    };
    const CELLS: usize = 32 * 64 * 32;
    type Edit<'a> = Box<dyn Fn(&mut crate::plugin::Call<'_, '_>, usize) + 'a>;
    for (kind, corner) in [("aligned", [16, 0, 16]), ("shifted", [21, 5, 21])] {
        let target = area(corner, [32, 64, 32]);
        let pictures = [noise(CELLS), noise(CELLS)];
        let solid = [u64::from(blocks::STONE), 0];
        let cases: Vec<(&str, Edit<'_>)> = vec![
            (
                "fill quiet",
                Box::new(|c, i| {
                    c.fill_blocks(target, solid[i & 1], &[], 0).unwrap();
                }),
            ),
            (
                "fill all",
                Box::new(|c, i| {
                    c.fill_blocks(target, solid[i & 1], &[], 7).unwrap();
                }),
            ),
            (
                "area quiet",
                Box::new(|c, i| {
                    c.write_area(target, &pictures[i & 1], 0).unwrap();
                }),
            ),
            (
                "area equal",
                Box::new(|c, _| {
                    c.write_area(target, &pictures[1], 0).unwrap();
                }),
            ),
            (
                "area all",
                Box::new(|c, i| {
                    c.write_area(target, &pictures[i & 1], 7).unwrap();
                }),
            ),
            (
                "write_block",
                Box::new(|c, i| {
                    let mut states = pictures[i & 1].iter();
                    for y in 0..64 {
                        for z in 0..32 {
                            for x in 0..32 {
                                let pos = at([corner[0] + x, corner[1] + y, corner[2] + z]);
                                assert_eq!(
                                    c.write_block(0, pos, *states.next().unwrap()),
                                    Status::OK
                                );
                            }
                        }
                    }
                }),
            ),
        ];
        let mut rows = vec![Vec::new(); cases.len()];
        for round in 0..6 {
            for (row, (name, edit)) in rows.iter_mut().zip(&cases) {
                // 先换成另一份，量的就是每格都要写的样子。
                // Start from the other content, so that the cells really have to be written.
                let region = s.h.player_region(&s.client);
                crate::plugin::scoped(region, |_, c, _| {
                    let _ = match name.starts_with("fill") {
                        true => c.fill_blocks(target, solid[(round + 1) & 1], &[], 0),
                        false => c.write_area(target, &pictures[(round + 1) & 1], 0),
                    };
                    if name.ends_with("equal") {
                        c.write_area(target, &pictures[1], 0).unwrap();
                    }
                });
                settle(&mut s, idle);
                let region = s.h.player_region(&s.client);
                let start = Instant::now();
                crate::plugin::scoped(region, |_, call, _| edit(call, round));
                let own = start.elapsed().as_secs_f64() * 1e9 / CELLS as f64;
                let (after, _) = settle(&mut s, idle);
                row.push((own, own + after * 1e6 / CELLS as f64));
            }
        }
        for ((name, _), mut row) in cases.iter().zip(rows) {
            row.remove(0);
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            let own = row[2].0;
            row.sort_by(|a, b| a.1.total_cmp(&b.1));
            println!(
                "{kind} {name:12} {own:8.1} ns/cell, with light and packets {:8.1}",
                row[2].1
            );
        }
    }

    // 一百万格：抓下来，弄乱多少，再分刻贴回去。
    // A million cells: captured, disturbed to some degree and placed back over ticks.
    let (corner, size) = ([-64, -60, -64], [128, 64, 128]);
    let slab = |y: i32| area([corner[0], corner[1] + y, corner[2]], [128, 4, 128]);
    let picture = noise(128 * 4 * 128);
    for y in (0..64).step_by(4) {
        let region = s.h.player_region(&s.client);
        crate::plugin::scoped(region, |_, c, _| c.write_area(slab(y), &picture, 0))
            .unwrap()
            .unwrap();
        settle(&mut s, idle);
    }
    let region = s.h.player_region(&s.client);
    let start = Instant::now();
    let whole = area(corner, size);
    let structure = crate::plugin::scoped(region, |_, c, _| c.capture_structure(0, whole, true));
    println!(
        "capture {:.2} ns/cell",
        start.elapsed().as_secs_f64() * 1e9 / (1 << 20) as f64
    );
    STRUCTURE.store(structure.unwrap().unwrap(), Ordering::SeqCst);
    let mut user = 0;
    for (name, disturbed) in [
        ("nothing changed", 0),
        ("300 cells changed", 300),
        ("all changed", 1 << 20),
    ] {
        for _ in 0..4 {
            let region = s.h.player_region(&s.client);
            crate::plugin::scoped(region, |_, c, _| {
                if disturbed > 300 {
                    for y in (0..64).step_by(4) {
                        c.fill_blocks(slab(y), 0, &[], 0).unwrap();
                    }
                }
                for i in 0..disturbed.min(300) {
                    let pos = at([i * 37 % 128 - 64, i * 11 % 64 - 60, i * 53 % 128 - 64]);
                    assert_eq!(c.write_block(0, pos, 1), Status::OK);
                }
            });
            settle(&mut s, idle);
            user += 1;
            let line = format!("lay -64 -64 {user} -60");
            s.h.request(&s.client, PlayRequest::unsigned_command(&line));
            let (mut total, mut worst, mut ticks) = (0f64, 0f64, 0);
            while !RECEIPTS.lock().unwrap().iter().any(|r| r.0 == user) {
                let start = Instant::now();
                s.h.tick();
                let spent = start.elapsed().as_secs_f64() * 1e3;
                s.client.discard_frames();
                (total, worst, ticks) = (total + spent - idle, worst.max(spent), ticks + 1);
            }
            let (light, more) = settle(&mut s, idle);
            println!(
                "{name}: {ticks} ticks, {total:.2} ms ({worst:.2} worst tick), light {light:.2} ms over {more}"
            );
        }
    }
}
