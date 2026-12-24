//! 下界要塞十五种结构件的 `postProcess`（`NetherFortressPieces`）。
//!
//! 逐行照官方 26.3 翻译：大部分是 `generateBox` / `placeBlock` / `fillColumnDown`
//! 的序列；`BridgeEndFiller` 用自己的 `selfSeed` 造一个单线程随机源；
//! `MonsterThrone` 直接 `setBlock` 一个烈焰人刷怪笼；左右转角走廊放
//! `chests/nether_bridge` 箱子（`createChest` 取一次 `nextLong()` 当战利品种子）；
//! `CastleEntrance` 中间的岩浆由 `placeBlock` 排流体刻，区块加载后往下流成岩浆柱。
//!
//! `postProcess` of the fifteen nether fortress pieces (`NetherFortressPieces`),
//! translated line by line from vanilla 26.3: mostly `generateBox` / `placeBlock` /
//! `fillColumnDown` sequences. `BridgeEndFiller` builds a single-threaded random from
//! its `selfSeed`; `MonsterThrone` sets a blaze spawner directly; the turn corridors
//! place `chests/nether_bridge` chests (`createChest` draws one `nextLong()` for the
//! loot seed); `placeBlock` schedules the `CastleEntrance` lava, which flows down into a
//! lava pillar once the chunk is loaded.

use crate::random::WorldgenRandom;
use crate::structure::piece_place::{
    PieceCtx, PieceLevel, block, box_is_inside, fill_column_down, generate_box, is_block,
};
use crate::structure::pieces::{HDir, Piece, nether_fortress::Kind, stronghold_place::reorient};
use crate::structure::state_transform::with_props;

/// `BuiltInLootTables.NETHER_BRIDGE`。
const NETHER_BRIDGE_LOOT: &str = "minecraft:chests/nether_bridge";

/// 要塞结构件放置的公共状态。 Shared placement state of one fortress piece.
struct FortressPlace<'a> {
    ctx: PieceCtx,
    level: &'a mut dyn PieceLevel,
    chunk_bb: [i32; 6],
}

impl FortressPlace<'_> {
    /// `generateBox(level, chunkBB, x0, y0, z0, x1, y1, z1, edge, fill, false)`。
    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, state: u32) {
        generate_box(
            &self.ctx,
            self.level,
            &self.chunk_bb,
            [x0, y0, z0, x1, y1, z1],
            state,
            state,
            false,
        );
    }

    fn place(&mut self, state: u32, x: i32, y: i32, z: i32) {
        self.ctx
            .place_block(self.level, state, x, y, z, &self.chunk_bb);
    }

    /// `fillColumnDown(level, NETHER_BRICKS, x, y, z, chunkBB)`。
    fn column_down(&mut self, x: i32, y: i32, z: i32) {
        fill_column_down(&self.ctx, self.level, &self.chunk_bb, bricks(), x, y, z);
    }

    /// `StructurePiece.createChest(level, chunkBB, random, x, y, z, lootTable)`：在写区内
    /// 且那里还不是箱子时，`reorient` 定朝向、直接 `setBlock`，再给箱子方块实体写战利品表
    /// 和一次 `nextLong()` 的种子。
    ///
    /// `StructurePiece.createChest(...)`: inside the write area and not already a chest,
    /// pick the facing with `reorient`, `setBlock` directly and store the loot table plus
    /// one `nextLong()` seed in the chest block entity.
    fn create_chest(&mut self, random: &WorldgenRandom, x: i32, y: i32, z: i32) {
        let (wx, wy, wz) = self.ctx.world_pos(x, y, z);
        if !box_is_inside(&self.chunk_bb, wx, wy, wz)
            || is_block(self.level.get_block(wx, wy, wz), "minecraft:chest")
        {
            return;
        }
        let chest = reorient(self.level, wx, wy, wz, block("minecraft:chest"));
        self.level.set_block_direct(wx, wy, wz, chest);
        let seed = random.next_long();
        self.level.set_block_entity(
            wx,
            wy,
            wz,
            &mc_bamboo_nbt::Tag::Compound(vec![
                (
                    "LootTable".to_owned(),
                    mc_bamboo_nbt::Tag::String(NETHER_BRIDGE_LOOT.to_owned()),
                ),
                ("LootTableSeed".to_owned(), mc_bamboo_nbt::Tag::Long(seed)),
            ]),
        );
    }
}

