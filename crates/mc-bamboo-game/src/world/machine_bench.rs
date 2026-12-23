//! 大型机器按规模伸缩的基准：每次搭一类机器的 `MB_N` 份，量每刻的指令、CPU、p50 / p99
//! 和各阶段耗时，另报一份逐刻折叠的世界指纹。
//!
//! 场景：已加载模式、一个岛、齐步，一名创造模式假玩家悬在机器上空，视距 8，所以方块变化、
//! 实体追踪和声音都真的发包。实体驱动照 `bamboo.toml` 的缺省值（7 条实体线程、推挤上限 8、
//! 降频 / 休眠距离 32 / 64、独立寻路阶段、村民降频）。`MB_EXACT=1` 换成逐个实体的精确驱动。
//!
//! 环境变量：`MB_SCENE`（场景名，见 [`build`]，逗号分隔）、`MB_N`（规模，逗号分隔）、
//! `MB_WARMUP`（缺省 200 刻）、`MB_TICKS`（缺省 400 刻）、`MB_THREADS`（实体线程数，缺省 7）、
//! `MB_DIGEST=1`（每刻把世界和收到的包折进指纹；这时不看耗时）。
//!
//! 手工跑：
//! `MB_SCENE=hopper_ring MB_N=512,2048 cargo test -p mc-bamboo-game --release --lib machine_bench -- --ignored --nocapture --test-threads 1`
//!
//! Large player-built machines against their size. Each run builds `MB_N`
//! copies of one machine and reports instructions, CPU, p50 / p99 and phase
//! times per tick, plus a fingerprint of the world folded every tick. Loaded
//! mode, one lockstep island, one creative bot hovering above, so block
//! changes, entity tracking and sounds are really sent. The entity driver
//! uses the `bamboo.toml` defaults; `MB_EXACT=1` switches to the exact one.

use std::time::Instant;

