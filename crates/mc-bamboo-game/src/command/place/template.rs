//! 模板的放置参数，以及模板方块和实体的实时世界适配。
//!
//! Template options and the live-level adapter for template blocks and entities.

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{
    World,
    archive::entity::read_entity_tree,
    entity::mob::spawn::{SpawnReason, finalize_spawn},
};
use mc_bamboo_command::{ArgumentType, ParsedCommand, Value};
use mc_bamboo_data::{block_of_state, blocks};
use mc_bamboo_nbt::Tag;
use mc_bamboo_worldgen::{
    feature::shape_update::BlockAccess,
    random::{Algorithm, WorldgenRandom},
    structure::{
        jigsaw::place::{PlacedEntity, place_entities},
        template::StructureTemplate,
        template_place::{PlaceSettings, place_in_world},
    },
};

use super::{
    BlockPos, Builder, CommandFail, GlobalPort, PlayerId, Region, UPDATE_CLIENTS,
    UPDATE_SKIP_ALL_SIDEEFFECTS, argument, check_loaded, fail, interaction, position, report,
    write_block,
};
use crate::command::CommandWorld;
use crate::command::feedback::fail_with;

/// 注册模板参数链和 strict 后缀。
///
/// Register the template argument chain and strict suffix.
pub(super) fn register(builder: &mut Builder, place: usize) {
    let template = builder.literal(place, "template", 0);
    let template = builder.argument(template, "template", ArgumentType::ResourceLocation, 0);
    let mut node = builder.run_island(template, place_template);
    for (name, kind) in [
        ("pos", ArgumentType::BlockPos),
        ("rotation", ArgumentType::TemplateRotation),
        ("mirror", ArgumentType::TemplateMirror),
        ("integrity", ArgumentType::Float { min: 0.0, max: 1.0 }),
        (
            "seed",
            ArgumentType::Integer {
                min: i32::MIN,
                max: i32::MAX,
            },
        ),
    ] {
        node = builder.argument(node, name, kind, 0);
        builder.run_island(node, place_template);
    }
    let strict = builder.literal(node, "strict", 0);
    builder.run_island(strict, place_template_strict);
}

fn place_template(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    place(region, id, parsed, false)
}

fn place_template_strict(
    _: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    place(region, id, parsed, true)
}

fn place(
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    strict: bool,
) -> Result<(), CommandFail> {
    let name = argument(parsed, "template")?;
    let pos = position(region, id, parsed, "pos")?;
    let invalid = || fail_with("commands.place.template.invalid", [name.into()]);
    let found = region.global.templates.get(name).ok_or_else(invalid)?;
    let template = found.template();
    let (sx, sy, sz) = template.size;
    if pos.x.unsigned_abs() >= i32::MAX as u32 / 2
        || pos.y.unsigned_abs() >= i32::MAX as u32 / 2
        || pos.z.unsigned_abs() >= i32::MAX as u32 / 2
    {
        return Err(fail("argument.pos.unloaded"));
    }
    check_loaded(region, pos.chunk(), pos.offset(sx, sy, sz).chunk())?;
    if sx < 1 || sy < 1 || sz < 1 || (template.blocks.is_empty() && template.entities.is_empty()) {
        return Err(fail("commands.place.template.failed"));
    }
    let rotation = match parsed.get("rotation").and_then(Value::as_str) {
        Some("clockwise_90") => 1,
        Some("180") => 2,
        Some("counterclockwise_90") => 3,
        _ => 0,
    };
    let mirror = match parsed.get("mirror").and_then(Value::as_str) {
        Some("left_right") => 1,
        Some("front_back") => 2,
        _ => 0,
    };
    let integrity = parsed
        .get("integrity")
        .and_then(Value::as_float)
        .unwrap_or(1.0);
    let seed = parsed
        .get("seed")
        .and_then(Value::as_integer)
        .unwrap_or_default();
    let options = Placement {
        mirror,
        rotation,
        strict,
        integrity,
        seed: i64::from(seed),
        ignore_entities: false,
    };
    if !place_loaded(region, id, template, pos, &options) {
        return Err(fail("commands.place.template.failed"));
    }
    report(
        region,
        id,
        "commands.place.template.success",
        Some(name),
        pos,
    );
    Ok(())
}

pub(crate) struct Placement {
    pub(crate) mirror: u8,
    pub(crate) rotation: u8,
    pub(crate) strict: bool,
    pub(crate) integrity: f32,
    pub(crate) seed: i64,
    pub(crate) ignore_entities: bool,
}

