//! 生物的一刻：`Entity.commonTick` → `LivingEntity.tick` → `Mob.tick`，以及受伤、死亡、
//! 跳跃、行走（`travel`）和推挤。
//!
//! 顺序照 `ServerLevel` 的实体循环：先 `checkDespawn`，再 `commonTick`，再 `tick`。
//! 移动和方块效果在 [`super::motion`]。
//!
//! One mob tick, in the order of the `ServerLevel` entity loop. Movement and block
//! effects live in [`super::motion`].

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::{
    FluidTag,
    registries::{attribute, mob_effect, particle_type},
    tags::{block_tags, fluid_tags},
};

use super::{
    DamageKind, DamageSource, FluidTracker, Mob, MobEvent, MobType, PostAttack,
    control::{
        self, MAX_HEAD_Y_ROT, Operation, clamp_x_rot, look_x_rot, look_y_rot, move_rotlerp,
        rotate_towards,
    },
    effects::EffectAction,
    equine::Voice,
    goals::Flag,
    motion,
    navigation::NavMob,
    path::PathMob,
    timing,
};
use crate::{
    entity::{
        Entity, EntityKind, EntityUid, KindPublic, PrimedTnt,
        ctx::{BlockView, Command, EntityCtx, PlayerView, ThrottlePlan},
    },
    shape::{self, CollisionContext},
};

/// 同时限制俯仰和朝向的每刻转角。 / Limit both pitch and yaw as in `Mob.lookAt`.
pub(super) fn look_at(
    me: &mut Entity,
    mob: &mut Mob,
    target: super::goals::CombatTarget,
    degrees_per_tick: f32,
) {
    let dx = target.position.x - me.position.x;
    let dz = target.position.z - me.position.z;
    let dy = target.eye_y() - eye_y(me, mob);
    let horizontal = (dx * dx + dz * dz).sqrt();
    let degrees = |radians: f64| radians * f64::from(180.0_f32 / std::f32::consts::PI);
    let yaw = degrees(mth::atan2(dz, dx)) as f32 - 90.0;
    let pitch = -degrees(mth::atan2(dy, horizontal)) as f32;
    mob.x_rot = control::rotate_towards(mob.x_rot, pitch, degrees_per_tick);
    me.y_rot = control::rotate_towards(me.y_rot, yaw, degrees_per_tick);
}

/// 生物的一刻，`Entity.tick` 交到这里。`kind` 在这期间被换成一个占位。
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx, plan: ThrottlePlan) {
    let mut kind = std::mem::replace(
        &mut me.kind,
        EntityKind::Tnt(PrimedTnt {
            fuse: 0,
            ..PrimedTnt::new()
        }),
    );
    if let EntityKind::Mob(mob) = &mut kind {
        // 计划（分档、豁免、补偿）由驱动在算阶段之前按同一份快照算好；这里不再
        // 重判状态，精确和并行两种驱动才能逐位一致。
        // 测试构建的压测探针：按类型和离最近玩家的距离档记账。`cfg(test)` 之外是空操作。
        #[cfg(test)]
        {
            let mut nearest = f64::INFINITY;
            ctx.blocks().for_each_player(&mut |player| {
                if player.alive && !player.spectator {
                    let dx = player.position.x - me.position.x;
                    let dz = player.position.z - me.position.z;
                    nearest = nearest.min(dx * dx + dz * dz);
                }
            });
            timing::begin_mob!(mob.mob_type.entity_type(), nearest);
        }
        use crate::entity::hooks;
        let _actor =
            hooks::active(hooks::TARGET | hooks::POTION | hooks::DROP_ITEM | hooks::REPLENISH)
                .then(|| hooks::bind_actor(me, mob.mob_type.entity_type()));
        tick_mob(me, mob, ctx, plan);
        timing::end_mob!();
    }
    me.kind = kind;
    super::enderman::flush_block_goal(me, ctx);
}

/// 对一个生物跑一段外部逻辑（受伤、命令），期间 `kind` 也换成占位。
pub(crate) fn with_mob<R>(
    me: &mut Entity,
    f: impl FnOnce(&mut Entity, &mut Mob) -> R,
) -> Option<R> {
    let mut kind = std::mem::replace(
        &mut me.kind,
        EntityKind::Tnt(PrimedTnt {
            fuse: 0,
            ..PrimedTnt::new()
        }),
    );
    let result = match &mut kind {
        EntityKind::Mob(mob) => {
            me.experience_consumed |= mob.skip_drop_experience;
            use crate::entity::hooks;
            let _actor =
                hooks::active(hooks::TARGET | hooks::POTION | hooks::DROP_ITEM | hooks::REPLENISH)
                    .then(|| hooks::bind_actor(me, mob.mob_type.entity_type()));
            let value = f(me, mob);
            if me.experience_consumed {
                mob.skip_drop_experience = true;
            }
            Some(value)
        }
        _ => None,
    };
    me.kind = kind;
    result
}

fn tick_mob(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, plan: ThrottlePlan) {
    timing::span!(Other);
    // `Shulker.getDeltaMovement()` 恒为 0：别人塞进来的速度（爆炸、风弹）一概不算。
    // `Shulker.getDeltaMovement()` is always zero: velocity pushed in by others
    // (explosions, wind charges) never counts.
    if mob.mob_type == super::MobType::Shulker {
        me.delta = Vec3::default();
    }
    // `Silverfish.tick` / `Endermite.tick` 在 `super.tick()` 之前把身体朝向设成头朝向。
    // `Silverfish.tick` / `Endermite.tick` set the body rotation before `super.tick()`.
    if matches!(
        mob.mob_type,
        super::MobType::Silverfish | super::MobType::Endermite
    ) {
        mob.y_body_rot = me.y_rot;
    }
    // 官方在 `ServerLevel.tick` 的 uid 顺序里对每个实体先 `checkDespawn` 再决定 tick；
    // 乘客的这次检查发生在它的 `rideTick` 之后，由驱动补做，这里跳过。
    // Vanilla checks despawn for every entity in uid order before ticking; a
    // passenger's check runs after its `rideTick`, so the driver does it and we skip.
    if me.vehicle.is_none() {
        check_despawn(me, mob, ctx);
    }
    if me.removed {
        return;
    }
    // 独立寻路阶段：上一刻的结果在这一刻开头装进导航 / 留给原调用点取走。
    super::pathfinding::install(mob, ctx.blocks());
    // `Pufferfish.tick` 在 `super.tick()` 之前跑膨胀 / 收缩。
    // `Pufferfish.tick` runs the inflate/deflate machine before `super.tick()`.
    super::fish::pre_tick(me, mob, ctx);
    // `Entity.commonTick`。
    if mob.invulnerable_time > 0 {
        mob.invulnerable_time -= 1;
    }
    me.old_position = me.position;
    mob.y_rot_o = me.y_rot;
    mob.x_rot_o = mob.x_rot;
    me.tick_count += 1;
    if mob.mob_type == super::MobType::Creaking {
        super::creaking::tick_before(me, mob, ctx);
    }
    // `ZombieVillager.tick`：转化倒计时在 `super.tick()` 之前。
    // `ZombieVillager.tick`: the cure countdown runs ahead of `super.tick()`.
    if mob.mob_type == super::MobType::ZombieVillager {
        super::zombie_villager::tick(me, mob, ctx);
    }
    // `Skeleton.tick`：`freezingTracker.tick()` 在 `super.tick()` 之前。
    // `Skeleton.tick`: `freezingTracker.tick()` runs ahead of `super.tick()`.
    if mob.mob_type == super::MobType::Skeleton {
        super::conversion::tick_freezing(me, mob, ctx);
    }
    // `Creeper.tick` 在 `super.tick()` 之前推进膨胀，可能当刻爆炸。
    // `Creeper.tick` advances the swell before `super.tick()` and may explode here.
    if mob.mob_type == super::MobType::Creeper {
        super::creeper::tick(me, mob, ctx);
    }
    // `SulfurCube.tick` 在 `super.tick()` 之前推进导火索 / 红石点燃。
    if mob.mob_type == super::MobType::SulfurCube {
        super::sulfur_cube::tick(me, mob, ctx);
    }
    // `ShoulderRidingEntity.tick`：上肩冷却先加一。
    // `ShoulderRidingEntity.tick`: the shoulder cooldown goes up first.
    if mob.mob_type == super::MobType::Parrot {
        mob.parrot.ride_cooldown += 1;
    }
    // `Sniffer.tick` 在 `super.tick()` 之前：挖掘时掉种子。
    // `Sniffer.tick` before `super.tick()`: drop the seed while digging.
    if mob.mob_type == super::MobType::Sniffer {
        super::sniffer::tick_before(me, mob, ctx);
    }
    // `Breeze.tick` 在 `Monster.tick()` 之前推进 `soundTick`（取一次随机）。
    // `Breeze.tick` advances `soundTick` (one random draw) before `Monster.tick()`.
    if mob.mob_type == super::MobType::Breeze {
        super::breeze::tick(me, mob);
    }
    // `Strider.tick` 在 `super.tick()` 之前：开心 / 逃跑的叫声和发抖。
    // `Strider.tick` before `super.tick()`: the happy / retreat sounds and shivering.
    if mob.mob_type == super::MobType::Strider {
        super::strider::tick_before(me, mob, ctx);
    }
    // `Vex.tick` 在 `super.tick()` 之前把 `noPhysics` 打开，穿墙飞行。
    // `Vex.tick` enables `noPhysics` ahead of `super.tick()` so it phases through blocks.
    if mob.mob_type == super::MobType::Vex {
        mob.no_physics = true;
    }
    // `LivingEntity.tick` → `Entity.tick` → `Mob.baseTick`。
    // 过门触发时官方在 `baseTick` 当场拷贝到目标维度，后续 `aiStep`/移动不再作用在新实体上。
    if base_tick(me, mob, ctx) {
        return;
    }
    // `LivingEntity.tick`：`updatingUsingItem()` 紧跟 `super.tick()`，在装备比较和
    // `aiStep` 之前。生物里只有弩走这条路。
    // `LivingEntity.tick`: `updatingUsingItem()` right after `super.tick()`, ahead of the
    // equipment diff and `aiStep`. Among mobs only the crossbow uses it.
    if matches!(
        mob.mob_type,
        super::MobType::Pillager | super::MobType::Piglin
    ) && !me.removed
    {
        super::crossbow::use_tick(me, mob, ctx);
    }
    // `WanderingTrader` 的 `UseItemGoal` 走同一条 `updatingUsingItem()`。
    if mob.mob_type == super::MobType::WanderingTrader && !me.removed {
        super::wandering_trader::use_tick(me, mob, ctx);
    }
    if mob.spear_charge.is_some() && !me.removed {
        super::spear::use_tick(me, mob, ctx);
    }
    // `LivingEntity.tick`：先箭后蜂针，各自按 `20 * (30 - 根数)` 刻掉一根。
    // `LivingEntity.tick`: arrows then stingers, each dropping one per `20 * (30 - count)`.
    mob.arrows.tick();
    mob.stingers.tick();
    detect_equipment_updates(me, mob, ctx);
    // `LivingEntity.tick`：睡在床上但床没了时立刻起床。
    // `LivingEntity.tick`: wake up if sleeping and the bed no longer exists.
    if mob.mob_type == super::MobType::Villager
        && mob.villager.sleeping
        && !super::villager::check_bed_exists(mob, ctx.blocks())
    {
        super::villager::stop_sleeping(me, mob, None, ctx);
    }
    // `Drowned.updateSwimming()` 在 `Entity.baseTick` 里，紧跟流体跟踪之后。
    // `Drowned.updateSwimming()` runs in `Entity.baseTick`, right after the fluid update.
    if mob.mob_type == super::MobType::Drowned {
        let target_in_water = super::goals::current_target_in_water(me, mob, ctx);
        super::drowned::update_swimming(me, mob, target_in_water);
    }
    if !me.removed {
        if mob.mob_type == super::MobType::Parrot {
            // `Parrot.aiStep` 在 `super.aiStep` 之前的部分。
            // The part of `Parrot.aiStep` before `super.aiStep`.
            super::parrot::before_ai_step(me, mob, ctx);
        }
        ai_step(me, mob, ctx, plan);
        if mob.mob_type == super::MobType::Parrot && !me.removed {
            // `Parrot.aiStep` 结尾的 `calculateFlapping`。
            // `calculateFlapping` at the end of `Parrot.aiStep`.
            super::parrot::after_ai_step(me, mob);
        }
        // `WanderingTrader.aiStep()` / `TraderLlama.aiStep()`：在 `super.aiStep()`
        // 之后每刻跑 `maybeDespawn()`；饮水由目标表里的 `UseItemGoal` 驱动。
        // The wandering-trader / trader-llama `aiStep()` tail: `maybeDespawn()` each
        // tick; drinking is driven by the `UseItemGoal` in the goal selector.
        if !me.removed {
            if mob.mob_type == super::MobType::WanderingTrader {
                super::wandering_trader::maybe_despawn(me, mob);
            } else if mob.mob_type == super::MobType::TraderLlama {
                super::trader_llama::maybe_despawn(me, mob, ctx);
            }
        }
    }
    // `Bee.tick` 在 `super.tick()` 之后的花蜜粒子与翻滚动画。
    if mob.mob_type == super::MobType::Bee && !me.removed {
        super::bee_goals::nectar_particles(me, mob, ctx);
    }
    // `Zombie.tick` 结尾的 `drowningTracker.tick()`，在 `super.tick()` 之后。
    // The `drowningTracker.tick()` at the end of `Zombie.tick`, after `super.tick()`.
    if matches!(mob.mob_type, super::MobType::Zombie | super::MobType::Husk) {
        super::drowned::tick_drowning(me, mob, ctx);
    }
    // `Spider.tick` 在 `super.tick()` 之后把这一刻的 `horizontalCollision` 写进攀爬标志。
    // `Spider.tick` records this tick's `horizontalCollision` after `super.tick()`.
    if mob.mob_type.climbs_walls() && !me.removed {
        super::spider::tick(me, mob);
    }
    // `AbstractNautilus.tick` 在 `super.tick()` 之后：给骑手续鹦鹉螺之息、冲刺冷却、气泡取数。
    // `AbstractNautilus.tick` runs after `super.tick()`: the rider's breath of the
    // nautilus, the dash cooldown and bubbles.
    if super::nautilus::is_nautilus(mob.mob_type) && !me.removed {
        super::nautilus::apply_effects(me, ctx);
        super::nautilus::tick(me, mob);
    }
    // `tickHeadTurn` → `Mob` 改成 `BodyRotationControl.clientTick`。
    body_rotation_tick(me, mob, ctx.blocks().game_time());
    range_checks(me, mob);
    // `LivingEntity.tick`：睡着的生物（狐狸、村民）抬头角清零。
    // `LivingEntity.tick`: a sleeping mob (fox or villager) levels its head.
    if (mob.mob_type == super::MobType::Fox && mob.fox.is_sleeping())
        || (mob.mob_type == super::MobType::Villager && mob.villager.sleeping)
    {
        mob.x_rot = 0.0;
    }
    // `refreshDirtyAttributes` → `onAttributeUpdated(MAX_HEALTH)`：`/summon` 出来的马科
    // 在第一刻才把血量夹到随机出来的最大血量。
    // `refreshDirtyAttributes`: a summoned equine clamps its health on its first tick.
    clamp_health(mob);
    // 劫掠兽由袭击成员骑乘时仍自行寻路，其他能控制它的生物骑手会禁用这些目标。
    // Ravagers keep navigating with raiders aboard. Other controlling mobs disable these goals.
    if me.tick_count % 5 == 0 {
        let ravager = mob.mob_type == super::MobType::Ravager;
        let mut free = true;
        if !mob.no_ai
            && let Some(&uid) = me.passengers.first()
        {
            ctx.with_other(uid, &mut |public| {
                if let crate::entity::KindPublic::Mob(rider) = &public.kind {
                    free = !rider.mob_type.can_control_vehicle()
                        || (ravager && rider.mob_type.in_entity_tag("minecraft:raiders"));
                }
            });
        }
        if ravager {
            mob.goals.set_control_flag(Flag::Target, free);
        }
        mob.goals.set_control_flag(Flag::Move, free);
        mob.goals.set_control_flag(Flag::Jump, free);
        mob.goals.set_control_flag(Flag::Look, free);
    }
    if super::fish::is_schooling(mob.mob_type) {
        super::fish::tick_school(me, mob, ctx);
    }
    // `AbstractCubeMob.tick`：`super.tick()` 之后的落地判断。硫磺方块怪的
    // `getParticleType()` 是固定的 `sulfur_cube_goo`，这里用同一套取数顺序，
    // 声音换成它自己的 squish / bounce。
    if mob.mob_type.is_cube_mob() {
        super::slime::after_tick(me, mob);
    }
    // `Strider.tick` 结尾的 `floatStrider()`，在 `super.tick()`（含 `Mob.tick` 的控制
    // 标志）之后。
    // `floatStrider()` at the end of `Strider.tick`, after `super.tick()` (including
    // `Mob.tick`'s control flags).
    if mob.mob_type == super::MobType::Strider && !me.removed {
        super::strider::float(me, mob, ctx.blocks());
    }
    // `PolarBear.tick` 在 `super.tick()` 之后：吼叫冷却和持久愤怒。
    // `PolarBear.tick` after `super.tick()`: the growl cooldown and persistent anger.
    if mob.mob_type == super::MobType::PolarBear {
        super::polar_bear::tick_end(me, mob, ctx);
    }
    // `Panda.tick` 在 `super.tick()` 之后：担心基因、不乐意计数、喷嚏和打滚。
    // `Panda.tick` after `super.tick()`: the worried gene, the unhappy counter,
    // sneezing and rolling.
    if mob.mob_type == super::MobType::Panda {
        super::panda::tick_end(me, mob, ctx);
    }
    // `Villager.tick` 在 `super.tick()` 之后：不乐意计数减一、到点衰减八卦。
    // `Villager.tick` after `super.tick()`: count the unhappy timer down and decay gossip.
    if mob.mob_type == super::MobType::Villager {
        super::villager::tick_end(mob, ctx.blocks().game_time());
    }
    if mob.mob_type == super::MobType::Fox && !me.removed {
        super::fox::tick_after(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Wolf && !me.removed {
        super::wolf::tick_after(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Cat && !me.removed {
        super::cat::tick_after(me, mob);
    }
    // `Armadillo.tick` 在 `super.tick()` 之后夹头、数 `inStateTicks`。
    // `Armadillo.tick` clamps the head and counts `inStateTicks` after `super.tick()`.
    if mob.mob_type == super::MobType::Armadillo {
        super::armadillo::tick_after(mob);
    }
    // `Bat.tick` 在 `super.tick()` 之后：倒挂时钉住位置，飞行时竖直速度乘 0.6。
    // `Bat.tick` after `super.tick()`: pin a hanging bat, damp a flying bat's vertical speed.
    if mob.mob_type == super::MobType::Bat {
        super::bat::tick_after(me, mob);
    }
    // `Camel.tick` 在 `super.tick()` 之后：冲刺、冷却、夹头、坐在水里站起。
    // `Camel.tick` after `super.tick()`: dash, cooldown, head clamp, stand up in water.
    if mob.mob_type.is_camel() {
        super::camel::tick_after(me, mob, ctx);
    }
    // `AbstractHorse.tick` 在 `super.tick()` 之后推进计时器。
    // `AbstractHorse.tick` advances its timers after `super.tick()`.
    if mob.mob_type.is_equine() {
        super::equine::tick_end(mob);
    }
    // `SkeletonTrapGoal.tick` 每刻都跑（Bamboo 的目标选择器有隔刻判定），
    // 在 `Mob.tick` 结尾单独看一次 `hasNearbyAlivePlayer`；命中就发落地命令。
    if mob.mob_type == super::MobType::SkeletonHorse
        && mob.skeleton_horse.as_ref().is_some_and(|state| state.trap)
        && super::skeleton_horse::trap_player_near(me.position, ctx.blocks())
    {
        let spawn = super::skeleton_horse::trap_tick(me, mob, ctx);
        ctx.emit(crate::entity::ctx::Command::SkeletonTrap(spawn), me);
    }
    // `SkeletonHorse.aiStep` 在 `super.aiStep()` 之后数陷阱时间，到 18000 刻消失。
    // `SkeletonHorse.aiStep` counts the trap lifetime after `super.aiStep()`.
    if mob.mob_type == super::MobType::SkeletonHorse {
        super::skeleton_horse::tick_trap(me, mob);
    }
    // `Dolphin.tick()` 在 `super.tick()` 之后：湿度、干死、搁浅扑腾。
    // `Dolphin.tick()` after `super.tick()`: moistness, drying out, beached flopping.
    if mob.mob_type == super::MobType::Dolphin {
        super::dolphin::tick(me, mob, ctx);
    }
    // `HappyGhast.tick()` 在 `super.tick()` 之后：牵引者标志、悬停超时、扫描头顶玩家。
    // `HappyGhast.tick()` after `super.tick()`: holder flag, hover timeout and the
    // player-above scan.
    if mob.mob_type == super::MobType::HappyGhast {
        let (min, max) =
            super::happy_ghast::player_above_box(me.position, me.dimensions.0, me.dimensions.1);
        let mut player_above = false;
        ctx.blocks().for_each_player(&mut |view| {
            if !view.spectator
                && !me.passengers.contains(&view.uid)
                && super::happy_ghast::is_above(view.position, min, max)
            {
                player_above = true;
            }
        });
        super::happy_ghast::tick_end(me, mob, player_above);
    }
    // `CopperGolem.tick` 在 `super.tick()` 之后：氧化计时与变雕像。
    // `CopperGolem.tick` after `super.tick()`: the weathering clock and statue conversion.
    if mob.mob_type == super::MobType::CopperGolem && !me.removed {
        super::copper_golem::tick_after(me, mob, ctx);
    }
    // `Vex.tick` 在 `super.tick()` 之后：复位 `noPhysics`、`setNoGravity(true)` 和有限生命扣血。
    // `Vex.tick` after `super.tick()`: clear `noPhysics`, `setNoGravity(true)` and limited life.
    if mob.mob_type == super::MobType::Vex {
        if !me.removed {
            super::vex::tick_after(me, mob, ctx);
        } else {
            mob.no_physics = false;
        }
    }
    if mob.impulse_grace_time > 0 {
        mob.impulse_grace_time -= 1;
    }
    // `Shulker.tick` 在 `super.tick()` 之后：贴面检查和开合。速度恒为 0。
    // `Shulker.tick` after `super.tick()`: the face check and the lid. Velocity stays 0.
    if mob.mob_type == super::MobType::Shulker {
        me.delta = Vec3::default();
        if !me.removed {
            super::shulker::tick_after(me, mob, ctx);
        }
    }
}

/// `LivingEntity.detectEquipmentUpdates`：在 `aiStep` 之前比较装备，变了的槽发给跟踪的玩家。
/// 靴子槽变化时还要撤掉旧的 location 效果并对当前装备立即重跑一次。
///
/// `LivingEntity.detectEquipmentUpdates`: compare equipment before `aiStep`. A boot-slot
/// change also deactivates the old location effects and re-runs on current equipment.
fn detect_equipment_updates(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let update = mob.equipment.detect_updates(&mut mob.attributes);
    if update.hand_swap {
        mob.events.push(MobEvent::EntityEvent { event: 55 });
    }
    if !update.changes.is_empty() {
        // 槽位最多八个，放在栈上，不为没附魔的换装分配。
        // At most eight slots, kept on the stack so plain equipment changes allocate nothing.
        let mut changed = [mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand; 8];
        let mut count = 0;
        for (slot, _) in update.changes.iter().take(changed.len()) {
            changed[count] = *slot;
            count += 1;
        }
        mob.events.push(MobEvent::Equipment(update.changes));
        super::enchantment_wiring::reequip(me, mob, ctx, &changed[..count]);
    }
}

/// 晒到太阳时，僵尸马与僵尸鹦鹉螺由身体装备遮阳，其他亡灵由头部装备遮阳。
/// Zombie horses and zombie nautiluses use body armor for shade. Other undead use headgear.
fn burn_undead(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    let slot = match mob.mob_type {
        super::MobType::ZombieHorse | super::MobType::ZombieNautilus => EquipmentSlot::Body,
        _ => EquipmentSlot::Head,
    };
    let stack = mob.equipment.get(slot);
    if stack.is_empty() {
        // 插件事件（Paper 的 `EntityCombustEvent`）：拒绝时这一刻不着火。
        // The plugin event: a refusal leaves it unlit this tick.
        if !crate::entity::hooks::rejects_combust(
            me,
            mob.mob_type.entity_type(),
            crate::entity::hooks::CombustCause::Sun,
            160,
        ) {
            motion::ignite_for_seconds(me, mob, 8.0);
        }
        return;
    }
    if !crate::durability::is_damageable_stack(stack) {
        return;
    }
    let amount = me.random.next_int_bounded(2);
    let before = stack.clone();
    let mut broke = false;
    let blocks = ctx.blocks();
    mob.equipment.edit(slot, |stack| {
        broke = blocks.hurt_mob_equipment(stack, amount);
    });
    if broke {
        // `LivingEntity.onEquippedItemBroken`：广播破损事件，当场摘掉坏之前那件的属性修饰
        // （`stopLocationBasedEffects`）；下一刻的装备比较再摘一次是空操作。
        mob.events.push(MobEvent::EntityEvent {
            event: super::equipment::break_event(slot),
        });
        super::equipment::remove_stack_modifiers(&before, slot, &mut mob.attributes);
    }
}

#[cfg(test)]
mod combust_tests {
    use super::*;
    use crate::entity::{
        ctx::PreciseCtx,
        hooks::{COMBUST, testing},
    };
    use crate::{BlockTicks, World, testing::TestLevel};

    #[test]
    fn burning_unarmed_zombie_combust_can_be_refused_after_a_hit() {
        use crate::entity::{JavaRandom, hooks::CombustCause, post_attack::Victim};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, COMBUST, true);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let cow = world.spawn_entity(Entity::cow(Vec3::default()));
        let mut zombie = world.prepare_entity(Entity::zombie(Vec3::default()));
        zombie.remaining_fire_ticks = 20;
        zombie.random = JavaRandom::new(4096);
        let hit = MeleeHit {
            victim: Victim::Mob(cow),
            source: DamageSource::environment(DamageKind::Generic),
            amount: 1.0,
            yaw: 0.0,
            lift: None,
            fall: 0.0,
        };
        zombie.with_mob(|me, mob| hit.after_species_hit(me, mob, &mut world));
        assert_eq!(
            *sink.ignitions.lock().unwrap(),
            [(cow, CombustCause::Zombie, Some(zombie.id), 40)]
        );
        assert_eq!(world.entity(cow).unwrap().remaining_fire_ticks, 0);
    }

    #[test]
    fn sunlight_combust_can_be_vetoed_before_burning_or_thawing() {
        for refuse in [false, true] {
            let mut level = TestLevel::new();
            let sink = testing::listen(&mut level, COMBUST, refuse);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::default());
            let hooks = world.level().entity_hooks().clone();
            hooks.scope(|| {
                let mut ctx = PreciseCtx::new(&mut world, zombie.id);
                zombie.with_mob(|me, mob| {
                    mob.ticks_frozen = 11;
                    burn_undead(me, mob, &mut ctx);
                    assert_eq!(mob.ticks_frozen, if refuse { 11 } else { 0 });
                });
            });
            assert_eq!(zombie.remaining_fire_ticks, if refuse { 0 } else { 160 });
            assert_eq!(testing::seen(&sink), ["combust"]);
            assert_eq!(testing::kinds(&sink), [MobType::Zombie.entity_type()]);
        }
    }
}

/// `LivingEntity.tick` 的 `rangeChecks`。
fn range_checks(me: &Entity, mob: &mut Mob) {
    fn fold(current: f32, old: &mut f32) {
        while current - *old < -180.0 {
            *old -= 360.0;
        }
        while current - *old >= 180.0 {
            *old += 360.0;
        }
    }
    fold(me.y_rot, &mut mob.y_rot_o);
    fold(mob.y_body_rot, &mut mob.y_body_rot_o);
    fold(mob.x_rot, &mut mob.x_rot_o);
    fold(mob.y_head_rot, &mut mob.y_head_rot_o);
}

/// `isAlive()`。
pub(crate) fn is_alive(me: &Entity, mob: &Mob) -> bool {
    !me.removed && mob.health > 0.0
}

/// 控制坐骑的玩家两手都能持控制物品。 / Either hand can hold the mount's steering item.
fn steering_player(kind: MobType, uid: EntityUid, ctx: &dyn EntityCtx) -> Option<PlayerView> {
    let rider = ctx.player(uid)?;
    rider_can_steer(kind, [rider.main_hand, rider.off_hand]).then_some(rider)
}

fn rider_input(kind: MobType, rider: crate::entity::ctx::PlayerView) -> Option<Vec3> {
    rider_can_steer(kind, [rider.main_hand, rider.off_hand]).then_some(rider.combat.known_movement)
}

/// 已满足鞍具和座位条件时，控制者的手持物是否允许操纵这种坐骑。
/// Check held items after the saddle and seat requirements for this mount are met.
pub fn rider_can_steer(kind: MobType, hands: [i32; 2]) -> bool {
    let stick = match kind {
        MobType::Pig => mc_bamboo_data::items::CARROT_ON_A_STICK,
        MobType::Strider => mc_bamboo_data::items::WARPED_FUNGUS_ON_A_STICK,
        MobType::HappyGhast | MobType::Nautilus | MobType::ZombieNautilus => return true,
        _ => return kind.is_equine(),
    };
    hands.contains(&stick)
}

/// 每刻按第一位骑手手里的物品判断，切换物品不需要重新上鞍。
/// Recheck the first rider's hands each tick. Changing items does not require remounting.
pub(super) fn controlling_player(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
) -> Option<PlayerView> {
    let first = *me.passengers.first()?;
    if first >= crate::entity::FIRST_ENTITY_ID {
        return None;
    }
    steering_player(mob.mob_type, mob.controlling_passenger(Some(first))?, ctx)
}

/// 活坐骑的 `getKnownMovement` 优先读控制者最近上报的位移。
/// A live mount's known movement comes from its controlling player's last report.
pub(super) fn controlling_player_movement(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
) -> Option<Vec3> {
    if !is_alive(me, mob) {
        return None;
    }
    controlling_player(me, mob, ctx).map(|rider| rider.combat.known_movement)
}

/// 公开快照上与 `getKnownMovement`、`getKnownSpeed` 共用的玩家控制判定。
/// Player control shared by known movement and known speed on a public snapshot.
pub(super) fn public_rider_movement(
    entity: &crate::entity::EntityPublic,
    ctx: &dyn EntityCtx,
) -> Option<Vec3> {
    rider_input_for(entity, |id| ctx.player(id))
}

pub(super) fn rider_input_for(
    entity: &crate::entity::EntityPublic,
    player: impl FnOnce(EntityUid) -> Option<crate::entity::ctx::PlayerView>,
) -> Option<Vec3> {
    let first = *entity.passengers.first()?;
    match &entity.kind {
        crate::entity::KindPublic::Boat(_) if !entity.removed => {
            player(first).map(|p| p.combat.known_movement)
        }
        crate::entity::KindPublic::Mob(mob)
            if !entity.removed && mob.first_passenger_controls && mob.is_alive() =>
        {
            rider_input(mob.mob_type, player(first)?)
        }
        _ => None,
    }
}

/// `Mob.checkDespawn`。牛不会被远离玩家删掉，但最近的玩家决定 `noActionTime` 归不归零。
pub(crate) fn check_despawn(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    // `EnderDragon.checkDespawn` 覆写成空：和平难度也不丢。
    // `EnderDragon.checkDespawn` is empty: not even peaceful discards it.
    if mob.mob_type == super::MobType::EnderDragon {
        return;
    }
    // 和平难度 + `!isAllowedInPeaceful()` 直接丢弃，且不再取随机数。
    if ctx.blocks().difficulty() == 0 && !mob.mob_type.allowed_in_peaceful() {
        me.discard_with_reason(crate::entity::hooks::RemoveReason::Despawn);
        return;
    }
    // `WitherBoss.checkDespawn` 覆写：和平难度之外从不因为离玩家远而消失，只把
    // `noActionTime` 清零。
    // `WitherBoss.checkDespawn` override: outside peaceful it never despawns for
    // distance and only resets `noActionTime`.
    if mob.mob_type == super::MobType::Wither {
        mob.no_action_time = 0;
        return;
    }
    let persistent = mob.requires_custom_persistence();
    let mut nearest: Option<f64> = None;
    ctx.blocks().for_each_player(&mut |player| {
        if player.spectator {
            return;
        }
        let distance = player.position.distance_to_sqr(me.position);
        if nearest.is_none_or(|best| distance < best) {
            nearest = Some(distance);
        }
    });
    let Some(distance) = nearest else {
        return;
    };
    let far = mob.mob_type.despawn_distance();
    let far_sqr = f64::from(far * far);
    let near_sqr = 32.0 * 32.0;
    // 官方第一段：超过 `despawnDistance` 且 `removeWhenFarAway` 为真立刻丢弃，
    // 不看 `noActionTime`，也不取随机数。牛恒为假，行为与原来一致。
    if !persistent && distance > far_sqr && mob.removes_when_far_away_at(distance, me.tick_count) {
        me.discard_with_reason(crate::entity::hooks::RemoveReason::Despawn);
        return;
    }
    if !persistent
        && mob.no_action_time > 600
        && me.random.next_int_bounded(800) == 0
        && distance > near_sqr
    {
        // 官方第二段：`noDespawnDistance`（所有类别都是 32）之外的 1/800 消失。
        if mob.removes_when_far_away_at(distance, me.tick_count) {
            me.discard_with_reason(crate::entity::hooks::RemoveReason::Despawn);
        }
    } else if distance < near_sqr {
        mob.no_action_time = 0;
    }
}

/// 对一个已经拼好的实体跑 `Mob.checkDespawn`。乘客的检查在 `rideTick` 之后补做，
/// 调用方负责跳过已经移除的实体。
///
/// Run `Mob.checkDespawn` on a fully assembled entity. The driver calls this after
/// a passenger's `rideTick`; callers skip removed entities.
pub(crate) fn check_despawn_entity(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    me.with_mob(|me, mob| check_despawn(me, mob, ctx));
}

// ---- 流体 ----

/// `getFluidHeight(tag)`。
pub(crate) fn fluid_height(mob: &Mob, tag: FluidTag) -> f64 {
    let mut height = 0.0;
    for tracker in &mob.fluid_trackers {
        if tracker.height > height && fluid_is_tagged(tracker.fluid, tag) {
            height = tracker.height;
        }
    }
    height
}

fn fluid_is_tagged(id: i32, tag: FluidTag) -> bool {
    crate::state::fluid_type_is_tagged(id, tag)
}

/// `isEyeInFluid(tag)`。
pub(crate) fn eye_in_fluid(mob: &Mob, tag: FluidTag) -> bool {
    mob.fluid_trackers
        .iter()
        .any(|tracker| tracker.eyes_inside && fluid_is_tagged(tracker.fluid, tag))
}

/// `getFluidJumpThreshold`：旋风人覆写成眼高，硫磺方块怪覆写成 `getBbHeight() * 0.2`，
/// 别的生物是 `Entity` 的「眼高不到 0.4 时 0，否则 0.4」。
///
/// `getFluidJumpThreshold`: the eye height for breezes, `getBbHeight() * 0.2` for sulfur
/// cubes, and `Entity`'s "0 below an eye height of 0.4, else 0.4" for everyone else.
pub(crate) fn fluid_jump_threshold(mob: &Mob) -> f64 {
    match mob.mob_type {
        super::MobType::Breeze => return f64::from(mob.eye_height),
        super::MobType::SulfurCube => return f64::from(mob.dimensions().1) * 0.2,
        _ => {}
    }
    if f64::from(mob.eye_height) < 0.4 {
        0.0
    } else {
        0.4
    }
}

/// `isInLava()`。
pub(crate) fn is_in_lava(me: &Entity, mob: &Mob) -> bool {
    !me.first_tick && fluid_height(mob, fluid_tags::LAVA) > 0.0
}

pub(crate) fn is_in_liquid(me: &Entity, mob: &Mob) -> bool {
    me.in_water || is_in_lava(me, mob)
}

/// `getEyeY()`：钻出 / 钻入的监守者把高度压成 1，眼睛高度跟着 `getDimensions` 变。
///
/// `getEyeY()`: an emerging / digging warden is flattened to height 1, so its eye
/// height follows the current pose dimensions.
pub(crate) fn eye_y(me: &Entity, mob: &Mob) -> f64 {
    let eye = if mob.mob_type == super::MobType::Warden && mob.warden.pose.is_digging_or_emerging()
    {
        mob.dimensions().1 * 0.85
    } else {
        mob.eye_height
    };
    me.position.y + f64::from(eye)
}

/// `getLastDamageSource()`：40 刻以内的那一次。
pub(crate) fn last_damage_source(mob: &Mob, now: i64) -> Option<DamageSource> {
    if now - mob.last_damage_stamp > 40 {
        None
    } else {
        mob.last_damage_source
    }
}

/// 导航要的生物快照。骑手借载具导航时直接给载具那份，路径按载具的尺寸、位置和
/// 惩罚算（官方 `PathNavigation.mob` 是载具）。
///
/// The navigation snapshot. While a rider borrows the vehicle's navigation this is
/// the vehicle's snapshot, so paths use the vehicle's size, position and malus
/// (vanilla `PathNavigation.mob` is the vehicle).
pub(crate) fn nav_mob(me: &Entity, mob: &Mob, view: &dyn BlockView) -> NavMob {
    mob.borrowed_nav_mob
        .unwrap_or_else(|| nav_mob_own(me, mob, view))
}

/// 不看借用状态，按这个生物自己算快照：骑手 tick 自己那份导航时用。
///
/// The mob's own snapshot, ignoring any borrowed vehicle state; used when a rider
/// ticks its own navigation.
pub(crate) fn nav_mob_own(me: &Entity, mob: &Mob, view: &dyn BlockView) -> NavMob {
    let (width, height) = mob.dimensions();
    NavMob {
        path: PathMob {
            position: me.position,
            on_ground: me.on_ground,
            in_floatable_fluid: fluid_height(mob, fluid_tags::ENTITY_FLOATABLE) > 0.0,
            in_water: me.in_water,
            width,
            height,
            max_up_step: max_up_step(mob),
            max_fall_distance: if mob.mob_type == super::MobType::Creeper {
                super::creeper::max_fall_distance(mob)
            } else {
                3
            },
            malus: mob.malus,
            context: me.mob_collision_context(mob),
        },
        speed: mob.speed,
        in_liquid: is_in_liquid(me, mob),
        passenger: me.vehicle.is_some(),
        follow_range: mob.attributes.value(attribute::FOLLOW_RANGE),
        game_time: view.game_time(),
        owner_uid: me.id,
    }
}

/// `Entity.getLightLevelDependentMagicValue` 在未加载列返回零。
/// `Entity.getLightLevelDependentMagicValue` returns zero in unloaded columns.
pub(super) fn light_magic(view: &dyn BlockView, eye: BlockPos) -> f32 {
    if !view.has_chunk(eye.chunk()) {
        return 0.0;
    }
    let raw = view.max_local_raw_brightness(eye, view.sky_darken()) as f32 / 15.0;
    raw / (4.0 - 3.0 * raw)
}

/// `Mob.isSunBurnTick`：官方 `nextFloat` 在 `magic > 0.5` 之后取，
/// 且 `MONSTERS_BURN` 为假时在取数之前就短路。
fn sun_burn_tick(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx) -> bool {
    let view = ctx.blocks();
    // 官方 `Mob.isSunBurnTick` 先读 `MONSTERS_BURN`；为假时一个随机数都不取。
    if !view.monsters_burn() {
        return false;
    }
    let eye = BlockPos::containing(Vec3::new(me.position.x, eye_y(me, mob), me.position.z));
    let magic = light_magic(view, eye);
    if magic <= 0.5 {
        return false;
    }
    let roll = me.random.next_float() * 30.0 < (magic - 0.4) * 2.0;
    let wet =
        me.is_in_water() || mob.in_powder_snow || mob.was_in_powder_snow || view.is_raining_at(eye);
    roll && !wet && view.can_see_sky(eye)
}

/// `LivingEntity.maxUpStep()`；`SulfurCube.maxUpStep` 吞了方块时是 0。
///
/// `LivingEntity.maxUpStep()`; `SulfurCube.maxUpStep` is 0 while it holds a block.
pub(crate) fn max_up_step(mob: &Mob) -> f32 {
    if mob.mob_type == super::MobType::SulfurCube && super::sulfur_cube::has_body_item(mob) {
        return 0.0;
    }
    mob.attributes.value(attribute::STEP_HEIGHT) as f32
}

/// `AgeableWaterCreature.baseTick`：先记下氧气，`super.baseTick()` 之后再 `handleAirSupply`；
/// 别的生物只有 `super.baseTick()`。
///
/// `AgeableWaterCreature.baseTick` remembers the air first and handles it after
/// `super.baseTick()`; every other mob only runs the latter.
fn base_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    mob.in_block_state = None;
    let pre_tick_air = mob.air_supply;
    // 官方 `LivingEntity.baseTick` 开头的 `EnchantmentHelper.tickEffects`（TICK 组件）。
    // `EnchantmentHelper.tickEffects` at the head of vanilla `LivingEntity.baseTick`.
    super::enchantment_wiring::tick(me, mob, ctx);
    if mob_base_tick(me, mob, ctx) {
        return true;
    }
    if mob.mob_type == super::MobType::Nautilus {
        // `Nautilus.handleAirSupply`：水里回满 300，离水每刻掉 1，到 -20 受 2 点干死伤害。
        // `Nautilus.handleAirSupply`: refill to 300 in water, decrement on land,
        // and take two dry-out damage at -20.
        super::water::handle_air_supply(me, mob, ctx, pre_tick_air);
    } else if super::squid::is_squid(mob.mob_type) || super::fish::is_fish(mob.mob_type) {
        // `AgeableWaterCreature` / `WaterAnimal.handleAirSupply`（鱿鱼和鱼）。
        // `AgeableWaterCreature` / `WaterAnimal.handleAirSupply` (squid and fish).
        super::water::handle_air_supply(me, mob, ctx, pre_tick_air);
    } else if mob.mob_type == super::MobType::Axolotl && !mob.no_ai {
        // `Axolotl.baseTick` 的 `handleAirSupply`（`!isNoAi()` 才跑）。
        // `Axolotl.baseTick`'s `handleAirSupply` (only when `!isNoAi()`).
        super::axolotl::handle_air_supply(me, mob, ctx, pre_tick_air);
    }
    // 海豚把 `handleAirSupply` 覆写成空实现，氧气完全由 `LivingEntity.baseTick` 算；
    // 美西螈 `isNoAi()` 时也只剩 `LivingEntity.baseTick` 的那一层。
    // A dolphin overrides `handleAirSupply` to a no-op, so air is entirely
    // `LivingEntity.baseTick`; a no-AI axolotl falls back to that layer too.
    false
}

/// `Entity.spawnSprintParticle`：服务端虽然不发粒子，但仍消耗两次 `random.nextDouble()`。
///
/// `Entity.spawnSprintParticle`: the server does not emit particles, yet still draws two `random.nextDouble()`s.
fn spawn_sprint_particle(me: &mut Entity, view: &dyn BlockView) {
    use mc_bamboo_data::blocks;
    let state = view.block_state(me.on_pos(view, 0.2));
    if state.is_air()
        || matches!(
            state.block_id() as u32,
            blocks::BARRIER
                | blocks::BUBBLE_COLUMN
                | blocks::END_GATEWAY
                | blocks::END_PORTAL
                | blocks::LIGHT
                | blocks::WATER
                | blocks::LAVA
                | blocks::MOVING_PISTON
                | blocks::STRUCTURE_VOID
        )
    {
        return;
    }
    me.random.next_double();
    me.random.next_double();
}

/// `Mob.baseTick` → `LivingEntity.baseTick` → `Entity.baseTick`。
/// 生物的 `getDimensionChangingDelay`：第一个乘客是玩家时取玩家的值。
///
/// A mob's `getDimensionChangingDelay`: the player's when the first
/// passenger is a player.
pub(crate) fn portal_delay(me: &Entity) -> crate::portal_travel::DelayKind {
    crate::portal_travel::DelayKind::Other {
        first_passenger_is_player: me
            .passengers
            .first()
            .is_some_and(|&uid| uid < crate::entity::FIRST_ENTITY_ID),
    }
}

/// 生物的 `canUsePortal(false)`：不是乘客、活着、没在睡觉（`LivingEntity`）；凋灵恒假，嘎枝绑着
/// 心脏时假。
///
/// A mob's `canUsePortal(false)`: not a passenger, alive and not sleeping
/// (`LivingEntity`); never for the wither, not for a heart-bound creaking.
fn can_use_portal(me: &Entity, mob: &Mob) -> bool {
    me.vehicle.is_none()
        && is_alive(me, mob)
        && !is_sleeping_for_push(mob)
        && mob.mob_type != super::MobType::Wither
        // `EnderDragon.canUsePortal` 恒假。 / `EnderDragon.canUsePortal` is always false.
        && mob.mob_type != super::MobType::EnderDragon
        && !(mob.mob_type == super::MobType::Creaking && super::creaking::is_heart_bound(mob))
}

/// 生物碰到门时，用同一套资格检查和计时器。
///
/// Mobs share the same eligibility checks and timer across portals.
pub(crate) fn enter_portal(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    kind: crate::portal_travel::PortalKind,
) {
    use crate::portal_travel::PortalKind;

    if !can_use_portal(me, mob) {
        return;
    }
    let delay = portal_delay(me);
    if kind != PortalKind::EndGateway || ctx.enter_end_gateway(pos, delay) {
        crate::portal_travel::PortalState::run(
            &mut mob.portal_cooldown,
            &mut me.portal_process,
            |state| state.set_inside_portal(kind, pos, delay),
        );
    }
}

/// 生物的 `Entity.handlePortal`：计时到了就交给游戏层换维度。
///
/// A mob's `Entity.handlePortal`: when the timer fires the game layer changes
/// the dimension.
fn handle_portal(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    if crate::portal_travel::PortalState::idle(mob.portal_cooldown, me.portal_process) {
        return false;
    }
    let can_use = can_use_portal(me, mob);
    let delay = portal_delay(me);
    let entry = crate::portal_travel::PortalState::run(
        &mut mob.portal_cooldown,
        &mut me.portal_process,
        |state| state.tick(can_use, 0, delay),
    );
    if let Some(entry) = entry {
        let kind = me.portal_process.map(|process| process.kind);
        ctx.emit(crate::entity::ctx::Command::portal_transit(kind, entry), me);
        return true;
    }
    false
}

fn mob_base_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    // `Entity.baseTick` 开头：载具被移除时当场 `stopRiding`，再递减下车冷却。
    // 实体乘客的 `vehicle` 在游戏/世界驱动里维护，这里只按官方递减冷却：
    // 载具已离表的摘除由驱动的 `rideTick` 递归负责。
    if me.boarding_cooldown > 0 {
        me.boarding_cooldown -= 1;
    }
    if handle_portal(me, mob, ctx) {
        return true;
    }
    // 冲刺且不在水/岩浆里、不潜行、活着时，脚下方块可见就消耗两次 `nextDouble`（粒子位置）。
    // While sprinting out of water/lava, uncrouched and alive, a visible block below draws two `nextDouble`s.
    // `IronGolem.canSpawnSprintParticle()` 完全覆写缺省实现：不看疾跑 / 潜行 / 水，
    // 只看水平速度的平方和一次 `nextInt(5)`。
    if mob.mob_type == super::MobType::IronGolem {
        if me.delta.x * me.delta.x + me.delta.z * me.delta.z > 2.500_000_277_905_201e-7
            && me.random.next_int_bounded(5) == 0
        {
            spawn_sprint_particle(me, ctx.blocks());
        }
    } else if mob.sprinting
        && !me.in_water
        && !mob.ocelot.crouching
        && !mob.cat.crouching
        && !is_in_lava(me, mob)
        && is_alive(me, mob)
    {
        spawn_sprint_particle(me, ctx.blocks());
    }
    mob.was_in_powder_snow = mob.in_powder_snow;
    mob.in_powder_snow = false;
    mob.was_eye_in_water = eye_in_fluid(mob, fluid_tags::WATER);
    let controller = motion::splash_controller(me, mob, ctx);
    if let Some(splash) = motion::update_fluid_interaction(me, mob, ctx.blocks(), controller) {
        motion::play_mob_splash(me, mob, ctx, splash);
    }
    if me.remaining_fire_ticks > 0 {
        // `Entity.baseTick`：防火的类型直接 `clearFire()`，不掉血也不倒数。
        // `Entity.baseTick`: a fire-immune type just `clearFire()`s, no damage or countdown.
        if mob.mob_type.fire_immune() {
            me.remaining_fire_ticks = 0;
        } else {
            if me.remaining_fire_ticks % 20 == 0 && !is_in_lava(me, mob) {
                hurt_server(
                    me,
                    mob,
                    ctx,
                    DamageSource::environment(DamageKind::OnFire),
                    1.0,
                );
            }
            me.remaining_fire_ticks -= 1;
        }
    }
    if is_in_lava(me, mob) {
        me.fall_distance *= 0.5;
    }
    if me.position.y < f64::from(ctx.blocks().min_y() - 64) {
        hurt_server(
            me,
            mob,
            ctx,
            DamageSource::environment(DamageKind::OutOfWorld),
            4.0,
        );
    }
    me.first_tick = false;
    // `Entity.baseTick`：服务端每刻按剩余着火刻数重写共享标志位。
    // `Entity.baseTick`: the server rewrites the shared flag from the remaining fire ticks.
    mob.visible_fire = me.remaining_fire_ticks > 0;
    // `Entity.baseTick` 末尾的 `Leashable.tickLeash`（服务端且自己是 Leashable）。
    // The `Leashable.tickLeash` at the end of `Entity.baseTick`.
    super::leash::tick_leash(me, mob, ctx);
    // `LivingEntity.baseTick` 自己的部分。
    if is_alive(me, mob) {
        if is_in_wall(me, mob, ctx.blocks()) {
            hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::InWall),
                1.0,
            );
        }
        let eye = BlockPos::containing(Vec3::new(me.position.x, eye_y(me, mob), me.position.z));
        if eye_in_fluid(mob, fluid_tags::WATER)
            && !ctx
                .blocks()
                .block_state(eye)
                .is(mc_bamboo_data::blocks::BUBBLE_COLUMN)
        {
            // `#undead` 和水生生物都在 `#can_breathe_under_water` 里；`hasWaterBreathing`
            // 的三种效果同样不耗空气。不耗空气时按 `shouldEffectsRefillAirsupply` 补气
            // （只有鹦鹉螺之息就停住不补）；海豚 / 美西螈的最大氧气和补气方式按类型分派。
            // `#undead` and aquatic mobs are in `#can_breathe_under_water`; the three
            // `hasWaterBreathing` effects also spare the air. Without air loss the air refills
            // per `shouldEffectsRefillAirsupply` (breath of the nautilus alone holds it);
            // dolphins and axolotls override the max and refill by kind.
            let can_breathe = mob.mob_type.can_breathe_under_water()
                || super::effects::has_water_breathing(&mob.effects);
            let max_air = mob.mob_type.max_air_supply();
            if can_breathe {
                if mob.air_supply < max_air && super::effects::effects_refill_air(&mob.effects) {
                    mob.air_supply = mob.mob_type.increase_air_supply(mob.air_supply);
                }
            } else {
                // `LivingEntity.decreaseAirSupply`：`OXYGEN_BONUS`（水下呼吸附魔、`/attribute`）
                // 大于 0 时取 `nextDouble()`，不小于 `1 / (加成 + 1)` 就这一刻不减。
                // `LivingEntity.decreaseAirSupply`: with `OXYGEN_BONUS` (respiration,
                // `/attribute`) above 0 it draws `nextDouble()`, and a roll of at least
                // `1 / (bonus + 1)` keeps the air this tick.
                let bonus = mob
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::OXYGEN_BONUS);
                if !(bonus > 0.0 && me.random.next_double() >= 1.0 / (bonus + 1.0)) {
                    mob.air_supply -= 1;
                }
                if mob.air_supply <= -20 {
                    mob.air_supply = 0;
                    hurt_server(
                        me,
                        mob,
                        ctx,
                        DamageSource::environment(DamageKind::Drown),
                        2.0,
                    );
                }
            }
            // 同一支里 `isPassenger() && getVehicle().dismountsUnderwater()`：载具在
            // `#dismounts_underwater`（马科、猪、蜘蛛、鸡等）里就 `stopRiding`。
            // In the same branch, `isPassenger() && getVehicle().dismountsUnderwater()`: a
            // vehicle in `#dismounts_underwater` (equines, pigs, spiders, chickens...) is left.
            if let Some(vehicle) = me.vehicle
                && ctx.other(vehicle).is_some_and(|public| {
                    matches!(&public.kind, crate::entity::KindPublic::Mob(ridden)
                        if ridden.mob_type.dismounts_underwater())
                })
            {
                ctx.emit(crate::entity::ctx::Command::MobStopRiding, me);
            }
        } else if mob.air_supply < mob.mob_type.max_air_supply() {
            mob.air_supply = mob.mob_type.increase_air_supply(mob.air_supply);
        }
        // 官方：`blockPosition()` 与 `lastPos` 不等时更新并 `onChangedBlock`。
        // Vanilla: when `blockPosition()` differs from `lastPos`, update it and
        // call `onChangedBlock` → `runLocationChangedEffects`.
        let pos = me.block_position();
        if mob.last_pos != Some(pos) {
            mob.last_pos = Some(pos);
            super::enchantment_wiring::run_location(me, mob, ctx);
        }
    }
    if mob.hurt_time > 0 {
        mob.hurt_time -= 1;
    }
    if mob.damage_cooldown > 0 {
        mob.damage_cooldown -= 1;
    }
    if mob.is_dead_or_dying() {
        tick_death(me, mob, ctx);
    }
    if mob.last_hurt_by_player_memory_time > 0 {
        mob.last_hurt_by_player_memory_time -= 1;
    } else {
        mob.last_hurt_by_player = None;
        mob.last_hurt_by_player_ref = None;
    }
    if let Some((victim, _)) = me.last_hurt_mob {
        let mut alive = false;
        if !ctx.with_other(victim, &mut |other| {
            alive = !other.removed && matches!(&other.kind, KindPublic::Mob(mob) if mob.is_alive());
        }) {
            alive = ctx.player(victim).is_some_and(|player| player.alive);
        }
        if !alive {
            me.last_hurt_mob = None;
        }
    }
    if mob.last_hurt_by_mob.is_some() || mob.last_hurt_by_mob_ref.is_some() {
        // `getLastHurtByMob()` 按引用找实体：玩家不在实体表里，从玩家表找；读盘后只剩
        // UUID 的引用找不到实体，当作没了。
        // Players are not in the entity table; a reference left with only a UUID
        // after a load resolves to nothing.
        let alive = match mob.last_hurt_by_mob {
            Some(attacker) => match ctx.other(attacker) {
                Some(other) => match &other.kind {
                    KindPublic::Mob(public) => public.is_alive() && !other.removed,
                    _ => !other.removed,
                },
                None => {
                    let mut alive = false;
                    ctx.blocks().for_each_player(&mut |player| {
                        if player.uid == attacker {
                            alive = player.alive;
                        }
                    });
                    alive
                }
            },
            None => false,
        };
        if !alive || me.tick_count - mob.last_hurt_by_mob_timestamp > 100 {
            mob.last_hurt_by_mob = None;
            mob.last_hurt_by_mob_ref = None;
        }
    }
    mob.y_head_rot_o = mob.y_head_rot;
    mob.y_body_rot_o = mob.y_body_rot;
    tick_effects(me, mob, ctx);
    // `Mob.baseTick`：先取随机数，再拿自增前的值比较。盔甲架和假人不是 `Mob`，
    // 没有这一步，也就不取这个数。
    // `Mob.baseTick`: draw first, then compare with the pre-increment value. Armour
    // stands and mannequins are not `Mob`s, so they skip the step and its draw.
    if is_alive(me, mob)
        && !matches!(
            mob.mob_type,
            super::MobType::ArmorStand | super::MobType::Mannequin
        )
    {
        let roll = me.random.next_int_bounded(1000);
        let time = mob.ambient_sound_time;
        mob.ambient_sound_time += 1;
        if roll < time {
            mob.ambient_sound_time = -if mob.mob_type == super::MobType::HappyGhast {
                super::happy_ghast::ambient_sound_interval(me.passengers.is_empty())
            } else {
                mob.mob_type.ambient_sound_interval()
            };
            if mob.mob_type == super::MobType::Fox {
                super::fox::play_ambient_sound(me, mob, ctx.blocks());
                return false;
            }
            if mob.mob_type == super::MobType::Wolf {
                super::wolf::play_ambient_sound(me, mob, ctx.blocks().game_time());
                return false;
            }
            if mob.mob_type == super::MobType::ZombifiedPiglin {
                // `ZombifiedPiglin.getAmbientSound` 按愤怒选叫声。
                // `ZombifiedPiglin.getAmbientSound` picks by anger.
                let sound = super::zombified_piglin::ambient_sound(mob, ctx.blocks().game_time());
                let pitch = voice_pitch(me, mob);
                play_sound(me, mob, sound, sound_volume(mob), pitch);
                return false;
            }
            if mob.mob_type == super::MobType::Cat {
                super::cat::play_ambient_sound(me, mob);
                return false;
            }
            if mob.mob_type == super::MobType::Parrot {
                // `Parrot.getAmbientSound` 用世界随机源挑模仿音。
                // `Parrot.getAmbientSound` picks an imitation with the level random.
                super::parrot::ambient_sound(me, mob, ctx);
                return false;
            }
            // 受惊的犰狳没有叫声：`makeSound` 不跑，也不取音高。
            // A scared armadillo has no ambient sound, so no pitch draws either.
            if super::armadillo::is_scared(mob) {
                return false;
            }
            // `Bat.getAmbientSound`：倒挂时四次里三次不叫，不叫就不取音高。
            // `Bat.getAmbientSound`: a hanging bat stays quiet three times in four and
            // then draws no pitch.
            if mob.mob_type == super::MobType::Bat && super::bat::ambient_is_muted(me, mob) {
                return false;
            }
            // `AbstractPiglin.playAmbientSound`：只有闲逛（`PiglinAi.isIdle`）时才叫，
            // 不叫就不取音高。
            // `AbstractPiglin.playAmbientSound`: only calls while idle (`PiglinAi.isIdle`),
            // and draws no pitch otherwise.
            if matches!(
                mob.mob_type,
                super::MobType::Piglin | super::MobType::PiglinBrute
            ) && !super::piglin_ai::is_idle(mob)
            {
                return false;
            }
            // `Shulker.playAmbientSound`：关着壳时整个跳过，不取音高。
            // `Shulker.playAmbientSound`: skipped while shut, with no pitch draws.
            if mob.mob_type == super::MobType::Shulker && mob.shulker.is_closed() {
                return false;
            }
            // `Entity.makeSound` 遇到空的叫声直接返回，也不取音高的两个随机数。
            // `Entity.makeSound` returns on a null sound without drawing the pitch.
            // 疣猪兽的叫声要看所在维度会不会僵尸化，从这里把视图带进去。
            // The hoglin's voice depends on whether the dimension zombifies it, so the
            // view is passed in here.
            let voice = if matches!(
                mob.mob_type,
                super::MobType::Hoglin | super::MobType::Zoglin
            ) {
                super::hoglin::ambient_sound(mob, super::hoglin::is_converting(mob, ctx.blocks()))
            } else {
                ambient_voice(me, mob)
            };
            let Some(sound) = voice else {
                return false;
            };
            let pitch = voice_pitch(me, mob);
            play_sound(me, mob, sound, sound_volume(mob), pitch);
        }
    }
    false
}