use mc_bamboo_blocks::{
    BlockState, HopperEntity, LegacyRandom, LevelRandom, World as BlockWorld,
    behaviour::machines::FurnaceEntity,
    entity::{Entity, minecart::MinecartKind, mob::MobType},
    state::{
        ComparatorMode, DELAY, FACING, FACING_HOPPER, HORIZONTAL_FACING, MODE_COMPARATOR, POWERED,
        RAIL_SHAPE_STRAIGHT, RailShape,
    },
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::{
    CookingKind, blocks, items, packets::play::clientbound, registries::entity_type,
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};

use super::{
    WorldConfig,
    entity_phase_bench::{number_from_env, process_counters, quantile_ms},
    tests::{Client, Harness, SPAWN_Y, client_requesting},
};
use crate::{
    alloc_count,
    bench::{BenchContainer, BenchWorld},
    server_properties::ServerProperties,
};

mod tnt;

/// 服务端和假玩家的视距。
const VIEW: i32 = 8;
/// 地面上第一层空气。
const FLOOR: i32 = SPAWN_Y as i32;
const SEED: i64 = 0x5eed;

/// 每刻开头要做的输入。
/// Input applied at the start of a tick.
enum Drive {
    /// `period` 刻一轮：前一半是红石块，后一半是空气。
    /// Redstone block for the first half of every `period` ticks, air for the rest.
    Toggle { pos: BlockPos, period: usize },
    /// `period` 刻一轮：前一半放水源，后一半拿掉。
    /// A fluid source for the first half of every `period` ticks.
    Source {
        pos: BlockPos,
        fluid: u32,
        period: usize,
        offset: usize,
    },
    /// 每 `period` 刻往这里丢一件物品。
    /// One dropped item every `period` ticks.
    Item {
        at: Vec3,
        item: i32,
        period: usize,
        offset: usize,
    },
    /// 每 `period` 刻把这几格补成甘蔗。
    /// Regrow sugar cane in these cells every `period` ticks.
    Cane {
        root: BlockPos,
        period: usize,
        offset: usize,
    },
}

struct Scene {
    server: Harness,
    client: Client,
    drives: Vec<Drive>,
    hash: u64,
}

pub(super) fn fold(hash: u64, bits: u64) -> u64 {
    (hash ^ bits)
        .wrapping_mul(0x0000_0100_0000_01b3)
        .rotate_left(29)
}

/// `count` 个 `w`×`d` 的格子排成接近正方形的一片，中心在原点；返回第 `index` 个的角。
/// Lay `count` cells of `w`×`d` out in a near square centred on the origin.
fn cell(index: usize, count: usize, w: i32, d: i32) -> (i32, i32) {
    let area = count as f64 * f64::from(w) * f64::from(d);
    let columns = ((area.sqrt() / f64::from(w)).ceil() as usize).max(1);
    let rows = count.div_ceil(columns);
    (
        (index % columns) as i32 * w - columns as i32 * w / 2,
        (index / columns) as i32 * d - rows as i32 * d / 2,
    )
}

impl Scene {
    fn new() -> Self {
        let exact = number_from_env("MB_EXACT", 0) == 1;
        let threads = if exact {
            0
        } else {
            number_from_env("MB_THREADS", 7)
        };
        let performance = !exact;
        let config = WorldConfig {
            view_distance: VIEW,
            max_players: 20,
            online_mode: false,
            enforce_secure_profile: false,
            island_threads: 0,
            islands: false,
            entity_threads: threads,
            max_entity_collisions: if performance { 8 } else { 0 },
            mob_throttle_distance: if performance { 32 } else { 0 },
            mob_sleep_distance: if performance { 64 } else { 0 },
            mob_pathfinding_phase: performance,
            mob_pathfinding_fail_cooldown: performance,
            villager_lobotomize: performance,
            villager_sleep_brain_interval: if performance { 5 } else { 0 },
            redstone_cache: number_from_env("MB_CACHE", 0) == 1,
            properties: ServerProperties {
                pause_when_empty_seconds: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut server = Harness::from_config(config, true);
        let client = server.join_with("bot0", client_requesting(VIEW as i8));
        server.tick();
        server.confirm_teleport(&client);
        server.load_player(&client);
        server.move_to_position(&client, Vec3::new(0.5, f64::from(FLOOR + 40), 0.5));
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("刚进服")
            .game_mode = GameMode::Creative;
        let mut scene = Self {
            server,
            client,
            drives: Vec::new(),
            hash: 0xcbf2_9ce4_8422_2325,
        };
        scene.settle();
        let region = scene.server.region();
        region.random = LevelRandom::new(SEED);
        region.sound_seed_generator = LevelRandom::new(SEED);
        region.entities.set_entity_seeds(SEED);
        scene
    }

    /// 一直回确认，直到连着几刻既没有新的区块批次、也没有等着交付的区块。
    fn settle(&mut self) {
        let mut quiet = 0;
        for _ in 0..4000 {
            self.server.tick();
            let batches = self
                .client
                .take_ids()
                .into_iter()
                .filter(|&id| id == clientbound::CHUNK_BATCH_FINISHED)
                .count();
            for _ in 0..batches {
                self.server.acknowledge_batch(&self.client, 64.0);
            }
            quiet = if batches == 0 && self.server.world.master.host.posted_len() == 0 {
                quiet + 1
            } else {
                0
            };
            if quiet >= 5 {
                return;
            }
        }
        panic!("区块一直没发完");
    }

    /// 直接摆一格，不更新邻居。
    fn raw(&mut self, pos: BlockPos, state: u32) {
        BenchWorld::new(&mut self.server.world).set_block(pos, state);
    }

    /// 走正式的 `World::set_block`，效果照常发出去。
    fn place(&mut self, pos: BlockPos, state: BlockState) {
        let region = self.server.region();
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = BlockWorld::new(&mut level, ticks);
            world.set_block(pos, state, UPDATE_ALL);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }

    fn chest(&mut self, pos: BlockPos, slots: Vec<ItemStack>) {
        let mut world = BenchWorld::new(&mut self.server.world);
        world.set_block(pos, blocks::CHEST);
        world.set_container(pos, BenchContainer::Chest, slots);
    }

    fn hopper(&mut self, pos: BlockPos, facing: Direction, slots: Vec<ItemStack>) {
        let mut world = BenchWorld::new(&mut self.server.world);
        world.set_block(
            pos,
            BlockState(blocks::HOPPER).with(FACING_HOPPER, facing).0,
        );
        world.set_container(pos, BenchContainer::Hopper, slots);
        world.insert_block_entity(Box::new(HopperEntity::new(pos)));
    }

    fn spawn(&mut self, entity: Entity) {
        self.server.spawn_entity(entity);
    }

    fn input(&mut self, tick: usize) {
        let drives = std::mem::take(&mut self.drives);
        for drive in &drives {
            match *drive {
                Drive::Toggle { pos, period } => {
                    if tick.is_multiple_of(period) {
                        self.place(pos, BlockState(blocks::REDSTONE_BLOCK));
                    } else if tick % period == period / 2 {
                        self.place(pos, BlockState::AIR);
                    }
                }
                Drive::Source {
                    pos,
                    fluid,
                    period,
                    offset,
                } => {
                    let phase = (tick + offset) % period;
                    if phase == 0 {
                        self.place(pos, BlockState(fluid));
                    } else if phase == period / 2 {
                        self.place(pos, BlockState::AIR);
                    }
                }
                Drive::Item {
                    at,
                    item,
                    period,
                    offset,
                } => {
                    if (tick + offset).is_multiple_of(period) {
                        BenchWorld::new(&mut self.server.world)
                            .spawn_item(at, ItemStack::new(item, 1));
                    }
                }
                Drive::Cane {
                    root,
                    period,
                    offset,
                } => {
                    if (tick + offset).is_multiple_of(period) {
                        for y in [1, 2] {
                            self.place(root.offset(0, y, 0), BlockState(blocks::SUGAR_CANE));
                        }
                    }
                }
            }
        }
        self.drives = drives;
    }

    /// 输入加一刻；返回这两步的纳秒数。
    fn step(&mut self, tick: usize) -> u64 {
        let start = Instant::now();
        self.input(tick);
        self.server.tick();
        start.elapsed().as_nanos() as u64
    }

    /// 把这一刻收到的字节、实体、方块、容器、方块实体存档内容和随机源折进指纹。
    fn fingerprint(&mut self) {
        let mut hash = self.hash;
        for frame in self.client.take_frames() {
            hash = fold(hash, frame.id as u64);
            for chunk in frame.body.chunks(8) {
                let mut word = [0; 8];
                word[..chunk.len()].copy_from_slice(chunk);
                hash = fold(hash, u64::from_le_bytes(word));
            }
        }
        let region = self.server.world_region();
        for public in region.entities.iter_public() {
            for bits in [
                public.uid as u64,
                public.position.x.to_bits(),
                public.position.y.to_bits(),
                public.position.z.to_bits(),
                public.delta.x.to_bits(),
                public.delta.y.to_bits(),
                public.delta.z.to_bits(),
                u64::from(public.yaw.to_bits()),
            ] {
                hash = fold(hash, bits);
            }
        }
        hash = fold(hash, region.random.source().seed() as u64);
        hash = fold(hash, region.sound_seed_generator.source().seed() as u64);
        for (pos, entry) in &region.containers {
            hash = fold(hash, pos.x as u64 ^ ((pos.z as u64) << 32));
            for slot in &entry.slots {
                hash = fold(hash, slot.item as u64 ^ ((slot.count as u64) << 32));
            }
        }
        self.hash = hash;
    }

    /// 视距里全部方块逐格折进指纹（很慢，只在结尾做一次）。
    fn fingerprint_blocks(&mut self) {
        let mut hash = self.hash;
        let region = self.server.world_region();
        for cx in -VIEW..=VIEW {
            for cz in -VIEW..=VIEW {
                let origin = ChunkPos::new(cx, cz);
                for y in FLOOR - 4..FLOOR + 24 {
                    for i in 0..256 {
                        let pos = BlockPos::new(origin.x * 16 + i % 16, y, origin.z * 16 + i / 16);
                        hash = fold(hash, u64::from(region.chunks.block(pos).unwrap_or(0)));
                    }
                }
            }
        }
        self.hash = hash;
    }
}

fn full(item: i32) -> Vec<ItemStack> {
    vec![ItemStack::new(item, 64); 27]
}

fn empty(slots: usize) -> Vec<ItemStack> {
    vec![ItemStack::empty(); slots]
}

const MIXED: [i32; 16] = [
    items::APPLE,
    items::BREAD,
    items::BONE,
    items::ARROW,
    items::STRING,
    items::ROTTEN_FLESH,
    items::IRON_INGOT,
    items::POPPY,
    items::SAND,
    items::SUGAR_CANE,
    items::COAL,
    items::GUNPOWDER,
    items::LEATHER,
    items::FEATHER,
    items::WHEAT,
    items::STONE,
];

/// 摆 `n` 份 `name`；一份多大见各分支。
/// Build `n` units of `name`; each branch says how large a unit is.
fn build(scene: &mut Scene, name: &str, n: usize) {
    let y = FLOOR;
    let stone = blocks::STONE;
    match name {
        // 什么都不摆：同一名玩家站在空地上的底数。
        // Nothing: the baseline of the same bot over empty ground.
        "empty" => {}
        // 空漏斗压在空箱子上，上方没东西：完全闲置。
        // Empty hoppers over empty chests with nothing above: idle.
        "hopper_idle" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 1, 1);
                scene.chest(BlockPos::new(x, y, z), empty(27));
                scene.hopper(BlockPos::new(x, y + 1, z), Direction::Down, empty(5));
            }
        }
        // 上方满箱、自己满、下方满箱：堵死的仓库。
        // Full chest above, full hopper, full chest below: a clogged store.
        "hopper_full" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 1, 1);
                scene.chest(BlockPos::new(x, y, z), full(items::STONE));
                scene.hopper(
                    BlockPos::new(x, y + 1, z),
                    Direction::Down,
                    vec![ItemStack::new(items::STONE, 64); 5],
                );
                scene.chest(BlockPos::new(x, y + 2, z), full(items::STONE));
            }
        }
        // 8 个漏斗首尾相接成环，物品一直转：漏斗传输线的稳态。`n` 是漏斗数。
        // Rings of eight hoppers with items circulating; `n` counts hoppers.
        "hopper_ring" => {
            let rings = n / 8;
            for i in 0..rings {
                let (x, z) = cell(i, rings, 4, 3);
                for (step, (dx, dz, facing)) in [
                    (0, 0, Direction::East),
                    (1, 0, Direction::East),
                    (2, 0, Direction::East),
                    (3, 0, Direction::South),
                    (3, 1, Direction::West),
                    (2, 1, Direction::West),
                    (1, 1, Direction::West),
                    (0, 1, Direction::North),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut slots = empty(5);
                    slots[0] = ItemStack::new(MIXED[(i + step) % 16], 8);
                    slots[1] = ItemStack::new(MIXED[(i + step + 5) % 16], 8);
                    scene.hopper(BlockPos::new(x + dx, y, z + dz), facing, slots);
                }
            }
        }
        // 标准比较器分拣机。一条 32 格的横向漏斗送混合物品，每两格一个过滤单元：过滤漏斗、
        // 比较器、三格红石线、中继器、火把锁住的下料漏斗、箱子。`n` 是漏斗数，每条 64 个。
        // The usual comparator sorter: a 32-hopper line of mixed items with a
        // filter unit every other block. `n` counts hoppers, 64 per lane.
        "sorter" => {
            let lanes = n / 64;
            for lane in 0..lanes {
                let (x0, z0) = cell(lane, lanes, 35, 7);
                scene.chest(
                    BlockPos::new(x0, y + 4, z0),
                    (0..27)
                        .map(|i| ItemStack::new(MIXED[(i + lane) % 16], 64))
                        .collect(),
                );
                for i in 0..32 {
                    scene.hopper(BlockPos::new(x0 + i, y + 3, z0), Direction::East, empty(5));
                }
                scene.chest(BlockPos::new(x0 + 32, y + 3, z0), empty(27));
                for unit in 0..16 {
                    let x = x0 + 2 * unit;
                    let at = |dy: i32, dz: i32| BlockPos::new(x, y + dy, z0 + dz);
                    scene.chest(at(0, 0), empty(27));
                    scene.hopper(at(1, 0), Direction::Down, empty(5));
                    let mut slots = vec![ItemStack::new(items::STICK, 1); 5];
                    slots[0] = ItemStack::new(MIXED[unit as usize], 41);
                    scene.hopper(at(2, 0), Direction::North, slots);
                    for (dy, dz) in [(1, 1), (0, 2), (1, 2), (1, 3), (0, 4)] {
                        scene.raw(at(dy, dz), stone);
                    }
                    for (dy, dz) in [(2, 2), (2, 3), (1, 4)] {
                        scene.place(at(dy, dz), BlockState(blocks::REDSTONE_WIRE));
                    }
                    scene.place(
                        at(0, 1),
                        BlockState(blocks::REDSTONE_WALL_TORCH)
                            .with(HORIZONTAL_FACING, Direction::North),
                    );
                    scene.place(
                        at(0, 3),
                        BlockState(blocks::REPEATER)
                            .with(HORIZONTAL_FACING, Direction::South)
                            .with(DELAY, 1),
                    );
                    scene.place(
                        at(2, 1),
                        BlockState(blocks::COMPARATOR)
                            .with(HORIZONTAL_FACING, Direction::North)
                            .with(MODE_COMPARATOR, ComparatorMode::Compare),
                    );
                }
            }
        }
        // 每台熔炉上下各一个漏斗和一个箱子，一直在烧。
        // Each furnace between two hoppers and two chests, always burning.
        "furnace" | "furnace_idle" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 1, 1);
                let at = |dy: i32| BlockPos::new(x, y + dy, z);
                let burning = name == "furnace";
                scene.chest(at(0), empty(27));
                scene.hopper(at(1), Direction::Down, empty(5));
                scene.raw(at(2), blocks::FURNACE);
                let mut furnace = FurnaceEntity::new(at(2), CookingKind::Smelting);
                if burning {
                    // 煤先放好，原料由上面的漏斗送来：几千台同一刻开炉、同一刻出炉，是最坏的一种。
                    // Fuel in place, ore fed from above: they all start and finish together, the
                    // worst case.
                    furnace.set_item(1, ItemStack::new(items::COAL, 64));
                }
                BenchWorld::new(&mut scene.server.world).insert_block_entity(Box::new(furnace));
                scene.hopper(at(3), Direction::Down, empty(5));
                scene.chest(
                    at(4),
                    if burning {
                        full(items::RAW_IRON)
                    } else {
                        empty(27)
                    },
                );
            }
        }
        // 2×2 黏性活塞门，20 刻开关一轮。
        // 2×2 sticky piston doors on a 20-tick cycle.
        "door" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 6, 4);
                for dy in 0..2 {
                    for (dx, facing) in [(0, Direction::East), (3, Direction::West)] {
                        scene.place(
                            BlockPos::new(x + dx, y + dy, z),
                            BlockState(blocks::STICKY_PISTON).with(FACING, facing),
                        );
                    }
                    scene.raw(BlockPos::new(x + 1, y + dy, z), stone);
                    scene.raw(BlockPos::new(x + 2, y + dy, z), stone);
                    // 门块贴着活塞头；活塞两侧各一个红石块。
                    for dx in [0, 3] {
                        scene.drives.push(Drive::Toggle {
                            pos: BlockPos::new(x + dx, y + dy, z + 1),
                            period: 20,
                        });
                    }
                }
            }
        }
        // 黏性活塞推拉 11 格的粘液块组合，20 刻一轮：飞行器和大型活塞机的搬运部分。
        // Sticky pistons moving 11-block slime assemblies on a 20-tick cycle,
        // the moving part of flying machines and large contraptions.
        "slime" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 6, 6);
                let base = BlockPos::new(x, y + 2, z);
                scene.place(
                    base,
                    BlockState(blocks::STICKY_PISTON).with(FACING, Direction::East),
                );
                for (dx, dy, dz, block) in [
                    (1, 0, 0, blocks::SLIME_BLOCK),
                    (1, 1, 0, stone),
                    (1, -1, 0, stone),
                    (1, 0, 1, blocks::SLIME_BLOCK),
                    (1, 0, -1, blocks::SLIME_BLOCK),
                    (1, 1, 1, stone),
                    (1, -1, 1, stone),
                    (1, 1, -1, stone),
                    (1, -1, -1, stone),
                    (2, 0, 1, stone),
                    (2, 0, -1, stone),
                ] {
                    scene.raw(base.offset(dx, dy, dz), block);
                }
                scene.drives.push(Drive::Toggle {
                    pos: base.offset(-1, 0, 0),
                    period: 20,
                });
            }
        }
        // 侦测器甘蔗机：每株背后一个侦测器和一个活塞，40 刻长一轮。
        // Observer sugar cane farms, regrown every 40 ticks.
        "cane" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 1, 6);
                let root = BlockPos::new(x, y, z);
                scene.raw(root.offset(0, -1, 0), blocks::SAND);
                scene.raw(root.offset(0, -1, -1), blocks::WATER);
                scene.place(root, BlockState(blocks::SUGAR_CANE));
                scene.raw(root.offset(0, 0, 1), stone);
                scene.place(
                    root.offset(0, 1, 1),
                    BlockState(blocks::PISTON).with(FACING, Direction::North),
                );
                scene.place(
                    root.offset(0, 2, 1),
                    BlockState(blocks::OBSERVER).with(FACING, Direction::North),
                );
                scene.raw(root.offset(0, 1, 2), stone);
                scene.place(root.offset(0, 2, 2), BlockState(blocks::REDSTONE_WIRE));
                scene.drives.push(Drive::Cane {
                    root,
                    period: 40,
                    offset: i % 40,
                });
            }
        }
        // 石台上每 8 格一个水源（或岩浆源），放 60 刻、收 60 刻：水流冲刷。
        // A fluid source every 8 blocks on a stone floor, 60 ticks on, 60 off.
        "water" | "lava" => {
            let fluid = if name == "water" {
                blocks::WATER
            } else {
                blocks::LAVA
            };
            for i in 0..n {
                let (x, z) = cell(i, n, 8, 8);
                for dx in 0..8 {
                    for dz in 0..8 {
                        scene.raw(BlockPos::new(x + dx, y - 1, z + dz), stone);
                    }
                }
                scene.drives.push(Drive::Source {
                    pos: BlockPos::new(x + 4, y + 1, z + 4),
                    fluid,
                    period: if name == "water" { 120 } else { 400 },
                    offset: 0,
                });
            }
        }
        // 水道运物品：每条 8 格水流，末端漏斗收进箱子，每 4 刻投一件。
        // Water streams carrying items into a hopper, one item every 4 ticks.
        "stream" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 11, 2);
                for dx in 0..10 {
                    scene.raw(BlockPos::new(x + dx, y - 1, z), blocks::ICE);
                    scene.raw(BlockPos::new(x + dx, y, z + 1), stone);
                    scene.raw(BlockPos::new(x + dx, y, z - 1), stone);
                }
                scene.raw(BlockPos::new(x + 10, y, z), stone);
                scene.raw(BlockPos::new(x - 1, y, z), stone);
                scene.chest(BlockPos::new(x + 9, y - 2, z), empty(27));
                scene.hopper(BlockPos::new(x + 9, y - 1, z), Direction::Down, empty(5));
                scene.place(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                scene.drives.push(Drive::Item {
                    at: Vec3::new(f64::from(x) + 0.5, f64::from(y) + 0.6, f64::from(z) + 0.5),
                    item: MIXED[i % 16],
                    period: 4,
                    offset: i % 4,
                });
            }
        }
        // 4×4 格里堆着 `n` 组合不掉的物品（满组圆石和木剑各半）。
        // `n` stacks that cannot merge piled in 4×4 blocks.
        "items" => {
            fence(scene, 4, 4, 3);
            for i in 0..n {
                let stack = if i % 2 == 0 {
                    ItemStack::new(items::COBBLESTONE, 64)
                } else {
                    ItemStack::new(items::WOODEN_SWORD, 1)
                };
                let at = pile_point(i, n, 4.0);
                scene.spawn(Entity::ground_item(at, stack));
            }
        }
        // 散开的掉落物，2 格一堆，每堆 1 组：炸完一片地的样子。
        // Items spread two blocks apart, like a blasted field.
        "items_spread" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 2, 2);
                scene.spawn(Entity::ground_item(
                    Vec3::new(f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5),
                    ItemStack::new(items::COBBLESTONE, 32),
                ));
            }
        }
        // 4×4 格里堆着 `n` 个经验球，数值各不相同。
        // `n` experience orbs with different values piled in 4×4 blocks.
        "xp" => {
            fence(scene, 4, 4, 3);
            for i in 0..n {
                let at = pile_point(i, n, 4.0);
                scene.spawn(Entity::experience_orb(at, 1 + i as i32));
            }
        }
        // 刷怪塔底：每格 25 只僵尸挤在 1×1 的井里，头顶不断掉下来新的物品。
        // Mob tower bottoms: 25 zombies per 1×1 shaft.
        "tower" => {
            let shafts = n.div_ceil(20);
            for s in 0..shafts {
                let (x, z) = cell(s, shafts, 3, 3);
                shaft(scene, x, z, 3, stone);
                scene.raw(BlockPos::new(x, y + 3, z), stone);
                for _ in 0..20.min(n - 20 * s) {
                    scene.spawn(Entity::by_mob_type(
                        MobType::Zombie,
                        Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
                    ));
                }
            }
        }
        // 交易大厅：每名村民一格玻璃间，脚边一个工作站。
        // A trading hall: one glass cell and one workstation per villager.
        "hall" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 2, 3);
                shaft(scene, x, z, 2, blocks::GLASS);
                scene.raw(BlockPos::new(x, y + 2, z), stone);
                scene.place(
                    BlockPos::new(x, y, z - 1),
                    BlockState(
                        [
                            blocks::COMPOSTER,
                            blocks::LECTERN,
                            blocks::BARREL,
                            blocks::STONECUTTER,
                        ][i % 4],
                    ),
                );
                scene.spawn(Entity::by_mob_type(
                    MobType::Villager,
                    Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
                ));
            }
        }
        // 动力铁轨来回跑的矿车，每条轨 2 辆。
        // Minecarts shuttling on powered rails, two per track.
        "carts" => {
            let tracks = n.div_ceil(2);
            for t in 0..tracks {
                let (x, z) = cell(t, tracks, 18, 2);
                for dx in 0..16 {
                    scene.raw(BlockPos::new(x + dx, y - 1, z), blocks::REDSTONE_BLOCK);
                }
                for dx in 0..16 {
                    let rail = BlockState(blocks::POWERED_RAIL)
                        .with(RAIL_SHAPE_STRAIGHT, RailShape::EastWest)
                        .with(POWERED, true);
                    scene.raw(BlockPos::new(x + dx, y, z), rail.0);
                }
                scene.raw(BlockPos::new(x - 1, y, z), stone);
                scene.raw(BlockPos::new(x + 16, y, z), stone);
                for k in 0..2.min(n - 2 * t) {
                    let mut cart = Entity::minecart(
                        [
                            MinecartKind::Rideable,
                            MinecartKind::Chest,
                            MinecartKind::Hopper,
                        ][(t + k) % 3],
                        Vec3::new(
                            f64::from(x) + 3.5 + 8.0 * k as f64,
                            f64::from(y) + 0.0625,
                            f64::from(z) + 0.5,
                        ),
                    );
                    cart.delta.x = 0.3;
                    scene.spawn(cart);
                }
            }
        }
        // 同一格叠放的运输矿车 / 船，每格 16 辆：矿车仓库和堆船。
        // Chest carts or boats stacked 16 to a cell.
        "cart_stack" | "boat_stack" => {
            let stacks = n.div_ceil(16);
            for s in 0..stacks {
                let (x, z) = cell(s, stacks, 4, 4);
                if name == "cart_stack" {
                    scene.place(BlockPos::new(x, y, z), BlockState(blocks::RAIL));
                    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                        scene.raw(BlockPos::new(x + dx, y, z + dz), stone);
                    }
                }
                for _ in 0..16.min(n - 16 * s) {
                    let at = Vec3::new(
                        f64::from(x) + 0.5,
                        f64::from(y) + 0.0625,
                        f64::from(z) + 0.5,
                    );
                    scene.spawn(if name == "cart_stack" {
                        Entity::minecart(MinecartKind::Chest, at)
                    } else {
                        Entity::boat(entity_type::OAK_BOAT, at)
                    });
                }
            }
        }
        // 散放的船，3 格一条，停在地上。
        // Boats resting on the ground three blocks apart.
        "boats" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 3, 3);
                scene.spawn(Entity::boat(
                    entity_type::OAK_BOAT,
                    Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
                ));
            }
        }
        // 面对面侦测器带 12 格红石线和一盏灯。
        // Facing observers driving a 12-block wire and a lamp.
        "clock" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 16, 2);
                for dx in 2..14 {
                    scene.raw(BlockPos::new(x + dx, y - 1, z), stone);
                    scene.place(
                        BlockPos::new(x + dx, y, z),
                        BlockState(blocks::REDSTONE_WIRE),
                    );
                }
                scene.place(
                    BlockPos::new(x + 14, y, z),
                    BlockState(blocks::REDSTONE_LAMP),
                );
                scene.raw(
                    BlockPos::new(x + 1, y, z),
                    BlockState(blocks::OBSERVER).with(FACING, Direction::West).0,
                );
                scene.place(
                    BlockPos::new(x, y, z),
                    BlockState(blocks::OBSERVER).with(FACING, Direction::East),
                );
                let a = BlockPos::new(x, y, z);
                BenchWorld::new(&mut scene.server.world).schedule_tick(
                    a,
                    BlockState(blocks::OBSERVER).block_id(),
                    2 + (i % 4) as i32,
                    mc_bamboo_blocks::TickPriority::Normal,
                );
            }
        }
        // 中继器比较器链：一条输入带 8 个中继器、4 个比较器和一盏灯，8 刻一轮。
        // A repeater / comparator chain with a lamp on an 8-tick input.
        "repeater" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 15, 2);
                for dx in 1..13 {
                    scene.raw(BlockPos::new(x + dx, y - 1, z), stone);
                    let state = if dx % 3 == 0 {
                        BlockState(blocks::COMPARATOR)
                    } else {
                        BlockState(blocks::REPEATER)
                    };
                    scene.place(
                        BlockPos::new(x + dx, y, z),
                        state.with(HORIZONTAL_FACING, Direction::West),
                    );
                }
                scene.place(
                    BlockPos::new(x + 13, y, z),
                    BlockState(blocks::REDSTONE_LAMP),
                );
                scene.drives.push(Drive::Toggle {
                    pos: BlockPos::new(x, y, z),
                    period: 8,
                });
            }
        }
        // 八层高的火把塔（信号往上传的常见做法），底座由一个中继器供电，20 刻一轮。
        // Eight-storey torch towers, the usual way to carry a signal up, their base powered by
        // a repeater on a 20-tick cycle.
        "torch" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 4, 2);
                scene.raw(BlockPos::new(x + 1, y - 1, z), stone);
                scene.place(
                    BlockPos::new(x + 1, y, z),
                    BlockState(blocks::REPEATER).with(HORIZONTAL_FACING, Direction::West),
                );
                for storey in 0..8 {
                    let at = BlockPos::new(x + 2, y + 2 * storey, z);
                    scene.raw(at, stone);
                    scene.place(at.above(), BlockState(blocks::REDSTONE_TORCH));
                }
                scene.drives.push(Drive::Toggle {
                    pos: BlockPos::new(x, y, z),
                    period: 20,
                });
            }
        }
        // 15×15 红石线阵列，12 刻一轮。
        // 15×15 wire fields on a 12-tick cycle.
        "wire" => {
            for i in 0..n {
                let (x, z) = cell(i, n, 18, 17);
                for dx in 1..16 {
                    for dz in 0..15 {
                        scene.raw(BlockPos::new(x + dx, y, z + dz), blocks::REDSTONE_WIRE);
                    }
                }
                for dx in 1..16 {
                    for dz in 0..15 {
                        let pos = BlockPos::new(x + dx, y, z + dz);
                        scene.place(pos, BlockState::AIR);
                        scene.place(pos, BlockState(blocks::REDSTONE_WIRE));
                    }
                }
                scene.drives.push(Drive::Toggle {
                    pos: BlockPos::new(x, y, z + 7),
                    period: 12,
                });
            }
        }
        other => panic!("没有这个场景：{other}"),
    }
}

