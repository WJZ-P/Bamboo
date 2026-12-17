//! 末地传送门在岛这一侧的部分（多维度设计稿 8.1、8.2）：`EndPortalBlock.entityInside` 和
//! 计时到了以后的 `getPortalDestination` 的目标。
//!
//! - 不在末地：去末地，主控在 `END_SPAWN_POINT` 下面补平台再放人（[`TransitTarget::EndPlatform`]）；
//! - 在末地：回世界出生点所在的维度，玩家落在自己的重生点或世界出生点，别的实体落在世界出生点
//!   那一列的地面上（[`TransitTarget::EndReturn`]）；
//! - 在末地、没看过片尾的玩家碰到门不计时，当场 `showEndCredits`：发 `WIN_GAME`、记下看过片尾，
//!   主控在刻尾把他从岛上取进片尾表（[`TransitTarget::Credits`]）。
//!
//! 门的等待是接口缺省的 0：碰到门的下一次 `handlePortal` 就走。
//!
//! The island side of end portals (dimension design 8.1, 8.2):
//! `EndPortalBlock.entityInside` and the target of `getPortalDestination`
//! once the timer fires. Outside the end the trip goes to the platform the
//! master rebuilds below `END_SPAWN_POINT`; in the end it goes back to the
//! world spawn's dimension (a player to their respawn point or the world
//! spawn, another entity onto the ground of the world spawn column). A player
//! in the end who has not seen the credits does not start the timer but gets
//! `showEndCredits` at once: `WIN_GAME`, the credits are recorded as seen and
//! the master takes them off the island into the credits table at the tick
//! tail. The portal's wait is the interface default of 0.

use mc_bamboo_blocks::{
    entity::{EntityUid, FIRST_ENTITY_ID},
    portal_travel::{DelayKind, PortalKind},
};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_protocol::packet::play::GameEvent;

use crate::{
    dimension_change::{self, TransitTarget},
    inbound::PlayerId,
    region::Region,
};

/// `EndPortalBlock.getPortalDestination` 的目标维度和在途目标：在末地时回世界出生点所在的维度，
/// 否则去末地。
///
/// The target dimension and transit target of
/// `EndPortalBlock.getPortalDestination`: from the end back to the world
/// spawn's dimension, otherwise to the end.
pub(crate) fn destination(region: &Region) -> (DimId, TransitTarget) {
    if region.dim == DimId::End {
        (region.global.spawn.dim, TransitTarget::EndReturn)
    } else {
        (DimId::End, TransitTarget::EndPlatform)
    }
}

/// 玩家的 `EndPortalBlock.entityInside`（调用方已经排除了旁观者和死人）：骑着东西或者在睡觉时
/// （`canUsePortal(false)` 为假）什么都不做；在末地没看过片尾就放片尾，否则开始计时。
///
/// A player's `EndPortalBlock.entityInside` (the caller already ruled out
/// spectators and the dead): nothing while riding or sleeping
/// (`canUsePortal(false)` is false); in the end without the credits seen, the credits; otherwise the
/// timer.
pub(crate) fn player_inside(
    player: &mut crate::player::Player,
    links: &mut crate::links::Links,
    requests: &mut Vec<dimension_change::DimensionRequest>,
    dim: DimId,
    pos: BlockPos,
) {
    let in_end = dim == DimId::End;
    if player.won_game || player.riding.vehicle.is_some() || player.sleep.is_some() {
        return;
    }
    #[cfg(test)]
    let credits = !dimension_change::broken(dimension_change::TransitBreak::EndNoCredits);
    #[cfg(not(test))]
    let credits = true;
    if in_end && credits && !player.carried_save.seen_credits() {
        show_end_credits(player, links, requests);
        return;
    }
    player
        .portal
        .set_inside_portal(PortalKind::End, pos, DelayKind::Player);
}

