//! `Creaking`：和嘎枝之心绑定的敌对生物。
//!
//! 这里有官方构造函数的属性、元数据缺省、`home_pos` 存档、被看着时的冻结、
//! 不掉血而放树脂的受伤路径，以及心没了之后的拆解死亡。
//!
//! `Creaking`: the hostile bound to a creaking heart. This module ports the
//! constructor, state, `home_pos` key, freeze-on-gaze, no-damage hurt path and
//! the tear-down death flow.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{entity_types, registries::attribute};

use super::{
    DamageKind, DamageSource, Mob, attributes::Attributes, brain::memory::MemoryType, goals, living,
};
use crate::entity::{Entity, EntityUid, ctx::EntityCtx};

/// `Creaking.createAttributes()`：怪物属性上覆盖五个基础值。
pub(super) fn attributes() -> Attributes {
    let mut attributes = Attributes::monster();
    attributes.set_base(attribute::MAX_HEALTH, entity_types::CREAKING_MAX_HEALTH);
    attributes.set_base(
        attribute::MOVEMENT_SPEED,
        entity_types::CREAKING_MOVEMENT_SPEED,
    );
    attributes.set_base(
        attribute::ATTACK_DAMAGE,
        entity_types::CREAKING_ATTACK_DAMAGE,
    );
    attributes.set_base(attribute::FOLLOW_RANGE, entity_types::CREAKING_FOLLOW_RANGE);
    attributes.set_base(attribute::STEP_HEIGHT, entity_types::CREAKING_STEP_HEIGHT);
    attributes
}

/// `Creaking` 的运行时状态。四个同步项都按官方缺省值构造。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CreakingState {
    /// `CAN_MOVE`，缺省真。
    pub can_move: bool,
    /// `IS_ACTIVE`，缺省假。
    pub active: bool,
    /// `IS_TEARING_DOWN`，缺省假。
    pub tearing_down: bool,
    /// `HOME_POS`；没有绑定心时是空。
    pub home_pos: Option<BlockPos>,
    /// `playerStuckCounter`：连续几刻有玩家眼睛在 AABB 里。
    pub player_stuck_counter: i32,
    /// `invulnerabilityAnimationRemainingTicks`。
    pub invulnerability_animation: i32,
    /// `attackAnimationRemainingTicks`。
    pub attack_animation: i32,
    /// `deathTime` 超过 45 且拆解时真正移除。
    pub tear_down_time: i32,
}

impl CreakingState {
    /// 官方 `defineSynchedData` 的缺省值；`Default` 给别的生物用 false 填满。
    pub fn new() -> Self {
        Self {
            can_move: true,
            ..Self::default()
        }
    }
}

/// `setTransient(homePos)`：绑定心。
pub fn bind(mob: &mut Mob, home: BlockPos) {
    use mc_bamboo_data::PathType;
    mob.creaking.home_pos = Some(home);
    for kind in [PathType::Damaging, PathType::PowderSnow, PathType::Lava] {
        mob.malus.set(kind, 8.0);
    }
    mob.malus.set(PathType::Fire, 0.0);
    mob.malus.set(PathType::FireInNeighbor, 0.0);
}

/// `isHeartBound()`。
pub fn is_heart_bound(mob: &Mob) -> bool {
    mob.creaking.home_pos.is_some()
}

/// `home_pos` 的 NBT 形状是三个 int 的数组。
pub fn home_tag(home: BlockPos) -> mc_bamboo_nbt::Tag {
    mc_bamboo_nbt::Tag::IntArray(vec![home.x, home.y, home.z])
}

/// 坏数据一律不绑定，不让客户端 / 命令传来的值触发 panic。
pub fn home_from_tag(tag: &mc_bamboo_nbt::Tag) -> Option<BlockPos> {
    let mc_bamboo_nbt::Tag::IntArray(values) = tag else {
        return None;
    };
    (values.len() == 3).then(|| BlockPos::new(values[0], values[1], values[2]))
}