fn bricks() -> u32 {
    block("minecraft:nether_bricks")
}

fn air() -> u32 {
    block("minecraft:air")
}

/// `NETHER_BRICK_FENCE` 把给出的连接方向设成 `true`。
///
/// `NETHER_BRICK_FENCE` with the given connections set to `true`.
fn fence(sides: &[&str]) -> u32 {
    let pairs: Vec<(&str, &str)> = sides.iter().map(|side| (*side, "true")).collect();
    with_props(block("minecraft:nether_brick_fence"), &pairs)
}

/// `NETHER_BRICK_STAIRS` 的 `FACING`。 `NETHER_BRICK_STAIRS` with its `FACING`.
fn stairs(facing: &str) -> u32 {
    with_props(
        block("minecraft:nether_brick_stairs"),
        &[("facing", facing)],
    )
}

/// 一个要塞结构件的 `postProcess`。`random` 是 `StructureStart.placeInChunk` 传下来的
/// 那一个；`piece.extras` 里读 `Seed`（尽头填充）和 `Chest`（转角走廊）。
///
/// `postProcess` of one fortress piece. `random` is the one handed down by
/// `StructureStart.placeInChunk`; `Seed` (end filler) and `Chest` (turn corridors) come
/// from `piece.extras`.
pub fn post_process(
    piece: &Piece,
    level: &mut dyn PieceLevel,
    chunk_bb: &[i32; 6],
    random: &WorldgenRandom,
) -> Result<(), String> {
    let kind = Kind::from_id(&piece.id)
        .ok_or_else(|| format!("unknown nether fortress piece {}", piece.id))?;
    let orientation = (piece.o >= 0).then(|| HDir::from_2d(piece.o));
    let mut p = FortressPlace {
        ctx: PieceCtx::new(piece.bb, orientation),
        level,
        chunk_bb: *chunk_bb,
    };
    let int = |key: &str| match piece.extras.get(key) {
        Some(crate::structure::pieces::Extra::Int(value)) => *value,
        Some(crate::structure::pieces::Extra::Byte(value)) => i32::from(*value),
        _ => 0,
    };
    match kind {
        Kind::BridgeStraight => bridge_straight(&mut p),
        Kind::BridgeEndFiller => bridge_end_filler(&mut p, int("Seed")),
        Kind::BridgeCrossing | Kind::Start => bridge_crossing(&mut p),
        Kind::RoomCrossing => room_crossing(&mut p),
        Kind::StairsRoom => stairs_room(&mut p),
        Kind::MonsterThrone => monster_throne(&mut p),
        Kind::CastleEntrance => castle_entrance(&mut p),
        Kind::CastleSmallCorridor => castle_small_corridor(&mut p),
        Kind::CastleSmallCorridorCrossing => castle_small_corridor_crossing(&mut p),
        Kind::CastleSmallCorridorRightTurn => castle_turn(&mut p, random, int("Chest") != 0, true),
        Kind::CastleSmallCorridorLeftTurn => castle_turn(&mut p, random, int("Chest") != 0, false),
        Kind::CastleCorridorStairs => castle_corridor_stairs(&mut p),
        Kind::CastleCorridorTBalcony => castle_corridor_t_balcony(&mut p),
        Kind::CastleStalkRoom => castle_stalk_room(&mut p),
    }
    Ok(())
}

/// `BridgeStraight.postProcess`。
fn bridge_straight(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 3, 0, 4, 4, 18, b);
    p.fill(1, 5, 0, 3, 7, 18, air());
    p.fill(0, 5, 0, 0, 5, 18, b);
    p.fill(4, 5, 0, 4, 5, 18, b);
    p.fill(0, 2, 0, 4, 2, 5, b);
    p.fill(0, 2, 13, 4, 2, 18, b);
    p.fill(0, 0, 0, 4, 1, 3, b);
    p.fill(0, 0, 15, 4, 1, 18, b);
    for x in 0..=4 {
        for z in 0..=2 {
            p.column_down(x, -1, z);
            p.column_down(x, -1, 18 - z);
        }
    }
    let east = fence(&["north", "south", "east"]);
    let west = fence(&["north", "south", "west"]);
    p.fill(0, 1, 1, 0, 4, 1, east);
    p.fill(0, 3, 4, 0, 4, 4, east);
    p.fill(0, 3, 14, 0, 4, 14, east);
    p.fill(0, 1, 17, 0, 4, 17, east);
    p.fill(4, 1, 1, 4, 4, 1, west);
    p.fill(4, 3, 4, 4, 4, 4, west);
    p.fill(4, 3, 14, 4, 4, 14, west);
    p.fill(4, 1, 17, 4, 4, 17, west);
}

