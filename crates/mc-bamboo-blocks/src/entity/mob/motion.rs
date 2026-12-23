//! 生物的移动和方块效果：`Entity.move`（带上台阶）、`LivingEntity.checkFallDamage`、
//! 脚步声的随机数、`applyEffectsFromBlocks` 加上分步的效果收集器、流体扫描。
//!
//! Mob movement and block effects: `Entity.move` with step-up, living fall damage,
//! step-sound randomness, `applyEffectsFromBlocks` with the step-based collector, and
//! the fluid scan.

use mc_bamboo_core::{Aabb, Axis, BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{
    BlockAncestor, blocks,
    tags::{block_tags, fluid_tags},
};

use super::{DamageKind, DamageSource, Mob, living};
use crate::{
    entity::{
        Entity, Movement, axis_component,
        ctx::{BlockView, Command, EntityCtx},
        inside_effects::{InsideEffect as EffectType, StepCollector},
        item::{apply_current, flow_vector, fluid_box},
        landing,
        physics::{
            for_each_block_intersected_between, offset_along, sweep_movement_with_colliders,
            world_boxes,
        },
        with_axis,
    },
    shape,
    state::{AGE_3, BlockState, FluidState, LIT, SupportType},
};

/// `Mth.equal`。
fn nearly_equal(first: f64, second: f64) -> bool {
    (second - first).abs() < f64::from(1.0e-5_f32)
}

/// `Entity.move(MoverType.SELF, movement)`。
pub(crate) fn move_living(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, movement: Vec3) {
    move_living_with(me, mob, ctx, movement, None);
}

pub(crate) fn move_living_with(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    movement: Vec3,
    client_colliders: Option<&[crate::Aabb]>,
) {
    if client_colliders.is_some() && living::on_climbable(me, mob, ctx.blocks()) {
        me.reset_fall_distance();
    }
    let mut delta = movement;
    // `Entity.noPhysics`（恼鬼）：直接挪位置、清碰撞标志，不做方块碰撞和摔落伤害。
    // `Entity.noPhysics` (the vex): move straight through and clear the collision flags.
    if mob.no_physics {
        me.position = me.position.add(delta);
        me.horizontal_collision = false;
        me.vertical_collision = false;
        me.vertical_collision_below = false;
        me.on_ground = false;
        me.movement_this_tick.push(Movement {
            from: me.position.subtract(delta),
            to: me.position,
            original: Some(delta),
        });
        return;
    }
    if me.stuck_speed_multiplier.length_sqr() > 1.0e-7 {
        delta = delta.multiply(
            me.stuck_speed_multiplier.x,
            me.stuck_speed_multiplier.y,
            me.stuck_speed_multiplier.z,
        );
        me.stuck_speed_multiplier = Vec3::default();
        me.delta = Vec3::default();
    }
    // 船和潜影贝是硬碰撞体：`Entity.collide` 把扫过范围里它们的碰撞箱和方块一起算。
    // Boats and shulkers are hard colliders: `Entity.collide` adds their boxes in the swept area.
    let server_colliders;
    let colliders = match client_colliders {
        Some(colliders) => colliders,
        None => {
            server_colliders = super::shulker::movement_colliders(
                ctx,
                me.id,
                me.vehicle,
                mob.mob_type == super::MobType::HappyGhast,
                me.bounding_box(),
                delta,
            );
            &server_colliders
        }
    };
    let collided = {
        let view = ctx.blocks();
        let context = me.mob_collision_context(mob);
        sweep_movement_with_colliders(
            delta,
            me.bounding_box(),
            living::max_up_step(mob),
            me.on_ground,
            |bounds, out| view.append_block_colliders(bounds, context, out),
            (&view.world_border(), colliders),
        )
    };
    let length = collided.length_sqr();
    if length > 1.0e-7 || delta.length_sqr() - length < 1.0e-7 {
        if me.fall_distance != 0.0 && length >= 1.0 {
            let check = collided.length().min(8.0);
            let to = me.position.add(collided.normalize().scale(check));
            if ctx.blocks().clip_fall_damage_resetting(me.position, to) {
                me.fall_distance = 0.0;
            }
        }
        let from = me.position;
        let to = from.add(collided);
        if me.movement_this_tick.len() >= 100 {
            let first = me.movement_this_tick.remove(0);
            let second = me.movement_this_tick.remove(0);
            me.movement_this_tick.insert(
                0,
                Movement {
                    from: first.from,
                    to: second.to,
                    original: None,
                },
            );
        }
        me.movement_this_tick.push(Movement {
            from,
            to,
            original: Some(delta),
        });
        me.position = to;
        if matches!(me.box_override, Some(crate::entity::BoxOverride::Bat(_))) {
            me.box_override = None;
        }
    }
    let x_collision = !nearly_equal(delta.x, collided.x);
    let z_collision = !nearly_equal(delta.z, collided.z);
    me.horizontal_collision = x_collision || z_collision;
    let moved_vertically = delta.y.abs() > 0.0;
    if client_colliders.is_none() || moved_vertically {
        me.vertical_collision = delta.y != collided.y;
        me.vertical_collision_below = me.vertical_collision && delta.y < 0.0;
        me.on_ground = me.vertical_collision_below;
        let on_ground = me.on_ground;
        me.check_supporting_block(ctx.blocks(), on_ground, Some(collided));
    }
    mob.minor_horizontal_collision = false;
    let legacy_pos = me.on_pos(ctx.blocks(), 0.2);
    let legacy_state = ctx.blocks().block_state(legacy_pos);
    if client_colliders.is_none() {
        check_fall_damage(me, mob, ctx, collided.y, legacy_state, legacy_pos);
    }
    if me.removed {
        return;
    }
    if client_colliders.is_none()
        && (moved_vertically && me.vertical_collision || me.horizontal_collision)
    {
        restitute(
            me,
            mob,
            ctx,
            legacy_state,
            x_collision,
            z_collision,
            collided,
        );
    }
    movement_emission(me, mob, ctx, collided, legacy_pos, legacy_state);
    let factor = mth::lerp_f32(
        mob.attributes
            .value(mc_bamboo_data::registries::attribute::MOVEMENT_EFFICIENCY) as f32,
        me.block_speed_factor(ctx.blocks()),
        1.0,
    );
    me.delta = me.delta.multiply(f64::from(factor), 1.0, f64::from(factor));
}

/// `LivingEntity.checkFallDamage` 加 `Entity.checkFallDamage`。
pub(crate) fn check_fall_damage(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    ya: f64,
    state: BlockState,
    pos: BlockPos,
) {
    // 空覆写跳过整个入口，连累计距离与补流体状态也一起跳过。
    // An empty override skips distance bookkeeping and the extra fluid update.
    if mob.mob_type.ignores_fall_damage_check() {
        return;
    }
    // `Strider.checkFallDamage`：在岩浆里只 `resetFallDistance()`，不走父类。
    // `Strider.checkFallDamage`: in lava it only calls `resetFallDistance()`.
    if mob.mob_type == super::MobType::Strider && living::is_in_lava(me, mob) {
        me.reset_fall_distance();
        return;
    }
    if !me.in_water {
        let controller = splash_controller(me, mob, ctx);
        if let Some(splash) = update_fluid_interaction(me, mob, ctx.blocks(), controller) {
            play_mob_splash(me, mob, ctx, splash);
        }
    }
    if me.on_ground
        && me.fall_distance > 0.0
        && let Some((position, count)) = landing::fall_particles(
            me.position,
            pos,
            state,
            me.fall_distance + 1.0e-6
                - mob
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::SAFE_FALL_DISTANCE),
        )
    {
        let first = mob.events.len();
        mob.events.push(super::MobEvent::Particles {
            particle: mc_bamboo_data::registries::particle_type::BLOCK,
            item: Some(state.0 as i32),
            position,
            offset: Vec3::default(),
            speed: 0.15,
            count,
        });
        flush_riding_events(me, mob, ctx, first, !me.passengers.is_empty());
    }
    if !me.in_water && ya < 0.0 {
        me.fall_distance -= f64::from(ya as f32);
    }
    if me.on_ground {
        if me.fall_distance > 0.0 {
            let distance = me.fall_distance;
            fall_on(me, mob, ctx, pos, state, distance);
            landing::hit_ground(me, ctx, state);
        }
        me.fall_distance = 0.0;
        mob.last_climbable_pos = None;
    }
}

/// `Block.fallOn` 按方块分发。
fn fall_on(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    state: BlockState,
    distance: f64,
) {
    let first = mob.events.len();
    let ordered = !me.passengers.is_empty() || me.vehicle.is_some();
    if state.is(blocks::TURTLE_EGG) {
        if !mob.mob_type.is_zombie() {
            destroy_turtle_egg(me, mob.mob_type, ctx, pos, 3);
        }
    } else if state.is(blocks::FARMLAND) {
        let roll = ctx.blocks().level_random_float();
        if f64::from(roll) < distance - 0.5
            && ctx.blocks().block_game_rules().mob_griefing
            && landing::can_trample_farmland(me.dimensions.0, me.dimensions.1)
        {
            ctx.emit(Command::TrampleFarmland { pos }, me);
        }
    } else if state.is(blocks::HONEY_BLOCK) {
        living::play_sound(me, mob, "minecraft:block.honey_block.slide", 1.0, 1.0);
        mob.events.push(super::MobEvent::EntityEvent { event: 54 });
    } else if state.is_a(BlockAncestor::PowderSnowBlock) && distance >= 4.0 {
        play_fall_sound(me, mob, distance >= 7.0);
    }
    flush_riding_events(me, mob, ctx, first, ordered);
    if let Some((distance, multiplier, kind)) = landing::fall_damage(state, distance, false) {
        let damage = cause_fall_damage(me, mob, ctx, distance, multiplier, kind);
        if damage && state.is(blocks::HONEY_BLOCK) {
            let first = mob.events.len();
            play_block_fall_sound(me, mob, state);
            flush_riding_events(me, mob, ctx, first, ordered);
        }
    }
}

fn play_fall_sound(me: &Entity, mob: &mut Mob, big: bool) {
    let sound = match (mob.mob_type, big) {
        (super::MobType::ArmorStand, _) => "minecraft:entity.armor_stand.fall",
        (kind, true) if kind.is_monster() => "minecraft:entity.hostile.big_fall",
        (kind, false) if kind.is_monster() => "minecraft:entity.hostile.small_fall",
        (_, true) => "minecraft:entity.generic.big_fall",
        (_, false) => "minecraft:entity.generic.small_fall",
    };
    living::play_sound(me, mob, sound, 1.0, 1.0);
}

fn play_block_fall_sound(me: &Entity, mob: &mut Mob, state: BlockState) {
    if !state.is_air() {
        let sound = state.sound_type();
        let name = mc_bamboo_data::sounds::SOUND_EVENTS[usize::from(sound.fall_sound)].name;
        living::play_sound(me, mob, name, sound.volume * 0.5, sound.pitch * 0.75);
    }
}