fn is_protector(me: &Entity, home: BlockPos, ctx: &dyn EntityCtx) -> bool {
    use crate::behaviour::misc::creaking_heart_entity::uuid_ints;
    ctx.blocks().creaking_protector(home) == Some(uuid_ints(&me.uuid))
}

/// 失去绑定时在普通死亡计时之前清空生命值，不再调用一次 die。
///
/// A stale binding sets health to zero before the normal death tick without calling die.
pub(super) fn tick_before(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    if let Some(home) = mob.creaking.home_pos
        && !is_protector(me, home, ctx)
    {
        mob.health = 0.0;
    }
}

/// `Creaking.hurtServer` 的分流结果。
///
/// Outcome of `Creaking.hurtServer`.
pub(super) enum CreakingHurt {
    /// 未绑定心或伤害无视无敌：交回 `Monster::hurtServer`。
    /// Unbound or bypasses invulnerability: delegate to `Monster::hurtServer`.
    PassToSuper,
    /// 绑定心且被拒绝（无敌、冷却中、已死，或来源既非活体/投射物也无玩家归责）。
    /// Heart-bound and rejected (invulnerable, cooling down, dead, or non-living/projectile without player blame).
    Rejected,
    /// 绑定心且命中：不掉血，由家里的心（`isProtector` 时）`creakingHurt()` 放树脂和连线。
    /// Heart-bound hit: no damage; the home heart runs `creakingHurt()` (when `isProtector`)
    /// to spread resin and link particles.
    Hurt { notify: Option<BlockPos> },
}

/// `source.getDirectEntity()` 是否是 `LivingEntity` 或 `Projectile`（官方 `Creaking.hurtServer`）。
///
/// Whether `source.getDirectEntity()` is a `LivingEntity` or `Projectile` (`Creaking.hurtServer`).
fn direct_is_living_or_projectile(source: &DamageSource, ctx: &dyn EntityCtx) -> bool {
    if matches!(source.kind, DamageKind::Arrow) {
        return true;
    }
    let Some(uid) = source.direct else {
        return false;
    };
    if uid < crate::entity::FIRST_ENTITY_ID {
        return true;
    }
    let Some(public) = ctx.other(uid) else {
        return false;
    };
    matches!(
        public.kind,
        crate::entity::KindPublic::Mob(_)
            | crate::entity::KindPublic::Arrow(_)
            | crate::entity::KindPublic::WindCharge(_)
            | crate::entity::KindPublic::WitherSkull(_)
            | crate::entity::KindPublic::DragonFireball(_)
            | crate::entity::KindPublic::ShulkerBullet(_)
            | crate::entity::KindPublic::FireworkRocket(_)
            | crate::entity::KindPublic::FishingHook(_)
            | crate::entity::KindPublic::LlamaSpit(_)
            | crate::entity::KindPublic::Egg(_)
            | crate::entity::KindPublic::SplashPotion(_)
            | crate::entity::KindPublic::SmallFireball(_)
            | crate::entity::KindPublic::LargeFireball(_)
    )
}

