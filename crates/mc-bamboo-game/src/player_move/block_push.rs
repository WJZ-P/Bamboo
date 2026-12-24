//! 方块实体刻中的玩家移动。 / Player movement within a block entity tick.

use mc_bamboo_blocks::world::block_push::{PlayerPushed, PushBody, PushFollowUp, PushPlayers};
use mc_bamboo_core::Direction;

use super::*;
use crate::interaction::level::RegionLevel;

pub(super) fn push_bounds(player: &Player) -> Aabb {
    let feet = player.position();
    let half = f64::from(0.6_f32 / 2.0);
    Aabb::new(
        feet.x - half,
        feet.y,
        feet.z - half,
        feet.x + half,
        feet.y + f64::from(player.motion.body_height() as f32),
        feet.z + half,
    )
}

impl PushPlayers for RegionLevel<'_> {
    fn visit(&self, area: Aabb, include_spectators: bool, visit: &mut dyn FnMut(i32, Vec3, u64)) {
        let Some(side) = &self.player_side else {
            return;
        };
        let x = (area.min_x + area.max_x) * 0.5;
        let z = (area.min_z + area.max_z) * 0.5;
        let radius = (area.max_x - x).max(area.max_z - z) + f64::from(0.3_f32);
        for id in side.grid.near(x, z, radius) {
            if let Some(player) = self.players.get(&id)
                && player.spawn_pending.is_none()
                && (include_spectators || player.game_mode != GameMode::Spectator)
                && push_bounds(player).intersects(area)
            {
                visit(id.0, player.position(), player.push_order);
            }
        }
    }

    fn body(&mut self, uid: i32, slime: Option<Direction>) -> Option<PushBody> {
        let id = PlayerId(uid);
        if let Some(dir) = slime {
            let player = self.players.players_mut().get_mut(&id)?;
            let component = dir.normal();
            match dir.axis() {
                mc_bamboo_core::Axis::X => player.motion.delta.x = f64::from(component.0),
                mc_bamboo_core::Axis::Y => player.motion.delta.y = f64::from(component.1),
                mc_bamboo_core::Axis::Z => player.motion.delta.z = f64::from(component.2),
            }
        }
        let player = self.players.get(&id)?;
        Some(PushBody {
            feet: player.position(),
            bounds: push_bounds(player),
            grounded: player.on_ground,
            collision: move_context(player),
        })
    }

    fn move_player(
        &mut self,
        uid: i32,
        source: PushSource,
        now: i64,
        mut delta: Vec3,
    ) -> PlayerPushed {
        let Some(side) = &mut self.player_side else {
            return PlayerPushed::default();
        };
        let id = PlayerId(uid);
        let Some(player) = self.players.players_mut().get_mut(&id) else {
            return PlayerPushed::default();
        };
        let mut emission = None;
        let piston = matches!(source, PushSource::Piston { .. });
        // `moveEntityByPiston` 推完接着 `applyEffectsFromBlocks(old, new)`；`noPhysics`（旁观者）
        // 的 `isAffectedByBlocks()` 为假，整段跳过。
        // `moveEntityByPiston` follows the move with `applyEffectsFromBlocks(old, new)`;
        // `isAffectedByBlocks()` is false under `noPhysics` (spectators), skipping all of it.
        side.push_effects = (piston && !player.motion.no_physics)
            .then(|| crate::player_environment::PushEffects::start(player));
        let start = player.position();
        if player.motion.no_physics {
            player.set_position(side.grid, start.add(delta));
            player.motion.vertical_collision_below = false;
            player.motion.client_horizontal_collision = false;
        } else {
            if piston {
                delta = player
                    .motion
                    .piston_deltas
                    .get_or_insert_with(Default::default)
                    .limit(now, delta);
            }
            if delta != Vec3::default() {
                let blocks = PlayerBlocks::new(&self.chunks, self.block_entities);
                let simulated = simulate_movement::<true>(
                    player,
                    delta,
                    &blocks,
                    self.world_border,
                    Some(source),
                    false,
                );
                let end = start.add(simulated.movement);
                player.set_position(side.grid, end);
                apply_simulated_state(player, &simulated);
                player.motion.client_horizontal_collision =
                    (simulated.attempted.x - simulated.movement.x).abs() >= 1.0e-5
                        || (simulated.attempted.z - simulated.movement.z).abs() >= 1.0e-5;
                // `Entity.move` 在服务端对任何移动方式都走 `applyMovementEmissionAndPlaySound`：
                // 被推也算走路，攒步距、够了出脚步声和 `STEP`。
                // On the server `Entity.move` runs `applyMovementEmissionAndPlaySound` for every
                // mover type: being pushed counts as walking, building up the step distance
                // for step sounds and `STEP`.
                if simulated.sets_on_ground {
                    emission::check_support(player, &blocks, end, simulated.movement);
                }
                emission = emission::step(
                    player,
                    &blocks,
                    end,
                    simulated.movement,
                    simulated.emission_velocity,
                )
                .map(|step| (step, end, (player.sync.shift_key_down, player.absent())));

                if !piston {
                    remember_inside(player, start, end, simulated.attempted, end);
                }
            }
        }
        let visits = if side.push_effects.is_some() {
            inside_visits(
                &self.chunks,
                player,
                &[TravelSegment {
                    from: start,
                    to: player.position(),
                    original: None,
                }],
                self.game_event_listeners.debug.as_deref_mut(),
            )
        } else {
            Vec::new()
        };
        let step = emission.and_then(|(step, at, (sneaking, spectator))| {
            let (sounds, event) = step.into_parts();
            for (sound, volume, pitch) in sounds {
                let packet = mc_bamboo_protocol::packet::play::Sound {
                    sound: i32::from(sound),
                    inline: None,
                    source: mc_bamboo_data::sounds::PLAYERS,
                    x: at.x,
                    y: at.y,
                    z: at.z,
                    volume,
                    pitch,
                    seed: side.sound_seeds.source().next_long(),
                };
                crate::interaction::send_sound_to(
                    self.players.players_mut(),
                    side.links,
                    Some(id),
                    &packet,
                );
            }
            event.map(|(event, affected_state)| {
                let context = mc_bamboo_blocks::game_event::dispatch::EventContext {
                    source_entity: Some(uid),
                    source_player: Some(uid),
                    affected_state,
                    sneaking,
                    spectator,
                    ..Default::default()
                };
                (event, at, context)
            })
        });
        PlayerPushed { step, visits }
    }

    fn contact(&mut self, uid: i32, now: i64, visit: entity::InsideVisit) -> PlayerContact {
        let Some(side) = &mut self.player_side else {
            return PlayerContact::Done;
        };
        let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) else {
            return PlayerContact::Done;
        };
        let Some(effects) = side
            .push_effects
            .as_mut()
            .filter(|effects| effects.id.0 == uid && !effects.stopped)
        else {
            return PlayerContact::Done;
        };
        let (pos, state) = (visit.pos, visit.state);
        // 方块那一半先跑，流体那一半只往收集器里排，和方块的结果谁先谁后都一样。
        // The block half runs first; the fluid half only queues into the collector, so its
        // order against the block's result does not matter.
        if visit.fluid {
            if is_alive(player) {
                effects.collector.advance_step(visit.step);
                crate::player_environment::fluid_inside(&mut effects.collector, state);
            } else if !visit.block {
                effects.stopped = true;
            }
        }
        if !visit.block {
            return PlayerContact::Done;
        }
        effects.collector.advance_step(visit.step);
        match player_cell::<true>(
            player,
            side.links,
            side.dimension_requests,
            self.dimension.dim,
            pos,
            state,
            &mut effects.collector,
        ) {
            Cell::Block(entity) => PlayerContact::Block(entity),
            Cell::Gateway => PlayerContact::Gateway,
            Cell::Hurt(kind, amount) => {
                let id = PlayerId(uid);
                let source = DamageSource::environment(kind);
                self.with_hurt_parts(None, false, |parts| {
                    crate::player_hurt::start_hit(parts, id, source, amount, |parts, accepted| {
                        crate::player_hurt::settle_hit(parts, id, source, accepted, &mut None)
                    })
                })
                .map_or(PlayerContact::Done, |hit| PlayerContact::Hurt(kind, hit))
            }
            Cell::Bubble(down) => {
                let above = entity::bubble_column::open_above_state(
                    block_state(&ChunkStoreRef::new(&self.chunks), pos.above()),
                    pos,
                );
                let particles = self
                    .players
                    .players_mut()
                    .get_mut(&PlayerId(uid))
                    .is_some_and(|player| super::bubble_column(player, down, above));
                if particles {
                    PlayerContact::BubbleParticles
                } else {
                    PlayerContact::Done
                }
            }
            Cell::Wither => {
                self.with_hurt_parts(None, false, |parts| {
                    super::wither_rose(parts, PlayerId(uid));
                });
                PlayerContact::Done
            }
            Cell::PowderSnow => {
                let flake = self
                    .players
                    .players_mut()
                    .get_mut(&PlayerId(uid))
                    .and_then(|player| super::powder_snow(player, &self.chunks, self.random, pos));
                if let Some(effects) = side.push_effects.as_mut() {
                    crate::player_environment::powder_snow_inside(&mut effects.collector, pos);
                }
                flake.map_or(PlayerContact::Done, PlayerContact::Snowflake)
            }
            Cell::Stop => {
                if let Some(effects) = side.push_effects.as_mut() {
                    effects.stopped = true;
                }
                PlayerContact::Done
            }
            Cell::HoneySlide => {
                let Some(effects) = side.push_effects.as_mut().filter(|e| !e.honey_slid) else {
                    return PlayerContact::Done;
                };
                effects.honey_slid = true;
                let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) else {
                    return PlayerContact::Done;
                };
                super::honey_slide(player, now, side.pending_triggers);
                PlayerContact::HoneySlide(player.position())
            }
            Cell::Done => PlayerContact::Done,
        }
    }

    fn finish_contacts(&mut self, uid: i32) -> Vec<PushFollowUp> {
        let Some(side) = &mut self.player_side else {
            return Vec::new();
        };
        let Some(effects) = side.push_effects.take() else {
            return Vec::new();
        };
        let id = effects.id;
        if id.0 != uid {
            return Vec::new();
        }
        let Some(player) = self.players.players_mut().get_mut(&id) else {
            return Vec::new();
        };
        let mut follow_ups = crate::player_environment::run_pushed_actions(
            player,
            self.random,
            &self.entities.hooks,
            effects.collector,
        );
        // 官方先判着火、再查天：不着火时 `clearFire` 什么都不改。
        // Burning first, then the sky: without fire `clearFire` changes nothing.
        let rain_cells = crate::player_environment::is_on_fire(player)
            .then(|| crate::player_environment::rain_cells(player));
        let raining = rain_cells.is_some_and(|cells| {
            cells
                .into_iter()
                .any(|pos| mc_bamboo_blocks::world::level_is_raining_at(&*self, pos))
        });
        if let Some(player) = self.players.players_mut().get_mut(&id) {
            crate::player_environment::finish_pushed_block_effects(
                player,
                effects.start,
                raining,
                &mut follow_ups,
            );
        }
        follow_ups
    }

    fn finish_waking_contact(
        &mut self,
        uid: i32,
        kind: DamageKind,
        accepted: mc_bamboo_blocks::level::AcceptedHit,
        spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    ) -> mc_bamboo_blocks::PlayerHurtNow {
        let id = PlayerId(uid);
        self.dismount_after_hit(id, spot);
        self.with_hurt_parts(None, false, |parts| {
            crate::player_hurt::settle_hit(
                parts,
                id,
                DamageSource::environment(kind),
                accepted,
                &mut None,
            )
        })
        .unwrap_or_default()
    }

    fn enter_gateway(&mut self, uid: i32, pos: BlockPos) {
        if let Some(player) = self.players.players_mut().get_mut(&PlayerId(uid)) {
            crate::end_gateway::touch_portal(player, pos, PortalKind::EndGateway);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::{
        World,
        state::{BED_PART, BedPart, FACING, HORIZONTAL_FACING, OCCUPIED, POWERED},
    };

    #[test]
    fn piston_player_order_tracks_the_feet_section() {
        let mut region = Region::new(2, 2, false);
        let at = Vec3::new(0.5, 64.0, 0.5);
        for n in [1, 2] {
            region.insert_player(Player::new(
                PlayerId(n),
                Uuid::from_u128(n as u128),
                format!("Walker{n}"),
                GameMode::Survival,
                Default::default(),
                at,
            ));
        }
        let order = region.players[&PlayerId(2)].push_order;
        let player = region.players.get_mut(&PlayerId(1)).unwrap();
        player.set_position(&mut region.player_grid, Vec3::new(1.5, 64.0, 0.5));
        assert!(player.push_order < order);
        player.set_position(&mut region.player_grid, Vec3::new(1.5, 63.99, 0.5));
        player.set_position(&mut region.player_grid, at);
        assert!(player.push_order > order);
    }

    #[test]
    fn piston_moves_the_player_grid_and_presses_the_plate_before_player_tick() {
        for (spectator, contact, sleeping) in [
            (false, blocks::OAK_PRESSURE_PLATE, false),
            (true, blocks::OAK_PRESSURE_PLATE, false),
            (false, blocks::CACTUS, false),
            (true, blocks::CACTUS, false),
            (false, blocks::CACTUS, true),
        ] {
            let mut region = Region::new(2, 2, false);
            let id = PlayerId(1);
            let pos = BlockPos::new(63, 80, 0);
            let plate = pos.offset(1, 0, 0);
            let start = Vec3::new(63.72, 80.0, 0.5);
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Walker".into(),
                if spectator {
                    GameMode::Spectator
                } else {
                    GameMode::Survival
                },
                ClientInformation::default(),
                start,
            );
            player.on_ground = true;
            let bed = pos.below();
            if sleeping {
                let state = BlockState(blocks::RED_BED)
                    .with(HORIZONTAL_FACING, Direction::South)
                    .with(OCCUPIED, true);
                region
                    .chunks
                    .set_block(bed.north(), state.with(BED_PART, BedPart::Foot).0);
                region
                    .chunks
                    .set_block(bed, state.with(BED_PART, BedPart::Head).0);
                player.sleep = Some(crate::sleep::Sleeping {
                    pos: bed,
                    counter: 0,
                });
            }
            // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
            // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
            player.motion.mark_loaded();
            region.insert_player(player);
            let moving = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::East);
            region.chunks.set_block(pos, moving.0);
            region
                .chunks
                .set_block(plate.offset(0, -1, 0), blocks::STONE);
            region.chunks.set_block(plate, contact);
            {
                let (mut level, ticks) = region.block_level();
                World::new(&mut level, ticks).set_block_entity(Box::new(PistonMoving::from_facts(
                    pos,
                    BlockState(blocks::STONE),
                    Direction::East.id() as u8,
                    true,
                    false,
                    0.5_f32.to_bits(),
                    0,
                )));
            }
            crate::interaction::run_block_entity_ticks(&mut region);
            let actual = region.players[&id].position();
            if contact == blocks::CACTUS {
                if sleeping {
                    assert!(region.players[&id].sleep.is_none());
                    assert!(region.players[&id].teleport.awaiting_position.is_some());
                    assert!(!BlockState(region.chunks.block(bed).unwrap()).get(OCCUPIED));
                }
                assert_eq!(
                    region.players[&id].health.health,
                    if spectator { 20.0 } else { 19.0 }
                );
                continue;
            }
            let expected = if spectator {
                start.x
            } else {
                64.0 + f64::from(0.3_f32) + 0.01
            };
            // 入侵量大于半格时按单步上限截断。 / A deep overlap spends at most one half-step plus the margin.
            assert!(
                (actual.x - expected.min(start.x + 0.51)).abs() < 1e-12,
                "{actual:?}"
            );
            assert_eq!(
                region
                    .player_grid
                    .near(64.5, 0.5, 0.0)
                    .any(|found| found == id),
                !spectator
            );
            assert_eq!(
                BlockState(region.chunks.block(plate).unwrap()).get(POWERED),
                !spectator
            );
        }
    }

    /// 活塞往东把玩家推进下界传送门：`moveEntityByPiston` 的 `applyEffectsFromBlocks` 跑到
    /// `NetherPortalBlock.entityInside`，`ServerPlayer.canUsePortal(false)` 放行，于是
    /// `setAsInsidePortal` 记下这一格、计时从 0 开始。
    ///
    /// A piston pushes a player east into a nether portal: `moveEntityByPiston`'s
    /// `applyEffectsFromBlocks` reaches `NetherPortalBlock.entityInside`, `canUsePortal(false)`
    /// lets the player through and `setAsInsidePortal` records the cell with the timer at 0.
    #[test]
    fn a_piston_pushes_a_player_into_a_nether_portal() {
        {
            let mut region = Region::new(2, 2, false);
            let id = PlayerId(1);
            let pos = BlockPos::new(63, 80, 0);
            let portal = pos.offset(1, 0, 0);
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Pushed".into(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(63.72, 80.0, 0.5),
            );
            player.on_ground = true;
            player.motion.mark_loaded();
            region.insert_player(player);
            region.chunks.set_block(portal.below(), blocks::OBSIDIAN);
            region.chunks.set_block(
                portal,
                BlockState(blocks::NETHER_PORTAL)
                    .with(
                        mc_bamboo_blocks::state::HORIZONTAL_AXIS,
                        mc_bamboo_core::Axis::X,
                    )
                    .0,
            );
            let moving = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::East);
            region.chunks.set_block(pos, moving.0);
            {
                let (mut level, ticks) = region.block_level();
                World::new(&mut level, ticks).set_block_entity(Box::new(PistonMoving::from_facts(
                    pos,
                    BlockState(blocks::STONE),
                    Direction::East.id() as u8,
                    true,
                    false,
                    0.5_f32.to_bits(),
                    0,
                )));
            }
            crate::interaction::run_block_entity_ticks(&mut region);
            let player = &region.players[&id];
            assert!(player.position().x > 64.0, "{:?}", player.position());
            let process = player.portal.process.expect("推进了传送门");
            assert_eq!(
                process.kind,
                mc_bamboo_blocks::portal_travel::PortalKind::Nether
            );
            assert_eq!(process.entry, portal);
            assert_eq!(process.time, 0);
        }
    }

    /// 活塞往下把着火的玩家推进三层水的炼药锅、细雪和水里：`moveEntityByPiston` 接着跑
    /// `applyEffectsFromBlocks(old, new)`，锅降一层、细雪烧掉、火灭成 `-20` 并放熄火声；
    /// 没着火的玩家不动锅、不出声，火刻也落到 `-20`。
    ///
    /// A piston pushes a burning player down into a level-3 water cauldron, powder snow and
    /// water: `moveEntityByPiston` follows with `applyEffectsFromBlocks(old, new)`, so the
    /// cauldron drops a level, the snow melts, the fire ends at `-20` and the extinguish sound
    /// plays; a player not on fire leaves the cauldron alone, stays silent and still ends at
    /// `-20`.
    #[test]
    fn a_piston_pushes_a_burning_player_into_a_cauldron_snow_and_water() {
        use mc_bamboo_blocks::state::LEVEL_CAULDRON;
        let cauldron = |level: i32| {
            BlockState(blocks::WATER_CAULDRON)
                .with(LEVEL_CAULDRON, level)
                .0
        };
        let extinguish = i32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:entity.generic.extinguish_fire",
        ));
        for (block, fire, after) in [
            (cauldron(3), 100, cauldron(2)),
            (cauldron(3), 0, cauldron(3)),
            (blocks::POWDER_SNOW, 100, blocks::AIR),
            (blocks::WATER, 100, blocks::WATER),
        ] {
            let mut region = Region::new(2, 2, false);
            let id = PlayerId(1);
            let pos = BlockPos::new(64, 82, 0);
            let below = BlockPos::new(64, 80, 0);
            let mut player = Player::new(
                id,
                Uuid::nil(),
                "Pushed".into(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(64.5, 81.0, 0.5),
            );
            player.environment.remaining_fire_ticks = fire;
            region.insert_player(player);
            region.chunks.set_block(below, block);
            region.chunks.set_block(below.below(), blocks::STONE);
            let moving = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::Down);
            region.chunks.set_block(pos, moving.0);
            {
                let (mut level, ticks) = region.block_level();
                World::new(&mut level, ticks).set_block_entity(Box::new(PistonMoving::from_facts(
                    pos,
                    BlockState(blocks::STONE),
                    Direction::Down.id() as u8,
                    true,
                    false,
                    0.5_f32.to_bits(),
                    0,
                )));
            }
            region.sound_effects.clear();
            crate::interaction::run_block_entity_ticks(&mut region);
            let player = &region.players[&id];
            assert!(
                player.position().y < 81.0,
                "{block}: {:?}",
                player.position()
            );
            assert_eq!(region.chunks.block(below), Some(after), "{block}");
            assert_eq!(player.environment.remaining_fire_ticks, -20, "{block}");
            let sounds = region
                .sound_effects
                .iter()
                .filter(|effect| {
                    matches!(effect, mc_bamboo_blocks::Effect::Sound { sound, .. }
                        if *sound == extinguish)
                })
                .count();
            assert_eq!(sounds, usize::from(fire > 0), "{block}");
        }
    }
}