/// `ServerPlayer.showEndCredits`：`wonGame`、`WIN_GAME`（参数 0）、`seenCredits`。下车、离开这个
/// 维度、进片尾表由主控在刻尾做（[`TransitTarget::Credits`]）；在那之前这名玩家不再碰传送门。
///
/// `ServerPlayer.showEndCredits`: `wonGame`, `WIN_GAME` (parameter 0) and
/// `seenCredits`. Getting off, leaving the dimension and entering the credits
/// table are the master's at the tick tail ([`TransitTarget::Credits`]); the
/// player touches no portal until then.
fn show_end_credits(
    player: &mut crate::player::Player,
    links: &mut crate::links::Links,
    requests: &mut Vec<dimension_change::DimensionRequest>,
) {
    let id = player.id;
    if player.won_game {
        return;
    }
    player.won_game = true;
    player.carried_save.set_seen_credits(true);
    links.send(
        id,
        &GameEvent {
            event: GameEvent::WIN_GAME,
            param: 0.0,
        },
    );
    requests.push(dimension_change::DimensionRequest {
        player: id,
        to: DimId::Overworld,
        target: TransitTarget::Credits,
        spectator_use: false,
        completion: None,
    });
}

/// 玩家在末地传送门里的计时到了：登记换维度，人留在源岛上，刻尾由主控搬。
///
/// A player's end portal timer fired: record the dimension change; the
/// player stays on the source island until the master moves them.
pub(crate) fn send_player_through(region: &mut Region, id: PlayerId) {
    let (to, target) = destination(region);
    dimension_change::request(region, id, to, target);
}

/// 非玩家实体在末地传送门里的计时到了（`Entity.handlePortal`）：照 `teleportToPortalDestination`
/// 先看 `canTeleport`——从末地回主世界时，直接骑在它上面的玩家有没看过片尾的就不走——再连同乘客
/// 整棵树送走。
///
/// A non-player entity's end portal timer fired (`Entity.handlePortal`): as
/// `teleportToPortalDestination`, `canTeleport` first (from the end to the
/// overworld a direct passenger who has not seen the credits keeps it
/// here), then the whole riding tree leaves.
pub(crate) fn send_entity_through(region: &mut Region, uid: EntityUid) {
    let Some(public) = region.entities.public_at(uid) else {
        return;
    };
    if public.removed {
        return;
    }
    let (to, target) = destination(region);
    #[cfg(test)]
    let checked = !dimension_change::broken(dimension_change::TransitBreak::EndIgnoresCanTeleport);
    #[cfg(not(test))]
    let checked = true;
    if checked
        && region.dim == DimId::End
        && to == DimId::Overworld
        && carries_player_without_credits(region, uid)
    {
        return;
    }
    if region.dim == DimId::End
        && to == DimId::Overworld
        && public.kind.entity_type() == mc_bamboo_data::registries::entity_type::ENDER_PEARL
        && let Some(entity) = region.entities.get(uid)
        && let mc_bamboo_blocks::entity::EntityKind::Egg(egg) = &entity.kind
        && let Some(owner) = egg.owner_uuid
    {
        region
            .entities
            .pearl_events
            .push(mc_bamboo_blocks::entity::thrown_egg::PearlEvent::EndReturn { uid, owner });
        return;
    }
    if dimension_change::vetoes_portal(region, uid, to, mc_bamboo_plugin::abi::PORTAL_END) {
        return;
    }
    dimension_change::send_entity(region, uid, to, target);
}

/// `Entity.canTeleport` 的条件：直接骑在 `uid` 上的玩家里有没看过片尾的。
///
/// The `Entity.canTeleport` condition: a direct passenger of `uid` is a
/// player who has not seen the credits.
pub(crate) fn carries_player_without_credits(region: &Region, uid: EntityUid) -> bool {
    crate::riding::passengers(region, uid)
        .into_iter()
        .filter(|&passenger| passenger < FIRST_ENTITY_ID)
        .any(|passenger| {
            region
                .players
                .get(&PlayerId(passenger))
                .is_some_and(|player| !player.carried_save.seen_credits())
        })
}

