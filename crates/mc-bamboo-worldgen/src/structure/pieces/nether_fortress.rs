//! `NetherFortressStructure` / `NetherFortressPieces` 的结构件布局（下界要塞）。
//!
//! 照官方 26.3 移植：`StartPiece`（一个朝向随机的 `BridgeCrossing`）、桥 / 城堡两张
//! 加权表（`PieceWeight` 的 `placeCount`、`allowInRow`、`previousPiece`）、
//! `generatePiece` 的五次加权尝试和 `BridgeEndFiller` 兜底、`generateAndAddPiece`
//! 的 112 格距离门、`pendingChildren` 的随机出队，以及各子类 `createPiece` /
//! 构造期随机 / `addChildren`。最后 `moveInsideHeights(random, 48, 70)`。
//! 不含 `postProcess`（见 [`super::nether_fortress_place`]）。
//!
//! Layout of `NetherFortressStructure` / `NetherFortressPieces`: the start piece (a
//! randomly oriented `BridgeCrossing`), the bridge and castle weight tables
//! (`placeCount`, `allowInRow`, `previousPiece`), `generatePiece`'s five weighted
//! attempts with the `BridgeEndFiller` fallback, the 112-block distance gate of
//! `generateAndAddPiece`, the random `pendingChildren` worklist and every subclass's
//! `createPiece` / constructor randomness / `addChildren`, followed by
//! `moveInsideHeights(random, 48, 70)`. No `postProcess`.

use crate::random::WorldgenRandom;

use super::{
    Box, Builder, HDir, Piece, block_at, intersects, make_random,
    stronghold::{make_box, orient_box},
};

/// `moveInsideHeights` 的上下界（`NetherFortressStructure.generatePieces`）。
///
/// The `moveInsideHeights` bounds from `NetherFortressStructure.generatePieces`.
const LOW_Y: i32 = 48;
const HIGH_Y: i32 = 70;
/// `generateAndAddPiece` 的距离门。 The distance gate of `generateAndAddPiece`.
const MAX_DISTANCE: i32 = 112;
/// `generatePiece` 里 `depth <= 30` 才按加权表选。
/// `generatePiece` only consults the weights while `depth <= 30`.
const MAX_DEPTH: i32 = 30;

/// 结构件类型。 Piece kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    BridgeStraight,
    BridgeEndFiller,
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone,
    CastleEntrance,
    CastleSmallCorridor,
    CastleSmallCorridorCrossing,
    CastleSmallCorridorRightTurn,
    CastleSmallCorridorLeftTurn,
    CastleCorridorStairs,
    CastleCorridorTBalcony,
    CastleStalkRoom,
    Start,
}

impl Kind {
    /// `BuiltInRegistries.STRUCTURE_PIECE` 的注册名（`StructurePieceType` 短名小写）。
    ///
    /// The `BuiltInRegistries.STRUCTURE_PIECE` key (the lower-cased short name).
    pub fn id(self) -> &'static str {
        match self {
            Self::BridgeStraight => "minecraft:nebs",
            Self::BridgeEndFiller => "minecraft:nebef",
            Self::BridgeCrossing => "minecraft:nebcr",
            Self::RoomCrossing => "minecraft:nerc",
            Self::StairsRoom => "minecraft:nesr",
            Self::MonsterThrone => "minecraft:nemt",
            Self::CastleEntrance => "minecraft:nece",
            Self::CastleSmallCorridor => "minecraft:nesc",
            Self::CastleSmallCorridorCrossing => "minecraft:nescsc",
            Self::CastleSmallCorridorRightTurn => "minecraft:nescrt",
            Self::CastleSmallCorridorLeftTurn => "minecraft:nesclt",
            Self::CastleCorridorStairs => "minecraft:neccs",
            Self::CastleCorridorTBalcony => "minecraft:nectb",
            Self::CastleStalkRoom => "minecraft:necsr",
            Self::Start => "minecraft:nestart",
        }
    }

    /// 注册名反查。 Reverse lookup of the registry key.
    pub fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "minecraft:nebs" => Self::BridgeStraight,
            "minecraft:nebef" => Self::BridgeEndFiller,
            "minecraft:nebcr" => Self::BridgeCrossing,
            "minecraft:nerc" => Self::RoomCrossing,
            "minecraft:nesr" => Self::StairsRoom,
            "minecraft:nemt" => Self::MonsterThrone,
            "minecraft:nece" => Self::CastleEntrance,
            "minecraft:nesc" => Self::CastleSmallCorridor,
            "minecraft:nescsc" => Self::CastleSmallCorridorCrossing,
            "minecraft:nescrt" => Self::CastleSmallCorridorRightTurn,
            "minecraft:nesclt" => Self::CastleSmallCorridorLeftTurn,
            "minecraft:neccs" => Self::CastleCorridorStairs,
            "minecraft:nectb" => Self::CastleCorridorTBalcony,
            "minecraft:necsr" => Self::CastleStalkRoom,
            "minecraft:nestart" => Self::Start,
            _ => return None,
        })
    }
}