/// `LivingEntity.causeFallDamage`。
pub(crate) fn cause_fall_damage(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    distance: f64,
    multiplier: f32,
    kind: DamageKind,
) -> bool {
    use mc_bamboo_data::registries::attribute;
    let ordered = !me.passengers.is_empty() || me.vehicle.is_some();
    let mut first = mob.events.len();
    if mob.mob_type.is_equine() {
        super::equine::land_sound(me, mob, distance);
    }
    // `Breeze.causeFallDamage`：摔落超过 3 格先放 `BREEZE_LAND`（固定音量 / 音高），
    // 再走 `super`。`FALL_DAMAGE_IMMUNE` 标签让 `calculateFallDamage` 恒 0。
    // `Breeze.causeFallDamage`: a fall longer than 3 blocks plays `BREEZE_LAND` at a
    // fixed volume and pitch before the super call; the `FALL_DAMAGE_IMMUNE` tag makes
    // `calculateFallDamage` always return 0.
    if mob.mob_type == super::MobType::Breeze && distance > 3.0 {
        living::play_sound(me, mob, "minecraft:entity.breeze.land", 1.0, 1.0);
    }
    let distance = if let Some(impact) = mob.impulse_impact {
        let distance = distance.min(impact.y - me.position.y);
        if distance <= 0.0 || mob.impulse_grace_time == 0 {
            mob.impulse_impact = None;
            mob.impulse_grace_time = 0;
        }
        distance
    } else {
        distance
    };
    if mob.mob_type.fall_damage_immune() {
        flush_riding_events(me, mob, ctx, first, ordered);
        return false;
    }
    if !mob.mob_type.is_equine() {
        propagate_fall(me, ctx, distance, multiplier, kind);
    }
    let power = distance + 1.0e-6 - mob.attributes.value(attribute::SAFE_FALL_DISTANCE);
    let mut damage = mth::floor(
        power * f64::from(multiplier) * mob.attributes.value(attribute::FALL_DAMAGE_MULTIPLIER),
    );
    if mob.mob_type == super::MobType::Goat {
        // `Goat.calculateFallDamage`：少算 10 点。
        // `Goat.calculateFallDamage`: ten points less.
        damage -= 10;
    }
    if mob.mob_type == super::MobType::Frog {
        // `Frog.calculateFallDamage`：少算 5 点。
        // `Frog.calculateFallDamage`: five points less.
        damage -= 5;
    }
    if damage > 0 {
        mob.impulse_impact = None;
        mob.impulse_grace_time = 0;
        let pos = landing::fall_sound_pos(me.position);
        if mob.mob_type.is_equine() {
            if !mob.mob_type.is_llama() || distance >= 6.0 {
                living::hurt_server(me, mob, ctx, DamageSource::environment(kind), damage as f32);
                first = flush_riding_events(me, mob, ctx, first, ordered);
                propagate_fall(me, ctx, distance, multiplier, kind);
            }
            play_block_fall_sound(me, mob, ctx.blocks().block_state(pos));
        } else {
            play_fall_sound(me, mob, damage > 4);
            play_block_fall_sound(me, mob, ctx.blocks().block_state(pos));
            living::hurt_server(me, mob, ctx, DamageSource::environment(kind), damage as f32);
        }
    }
    flush_riding_events(me, mob, ctx, first, ordered);
    if mob.mob_type == super::MobType::Creeper {
        super::creeper::after_fall(mob, distance);
    }
    damage > 0
}

fn flush_riding_events(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    first: usize,
    ordered: bool,
) -> usize {
    if ordered && mob.events.len() > first {
        // 先前排队的同实体事件也须先于这次骑乘效果到达。
        // Earlier events on this entity must reach viewers before the riding effect.
        ctx.emit(Command::RidingEvents(std::mem::take(&mut mob.events)), me);
    }
    mob.events.len()
}

fn propagate_fall(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    distance: f64,
    multiplier: f32,
    kind: DamageKind,
) {
    // 共享名单只增加引用计数。 / Sharing the list only bumps a reference count.
    let passengers = me.passengers.clone();
    for &target in passengers.iter() {
        ctx.emit(
            Command::PassengerFall {
                target,
                distance,
                multiplier,
                kind,
            },
            me,
        );
    }
}

/// `restituteMovementAfterCollisions`：生物拿方块的整份弹性，弹性属性默认是 0。
fn restitute(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    state: BlockState,
    x_collision: bool,
    z_collision: bool,
    movement: Vec3,
) {
    use mc_bamboo_data::registries::attribute;
    let mut restitution = mob.attributes.value(attribute::BOUNCINESS);
    let current = me.delta;
    let mut after = current;
    if x_collision {
        after = with_axis(after, Axis::X, -current.x * restitution);
    }
    if z_collision {
        after = with_axis(after, Axis::Z, -current.z * restitution);
    }
    let gravity = if mob.no_gravity {
        0.0
    } else {
        mob.attributes.value(attribute::GRAVITY)
    };
    let mut bounced = restitution > 0.0 && (x_collision || z_collision);
    if me.vertical_collision {
        if me.vertical_collision_below {
            restitution = if -current.y <= gravity || state.is_tagged(block_tags::SUPPRESSES_BOUNCE)
            {
                0.0
            } else {
                mth::java_max(restitution, f64::from(state.block().bounce_restitution))
            };
        }
        let (compensation, drag) = if restitution > 0.0 {
            bounced = true;
            let portion = movement.y / current.y;
            let air = mth::clamp_f32(
                1.0 - (1.0 - 0.98) * mob.attributes.value(attribute::AIR_DRAG_MODIFIER) as f32,
                0.0,
                1.0,
            );
            (portion * gravity, mth::lerp(portion, 1.0, f64::from(air)))
        } else {
            (0.0, 1.0)
        };
        after = with_axis(
            after,
            Axis::Y,
            (compensation - current.y) * drag * restitution,
        );
    }
    if bounced {
        landing::bounce(me, ctx, state, true);
    }
    me.delta = after;
}

/// `applyMovementEmissionAndPlaySound`：只有紫水晶脚步和游泳声取随机数。
fn movement_emission(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn super::super::ctx::EntityCtx,
    collided: Vec3,
    legacy_pos: BlockPos,
    legacy_state: BlockState,
) {
    let length = (collided.length() * f64::from(0.6_f32)) as f32;
    let horizontal =
        ((collided.x * collided.x + collided.z * collided.z).sqrt() * f64::from(0.6_f32)) as f32;
    let (on_pos, on_state) = {
        let view = ctx.blocks();
        let on_pos = me.on_pos(view, 1.0e-5);
        (on_pos, view.block_state(on_pos))
    };
    let climbing = on_state.is_tagged(block_tags::CLIMBABLE) || on_state.is(blocks::POWDER_SNOW);
    mob.move_dist += if climbing { length } else { horizontal };
    mob.fly_dist += length;
    let first = mob.events.len();
    let mut event = None;
    if mob.move_dist > mob.next_step && !on_state.is_air() {
        let same = on_pos == legacy_pos;
        // `MovementEmission.EVENTS`（鱿鱼）只发游戏事件：没有脚步声，也不取游泳声的随机数。
        // `MovementEmission.EVENTS` (squid) only emits game events: no step sound and no
        // swim-sound draws.
        let sounds = mob.mob_type.emits_movement_sounds();
        let stepped = {
            let view = ctx.blocks();
            let legacy_step =
                step_effects(me, mob, view, legacy_pos, legacy_state, sounds, collided);
            let support_step = if same {
                legacy_step
            } else {
                step_effects(me, mob, view, on_pos, on_state, false, collided)
            };
            if support_step {
                event = Some((crate::game_event::GameEvent::Step, Some(on_state)));
            }
            legacy_step || support_step
        };
        if stepped {
            mob.next_step = next_step_value(mob);
        } else if me.in_water {
            mob.next_step = next_step_value(mob);
            event = Some((crate::game_event::GameEvent::Swim, None));
            // `waterSwimSound` → `playSwimSound`：音量按速度算，音高取两个 `nextFloat`。
            // `waterSwimSound` → `playSwimSound`: the volume follows the speed and the
            // pitch draws two `nextFloat`s.
            if sounds {
                let rider = living::controlling_player(me, mob, ctx);
                let (delta, gain) = rider.map_or((me.delta, 0.35), |p| (p.delta, 0.4));
                let weight = f64::from(0.2_f32);
                let speed =
                    (delta.x * delta.x * weight + delta.y * delta.y + delta.z * delta.z * weight)
                        .sqrt() as f32
                        * gain;
                let mut volume = mth::java_min_f32(1.0, speed);
                // `Turtle.playSwimSound`：音量乘 1.5。
                // `Turtle.playSwimSound` scales the volume by 1.5.
                if super::turtle::is_turtle(mob.mob_type) {
                    volume *= 1.5;
                }
                let sound = match mob.mob_type {
                    // `Nautilus.getSwimSound` 分幼年，`ZombieNautilus.getSwimSound` 只有一种。
                    // `Nautilus.getSwimSound` depends on age; `ZombieNautilus.getSwimSound` has one.
                    kind @ (super::MobType::Nautilus | super::MobType::ZombieNautilus) => {
                        super::nautilus::voice(
                            kind,
                            mob.is_baby(),
                            true,
                            super::nautilus::Voice::Swim,
                        )
                    }
                    super::MobType::SkeletonHorse => {
                        volume = super::equine::skeleton_swim_volume(me, volume);
                        super::equine::skeleton_swim_sound(me, mob)
                    }
                    kind => kind.swim_sound(),
                };
                let first = me.random.next_float();
                let second = me.random.next_float();
                let pitch = 1.0 + (first - second) * 0.4;
                super::living::play_sound(me, mob, sound, volume, pitch);
            }
        }
    } else if on_state.is_air() {
        // `processFlappingMovement`：脚下是空气时 `isFlapping()` 为真就 `onFlap()`，再发 `FLAP`
        // （鸡和鹦鹉的 `MovementEmission` 都发事件）。两者都按飞行距离：超过 `nextFlap` 就扑腾，
        // `nextFlap` 挪到 `flyDist + flapSpeed / 2`；鹦鹉的 `onFlap` 还放翅膀声。
        // `processFlappingMovement`: above air, `isFlapping()` leads to `onFlap()` and `FLAP`
        // (both chickens and parrots emit events). Both go by flight distance: past `nextFlap`
        // they flap and move `nextFlap` to `flyDist + flapSpeed / 2`; a parrot's `onFlap` also
        // plays the wing sound.
        match mob.mob_type {
            super::MobType::Parrot if mob.fly_dist > mob.parrot.next_flap => {
                super::living::play_sound(me, mob, "minecraft:entity.parrot.fly", 0.15, 1.0);
                mob.parrot.next_flap = mob.fly_dist + mob.parrot.flap_speed / 2.0;
                event = Some((crate::game_event::GameEvent::Flap, None));
            }
            super::MobType::Chicken if mob.fly_dist > mob.chicken_next_flap => {
                mob.chicken_next_flap = mob.fly_dist + mob.chicken_flap_speed / 2.0;
                event = Some((crate::game_event::GameEvent::Flap, None));
            }
            // 这几种按刻数扑腾，`onFlap` 都是空的，只发 `FLAP`（蝙蝠是 `EVENTS`，也发）。
            // 恼鬼在自己的 `tick` 里开着 `noPhysics`，只有活塞推它时才走到这里。
            // These flap by tick count with an empty `onFlap` and only post `FLAP` (the bat's
            // `EVENTS` emission posts it too). A vex runs its own `tick` with `noPhysics` on,
            // so only a piston push gets here.
            super::MobType::Bat
            | super::MobType::Bee
            | super::MobType::Allay
            | super::MobType::Phantom
            | super::MobType::Vex
                if ticks_flapping(me, mob) =>
            {
                event = Some((crate::game_event::GameEvent::Flap, None));
            }
            _ => {}
        }
    }

    flush_riding_events(me, mob, ctx, first, !me.passengers.is_empty());
    if let Some((event, affected_state)) = event {
        ctx.emit(
            super::super::ctx::Command::GameEvent {
                event,
                position: me.position,
                context: crate::game_event::dispatch::EventContext {
                    affected_state,
                    source_entity: Some(me.id),
                    ..Default::default()
                },
            },
            me,
        );
    }
}

