//! 1.4 的批量写方块、模板、群系和地图，从插件里经正式的函数表调用。
//! 1.4 bulk writes, structures, biomes and maps, called from a plugin through the real table.
use std::{
    collections::HashMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc,
    },
};

use bamboo_plugin::{Api, MapRect, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Player, World};

type Job = Box<dyn FnOnce(Api) + Send>;

/// 命令 `do` 做排着的第一件；任务做登记在它号码下的那件。
/// The command `do` runs the first queued job, a task the one filed under its number.
struct Script(Api);
static QUEUE: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static FILED: Mutex<Option<HashMap<u64, Job>>> = Mutex::new(None);
/// 收到的回执：号码，做成了没有。 / Receipts: the number and whether it was done.
static RECEIPTS: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1000);

impl Plugin for Script {
    fn on_load(r: &Registrar) -> Result<Self, Status> {
        r.command("do", 0, 0)?;
        Ok(Self(r.api()))
    }
    fn on_command(&self, _: u64, _: &str, _: u64) -> Result<(), Status> {
        let job = QUEUE.lock().unwrap().remove(0);
        job(self.0);
        Ok(())
    }
    fn on_task(&self, _: u64, user: u64) -> Result<(), Status> {
        let job = FILED.lock().unwrap().as_mut().unwrap().remove(&user);
        if let Some(job) = job {
            job(self.0);
        }
        RECEIPTS.lock().unwrap().push((user, true));
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        RECEIPTS.lock().unwrap().push((user, false));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Script, static_when = test);

/// 一个描述符同时只能给一个世界用。 / One descriptor serves one live world at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Stage {
    world: World,
    near: Player,
    far: Player,
    _turn: MutexGuard<'static, ()>,
}

/// 两个人，分岛时各在一座岛上，相隔 400 格。
/// Two players, 400 blocks apart on islands of their own when the mode has several.
fn stage(mode: Mode) -> Stage {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *FILED.lock().unwrap_or_else(|e| e.into_inner()) = Some(HashMap::new());
    RECEIPTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let mut builder = World::builder().mode(mode);
    // SAFETY: The descriptor comes from the statically linked test plugin.
    unsafe { builder.register("script", ".", bamboo_plugin_v1) };
    let mut world = builder.build().unwrap();
    let near = world.join("Near").unwrap();
    world.tick(20);
    let far = world.join("Far").unwrap();
    world.tick(20);
    Stage {
        world,
        near,
        far,
        _turn: turn,
    }
}

impl Stage {
    fn wait<T>(&mut self, answer: &mpsc::Receiver<T>) -> T {
        for _ in 0..400 {
            self.world.tick(1);
            match answer.try_recv() {
                Ok(value) => return value,
                Err(mpsc::TryRecvError::Disconnected) => panic!("the callback panicked"),
                Err(mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(1))
                }
            }
        }
        panic!("the callback never ran")
    }
    /// 在这个人的岛上做。 / Run on this player's island.
    fn on<T: Send + 'static>(
        &mut self,
        who: Player,
        job: impl FnOnce(Api) -> T + Send + 'static,
    ) -> T {
        let (send, answer) = mpsc::channel();
        QUEUE.lock().unwrap().push(Box::new(move |api| {
            let _ = send.send(job(api));
        }));
        assert!(self.world.command(who, "do"));
        self.wait(&answer)
    }
    fn near<T: Send + 'static>(&mut self, job: impl FnOnce(Api) -> T + Send + 'static) -> T {
        self.on(self.near, job)
    }
    /// 在后台线程上做，或者在主控上做。 / Run on a background thread, or on the master.
    fn away<T: Send + 'static>(
        &mut self,
        background: bool,
        job: impl FnOnce(Api) -> T + Send + 'static,
    ) -> T {
        let (send, answer) = mpsc::channel();
        let user = file(move |api| {
            let _ = send.send(job(api));
        });
        self.near(move |api| {
            if background {
                api.run_async(user)
            } else {
                let plan = abi::TaskPlan {
                    kind: abi::TASK_GLOBAL,
                    delay: 1,
                    ..Default::default()
                };
                api.schedule(plan, user).map(drop)
            }
        })
        .unwrap();
        self.wait(&answer)
    }
    /// 等这个号码的回执。 / Wait for the receipt with this number.
    fn receipt(&mut self, user: u64) -> bool {
        for _ in 0..2000 {
            if let Some(&(_, done)) = RECEIPTS.lock().unwrap().iter().find(|r| r.0 == user) {
                return done;
            }
            self.world.tick(1);
            std::thread::yield_now();
        }
        panic!("receipt {user} never came")
    }
    /// 分刻放一次，`check` 在 `done` 里跑。 / Place over ticks and run `check` inside `done`.
    fn place<T: Send + 'static>(
        &mut self,
        structure: u64,
        spec: abi::PlaceSpec,
        check: impl FnOnce(Api) -> T + Send + 'static,
    ) -> T {
        let (send, answer) = mpsc::channel();
        let user = file(move |api| {
            let _ = send.send(check(api));
        });
        self.near(move |api| api.place_structure(structure, spec, user))
            .unwrap();
        assert!(self.receipt(user), "retired");
        answer.recv().expect("the check panicked")
    }
}