/// `PieceWeight`：(类型, 权重, 上限, allowInRow)。
///
/// `PieceWeight`: (kind, weight, max count, allowInRow).
#[derive(Debug, Clone, Copy)]
struct Weight {
    kind: Kind,
    weight: i32,
    max: i32,
    allow_in_row: bool,
    place_count: i32,
}

impl Weight {
    const fn new(kind: Kind, weight: i32, max: i32, allow_in_row: bool) -> Self {
        Self {
            kind,
            weight,
            max,
            allow_in_row,
            place_count: 0,
        }
    }

    /// `doPlace(depth)` 和 `isValid()` 在要塞里是同一个判定。
    ///
    /// `doPlace(depth)` and `isValid()` are the same test for the fortress.
    fn is_valid(&self) -> bool {
        self.max == 0 || self.place_count < self.max
    }
}

/// `BRIDGE_PIECE_WEIGHTS`。
const BRIDGE_WEIGHTS: [Weight; 6] = [
    Weight::new(Kind::BridgeStraight, 30, 0, true),
    Weight::new(Kind::BridgeCrossing, 10, 4, false),
    Weight::new(Kind::RoomCrossing, 10, 4, false),
    Weight::new(Kind::StairsRoom, 10, 3, false),
    Weight::new(Kind::MonsterThrone, 5, 2, false),
    Weight::new(Kind::CastleEntrance, 5, 1, false),
];

/// `CASTLE_PIECE_WEIGHTS`。
const CASTLE_WEIGHTS: [Weight; 7] = [
    Weight::new(Kind::CastleSmallCorridor, 25, 0, true),
    Weight::new(Kind::CastleSmallCorridorCrossing, 15, 5, false),
    Weight::new(Kind::CastleSmallCorridorRightTurn, 5, 10, false),
    Weight::new(Kind::CastleSmallCorridorLeftTurn, 5, 10, false),
    Weight::new(Kind::CastleCorridorStairs, 10, 3, true),
    Weight::new(Kind::CastleCorridorTBalcony, 7, 2, false),
    Weight::new(Kind::CastleStalkRoom, 5, 2, false),
];

/// 一个结构件的布局数据。 Layout data of one piece.
#[derive(Debug, Clone)]
struct FortressPiece {
    kind: Kind,
    bb: Box,
    gd: i32,
    dir: HDir,
    /// 左右转角走廊的 `isNeedingChest`。 `isNeedingChest` of the turn corridors.
    chest: bool,
    /// `BridgeEndFiller.selfSeed`。
    seed: i32,
}

impl FortressPiece {
    fn new(kind: Kind, bb: Box, gd: i32, dir: HDir) -> Self {
        Self {
            kind,
            bb,
            gd,
            dir,
            chest: false,
            seed: 0,
        }
    }

