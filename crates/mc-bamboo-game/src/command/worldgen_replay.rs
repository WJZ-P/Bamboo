//! 通过正式命令入口执行固定世界夹具，收集可比较的结果。
//!
//! Replay fixed worlds through the command entry point and collect comparable results.

use mc_bamboo_command::permission;
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::{block_of_state, poi::POI_TYPES};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    packet::play::{ClientInformation, GameMode},
    text::Component,
};
use mc_bamboo_world::{MIN_Y, WORLD_HEIGHT, flat, store::ChunkStore};
use serde_json::{Value, json};

use crate::{
    chat::oracle_feedback,
    global::Global,
    inbound::PlayerId,
    player::Player,
    region::{Region, block_entity_cell},
    world_options::{LevelType, WorldGenConfig},
};

/// 在指定种子、坐标和地形配置下执行一条世界生成命令。
///
/// Run one world-generation command with the supplied seed, source and terrain preset.
pub fn replay_worldgen_command(seed: i64, is_flat: bool, origin: [f64; 3], line: &str) -> Value {
    let mut global = Global::default();
    global.world_gen = WorldGenConfig {
        seed,
        level_type: if is_flat {
            LevelType::Flat
        } else {
            LevelType::Normal
        },
        ..WorldGenConfig::default()
    };
    let mut region = Region::new(2, 2, false);
    if !is_flat {
        region.chunks = ChunkStore::loaded();
    }
    region.random = mc_bamboo_blocks::random::LevelRandom::new(48152);
    global.publish(&mut region);
    let id = PlayerId(1);
    let [x, y, z] = origin;
    let mut player = Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Kitten".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(x, y, z),
    );
    player.permission_level = permission::GAMEMASTERS;
    region.insert_player(player);
    if line.starts_with("locate poi ") {
        for i in 0..POI_TYPES.len() as i32 {
            for pos in [
                BlockPos::new(6 + i * 4, -58 + i % 4 * 8, 13 + i % 3 * 8),
                BlockPos::new(-17 - i * 4, 44, -24),
            ] {
                if !region.poi.is_chunk_loaded(pos.chunk()) {
                    region.poi.install_chunk(pos.chunk(), None);
                }
                region.poi.add(pos, i as u8);
            }
        }
    }

    super::feedback::take_result();
    let before = oracle_feedback::len();
    super::on_command_public(&mut global, &mut region, id, line);
    let value = super::feedback::take_result();
    let feedback = oracle_feedback::from(before);
    let messages: Vec<_> = feedback.iter().map(super::decompose_component).collect();
    let mut style = Vec::new();
    for component in &feedback {
        coordinates_style(component.tag(), &mut style);
    }
    let mut report = json!({
        "value": value.unwrap_or(0),
        "success": value.is_some(),
        "feedback": messages,
        "coordinates_style": style,
    });
    if line.starts_with("place ") {
        let (blocks, entities) = block_changes(&region);
        report["blocks"] = json!(blocks);
        report["block_entities"] = json!(entities);
    }
    if line.starts_with("fillbiome ") {
        report["biomes"] = json!(biomes(&region));
    }
    report
}

fn coordinates_style(tag: &Tag, out: &mut Vec<String>) {
    if let Tag::Compound(fields) = tag {
        let field = |name| {
            fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        if let Some(Tag::Compound(click)) = field("click_event")
            && let Some((_, Tag::String(command))) = click.iter().find(|(key, _)| key == "command")
            && command.starts_with("/tp @s ")
        {
            if let Some(Tag::String(color)) = field("color") {
                out.push(color.clone());
            }
            if let Some((_, Tag::String(action))) = click.iter().find(|(key, _)| key == "action") {
                out.push(action.clone());
            }
            out.push(command.clone());
            if let Some(Tag::Compound(hover)) = field("hover_event") {
                if let Some((_, Tag::String(action))) =
                    hover.iter().find(|(key, _)| key == "action")
                {
                    out.push(action.clone());
                }
                if let Some((_, text)) = hover.iter().find(|(key, _)| key == "value") {
                    out.push(super::decompose_component(&Component::trusted(
                        text.clone(),
                    )));
                }
            }
        }
        for (_, value) in fields {
            coordinates_style(value, out);
        }
    } else if let Tag::List(items) = tag {
        for item in items {
            coordinates_style(item, out);
        }
    }
}

type BlockChanges = (Vec<(i64, u32)>, Vec<(i64, String)>);

fn block_changes(region: &Region) -> BlockChanges {
    let original = flat::generate_chunk();
    let mut blocks = Vec::new();
    let mut entities = Vec::new();
    for (pos, chunk) in region.chunks.edited_chunks() {
        for y in MIN_Y..MIN_Y + WORLD_HEIGHT {
            for z in 0..16 {
                for x in 0..16 {
                    let state = chunk.block(x, y, z);
                    if state == original.block(x, y, z) {
                        continue;
                    }
                    let cell = BlockPos::new((pos.x << 4) + x as i32, y, (pos.z << 4) + z as i32);
                    blocks.push((cell.pack(), state));
                    if block_of_state(state).is_some_and(|block| block.block_entity_type.is_some())
                    {
                        let nbt = match block_entity_cell::read(region, cell) {
                            Ok(tag) => tag.to_snbt(),
                            Err(error) => format!("unreadable {error:?}"),
                        };
                        entities.push((cell.pack(), nbt));
                    }
                }
            }
        }
    }
    blocks.sort_unstable_by_key(|entry| entry.0);
    entities.sort_unstable_by_key(|entry| entry.0);
    (blocks, entities)
}

fn biomes(region: &Region) -> Vec<u32> {
    let mut biomes = Vec::new();
    for z in -1..=1 {
        for x in -1..=1 {
            let chunk = region.chunks.chunk(ChunkPos::new(x, z));
            for y in (MIN_Y..MIN_Y + WORLD_HEIGHT).step_by(4) {
                for qz in 0..4 {
                    for qx in 0..4 {
                        biomes.push(chunk.biome_at(qx * 4, y, qz * 4));
                    }
                }
            }
        }
    }
    biomes
}
