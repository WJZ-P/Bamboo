//! 许多颗 TNT 在同一刻炸响：量最忙那一刻和之后收尾的花费（掉落物、方块更新、光照、发包），
//! 另报逐刻折叠的世界指纹。场景和玩家的搭法同上一层。
//!
//! 环境变量：`TNT_SCENE`（见 [`build`]，逗号分隔）、`TNT_N`（颗数，缺省 `50,200,1000`）、
//! `TNT_TICKS`（从点燃起量几刻，缺省 60）、`TNT_ROUNDS`（每项重搭几次，缺省 3，报中位）、
//! `MB_DIGEST=1`、`MB_EXACT=1`、`MB_THREADS` 同上一层。
//!
//! `TNT_SCENE=pile,field cargo test -p mc-bamboo-game --release --lib tnt_blasts -- --ignored --nocapture --test-threads 1`
//!
//! Many TNT going off in one tick: the cost of the busiest tick and of the
//! aftermath (drops, block updates, light, packets), plus a fingerprint folded
//! every tick. Scenes stand on the same harness as the machines above.

use super::*;

/// 场地的厚度。 / Thickness of the ground the charges sit on.
const DEPTH: i32 = 10;

/// 一片 `half`×2 见方、[`DEPTH`] 厚的地形：草、土、石头，掺着矿石、圆石和树干，
/// 每隔几格起一个小坡，好让爆炸之间有遮挡。
///
/// Ground `2 * half` wide: grass, dirt and stone with ores, cobble and logs mixed in, and low
/// mounds so blasts have something to hide behind.
fn terrain(scene: &mut Scene, half: i32) {
    for x in -half..half {
        for z in -half..half {
            let top = ground_height(x, z);
            for y in 0..top {
                let mix = (x.wrapping_mul(7349) ^ z.wrapping_mul(9151) ^ y.wrapping_mul(3571))
                    .rem_euclid(97);
                let state = match (top - 1 - y, mix) {
                    (0, _) => blocks::GRASS_BLOCK,
                    (1..=2, _) => blocks::DIRT,
                    (_, 0..=4) => blocks::COAL_ORE,
                    (_, 5..=7) => blocks::IRON_ORE,
                    (_, 8..=14) => blocks::GRAVEL,
                    (_, 15..=18) => blocks::OAK_LOG,
                    (_, 19..=30) => blocks::ANDESITE,
                    _ => blocks::STONE,
                };
                scene.raw(BlockPos::new(x, FLOOR + y, z), state);
            }
        }
    }
}

fn ground_height(x: i32, z: i32) -> i32 {
    DEPTH + i32::from(x.rem_euclid(9) < 3 && z.rem_euclid(7) < 3) * 2
}

fn charge(scene: &mut Scene, at: Vec3, index: usize) {
    charge_with_fuse(scene, at, index, 2);
}

fn charge_with_fuse(scene: &mut Scene, at: Vec3, index: usize, fuse: i32) {
    let mut tnt = Entity::primed_tnt(at, (index as f64 * 0.618).fract());
    tnt.kind = match tnt.kind {
        mc_bamboo_blocks::entity::EntityKind::Tnt(mut data) => {
            data.fuse = fuse;
            mc_bamboo_blocks::entity::EntityKind::Tnt(data)
        }
        other => other,
    };
    scene.spawn(tnt);
}

fn obsidian_pit(scene: &mut Scene, half: i32, height: i32, inside: u32) {
    for x in -half - 1..=half {
        for z in -half - 1..=half {
            let wall = x == -half - 1 || z == -half - 1 || x == half || z == half;
            for y in 0..height {
                let state = if wall || y == 0 {
                    blocks::OBSIDIAN
                } else {
                    inside
                };
                scene.raw(BlockPos::new(x, FLOOR + y, z), state);
            }
        }
    }
}