    /// 对拍 / 存档用的 `Piece`：`addAdditionalSaveData` 只有三种子类写字段。
    ///
    /// The oracle / save `Piece`: only three subclasses write extra fields.
    fn to_piece(&self) -> Piece {
        let mut piece = Piece::oriented(self.kind.id(), self.bb, self.gd, self.dir);
        match self.kind {
            Kind::BridgeEndFiller => piece.put_int("Seed", self.seed),
            Kind::MonsterThrone => piece.put_bool("Mob", false),
            Kind::CastleSmallCorridorRightTurn | Kind::CastleSmallCorridorLeftTurn => {
                piece.put_bool("Chest", self.chest);
            }
            _ => {}
        }
        piece
    }
}

/// `isOkBox(box)` = `box.minY() > 10`。
fn is_ok_box(b: &Box) -> bool {
    b[1] > 10
}

/// 一次布局的可变状态（`StartPiece` 的四个字段 + `StructurePiecesBuilder`）。
///
/// The mutable layout state: the `StartPiece` fields plus the pieces builder.
struct Layout {
    pieces: Vec<FortressPiece>,
    /// `availableBridgePieces` / `availableCastlePieces`：仍可选的条目。
    bridge: Vec<Weight>,
    castle: Vec<Weight>,
    /// `previousPiece`：上一次成功放置的条目（按类型识别，两张表的类型不重叠）。
    previous: Option<Kind>,
    /// `pendingChildren`：结构件下标。
    pending: Vec<usize>,
    start_min_x: i32,
    start_min_z: i32,
}

impl Layout {
    fn collides(&self, b: &Box) -> bool {
        self.pieces.iter().any(|piece| intersects(&piece.bb, b))
    }

    /// `findAndCreateBridgePieceFactory` 加上各子类的 `createPiece`：算盒子、查碰撞、
    /// 构造（构造期随机只在盒子可用时取）。
    ///
    /// `findAndCreateBridgePieceFactory` plus each subclass's `createPiece`: compute the
    /// box, check collisions and construct (constructor randomness only on success).
    fn create_piece(
        &self,
        kind: Kind,
        random: &WorldgenRandom,
        foot: (i32, i32, i32),
        dir: HDir,
        gd: i32,
    ) -> Option<FortressPiece> {
        let bb = match kind {
            Kind::BridgeStraight => orient_box(foot, (-1, -3, 0), (5, 10, 19), dir),
            Kind::BridgeEndFiller => orient_box(foot, (-1, -3, 0), (5, 10, 8), dir),
            Kind::BridgeCrossing => orient_box(foot, (-8, -3, 0), (19, 10, 19), dir),
            Kind::RoomCrossing => orient_box(foot, (-2, 0, 0), (7, 9, 7), dir),
            Kind::StairsRoom => orient_box(foot, (-2, 0, 0), (7, 11, 7), dir),
            Kind::MonsterThrone => orient_box(foot, (-2, 0, 0), (7, 8, 9), dir),
            Kind::CastleEntrance | Kind::CastleStalkRoom => {
                orient_box(foot, (-5, -3, 0), (13, 14, 13), dir)
            }
            Kind::CastleSmallCorridor
            | Kind::CastleSmallCorridorCrossing
            | Kind::CastleSmallCorridorRightTurn
            | Kind::CastleSmallCorridorLeftTurn => orient_box(foot, (-1, 0, 0), (5, 7, 5), dir),
            Kind::CastleCorridorStairs => orient_box(foot, (-1, -7, 0), (5, 14, 10), dir),
            Kind::CastleCorridorTBalcony => orient_box(foot, (-3, 0, 0), (9, 7, 9), dir),
            Kind::Start => return None,
        };
        if !is_ok_box(&bb) || self.collides(&bb) {
            return None;
        }
        let mut piece = FortressPiece::new(kind, bb, gd, dir);
        match kind {
            Kind::BridgeEndFiller => piece.seed = random.next_int_unbounded(),
            Kind::CastleSmallCorridorRightTurn | Kind::CastleSmallCorridorLeftTurn => {
                piece.chest = random.next_int(3) == 0;
            }
            _ => {}
        }
        Some(piece)
    }