/// `BridgeEndFiller.postProcess`：`RandomSource.createThreadLocalInstance(selfSeed)`
/// 是一个 `SingleThreadedRandomSource`，和 `LegacyRandomSource` 同一条 LCG。
///
/// `BridgeEndFiller.postProcess`: `RandomSource.createThreadLocalInstance(selfSeed)` is a
/// `SingleThreadedRandomSource`, the same LCG as `LegacyRandomSource`.
fn bridge_end_filler(p: &mut FortressPlace<'_>, self_seed: i32) {
    let random = crate::structure::pieces::legacy_random(i64::from(self_seed));
    let b = bricks();
    for x in 0..=4 {
        for y in 3..=4 {
            let z = random.next_int(8);
            p.fill(x, y, 0, x, y, z, b);
        }
    }
    let z = random.next_int(8);
    p.fill(0, 5, 0, 0, 5, z, b);
    let z = random.next_int(8);
    p.fill(4, 5, 0, 4, 5, z, b);
    for x in 0..=4 {
        let z = random.next_int(5);
        p.fill(x, 2, 0, x, 2, z, b);
    }
    for x in 0..=4 {
        for y in 0..=1 {
            let z = random.next_int(3);
            p.fill(x, y, 0, x, y, z, b);
        }
    }
}

/// `BridgeCrossing.postProcess`（起点 `StartPiece` 也走这里）。
///
/// `BridgeCrossing.postProcess` (also the `StartPiece`).
fn bridge_crossing(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(7, 3, 0, 11, 4, 18, b);
    p.fill(0, 3, 7, 18, 4, 11, b);
    p.fill(8, 5, 0, 10, 7, 18, air());
    p.fill(0, 5, 8, 18, 7, 10, air());
    p.fill(7, 5, 0, 7, 5, 7, b);
    p.fill(7, 5, 11, 7, 5, 18, b);
    p.fill(11, 5, 0, 11, 5, 7, b);
    p.fill(11, 5, 11, 11, 5, 18, b);
    p.fill(0, 5, 7, 7, 5, 7, b);
    p.fill(11, 5, 7, 18, 5, 7, b);
    p.fill(0, 5, 11, 7, 5, 11, b);
    p.fill(11, 5, 11, 18, 5, 11, b);
    p.fill(7, 2, 0, 11, 2, 5, b);
    p.fill(7, 2, 13, 11, 2, 18, b);
    p.fill(7, 0, 0, 11, 1, 3, b);
    p.fill(7, 0, 15, 11, 1, 18, b);
    for x in 7..=11 {
        for z in 0..=2 {
            p.column_down(x, -1, z);
            p.column_down(x, -1, 18 - z);
        }
    }
    p.fill(0, 2, 7, 5, 2, 11, b);
    p.fill(13, 2, 7, 18, 2, 11, b);
    p.fill(0, 0, 7, 3, 1, 11, b);
    p.fill(15, 0, 7, 18, 1, 11, b);
    for x in 0..=2 {
        for z in 7..=11 {
            p.column_down(x, -1, z);
            p.column_down(18 - x, -1, z);
        }
    }
}

/// `RoomCrossing.postProcess`。
fn room_crossing(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 0, 0, 6, 1, 6, b);
    p.fill(0, 2, 0, 6, 7, 6, air());
    p.fill(0, 2, 0, 1, 6, 0, b);
    p.fill(0, 2, 6, 1, 6, 6, b);
    p.fill(5, 2, 0, 6, 6, 0, b);
    p.fill(5, 2, 6, 6, 6, 6, b);
    p.fill(0, 2, 0, 0, 6, 1, b);
    p.fill(0, 2, 5, 0, 6, 6, b);
    p.fill(6, 2, 0, 6, 6, 1, b);
    p.fill(6, 2, 5, 6, 6, 6, b);
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    p.fill(2, 6, 0, 4, 6, 0, b);
    p.fill(2, 5, 0, 4, 5, 0, we);
    p.fill(2, 6, 6, 4, 6, 6, b);
    p.fill(2, 5, 6, 4, 5, 6, we);
    p.fill(0, 6, 2, 0, 6, 4, b);
    p.fill(0, 5, 2, 0, 5, 4, ns);
    p.fill(6, 6, 2, 6, 6, 4, b);
    p.fill(6, 5, 2, 6, 5, 4, ns);
    for x in 0..=6 {
        for z in 0..=6 {
            p.column_down(x, -1, z);
        }
    }
}