fn file(job: impl FnOnce(Api) + Send + 'static) -> u64 {
    let user = NEXT.fetch_add(1, SeqCst);
    let mut filed = FILED.lock().unwrap();
    filed.as_mut().unwrap().insert(user, Box::new(job));
    user
}

/// 只等回执，没有要做的事。 / Only the receipt matters.
fn receipt_only() -> u64 {
    file(|_| ())
}

fn nbt(snbt: &str) -> Vec<u8> {
    let mut file = Vec::new();
    let tag = mc_bamboo_nbt::parse_snbt(snbt).unwrap();
    tag.write_named("", &mut file);
    file
}

fn pos(at: [i32; 3]) -> abi::BlockPos {
    let [x, y, z] = at;
    abi::BlockPos { x, y, z }
}
fn area(min: [i32; 3], max: [i32; 3]) -> abi::Area {
    abi::Area {
        dimension: 0,
        min: pos(min),
        max: pos(max),
    }
}
fn cell(at: [i32; 3], state: u64) -> abi::BlockWrite {
    abi::BlockWrite {
        pos: pos(at),
        state,
        ..Default::default()
    }
}
fn at(at: [i32; 3], flags: u32) -> abi::PlaceSpec {
    abi::PlaceSpec {
        at: pos(at),
        flags,
        ..Default::default()
    }
}
fn state(api: Api, name: &str) -> u64 {
    api.parse_state(&format!("minecraft:{name}")).expect(name)
}

/// 每个模式都跑一遍。 / Run in every mode.
const MODES: [Mode; 3] = [Mode::Lockstep, Mode::MultiIsland, Mode::ParallelIslands(2)];

