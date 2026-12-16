//! 结构与拼图编辑器共用的方块实体存档及客户端数据。
//!
//! Saved and client block entity data for the structure and jigsaw editors.

use mc_bamboo_blocks::{
    BlockState,
    archive::{
        Resaved, resave_additional,
        tag::{bool_or, float_or, int_or, long_or, string_or},
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction};
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::cursor::parse_identifier,
    packet::play::{JigsawBlockUpdate, StructureBlockUpdate, StructureMode, StructureUpdateType},
    text::Component,
};
use mc_bamboo_storage::chunk_nbt::field;
use mc_bamboo_world::chunk::Chunk;

use crate::{
    inbound::PlayerId,
    region::{Region, block_entity_cell},
};

pub(crate) fn additional(name: &str, state: BlockState, raw: Option<&Tag>) -> Option<Resaved> {
    // 新放下的方块走构造器。只有读存档时才用 loadAdditional 的缺省模式和关节。
    // Newly placed blocks use the constructor mode and joint. Disk input uses loadAdditional.
    let initial = match (name, raw) {
        ("minecraft:structure_block", None) => Tag::Compound(vec![(
            "mode".into(),
            Tag::String(state.property_text("mode")?.to_ascii_uppercase()),
        )]),
        ("minecraft:jigsaw", None) => {
            Tag::Compound(vec![("joint".into(), Tag::String("rollable".into()))])
        }
        // `TestBlockEntity` 的构造器从方块状态取模式。
        // The `TestBlockEntity` constructor takes the mode from the block state.
        ("minecraft:test_block", None) => Tag::Compound(vec![(
            "mode".into(),
            Tag::String(state.property_text("mode")?.to_owned()),
        )]),
        _ => Tag::Compound(Vec::new()),
    };
    let mut saved = resave_additional(name, state, raw.unwrap_or(&initial))?;
    if name == "minecraft:structure_block"
        && let Some(raw) = raw
    {
        for (k, v) in &mut saved.fields {
            if (OFFSET.contains(&k.as_str()) || SIZE.contains(&k.as_str()))
                && let Some(Tag::Int(n)) = field(raw, k)
            {
                *v = Tag::Int(*n)
            }
        }
    }
    Some(saved)
}

/// 只在载入外部 NBT 时限幅，角点检测得到的大小可以超过界面限制。
/// Clamp external NBT on load. A size detected from corners can exceed editor limits.
pub(crate) fn normalize(tag: &mut Tag, state: BlockState) -> String {
    let Some(saved) = resave_additional("minecraft:structure_block", state, tag) else {
        return "data".into();
    };
    for (k, v) in saved.fields {
        set(tag, &k, v);
    }
    let name = string_or(tag, "name")
        .filter(|s| !s.is_empty())
        .and_then(|s| parse_identifier(s).ok())
        .unwrap_or_default();
    set(tag, "name", Tag::String(name));
    string_or(tag, "mode")
        .unwrap_or("DATA")
        .to_ascii_lowercase()
}

pub(crate) fn update_bytes(chunk: &Chunk, pos: BlockPos, kind: i32) -> Option<Vec<u8>> {
    let name = match kind {
        kinds::STRUCTURE_BLOCK => "minecraft:structure_block",
        kinds::JIGSAW => "minecraft:jigsaw",
        // 两种测试方块的 `getUpdateTag` 也是 `saveCustomOnly`。
        // Both test blocks' `getUpdateTag` is `saveCustomOnly` too.
        kinds::TEST_BLOCK => "minecraft:test_block",
        kinds::TEST_INSTANCE_BLOCK => "minecraft:test_instance_block",
        _ => return None,
    };
    let x = (pos.x & 15) as usize;
    let z = (pos.z & 15) as usize;
    let raw = chunk.preserved_block_entity(x, pos.y, z);
    let fields = additional(name, BlockState(chunk.block(x, pos.y, z)), raw)?.fields;
    let mut bytes = Vec::new();
    Tag::Compound(fields).write_network(&mut bytes);
    Some(bytes)
}