pub(crate) fn place_loaded(
    region: &mut Region,
    id: PlayerId,
    template: &StructureTemplate,
    pos: BlockPos,
    options: &Placement,
) -> bool {
    let Placement {
        mirror,
        rotation,
        strict,
        integrity,
        seed,
        ignore_entities,
    } = *options;
    let random_seed = || if seed == 0 { region.now_millis() } else { seed };
    let settings = PlaceSettings::new(i32::from(mirror), i32::from(rotation), (0, 0))
        .with_command_settings(strict, integrity, random_seed());
    let random = WorldgenRandom::new(Algorithm::Legacy.new_instance(random_seed()));
    let pos_tuple = (pos.x, pos.y, pos.z);
    let mut level = LiveTemplate {
        region,
        source: id,
        flags: UPDATE_CLIENTS
            | if strict {
                UPDATE_SKIP_ALL_SIDEEFFECTS
            } else {
                0
            },
    };
    if place_in_world(&mut level, template, pos_tuple, &settings, &random).is_none() {
        return false;
    }
    if !ignore_entities {
        for entity in place_entities(template, pos_tuple, mirror as u32, rotation as u32, None) {
            spawn_entity(region, entity, false);
        }
    }
    true
}

pub(super) fn spawn_entity(region: &mut Region, entity: PlacedEntity, finalize: bool) {
    let (x, y, z) = entity.block_pos;
    let chunk = BlockPos::new(x, y, z).chunk();
    if !region.chunks.is_loaded(chunk) {
        return;
    }
    let Tag::Compound(mut fields) = entity.tag else {
        return;
    };
    fields.retain(|(key, _)| key != "Rotation");
    fields.push((
        "Rotation".into(),
        Tag::List(vec![Tag::Float(entity.y_rot), Tag::Float(entity.x_rot)]),
    ));
    let uuid = uuid::Uuid::new_v4().as_u128();
    fields.push((
        "UUID".into(),
        Tag::IntArray([96, 64, 32, 0].map(|shift| (uuid >> shift) as i32).to_vec()),
    ));
    if let Ok(Some(mut rows)) = read_entity_tree(&Tag::Compound(fields), &mut 0) {
        if finalize && !rows.is_empty() {
            let mut root = rows.remove(0).into_entity();
            if let Some(kind) = root.kind.mob().map(|mob| mob.mob_type) {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                finalize_spawn(&mut world, kind, &mut root, SpawnReason::Structure);
            }
            rows.insert(0, root.split());
        }
        region.entities.insert_template_tree(rows);
        region.dirty.mark(chunk);
    }
}

struct LiveTemplate<'a> {
    region: &'a mut Region,
    source: PlayerId,
    flags: u32,
}

impl BlockAccess for LiveTemplate<'_> {
    fn get_block(&self, x: i32, y: i32, z: i32) -> u32 {
        self.region
            .chunks
            .block(BlockPos::new(x, y, z))
            .unwrap_or(blocks::AIR)
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u32) -> bool {
        self.set_block_with_flags(x, y, z, state, self.flags)
    }

    fn set_block_with_flags(&mut self, x: i32, y: i32, z: i32, state: u32, flags: u32) -> bool {
        write_block(
            self.region,
            self.source,
            BlockPos::new(x, y, z),
            state,
            flags,
        )
    }

    fn set_block_entity(&mut self, x: i32, y: i32, z: i32, nbt: &Tag) {
        let pos = BlockPos::new(x, y, z);
        if let Err(error) = crate::region::block_entity_cell::write(self.region, pos, nbt) {
            tracing::debug!(?pos, ?error, "could not install template block entity");
        }
    }

    fn update_neighbors(&mut self, x: i32, y: i32, z: i32, state: u32) {
        let Some(block) = block_of_state(state) else {
            return;
        };
        let effects = {
            let (mut level, ticks) = self.region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.causing(Cause::Command, |world| {
                world.update_neighbors_at(BlockPos::new(x, y, z), block);
            });
            world.into_effects()
        };
        interaction::send_effects(self.region, Some(self.source), &effects);
    }

    fn min_y(&self) -> i32 {
        self.region.chunks.height().min_y()
    }

    fn max_y(&self) -> i32 {
        self.region.chunks.height().max_y()
    }
}