/// `Mob.getAmbientSound`：苦力怕和河豚没有叫声；海龟只有成年、在水外、站在地上时才叫。
///
/// `Mob.getAmbientSound`: creepers and pufferfish have none, and a turtle only calls as
/// an adult standing on land out of the water.
fn ambient_voice(me: &Entity, mob: &Mob) -> Option<&'static str> {
    match mob.mob_type {
        kind if kind.has_no_ambient_sound() => None,
        // `Nautilus.getAmbientSound`：幼年 / 成年、水下 / 岸上四套；僵尸版两套。
        // `Nautilus.getAmbientSound`: four water/land and baby/adult variants;
        // the zombie version has two.
        kind if super::nautilus::is_nautilus(kind) => {
            super::nautilus::ambient_voice(kind, mob.is_baby(), me.in_water)
        }
        super::MobType::Turtle if me.in_water || !me.on_ground || mob.is_baby() => None,
        // `Creaking.getAmbientSound`：激活时是 null。
        // `Creaking.getAmbientSound`: null while active.
        super::MobType::Creaking if mob.creaking.active => None,
        // `Strider.getAmbientSound`：惊慌或被诱惑时是 null。
        // `Strider.getAmbientSound`: null while panicking or tempted.
        super::MobType::Strider if super::strider::ambient_silenced(mob) => None,
        // `Dolphin.getAmbientSound`：水里 / 水外两种。
        // `Dolphin.getAmbientSound`: water / land variants.
        super::MobType::Dolphin => Some(super::dolphin::ambient_voice(me.in_water)),
        // `Axolotl.getAmbientSound` 加 `playAmbientSound` 的装死判断。
        // `Axolotl.getAmbientSound` plus `playAmbientSound`'s playing-dead gate.
        super::MobType::Axolotl => {
            super::axolotl::ambient_voice(mob.axolotl.playing_dead, me.in_water)
        }
        // `Villager.getAmbientSound`：睡觉时返回 null，不出声也不取音高。
        // `Villager.getAmbientSound`: returns null while sleeping, drawing no pitch.
        super::MobType::Villager if mob.villager.sleeping => None,
        // 交易中换成 `VILLAGER_TRADE`。 / `VILLAGER_TRADE` while trading.
        super::MobType::Villager if mob.villager.is_trading() => {
            Some("minecraft:entity.villager.trade")
        }
        // `WanderingTrader.getAmbientSound`：交易中换成 `...trade`。
        // `WanderingTrader.getAmbientSound`: the trading variant while trading.
        super::MobType::WanderingTrader if mob.villager.is_trading() => {
            Some("minecraft:entity.wandering_trader.trade")
        }
        // `Sniffer.getAmbientSound`：挖掘 / 搜寻时不叫。
        // `Sniffer.getAmbientSound`: silent while digging or searching.
        super::MobType::Sniffer => super::sniffer::ambient_voice(mob),
        // 没有世界视图时按上一刻有没有在数僵尸化刻数判断是不是在转化。
        // Without a level view, whether it was counting zombification ticks last tick
        // stands in for `isConverting`.
        super::MobType::Hoglin | super::MobType::Zoglin => {
            super::hoglin::ambient_sound(mob, mob.hoglin.time_in_overworld > 0)
        }
        // `Breeze.playAmbientSound` 覆写了 `Mob.playAmbientSound`：着地且有目标时直接返回，
        // 否则 `level.playLocalSound(...)`（服务端空操作）。所以从不取音高、不发声音包。
        // `Breeze.playAmbientSound` overrides `Mob.playAmbientSound`: it returns early when
        // grounded with a target, otherwise calls `level.playLocalSound(...)` (a server-side
        // no-op). So it never draws a pitch or sends a sound packet.
        super::MobType::Breeze => None,
        // `Warden.getAmbientSound()`：咆哮 / 钻出 / 钻入时返回 null，`makeSound`
        // 不取音高的两个随机数。
        // `Warden.getAmbientSound()`: null while roaring / emerging / digging, so
        // `makeSound` draws no pitch random values.
        super::MobType::Warden
            if mob.warden.pose == super::warden::WardenPose::Roaring
                || mob.warden.pose.is_digging_or_emerging() =>
        {
            None
        }
        _ => Some(voice_of(mob, Voice::Ambient, me.in_water)),
    }
}

/// 叫声、受伤和死亡的声音：马科按种类和幼年分派，其余按类型，牛用声音变体。
///
/// Ambient, hurt and death sounds: equines by kind and age, others by type,
/// cows by their sound variant.
fn voice_of(mob: &Mob, voice: Voice, in_water: bool) -> &'static str {
    // `Shulker.getHurtSound`：关着时是 `SHULKER_HURT_CLOSED`。
    // `Shulker.getHurtSound`: `SHULKER_HURT_CLOSED` while shut.
    if mob.mob_type == super::MobType::Shulker
        && matches!(voice, Voice::Hurt)
        && mob.shulker.is_closed()
    {
        return "minecraft:entity.shulker.hurt_closed";
    }
    // 铜傀儡的受伤 / 死亡音按氧化等级换，环境音恒无。
    // A copper golem's hurt / death sounds depend on its oxidation stage; no ambient.
    if mob.mob_type == super::MobType::CopperGolem {
        let weather = mob.copper_golem.weather_state;
        return match voice {
            Voice::Hurt => super::copper_golem::hurt_sound(weather),
            Voice::Death => super::copper_golem::death_sound(weather),
            _ => "",
        };
    }
    // 硫磺方块怪按大小和是否吞了方块分派四种声音。
    // Sulfur cubes dispatch their four sounds by size and body item.
    if mob.mob_type == super::MobType::SulfurCube {
        return super::sulfur_cube::voice(mob, voice);
    }
    // 守卫者 / 远古守卫者：环境、受伤、死亡音都分水中 / 岸上两套。
    // Guardian / elder guardian: ambient, hurt and death sounds all have water / land
    // variants.
    if super::nautilus::is_nautilus(mob.mob_type) {
        let which = match voice {
            Voice::Ambient => super::nautilus::Voice::Ambient,
            Voice::Hurt => super::nautilus::Voice::Hurt,
            Voice::Death => super::nautilus::Voice::Death,
            Voice::Eat => super::nautilus::Voice::Eat,
            Voice::Angry => super::nautilus::Voice::Hurt,
        };
        return super::nautilus::voice(mob.mob_type, mob.is_baby(), in_water, which);
    }
    if super::guardian::is_guardian(mob.mob_type) {
        let elder = mob.mob_type == super::MobType::ElderGuardian;
        return match voice {
            Voice::Hurt => super::guardian::hurt_sound(elder, in_water),
            Voice::Death => super::guardian::death_sound(elder, in_water),
            _ => super::guardian::ambient_sound(elder, in_water),
        };
    }
    if mob.mob_type == super::MobType::Goat {
        return super::goat::voice(mob, voice);
    }
    if mob.mob_type.is_equine() {
        return super::equine::voice(mob, voice);
    }
    // 海龟的受伤和死亡音按幼年分两种，叫声只在陆地上有（见 `play_ambient_sound`）。
    // Turtle hurt and death sounds depend on age; the ambient sound is land-only.
    if super::turtle::is_turtle(mob.mob_type) {
        return match voice {
            Voice::Hurt if mob.is_baby() => "minecraft:entity.turtle.hurt_baby",
            Voice::Hurt => "minecraft:entity.turtle.hurt",
            Voice::Death if mob.is_baby() => "minecraft:entity.turtle.death_baby",
            Voice::Death => "minecraft:entity.turtle.death",
            Voice::Ambient => "minecraft:entity.turtle.ambient_land",
            Voice::Eat | Voice::Angry => "minecraft:entity.turtle.ambient_land",
        };
    }
    match voice {
        Voice::Hurt if super::armadillo::is_scared(mob) => {
            "minecraft:entity.armadillo.hurt_reduced"
        }
        Voice::Hurt if mob.mob_type == super::MobType::HappyGhast => {
            super::happy_ghast::voice(super::happy_ghast::Voice::Hurt, mob.is_baby())
        }
        Voice::Death if mob.mob_type == super::MobType::HappyGhast => {
            super::happy_ghast::voice(super::happy_ghast::Voice::Death, mob.is_baby())
        }
        Voice::Hurt => mob
            .mob_type
            .hurt_sound()
            .unwrap_or_else(|| match mob.mob_type {
                super::MobType::Wolf => super::wolf::sound(mob, super::wolf::Sound::Hurt),
                super::MobType::Cat => super::cat::sound(mob, super::cat::Sound::Hurt),
                super::MobType::Pig => {
                    super::farm_variant::sound(mob, super::farm_variant::Slot::Hurt)
                }
                super::MobType::Chicken => {
                    super::farm_variant::sound(mob, super::farm_variant::Slot::Hurt)
                }
                super::MobType::Slime | super::MobType::MagmaCube => super::slime::hurt_sound(mob),
                super::MobType::Drowned => super::drowned::hurt_sound(in_water),
                _ => super::farm_variant::sound(mob, super::farm_variant::Slot::Hurt),
            }),
        Voice::Death => mob
            .mob_type
            .death_sound()
            .unwrap_or_else(|| match mob.mob_type {
                super::MobType::Wolf => super::wolf::sound(mob, super::wolf::Sound::Death),
                super::MobType::Cat => super::cat::sound(mob, super::cat::Sound::Death),
                super::MobType::Pig => {
                    super::farm_variant::sound(mob, super::farm_variant::Slot::Death)
                }
                super::MobType::Chicken => {
                    super::farm_variant::sound(mob, super::farm_variant::Slot::Death)
                }
                super::MobType::Slime | super::MobType::MagmaCube => super::slime::death_sound(mob),
                super::MobType::Drowned => super::drowned::death_sound(in_water),
                _ => super::farm_variant::sound(mob, super::farm_variant::Slot::Death),
            }),
        _ => ambient_sound(mob, in_water),
    }
}

/// `onAttributeUpdated(MAX_HEALTH)` / `setHealth`：血量不超过最大血量。
///
/// `onAttributeUpdated(MAX_HEALTH)` / `setHealth`: keep health within the maximum.
pub(crate) fn clamp_health(mob: &mut Mob) {
    let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    if mob.health > max {
        mob.health = max;
    }
}

/// `LivingEntity.makeSound`：生物自己的音量和 `getVoicePitch` 的两次取数。
///
/// `LivingEntity.makeSound`: the mob's own volume and the two `getVoicePitch` draws.
pub(crate) fn make_sound(me: &mut Entity, mob: &mut Mob, sound: &'static str) {
    let pitch = voice_pitch(me, mob);
    play_sound(me, mob, sound, mob.mob_type.sound_volume(), pitch);
}

/// `LivingEntity.tickEffects` → `MobEffectInstance.tickServer`。
/// 动作里真正要 `hurtServer` 的中毒 / 凋零走生物自己的受伤入口，其余直接改状态。
///
/// `LivingEntity.tickEffects` → `MobEffectInstance.tickServer`. Poison and
/// wither damage go through the mob's own hurt path; the rest change state here.
fn tick_effects(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let state = super::effects::EffectState {
        health: mob.health,
        max_health: mob.attributes.value(attribute::MAX_HEALTH) as f32,
        absorption: mob.absorption,
    };
    let events = mob.effects.tick(me.tick_count, state);
    if events.attributes_changed {
        mob.effects.rebuild_attributes(&mut mob.attributes);
        let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
        if mob.health > max {
            mob.health = max;
        }
    }
    let mut hurts = Vec::new();
    for tick in events.actions {
        match tick.action {
            EffectAction::Heal(amount) | EffectAction::InstantHeal(amount) => {
                if mob.health < mob.attributes.value(attribute::MAX_HEALTH) as f32 {
                    let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
                    mob.health = (mob.health + amount).min(max);
                }
            }
            EffectAction::MagicDamage(amount) => {
                // `PoisonMobEffect`：血量高于 1 才真的打一次。
                if mob.health > 1.0 {
                    hurts.push((DamageKind::Magic, amount));
                }
            }
            EffectAction::WitherDamage(amount) => hurts.push((DamageKind::Wither, amount)),
            EffectAction::InstantDamage(amount) => hurts.push((DamageKind::Magic, amount)),
            EffectAction::Exhaustion(_) | EffectAction::Eat { .. } => {
                // 牛没有 `FoodData`，官方的 `HungerMobEffect` 和
                // `SaturationMobEffect` 也只在目标是 `Player` 时做事。
                // A cow has no `FoodData`; these effects only act on players.
            }
            EffectAction::Absorption(amount) => {
                mob.absorption = mob.absorption.max(amount);
            }
            EffectAction::AbsorptionEnded => {
                mob.effects.remove(tick.effect);
            }
            EffectAction::BadOmenCheck(_) | EffectAction::RaidOmenTrigger(_) => {
                // 不祥之兆 / 袭击之兆只对玩家有意义（进村、建袭击），
                // 生物侧不处理，落地在 game 层的玩家效果里。
                // Bad/raid omen only matter for players (village entry, starting
                // a raid); mobs ignore them, handled in the game-layer effects.
            }
        }
    }
    for (kind, amount) in hurts {
        hurt_server(me, mob, ctx, DamageSource::environment(kind), amount);
    }
}

/// `LivingEntity.canBeAffected`：按生物标签筛掉免疫的状态效果。
///
/// `LivingEntity.canBeAffected`: filters out effects the mob type is immune to.
pub fn can_be_affected(kind: super::MobType, effect: i32) -> bool {
    // `Parched.canBeAffected`：对虚弱免疫（自己射的箭不会反过来削弱它）。
    // `Parched.canBeAffected`: immune to weakness, so its own arrows cannot weaken it.
    if kind == super::MobType::Parched && effect == mob_effect::WEAKNESS {
        return false;
    }
    // `WitherSkeleton.canBeAffected` / `WitherBoss.canBeAffected`：对凋零免疫。
    // `WitherSkeleton.canBeAffected` / `WitherBoss.canBeAffected`: immune to wither.
    if matches!(
        kind,
        super::MobType::WitherSkeleton | super::MobType::Wither
    ) && effect == mob_effect::WITHER
    {
        return false;
    }
    if kind.in_entity_tag("minecraft:immune_to_infested") {
        return effect != mob_effect::INFESTED;
    }
    if kind.in_entity_tag("minecraft:immune_to_oozing") {
        return effect != mob_effect::OOZING;
    }
    if kind.in_entity_tag("minecraft:ignores_poison_and_regen") {
        return effect != mob_effect::REGENERATION && effect != mob_effect::POISON;
    }
    true
}

/// `LivingEntity.addEffect`：先检查免疫标签，再给生物挂上效果并刷新属性。
///
/// `LivingEntity.addEffect`: checks `canBeAffected`, adds the effect and refreshes attributes.
pub fn add_effect(mob: &mut Mob, instance: super::effects::EffectInstance) -> bool {
    // `EnderDragon.addEffect` 和 `WitherBoss.addEffect(instance, source)` 恒假。
    // `EnderDragon.addEffect` and `WitherBoss.addEffect(instance, source)` always fail.
    if matches!(
        mob.mob_type,
        super::MobType::EnderDragon | super::MobType::Wither
    ) {
        return false;
    }
    if !can_be_affected(mob.mob_type, instance.effect)
        || !super::spider::can_be_affected(mob, instance.effect)
    {
        return false;
    }
    let effect = instance.effect;
    let events = mob.effects.add(instance);
    if events.attributes_changed {
        mob.effects
            .rebuild_with_refresh(&mut mob.attributes, Some(effect));
    }
    // `AbsorptionMobEffect.onEffectStarted`：在属性修饰符挂上之后
    // `setAbsorptionAmount(max(现有, 4 * (等级 + 1)))`，夹到 `MAX_ABSORPTION`。
    // `AbsorptionMobEffect.onEffectStarted`: after the attribute modifiers are in,
    // `setAbsorptionAmount(max(current, 4 * (amplifier + 1)))`, clamped to `MAX_ABSORPTION`.
    for tick in &events.actions {
        if let super::effects::EffectAction::Absorption(amount) = tick.action {
            let max = mob.attributes.value(attribute::MAX_ABSORPTION) as f32;
            mob.absorption = mth::clamp_f32(mth::java_max_f32(mob.absorption, amount), 0.0, max);
        }
    }
    !events.changes.is_empty()
}

/// `LivingEntity.removeAllEffects`。
pub fn clear_effects(mob: &mut Mob) -> bool {
    let events = mob.effects.remove_all();
    if events.attributes_changed {
        mob.effects.rebuild_attributes(&mut mob.attributes);
    }
    !events.changes.is_empty()
}

/// `LivingEntity.removeEffect`。
pub fn remove_effect(mob: &mut Mob, effect: i32) -> bool {
    let events = mob.effects.remove(effect);
    if events.attributes_changed {
        mob.effects.rebuild_attributes(&mut mob.attributes);
    }
    !events.changes.is_empty()
}

/// `Level.playSound(except, entity, ...)` 直接取实体编号，和 `Entity.playSound` 的坐标音不同。
/// The entity overload on the level follows the source, including silent mobs.
pub(crate) fn entity_sound(
    me: &Entity,
    mob: &mut Mob,
    sound: &'static str,
    source: mc_bamboo_data::SoundSource,
    volume: f32,
    pitch: f32,
    except: Option<i32>,
) {
    mob.events
        .push(MobEvent::EntitySound(crate::level::EntitySound {
            volume,
            pitch,
            except,
            ..crate::level::EntitySound::on(me, mc_bamboo_data::sound_event(sound), source)
        }));
}

/// `Entity.playSound`：静音的生物不出声（音高这些参数调用方已经取过）。
///
/// `Entity.playSound`: a silent mob makes no sound (the caller already drew the pitch).
pub(crate) fn play_sound(me: &Entity, mob: &mut Mob, sound: &'static str, volume: f32, pitch: f32) {
    if mob.silent {
        return;
    }
    mob.events.push(MobEvent::Sound {
        sound,
        volume,
        pitch,
        position: me.position,
        hostile: mob.mob_type.sound_is_hostile() || super::rabbit::is_evil(mob),
        seed: None,
    });
}