#[test]
fn edits_answer_for_their_place_and_context() {
    for mode in MODES {
        let mut s = stage(mode);
        let split = mode != Mode::Lockstep;
        let counts = s.near(|api| {
            let (stone, dirt) = (state(api, "stone"), state(api, "dirt"));
            let here = area([0, -50, 0], [20, -47, 20]);
            let filled = api.fill_blocks(here, stone, &[], abi::EDIT_QUIET).unwrap();
            let again = api.fill_blocks(here, stone, &[], abi::EDIT_QUIET).unwrap();
            let none = api.fill_blocks(here, dirt, &[dirt], abi::EDIT_ALL).unwrap();
            let some = area([0, -50, 0], [2, -49, 1]);
            let mixed = api.write_area(some, &[abi::BLOCK_UNCHANGED, dirt], abi::EDIT_QUIET);
            let cells = [cell([3, -50, 3], dirt), cell([4000, -50, 3], dirt)];
            let wrote = api.write_blocks(0, &cells, abi::EDIT_ALL).unwrap();
            assert_eq!(
                api.block_name(api.read_block(0, pos([1, -50, 0])).unwrap())
                    .unwrap(),
                "minecraft:dirt"
            );
            (filled, again, none, mixed.unwrap(), wrote)
        });
        assert_eq!(counts, (1200, 0, 0, 1, 1));

        // 一列不在手里就一格不写。 / One foreign column and nothing is written.
        s.near(move |api| {
            let stone = state(api, "stone");
            for edge in [
                area([390, -40, 0], [420, -39, 4]),
                area([40, -40, 0], [120, -39, 4]),
            ] {
                if edge.min.x == 390 && !split {
                    continue;
                }
                let states = vec![stone; 4 * (edge.max.x - edge.min.x) as usize];
                let no = Some(Status::NOT_OWNED);
                assert_eq!(api.fill_blocks(edge, stone, &[], 0).err(), no);
                assert_eq!(api.fill_blocks(edge, stone, &[], 7).err(), no);
                assert_eq!(api.write_area(edge, &states, 0).err(), no);
                assert_eq!(api.set_biome(edge, 1).err(), no);
                assert_eq!(api.capture_structure(edge, true).err(), no);
                assert_eq!(api.block_entities_in(edge).err(), no);
                assert_eq!(api.write_blocks(0, &[cell([118, -40, 0], stone)], 0), Ok(0));
            }
            assert_eq!(
                state(api, "air"),
                api.read_block(0, pos([41, -40, 0])).unwrap()
            );
        });

        // 太大的、别的维度、不认识的。 / Too large, another dimension, unknown values.
        s.near(|api| {
            let stone = state(api, "stone");
            let huge = area([0, -60, 0], [47, 0, 47]);
            assert_eq!(api.fill_blocks(huge, stone, &[], 0), Err(Status::REFUSED));
            let small = area([0, -50, 0], [1, -49, 1]);
            assert_eq!(
                api.fill_blocks(small, 1 << 40, &[], 0),
                Err(Status::INVALID)
            );
            assert_eq!(api.fill_blocks(small, stone, &[], 8), Err(Status::INVALID));
            assert_eq!(api.write_area(small, &[], 0), Err(Status::INVALID));
            let other = abi::Area {
                dimension: 1,
                ..small
            };
            assert_eq!(
                api.fill_blocks(other, stone, &[], 0),
                Err(Status::NOT_OWNED)
            );
            let wrong = abi::Area {
                dimension: 9,
                ..small
            };
            assert!(api.fill_blocks(wrong, stone, &[], 0).is_err());
        });

        // 后台线程上只有资料和模板能用，主控上没有方块。
        // Only facts and structures work in the background, and the master holds no blocks.
        for background in [true, false] {
            let expect = if background {
                Status::NO_CONTEXT
            } else {
                Status::NOT_OWNED
            };
            s.away(background, move |api| {
                let small = area([0, -50, 0], [1, -49, 1]);
                assert_eq!(
                    api.fill_blocks(small, 1, &[], 0),
                    Err(expect),
                    "{background}"
                );
                assert_eq!(api.write_area(small, &[1], 0), Err(expect));
                assert_eq!(api.set_biome(small, 1), Err(expect));
                assert_eq!(api.capture_structure(small, false), Err(expect));
                assert_eq!(api.block_entities_in(small), Err(expect));
                assert!(api.block_info(1).is_ok());
                assert_eq!(api.structure_info(1).err(), Some(Status::NOT_FOUND));
            });
        }
    }
}

/// 一片里每格的状态。 / The state of every cell in a box.
fn cells(api: Api, box_: abi::Area) -> Vec<u64> {
    // 一次快照的格数有上限，一层一层读。 / One snapshot is limited, so read layer by layer.
    let mut all = Vec::new();
    for y in box_.min.y..box_.max.y {
        let mut layer = box_;
        (layer.min.y, layer.max.y) = (y, y + 1);
        all.extend(
            api.snapshot_blocks(layer)
                .unwrap()
                .into_iter()
                .map(Option::unwrap),
        );
    }
    all
}

