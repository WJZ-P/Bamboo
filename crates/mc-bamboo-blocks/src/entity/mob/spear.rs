//! 僵尸持矛时的接近、冲锋和退让。 / Zombie spear approach, charge and retreat.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::data_component_type;
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    packet::play::EquipmentSlot,
};

use super::{Mob, MobType, goals, living};
use crate::entity::{Entity, KindPublic, ctx::EntityCtx};

/// 一次持矛追击的两个计时器和退让位置。 / Engagement timers and the retreat destination.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SpearUse {
    engage: i32,
    fleeing: i32,
    away: Option<Vec3>,
    done: bool,
}

/// 主手 `KINETIC_WEAPON` 的 `computeDamageUseDuration`；没有这个组件是 `None`。
///
/// The main hand's `KINETIC_WEAPON` `computeDamageUseDuration`; `None` without it.
pub(super) fn use_duration(mob: &Mob) -> Option<i32> {
    let held = mob.equipment.get(EquipmentSlot::MainHand);
    if held.is_empty() {
        return None;
    }
    let patch = held.patch();
    let ComponentValue::KineticWeapon {
        delay_ticks,
        damage_conditions,
        ..
    } = defaults::resolve(held.item, &patch, data_component_type::KINETIC_WEAPON)?
    else {
        return None;
    };
    Some(delay_ticks.wrapping_add(damage_conditions.map_or(0, |c| c.max_duration_ticks)))
}

impl SpearUse {
    pub(super) fn can_use(&self, mob: &Mob) -> bool {
        mob.using_item_flags & 1 == 0 && Self::able(mob)
    }

    fn able(mob: &Mob) -> bool {
        mob.target.is_some() && use_duration(mob).is_some()
    }

    pub(super) fn can_continue(&self, mob: &Mob) -> bool {
        !self.done && Self::able(mob)
    }

    pub(super) fn start(&mut self, mob: &mut Mob) {
        self.engage = -1;
        self.fleeing = -1;
        self.away = None;
        self.done = false;
        mob.aggressive = true;
    }

    pub(super) fn stop(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        mob.navigation.stop();
        mob.aggressive = false;
        stop_using(me, mob, ctx);
    }

    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        let Some(target) = goals::combat_target(me, mob, ctx) else {
            return;
        };
        let distance_sq = me.position.distance_to_sqr(target.position);
        let mounted = me.vehicle.is_some();
        let speed = charge_speed_modifier(me, ctx);
        let extra = if mounted { 2.0 } else { 0.0 };
        living::look_at(me, mob, target, 30.0);
        let eye = target.eye_position();
        mob.look.set_look_at(eye.x, eye.y, eye.z, 30.0, 30.0);
        let nav = living::nav_mob(me, mob, ctx.blocks());
        if self.engage < 0 {
            if distance_sq > 100.0 {
                mob.navigation
                    .move_to_entity(ctx.blocks(), &nav, target.position, speed, 1);
                return;
            }
            self.engage = goals::reduced_tick_delay(use_duration(mob).unwrap_or_default());
            start_using(me, mob, ctx);
        }
        if self.engage > 0 {
            self.engage -= 1;
            if self.engage == 0 {
                stop_using(me, mob, ctx);
                let gap = distance_sq.sqrt();
                self.away = goals::land_random_pos_away_range(
                    me,
                    mob,
                    ctx.blocks(),
                    ((9.0 + extra - gap).max(0.0), (11.0 + extra - gap).max(1.0)),
                    7,
                    target.position,
                );
                self.fleeing = 1;
            }
        }
        if self.fleeing > 0 {
            self.fleeing += 1;
            if self.fleeing > goals::reduced_tick_delay(100) {
                self.done = true;
                return;
            }
        }
        if let Some(away) = self.away {
            mob.navigation.move_to(ctx.blocks(), &nav, away, speed);
            if mob.navigation.is_done() {
                if self.fleeing > 0 {
                    self.done = true;
                } else {
                    self.away = None;
                }
            }
        } else {
            mob.navigation
                .move_to_entity(ctx.blocks(), &nav, target.position, speed, 1);
            if distance_sq < 4.0 || mob.navigation.is_done() {
                let gap = distance_sq.sqrt();
                self.away = goals::land_random_pos_away_range(
                    me,
                    mob,
                    ctx.blocks(),
                    (6.0 + extra - gap, 7.0 + extra - gap),
                    7,
                    target.position,
                );
            }
        }
    }
}