/// [`play_sound`] 放一个内联音效（自定义可消耗物品的 `sound` 不在注册表里时）。
///
/// [`play_sound`] for an inline sound event (a custom consumable `sound` outside the
/// registry).
pub(crate) fn play_inline_sound(
    me: &Entity,
    mob: &mut Mob,
    event: &mc_bamboo_protocol::components::value::SoundEvent,
    volume: f32,
    pitch: f32,
) {
    if mob.silent {
        return;
    }
    mob.events.push(MobEvent::InlineSound {
        location: event.location.clone(),
        fixed_range: event.fixed_range,
        volume,
        pitch,
        position: me.position,
        hostile: mob.mob_type.sound_is_hostile() || super::rabbit::is_evil(mob),
    });
}

/// `Mob.playAmbientSound`：`makeSound(getAmbientSound())`。
pub(crate) fn play_ambient_sound(me: &mut Entity, mob: &mut Mob) {
    // `Armadillo.getAmbientSound` 受惊时是 `null`：`makeSound` 不跑，也不取音高。
    // A scared armadillo has no ambient sound, so `makeSound` and its pitch draws are skipped.
    if super::armadillo::is_scared(mob) {
        return;
    }
    // `Warden.getAmbientSound()` 在 ROARING / 钻出 / 钻入时返回 null，不出声也不取音高。
    // `Warden.getAmbientSound()` is null while ROARING / emerging / digging: no sound
    // and no pitch draws.
    if mob.mob_type == super::MobType::Warden
        && (mob.warden.pose == super::warden::WardenPose::Roaring
            || mob.warden.pose.is_digging_or_emerging())
    {
        return;
    }
    // `AbstractPiglin.playAmbientSound`：只有在闲逛（`IDLE`）时才出声。
    // `AbstractPiglin.playAmbientSound`: only makes a sound while idle (`IDLE`).
    if super::piglin::is_piglin(mob.mob_type) && !super::piglin_ai::is_idle(mob) {
        return;
    }
    // `Shulker.playAmbientSound`：关着时整个跳过，不取音高。
    // `Shulker.playAmbientSound`: skipped entirely while shut, drawing no pitch.
    if mob.mob_type == super::MobType::Shulker && mob.shulker.is_closed() {
        return;
    }
    if mob.mob_type == super::MobType::Breeze {
        // `Breeze.playAmbientSound` 覆写：`playLocalSound` 服务端空操作，不取音高。
        // `Breeze.playAmbientSound` is overridden to `playLocalSound`, a server-side
        // no-op that draws no pitch.
        return;
    }
    if mob.mob_type == super::MobType::Wolf {
        // 刚生成的狼还没有仇恨，时刻不影响叫声。
        // A fresh wolf has no anger, so the clock does not matter.
        super::wolf::play_ambient_sound(me, mob, 0);
        return;
    }
    if mob.mob_type == super::MobType::Cat {
        super::cat::play_ambient_sound(me, mob);
        return;
    }
    if mob.mob_type.has_no_ambient_sound() {
        return;
    }
    if mob.mob_type == super::MobType::Bat && super::bat::ambient_is_muted(me, mob) {
        return;
    }
    if super::turtle::is_turtle(mob.mob_type) {
        // `Turtle.getAmbientSound`：只有成年的、在水外站在地上时才叫，其余没有声音，
        // 也不取音高的两个随机数。
        // `Turtle.getAmbientSound`: only an adult on land out of water makes a sound;
        // otherwise no sound and no pitch draws.
        if !me.in_water && me.on_ground && !mob.is_baby() {
            let pitch = voice_pitch(me, mob);
            play_sound(
                me,
                mob,
                "minecraft:entity.turtle.ambient_land",
                mob.mob_type.sound_volume(),
                pitch,
            );
        }
        return;
    }
    if mob.mob_type.is_equine() {
        // 马科的叫声和音量（0.8）按自己的类。
        // Equines use their own ambient sound and volume (0.8).
        let sound = voice_of(mob, Voice::Ambient, me.in_water);
        make_sound(me, mob, sound);
        return;
    }
    // 史莱姆和硫磺方块怪的 `getAmbientSound()` 是空：`makeSound(null)` 不放音效，
    // 也不取音高。
    // Slimes and sulfur cubes have a null `getAmbientSound()`: `makeSound(null)`
    // plays nothing and draws no pitch.
    if mob.mob_type.is_cube_mob() {
        return;
    }
    // 和每刻那一声走同一个 `getAmbientSound`（鹦鹉螺分水下 / 岸上、激活的嘎枝不叫）。
    // The same `getAmbientSound` as the per-tick call (nautili by water / land, an active
    // creaking stays quiet).
    let Some(sound) = ambient_voice(me, mob) else {
        return;
    };
    let pitch = voice_pitch(me, mob);
    play_sound(me, mob, sound, sound_volume(mob), pitch);
}

/// `getSoundVolume()`：史莱姆按大小算，其余按类型。
///
/// `getSoundVolume()`: by size for slimes, by type otherwise.
fn sound_volume(mob: &Mob) -> f32 {
    if mob.mob_type.is_cube_mob() {
        super::slime::sound_volume(mob)
    } else if mob.mob_type == super::MobType::HappyGhast {
        // `HappyGhast.getSoundVolume()`：幼年 1、成年 4。
        // `HappyGhast.getSoundVolume()`: 1 for babies, 4 for adults.
        super::happy_ghast::sound_volume(mob)
    } else {
        mob.mob_type.sound_volume()
    }
}

fn ambient_sound(mob: &Mob, in_water: bool) -> &'static str {
    if mob.mob_type == super::MobType::HappyGhast {
        // `HappyGhast.getAmbientSound`：幼年 / 成年两套。
        // `HappyGhast.getAmbientSound`: baby and adult variants.
        return super::happy_ghast::voice(super::happy_ghast::Voice::Ambient, mob.is_baby());
    }
    // 守卫者的环境音按水 / 岸和种类分派（表里返回 `None`）。
    // Guardian ambience is dispatched by water / land and kind (the table returns
    // `None`).
    if super::guardian::is_guardian(mob.mob_type) {
        return super::guardian::ambient_sound(
            mob.mob_type == super::MobType::ElderGuardian,
            in_water,
        );
    }
    match mob.mob_type {
        // `Warden.getAmbientSound()` 按愤怒等级选（null 姿态由 play_ambient_sound 拦掉）。
        // `Warden.getAmbientSound()` picks by anger level (null poses are filtered above).
        super::MobType::Warden => mob.warden.anger_level().ambient_sound(),
        super::MobType::Allay => super::allay::ambient_sound(mob),
        super::MobType::Piglin | super::MobType::PiglinBrute => {
            super::piglin::ambient_sound(mob).unwrap_or("minecraft:entity.piglin.ambient")
        }
        super::MobType::Goat => super::goat::voice(mob, Voice::Ambient),
        super::MobType::Enderman if mob.enderman.creepy => "minecraft:entity.enderman.scream",
        super::MobType::Pig | super::MobType::Chicken => {
            super::farm_variant::sound(mob, super::farm_variant::Slot::Ambient)
        }
        super::MobType::Drowned => super::drowned::ambient_sound(in_water),
        super::MobType::PolarBear => super::polar_bear::ambient_sound(mob.is_baby()),
        super::MobType::Panda => super::panda::ambient_sound(&mob.panda),
        _ => mob
            .mob_type
            .ambient_sound()
            .unwrap_or_else(|| super::farm_variant::sound(mob, super::farm_variant::Slot::Ambient)),
    }
}

/// 生物叫声的音高取两次随机数；幼年基础音高为 1.5。
///
/// The voice pitch takes two draws and uses a higher base pitch for babies.
pub(super) fn voice_pitch(me: &mut Entity, mob: &Mob) -> f32 {
    // `HappyGhast.getVoicePitch()` 恒 1.0，不取两次随机数。
    // `HappyGhast.getVoicePitch()` is always 1.0 and draws no random numbers.
    if mob.mob_type == super::MobType::HappyGhast {
        return super::happy_ghast::VOICE_PITCH;
    }
    let first = me.random.next_float();
    let second = me.random.next_float();
    let base = if mob.is_baby() { 1.5 } else { 1.0 };
    let pitch = if mob.mob_type == super::MobType::ZombieVillager {
        // `ZombieVillager.getVoicePitch()`：幼年 2.0、成年 1.0。
        // `ZombieVillager.getVoicePitch()`: 2.0 for babies, 1.0 for adults.
        (first - second) * 0.2 + if mob.is_baby() { 2.0 } else { 1.0 }
    } else {
        (first - second) * 0.2 + base
    };
    if mob.mob_type == super::MobType::Bat {
        // `Bat.getVoicePitch()`：`super.getVoicePitch() * 0.95F`。
        // `Bat.getVoicePitch()`: `super.getVoicePitch() * 0.95F`.
        pitch * 0.95
    } else {
        pitch
    }
}

/// `Entity.isInWall`：眼睛那一小片和会让人窒息的方块重叠。
fn is_in_wall(me: &Entity, mob: &Mob, view: &dyn BlockView) -> bool {
    // `Entity.isInWall`：`noPhysics`（恼鬼穿墙）从不窒息。
    // `Entity.isInWall`: `noPhysics` (phasing vexes) never suffocates.
    if mob.no_physics {
        return false;
    }
    // `LivingEntity.isInWall`：睡着的不窒息（狐狸与村民）。
    // `LivingEntity.isInWall`: sleepers never suffocate (foxes and villagers).
    if (mob.mob_type == super::MobType::Fox && mob.fox.is_sleeping())
        || (mob.mob_type == super::MobType::Villager && mob.villager.sleeping)
    {
        return false;
    }
    let width = f64::from(me.dimensions.0 * 0.8);
    let eye = eye_y(me, mob);
    let bounds = mc_bamboo_core::Aabb::new(
        me.position.x - width / 2.0,
        eye - 1.0e-6 / 2.0,
        me.position.z - width / 2.0,
        me.position.x + width / 2.0,
        eye + 1.0e-6 / 2.0,
        me.position.z + width / 2.0,
    );
    let min = BlockPos::containing(Vec3::new(bounds.min_x, bounds.min_y, bounds.min_z));
    let max = BlockPos::containing(Vec3::new(bounds.max_x, bounds.max_y, bounds.max_z));
    for x in min.x..=max.x {
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                let pos = BlockPos::new(x, y, z);
                let state = view.block_state(pos);
                if state.is_air() || !state.is_suffocating() {
                    continue;
                }
                let boxes = shape::collision_boxes(state, pos, CollisionContext::Empty);
                if boxes.iter().any(|part| part.at(pos).intersects(bounds)) {
                    return true;
                }
            }
        }
    }
    false
}

/// `tickDeath`：第 20 刻移除。
fn tick_death(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    // `EnderDragon.tickDeath`：飘上去、放经验、200 刻后通知龙战。
    // `EnderDragon.tickDeath`: rise, award experience, tell the fight at 200.
    if mob.mob_type == super::MobType::EnderDragon {
        super::ender_dragon::tick_death(me, mob, ctx);
        return;
    }
    if mob.mob_type == super::MobType::Creaking && super::creaking::tear_down_death(me, mob) {
        return;
    }
    mob.death_time += 1;
    if mob.death_time >= 20 && !me.removed {
        mob.events.push(MobEvent::Poof);
        // `AbstractCubeMob.remove`：先分裂，再 `super.remove`。
        // `AbstractCubeMob.remove`: split first, then `super.remove`.
        if mob.mob_type.is_cube_mob() {
            super::slime::split_on_remove(me, mob, ctx);
        }
        // `LivingEntity.remove(KILLED)` → `triggerOnDeathMobEffects`：编织 / 盘旋 / 渗浆。
        // `LivingEntity.remove(KILLED)` → `triggerOnDeathMobEffects`: weaving, wind charged,
        // oozing.
        super::trial_effects::on_mob_removed(me, mob, ctx);
        me.discard();
    }
}

// ---- aiStep ----

