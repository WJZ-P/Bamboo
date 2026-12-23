//! 旁观者附身：官方 `ServerPlayer.camera` / `setCamera` 和 `ServerPlayer.tick` 里跟着镜头走的
//! 那一段。
//!
//! 换镜头时先把玩家传到新镜头的位置（自己的朝向、绝对坐标），再发 `set_camera`。之后每刻
//! 镜头实体还活着就把玩家吸到它的位置和朝向上（只改服务端，区块跟着玩家位置走）；潜行或者
//! 镜头没了就回到自己。玩家离开旁观模式、被 `/tp` 时也回到自己。
//!
//! Spectator possession: official `ServerPlayer.camera` / `setCamera` and the part of
//! `ServerPlayer.tick` that follows the camera. Switching cameras first teleports the
//! player to the new camera (own rotation, absolute coordinates), then sends
//! `set_camera`. Every tick after that, while the camera entity lives, the player snaps
//! to its position and rotation (server side only; chunks follow the player position);
//! sneaking or a vanished camera returns to the player. Leaving spectator mode or being
//! `/tp`'d also returns it.

use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::play::SetCamera;

use crate::{inbound::PlayerId, region::Region};

/// 镜头实体现在的位置和（偏航, 俯仰）；不在这个岛上或者已经死了时是 `None`
/// （官方 `Entity.isAlive()`）。
///
/// The camera entity's current position and (yaw, pitch); `None` when it is not on this
/// island or is dead (official `Entity.isAlive()`).
fn camera_pose(region: &Region, camera: i32) -> Option<(Vec3, f32, f32)> {
    if camera < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
        let player = region.players.get(&PlayerId(camera))?;
        return (!player.dead).then(|| (player.position(), player.yaw, player.pitch));
    }
    let public = region.entities.public_at(camera)?;
    if public.removed {
        return None;
    }
    let pitch = match &public.kind {
        mc_bamboo_blocks::entity::KindPublic::Mob(mob) => {
            // `LivingEntity.isAlive()`：没被移除且血量大于 0。
            // `LivingEntity.isAlive()`: not removed and health above 0.
            if mob.health <= 0.0 {
                return None;
            }
            mob.x_rot
        }
        _ => 0.0,
    };
    Some((public.position, public.yaw, pitch))
}

/// 官方 `ServerPlayer.setCamera`：`camera` 是 `None` 或玩家自己时回到自己。镜头真的换了才
/// 传送玩家到新镜头、发 `set_camera`。
///
/// Official `ServerPlayer.setCamera`: `None` or the player's own id returns the camera to
/// the player. Only a real change teleports the player to the new camera and sends
/// `set_camera`.
pub(crate) fn set_camera(region: &mut Region, id: PlayerId, camera: Option<i32>) {
    let camera = camera.filter(|&entity| entity != id.0);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.camera == camera {
        return;
    }
    let (yaw, pitch) = (player.yaw, player.pitch);
    let own = player.position();
    // `teleportTo(level, camera.getX/Y/Z, Set.of(), getYRot(), getXRot(), false)`：位置是镜头
    // 实体的，朝向是玩家自己的。
    // `teleportTo(level, camera.getX/Y/Z, Set.of(), getYRot(), getXRot(), false)`: the
    // camera entity's position with the player's own rotation.
    let target = match camera {
        Some(entity) => camera_pose(region, entity).map_or(own, |(position, _, _)| position),
        None => own,
    };
    if !crate::command::snap_player(
        region,
        id,
        target,
        yaw,
        pitch,
        mc_bamboo_plugin::abi::TELEPORT_BY_SPECTATOR,
    ) && camera.is_some()
    {
        return;
    }
    // `teleportTo` 的最后一步。 / The last step of `teleportTo`.
    if let Some(player) = region.players.get_mut(&id) {
        player.camera = camera;
        player.motion.reset_flying_ticks();
    }
    region.links.send(
        id,
        &SetCamera {
            entity_id: camera.unwrap_or(id.0),
        },
    );
}