/// `getRootVehicle()` 是生物时的 `Mob.chargeSpeedModifier()`：骆驼尸壳 4、僵尸马 1.4，
/// 别的生物（没骑东西时就是自己）是 1。
///
/// `Mob.chargeSpeedModifier()` of the root vehicle when it is a mob: 4 for camel husks,
/// 1.4 for zombie horses, 1 for other mobs (the mob itself when not riding).
pub(super) fn charge_speed_modifier(me: &Entity, ctx: &dyn EntityCtx) -> f64 {
    if me.vehicle.is_none() {
        return 1.0;
    }
    let root = living::root_vehicle(me.id, me.vehicle, ctx);
    ctx.other(root)
        .and_then(|e| match e.kind {
            KindPublic::Mob(mount) => Some(mount.mob_type),
            _ => None,
        })
        .map_or(1.0, |kind| match kind {
            MobType::CamelHusk => 4.0,
            MobType::ZombieHorse => f64::from(1.4_f32),
            _ => 1.0,
        })
}

/// 生物 `startUsingItem(MAIN_HAND)` 举起主手的矛：记下这次使用、置使用标志，
/// 带 `interact_vibrations` 的矛发 `ITEM_INTERACT_START`。
///
/// A mob's `startUsingItem(MAIN_HAND)` raising the main-hand spear: record the use,
/// set the using flags, and emit `ITEM_INTERACT_START` for a vibrating spear.
pub(super) fn start_using(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let stack = mob.equipment.get(EquipmentSlot::MainHand);
    mob.events.push(super::MobEvent::Equipment(vec![(
        EquipmentSlot::MainHand,
        stack.clone(),
    )]));
    let vibrates = matches!(
        defaults::resolve(stack.item, &stack.patch(), data_component_type::USE_EFFECTS),
        Some(ComponentValue::UseEffects {
            interact_vibrations: true,
            ..
        })
    );
    mob.spear_charge = Some(Box::new(Charge {
        vibrates,
        item: stack.item,
        elapsed: 0,
        recent: Vec::new(),
    }));
    mob.using_item_flags = (mob.using_item_flags & !2) | 1;
    if vibrates {
        vibrate(me, ctx, crate::game_event::GameEvent::ItemInteractStart);
    }
}

/// 使用中的矛；重新举矛时清空接触记录。 / A raised spear and contacts since it was raised.
#[derive(Debug, Clone, PartialEq)]
pub struct Charge {
    vibrates: bool,
    item: i32,
    elapsed: i32,
    recent: Vec<(crate::entity::EntityUid, i64)>,
}

fn vibrate(me: &mut Entity, ctx: &mut dyn EntityCtx, event: crate::game_event::GameEvent) {
    ctx.emit(
        crate::entity::ctx::Command::GameEvent {
            event,
            position: me.position,
            context: crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        },
        me,
    );
}

/// 生物 `stopUsingItem()`：清使用标志，带 `interact_vibrations` 的矛发 `ITEM_INTERACT_FINISH`。
///
/// A mob's `stopUsingItem()`: clear the flags; a vibrating spear emits `ITEM_INTERACT_FINISH`.
pub(super) fn stop_using(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    mob.using_item_flags &= !3;
    if mob
        .spear_charge
        .take()
        .is_some_and(|charge| charge.vibrates)
    {
        vibrate(me, ctx, crate::game_event::GameEvent::ItemInteractFinish);
    }
}