/// `Creaking.hurtServer`：绑定心时只有无视无敌的伤害会扣血，只有能归责给玩家的命中才让心放树脂。
///
/// `Creaking.hurtServer`: a heart-bound creaking takes no damage unless the source bypasses
/// invulnerability. Only player-attributed hits make the matching heart spread resin.
pub(super) fn hurt_server(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: &DamageSource,
) -> CreakingHurt {
    let Some(home) = mob.creaking.home_pos else {
        return CreakingHurt::PassToSuper;
    };
    if source.kind.bypasses_invulnerability() {
        return CreakingHurt::PassToSuper;
    }
    if living::is_invulnerable_to(me, mob, source)
        || mob.creaking.invulnerability_animation > 0
        || mob.dead
        || mob.health <= 0.0
    {
        return CreakingHurt::Rejected;
    }
    // 官方在判「直接来源是不是活体 / 投射物」之前就 `blameSourceForDamage(source)`：
    // 即使这一下被挡掉，责任方也记下了（后面被炸死时的击杀归属看它）。
    //
    // Vanilla calls `blameSourceForDamage(source)` before testing whether the direct source is
    // a living entity or a projectile: the blame is recorded even for a rejected hit, and a
    // later blast death reads it for the kill credit.
    living::blame_source_for_damage(me, mob, ctx, source);
    // 归责可能沿用上一次命中的玩家，或指向驯服狼的主人。
    // Credit may still belong to a previous player or to a tamed wolf's owner.
    let mut player_credit = source.attacker_is_player;
    if !player_credit && let Some(uuid) = mob.last_hurt_by_player_ref {
        ctx.blocks()
            .for_each_player(&mut |player| player_credit |= player.uuid == Some(uuid));
    }
    if !player_credit && !direct_is_living_or_projectile(source, &*ctx) {
        return CreakingHurt::Rejected;
    }
    mob.creaking.invulnerability_animation = 8;
    mob.events.push(super::MobEvent::EntityEvent { event: 66 });
    living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
    let protector = is_protector(me, home, ctx);
    if protector {
        mob.ambient_sound_time = -mob.mob_type.ambient_sound_interval();
        living::make_sound(me, mob, "minecraft:entity.creaking.sway");
    }
    CreakingHurt::Hurt {
        notify: (protector && player_credit).then_some(home),
    }
}

/// `Creaking.aiStep`：被玩家看着时 `CAN_MOVE=false`，看着的玩家走开后解冻。
pub(super) fn ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if mob.creaking.invulnerability_animation > 0 {
        mob.creaking.invulnerability_animation -= 1;
    }
    if mob.creaking.attack_animation > 0 {
        mob.creaking.attack_animation -= 1;
    }
    let was = mob.creaking.can_move;
    let can_move = check_can_move(me, mob, ctx);
    if was != can_move {
        living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
        living::make_sound(
            me,
            mob,
            if can_move {
                "minecraft:entity.creaking.unfreeze"
            } else {
                "minecraft:entity.creaking.freeze"
            },
        );
        if !can_move {
            mob.xxa = 0.0;
            mob.zza = 0.0;
            mob.jumping = false;
            mob.speed = 0.0;
            mob.navigation.stop();
        }
    }
    mob.creaking.can_move = can_move;
}

/// `isLookingAtMe(player, 0.5, false, true, [eyeY, y+0.5, mid])` 的 Bamboo 版。
fn looking_at_me(
    me: &Entity,
    mob: &Mob,
    player: &crate::entity::ctx::PlayerView,
    view: &dyn crate::entity::ctx::BlockView,
) -> bool {
    if player.gaze_disguise {
        return false;
    }
    let from = player.eye_position();
    let eye = me.position.y + f64::from(mob.eye_height);
    for target_y in [eye, me.position.y + 0.5, (eye + me.position.y) / 2.0] {
        let to = Vec3::new(me.position.x, target_y, me.position.z);
        let offset = to.subtract(from);
        // 射线放最后：人在几百万格高的地方时，逐格走过去要停几秒。
        // The clip comes last: from millions of blocks up, walking it would take seconds.
        if faces(player.look_direction, offset) && view.clip_visual(from, to).is_none() {
            return true;
        }
    }
    false
}

/// 视线朝着 `offset` 那一点，而且没超出 `hasLineOfSight` 的 128 格。`isLookingAtMe` 的第三个
/// 参数是假：左右各 60 度，不随距离收窄。
/// The gaze points at `offset` and the point is within the 128 blocks of `hasLineOfSight`.
/// The third argument of `isLookingAtMe` is false: 60 degrees to each side at any distance.
fn faces(look: Vec3, offset: Vec3) -> bool {
    let (look, direction) = (look.normalize(), offset.normalize());
    look.x * direction.x + look.y * direction.y + look.z * direction.z > 0.5
        && offset.length() <= 128.0
}