/// 一圈石墙围出 `w`×`d` 的内部，高 `h`。
fn fence(scene: &mut Scene, w: i32, d: i32, h: i32) {
    for dy in 0..h {
        for x in -1..=w {
            for z in -1..=d {
                if x == -1 || z == -1 || x == w || z == d {
                    scene.raw(BlockPos::new(x, FLOOR + dy, z), blocks::STONE);
                }
            }
        }
    }
}

/// 1×1 井的四面墙，高 `h`。
fn shaft(scene: &mut Scene, x: i32, z: i32, h: i32, block: u32) {
    for dy in 0..h {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            scene.raw(BlockPos::new(x + dx, FLOOR + dy, z + dz), block);
        }
    }
}

/// 第 `i` 个堆在 `side`×`side` 里的位置，铺开成网格，离墙 0.3 格。
fn pile_point(i: usize, n: usize, side: f64) -> Vec3 {
    let k = (n as f64).sqrt().ceil().max(1.0) as usize;
    let step = (side - 0.6) / k as f64;
    Vec3::new(
        0.3 + (i % k) as f64 * step,
        f64::from(FLOOR) + 0.1,
        0.3 + (i / k) as f64 * step,
    )
}

/// 进程用掉的 CPU 毫秒数（用户态加内核态）。
fn process_cpu_ms() -> f64 {
    // SAFETY: `rusage` 全零是合法值，`getrusage` 只写这个结构。
    // SAFETY: an all-zero `rusage` is valid; `getrusage` only writes it.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &raw mut usage);
        usage
    };
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1e3 + t.tv_usec as f64 / 1e3;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