/// 对拍：出末地的非玩家实体在主世界的落点（`Entity.adjustSpawnLocation`）。主世界是无限模式、
/// 只有 `blocks` 这些方块，世界出生点在 `spawn`。
///
/// Oracle: where a non-player entity leaving the end lands in the
/// overworld (`Entity.adjustSpawnLocation`), over an infinite overworld
/// holding only `blocks` with the world spawn at `spawn`.
#[cfg(feature = "oracle-samples")]
pub fn replay_end_return_landing(blocks: &[([i32; 3], u32)], spawn: [i32; 3]) -> [f64; 3] {
    let region = oracle_region(DimId::Overworld, blocks);
    let [x, y, z] = spawn;
    let spawn =
        crate::world_state::RespawnData::of(DimId::Overworld, BlockPos::new(x, y, z), 0.0, 0.0);
    let at = crate::world::end_landing::adjusted_spawn(&region, spawn)
        .unwrap_or_else(|| mc_bamboo_core::Vec3::new(f64::NAN, f64::NAN, f64::NAN));
    [at.x, at.y, at.z]
}

/// 无限模式、空模板的裸 `Region`：哪儿都「加载着」，只有放进去的方块。
#[cfg(feature = "oracle-samples")]
fn oracle_region(dim: DimId, blocks: &[([i32; 3], u32)]) -> Region {
    let facts = mc_bamboo_data::dimension::DimensionFacts::of(dim);
    let mut region = Region::new(2, 20, false);
    region.global.world_gen.level_type = crate::world_options::LevelType::Normal;
    region.dim = dim;
    region.facts = facts;
    region.chunks = mc_bamboo_world::store::ChunkStore::new_in(
        mc_bamboo_world::chunk::Chunk::empty_in(mc_bamboo_world::LevelHeight::of(facts), 0),
        facts.has_skylight,
    );
    for &([x, y, z], state) in blocks {
        region.chunks.set_block(BlockPos::new(x, y, z), state);
    }
    region
}

/// 片尾对拍的场景：玩家在末地 `start`，重生点是主世界 `point` 的强制点（朝向 `point_yaw` /
/// `point_pitch`），带着经验 `(等级, 总点数, 进度)`；`effect` 给一个生效中的效果
/// `(注册表编号, 等级, 时长)`，`raining` 时主世界在下雨。
///
/// One credits oracle scene.
#[cfg(feature = "oracle-samples")]
#[derive(Debug, Clone)]
pub struct EndCreditsScene {
    pub start: [f64; 3],
    pub point: [i32; 3],
    pub point_yaw: f32,
    pub point_pitch: f32,
    pub experience: (i32, i32, f32),
    pub effect: Option<(i32, i32, i32)>,
    pub raining: bool,
}

/// 片尾对拍的 Bamboo 一侧：`showEndCredits` 发的帧、重生发的帧（包编号 + 包体），前后的
/// `wonGame` / `seenCredits`，重生以后的位置。
///
/// Bamboo's side of a credits scene.
#[cfg(feature = "oracle-samples")]
#[derive(Debug, Clone)]
pub struct EndCreditsSample {
    pub before: Vec<Vec<u8>>,
    pub after: Vec<Vec<u8>>,
    pub won_game: bool,
    pub seen_credits: bool,
    pub respawned_won_game: bool,
    pub respawned_seen_credits: bool,
    pub position: [f64; 3],
}