/// `Creaking.checkCanMove`：读大脑的 `NEAREST_PLAYERS` 记忆，任一可攻击玩家盯着
/// 12 格内的嘎枝时冻结。
fn check_can_move(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    let players = mob
        .brain
        .as_deref()
        .and_then(|brain| brain.memories.entities(MemoryType::NearestPlayers))
        .map(|list| list.to_vec())
        .unwrap_or_default();
    if players.is_empty() {
        if mob.creaking.active {
            deactivate(me, mob, ctx);
        }
        return true;
    }
    let mut any_attackable = false;
    for uid in players {
        let Some(player) = goals::player_by_uid(ctx.blocks(), uid) else {
            continue;
        };
        if !player.alive || player.spectator || player.creative {
            continue;
        }
        any_attackable = true;
        if looking_at_me(me, mob, &player, ctx.blocks()) {
            if mob.creaking.active {
                return false;
            }
            if player.position.distance_to_sqr(me.position) < 144.0 {
                activate(me, mob, ctx, uid);
                return false;
            }
        }
    }
    if !any_attackable && mob.creaking.active {
        deactivate(me, mob, ctx);
    }
    true
}

fn activate(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, player: EntityUid) {
    if let Some(brain) = mob.brain.as_mut() {
        brain.memories.set(
            MemoryType::AttackTarget,
            crate::entity::mob::brain::memory::MemoryValue::Entity(player),
        );
    }
    living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
    mob.creaking.active = true;
    living::make_sound(me, mob, "minecraft:entity.creaking.activate");
}

fn deactivate(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if let Some(brain) = mob.brain.as_mut() {
        brain.memories.erase(MemoryType::AttackTarget);
    }
    living::own_game_event(me, ctx, crate::game_event::GameEvent::EntityAction);
    mob.creaking.active = false;
    living::make_sound(me, mob, "minecraft:entity.creaking.deactivate");
}

/// `Creaking.doHurtTarget`：非活体返回假；挥击动画 15 刻 + 事件 4，再走
/// `Monster.doHurtTarget`。
pub(super) fn swing_and_hurt(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    target: EntityUid,
) {
    mob.creaking.attack_animation = 15;
    mob.events.push(super::MobEvent::EntityEvent { event: 4 });
    living::do_hurt_target(me, mob, ctx, target);
}

/// `tickDeath` 的拆解分支：45 刻后 `tearDown()`，不走普通 20 刻死亡（也就没有 Poof）。
pub(super) fn tear_down_death(me: &mut Entity, mob: &mut Mob) -> bool {
    if !is_heart_bound(mob) || !mob.creaking.tearing_down {
        return false;
    }
    mob.creaking.tear_down_time += 1;
    if mob.creaking.tear_down_time <= 45 || me.removed {
        return true;
    }
    tear_down_effects(me, mob);
    me.discard();
    true
}

/// `Creaking.playerIsStuckInYou()`：读大脑 `NEAREST_PLAYERS` 记忆，任一玩家的眼睛
/// 落在嘎枝碰撞盒内时 `player_stuck_counter += 1`，超过 4 返回 `true`；否则归零返回 `false`。
///
/// `Creaking.playerIsStuckInYou()`: check `NEAREST_PLAYERS`; if any player's eye
/// lies inside the creaking's bounding box, increment `player_stuck_counter` and
/// return `counter > 4`; otherwise reset the counter to 0 and return `false`.
pub(crate) fn player_is_stuck_in_you(me: &Entity, mob: &mut Mob, world: &crate::World) -> bool {
    let Some(players) = mob
        .brain
        .as_deref()
        .and_then(|brain| brain.memories.entities(MemoryType::NearestPlayers))
    else {
        mob.creaking.player_stuck_counter = 0;
        return false;
    };
    if players.is_empty() {
        mob.creaking.player_stuck_counter = 0;
        return false;
    }
    let bounds = me.bounding_box();
    for &uid in players {
        let Some(player) = world.level().player_view(uid) else {
            continue;
        };
        let eye = player.eye_position();
        if bounds.min_x <= eye.x
            && eye.x < bounds.max_x
            && bounds.min_y <= eye.y
            && eye.y < bounds.max_y
            && bounds.min_z <= eye.z
            && eye.z < bounds.max_z
        {
            mob.creaking.player_stuck_counter += 1;
            return mob.creaking.player_stuck_counter > 4;
        }
    }
    mob.creaking.player_stuck_counter = 0;
    false
}