/// 按刻数扑腾的几种生物的 `isFlapping()`（`TICKS_PER_FLAP` 是类里 `Mth.ceil` 出来的常量）：
/// 蝙蝠醒着且 `(float) tickCount % 10 == 0`；蜜蜂离地且 `tickCount % 2 == 0`；悦灵离地就算；
/// 幻翼 `(getId() * 3 + tickCount) % 25 == 0`；恼鬼 `tickCount % 4 == 0`。
///
/// `isFlapping()` of the mobs that flap by tick count (`TICKS_PER_FLAP` is each class's
/// `Mth.ceil` constant): an awake bat on `(float) tickCount % 10 == 0`, an airborne bee on
/// `tickCount % 2 == 0`, any airborne allay, a phantom on `(getId() * 3 + tickCount) % 25 == 0`
/// and a vex on `tickCount % 4 == 0`.
fn ticks_flapping(me: &Entity, mob: &Mob) -> bool {
    match mob.mob_type {
        super::MobType::Bat => !mob.bat.is_resting() && me.tick_count as f32 % 10.0 == 0.0,
        super::MobType::Bee => !me.on_ground && me.tick_count % 2 == 0,
        super::MobType::Allay => !me.on_ground,
        super::MobType::Phantom => me.id.wrapping_mul(3).wrapping_add(me.tick_count) % 25 == 0,
        super::MobType::Vex => me.tick_count % 4 == 0,
        _ => false,
    }
}

/// `Entity.nextStep()`：海龟覆写成 `moveDist + 0.15F`，其余是 `floor(moveDist) + 1`。
///
/// `Entity.nextStep()`: turtles override it with `moveDist + 0.15F`.
fn next_step_value(mob: &Mob) -> f32 {
    if super::turtle::is_turtle(mob.mob_type) {
        super::turtle::next_step(mob.move_dist)
    } else if mob.mob_type == super::MobType::Strider {
        // `Strider.nextStep`：`moveDist + 0.6F`。
        mob.move_dist + 0.6
    } else {
        (mob.move_dist as i32 + 1) as f32
    }
}

/// `Entity.vibrationAndSoundEffectsFromBlock`。
///
/// `Entity.vibrationAndSoundEffectsFromBlock`.
fn step_effects(
    me: &mut Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    pos: BlockPos,
    state: BlockState,
    play_sound: bool,
    collided: Vec3,
) -> bool {
    if state.is_air() || mob.swimming {
        return false;
    }
    let climbable = state.is_tagged(block_tags::CLIMBABLE) || state.is(blocks::POWDER_SNOW);
    let crouching =
        mob.cat.crouching || mob.ocelot.crouching || mob.fox.has(super::fox::FLAG_CROUCHING);
    if !(me.on_ground || climbable || crouching && collided.y == 0.0) {
        return false;
    }
    if play_sound {
        play_step_sound(me, mob, view, pos, state);
    }
    if play_sound
        && state.is_tagged(block_tags::CRYSTAL_SOUND_BLOCKS)
        && me.tick_count >= mob.last_crystal_sound_tick + 20
    {
        let elapsed = f64::from(me.tick_count - mob.last_crystal_sound_tick);
        mob.crystal_sound_intensity *= 0.997_f64.powf(elapsed) as f32;
        mob.crystal_sound_intensity = mth::java_min_f32(1.0, mob.crystal_sound_intensity + 0.07);
        let pitch = 0.5 + mob.crystal_sound_intensity * me.random.next_float() * 1.2;
        let volume = 0.1 + mob.crystal_sound_intensity * 1.2;
        super::living::play_sound(
            me,
            mob,
            "minecraft:block.amethyst_block.chime",
            volume,
            pitch,
        );
        mob.last_crystal_sound_tick = me.tick_count;
    }
    true
}

/// `playStepSound`：按 [`super::MobType::step_sound`] 分。
///
/// `playStepSound`, by [`super::MobType::step_sound`].
fn play_step_sound(
    me: &mut Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    pos: BlockPos,
    state: BlockState,
) {
    use super::{MobType, StepSound, farm_variant, living::play_sound};
    if mob.mob_type.is_equine() {
        super::equine::play_step_sound(me, mob, view, pos, state);
        return;
    }
    let (sound, volume) = match mob.mob_type.step_sound() {
        StepSound::Silent => return,
        StepSound::Own(sound, volume) => (sound, volume),
        StepSound::Varies => match mob.mob_type {
            MobType::Turtle => (super::turtle::step_sound(mob.is_baby()), 0.15),
            MobType::Wolf => (super::wolf::sound(mob, super::wolf::Sound::Step), 0.15),
            MobType::CopperGolem => (
                super::copper_golem::step_sound(mob.copper_golem.weather_state),
                1.0,
            ),
            MobType::Strider => (super::strider::step_sound(living::is_in_lava(me, mob)), 1.0),
            // 吞了方块的硫磺方块怪不出声。 / A sulfur cube holding a block is silent.
            MobType::SulfurCube if super::sulfur_cube::has_body_item(mob) => return,
            MobType::SulfurCube => return play_block_step_sound(me, mob, state),
            _ => (farm_variant::sound(mob, farm_variant::Slot::Step), 0.15),
        },
        StepSound::Block => return play_block_step_sound(me, mob, state),
    };
    play_sound(me, mob, sound, volume, 1.0);
}

/// `Entity.playStepSound`：方块 `SoundType` 的脚步声，音量乘 0.15。
///
/// `Entity.playStepSound`: the block's `SoundType` step sound at 0.15 of its volume.
fn play_block_step_sound(me: &mut Entity, mob: &mut Mob, state: BlockState) {
    let kind = state.sound_type();
    let sound = mc_bamboo_data::SOUND_EVENTS[usize::from(kind.step_sound)].name;
    super::living::play_sound(me, mob, sound, kind.volume * 0.15, kind.pitch);
}

/// `Entity.isFree(box)`：没有碰撞，也没有液体。
pub(crate) fn is_free(me: &Entity, mob: &Mob, view: &dyn BlockView, bounds: Aabb) -> bool {
    let _ = mob;
    if super::path::has_block_collision(view, bounds, me.mob_collision_context(mob), |pos| {
        view.block_state(pos)
    }) {
        return false;
    }
    // `containsAnyLiquid`。
    let min = BlockPos::new(
        mth::floor(bounds.min_x),
        mth::floor(bounds.min_y),
        mth::floor(bounds.min_z),
    );
    let max = BlockPos::new(
        mth::ceil(bounds.max_x) - 1,
        mth::ceil(bounds.max_y) - 1,
        mth::ceil(bounds.max_z) - 1,
    );
    for x in min.x..=max.x {
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                if !view.block_state(BlockPos::new(x, y, z)).fluid().is_empty() {
                    return false;
                }
            }
        }
    }
    true
}

// ---- 方块效果 ----

/// `CampfireBlock.fireDamage`：`Blocks` 里营火给 1，灵魂营火给 2。
///
/// `CampfireBlock.fireDamage`: `Blocks` gives the campfire 1 and the soul campfire 2.
pub fn campfire_damage(state: BlockState) -> f32 {
    if state.is(blocks::SOUL_CAMPFIRE) {
        2.0
    } else {
        1.0
    }
}

/// 收集器里排着的一个动作。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Effect(EffectType),
    HurtInFire(f32),
    LavaHurt,
    /// `LayeredCauldronBlock.entityInside` 排在 `EXTINGUISH` 之前的那一步：着火时让这口锅
    /// 降一层，状态是访问时读到的那一份。
    ///
    /// The step `LayeredCauldronBlock.entityInside` queues before `EXTINGUISH`: while burning,
    /// lower this cauldron one level, with the state read at the visit.
    CauldronOnFire(BlockPos, BlockState),
    /// `PowderSnowBlock.entityInside` 排在 `EXTINGUISH` 之前的那一步：着火且 `mobGriefing`
    /// 开着时烧掉这一格细雪。
    ///
    /// The step `PowderSnowBlock.entityInside` queues before `EXTINGUISH`: while burning, with
    /// `mobGriefing` on, melt this powder snow.
    MeltPowderSnow(BlockPos),
}

impl From<EffectType> for Action {
    fn from(effect: EffectType) -> Self {
        Self::Effect(effect)
    }
}

type Collector = StepCollector<Action>;

/// `Entity.applyEffectsFromBlocks()` 的整段。
pub(crate) fn apply_effects_from_blocks(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    me.final_movements.clear();
    me.final_movements.append(&mut me.movement_this_tick);
    if me.final_movements.is_empty() {
        me.final_movements.push(Movement {
            from: me.old_position,
            to: me.position,
            original: None,
        });
    } else if let Some(last) = me.final_movements.last()
        && last.to.distance_to_sqr(me.position) > f64::from(9.999_999_4e-11_f32)
    {
        let from = last.to;
        let to = me.position;
        me.final_movements.push(Movement {
            from,
            to,
            original: None,
        });
    }
    let movements = std::mem::take(&mut me.final_movements);
    apply_effects_for_segments(me, mob, ctx, &movements);
    me.final_movements = movements;
}

pub(crate) fn apply_effects_along(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    from: Vec3,
) {
    apply_effects_for_segments(
        me,
        mob,
        ctx,
        &[Movement {
            from,
            to: me.position,
            original: None,
        }],
    );
}

fn apply_effects_for_segments(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    segments: &[Movement],
) {
    if me.removed {
        return;
    }
    if me.on_ground {
        let pos = me.on_pos(ctx.blocks(), 0.2);
        let state = ctx.blocks().block_state(pos);
        step_on(me, mob, ctx, pos, state);
    }
    let was_on_fire = living::is_on_fire(me.remaining_fire_ticks, mob);
    let was_freezing = mob.ticks_frozen > 0;
    let fire_before = me.remaining_fire_ticks;
    let mut collector = Collector::new();
    check_inside_blocks(me, mob, ctx, segments, &mut collector);
    collector.flush_step();
    for action in collector.take_actions() {
        if !living::is_alive(me, mob) {
            break;
        }
        run_action(me, mob, ctx, action);
    }
    let raining = {
        let pos = me.block_position();
        let top = BlockPos::containing(Vec3::new(
            f64::from(pos.x),
            me.bounding_box().max_y,
            f64::from(pos.z),
        ));
        ctx.blocks().is_raining_at(pos) || ctx.blocks().is_raining_at(top)
    };
    if raining {
        me.remaining_fire_ticks = me.remaining_fire_ticks.min(0);
    }
    let on_fire = living::is_on_fire(me.remaining_fire_ticks, mob);
    if (was_on_fire && !on_fire) || (was_freezing && mob.ticks_frozen <= 0) {
        // `playEntityOnFireExtinguishedSound`：不看 `isSilent`。
        // `playEntityOnFireExtinguishedSound` ignores `isSilent`.
        let pitch = 1.6 + (me.random.next_float() - me.random.next_float()) * 0.4;
        mob.events.push(super::MobEvent::Sound {
            sound: "minecraft:entity.generic.extinguish_fire",
            volume: 0.7,
            pitch,
            position: me.position,
            hostile: mob.mob_type.sound_is_hostile() || super::rabbit::is_evil(mob),
            seed: None,
        });
    }
    // `!isOnFire() && !increased` → `setRemainingFireTicks(-getFireImmuneTicks())`（生物是 0）。
    // 防火的类型 `isOnFire()` 恒假，烈焰人蓄力时恒真。
    // `!isOnFire() && !increased` → `setRemainingFireTicks(-getFireImmuneTicks())` (0 for
    // mobs). Fire-immune types are never on fire; a charged blaze always is.
    let gained = me.remaining_fire_ticks > fire_before;
    if !living::is_on_fire(me.remaining_fire_ticks, mob) && !gained {
        me.remaining_fire_ticks = 0;
    }
}

