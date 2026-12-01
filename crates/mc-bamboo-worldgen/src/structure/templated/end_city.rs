//! 末地城（`EndCityStructure` / `EndCityPieces`）的起点和结构件。
//!
//! 起点：区块 `(7, 7)` 那一列先过 `couldValidBiomeExistInTerrainColumn`，再取
//! `Rotation.getRandom`，按 rotation 在 5×5 的四角里取 `WORLD_SURFACE_WG` 最低高度，
//! 低于 60 不生成。结构件照 `EndCityPieces.startHouseTower`：四层地基后递归跑四个
//! `SectionGenerator`（住宅塔、塔、桥、胖塔），每一层 `recursiveChildren` 先在临时表里
//! 生成，取一个 `nextInt()` 当这一批的 genDepth，和**调用方那张表**里的件做碰撞检查
//! （碰到 genDepth 不同于父件的就整批丢掉）。整座城最多一艘船（`shipCreated`）。
//!
//! The start and pieces of the end city. Start: the column at chunk offset `(7, 7)`
//! must pass `couldValidBiomeExistInTerrainColumn`, then `Rotation.getRandom`, then the
//! lowest `WORLD_SURFACE_WG` height over the rotated 5×5 corners; below 60 there is no
//! city. Pieces follow `EndCityPieces.startHouseTower`: four base floors, then the four
//! `SectionGenerator`s (house tower, tower, bridge, fat tower) recurse. Each
//! `recursiveChildren` builds into a temporary list, draws one `nextInt()` as the batch
//! genDepth and checks collisions against **the caller's list** (any hit whose genDepth
//! differs from the parent drops the whole batch). One ship per city at most
//! (`shipCreated`).

use std::collections::HashSet;

use crate::{
    chunk::Generator,
    random::WorldgenRandom,
    structure::{
        pieces::{Box, Piece, intersects, make_random},
        template::StructureTemplate,
        templated::{MIRROR_NONE, rotation_name, template_bounds, transform},
        validity::{could_structure_exist_in_column, lowest_y},
    },
};

/// `Rotation` 的序号：NONE、CLOCKWISE_90、CLOCKWISE_180、COUNTERCLOCKWISE_90。
const NONE: i32 = 0;
const CLOCKWISE_90: i32 = 1;
const CLOCKWISE_180: i32 = 2;
const COUNTERCLOCKWISE_90: i32 = 3;

/// `TOWER_BRIDGES`：(rotation, 相对位置)，顺序照官方。
const TOWER_BRIDGES: [(i32, (i32, i32, i32)); 4] = [
    (NONE, (1, -1, 0)),
    (CLOCKWISE_90, (6, -1, 1)),
    (COUNTERCLOCKWISE_90, (0, -1, 5)),
    (CLOCKWISE_180, (5, -1, 6)),
];

/// `FAT_TOWER_BRIDGES`。
const FAT_TOWER_BRIDGES: [(i32, (i32, i32, i32)); 4] = [
    (NONE, (4, -1, 0)),
    (CLOCKWISE_90, (12, -1, 4)),
    (COUNTERCLOCKWISE_90, (0, -1, 8)),
    (CLOCKWISE_180, (8, -1, 12)),
];

/// 起点高度的下限（`EndCityStructure.findGenerationPoint`）。
const MIN_START_Y: i32 = 60;

/// 一个 `EndCityPiece` 的布局数据。 Layout data of one `EndCityPiece`.
#[derive(Debug, Clone)]
struct CityPiece {
    /// 模板短名（`end_city/` 之后那段）。 The short template name.
    name: &'static str,
    position: (i32, i32, i32),
    rotation: i32,
    overwrite: bool,
    bb: Box,
    gd: i32,
}

impl CityPiece {
    /// `new EndCityPiece(manager, name, position, rotation, overwrite)`：包围盒由模板尺寸、
    /// rotation 和原点 pivot 算出，genDepth 为 0。
    fn new(
        name: &'static str,
        position: (i32, i32, i32),
        rotation: i32,
        overwrite: bool,
    ) -> Result<Self, String> {
        let template = StructureTemplate::load(&template_id(name))?;
        Ok(Self {
            name,
            position,
            rotation,
            overwrite,
            bb: template_bounds(template.size, rotation, MIRROR_NONE, (0, 0), position),
            gd: 0,
        })
    }