/// `Creaking.tearDown()` 在 `remove(DISCARDED)` 之前的效果：碰撞盒中心两团 `block_crumble`
/// （苍白橡木 100 个、醒着的嘎吱之心 10 个，扩散是盒子三边的 0.3 倍，速度 0），然后死亡声。
///
/// The effects of `Creaking.tearDown()` before `remove(DISCARDED)`: two `block_crumble`
/// bursts at the bounding-box centre (100 of pale oak wood, 10 of an awake creaking heart,
/// spread 0.3 times each box side, speed 0), then the death sound.
pub(crate) fn tear_down_effects(me: &mut Entity, mob: &mut Mob) {
    use crate::state::{BlockState, CREAKING_HEART_STATE, CreakingHeartState};
    use mc_bamboo_core::Axis;
    use mc_bamboo_data::{blocks, registries::particle_type};

    let bounds = me.bounding_box();
    let center = bounds.center();
    let offset = Vec3::new(
        bounds.size(Axis::X) * 0.3,
        bounds.size(Axis::Y) * 0.3,
        bounds.size(Axis::Z) * 0.3,
    );
    let wood = BlockState(blocks::PALE_OAK_WOOD).default_state();
    let heart = BlockState(blocks::CREAKING_HEART)
        .default_state()
        .with(CREAKING_HEART_STATE, CreakingHeartState::Awake);
    for (state, count) in [(wood, 100), (heart, 10)] {
        mob.events.push(super::MobEvent::Particles {
            particle: particle_type::BLOCK_CRUMBLE,
            item: Some(i32::try_from(state.0).unwrap_or(0)),
            position: center,
            offset,
            speed: 0.0,
            count,
        });
    }
    living::make_sound(me, mob, "minecraft:entity.creaking.death");
}

/// `Creaking.creakingDeathEffects(damageSource)`：`blameSourceForDamage` 记下责任方，
/// `die(damageSource)` 走完整的死亡（击杀记分、`ENTITY_DIE`、空战利品表、实体事件 3），
/// 最后抽搐声。嘎吱之心被玩家挖掉或被爆炸炸掉时由 `removeProtector(damageSource)` 调用。
///
/// `Creaking.creakingDeathEffects(damageSource)`: `blameSourceForDamage` records who is
/// responsible, `die(damageSource)` runs the full death (kill score, `ENTITY_DIE`, the empty
/// loot table, entity event 3), then the twitch sound. `removeProtector(damageSource)` calls
/// it when a player mines the heart or an explosion destroys it.
pub(crate) fn death_effects(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    source: DamageSource,
) {
    living::blame_source_for_damage(me, mob, ctx, &source);
    living::die(me, mob, ctx, source);
    living::make_sound(me, mob, "minecraft:entity.creaking.twitch");
}

/// 逐刻对拍用的状态行。
impl Mob {}

#[cfg(test)]
mod gaze_tests {
    use super::*;

    #[test]
    fn a_wide_gaze_counts_at_any_distance_up_to_128_blocks() {
        let look = Vec3::new(0.0, 0.0, 1.0);
        let at = |degrees: f64, distance: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            Vec3::new(sin * distance, 0.0, cos * distance)
        };
        // 以前 10 格外要对准 18 度以内。 / Ten blocks away used to need 18 degrees.
        for distance in [1.0, 10.0, 100.0] {
            assert!(faces(look, at(59.0, distance)));
            assert!(!faces(look, at(61.0, distance)));
        }
        assert!(faces(look, at(0.0, 128.0)));
        assert!(!faces(look, at(0.0, 128.5)));
        assert!(!faces(look, Vec3::default()));
    }
}