/// `Block.stepOn`：岩浆块烫，史莱姆块减速，海龟蛋可能被踩坏。
fn step_on(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    state: BlockState,
) {
    if state.is(blocks::TURTLE_EGG) {
        // 生物不会潜行，`isSteppingCarefully` 恒为假。
        destroy_turtle_egg(me, mob.mob_type, ctx, pos, 100);
    } else if state.is(blocks::MAGMA_BLOCK) {
        living::hurt_server(
            me,
            mob,
            ctx,
            DamageSource::environment(DamageKind::HotFloor),
            1.0,
        );
    } else if state.is(blocks::SLIME_BLOCK) {
        let dy = me.delta.y.abs();
        if dy < 0.1 {
            let factor = 0.4 + dy * 0.2;
            me.delta = me.delta.multiply(factor, 1.0, factor);
        }
    } else if (state.is(blocks::SCULK_SENSOR) || state.is(blocks::CALIBRATED_SCULK_SENSOR))
        && mob.mob_type != super::MobType::Warden
        && state.get(crate::state::SCULK_SENSOR_PHASE) == crate::state::SculkSensorPhase::Inactive
    {
        ctx.emit(Command::StepOnSculkSensor { pos }, me);
    } else if state.is(blocks::SCULK_SHRIEKER)
        && let Some(player) = controlling_player(me, mob, ctx)
    {
        // `SculkShriekerBlock.stepOn`：生物的 `tryGetPlayer` 是控制它的玩家。
        // `SculkShriekerBlock.stepOn`: a mob's `tryGetPlayer` is the player controlling it.
        ctx.emit(Command::StepOnSculkShrieker { pos, player }, me);
    }
}

/// `getControllingPassenger()` 是这一维度里的玩家时返回他：上了鞍（或挽具）的坐骑由第一位乘客
/// 控制，猪和炽足兽还要手里拿着对应的钓竿。
///
/// The player returned by `getControllingPassenger()`, when it is one in this dimension: a
/// saddled (or harnessed) mount is controlled by its first passenger, and pigs and striders
/// also need the matching stick in hand.
fn controlling_player(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
) -> Option<crate::entity::EntityUid> {
    let uid = mob.controlling_passenger(me.passengers.first().copied())?;
    let rider = (uid < crate::entity::FIRST_ENTITY_ID)
        .then(|| ctx.player(uid))
        .flatten()?;
    super::living::rider_can_steer(mob.mob_type, [rider.main_hand, rider.off_hand]).then_some(uid)
}

/// `TurtleEggBlock.destroyEgg`：生物（非海龟、蝙蝠、玩家）要 `mobGriefing`；
/// 之后的世界随机数和改方块在命令落地时做。
///
/// `TurtleEggBlock.destroyEgg`: mobs other than turtles, bats and players need
/// `mobGriefing`; the world-random draw and the block change land with the command.
fn destroy_turtle_egg(
    me: &mut Entity,
    mob_type: super::MobType,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    chance: i32,
) {
    if matches!(mob_type, super::MobType::Turtle | super::MobType::Bat) {
        return;
    }
    if !ctx.blocks().block_game_rules().mob_griefing {
        return;
    }
    ctx.emit(Command::TrampleTurtleEgg { pos, chance }, me);
}

fn run_action(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, action: Action) {
    match action {
        Action::Effect(EffectType::Freeze) => {
            mob.in_powder_snow = true;
            // `InsideBlockEffectType.FREEZE`：`canFreeze()` 为假时只记「在细雪里」。
            // `InsideBlockEffectType.FREEZE`: without `canFreeze()` only the flag is set.
            if super::living::can_freeze(mob) {
                mob.ticks_frozen = (mob.ticks_frozen + 1).min(140);
            }
        }
        Action::Effect(EffectType::ClearFreeze) => mob.ticks_frozen = 0,
        // `BaseFireBlock.fireIgnite` / `Entity.lavaIgnite` / `Entity.lavaHurt` 都先看
        // `fireImmune()`：防火的类型三样都跳过。
        // `BaseFireBlock.fireIgnite`, `Entity.lavaIgnite` and `Entity.lavaHurt` all check
        // `fireImmune()` first; fire-immune types skip all three.
        Action::Effect(EffectType::FireIgnite | EffectType::LavaIgnite) | Action::LavaHurt
            if mob.mob_type.fire_immune() => {}
        Action::Effect(EffectType::FireIgnite) => {
            if me.remaining_fire_ticks < 0 {
                me.remaining_fire_ticks += 1;
            }
            // 插件事件（Paper 的 `EntityCombustByBlockEvent`）：拒绝时这一下不着火。
            // The plugin event: a refusal leaves it unlit this time.
            if me.remaining_fire_ticks >= 0
                && !crate::entity::hooks::rejects_combust(
                    me,
                    mob.mob_type.entity_type(),
                    crate::entity::hooks::CombustCause::Fire,
                    160,
                )
            {
                ignite_for_ticks(me, mob, mth::floor_f32(8.0 * 20.0));
            }
        }
        Action::Effect(EffectType::LavaIgnite) => {
            if !crate::entity::hooks::rejects_combust(
                me,
                mob.mob_type.entity_type(),
                crate::entity::hooks::CombustCause::Lava,
                300,
            ) {
                ignite_for_ticks(me, mob, mth::floor_f32(15.0 * 20.0));
            }
        }
        Action::Effect(EffectType::Extinguish) => {
            me.remaining_fire_ticks = me.remaining_fire_ticks.min(0);
        }
        Action::HurtInFire(damage) => {
            living::hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::InFire),
                damage,
            );
        }
        Action::LavaHurt => {
            let hurt = living::hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::Lava),
                4.0,
            );
            if hurt && !mob.silent {
                me.random.next_float();
            }
        }
        // `Entity.mayInteract` 对生物恒真，只看 `isOnFire()`。
        // `Entity.mayInteract` is always true for mobs; only `isOnFire()` matters.
        Action::CauldronOnFire(pos, state) => {
            if living::is_on_fire(me.remaining_fire_ticks, mob) {
                ctx.emit(Command::CauldronOnFire { pos, state }, me);
            }
        }
        Action::MeltPowderSnow(pos) => {
            if living::is_on_fire(me.remaining_fire_ticks, mob)
                && ctx.blocks().block_game_rules().mob_griefing
            {
                ctx.emit(Command::MeltPowderSnow { pos }, me);
            }
        }
    }
}

/// `Entity.igniteForSeconds(8)` 走 `LivingEntity.igniteForTicks`，再把
/// 燃烧时间属性乘进去。白天燃烧和僵尸着火传染共用这一层。
///
/// `Entity.igniteForSeconds(8)` via `LivingEntity.igniteForTicks`.
pub(crate) fn ignite_for_seconds(me: &mut Entity, mob: &mut Mob, seconds: f32) {
    ignite_for_ticks(me, mob, mth::floor_f32(seconds * 20.0));
}

/// `LivingEntity.igniteForTicks` → `Entity.igniteForTicks`：燃烧时间属性是 1。
fn ignite_for_ticks(me: &mut Entity, mob: &mut Mob, ticks: i32) {
    let burning = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::BURNING_TIME);
    let ticks = mth::ceil(f64::from(ticks) * burning);
    if me.remaining_fire_ticks < ticks {
        me.remaining_fire_ticks = ticks;
    }
    mob.ticks_frozen = 0;
}

/// `checkInsideBlocks(List, collector)`。
fn check_inside_blocks(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    movements: &[Movement],
    collector: &mut Collector,
) {
    let mut visited: Vec<BlockPos> = Vec::new();
    for movement in movements {
        let mut pos = movement.from;
        let delta = movement.to.subtract(movement.from);
        let mut left = 16;
        match movement.original {
            Some(original) if delta.length_sqr() > 0.0 => {
                for axis in Direction::axis_step_order(original) {
                    let amount = axis_component(delta, axis);
                    if amount != 0.0 {
                        let to = offset_along(pos, axis, amount);
                        left -=
                            inside_between(me, mob, ctx, pos, to, &mut visited, left, collector);
                        pos = to;
                    }
                }
            }
            _ => {
                left -= inside_between(
                    me,
                    mob,
                    ctx,
                    movement.from,
                    movement.to,
                    &mut visited,
                    16,
                    collector,
                );
            }
        }
        if left <= 0 {
            inside_between(
                me,
                mob,
                ctx,
                movement.to,
                movement.to,
                &mut visited,
                1,
                collector,
            );
        }
    }
}

/// 生物的 `BubbleColumnBlock.entityInside`（`isPrecise` 已判过）：走 `Entity` 的
/// `handleOnAboveBubbleColumn` / `handleOnInsideBubbleColumn`。`canSimulateMovement()` 是
/// `AUTHORITATIVE_SIDE`：控制它的乘客是玩家时服务端不改速度。
///
/// A mob's `BubbleColumnBlock.entityInside` (`isPrecise` already checked), through `Entity`'s
/// handlers. With a player controlling it the server leaves the speed alone.
fn bubble_column_inside(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    down: bool,
) {
    let above = crate::entity::bubble_column::open_above(ctx.blocks(), pos);
    let simulates = living::controlling_player(me, mob, ctx).is_none();
    if simulates {
        me.delta = crate::entity::bubble_column::entity_speed(me.delta, down, above);
    }
    if above {
        ctx.emit(
            crate::entity::ctx::Command::BubbleColumnParticles { pos },
            me,
        );
    } else {
        me.fall_distance = 0.0;
    }
}

/// `checkInsideBlocks(from, to, collector, visited, max)`，返回最后的迭代号加一。
#[expect(clippy::too_many_arguments, reason = "官方方法就是这几个参数")]
fn inside_between(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    from: Vec3,
    to: Vec3,
    visited: &mut Vec<BlockPos>,
    max: i32,
    collector: &mut Collector,
) -> i32 {
    let target = me.make_bounding_box_at(to).deflate(1.0e-5, 1.0e-5, 1.0e-5);
    let long_move =
        from.distance_to_sqr(to) > 0.999_990_000_000_252_6_f64 * 0.999_990_000_000_252_6;
    let mut last = 0;
    let debug = ctx.blocks().debug_intersections();
    for_each_block_intersected_between(from, to, target, &mut |pos, iteration| {
        if iteration >= max || !living::is_alive(me, mob) {
            return false;
        }
        last = iteration;
        let state = ctx.blocks().block_state(pos);
        if state.is_air() {
            if debug {
                ctx.emit(
                    crate::entity::ctx::Command::DebugIntersection(
                        crate::game_event::registry::DebugEvent::intersection(pos, false, false),
                    ),
                    me,
                );
            }
            return true;
        }
        let inside = shape::entity_inside_boxes(state, pos, entity_context(me, mob));
        let from_box = me.make_bounding_box_at(from);
        let in_block = shape::is_unit_cube(&inside)
            || from_box.collided_along_vector(to.subtract(from), &world_boxes(&inside, pos));
        let fluid = state.fluid();
        let in_fluid = !fluid.is_empty()
            && fluid_box(ctx.blocks(), pos, fluid)
                .is_some_and(|bounds| from_box.collided_along_vector(to.subtract(from), &[bounds]));
        if debug {
            ctx.emit(
                crate::entity::ctx::Command::DebugIntersection(
                    crate::game_event::registry::DebugEvent::intersection(pos, in_block, in_fluid),
                ),
                me,
            );
        }
        if !(in_block || in_fluid) || visited.contains(&pos) {
            return true;
        }
        visited.push(pos);
        if in_block {
            let precise = long_move
                || target.intersects(Aabb::new(
                    f64::from(pos.x),
                    f64::from(pos.y),
                    f64::from(pos.z),
                    f64::from(pos.x + 1),
                    f64::from(pos.y + 1),
                    f64::from(pos.z + 1),
                ));
            collector.advance_step(iteration);
            if state.is(blocks::BUBBLE_COLUMN) {
                if precise {
                    bubble_column_inside(me, mob, ctx, pos, state.get(crate::state::DRAG));
                }
            } else {
                entity_inside(me, mob, ctx, state, pos, collector);
            }
        }
        if in_fluid {
            collector.advance_step(iteration);
            if fluid.is_tagged(fluid_tags::LAVA) {
                collector.apply(EffectType::ClearFreeze);
                collector.apply(EffectType::LavaIgnite);
                collector.run_after(EffectType::LavaIgnite, Action::LavaHurt);
            } else if fluid.is_tagged(fluid_tags::WATER) {
                collector.apply(EffectType::Extinguish);
            }
        }
        true
    });
    last + 1
}

