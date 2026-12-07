//! 铁傀儡的村庄目标：官方 `MoveTowardsTargetGoal` / `MoveBackToVillageGoal` /
//! `GolemRandomStrollInVillageGoal` / `OfferFlowerGoal` / `DefendVillageTargetGoal`。
//!
//! Bamboo 没有村民和村庄 POI，这里实现的是「周围没有村庄时」官方真正走的那条路径：
//! 朝目标用 `DefaultRandomPos.getPosTowards` 找落点、闲逛退回 `LandRandomPos.getPos`、
//! 回村找村庄段找不到就放弃。取数次数、顺序和随机数来源都照字节码。
//!
//! Iron-golem village goals, implemented along vanilla's no-villager/no-POI path.

use mc_bamboo_core::{Aabb, Vec3, mth};

use super::{
    Mob,
    goals::{combat_target, land_random_pos, pos_towards, reduced_tick_delay},
    living,
};
use crate::entity::{
    Entity, EntityUid,
    ctx::{Command, EntityCtx},
};

/// `DefaultRandomPos.getPosTowards` 的扇形半角，官方是编译期折好的 double 常量。
const TOWARDS_RADIANS: f64 = 1.570_796_370_506_286_6;

/// `MoveTowardsTargetGoal.canUse`：目标在 `within` 格内时，朝它抽 10 次落点。
pub(super) fn move_towards_can_use(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    within: f32,
    wanted: &mut Vec3,
    target: &mut Option<EntityUid>,
) -> bool {
    let Some(found) = combat_target(me, mob, ctx) else {
        return false;
    };
    if found.position.distance_to_sqr(me.position) > f64::from(within * within) {
        return false;
    }
    let Some(pos) = pos_towards(
        me,
        mob,
        ctx.blocks(),
        16,
        7,
        found.position,
        TOWARDS_RADIANS,
    ) else {
        return false;
    };
    *wanted = pos;
    *target = Some(found.uid);
    true
}

/// `MoveTowardsTargetGoal.canContinueToUse`。
pub(super) fn move_towards_can_continue(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    within: f32,
    target: Option<EntityUid>,
) -> bool {
    if mob.navigation.is_done() {
        return false;
    }
    let Some(uid) = target else {
        return false;
    };
    let Some(found) = combat_target(me, mob, ctx) else {
        return false;
    };
    found.uid == uid
        && found.health > 0.0
        && found.position.distance_to_sqr(me.position) < f64::from(within * within)
}

/// `RandomStrollGoal.canUse` 加 `getPosition()`。
///
/// `back` 为真时是 `MoveBackToVillageGoal`：没有村庄段，抽完 `nextInt(5)` 后
/// `findSectionClosestToVillage` 找不到别的段，`getPosition` 返回 null。
/// 否则是 `GolemRandomStrollInVillageGoal`：先用世界随机源抽一到两个 `nextFloat`
/// 决定走哪一支，没有村民 / POI 时退回 `LandRandomPos.getPos(10, 7)`。
pub(super) fn stroll_can_use(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    interval: i32,
    wanted: &mut Vec3,
    force_trigger: &mut bool,
    back: bool,
) -> bool {
    if !*force_trigger && me.random.next_int_bounded(reduced_tick_delay(interval)) != 0 {
        return false;
    }
    if back {
        // `MoveBackToVillageGoal.getPosition`：没有村庄段时恒为 null。
        return false;
    }
    let first = ctx.blocks().level_random_float();
    if first < 0.3 {
        // 直接 `getPositionTowardsAnywhere()`，不再取第二个世界随机数。
    } else {
        let second = ctx.blocks().level_random_float();
        let _ = second;
        // 两个候选（想要傀儡的村民、村庄 POI）都找不到，最后仍退回普通随机落点。
    }
    let Some(found) = land_random_pos(me, mob, ctx.blocks(), 10, 7) else {
        return false;
    };
    *wanted = found;
    *force_trigger = false;
    true
}

pub(super) fn stroll_start(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    wanted: Vec3,
    speed: f64,
) {
    let nav = living::nav_mob(me, mob, ctx.blocks());
    mob.navigation.move_to(ctx.blocks(), &nav, wanted, speed);
}

/// `OfferFlowerGoal.getGolemBoundingBox`：自己的碰撞箱向外扩 (6, 2, 6)。
fn offer_flower_area(me: &Entity) -> Aabb {
    me.bounding_box().inflate(6.0, 2.0, 6.0)
}

/// `OfferFlowerGoal.canUse`：白天先抽 `nextInt(8000)`，抽中了才找送礼对象，找到的（可能为空）
/// 记进 `entity`。
///
/// `OfferFlowerGoal.canUse`: during the day roll `nextInt(8000)`; only on a hit look for a
/// gift target and store the result (possibly none) in `entity`.
pub(super) fn offer_flower_can_use(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    entity: &mut Option<EntityUid>,
) -> bool {
    if !ctx.blocks().is_bright_outside() {
        return false;
    }
    if me.random.next_int_bounded(8000) != 0 {
        return false;
    }
    *entity = nearest_gift_candidate(me, mob, ctx);
    entity.is_some()
}