const SIZE: [i32; 3] = [40, 9, 36];

/// 一片随机方块，抓成模板。 / Random blocks captured as a structure.
fn mosaic(api: Api) -> (u64, Vec<u64>) {
    let names = [
        "stone",
        "glowstone",
        "air",
        "oak_planks",
        "gold_block",
        "cobweb",
        "glass",
        "clay",
    ];
    let palette = names.map(|name| state(api, name));
    let mut seed = 0x9e37_79b9_u64;
    let states: Vec<u64> = (0..SIZE.iter().product::<i32>())
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            palette[(seed >> 20) as usize % palette.len()]
        })
        .collect();
    let here = [-10, -45, -8];
    let source = area(here, std::array::from_fn(|i| here[i] + SIZE[i]));
    api.write_area(source, &states, abi::EDIT_QUIET).unwrap();
    let structure = api.capture_structure(source, false).unwrap();
    let info = api.structure_info(structure).unwrap();
    assert_eq!((info.extent.x, info.extent.y, info.extent.z), (40, 9, 36));
    assert_eq!(cells(api, source), states);
    (structure, states)
}

#[test]
fn a_placement_reaches_other_islands_and_unloaded_ground() {
    for mode in MODES {
        let mut s = stage(mode);
        let (structure, states) = s.near(mosaic);
        // 自己脚下、跨到别人岛上、谁都不在的地方、两座岛之间。
        // Own ground, reaching into the other island, nobody's ground and the gap between.
        for corner in [
            [-10, 0, -8],
            [340, -30, -20],
            [385, -10, 0],
            [6000, -20, 6000],
        ] {
            let end: [i32; 3] = std::array::from_fn(|i| corner[i] + SIZE[i]);
            let first = states[0];
            s.place(structure, at(corner, 0), move |api| {
                // `done` 在 `at` 的岛上。 / `done` runs on the island of `at`.
                assert_eq!(api.read_block(0, pos(corner)), Ok(first), "{corner:?}");
            });
            for who in [s.near, s.far] {
                let Some([x, _, z]) = s.world.position(who) else {
                    panic!()
                };
                let owned = |x0: i32, z0: i32| {
                    (f64::from(x0) - x).abs() < 30. && (f64::from(z0) - z).abs() < 30.
                };
                for (index, &expected) in states.iter().enumerate() {
                    let index = index as i32;
                    let here = [
                        corner[0] + index % SIZE[0],
                        corner[1] + index / (SIZE[0] * SIZE[2]),
                        corner[2] + index / SIZE[0] % SIZE[2],
                    ];
                    if owned(here[0], here[2]) {
                        let found = s.world.block(here).map(|b| u64::from(b.id));
                        assert_eq!(found, Some(expected), "{mode:?} {here:?} of {end:?}");
                    }
                }
            }
        }
        // `PLACE_NOW` 只写手里的，写不了就说。 / `PLACE_NOW` needs all of it at hand.
        s.near(move |api| {
            let now = |corner| api.place_structure(structure, at(corner, abi::PLACE_NOW), 1);
            assert_eq!(now([-10, 20, -8]), Ok(()));
            assert_eq!(now([90, 20, -8]), Err(Status::NOT_OWNED));
            assert_eq!(api.free_structure(structure), Ok(()));
            assert_eq!(api.free_structure(structure), Err(Status::NOT_FOUND));
            assert_eq!(now([-10, 20, -8]), Err(Status::NOT_FOUND));
        });
    }
}

