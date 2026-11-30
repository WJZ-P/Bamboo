//! 官方 `DedicatedServer.isUnderSpawnProtection`：世界出生点周围不让非管理员动方块。
//!
//! 半径来自 `server.properties` 的 `spawn-protection`。接进来的调用点：开始挖方块
//! （`ServerPlayerGameMode.handleBlockBreakAction`）、对着方块右键
//! （`ServerGamePacketListenerImpl.handleUseItemOn`）、玩家踩农田和海龟蛋
//! （`FarmlandBlock.fallOn`、`TurtleEggBlock.canDestroyEgg`）、左键盔甲架和挂饰实体
//! （`ArmorStand` / `BlockAttachedEntity.skipAttackInteraction`）；方块层经
//! `Level::spawn_protected` 读它（`ServerLevel.mayInteract`：桶、玻璃瓶、刷怪蛋的射线落点，
//! 玩家射出的弹射物 `Projectile.mayInteract`）。
//!
//! Official `DedicatedServer.isUnderSpawnProtection`: non-operators cannot change
//! blocks around the world spawn. The radius comes from `spawn-protection` in
//! `server.properties`. Wired call sites: starting to break a block, using an item
//! on a block, players trampling farmland and turtle eggs, and left-clicking armor
//! stands and block-attached entities; block logic reads it through
//! `Level::spawn_protected` (`ServerLevel.mayInteract`: the ray targets of buckets,
//! glass bottles and spawn eggs, and player projectiles' `Projectile.mayInteract`).

use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::{
    packet::play::SystemChat,
    text::{Color, Component},
};
use mc_bamboo_world::store::ChunkStore;

use std::collections::BTreeMap;

use crate::{global::GlobalView, inbound::PlayerId, player::Player, region::Region};

/// 这名玩家在 `pos` 是否受出生点保护。Bamboo 只有主世界，官方的维度判断恒为真。
///
/// 顺序照官方：OP 名单为空时不保护；玩家是 OP 时不保护；半径不大于 0 时不保护；
/// 否则按到出生点的切比雪夫距离（只看 X、Z）和半径比较。
///
/// Whether `pos` is spawn protected for this player. Bamboo only has the overworld,
/// so vanilla's dimension check always passes. Order follows vanilla: no protection
/// with an empty op list, for an operator, or with a radius of 0 or less; otherwise
/// compare the Chebyshev distance to the spawn (X and Z only) with the radius.
pub(crate) fn protects(region: &Region, id: PlayerId, pos: BlockPos) -> bool {
    protects_in(&region.chunks, &region.global, &region.players, id, pos)
}

/// [`protects`] 的拆开版本：方块层的 `RegionLevel` 只借得到区块、快照和玩家表。
///
/// [`protects`] split up: the block layer's `RegionLevel` only borrows the chunks, the
/// snapshot and the player table.
pub(crate) fn protects_in(
    chunks: &ChunkStore,
    global: &GlobalView,
    players: &BTreeMap<PlayerId, Player>,
    id: PlayerId,
    pos: BlockPos,
) -> bool {
    let is_op = players.get(&id).is_some_and(|player| player.is_op);
    under_protection(
        global.has_ops,
        is_op,
        global.properties.spawn_protection,
        // `DedicatedServer.isUnderSpawnProtection` 读 `level.getRespawnData()`，即按世界边界
        // 调整过的出生点。
        // `DedicatedServer.isUnderSpawnProtection` reads `level.getRespawnData()`, the spawn
        // adjusted to the world border.
        crate::spawn_landing::border_adjusted_spawn(chunks, &global.world_border, global.spawn).pos,
        pos,
    )
}

fn under_protection(
    has_ops: bool,
    is_op: bool,
    radius: i32,
    spawn: BlockPos,
    pos: BlockPos,
) -> bool {
    if !has_ops || is_op || radius <= 0 {
        return false;
    }
    // `Mth.abs(int)` 就是 `Math.abs`，`Integer.MIN_VALUE` 保持不变。
    // `Mth.abs(int)` is `Math.abs`, which leaves `Integer.MIN_VALUE` unchanged.
    let dx = pos.x.wrapping_sub(spawn.x).wrapping_abs();
    let dz = pos.z.wrapping_sub(spawn.z).wrapping_abs();
    dx.max(dz) <= radius
}

/// 官方 `ServerPlayer.sendSpawnProtectionMessage`：快捷栏上方的红字
/// `build.spawn_protection`，参数是 `BlockPos.toShortString()`。
///
/// Official `ServerPlayer.sendSpawnProtectionMessage`: the red overlay
/// `build.spawn_protection` with `BlockPos.toShortString()` as its argument.
pub(crate) fn send_message(region: &mut Region, id: PlayerId, pos: BlockPos) {
    let short = format!("{}, {}, {}", pos.x, pos.y, pos.z);
    let content = Component::translate("build.spawn_protection", [Component::text(short).into()])
        .color(Color::Red);
    region.links.send(
        id,
        &SystemChat {
            content: &content,
            overlay: true,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAWN: BlockPos = BlockPos::new(8, 64, 8);

    #[test]
    fn radius_is_a_square_on_x_and_z() {
        assert!(under_protection(
            true,
            false,
            16,
            SPAWN,
            BlockPos::new(24, 300, -8)
        ));
        assert!(!under_protection(
            true,
            false,
            16,
            SPAWN,
            BlockPos::new(25, 64, 8)
        ));
        assert!(!under_protection(
            true,
            false,
            16,
            SPAWN,
            BlockPos::new(8, 64, -9)
        ));
    }

    #[test]
    fn empty_op_list_operator_and_zero_radius_disable_it() {
        assert!(!under_protection(false, false, 16, SPAWN, SPAWN));
        assert!(!under_protection(true, true, 16, SPAWN, SPAWN));
        assert!(!under_protection(true, false, 0, SPAWN, SPAWN));
        assert!(!under_protection(true, false, -4, SPAWN, SPAWN));
        assert!(under_protection(true, false, 1, SPAWN, SPAWN));
    }
}