    /// `TemplateStructurePiece.move`：包围盒和模板位置一起平移。
    fn moved(mut self, delta: (i32, i32, i32)) -> Self {
        self.position = (
            self.position.0 + delta.0,
            self.position.1 + delta.1,
            self.position.2 + delta.2,
        );
        super::super::pieces::translate(&mut self.bb, delta.0, delta.1, delta.2);
        self
    }

    /// 对拍 / 存档用的 `Piece`：`TemplateStructurePiece` 的 `Template` / `TPX..TPZ`，
    /// 再加 `Rot` 和 `OW`；构造器 `setOrientation(NORTH)`。
    fn to_piece(&self) -> Piece {
        let mut piece = Piece::plain("minecraft:ecp", self.bb, self.gd);
        piece.o = 2;
        piece.rot = self.rotation;
        piece.mirror = 0;
        piece.put_str("Template", self.name);
        piece.put_int("TPX", self.position.0);
        piece.put_int("TPY", self.position.1);
        piece.put_int("TPZ", self.position.2);
        piece.put_str("Rot", rotation_name(self.rotation));
        piece.put_bool("OW", self.overwrite);
        piece
    }
}

/// `EndCityPiece.makeIdentifier(name)`：`minecraft:end_city/<name>`。
pub fn template_id(name: &str) -> String {
    format!("minecraft:end_city/{name}")
}

/// `Rotation.getRotated(other)`：序号相加取模。
fn rotated(rotation: i32, other: i32) -> i32 {
    (rotation + other).rem_euclid(4)
}

/// 四个 `SectionGenerator`。 The four `SectionGenerator`s.
#[derive(Debug, Clone, Copy)]
enum Section {
    HouseTower,
    Tower,
    TowerBridge,
    FatTower,
}

/// 一次 `startHouseTower` 的可变状态：随机源和 `TOWER_BRIDGE_GENERATOR.shipCreated`。
struct Layout<'r> {
    random: &'r WorldgenRandom,
    ship_created: bool,
}