#[test]
fn overlapping_placements_land_in_order_and_from_any_context() {
    for mode in MODES {
        let mut s = stage(mode);
        // 第一份有 121 个区块，同时只开 64 个；第二份只贴最后那一角，不等的话会先写完、再被盖掉。
        // The first covers 121 chunks of which 64 are open at once. The second covers only the last
        // corner and would finish first, then be painted over, if it did not wait.
        let cells: Vec<_> = (0..176 * 176)
            .map(|i| format!("{{state:0,pos:[{},0,{}]}}", i % 176, i / 176))
            .collect();
        let file = nbt(&format!(
            "{{DataVersion:5023,size:[176,1,176],palette:[{{Name:\"minecraft:gold_block\"}}],\
             entities:[],blocks:[{}]}}",
            cells.join(","),
        ));
        let (first, second) = s.near(move |api| {
            let ground = area([0, -30, 0], [8, -29, 8]);
            api.fill_blocks(ground, state(api, "diamond_block"), &[], 0)
                .unwrap();
            let second = api.capture_structure(ground, false).unwrap();
            (api.decode_structure(&file).unwrap(), second)
        });
        // 主控上排。 / Queued on the master.
        let users = [receipt_only(), receipt_only()];
        s.away(false, move |api| {
            api.place_structure(first, at([240, 0, -160], 0), users[0])
                .unwrap();
            api.place_structure(second, at([400, 0, 0], 0), users[1])
                .unwrap();
            // 排好以后就能放掉。 / They can be freed once queued.
            api.free_structure(first).unwrap();
            api.free_structure(second).unwrap();
        });
        assert!(s.receipt(users[0]) && s.receipt(users[1]));
        let order: Vec<u64> = RECEIPTS.lock().unwrap().iter().map(|r| r.0).collect();
        let spot = |user| order.iter().position(|&u| u == user);
        assert!(spot(users[0]) < spot(users[1]));
        for (at, name) in [([404, 0, 4], "diamond"), ([404, 0, 12], "gold")] {
            let found = s.world.block(at).unwrap();
            assert_eq!(found.name, format!("minecraft:{name}_block"), "{mode:?}");
        }
        // 后台线程上不行。 / Not from a background thread.
        let refused = s.away(true, move |api| {
            api.place_structure(second, at([0; 3], 0), 5)
        });
        assert_eq!(refused, Err(Status::NO_CONTEXT));
    }
}

#[test]
fn unfinished_placements_are_retired_at_shutdown() {
    for mode in MODES {
        let mut s = stage(mode);
        let users: Vec<u64> = (0..30).map(|_| receipt_only()).collect();
        let queued = users.clone();
        s.near(move |api| {
            let ground = area([-32, -30, -32], [32, -26, 32]);
            api.fill_blocks(ground, state(api, "gold_block"), &[], 0)
                .unwrap();
            let structure = api.capture_structure(ground, false).unwrap();
            for (index, user) in queued.into_iter().enumerate() {
                let corner = [9000, index as i32, 0];
                api.place_structure(structure, at(corner, 0), user).unwrap();
            }
        });
        s.world.tick(1);
        drop(s.world);
        let receipts = RECEIPTS.lock().unwrap().clone();
        for user in users {
            let mine: Vec<_> = receipts.iter().filter(|r| r.0 == user).collect();
            assert_eq!(mine.len(), 1, "{mode:?} {receipts:?}");
        }
        assert!(receipts.iter().any(|r| !r.1), "{receipts:?}");
    }
}

#[test]
fn each_plugin_may_queue_only_so_many() {
    let mut s = stage(Mode::Lockstep);
    let answers = s.near(|api| {
        let dot = area([0, -50, 0], [1, -49, 1]);
        let structure = api.capture_structure(dot, false).unwrap();
        let user = receipt_only();
        (0..70)
            .map(|_| api.place_structure(structure, at([0, -40, 0], 0), user))
            .collect::<Vec<_>>()
    });
    assert!(answers[..64].iter().all(Result::is_ok), "{answers:?}");
    assert!(answers[64..].iter().all(|a| *a == Err(Status::REFUSED)));
    s.world.tick(400);
    assert_eq!(RECEIPTS.lock().unwrap().len(), 64);
    let again = s.near(|api| {
        let structure = api
            .capture_structure(area([0, -50, 0], [1, -49, 1]), false)
            .unwrap();
        api.place_structure(structure, at([0, -40, 0], 0), 3)
    });
    assert_eq!(again, Ok(()));
}