fn allowed(region: &Region, player: PlayerId) -> bool {
    region
        .players
        .get(&player)
        .is_some_and(|player| crate::command_block::player_can_use(player))
}

fn edit_jigsaw(region: &mut Region, player: PlayerId, edit: JigsawBlockUpdate) {
    if !allowed(region, player)
        || block_entity_cell::type_name(region, edit.pos) != Some("minecraft:jigsaw")
    {
        return;
    }
    let Ok(mut tag) = block_entity_cell::read(region, edit.pos) else {
        return;
    };
    for (key, value) in [
        ("name", Tag::String(edit.name)),
        ("target", Tag::String(edit.target)),
        ("pool", Tag::String(edit.pool)),
        ("final_state", Tag::String(edit.final_state)),
        (
            "joint",
            Tag::String(
                if edit.joint_rollable {
                    "rollable"
                } else {
                    "aligned"
                }
                .into(),
            ),
        ),
        ("placement_priority", Tag::Int(edit.placement_priority)),
        ("selection_priority", Tag::Int(edit.selection_priority)),
    ] {
        set(&mut tag, key, value)
    }
    let _ = block_entity_cell::set_data(region, edit.pos, &tag);
}

fn jigsaw_layout(
    region: &Region,
    pos: BlockPos,
    levels: i32,
) -> Option<(
    BlockPos,
    mc_bamboo_worldgen::structure::jigsaw::StructurePieces,
)> {
    let state = BlockState(region.chunks.block(pos)?);
    let (front, _) = state.property_text("orientation")?.split_once('_')?;
    let direction = Direction::ALL.into_iter().find(|d| d.name() == front)?;
    let tag = block_entity_cell::read(region, pos).ok()?;
    let origin = pos.relative(direction);
    let layout = crate::command::place::plan_jigsaw(
        region,
        string_or(&tag, "pool")?,
        string_or(&tag, "target")?,
        levels,
        origin,
    )
    .ok()?;
    Some((origin, layout))
}

mod schedule;
pub(crate) use schedule::{
    Area, DeferredCommand, Entry, Queue, Request, Task, defer_place, defer_spread, generate,
    set_jigsaw, set_structure, signal,
};

const OFFSET: [&str; 3] = ["posX", "posY", "posZ"];
const SIZE: [&str; 3] = ["sizeX", "sizeY", "sizeZ"];
const MIRRORS: [&str; 3] = ["NONE", "LEFT_RIGHT", "FRONT_BACK"];
const ROTATIONS: [&str; 4] = [
    "NONE",
    "CLOCKWISE_90",
    "CLOCKWISE_180",
    "COUNTERCLOCKWISE_90",
];

fn set(tag: &mut Tag, key: &str, value: Tag) {
    if let Tag::Compound(entries) = tag {
        if let Some((_, old)) = entries.iter_mut().find(|(k, _)| k == key) {
            *old = value;
        } else {
            entries.push((key.into(), value));
        }
    }
}

fn coords(tag: &Tag, keys: [&str; 3]) -> [i32; 3] {
    keys.map(|key| int_or(tag, key, 0))
}

fn set_coords(tag: &mut Tag, keys: [&str; 3], values: [i32; 3]) {
    for (key, value) in keys.into_iter().zip(values) {
        set(tag, key, Tag::Int(value))
    }
}

fn record(region: &Region, pos: BlockPos) -> Option<Tag> {
    (block_entity_cell::type_name(region, pos) == Some("minecraft:structure_block"))
        .then(|| block_entity_cell::read(region, pos).ok())
        .flatten()
}

fn store(region: &mut Region, pos: BlockPos, tag: &Tag) {
    if region.chunks.set_preserved_block_entity(pos, tag.clone()) {
        region.dirty.mark(pos.chunk());
        region.block_changes.changed.push(pos);
    }
}