/// 官方 `handleSpectatorAction`：客户端已加载完、自己是旁观者时才处理（并重置闲置计时）。
/// 有目标实体、它在世界边界内、离眼睛不超过实体交互距离加 3、`isPickable` 时附身
/// （[`set_camera`]）。目标可以是玩家（旁观者不可选），也可以是表里的实体；末影龙的分体
/// 不附身（镜头跟不了分体）。
///
/// Vanilla `handleSpectatorAction`: only once the client has loaded and the player is a
/// spectator (which also resets the idle timer). With a target entity inside the world
/// border, within entity interaction range plus 3 of the eyes, and `isPickable`, possess it
/// ([`set_camera`]). The target may be a player (spectators are not pickable) or a table
/// entity; ender dragon parts are not possessed (the camera cannot follow a part).
pub(crate) fn on_spectator_action(region: &mut Region, id: PlayerId, entity_id: Option<i32>) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if !player.motion.client_loaded()
        || player.game_mode != mc_bamboo_protocol::packet::play::GameMode::Spectator
    {
        return;
    }
    let position = player.position();
    let eye = Vec3::new(position.x, position.y + player.eye_height(), position.z);
    let range = player
        .attributes
        .value(mc_bamboo_data::registries::attribute::ENTITY_INTERACTION_RANGE)
        + 3.0;
    if region.last_action_millis.contains_key(&id) {
        let now = region.now_millis();
        region.last_action_millis.insert(id, now);
    }
    let Some(entity_id) = entity_id else {
        return;
    };
    let target = if entity_id < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
        // `Player.isPickable`：不是旁观者，且没被移除。
        // `Player.isPickable`: not a spectator and not removed.
        region.players.get(&PlayerId(entity_id)).map(|target| {
            (
                target.position(),
                target.bounding_box(),
                target.game_mode != mc_bamboo_protocol::packet::play::GameMode::Spectator
                    && !target.veiled_from(player),
            )
        })
    } else {
        region
            .entities
            .public_at(entity_id)
            .map(|target| (target.position, target.bounding_box(), target.is_pickable()))
    };
    let Some((target_position, bounds, pickable)) = target else {
        return;
    };
    if !region
        .global
        .world_border
        .is_within_bounds_pos(mc_bamboo_core::BlockPos::containing(target_position))
        || bounds.distance_to_sqr(eye) >= range * range
        || !pickable
    {
        return;
    }
    set_camera(region, id, Some(entity_id));
}