/// 碰一下就会变的东西。 / Things that change when touched.
fn fragile(api: Api, [x, y, z]: [i32; 3]) {
    let mut wrote = Vec::new();
    let mut put = |dx: i32, dy: i32, dz: i32, name: &'static str| {
        let cells = [cell([x + dx, y + dy, z + dz], state(api, name))];
        assert_eq!(
            api.write_blocks(0, &cells, abi::EDIT_QUIET),
            Ok(1),
            "{name}"
        );
        wrote.push((cells[0], name));
    };
    // 门框里的下界传送门。 / A lit nether portal.
    for dx in 0..4 {
        for dy in 0..5 {
            let frame = dx % 3 == 0 || dy % 4 == 0;
            put(
                dx,
                dy,
                0,
                if frame {
                    "obsidian"
                } else {
                    "nether_portal[axis=x]"
                },
            );
        }
    }
    put(6, 1, 0, "tnt");
    put(7, 1, 0, "redstone_block");
    put(9, 5, 0, "sand");
    put(11, 5, 0, "water");
    put(13, 5, 0, "water[level=5]");
    put(15, 0, 0, "stone");
    put(15, 1, 0, "oak_door[half=lower,facing=east]");
    put(15, 2, 0, "oak_door[half=upper,facing=east]");
    put(17, 1, 0, "wall_torch[facing=west]");
    put(19, 1, 0, "torch");
    put(21, 1, 0, "chest[type=left,facing=north]");
    put(22, 1, 0, "chest[type=right,facing=north]");
    put(0, 1, 4, "redstone_wire[power=9]");
    put(2, 1, 4, "piston[extended=false,facing=up]");
    put(2, 1, 5, "redstone_block");
    put(4, 1, 4, "red_bed[part=head,facing=east]");
    put(6, 1, 4, "rail[shape=ascending_east]");
    put(8, 1, 4, "gravel");
    put(10, 1, 4, "lava");
    put(10, 2, 4, "scaffolding[distance=7]");
    put(12, 1, 4, "sugar_cane");
    // 没有门框的传送门、落单的半个箱子。 / A portal without a frame and half a double chest.
    put(16, 1, 4, "nether_portal[axis=x]");
    put(17, 1, 4, "nether_portal[axis=x]");
    put(20, 1, 4, "chest[type=left,facing=north]");
    put(21, 1, 4, "chest[type=single,facing=east]");
    for (cell, name) in wrote {
        assert_eq!(api.read_block(0, cell.pos), Ok(cell.state), "{name}");
    }
}

#[test]
fn fragile_blocks_are_pasted_as_they_are_and_stay() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut s = stage(mode);
        const FROM: [i32; 3] = [-10, -20, -10];
        const TO: [i32; 3] = [14, -13, -3];
        let (structure, before) = s.near(|api| {
            fragile(api, FROM);
            let source = area(FROM, TO);
            let grabbed = api.capture_structure(source, false).unwrap();
            (grabbed, cells(api, source))
        });
        let there =
            |corner: [i32; 3]| area(corner, std::array::from_fn(|i| corner[i] + TO[i] - FROM[i]));
        // 贴到旁边、贴在红石块和水的隔壁、贴到别人的岛上。
        // Pasted aside, right next to redstone and water, and on the other island.
        let beside = [-10, 0, 10];
        let far = [395, 0, 5];
        s.near(move |api| {
            let (redstone, water) = (state(api, "redstone_block"), state(api, "water"));
            let wall = [beside[0] + 6, beside[1] + 1, beside[2] - 1];
            let cells = [
                cell(wall, redstone),
                cell([wall[0], wall[1] + 5, wall[2]], water),
            ];
            api.write_blocks(0, &cells, abi::EDIT_QUIET).unwrap();
            api.place_structure(structure, at(beside, abi::PLACE_NOW), 0)
        })
        .unwrap();
        s.place(structure, at(far, 0), |_| ());
        s.world.tick(100);
        let who = s.far;
        let mine = s.near(move |api| cells(api, there(beside)));
        let theirs = s.on(who, move |api| cells(api, there(far)));
        assert_eq!((mine == before, theirs == before), (true, true), "{mode:?}");
        // 逐格照平常的写法放，就不会是原样，说明上面量的是对的东西。
        // Written the ordinary way they would not survive, so the check above means something.
        let spoiled = s.near(move |api| {
            let other = [-10, 30, 10];
            let spec = abi::PlaceSpec {
                edit: abi::EDIT_ALL,
                ..at(other, abi::PLACE_NOW)
            };
            api.place_structure(structure, spec, 0).unwrap();
            other
        });
        s.world.tick(40);
        assert_ne!(s.near(move |api| cells(api, there(spoiled))), before);
    }
}