/// 在两个裸 `Region` 上照正式路径跑一次片尾：末地的岛上 [`show_end_credits`]，主控那一半
/// （[`dimension_change::depart`]、把玩家挪进主世界的 `Region`），再
/// [`crate::player_respawn::respawn_after_credits`]，抓下前后发给这名玩家的帧。
///
/// Run one credits scene on two bare `Region`s through the production path
/// and capture the frames sent before and after.
#[cfg(feature = "oracle-samples")]
pub fn replay_end_credits(scene: &EndCreditsScene) -> EndCreditsSample {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl crate::inbound::PlayerSink for Capture {
        fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend(frames.to_raw_bytes());
            true
        }
        fn close(&mut self) {}
    }
    fn take(capture: &Capture) -> Vec<Vec<u8>> {
        let bytes = std::mem::take(&mut *capture.0.lock().unwrap_or_else(|p| p.into_inner()));
        let mut rest = bytes.as_slice();
        let mut frames = Vec::new();
        while let Ok(Some(bounds)) =
            mc_bamboo_protocol::frame::find_frame(rest, mc_bamboo_protocol::frame::MAX_FRAME_LEN)
        {
            let end = bounds.header_len + bounds.payload_len;
            frames.push(rest[bounds.header_len..end].to_vec());
            rest = &rest[end..];
        }
        frames
    }

    let id = PlayerId(1 << 24);
    let [x, y, z] = scene.start;
    let mut player = crate::player::Player::new(
        id,
        uuid::Uuid::from_u128(0x0000_0000_0000_0001_0000_0000_0000_0002),
        "Oracle0".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(x, y, z),
    );
    player.dim = DimId::End;
    player.permission_level = 2;
    let (level, total, progress) = scene.experience;
    player.experience = crate::experience::Experience {
        level,
        total,
        progress,
    };
    if let Some((effect, amplifier, duration)) = scene.effect {
        let mut instance =
            mc_bamboo_blocks::entity::mob::effects::EffectInstance::new(effect, duration);
        instance.amplifier = amplifier;
        let _ = player.effects.add(instance);
    }
    let [px, py, pz] = scene.point;
    let point = BlockPos::new(px, py, pz);
    player.respawn = Some(crate::world_state::RespawnData::of(
        DimId::Overworld,
        point,
        scene.point_yaw,
        scene.point_pitch,
    ));
    player.respawn_forced = true;
    let capture = Capture::default();
    let mut end = oracle_region(DimId::End, &[]);
    end.links.add(id, Box::new(capture.clone()));
    end.insert_player(player);
    show_end_credits(
        end.players.get_mut(&id).unwrap(),
        &mut end.links,
        &mut end.dimension_requests,
    );
    end.links.flush();
    let before = take(&capture);
    let (won_game, seen_credits) = end.players.get(&id).map_or((false, false), |player| {
        (player.won_game, player.carried_save.seen_credits())
    });
    dimension_change::depart(&mut end, id);
    let player = end.players.remove(&id).expect("刚放进去");
    end.player_grid.remove(id);

    let mut floor = Vec::new();
    for dx in -2..=2 {
        for dz in -2..=2 {
            floor.push(([px + dx, py - 1, pz + dz], mc_bamboo_data::blocks::OBSIDIAN));
        }
    }
    let mut overworld = oracle_region(DimId::Overworld, &floor);
    overworld.global.spawn =
        crate::world_state::RespawnData::of(DimId::Overworld, BlockPos::new(0, 0, 0), 0.0, 0.0);
    if scene.raining {
        overworld.global.weather.raining = true;
        overworld.global.weather.rain_level = 1.0;
        overworld.global.weather.o_rain_level = 1.0;
    }
    overworld.links.add(id, Box::new(capture.clone()));
    overworld.insert_player(*player);
    let spot = {
        let (mut level, ticks) = overworld.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        mc_bamboo_blocks::respawn::find_respawn(
            &mut world,
            point,
            scene.point_yaw,
            scene.point_pitch,
            true,
            false,
        )
    };
    crate::player_respawn::respawn_after_credits(&mut overworld, id, spot, false);
    overworld.links.flush();
    let after = take(&capture);
    let player = &overworld.players[&id];
    let position = player.position();
    EndCreditsSample {
        before,
        after,
        won_game,
        seen_credits,
        respawned_won_game: player.won_game,
        respawned_seen_credits: player.carried_save.seen_credits(),
        position: [position.x, position.y, position.z],
    }
}