/// `Animal.aiStep` → `AgeableMob.aiStep` → `Mob.aiStep` → `LivingEntity.aiStep`。
fn ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, plan: ThrottlePlan) {
    // `EnderDragon.aiStep` 不调 `super.aiStep()`。 / `EnderDragon.aiStep` never calls super.
    if mob.mob_type == super::MobType::EnderDragon {
        super::ender_dragon::ai_step(me, mob, ctx);
        return;
    }
    mob.needs_sync = std::mem::take(&mut mob.knockback_sync);
    // `Hoglin.aiStep` / `Zoglin.aiStep`：先把攻击动画减一，再走父类。
    // `Hoglin.aiStep` / `Zoglin.aiStep`: count the attack animation down before `super`.
    if matches!(
        mob.mob_type,
        super::MobType::Hoglin | super::MobType::Zoglin
    ) {
        super::hoglin::ai_step(mob);
    }
    // `Witch.aiStep` 的喝药段在 `super.aiStep()`（`Monster.aiStep` 的亮度）之前。
    //
    // The potion part of `Witch.aiStep` runs before `super.aiStep()`, which is the
    // `Monster.aiStep` light handling.
    if mob.mob_type == super::MobType::Witch {
        super::witch::ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Allay {
        // `Allay.aiStep` 在 `super.aiStep()` 之后：每 10 刻回血、每 20 刻停舞、复制冷却。
        super::allay::ai_step(me, mob, ctx);
    }
    let fox = mob.mob_type == super::MobType::Fox;
    if fox {
        super::fox::ai_step_before(me, mob, ctx);
    }
    let equine = mob.mob_type.is_equine();
    if equine {
        super::equine::ai_step_start(me, mob);
    }
    if mob.mob_type == super::MobType::Enderman {
        super::enderman::ai_step(me, mob, ctx);
    }
    // `Guardian.aiStep` 的服务端部分在 `super.aiStep()`（Monster）之前。
    // The server part of `Guardian.aiStep` runs before `super.aiStep()` (Monster).
    if super::guardian::is_guardian(mob.mob_type) {
        super::guardian::ai_step(me, mob);
    }
    // `Creaking.aiStep` 在 `super.aiStep()` 之前：先 `checkCanMove`（读上一刻的大脑记忆），
    // 再走 `Monster.aiStep`（`customServerAiStep` 跑大脑、传感器）。
    if mob.mob_type == super::MobType::Creaking {
        super::creaking::ai_step(me, mob, ctx);
    }
    // `WitherBoss.aiStep`：追主目标的飞行速度在 `super.aiStep()` 之前。
    // `WitherBoss.aiStep`: the flight speed towards the main target runs before `super.aiStep()`.
    if mob.mob_type == super::MobType::Wither {
        super::wither::ai_step_flight(me, mob, ctx);
    }
    // `Blaze.aiStep`：下落减速在 `super.aiStep()` 之前。
    // `Blaze.aiStep`: the fall damping runs before `super.aiStep()`.
    if mob.mob_type == super::MobType::Blaze {
        super::blaze::ai_step_before(me);
    }
    animal_ai_step(me, mob, ctx, plan);
    // `WitherBoss.aiStep`：两个侧头朝各自目标转，在 `super.aiStep()` 之后。
    // `WitherBoss.aiStep`: the two side heads turn towards their targets after `super.aiStep()`.
    if mob.mob_type == super::MobType::Wither {
        super::wither::ai_step_heads(me, mob, ctx);
        super::wither::ai_step_particles(me, mob, ctx);
    }
    // `Ravager.aiStep` 在 `super.aiStep()` 之后跑自己的那一段：速度渐进、踩树叶、
    // 三个计时器。
    // `Ravager.aiStep` runs its own part after `super.aiStep()`: speed easing,
    // leaf trampling and the three timers.
    if mob.mob_type == super::MobType::Ravager {
        super::ravager::ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Bee {
        let target_close = super::goals::combat_target(me, mob, ctx)
            .is_some_and(|target| target.position.distance_to_sqr(me.position) < 4.0);
        let view = ctx.blocks();
        let hive_valid = super::bee_goals::hive_valid(mob, view, me);
        super::bee::ai_step(
            mob,
            me.tick_count,
            view.game_time(),
            hive_valid,
            target_close,
        );
    }
    // 铁傀儡与雪傀儡的 `aiStep` 先跑 `super.aiStep()`，再跑自己的那一段。
    // Golem `aiStep` overrides run their own part after `super.aiStep()`.
    if mob.mob_type == super::MobType::IronGolem {
        super::iron_golem::ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::SnowGolem {
        super::snow_golem::ai_step(me, mob, ctx);
    }
    // `Endermite.aiStep` 在 `super.aiStep()` 之后推进寿命。
    // `Endermite.aiStep` advances its lifetime after `super.aiStep()`.
    if mob.mob_type == super::MobType::Endermite {
        super::endermite::ai_step(me, mob);
    }
    if equine {
        super::equine::ai_step_end(me, mob, ctx);
    }
    // `HappyGhast.aiStep` 在 `super.aiStep()` 之后按云 / 降水周期回血。
    // `HappyGhast.aiStep` after `super.aiStep()`: heal on the cloud / precipitation
    // period.
    if mob.mob_type == super::MobType::HappyGhast {
        // `continuousHeal`：`isInClouds()` 或 `precipitationAt(blockPosition) != NONE`
        // （淋着雨雪）时每 20 刻回血。
        // `continuousHeal`: heal every 20 ticks in clouds or under rain / snow
        // (`precipitationAt(blockPosition) != NONE`).
        let view = ctx.blocks();
        let fast = view.is_in_clouds(me.position.y, me.dimensions.1)
            || view.precipitates_at(me.block_position());
        super::happy_ghast::continuous_heal(me, mob, fast);
    }
}

/// `Animal.aiStep` 一路到 `LivingEntity.aiStep` 的公共部分。
///
/// The shared chain from `Animal.aiStep` down to `LivingEntity.aiStep`.
fn animal_ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, plan: ThrottlePlan) {
    // `AbstractFish.aiStep` 在 `LivingEntity.aiStep` 之前：只有这一支的鱼离水才扑腾。
    // `AbstractFish.aiStep` runs before `LivingEntity.aiStep`: only fish flop out of water.
    if super::fish::is_fish(mob.mob_type) {
        super::fish::ai_step(me, mob);
    }
    let fox = mob.mob_type == super::MobType::Fox;
    // `Monster.aiStep` 先于 `LivingEntity.aiStep`：亮处每刻多涨 2 点 noActionTime。
    // `Entity.getLightLevelDependentMagicValue` 取眼睛所在格，
    // `LevelReader.getMaxLocalRawBrightness(pos)` 带上 `getSkyDarken()`。
    if mob.mob_type.is_monster_class() {
        let view = ctx.blocks();
        let eye = BlockPos::containing(Vec3::new(me.position.x, eye_y(me, mob), me.position.z));
        // `Blaze.getLightLevelDependentMagicValue()` 覆写成恒 1。
        // `Blaze.getLightLevelDependentMagicValue()` is overridden to always be 1.
        let magic = if mob.mob_type == super::MobType::Blaze {
            super::blaze::LIGHT_LEVEL_DEPENDENT_MAGIC_VALUE
        } else {
            light_magic(view, eye)
        };
        // `Raider.updateNoActionTime` 覆写成无条件加 2，不看亮度。
        // `Raider.updateNoActionTime` overrides it to an unconditional +2.
        if magic > 0.5 || mob.mob_type.is_raider() {
            mob.no_action_time += 2;
        }
    }
    if mob.no_jump_delay > 0 {
        mob.no_jump_delay -= 1;
    }
    let delta = me.delta;
    let mut x = delta.x;
    let mut y = delta.y;
    let mut z = delta.z;
    if delta.x.abs() < 0.003 {
        x = 0.0;
    }
    if delta.z.abs() < 0.003 {
        z = 0.0;
    }
    if delta.y.abs() < 0.003 {
        y = 0.0;
    }
    me.delta = Vec3::new(x, y, z);
    // `applyInput`。
    mob.xxa *= 0.98;
    mob.zza *= 0.98;
    // `isImmobile()`：缺省是濒死，马科另有覆写，劫掠兽再加上三个计时器。
    // `isImmobile()`: dying by default; equines override it, ravagers add the timers.
    let immobile = if let Some(mannequin) = &mob.mannequin {
        mannequin.immovable || mob.health <= 0.0
    } else if mob.mob_type == super::MobType::Ravager {
        super::ravager::is_immobile(me, mob)
    } else {
        super::equine::is_immobile(me, mob)
    };
    let ridden = controlling_player(me, mob, ctx).map(|rider| (rider.yaw, rider.pitch));
    if immobile {
        mob.jumping = false;
        mob.xxa = 0.0;
        mob.zza = 0.0;
    } else if !mob.no_ai && ridden.is_none() {
        server_ai_step(me, mob, ctx, plan);
    }
    // 休眠档每 20 刻的完整 tick：物理照跑，但这一刻不主动走动。
    if plan.no_active_move {
        mob.jumping = false;
        mob.xxa = 0.0;
        mob.zza = 0.0;
        mob.mover.operation = super::control::Operation::Wait;
        mob.navigation.stop();
    }
    // 跳。
    if mob.jumping {
        let fluid = if is_in_lava(me, mob) {
            fluid_height(mob, fluid_tags::LAVA)
        } else {
            fluid_height(mob, fluid_tags::WATER)
        };
        let in_water = me.in_water && fluid > 0.0;
        let threshold = fluid_jump_threshold(mob);
        // 岩浆那一支是 `!isInShallowFluid(LAVA)`，NaN 时为真，不能写成 `>`。
        // The lava branch is `!isInShallowFluid(LAVA)`, true on NaN, so it is not `>`.
        let deep_lava = !matches!(
            fluid_height(mob, fluid_tags::LAVA).partial_cmp(&fluid_jump_threshold(mob)),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        );
        let water_jump = in_water && (!me.on_ground || fluid > threshold);
        if !water_jump
            && is_in_lava(me, mob)
            && (!me.on_ground || deep_lava)
            && mob.mob_type == super::MobType::MagmaCube
        {
            // `MagmaCube.jumpInLiquid(FluidTags.LAVA)`。
            // `MagmaCube.jumpInLiquid(FluidTags.LAVA)`.
            super::slime::magma_jump_in_lava(me, mob);
        } else if water_jump || (is_in_lava(me, mob) && (!me.on_ground || deep_lava)) {
            jump_in_liquid(me, mob);
        } else if (me.on_ground || (in_water && fluid <= threshold)) && mob.no_jump_delay == 0 {
            if mob.mob_type.is_cube_mob() {
                super::slime::jump_from_ground(me, mob, ctx.blocks());
            } else {
                jump_from_ground(me, mob, ctx.blocks());
            }
            mob.no_jump_delay = 10;
        }
    } else {
        mob.no_jump_delay = 0;
    }
    // 走。
    let input = Vec3::new(f64::from(mob.xxa), f64::from(mob.yya), f64::from(mob.zza));
    // `LivingEntity.aiStep`：缓降 / 漂浮每刻在 travel **之前**清 `fallDistance`，
    // 这样 `Entity.move` 这一刻累计的位移仍会留到下一刻。
    if mob.effects.has(mob_effect::SLOW_FALLING) || mob.effects.has(mob_effect::LEVITATION) {
        me.fall_distance = 0.0;
    }
    // 官方 `LivingEntity.aiStep`：`getControllingPassenger()` 是玩家且自己活着时无条件走
    // `travelRidden`，连 `NoAI` 的载具也照跑 `tickRidden`；其余 `travel` 分支才看
    // `canSimulateMovement()` 和 `isEffectiveAi()`。
    //
    // Vanilla `LivingEntity.aiStep`: with a living player controlling passenger it
    // always goes through `travelRidden`, even for a NoAI vehicle; the other `travel`
    // branches are the ones gated on `canSimulateMovement()` / `isEffectiveAi()`.
    if let Some((yaw, pitch)) = ridden {
        timing::span!(Travel);
        // `travelRidden` 的服务端只跑 `tickRidden` 再清零速度；位置由客户端的
        // `move_vehicle` 决定。
        // The server only runs `tickRidden` and zeroes velocity; the client's
        // `move_vehicle` decides the position.
        if mob.mob_type.is_equine() {
            super::equine::tick_ridden(me, mob, yaw, pitch);
        } else if matches!(mob.mob_type, super::MobType::Pig | super::MobType::Strider) {
            // `Strider.tickRidden` 和 `Pig.tickRidden` 一样：照骑手转向，再 `tickBoost`。
            // `Strider.tickRidden` matches `Pig.tickRidden`: face the rider, then `tickBoost`.
            super::pig::tick_ridden(me, mob, yaw, pitch);
        } else if super::nautilus::is_nautilus(mob.mob_type) {
            super::nautilus_ai::ridden_rotation(me, mob, yaw, pitch);
        } else if mob.mob_type == super::MobType::HappyGhast {
            // `HappyGhast.tickRidden`：0.08 插值车身朝向，头 / 身一起抄过去。
            // `HappyGhast.tickRidden`: lerp the yaw by 0.08 and copy it
            // into head and body rotations.
            super::happy_ghast::tick_ridden(me, mob, pitch, yaw);
        }
        me.delta = Vec3::default();
    } else if !mob.no_ai
        || mob.mob_type == super::MobType::ArmorStand
        || mob.mannequin.as_ref().is_some_and(|m| !m.immovable)
    {
        timing::span!(Travel);
        if mob.mob_type == super::MobType::ArmorStand {
            // `ArmorStand.travel`：标记或 `NoGravity` 时没有物理，直接返回；
            // 有物理时才走通用 travel 掉落。
            // `ArmorStand.travel`: return early for markers / `NoGravity`;
            // otherwise fall through the generic travel.
            if mob.armor_stand.has_physics(mob.no_gravity) {
                travel(me, mob, ctx, input);
            }
        } else if mob.mob_type == super::MobType::Allay {
            // `Allay.travel` 是 `travelFlying(input, getSpeed())`，没有重力。
            // `Allay.travel` is `travelFlying(input, getSpeed())` with no gravity.
            super::allay::travel(me, mob, ctx, input);
        } else if mob.mob_type == super::MobType::Phantom {
            super::phantom::travel(me, mob, ctx, input);
        } else if mob.mob_type == super::MobType::Shulker {
            // `Shulker.getDeltaMovement()` 恒为 0、`setDeltaMovement` 是空方法：
            // `travel` 里能留下来的只有一次 `move(SELF, ZERO)`。
            // `Shulker.getDeltaMovement()` is always zero and `setDeltaMovement` is empty,
            // so all `travel` leaves is one `move(SELF, ZERO)`.
            me.delta = Vec3::default();
            motion::move_living(me, mob, ctx, Vec3::default());
            me.delta = Vec3::default();
        } else if super::squid::is_squid(mob.mob_type) {
            // `Squid.travel`：只有 `move(SELF, deltaMovement)`。
            // `Squid.travel` is a bare `move(SELF, deltaMovement)`.
            let movement = me.delta;
            motion::move_living(me, mob, ctx, movement);
        } else if mob.mob_type == super::MobType::HappyGhast {
            // `HappyGhast.travel`：用 `FLYING_SPEED * 5/3` 走 `travelFlying`。
            // `HappyGhast.travel`: `travelFlying` with `FLYING_SPEED * 5/3`.
            let speed = super::happy_ghast::travel_speed(
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::FLYING_SPEED)
                    as f32,
            );
            super::happy_ghast::travel_flying(me, mob, ctx, input, speed);
        } else if mob.mob_type == super::MobType::Ghast {
            // `Ghast.travel`：`travelFlying(input, 0.02F)`，没有重力。
            // `Ghast.travel`: `travelFlying(input, 0.02F)` without gravity.
            super::ghast::travel(me, mob, ctx, input);
        } else {
            travel(me, mob, ctx, input);
        }
    }
    {
        timing::span!(BlockEffects);
        motion::apply_effects_from_blocks(me, mob, ctx);
    }
    // 冻结。
    let can_freeze = can_freeze(mob);
    if !mob.in_powder_snow || !can_freeze {
        mob.ticks_frozen = (mob.ticks_frozen - 2).max(0);
    }
    mob.attributes
        .remove_modifier(attribute::MOVEMENT_SPEED, POWDER_SNOW_SLOW);
    let legacy = me.on_pos(ctx.blocks(), 0.2);
    if !ctx.blocks().block_state(legacy).is_air() && mob.ticks_frozen > 0 {
        let percent = mob.ticks_frozen.min(140) as f32 / 140.0;
        let amount = -0.05_f32 * percent;
        if let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) {
            speed.modifiers.push(super::attributes::Modifier {
                id: POWDER_SNOW_SLOW.to_owned(),
                amount: f64::from(amount),
                operation: super::attributes::Operation::AddValue,
                permanent: false,
            });
        }
    }
    if me.tick_count % 40 == 0 && mob.ticks_frozen >= 140 && can_freeze {
        // `#freeze_hurts_extra_types`（炽足兽、烈焰人、岩浆怪）每次冻伤 5 点。
        // `#freeze_hurts_extra_types` (striders, blazes, magma cubes) take 5 per hit.
        let amount = if mob
            .mob_type
            .in_entity_tag("minecraft:freeze_hurts_extra_types")
        {
            5.0
        } else {
            1.0
        };
        hurt_server(
            me,
            mob,
            ctx,
            DamageSource::environment(DamageKind::Freeze),
            amount,
        );
    }
    {
        timing::span!(Push);
        push_entities(me, mob, ctx);
    }
    // `LivingEntity.aiStep` 尾部：`isSensitiveToWater && isInWaterOrRain` 每刻 1 点溺水伤害。
    // Tail of `LivingEntity.aiStep`: `isSensitiveToWater && isInWaterOrRain` deals
    // one drown damage per tick.
    if mob.mob_type == super::MobType::SnowGolem {
        let blocks = ctx.blocks();
        let feet = me.block_position();
        let eye_top = BlockPos::containing(Vec3::new(
            me.position.x,
            me.bounding_box().max_y,
            me.position.z,
        ));
        if me.in_water || blocks.is_raining_at(feet) || blocks.is_raining_at(eye_top) {
            hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::Drown),
                1.0,
            );
        }
    }
    // `LivingEntity.aiStep` 尾部：`isSensitiveToWater && isInWaterOrRain` 每刻 1 点溺水伤害。
    // Tail of `LivingEntity.aiStep`: `isSensitiveToWater && isInWaterOrRain` deals
    // one drown damage per tick.
    if mob.mob_type == super::MobType::SnowGolem {
        let blocks = ctx.blocks();
        let feet = me.block_position();
        let eye_top = BlockPos::containing(Vec3::new(
            me.position.x,
            me.bounding_box().max_y,
            me.position.z,
        ));
        if me.in_water || blocks.is_raining_at(feet) || blocks.is_raining_at(eye_top) {
            hurt_server(
                me,
                mob,
                ctx,
                DamageSource::environment(DamageKind::Drown),
                1.0,
            );
        }
    }
    // 末影人和烈焰人都是 `isSensitiveToWater`：同一条 `isInWaterOrRain` 溺水伤害。
    // Endermen and blazes are both `isSensitiveToWater`: the same `isInWaterOrRain` drown.
    if matches!(
        mob.mob_type,
        super::MobType::Enderman | super::MobType::Blaze
    ) {
        super::enderman::hurt_if_wet(me, mob, ctx);
    }
    // `Mob.aiStep` 在 `LivingEntity.aiStep` 之后跑 `BURN_IN_DAYLIGHT` → `burnUndead()`。
    // 官方用 `EntityTypeTags.BURN_IN_DAYLIGHT` + `isSunSensitive()`；尸壳不烧。
    if mob.mob_type.burns_in_daylight() && is_alive(me, mob) && sun_burn_tick(me, mob, ctx) {
        burn_undead(me, mob, ctx);
    }
    // `Mob.aiStep` 的 looting：熊猫空着手、脚下有能吃的东西时拿进主手。
    // `Mob.aiStep` looting: an empty-handed panda takes edible items at its feet.
    if mob.mob_type == super::MobType::Panda
        && mob.can_pick_up_loot
        && is_alive(me, mob)
        && !mob.dead
        && ctx.blocks().block_game_rules().mob_griefing
    {
        let mut found = None;
        ctx.for_each_other_in(me.bounding_box().inflate(1.0, 0.0, 1.0), &mut |other| {
            if found.is_some() || other.removed {
                return;
            }
            if let KindPublic::Item {
                stack,
                pickup_delay,
                ..
            } = &other.kind
                && !stack.is_empty()
                && super::panda::wants_pick_up(mob, stack, *pickup_delay)
            {
                found = Some((other.uid, stack.clone()));
            }
        });
        // 插件事件（Paper 的 `EntityPickupItemEvent`）：拒绝时这一刻不捡。
        // The plugin event: a refusal picks nothing up this tick.
        if let Some((item, taken)) = found.filter(|(item, taken)| {
            !crate::entity::hooks::rejects_pickup(me, mob.mob_type.entity_type(), *item, taken)
        }) {
            // 主手在这里就放上（精确驱动当场落地时熊猫的状态借在 tick 手里，落地那边
            // 改不到它）；落地时再对着物品当前的状态核一遍。
            // The main hand is filled here (when the precise driver commits at once the
            // panda's state is detached for this tick and the commit cannot reach it);
            // the commit checks it against the item's current state.
            super::panda::hold(mob, taken.clone());
            ctx.emit(crate::entity::ctx::Command::PickUpItem { item, taken }, me);
        }
    }
    // `Mob.aiStep` 的捡东西那一段：狐狸也一样。
    // The same `Mob.aiStep` pickup loop, for foxes.
    if fox {
        super::fox::pick_up_items(me, mob, ctx);
    }
    // `Mob.aiStep` 的捡东西那一段：村民（`InventoryCarrier.pickUpItem`）。
    // The same `Mob.aiStep` pickup loop, for villagers (`InventoryCarrier.pickUpItem`).
    if mob.mob_type == super::MobType::Villager
        && mob.can_pick_up_loot
        && is_alive(me, mob)
        && !mob.dead
        && ctx.blocks().block_game_rules().mob_griefing
    {
        let mut items = Vec::new();
        ctx.for_each_other_in(me.bounding_box().inflate(1.0, 0.0, 1.0), &mut |other| {
            if other.removed {
                return;
            }
            if let KindPublic::Item {
                stack,
                pickup_delay,
                ..
            } = &other.kind
                && !stack.is_empty()
                && *pickup_delay <= 0
                && mob.villager.wants_to_pick_up(stack)
            {
                items.push((other.uid, stack.clone()));
            }
        });
        // 背包在这里就加（精确驱动当场落地，和官方逐刻一致）；命令带上拿了多少，落地时
        // 对着物品当前的数量核一遍。并行驱动里两只生物看的是同一份快照，后落地的那只
        // 拿不到的部分会从背包里退回去，同一堆东西不会各拿一份。
        // The inventory grows here (the precise driver commits at once, tick for tick
        // like vanilla); the command carries how much was taken and the commit checks
        // it against the item's current count. In the parallel driver two mobs see one
        // snapshot, and whatever the later one cannot have is taken back out of its
        // inventory, so one stack is never handed out twice.
        for (item, stack) in items {
            if mob.villager.wants_to_pick_up(&stack)
                && !crate::entity::hooks::rejects_pickup(
                    me,
                    mob.mob_type.entity_type(),
                    item,
                    &stack,
                )
            {
                let mut taken = stack.clone();
                let leftover = mob.villager.inventory.add_item(stack);
                taken.count -= leftover.count;
                ctx.emit(
                    crate::entity::ctx::Command::VillagerPickUpItem {
                        item,
                        taken,
                        kind: mob.mob_type,
                    },
                    me,
                );
            }
        }
    }
    // `Mob.aiStep` 的捡东西那一段：猪灵（`PiglinAi.pickUpItem`）和蛮兵（只捡金斧）。
    // 每捡一件，猪灵自己的状态当场就变（副手、背包、记忆），下一件再重新判断。
    // The same `Mob.aiStep` pickup loop for piglins (`PiglinAi.pickUpItem`) and brutes
    // (golden axes only). Each pickup changes the piglin at once (off hand, inventory,
    // memories), so the next item is judged again.
    if super::piglin::is_piglin(mob.mob_type)
        && mob.can_pick_up_loot
        && is_alive(me, mob)
        && !mob.dead
        && ctx.blocks().block_game_rules().mob_griefing
    {
        let griefing = true;
        let mut items = Vec::new();
        ctx.for_each_other_in(me.bounding_box().inflate(1.0, 0.0, 1.0), &mut |other| {
            if other.removed {
                return;
            }
            if let KindPublic::Item {
                stack,
                pickup_delay,
                ..
            } = &other.kind
                && !stack.is_empty()
                && *pickup_delay <= 0
            {
                items.push((other.uid, stack.clone()));
            }
        });
        for (item, stack) in items {
            if !super::piglin_ai::wants_to_pick_up(mob, None, &stack, griefing)
                || crate::entity::hooks::rejects_pickup(
                    me,
                    mob.mob_type.entity_type(),
                    item,
                    &stack,
                )
            {
                continue;
            }
            let count = super::piglin_ai::pick_up_item(me, mob, ctx, &stack);
            if count > 0 {
                let mut taken = stack.clone();
                taken.count = count;
                ctx.emit(
                    crate::entity::ctx::Command::VillagerPickUpItem {
                        item,
                        taken,
                        kind: mob.mob_type,
                    },
                    me,
                );
            }
        }
    }
    // `Mob.aiStep` 的通用捡东西：僵尸、骷髅这类按 `wantsToPickUp` / `equipItemIfPossible`。
    // The generic `Mob.aiStep` pickup: zombies, skeletons and the like.
    if super::pickup::checks_ground(mob)
        && is_alive(me, mob)
        && !mob.dead
        && ctx.blocks().block_game_rules().mob_griefing
    {
        super::pickup::pick_up_items(me, mob, ctx);
    }
    // `Mob.aiStep` 的捡东西那一段：悦灵（`InventoryCarrier.pickUpItem`）。
    // `Allay.canPickUpLoot()` 还要求手里有模板物品、不在捡物冷却里。
    if mob.mob_type == super::MobType::Allay
        && super::allay::can_pick_up_loot(mob)
        && is_alive(me, mob)
        && !mob.dead
        && ctx.blocks().block_game_rules().mob_griefing
    {
        let rules = ctx.blocks().block_game_rules();
        let mut items = Vec::new();
        ctx.for_each_other_in(me.bounding_box().inflate(1.0, 1.0, 1.0), &mut |other| {
            if other.removed {
                return;
            }
            if let KindPublic::Item {
                stack,
                pickup_delay,
                ..
            } = &other.kind
                && !stack.is_empty()
                && *pickup_delay <= 0
                && super::allay::wants_to_pick_up(mob, stack, &rules)
            {
                items.push((other.uid, stack.clone()));
            }
        });
        // 同上：这里加进背包，落地时核对。
        // As above: added here, checked at commit time.
        for (item, stack) in items {
            if super::allay::wants_to_pick_up(mob, &stack, &rules)
                && !crate::entity::hooks::rejects_pickup(
                    me,
                    mob.mob_type.entity_type(),
                    item,
                    &stack,
                )
            {
                let mut taken = stack.clone();
                let leftover = mob.allay.add_item(stack);
                taken.count -= leftover.count;
                ctx.emit(
                    crate::entity::ctx::Command::VillagerPickUpItem {
                        item,
                        taken,
                        kind: mob.mob_type,
                    },
                    me,
                );
            }
        }
    }
    // `AgeableMob.aiStep`：僵尸和鱼都不在这一层，年龄/求爱都不动。
    // 喂过的幼崽每 4 刻冒一颗绿色星星（`sendParticles(HAPPY_VILLAGER, ...)`）。
    // `AgeableMob.aiStep`: a fed baby shows a `HAPPY_VILLAGER` particle every 4 ticks.
    if mob.mob_type.is_ageable() && mob.forced_age_timer > 0 {
        if mob.forced_age_timer % 4 == 0 {
            let x = random_x(me);
            let scale = me.random.next_double();
            let y = me.y_at(scale) + 0.5;
            let z = random_z(me);
            single_particle(mob, particle_type::HAPPY_VILLAGER, Vec3::new(x, y, z));
        }
        mob.forced_age_timer -= 1;
    }
    if mob.mob_type.is_ageable() && is_alive(me, mob) {
        let was_baby = mob.is_baby();
        if mob.can_age_up() {
            set_age(me, mob, mob.age + 1);
        } else if mob.age > 0 {
            set_age(me, mob, mob.age - 1);
        }
        // `SulfurCube.ageBoundaryReached`：长成成年时 `setSize(2, true)`。
        // `SulfurCube.ageBoundaryReached`: growing up runs `setSize(2, true)`.
        if was_baby && !mob.is_baby() && mob.mob_type == super::MobType::SulfurCube {
            super::sulfur_cube::grow_up(me, mob, Some(&mut *ctx));
        }
        // `Turtle.ageBoundaryReached`：长大成人时按 `turtle_grow` 表掉鳞甲。
        // `Turtle.ageBoundaryReached`: a turtle that grows up drops from `turtle_grow`.
        if was_baby
            && !mob.is_baby()
            && super::turtle::is_turtle(mob.mob_type)
            && ctx.blocks().block_game_rules().mob_drops
        {
            let request = super::EntityLootRequest::new(super::turtle::grow_loot(), me, mob, None);
            ctx.emit(crate::entity::ctx::Command::DropEntityLoot(request), me);
        }
        // `Villager.ageBoundaryReached`：幼年长大时重建大脑并切换到成年日程。
        // `Villager.ageBoundaryReached`: rebuilds the brain and switches to the adult schedule.
        if was_baby != mob.is_baby() && mob.mob_type == super::MobType::Villager {
            super::villager_ai::refresh_brain(me, mob, ctx);
        }
        // `HappyGhast.ageBoundaryReached`：换成幼年 / 成年那套控制器、寻路器和目标表。
        // `HappyGhast.ageBoundaryReached`: swap the baby / adult controls,
        // navigation and goal table.
        if was_baby != mob.is_baby() && mob.mob_type == super::MobType::HappyGhast {
            super::happy_ghast::age_boundary_reached(mob);
        }
    }
    if super::turtle::is_turtle(mob.mob_type) {
        super::turtle::ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Tadpole {
        super::tadpole::ai_step(me, mob, ctx);
    }
    // `AgeableMob.makeAgeLockedParticle`（蝌蚪也调它）：金蒲公英用过后的 40 刻里每 2 刻一颗，
    // 锁住和解开各是一种，锁住的那种高 0.2 格。
    // `AgeableMob.makeAgeLockedParticle`, which tadpoles call too: one particle every 2 ticks
    // for 40 ticks after a golden dandelion, a different kind for locking (0.2 higher) and
    // unlocking.
    if mob.age_lock_particle_timer > 0 {
        if mob.age_lock_particle_timer % 2 == 0 {
            let (particle, lift) = if mob.age_locked {
                (particle_type::PAUSE_MOB_GROWTH, 0.2_f32)
            } else {
                (particle_type::RESET_MOB_GROWTH, 0.0)
            };
            let x = random_x(me);
            let scale = (2.0 * me.random.next_double() - 1.0) * 0.2;
            let y = me.y_at(scale) + f64::from(me.dimensions.1) + f64::from(lift);
            let z = random_z(me);
            single_particle(mob, particle, Vec3::new(x, y, z));
        }
        mob.age_lock_particle_timer -= 1;
    }
    // `Animal.aiStep`：心形粒子在服务端不显示，但参数照算。
    if mob.age != 0 {
        mob.in_love = 0;
    }
    if mob.in_love > 0 {
        mob.in_love -= 1;
        if mob.in_love % 10 == 0 {
            for _ in 0..3 {
                me.random.next_gaussian();
            }
            for _ in 0..3 {
                me.random.next_double();
            }
        }
    }
    if mob.mob_type == super::MobType::Rabbit {
        super::rabbit::ai_step(mob);
    }
    if fox {
        super::fox::ai_step_after(me, mob);
    }
    if mob.mob_type == super::MobType::Wolf {
        super::wolf::ai_step_after(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Chicken {
        super::chicken::ai_step(me, mob, ctx);
    }
    if super::squid::is_squid(mob.mob_type) {
        super::squid::ai_step(me, mob);
    }
    // `Pufferfish.aiStep` 的尾部：膨胀时蜇附近的生物。
    // The tail of `Pufferfish.aiStep`: sting nearby mobs while puffed up.
    super::fish::puffer_touch(me, mob, ctx);
}

/// `Entity.getRandomX(1.0)`。
fn random_x(me: &mut Entity) -> f64 {
    me.position.x + f64::from(me.dimensions.0) * (2.0 * me.random.next_double() - 1.0)
}

/// `Entity.getRandomZ(1.0)`。
fn random_z(me: &mut Entity) -> f64 {
    me.position.z + f64::from(me.dimensions.0) * (2.0 * me.random.next_double() - 1.0)
}

/// `ServerLevel.sendParticles(particle, x, y, z, 1, 0.0, 0.0, 0.0, 0.0)`。
fn single_particle(mob: &mut Mob, particle: i32, position: Vec3) {
    mob.events.push(MobEvent::Particles {
        particle,
        item: None,
        position,
        offset: Vec3::default(),
        speed: 0.0,
        count: 1,
    });
}

/// `LivingEntity.canFreeze()`：盔甲槽里有 `#freeze_immune_wearables` 就不会冻，否则看类型
/// （[`super::MobType::can_freeze`]）。生物没有旁观模式。
///
/// `LivingEntity.canFreeze()`: any `#freeze_immune_wearables` armour piece prevents freezing;
/// otherwise the type decides ([`super::MobType::can_freeze`]). Mobs are never spectators.
pub(crate) fn can_freeze(mob: &Mob) -> bool {
    use mc_bamboo_data::tags::item_tags::FREEZE_IMMUNE_WEARABLES;
    use mc_bamboo_protocol::packet::play::EquipmentSlot::{Body, Chest, Feet, Head, Legs};
    if mob.mob_type == super::MobType::SulfurCube && super::sulfur_cube::has_body_item(mob) {
        return false;
    }
    // `EquipmentSlotGroup.ARMOR`：四件人形盔甲加身体槽。
    // `EquipmentSlotGroup.ARMOR`: the four humanoid armour slots plus the body slot.
    let immune = [Feet, Legs, Chest, Head, Body].into_iter().any(|slot| {
        let stack = mob.equipment.get(slot);
        !stack.is_empty() && crate::state::item_is_tagged(stack.item, FREEZE_IMMUNE_WEARABLES)
    });
    !immune && mob.mob_type.can_freeze()
}

/// `LivingEntity.SPEED_MODIFIER_POWDER_SNOW_ID`。
const POWDER_SNOW_SLOW: &str = "minecraft:powder_snow";

/// `AgeableMob.setAge`：跨过 0 时换尺寸。
pub fn set_age(me: &mut Entity, mob: &mut Mob, age: i32) {
    let old = mob.age;
    mob.age = age;
    if (old < 0) != (age < 0) {
        let old_width = me.dimensions.0;
        let old_height = me.dimensions.1;
        // `AbstractCubeMob.getDefaultDimensions` 只按大小缩放，不看年龄：换幼年标记时尺寸不变，
        // 硫磺方块怪长大换尺寸走 `ageBoundaryReached` 里的 `setSize`。
        // `AbstractCubeMob.getDefaultDimensions` scales by the size alone, not the age: the
        // baby flag leaves the box alone, and a growing sulfur cube resizes through the
        // `setSize` of `ageBoundaryReached`.
        let (width, height, eye) = if mob.mob_type.is_cube_mob() {
            (old_width, old_height, mob.eye_height)
        } else {
            mob.mob_type.dimensions(age < 0)
        };
        me.dimensions = (width, height);
        mob.eye_height = eye;
        // `Entity.refreshDimensions` 只在「服务端、非首刻、非 noPhysics、尺寸变大且
        // 不超过 4、不是玩家」时调 `fudgePositionAfterSizeChange`。读档时 `setAge`
        // 从成年变幼年（变小）且 `firstTick` 为真，不该挪位置；只有游戏里长大（变大）
        // 才对脚底。
        // `Entity.refreshDimensions` calls `fudgePositionAfterSizeChange` only when
        // server-side, not the first tick, not no-physics, growing (and at most
        // 4 wide/tall), and not a player. Loading shrinks adult -> baby on the
        // first tick, so it must not move; only in-game growth re-aligns the feet.
        if mob.mob_type == super::MobType::HappyGhast
            && !me.first_tick
            && (width > old_width || height > old_height)
        {
            me.position.y += f64::from(old_height) / 2.0 - f64::from(height) / 2.0;
        }
        if mob.mob_type == super::MobType::Hoglin {
            // `Hoglin.ageBoundaryReached`：换攻击力（经验按年龄现算）。
            // `Hoglin.ageBoundaryReached`: swap the attack damage (experience is derived
            // from the age).
            super::hoglin::age_boundary_reached(mob);
        }
        if mob.mob_type == super::MobType::Goat {
            // 山羊的尺寸还看姿势；`ageBoundaryReached` 换攻击力。
            // Goat size also depends on the pose; `ageBoundaryReached` swaps the attack damage.
            let (width, height, eye) = super::goat::pose_dimensions(age < 0, mob.goat.long_jumping);
            me.dimensions = (width, height);
            mob.eye_height = eye;
            super::goat::age_boundary_reached(mob);
        }
    }
}

/// `Animal.spawnChildFromBreeding` 的父亲一侧：年龄设成 6000、清掉求爱、发爱心，
/// 伴侣、幼崽和经验球交给命令落地。
///
/// The father's side of `Animal.spawnChildFromBreeding`: age 6000, love reset, hearts;
/// the partner, offspring and orb are applied by a command.
pub(crate) fn breed_with(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    partner: crate::entity::EntityUid,
) {
    mob.in_love = 0;
    set_age(me, mob, 6000);
    if super::turtle::is_turtle(mob.mob_type) {
        // `TurtleBreedGoal.breed`：`setHasEgg(true)` 改的是自己，在 tick 里做（精确驱动
        // 当场落地时自己的状态借在这里，落地那边改不到）；不走 `spawnChildFromBreeding`，
        // 没有爱心事件。
        // `TurtleBreedGoal.breed`: `setHasEgg(true)` is on this turtle, so it happens in
        // the tick (when the precise driver commits at once this state is detached and
        // the commit cannot reach it); it skips `spawnChildFromBreeding`, so no hearts.
        mob.turtle.has_egg = true;
    } else {
        mob.events.push(MobEvent::Hearts);
    }
    let sniffer_orb = (mob.mob_type == super::MobType::Sniffer)
        .then(|| super::sniffer::breed_in_tick(me, mob, ctx))
        .flatten();
    ctx.emit(
        Command::BreedAnimals {
            partner,
            position: me.position,
            parent: Box::new(BreedFather {
                kind: mob.mob_type,
                variant: mob.variant,
                wool: if mob.mob_type == super::MobType::Mooshroom {
                    u8::from(mob.mooshroom.brown)
                } else {
                    mob.wool
                },
                genes: (mob.mob_type == super::MobType::Panda).then(|| {
                    (
                        mob.panda.main_gene.id() as u8,
                        mob.panda.hidden_gene.id() as u8,
                    )
                }),
                rabbit: mob.rabbit.variant,
                fox: mob.fox.variant,
                love: mob.love_cause,
                wolf: mob.wolf,
                tame: mob.tame,
                cat: mob.cat,
                screaming: mob.goat.screaming,
                axolotl: mob.axolotl.variant,
                equine: super::equine::Inheritance::of(mob),
                sniffer_orb,
            }),
        },
        me,
    );
}

/// `Mob.serverAiStep`。
fn server_ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, plan: ThrottlePlan) {
    mob.no_action_time += 1;
    mob.seen.clear();
    let directed =
        mob.plugin_control.is_some() && super::plugin_control::advance(me, mob, ctx.blocks());
    if plan.decisions_run && !directed {
        timing::span!(Goals);
        // 官方 `Mob.serverAiStep`：两个选择器共用同一个隔刻判断，先 target 后 goal。
        // `tickCount` 是实体自己的 tick 数；`id` 用网络实体 ID。
        let mut goals = std::mem::take(&mut mob.goals);
        if mob.mob_type.is_skeleton() {
            goals.reassess_skeleton_weapon(me, mob, ctx);
        }
        let mut targets = std::mem::take(&mut mob.target_goals);
        let phase = me.tick_count.wrapping_add(me.id);
        let fox = mob.mob_type == super::MobType::Fox;
        if phase % 2 != 0 && me.tick_count > 1 {
            {
                timing::span!(Targeting);
                targets.tick_running(false, me, mob, ctx);
                if fox {
                    super::fox::after_target_change(mob);
                }
            }
            goals.tick_running(false, me, mob, ctx);
        } else {
            {
                timing::span!(Targeting);
                targets.tick(me, mob, ctx);
                // `Fox.setTarget(null)` 当场结束保护，后面的目标就看得到。
                // `Fox.setTarget(null)` ends the defence at once for the goals after it.
                if fox {
                    super::fox::after_target_change(mob);
                }
            }
            goals.tick(me, mob, ctx);
        }
        if fox {
            super::fox::after_target_change(mob);
        }
        mob.target_goals = targets;
        mob.goals = goals;
        // `BreedGoal.breed` 就在这一刻发生：父亲的年龄先设成 6000，
        // 后面 `aiStep` 会照官方再减一；伴侣和幼崽交给命令落地。
        if let Some(partner) = mob.pending_breed.take() {
            breed_with(me, mob, ctx, partner);
        }
    }
    // `Mob.serverAiStep` 用字段 `this.navigation.tick()`，不是 getter。借载具导航时
    // 共享导航归载具自己的 serverAiStep tick，这里只 tick 骑手自己那份（通常闲置），
    // 换回载具导航后再让大脑与控制段继续看载具导航。
    //
    // Vanilla `Mob.serverAiStep` ticks the `this.navigation` field, not the getter.
    // The shared navigation is ticked by the vehicle's own step; here the rider
    // only ticks its own idle navigation, then restores the vehicle's for brains.
    timing::span!(Navigation);
    let own_navigation = mob.swap_to_own_navigation();
    let nav = if own_navigation {
        nav_mob_own(me, mob, ctx.blocks())
    } else {
        nav_mob(me, mob, ctx.blocks())
    };
    // `Bee$1.tick`：授粉期间跳过飞行导航 tick。
    // `Bee$1.tick`: skip flying navigation tick while pollinating.
    let skip_nav = mob.mob_type == super::MobType::Bee && mob.bee.pollinating;
    if !directed
        && !skip_nav
        && let Some((wanted, speed)) = mob
            .navigation
            .tick(ctx.blocks(), nav.with_random(&mut me.random))
    {
        // 官方 `this.mob.getMoveControl()`：借导航时 getter 转到载具，而此时
        // `mob.mover` 仍是载具那份（控制段才临时换回自己的）。
        // Vanilla `this.mob.getMoveControl()`: while borrowing the getter resolves to
        // the vehicle, and `mob.mover` is still the vehicle's here.
        if mob.mob_type == super::MobType::Rabbit {
            super::rabbit::set_wanted(me, mob, wanted, speed);
        } else {
            mob.mover
                .set_wanted_position(wanted.x, wanted.y, wanted.z, speed);
        }
    }
    mob.restore_borrowed_navigation();
    // 官方顺序：`navigation.tick` 之后才是 `customServerAiStep`，跑大脑的生物在这里跑大脑。
    // 大脑和目标同属「决策」，降频时一起跳过；导航沿已有路径仍每刻照跑。
    // Vanilla order: `customServerAiStep`, where brain mobs run their brain, comes after
    // `navigation.tick`. Brains are decisions and skip with the goals when throttled.
    if plan.decisions_run && !directed {
        tick_brains(me, mob, ctx, plan.decision_gap);
    }
    // `AbstractPiglin.customServerAiStep` 的转化计时：大脑之后，每刻都走（不是决策）。
    // The `AbstractPiglin.customServerAiStep` conversion timer: after the brain, every
    // tick (it is not a decision).
    if super::piglin::is_piglin(mob.mob_type) && !me.removed {
        super::piglin::tick_conversion(me, mob, ctx);
    }
    // `WitherBoss.customServerAiStep`：无敌期 / 爆炸 / 破坏方块 / 回血 / Boss 血条，
    // 每刻都跑，不随目标降频跳过。
    //
    // `WitherBoss.customServerAiStep`: invulnerability / explosion / block destruction /
    // healing / boss bar, every tick (not gated by decision throttling).
    if mob.mob_type == super::MobType::Wither {
        super::wither::custom_server_ai_step(me, mob, ctx);
    }
    // `Blaze.customServerAiStep`：悬浮高度差和往上提，每刻都跑。
    // `Blaze.customServerAiStep`: the hover offset and the lift, every tick.
    if mob.mob_type == super::MobType::Blaze {
        super::blaze::custom_server_ai_step(me, mob, ctx);
    }
    // `Hoglin.customServerAiStep` 的僵尸化计数每刻都跑；它没有调父类，所以也没有
    // `Animal.customServerAiStep` 那一句。
    // The zombification count of `Hoglin.customServerAiStep` runs every tick; it does not
    // call its superclass, so `Animal.customServerAiStep` is skipped too.
    if mob.mob_type == super::MobType::Hoglin {
        super::hoglin_ai::tick_conversion(me, mob, ctx);
    } else if mob.age != 0 {
        // `Animal.customServerAiStep`。
        mob.in_love = 0;
    }
    // 官方 `moveControl.tick` / `lookControl.tick` / `jumpControl.tick` 用字段：借导航时
    // 临时换回骑手自己的移动控制（视线 / 跳跃控制本来就不转给载具）。
    // Vanilla ticks the `this.moveControl` field; while borrowing, temporarily swap the
    // rider's own move control back in (look / jump controls never delegate).
    mob.swap_to_own_mover();
    tick_controls(me, mob, ctx);
    mob.restore_borrowed_mover();
}

/// `Mob.serverAiStep` 的 `moveControl.tick` / `lookControl.tick` / `jumpControl.tick`。
/// 单独成函数是为了让兔子的提前 `return` 只退出这一段，不影响借导航的换回。
///
/// The control ticks of `Mob.serverAiStep`, split out so the rabbit's early
/// `return` does not skip restoring a borrowed move control.
fn tick_controls(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.mob_type == super::MobType::Rabbit {
        super::rabbit::custom_server_ai_step(me, mob, ctx);
        super::rabbit::before_move_control(me, mob);
        move_control_tick(me, mob, ctx.blocks());
        look_control_tick(me, mob);
        super::rabbit::tick_jump_control(me, mob);
        return;
    }
    if mob.mob_type == super::MobType::Fox {
        // `FoxMoveControl.tick` 只在 `canMove` 时跑；`FoxLookControl.tick` 睡着时整个跳过。
        // `FoxMoveControl` runs only when the fox can move; its look control skips sleep.
        if mob.fox.can_move() {
            move_control_tick(me, mob, ctx.blocks());
        }
        if !mob.fox.is_sleeping() {
            look_control_tick(me, mob);
        }
    } else if mob.mob_type.is_slime_like() {
        super::slime::move_control_tick(me, mob);
        look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::SulfurCube {
        super::sulfur_cube::move_control_tick(me, mob);
        super::sulfur_cube::look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Phantom {
        // `PhantomLookControl.tick` 是空的。
        // `PhantomLookControl.tick` is empty.
        super::phantom::move_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Tadpole {
        move_control_tick(me, mob, ctx.blocks());
        super::tadpole::look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Frog {
        // `Frog.FrogLookControl.resetXRotOnTick`：舌头有目标时不把俯仰归零。
        // `Frog.FrogLookControl.resetXRotOnTick`: the pitch is kept while the tongue has
        // a target.
        let keep_x_rot = super::frog::has_tongue_target(mob, ctx);
        super::frog::move_control_tick(me, mob);
        look_control_tick_with(me, mob, !keep_x_rot);
    } else if mob.mob_type == super::MobType::Drowned {
        let target = super::goals::current_combat_target(me, mob, ctx);
        let target_in_water = super::goals::current_target_in_water(me, mob, ctx);
        super::drowned::move_control_tick(me, mob, ctx.blocks(), target, target_in_water);
        look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Axolotl {
        // `Axolotl.customServerAiStep` 尾部先把 `PLAY_DEAD_TICKS` 记忆映射成元数据，
        // 同一刻接着跑的 `AxolotlMoveControl` / `AxolotlLookControl` 装死时两支都停。
        // The tail of `Axolotl.customServerAiStep` maps the `PLAY_DEAD_TICKS` memory to the
        // metadata first; the `AxolotlMoveControl` / `AxolotlLookControl` ticks that follow
        // in the same tick both stop while playing dead.
        super::axolotl::sync_playing_dead(mob);
        super::axolotl::move_control_tick(me, mob);
        super::axolotl::look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Vex {
        // `Vex` 用 `VexMoveControl`：穿墙飞行、无重力的移动控制。
        // `Vex` uses `VexMoveControl`: the wall-phasing, gravity-free move control.
        super::vex::move_control_tick(me, mob, ctx);
        look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::Dolphin {
        // 海豚的 `SmoothSwimmingMoveControl(85, 10, 0.02F, 0.1F, true)` 与
        // `SmoothSwimmingLookControl(this, 10)`。
        // The dolphin's `SmoothSwimmingMoveControl(85, 10, 0.02F, 0.1F, true)` and
        // `SmoothSwimmingLookControl(this, 10)`.
        super::smooth_swim::move_tick(me, mob, &super::smooth_swim::FROG);
        super::smooth_swim::look_tick(me, mob, 10.0);
    } else if super::nautilus::is_nautilus(mob.mob_type) {
        // `AbstractNautilus` 的 `SmoothSwimmingMoveControl` / `SmoothSwimmingLookControl`。
        // The `AbstractNautilus` smooth-swimming move and look controls.
        super::smooth_swim::move_tick(me, mob, &super::nautilus::MOVE_PARAMS);
        super::smooth_swim::look_tick(me, mob, 10.0);
    } else if mob.mob_type == super::MobType::Bee {
        // `Bee`: `FlyingMoveControl(this, 20, true)` + `BeeLookControl`（生气时跳过，授粉时不重置俯仰）。
        // `Bee`: `FlyingMoveControl(this, 20, true)` + `BeeLookControl` (skipped while angry;
        // keeps pitch while pollinating).
        move_control_tick(me, mob, ctx.blocks());
        if !mob.anger.is_angry(ctx.blocks().game_time()) {
            look_control_tick_with(me, mob, !mob.bee.pollinating);
        }
    } else if mob.mob_type == super::MobType::Ghast {
        // `GhastMoveControl(this, false, () -> false)` 和缺省的 `LookControl`。
        // `GhastMoveControl(this, false, () -> false)` and the default `LookControl`.
        super::ghast::move_control_tick(me, mob, ctx.blocks());
        look_control_tick(me, mob);
    } else if mob.mob_type == super::MobType::HappyGhast {
        move_control_tick(me, mob, ctx.blocks());
        if mob.is_baby() {
            look_control_tick(me, mob);
        } else {
            // `HappyGhastLookControl`：折角 / 直接写朝向 / 对着速度，不跑默认那支。
            // `HappyGhastLookControl`: fold, direct or velocity facing.
            super::happy_ghast::look_control_tick(me, mob);
        }
    } else {
        if mob.mob_type.is_camel() {
            // `CamelMoveControl.tick` 在 `super.tick()` 之前。
            // `CamelMoveControl.tick` runs before `super.tick()`.
            let time = ctx.blocks().game_time();
            super::camel::before_move_control(me, mob, ctx, time);
        }
        move_control_tick(me, mob, ctx.blocks());
        if !mob.mob_type.is_camel() || !super::goals::has_controlling_passenger(me, mob, ctx) {
            look_control_tick(me, mob);
        }
    }
    // `JumpControl.tick`。
    mob.jumping = mob.jump.jump;
    mob.jump.jump = false;
}

/// 大脑（含传感器）和 `customServerAiStep` 里那一支专属决策。照官方在 `navigation.tick`
/// 之后调用；降频时和目标一起跳过，导航沿已有路径、移动 / 视线 / 跳跃控制仍每刻照跑。
fn tick_brains(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, decision_gap: i64) {
    if super::piglin::is_piglin(mob.mob_type) {
        // `Piglin.customServerAiStep` / `PiglinBrute.customServerAiStep`：大脑和活动。
        super::piglin_ai::custom_server_ai_step(me, mob, ctx, decision_gap);
    }
    if mob.mob_type == super::MobType::Armadillo {
        super::armadillo::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Goat {
        super::goat::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Frog {
        super::frog::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Tadpole {
        super::tadpole::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type.is_camel() {
        super::camel::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Axolotl {
        super::axolotl::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Enderman {
        super::enderman::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Bat {
        super::bat::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Bee {
        super::bee::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::ZombifiedPiglin {
        super::zombified_piglin::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Ocelot {
        super::ocelot::custom_server_ai_step(mob);
    }
    if mob.mob_type == super::MobType::Cat {
        super::cat::custom_server_ai_step(mob);
    }
    if mob.mob_type == super::MobType::Villager {
        super::villager_ai::custom_server_ai_step(me, mob, ctx, decision_gap);
    }
    if super::nautilus::is_nautilus(mob.mob_type) {
        super::nautilus_ai::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::CopperGolem {
        super::copper_golem::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Creaking {
        super::creaking_ai::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Sniffer {
        super::sniffer::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Breeze {
        super::breeze::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::ElderGuardian {
        // `ElderGuardian.customServerAiStep`：范围挖掘疲劳和家。
        // `ElderGuardian.customServerAiStep`: area mining fatigue and home.
        super::guardian::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::HappyGhast {
        // `HappyGhast.customServerAiStep`：幼年跑大脑，两种年龄都检查家的半径。
        // `HappyGhast.customServerAiStep`: babies tick the brain, both ages check home.
        super::happy_ghast::custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Warden {
        // `Warden.customServerAiStep`：大脑、振动、愤怒衰减、活动重选。
        // `Warden.customServerAiStep`: brain, vibration, anger decay, activity switch.
        super::warden_ai::custom_server_ai_step(me, mob, ctx, decision_gap);
    }
    if matches!(
        mob.mob_type,
        super::MobType::Evoker | super::MobType::Illusioner
    ) {
        // `SpellcasterIllager.customServerAiStep`：施法计时递减。
        // `SpellcasterIllager.customServerAiStep`: count the casting timer down.
        super::spellcaster::server_ai_step(mob);
    }
    if mob.mob_type == super::MobType::Allay {
        // `Allay.customServerAiStep`：振动到达、大脑、活动重选。
        super::allay::custom_server_ai_step(me, mob, ctx, decision_gap);
    }
    if mob.mob_type == super::MobType::Hoglin {
        super::hoglin_ai::hoglin_custom_server_ai_step(me, mob, ctx);
    }
    if mob.mob_type == super::MobType::Zoglin {
        super::hoglin_ai::zoglin_custom_server_ai_step(me, mob, ctx);
    }
}

/// `Mob.getHeadRotSpeed()`：青蛙 35，旋风人 25，其余 10。
///
/// `Mob.getHeadRotSpeed()`: 35 for frogs, 25 for breezes, otherwise 10.
pub(crate) fn head_rot_speed(mob: &Mob) -> f32 {
    if mob.mob_type == super::MobType::Frog {
        35.0
    } else if mob.mob_type == super::MobType::Breeze {
        25.0
    } else {
        control::HEAD_ROT_SPEED as f32
    }
}

/// `Mob.setSpeed`：同时设 `zza`。
pub(crate) fn set_speed(mob: &mut Mob, speed: f32) {
    mob.speed = speed;
    mob.zza = speed;
}

/// `MoveControl.tick`（牛不横移，`STRAFE` 走不到）。
pub(crate) fn move_control_tick(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) {
    // `CreakingMoveControl.tick`：冻结时整个跳过 `MoveControl.tick`。
    // `CreakingMoveControl.tick`: skip `MoveControl.tick` entirely while frozen.
    if mob.mob_type == super::MobType::Creaking && !mob.creaking.can_move {
        return;
    }
    // `Panda.PandaMoveControl.tick`：做不了动作时不响应移动控制。
    // `Panda.PandaMoveControl.tick`: no move control while an action is playing.
    if mob.mob_type == super::MobType::Panda && !mob.panda_can_perform_action(view.is_thundering())
    {
        return;
    }
    if super::guardian::is_guardian(mob.mob_type) {
        // `Guardian` 用 `GuardianMoveControl`。
        // Guardians use `GuardianMoveControl`.
        super::guardian::move_control_tick(me, mob);
        return;
    }
    if super::fish::is_fish(mob.mob_type) {
        super::fish::move_control_tick(me, mob);
        return;
    }
    if matches!(
        mob.mob_type,
        super::MobType::Parrot | super::MobType::Wither
    ) {
        // 两者都用 FlyingMoveControl(10, false)，没有移动指令时恢复重力。
        // Both use FlyingMoveControl(10, false) and restore gravity while idle.
        super::parrot::move_control_tick(me, mob);
        return;
    }
    if mob.mob_type == super::MobType::Allay {
        // `Allay` 构造函数：`FlyingMoveControl(this, 20, true)`。
        super::parrot::flying_move_control_tick(me, mob, 20.0, true);
        return;
    }
    if mob.mob_type == super::MobType::Bee {
        // `Bee` 用 `FlyingMoveControl(this, 20, true)`：最大俯仰步长 20°，空闲时原地悬停不恢复重力。
        // `Bee` uses `FlyingMoveControl(this, 20, true)`: max turn 20°, hovers in place.
        super::parrot::flying_move_control_tick(me, mob, 20.0, true);
        return;
    }
    if mob.mob_type == super::MobType::HappyGhast {
        // `HappyGhast.babyGhastSetup` 用 `FlyingMoveControl(this, 180, true)`；
        // 成年 `adultGhastSetup` 换成 `GhastMoveControl(this, true, stillTimeout)`。
        // Babies use `FlyingMoveControl(this, 180, true)`; adults use the ghast control.
        if mob.is_baby() {
            super::parrot::flying_move_control_tick(me, mob, 180.0, true);
        } else {
            super::happy_ghast::ghast_move_control_tick(me, mob, view);
        }
        return;
    }
    if super::turtle::is_turtle(mob.mob_type) {
        super::turtle::move_control_tick(me, mob);
        return;
    }
    match mob.mover.operation {
        Operation::MoveTo => {
            mob.mover.operation = Operation::Wait;
            let dx = mob.mover.wanted_x - me.position.x;
            let dz = mob.mover.wanted_z - me.position.z;
            let dy = mob.mover.wanted_y - me.position.y;
            let distance = dx * dx + dy * dy + dz * dz;
            if distance < 2.500_000_277_905_201e-7 {
                mob.zza = 0.0;
                return;
            }
            let yaw = (mth::atan2(dz, dx) * 57.295_776_367_187_5) as f32 - 90.0;
            me.y_rot = move_rotlerp(me.y_rot, yaw, 90.0);
            let speed =
                (mob.mover.speed_modifier * mob.attributes.value(attribute::MOVEMENT_SPEED)) as f32;
            set_speed(mob, speed);
            let pos = me.block_position();
            let state = view.block_state(pos);
            let piston = state
                .is(mc_bamboo_data::blocks::MOVING_PISTON)
                .then(|| view.moving_piston_shape(pos))
                .flatten();
            let boxes = shape::block_collision_boxes(
                state,
                pos,
                CollisionContext::Empty,
                piston.as_deref(),
                view.shulker_box_shape(pos),
            );
            let width = mth::java_max_f32(1.0, me.dimensions.0);
            let step_over =
                dy > f64::from(max_up_step(mob)) && dx * dx + dz * dz < f64::from(width);
            let inside = !boxes.is_empty()
                && me.position.y < super::path::max_y(&boxes) + f64::from(pos.y)
                && control::blocks_jump(state);
            if step_over || inside {
                mob.jump.jump = true;
                mob.mover.operation = Operation::Jumping;
            }
        }
        Operation::Jumping => {
            let speed =
                (mob.mover.speed_modifier * mob.attributes.value(attribute::MOVEMENT_SPEED)) as f32;
            set_speed(mob, speed);
            if me.on_ground || is_in_liquid(me, mob) {
                mob.mover.operation = Operation::Wait;
            }
        }
        Operation::Strafe => super::skeleton::strafe(me, mob, view),
        Operation::Wait => mob.zza = 0.0,
    }
}

/// `LookControl.tick`。
/// `LookControl.tick` 的公开入口，给别的生物模块在默认路径复用。
pub(crate) fn look_control_tick_public(me: &mut Entity, mob: &mut Mob) {
    look_control_tick(me, mob);
}

/// `LookControl.tick`。
fn look_control_tick(me: &mut Entity, mob: &mut Mob) {
    if mob.mob_type == super::MobType::Shulker {
        super::shulker::look_control_tick(me, mob);
        return;
    }
    let reset_x_rot = mob.mob_type != super::MobType::Fox || super::fox::resets_x_rot(mob);
    look_control_tick_with(me, mob, reset_x_rot);
}

/// `LookControl.tick`，`resetXRotOnTick()` 的结果由调用方给。
///
/// `LookControl.tick` with the caller's `resetXRotOnTick()`.
fn look_control_tick_with(me: &mut Entity, mob: &mut Mob, reset_x_rot: bool) {
    if reset_x_rot {
        mob.x_rot = clamp_x_rot(0.0, mob.x_rot);
    }
    if mob.look.look_at_cooldown > 0 {
        mob.look.look_at_cooldown -= 1;
        if let Some(target) = look_y_rot(&mob.look, me.position.x, me.position.z) {
            mob.y_head_rot = rotate_towards(mob.y_head_rot, target, mob.look.y_max_rot_speed);
        }
        if let Some(target) = look_x_rot(&mob.look, me.position.x, eye_y(me, mob), me.position.z) {
            let rotated = rotate_towards(mob.x_rot, target, mob.look.x_max_rot_angle);
            mob.x_rot = clamp_x_rot(rotated, mob.x_rot);
        }
    } else {
        mob.y_head_rot = rotate_towards(mob.y_head_rot, mob.y_body_rot, 10.0);
    }
    if !mob.navigation.is_done() {
        mob.y_head_rot =
            mth::rotate_if_necessary(mob.y_head_rot, mob.y_body_rot, max_head_y_rot(mob));
    }
}

/// `Mob.getMaxHeadYRot()`：犰狳受惊时 0、平时 32，美西螈和海豚 1，旋风人 30，其余 75。
///
/// `Mob.getMaxHeadYRot()`: 0 for a scared armadillo, 32 otherwise; 1 for axolotls and
/// dolphins, 30 for breezes, 75 for the rest.
pub(crate) fn max_head_y_rot(mob: &Mob) -> f32 {
    if matches!(
        mob.mob_type,
        super::MobType::Axolotl | super::MobType::Dolphin
    ) {
        1.0
    } else if mob.mob_type == super::MobType::Breeze {
        30.0
    } else if mob.mob_type == super::MobType::Armadillo {
        super::armadillo::max_head_y_rot(mob)
    } else if mob.mob_type == super::MobType::Goat {
        // `Goat.getMaxHeadYRot`。
        15.0
    } else if mob.mob_type == super::MobType::Frog {
        // `Frog.getMaxHeadYRot`。
        5.0
    } else if mob.mob_type.is_camel() {
        // `Camel.getMaxHeadYRot()`。
        super::camel::max_head_y_rot()
    } else if mob.mob_type == super::MobType::Sniffer {
        // `Sniffer.getMaxHeadYRot()`。
        // `Sniffer.getMaxHeadYRot()`.
        50.0
    } else if mob.mob_type == super::MobType::Ravager {
        // `Ravager.getMaxHeadYRot()`。
        // `Ravager.getMaxHeadYRot()`.
        45.0
    } else {
        MAX_HEAD_Y_ROT as f32
    }
}

/// `BodyRotationControl.clientTick`；犰狳受惊、骆驼 `refuseToMove()` 时整个跳过。
///
/// `BodyRotationControl.clientTick`; skipped entirely for a scared armadillo and
/// for a camel that `refuseToMove()` (`CamelBodyRotationControl`).
fn body_rotation_tick(me: &Entity, mob: &mut Mob, time: i64) {
    // `ShulkerBodyRotationControl.clientTick` 是空方法。
    // `ShulkerBodyRotationControl.clientTick` is empty.
    if super::armadillo::is_scared(mob) || mob.mob_type == super::MobType::Shulker {
        return;
    }
    if mob.mob_type == super::MobType::Phantom {
        super::phantom::body_rotation_tick(me, mob);
        return;
    }
    if mob.mob_type.is_camel() && super::camel::refuse_to_move(mob, time) {
        return;
    }
    let dx = me.position.x - me.old_position.x;
    let dz = me.position.z - me.old_position.z;
    let max = max_head_y_rot(mob);
    if dx * dx + dz * dz > 2.500_000_277_905_201e-7 {
        mob.y_body_rot = me.y_rot;
        mob.y_head_rot = mth::rotate_if_necessary(mob.y_head_rot, mob.y_body_rot, max);
        mob.body.last_stable_y_head_rot = mob.y_head_rot;
        mob.body.head_stable_time = 0;
        return;
    }
    // `notCarryingMobPassengers`：第一位乘客是生物（不是玩家）时身体和头都不跟着调。
    // `notCarryingMobPassengers`: with a mob (not a player) as the first passenger,
    // neither the body nor the head is adjusted.
    if me
        .passengers
        .first()
        .is_some_and(|&uid| uid >= crate::entity::FIRST_ENTITY_ID)
    {
        return;
    }
    if (mob.y_head_rot - mob.body.last_stable_y_head_rot).abs() > 15.0 {
        mob.body.head_stable_time = 0;
        mob.body.last_stable_y_head_rot = mob.y_head_rot;
        mob.y_body_rot = mth::rotate_if_necessary(mob.y_body_rot, mob.y_head_rot, max);
    } else {
        mob.body.head_stable_time += 1;
        if mob.body.head_stable_time > 10 {
            let since = mob.body.head_stable_time - 10;
            let progress = mth::clamp_f32(since as f32 / 10.0, 0.0, 1.0);
            let limit = max * (1.0 - progress);
            mob.y_body_rot = mth::rotate_if_necessary(mob.y_body_rot, mob.y_head_rot, limit);
        }
    }
}

// ---- 跳跃 ----

/// `Mob.jumpInLiquid`：会浮水时加 `(double) 0.04F`；蜜蜂固定加 `0.01`。
fn jump_in_liquid(me: &mut Entity, mob: &Mob) {
    let lift = if mob.mob_type == super::MobType::Bee {
        0.01
    } else if mob.navigation.can_float() {
        f64::from(0.04_f32)
    } else {
        0.3
    };
    me.delta = me.delta.add(Vec3::new(0.0, lift, 0.0));
}

/// `getBlockJumpFactor`：只有蜂蜜块是 0.5。
pub(super) fn block_jump_factor(me: &Entity, view: &dyn BlockView) -> f32 {
    let factor = |state: crate::state::BlockState| {
        if state.is(mc_bamboo_data::blocks::HONEY_BLOCK) {
            0.5_f32
        } else {
            1.0
        }
    };
    let here = factor(view.block_state(me.block_position()));
    let below = factor(view.block_state(me.on_pos(view, 0.500_001)));
    if f64::from(here) == 1.0 { below } else { here }
}

/// `LivingEntity.getJumpBoostPower()`：每级 +0.1。
///
/// `LivingEntity.getJumpBoostPower()`: +0.1 per level.
pub(crate) fn jump_boost_power(mob: &Mob) -> f32 {
    mob.effects
        .amplifier(mob_effect::JUMP_BOOST)
        .map_or(0.0, |amplifier| 0.1 * (amplifier.max(0) as f32 + 1.0))
}

/// `LivingEntity.setSprinting`：更新共享疾跑标志并在 `MOVEMENT_SPEED` 上增删
/// `minecraft:sprinting`（+0.3F，`ADD_MULTIPLIED_TOTAL`，临时修饰符）。
///
/// `LivingEntity.setSprinting`: update the shared sprinting flag and add/remove the
/// transient `minecraft:sprinting` (+0.3F, `ADD_MULTIPLIED_TOTAL`) speed modifier.
pub(super) fn set_sprinting(mob: &mut Mob, sprinting: bool) {
    mob.sprinting = sprinting;
    mob.attributes.set_sprinting_modifier(sprinting);
}

/// `jumpFromGround`。
pub(crate) fn jump_from_ground(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView) {
    let strength = mob.attributes.value(attribute::JUMP_STRENGTH) as f32;
    let boost = jump_boost_power(mob);
    let is_rabbit = mob.mob_type == super::MobType::Rabbit;
    let multiplier = if is_rabbit {
        super::rabbit::jump_power_multiplier(me, mob)
    } else {
        1.0
    };
    let power = strength * multiplier * block_jump_factor(me, view) + boost;
    if power > 1.0e-5 {
        me.delta.y = mth::java_max(f64::from(power), me.delta.y);
        if mob.sprinting {
            let angle = me.y_rot * (std::f32::consts::PI / 180.0);
            let sin = f64::from(mth::sin(f64::from(angle)));
            let cos = f64::from(mth::cos(f64::from(angle)));
            me.delta = me.delta.add(Vec3::new(-sin * 0.2, 0.0, cos * 0.2));
        }
        mob.needs_sync = true;
    }
    if is_rabbit {
        super::rabbit::after_ground_jump(me, mob);
    }
}

// ---- travel ----

/// `LivingEntity.travel`。
fn travel(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, mut input: Vec3) {
    // `Camel.travel`：`refuseToMove && onGround` 时把水平速度和输入清零，再跑 `super.travel`。
    // `Camel.travel`: zero horizontal velocity / input while refusing on ground, then
    // `super.travel`.
    if mob.mob_type.is_camel() {
        super::camel::travel(me, mob, ctx.blocks().game_time(), &mut input);
    }
    // `LivingEntity.shouldTravelInFluid`：`canStandOnFluid(脚下格的流体)` 为真时按空中走
    // （炽足兽在岩浆里）。
    // `LivingEntity.shouldTravelInFluid`: `canStandOnFluid(fluid at the feet)` travels as in
    // air (a strider in lava).
    let in_liquid = is_in_liquid(me, mob)
        && !(mob.mob_type == super::MobType::Strider
            && ctx.blocks().fluid_state(me.block_position()).is_lava());
    let levitation = mob.effects.amplifier(mob_effect::LEVITATION);
    if in_liquid {
        // `Drowned.travelInWater` 覆写只在眼睛也进水、且想游的时候接管。
        // The `Drowned.travelInWater` override only takes over with the eyes under water
        // while it wants to swim.
        let drowned_swims = if mob.mob_type == super::MobType::Drowned {
            let target_in_water = super::goals::current_target_in_water(me, mob, ctx);
            super::drowned::travel_in_water(me, mob, ctx, input, target_in_water)
        } else {
            false
        };
        if !drowned_swims {
            travel_in_fluid(me, mob, ctx, input);
        }
    } else {
        travel_in_air(me, mob, ctx, input, levitation);
    }
    // 官方漂浮分支在 `travel` 里替换重力项；水里的漂浮效果由
    // `travel_in_fluid` 的重力分支处理，这里只补一个非水 / 水外的等价调整，
    // 已经由 `travel_in_air` 的 `levitation` 参数覆盖。
    if in_liquid && let Some(amplifier) = levitation {
        let target = 0.05 * f64::from(amplifier.max(0) + 1);
        let delta = me.delta;
        me.delta = Vec3::new(delta.x, delta.y + (target - delta.y) * 0.2, delta.z);
    }
}

/// `computeModifiedFriction`。
fn modified_friction(friction: f32, modifier: f32) -> f32 {
    mth::clamp_f32(1.0 - (1.0 - friction) * modifier, 0.0, 1.0)
}

/// `getEffectiveGravity`：读调用时的速度。
fn effective_gravity(me: &Entity, mob: &Mob) -> f64 {
    if mob.no_gravity {
        return 0.0;
    }
    let gravity = mob.attributes.value(attribute::GRAVITY);
    // `LivingEntity.getEffectiveGravity`：下落时缓降把重力压到 0.01。
    if me.delta.y <= 0.0 && mob.effects.has(mob_effect::SLOW_FALLING) {
        gravity.min(0.01)
    } else {
        gravity
    }
}

/// `travelInAir`。
fn travel_in_air(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    input: Vec3,
    levitation: Option<i32>,
) {
    let below = me.on_pos(ctx.blocks(), 0.500_001);
    let block_friction = if me.on_ground {
        modified_friction(
            crate::entity::item::friction(ctx.blocks().block_state(below)),
            mob.attributes.value(attribute::FRICTION_MODIFIER) as f32,
        )
    } else {
        1.0
    };
    let movement = relative_friction_movement(me, mob, ctx, input, block_friction);
    // `LivingEntity.travel`：漂浮效果替换掉重力项。
    let y = match levitation {
        Some(amplifier) => {
            let target = 0.05 * f64::from(amplifier.max(0) + 1);
            movement.y + (target - movement.y) * 0.2
        }
        None => movement.y - effective_gravity(me, mob),
    };
    // `shouldDiscardFriction()`：长跳途中速度原样保留。
    // `shouldDiscardFriction()`: a long jump keeps its velocity untouched.
    if mob.discard_friction {
        me.delta = Vec3::new(movement.x, y, movement.z);
        return;
    }
    let air_drag = mob.attributes.value(attribute::AIR_DRAG_MODIFIER) as f32;
    let horizontal_air = modified_friction(0.91, air_drag);
    let horizontal = block_friction * horizontal_air;
    // `LivingEntity.travelInAir`：`omnidirectionalAirMover()`（鹦鹉、蜜蜂）竖直方向也用
    // 0.91 的空气阻力，而不是 0.98。
    // `LivingEntity.travelInAir`: an `omnidirectionalAirMover()` (parrot, bee) uses the
    // 0.91 air drag vertically instead of 0.98.
    // `SulfurCube.omnidirectionalAirMover()` 是 `hasBodyItem()`，装了方块时
    // 竖直方向也用 0.91 的空气阻力。
    let vertical = if matches!(mob.mob_type, super::MobType::Parrot | super::MobType::Bee)
        || (mob.mob_type == super::MobType::SulfurCube && super::sulfur_cube::has_body_item(mob))
    {
        horizontal_air
    } else {
        modified_friction(0.98, air_drag)
    };
    me.delta = Vec3::new(
        movement.x * f64::from(horizontal),
        y * f64::from(vertical),
        movement.z * f64::from(horizontal),
    );
}

/// `handleRelativeFrictionAndCalculateMovement`。
fn relative_friction_movement(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    input: Vec3,
    friction: f32,
) -> Vec3 {
    let speed = if me.on_ground {
        if f64::from(friction) > 0.6 {
            mob.speed * (0.216_000_02 / (friction * friction * friction))
        } else {
            mob.speed
        }
    } else {
        0.02
    };
    move_relative(me, speed, input);
    me.delta = handle_on_climbable(me, mob, ctx.blocks(), me.delta);
    let movement = me.delta;
    motion::move_living(me, mob, ctx, movement);
    let mut delta = me.delta;
    // 细雪那一支：上一刻在细雪里、又能在细雪上走的生物（兔子、狐狸）往上爬。
    // The powder snow branch: walkers that were in powder snow climb up.
    if (me.horizontal_collision || mob.jumping)
        && (on_climbable(me, mob, ctx.blocks())
            || (mob.was_in_powder_snow && mob.walks_on_powder_snow()))
    {
        delta = Vec3::new(delta.x, 0.2, delta.z);
    }
    delta
}

/// `Entity.moveRelative`。
pub(crate) fn move_relative(me: &mut Entity, speed: f32, input: Vec3) {
    let length = input.length_sqr();
    if length < 1.0e-7 {
        return;
    }
    let scaled = if length > 1.0 {
        input.normalize()
    } else {
        input
    }
    .scale(f64::from(speed));
    let angle = f64::from(me.y_rot * 0.017_453_292);
    let sin = f64::from(mth::sin(angle));
    let cos = f64::from(mth::cos(angle));
    let push = Vec3::new(
        scaled.x * cos - scaled.z * sin,
        scaled.y,
        scaled.z * cos + scaled.x * sin,
    );
    me.delta = me.delta.add(push);
}

/// `LivingEntity.onClimbable`：可攀爬的方块，或下面是同向梯子的开着的活板门。
/// 蜘蛛改写这一条，只看自己的攀爬标志。
///
/// `LivingEntity.onClimbable`: a climbable block, or an open trapdoor over a matching
/// ladder. Spiders override it to read their own climbing flag.
pub(crate) fn on_climbable(me: &Entity, mob: &mut Mob, view: &dyn BlockView) -> bool {
    let pos = me.block_position();
    is_climbing(mob.mob_type, mob.spider.climbing, || {
        let feet = match mob.in_block_state {
            Some((cached, state)) if cached == pos => state,
            _ => {
                let state = view.block_state(pos);
                mob.in_block_state = Some((pos, state));
                state
            }
        };
        let climbing = climbable_block(feet, mob.fall_flying, || view.block_state(pos.below()));
        if climbing {
            mob.last_climbable_pos = Some(pos);
        }
        climbing
    })
}

pub(super) fn is_climbing(
    kind: super::MobType,
    climbing_walls: bool,
    feet: impl FnOnce() -> bool,
) -> bool {
    if kind.climbs_walls() {
        return climbing_walls;
    }
    !kind.is_equine() && !matches!(kind, super::MobType::Phantom | super::MobType::Ghast) && feet()
}

/// 玩家飞行和旁观时忽略可攀爬方块。
/// Flying players and spectators ignore climbable blocks.
pub fn player_climbing(
    player: &crate::entity::ctx::PlayerView,
    block: impl Fn(BlockPos) -> crate::BlockState,
) -> bool {
    let pos = BlockPos::containing(player.position);
    !player.flying
        && !player.spectator
        && climbable_block(block(pos), player.fall_flying, || block(pos.below()))
}

/// 脚部方块的攀爬条件；仅开着的活板门还需读取下方梯子。
/// Climbing from the feet block; only an open trapdoor needs the ladder underneath.
pub fn climbable_block(
    feet: crate::BlockState,
    fall_flying: bool,
    below: impl FnOnce() -> crate::BlockState,
) -> bool {
    if fall_flying && feet.is_tagged(block_tags::CAN_GLIDE_THROUGH) {
        return false;
    }
    if feet.is_tagged(block_tags::CLIMBABLE) {
        return true;
    }
    if feet.is_a(mc_bamboo_data::BlockAncestor::TrapDoorBlock)
        && feet.try_get(crate::state::OPEN) == Some(true)
    {
        let below = below();
        return below.is(mc_bamboo_data::blocks::LADDER)
            && below.try_get(crate::state::HORIZONTAL_FACING)
                == feet.try_get(crate::state::HORIZONTAL_FACING);
    }
    false
}

fn handle_on_climbable(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView, delta: Vec3) -> Vec3 {
    if !on_climbable(me, mob, view) {
        return delta;
    }
    me.fall_distance = 0.0;
    let limit = f64::from(0.15_f32);
    let x = mth::clamp(delta.x, -limit, limit);
    let z = mth::clamp(delta.z, -limit, limit);
    let y = mth::java_max(delta.y, -limit);
    Vec3::new(x, y, z)
}

/// `travelInFluid`。
fn travel_in_fluid(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, input: Vec3) {
    // `AbstractFish.travelInWater` 整个换掉了水里的推进。
    // `AbstractFish.travelInWater` replaces the whole in-water path.
    if me.in_water && super::nautilus::is_nautilus(mob.mob_type) {
        super::nautilus::travel_in_water(me, mob, ctx, input);
        return;
    }
    if me.in_water && super::fish::is_fish(mob.mob_type) {
        super::fish::travel_in_water(me, mob, ctx, input);
        return;
    }
    // `Guardian.travelInWater` 换掉水里的推进。
    // `Guardian.travelInWater` replaces the whole in-water thrust.
    if me.in_water && super::guardian::is_guardian(mob.mob_type) {
        super::guardian::travel_in_water(me, mob, ctx, input);
        return;
    }
    // `Frog.travelInWater` 换掉了水里的推进。
    // `Frog.travelInWater` replaces the in-water thrust.
    if me.in_water && mob.mob_type == super::MobType::Frog {
        super::frog::travel_in_water(me, mob, ctx, input);
        return;
    }
    // `Turtle.travelInWater` 换掉了水里的推进。
    // `Turtle.travelInWater` replaces the in-water thrust.
    if me.in_water && super::turtle::is_turtle(mob.mob_type) {
        super::turtle::travel_in_water(me, mob, ctx, input);
        return;
    }
    // `Dolphin.travelInWater` / `Axolotl.travelInWater` 换掉水里的推进。
    // `Dolphin.travelInWater` / `Axolotl.travelInWater` replace the in-water thrust.
    if me.in_water && mob.mob_type == super::MobType::Dolphin {
        super::dolphin::travel_in_water(me, mob, ctx, input);
        return;
    }
    if me.in_water && mob.mob_type == super::MobType::Axolotl {
        super::axolotl::travel_in_water(me, mob, ctx, input);
        return;
    }
    let falling = me.delta.y <= 0.0;
    let old_y = me.position.y;
    let gravity = effective_gravity(me, mob);
    if me.in_water {
        let slow = mob.mob_type.water_slow_down();
        let speed = 0.02_f32;
        let mut efficiency = mob.attributes.value(attribute::WATER_MOVEMENT_EFFICIENCY) as f32;
        if !me.on_ground {
            efficiency *= 0.5;
        }
        let (slow, speed) = if efficiency > 0.0 {
            (
                slow + (0.546_000_06 - slow) * efficiency,
                speed + (mob.speed - speed) * efficiency,
            )
        } else {
            (slow, speed)
        };
        move_relative(me, speed, input);
        let movement = me.delta;
        motion::move_living(me, mob, ctx, movement);
        let mut delta = me.delta;
        if me.horizontal_collision && on_climbable(me, mob, ctx.blocks()) {
            delta = Vec3::new(delta.x, 0.2, delta.z);
        }
        delta = delta.multiply(f64::from(slow), f64::from(0.8_f32), f64::from(slow));
        me.delta = fluid_falling_adjusted(gravity, falling, delta);
    } else {
        move_relative(me, 0.02, input);
        let movement = me.delta;
        motion::move_living(me, mob, ctx, movement);
        if fluid_height(mob, fluid_tags::LAVA) <= fluid_jump_threshold(mob) {
            me.delta = me.delta.multiply(0.5, f64::from(0.8_f32), 0.5);
            me.delta = fluid_falling_adjusted(gravity, falling, me.delta);
        } else {
            me.delta = me.delta.scale(0.5);
        }
        if gravity != 0.0 {
            me.delta = me.delta.add(Vec3::new(0.0, -gravity / 4.0, 0.0));
        }
    }
    jump_out_of_fluid(me, mob, ctx.blocks(), old_y);
    if mob.mob_type == super::MobType::SulfurCube {
        super::sulfur_cube::float_in_fluid(me, mob);
    }
}

/// `getFluidFallingAdjustedMovement`。
fn fluid_falling_adjusted(gravity: f64, falling: bool, delta: Vec3) -> Vec3 {
    if gravity == 0.0 {
        return delta;
    }
    let y = if falling
        && (delta.y - 0.005).abs() >= 0.003
        && (delta.y - gravity / 16.0).abs() < 0.003
    {
        -0.003
    } else {
        delta.y - gravity / 16.0
    };
    Vec3::new(delta.x, y, delta.z)
}

/// `jumpOutOfFluid`。
fn jump_out_of_fluid(me: &mut Entity, mob: &Mob, view: &dyn BlockView, old_y: f64) {
    let delta = me.delta;
    if !me.horizontal_collision {
        return;
    }
    let dy = delta.y + f64::from(0.6_f32) - me.position.y + old_y;
    let moved = me.bounding_box().moved(delta.x, dy, delta.z);
    if motion::is_free(me, mob, view, moved) {
        me.delta = Vec3::new(delta.x, f64::from(0.3_f32), delta.z);
    }
}

// ---- 推挤 ----

/// `LivingEntity.pushEntities`：身边的生物互相推开。蝙蝠把它覆写成空的，别人的
/// `EntitySelector.pushableBy` 也因为 `isPushable()` 为假而跳过蝙蝠（各种生物的覆写见
/// [`super::MobType::pushable`]）。
///
/// `LivingEntity.pushEntities`: nearby mobs shove each other apart. Bats override it with
/// an empty body, and `EntitySelector.pushableBy` skips them as `isPushable()` is false (see
/// [`super::MobType::pushable`] for every kind's override).
/// `Entity.getRootVehicle()`：沿 `vehicle` 往上走到没有载具的那个 uid（自己骑自己时
/// 到环为止）。`isPassengerOfSameVehicle` 用它判断两边是否同一棵树。
///
/// `Entity.getRootVehicle()`: walk `vehicle` links up to the topmost uid, stopping
/// at a cycle. `isPassengerOfSameVehicle` compares these.
pub(in crate::entity) fn root_vehicle(
    uid: EntityUid,
    vehicle: Option<EntityUid>,
    ctx: &dyn EntityCtx,
) -> EntityUid {
    let mut root = uid;
    let mut current = vehicle;
    let mut seen = 0_u32;
    while let Some(next) = current {
        root = next;
        seen += 1;
        if seen > 64 {
            break;
        }
        current = ctx.other(next).and_then(|public| public.vehicle);
    }
    root
}

/// 官方 `EntitySelector.pushableBy(entity)` 里和队伍有关的那一半：推的一方自己的队伍
/// 和碰撞规则。`restricted` 为假时没有任何队伍限制碰撞，谁都放行。
///
/// The team half of official `EntitySelector.pushableBy(entity)`: the pusher's own team
/// and collision rule. With `restricted` false no team restricts collisions and
/// everything passes.
pub(crate) struct PushTeams {
    restricted: bool,
    team: Option<u32>,
    /// `Team.CollisionRule` 的 id：0 始终、1 从不、2 `pushOtherTeams`、3 `pushOwnTeam`。
    ///
    /// The `Team.CollisionRule` id: 0 always, 1 never, 2 `pushOtherTeams`,
    /// 3 `pushOwnTeam`.
    rule: i32,
}

impl PushTeams {
    fn of(uuid: &[u8; 16], mob: &Mob, view: &dyn BlockView) -> Self {
        Self::of_team(view, || mob_team(uuid, mob, view))
    }

    /// 推的一方的队伍由 `team` 现查（只有队伍限制了碰撞时才查）。船也用它。
    ///
    /// The pusher's team comes from `team`, looked up only when some team restricts
    /// collisions. Boats use this too.
    pub(crate) fn of_team(view: &dyn BlockView, team: impl FnOnce() -> Option<u32>) -> Self {
        if !view.team_collisions_restricted() {
            return Self {
                restricted: false,
                team: None,
                rule: 0,
            };
        }
        let team = team();
        Self {
            restricted: true,
            team,
            rule: team.map_or(0, |index| view.team_collision_rule(index)),
        }
    }

    /// 对方在 `their` 队时推不推得动。
    ///
    /// Whether an entity in team `their` can be pushed.
    pub(in crate::entity) fn allows(&self, their: Option<u32>, view: &dyn BlockView) -> bool {
        if !self.restricted {
            return true;
        }
        let their_rule = their.map_or(0, |index| view.team_collision_rule(index));
        let same_team = self.team.is_some() && self.team == their;
        collision_allows(self.rule, their_rule, same_team)
    }

    pub(crate) fn allows_entity(&self, other: &crate::EntityPublic, view: &dyn BlockView) -> bool {
        !self.restricted || self.allows(public_team(other, view), view)
    }
}

/// 官方 `EntitySelector.pushableBy` 的规则表，两边各一条 `Team.CollisionRule`（没有队伍
/// 算 `always`）。照官方的判断，`pushOwnTeam`（3）是同队不推，`pushOtherTeams`（2）
/// 是只推同队。
///
/// The rule table of official `EntitySelector.pushableBy`, one `Team.CollisionRule` per
/// side (no team counts as `always`). As official evaluates them, `pushOwnTeam` (3)
/// spares the own team and `pushOtherTeams` (2) pushes only the own team.
pub fn collision_allows(own: i32, their: i32, same_team: bool) -> bool {
    const NEVER: i32 = 1;
    const PUSH_OTHER_TEAMS: i32 = 2;
    const PUSH_OWN_TEAM: i32 = 3;
    if own == NEVER || their == NEVER {
        return false;
    }
    if (own == PUSH_OWN_TEAM || their == PUSH_OWN_TEAM) && same_team {
        return false;
    }
    (own != PUSH_OTHER_TEAMS && their != PUSH_OTHER_TEAMS) || same_team
}

#[cfg(test)]
mod wither_immunity_tests {
    use super::{add_effect, can_be_affected};
    use crate::entity::{
        Entity,
        mob::{MobType, effects::EffectInstance},
    };
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::registries::mob_effect;

    /// `WitherBoss.addEffect` 恒假，`canBeAffected` 对凋零为假；凋灵骷髅只挡凋零；
    /// 普通生物照常挂上。
    ///
    /// `WitherBoss.addEffect` always fails and `canBeAffected` refuses wither; a wither
    /// skeleton only refuses wither; an ordinary mob takes it.
    #[test]
    fn the_wither_and_wither_skeletons_refuse_wither() {
        assert!(!can_be_affected(MobType::Wither, mob_effect::WITHER));
        assert!(!can_be_affected(
            MobType::WitherSkeleton,
            mob_effect::WITHER
        ));
        assert!(can_be_affected(MobType::WitherSkeleton, mob_effect::SPEED));
        let wither = EffectInstance::new(mob_effect::WITHER, 40);
        let speed = EffectInstance::new(mob_effect::SPEED, 40);
        for (kind, effect, taken) in [
            (MobType::Wither, &wither, false),
            (MobType::Wither, &speed, false),
            (MobType::WitherSkeleton, &wither, false),
            (MobType::WitherSkeleton, &speed, true),
            (MobType::Cow, &wither, true),
        ] {
            let mut entity = Entity::by_mob_type(kind, Vec3::default());
            let mob = entity.kind.mob_mut().expect("a mob");
            assert_eq!(add_effect(mob, effect.clone()), taken, "{kind:?}");
            assert_eq!(mob.effects.has(effect.effect), taken, "{kind:?}");
        }
    }
}

#[cfg(test)]
mod water_breathing_tests {
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::{blocks, registries::mob_effect};

    use crate::{
        BlockState, BlockTicks, World,
        entity::{
            Entity,
            mob::{MobType, effects::EffectInstance},
        },
        testing::TestLevel,
    };

    /// 一头不动的猪泡在水里，挂上 `effects` 从 100 点氧气起跑一刻，返回剩下的氧气。
    fn air_after_one_tick(effects: &[i32]) -> i32 {
        let mut level = TestLevel::new();
        for x in -2..=2 {
            for y in 63..=67 {
                for z in -2..=2 {
                    level.set(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                }
            }
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut pig = Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64.0, 0.5));
        pig.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.air_supply = 100;
            for &effect in effects {
                assert!(super::add_effect(mob, EffectInstance::new(effect, 100)));
            }
        });
        let pig = world.spawn_entity(pig);
        world.tick_entities();
        world
            .entity(pig)
            .and_then(|entity| Some(entity.kind.mob()?.air_supply))
            .expect("猪还在")
    }

    /// `MobEffectUtil.hasWaterBreathing` 的三种效果都不耗氧气；不耗时补不补看
    /// `shouldEffectsRefillAirsupply`：只有鹦鹉螺之息就停在原处。
    ///
    /// All three `hasWaterBreathing` effects spare the air; whether it refills follows
    /// `shouldEffectsRefillAirsupply`, so breath of the nautilus alone holds it.
    #[test]
    fn every_water_breathing_effect_spares_the_air() {
        assert_eq!(air_after_one_tick(&[]), 99);
        assert_eq!(air_after_one_tick(&[mob_effect::WATER_BREATHING]), 104);
        assert_eq!(air_after_one_tick(&[mob_effect::CONDUIT_POWER]), 104);
        assert_eq!(
            air_after_one_tick(&[mob_effect::BREATH_OF_THE_NAUTILUS]),
            100
        );
        assert_eq!(
            air_after_one_tick(&[
                mob_effect::BREATH_OF_THE_NAUTILUS,
                mob_effect::CONDUIT_POWER
            ]),
            104
        );
    }

    /// 僵尸骑蜘蛛跑一刻，返回僵尸还骑着没有；`water` 为真时整片泡在水里。
    fn still_riding_after_one_tick(water: bool) -> bool {
        let mut level = TestLevel::new();
        for x in -2..=2 {
            for z in -2..=2 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                if water {
                    for y in 64..=68 {
                        level.set(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                    }
                }
            }
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut spider = Entity::by_mob_type(MobType::Spider, Vec3::new(0.5, 64.0, 0.5));
        spider.with_mob(|_, mob| mob.no_ai = true);
        let spider = world.spawn_entity(spider);
        let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
        zombie.with_mob(|_, mob| mob.no_ai = true);
        let zombie = world.spawn_entity(zombie);
        assert!(world.start_riding(zombie, spider));
        world.tick_entities();
        world.entity(zombie).expect("僵尸还在").vehicle.is_some()
    }

    /// `LivingEntity.baseTick`：眼睛进水（不是气泡柱）、载具在 `#dismounts_underwater`
    /// 里（蜘蛛在）就 `stopRiding`；僵尸能在水下呼吸也一样下来。岸上照骑。
    ///
    /// `LivingEntity.baseTick`: eyes under water (not a bubble column) on a vehicle in
    /// `#dismounts_underwater` (spiders are) means `stopRiding`, even for a zombie that
    /// breathes under water. On land the rider stays.
    #[test]
    fn a_rider_leaves_a_dismounts_underwater_vehicle_in_water() {
        assert!(MobType::Spider.dismounts_underwater());
        assert!(!MobType::SkeletonHorse.dismounts_underwater());
        assert!(still_riding_after_one_tick(false));
        assert!(!still_riding_after_one_tick(true));
    }
}

#[cfg(test)]
mod death_use_tests {
    use super::die;
    use crate::{
        entity::{
            Entity,
            ctx::PreciseCtx,
            mob::{DamageKind, DamageSource, Mob, MobType},
        },
        game_event::GameEvent,
    };
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    /// `LivingEntity.die` 的 `stopUsingItem()`：拉着弓死去的骷髅先发 `ITEM_INTERACT_FINISH`
    /// 再发 `ENTITY_DIE`，使用位清掉；没在用的骷髅只发 `ENTITY_DIE`。
    ///
    /// `stopUsingItem()` in `LivingEntity.die`: a skeleton dying mid-draw emits
    /// `ITEM_INTERACT_FINISH` ahead of `ENTITY_DIE` and clears the using bit; an idle one
    /// only emits `ENTITY_DIE`.
    #[test]
    fn dying_while_drawing_a_bow_stops_using_it() {
        for drawing in [true, false] {
            let mut level = crate::testing::TestLevel::new();
            level.enable_game_event_log();
            let mut ticks = crate::BlockTicks::default();
            let mut me = Entity::by_mob_type(MobType::Skeleton, Vec3::new(0.5, 64.0, 0.5));
            let mut mob = Mob::new(MobType::Skeleton);
            mob.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::BOW, 1));
            mob.using_item_flags = u8::from(drawing);
            {
                let mut world = crate::World::new(&mut level, &mut ticks);
                let mut ctx = PreciseCtx::new(&mut world, me.id);
                die(
                    &mut me,
                    &mut mob,
                    &mut ctx,
                    DamageSource::environment(DamageKind::Generic),
                );
            }
            let events: Vec<_> = level
                .take_game_event_log()
                .into_iter()
                .map(|(event, _, _)| event)
                .collect();
            let expected = if drawing {
                vec![GameEvent::ItemInteractFinish, GameEvent::EntityDie]
            } else {
                vec![GameEvent::EntityDie]
            };
            assert_eq!(events, expected, "drawing {drawing}");
            assert_eq!(mob.using_item_flags & 1, 0);
        }
    }
}

#[cfg(test)]
mod collision_rule_tests {
    use super::collision_allows;

    #[test]
    fn never_on_either_side_stops_every_push() {
        for other in 0..4 {
            for same in [false, true] {
                assert!(!collision_allows(1, other, same));
                assert!(!collision_allows(other, 1, same));
            }
        }
    }

    #[test]
    fn always_pushes_unless_the_other_side_restricts() {
        assert!(collision_allows(0, 0, false));
        assert!(collision_allows(0, 0, true));
        // 对方是 pushOtherTeams：只在同队时推得动。
        assert!(!collision_allows(0, 2, false));
        assert!(collision_allows(0, 2, true));
        // 对方是 pushOwnTeam：同队推不动。
        assert!(collision_allows(0, 3, false));
        assert!(!collision_allows(0, 3, true));
    }

    #[test]
    fn the_two_team_rules_combine_like_the_official_predicate() {
        assert!(!collision_allows(2, 3, true));
        assert!(!collision_allows(2, 3, false));
        assert!(!collision_allows(3, 2, false));
        assert!(collision_allows(2, 2, true));
        assert!(!collision_allows(2, 2, false));
        assert!(collision_allows(3, 3, false));
        assert!(!collision_allows(3, 3, true));
    }
}

/// `Entity.getTeam()`：按 UUID 查；驯服动物自己没队时用主人的队
/// （`TamableAnimal.getTeam`）。
///
/// `Entity.getTeam()` by UUID; a tamed animal without a team of its own uses its
/// owner's (`TamableAnimal.getTeam`).
pub(crate) fn mob_team(uuid: &[u8; 16], mob: &Mob, view: &dyn BlockView) -> Option<u32> {
    view.entity_team(uuid).or_else(|| {
        mob.tame
            .is_tame()
            .then(|| super::tame::owner(mob, view))
            .flatten()
            .and_then(|owner| owner.team)
    })
}

/// 别的实体的队伍。生物用自己的 UUID，其余实体用按实体号导出的 UUID。
///
/// Another entity's team: a mob by its own UUID, any other entity by the UUID derived
/// from its entity id.
pub(crate) fn public_team(other: &crate::EntityPublic, view: &dyn BlockView) -> Option<u32> {
    match &other.kind {
        KindPublic::Mob(public) => view.entity_team(&other.uuid).or_else(|| {
            let owner = public
                .owner
                .filter(|_| public.tame_flags & super::tame::FLAG_TAME != 0)?;
            let mut team = None;
            view.for_each_player(&mut |player| {
                if player.uuid == Some(owner) {
                    team = player.team;
                }
            });
            team
        }),
        _ => view.entity_team(&other.uuid),
    }
}

/// 官方 `Level.getPushableEntities` 给一名玩家的名单里的实体（不含别的玩家）。
///
/// The entities (other players left out) on the list vanilla `Level.getPushableEntities`
/// gives a player.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PushCrowd {
    pub listed: usize,
    /// 其中骑着别的实体的（`isPassenger()`）。
    ///
    /// Those riding another entity (`isPassenger()`).
    pub riding: usize,
    /// 推挤上限（`max_entity_collisions`）先到了，后面的没数。
    ///
    /// The push cap (`max_entity_collisions`) was hit first and the rest were not counted.
    pub capped: bool,
}

impl PushCrowd {
    fn add(&mut self, other: &crate::EntityPublic) {
        self.listed += 1;
        self.riding += usize::from(other.vehicle.is_some());
    }

    /// 不管推挤上限，从头数一遍。
    ///
    /// Counts from scratch, ignoring the push cap.
    pub fn count(
        world: &mut crate::World,
        player: EntityUid,
        bounds: crate::Aabb,
        team: Option<u32>,
    ) -> Self {
        let mut crowd = Self::default();
        let ctx = crate::entity::ctx::PreciseCtx::new(world, player);
        let view = ctx.blocks();
        let teams = PushTeams::of_team(view, || team);
        ctx.for_each_other_in(bounds, &mut |other| {
            if !other.removed
                && crate::entity::minecart::is_pushable(other, view)
                && teams.allows_entity(other, view)
            {
                crowd.add(other);
            }
        });
        crowd
    }
}

/// 玩家在自己的移动后推挤相交的生物和船，受力位置是临时落点。返回相交的名单有多长，挤压
/// 伤害按它判。
///
/// Push intersecting mobs and boats at the player's temporary travel endpoint. Returns how
/// long the list of touching entities is, for the cramming damage.
pub fn push_mobs_from_player(
    world: &mut crate::World,
    player: EntityUid,
    position: Vec3,
    bounds: crate::Aabb,
    vehicle: Option<EntityUid>,
    team: Option<u32>,
    pushable: bool,
) -> PushCrowd {
    let mut pushes = Vec::new();
    let mut crowd = PushCrowd::default();
    {
        let ctx = crate::entity::ctx::PreciseCtx::new(world, player);
        let view = ctx.blocks();
        let root = root_vehicle(player, vehicle, &ctx);
        let teams = PushTeams::of_team(view, || team);
        let cap = view.block_game_rules().max_entity_collisions;
        let mut taken = 0;
        ctx.pushable_others(
            bounds,
            if cap == 0 { usize::MAX } else { cap },
            &mut |other| {
                if other.removed
                    || !crate::entity::minecart::is_pushable(other, view)
                    || !teams.allows_entity(other, view)
                {
                    return false;
                }
                crowd.add(other);
                // 矿车推玩家在矿车自己的 tick 里；同一载具上的只算人数，不互相推。
                // Minecarts push players in their own tick; those sharing the vehicle count
                // but do not push each other.
                if matches!(other.kind, KindPublic::Minecart(_))
                    || root_vehicle(other.uid, other.vehicle, &ctx) == root
                {
                    return false;
                }
                taken += 1;
                match &other.kind {
                    KindPublic::Mob(mob)
                        if mob.no_physics || mob.mob_type == super::MobType::Shulker =>
                    {
                        return true;
                    }
                    KindPublic::Boat(_) if bounds.min_y > other.bounding_box().min_y => {
                        return true;
                    }
                    _ => {}
                }
                if let Some((dx, dz)) = push_amount(other.position, position) {
                    pushes.push((other.uid, Vec3::new(dx, 0.0, dz)));
                }
                true
            },
        );
        crowd.capped = cap != 0 && taken >= cap;
    }
    for (uid, impulse) in pushes {
        let mut contact = false;
        world.with_entity_mut(uid, &mut |entity| {
            if entity.kind.mob().is_some_and(is_sleeping_for_push) {
                return;
            }
            contact = true;
            if entity.passengers.is_empty() {
                entity.delta = entity.delta.subtract(impulse);
                entity.with_mob(|_, mob| mob.needs_sync = true);
            }
        });
        if contact && pushable {
            world.push_player(player, impulse);
        }
    }
    crowd
}

fn push_entities(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.mob_type == super::MobType::ArmorStand {
        if !mob.no_physics {
            let mut carts = Vec::new();
            ctx.for_each_other_of_types_in(
                me.bounding_box(),
                &[mc_bamboo_data::registries::entity_type::MINECART],
                &mut |other| {
                    if !other.removed && me.position.distance_to_sqr(other.position) <= 0.2 {
                        carts.push(other.uid);
                    }
                },
            );
            for other in carts {
                ctx.emit(Command::PushMinecart { other }, me);
            }
        }
        return;
    }
    // `Bat.pushEntities` 是空方法；`Entity.push(Entity)`：`this.noPhysics`（恼鬼在 `Vex.tick`
    // 里为真）不互相推挤。人偶没有覆写，照常推。
    // `Bat.pushEntities` is empty; `Entity.push(Entity)`: `this.noPhysics` (true during
    // `Vex.tick`) skips pushing. Mannequins override nothing and push as usual.
    if mob.mob_type == super::MobType::Bat || mob.no_physics {
        return;
    }
    let my_root = root_vehicle(me.id, me.vehicle, ctx);
    let rules = ctx.blocks().block_game_rules();
    let cap = rules.max_entity_collisions;
    let tick = ctx.blocks().game_time();
    // 刻号不同就从 0 起算，不必每刻扫一遍实体表；精确串行和并行算阶段都读
    // 同一个岛时钟，两种驱动的计数一致。
    let used = if mob.push_count.0 == tick {
        mob.push_count.1
    } else {
        0
    };
    let remaining = if cap == 0 {
        usize::MAX
    } else {
        cap.saturating_sub(used)
    };
    let bounds = me.bounding_box();
    let mut others = Vec::new();
    let mut carts = Vec::new();
    // `IronGolem.doPush` 要看被推的是不是敌对生物，只有铁傀儡才记下对方的公开状态。
    // `IronGolem.doPush` checks whether the pushed mob is an enemy, so only iron golems
    // keep the other mob's public state.
    let iron_golem = mob.mob_type == super::MobType::IronGolem;
    let mut golem_pushed = Vec::new();
    // `Shulker.push(Entity)` 是空方法：推到潜影贝时两边都不动，但它照样占名额、算挤压。
    // `Shulker.push(Entity)` is empty: pushing a shulker moves neither side, though it
    // still takes a slot and counts towards cramming.
    let mut immovable = Vec::new();
    // 官方 `EntitySelector.pushableBy(this)` 的队伍碰撞规则。绝大多数世界没有队伍限制
    // 碰撞，这时一个队伍都不查。
    //
    // The team collision rules of official `EntitySelector.pushableBy(this)`. Most worlds
    // have no team restricting collisions, and then no team is looked up at all.
    let teams = PushTeams::of(&me.uuid, mob, ctx.blocks());
    // 上限下推到查询里：够数就停止枚举，塔场景不必把几百个候选全排一遍。
    ctx.pushable_others(bounds, remaining, &mut |other| {
        if matches!(other.kind, KindPublic::Minecart(_))
            && !other.removed
            && root_vehicle(other.uid, other.vehicle, ctx) != my_root
            && teams.allows_entity(other, ctx.blocks())
        {
            carts.push(other.uid);
            return true;
        }
        if let KindPublic::Mob(public) = &other.kind
            && !other.removed
            && crate::entity::minecart::is_pushable(other, ctx.blocks())
            && root_vehicle(other.uid, other.vehicle, ctx) != my_root
            && teams.allows_entity(other, ctx.blocks())
        {
            if public.mob_type == super::MobType::Shulker {
                immovable.push(other.uid);
            }
            others.push((other.uid, other.position));
            if iron_golem {
                golem_pushed.push((other.uid, public.as_ref().clone()));
            }
            return true;
        }
        false
    });
    // 跳过自己的乘客和这一刻刚甩掉的骑手。
    // Skip own passengers and a rider just ejected this tick.
    let ejected = mob.ejected_passenger.take();
    let mut players = Vec::new();
    ctx.blocks().for_each_player(&mut |player| {
        if player.alive
            && !player.spectator
            && !me.passengers.contains(&player.uid)
            && ejected != Some(player.uid)
            && super::avoid::player_box(player).intersects(bounds)
            && !ctx.blocks().player_on_climbable(player)
            && teams.allows(player.team, ctx.blocks())
        {
            players.push((player.uid, player.position));
        }
    });
    // `maxEntityCramming` 的伤害判定用的是**没截断**的名单：Paper 的
    // `maxEntityCollisions` 不改这条规则。上限打开且名单可能被截断时才补一次
    // 完整计数（只有开着挤压伤害的场景才需要，塔压测把规则设成 0 就跳过）。
    if others.is_empty() && players.is_empty() && carts.is_empty() {
        return;
    }
    let cramming = rules.max_entity_cramming;
    // 上限打开时还要按完整的候选数判定伤害；名单已经够触发就不用再数一遍，
    // 绝大多数拥挤场景走这条快路径。
    let crowd = if cap == 0
        || cramming <= 0
        || others.len() + players.len() + carts.len() > (cramming - 1).max(0) as usize
    {
        (others.len() + players.len() + carts.len()) as i32
    } else {
        let mut count = 0;
        ctx.for_each_other_in(bounds, &mut |other| {
            if !other.removed
                && (matches!(&other.kind, KindPublic::Mob(_)
                if crate::entity::minecart::is_pushable(other, ctx.blocks()))
                    || matches!(other.kind, KindPublic::Minecart(_)))
                && teams.allows_entity(other, ctx.blocks())
            {
                count += 1;
            }
        });
        count + players.len() as i32
    };
    if cramming > 0 && crowd > cramming - 1 && me.random.next_int_bounded(4) == 0 {
        timing::record_cramming!();
        hurt_server(
            me,
            mob,
            ctx,
            DamageSource::environment(DamageKind::Cramming),
            6.0,
        );
    }
    timing::record_push!(others.len() as u64);
    // `Warden.doPush` 在逐个推开之前先按「实体、再玩家」的枚举顺序记账。
    // `Warden.doPush` runs before the pushes, in the entity-then-player iteration order.
    if mob.mob_type == super::MobType::Warden {
        let mut pushed: Vec<_> = others.iter().map(|(uid, pos)| (*uid, *pos)).collect();
        pushed.extend_from_slice(&players);
        super::warden_ai::do_push(me, mob, &pushed, ctx);
    }
    // `Entity.push(Entity)` 只有 `!entity.isVehicle()` 才推得动自己这一半；载具和它的
    // 乘客共享 root vehicle，整对被 `isPassengerOfSameVehicle` 跳过，所以这里也不推。
    // `Entity.push(Entity)` pushes its own half only when `!entity.isVehicle()`; a
    // vehicle and its passenger share a root vehicle and the pair is skipped by
    // `isPassengerOfSameVehicle`, so a ridden mob stays put.
    // `on_climbable` 要可变借用（记爬梯子的位置），先把覆写要看的状态拷出来。
    // `on_climbable` borrows mutably (it records the climbing spot), so copy the override
    // state out first.
    let (kind, alive) = (mob.mob_type, is_alive(me, mob));
    let (can_move, digging) = (
        mob.creaking.can_move,
        mob.warden.pose.is_digging_or_emerging(),
    );
    let sleeping = kind == super::MobType::Villager && mob.villager.sleeping;
    let pushable_self = me.passengers.is_empty()
        && !sleeping
        && kind.pushable(alive, false, can_move, digging, || {
            ctx.blocks()
                .chunk_ticks_entities(mc_bamboo_core::ChunkPos::containing(
                    me.position.x,
                    me.position.z,
                ))
                && !on_climbable(me, mob, ctx.blocks())
        });
    // `Parrot.doPush` 碰到玩家直接返回：鹦鹉不被玩家推开。
    // `Parrot.doPush` returns early for players: a parrot is not pushed away from them.
    let touches_players = mob.mob_type != super::MobType::Parrot;
    // 玩家排在生物后面（官方先实体后玩家）；上限只保留前面的名额。
    let mut handled = 0;
    // `IronGolem.doPush` 在挤压伤害那次取数之后、逐个推开时取 `nextInt(20)`；
    // 只算上限以内真正被推到的生物，上限关着时就是全部。
    // `IronGolem.doPush` draws `nextInt(20)` after the cramming roll, once per pushed
    // mob; with the cap only the mobs within it count, all of them when it is off.
    let golem_limit = remaining.saturating_sub(players.len().min(remaining));
    for (uid, public) in golem_pushed.iter().take(golem_limit) {
        super::iron_golem::do_push(me, mob, public, *uid);
    }
    for (uid, position) in players {
        if handled >= remaining {
            break;
        }
        if touches_players && let Some((dx, dz)) = push_amount(position, me.position) {
            ctx.emit(
                Command::ContactPush {
                    target: uid,
                    push: Vec3::new(-dx, 0.0, -dz),
                },
                me,
            );
            if pushable_self {
                me.delta = me.delta.add(Vec3::new(dx, 0.0, dz));
                mob.needs_sync = true;
            }
        }
        handled += 1;
    }
    let shulker = mob.mob_type == super::MobType::Shulker;
    for (uid, position) in others {
        if handled >= remaining {
            break;
        }
        if immovable.contains(&uid) {
            handled += 1;
            continue;
        }
        if shulker {
            // 潜影贝推别人时 `Entity.push(Entity)` 的自己那一半只剩 `needsSync`。
            // When a shulker pushes, its own half of `Entity.push(Entity)` is just `needsSync`.
            if pushable_self && push_amount(position, me.position).is_some() {
                mob.needs_sync = true;
            }
            ctx.emit(
                Command::PushMob {
                    other: uid,
                    from: position,
                    self_pushable: false,
                },
                me,
            );
            handled += 1;
            continue;
        }
        ctx.emit(
            Command::PushMob {
                other: uid,
                from: position,
                self_pushable: pushable_self,
            },
            me,
        );
        handled += 1;
    }
    for other in carts.into_iter().take(remaining.saturating_sub(handled)) {
        ctx.emit(Command::PushMinecart { other }, me);
        handled += 1;
        mob.needs_sync = true;
    }
    mob.push_count = (tick, used.saturating_add(handled));
    if shulker {
        me.delta = Vec3::default();
    }
}

/// `Entity.push(Entity)` 的数学部分：返回推开的水平量。
/// The horizontal impulse in an entity collision.
pub fn push_amount(from: Vec3, to: Vec3) -> Option<(f64, f64)> {
    let mut dx = to.x - from.x;
    let mut dz = to.z - from.z;
    let mut max = dx.abs().max(dz.abs());
    if max < f64::from(0.01_f32) {
        return None;
    }
    max = max.sqrt();
    dx /= max;
    dz /= max;
    let mut inverse = 1.0 / max;
    if inverse > 1.0 {
        inverse = 1.0;
    }
    dx *= inverse;
    dz *= inverse;
    dx *= f64::from(0.05_f32);
    dz *= f64::from(0.05_f32);
    Some((dx, dz))
}

// ---- 视线 ----

/// `Sensing.hasLineOfSight` 加 `LivingEntity.hasLineOfSight`：从眼睛到目标眼睛，碰撞形状挡住就看不见。
pub(crate) fn has_line_of_sight(
    me: &Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    uid: crate::entity::EntityUid,
    target_eye: Vec3,
) -> bool {
    if let Some(&(_, seen)) = mob.seen.iter().find(|(seen_uid, _)| *seen_uid == uid) {
        return seen;
    }
    let from = Vec3::new(me.position.x, eye_y(me, mob), me.position.z);
    let seen = if target_eye.distance_to_sqr(from).sqrt() > 128.0 {
        false
    } else {
        view.clip_collider(from, target_eye, me.mob_collision_context(mob))
            .is_none()
    };
    mob.seen.push((uid, seen));
    seen
}

// ---- 受伤和死亡 ----

/// `hurtServer` 的虚分派：鱿鱼一支有自己的覆盖，其余直接走 `LivingEntity.hurtServer`。
///
/// The virtual dispatch of `hurtServer`: squid override it, everything else goes straight
/// to `LivingEntity.hurtServer`.
pub(crate) fn hurt_server(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
) -> bool {
    hurt_server_with_actor(me, mob, ctx, source, amount, None)
}

pub(crate) fn hurt_server_with_actor(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
    actor: Option<(&Entity, &Mob)>,
) -> bool {
    use crate::entity::hooks::{self, EntityEvent, Subject};
    let amount = if hooks::active(hooks::HURT) {
        let edited = std::cell::Cell::new(amount);
        if hooks::detached_attack(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::LivingHurt(&source, &edited),
            &|| ctx.attacking_item(&source),
        ) {
            return false;
        }
        edited.get()
    } else {
        amount
    };
    // `EnderDragon.hurtServer` = `hurt(level, body, source, damage)`。
    if mob.mob_type == super::MobType::EnderDragon {
        return super::ender_dragon::hurt(me, mob, ctx, super::ender_dragon::BODY, source, amount);
    }
    // `Creaking.hurtServer`：绑定心的嘎枝不掉血，改由家里的心放树脂和连线效果。
    // `Creaking.hurtServer`: a heart-bound creaking takes no damage; its home heart spreads
    // resin and shows the link instead.
    if mob.mob_type == super::MobType::Creaking {
        match super::creaking::hurt_server(me, mob, ctx, &source) {
            super::creaking::CreakingHurt::PassToSuper => {}
            super::creaking::CreakingHurt::Rejected => return false,
            super::creaking::CreakingHurt::Hurt { notify } => {
                if let Some(home) = notify {
                    ctx.emit(super::super::ctx::Command::CreakingHeartHurt { home }, me);
                }
                return true;
            }
        }
    }
    // `Panda.hurtServer`：先站起来，再做官方的无敌和冷却判定。
    // `Panda.hurtServer`: stand up first, then the vanilla invulnerability checks.
    if mob.mob_type == super::MobType::Panda {
        mob.panda.sit(false);
    }
    // `Parrot.hurtServer`：受伤时取消坐下命令。
    // `Parrot.hurtServer`: damage clears the sitting order.
    if mob.mob_type == super::MobType::Parrot {
        mob.tame.ordered_to_sit = false;
    }
    // `Bee.hurtServer`：非无敌受伤时停止授粉。
    // `Bee.hurtServer`: stop pollinating on non-invulnerable damage.
    if mob.mob_type == super::MobType::Bee && !mob.invulnerable {
        super::bee_goals::stop_pollinating(mob);
    }
    // `Armadillo.hurtServer`：受惊时先把伤害变成 `(damage - 1) / 2`。
    // `Armadillo.hurtServer`: while scared, damage becomes `(damage - 1) / 2` first.
    let amount = if mob.mob_type == super::MobType::Armadillo {
        super::armadillo::reduce_damage(mob, amount)
    } else {
        amount
    };
    if mob.mob_type == super::MobType::SulfurCube {
        let tnt_explodes = ctx.blocks().block_game_rules().tnt_explodes;
        if super::sulfur_cube::prime_on_hurt(me, mob, &source, tnt_explodes) {
            ctx.emit(
                crate::entity::ctx::Command::GameEvent {
                    event: crate::game_event::GameEvent::PrimeFuse,
                    position: me.position,
                    context: crate::game_event::dispatch::EventContext {
                        source_entity: Some(me.id),
                        ..Default::default()
                    },
                },
                me,
            );
        }
        // 吞着方块时 `#sulfur_cube_with_block_immune_to` 里的伤害（箭、近战、摔落、爆炸……）
        // 不掉血，只照 `dealDefaultKnockback(source, amount, true)` 击退（`#no_knockback` 的
        // 不退），`hurtServer` 返回真。
        // While holding a block, damage in `#sulfur_cube_with_block_immune_to` (arrows, melee,
        // falls, explosions...) deals nothing; it only knocks back through
        // `dealDefaultKnockback(source, amount, true)` (not for `#no_knockback`) and returns true.
        if super::sulfur_cube::immune_with_block(mob, &source) {
            if !source.kind.no_knockback() && source.post_attack != PostAttack::Still {
                default_knockback(me, mob, ctx, &source, amount, actor);
            }
            return true;
        }
    }
    // `WitherBoss.hurtServer`：半血护甲弹箭、无敌期、亡灵攻击者一律无效；
    // 放行前把破坏方块倒计时和空闲射击计数推进。
    //
    // `WitherBoss.hurtServer`: half-health armour deflects arrows, invulnerability
    // and undead attackers are rejected; an accepted hit advances the block timer.
    if mob.mob_type == super::MobType::Wither
        && let Some(result) = super::wither::hurt_server_guard(mob, &source)
    {
        return result;
    }
    if mob.mob_type == super::MobType::IronGolem {
        return super::iron_golem::hurt_server(me, mob, ctx, source, amount);
    }
    // `Ghast.hurtServer`：玩家打回来的大火球直接 `super.hurtServer(1000)`，结果一律当真。
    // `Ghast.hurtServer`: a fireball a player knocked back calls `super.hurtServer(1000)`
    // and always reports a hit.
    if mob.mob_type == super::MobType::Ghast && super::ghast::is_reflected_fireball(&source) {
        living_hurt_server(
            me,
            mob,
            ctx,
            source,
            super::ghast::REFLECTED_FIREBALL_DAMAGE,
        );
        return true;
    }
    // `Shulker.hurtServer`：关着时箭打不动，受伤后瞬移或被潜影弹打中时复制。
    // `Shulker.hurtServer`: arrows bounce off while shut; a hit may teleport or duplicate.
    if mob.mob_type == super::MobType::Shulker {
        return super::shulker::hurt_server(me, mob, ctx, source, amount);
    }
    // `Silverfish.hurtServer`：无敌判定之后先唤醒附近虫蚀方块里的同伴。
    // `Silverfish.hurtServer`: after the invulnerability check, wake nearby friends.
    if mob.mob_type == super::MobType::Silverfish && !is_invulnerable_to(me, mob, &source) {
        super::silverfish::notify_hurt(mob, &source);
    }
    if super::squid::is_squid(mob.mob_type) {
        return super::squid::hurt_server(me, mob, ctx, source, amount);
    }
    if mob.mob_type == super::MobType::Bat {
        return super::bat::hurt_server(me, mob, ctx, source, amount);
    }
    // `Guardian.hurtServer` 的尖刺反伤与 `randomStrollGoal.trigger()` 在父类之前。
    // `Guardian.hurtServer` runs its thorns reflection and stroll trigger before its
    // superclass.
    if super::guardian::is_guardian(mob.mob_type) {
        return super::guardian::hurt_server(me, mob, ctx, source, amount);
    }
    // `Axolotl.hurtServer` 在父类之前做装死判定（`PLAY_DEAD_TICKS`）。
    // `Axolotl.hurtServer` runs the play-dead roll before the superclass.
    if mob.mob_type == super::MobType::Axolotl {
        let has_source = source.attacker.is_some() || source.direct.is_some();
        super::axolotl::maybe_play_dead(me, mob, amount, has_source);
    }
    // `ArmorStand.hurtServer`：两段式摇晃与破坏掉落，不走通用活体受伤。
    // `ArmorStand.hurtServer`: the two-hit wobble and breaking drops, not the
    // generic living hurt path.
    if mob.mob_type == super::MobType::ArmorStand {
        return super::armor_stand::hurt_server(me, mob, ctx, source, amount);
    }
    // `Hoglin.hurtServer` / `Zoglin.hurtServer`：父类打中了、来源是活体，再记仇。
    // `Hoglin.hurtServer` / `Zoglin.hurtServer`: after a landed hit from a living source,
    // react to the attacker.
    if matches!(
        mob.mob_type,
        super::MobType::Hoglin | super::MobType::Zoglin
    ) {
        let hurt = living_hurt_server(me, mob, ctx, source, amount);
        if hurt && source.living_attacker().is_some() {
            super::hoglin_ai::after_hurt(me, mob, ctx, &source);
        }
        return hurt;
    }
    // `Piglin.hurtServer` / `PiglinBrute.hurtServer`：真受了伤、来源实体是活物时
    // `wasHurtBy`。
    // `Piglin.hurtServer` / `PiglinBrute.hurtServer`: `wasHurtBy` when the hit lands and
    // the source entity is living.
    if super::piglin::is_piglin(mob.mob_type) {
        let hurt = living_hurt_server(me, mob, ctx, source, amount);
        if hurt && let Some(attacker) = source.attacker {
            super::piglin_ai::was_hurt_by(me, mob, ctx, attacker, &source);
        }
        return hurt;
    }
    // `AbstractNautilus.hurtServer`：受了伤、来源实体是活物时 `NautilusAi.setAngerTarget`。
    // `AbstractNautilus.hurtServer`: `NautilusAi.setAngerTarget` when the hit lands and the
    // source entity is living.
    if matches!(
        mob.mob_type,
        super::MobType::Nautilus | super::MobType::ZombieNautilus
    ) {
        let hurt = living_hurt_server_with_actor(me, mob, ctx, source, amount, actor);
        if hurt && let Some(attacker) = source.living_attacker() {
            super::nautilus_ai::set_anger_target(me, mob, ctx, attacker, &source);
        }
        return hurt;
    }
    let hurt = living_hurt_server_with_actor(me, mob, ctx, source, amount, actor);
    if hurt
        && mob.mob_type.is_zombie()
        && ctx.blocks().difficulty() == 3
        && let Some(target) = super::goals::combat_target(me, mob, ctx)
            .map(|t| t.uid)
            .or_else(|| source.living_attacker())
        && f64::from(me.random.next_float())
            < mob
                .attributes
                .value(mc_bamboo_data::registries::attribute::SPAWN_REINFORCEMENTS)
    {
        let rules = ctx.blocks().block_game_rules();
        if rules.spawn_mobs && rules.spawn_monsters {
            let valid = ctx
                .blocks()
                .player_by_uid(target)
                .map(super::neutral::LoadedTarget::player)
                .or_else(|| super::neutral::LoadedTarget::mob(&ctx.other(target)?))
                .is_some_and(|target| target.attackable);
            ctx.reinforce_zombie(me, mob, target, valid);
        }
    }
    hurt
}

/// `isInvulnerableTo` 里已建模的部分：已移除，或无敌且伤害不能穿透。
///
/// The modelled part of `isInvulnerableTo`: removed, or invulnerable to a source that
/// does not bypass it.
pub(super) fn is_invulnerable_to(me: &Entity, mob: &Mob, source: &DamageSource) -> bool {
    // `Ghast.isInvulnerableTo`：反弹火球只看 `isInvulnerable()`，不走 `Mob.isInvulnerableTo`
    // （所以防火也挡不住它）。
    // `Ghast.isInvulnerableTo`: a reflected fireball only checks `isInvulnerable()` and skips
    // `Mob.isInvulnerableTo` (so fire immunity does not stop it).
    if mob.mob_type == super::MobType::Ghast && super::ghast::is_reflected_fireball(source) {
        return mob.invulnerable && !source.kind.bypasses_invulnerability();
    }
    // `Warden.isInvulnerableTo`：钻出 / 钻入时，除 `BYPASSES_INVULNERABILITY` 外一律无敌。
    // `Warden.isInvulnerableTo`: invulnerable while emerging or digging, except for
    // damage tagged `BYPASSES_INVULNERABILITY`.
    let digging_invulnerable = mob.mob_type == super::MobType::Warden
        && mob.warden.pose.is_digging_or_emerging()
        && !source.kind.bypasses_invulnerability();
    // `Entity.isInvulnerableToBase`：防火的类型不吃 `#is_fire` 的伤害。
    // `Entity.isInvulnerableToBase`: fire-immune types ignore `#is_fire` damage.
    let fire_immune = source.kind.is_fire() && mob.mob_type.fire_immune();
    me.removed
        || digging_invulnerable
        || fire_immune
        || ((mob.invulnerable || mob.invulnerable_time > 0)
            && !source.kind.bypasses_invulnerability()
            && !source.creative_player)
        // `LivingEntity.isInvulnerableTo` 的 `EnchantmentHelper.isImmuneToDamage`。
        // `EnchantmentHelper.isImmuneToDamage` in `LivingEntity.isInvulnerableTo`.
        || super::damage::immune_to_damage_from(equipment_in_order(mob), source)
}

/// 生物的装备，按官方 `EquipmentSlot.VALUES` 的顺序（附魔效果的遍历顺序）。
///
/// A mob's equipment in official `EquipmentSlot.VALUES` order (the enchantment-effect
/// iteration order).
pub(crate) fn equipment_in_order(
    mob: &Mob,
) -> impl Iterator<
    Item = (
        mc_bamboo_protocol::packet::play::EquipmentSlot,
        &mc_bamboo_protocol::item::ItemStack,
    ),
> {
    super::equipment::SLOTS
        .into_iter()
        .map(|slot| (slot, mob.equipment.get(slot)))
}

/// `Entity.isOnFire()` 的服务端：防火的类型恒假，烈焰人看自己的蓄力位
/// （`Blaze.isOnFire` 覆写成 `isCharged`），其余看剩余着火刻数。
///
/// Server-side `Entity.isOnFire()`: always false for fire-immune types, the charge bit
/// for blazes (`Blaze.isOnFire` returns `isCharged`), the remaining fire ticks otherwise.
pub(crate) fn is_on_fire(remaining_fire_ticks: i32, mob: &Mob) -> bool {
    if mob.mob_type == super::MobType::Blaze {
        return mob.blaze.charged;
    }
    !mob.mob_type.fire_immune() && remaining_fire_ticks > 0
}

/// `LivingEntity.hurtServer`。
pub(super) fn living_hurt_server(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
) -> bool {
    living_hurt_server_with_actor(me, mob, ctx, source, amount, None)
}

pub(crate) fn living_hurt_server_with_actor(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
    actor: Option<(&Entity, &Mob)>,
) -> bool {
    if is_invulnerable_to(me, mob, &source) {
        return false;
    }
    // `Wolf.hurtServer`：没有免疫就先站起来，再走 `super.hurtServer`。
    // `Wolf.hurtServer` stands the wolf up before `super.hurtServer`.
    super::wolf::before_hurt(mob);
    if mob.is_dead_or_dying() {
        return false;
    }
    if mob.mob_type == super::MobType::Enderman {
        if source.kind.is_projectile() {
            super::enderman::dodge_projectile(me, mob, ctx);
            return false;
        }
        // `Enderman.hurtServer`：直接实体是投掷药水时走 `hurtWithCleanWater`（只有水瓶真打），
        // 然后照样连试 64 次传送。
        // `Enderman.hurtServer`: a thrown potion as the direct entity goes through
        // `hurtWithCleanWater` (only water hurts), then up to 64 teleport attempts.
        if let Some(water) = source.thrown_potion {
            let hurt = water && hurt_living(me, mob, ctx, source, amount, actor);
            super::enderman::dodge_projectile(me, mob, ctx);
            return hurt;
        }
        let result = hurt_living(me, mob, ctx, source, amount, actor);
        super::enderman::after_hurt(me, mob, ctx, source);
        return result;
    }
    hurt_living(me, mob, ctx, source, amount, actor)
}

fn hurt_living(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
    actor: Option<(&Entity, &Mob)>,
) -> bool {
    // 抗火在受伤冷却、音效及攻击者归因之前拒绝火焰伤害。
    // Fire Resistance rejects fire damage before cooldowns, sounds, or attacker bookkeeping.
    if source.kind.is_fire() && mob.effects.has(mob_effect::FIRE_RESISTANCE) {
        return false;
    }
    // `LivingEntity.hurtServer`：睡在床上受伤先起床。
    // `LivingEntity.hurtServer`: wake up before taking damage.
    if mob.mob_type == super::MobType::Villager && mob.villager.sleeping {
        super::villager::stop_sleeping(me, mob, None, ctx);
    }
    mob.no_action_time = 0;
    let mut amount = if amount < 0.0 { 0.0 } else { amount };
    // 官方 `f4`：夹到非负后、头盔折算前的伤害，`PLAYER_HURT_ENTITY` 的 `dealt`。
    // Vanilla `f4`: the amount clamped to non-negative, before the helmet, for the
    // `dealt` of `PLAYER_HURT_ENTITY`.
    let dealt = amount;
    // `DAMAGES_HELMET`（下落的铁砧、方块、钟乳石）：头上有任何东西都先 `hurtHelmet`
    // （生物的是空方法）再乘 0.75，在冷却判定之前。
    // `DAMAGES_HELMET` (falling anvils, blocks and stalactites): with anything on the head,
    // `hurtHelmet` (a no-op for mobs) and then 0.75, before the cooldown check.
    if source.kind.damages_helmet()
        && !mob
            .equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
            .is_empty()
    {
        amount *= 0.75;
    }
    if amount.is_nan() || amount.is_infinite() {
        amount = f32::MAX;
    }
    let heard = crate::entity::hooks::active(crate::entity::hooks::DAMAGED)
        .then_some((mob.health, mob.absorption));
    let full_hit = if mob.damage_cooldown as f32 > 10.0 {
        if amount <= mob.last_hurt {
            return false;
        }
        actually_hurt(me, mob, ctx, source, amount - mob.last_hurt);
        after_actually_hurt(me, mob, ctx, &source);
        mob.last_hurt = amount;
        false
    } else {
        mob.last_hurt = amount;
        mob.damage_cooldown = 20;
        actually_hurt(me, mob, ctx, source, amount);
        after_actually_hurt(me, mob, ctx, &source);
        mob.hurt_duration = 10;
        mob.hurt_time = mob.hurt_duration;
        true
    };
    blame_source_for_damage(me, mob, ctx, &source);
    if full_hit {
        mob.events.push(MobEvent::Damage {
            kind: source.kind,
            attacker: source.attacker,
            direct: source.direct,
        });
        if !source.kind.no_impact() {
            mob.hurt_marked = true;
        }
        if !source.kind.no_knockback() && source.post_attack != PostAttack::Still {
            default_knockback(me, mob, ctx, &source, amount, actor);
        }
    }
    let after = (mob.health, mob.absorption);
    let dying = mob.is_dead_or_dying();
    // `checkTotemDeathProtection`：手里的不死图腾救下来时既不放死亡音也不死。
    // `checkTotemDeathProtection`: a totem in hand saves the mob, with neither the
    // death sound nor `die`.
    let killed = dying && !check_totem_death_protection(me, mob, ctx, &source);
    if let Some(before) = heard {
        notify_damaged(me, mob, ctx, &source, before, after, killed);
    }
    if dying {
        if killed {
            if full_hit {
                let pitch = voice_pitch(me, mob);
                let sound = voice_of(mob, Voice::Death, me.in_water);
                play_sound(me, mob, sound, sound_volume(mob), pitch);
                play_secondary_hurt_sound(me, mob, &source);
            }
            die(me, mob, ctx, source);
        }
    } else if full_hit {
        // `Mob.playHurtSound`：先重置叫声计时，再取音高；狼铠吸收时换成铠甲受伤声。
        mob.ambient_sound_time = -if mob.mob_type == super::MobType::HappyGhast {
            super::happy_ghast::ambient_sound_interval(me.passengers.is_empty())
        } else {
            mob.mob_type.ambient_sound_interval()
        };
        let pitch = voice_pitch(me, mob);
        let sound = if super::wolf::can_armor_absorb(mob, source) {
            super::wolf::SOUND_ARMOR_DAMAGE
        } else {
            voice_of(mob, Voice::Hurt, me.in_water)
        };
        play_sound(me, mob, sound, sound_volume(mob), pitch);
        play_secondary_hurt_sound(me, mob, &source);
    }
    mob.last_damage_source = Some(source);
    mob.last_damage_stamp = ctx.blocks().game_time();
    // 记下 `lastDamageSource` 之后每个效果的 `onMobHurt`：寄生生蠹虫。
    // Each effect's `onMobHurt` right after `lastDamageSource`: infested spawns silverfish.
    super::trial_effects::on_mob_hurt(me, mob, ctx);
    if mob.mob_type.is_equine() {
        super::equine::after_hurt(me, mob);
    }
    // `hurtServer` 末尾：伤害的造成者是玩家时 `PLAYER_HURT_ENTITY.trigger(player, this,
    // source, dealt, taken, blocked)`。生物没有举盾格挡，`blocked` 恒假。
    // The end of `hurtServer`: `PLAYER_HURT_ENTITY.trigger(player, this, source, dealt,
    // taken, blocked)` when a player caused the damage. Mobs do not block with shields
    // here, so `blocked` is false.
    if source.attacker_is_player
        && let Some(player) = source.attacker
    {
        ctx.emit(
            Command::Advancement {
                player,
                event: crate::level::AdvancementEvent::PlayerHurtEntity {
                    victim: (me.id, mob.mob_type.entity_type()),
                    hurt: crate::level::HurtFacts {
                        blow: killing_blow(&source),
                        direct: source.direct,
                        source: source.attacker,
                        dealt,
                        taken: amount,
                        blocked: false,
                    },
                },
            },
            me,
        );
    }
    true
}

/// 扣完血、死亡流程之前告诉监听方。血和吸收都没少的那一下不算。
/// Tell listeners after health was lost and before the death sequence. A hit that took neither
/// health nor absorption does not count.
#[cold]
pub(super) fn notify_damaged(
    me: &Entity,
    mob: &Mob,
    ctx: &dyn EntityCtx,
    source: &DamageSource,
    before: (f32, f32),
    after: (f32, f32),
    killed: bool,
) {
    use crate::entity::hooks::{Damaged, EntityEvent, Subject, detached_attack};
    if let Some(damaged) = Damaged::between(before, after, killed) {
        detached_attack(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Damaged(source, damaged),
            &|| ctx.attacking_item(source),
        );
    }
}

/// `LivingEntity.playSecondaryHurtSound`：荆棘伤害在受伤音 / 死亡音之后再放一声
/// `enchant.thorns.hit`。走 `level.playSound(null, ...)`，不看 `isSilent`，非玩家用 HOSTILE，
/// 音量音高都是 1。
///
/// `LivingEntity.playSecondaryHurtSound`: thorns damage plays `enchant.thorns.hit` after the
/// hurt / death sound. It goes through `level.playSound(null, ...)`, ignores `isSilent`, uses
/// HOSTILE for non-players, and has volume and pitch 1.
fn play_secondary_hurt_sound(me: &Entity, mob: &mut Mob, source: &DamageSource) {
    if source.kind != DamageKind::Thorns {
        return;
    }
    mob.events.push(MobEvent::Sound {
        sound: "minecraft:enchant.thorns.hit",
        volume: 1.0,
        pitch: if crate::entity::post_attack::oracle_break() == 4 {
            0.5
        } else {
            1.0
        },
        position: me.position,
        hostile: true,
        seed: None,
    });
}

/// `LivingEntity.checkTotemDeathProtection`：`#bypasses_invulnerability` 的伤害救不了；
/// 先主手后副手找带 `death_protection` 的物品，找到就扣一个，血量设成 1，按组件跑
/// 死亡效果（不死图腾：清空效果、按概率挂再生 / 伤害吸收 / 抗火），最后广播 35 号
/// 实体事件。
///
/// `LivingEntity.checkTotemDeathProtection`: `#bypasses_invulnerability` damage cannot
/// be survived; otherwise the first `death_protection` item in the main then the off
/// hand loses one, health becomes 1, its death effects run (the totem clears effects
/// and adds regeneration, absorption and fire resistance) and entity event 35 goes out.
pub(crate) fn check_totem_death_protection(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: &DamageSource,
) -> bool {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    if source.kind.bypasses_invulnerability() {
        return false;
    }
    use crate::entity::hooks::{self, EntityEvent, Subject};
    use mc_bamboo_core::Hand;
    let found = [
        (EquipmentSlot::MainHand, Hand::Main),
        (EquipmentSlot::OffHand, Hand::Off),
    ]
    .into_iter()
    .find_map(|(slot, hand)| {
        let stack = mob.equipment.get(slot);
        crate::shield::death_protection(stack).map(|effects| (slot, (hand, stack.item), effects))
    });
    let listening = hooks::active(hooks::RESURRECT);
    if listening
        && hooks::detached(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Resurrect(found.as_ref().map(|f| f.1)),
        )
    {
        return false;
    }
    let effects = if let Some((slot, _, effects)) = found {
        let mut rest = mob.equipment.get(slot).clone();
        rest.count -= 1;
        if rest.count <= 0 {
            rest = mc_bamboo_protocol::item::ItemStack::empty();
        }
        mob.equipment.set(slot, rest);
        effects
    } else if listening && let Some(effects) = crate::shield::default_death_protection() {
        effects
    } else {
        return false;
    };
    let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    mob.health = mth::clamp_f32(1.0, 0.0, max);
    for effect in &effects {
        apply_consume_effect(me, mob, ctx, effect);
    }
    mob.events.push(MobEvent::EntityEvent { event: 35 });
    true
}

/// `ConsumeEffect.apply` 落到生物身上：清空效果、按概率挂效果和随机传送（狐狸吃紫颂果）。
/// `ApplyStatusEffectsConsumeEffect` 不管概率多少都先取一次实体随机数。
///
/// `ConsumeEffect.apply` on a mob: effect clearing, probabilistic effects and the random
/// teleport (a fox eating chorus fruit). `ApplyStatusEffectsConsumeEffect` always draws one
/// entity random first, whatever the probability.
pub(super) fn apply_consume_effect(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    effect: &mc_bamboo_protocol::components::value::ConsumeEffect,
) {
    use mc_bamboo_protocol::components::value::ConsumeEffect;
    match effect {
        ConsumeEffect::ClearAllEffects => {
            clear_effects(mob);
        }
        ConsumeEffect::ApplyEffects {
            effects,
            probability,
        } => {
            if me.random.next_float() >= *probability {
                return;
            }
            for instance in effects {
                let mut added = super::effects::EffectInstance::with_flags(
                    instance.effect,
                    instance.details.duration,
                    instance.details.amplifier,
                    instance.details.ambient,
                    instance.details.show_particles,
                );
                added.show_icon = instance.details.show_icon;
                add_effect(mob, added);
            }
        }
        ConsumeEffect::TeleportRandomly {
            diameter,
            directional_particles,
        } => {
            super::random_teleport::consume_teleport(
                me,
                mob,
                ctx,
                *diameter,
                *directional_particles,
            );
        }
        // `RemoveStatusEffectsConsumeEffect`：集合里每个效果各 `removeEffect` 一次。
        // `RemoveStatusEffectsConsumeEffect`: `removeEffect` for each effect in the set.
        ConsumeEffect::RemoveEffects { effects } => {
            use mc_bamboo_protocol::components::cursor::HolderSet;
            match effects {
                HolderSet::Ids(ids) => {
                    for &effect in ids {
                        remove_effect(mob, effect);
                    }
                }
                HolderSet::Tag(name) => {
                    let total = mc_bamboo_data::registries::mob_effect::TOTAL;
                    for effect in 0..i32::try_from(total).unwrap_or(0) {
                        if mc_bamboo_data::in_tag("minecraft:mob_effect", name, effect) {
                            remove_effect(mob, effect);
                        }
                    }
                }
            }
        }
        // `PlaySoundConsumeEffect`：`level.playSound(null, blockPosition(), sound,
        // getSoundSource(), 1, 1)`，在方块中心；内联音效按标识符和固定范围原样发。
        // `PlaySoundConsumeEffect`: `level.playSound(null, blockPosition(), sound,
        // getSoundSource(), 1, 1)` at the block centre; inline sounds go out by identifier and
        // fixed range.
        ConsumeEffect::PlaySound { sound } => {
            use mc_bamboo_protocol::components::cursor::Holder;
            let block = me.block_position();
            let position = Vec3::new(
                f64::from(block.x) + 0.5,
                f64::from(block.y) + 0.5,
                f64::from(block.z) + 0.5,
            );
            let hostile = mob.mob_type.sound_is_hostile();
            if let Holder::Inline(event) = sound {
                mob.events.push(MobEvent::InlineSound {
                    location: event.location.clone(),
                    fixed_range: event.fixed_range,
                    volume: 1.0,
                    pitch: 1.0,
                    position,
                    hostile,
                });
            } else if let Some(sound) = registered_sound_name(sound) {
                mob.events.push(MobEvent::Sound {
                    sound,
                    volume: 1.0,
                    pitch: 1.0,
                    position,
                    hostile,
                    seed: None,
                });
            }
        }
    }
}

/// 物种覆写的 `actuallyHurt` 在 `super` 之后的那部分。
///
/// The part of species `actuallyHurt` overrides after `super`.
fn after_actually_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: &DamageSource,
) {
    if mob.mob_type == super::MobType::Armadillo {
        super::armadillo::after_actually_hurt(me, mob, ctx, source);
    }
    if mob.mob_type == super::MobType::CopperGolem {
        super::copper_golem::after_hurt(mob);
    }
}

/// `Animal.actuallyHurt` → `LivingEntity.actuallyHurt`。
fn actually_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    amount: f32,
) {
    use mc_bamboo_data::registries::custom_stat;
    // `Camel.actuallyHurt` 在 `super` 之前 `standUpInstantly()`（先发 `ENTITY_ACTION`）。
    // `Camel.actuallyHurt` calls `standUpInstantly()` before `super` (`ENTITY_ACTION` before `ENTITY_DAMAGE`).
    if mob.mob_type.is_camel() {
        let time = ctx.blocks().game_time();
        super::camel::after_actually_hurt(me, mob, ctx, time);
    }
    // `Wolf.actuallyHurt`：狼铠把这次伤害全吸收掉，只扣耐久、不掉血。
    // `Wolf.actuallyHurt`: wolf armour absorbs the hit, spending durability only.
    if super::wolf::can_armor_absorb(mob, source) {
        super::wolf::absorb_hurt(me, mob, amount);
        return;
    }
    mob.in_love = 0;
    let mut amount = amount;
    if !source.kind.bypasses_armor() {
        if mob.mob_type == super::MobType::Wolf {
            super::wolf::hurt_body_armor(mob, ctx.blocks(), source.kind, amount);
        }
        let armor = mth::floor(mob.attributes.value(attribute::ARMOR)) as f32;
        let toughness = mob.attributes.value(attribute::ARMOR_TOUGHNESS) as f32;
        let factor = 2.0 + toughness / 4.0;
        let effective = mth::clamp_f32(armor - amount / factor, armor * 0.2, 20.0);
        // 破甲附魔：`effective/25` 加上武器偏移再夹到 [0,1]（同 `CombatRules`）。
        // Breach: `effective/25` plus the weapon offset, clamped to [0,1].
        let fraction = mth::clamp_f32(effective / 25.0 + source.armor_effectiveness, 0.0, 1.0);
        amount *= 1.0 - fraction;
    }
    // `LivingEntity.getDamageAfterMagicAbsorb`：抗性效果，再是附魔减伤，和玩家同一个函数。
    // `LivingEntity.getDamageAfterMagicAbsorb`: resistance, then enchantment protection, the
    // same function players use.
    let (reduced, resisted) = super::damage::magic_absorb(
        amount,
        source.kind,
        mob.effects.amplifier(mob_effect::RESISTANCE),
        || super::damage::damage_protection_from(equipment_in_order(mob), &source),
    );
    amount = reduced;
    // 女巫覆写了它：先走父类，再把魔法 / 荆棘乘 0.15、自己打自己的伤害清零。
    // The witch override: the superclass first, then magic and thorns times 0.15 and
    // self-inflicted damage zeroed.
    if mob.mob_type == super::MobType::Witch {
        amount = super::witch::damage_after_magic_absorb(source, amount, me.id);
    }
    let before = amount;
    amount = mth::java_max_f32(amount - mob.absorption, 0.0);
    let absorbed = before - amount;
    mob.absorption = (mob.absorption - absorbed).max(0.0);
    if source.attacker_is_player
        && let Some(player) = source.attacker
    {
        for (stat, value) in [
            (custom_stat::DAMAGE_DEALT_RESISTED, resisted),
            (custom_stat::DAMAGE_DEALT_ABSORBED, absorbed),
        ] {
            if value > 0.0 && value < 3.402_823_5e37 {
                let amount = crate::shield::java_round(value * 10.0);
                ctx.emit(
                    Command::AwardCustomStat {
                        player,
                        stat,
                        amount,
                    },
                    me,
                );
            }
        }
    }
    if amount == 0.0 {
        return;
    }
    let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
    if mob.tame.owner.is_some() && super::tame::is_tamable(mob.mob_type) {
        super::tame::combat::record(me, mob, ctx.blocks(), source, amount);
    }
    #[cfg(feature = "oracle-samples")]
    {
        mob.combat_damage_bits = amount.to_bits();
    }
    mob.health = mth::clamp_f32(mob.health - amount, 0.0, max);
    // 扣血之后 `this.gameEvent(ENTITY_DAMAGE)`：来源是自己，在自己的位置。
    // `this.gameEvent(ENTITY_DAMAGE)` after the health drops: from this mob at its position.
    own_game_event(me, ctx, crate::game_event::GameEvent::EntityDamage);
}

/// `ItemStack.causeUseVibration(this, event)`：栈带 `use_effects` 且 `interact_vibrations`
/// 为真（空栈读不到组件）时，以生物自己为源发 `ITEM_INTERACT_START` / `FINISH`。
///
/// `ItemStack.causeUseVibration(this, event)`: with `use_effects` and `interact_vibrations`
/// set (an empty stack has no components), emit `ITEM_INTERACT_START` / `FINISH` from the
/// mob itself.
pub(crate) fn cause_use_vibration(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    stack: &mc_bamboo_protocol::item::ItemStack,
    event: crate::game_event::GameEvent,
) {
    if crate::world::use_vibrations(stack) {
        own_game_event(me, ctx, event);
    }
}

/// `Entity.gameEvent(event)`：来源是自己、在自己当前的位置。
///
/// `Entity.gameEvent(event)`: from this entity at its current position.
pub(crate) fn own_game_event(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    event: crate::game_event::GameEvent,
) {
    ctx.emit(
        Command::GameEvent {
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

/// `LivingEntity.onEquipItem` 的游戏事件那一步（生物的 `doesEmitEquipEvent` 恒真）：新旧
/// 不是同一物品同一组件、实体已经 tick 过（`firstTick` 为假）时，新物品带 `equippable`
/// 发 `EQUIP`，否则发 `UNEQUIP`——拿上不能穿戴的东西（竹子、浆果）也算 `UNEQUIP`。
/// 装备声在各调用方自己放。
///
/// The game event step of `LivingEntity.onEquipItem` (mobs always pass
/// `doesEmitEquipEvent`): when the stacks differ and the entity has ticked (`firstTick` is
/// false), `EQUIP` if the new stack is equippable, otherwise `UNEQUIP` — holding something
/// that cannot be worn (bamboo, berries) counts as `UNEQUIP` too. Callers play the equip
/// sound themselves.
pub(crate) fn equip_event_kind(
    me: &Entity,
    old: &mc_bamboo_protocol::item::ItemStack,
    new: &mc_bamboo_protocol::item::ItemStack,
) -> Option<crate::game_event::GameEvent> {
    if me.first_tick || old.is_same_item_same_components(new) {
        return None;
    }
    Some(if super::equine::interact::equippable(new).is_some() {
        crate::game_event::GameEvent::Equip
    } else {
        crate::game_event::GameEvent::Unequip
    })
}

/// 在生物 tick 里发 [`equip_event_kind`] 的事件，来源是自己、在自己的位置。
///
/// Emits the [`equip_event_kind`] event from a mob tick, sourced by the mob at its position.
pub(crate) fn equip_event(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    old: &mc_bamboo_protocol::item::ItemStack,
    new: &mc_bamboo_protocol::item::ItemStack,
) {
    if let Some(event) = equip_event_kind(me, old, new) {
        own_game_event(me, ctx, event);
    }
}

/// 落地层版本的 [`equip_event`]：命令落地时已经拿不到 `EntityCtx`，直接发到世界。
///
/// The landing-layer form of [`equip_event`]: commands land without an `EntityCtx`, so
/// post straight to the world.
pub(crate) fn equip_event_in_world(
    me: &Entity,
    world: &mut crate::World<'_>,
    old: &mc_bamboo_protocol::item::ItemStack,
    new: &mc_bamboo_protocol::item::ItemStack,
) {
    if !world.has_game_event_observers() {
        return;
    }
    if let Some(event) = equip_event_kind(me, old, new) {
        world.game_event_with_entity(event, me.position, Some(me.id), None);
    }
}

/// `LivingEntity.onEquipItem`（`setItemSlot` 里，生物的 `doesEmitEquipEvent` 恒真）：实体
/// 已经 tick 过、新旧不是同一物品同一组件时，新物品的 `equippable` 正好指向这一格、生物不
/// 静音就用自己的随机源取 `nextLong` 当种子放装备声；然后发 `EQUIP`（新物品没有
/// `equippable` 时是 `UNEQUIP`）游戏事件。
///
/// `LivingEntity.onEquipItem` (inside `setItemSlot`; mobs always pass
/// `doesEmitEquipEvent`): once the entity has ticked and the stacks differ, a new stack
/// whose `equippable` names this slot plays its equip sound on a `nextLong` seed from the
/// mob's random unless silent; then the `EQUIP` game event (`UNEQUIP` without
/// `equippable`).
pub(crate) fn on_equip_item(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
    old: &mc_bamboo_protocol::item::ItemStack,
    new: &mc_bamboo_protocol::item::ItemStack,
) {
    if let Some(event) = on_equip_item_effects(me, mob, slot, old, new) {
        own_game_event(me, ctx, event);
    }
}

/// [`on_equip_item`] 拿不到 `EntityCtx` 的版本（交互里用）：装备声照样放、`nextLong`
/// 照样取，把要发的 `EQUIP` / `UNEQUIP` 交回调用方。
///
/// The [`on_equip_item`] form for paths without an `EntityCtx` (interactions): the equip
/// sound and its `nextLong` happen here; the `EQUIP` / `UNEQUIP` to post is returned.
pub(crate) fn on_equip_item_effects(
    me: &mut Entity,
    mob: &mut Mob,
    slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
    old: &mc_bamboo_protocol::item::ItemStack,
    new: &mc_bamboo_protocol::item::ItemStack,
) -> Option<crate::game_event::GameEvent> {
    if me.first_tick || old.is_same_item_same_components(new) {
        return None;
    }
    let equippable = super::equine::interact::equippable(new);
    if !mob.silent
        && let Some(equippable) = &equippable
        && super::equipment::equipment_slot_from_registry(equippable.slot) == slot
    {
        let seed = me.random.next_long();
        if let Some(sound) = registered_sound_name(&equippable.equip_sound) {
            mob.events.push(MobEvent::Sound {
                sound,
                volume: 1.0,
                pitch: 1.0,
                position: me.position,
                hostile: mob.mob_type.sound_is_hostile(),
                seed: Some(seed),
            });
        }
    }
    Some(if equippable.is_some() {
        crate::game_event::GameEvent::Equip
    } else {
        crate::game_event::GameEvent::Unequip
    })
}

/// 注册表里的音效名；内联的音效没有名字。
///
/// The registered sound name; inline sounds have none.
pub(crate) fn registered_sound_name(
    sound: &mc_bamboo_protocol::components::cursor::Holder<
        mc_bamboo_protocol::components::value::SoundEvent,
    >,
) -> Option<&'static str> {
    match sound {
        mc_bamboo_protocol::components::cursor::Holder::Id(id) => usize::try_from(*id)
            .ok()
            .and_then(|id| mc_bamboo_data::sounds::SOUND_EVENTS.get(id))
            .map(|sound| sound.name),
        mc_bamboo_protocol::components::cursor::Holder::Inline(_) => None,
    }
}

fn default_knockback(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    source: &DamageSource,
    amount: f32,
    actor: Option<(&Entity, &Mob)>,
) {
    let (dx, dz) = source.knockback_direction(me.position).unwrap_or_default();
    if mob.mob_type == MobType::SulfurCube
        && super::sulfur_cube::has_body_item(mob)
        && let Some(view) = source.attacker.and_then(|id| {
            actor
                .filter(|(me, _)| me.id == id)
                .map(|(me, mob)| super::sulfur_cube::Hitter::held(me, mob))
                .or_else(|| super::sulfur_cube::Hitter::of(ctx, id))
        })
    {
        super::sulfur_cube::knockback(me, mob, view, (dx, dz), amount, None);
        return;
    }
    knockback(me, mob, f64::from(0.4_f32), dx, dz);
}

/// `LivingEntity.knockback`。
pub(crate) fn knockback(me: &mut Entity, mob: &mut Mob, strength: f64, dx: f64, dz: f64) {
    // `EnderDragon.knockback`：坐着时不被击退。 / A sitting dragon ignores knockback.
    if mob.mob_type == super::MobType::EnderDragon && super::ender_dragon::ignores_knockback(mob) {
        return;
    }
    let strength = strength * (1.0 - mob.attributes.value(attribute::KNOCKBACK_RESISTANCE));
    if strength <= 0.0 {
        return;
    }
    // 官方在这里置 `needsSync`，留到下一次 `sendChanges`。
    // Vanilla sets `needsSync` here and keeps it until the next `sendChanges`.
    let (mut dx, mut dz) = (dx, dz);
    let delta = me.delta;
    while dx * dx + dz * dz < f64::from(1.0e-5_f32) {
        dx = (me.random.next_double() - me.random.next_double()) * 0.01;
        dz = (me.random.next_double() - me.random.next_double()) * 0.01;
    }
    let push = Vec3::new(dx, 0.0, dz).normalize().scale(strength);
    // `Shulker.setDeltaMovement` 是空方法：取过随机数、置过 `needsSync`，速度仍是 0。
    // `Shulker.setDeltaMovement` is empty: the draws and `needsSync` stay, the velocity is 0.
    if mob.mob_type == super::MobType::Shulker {
        mob.knockback_sync = true;
        return;
    }
    let velocity = std::cell::Cell::new(Vec3::new(
        delta.x / 2.0 - push.x,
        if me.on_ground {
            mth::java_min(0.4, delta.y / 2.0 + strength)
        } else {
            delta.y
        },
        delta.z / 2.0 - push.z,
    ));
    use crate::entity::hooks::{self, EntityEvent, Subject};
    if hooks::active(hooks::KNOCKBACK)
        && hooks::detached(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Knockback(strength, &velocity),
        )
    {
        return;
    }
    mob.knockback_sync = true;
    me.delta = velocity.get();
}

/// 对拍直接触发攻击，跳过选敌和寻路。
/// Trigger an attack without target selection or pathfinding.
#[cfg(feature = "oracle-samples")]
pub fn attack_for_oracle(me: &mut Entity, ctx: &mut dyn EntityCtx, target: i32) {
    me.with_mob(|me, mob| {
        let Some(player) = super::goals::player_by_uid(ctx.blocks(), target) else {
            return;
        };
        let victim = super::goals::CombatTarget::player(player, true);
        match mob.mob_type {
            MobType::Creeper => mob.creeper.ignited = true,
            MobType::Evoker => ctx.emit(
                Command::SpawnFangs {
                    position: victim.position,
                    y_rot: 0.0,
                    delay: 0,
                    owner: me.id,
                    owner_uuid: me.uuid,
                },
                me,
            ),
            MobType::Guardian | MobType::ElderGuardian => {
                mob.set_attack_target(Some(target));
                mob.guardian.attack_time = super::guardian::attack_duration(mob.mob_type) - 1;
                super::goals::tick_goal(&mut super::goals::Goal::GuardianAttack, me, mob, ctx);
            }
            MobType::Warden => {
                super::warden_ai::sonic_boom_damage(me, mob, ctx, target, victim.eye_position())
            }
            MobType::IronGolem => super::iron_golem::do_hurt_target(me, mob, ctx, victim),
            MobType::Skeleton | MobType::Stray => {
                if let Some(slot) = super::skeleton::bow_slot(mob) {
                    super::skeleton::shoot(me, mob, ctx, victim, slot);
                }
            }
            _ => do_hurt_target(me, mob, ctx, target),
        }
    });
}

/// `Mob.doHurtTarget`：ATTACK_DAMAGE 加空手的伤害修正，再走玩家/生物的伤害入口。
///
/// `Mob.doHurtTarget`: ATTACK_DAMAGE through the player / mob hurt path.
pub(crate) fn do_hurt_target(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    target: crate::entity::EntityUid,
) {
    // `Creeper.doHurtTarget` 直接返回真：近战目标只负责追，伤害全靠爆炸。
    // `Creeper.doHurtTarget` just returns true: melee only chases, the blast does the damage.
    if mob.mob_type == super::MobType::Creeper {
        return;
    }
    // `Ravager.doHurtTarget`：先记 `attackTick = 10`、4 号事件和攻击声，再打。
    // `Ravager.doHurtTarget`: set `attackTick = 10`, event 4 and the attack sound first.
    if mob.mob_type == super::MobType::Ravager {
        super::ravager::start_attack(me, mob);
    }
    let raw_damage = mob.attributes.value(attribute::ATTACK_DAMAGE).max(0.0);
    // `Bee.doHurtTarget` 把攻击力先截成整数再转浮点：`(float)(int)getAttributeValue(ATTACK_DAMAGE)`。
    // `Bee.doHurtTarget` truncates attack damage to `int` before casting to `float`.
    let mut amount = if mob.mob_type == super::MobType::Bee {
        (raw_damage as i32) as f32
    } else {
        raw_damage as f32
    };
    // `Panda.doHurtTarget`：不咬回去的好斗熊猫记下这一口，`PandaHurtByTargetGoal` 会停手。
    // `Panda.doHurtTarget`: a non-aggressive panda records the bite so its goal stops.
    let bites = mob.mob_type == super::MobType::Panda;
    if bites && !mob.panda.is_aggressive() {
        mob.panda.did_bite = true;
    }
    let mut source = DamageSource::environment(if mob.mob_type == super::MobType::Bee {
        DamageKind::Sting
    } else {
        DamageKind::MobAttack
    })
    .with_non_player_cause(true);
    source.attacker = Some(me.id);
    source.direct = Some(me.id);
    source.attacker_uuid = Some(me.uuid);
    source.post_attack = super::PostAttack::OnHurt;
    source.attacker_type = Some(mob.mob_type.entity_type());
    source.position = Some(me.position);
    if super::tame::is_tamable(mob.mob_type) && mob.tame.is_tame() {
        source.owner_credit = mob.tame.owner;
    }
    // `getSecondsToDisableBlocking`：生物不在用物品时 `getActiveItem()` 就是主手，
    // 主手武器的 `weapon` 组件决定能不能打掉举起的盾（卫道士的斧头）。
    // `getSecondsToDisableBlocking`: a mob not using an item has its main hand as the
    // active item, so the main-hand `weapon` decides whether a raised shield is knocked
    // down (a vindicator's axe).
    source.disable_blocking_seconds = crate::shield::weapon_disable_seconds(
        mob.equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand),
    );
    let held = mob
        .equipment
        .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand);
    let fall = me.fall_distance;
    if mob.mob_type != MobType::Bee
        && !mob.fall_flying
        && fall > 1.5
        && held.item == mc_bamboo_data::items::MACE
        && !held.is_empty()
    {
        source.kind = DamageKind::Mace;
        amount += super::melee_weapon::damage_bonus(held, fall, &mut || {
            ctx.blocks().level_random_float()
        });
    }
    let victim = if ctx.blocks().player_by_uid(target).is_some_and(|p| p.alive) {
        crate::entity::post_attack::Victim::Player(target)
    } else {
        crate::entity::post_attack::Victim::Mob(target)
    };
    MeleeHit {
        victim,
        source,
        amount,
        yaw: me.y_rot,
        lift: None,
        fall,
    }
    .attack(me, mob, ctx);
}

/// 攻击瞬间确定的事实。受理、格挡和命中后果共用一次真实的伤害判定。
///
/// Facts at the instant of attack. Blocking and hit effects share one damage result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeleeHit {
    pub(crate) victim: crate::entity::post_attack::Victim,
    pub(super) source: DamageSource,
    pub(super) amount: f32,
    pub(super) yaw: f32,
    pub(super) lift: Option<f64>,
    pub(super) fall: f64,
}

impl MeleeHit {
    pub(super) fn attack(self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        if !ctx.with_world(&mut |world| self.land(me, mob, world)) {
            ctx.emit(Command::MeleeHit(self), me);
        }
    }

    pub(crate) fn land(mut self, me: &mut Entity, mob: &mut Mob, world: &mut crate::World) {
        use crate::entity::{ctx::PreciseCtx, post_attack::Victim};
        let target = self.victim.uid();
        let lent =
            crate::entity::hooks::lend_weapon(world, me.id, || crate::entity::mob_weapon(mob));
        let mut ctx = PreciseCtx::new(world, me.id);
        let hurt = match self.victim {
            Victim::Player(_) => {
                let mut whole = me.clone();
                whole.kind = EntityKind::Mob(Box::new(mob.clone()));
                let attacker = whole.split().public;
                let (hurt, blocked) =
                    ctx.hurt_player_blocked(target, self.source, self.amount, me, &attacker);
                if mob.mob_type == MobType::Ravager
                    && let Some(blocked) = blocked
                {
                    super::ravager::blocked_by_item(me, mob, &mut ctx, blocked);
                }
                hurt
            }
            Victim::Mob(_) => {
                if mob.mob_type.is_zombie() && ctx.other(target).is_some_and(|other|
                    matches!(other.kind, KindPublic::Mob(public) if public.mob_type == MobType::Villager
                        && public.health > 0.0 && public.health <= self.amount)) {
                    self.source = self.source.with_zombie_attacker();
                    self.source.zombie_silent = mob.silent;
                    if ctx.blocks().difficulty() == 2 {
                        self.source = self.source.with_villager_conversion_roll(me.random.next_boolean());
                    }
                }
                world.hurt_mob_with_actor(target, self.source, self.amount, Some((me, mob)))
            }
        };
        drop(lent);
        let mut ctx = PreciseCtx::new(world, me.id);
        if hurt {
            self.after_hit(me, mob, &mut ctx);
        }
        if self.lift.is_none() && mob.mob_type != MobType::Bee {
            super::melee_weapon::post_piercing(me, mob, &mut ctx);
        }
        if hurt {
            self.after_species_hit(me, mob, world);
        }
        if self.lift.is_some() {
            play_sound(me, mob, "minecraft:entity.iron_golem.attack", 1.0, 1.0);
        }
    }

    fn after_hit(self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        use crate::entity::post_attack::Victim;
        let target = self.victim.uid();
        let player = matches!(self.victim, Victim::Player(_));
        if let Some(lift) = self.lift {
            if player {
                ctx.with_world(&mut |world| {
                    let scale = (1.0 - world.player_knockback_resistance(target)).max(0.0);
                    world.push_player(target, Vec3::new(0.0, f64::from(0.4_f32) * scale, 0.0));
                });
            } else {
                ctx.emit(Command::LiftMob { target, lift }, me);
            }
        } else if mob.mob_type != MobType::Bee {
            let knockback = (mob.attributes.value(attribute::ATTACK_KNOCKBACK) as f32) / 2.0;
            if knockback > 0.0 {
                let angle = f64::from(self.yaw * 0.017_453_292_f32);
                let dx = f64::from(mth::sin(angle));
                let dz = -f64::from(mth::cos(angle));
                let strength = f64::from(knockback);
                if player
                    || !ctx.with_world(&mut |world| {
                        world.knockback_mob_with(
                            target,
                            strength,
                            (dx, dz),
                            self.amount,
                            true,
                            |_| Some(super::sulfur_cube::Hitter::held(me, mob)),
                        );
                    })
                {
                    ctx.emit(
                        Command::ExtraKnockback {
                            target,
                            player,
                            strength,
                            dx,
                            dz,
                        },
                        me,
                    );
                }
                me.delta.x *= 0.6;
                me.delta.z *= 0.6;
            }
        }
        if self.source.kind == DamageKind::Mace {
            ctx.with_world(&mut |world| {
                super::melee_weapon::smash(world, me, mob, self.victim, self.fall)
            });
        }
        crate::entity::post_attack::after_held_hit(me, mob, ctx, self.victim, &self.source);
        if self.lift.is_none() && mob.mob_type != MobType::Bee {
            me.last_hurt_mob = Some((target, me.tick_count));
        }
        match mob.mob_type {
            MobType::Axolotl => play_sound(me, mob, "minecraft:entity.axolotl.attack", 1.0, 1.0),
            MobType::Dolphin => play_sound(me, mob, "minecraft:entity.dolphin.attack", 1.0, 1.0),
            MobType::Creaking => make_sound(me, mob, "minecraft:entity.creaking.attack"),
            _ => {}
        }
        if super::rabbit::is_evil(mob) {
            super::rabbit::play_attack_sound(me, mob);
        }
        if mob.mob_type == MobType::Panda {
            play_sound(me, mob, "minecraft:entity.panda.bite", 1.0, 1.0);
        }
    }

    fn after_species_hit(self, me: &mut Entity, mob: &mut Mob, world: &mut crate::World) {
        use crate::entity::post_attack::Victim;
        if mob.mob_type == MobType::Bee {
            match self.victim {
                Victim::Player(uid) => world.level_mut().sting_player_now(uid),
                Victim::Mob(uid) => {
                    world.with_entity_mut(uid, &mut |entity| {
                        entity.with_mob(|_, victim| victim.stingers.add());
                    });
                }
            }
        }
        // `CaveSpider` / `WitherSkeleton` / `Bee` / `Husk.doHurtTarget`：`addEffect(..., this)`。
        let effect_source = super::effects::EffectSource::of(me);
        let give_effect = |world: &mut crate::World, effect| match self.victim {
            Victim::Player(uid) => world.give_player_effect_from(uid, effect, Some(effect_source)),
            Victim::Mob(uid) => world.give_mob_effect(uid, effect),
        };
        if let Some(effect) = hit_effect(mob, world.difficulty()) {
            give_effect(world, effect);
        }
        if mob.mob_type.is_zombie()
            && mob
                .equipment
                .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
                .is_empty()
        {
            let difficulty = world.effective_difficulty(me.block_position());
            if is_on_fire(me.remaining_fire_ticks, mob) && me.random.next_float() < difficulty * 0.3
            {
                let ticks = 40 * difficulty as i32;
                let (uid, player) = match self.victim {
                    Victim::Player(uid) => (uid, true),
                    Victim::Mob(uid) => (uid, false),
                };
                world.ignite_after_hit(
                    uid,
                    player,
                    ticks,
                    crate::entity::hooks::CombustCause::Zombie,
                    Some(me.id),
                );
            }
            if mob.mob_type == MobType::Husk {
                give_effect(
                    world,
                    super::effects::EffectInstance::with_amplifier(
                        mob_effect::HUNGER,
                        140 * difficulty as i32,
                        0,
                    ),
                );
            }
        }
        if mob.mob_type == MobType::Bee {
            super::bee::after_attack(mob);
            play_sound(me, mob, "minecraft:entity.bee.sting", 1.0, 1.0);
        }
    }
}

/// 近战打中以后挂到目标身上的效果：洞穴蜘蛛 / 蜜蜂的中毒（按难度），凋灵骷髅的
/// `MobEffectInstance(WITHER, 200)`。
///
/// The effect a landed melee hit puts on the target: the cave spider / bee poison (by
/// difficulty) or the wither skeleton's `MobEffectInstance(WITHER, 200)`.
fn hit_effect(mob: &Mob, difficulty: i32) -> Option<super::effects::EffectInstance> {
    if mob.mob_type == super::MobType::WitherSkeleton {
        return Some(super::effects::EffectInstance::with_amplifier(
            mob_effect::WITHER,
            200,
            0,
        ));
    }
    super::bee::poison_instance(mob, difficulty)
}

/// 落地 `Command::HurtPlayer`（并行驱动的缓冲命令）：能当场落地就当场落地，
/// 否则转成 `Effect::HurtPlayer`，由游戏层在同一刻的效果阶段调正式的 `hurt_player`。
pub(crate) fn apply_hurt_player(
    world: &mut crate::world::World,
    me: &Entity,
    target: crate::entity::EntityUid,
    source: DamageSource,
    amount: f32,
) -> bool {
    let attacker = me.clone().split().public;
    world.hurt_player_from_mob(target, source, amount, Some(&attacker))
}

/// 落地 [`Command::EatBlock`]：重查目标方块仍在原位后再 `destroyBlock(pos, false)` 吃草，
/// 或在下面的草方块上发 2001 事件、以标志 2 换成泥土。
///
/// Applies [`Command::EatBlock`]: re-checks the target block before running
/// `destroyBlock(pos, false)` for a plant, or a 2001 event and a flag-2 swap to
/// dirt for the grass block below.
pub(crate) fn apply_eat_block(
    world: &mut crate::world::World,
    eater: super::super::EntityUid,
    pos: BlockPos,
    grass_below: bool,
) {
    // 世界方块事件拒绝时方块留着；吃草的动作和长毛照常，和 Paper 一样。
    // A vetoed change keeps the block; the eating itself still happens, as in Paper.
    if !grass_below {
        if world
            .block_state(pos)
            .is_tagged(block_tags::EDIBLE_FOR_SHEEP)
            && !world.vetoes_entity_change(eater, pos, world.fluid_state(pos).legacy_block())
        {
            world.destroy_block(pos, false, crate::world::UPDATE_LIMIT);
        }
        return;
    }
    if !world
        .block_state(pos)
        .is(mc_bamboo_data::blocks::GRASS_BLOCK)
        || world.vetoes_entity_change(
            eater,
            pos,
            crate::state::BlockState(mc_bamboo_data::blocks::DIRT),
        )
    {
        return;
    }
    world.push_effect(crate::Effect::Destroyed {
        pos,
        state: crate::state::BlockState(mc_bamboo_data::blocks::GRASS_BLOCK),
        except_initiator: false,
    });
    world.set_block(
        pos,
        crate::state::BlockState(mc_bamboo_data::blocks::DIRT),
        2,
    );
}

/// `LivingEntity.blameSourceForDamage`：`resolveMobResponsibleForDamage` 记仇，
/// `resolvePlayerResponsibleForDamage` 记 100 刻的玩家归属（驯服的狼算主人的）。
///
/// `LivingEntity.blameSourceForDamage`: `resolveMobResponsibleForDamage` keeps the grudge and
/// `resolvePlayerResponsibleForDamage` keeps the player credit for 100 ticks (a tamed wolf
/// credits its owner).
pub(super) fn blame_source_for_damage(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: &DamageSource,
) {
    // `resolveMobResponsibleForDamage` 只认 `LivingEntity`：下落方块不记仇。
    // `resolveMobResponsibleForDamage` only takes a `LivingEntity`: no grudge on a falling block.
    if let Some(attacker) = source.living_attacker() {
        // `resolveMobResponsibleForDamage`：`#no_anger`（山羊冲撞）不记仇，
        // `#no_anger_from_wind_charge` 里的生物（僵尸、骷髅、蜘蛛、史莱姆、旋风人等）挨了风弹也不记。
        // `resolveMobResponsibleForDamage`: `#no_anger` (a goat ram) leaves no grudge, and
        // neither does a wind charge on a `#no_anger_from_wind_charge` mob (zombies, skeletons,
        // spiders, slimes, breezes, ...).
        if !source.kind.no_anger()
            && !(source.kind == super::DamageKind::WindCharge
                && mob
                    .mob_type
                    .in_entity_tag("minecraft:no_anger_from_wind_charge"))
        {
            // `Villager.setLastHurtByMob`：攻击者记一条 `VILLAGER_HURT` 八卦；还活着且是玩家
            // 打的，冒愤怒粒子（实体事件 13）。
            // `Villager.setLastHurtByMob`: the attacker gets a `VILLAGER_HURT` gossip, and a
            // living villager hit by a player shows angry particles (entity event 13).
            if mob.mob_type == super::MobType::Villager
                && let Some(uuid) = source.attacker_uuid
            {
                super::villager::on_reputation_event_from(
                    mob,
                    ctx.blocks(),
                    super::villager::ReputationEvent::VillagerHurt,
                    uuid,
                );
                if is_alive(me, mob) && source.attacker_is_player {
                    mob.events.push(MobEvent::EntityEvent { event: 13 });
                }
            }
            mob.last_hurt_by_mob = Some(attacker);
            mob.last_hurt_by_mob_ref = source.attacker_uuid;
            mob.last_hurt_by_mob_timestamp = me.tick_count;
        }
        if source.attacker_is_player {
            mob.last_hurt_by_player = Some(attacker);
            mob.last_hurt_by_player_ref = source.attacker_uuid;
            mob.last_hurt_by_player_memory_time = 100;
        } else if let Some(owner) = source.owner_credit {
            // `resolvePlayerResponsibleForDamage`：驯服的狼咬的算主人的。
            // A tamed wolf's bite is credited to its owner.
            mob.last_hurt_by_player = None;
            mob.last_hurt_by_player_ref = Some(owner);
            mob.last_hurt_by_player_memory_time = 100;
        }
    }
}

/// `LivingEntity.die`：掉落交给 [`Command::DropMobLoot`]，经验只在被玩家打过时掉。
/// `createWitherRose` 在 `dropAllDeathLoot` 之后，等所有掉落命令排完再排它。
///
/// `LivingEntity.die`: drops go through [`Command::DropMobLoot`]; `createWitherRose`
/// runs after `dropAllDeathLoot`, so its command is queued after every drop command.
pub(super) fn die(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, source: DamageSource) {
    if me.removed || mob.dead {
        return;
    }
    use crate::entity::hooks::{self, EntityEvent, Subject};
    if hooks::active(hooks::DEATH) {
        hooks::detached_attack(
            Subject::of(me, mob.mob_type.entity_type()),
            EntityEvent::Death(&source),
            &|| ctx.attacking_item(&source),
        );
    }
    if let Some(owner) = mob.tame.owner
        && super::tame::is_tamable(mob.mob_type)
    {
        let notice = super::tame::combat::death(me.uuid, mob, owner);
        mob.events
            .push(MobEvent::OwnerDeathMessage(Box::new(notice)));
    }
    let killed_by_wither =
        source.attacker_type == Some(mc_bamboo_data::registries::entity_type::WITHER);
    let rose_pos = me.block_position();
    award_kill_score(me, mob, ctx, &source);
    stop_using_on_death(me, mob, ctx);
    let killed = crate::entity::death_drops::around(
        me,
        mob.mob_type.entity_type(),
        ctx,
        &source,
        |me, ctx| die_impl(me, mob, ctx, source),
    );
    // `LivingEntity.createWitherRose(getKillCredit())`：`killedEntity` 为真、击杀者是凋灵
    // Boss 时，在掉落之后于脚下生成凋灵玫瑰。
    //
    // `LivingEntity.createWitherRose(getKillCredit())`: when `killedEntity` held and the
    // kill credit is the wither boss, grow a wither rose at the feet after the drops.
    if killed && killed_by_wither {
        ctx.emit(Command::CreateWitherRose { pos: rose_pos }, me);
    }
}

/// `LivingEntity.die` 在记分之后、`dead = true` 之前的 `stopUsingItem()`：正在用的东西停下，
/// 对它 `causeUseVibration(ITEM_INTERACT_FINISH)`；弩的装填、商人喝药和举矛一并清掉，死了的
/// 生物不再接着用。
///
/// The `stopUsingItem()` in `LivingEntity.die`, after the kill score and before
/// `dead = true`: the item in use stops with `causeUseVibration(ITEM_INTERACT_FINISH)`, and
/// crossbow loading, a trader's drink and a raised spear are cleared so a dead mob does not
/// keep using them.
fn stop_using_on_death(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.using_item_flags & 1 == 0 {
        return;
    }
    if mob.spear_charge.is_some() {
        super::spear::stop_using(me, mob, ctx);
        return;
    }
    let hand = if mob.using_item_flags & 2 != 0 {
        mc_bamboo_protocol::packet::play::EquipmentSlot::OffHand
    } else {
        mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand
    };
    mob.using_item_flags &= !1;
    mob.crossbow.remaining = 0;
    mob.wandering_trader.drink = super::wandering_trader::Drink::None;
    let held = mob.equipment.get(hand);
    if crate::world::use_vibrations(held) {
        own_game_event(me, ctx, crate::game_event::GameEvent::ItemInteractFinish);
    }
}

/// `LivingEntity.die` 里和玩家有关的记分：`getKillCredit()` 优先取还在记忆时间里的
/// `lastHurtByPlayer`；`killedEntity` 看致命一击的 `getEntity()` 是不是玩家。两个都
/// 不是玩家就不用通知游戏层。
///
/// The player-related scores of `LivingEntity.die`: `getKillCredit()` prefers a
/// `lastHurtByPlayer` still inside its memory time, and `killedEntity` looks at whether
/// the killing blow's `getEntity()` is a player. With neither the game layer is not told.
fn award_kill_score(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx, source: &DamageSource) {
    let credit = mob
        .last_hurt_by_player_ref
        .filter(|_| mob.last_hurt_by_player_memory_time > 0);
    let blow = source.attacker.filter(|_| source.attacker_is_player);
    if credit.is_none() && blow.is_none() {
        return;
    }
    let head = mob
        .equipment
        .get(mc_bamboo_protocol::packet::play::EquipmentSlot::Head);
    ctx.emit(
        Command::AwardKillScore {
            credit,
            blow,
            victim: mob.mob_type.entity_type(),
            victim_uuid: me.uuid,
            killing_blow: killing_blow(source),
            victim_position: me.position,
            victim_head: (!head.is_empty()).then(|| head.clone()),
        },
        me,
    );
}

/// 致命一击的 `DamageSource` 摘要：伤害类型名，直接实体和造成者的类型，`isDirect()`。
/// 直接实体是正在落地的投射物时用伤害来源带的类型；近战时直接实体就是造成者。
///
/// A summary of the killing blow's `DamageSource`: the damage type name, the direct and
/// causing entity types and `isDirect()`. A landing projectile supplies its own type; in
/// melee the direct entity is the cause.
pub fn killing_blow(source: &DamageSource) -> crate::KillingBlow {
    use mc_bamboo_data::registries::entity_type;
    let source_type = if source.attacker.is_none() {
        None
    } else if source.attacker_is_player {
        Some(entity_type::PLAYER)
    } else {
        source.attacker_type
    };
    let is_direct = source.direct == source.attacker;
    let direct_type = source.direct_type().or_else(|| {
        (source.direct.is_some() && is_direct)
            .then_some(source_type)
            .flatten()
    });
    crate::KillingBlow {
        damage_type: source.kind,
        direct_type,
        source_type,
        is_direct,
    }
}

fn die_impl(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, source: DamageSource) -> bool {
    // `EnderDragon.handleKillingBlow` 取代 `dead = true`：在飞的龙回到 1 血进 `DYING`。
    // `EnderDragon.handleKillingBlow` replaces `dead = true`.
    if mob.mob_type == super::MobType::EnderDragon {
        super::ender_dragon::handle_killing_blow(me, mob, ctx);
    } else {
        mob.dead = true;
    }
    // `killer.killedEntity(level, this, source)` 在 `ENTITY_DIE` 和掉落之前：闪电苦力怕
    // （`Creeper.killedEntity`）按 `charged_creeper/root` 给受害者掉一个头颅，每只苦力怕
    // 只掉一次。
    // `killer.killedEntity(level, this, source)` runs before `ENTITY_DIE` and the drops: a
    // powered creeper (`Creeper.killedEntity`) drops a head from `charged_creeper/root`,
    // once per creeper.
    if source.charged_creeper
        && let Some(creeper) = source.attacker
    {
        ctx.emit(
            Command::ChargedCreeperSkull {
                creeper,
                request: super::EntityLootRequest::new(
                    "minecraft:charged_creeper/root",
                    me,
                    mob,
                    None,
                ),
            },
            me,
        );
    }
    if mob.mob_type == super::MobType::Villager {
        if mob.villager.sleeping {
            super::villager::stop_sleeping(me, mob, None, ctx);
        }
        // `Villager.die`：先 `tellWitnessesThatIWasMurdered(source.getEntity())`，再在
        // `super.die` 之前归还全部 POI 票（覆盖普通死亡与僵尸转化）。
        // `Villager.die`: `tellWitnessesThatIWasMurdered(source.getEntity())` first, then
        // release all POI tickets before `super.die` (covers both regular death and zombie
        // conversion).
        if let Some(killer) = source.attacker_uuid {
            super::villager::tell_witnesses_murdered(me, mob, ctx, killer);
        }
        super::villager::release_all_pois(me, mob, ctx);
        // `killer.killedEntity(level, this, source)`：僵尸杀死村民时走 `Zombie.killedEntity`
        // 的转化分支，转化成功就返回假，`die` 跳过 `ENTITY_DIE`、掉落和凋灵玫瑰；
        // `AbstractVillager.die` 之后照样 `stopTrading`。
        // `killer.killedEntity(level, this, source)`: a villager killed by a zombie goes
        // through `Zombie.killedEntity`'s conversion branch; a successful conversion returns
        // false and `die` skips `ENTITY_DIE`, the drops and the wither rose, while
        // `AbstractVillager.die` still runs `stopTrading` afterwards.
        if super::conversion::zombie_killed_villager(me, mob, ctx, &source) {
            mob.villager.stop_trading();
            return false;
        }
    }
    // `LivingEntity.die` 在掉落之前发 `ENTITY_DIE`：上下文的 `sourceEntity` 是死者，
    // 附近的幽匿催发体用它换经验充能。命令在伤害命令之后落地，但仍在同刻。
    // `LivingEntity.die` posts `ENTITY_DIE` before drops; catalyst listeners turn
    // the dying mob's experience into charge.
    let (catalyst_base, catalyst_roll) = experience_formula(mob);
    ctx.emit(
        Command::GameEvent {
            event: crate::game_event::GameEvent::EntityDie,
            position: me.position,
            context: crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                dying: (!(mob.skip_drop_experience || me.experience_consumed)).then_some(
                    crate::game_event::dispatch::DyingEntity {
                        entity_type: mob.mob_type.entity_type(),
                        experience: catalyst_base,
                        roll: catalyst_roll,
                        should_drop: should_drop_experience(mob),
                        last_hurt_by_mob: mob.last_hurt_by_mob,
                    },
                ),
                ..Default::default()
            },
        },
        me,
    );
    if me.experience_consumed {
        mob.skip_drop_experience = true;
    }
    // `Raider.die` 在 `super.die` 之前：记英雄、离队、去队长旗帜。
    // `Raider.die` runs before `super.die`: hero credit, roster removal, leader flag.
    if mob.mob_type.is_raider() {
        let credited = mob.last_hurt_by_player_memory_time > 0;
        ctx.emit(
            Command::RaiderDied {
                uid: me.id,
                position: me.position,
                killer: mob.last_hurt_by_player_ref.filter(|_| credited),
            },
            me,
        );
    }
    // `AbstractVillager.die` → `stopTrading()`（覆盖普通死亡与僵尸转化分支）。
    // `AbstractVillager.die` → `stopTrading()` (covers regular death and zombie conversion).
    if mob.mob_type == super::MobType::Villager {
        mob.villager.stop_trading();
    }
    if mob.mob_type == super::MobType::Wolf {
        super::wolf::on_death(mob);
    }
    // `Fox.dropAllDeathLoot`：嘴里的东西先掉，不看幼年和 `doMobLoot`。
    // `Fox.dropAllDeathLoot` drops the mouth item first, babies and rules aside.
    if mob.mob_type == super::MobType::Fox {
        super::fox::drop_mouth_item(me, mob, ctx);
    }
    let by_player = mob.last_hurt_by_player_memory_time > 0;
    // 末影龙直接继承 `Mob`：`xpReward` 是 0，战利品表是空的。
    // The dragon extends `Mob` directly: no experience, an empty loot table.
    if mob.mob_type == super::MobType::EnderDragon {
        mob.events.push(MobEvent::Death);
        if ctx.blocks().block_game_rules().mob_drops {
            ctx.emit(
                Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
                me,
            );
        }
        return true;
    }
    if mob.mob_type.is_skeleton() {
        mob.events.push(MobEvent::Death);
        super::skeleton_drops::drop_on_death(me, mob, ctx, source, by_player);
        return true;
    }
    if mob.mob_type.is_equine() {
        mob.events.push(MobEvent::Death);
        super::equine::drop_on_death(me, mob, ctx, source, by_player);
        return true;
    }
    let adult = !mob.is_baby();
    let drops = ctx.blocks().block_game_rules().mob_drops;
    if mob.mob_type == super::MobType::Mannequin {
        mob.events.push(MobEvent::Death);
        if drops {
            ctx.emit(
                Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
                me,
            );
        }
        return true;
    }
    // 村民不是 `Animal`：只有战利品表（官方的 `entities/villager` 是空表），
    // `xpReward` 是 0，没有 `Animal.getBaseExperienceReward` 那次抽数。
    //
    // Villagers are not `Animal`s: only the loot table (vanilla's
    // `entities/villager` is empty), and `xpReward` is 0 with no animal experience draw.
    if mob.mob_type == super::MobType::Villager {
        mob.events.push(MobEvent::Death);
        if drops {
            ctx.emit(
                Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
                me,
            );
        }
        return true;
    }
    if mob.mob_type == super::MobType::SulfurCube {
        // `SulfurCube.getBaseExperienceReward`：幼年 0，成年 `1 + nextInt(2)`。
        // `SulfurCube.getBaseExperienceReward`: 0 for babies, `1 + nextInt(2)` for adults.
        mob.events.push(MobEvent::Death);
        if drops {
            ctx.emit(
                Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
                me,
            );
        }
        if by_player && drops && adult {
            let (base, roll) = experience_formula(mob);
            ctx.emit(
                Command::AwardDeathExperience {
                    base,
                    roll,
                    ignore_consumed: false,
                    killer: source.mob_experience,
                },
                me,
            );
        }
        return true;
    }
    if mob.mob_type.is_slime_like() {
        // `Slime.setSize` / `MagmaCube.setSize` 把 `xpReward` 设成大小；没有装备加成。
        // `Slime.setSize` / `MagmaCube.setSize` set `xpReward` to the size; no equipment
        // bonus.
        mob.events.push(MobEvent::Death);
        if drops {
            ctx.emit(
                Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
                me,
            );
        }
        if by_player && drops {
            let (base, roll) = experience_formula(mob);
            ctx.emit(
                Command::AwardDeathExperience {
                    base,
                    roll,
                    ignore_consumed: false,
                    killer: source.mob_experience,
                },
                me,
            );
        }
        return true;
    }
    // `Hoglin`：`LivingEntity.shouldDropLoot` 只让成年掉战利品，`shouldDropExperience`
    // 恒真、经验是 `xpReward`（成年 5、幼年 3，不取随机数）。`Zoglin` 是 `Monster`：
    // `Monster.shouldDropLoot` / `shouldDropExperience` 不看幼年，幼年也掉战利品和 5 点经验。
    // `Hoglin`: `LivingEntity.shouldDropLoot` limits loot to adults, `shouldDropExperience`
    // is always true with `xpReward` experience (5 adult, 3 baby, no draw). `Zoglin` is a
    // `Monster`: `Monster.shouldDropLoot` / `shouldDropExperience` ignore age, so babies
    // drop loot and 5 experience too.
    if matches!(
        mob.mob_type,
        super::MobType::Hoglin | super::MobType::Zoglin
    ) {
        mob.events.push(MobEvent::Death);
        let hoglin = mob.mob_type == super::MobType::Hoglin;
        animal_death_drops(me, mob, ctx, source, false, (adult || !hoglin) && drops);
        if by_player && drops {
            let (base, roll) = experience_formula(mob);
            ctx.emit(
                Command::AwardDeathExperience {
                    base,
                    roll,
                    ignore_consumed: false,
                    killer: source.mob_experience,
                },
                me,
            );
        }
        return true;
    }
    // 幻翼、恶魂和潜影贝不是 `Monster`，但经验是构造函数里固定的 5，走下面怪物那一支。
    // Phantoms, ghasts and shulkers are not `Monster`s, yet their fixed 5 experience
    // takes the monster branch.
    if !mob.mob_type.is_monster()
        && !matches!(
            mob.mob_type,
            super::MobType::Phantom | super::MobType::Ghast | super::MobType::Shulker
        )
    {
        mob.events.push(MobEvent::Death);
        // `Tadpole.shouldDropExperience` 为假：不掉经验，也不取那次随机数。蝙蝠的
        // `xpReward` 是 0，`Mob.getBaseExperienceReward` 不取随机数。嘎枝是 `Monster`，
        // 但构造函数里把 `xpReward` 改回 0（这张分类表把它算在动物一支），同样不掉经验、
        // 不取数。
        // `Tadpole.shouldDropExperience` is false: no experience and no draw for it. A
        // bat's `xpReward` is 0 and `Mob.getBaseExperienceReward` draws nothing. A creaking
        // is a `Monster` whose constructor resets `xpReward` to 0 (this classification puts
        // it on the animal branch), so it awards nothing and draws nothing either.
        let experience = by_player
            && adult
            && drops
            && !matches!(
                mob.mob_type,
                super::MobType::Tadpole | super::MobType::Bat | super::MobType::Creaking
            );
        animal_death_drops(me, mob, ctx, source, experience, adult && drops);
        return true;
    }
    // `Monster.xpReward=5`，幼年 `Zombie.getBaseExperienceReward` 乘 2.5。
    // `Piglin.getBaseExperienceReward` 直接返回 `xpReward`：幼年不加倍，装备也不加。
    // `Piglin.getBaseExperienceReward` returns `xpReward` as is: no baby factor and no
    // equipment bonus.
    mob.events.push(MobEvent::Death);
    if drops {
        ctx.emit(
            Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
            me,
        );
        // 僵尸一支（僵尸猪灵的金剑、生成时的盔甲、捡来的东西）：`Mob.dropCustomDeathLoot`
        // 按槽位掉装备，`Mob.getBaseExperienceReward` 再给剩下的每件加经验（只在真给经验时取数）。
        // The zombie branch (a zombified piglin's golden sword, spawn armour, picked-up
        // items): `Mob.dropCustomDeathLoot` drops equipment by slot, then
        // `Mob.getBaseExperienceReward` adds experience per remaining item (drawn only when
        // experience is actually awarded).
        if mob.mob_type == super::MobType::Giant
            || mob.mob_type.is_zombie()
            || super::piglin::is_piglin(mob.mob_type)
        {
            super::skeleton_drops::drop_equipment(me, mob, ctx, source, by_player);
            // `Piglin.dropCustomDeathLoot`：装备之后背包逐件 `spawnAtLocation`。
            // `Piglin.dropCustomDeathLoot`: after the equipment, each inventory stack.
            if mob.mob_type == super::MobType::Piglin {
                super::piglin::drop_inventory_on_death(me, mob, ctx);
            }
        }
        // `WitherBoss.dropCustomDeathLoot`：战利品表是空的，额外掉一颗下界之星。
        // `WitherBoss.dropCustomDeathLoot`: the loot table is empty; drop a nether star.
        if mob.mob_type == super::MobType::Wither {
            ctx.emit(
                Command::DropItem {
                    stack: mc_bamboo_protocol::item::ItemStack::new(
                        mc_bamboo_data::items::NETHER_STAR,
                        1,
                    ),
                },
                me,
            );
        }
    }
    if by_player && drops {
        let (base, roll) = experience_formula(mob);
        ctx.emit(
            Command::AwardDeathExperience {
                base,
                roll,
                ignore_consumed: false,
                killer: source.mob_experience,
            },
            me,
        );
    }
    true
}

/// `LivingEntity.shouldDropExperience`：怪物和疣猪兽恒真，蝌蚪恒假，其余成年才掉。
/// 僵尸鹦鹉螺是 `Animal`，不是 `Monster`。
///
/// `LivingEntity.shouldDropExperience`: always true for monsters and hoglins, false
/// for tadpoles, and `!isBaby()` for everything else. The zombie nautilus is an `Animal`,
/// not a `Monster`.
pub(crate) fn should_drop_experience(mob: &Mob) -> bool {
    if mob.mob_type == super::MobType::Tadpole {
        return false;
    }
    if mob.mob_type.is_monster_class() || mob.mob_type == super::MobType::Hoglin {
        return true;
    }
    !mob.is_baby()
}

/// 把 `LivingEntity.getBaseExperienceReward` 拆成 `(固定基础值, 随机抽取规则)`：
/// 方便在不提前消耗随机源的前提下跨 `with_mob` 边界传递，由真正消费经验的一方求值。
///
/// Split `LivingEntity.getBaseExperienceReward` into `(base, roll)` so it can cross
/// `with_mob` without drawing RNG early; whoever consumes the experience evaluates it.
pub(crate) fn experience_formula(mob: &Mob) -> (i32, crate::game_event::dispatch::ExperienceRoll) {
    use super::MobType;
    use crate::game_event::dispatch::ExperienceRoll;
    if matches!(
        mob.mob_type,
        MobType::ArmorStand
            | MobType::Mannequin
            | MobType::Villager
            | MobType::WanderingTrader
            | MobType::EnderDragon
            | MobType::Bat
            | MobType::Creaking
            | MobType::Allay
            | MobType::IronGolem
            | MobType::SnowGolem
            | MobType::CopperGolem
    ) {
        return (0, ExperienceRoll::Fixed);
    }
    if mob.mob_type == MobType::SulfurCube {
        return if mob.is_baby() {
            (0, ExperienceRoll::Fixed)
        } else {
            (0, ExperienceRoll::SulfurCube)
        };
    }
    if mob.mob_type.is_slime_like() {
        return (mob.cube.size, ExperienceRoll::Fixed);
    }
    if mob.mob_type == MobType::Hoglin {
        return (super::hoglin::hoglin_experience(mob), ExperienceRoll::Fixed);
    }
    if mob.mob_type == MobType::Piglin {
        return (mob.mob_type.xp_reward(), ExperienceRoll::Fixed);
    }
    if mob.mob_type == MobType::Chicken {
        return if mob.chicken_jockey {
            (10, ExperienceRoll::Fixed)
        } else {
            (0, ExperienceRoll::Animal)
        };
    }
    if mob.mob_type.is_monster_class()
        || matches!(
            mob.mob_type,
            MobType::Phantom | MobType::Ghast | MobType::Shulker | MobType::Zoglin
        )
    {
        let mut xp = mob.mob_type.xp_reward();
        if mob.is_baby() && mob.mob_type.is_zombie() {
            xp = (f64::from(xp) * 2.5) as i32;
        }
        if xp > 0 {
            let slots = super::skeleton_drops::equipment_experience_slots(mob);
            return (xp, ExperienceRoll::Equipment(slots));
        }
        return (xp, ExperienceRoll::Fixed);
    }
    (0, ExperienceRoll::Animal)
}

/// `LivingEntity.getBaseExperienceReward`：供幽匿催发体和死亡掉落经验共用，按官方覆写链算。
///
/// `LivingEntity.getBaseExperienceReward`: shared by sculk catalysts and death XP
/// drops, following the vanilla override chain.
pub(crate) fn base_experience_reward(mob: &Mob, random: &mut crate::entity::JavaRandom) -> i32 {
    let (base, roll) = experience_formula(mob);
    roll.sample(base, random)
}

/// 父亲那一份繁殖数据（落地时父亲被拆出来，读不到）。
///
/// The father's breeding data; the father is detached when the command lands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BreedFather {
    equine: Option<super::equine::Inheritance>,
    kind: super::MobType,
    variant: i32,
    wool: u8,
    rabbit: super::rabbit::Variant,
    fox: super::fox::Variant,
    love: Option<[u8; 16]>,
    wolf: super::wolf::Wolf,
    tame: super::tame::Tamable,
    cat: super::cat::Cat,
    /// 山羊父亲是否尖叫。
    ///
    /// Whether the goat father is screaming.
    screaming: bool,
    /// 熊猫父亲的显性 / 隐性基因。
    ///
    /// The panda father's main and hidden genes.
    genes: Option<(u8, u8)>,
    /// 美西螈父亲的花色。
    ///
    /// The axolotl father's variant.
    axolotl: i32,
    /// 嗅探兽在 tick 里取好的经验球数值。
    ///
    /// The sniffer's experience orb value, drawn in the tick.
    sniffer_orb: Option<i32>,
}
/// `LivingEntity.dropAllDeathLoot` 的动物分支：战利品表、`Mob.dropCustomDeathLoot`
/// 按槽位顺序掉装备（鞍），最后 `Animal.getBaseExperienceReward` 取 `1 + nextInt(3)`。
///
/// The animal branch of `dropAllDeathLoot`: loot table, then equipment slots in ordinal
/// order (the saddle), then `Animal.getBaseExperienceReward` draws `1 + nextInt(3)`.
fn animal_death_drops(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
    experience: bool,
    loot: bool,
) {
    let by_player = mob.last_hurt_by_player_memory_time > 0;
    if loot {
        ctx.emit(
            Command::DropMobLoot(super::MobDeathLoot::new(me, mob, source)),
            me,
        );
        for slot in super::equipment::SLOTS {
            if let Some(stack) = super::skeleton_drops::drop_slot(
                &mut mob.equipment,
                slot,
                by_player,
                &source,
                ctx,
                &mut me.random,
            ) {
                super::skeleton_drops::drop_worn_stack(me, ctx, stack);
            }
        }
    }
    // `Allay.dropEquipment` 排在战利品表和 `dropCustomDeathLoot` 之后：背包全掉，主手没被
    // 上面按掉落几率掉走、又没有消失诅咒时才掉，`setItemSlot(MAINHAND, EMPTY)` 发 `UNEQUIP`。
    // `Allay.dropEquipment` comes after the loot table and `dropCustomDeathLoot`: the
    // inventory drops, and the held stack only when the roll above left it and it is not
    // cursed with vanishing; `setItemSlot(MAINHAND, EMPTY)` sends `UNEQUIP`.
    if mob.mob_type == super::MobType::Allay {
        let (inventory, held) = super::allay::drop_equipment(mob);
        for stack in inventory {
            ctx.emit(Command::DropItem { stack }, me);
        }
        if let Some(stack) = held {
            super::skeleton_drops::drop_worn_stack(me, ctx, stack);
        }
    }
    // `CopperGolem.dropEquipment` 最后调 `dropPreservedEquipment`：必掉的东西上面没掉走的（关了
    // `mob_drops`、带消失诅咒）也掉出来。
    // `CopperGolem.dropEquipment` ends in `dropPreservedEquipment`: a guaranteed stack the roll
    // above left behind (`mob_drops` off, vanishing curse) drops as well.
    if mob.mob_type == super::MobType::CopperGolem {
        for slot in super::equipment::SLOTS {
            let stack = mob.equipment.get(slot).clone();
            if !stack.is_empty() && mob.equipment.is_preserved(slot) {
                mob.equipment
                    .set(slot, mc_bamboo_protocol::item::ItemStack::empty());
                super::skeleton_drops::drop_worn_stack(me, ctx, stack);
            }
        }
    }
    if experience {
        let (base, roll) = experience_formula(mob);
        ctx.emit(
            Command::AwardDeathExperience {
                base,
                roll,
                ignore_consumed: false,
                killer: source.mob_experience,
            },
            me,
        );
    }
}

/// [`Command::BreedAnimals`] 的落地：`Animal.spawnChildFromBreeding` 和
/// `finalizeSpawnChildFromBreeding`。父母的年龄设成 6000、求爱清零，父亲发爱心事件，
/// 按 `mob_drops` 生成一颗 `1 + random.nextInt(7)` 的经验球。
///
/// Breeding: spawn the calf, set both parents' age to 6000, reset their love,
/// broadcast hearts on this parent and award one experience orb.
pub(crate) fn apply_breed(
    me: &mut Entity,
    partner: crate::entity::EntityUid,
    position: Vec3,
    parent: BreedFather,
    world: &mut crate::world::World,
) {
    let kind = parent.kind;
    // 并行驱动里伴侣可能按刻初快照也和自己生了一次：先落地的算数，后落地的撤回算阶段给自己
    // 挂的蛋和爱心，和精确驱动里伴侣当场被清掉恋爱、不再生一致。
    // On the parallel driver the partner may also have bred with this parent from the
    // tick-start snapshot: the first landing counts and the later one takes back the egg and
    // hearts its compute gave itself, as when the precise driver clears the partner's love.
    if world.bred_this_tick(me.id, partner) {
        me.with_mob(|_, mob| {
            if super::turtle::is_turtle(kind) {
                mob.turtle.has_egg = false;
            }
            if let Some(at) = mob
                .events
                .iter()
                .rposition(|event| matches!(event, MobEvent::Hearts))
            {
                mob.events.remove(at);
            }
        });
        return;
    }
    world.note_breeding(me.id, partner);
    // `getLoveCause()`：自己没有喂食者时算伴侣的。
    // `getLoveCause()`: the partner's feeder when this parent has none.
    let lover = parent.love.or_else(|| {
        world
            .entity(partner)
            .and_then(|mate| mate.kind.mob().and_then(|mob| mob.love_cause))
    });
    // 这三种不当场产幼崽，但喂食者照样拿到 `BRED_ANIMALS`，`child` 是 `null`。
    // These three have no calf now, yet their feeder still gets `BRED_ANIMALS`, with a
    // `null` child.
    if super::turtle::is_turtle(kind)
        || matches!(kind, super::MobType::Frog | super::MobType::Sniffer)
    {
        world.push_effect(crate::level::Effect::BredAnimals {
            father: kind.name(),
            mother: kind.name(),
            child: None,
            lover,
            position,
        });
    }
    // `Turtle.TurtleBreedGoal`：不生成幼崽，给母亲挂一颗蛋。
    // `Turtle.TurtleBreedGoal`: the mother gets an egg instead of a calf.
    if super::turtle::is_turtle(kind) {
        super::turtle::breed(me, partner, position, world);
        return;
    }
    // `Frog.spawnChildFromBreeding`：只有 `finalizeSpawnChildFromBreeding` 那一半。
    // `Frog.spawnChildFromBreeding`: only the `finalizeSpawnChildFromBreeding` half.
    if kind == super::MobType::Frog {
        super::frog::breed(me, partner, position, world);
        return;
    }
    // `Sniffer.spawnChildFromBreeding`：不产幼崽，下一颗蛋。
    // `Sniffer.spawnChildFromBreeding`: no calf — it lays an egg.
    if kind == super::MobType::Sniffer {
        super::sniffer::breed(me, partner, position, parent.sniffer_orb, world);
        return;
    }
    let mate = world.entity(partner);
    let mate_mob = mate.as_ref().and_then(|entity| entity.kind.mob());
    let mother = mate_mob.map(|mob| (mob.rabbit.variant, mob.fox.variant, mob.love_cause));
    let mother_wolf = mate_mob.map(|mob| mob.wolf);
    let mother_cat = mate_mob.map(|mob| mob.cat);
    let mother_axolotl = mate_mob.map(|mob| mob.axolotl.variant);
    let mut rabbit_variant = super::rabbit::Variant::default();
    let mut fox = None;
    let mut wolf = None;
    let mut cat = None;
    // 哞菇的品种自己抽（`getOffspringVariant`），不取牛那个 `nextBoolean`。
    // Mooshrooms draw their own type (`getOffspringVariant`) instead of the cow `nextBoolean`.
    let calf_brown = (kind == super::MobType::Mooshroom).then(|| {
        let mine = parent.wool != 0;
        let brown = mate_mob.is_some_and(|mob| mob.mooshroom.brown);
        super::mooshroom::offspring_brown(mine, brown, &mut me.random)
    });
    // 马科的 `getBreedOffspring` 自己取数（属性遗传和花色），也不取 `nextBoolean`。
    // Equine `getBreedOffspring` makes its own draws instead of `nextBoolean`.
    let mut mate_kind = kind;
    let mut child_kind = kind;
    // 骆驼直接创建幼崽，不走马的属性遗传或花色抽选。
    // Camels create the calf directly without horse attribute inheritance or a coat roll.
    let foal = if kind.is_equine() && kind != super::MobType::Camel {
        let Some(first) = parent.equine else {
            return;
        };
        let Some(second) = mate_mob else {
            return;
        };
        mate_kind = second.mob_type;
        let Some(offspring) = super::equine::offspring_kind(kind, mate_kind) else {
            return;
        };
        child_kind = offspring;
        let Some(child) =
            super::equine::inherit(&mut me.random, first, second, position, offspring)
        else {
            return;
        };
        Some(child)
    } else {
        None
    };
    // 熊猫的基因在 `getBreedOffspring` 里抽：父 / 母各抽一次 `nextBoolean`，幼崽自己抽
    // 初始的 `nextBoolean` 和两次 1/32 的变异。
    // Panda genes are drawn in `getBreedOffspring`: one `nextBoolean` per parent, plus the
    // calf's own initial `nextBoolean` and two 1/32 mutations.
    let panda_genes = if kind == super::MobType::Panda {
        let father = parent.genes.map(|(main, hidden)| {
            (
                super::panda::Gene::from_id(i32::from(main)),
                super::panda::Gene::from_id(i32::from(hidden)),
            )
        });
        let mother = mate.as_ref().and_then(|entity| {
            entity.kind.mob().map(|mob| {
                (
                    (mob.panda.main_gene, mob.panda.hidden_gene),
                    entity.random.state(),
                )
            })
        });
        father.zip(mother)
    } else {
        None
    };
    let equine = foal.is_some();
    let sheep = kind == super::MobType::Sheep;
    let mut from_father = true;
    let mut axolotl_variant = None;
    match kind {
        super::MobType::Wolf => {
            wolf = Some(super::wolf::offspring(
                me,
                (&parent.wolf, &parent.tame),
                mother_wolf,
                world,
            ));
        }
        super::MobType::Cat => {
            cat = Some(super::cat::offspring(
                me,
                (&parent.cat, &parent.tame),
                mother_cat,
                world,
            ));
        }
        super::MobType::Rabbit => {
            let mother = mother.map_or(parent.rabbit, |(rabbit, _, _)| rabbit);
            rabbit_variant = super::rabbit::offspring_variant(me, parent.rabbit, mother, world);
        }
        super::MobType::Fox => {
            let (variant, love) = mother.map_or((parent.fox, None), |(_, fox, love)| (fox, love));
            fox = Some(super::fox::offspring(
                me,
                parent.fox,
                variant,
                [parent.love, love],
            ));
        }
        // 这些种类都不取父亲的 `nextBoolean`：羊按配方混色，熊猫 / 哞菇 / 犰狳 / 山羊
        // 的品种或基因在别处抽。
        // None of these draw the father's `nextBoolean`: sheep mix colours, and the
        // panda / mooshroom / armadillo / goat traits are drawn elsewhere.
        super::MobType::Sheep
        | super::MobType::Panda
        | super::MobType::Mooshroom
        | super::MobType::Ocelot
        | super::MobType::Armadillo
        | super::MobType::Goat
        // `Strider.getBreedOffspring` 只是 `EntityTypes.STRIDER.create`，没有花纹可选。
        // `Nautilus.getBreedOffspring` 也不取随机数，只在父亲驯服时把主人和驯服位交给幼崽。
        // `Strider.getBreedOffspring` is a bare `EntityTypes.STRIDER.create` with no variant.
        // `Nautilus.getBreedOffspring` draws nothing either; it only hands a tame father's
        // owner and tame flag to the baby.
        | super::MobType::Strider
        | super::MobType::Bee
        | super::MobType::Camel
        | super::MobType::Hoglin
        | super::MobType::Nautilus => {}
        // 美西螈先赌 1/1200 的稀有蓝，没中才用 `nextBoolean` 取父母之一。
        // The axolotl rolls 1/1200 for the rare blue first, then one `nextBoolean`
        // picks a parent.
        super::MobType::Axolotl => {
            axolotl_variant = Some(super::axolotl::offspring_variant(
                &mut me.random,
                parent.axolotl,
                mother_axolotl.unwrap_or(super::axolotl::DEFAULT_VARIANT),
            ));
        }
        _ if equine => {}
        _ => {
            // 牛、猪、鸡用父亲的随机源 `nextBoolean` 选花纹。
            // Cows, pigs and chickens pick the coat with the parent's `nextBoolean`.
            from_father = me.random.next_boolean();
        }
    }
    let mut child_variant = parent.variant;
    let mut partner_wool = parent.wool;
    let mut partner_screaming = false;
    world.with_entity_mut(partner, &mut |entity| {
        entity.with_mob(|me, mob| {
            if !from_father {
                child_variant = mob.variant;
            }
            partner_wool = mob.wool;
            partner_screaming = mob.goat.screaming;
            mob.in_love = 0;
            set_age(me, mob, 6000);
        });
    });
    // 官方先构造幼崽（拿到 ID）再构造经验球；岛种子源和网络 ID 都按这个顺序。
    let lamb_color = sheep.then(|| {
        super::sheep::offspring_color(
            mc_bamboo_core::sign::DyeColor::from_id(i32::from(parent.wool & 15)),
            mc_bamboo_core::sign::DyeColor::from_id(i32::from(partner_wool & 15)),
            world.random(),
            world.level().recipes(),
        )
    });
    // `finalizeSpawnChildFromBreeding` 只在 `MOB_DROPS` 开着时取经验值；它在
    // `getBreedOffspring` 之后，所以熊猫的父母基因取数排在它前面。
    // `finalizeSpawnChildFromBreeding` draws the orb value only with `MOB_DROPS`, and
    // after `getBreedOffspring`, so the panda parent gene draws come first.
    let mob_drops = world.block_game_rules().mob_drops;
    let mut calf = foal.unwrap_or_else(|| Entity::by_mob_type(kind, position));
    // 熊猫幼崽要先拿到 ID 和随机种子，基因才是从它自己的随机源抽的。
    // A panda calf takes its id and random seed first, so the genes come from its own random.
    let panda_prepared = panda_genes.is_some();
    if panda_prepared {
        calf = world.prepare_entity(calf);
        if let Some((father, (mother, mother_state))) = panda_genes {
            let mut mother_random = crate::entity::JavaRandom::from_state(mother_state);
            let genes = super::panda::offspring_genes(
                &mut calf,
                &mut me.random,
                father,
                &mut mother_random,
                mother,
            );
            let new_state = mother_random.state();
            world.with_entity_mut(partner, &mut |entity| {
                entity.random = crate::entity::JavaRandom::from_state(new_state);
            });
            calf.with_mob(|_me, mob| {
                mob.panda.main_gene = genes.0;
                mob.panda.hidden_gene = genes.1;
                super::panda::set_attributes(mob);
            });
        }
    }
    let xp = if mob_drops {
        1 + me.random.next_int_bounded(7)
    } else {
        0
    };
    if kind == super::MobType::Goat {
        // 父亲正被拆出来跑 tick，尖叫标志由命令带过来。
        // The father is detached for its tick; its screaming flag rides on the command.
        super::goat::breed_offspring(&mut calf, parent.screaming, partner_screaming, world);
    }
    // `setBaby(true)` 在 `addFreshEntity` 之前设好年龄和尺寸；`snapTo` 只清 yRot，
    // 构造时的 `yHeadRot` 保留。
    calf.y_rot = 0.0;
    calf.with_mob(|me, mob| {
        if kind == super::MobType::Rabbit {
            super::rabbit::set_variant(mob, rabbit_variant);
        }
        if let Some(fox) = fox.take() {
            mob.fox = fox;
        }
        if let Some((wolf, tamable)) = wolf.take() {
            mob.wolf = wolf;
            mob.tame = tamable;
            if tamable.is_tame() {
                super::tame::set_tame(mob, true, true);
            }
        }
        if let Some((cat, tamable)) = cat.take() {
            mob.cat = cat;
            mob.tame = tamable;
            if tamable.is_tame() {
                super::tame::set_tame(mob, true, true);
            }
        }
        if kind == super::MobType::Nautilus && parent.tame.is_tame() {
            // `setOwnerReference(getOwnerReference())` + `setTame(true, true)`。
            mob.tame.owner = parent.tame.owner;
            super::tame::set_tame(mob, true, true);
        }
        set_age(me, mob, -24000);
        match lamb_color {
            Some(color) => super::sheep::set_color(mob, color),
            None => mob.variant = child_variant,
        }
        if let Some(brown) = calf_brown {
            mob.mooshroom.brown = brown;
        }
        if kind == super::MobType::Hoglin {
            mob.persistence_required = true;
        }
        if let Some(variant) = axolotl_variant {
            mob.axolotl.variant = variant;
            // `Axolotl.getBreedOffspring` 的 `baby.setPersistenceRequired()`。
            // `baby.setPersistenceRequired()` from `Axolotl.getBreedOffspring`.
            mob.persistence_required = true;
        }
        mob.y_rot_o = 0.0;
        mob.y_body_rot = 0.0;
        mob.y_body_rot_o = 0.0;
    });
    let reason = crate::entity::hooks::SpawnReason::Offspring(me.id, partner);
    let calf_id = if panda_prepared {
        world.add_prepared_entity_with_reason(calf, reason)
    } else {
        world.spawn_entity_with_reason(calf, reason)
    };
    if calf_id < 0 {
        return;
    }
    // `finish_mob_random` 在分配 ID 之后重取了朝向；`snapTo` 把 yRot 清成 0，
    // 但构造时的 yHeadRot 要保留。
    world.with_entity_mut(calf_id, &mut |entity| {
        entity.y_rot = 0.0;
    });
    // `Animal.finalizeSpawnChildFromBreeding`：给求爱者发 BRED_ANIMALS，
    // 马和驴杂交时，三个实体的种类各不相同。
    // Crossbreeding a horse with a donkey yields three distinct entity types.
    world.push_effect(crate::level::Effect::BredAnimals {
        father: kind.name(),
        mother: mate_kind.name(),
        child: Some(child_kind.name()),
        lover,
        position,
    });
    if mob_drops {
        // 繁殖不是 `ExperienceOrb.award`：只生成一颗球，值就是 `1 + nextInt(7)`。
        crate::entity::spawn_experience_orb(world, position, xp);
    }
}

/// `FluidTracker` 的构造，给 [`super::motion`] 用。
pub(crate) fn tracker_for(trackers: &mut Vec<FluidTracker>, fluid: i32) -> usize {
    if let Some(index) = trackers.iter().position(|tracker| tracker.fluid == fluid) {
        return index;
    }
    trackers.push(FluidTracker {
        fluid,
        height: 0.0,
        eyes_inside: false,
    });
    trackers.len() - 1
}

pub(in crate::entity) fn is_sleeping_for_push(mob: &Mob) -> bool {
    (mob.mob_type == super::MobType::Fox && mob.fox.is_sleeping())
        || (mob.mob_type == super::MobType::Villager && mob.villager.sleeping)
}

/// [`Command::PushMob`] 的落地：`other.push(me)`，对方先被推开，自己再被推回来。
pub(crate) fn apply_push(
    me: &mut Entity,
    other: crate::entity::EntityUid,
    from: Vec3,
    self_pushable: bool,
    world: &mut crate::world::World,
) {
    let _ = from;
    let Some(target) = world.entity(other) else {
        return;
    };
    // `LivingEntity.push(Entity)`：睡着的（狐狸、村民）谁也推不动，也不把人推回去。
    // `LivingEntity.push(Entity)`: a sleeper (fox or villager) is not pushed and pushes nobody back.
    if target.kind.mob().is_some_and(is_sleeping_for_push) {
        return;
    }
    if matches!(target.kind, EntityKind::Minecart(_)) {
        world.with_entity_mut(other, &mut |cart| {
            crate::entity::minecart::push_minecart(cart, me);
        });
        return;
    }
    if let Some((dx, dz)) = push_amount(target.position, me.position) {
        push_pair(me, other, &target, (dx, dz), self_pushable, world);
    }
    // `AbstractCubeMob.push(entity)`：推开以后，被铁傀儡推到的史莱姆 / 岩浆怪对它 `dealDamage`。
    // `AbstractCubeMob.push(entity)`: after the push, a slime or magma cube reached by an iron
    // golem runs `dealDamage` on it.
    if me
        .kind
        .mob()
        .is_some_and(|mob| mob.mob_type == super::MobType::IronGolem)
        && target
            .kind
            .mob()
            .is_some_and(|mob| mob.mob_type.is_slime_like())
    {
        super::slime::pushed_by_golem(world, other, &target, me);
    }
}

/// `Entity.push(Entity)` 推算出来以后的两半：对方能推就推开，自己能推就推回来。
///
/// The two halves of `Entity.push(Entity)` once the amount is known: push the other away
/// when it is pushable and this one back when it is.
fn push_pair(
    me: &mut Entity,
    other: crate::entity::EntityUid,
    target: &Entity,
    (dx, dz): (f64, f64),
    self_pushable: bool,
    world: &mut crate::world::World,
) {
    // `Entity.push(Entity)` 推对方那一半要 `!isVehicle() && isPushable()`：有乘客的生物和船
    // 都不动。`Creaking.push` 不能动时直接返回，已经包在 `isPushable` 里。
    // The other's half of `Entity.push(Entity)` needs `!isVehicle() && isPushable()`: mobs and
    // boats with passengers stay put. `Creaking.push` returns while it cannot move, which
    // `isPushable` already covers.
    let other_pushable = !target.removed
        && target.passengers.is_empty()
        && match &target.kind {
            // `Shulker.setDeltaMovement` 是空方法，船推到它时只有船自己动。
            // `Shulker.setDeltaMovement` is empty; a boat pushing it only moves itself.
            EntityKind::Mob(mob) => {
                mob.mob_type != super::MobType::Shulker
                    && world
                        .level()
                        .entities_table()
                        .public_at(other)
                        .is_some_and(|public| crate::entity::minecart::is_pushable(public, world))
            }
            // `AbstractBoat.isPushable()` 为真：空船会被推开。
            // `AbstractBoat.isPushable()` is true: an empty boat gets pushed.
            EntityKind::Boat(_) => true,
            _ => false,
        };
    if other_pushable {
        world.with_entity_mut(other, &mut |entity| {
            entity.delta = entity.delta.add(Vec3::new(-dx, 0.0, -dz));
            // 被推开的一方和 `Entity.push(Entity)` 一样置 `needsSync`。
            // The pushed side sets `needsSync` as in `Entity.push(Entity)`.
            entity.with_mob(|_, mob| mob.needs_sync = true);
        });
    }
    if self_pushable {
        me.delta = me.delta.add(Vec3::new(dx, 0.0, dz));
        me.with_mob(|_, mob| mob.needs_sync = true);
    }
}