#[test]
#[ignore = "基准，用 release 手动跑 / manual release benchmark"]
fn machine_scaling() {
    let names = std::env::var("MB_SCENE").unwrap_or_else(|_| "hopper_ring".into());
    let sizes = std::env::var("MB_N").unwrap_or_else(|_| "256,1024".into());
    let warmup = number_from_env("MB_WARMUP", 200);
    let ticks = number_from_env("MB_TICKS", 400).max(1);
    let digest = number_from_env("MB_DIGEST", 0) == 1;
    // 测试框架的 `test ... ` 不换行，先另起一行。
    // The harness leaves `test ... ` without a newline.
    println!();
    for name in names.split(',') {
        for n in sizes.split(',').map(|n| n.trim().parse().unwrap()) {
            let mut scene = Scene::new();
            build(&mut scene, name, n);
            for tick in 0..warmup {
                scene.step(tick);
                if digest {
                    scene.fingerprint();
                } else {
                    scene.client.discard_frames();
                }
            }
            if std::env::var_os("MB_READY").is_some() {
                eprintln!("machine ready pid={}", std::process::id());
            }
            scene.server.world.reset_phase_totals_unpaced();
            let mut times = Vec::with_capacity(ticks);
            let mut bytes = 0;
            let cpu = process_cpu_ms();
            let before = process_counters();
            let ((), alloc) = alloc_count::allocations(|| {
                for tick in warmup..warmup + ticks {
                    times.push(scene.step(tick));
                    if digest {
                        scene.fingerprint();
                    } else {
                        bytes += scene.client.pending_bytes();
                        scene.client.discard_frames();
                    }
                }
            });
            let after = process_counters();
            let cpu = (process_cpu_ms() - cpu) / ticks as f64;
            let per = |a: u64, b: u64| (b - a) as f64 / ticks as f64 / 1e6;
            let (ins, cyc) = before
                .zip(after)
                .map_or((0.0, 0.0), |(a, b)| (per(a.0, b.0), per(a.1, b.1)));
            times.sort_unstable();
            let mean = times.iter().sum::<u64>() as f64 / ticks as f64 / 1e6;
            let mut phases = scene.server.world.phase_totals_unpaced();
            phases.sort_by_key(|&(_, _, sum)| std::cmp::Reverse(sum));
            let phases: Vec<String> = phases
                .iter()
                .take(4)
                .map(|(name, _, sum)| format!("{name}={:.3}", *sum as f64 / 1e6 / ticks as f64))
                .collect();
            if digest {
                scene.fingerprint_blocks();
            }
            println!(
                "MB {name:12} n={n:5} ins/tick={ins:9.3}M cyc/tick={cyc:8.3}M cpu={cpu:7.3}ms \
                 mean={mean:7.3} p50={:7.3} p99={:7.3}ms alloc={:8.1} bytes={:7} entities={} \
                 {}{}",
                quantile_ms(&times, 0.5),
                quantile_ms(&times, 0.99),
                alloc as f64 / ticks as f64,
                bytes / ticks,
                scene.server.world_region().entities.len(),
                phases.join(" "),
                if digest {
                    format!(" digest={:016x}", scene.hash)
                } else {
                    String::new()
                },
            );
        }
    }
}