pub(crate) fn message(region: &mut Region, player: PlayerId, key: &str, arg: Option<&str>) {
    let content = Component::translate(
        format!("structure_block.{key}"),
        arg.into_iter().map(Into::into),
    );
    crate::chat::send_system_message(region, player, &content, false);
}

pub(crate) fn placed(region: &mut Region, pos: BlockPos, player: Option<PlayerId>) {
    if let Some(mut tag) = record(region, pos)
        && let Some(placer) = player.and_then(|id| region.players.get(&id))
    {
        set(&mut tag, "author", Tag::String(placer.name.clone()));
        store(region, pos, &tag);
    }
}

fn edit_structure(region: &mut Region, player: PlayerId, edit: StructureBlockUpdate) {
    if !allowed(region, player) {
        return;
    }
    let pos = edit.pos;
    let Some(mut tag) = record(region, pos) else {
        return;
    };
    let mode = edit.mode.serialized_name();
    sync_mode(region, pos, mode);
    let name = (!edit.name.is_empty())
        .then(|| parse_identifier(&edit.name).ok())
        .flatten();
    for (key, value) in [
        ("name", name.as_deref().unwrap_or("")),
        ("metadata", &edit.data),
        ("mode", &mode.to_ascii_uppercase()),
        ("mirror", MIRRORS[usize::from(edit.mirror)]),
        ("rotation", ROTATIONS[usize::from(edit.rotation)]),
    ] {
        set(&mut tag, key, Tag::String(value.to_owned()))
    }
    for (key, value) in [
        ("ignoreEntities", edit.ignore_entities),
        ("strict", edit.strict),
        ("showair", edit.show_air),
        ("showboundingbox", edit.show_bounding_box),
    ] {
        set(&mut tag, key, Tag::Byte(i8::from(value)));
    }
    set_coords(&mut tag, OFFSET, edit.offset);
    set_coords(&mut tag, SIZE, edit.size);
    set(&mut tag, "integrity", Tag::Float(edit.integrity));
    set(&mut tag, "seed", Tag::Long(edit.seed));
    store(region, pos, &tag);
    let Some(name) = name else {
        message(region, player, "invalid_structure_name", Some(&edit.name));
        return;
    };
    match edit.update_type {
        StructureUpdateType::UpdateData => {}
        StructureUpdateType::SaveArea => {
            if edit.mode != StructureMode::Save || !save(region, pos, &tag, &name, Some(player)) {
                message(region, player, "save_failure", Some(&name));
            }
        }
        StructureUpdateType::LoadArea => {
            let result = if edit.mode == StructureMode::Load {
                load(region, pos, &mut tag, &name, Some(player))
            } else {
                "load_not_found"
            };
            message(region, player, result, Some(&name));
        }
        StructureUpdateType::ScanArea => {
            if edit.mode == StructureMode::Save && detect(region, pos, &mut tag, &name) {
                message(region, player, "size_success", Some(&name))
            } else {
                message(region, player, "size_failure", None)
            }
        }
    }
}

pub(crate) fn sync_mode(region: &mut Region, pos: BlockPos, mode: &str) {
    if let Some(state) = region.chunks.block(pos).map(BlockState)
        && state.is(mc_bamboo_data::blocks::STRUCTURE_BLOCK)
        && let Some(next) = state.try_with_text("mode", mode)
        && state != next
    {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block(pos, next, mc_bamboo_blocks::world::UPDATE_CLIENTS);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }
}

