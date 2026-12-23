//! 玩家移动距离、脚步音效和振动。Player movement distance, step sounds and vibrations.

use mc_bamboo_blocks::{
    Aabb, BlockState, World, entity,
    game_event::{GameEvent, dispatch::EventContext},
    world::CollisionBlocks,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, sounds, tags::block_tags};
use mc_bamboo_protocol::packet::play::Sound;

use super::{Player, PlayerBlocks, PlayerId, Region};

#[derive(Debug, Clone)]
pub(super) struct Steps {
    distance: f32,
    next: f32,
    crystal_tick: i32,
    crystal_intensity: f32,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            distance: 0.0,
            next: 1.0,
            crystal_tick: 0,
            crystal_intensity: 0.0,
        }
    }
}

/// 水平移动发声时沿用上次着地判定留下的支撑格。
/// Horizontal movement emits from the support left by the previous ground check.
pub(super) fn check_support(
    player: &mut Player,
    blocks: &PlayerBlocks<'_>,
    at: Vec3,
    movement: Vec3,
) {
    if !player.on_ground {
        player.motion.supporting_block = None;
        player.motion.on_ground_no_blocks = false;
        return;
    }
    let center = BlockPos::containing(at.add(Vec3::new(0.0, -1.0e-6, 0.0)));
    let support = if at.y == f64::from(center.y + 1)
        && blocks.state(center).is_collision_shape_full_block()
    {
        Some(center)
    } else {
        let body = super::box_at(player, at);
        let slab = Aabb::new(
            body.min_x,
            at.y - 1.0e-6,
            body.min_z,
            body.max_x,
            at.y,
            body.max_z,
        );
        let find = |bounds| {
            entity::find_supporting_block(
                at,
                bounds,
                super::context_at(player, at.y, false),
                CollisionBlocks {
                    block_at: |pos| blocks.state(pos),
                    piston_at: |pos| blocks.piston(pos),
                    shulker_at: |pos| blocks.shulker(pos),
                },
            )
        };
        find(slab).or_else(|| {
            if player.motion.on_ground_no_blocks || (movement.x == 0.0 && movement.z == 0.0) {
                None
            } else {
                find(slab.moved(-movement.x, 0.0, -movement.z))
            }
        })
    };
    player.motion.on_ground_no_blocks = support.is_none();
    player.motion.supporting_block = support;
}

/// 要发的游戏事件和它的受影响方块。 / A game event to emit and its affected block.
type StepEvent = (GameEvent, Option<BlockState>);

pub(super) struct Emission {
    sounds: Vec<(u16, f32, f32)>,
    event: Option<StepEvent>,
}

impl Emission {
    pub(super) fn bounce() -> Self {
        Self {
            sounds: Vec::new(),
            event: Some((GameEvent::Bounce, None)),
        }
    }

    /// 拆成要放的声音和要发的游戏事件，给不能直接拿整个区域的调用方（被推的玩家）。
    ///
    /// Split into the sounds to play and the game event to emit, for callers without the
    /// whole region (a pushed player).
    pub(super) fn into_parts(self) -> (Vec<(u16, f32, f32)>, Option<StepEvent>) {
        (self.sounds, self.event)
    }

    pub(super) fn send(self, region: &mut Region, id: PlayerId, position: Vec3) {
        for (sound, volume, pitch) in self.sounds {
            let packet = Sound {
                sound: i32::from(sound),
                inline: None,
                source: sounds::PLAYERS,
                x: position.x,
                y: position.y,
                z: position.z,
                volume,
                pitch,
                seed: region.sound_seed_generator.source().next_long(),
            };
            crate::interaction::send_sound(region, Some(id), &packet);
        }
        if let Some((event, affected_state)) = self.event
            && region.has_game_event_observers()
        {
            let player = region.players.get(&id);
            let context = EventContext {
                source_entity: Some(id.0),
                source_player: Some(id.0),
                affected_state,
                sneaking: player.is_some_and(|p| p.sync.shift_key_down),
                spectator: player.is_some_and(|p| p.absent()),
                ..Default::default()
            };
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.game_event(event, position, context);
            let effects = world.into_effects();
            crate::interaction::send_effects(region, Some(id), &effects);
        }
    }
}