/// 只给下面两项测试用：有东西的槽位、漏斗冷却和客户端这一刻收到的包。空的容器条目会被
/// 定期清掉，清掉的时刻和有没有人看过它有关，所以只比有东西的格子。
///
/// The occupied slots, hopper cooldowns and frames of this tick. Empty container entries
/// are swept at a time that depends on who looked at them, so only occupied slots count.
fn machine_rows(scene: &mut Scene, hoppers: &[BlockPos]) -> Vec<String> {
    let mut rows: Vec<String> = scene
        .client
        .take_frames()
        .iter()
        .map(|frame| format!("{} {:?}", frame.id, frame.body))
        .collect();
    let region = scene.server.world_region();
    for (pos, entry) in &region.containers {
        for (slot, stack) in entry.slots.iter().enumerate() {
            if !stack.is_empty() {
                rows.push(format!("{pos:?} {slot} {} {}", stack.item, stack.count));
            }
        }
    }
    for &pos in hoppers {
        if let Some(hopper) = region.block_entities.get::<HopperEntity>(pos) {
            // 从没搬过东西的漏斗，冷却停在负数，官方每刻减一；只有正数影响搬运。
            // A hopper that never moved anything counts below zero; only a positive
            // cooldown matters.
            rows.push(format!(
                "{pos:?} cooldown {}",
                hopper.cooldown_time().max(0)
            ));
        }
    }
    rows.push(format!("random {}", region.random.source().seed()));
    rows
}

