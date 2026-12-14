//! 固定实体数量、伤害输入和飞行路线，分开测实体阶段、刷怪时钟和区块生成期刷怪。
//! Keep entity counts, hits and flight paths fixed. Time entity ticks, spawner clocks and generation spawning separately.

use super::*;
use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource, MobType};
use mc_bamboo_core::ChunkPos;

fn measure<T>(label: &str, units: usize, work: impl FnOnce() -> T) -> T {
    let before = process_counters();
    let start = Instant::now();
    let (result, allocations) = crate::alloc_count::allocations(work);
    let elapsed = start.elapsed().as_micros();
    let instructions = before.zip(process_counters()).map(|(a, b)| b.0 - a.0);
    eprintln!(
        "cost {label} units={units} instructions={instructions:?} allocations={allocations} wall_us={elapsed}"
    );
    result
}

#[test]
#[ignore = "固定工作量的实体阶段基准"]
fn registration_cost() {
    const COUNT: usize = 700;
    const WARM: usize = 48;
    const TICKS: usize = 240;
    for threads in [0, 1] {
        for hurt in [false, true] {
            let mut scene = Scene::new(1, 0);
            let region = scene.server.region();
            region.entities.set_entity_seeds(1234);
            region.random = mc_bamboo_blocks::LevelRandom::new(77);
            let kinds = [
                MobType::Pig,
                MobType::Cow,
                MobType::Sheep,
                MobType::Chicken,
                MobType::Villager,
            ];
            let ids = (0..COUNT)
                .map(|i| {
                    let at = Vec3::new(
                        (i % 28) as f64 * 2.0 - 26.5,
                        f64::from(FLOOR_Y + 1),
                        (i / 28) as f64 * 2.0 - 23.5,
                    );
                    scene
                        .server
                        .spawn_entity(Entity::by_mob_type(kinds[i % kinds.len()], at))
                })
                .collect::<Vec<_>>();
            let region = scene.server.region();
            let mut step = |tick: usize| {
                region.advance_tick();
                region.block_ticks.set_time(region.tick.game_time());
                let mut hits = 0;
                if hurt {
                    // 轮换伤者，保证同一只的两次伤害相隔十二刻。每刻更换全部目标，压到公开状态的写回路径。
                    // Cycle through victims at twelve-tick intervals. Change all targets every tick to exercise publication.
                    for (i, &uid) in ids.iter().enumerate() {
                        region
                            .entities
                            .with_mut(uid, |e| {
                                e.with_mob(|_, m| m.target = Some(ids[(i + 1 + tick % 2) % COUNT]));
                            })
                            .unwrap();
                    }
                    let (mut level, ticks) = region.block_level();
                    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                    for &uid in ids.iter().skip(tick % 12).step_by(12) {
                        hits += usize::from(world.hurt_mob(
                            uid,
                            DamageSource::environment(DamageKind::Generic),
                            0.03125,
                        ));
                    }
                }
                let _ = crate::interaction::run_entity_ticks(threads, region, None);
                hits
            };
            for i in 0..WARM {
                step(i);
            }
            let label = format!("mob-{threads}-{}", if hurt { "hurt" } else { "mixed" });
            let hits = measure(&label, COUNT * TICKS, || {
                (WARM..WARM + TICKS).map(step).sum::<usize>()
            });
            let digest = region.entities.iter_public().fold(0_u64, |acc, e| {
                acc.rotate_left(9) ^ e.position.x.to_bits() ^ e.position.z.to_bits().rotate_left(17)
            });
            eprintln!(
                "output {label} rows={} hits={hits} digest={digest:x}",
                region.entities.len()
            );
            assert_eq!(hits, if hurt { COUNT * TICKS / 12 } else { 0 });
            assert_eq!(region.entities.len(), COUNT);
        }
    }
}

#[test]
#[ignore = "主控时钟与自定义刷怪器基准"]
fn spawn_clock_cost() {
    for multi in [false, true] {
        let mut server = if multi {
            Harness::new_islands(2, 0)
        } else {
            Harness::new_with_island_threads(2, false, 0)
        };
        let mut step = || {
            server.world.advance_world_clock();
            let region = server.region();
            crate::phantom_spawn::tick(region);
            crate::village_spawn::tick(region);
        };
        for _ in 0..100 {
            step();
        }
        measure(
            if multi { "clock-multi" } else { "clock-single" },
            24000,
            || {
                for _ in 0..24000 {
                    step();
                }
            },
        );
    }
}

#[test]
#[ignore = "二十名假玩家飞行路线上的生成期刷怪基准"]
fn flight_spawn_cost() {
    use crate::world_options::{LevelType, WorldGenConfig};
    use crate::worldgen_features::{
        cached_generate_chunk_with_structures, feature_writes_into, merge_feature_writes,
    };
    const PLAYERS: usize = 20;
    const STEPS: i32 = 16;
    const PASSES: usize = 32;
    let config = WorldGenConfig {
        seed: 1234,
        level_type: LevelType::Normal,
        ..Default::default()
    };
    // 出生点附近可能全是海洋。固定种子，选取地表和刷怪表均为平原的第一处起点。
    // Avoid ocean-only routes by finding the first plains origin at both sampling heights.
    let start = crate::worldgen::with_generator(&config, |generator| {
        Ok((0..1000)
            .map(|i| i * 32)
            .find(|x| {
                [65, 319].into_iter().all(|y| {
                    generator.region_biome(x * 16, y, 0) as i32
                        == mc_bamboo_data::registries::biome::PLAINS
                })
            })
            .unwrap())
    })
    .unwrap();
    eprintln!("flight start={start}");
    let mut scene = Scene::new(PLAYERS, 0);
    let mut columns = Vec::new();
    // 每名玩家飞过一条相邻的区块列。先准备同一批地形、地物与光照，计时内只跑正式的组装刷怪步骤。
    // Each flier crosses a neighboring strip. Prepare terrain, features and light outside the timed assembly spawn step.
    for x in start..start + STEPS {
        for (z, client) in scene.clients.iter().enumerate() {
            let z = z as i32;
            let at = Vec3::new(f64::from(x * 16 + 8), 160.0, f64::from(z * 16 + 8));
            crate::player_move::place_player(scene.server.region(), client.id, at);
            let pos =
                BlockPos::containing(scene.server.region().players[&client.id].position()).chunk();
            assert_eq!(pos, ChunkPos::new(x, z));
            let mut chunk =
                (*cached_generate_chunk_with_structures(&config, x, z).unwrap()).clone();
            merge_feature_writes(&mut chunk, feature_writes_into(&config, x, z).unwrap());
            let mut column = crate::worldgen::build_region_column(&chunk).unwrap();
            column.set_generated_light(
                crate::worldgen_light::generate_light_stage(&config, x, z, None, &[]).unwrap(),
            );
            columns.push((pos, column));
        }
    }
    // 主世界生成期刷怪只读方块和光照；每次生成新行，不查询此前已追加的行。
    // Generation reads blocks and light only. Appended rows never enter subsequent attempts.
    let units = columns.len();
    let mut pass = || {
        let mut spawned = 0;
        for (pos, column) in &mut columns {
            let before = column.entities().rows().len();
            crate::worldgen_mobs::spawn_original_mobs(&config, *pos, column, true);
            spawned += column.entities().rows().len() - before;
        }
        spawned
    };
    let count = pass();
    assert!(count > 0);
    measure("flight-20", units * PASSES, || {
        for _ in 0..PASSES {
            assert_eq!(pass(), count);
        }
    });
    eprintln!("output flight-20 players={PLAYERS} columns={units} spawned={count} passes={PASSES}");
}
