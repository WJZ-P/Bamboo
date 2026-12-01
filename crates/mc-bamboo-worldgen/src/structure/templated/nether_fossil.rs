//! 下界化石（`NetherFossilStructure` / `NetherFossilPieces`）的起点和结构件。
//!
//! 官方 `findGenerationPoint`：在起点区块里随机取一列（两次 `nextInt(16)`），按结构的
//! `height`（`uniform(32, below_top 2)`）取一个起始高度，再用 `getBaseColumn` 的地形列从那里
//! 往下找「上面是空气、下面是灵魂沙或顶面结实」的一格；找到海平面也没找到就不生成。
//! 结构件只有一个 `NetherFossilPiece`：先 `Rotation.getRandom`，再从 14 个化石模板里挑一个。
//!
//! The start and piece of the nether fossil. Vanilla `findGenerationPoint` picks a random
//! column in the start chunk (two `nextInt(16)`), samples a start height from the
//! structure's `height` (`uniform(32, below_top 2)`), then walks the `getBaseColumn`
//! terrain down from there to the first cell that is air above soul sand or a sturdy top
//! face; reaching sea level means no start. The only piece is a `NetherFossilPiece`:
//! `Rotation.getRandom` first, then one of the 14 fossil templates.

use crate::{
    chunk::Generator,
    feature::provider::{HeightProvider, WorldGenerationContext},
    structure::{
        piece_place::{Dir, is_block, is_face_sturdy_full},
        pieces::{Piece, make_random},
        template::StructureTemplate,
        templated::{MIRROR_NONE, rotation_name, template_bounds},
    },
};

/// `NetherFossilPieces.FOSSILS`，顺序照官方。
///
/// `NetherFossilPieces.FOSSILS` in vanilla order.
pub const FOSSILS: [&str; 14] = [
    "minecraft:nether_fossils/fossil_1",
    "minecraft:nether_fossils/fossil_2",
    "minecraft:nether_fossils/fossil_3",
    "minecraft:nether_fossils/fossil_4",
    "minecraft:nether_fossils/fossil_5",
    "minecraft:nether_fossils/fossil_6",
    "minecraft:nether_fossils/fossil_7",
    "minecraft:nether_fossils/fossil_8",
    "minecraft:nether_fossils/fossil_9",
    "minecraft:nether_fossils/fossil_10",
    "minecraft:nether_fossils/fossil_11",
    "minecraft:nether_fossils/fossil_12",
    "minecraft:nether_fossils/fossil_13",
    "minecraft:nether_fossils/fossil_14",
];

/// 一个化石起点：stub 位置和唯一的结构件。
///
/// One fossil start: the stub position and its single piece.
pub struct FossilStart {
    pub stub: (i32, i32, i32),
    pub pieces: Vec<Piece>,
}

/// `NetherFossilStructure.findGenerationPoint` 加 `NetherFossilPieces.addPieces`。
/// `None` 是官方的 `Optional.empty()`（往下找到海平面也没找到落脚点）。
///
/// `NetherFossilStructure.findGenerationPoint` plus `NetherFossilPieces.addPieces`;
/// `None` is vanilla's `Optional.empty()` (no footing above sea level).
pub fn generate(
    generator: &Generator<'_>,
    seed: i64,
    cx: i32,
    cz: i32,
    height: HeightProvider,
) -> Result<Option<FossilStart>, String> {
    let random = make_random(seed, cx, cz);
    let x = cx * 16 + random.next_int(16);
    let z = cz * 16 + random.next_int(16);
    let settings = generator.settings();
    let sea_level = settings.sea_level;
    // `WorldGenerationContext(generator, heightAccessor)`：区块和生成器高度取交。
    // `WorldGenerationContext(generator, heightAccessor)`: the chunk and generator heights
    // intersected.
    let (level_min_y, level_height) = generator.level_bounds();
    let context = WorldGenerationContext {
        min_y: level_min_y.max(settings.min_y),
        height: level_height.min(settings.height),
        sea_level,
    };
    let mut y = height.sample(&random, context);
    let column = generator.base_column(x, z)?;
    let block_at = |y: i32| -> u32 {
        usize::try_from(y - settings.min_y)
            .ok()
            .and_then(|index| column.get(index).copied())
            .unwrap_or(mc_bamboo_data::blocks::AIR)
    };
    while y > sea_level {
        let state = block_at(y);
        y -= 1;
        let below = block_at(y);
        if mc_bamboo_data::state_facts(state) & mc_bamboo_data::facts::AIR != 0
            && (is_block(below, "minecraft:soul_sand") || is_face_sturdy_full(below, Dir::Up))
        {
            break;
        }
    }
    if y <= sea_level {
        return Ok(None);
    }
    let rotation = random.next_int(4);
    let template_name = FOSSILS[random.next_int(FOSSILS.len() as i32) as usize];
    let template = StructureTemplate::load(template_name)?;
    let position = (x, y, z);
    let bb = template_bounds(template.size, rotation, MIRROR_NONE, (0, 0), position);
    // `TemplateStructurePiece` 构造器 `setOrientation(NORTH)`：`O = 2`、mirror `NONE`，
    // `getRotation()` 是模板的 rotation。
    // The `TemplateStructurePiece` constructor's `setOrientation(NORTH)`: `O = 2`, mirror
    // `NONE`, `getRotation()` is the template rotation.
    let mut piece = Piece::plain("minecraft:nefos", bb, 0);
    piece.o = 2;
    piece.rot = rotation;
    piece.mirror = 0;
    piece.put_str("Template", template_name);
    piece.put_int("TPX", position.0);
    piece.put_int("TPY", position.1);
    piece.put_int("TPZ", position.2);
    piece.put_str("Rot", rotation_name(rotation));
    Ok(Some(FossilStart {
        stub: position,
        pieces: vec![piece],
    }))
}