/// 休眠的机器和每刻都跑的机器逐刻一样，其间不断有人往箱子和漏斗里放东西、拿东西。
/// 读容器不叫醒旁边的漏斗，所以每一种真正的写都得自己通知。
///
/// Sleeping machines match machines that tick every tick while slots keep being edited from
/// outside. Reading a container wakes nobody, so every real write has to notify by itself.
#[test]
fn sleeping_machines_match_ticking_every_tick() {
    for (name, n) in [("hopper_full", 6), ("sorter", 64), ("furnace", 4)] {
        let mut scenes = [true, false].map(|sleep| {
            let mut scene = Scene::new();
            scene
                .server
                .region()
                .block_entities
                .set_sleep_enabled(sleep);
            build(&mut scene, name, n);
            scene
        });
        let mut hoppers = Vec::new();
        let mut cells = Vec::new();
        let chunks = &scenes[0].server.world_region().chunks;
        for x in -32..32 {
            for y in FLOOR..FLOOR + 8 {
                for z in -32..32 {
                    let pos = BlockPos::new(x, y, z);
                    match crate::container::kind_in(chunks, pos) {
                        Some(crate::container::ContainerKind::Hopper) => {
                            hoppers.push(pos);
                            cells.push((pos, 5));
                        }
                        Some(crate::container::ContainerKind::Chest) => cells.push((pos, 27)),
                        _ => {}
                    }
                }
            }
        }
        assert!(!hoppers.is_empty(), "{name}");
        let random = LegacyRandom::new(SEED + n as i64);
        for tick in 0..400 {
            if tick % 3 == 0 {
                let (pos, slots) = cells[random.next_int(cells.len() as i32) as usize];
                let slot = random.next_int(slots) as usize;
                let stack = match random.next_int(3) {
                    0 => ItemStack::empty(),
                    1 => ItemStack::new(MIXED[random.next_int(16) as usize], 1),
                    _ => ItemStack::new(items::STONE, 64),
                };
                for scene in &mut scenes {
                    let region = scene.server.region();
                    let kind = crate::container::kind_in(&region.chunks, pos).unwrap();
                    crate::container::entry_in(&mut region.containers, pos, kind).slots[slot] =
                        stack.clone();
                    region.touch(pos);
                }
            }
            let [asleep, awake] = &mut scenes;
            asleep.step(tick);
            awake.step(tick);
            assert_eq!(
                machine_rows(asleep, &hoppers),
                machine_rows(awake, &hoppers),
                "{name} 第 {tick} 刻"
            );
        }
    }
}