fn entity_context(me: &Entity, mob: &Mob) -> shape::EntityContext {
    shape::EntityContext {
        fall_distance: me.fall_distance,
        bottom: me.position.y,
        falling_block: false,
        descending: false,
        placement: false,
        powder_snow_walkable: mob.walks_on_powder_snow(),
        stands_on_lava: mob.mob_type == super::MobType::Strider,
    }
}

/// 方块的 `entityInside`：牛会碰到的那些。
fn entity_inside(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    state: BlockState,
    pos: BlockPos,
    collector: &mut Collector,
) {
    if let Some(kind) = crate::portal_travel::PortalKind::of(state) {
        super::living::enter_portal(me, mob, ctx, pos, kind);
    } else if crate::behaviour::entity_inside::writes_world(state) {
        // 压力板、绊线：官方当场改方块，这里当场发出去。
        // Pressure plates and tripwires write the world right away, as in vanilla.
        let entity = crate::behaviour::entity_inside::InsideEntity::of_mob(me, mob);
        ctx.emit(
            super::super::ctx::Command::EntityInsideBlocks {
                cells: vec![(pos, state)],
                entity,
            },
            me,
        );
    } else if state.is(blocks::CACTUS) {
        living::hurt_server(
            me,
            mob,
            ctx,
            DamageSource::environment(DamageKind::Cactus),
            1.0,
        );
    } else if state.is_a(BlockAncestor::CampfireBlock) {
        // `CampfireBlock.entityInside`：点着时当场 `hurt(campfire, fireDamage)`，营火 1、
        // 灵魂营火 2。
        // `CampfireBlock.entityInside`: when lit, `hurt(campfire, fireDamage)` right away, 1 for a
        // campfire and 2 for a soul campfire.
        if state.try_get(LIT).unwrap_or(false) {
            living::hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::Campfire),
                campfire_damage(state),
            );
        }
    } else if state.is(blocks::HONEY_BLOCK) {
        honey_slide(me, mob, ctx, pos);
    } else if state.is(blocks::SWEET_BERRY_BUSH)
        && !matches!(mob.mob_type, super::MobType::Fox | super::MobType::Bee)
    {
        // 狐狸（和蜜蜂）不被浆果丛卡住也不扎。
        // Foxes (and bees) are neither slowed nor pricked by berry bushes.
        me.fall_distance = 0.0;
        me.stuck_speed_multiplier = Vec3::new(f64::from(0.8_f32), 0.75, f64::from(0.8_f32));
        if state.try_get(AGE_3).unwrap_or(0) != 0 {
            let moved = living::controlling_player_movement(me, mob, ctx)
                .unwrap_or_else(|| me.old_position.subtract(me.position));
            if moved.x * moved.x + moved.z * moved.z > 0.0
                && (moved.x.abs() >= f64::from(0.003_f32) || moved.z.abs() >= f64::from(0.003_f32))
            {
                living::hurt_server(
                    me,
                    mob,
                    ctx,
                    DamageSource::environment(DamageKind::SweetBerryBush),
                    1.0,
                );
            }
        }
    } else if state.is_a(BlockAncestor::WebBlock) {
        // `Spider.makeStuckInBlock` 对蜘蛛网直接返回：既不减速也不清摔落距离。
        // `Spider.makeStuckInBlock` returns early for cobwebs: no slowdown, no fall reset.
        if !mob.mob_type.climbs_walls() {
            me.fall_distance = 0.0;
            me.stuck_speed_multiplier = Vec3::new(0.25, f64::from(0.05_f32), 0.25);
        }
    } else if state.is_a(BlockAncestor::PowderSnowBlock) {
        // 活体只在 `getInBlockState()`（脚下那一格）也是细雪时才卡住、才发雪花粒子：
        // `getKnownMovement()` 水平上动了才 `nextBoolean()`，为真再取两个
        // `randomBetween`，发一个雪花粒子包。
        // A living entity is stuck, and sends snowflakes, only when `getInBlockState()` (the
        // feet cell) is powder snow too: `nextBoolean()` when `getKnownMovement()`
        // moves horizontally, then two `randomBetween` and one snowflake
        // packet when true.
        if ctx
            .blocks()
            .block_state(me.block_position())
            .is(blocks::POWDER_SNOW)
        {
            me.fall_distance = 0.0;
            me.stuck_speed_multiplier = Vec3::new(f64::from(0.9_f32), 1.5, f64::from(0.9_f32));
            let known = living::controlling_player_movement(me, mob, ctx).unwrap_or(me.delta);
            let random = ctx.blocks();
            if let Some(flake) = crate::entity::powder_snow::snowflake(
                known,
                (me.position.x, me.position.z),
                pos,
                || random.level_random_boolean(),
                || random.level_random_float(),
            ) {
                mob.events.push(super::MobEvent::Snowflake(flake));
            }
        }
        collector.run_before(EffectType::Extinguish, Action::MeltPowderSnow(pos));
        collector.apply(EffectType::Freeze);
        collector.apply(EffectType::Extinguish);
    } else if state.is_a(BlockAncestor::BaseFireBlock) {
        let damage = if state.is(blocks::SOUL_FIRE) {
            2.0
        } else {
            1.0
        };
        collector.apply(EffectType::ClearFreeze);
        collector.apply(EffectType::FireIgnite);
        collector.run_after(EffectType::FireIgnite, Action::HurtInFire(damage));
    } else if state.is_a(BlockAncestor::LavaCauldronBlock) {
        collector.apply(EffectType::ClearFreeze);
        collector.apply(EffectType::LavaIgnite);
        collector.run_after(EffectType::LavaIgnite, Action::LavaHurt);
    } else if state.is_a(BlockAncestor::LayeredCauldronBlock) {
        // `runBefore(EXTINGUISH, ...)`：灭火之前先看着没着火，着火就让锅降一层。
        // `runBefore(EXTINGUISH, ...)`: before putting the fire out, a burning mob lowers the
        // cauldron one level.
        collector.run_before(EffectType::Extinguish, Action::CauldronOnFire(pos, state));
        collector.apply(EffectType::Extinguish);
    } else if mob.mob_type == super::MobType::Ravager
        && (state.is_a(BlockAncestor::CropBlock) || state.is_a(BlockAncestor::PitcherCropBlock))
        && ctx.blocks().block_game_rules().mob_griefing
    {
        // `CropBlock` / `PitcherCropBlock.entityInside`：劫掠兽在 `mobGriefing` 开着时
        // `destroyBlock(pos, true, ravager)`，掉落和 `BLOCK_DESTROY` 都带着它。
        // `CropBlock` / `PitcherCropBlock.entityInside`: a ravager calls
        // `destroyBlock(pos, true, ravager)` while `mobGriefing` is on, so the drops and
        // `BLOCK_DESTROY` carry it.
        ctx.emit(Command::DestroyBlock { pos, drop: true }, me);
    } else if state.is_a(BlockAncestor::EyeblossomBlock) {
        eyeblossom_poisons_bee(mob, ctx, state);
    } else if state.is_a(BlockAncestor::WitherRoseBlock) {
        wither_rose_withers(me, mob, ctx);
    }
}

/// `HoneyBlock.entityInside` 给生物：贴着侧面往下滑时 `doSlideMovement`（压住速度、清摔落距离），
/// 再跑 `maybeDoSlideEffects`（活体都算）：两次世界随机数决定滑落声（静音的不出声）和实体事件 53。
///
/// `HoneyBlock.entityInside` for a mob: sliding down a side runs `doSlideMovement` (capping the
/// speed, resetting the fall distance), then `maybeDoSlideEffects` (every living entity counts):
/// two level-random rolls for the slide sound (none when silent) and entity event 53.
fn honey_slide(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx, pos: BlockPos) {
    if !crate::entity::honey_slide::is_sliding_down(
        pos,
        me.on_ground,
        me.position,
        me.delta.y,
        me.dimensions.0,
    ) {
        return;
    }
    me.delta = crate::entity::honey_slide::slide_delta(me.delta);
    me.fall_distance = 0.0;
    // `Entity.playSound` 用 `getSoundSource()`，和 [`living::play_sound`] 一样分敌对和中立。
    // `Entity.playSound` uses `getSoundSource()`, split hostile / neutral as in
    // [`living::play_sound`].
    let source = (!mob.silent).then(|| {
        if mob.mob_type.sound_is_hostile() || super::rabbit::is_evil(mob) {
            mc_bamboo_data::sounds::HOSTILE
        } else {
            mc_bamboo_data::sounds::NEUTRAL
        }
    });
    ctx.emit(Command::HoneySlideEffects { source }, me);
}

/// `WitherRoseBlock.getBeeInteractionEffect`：凋零 40 刻，等级 0。
const WITHER_ROSE_TICKS: i32 = 40;

/// `WitherRoseBlock.entityInside`：不是和平难度、对 `wither` 伤害不免疫的生物挂上
/// [`WITHER_ROSE_TICKS`] 刻凋零。免疫的种类（凋灵骷髅、凋灵）由 `addEffect` 自己挡掉。
///
/// `WitherRoseBlock.entityInside`: outside peaceful, a mob not invulnerable to `wither`
/// damage gets [`WITHER_ROSE_TICKS`] ticks of wither. Immune kinds (wither skeletons, the
/// wither) are turned away by `addEffect` itself.
fn wither_rose_withers(me: &Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if ctx.blocks().difficulty() == 0
        || living::is_invulnerable_to(me, mob, &DamageSource::environment(DamageKind::Wither))
    {
        return;
    }
    living::add_effect(
        mob,
        super::effects::EffectInstance::new(
            mc_bamboo_data::registries::mob_effect::WITHER,
            WITHER_ROSE_TICKS,
        ),
    );
}

/// `EyeblossomBlock.getBeeInteractionEffect`：中毒 25 刻。
const EYEBLOSSOM_BEE_POISON_TICKS: i32 = 25;

/// `EyeblossomBlock.entityInside`：不是和平难度时，吸引蜜蜂的眼眸花（只有张开的那种在
/// `#bee_attractive` 里）让还没中毒的蜜蜂中毒。
///
/// `EyeblossomBlock.entityInside`: outside peaceful, an eyeblossom that attracts bees (only
/// the open one is in `#bee_attractive`) poisons a bee that is not poisoned yet.
fn eyeblossom_poisons_bee(mob: &mut Mob, ctx: &mut dyn EntityCtx, state: BlockState) {
    use mc_bamboo_data::registries::mob_effect;
    if ctx.blocks().difficulty() == 0
        || mob.mob_type != super::MobType::Bee
        || !super::bee_goals::attracts_bees(state)
        || mob.effects.has(mob_effect::POISON)
    {
        return;
    }
    living::add_effect(
        mob,
        super::effects::EffectInstance::new(mob_effect::POISON, EYEBLOSSOM_BEE_POISON_TICKS),
    );
}

// ---- 流体 ----