    /// `NetherBridgePiece.generatePiece`：最多五次加权尝试，失败则 `BridgeEndFiller`。
    ///
    /// `NetherBridgePiece.generatePiece`: up to five weighted attempts, then a
    /// `BridgeEndFiller`.
    fn generate_piece(
        &mut self,
        castle: bool,
        random: &WorldgenRandom,
        foot: (i32, i32, i32),
        dir: HDir,
        depth: i32,
    ) -> Option<FortressPiece> {
        let list = if castle { &self.castle } else { &self.bridge };
        // `updatePieceWeight`：总权重 + 是否还有「有上限且未满」的条目。
        let mut has_any = false;
        let mut total = 0;
        for entry in list {
            if entry.max > 0 && entry.place_count < entry.max {
                has_any = true;
            }
            total += entry.weight;
        }
        let total = if has_any { total } else { -1 };
        let mut attempts = 0;
        if total > 0 && depth <= MAX_DEPTH {
            while attempts < 5 {
                attempts += 1;
                let mut weight = random.next_int(total);
                let len = if castle {
                    self.castle.len()
                } else {
                    self.bridge.len()
                };
                for index in 0..len {
                    let entry = if castle {
                        self.castle[index]
                    } else {
                        self.bridge[index]
                    };
                    weight -= entry.weight;
                    if weight >= 0 {
                        continue;
                    }
                    if !entry.is_valid()
                        || (self.previous == Some(entry.kind) && !entry.allow_in_row)
                    {
                        break;
                    }
                    let Some(piece) = self.create_piece(entry.kind, random, foot, dir, depth)
                    else {
                        continue;
                    };
                    let list = if castle {
                        &mut self.castle
                    } else {
                        &mut self.bridge
                    };
                    list[index].place_count += 1;
                    self.previous = Some(entry.kind);
                    if !list[index].is_valid() {
                        list.remove(index);
                    }
                    return Some(piece);
                }
            }
        }
        self.create_piece(Kind::BridgeEndFiller, random, foot, dir, depth)
    }

    /// `NetherBridgePiece.generateAndAddPiece`。
    fn generate_and_add_piece(
        &mut self,
        random: &WorldgenRandom,
        foot: (i32, i32, i32),
        dir: HDir,
        depth: i32,
        castle: bool,
    ) {
        if (foot.0 - self.start_min_x).abs() > MAX_DISTANCE
            || (foot.2 - self.start_min_z).abs() > MAX_DISTANCE
        {
            // 官方在这里 `return BridgeEndFiller.createPiece(...)`，**不**加进 builder：
            // 只有构造期的 `nextInt()` 留下痕迹。
            // Vanilla returns `BridgeEndFiller.createPiece(...)` here **without** adding
            // it; only the constructor's `nextInt()` leaves a trace.
            let _ = self.create_piece(Kind::BridgeEndFiller, random, foot, dir, depth);
            return;
        }
        if let Some(piece) = self.generate_piece(castle, random, foot, dir, depth + 1) {
            self.pieces.push(piece);
            self.pending.push(self.pieces.len() - 1);
        }
    }

    /// `generateChildForward(start, builder, random, xOff, yOff, castle)`。
    fn child_forward(
        &mut self,
        parent: usize,
        random: &WorldgenRandom,
        x_off: i32,
        y_off: i32,
        castle: bool,
    ) {
        let FortressPiece { bb, dir, gd, .. } = self.pieces[parent].clone();
        let (foot, out) = match dir {
            HDir::North => ((bb[0] + x_off, bb[1] + y_off, bb[2] - 1), dir),
            HDir::South => ((bb[0] + x_off, bb[1] + y_off, bb[5] + 1), dir),
            HDir::West => ((bb[0] - 1, bb[1] + y_off, bb[2] + x_off), dir),
            HDir::East => ((bb[3] + 1, bb[1] + y_off, bb[2] + x_off), dir),
        };
        self.generate_and_add_piece(random, foot, out, gd, castle);
    }