/// `ServerLevel.getNearestEntity(CANDIDATE_FOR_IRON_GOLEM_GIFT, OFFER_TARGET_CONTEXT, golem,
/// x, y, z, golemBox)`：碰撞箱和外扩盒相交、在标签里的生物，过得了
/// `forNonCombat().range(6)`（活着、按可见度折算的 6 格内、看得见），取到自己脚下最近的一只，
/// 距离相等时留先找到的。
///
/// `ServerLevel.getNearestEntity(CANDIDATE_FOR_IRON_GOLEM_GIFT, OFFER_TARGET_CONTEXT, golem,
/// x, y, z, golemBox)`: tagged mobs whose box meets the inflated box and that pass
/// `forNonCombat().range(6)` (alive, within 6 blocks scaled by visibility, in sight); the
/// nearest to the golem's feet wins, the first found on a tie.
fn nearest_gift_candidate(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) -> Option<EntityUid> {
    const RANGE: f64 = 6.0;
    let mut candidates = Vec::new();
    ctx.for_each_other_in(offer_flower_area(me), &mut |other| {
        if let crate::entity::KindPublic::Mob(public) = &other.kind
            && public
                .mob_type
                .in_entity_tag("minecraft:candidate_for_iron_golem_gift")
        {
            // `canBeSeenByAnyone`：活着（村民和铜傀儡不会是旁观者）。
            // `canBeSeenByAnyone`: alive (villagers and copper golems are never spectators).
            if other.removed || !public.is_alive() {
                return;
            }
            // `getVisibilityPercent(golem)`：隐身时乘 `0.7 * max(护甲覆盖, 0.1)`；这两种生物平时
            // 不穿护甲，覆盖率按 0 算。潜行和头颅减半都轮不到它们。
            // `getVisibilityPercent(golem)`: invisible ones scale by `0.7 * max(armor cover,
            // 0.1)`; these two kinds wear no armor in play, so the cover counts as 0. Sneaking
            // and the matching-head halving never apply to them.
            let visibility = if public
                .status_effects
                .has(mc_bamboo_data::registries::mob_effect::INVISIBILITY)
            {
                0.7 * f64::from(0.1_f32)
            } else {
                1.0
            };
            let eye = f64::from(public.mob_type.dimensions(public.baby).2);
            candidates.push((other.uid, other.position, eye, visibility));
        }
    });
    let mut best = f64::MAX;
    let mut found = None;
    for (uid, position, eye, visibility) in candidates {
        let limit = mth::java_max(RANGE * visibility, 2.0);
        let distance = me.position.distance_to_sqr(position);
        if distance > limit * limit {
            continue;
        }
        let eye_position = Vec3::new(position.x, position.y + eye, position.z);
        if !living::has_line_of_sight(me, mob, ctx.blocks(), uid, eye_position) {
            continue;
        }
        if distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// `DefendVillageTargetGoal.canUse`：附近没有村民，`getNearbyEntities` 返回空表，
/// 不取随机数，直接返回 false。
pub(super) fn defend_village_can_use(
    me: &Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    potential_target: &mut Option<EntityUid>,
) -> bool {
    let area = me.bounding_box().inflate(10.0, 8.0, 10.0);
    // `getNearbyEntities(Villager, attackTargeting, golem, box)`：碰撞箱和盒子相交、过得了
    // `forCombat().range(64)` 的村民，连同它们的八卦。
    // `getNearbyEntities(Villager, attackTargeting, golem, box)`: villagers whose box meets
    // the area and that pass `forCombat().range(64)`, with their gossip.
    let mut villagers = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed {
            return;
        }
        if let crate::entity::KindPublic::Mob(public) = &other.kind
            && public.mob_type == super::MobType::Villager
            && public.is_alive()
            && !public.invulnerable
            && let Some(villager) = public.villager.as_deref()
            && let Some(gossips) = villager.gossips.clone()
        {
            let eye = public.mob_type.dimensions(public.baby).2;
            villagers.push((other.uid, other.position, eye, gossips));
        }
    });
    if villagers.is_empty() && potential_target.is_none() {
        return false;
    }
    let range = 64.0_f64;
    villagers.retain(|(uid, position, eye, _)| {
        if me.position.distance_to_sqr(*position) > range * range {
            return false;
        }
        let eye_position = Vec3::new(position.x, position.y + f64::from(*eye), position.z);
        living::has_line_of_sight(me, mob, ctx.blocks(), *uid, eye_position)
    });
    // `getNearbyPlayers(attackTargeting, golem, box)`：脚在盒子里、过得了同一个条件；
    // 玩家造的傀儡 `canAttack(player)` 为假。
    // `getNearbyPlayers(attackTargeting, golem, box)`: feet inside the box, same
    // conditions; a player-made golem's `canAttack(player)` is false.
    let mut players = Vec::new();
    if !mob.iron_golem.is_player_created() {
        ctx.blocks().for_each_player(&mut |player| {
            if area.contains(player.position.x, player.position.y, player.position.z) {
                players.push(*player);
            }
        });
        players.retain(|player| {
            super::goals::targeting_test_pub(me, mob, ctx.blocks(), player, range)
        });
    }
    // `--break-self-test villager_life_defend` 改坏：门槛改成 -1000。
    let threshold = if super::villager_ai::life_tamper() == 5 {
        -1000
    } else {
        -100
    };
    for (_, _, _, gossips) in &villagers {
        for player in &players {
            if player
                .uuid
                .is_some_and(|uuid| gossips.reputation(&uuid) <= threshold)
            {
                *potential_target = Some(player.uid);
            }
        }
    }
    let Some(uid) = *potential_target else {
        return false;
    };
    // 官方的 `potentialTarget` 一直留着；玩家已经不在世界里时这里不再拿它当目标。
    // Vanilla keeps `potentialTarget`; a player no longer in the world is not targeted here.
    ctx.blocks()
        .player_by_uid(uid)
        .is_some_and(|player| !player.spectator && !player.creative)
}