/// `Entity.updateFluidInteraction` 加 `EntityFluidInteraction.update`。
/// 刚落水时（`doWaterSplashEffect`）在加水流之前取完随机数，返回音量和音高，调用方据此放
/// 溅水声、发 `SPLASH`（见 [`play_mob_splash`]）。`controller` 是控制者乘客的速度。
///
/// Returns the volume and pitch when the entity just splashed into water
/// (`doWaterSplashEffect`, drawn before any current is added); the caller plays the sound
/// and posts `SPLASH` from that (see [`play_mob_splash`]). `controller` is the controlling
/// passenger's velocity.
#[must_use]
pub(crate) fn update_fluid_interaction(
    me: &mut Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    controller: Option<Vec3>,
) -> Option<Splash> {
    mob.fluid_trackers.clear();
    let bounds = me.bounding_box().deflated(0.001);
    let x0 = mth::floor(bounds.min_x);
    let y0 = mth::floor(bounds.min_y);
    let z0 = mth::floor(bounds.min_z);
    let x1 = mth::ceil(bounds.max_x) - 1;
    let y1 = mth::ceil(bounds.max_y) - 1;
    let z1 = mth::ceil(bounds.max_z) - 1;
    let mut water = Accumulator::default();
    let mut lava = Accumulator::default();
    if fluid_area_loaded(view, x0 - 1, y0, z0 - 1, x1 + 1, y1, z1 + 1) {
        let entity_min_y = me.position.y;
        let block_x = mth::floor(me.position.x);
        let block_z = mth::floor(me.position.z);
        let eye = me.position.y + f64::from(mob.eye_height);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let pos = BlockPos::new(x, y, z);
                    let fluid = view.fluid_state(pos);
                    if fluid.is_empty() {
                        continue;
                    }
                    let fy = f64::from(y);
                    let top = fy + f64::from(view.fluid_height(fluid, pos));
                    if top < bounds.min_y {
                        continue;
                    }
                    let index = living::tracker_for(&mut mob.fluid_trackers, fluid.fluid());
                    if x == block_x && z == block_z && eye >= fy {
                        let camera = fy + f64::from(camera_height(view, fluid, pos));
                        if eye <= camera {
                            mob.fluid_trackers[index].eyes_inside = true;
                        }
                    }
                    let tracker = &mut mob.fluid_trackers[index];
                    tracker.height = mth::java_max(top - entity_min_y, tracker.height);
                    let height = tracker.height;
                    let accumulator = if fluid.is_tagged(fluid_tags::WATER) {
                        &mut water
                    } else if fluid.is_tagged(fluid_tags::LAVA) {
                        &mut lava
                    } else {
                        continue;
                    };
                    let mut flow = flow_vector(view, pos, fluid);
                    accumulator.height = mth::java_max(height, accumulator.height);
                    if accumulator.height < 0.4 {
                        flow = flow.scale(accumulator.height);
                    }
                    accumulator.current = accumulator.current.add(flow);
                    accumulator.count += 1;
                }
            }
        }
    }
    let in_water = living::fluid_height(mob, fluid_tags::WATER) > 0.0;
    let in_lava = living::fluid_height(mob, fluid_tags::LAVA) > 0.0;
    let mut splashed = None;
    if in_water {
        me.fall_distance = 0.0;
        if !me.in_water && !me.first_tick {
            splashed = Some(splash(me, controller));
        }
    }
    me.in_water = in_water;
    // `isPushedByFluid()` 为假的（水生生物）不吃水流。
    // Mobs whose `isPushedByFluid()` is false (water creatures) ignore currents.
    if !mob.mob_type.is_pushed_by_fluid() {
        return splashed;
    }
    if in_water && water.count > 0 {
        apply_current(me, &water.current, 0.014);
    }
    if in_lava && lava.count > 0 {
        let scale = crate::entity::item::lava_current_scale(view.dimension());
        apply_current(me, &lava.current, scale);
    }
    splashed
}

/// `doWaterSplashEffect` 末尾的 `this.gameEvent(SPLASH)`：来源是自己，在精确坐标。
///
/// The `this.gameEvent(SPLASH)` closing `doWaterSplashEffect`: the entity itself, at its position.
pub(crate) fn emit_splash(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    ctx.emit(
        crate::entity::ctx::Command::GameEvent {
            event: crate::game_event::GameEvent::Splash,
            position: me.position,
            context: crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        },
        me,
    );
}

#[derive(Default)]
struct Accumulator {
    height: f64,
    current: Vec3,
    count: i32,
}

/// `hasFluidAndLoaded` 的加载部分：按区块坐标逐个看。
fn fluid_area_loaded(
    view: &dyn BlockView,
    x0: i32,
    y0: i32,
    z0: i32,
    x1: i32,
    y1: i32,
    z1: i32,
) -> bool {
    for chunk_z in (z0 >> 4)..=(z1 >> 4) {
        for chunk_x in (x0 >> 4)..=(x1 >> 4) {
            let probe = BlockPos::new(
                chunk_x << 4,
                y0.max(view.min_y()).min(view.max_y()),
                chunk_z << 4,
            );
            if !view.is_loaded(probe) {
                return false;
            }
        }
    }
    let _ = y1;
    true
}

/// `FluidState.getHeightForCamera`。
fn camera_height(view: &dyn BlockView, fluid: FluidState, pos: BlockPos) -> f32 {
    if fluid.is_source()
        && view
            .block_state(pos.above())
            .is_face_sturdy(Direction::Down, SupportType::Full)
    {
        1.0
    } else {
        view.fluid_height(fluid, pos)
    }
}

/// `doWaterSplashEffect` 的溅水声参数。 / The splash sound of `doWaterSplashEffect`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Splash {
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

impl Splash {
    /// 音量小于 0.25 时放 `getSwimSplashSound()`，否则 `getSwimHighSpeedSplashSound()`。
    ///
    /// Below 0.25 the volume picks `getSwimSplashSound()`, otherwise
    /// `getSwimHighSpeedSplashSound()`.
    pub(crate) fn is_slow(self) -> bool {
        self.volume < 0.25
    }

    /// 非生物（`getSwimSplashSound` 两个都是 `GENERIC_SPLASH`）：不静音才放声音，然后发
    /// `SPLASH`。
    ///
    /// A non-living entity (both splash sounds are `GENERIC_SPLASH`): the sound unless
    /// silent, then `SPLASH`.
    pub(crate) fn play(
        self,
        me: &mut Entity,
        ctx: &mut dyn EntityCtx,
        source: mc_bamboo_data::sounds::SoundSource,
        silent: bool,
    ) {
        if !silent {
            ctx.emit(
                Command::PlaySound {
                    sound: mc_bamboo_data::sounds::sound_event("minecraft:entity.generic.splash"),
                    source,
                    position: me.position,
                    volume: self.volume,
                    pitch: self.pitch,
                },
                me,
            );
        }
        emit_splash(me, ctx);
    }
}

/// 生物的 `doWaterSplashEffect` 声音和 `SPLASH`：慢的那一声 `Monster` 一支和疣猪兽是
/// `HOSTILE_SPLASH`，海豚和美西螈各有自己的；快的那一声都是 `GENERIC_SPLASH`。
///
/// A mob's `doWaterSplashEffect` sound and `SPLASH`: the slow sound is `HOSTILE_SPLASH` for
/// the `Monster` branch and hoglins, and dolphins and axolotls have their own; the fast one is
/// always `GENERIC_SPLASH`.
pub(crate) fn play_mob_splash(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    splash: Splash,
) {
    play_mob_splash_sound(me, mob, splash);
    emit_splash(me, ctx);
}

/// [`play_mob_splash`] 的声音一半，不发 `SPLASH`。
///
/// The sound half of [`play_mob_splash`], without `SPLASH`.
pub(crate) fn play_mob_splash_sound(me: &mut Entity, mob: &mut Mob, splash: Splash) {
    let sound = if !splash.is_slow() {
        "minecraft:entity.generic.splash"
    } else {
        match mob.mob_type {
            super::MobType::Dolphin => "minecraft:entity.dolphin.splash",
            super::MobType::Axolotl => "minecraft:entity.axolotl.splash",
            super::MobType::Hoglin => "minecraft:entity.hostile.splash",
            kind if kind.is_monster_class() => "minecraft:entity.hostile.splash",
            _ => "minecraft:entity.generic.splash",
        }
    };
    living::play_sound(me, mob, sound, splash.volume, splash.pitch);
}