#[derive(Clone, Copy)]
struct Contact {
    id: crate::entity::EntityUid,
    kind: i32,
    movement: Vec3,
    player: bool,
    mounted: bool,
    living: bool,
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

fn known_speed(entity: &crate::entity::EntityPublic, ctx: &dyn EntityCtx) -> Vec3 {
    living::public_rider_movement(entity, ctx).unwrap_or(entity.known_speed)
}

fn contacts(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx, reach: (f32, f32, f32)) -> Vec<Contact> {
    use crate::entity::arrow::{clip_entity_with_margin, clip_including_border, player_box};
    use mc_bamboo_core::Aabb;
    let view = ctx.blocks();
    let eye = Vec3::new(me.position.x, living::eye_y(me, mob), me.position.z);
    let look = Vec3::view_vector(mob.y_head_rot, mob.x_rot);
    let start = eye.add(look.scale(f64::from(reach.0)));
    let mut end = eye.add(look.scale(f64::from(reach.1) + dot(me.delta, look).max(0.0)));
    let collision = me.mob_collision_context(mob);
    if let Some(hit) = clip_including_border(view, eye, end, collision) {
        end = hit.location;
        if eye.distance_to_sqr(end) < eye.distance_to_sqr(start) {
            return Vec::new();
        }
    }
    let margin = f64::from(reach.2);
    let area = Aabb::new(
        start.x.min(end.x),
        start.y.min(end.y),
        start.z.min(end.z),
        start.x.max(end.x),
        start.y.max(end.y),
        start.z.max(end.z),
    )
    .inflated(1.0 + margin / 2.0);
    let mut hits = Vec::new();
    let root = living::root_vehicle(me.id, me.vehicle, ctx);
    // `Level.getEntities` 把末影龙的分体排在别的实体（含玩家）后面；`KineticWeapon` 把打中的
    // 分体换成龙本体（`parentMob`），同一头龙的后几个分体由接触冷却挡掉。龙本身 `isPickable` 假。
    // `Level.getEntities` lists dragon parts after every other entity (players included);
    // `KineticWeapon` swaps a hit part for the dragon (`parentMob`), and the contact cooldown
    // turns away its later parts. The dragon itself is not pickable.
    let mut parts: Vec<(Contact, Aabb)> = Vec::new();
    let mut intersects = |c: Contact, bb: Aabb| {
        if bb.contains(start.x, start.y, start.z)
            || clip_entity_with_margin(view, bb, start, end, collision, margin).is_some()
        {
            hits.push(c);
        }
    };
    ctx.for_each_other_in(area, &mut |other| {
        if let KindPublic::Mob(m) = &other.kind
            && let Some(boxes) = &m.dragon_parts
        {
            if other.uid != me.id && !other.removed {
                for bb in boxes.iter().filter(|bb| bb.intersects(area)) {
                    parts.push((
                        Contact {
                            id: other.uid,
                            kind: other.kind.entity_type(),
                            movement: known_speed(other, ctx),
                            player: false,
                            mounted: other.vehicle.is_some(),
                            living: true,
                        },
                        *bb,
                    ));
                }
            }
            return;
        }
        if other.uid == me.id
            || !other.is_pickable()
            || match &other.kind {
                KindPublic::Mob(m) => {
                    !m.is_alive()
                        || m.invulnerable_to_piercing
                        || (m.mob_type == MobType::ArmorStand && m.armor_stand.is_marker())
                }
                KindPublic::EndCrystal(c) => c.invulnerable,
                _ => false,
            }
        {
            return;
        }
        let other_root = living::root_vehicle(other.uid, other.vehicle, ctx);
        if root == other_root {
            return;
        }
        let movement = if other.uid == other_root {
            known_speed(other, ctx)
        } else {
            ctx.other(other_root)
                .map_or(other.known_speed, |e| known_speed(&e, ctx))
        };
        intersects(
            Contact {
                id: other.uid,
                kind: other.kind.entity_type(),
                movement,
                player: false,
                mounted: other.vehicle.is_some(),
                living: matches!(&other.kind, KindPublic::Mob(_)),
            },
            other.bounding_box(),
        );
    });
    view.for_each_player(&mut |p| {
        let bb = player_box(p);
        if p.alive && !p.spectator && bb.intersects(area) {
            let player_root = living::root_vehicle(p.uid, p.combat.vehicle, ctx);
            if player_root == root {
                return;
            }
            let velocity = p
                .combat
                .vehicle
                .and_then(|id| ctx.other(id))
                .map_or(p.combat.known_movement, |vehicle| {
                    known_speed(&vehicle, ctx)
                });
            intersects(
                Contact {
                    id: p.uid,
                    kind: mc_bamboo_data::registries::entity_type::PLAYER,
                    movement: velocity,
                    player: true,
                    mounted: p.combat.vehicle.is_some(),
                    living: true,
                },
                bb,
            );
        }
    });
    for (contact, bb) in parts {
        intersects(contact, bb);
    }
    hits
}

pub(super) fn use_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let Some(mut charge) = mob.spear_charge.take() else {
        return;
    };
    let held = mob.equipment.get(EquipmentSlot::MainHand);
    if held.is_empty() || held.item != charge.item || mob.using_item_flags & 1 == 0 {
        mob.spear_charge = Some(charge);
        stop_using(me, mob, ctx);
        return;
    }
    let patch = held.patch();
    let Some(ComponentValue::KineticWeapon {
        contact_cooldown_ticks,
        delay_ticks,
        dismount_conditions,
        knockback_conditions,
        damage_conditions,
        damage_multiplier,
        ..
    }) = defaults::resolve(held.item, &patch, data_component_type::KINETIC_WEAPON)
    else {
        mob.spear_charge = Some(charge);
        stop_using(me, mob, ctx);
        return;
    };
    let elapsed = charge.elapsed;
    charge.elapsed = charge.elapsed.saturating_add(1);
    if elapsed >= *delay_ticks {
        let duration = elapsed.wrapping_sub(*delay_ticks);
        // 网络物品也须满足 AttackRange 的存档范围，再按射线查询空间索引。
        // Apply the AttackRange codec bounds to wire items before querying the spatial index.
        let reach = match defaults::resolve(held.item, &patch, data_component_type::ATTACK_RANGE) {
            Some(ComponentValue::AttackRange {
                min_reach,
                max_reach,
                hitbox_margin,
                mob_factor,
                ..
            }) if (0.0..=64.0).contains(min_reach)
                && (0.0..=64.0).contains(max_reach)
                && (0.0..=1.0).contains(hitbox_margin)
                && (0.0..=2.0).contains(mob_factor) =>
            {
                (
                    min_reach * mob_factor,
                    max_reach * mob_factor,
                    *hitbox_margin,
                )
            }
            _ => (
                0.0,
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::ENTITY_INTERACTION_RANGE)
                    as f32,
                0.0,
            ),
        };
        let look = Vec3::view_vector(me.y_rot, mob.x_rot);
        let movement = me
            .vehicle
            .and_then(|id| ctx.other(living::root_vehicle(me.id, Some(id), ctx)))
            .map_or(me.known_speed, |e| known_speed(&e, ctx));
        let speed = dot(look, movement.scale(20.0));
        let now = ctx.blocks().game_time();
        let mut hits = Vec::new();
        for target in contacts(me, mob, ctx, reach) {
            if let Some((_, time)) = charge.recent.iter_mut().find(|(id, _)| *id == target.id) {
                if now.saturating_sub(*time) < i64::from(*contact_cooldown_ticks) {
                    continue;
                }
                *time = now;
            } else {
                charge.recent.push((target.id, now));
            }
            let relative = (speed - dot(look, target.movement.scale(20.0))).max(0.0);
            let test = |c: mc_bamboo_protocol::components::value::KineticCondition| {
                duration <= c.max_duration_ticks
                    && speed >= f64::from(c.min_speed) * f64::from(0.2_f32)
                    && relative >= f64::from(c.min_relative_speed) * f64::from(0.2_f32)
            };
            let damage = damage_conditions.is_some_and(test);
            let knockback = knockback_conditions.is_some_and(test);
            let dismount = dismount_conditions.is_some_and(test);
            if damage || knockback || dismount {
                let amount = mob
                    .attributes
                    .base(mc_bamboo_data::registries::attribute::ATTACK_DAMAGE)
                    as f32
                    + mc_bamboo_core::mth::floor(relative * f64::from(*damage_multiplier)) as f32;
                let dismount = dismount
                    && target.mounted
                    && !mc_bamboo_data::in_tag(
                        "minecraft:entity_type",
                        "minecraft:cannot_be_dismounted_by_item_usage",
                        target.kind,
                    );
                hits.push(Hit {
                    uid: target.id,
                    kind: target.kind,
                    player: target.player,
                    amount,
                    damage,
                    knockback,
                    dismount,
                    living: target.living,
                });
            }
        }
        if !hits.is_empty() {
            let kind = if let Some(ComponentValue::DamageType(id)) =
                defaults::resolve_in_world(held.item, &patch, data_component_type::DAMAGE_TYPE)
                    .as_deref()
            {
                super::DamageKind::from_id(*id)
            } else {
                None
            };
            let mut source =
                super::DamageSource::environment(kind.unwrap_or(super::DamageKind::MobAttack))
                    .with_non_player_cause(true);
            source.attacker = Some(me.id);
            source.direct = Some(me.id);
            source.attacker_uuid = Some(me.uuid);
            source.attacker_type = Some(mob.mob_type.entity_type());
            source.position = Some(me.position);
            if let Ok(weapon) = u16::try_from(held.item) {
                source = source.with_weapon(weapon);
            }
            source.disable_blocking_seconds = crate::shield::weapon_disable_seconds(held);
            source.post_attack = super::PostAttack::OnHurt;
            let mut draw = || ctx.blocks().level_random_float();
            source = source.with_armor_effectiveness(
                crate::enchantment::attack::armor_effectiveness_offset(
                    held,
                    None,
                    source.kind,
                    &mut draw,
                ),
            );
            let amount = crate::enchantment::attack::knockback(
                held,
                None,
                source.kind,
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::ATTACK_KNOCKBACK)
                    as f32,
                &mut draw,
            );
            let attacker = hits.iter().any(|hit| hit.player && hit.damage).then(|| {
                let mut whole = me.clone();
                whole.kind = crate::entity::EntityKind::Mob(Box::new(mob.clone()));
                Box::new(whole.split().public)
            });
            let yaw = f64::from(me.y_rot * (std::f32::consts::PI / 180.0));
            let batch = Hits {
                hits,
                source,
                attacker,
                held: held.clone(),
                knockback: amount,
                direction: (
                    f64::from(mc_bamboo_core::mth::sin(yaw)),
                    -f64::from(mc_bamboo_core::mth::cos(yaw)),
                ),
            };
            for hit in &batch.hits {
                if hit.knockback && hit.living {
                    me.delta = me.delta.multiply(0.6, 1.0, 0.6);
                    if amount > 0.0 {
                        me.delta = me.delta.multiply(0.6, 1.0, 0.6);
                    }
                }
            }
            if ctx.spear_hits(batch, me, mob) {
                mob.events.push(super::MobEvent::EntityEvent { event: 2 });
            }
        }
    }
    let finished = charge.elapsed >= 72_000;
    mob.spear_charge = Some(charge);
    if finished {
        stop_using(me, mob, ctx);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Hit {
    uid: crate::entity::EntityUid,
    kind: i32,
    player: bool,
    living: bool,
    amount: f32,
    damage: bool,
    knockback: bool,
    dismount: bool,
}

/// 同一次动能接触的目标；落地时按实际伤害结果触发命中反馈。
/// Contacts from one use tick. Hit feedback follows the damage results at commit time.
#[derive(Debug, Clone, PartialEq)]
pub struct Hits {
    hits: Vec<Hit>,
    source: super::DamageSource,
    held: mc_bamboo_protocol::item::ItemStack,
    attacker: Option<Box<crate::entity::EntityPublic>>,
    knockback: f32,
    direction: (f64, f64),
}

impl Hits {
    /// 逐个目标落地。`attacker` 是拿在手里的攻击者（精确驱动当场落地、并行驱动的落地阶段），
    /// 被打者的荆棘反打它。
    ///
    /// Lands each target in turn. `attacker` is the held attacker (the precise driver on the
    /// spot, the parallel commit), which the victim's Thorns hits back.
    pub(in crate::entity) fn apply(
        self,
        world: &mut crate::World,
        mut attacker: Option<(&mut crate::entity::Entity, &mut super::Mob)>,
    ) -> bool {
        let mut feedback = false;
        let _lent = self.source.direct.and_then(|uid| {
            crate::entity::hooks::lend_weapon(world, uid, || Some(self.held.clone()))
        });
        for hit in self.hits {
            let held = attacker.as_ref().map(|(me, mob)| (&**me, &**mob));
            let mut damage = hit.amount;
            let hurt = if hit.damage {
                let random = world.random();
                let amount = hit.amount
                    + crate::entity::weapon::damage_bonus(
                        &self.held,
                        hit.kind,
                        &mut crate::enchantment::attack::level_draw(random),
                    );
                damage = amount;
                if hit.player {
                    world.hurt_player_from_mob(
                        hit.uid,
                        self.source,
                        amount,
                        self.attacker.as_deref(),
                    )
                } else if hit.living {
                    world.hurt_mob_with_actor(hit.uid, self.source, amount, held)
                } else {
                    world.hurt_spear_nonliving(hit.uid, self.source, amount)
                }
            } else {
                false
            };
            if hit.knockback && hit.living {
                for (amount, extra) in [(0.4, false), (self.knockback, true)] {
                    if amount <= 0.0 {
                        continue;
                    }
                    let strength = f64::from(amount * 0.5);
                    if hit.player {
                        world.knock_back_player(hit.uid, strength, self.direction);
                    } else {
                        world.knockback_mob_with(
                            hit.uid,
                            strength,
                            self.direction,
                            damage,
                            extra,
                            |world| {
                                held.map(|(me, mob)| super::sulfur_cube::Hitter::held(me, mob))
                                    .or_else(|| {
                                        super::sulfur_cube::Hitter::of(
                                            &crate::entity::ctx::PreciseCtx::new(world, hit.uid),
                                            self.source.attacker?,
                                        )
                                    })
                            },
                        );
                    }
                }
            }
            if hit.dismount {
                world.spear_dismount(hit.uid, hit.player);
            }
            // `stabAttack`：打中之后在击退、下马、`hurtEnemy` 之后跑 `doPostAttackEffects`，先是
            // 被打者的荆棘，再是武器上的火焰附加 / 节肢杀手。延后落地的玩家伤害这一刻读不到
            // 装备，两边都交给落地的一方（伤害来源带着 `post_attack`）。
            // `stabAttack`: after a landed hit, the knockback, the dismount and `hurtEnemy`,
            // `doPostAttackEffects` runs the victim's Thorns, then the weapon's Fire Aspect /
            // Bane of Arthropods. A deferred player hit cannot read the equipment now; both
            // sides go to whoever lands it (the source carries `post_attack`).
            if hurt && after_hit(world, attacker.as_mut(), &hit, &self.source) {
                crate::entity::weapon::post_attack_effects(
                    world,
                    hit.uid,
                    &self.held,
                    hit.kind,
                    hit.player,
                    self.source.attacker,
                );
            }
            feedback |= hurt || hit.knockback || hit.dismount;
        }
        feedback
    }
}

/// 长矛命中后被打者一侧的效果。返回攻击者一侧要不要接着在这里跑：被打的是这一刻读不到的
/// 玩家时为假。
///
/// The victim-side post-attack effects of a spear hit. Returns whether the attacker side runs
/// here next: false for a player victim that cannot be read now.
fn after_hit(
    world: &mut crate::World,
    attacker: Option<&mut (&mut crate::entity::Entity, &mut super::Mob)>,
    hit: &Hit,
    source: &super::DamageSource,
) -> bool {
    use crate::entity::post_attack::{self, Victim};
    if !hit.living {
        return true;
    }
    let victim = if hit.player {
        Victim::Player(hit.uid)
    } else {
        Victim::Mob(hit.uid)
    };
    match attacker {
        Some((me, mob)) => {
            let mut ctx = crate::entity::ctx::PreciseCtx::new(world, me.id);
            post_attack::held_victim_side(me, mob, &mut ctx, victim, source).is_some()
        }
        None => world.post_attack_victim(victim).is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, World, testing::TestLevel};

    /// 冲锋的矛碰到末影龙的分体：`Level.getEntities` 收的是分体，`KineticWeapon` 换成龙本体；
    /// 龙本身 `isPickable` 假，分体不在射线上时什么也碰不到。改坏确认：候选不收分体时这条失败。
    ///
    /// A charging spear meets an ender dragon's parts: `Level.getEntities` lists the parts and
    /// `KineticWeapon` swaps them for the dragon; the dragon itself is not pickable, so with no
    /// part on the ray nothing is met.
    #[test]
    fn a_charging_spear_meets_dragon_parts_as_the_dragon() {
        for on_ray in [true, false] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut dragon = Entity::by_mob_type(MobType::EnderDragon, Vec3::new(0.5, 64.0, 4.0));
            if let Some(mob) = dragon.kind.mob_mut() {
                for part in &mut mob.dragon.parts {
                    part.position = if on_ray {
                        Vec3::new(0.5, 65.0, 2.5)
                    } else {
                        Vec3::new(6.5, 70.0, 9.5)
                    };
                }
            }
            let dragon = world.spawn_entity(dragon);
            let mut me = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
            me.id = dragon + 100;
            me.y_rot = 0.0;
            let mut mob = me.kind.mob_mut().expect("僵尸").clone();
            mob.y_head_rot = 0.0;
            mob.x_rot = 0.0;
            let ctx = crate::entity::ctx::PreciseCtx::new(&mut world, me.id);
            let met = contacts(&me, &mob, &ctx, (0.0, 4.0, 0.0));
            if on_ray {
                assert!(!met.is_empty(), "分体挡在矛前");
                assert!(
                    met.iter()
                        .all(|contact| contact.id == dragon && contact.living)
                );
            } else {
                assert!(met.is_empty(), "龙本身不算");
            }
        }
    }
}