fn detect(region: &mut Region, pos: BlockPos, tag: &mut Tag, name: &str) -> bool {
    let mut bounds: Option<([i32; 3], [i32; 3])> = None;
    let mut count = 0;
    for cx in (pos.x - 80) >> 4..=(pos.x + 80) >> 4 {
        for cz in (pos.z - 80) >> 4..=(pos.z + 80) >> 4 {
            let chunk_pos = ChunkPos::new(cx, cz);
            if !region.chunks.is_loaded(chunk_pos) {
                continue;
            }
            let chunk = region.chunks.chunk(chunk_pos);
            for entity in chunk
                .block_entities()
                .filter(|e| e.kind == kinds::STRUCTURE_BLOCK)
            {
                let p = [
                    cx * 16 + entity.x as i32,
                    entity.y,
                    cz * 16 + entity.z as i32,
                ];
                if (p[0] - pos.x).abs() > 80 || (p[2] - pos.z).abs() > 80 {
                    continue;
                }
                let Some(raw) = chunk.preserved_block_entity(entity.x, entity.y, entity.z) else {
                    continue;
                };
                if string_or(raw, "mode") != Some("CORNER") || string_or(raw, "name") != Some(name)
                {
                    continue;
                }
                let (lo, hi) = bounds.get_or_insert((p, p));
                for i in 0..3 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
                count += 1;
            }
        }
    }
    let Some((mut lo, mut hi)) = bounds else {
        return false;
    };
    let here = [pos.x, pos.y, pos.z];
    if count == 1 {
        for i in 0..3 {
            lo[i] = lo[i].min(here[i]);
            hi[i] = hi[i].max(here[i]);
        }
    }
    let size = std::array::from_fn(|i| hi[i] - lo[i] - 1);
    if size.iter().any(|&n| n < 1) {
        return false;
    }
    set_coords(tag, OFFSET, std::array::from_fn(|i| lo[i] - here[i] + 1));
    set_coords(tag, SIZE, size);
    store(region, pos, tag);
    true
}

fn origin(pos: BlockPos, tag: &Tag) -> BlockPos {
    let [x, y, z] = coords(tag, OFFSET);
    pos.offset(x, y, z)
}

fn save(region: &Region, pos: BlockPos, tag: &Tag, name: &str, player: Option<PlayerId>) -> bool {
    let size = coords(tag, SIZE);
    let template = if size.contains(&0)
        && let Some(existing) = region.global.templates.get(name)
    {
        match existing {
            crate::structure_template::TemplateRef::Shared(t, _) => t,
            crate::structure_template::TemplateRef::Builtin(t) => std::sync::Arc::new((*t).clone()),
        }
    } else {
        let Some(t) = crate::structure_template::fill_from_world(
            region,
            origin(pos, tag),
            size,
            !bool_or(tag, "ignoreEntities", true),
        ) else {
            return false;
        };
        t
    };
    region.global.templates.save(
        name,
        template,
        string_or(tag, "author").unwrap_or_default().to_owned(),
        player,
    )
}

fn load(
    region: &mut Region,
    pos: BlockPos,
    tag: &mut Tag,
    name: &str,
    player: Option<PlayerId>,
) -> &'static str {
    let Some(found) = region.global.templates.get(name) else {
        return "load_not_found";
    };
    let template = found.template();
    let (x, y, z) = template.size;
    let same = coords(tag, SIZE) == [x, y, z];
    set_coords(tag, SIZE, [x, y, z]);
    set(tag, "author", Tag::String(found.author().into()));
    store(region, pos, tag);
    if player.is_some() && !same {
        return "load_prepare";
    }
    let options = crate::command::place::Placement {
        mirror: MIRRORS
            .iter()
            .position(|s| Some(*s) == string_or(tag, "mirror"))
            .unwrap_or(0) as u8,
        rotation: ROTATIONS
            .iter()
            .position(|s| Some(*s) == string_or(tag, "rotation"))
            .unwrap_or(0) as u8,
        seed: long_or(tag, "seed", 0),
        ignore_entities: bool_or(tag, "ignoreEntities", true),
        strict: bool_or(tag, "strict", false),
        integrity: float_or(tag, "integrity", 1.0).clamp(0.0, 1.0),
    };
    crate::command::place::place_loaded(
        region,
        player.unwrap_or(crate::command::console::SOURCE),
        template,
        origin(pos, tag),
        &options,
    );
    "load_success"
}