    /// `generateChildLeft(start, builder, random, yOff, zOff, castle)`。
    fn child_left(
        &mut self,
        parent: usize,
        random: &WorldgenRandom,
        y_off: i32,
        z_off: i32,
        castle: bool,
    ) {
        let FortressPiece { bb, dir, gd, .. } = self.pieces[parent].clone();
        let (foot, out) = match dir {
            HDir::North | HDir::South => ((bb[0] - 1, bb[1] + y_off, bb[2] + z_off), HDir::West),
            HDir::West | HDir::East => ((bb[0] + z_off, bb[1] + y_off, bb[2] - 1), HDir::North),
        };
        self.generate_and_add_piece(random, foot, out, gd, castle);
    }

    /// `generateChildRight(start, builder, random, yOff, zOff, castle)`。
    fn child_right(
        &mut self,
        parent: usize,
        random: &WorldgenRandom,
        y_off: i32,
        z_off: i32,
        castle: bool,
    ) {
        let FortressPiece { bb, dir, gd, .. } = self.pieces[parent].clone();
        let (foot, out) = match dir {
            HDir::North | HDir::South => ((bb[3] + 1, bb[1] + y_off, bb[2] + z_off), HDir::East),
            HDir::West | HDir::East => ((bb[0] + z_off, bb[1] + y_off, bb[5] + 1), HDir::South),
        };
        self.generate_and_add_piece(random, foot, out, gd, castle);
    }

    /// 各子类的 `addChildren`。 Each subclass's `addChildren`.
    fn add_children(&mut self, index: usize, random: &WorldgenRandom) {
        let piece = &self.pieces[index];
        match piece.kind {
            Kind::BridgeCrossing | Kind::Start => {
                self.child_forward(index, random, 8, 3, false);
                self.child_left(index, random, 3, 8, false);
                self.child_right(index, random, 3, 8, false);
            }
            Kind::BridgeStraight => self.child_forward(index, random, 1, 3, false),
            Kind::RoomCrossing => {
                self.child_forward(index, random, 2, 0, false);
                self.child_left(index, random, 0, 2, false);
                self.child_right(index, random, 0, 2, false);
            }
            Kind::StairsRoom => self.child_right(index, random, 6, 2, false),
            Kind::CastleEntrance => self.child_forward(index, random, 5, 3, true),
            Kind::CastleSmallCorridor | Kind::CastleCorridorStairs => {
                self.child_forward(index, random, 1, 0, true);
            }
            Kind::CastleSmallCorridorCrossing => {
                self.child_forward(index, random, 1, 0, true);
                self.child_left(index, random, 0, 1, true);
                self.child_right(index, random, 0, 1, true);
            }
            Kind::CastleSmallCorridorRightTurn => self.child_right(index, random, 0, 1, true),
            Kind::CastleSmallCorridorLeftTurn => self.child_left(index, random, 0, 1, true),
            Kind::CastleCorridorTBalcony => {
                let z_off = if matches!(piece.dir, HDir::West | HDir::North) {
                    5
                } else {
                    1
                };
                // 参数里的 `nextInt(8) > 0` 在调用前求值。
                // The `nextInt(8) > 0` argument is evaluated before the call.
                let castle = random.next_int(8) > 0;
                self.child_left(index, random, 0, z_off, castle);
                let castle = random.next_int(8) > 0;
                self.child_right(index, random, 0, z_off, castle);
            }
            Kind::CastleStalkRoom => {
                self.child_forward(index, random, 5, 3, true);
                self.child_forward(index, random, 5, 11, true);
            }
            Kind::BridgeEndFiller | Kind::MonsterThrone => {}
        }
    }
}