/// 竞技场：一份带实体的结构文件，方块和 `place_structure` 的坐标都从最低的角算起。
/// An arena as a structure file with entities, positions counted from its lowest corner.
fn arena_file() -> Vec<u8> {
    let mut blocks = Vec::new();
    for x in 0..32 {
        for z in 0..32 {
            for y in 0..12 {
                let kind = match (x, y) {
                    (_, 0) => 1,
                    (21, _) => 2,
                    _ => 0,
                };
                if (x, y, z) != (6, 1, 6) {
                    blocks
                        .push(format!("{{state:{kind},pos:[I;{x},{y},{z}]}}").replace("[I;", "["));
                }
            }
        }
    }
    let chest = r#"{id:"minecraft:chest",Items:[{Slot:0b,id:"minecraft:golden_apple",count:2}]}"#;
    blocks.push(format!("{{state:3,pos:[6,1,6],nbt:{chest}}}"));
    let entity = |[x, y, z]: [f64; 3], nbt: &str| {
        let at = format!("{}d,{}d,{}d", x, y, z);
        let cell = [x, y, z].map(|v| (v.floor() as i32).to_string()).join(",");
        format!("{{pos:[{at}],blockPos:[{cell}],nbt:{{Pos:[{at}],{nbt}}}}}")
    };
    let entities = [
        entity(
            [17.5, 1.0, 17.5],
            r#"id:"minecraft:armor_stand",Rotation:[45f,0f]"#,
        ),
        entity(
            [20.96875, 3.5, 19.5],
            r#"id:"minecraft:item_frame",Facing:4b,Item:{id:"minecraft:clock",count:1}"#,
        ),
        entity(
            [20.96875, 3.5, 13.5],
            r#"id:"minecraft:painting",facing:1b,variant:"minecraft:kebab""#,
        ),
        entity(
            [3.5, 1.0, 20.5],
            r#"id:"minecraft:chest_minecart",Items:[{Slot:0b,id:"minecraft:apple",count:3}]"#,
        ),
    ];
    let palette = ["air", "smooth_stone", "oak_planks", "chest"]
        .map(|name| format!("{{Name:\"minecraft:{name}\"}}"))
        .join(",");
    let snbt = format!(
        "{{DataVersion:{},size:[32,12,32],palette:[{palette}],blocks:[{}],entities:[{}]}}",
        5023,
        blocks.join(","),
        entities.join(","),
    );
    nbt(&snbt)
}

/// 场上有什么：方块，和每个实体的种类、位置。 / Blocks, and each entity's kind and place.
fn survey(api: Api) -> (Vec<u64>, Vec<(i32, [i64; 3])>) {
    let arena = area(ARENA, std::array::from_fn(|i| ARENA[i] + [32, 12, 32][i]));
    let mut there: Vec<_> = api
        .entities_in(arena, None)
        .unwrap()
        .into_iter()
        .map(|e| {
            let at = [e.location.x, e.location.y, e.location.z];
            (e.entity_type, at.map(|v| (v * 1000.).round() as i64))
        })
        .collect();
    there.sort();
    (cells(api, arena), there)
}
const ARENA: [i32; 3] = [-16, -61, -16];