/// 一个漏斗每刻都看同一口满箱，不该叫醒也朝着那口箱子的闲置漏斗。
/// A hopper that looks into a full chest every tick must not wake an idle one facing it.
#[test]
fn reading_a_container_wakes_no_hopper() {
    let mut scene = Scene::new();
    let y = FLOOR;
    let stones = || vec![ItemStack::new(items::STONE, 64); 5];
    scene.chest(BlockPos::new(15, y, 8), full(items::STONE));
    scene.hopper(BlockPos::new(15, y + 1, 8), Direction::Down, stones());
    // 隔壁区块的这个漏斗装满了，嘴里还停着一件物品，所以一直醒着、每刻探测箱子。
    // Full and with an item resting in its mouth, this one stays awake in the next chunk
    // and probes the chest every tick.
    scene.hopper(BlockPos::new(16, y, 8), Direction::West, stones());
    for (dx, dy, dz) in [(1, 0, 0), (0, 0, 1), (0, 0, -1), (0, 1, 0)] {
        scene.raw(BlockPos::new(16 + dx, y + 1 + dy, 8 + dz), blocks::STONE);
    }
    BenchWorld::new(&mut scene.server.world).spawn_item(
        Vec3::new(16.5, f64::from(y) + 1.1, 8.5),
        ItemStack::new(items::APPLE, 1),
    );
    for tick in 0..60 {
        scene.step(tick);
    }
    let awake = scene.server.region().block_entities.awake_chunks();
    assert!(awake.contains(&ChunkPos::new(1, 0)), "{awake:?}");
    assert!(!awake.contains(&ChunkPos::new(0, 0)), "{awake:?}");
}