impl Layout<'_> {
    /// `EndCityPieces.addPiece` + `addHelper`：新件放在上一件的模板位置，再按上一件的
    /// 放置设置把 `offset` 变换后平移过去；加进 `list` 并返回。
    ///
    /// `EndCityPieces.addPiece` + `addHelper`: the new piece starts at the previous
    /// piece's template position and moves by `offset` transformed with the previous
    /// piece's settings; it is appended to `list` and returned.
    fn add(
        &self,
        list: &mut Vec<CityPiece>,
        previous: &CityPiece,
        offset: (i32, i32, i32),
        name: &'static str,
        rotation: i32,
        overwrite: bool,
    ) -> Result<CityPiece, String> {
        let piece = CityPiece::new(name, previous.position, rotation, overwrite)?;
        // `calculateConnectedPosition(prev, offset, next, ZERO)`：后一项的 pivot 是原点，
        // 变换结果恒为零。 The second term is zero (origin pivot).
        let delta = transform(offset, MIRROR_NONE, previous.rotation, (0, 0));
        let piece = piece.moved(delta);
        list.push(piece.clone());
        Ok(piece)
    }

    /// `EndCityPieces.recursiveChildren`。
    fn recursive_children(
        &mut self,
        section: Section,
        depth: i32,
        parent: &CityPiece,
        offset: (i32, i32, i32),
        list: &mut Vec<CityPiece>,
    ) -> Result<bool, String> {
        if depth > 8 {
            return Ok(false);
        }
        let mut batch = Vec::new();
        if self.generate(section, depth, parent, offset, &mut batch)? {
            let gd = self.random.next_int_unbounded();
            let mut collided = false;
            for piece in &mut batch {
                piece.gd = gd;
                if let Some(hit) = list.iter().find(|other| intersects(&other.bb, &piece.bb))
                    && hit.gd != parent.gd
                {
                    collided = true;
                    break;
                }
            }
            if !collided {
                list.extend(batch);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `SectionGenerator.generate`。 `SectionGenerator.generate`.
    fn generate(
        &mut self,
        section: Section,
        depth: i32,
        parent: &CityPiece,
        offset: (i32, i32, i32),
        list: &mut Vec<CityPiece>,
    ) -> Result<bool, String> {
        let rotation = parent.rotation;
        let random = self.random;
        match section {
            Section::HouseTower => {
                if depth > 8 {
                    return Ok(false);
                }
                let mut piece = self.add(list, parent, offset, "base_floor", rotation, true)?;
                match random.next_int(3) {
                    0 => {
                        self.add(list, &piece, (-1, 4, -1), "base_roof", rotation, true)?;
                    }
                    1 => {
                        piece =
                            self.add(list, &piece, (-1, 0, -1), "second_floor_2", rotation, false)?;
                        piece =
                            self.add(list, &piece, (-1, 8, -1), "second_roof", rotation, false)?;
                        self.recursive_children(
                            Section::Tower,
                            depth + 1,
                            &piece,
                            (0, 0, 0),
                            list,
                        )?;
                    }
                    _ => {
                        piece =
                            self.add(list, &piece, (-1, 0, -1), "second_floor_2", rotation, false)?;
                        piece =
                            self.add(list, &piece, (-1, 4, -1), "third_floor_2", rotation, false)?;
                        piece =
                            self.add(list, &piece, (-1, 8, -1), "third_roof", rotation, true)?;
                        self.recursive_children(
                            Section::Tower,
                            depth + 1,
                            &piece,
                            (0, 0, 0),
                            list,
                        )?;
                    }
                }
                Ok(true)
            }
            Section::Tower => {
                // `new BlockPos(3 + nextInt(2), -3, 3 + nextInt(2))`：x 先取。
                let x = 3 + random.next_int(2);
                let z = 3 + random.next_int(2);
                let mut piece = self.add(list, parent, (x, -3, z), "tower_base", rotation, true)?;
                piece = self.add(list, &piece, (0, 7, 0), "tower_piece", rotation, true)?;
                let mut bridge = (random.next_int(3) == 0).then(|| piece.clone());
                let height = 1 + random.next_int(3);
                for i in 0..height {
                    piece = self.add(list, &piece, (0, 4, 0), "tower_piece", rotation, true)?;
                    if i < height - 1 && random.next_boolean() {
                        bridge = Some(piece.clone());
                    }
                }
                if let Some(bridge) = bridge {
                    for (turn, pos) in TOWER_BRIDGES {
                        if random.next_boolean() {
                            let end = self.add(
                                list,
                                &bridge,
                                pos,
                                "bridge_end",
                                rotated(rotation, turn),
                                true,
                            )?;
                            self.recursive_children(
                                Section::TowerBridge,
                                depth + 1,
                                &end,
                                (0, 0, 0),
                                list,
                            )?;
                        }
                    }
                    self.add(list, &piece, (-1, 4, -1), "tower_top", rotation, true)?;
                } else if depth == 7 {
                    self.add(list, &piece, (-1, 4, -1), "tower_top", rotation, true)?;
                } else {
                    return self.recursive_children(
                        Section::FatTower,
                        depth + 1,
                        &piece,
                        (0, 0, 0),
                        list,
                    );
                }
                Ok(true)
            }
            Section::TowerBridge => {
                let count = random.next_int(4) + 1;
                let mut piece =
                    self.add(list, parent, (0, 0, -4), "bridge_piece", rotation, true)?;
                // `setGenDepth(-1)`：表里那一份也要改。 The listed copy changes too.
                piece.gd = -1;
                if let Some(last) = list.last_mut() {
                    last.gd = -1;
                }
                let mut y = 0;
                for _ in 0..count {
                    if random.next_boolean() {
                        piece =
                            self.add(list, &piece, (0, y, -4), "bridge_piece", rotation, true)?;
                        y = 0;
                    } else {
                        piece = if random.next_boolean() {
                            self.add(
                                list,
                                &piece,
                                (0, y, -4),
                                "bridge_steep_stairs",
                                rotation,
                                true,
                            )?
                        } else {
                            self.add(
                                list,
                                &piece,
                                (0, y, -8),
                                "bridge_gentle_stairs",
                                rotation,
                                true,
                            )?
                        };
                        y = 4;
                    }
                }
                if !self.ship_created && random.next_int(10 - depth) == 0 {
                    let x = -8 + random.next_int(8);
                    let z = -70 + random.next_int(10);
                    self.add(list, &piece, (x, y, z), "ship", rotation, true)?;
                    self.ship_created = true;
                } else if !self.recursive_children(
                    Section::HouseTower,
                    depth + 1,
                    &piece,
                    (-3, y + 1, -11),
                    list,
                )? {
                    return Ok(false);
                }
                self.add(
                    list,
                    &piece,
                    (4, y, 0),
                    "bridge_end",
                    rotated(rotation, CLOCKWISE_180),
                    true,
                )?;
                if let Some(last) = list.last_mut() {
                    last.gd = -1;
                }
                Ok(true)
            }
            Section::FatTower => {
                let mut piece =
                    self.add(list, parent, (-3, 4, -3), "fat_tower_base", rotation, true)?;
                piece = self.add(list, &piece, (0, 4, 0), "fat_tower_middle", rotation, true)?;
                for _ in 0..2 {
                    if random.next_int(3) == 0 {
                        break;
                    }
                    piece =
                        self.add(list, &piece, (0, 8, 0), "fat_tower_middle", rotation, true)?;
                    for (turn, pos) in FAT_TOWER_BRIDGES {
                        if random.next_boolean() {
                            let end = self.add(
                                list,
                                &piece,
                                pos,
                                "bridge_end",
                                rotated(rotation, turn),
                                true,
                            )?;
                            self.recursive_children(
                                Section::TowerBridge,
                                depth + 1,
                                &end,
                                (0, 0, 0),
                                list,
                            )?;
                        }
                    }
                }
                self.add(list, &piece, (-2, 8, -2), "fat_tower_top", rotation, true)?;
                Ok(true)
            }
        }
    }
}

/// `EndCityPieces.startHouseTower(manager, startPos, rotation, pieces, random)`。
///
/// `EndCityPieces.startHouseTower(manager, startPos, rotation, pieces, random)`.
pub fn start_house_tower(
    start: (i32, i32, i32),
    rotation: i32,
    random: &WorldgenRandom,
) -> Result<Vec<Piece>, String> {
    let mut layout = Layout {
        random,
        ship_created: false,
    };
    let mut list = Vec::new();
    let mut piece = CityPiece::new("base_floor", start, rotation, true)?;
    list.push(piece.clone());
    piece = layout.add(
        &mut list,
        &piece,
        (-1, 0, -1),
        "second_floor_1",
        rotation,
        false,
    )?;
    piece = layout.add(
        &mut list,
        &piece,
        (-1, 4, -1),
        "third_floor_1",
        rotation,
        false,
    )?;
    piece = layout.add(&mut list, &piece, (-1, 8, -1), "third_roof", rotation, true)?;
    layout.recursive_children(Section::Tower, 1, &piece, (0, 0, 0), &mut list)?;
    Ok(list.iter().map(CityPiece::to_piece).collect())
}

/// 末地城起点：stub 位置和结构件。 An end city start: stub and pieces.
pub struct CityStart {
    pub stub: (i32, i32, i32),
    pub pieces: Vec<Piece>,
}

/// `EndCityStructure.findGenerationPoint` 加 `generatePieces`。`None` 是官方的
/// `Optional.empty()`。最后的 `isValidBiome` 由调用方做。
///
/// `EndCityStructure.findGenerationPoint` plus `generatePieces`; `None` is vanilla's
/// `Optional.empty()`. The final `isValidBiome` is left to the caller.
pub fn generate(
    generator: &Generator<'_>,
    seed: i64,
    cx: i32,
    cz: i32,
    allowed: &HashSet<String>,
) -> Result<Option<CityStart>, String> {
    let x = cx * 16 + 7;
    let z = cz * 16 + 7;
    let (min_y, height) = generator.level_bounds();
    if !could_structure_exist_in_column(generator, allowed, x, z, min_y - 1, min_y + height - 1)? {
        return Ok(None);
    }
    let random = make_random(seed, cx, cz);
    let rotation = random.next_int(4);
    // `getLowestYIn5by5Box(context, x, z, rotation)`：按 rotation 选四角方向。
    let (dx, dz) = match rotation {
        CLOCKWISE_90 => (-5, 5),
        CLOCKWISE_180 => (-5, -5),
        COUNTERCLOCKWISE_90 => (5, -5),
        _ => (5, 5),
    };
    let corners = [
        generator.first_occupied_height(x, z)?,
        generator.first_occupied_height(x, z + dz)?,
        generator.first_occupied_height(x + dx, z)?,
        generator.first_occupied_height(x + dx, z + dz)?,
    ];
    let y = lowest_y(corners);
    if y < MIN_START_Y {
        return Ok(None);
    }
    let start = (x, y, z);
    Ok(Some(CityStart {
        stub: start,
        pieces: start_house_tower(start, rotation, &random)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_starts_with_the_base_floors() {
        let random = make_random(42, 10, 10);
        let pieces = start_house_tower((167, 70, 167), 1, &random).unwrap();
        let names: Vec<&str> = pieces
            .iter()
            .take(4)
            .map(|piece| piece.get_str("Template").unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "base_floor",
                "second_floor_1",
                "third_floor_1",
                "third_roof"
            ]
        );
        assert!(pieces.iter().all(|piece| piece.id == "minecraft:ecp"));
    }
}