/// 点燃 `n` 颗，引信都剩 2 刻。 / Set `n` charges with two ticks of fuse left.
fn build(scene: &mut Scene, name: &str, n: usize) {
    let side = (n as f64).sqrt().ceil() as i32;
    match name {
        // 全堆在地形上的一点：清场时一次点燃一堆。
        // All on one spot of the ground.
        "pile" => {
            terrain(scene, 24);
            let top = f64::from(FLOOR + ground_height(5, 5));
            for i in 0..n {
                charge(scene, Vec3::new(5.5, top, 5.5), i);
            }
        }
        // 每 4 格一颗，散在地形上。 / One charge every four blocks across the ground.
        "field" => {
            terrain(scene, side * 2 + 8);
            for i in 0..n {
                let (x, z) = (
                    (i as i32 % side - side / 2) * 4,
                    (i as i32 / side - side / 2) * 4,
                );
                let top = f64::from(FLOOR + ground_height(x, z));
                charge(
                    scene,
                    Vec3::new(f64::from(x) + 0.5, top, f64::from(z) + 0.5),
                    i,
                );
            }
        }
        // 大炮的药室：黑曜石槽里一池水，药全堆在一点，水挡住方块，只剩推力。
        // A cannon chamber: every charge at one point in water, so only the pushes matter.
        "cannon" => {
            obsidian_pit(scene, 3, 5, blocks::WATER);
            for i in 0..n {
                charge(scene, Vec3::new(0.5, f64::from(FLOOR + 1), 0.5), i);
            }
        }
        // 同样的药室，引信错开，20 刻里每刻炸二十分之一：先炸的推动还没炸的。
        // The same chamber with staggered fuses, a twentieth going off on each of 20 ticks: the
        // early ones push the rest.
        "stagger" => {
            obsidian_pit(scene, 3, 5, blocks::WATER);
            for i in 0..n {
                let at = Vec3::new(0.5, f64::from(FLOOR + 1), 0.5);
                charge_with_fuse(scene, at, i, 2 + i as i32 % 20);
            }
        }
        // 刷怪塔：黑曜石室里 200 只僵尸，中间一堆药。
        // A mob farm: 200 zombies in an obsidian room around a pile of charges.
        "farm" => {
            obsidian_pit(scene, 5, 5, blocks::AIR);
            for i in 0..200 {
                let at = pile_point(i, 200, 8.0);
                scene.spawn(Entity::by_mob_type(
                    MobType::Zombie,
                    Vec3::new(at.x - 4.0, f64::from(FLOOR + 1), at.z - 4.0),
                ));
            }
            for i in 0..n {
                charge(scene, Vec3::new(0.5, f64::from(FLOOR + 1), 0.5), i);
            }
        }
        // 一整块 TNT 方块，角上点燃一颗，看连锁。
        // A solid block of TNT set off by one charge.
        "chain" => {
            terrain(scene, 24);
            let edge = (n as f64).cbrt().round() as i32;
            let base = FLOOR + DEPTH + 2;
            for x in 0..edge {
                for y in 0..edge {
                    for z in 0..edge {
                        scene.raw(BlockPos::new(x, base + y, z), blocks::TNT);
                    }
                }
            }
            charge(scene, Vec3::new(-0.5, f64::from(base), -0.5), 0);
        }
        other => panic!("没有这个场景：{other}"),
    }
}

#[test]
#[ignore = "基准，用 release 手动跑 / manual release benchmark"]
fn tnt_blasts() {
    let names = std::env::var("TNT_SCENE")
        .unwrap_or_else(|_| "pile,field,cannon,stagger,farm,chain".into());
    let sizes = std::env::var("TNT_N").unwrap_or_else(|_| "50,200,1000".into());
    let ticks = number_from_env("TNT_TICKS", 60).max(1);
    let digest = number_from_env("MB_DIGEST", 0) == 1;
    let rounds = if digest {
        1
    } else {
        number_from_env("TNT_ROUNDS", 3).max(1)
    };
    println!();
    for name in names.split(',') {
        for n in sizes.split(',').map(|n| n.trim().parse().unwrap()) {
            let mut rows = Vec::new();
            for _ in 0..rounds {
                let mut scene = Scene::new();
                build(&mut scene, name, n);
                scene.client.discard_frames();
                scene.server.world.reset_phase_totals_unpaced();
                let (mut worst, mut worst_ins, mut most) = (0, 0.0_f64, 0);
                let mut bytes = 0;
                let cpu = process_cpu_ms();
                let before = process_counters();
                for tick in 0..ticks {
                    let start = process_counters();
                    worst = worst.max(scene.step(tick));
                    if let (Some(a), Some(b)) = (start, process_counters()) {
                        worst_ins = worst_ins.max((b.0 - a.0) as f64 / 1e6);
                    }
                    most = most.max(scene.server.world_region().entities.len());
                    if digest {
                        scene.fingerprint();
                    } else {
                        bytes += scene.client.pending_bytes();
                        scene.client.discard_frames();
                    }
                }
                let cpu = process_cpu_ms() - cpu;
                let ins = before
                    .zip(process_counters())
                    .map_or(0.0, |(a, b)| (b.0 - a.0) as f64 / 1e6);
                let mut phases = scene.server.world.phase_totals_unpaced();
                phases.sort_by_key(|&(_, _, sum)| std::cmp::Reverse(sum));
                let phases: Vec<String> = phases
                    .iter()
                    .take(5)
                    .map(|(name, _, sum)| format!("{name}={:.1}", *sum as f64 / 1e6))
                    .collect();
                if digest {
                    scene.fingerprint_blocks();
                }
                let digest = if digest {
                    format!(" digest={:016x}", scene.hash)
                } else {
                    String::new()
                };
                rows.push((
                    worst,
                    format!(
                        "TNT {name:7} n={n:5} worst={:9.2}ms worst_ins={worst_ins:10.1}M \
                         window_cpu={cpu:9.1}ms window_ins={ins:10.1}M bytes={bytes:9} \
                         entities={most:6} {}{digest}",
                        worst as f64 / 1e6,
                        phases.join(" "),
                    ),
                ));
            }
            rows.sort();
            println!("{}", rows[rows.len() / 2].1);
        }
    }
}