fn apply_signal(region: &mut Region, pos: BlockPos, powered: bool) {
    let Some(mut tag) = record(region, pos) else {
        return;
    };
    if bool_or(&tag, "powered", false) == powered {
        return;
    }
    set(&mut tag, "powered", Tag::Byte(i8::from(powered)));
    store(region, pos, &tag);
    if !powered {
        return;
    }
    let Some(name) = string_or(&tag, "name")
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
    else {
        return;
    };
    match string_or(&tag, "mode") {
        Some("SAVE") => {
            save(region, pos, &tag, &name, None);
        }
        Some("LOAD") => {
            load(region, pos, &mut tag, &name, None);
        }
        Some("CORNER") => region.global.templates.remove(&name),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::Scene;
    use mc_bamboo_data::blocks;

    fn edit(
        pos: BlockPos,
        mode: StructureMode,
        update_type: StructureUpdateType,
    ) -> StructureBlockUpdate {
        StructureBlockUpdate {
            pos,
            mode,
            update_type,
            name: "sample:box".into(),
            offset: [1, 0, 0],
            size: [1, 1, 1],
            mirror: 0,
            rotation: 0,
            data: String::new(),
            ignore_entities: true,
            show_air: false,
            show_bounding_box: true,
            strict: false,
            integrity: 1.0,
            seed: 4,
        }
    }

    #[test]
    fn detect_keeps_distant_corners_and_an_unauthorized_edit_is_ignored() {
        let mut scene = Scene::new(&[("Builder", 2), ("Guest", 0)]);
        let op = scene.id(0);
        let guest = scene.id(1);
        let start = BlockPos::new(0, -60, 0);
        let end = start.offset(64, 4, 5);
        scene.run("setblock 0 -60 0 structure_block");
        scene.run("setblock 64 -56 5 structure_block");
        set_structure(
            &mut scene.region,
            guest,
            edit(end, StructureMode::Corner, StructureUpdateType::UpdateData),
        );
        assert_eq!(
            string_or(&record(&scene.region, end).unwrap(), "mode"),
            Some("LOAD")
        );
        set_structure(
            &mut scene.region,
            op,
            edit(end, StructureMode::Corner, StructureUpdateType::UpdateData),
        );
        set_structure(
            &mut scene.region,
            op,
            edit(start, StructureMode::Save, StructureUpdateType::ScanArea),
        );
        let result = record(&scene.region, start).unwrap();
        assert_eq!(coords(&result, OFFSET), [1, 1, 1]);
        assert_eq!(coords(&result, SIZE), [63, 3, 4]);
    }

    #[test]
    fn redstone_saves_once_and_corner_unloads_the_memory_copy() {
        let mut scene = Scene::new(&[("Builder", 2)]);
        let op = scene.id(0);
        let start = BlockPos::new(0, -60, 0);
        let target = start.offset(5, 0, 0);
        scene.run("setblock 0 -60 0 structure_block");
        scene.run("setblock 1 -60 0 stone");
        scene.run("setblock 5 -60 0 structure_block");
        set_structure(
            &mut scene.region,
            op,
            edit(start, StructureMode::Save, StructureUpdateType::UpdateData),
        );
        set_structure(
            &mut scene.region,
            op,
            edit(target, StructureMode::Load, StructureUpdateType::UpdateData),
        );
        scene.run("setblock -1 -60 0 redstone_block");
        scene.run("setblock 1 -60 0 gold_block");
        scene.run("setblock 4 -60 0 redstone_block");
        assert_eq!(
            scene.region.chunks.block(target.offset(1, 0, 0)),
            Some(blocks::STONE)
        );
        scene.run("place template sample:box 8 -60 0");
        assert_eq!(
            scene.region.chunks.block(start.offset(8, 0, 0)),
            Some(blocks::STONE)
        );
        set_structure(
            &mut scene.region,
            op,
            edit(
                start,
                StructureMode::Corner,
                StructureUpdateType::UpdateData,
            ),
        );
        scene.run("setblock -1 -60 0 air");
        scene.run("setblock -1 -60 0 redstone_block");
        assert!(scene.region.global.templates.get("sample:box").is_none());
    }
}