/// `StairsRoom.postProcess`。
fn stairs_room(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 0, 0, 6, 1, 6, b);
    p.fill(0, 2, 0, 6, 10, 6, air());
    p.fill(0, 2, 0, 1, 8, 0, b);
    p.fill(5, 2, 0, 6, 8, 0, b);
    p.fill(0, 2, 1, 0, 8, 6, b);
    p.fill(6, 2, 1, 6, 8, 6, b);
    p.fill(1, 2, 6, 5, 8, 6, b);
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    p.fill(0, 3, 2, 0, 5, 4, ns);
    p.fill(6, 3, 2, 6, 5, 2, ns);
    p.fill(6, 3, 4, 6, 5, 4, ns);
    p.place(b, 5, 2, 5);
    p.fill(4, 2, 5, 4, 3, 5, b);
    p.fill(3, 2, 5, 3, 4, 5, b);
    p.fill(2, 2, 5, 2, 5, 5, b);
    p.fill(1, 2, 5, 1, 6, 5, b);
    p.fill(1, 7, 1, 5, 7, 4, b);
    p.fill(6, 8, 2, 6, 8, 4, air());
    p.fill(2, 6, 0, 4, 8, 0, b);
    p.fill(2, 5, 0, 4, 5, 0, we);
    for x in 0..=6 {
        for z in 0..=6 {
            p.column_down(x, -1, z);
        }
    }
}

