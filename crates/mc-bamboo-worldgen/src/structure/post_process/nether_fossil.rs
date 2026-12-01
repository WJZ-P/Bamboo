//! 下界化石的 `NetherFossilPiece.postProcess`。
//!
//! 官方先把传进来的 `chunkBB` **就地**扩到包住整块模板（`chunkBB.encapsulate(...)`），
//! 再走 `TemplateStructurePiece.postProcess`，所以碰到化石的每个区块都会把整块化石放一遍
//! （超出写区的写入被 `WorldGenRegion` 丢掉）。最后 `placeDriedGhast`：用世界种子造的
//! 单线程随机源按模板盒中心派生一个位置随机源，一半概率在盒底随机一格空气处放一个
//! 朝向随机的干涸恶魂。
//!
//! `NetherFossilPiece.postProcess`. Vanilla first grows the incoming `chunkBB` **in
//! place** to cover the whole template (`chunkBB.encapsulate(...)`) and then runs
//! `TemplateStructurePiece.postProcess`, so every chunk touching the fossil places all of
//! it (writes outside the write zone are dropped by `WorldGenRegion`). Finally
//! `placeDriedGhast`: a single-threaded random seeded with the world seed derives a
//! positional random at the template box centre; half of the time it puts a randomly
//! rotated dried ghast on a random air cell of the box floor.

use crate::{
    feature::{shape_update::BlockAccess, world::FeatureWorld},
    random::{Random, WorldgenRandom},
    structure::{
        piece_place::box_is_inside,
        pieces::{Box, Piece},
        state_transform::{self, Mirror, Rotation},
        template::StructureTemplate,
        template_place::{
            IGNORE_STRUCTURE_AND_AIR, PlaceSettings, Processor, template_box,
            template_piece_post_process,
        },
        templated::{MIRROR_NONE, rotation_ordinal},
    },
};

/// `NetherFossilPiece.makeSettings(rotation)`：`STRUCTURE_AND_AIR` 忽略处理器，pivot 原点。
///
/// `NetherFossilPiece.makeSettings(rotation)`: the `STRUCTURE_AND_AIR` ignore processor
/// and the origin pivot.
fn settings(rotation: i32) -> PlaceSettings {
    PlaceSettings::new(MIRROR_NONE, rotation, (0, 0))
        .with_processors(vec![Processor::Ignore(IGNORE_STRUCTURE_AND_AIR)])
}

/// `NetherFossilPiece.postProcess`。`world_seed` 是 `level.getSeed()`。
///
/// `NetherFossilPiece.postProcess`; `world_seed` is `level.getSeed()`.
pub fn nether_fossil(
    world: &mut FeatureWorld<'_>,
    piece: &Piece,
    chunk_bb: Box,
    random: &WorldgenRandom,
    world_seed: i64,
) -> Result<(), String> {
    let template_name = piece
        .get_str("Template")
        .ok_or("nether fossil piece has no Template")?
        .to_owned();
    let rotation = rotation_ordinal(piece.get_str("Rot").ok_or("nether fossil has no Rot")?)?;
    let int = |key: &str| match piece.extras.get(key) {
        Some(crate::structure::pieces::Extra::Int(value)) => Ok(*value),
        _ => Err(format!("nether fossil piece has no {key}")),
    };
    let position = (int("TPX")?, int("TPY")?, int("TPZ")?);
    let template = StructureTemplate::load(&template_name)?;
    let settings = settings(rotation);
    let bb = template_box(&template, &settings, position);
    let chunk_bb = encapsulate(chunk_bb, bb);
    template_piece_post_process(
        world,
        &template,
        position,
        &settings,
        chunk_bb,
        random,
        &mut |_, _, _| {},
    );
    place_dried_ghast(world, world_seed, &bb, &chunk_bb);
    Ok(())
}

/// `BoundingBox.encapsulate(other)`。
fn encapsulate(a: Box, b: Box) -> Box {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].min(b[2]),
        a[3].max(b[3]),
        a[4].max(b[4]),
        a[5].max(b[5]),
    ]
}

/// `NetherFossilPiece.placeDriedGhast(level, random, templateBox, chunkBB)`：
/// `RandomSource.createThreadLocalInstance(level.getSeed()).forkPositional().at(center)`。
///
/// `NetherFossilPiece.placeDriedGhast(level, random, templateBox, chunkBB)`.
fn place_dried_ghast(world: &mut FeatureWorld<'_>, world_seed: i64, bb: &Box, chunk_bb: &Box) {
    let center = (
        bb[0] + (bb[3] - bb[0] + 1) / 2,
        bb[1] + (bb[4] - bb[1] + 1) / 2,
        bb[2] + (bb[5] - bb[2] + 1) / 2,
    );
    let random = Random::Legacy(mc_bamboo_blocks::LegacyRandom::new(world_seed))
        .fork_positional()
        .at(center.0, center.1, center.2);
    if random.next_float() >= 0.5 {
        return;
    }
    let x = bb[0] + random.next_int(bb[3] - bb[0] + 1);
    let y = bb[1];
    let z = bb[2] + random.next_int(bb[5] - bb[2] + 1);
    let here = BlockAccess::get_block(world, x, y, z);
    if mc_bamboo_data::state_facts(here) & mc_bamboo_data::facts::AIR == 0
        || !box_is_inside(chunk_bb, x, y, z)
    {
        return;
    }
    let rotation = match random.next_int(4) {
        1 => Rotation::Clockwise90,
        2 => Rotation::Clockwise180,
        3 => Rotation::CounterClockwise90,
        _ => Rotation::None,
    };
    let Some(ghast) = mc_bamboo_data::block_by_name("minecraft:dried_ghast") else {
        return;
    };
    let state = state_transform::transform(ghast.default_state, Mirror::None, rotation);
    world.set_block_with_heightmaps(x, y, z, state);
}