/// `doWaterSplashEffect` 里 `getControllingPassenger()` 的速度：玩家骑着时是服务端那份速度——
/// 载具在实体阶段先 tick，读到的是上一刻 `rideTick` 清零后、`ServerPlayer.doTick` 的 `travel`
/// 又填上的那份（主要是重力），不是零；生物骑手要能控制载具、载具不是 NoAI。没有乘客时一次
/// 查表都不做。
///
/// The `getControllingPassenger()` velocity of `doWaterSplashEffect`: for a riding player, the
/// server-side velocity. The vehicle ticks first in the entity phase, so it reads what last
/// tick's `ServerPlayer.doTick` `travel` put back after `rideTick` zeroed it (mostly gravity), not
/// zero. A mob rider must be able to control the vehicle, and the vehicle must not be NoAI.
/// Nothing is looked up without passengers.
pub(crate) fn splash_controller(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> Option<Vec3> {
    let &first = me.passengers.first()?;
    if first < crate::entity::FIRST_ENTITY_ID {
        return living::controlling_player(me, mob, ctx).map(|rider| rider.delta);
    }
    if mob.no_ai {
        return None;
    }
    let mut delta = None;
    ctx.with_other(first, &mut |rider| {
        if let crate::entity::KindPublic::Mob(rider_mob) = &rider.kind
            && rider_mob.mob_type.can_control_vehicle()
        {
            delta = Some(rider.delta);
        }
    });
    delta
}

/// 骑在载具上的玩家在服务端的速度（[`super::super::ctx::PlayerView::delta`]），玩家不在名单里
/// 时按零算。
///
/// A riding player's server-side velocity ([`super::super::ctx::PlayerView::delta`]), zero when
/// the player is not listed.
pub(crate) fn rider_delta(ctx: &dyn EntityCtx, player: crate::entity::EntityUid) -> Vec3 {
    ctx.blocks()
        .player_by_uid(player)
        .map_or(Vec3::default(), |view| view.delta)
}

/// `doWaterSplashEffect`：控制者乘客（没有就是自己）的速度定音量（乘客乘 0.9，自己乘 0.2），
/// 两个音高，再按宽度跑两轮粒子。
///
/// `doWaterSplashEffect`: the controlling passenger's velocity (or the entity's own) sets the
/// volume (times 0.9 for a passenger, 0.2 for itself), then the two pitch draws and two
/// particle loops sized by the width.
pub(crate) fn splash(me: &mut Entity, controller: Option<Vec3>) -> Splash {
    let (scale, movement) = match controller {
        Some(delta) => (0.9_f32, delta),
        None => (0.2_f32, me.delta),
    };
    let weight = f64::from(0.2_f32);
    let speed = (movement.x * movement.x * weight
        + movement.y * movement.y
        + movement.z * movement.z * weight)
        .sqrt() as f32;
    let volume = (speed * scale).min(1.0);
    let a = me.random.next_float();
    let b = me.random.next_float();
    let pitch = 1.0 + (a - b) * 0.4;
    let width = me.dimensions.0;
    let limit = 1.0 + width * 20.0;
    let mut index = 0;
    while (index as f32) < limit {
        me.random.next_double();
        me.random.next_double();
        me.random.next_double();
        index += 1;
    }
    index = 0;
    while (index as f32) < limit {
        me.random.next_double();
        me.random.next_double();
        index += 1;
    }
    Splash { volume, pitch }
}

#[cfg(test)]
mod tests {
    //! `TurtleEggBlock.stepOn` / `fallOn` / `canDestroyEgg` 的分派。
    //! Dispatch for `TurtleEggBlock.stepOn`, `fallOn` and `canDestroyEgg`.

    use super::*;
    use crate::{
        BlockTicks, Effect,
        entity::{
            ctx::{Command, EntityCtx, PreciseCtx},
            view::{SourceView, ViewFacts},
        },
        state::EGGS,
        testing::TestLevel,
        world::World,
    };
    use mc_bamboo_data::blocks;

    /// 着火的生物掉进水里，熄灭时响一声；没着火的不响。
    ///
    /// A burning mob hisses once when water puts it out; one that is not burning does not.
    #[test]
    fn water_putting_out_a_mob_hisses_once() {
        use crate::entity::mob::{MobEvent, MobType};
        let hisses = |fire: i32| {
            let mut level = crate::testing::TestLevel::new();
            for x in -2..=2 {
                for z in -2..=2 {
                    let floor = mc_bamboo_core::BlockPos::new(x, 63, z);
                    level.set(floor, BlockState(blocks::STONE));
                    for y in 1..=3 {
                        level.set(floor.offset(0, y, 0), BlockState(blocks::WATER));
                    }
                }
            }
            let mut schedule = crate::BlockTicks::new();
            let mut world = crate::World::new(&mut level, &mut schedule);
            let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
            zombie.remaining_fire_ticks = fire;
            world.spawn_entity(zombie);
            let mut heard = Vec::new();
            for _ in 0..5 {
                world.tick_entities();
                let events = world.level_mut().entities_table_mut().take_mob_events();
                for (_, events) in events {
                    heard.extend(events.into_iter().filter_map(|event| match event {
                        MobEvent::Sound {
                            sound: "minecraft:entity.generic.extinguish_fire",
                            volume,
                            pitch,
                            hostile,
                            ..
                        } => Some((volume, pitch, hostile)),
                        _ => None,
                    }));
                }
            }
            heard
        };
        let [(volume, pitch, hostile)] = hisses(100)[..] else {
            panic!("one hiss");
        };
        assert_eq!((volume, hostile), (0.7, true));
        assert!((1.2..=2.0).contains(&pitch), "{pitch}");
        assert!(hisses(0).is_empty());
    }

    #[test]
    fn berry_bush_contact_leaves_bees_and_foxes_unharmed_and_unstuck() {
        use crate::entity::mob::MobType;

        let pos = BlockPos::new(0, 64, 0);
        let bush = BlockState(blocks::SWEET_BERRY_BUSH).with(AGE_3, 3);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        for kind in [MobType::Fox, MobType::Bee, MobType::Cow] {
            let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            entity.old_position.x -= 0.1;
            entity.fall_distance = 1.0;
            let mut ctx = PreciseCtx::new(&mut world, entity.id);
            entity.with_mob(|me, mob| {
                let health = mob.health;
                entity_inside(me, mob, &mut ctx, bush, pos, &mut Collector::default());
                if kind == MobType::Cow {
                    assert_eq!(mob.health, health - 1.0);
                    assert_eq!(me.fall_distance, 0.0);
                    assert_eq!(
                        me.stuck_speed_multiplier,
                        Vec3::new(f64::from(0.8_f32), 0.75, f64::from(0.8_f32))
                    );
                } else {
                    assert_eq!(mob.health, health, "{kind:?}");
                    assert_eq!(me.fall_distance, 1.0, "{kind:?}");
                    assert_eq!(me.stuck_speed_multiplier, Vec3::default(), "{kind:?}");
                }
            });
        }
    }

    /// `CampfireBlock.entityInside`：点着的营火让活体受 1 点 `campfire` 伤害，灵魂营火 2 点；
    /// 熄灭的什么都不做。火焰免疫的生物不受伤（`campfire` 在 `#is_fire` 里）。
    ///
    /// `CampfireBlock.entityInside`: a lit campfire deals 1 `campfire` damage to the living, a soul
    /// campfire 2; an unlit one does nothing. Fire-immune mobs take none (`campfire` is in
    /// `#is_fire`).
    #[test]
    fn lit_campfires_hurt_living_mobs_by_their_fire_damage() {
        use crate::entity::mob::MobType;

        let pos = BlockPos::new(0, 64, 0);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let cases = [
            (blocks::CAMPFIRE, true, MobType::Cow, 1.0),
            (blocks::SOUL_CAMPFIRE, true, MobType::Cow, 2.0),
            (blocks::CAMPFIRE, false, MobType::Cow, 0.0),
            (blocks::SOUL_CAMPFIRE, true, MobType::Blaze, 0.0),
        ];
        for (block, lit, kind, expected) in cases {
            let state = BlockState(block).with(LIT, lit);
            let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
            let mut ctx = PreciseCtx::new(&mut world, entity.id);
            entity.with_mob(|me, mob| {
                let health = mob.health;
                entity_inside(me, mob, &mut ctx, state, pos, &mut Collector::default());
                assert_eq!(health - mob.health, expected, "{block} {lit} {kind:?}");
            });
        }
        assert!(DamageKind::Campfire.is_fire());
    }

    const EGG_POS: BlockPos = BlockPos::new(0, 63, 0);

    struct EggSource {
        griefing: bool,
    }

    impl crate::entity::view::BlockSource for EggSource {
        fn block_state(&self, pos: BlockPos) -> BlockState {
            if pos.y == EGG_POS.y {
                BlockState(blocks::TURTLE_EGG).with(EGGS, 4)
            } else {
                BlockState(blocks::AIR)
            }
        }

        fn facts(&self) -> ViewFacts {
            let mut facts = ViewFacts::default();
            facts.rules.mob_griefing = self.griefing;
            facts
        }
    }

    fn egg_source(griefing: bool) -> SourceView<EggSource> {
        SourceView::new(EggSource { griefing })
    }

    /// 收集一次 `step_on` 或 `fall_on` 发出的命令，而不是改世界。
    /// Collect the commands emitted by one `step_on` / `fall_on` instead of changing the world.
    struct CollectCtx<T: crate::entity::view::BlockSource> {
        view: SourceView<T>,
        commands: Vec<Command>,
        uid: crate::entity::EntityUid,
    }

    impl<T: crate::entity::view::BlockSource> CollectCtx<T> {
        fn new(view: SourceView<T>, uid: crate::entity::EntityUid) -> Self {
            Self {
                view,
                commands: Vec::new(),
                uid,
            }
        }
    }

    impl<T: crate::entity::view::BlockSource> EntityCtx for CollectCtx<T> {
        fn uid(&self) -> crate::entity::EntityUid {
            self.uid
        }

        fn blocks(&self) -> &dyn BlockView {
            &self.view
        }

        fn other(&self, _: crate::entity::EntityUid) -> Option<crate::entity::EntityPublic> {
            None
        }

        fn registered_uid(&self, _: &[u8; 16]) -> Option<crate::entity::EntityUid> {
            None
        }

        fn entity_uids(&self) -> Vec<crate::entity::EntityUid> {
            Vec::new()
        }

        fn for_each_other_in(&self, _: Aabb, _: &mut dyn FnMut(&crate::entity::EntityPublic)) {}

        fn for_each_other_uid_in(&self, _: Aabb, _: &mut dyn FnMut(crate::entity::EntityUid)) {}

        fn emit(&mut self, command: Command, _me: &mut Entity) {
            self.commands.push(command);
        }

        fn hurt_player(
            &mut self,
            _: crate::entity::EntityUid,
            _: DamageSource,
            _: f32,
            _: &mut Entity,
            _: &crate::entity::EntityPublic,
        ) -> bool {
            false
        }
    }

    /// `step_on` 发出的踩蛋命令，带官方的 1/100。
    /// The emitted trample command from `step_on`, with vanilla's 1 in 100 chance.
    fn stepped(kind: super::super::MobType, griefing: bool) -> Option<i32> {
        let mut me = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
        let mut ctx = CollectCtx::new(egg_source(griefing), me.id);
        let mut mob = me.kind.mob_mut().cloned().expect("a mob");
        step_on(
            &mut me,
            &mut mob,
            &mut ctx,
            EGG_POS,
            BlockState(blocks::TURTLE_EGG).with(EGGS, 4),
        );
        ctx.commands.into_iter().find_map(|command| match command {
            Command::TrampleTurtleEgg { chance, .. } => Some(chance),
            _ => None,
        })
    }

    /// `fall_on` 发出的踩蛋命令，带官方的 1/3。
    /// The emitted trample command from `fall_on`, with vanilla's 1 in 3 chance.
    fn fallen(kind: super::super::MobType, griefing: bool) -> Option<i32> {
        let mut me = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
        let mut ctx = CollectCtx::new(egg_source(griefing), me.id);
        let mut mob = me.kind.mob_mut().cloned().expect("a mob");
        fall_on(
            &mut me,
            &mut mob,
            &mut ctx,
            EGG_POS,
            BlockState(blocks::TURTLE_EGG).with(EGGS, 4),
            0.0,
        );
        ctx.commands.into_iter().find_map(|command| match command {
            Command::TrampleTurtleEgg { chance, .. } => Some(chance),
            _ => None,
        })
    }

    /// `canDestroyEgg`：海龟和蝙蝠都不踩，别的生物按 `mobGriefing`。
    /// `canDestroyEgg`: turtles and bats never trample; other mobs need `mobGriefing`.
    #[test]
    fn turtles_and_bats_never_trample_eggs() {
        for kind in [super::super::MobType::Turtle, super::super::MobType::Bat] {
            assert_eq!(stepped(kind, true), None, "{kind:?} must not step on eggs");
            assert_eq!(fallen(kind, true), None, "{kind:?} must not fall on eggs");
        }
        assert_eq!(stepped(super::super::MobType::Cow, true), Some(100));
        assert_eq!(fallen(super::super::MobType::Cow, true), Some(3));
    }

    /// `fallOn` 的 `instanceof Zombie` 豁免：僵尸一系落到蛋上不踩，走上去照踩。
    /// The `instanceof Zombie` exemption of `fallOn`: zombies do not trample on
    /// landing, but still do when walking.
    #[test]
    fn only_zombies_are_exempt_from_falling_on_eggs() {
        for kind in [
            super::super::MobType::Zombie,
            super::super::MobType::Husk,
            super::super::MobType::Drowned,
        ] {
            assert_eq!(fallen(kind, true), None, "{kind:?} fell on eggs");
            assert_eq!(stepped(kind, true), Some(100));
        }
        assert_eq!(fallen(super::super::MobType::Skeleton, true), Some(3));
    }

    /// `canDestroyEgg` 对非玩家生物要求 `mobGriefing`。
    /// `canDestroyEgg` requires `mobGriefing` for non-player mobs.
    #[test]
    fn mob_griefing_gates_mob_trampling() {
        assert_eq!(stepped(super::super::MobType::Cow, false), None);
        assert_eq!(fallen(super::super::MobType::Cow, false), None);
    }

    /// 命令落地时 `nextInt(chance) == 0` 才减一枚，并发 2001 事件带旧状态。
    /// The command only removes an egg on `nextInt(chance) == 0`, with a 2001 event
    /// carrying the old state.
    #[test]
    fn the_trample_command_decrements_the_clutch() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let egg = BlockState(blocks::TURTLE_EGG).with(EGGS, 4);
        level.set(EGG_POS, egg);
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(super::super::MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
        // 测试世界的随机源种子是 0，`nextInt(1)` 恒为 0；chance=1 让必踩。
        // The test world's random seed is 0; chance 1 always tramples.
        crate::entity::ctx::apply(
            Command::TrampleTurtleEgg {
                pos: EGG_POS,
                chance: 1,
            },
            &mut me,
            &mut world,
        );
        let effects = world.drain_effects();
        drop(world);
        assert_eq!(level.get(EGG_POS).get(EGGS), 3);
        assert!(effects.iter().any(|effect| matches!(
            *effect,
            Effect::LevelEvent {
                event: 2001,
                pos,
                data,
                except_initiator: false
            } if pos == EGG_POS && data == egg.0 as i32
        )));
    }

    /// `PreciseCtx` 存在，编译期确认两种驱动都能落地踩蛋命令。
    /// `PreciseCtx` exists so both drivers can apply the trample command.
    #[test]
    fn precise_context_applies_the_same_trample_command() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        level.set(EGG_POS, BlockState(blocks::TURTLE_EGG).with(EGGS, 2));
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(super::super::MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
        let mut ctx = PreciseCtx::new(&mut world, me.id);
        ctx.emit(
            Command::TrampleTurtleEgg {
                pos: EGG_POS,
                chance: 1,
            },
            &mut me,
        );
        // `ctx` 借着 `world`，两者都在这一段结束时离开作用域。
        // `ctx` borrows `world`; both leave scope at the end of this block.
        assert_eq!(level.get(EGG_POS).get(EGGS), 1);
    }

    struct PeacefulSource {
        difficulty: i32,
    }

    impl crate::entity::view::BlockSource for PeacefulSource {
        fn block_state(&self, _pos: BlockPos) -> BlockState {
            BlockState(blocks::AIR)
        }

        fn facts(&self) -> ViewFacts {
            ViewFacts {
                difficulty: self.difficulty,
                ..ViewFacts::default()
            }
        }
    }

    /// 让 `kind` 碰一次 `flower`，返回它身上中毒效果的剩余刻数。
    /// Let a `kind` mob touch `flower` once and return its poison duration.
    fn poison_after_touching(
        kind: super::super::MobType,
        flower: u32,
        difficulty: i32,
        poisoned: bool,
    ) -> Option<i32> {
        use mc_bamboo_data::registries::mob_effect;
        let mut me = Entity::by_mob_type(kind, Vec3::new(0.5, 64.0, 0.5));
        let mut ctx = CollectCtx::new(SourceView::new(PeacefulSource { difficulty }), me.id);
        let mut mob = me.kind.mob_mut().cloned().expect("a mob");
        if poisoned {
            mob.effects.add(super::super::effects::EffectInstance::new(
                mob_effect::POISON,
                400,
            ));
        }
        let mut collector = Collector::default();
        entity_inside(
            &mut me,
            &mut mob,
            &mut ctx,
            BlockState(flower),
            EGG_POS,
            &mut collector,
        );
        mob.effects
            .get(mob_effect::POISON)
            .map(|effect| effect.duration)
    }

    /// `EyeblossomBlock.entityInside`：非和平难度下，张开的眼眸花让没中毒的蜜蜂中毒 25 刻；
    /// 闭合的不在 `#bee_attractive` 里，别的生物不管，已经中毒的不刷新。
    ///
    /// `EyeblossomBlock.entityInside`: outside peaceful an open eyeblossom poisons a bee for
    /// 25 ticks; the closed one does not attract bees, other mobs are ignored and an existing
    /// poison is not refreshed.
    #[test]
    fn open_eyeblossoms_poison_bees() {
        use super::super::MobType;
        assert_eq!(
            poison_after_touching(MobType::Bee, blocks::OPEN_EYEBLOSSOM, 2, false),
            Some(25)
        );
        assert_eq!(
            poison_after_touching(MobType::Bee, blocks::CLOSED_EYEBLOSSOM, 2, false),
            None
        );
        assert_eq!(
            poison_after_touching(MobType::Bee, blocks::OPEN_EYEBLOSSOM, 0, false),
            None
        );
        assert_eq!(
            poison_after_touching(MobType::Cow, blocks::OPEN_EYEBLOSSOM, 2, false),
            None
        );
        assert_eq!(
            poison_after_touching(MobType::Bee, blocks::OPEN_EYEBLOSSOM, 2, true),
            Some(400)
        );
    }

    #[test]
    fn inside_visits_observe_the_step_budget_and_keep_contact_order() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        for x in 0..=2 {
            level.set(BlockPos::new(x, 64, 0), BlockState(blocks::WATER));
        }
        let from = Vec3::new(0.5, 64.0, 0.5);
        let to = Vec3::new(2.5, 64.0, 0.5);
        let mut me = Entity::by_mob_type(super::super::MobType::Cow, from);
        let mut mob = me.kind.mob_mut().cloned().unwrap();
        let mut world = World::new(&mut level, &mut ticks);
        let mut ctx = PreciseCtx::new(&mut world, me.id);
        let mut visited = Vec::new();
        let mut collector = Collector::default();
        for budget in [1, 16, 16] {
            inside_between(
                &mut me,
                &mut mob,
                &mut ctx,
                from,
                to,
                &mut visited,
                budget,
                &mut collector,
            );
            if budget == 1 {
                assert_eq!(visited, [BlockPos::new(0, 64, 0)]);
            }
        }
        assert_eq!(
            visited,
            [
                BlockPos::new(0, 64, 0),
                BlockPos::new(1, 64, 0),
                BlockPos::new(2, 64, 0)
            ]
        );
    }

    /// `PowderSnowBlock.entityInside`：活体脚下那一格也是细雪、`getKnownMovement()` 水平在动时，
    /// 世界随机数 `nextBoolean()` 为真就发一个雪花粒子，位置是 `(getX(), 细雪格 y + 1, getZ())`，
    /// 两个水平速度在 ±0.083333336 以内；不动时不发也不取数。
    ///
    /// `PowderSnowBlock.entityInside`: a living entity whose feet cell is powder snow too and
    /// whose `getKnownMovement()` moves horizontally sends one snowflake when the level random's
    /// `nextBoolean()` comes out true, at `(getX(), snow cell y + 1, getZ())` with both
    /// horizontal speeds within ±0.083333336; standing still sends and draws nothing.
    #[test]
    fn a_mob_moving_in_powder_snow_sends_snowflakes() {
        use super::super::{MobEvent, MobType};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        level.set(BlockPos::new(0, 63, 0), BlockState(blocks::STONE));
        let snow = BlockPos::new(0, 64, 0);
        level.set(snow, BlockState(blocks::POWDER_SNOW));
        let mut world = World::new(&mut level, &mut ticks);
        let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(0.5, 64.0, 0.5));
        cow.with_mob(|_, mob| mob.no_ai = true);
        let uid = world.spawn_entity(cow);
        let mut flakes = Vec::new();
        let run = |world: &mut World<'_>, flakes: &mut Vec<_>, delta: Vec3| {
            let seed = world.random().seed();
            world.with_listed_entity_mut(uid, &mut |entity| entity.delta = delta);
            world.tick_entities();
            let position = world.entity(uid).expect("cow").position;
            for (_, events) in world.level_mut().entities_table_mut().take_mob_events() {
                for event in events {
                    if let MobEvent::Snowflake(flake) = event {
                        flakes.push((flake, position));
                    }
                }
            }
            seed != world.random().seed()
        };
        assert!(
            !run(&mut world, &mut flakes, Vec3::default()),
            "不动时不取数"
        );
        assert!(flakes.is_empty());
        for _ in 0..20 {
            assert!(
                run(&mut world, &mut flakes, Vec3::new(0.01, 0.0, 0.0)),
                "水平在动就取数"
            );
        }
        assert!(!flakes.is_empty(), "20 刻里总有 nextBoolean 为真");
        for (flake, position) in flakes {
            assert_eq!(flake.position, Vec3::new(position.x, 65.0, position.z));
            assert!(flake.x_speed.abs() <= 0.083_333_336 && flake.z_speed.abs() <= 0.083_333_336);
        }
    }

    #[test]
    fn steering_item_switches_between_mount_ai_and_ridden_travel() {
        use super::super::{MobType, goals, throttle::test_player};
        use crate::entity::ctx::ThrottlePlan;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        let position = Vec3::new(0.5, 64., 0.5);
        for (kind, stick, wrong) in [
            (
                MobType::Pig,
                items::CARROT_ON_A_STICK,
                items::WARPED_FUNGUS_ON_A_STICK,
            ),
            (
                MobType::Strider,
                items::WARPED_FUNGUS_ON_A_STICK,
                items::CARROT_ON_A_STICK,
            ),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut rider = test_player(7, position);
            rider.yaw = 90.;
            rider.pitch = 30.;
            rider.delta = Vec3::new(0.25, 0., 0.);
            level.players.push(rider);
            let mut mount = Entity::by_mob_type(kind, position);
            mount.passengers = vec![7].into();
            let mob = mount.kind.mob_mut().unwrap();
            mob.equipment
                .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
            mob.pig_steering.boosting = true;
            mob.pig_steering.boost_time_total = 140;
            let mut boosts = 0;
            for (main, off, controlled) in [
                (0, 0, false),
                (stick, 0, true),
                (wrong, 0, false),
                (wrong, stick, true),
                (0, 0, false),
            ] {
                level.players[0].main_hand = main;
                level.players[0].off_hand = off;
                let mut world = World::new(&mut level, &mut ticks);
                let mut ctx = PreciseCtx::new(&mut world, mount.id);
                let mob = mount.kind.mob().unwrap();
                assert_eq!(
                    goals::has_controlling_passenger(&mount, mob, &ctx),
                    controlled,
                    "{kind:?} {main}/{off}"
                );
                assert_eq!(
                    splash_controller(&mount, mob, &ctx),
                    controlled.then_some(rider.delta)
                );
                mount.delta = Vec3::new(0.25, 0., 0.);
                let x = mount.position.x;
                living::tick(&mut mount, &mut ctx, ThrottlePlan::FULL);
                boosts += i32::from(controlled);
                let mob = mount.kind.mob().unwrap();
                assert_eq!(mob.pig_steering.boost_time, boosts);
                if controlled {
                    assert_eq!(mount.y_rot, 90.);
                    assert_eq!(mob.x_rot, 15.);
                    assert_eq!(mount.delta, Vec3::default());
                    assert_eq!(x, mount.position.x);
                } else {
                    assert_ne!(x, mount.position.x);
                    assert!(mob.no_action_time > 0);
                }
            }
        }
    }

    #[test]
    fn snow_and_berries_use_the_controlling_players_reported_movement() {
        use super::super::{MobType, throttle::test_player};
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
        let pos = BlockPos::new(0, 64, 0);
        let position = Vec3::new(0.5, 64.0, 0.5);
        for (kind, held, controlled) in [
            (MobType::Horse, 0, true),
            (MobType::Pig, items::CARROT_ON_A_STICK, true),
            (MobType::Pig, 0, false),
            (MobType::Strider, items::WARPED_FUNGUS_ON_A_STICK, true),
        ] {
            for moving_rider in [false, true] {
                let mut level = TestLevel::new();
                let mut ticks = BlockTicks::new();
                let mut rider = test_player(7, position);
                rider.off_hand = held;
                let motion = Vec3::new(0.125, 0.0, 0.0);
                if moving_rider {
                    rider.combat.known_movement = motion;
                }
                level.players.push(rider);
                level.set(pos, BlockState(blocks::POWDER_SNOW));
                let mut world = World::new(&mut level, &mut ticks);
                let mut me = Entity::by_mob_type(kind, position);
                me.passengers = vec![7].into();
                me.delta = if moving_rider {
                    Vec3::default()
                } else {
                    motion
                };
                me.old_position = me.position.subtract(me.delta);
                let before = world.random().seed();
                me.with_mob(|me, mob| {
                    mob.equipment
                        .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
                    entity_inside(
                        me,
                        mob,
                        &mut PreciseCtx::new(&mut world, me.id),
                        BlockState(blocks::POWDER_SNOW),
                        pos,
                        &mut Collector::new(),
                    );
                });
                let should_move = if controlled {
                    moving_rider
                } else {
                    !moving_rider
                };
                assert_eq!(
                    world.random().seed() != before,
                    should_move,
                    "{kind:?}, snow"
                );
                me.with_mob(|me, mob| {
                    let health = mob.health;
                    entity_inside(
                        me,
                        mob,
                        &mut PreciseCtx::new(&mut world, me.id),
                        BlockState(blocks::SWEET_BERRY_BUSH).with(AGE_3, 1),
                        pos,
                        &mut Collector::new(),
                    );
                    assert_eq!(mob.health < health, should_move, "{kind:?}, berries");
                });
            }
        }
    }

    /// 摔落免疫照官方 `minecraft:fall_damage_immune` 实体标签：旋风人、鸡、蜜蜂、铁傀儡
    /// 在标签里，僵尸、牛不在。
    ///
    /// Fall immunity follows the vanilla `minecraft:fall_damage_immune` entity tag.
    #[test]
    fn fall_damage_immunity_follows_the_entity_tag() {
        use crate::entity::mob::MobType;
        for kind in [
            MobType::Breeze,
            MobType::Chicken,
            MobType::Bee,
            MobType::IronGolem,
            MobType::CopperGolem,
            MobType::HappyGhast,
        ] {
            assert!(kind.fall_damage_immune(), "{kind:?}");
        }
        for kind in [MobType::Zombie, MobType::Cow, MobType::Villager] {
            assert!(!kind.fall_damage_immune(), "{kind:?}");
        }
    }
}