/// `ServerPlayer.tick` 的镜头一段：镜头不是自己时，它还活着就 `absSnapTo` 到它的位置和朝向，
/// 玩家在潜行（`wantsToStopRiding`）就回到自己；镜头已经没了也回到自己。
///
/// The camera part of `ServerPlayer.tick`: with a camera other than itself, while it
/// lives the player `absSnapTo`s its position and rotation and returns to itself when
/// sneaking (`wantsToStopRiding`); a camera that is gone also returns to the player.
pub(crate) fn tick(region: &mut Region) {
    let watching: Vec<(PlayerId, i32)> = region
        .players
        .iter()
        .filter_map(|(id, player)| player.camera.map(|camera| (*id, camera)))
        .collect();
    for (id, camera) in watching {
        // 附着的人隐了身：镜头跟着走就等于看得见他。
        // The one possessed went into hiding: following him would give him away.
        let veiled = region
            .players
            .get(&PlayerId(camera))
            .is_some_and(|target| target.veiled_from(&region.players[&id]));
        let pose = (!veiled).then(|| camera_pose(region, camera)).flatten();
        let Some((position, yaw, pitch)) = pose else {
            set_camera(region, id, None);
            continue;
        };
        let crate::region::Region {
            players,
            player_grid,
            ..
        } = region;
        let Some(player) = players.get_mut(&id) else {
            continue;
        };
        // `absSnapTo`：水平坐标夹到 ±3000 万，偏航 `% 360`，俯仰夹到 ±90 再 `% 360`。
        // `absSnapTo`: horizontal coordinates clamped to ±30 million, yaw `% 360`, pitch
        // clamped to ±90 and then `% 360`.
        let snapped = Vec3::new(
            position.x.clamp(-3.0e7, 3.0e7),
            position.y,
            position.z.clamp(-3.0e7, 3.0e7),
        );
        player.set_position(player_grid, snapped);
        if (yaw % 360.0).is_finite() {
            player.yaw = yaw % 360.0;
        }
        let pitch = pitch.clamp(-90.0, 90.0) % 360.0;
        if pitch.is_finite() {
            player.pitch = pitch;
        }
        if player.sync.shift_key_down {
            set_camera(region, id, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::{ClientboundPacket, play::SetCamera};

    use crate::command::test_support::Scene;

    #[test]
    fn the_camera_follows_its_entity_and_returns_when_sneaking_or_gone() {
        let mut scene = Scene::new(&[("Kitten", 2)]);
        let id = scene.id(0);
        let cow = scene
            .region
            .entities
            .spawn(Entity::cow(Vec3::new(20.5, -60.0, 4.5)));
        super::set_camera(&mut scene.region, id, Some(cow));
        assert_eq!(scene.region.players[&id].camera, Some(cow));
        assert_eq!(
            scene.region.players[&id].position(),
            Vec3::new(20.5, -60.0, 4.5)
        );
        scene.region.entities.with_mut(cow, |entity| {
            entity.position = Vec3::new(22.5, -60.0, 4.5);
            entity.y_rot = 400.0;
        });
        super::tick(&mut scene.region);
        let player = &scene.region.players[&id];
        assert_eq!(player.position(), Vec3::new(22.5, -60.0, 4.5));
        assert_eq!(player.yaw, 40.0);
        // 潜行：回到自己，镜头包写自己的 ID。
        // Sneaking returns to the player; the camera packet names the player.
        scene
            .region
            .players
            .get_mut(&id)
            .expect("player")
            .sync
            .shift_key_down = true;
        scene.players[0].1.take_frames();
        super::tick(&mut scene.region);
        scene.region.links.flush();
        assert_eq!(scene.region.players[&id].camera, None);
        let frames = scene.players[0].1.take_frames();
        let mut expected = Vec::new();
        SetCamera { entity_id: id.0 }.write_body(&mut expected);
        assert!(
            frames
                .iter()
                .any(|(packet, body)| *packet == SetCamera::ID && *body == expected)
        );
        // 镜头实体没了也回到自己。
        // A vanished camera returns to the player too.
        scene
            .region
            .players
            .get_mut(&id)
            .expect("player")
            .sync
            .shift_key_down = false;
        super::set_camera(&mut scene.region, id, Some(cow));
        scene.region.entities.take(cow);
        super::tick(&mut scene.region);
        assert_eq!(scene.region.players[&id].camera, None);
    }

    /// `handleSpectatorAction`：只有旁观者能附身，目标要在实体交互距离加 3 以内、`isPickable`
    /// （旁观中的玩家不行），ID 对不上或者是空的什么都不做。
    ///
    /// `handleSpectatorAction`: only spectators possess, the target must be within entity
    /// interaction range plus 3 and `isPickable` (a spectating player is not), and an unknown
    /// or empty id does nothing.
    #[test]
    fn spectator_action_possesses_a_pickable_entity_in_reach() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
        let id = scene.id(0);
        let mochi = scene.id(1);
        let at = scene.region.players[&id].position();
        let near = scene
            .region
            .entities
            .spawn(Entity::cow(Vec3::new(at.x + 4.0, at.y, at.z)));
        // 眼睛到碰撞箱超过 3 + 3 格。 / More than 3 + 3 blocks from the eyes to the box.
        let far = scene
            .region
            .entities
            .spawn(Entity::cow(Vec3::new(at.x + 8.0, at.y, at.z)));

        // 创造模式：官方直接返回。 / Creative: vanilla returns at once.
        super::on_spectator_action(&mut scene.region, id, Some(near));
        assert_eq!(scene.region.players[&id].camera, None);

        scene.run("gamemode spectator");
        // 客户端还没加载完：官方直接返回。 / Client not loaded yet: vanilla returns at once.
        super::on_spectator_action(&mut scene.region, id, Some(near));
        assert_eq!(scene.region.players[&id].camera, None);
        scene
            .region
            .players
            .get_mut(&id)
            .unwrap()
            .motion
            .mark_loaded();
        super::on_spectator_action(&mut scene.region, id, None);
        super::on_spectator_action(&mut scene.region, id, Some(far));
        super::on_spectator_action(&mut scene.region, id, Some(near + 1000));
        assert_eq!(scene.region.players[&id].camera, None);

        // 旁观中的玩家不可选；不旁观的玩家可以。
        // A spectating player is not pickable; one who is not spectating is.
        scene.run("gamemode spectator Mochi");
        super::on_spectator_action(&mut scene.region, id, Some(mochi.0));
        assert_eq!(scene.region.players[&id].camera, None);
        scene.run("gamemode survival Mochi");
        super::on_spectator_action(&mut scene.region, id, Some(mochi.0));
        assert_eq!(scene.region.players[&id].camera, Some(mochi.0));

        // 附着的人隐了身，镜头回到自己，也不能再附上去；看得见隐身的照旧。
        // Once he hides, the camera returns and cannot go back, unless the viewer sees hidden players.
        let hide = |scene: &mut Scene, sees: bool| {
            let players = &mut scene.region.players;
            players.get_mut(&mochi).unwrap().vanish = mc_bamboo_plugin::abi::HIDE_BODY as u8;
            players.get_mut(&id).unwrap().vanish = if sees { 0x80 } else { 0 };
            super::tick(&mut scene.region);
        };
        hide(&mut scene, true);
        assert_eq!(scene.region.players[&id].camera, Some(mochi.0));
        hide(&mut scene, false);
        assert_eq!(scene.region.players[&id].camera, None);
        super::on_spectator_action(&mut scene.region, id, Some(mochi.0));
        assert_eq!(scene.region.players[&id].camera, None);

        scene.players[0].1.take_frames();
        super::on_spectator_action(&mut scene.region, id, Some(near));
        scene.region.links.flush();
        assert_eq!(scene.region.players[&id].camera, Some(near));
        let frames = scene.players[0].1.take_frames();
        let mut expected = Vec::new();
        SetCamera { entity_id: near }.write_body(&mut expected);
        assert!(
            frames
                .iter()
                .any(|(packet, body)| *packet == SetCamera::ID && *body == expected)
        );
    }
}