/// `NetherFortressStructure.generatePieces`：起点区块 `(cx, cz)` 的全部结构件。
///
/// 随机源是 `GenerationContext.random`（`makeRandom(seed, chunkPos)`）。
///
/// `NetherFortressStructure.generatePieces`: every piece of the fortress started at
/// chunk `(cx, cz)`. The random source is `GenerationContext.random`.
pub fn generate(seed: i64, cx: i32, cz: i32) -> Vec<Piece> {
    let random = make_random(seed, cx, cz);
    generate_with(&random, cx, cz)
}

/// 同 [`generate`]，但用调用方给的随机源。
///
/// Like [`generate`] with a caller-supplied random source.
pub fn generate_with(random: &WorldgenRandom, cx: i32, cz: i32) -> Vec<Piece> {
    // `StartPiece(random, getBlockX(2), getBlockZ(2))`：先取朝向，盒子
    // `makeBoundingBox(x, 64, z, dir, 19, 10, 19)`，`genDepth = 0`。
    let dir = HDir::random(random);
    let (x, z) = (block_at(cx, 2), block_at(cz, 2));
    let bb = make_box(x, 64, z, dir, 19, 10, 19);
    // `StartPiece` 走的是 `BridgeCrossing(x, z, dir)` 构造器，类型就是
    // `NETHER_FORTRESS_BRIDGE_CROSSING`；`NeStart` 只在读盘时出现。
    // `StartPiece` uses the `BridgeCrossing(x, z, dir)` constructor, so its type is
    // `NETHER_FORTRESS_BRIDGE_CROSSING`; `NeStart` only appears when loading.
    let mut layout = Layout {
        pieces: vec![FortressPiece::new(Kind::BridgeCrossing, bb, 0, dir)],
        bridge: BRIDGE_WEIGHTS.to_vec(),
        castle: CASTLE_WEIGHTS.to_vec(),
        previous: None,
        pending: Vec::new(),
        start_min_x: bb[0],
        start_min_z: bb[2],
    };
    layout.add_children(0, random);
    while !layout.pending.is_empty() {
        let pick = random.next_int(layout.pending.len() as i32) as usize;
        let index = layout.pending.remove(pick);
        layout.add_children(index, random);
    }
    let mut builder = Builder::new();
    for piece in &layout.pieces {
        builder.add(piece.to_piece());
    }
    move_inside_heights(&mut builder, random, LOW_Y, HIGH_Y);
    builder.pieces
}

/// `StructurePiecesBuilder.moveInsideHeights(random, low, high)`。
pub fn move_inside_heights(builder: &mut Builder, random: &WorldgenRandom, low: i32, high: i32) {
    let bb = builder.bounding_box();
    let span = high - low + 1 - super::y_span(&bb);
    let y = if span > 1 {
        low + random.next_int(span)
    } else {
        low
    };
    builder.offset_vertically(y - bb[1]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for kind in [
            Kind::BridgeStraight,
            Kind::BridgeEndFiller,
            Kind::BridgeCrossing,
            Kind::RoomCrossing,
            Kind::StairsRoom,
            Kind::MonsterThrone,
            Kind::CastleEntrance,
            Kind::CastleSmallCorridor,
            Kind::CastleSmallCorridorCrossing,
            Kind::CastleSmallCorridorRightTurn,
            Kind::CastleSmallCorridorLeftTurn,
            Kind::CastleCorridorStairs,
            Kind::CastleCorridorTBalcony,
            Kind::CastleStalkRoom,
            Kind::Start,
        ] {
            assert_eq!(Kind::from_id(kind.id()), Some(kind));
        }
    }

    #[test]
    fn layout_is_deterministic_and_inside_heights() {
        let a = generate(42, 3, -7);
        let b = generate(42, 3, -7);
        assert_eq!(a, b);
        assert_eq!(a[0].id, "minecraft:nebcr");
        let boxes: Vec<Box> = a.iter().map(|p| p.bb).collect();
        let bb = super::super::union(&boxes);
        assert!(bb[1] >= LOW_Y);
    }
}
