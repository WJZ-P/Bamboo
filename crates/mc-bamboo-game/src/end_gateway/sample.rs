//! 对拍使用的稀疏末地布局。 / Sparse End terrain for the gateway comparison.

use std::collections::BTreeMap;

use mc_bamboo_blocks::archive::{create_block_entity, write_block_entity_additional};
use mc_bamboo_nbt::{Tag, snbt::parse_snbt};
use mc_bamboo_worldgen::feature::end_gateway::for_each_block;
use serde_json::{Value, json};

use super::*;

const TYPE: &str = "minecraft:end_gateway";

/// 对拍中可故意改坏的行为。 / Behaviors the oracle can deliberately break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GatewayBreak {
    /// 不生成兜底小岛。 / Skip the fallback island.
    SkipIsland,
    /// 出口允许落在中心列和基岩。 / Allow the exit column and bedrock.
    AllowBedrock,
}

struct Terrain {
    blocks: BTreeMap<BlockPos, BlockState>,
    writes: Vec<Value>,
    min_y: i32,
}

impl Terrain {
    fn state(&self, pos: BlockPos) -> BlockState {
        self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR)
    }

    fn section_top(&self, chunk: ChunkPos) -> Option<i32> {
        self.blocks
            .iter()
            .filter(|(pos, state)| pos.chunk() == chunk && !state.is_air())
            .map(|(pos, _)| pos.y | 15)
            .max()
    }

    fn highest(&self, origin: BlockPos, radius: i32, force: bool) -> BlockPos {
        tallest_block(
            origin,
            radius,
            force,
            self.min_y,
            |x, z| {
                self.blocks
                    .iter()
                    .filter(|(pos, state)| pos.x == x && pos.z == z && !state.is_air())
                    .map(|(pos, _)| pos.y + 1)
                    .max()
                    .unwrap_or(self.min_y)
            },
            |pos| self.state(pos),
            |_, state| state.is_collision_shape_full_block(),
        )
    }

    fn write(&mut self, (x, y, z): (i32, i32, i32), state: u32) {
        let block = BlockState(state);
        self.blocks.insert(BlockPos::new(x, y, z), block);
        self.writes.push(json!([x, y, z, block.block().name, 3]));
    }

    fn resolve(
        &mut self,
        entry: BlockPos,
        gateway: &mut EndGatewayBlockEntity,
        in_end: bool,
        broken: Option<GatewayBreak>,
    ) -> (Option<Vec3>, Option<BlockPos>) {
        let (known, exact) = gateway.exit();
        let mut created = None;
        let exit = if let Some(known) = known {
            known
        } else if in_end {
            let point = tentative_exit(entry, |chunk| Some(self.section_top(chunk).is_none()))
                .expect("所有样例区块都在");
            let candidate = ChunkPos::containing(point.x, point.z);
            let spawn = self.section_top(candidate).and_then(|top| {
                valid_spawn(
                    candidate,
                    top,
                    |pos| self.state(pos),
                    |_, state| state.is_collision_shape_full_block(),
                )
            });
            let origin = spawn.unwrap_or_else(|| fallback_island(point));
            if spawn.is_none() && broken != Some(GatewayBreak::SkipIsland) {
                island_blocks(origin, |pos, state| self.write(pos, state));
            }
            let exit = self.highest(origin, 16, true).offset(0, 10, 0);
            for_each_block((exit.x, exit.y, exit.z), |pos, state| {
                self.write(pos, state)
            });
            gateway.set_exit(exit, exact);
            created = Some(exit);
            exit
        } else {
            return (None, None);
        };
        let at = if exact {
            exit
        } else {
            self.highest(
                exit.offset(0, 2, 0),
                5,
                broken == Some(GatewayBreak::AllowBedrock),
            )
            .above()
        };
        (
            Some(Vec3::new(
                f64::from(at.x) + 0.5,
                f64::from(at.y),
                f64::from(at.z) + 0.5,
            )),
            created,
        )
    }
}

fn tag_text(mut fields: Vec<(String, Tag)>) -> String {
    fields.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Tag::Compound(fields).to_snbt()
}

fn point(pos: Option<Vec3>) -> Value {
    pos.map_or(Value::Null, |pos| json!([pos.x, pos.y, pos.z]))
}

/// 在相同的布局上重放折跃门搜索、所有写入和读盘后的再次传送。
///
/// Replay gateway search, each block write and the second trip after loading the save.
pub fn replay_end_gateway(case: &Value, broken: Option<GatewayBreak>) -> Result<Value, String> {
    let [x, y, z]: [i32; 3] =
        serde_json::from_value(case["entry"].clone()).map_err(|error| error.to_string())?;
    let entry = BlockPos::new(x, y, z);
    let in_end = case["end"].as_bool().ok_or("expected end dimension flag")?;
    let input = parse_snbt(case["inputTag"].as_str().ok_or("expected input SNBT")?)
        .map_err(|error| error.to_string())?;
    type Write = (i32, i32, i32, String, i32);
    let cells: Vec<Write> =
        serde_json::from_value(case["terrain"].clone()).map_err(|error| error.to_string())?;
    let mut terrain = Terrain {
        blocks: BTreeMap::new(),
        writes: Vec::new(),
        min_y: if in_end { 0 } else { -64 },
    };
    for (x, y, z, name, _) in cells {
        let state =
            mc_bamboo_data::block_by_name(&name).ok_or_else(|| format!("unknown block {name}"))?;
        terrain
            .blocks
            .insert(BlockPos::new(x, y, z), BlockState(state.default_state));
    }
    let mut gateway = EndGatewayBlockEntity::read(entry, &input);
    let loaded = tag_text(gateway.additional());
    let (landing, created) = terrain.resolve(entry, &mut gateway, in_end, broken);
    let writes = std::mem::take(&mut terrain.writes);
    let saved = write_block_entity_additional(&gateway).map_err(|error| error.to_string())?;
    let entry_tag = tag_text(saved.clone());
    let mut copy = create_block_entity(
        TYPE,
        entry,
        BlockState(blocks::END_GATEWAY),
        &Tag::Compound(saved),
    )
    .map_err(|error| error.to_string())?
    .ok_or("gateway missing from archive factory")?;
    let copy = copy
        .as_any_mut()
        .downcast_mut::<EndGatewayBlockEntity>()
        .ok_or("incorrect archive factory type")?;
    let (round_trip, _) = terrain.resolve(entry, copy, in_end, broken);
    let returning: Vec<_> = created
        .into_iter()
        .map(|exit| {
            let mut gateway = EndGatewayBlockEntity::new(exit);
            gateway.set_exit(entry, false);
            json!({
                "pos": [exit.x, exit.y, exit.z],
                "tag": tag_text(gateway.additional()),
            })
        })
        .collect();
    Ok(json!({
        "loadedTag": loaded,
        "landing": point(landing),
        "writes": writes,
        "entryTag": entry_tag,
        "returning": returning,
        "roundTrip": point(round_trip),
        "roundTripWrites": terrain.writes,
        "roundTripTag": tag_text(copy.additional()),
    }))
}
