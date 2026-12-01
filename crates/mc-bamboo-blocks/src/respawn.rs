//! 玩家在自己的重生点上重生时读方块的那一段：官方 `ServerPlayer.findRespawnAndUseSpawnBlock`。
//!
//! - 重生锚：强制点或者还有充能，且这个维度里重生锚能用（`canSetSpawn`）时，在锚周围找站起的
//!   位置（`RespawnAnchorBlock.findStandUpPosition`）；找到、不是强制点、要消耗时扣一格充能。
//!   朝向是面向锚（`RespawnPosAngle.of`）。
//! - 床：这个维度的床规则允许设重生点时，在床边找站起的位置（`AbstractBedBlock.findStandUpPosition`）。
//! - 别的方块：不是强制点就没有；强制点（`/spawnpoint`）的脚和头两格都能重生时落在
//!   `pos + (0.5, 0.1, 0.5)`，朝向照存的。
//!
//! The block-reading part of respawning at a player's own respawn point:
//! vanilla `ServerPlayer.findRespawnAndUseSpawnBlock`.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::BlockAncestor;

use crate::{
    entity::{
        ctx::BlockView,
        mob::villager::{DismountBody, find_safe_dismount_location, find_stand_up_position},
    },
    state::{HORIZONTAL_FACING, RESPAWN_ANCHOR_CHARGES},
    world::World,
};

/// 玩家碰撞箱的高（`EntityTypes.PLAYER` 的 `0.6 x 1.8`）。
///
/// The player's box height (`EntityTypes.PLAYER` is `0.6 x 1.8`).
pub const PLAYER_HEIGHT: f64 = 1.8;

/// 找到的重生位置和朝向。
///
/// A found respawn position and facing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RespawnSpot {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
}

/// `RespawnAnchorBlock.RESPAWN_HORIZONTAL_OFFSETS`。
const HORIZONTAL_OFFSETS: [(i32, i32); 8] = [
    (0, -1),
    (-1, 0),
    (0, 1),
    (1, 0),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

/// `RespawnAnchorBlock.findStandUpPosition(type, level, pos)`：先避开危险方块找一遍，再不避开
/// 找一遍；候选依次是同层的八格、下一层的八格、上一层的八格、正上方。
///
/// `RespawnAnchorBlock.findStandUpPosition(type, level, pos)`: one pass
/// avoiding dangerous blocks, then one without; the candidates are the eight
/// cells around on the same level, one below, one above, then straight up.
pub fn anchor_stand_up_position(
    blocks: &dyn BlockView,
    pos: BlockPos,
    body: DismountBody<'_>,
) -> Option<Vec3> {
    for check_dangerous in [true, false] {
        for dy in [0, -1, 1] {
            for (dx, dz) in HORIZONTAL_OFFSETS {
                let at = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
                if let Some(found) = find_safe_dismount_location(blocks, at, check_dangerous, body)
                {
                    return Some(found);
                }
            }
        }
        if let Some(found) = find_safe_dismount_location(blocks, pos.above(), check_dangerous, body)
        {
            return Some(found);
        }
    }
    None
}

/// `ServerPlayer.RespawnPosAngle.calculateLookAtYaw`：从站起的位置看向方块底面中心的朝向。
///
/// `ServerPlayer.RespawnPosAngle.calculateLookAtYaw`: the yaw looking from the
/// stand-up position at the block's bottom centre.
pub fn look_at_yaw(position: Vec3, towards: BlockPos) -> f32 {
    let bottom = Vec3::new(
        f64::from(towards.x) + 0.5,
        f64::from(towards.y),
        f64::from(towards.z) + 0.5,
    );
    let direction = bottom.subtract(position).normalize();
    // `57.2957763671875` 是字节码常量 `(double)(180.0F / (float)Math.PI)`。
    // `57.2957763671875` is the bytecode constant `(double)(180.0F / (float)Math.PI)`.
    let degrees =
        mc_bamboo_core::mth::atan2(direction.z, direction.x) * 57.295_776_367_187_5 - 90.0;
    mc_bamboo_core::mth::wrap_degrees_f64(degrees) as f32
}

/// `Block.isPossibleToRespawnInThis`：不是固体也不是液体。
///
/// `Block.isPossibleToRespawnInThis`: neither solid nor liquid.
fn possible_to_respawn_in(blocks: &dyn BlockView, pos: BlockPos) -> bool {
    let facts = mc_bamboo_data::state_facts(blocks.block_state(pos).0);
    facts & mc_bamboo_data::facts::SOLID == 0 && facts & mc_bamboo_data::facts::LIQUID == 0
}

/// 官方 `ServerPlayer.findRespawnAndUseSpawnBlock(level, config, consume)`。`world` 是重生点所在
/// 维度的世界，`border` 是那个维度的边界；找不到返回 `None`（调用方照官方回退到世界出生点，
/// 发 `NO_RESPAWN_BLOCK_AVAILABLE`）。重生锚扣充能走 `setBlockAndUpdate`。
///
/// Vanilla `ServerPlayer.findRespawnAndUseSpawnBlock(level, config,
/// consume)`. `world` is the respawn point's dimension and `border` its world
/// border; `None` when nothing is found (the caller falls back to the world
/// spawn and sends `NO_RESPAWN_BLOCK_AVAILABLE`). The anchor's charge is
/// spent through `setBlockAndUpdate`.
pub fn find_respawn(
    world: &mut World,
    pos: BlockPos,
    yaw: f32,
    pitch: f32,
    forced: bool,
    consume: bool,
) -> Option<RespawnSpot> {
    let state = world.block_state(pos);
    let border = world.world_border();
    let body = DismountBody {
        height: PLAYER_HEIGHT,
        player_border: Some(&border),
    };
    if state.is_a(BlockAncestor::RespawnAnchorBlock)
        && (forced || state.get(RESPAWN_ANCHOR_CHARGES) > 0)
        && world.dimension().attributes.respawn_anchor_works
    {
        let found = anchor_stand_up_position(&*world, pos, body);
        if let Some(position) = found {
            if !forced && consume {
                let charges = state.get(RESPAWN_ANCHOR_CHARGES);
                world.set_block_and_update(pos, state.with(RESPAWN_ANCHOR_CHARGES, charges - 1));
            }
            return Some(RespawnSpot {
                position,
                yaw: look_at_yaw(position, pos),
                pitch: 0.0,
            });
        }
        return None;
    }
    if state.is_a(BlockAncestor::AbstractBedBlock)
        && crate::behaviour::building::bed::rule_holds(
            world,
            crate::behaviour::building::bed::bed_rule(world, state).can_set_spawn,
        )
    {
        let facing = state.get(HORIZONTAL_FACING);
        return find_stand_up_position(&*world, pos, facing, yaw, body).map(|position| {
            RespawnSpot {
                position,
                yaw: look_at_yaw(position, pos),
                pitch: 0.0,
            }
        });
    }
    if !forced {
        return None;
    }
    (possible_to_respawn_in(&*world, pos) && possible_to_respawn_in(&*world, pos.above())).then(
        || RespawnSpot {
            position: Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.1,
                f64::from(pos.z) + 0.5,
            ),
            yaw,
            pitch,
        },
    )
}