/// `OfferFlowerGoal.tick`：有对象就 `setLookAt(entity, 30, 30)` 看它的眼睛，然后倒数。
///
/// `OfferFlowerGoal.tick`: with a target, `setLookAt(entity, 30, 30)` at its eyes, then count
/// down.
pub(super) fn offer_flower_tick(
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    tick: &mut i32,
    entity: Option<EntityUid>,
) {
    if let Some(uid) = entity
        && let Some((target, _)) = super::goals::target_view(ctx, uid)
    {
        mob.look.set_look_at(
            target.position.x,
            target.eye_y(),
            target.position.z,
            30.0,
            30.0,
        );
    }
    *tick -= 1;
}

/// `OfferFlowerGoal.stop`：`offerFlower(false)`；举满了（`tick == 0`）就把花交给对象，最后
/// 忘掉对象。收不收由落地时对象自己的状态决定，见 [`give_flower`]。
///
/// `OfferFlowerGoal.stop`: `offerFlower(false)`; when the full time ran out (`tick == 0`)
/// hand the flower to the target, then forget it. Whether it is taken depends on the
/// target's own state when the command lands, see [`give_flower`].
pub(super) fn offer_flower_stop(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    tick: i32,
    entity: &mut Option<EntityUid>,
) {
    super::iron_golem::offer_flower(mob, false);
    if tick == 0
        && let Some(target) = *entity
    {
        let area = offer_flower_area(me);
        ctx.emit(Command::IronGolemGift { target, area }, me);
    }
    *entity = None;
}

/// 送花落地：对象是 `ACCEPTS_IRON_GOLEM_GIFT` 里的生物、触角槽（`SADDLE`）空着、碰撞箱和铁傀儡
/// 的外扩盒相交，就 `setItemSlot(SADDLE, 虞美人)`（`onEquipItem`：虞美人没有 `equippable`，
/// 不放声音，发 `UNEQUIP`）并 `setGuaranteedDrop(SADDLE)`。
///
/// The landed gift: a mob in `ACCEPTS_IRON_GOLEM_GIFT` with an empty antenna (`SADDLE`) slot
/// whose box meets the golem's inflated box gets `setItemSlot(SADDLE, poppy)` (`onEquipItem`:
/// a poppy has no `equippable`, so no sound and an `UNEQUIP` event) and
/// `setGuaranteedDrop(SADDLE)`.
pub(crate) fn give_flower(world: &mut crate::World<'_>, target: EntityUid, area: Aabb) {
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
    let mut event = None;
    world.with_entity_mut(target, &mut |entity| {
        let meets = entity.bounding_box().intersects(area);
        entity.with_mob(|me, mob| {
            if !mob
                .mob_type
                .in_entity_tag("minecraft:accepts_iron_golem_gift")
                || !mob.equipment.get(EquipmentSlot::Saddle).is_empty()
                || !meets
            {
                return;
            }
            let poppy = ItemStack::new(mc_bamboo_data::items::POPPY, 1);
            let old = mob.equipment.get(EquipmentSlot::Saddle).clone();
            mob.equipment.set(EquipmentSlot::Saddle, poppy.clone());
            let fired =
                super::living::on_equip_item_effects(me, mob, EquipmentSlot::Saddle, &old, &poppy);
            mob.equipment.set_drop_chance(
                EquipmentSlot::Saddle,
                super::equipment::GUARANTEED_DROP_CHANCE,
            );
            event = fired.map(|fired| (fired, me.position, me.id));
        });
    });
    if let Some((event, position, uid)) = event {
        world.game_event_with_entity(event, position, Some(uid), None);
    }
}

/// `MoveTowardsTargetGoal.stop`。
pub(super) fn clear_target(target: &mut Option<EntityUid>) {
    *target = None;
}