pub(super) fn step(
    player: &mut Player,
    blocks: &PlayerBlocks<'_>,
    position: Vec3,
    delta: Vec3,
    velocity: Vec3,
) -> Option<Emission> {
    if player.motion.no_physics
        || player.sync.flying
        || player.riding.is_passenger()
        || (player.on_ground && player.sync.shift_key_down)
    {
        return None;
    }
    let support = player.motion.supporting_block;
    let on = entity::on_pos(position, support, 1.0e-5, |pos| blocks.state(pos));
    let state = blocks.state(on);
    let climbable =
        |state: BlockState| state.is_tagged(block_tags::CLIMBABLE) || state.is(blocks::POWDER_SNOW);
    let length = if delta.y != 0.0 && climbable(state) {
        delta.length()
    } else {
        super::horizontal_speed(delta)
    };
    player.motion.steps.distance += (length * f64::from(0.6_f32)) as f32;
    if player.motion.steps.distance <= player.motion.steps.next || state.is_air() {
        return None;
    }
    let legacy = entity::on_pos(position, support, 0.2, |pos| blocks.state(pos));
    let ground = if legacy == on {
        state
    } else {
        blocks.state(legacy)
    };
    let can_step = |state: BlockState| {
        !state.is_air()
            && !player.motion.swimming
            && (player.on_ground
                || climbable(state)
                || (player.sync.is_crouching() && delta.y == 0.0))
    };
    let audible = can_step(ground);
    let vibrates = can_step(state);
    let in_water = player.motion.was_touching_water;
    let mut sounds = Vec::new();
    let event = if audible || vibrates {
        if audible {
            if in_water {
                sounds.push(swim_sound(player, velocity));
                sounds.push(muffled(ground));
            } else {
                let above = blocks.state(legacy.above());
                let combined = above.is_tagged(block_tags::COMBINATION_STEP_SOUND_BLOCKS);
                let primary = if combined || above.is_tagged(block_tags::INSIDE_STEP_SOUND_BLOCKS) {
                    above
                } else {
                    ground
                };
                let kind = primary.sound_type();
                sounds.push((kind.step_sound, kind.volume * 0.15, kind.pitch));
                if combined {
                    sounds.push(muffled(ground));
                }
            }
            let steps = &mut player.motion.steps;
            if ground.is_tagged(block_tags::CRYSTAL_SOUND_BLOCKS)
                && player.entity_ticks >= steps.crystal_tick.wrapping_add(20)
            {
                let elapsed = player.entity_ticks.wrapping_sub(steps.crystal_tick);
                steps.crystal_tick = player.entity_ticks;
                steps.crystal_intensity *= 0.997_f64.powf(f64::from(elapsed)) as f32;
                steps.crystal_intensity = (steps.crystal_intensity + 0.07).min(1.0);
                let pitch = 0.5 + steps.crystal_intensity * player.random.next_float() * 1.2;
                sounds.push((
                    sounds::sound_event("minecraft:block.amethyst_block.chime"),
                    0.1 + steps.crystal_intensity * 1.2,
                    pitch,
                ));
            }
        }
        vibrates.then_some((GameEvent::Step, Some(state)))
    } else if in_water {
        sounds.push(swim_sound(player, velocity));
        Some((GameEvent::Swim, None))
    } else {
        return None;
    };
    player.motion.steps.next = (player.motion.steps.distance as i32).wrapping_add(1) as f32;
    Some(Emission { sounds, event })
}

fn muffled(state: BlockState) -> (u16, f32, f32) {
    let kind = state.sound_type();
    (kind.step_sound, kind.volume * 0.05, kind.pitch * 0.8)
}

fn swim_sound(player: &mut Player, velocity: Vec3) -> (u16, f32, f32) {
    let weight = f64::from(0.2_f32);
    let speed = (velocity.x * velocity.x * weight
        + velocity.y * velocity.y
        + velocity.z * velocity.z * weight)
        .sqrt() as f32;
    let pitch = 1.0 + (player.random.next_float() - player.random.next_float()) * 0.4;
    (
        sounds::sound_event("minecraft:entity.player.swim"),
        (speed * 0.35).min(1.0),
        pitch,
    )
}