/// `MonsterThrone.postProcess`：中间的烈焰人刷怪笼是直接 `setBlock(..., 2)`。
///
/// `MonsterThrone.postProcess`: the blaze spawner is a direct `setBlock(..., 2)`.
fn monster_throne(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 2, 0, 6, 7, 7, air());
    p.fill(1, 0, 0, 5, 1, 7, b);
    p.fill(1, 2, 1, 5, 2, 7, b);
    p.fill(1, 3, 2, 5, 3, 7, b);
    p.fill(1, 4, 3, 5, 4, 7, b);
    p.fill(1, 2, 0, 1, 4, 2, b);
    p.fill(5, 2, 0, 5, 4, 2, b);
    p.fill(1, 5, 2, 1, 5, 3, b);
    p.fill(5, 5, 2, 5, 5, 3, b);
    p.fill(0, 5, 3, 0, 5, 8, b);
    p.fill(6, 5, 3, 6, 5, 8, b);
    p.fill(1, 5, 8, 5, 5, 8, b);
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    p.place(fence(&["west"]), 1, 6, 3);
    p.place(fence(&["east"]), 5, 6, 3);
    p.place(fence(&["east", "north"]), 0, 6, 3);
    p.place(fence(&["west", "north"]), 6, 6, 3);
    p.fill(0, 6, 4, 0, 6, 7, ns);
    p.fill(6, 6, 4, 6, 6, 7, ns);
    p.place(fence(&["east", "south"]), 0, 6, 8);
    p.place(fence(&["west", "south"]), 6, 6, 8);
    p.fill(1, 6, 8, 5, 6, 8, we);
    p.place(fence(&["east"]), 1, 7, 8);
    p.fill(2, 7, 8, 4, 7, 8, we);
    p.place(fence(&["west"]), 5, 7, 8);
    p.place(fence(&["east"]), 2, 8, 8);
    p.place(we, 3, 8, 8);
    p.place(fence(&["west"]), 4, 8, 8);
    // `hasPlacedSpawner` 只在刷怪笼所在区块那一次放置里变真，每个区块独立放置时
    // 等价于恒为假。 `hasPlacedSpawner` only flips during the placement that owns the
    // spawner, so independent per-chunk placement sees it as false.
    let (wx, wy, wz) = p.ctx.world_pos(3, 5, 5);
    if box_is_inside(&p.chunk_bb, wx, wy, wz) {
        p.level
            .set_block_direct(wx, wy, wz, block("minecraft:spawner"));
        p.level.set_block_entity(
            wx,
            wy,
            wz,
            &crate::structure::piece_place::spawner_nbt("minecraft:blaze"),
        );
    }
    for x in 0..=6 {
        for z in 0..=6 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleEntrance` 与 `CastleStalkRoom` 共用的外墙、栏杆和屋檐。
///
/// The outer walls, railings and eaves shared by `CastleEntrance` and `CastleStalkRoom`.
fn castle_shell(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 3, 0, 12, 4, 12, b);
    p.fill(0, 5, 0, 12, 13, 12, air());
    p.fill(0, 5, 0, 1, 12, 12, b);
    p.fill(11, 5, 0, 12, 12, 12, b);
    p.fill(2, 5, 11, 4, 12, 12, b);
    p.fill(8, 5, 11, 10, 12, 12, b);
    p.fill(5, 9, 11, 7, 12, 12, b);
    p.fill(2, 5, 0, 4, 12, 1, b);
    p.fill(8, 5, 0, 10, 12, 1, b);
    p.fill(5, 9, 0, 7, 12, 1, b);
    p.fill(2, 11, 2, 10, 12, 10, b);
}

/// 屋顶一圈栏杆（`i = 1, 3, ..., 11`）。 The rooftop railing loop.
fn castle_roof(p: &mut FortressPlace<'_>, we: u32, ns: u32) {
    let b = bricks();
    let mut i = 1;
    while i <= 11 {
        p.fill(i, 10, 0, i, 11, 0, we);
        p.fill(i, 10, 12, i, 11, 12, we);
        p.fill(0, 10, i, 0, 11, i, ns);
        p.fill(12, 10, i, 12, 11, i, ns);
        p.place(b, i, 13, 0);
        p.place(b, i, 13, 12);
        p.place(b, 0, 13, i);
        p.place(b, 12, 13, i);
        if i != 11 {
            p.place(we, i + 1, 13, 0);
            p.place(we, i + 1, 13, 12);
            p.place(ns, 0, 13, i + 1);
            p.place(ns, 12, 13, i + 1);
        }
        i += 2;
    }
    p.place(fence(&["north", "east"]), 0, 13, 0);
    p.place(fence(&["south", "east"]), 0, 13, 12);
    p.place(fence(&["south", "west"]), 12, 13, 12);
    p.place(fence(&["north", "west"]), 12, 13, 0);
}

/// 城堡大房间的十字地基和下垂支柱。 The cross foundation and pillars of a big room.
fn castle_foundation(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(4, 2, 0, 8, 2, 12, b);
    p.fill(0, 2, 4, 12, 2, 8, b);
    p.fill(4, 0, 0, 8, 1, 3, b);
    p.fill(4, 0, 9, 8, 1, 12, b);
    p.fill(0, 0, 4, 3, 1, 8, b);
    p.fill(9, 0, 4, 12, 1, 8, b);
    for x in 4..=8 {
        for z in 0..=2 {
            p.column_down(x, -1, z);
            p.column_down(x, -1, 12 - z);
        }
    }
    for x in 0..=2 {
        for z in 4..=8 {
            p.column_down(x, -1, z);
            p.column_down(12 - x, -1, z);
        }
    }
}

/// `CastleEntrance.postProcess`。
fn castle_entrance(p: &mut FortressPlace<'_>) {
    castle_shell(p);
    p.fill(5, 8, 0, 7, 8, 0, block("minecraft:nether_brick_fence"));
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    castle_roof(p, we, ns);
    let mut z = 3;
    while z <= 9 {
        let west = with_props(ns, &[("west", "true")]);
        p.fill(1, 7, z, 1, 8, z, west);
        let east = with_props(ns, &[("east", "true")]);
        p.fill(11, 7, z, 11, 8, z, east);
        z += 2;
    }
    castle_foundation(p);
    let b = bricks();
    p.fill(5, 5, 5, 7, 5, 7, b);
    p.fill(6, 1, 6, 6, 4, 6, air());
    p.place(b, 6, 0, 6);
    // 官方在 `placeBlock` 之后又排一次 LAVA 刻，和 `placeBlock` 自己排的那条重复，不另记。
    // Vanilla schedules another lava tick after `placeBlock`, a duplicate of the one
    // `placeBlock` itself schedules, so nothing more is recorded.
    p.place(block("minecraft:lava"), 6, 5, 6);
}

/// `CastleSmallCorridorPiece.postProcess`。
fn castle_small_corridor(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 0, 0, 4, 1, 4, b);
    p.fill(0, 2, 0, 4, 5, 4, air());
    let ns = fence(&["north", "south"]);
    p.fill(0, 2, 0, 0, 5, 4, b);
    p.fill(4, 2, 0, 4, 5, 4, b);
    p.fill(0, 3, 1, 0, 4, 1, ns);
    p.fill(0, 3, 3, 0, 4, 3, ns);
    p.fill(4, 3, 1, 4, 4, 1, ns);
    p.fill(4, 3, 3, 4, 4, 3, ns);
    p.fill(0, 6, 0, 4, 6, 4, b);
    for x in 0..=4 {
        for z in 0..=4 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleSmallCorridorCrossingPiece.postProcess`。
fn castle_small_corridor_crossing(p: &mut FortressPlace<'_>) {
    let b = bricks();
    p.fill(0, 0, 0, 4, 1, 4, b);
    p.fill(0, 2, 0, 4, 5, 4, air());
    p.fill(0, 2, 0, 0, 5, 0, b);
    p.fill(4, 2, 0, 4, 5, 0, b);
    p.fill(0, 2, 4, 0, 5, 4, b);
    p.fill(4, 2, 4, 4, 5, 4, b);
    p.fill(0, 6, 0, 4, 6, 4, b);
    for x in 0..=4 {
        for z in 0..=4 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleSmallCorridorRightTurnPiece` / `CastleSmallCorridorLeftTurnPiece.postProcess`。
fn castle_turn(p: &mut FortressPlace<'_>, random: &WorldgenRandom, chest: bool, right: bool) {
    let b = bricks();
    p.fill(0, 0, 0, 4, 1, 4, b);
    p.fill(0, 2, 0, 4, 5, 4, air());
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    if right {
        p.fill(0, 2, 0, 0, 5, 4, b);
        p.fill(0, 3, 1, 0, 4, 1, ns);
        p.fill(0, 3, 3, 0, 4, 3, ns);
        p.fill(4, 2, 0, 4, 5, 0, b);
        p.fill(1, 2, 4, 4, 5, 4, b);
    } else {
        p.fill(4, 2, 0, 4, 5, 4, b);
        p.fill(4, 3, 1, 4, 4, 1, ns);
        p.fill(4, 3, 3, 4, 4, 3, ns);
        p.fill(0, 2, 0, 0, 5, 0, b);
        p.fill(0, 2, 4, 3, 5, 4, b);
    }
    p.fill(1, 3, 4, 1, 4, 4, we);
    p.fill(3, 3, 4, 3, 4, 4, we);
    let chest_x = if right { 1 } else { 3 };
    if chest {
        let (wx, wy, wz) = p.ctx.world_pos(chest_x, 2, 3);
        if box_is_inside(&p.chunk_bb, wx, wy, wz) {
            p.create_chest(random, chest_x, 2, 3);
        }
    }
    p.fill(0, 6, 0, 4, 6, 4, b);
    for x in 0..=4 {
        for z in 0..=4 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleCorridorStairsPiece.postProcess`。
fn castle_corridor_stairs(p: &mut FortressPlace<'_>) {
    let b = bricks();
    let south = stairs("south");
    let ns = fence(&["north", "south"]);
    for step in 0..=9 {
        let floor = 1.max(7 - step);
        let ceiling = (floor + 5).max(14 - step).min(13);
        let z = step;
        p.fill(0, 0, z, 4, floor, z, b);
        p.fill(1, floor + 1, z, 3, ceiling - 1, z, air());
        if step <= 6 {
            p.place(south, 1, floor + 1, z);
            p.place(south, 2, floor + 1, z);
            p.place(south, 3, floor + 1, z);
        }
        p.fill(0, ceiling, z, 4, ceiling, z, b);
        p.fill(0, floor + 1, z, 0, ceiling - 1, z, b);
        p.fill(4, floor + 1, z, 4, ceiling - 1, z, b);
        if step & 1 == 0 {
            p.fill(0, floor + 2, z, 0, floor + 3, z, ns);
            p.fill(4, floor + 2, z, 4, floor + 3, z, ns);
        }
        for x in 0..=4 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleCorridorTBalconyPiece.postProcess`。
fn castle_corridor_t_balcony(p: &mut FortressPlace<'_>) {
    let b = bricks();
    let ns = fence(&["north", "south"]);
    let we = fence(&["west", "east"]);
    p.fill(0, 0, 0, 8, 1, 8, b);
    p.fill(0, 2, 0, 8, 5, 8, air());
    p.fill(0, 6, 0, 8, 6, 5, b);
    p.fill(0, 2, 0, 2, 5, 0, b);
    p.fill(6, 2, 0, 8, 5, 0, b);
    p.fill(1, 3, 0, 1, 4, 0, we);
    p.fill(7, 3, 0, 7, 4, 0, we);
    p.fill(0, 2, 4, 8, 2, 8, b);
    p.fill(1, 1, 4, 2, 2, 4, air());
    p.fill(6, 1, 4, 7, 2, 4, air());
    p.fill(1, 3, 8, 7, 3, 8, we);
    p.place(fence(&["east", "south"]), 0, 3, 8);
    p.place(fence(&["west", "south"]), 8, 3, 8);
    p.fill(0, 3, 6, 0, 3, 7, ns);
    p.fill(8, 3, 6, 8, 3, 7, ns);
    p.fill(0, 3, 4, 0, 5, 5, b);
    p.fill(8, 3, 4, 8, 5, 5, b);
    p.fill(1, 3, 5, 2, 5, 5, b);
    p.fill(6, 3, 5, 7, 5, 5, b);
    p.fill(1, 4, 5, 1, 5, 5, we);
    p.fill(7, 4, 5, 7, 5, 5, we);
    for z in 0..=5 {
        for x in 0..=8 {
            p.column_down(x, -1, z);
        }
    }
}

/// `CastleStalkRoom.postProcess`。
fn castle_stalk_room(p: &mut FortressPlace<'_>) {
    castle_shell(p);
    let we = fence(&["west", "east"]);
    let ns = fence(&["north", "south"]);
    let ns_west = with_props(ns, &[("west", "true")]);
    let ns_east = with_props(ns, &[("east", "true")]);
    castle_roof(p, we, ns);
    let mut z = 3;
    while z <= 9 {
        p.fill(1, 7, z, 1, 8, z, ns_west);
        p.fill(11, 7, z, 11, 8, z, ns_east);
        z += 2;
    }
    let b = bricks();
    let north = stairs("north");
    for i in 0..=6 {
        let z = i + 4;
        for x in 5..=7 {
            p.place(north, x, 5 + i, z);
        }
        if (5..=8).contains(&z) {
            p.fill(5, 5, z, 7, i + 4, z, b);
        } else if (9..=10).contains(&z) {
            p.fill(5, 8, z, 7, i + 4, z, b);
        }
        if i >= 1 {
            p.fill(5, 6 + i, z, 7, 9 + i, z, air());
        }
    }
    for x in 5..=7 {
        p.place(north, x, 12, 11);
    }
    p.fill(5, 6, 7, 5, 7, 7, ns_east);
    p.fill(7, 6, 7, 7, 7, 7, ns_west);
    p.fill(5, 13, 12, 7, 13, 12, air());
    p.fill(2, 5, 2, 3, 5, 3, b);
    p.fill(2, 5, 9, 3, 5, 10, b);
    p.fill(2, 5, 4, 2, 5, 8, b);
    p.fill(9, 5, 2, 10, 5, 3, b);
    p.fill(9, 5, 9, 10, 5, 10, b);
    p.fill(10, 5, 4, 10, 5, 8, b);
    let east = with_props(north, &[("facing", "east")]);
    let west = with_props(north, &[("facing", "west")]);
    p.place(west, 4, 5, 2);
    p.place(west, 4, 5, 3);
    p.place(west, 4, 5, 9);
    p.place(west, 4, 5, 10);
    p.place(east, 8, 5, 2);
    p.place(east, 8, 5, 3);
    p.place(east, 8, 5, 9);
    p.place(east, 8, 5, 10);
    let soul_sand = block("minecraft:soul_sand");
    let wart = block("minecraft:nether_wart");
    p.fill(3, 4, 4, 4, 4, 8, soul_sand);
    p.fill(8, 4, 4, 9, 4, 8, soul_sand);
    p.fill(3, 5, 4, 4, 5, 8, wart);
    p.fill(8, 5, 4, 9, 5, 8, wart);
    castle_foundation(p);
}