/// 开服抓一次，每局结束贴一次。 / Captured once and pasted after every round.
#[test]
fn an_arena_is_restored_after_every_round() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let mut s = stage(mode);
        let file = arena_file();
        let structure = s
            .away(true, move |api| api.decode_structure(&file))
            .unwrap();
        let all = abi::PLACE_ENTITIES | abi::PLACE_CLEAR_ENTITIES;
        s.place(structure, at(ARENA, all), |_| ());
        s.world.tick(40);
        let whole = area(ARENA, std::array::from_fn(|i| ARENA[i] + [32, 12, 32][i]));
        let (grabbed, fresh) =
            s.near(move |api| (api.capture_structure(whole, true).unwrap(), survey(api)));
        assert_eq!(fresh.1.len(), 4, "{:?}", fresh.1);
        // 写成文件再读回来也是同一份。 / Encoding and decoding gives the same structure.
        let copy = s.away(true, move |api| {
            let file = api.encode_structure(grabbed).unwrap();
            let copy = api.decode_structure(&file).unwrap();
            let summary = |id| {
                let info = api.structure_info(id).unwrap();
                (
                    info.extent.x,
                    info.extent.y,
                    info.extent.z,
                    info.block_entities,
                    info.entities,
                )
            };
            assert_eq!(summary(copy), summary(grabbed));
            assert_eq!(summary(copy), (32, 12, 32, 1, 4));
            copy
        });
        for structure in [grabbed, copy, grabbed] {
            let mess = s.near(move |api| {
                let holes = area([-10, -60, -10], [8, -52, 8]);
                api.fill_blocks(holes, state(api, "fire"), &[], abi::EDIT_QUIET)
                    .unwrap();
                api.fill_blocks(area([4, -60, -4], [6, -50, 6]), 0, &[], abi::EDIT_ALL)
                    .unwrap();
                for entity in api.entities_in(whole, None).unwrap().into_iter().take(2) {
                    api.remove_entity(entity.entity).unwrap();
                }
                let kind = api
                    .registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")
                    .unwrap();
                for x in 0..5 {
                    let spot = abi::Location {
                        dimension: 0,
                        x: f64::from(x),
                        y: -55.,
                        z: 2.,
                    };
                    api.spawn_entity(kind, spot).unwrap();
                }
                survey(api)
            });
            assert_ne!(mess, fresh);
            let now = s.place(structure, at(ARENA, all), survey);
            assert_eq!(now.1, fresh.1, "{mode:?}");
            assert!(now.0 == fresh.0, "{mode:?}");
            s.world.tick(40);
            assert!(s.near(survey) == fresh, "{mode:?}");
        }
    }
}

#[test]
fn facts_and_maps_are_there_for_plugins() {
    let mut s = stage(Mode::ParallelIslands(2));
    let far = s.far;
    let stairs = ["east", "south"].map(|side| format!("oak_stairs[facing={side}]"));
    let [stairs, south] = s.near(move |api| stairs.map(|name| state(api, &name)));
    s.away(true, move |api| {
        let info = api.block_info(stairs).unwrap();
        assert!(
            info.first_state <= stairs && stairs < info.first_state + u64::from(info.state_count)
        );
        let turned = api.turn_state(stairs, 1, 0).unwrap();
        assert_eq!(turned, south);
        for state in info.first_state..info.first_state + u64::from(info.state_count) {
            let around = (0..4).fold(state, |at, _| api.turn_state(at, 1, 0).unwrap());
            assert_eq!(around, state);
        }
    });
    let map = s.near(|api| api.create_map()).unwrap();
    s.world.tick(2);
    let colors = vec![34; 128 * 128];
    let answers = s.on(far, move |api| {
        let next = api.create_map().unwrap();
        api.paint_map(map, MapRect::ALL, &colors).unwrap();
        (next, api.paint_map(map + 90, MapRect::ALL, &colors))
    });
    assert_eq!(answers, (map + 1, Err(Status::NOT_FOUND)));
}
