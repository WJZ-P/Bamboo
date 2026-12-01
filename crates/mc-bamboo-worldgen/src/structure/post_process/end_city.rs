//! 末地城的 `EndCityPiece.postProcess`：`TemplateStructurePiece.postProcess` 放模板
//! （不放模板里的实体），再按数据标记处理：
//! * `Chest*`：标记下面那格是随机容器时设 `chests/end_city_treasure` 和一次
//!   `nextLong()` 的种子；
//! * `Sentry*`：在标记格中心放一只潜影贝；
//! * `Elytra*`：在标记格挂一个朝 `rotation.rotate(SOUTH)` 的物品展示框，里面放鞘翅。
//!
//! 后两种要求标记在 `chunkBB` 里、也在 `Level.isInSpawnableBounds` 里。
//!
//! `EndCityPiece.postProcess`: `TemplateStructurePiece.postProcess` places the template
//! (without its entities), then the data markers: `Chest*` sets
//! `chests/end_city_treasure` plus a `nextLong()` seed on the container below, `Sentry*`
//! spawns a shulker at the marker centre and `Elytra*` hangs an item frame facing
//! `rotation.rotate(SOUTH)` holding an elytra. The last two need the marker inside
//! `chunkBB` and `Level.isInSpawnableBounds`.

use crate::{
    feature::{GeneratedEntity, GeneratedObjectEntity, world::FeatureWorld},
    random::WorldgenRandom,
    structure::{
        piece_place::box_is_inside,
        pieces::{Box, Piece},
        template::StructureTemplate,
        template_place::{
            IGNORE_STRUCTURE_AND_AIR, IGNORE_STRUCTURE_BLOCK, MarkerContext, PlaceSettings,
            Processor, is_randomizable_container, template_piece_post_process,
        },
        templated::{MIRROR_NONE, end_city::template_id, rotation_ordinal},
    },
};

/// `BuiltInLootTables.END_CITY_TREASURE`。
const END_CITY_TREASURE: &str = "minecraft:chests/end_city_treasure";

/// `EndCityPiece.makeSettings(overwrite, rotation)`：`setIgnoreEntities(true)`，
/// overwrite 时只忽略结构方块，否则连空气一起忽略。
///
/// `EndCityPiece.makeSettings(overwrite, rotation)`: entities ignored; overwrite only
/// ignores structure blocks, otherwise air as well.
fn settings(overwrite: bool, rotation: i32) -> PlaceSettings {
    let ignore = if overwrite {
        IGNORE_STRUCTURE_BLOCK
    } else {
        IGNORE_STRUCTURE_AND_AIR
    };
    PlaceSettings::new(MIRROR_NONE, rotation, (0, 0))
        .with_processors(vec![Processor::Ignore(ignore)])
}

/// `Rotation.rotate(Direction.SOUTH)`。
fn rotate_south(rotation: i32) -> &'static str {
    match rotation {
        1 => "west",
        2 => "north",
        3 => "east",
        _ => "south",
    }
}

/// `Level.isInSpawnableBounds(pos)`：水平在 ±30000000 之内，竖直在 ±20000000 之内。
fn in_spawnable_bounds(pos: (i32, i32, i32)) -> bool {
    (-30_000_000..30_000_000).contains(&pos.0)
        && (-30_000_000..30_000_000).contains(&pos.2)
        && (-20_000_000..20_000_000).contains(&pos.1)
}

/// `EndCityPiece.postProcess`。 `EndCityPiece.postProcess`.
pub fn end_city(
    world: &mut FeatureWorld<'_>,
    piece: &Piece,
    chunk_bb: Box,
    random: &WorldgenRandom,
) -> Result<(), String> {
    let name = piece
        .get_str("Template")
        .ok_or("end city piece has no Template")?
        .to_owned();
    let rotation = rotation_ordinal(piece.get_str("Rot").ok_or("end city piece has no Rot")?)?;
    let int = |key: &str| match piece.extras.get(key) {
        Some(crate::structure::pieces::Extra::Int(value)) => Ok(*value),
        Some(crate::structure::pieces::Extra::Byte(value)) => Ok(i32::from(*value)),
        _ => Err(format!("end city piece has no {key}")),
    };
    let overwrite = int("OW")? != 0;
    let position = (int("TPX")?, int("TPY")?, int("TPZ")?);
    let template = StructureTemplate::load(&template_id(&name))?;
    let settings = settings(overwrite, rotation);
    let mut mobs: Vec<GeneratedEntity> = Vec::new();
    let mut objects: Vec<GeneratedObjectEntity> = Vec::new();
    let mut handler = |context: &mut MarkerContext<'_, '_, '_>,
                       metadata: &str,
                       pos: (i32, i32, i32)| {
        if metadata.starts_with("Chest") {
            let below = (pos.0, pos.1 - 1, pos.2);
            if box_is_inside(&chunk_bb, below.0, below.1, below.2) {
                // `RandomizableContainer.setBlockEntityLootTable`：只有随机容器才设表取数。
                // Only a randomizable container gets the table and the draw.
                if is_randomizable_container(context.world.get_block(below.0, below.1, below.2)) {
                    let seed = context.random.next_long();
                    context.world.set_block_entity(
                        below.0,
                        below.1,
                        below.2,
                        &mc_bamboo_nbt::Tag::Compound(vec![
                            (
                                "LootTable".to_owned(),
                                mc_bamboo_nbt::Tag::String(END_CITY_TREASURE.to_owned()),
                            ),
                            ("LootTableSeed".to_owned(), mc_bamboo_nbt::Tag::Long(seed)),
                        ]),
                    );
                }
            }
        } else if box_is_inside(&chunk_bb, pos.0, pos.1, pos.2) && in_spawnable_bounds(pos) {
            if metadata.starts_with("Sentry") {
                // `SHULKER.create(level, STRUCTURE)` → `setPos(x + 0.5, y, z + 0.5)`。
                mobs.push(GeneratedEntity {
                    entity_type: mc_bamboo_data::registries::entity_type::SHULKER,
                    pos,
                    persistence_required: false,
                    full_health: false,
                });
            } else if metadata.starts_with("Elytra") {
                objects.push(GeneratedObjectEntity::ItemFrame {
                    pos,
                    facing: rotate_south(rotation),
                    item: "minecraft:elytra",
                });
            }
        }
    };
    template_piece_post_process(
        world,
        &template,
        position,
        &settings,
        chunk_bb,
        random,
        &mut handler,
    );
    world.entities.extend(mobs);
    world.object_entities.extend(objects);
    Ok(())
}
