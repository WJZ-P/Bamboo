//! 僵尸猪灵：官方 `Zombie` → `ZombifiedPiglin`，同时实现 `NeutralMob`。
//!
//! 近战、破门、幼年、`finalizeSpawn` 的大部分都走僵尸那一支（[`super::MobType::is_zombie`]）；
//! 这里放它自己的部分：属性、目标表、`setTarget` 抽两个计时、`customServerAiStep`
//! （生气加速、第一声生气叫声、持久愤怒、隔 4–6 秒叫一次同伴）、`HurtByTargetGoal` 的
//! `alertOthers`（僵尸一支共用）、金剑 / 金矛和猪被闪电劈成僵尸猪灵。持久愤怒的状态和存档
//! 复用 [`super::neutral`]。
//!
//! Zombified piglins: vanilla `Zombie` → `ZombifiedPiglin`, also a `NeutralMob`. Melee,
//! door breaking, babies and most of `finalizeSpawn` follow the zombie branch
//! ([`super::MobType::is_zombie`]); this module holds its own parts: attributes, the goal
//! tables, the two timers drawn in `setTarget`, `customServerAiStep` (anger speed, the first
//! angry sound, persistent anger, alerting kin every 4–6 seconds), the
//! `HurtByTargetGoal.alertOthers` shared by the zombie branch, the golden sword or spear,
//! and pigs struck by lightning. Persistent anger state and saves reuse [`super::neutral`].

use mc_bamboo_core::Vec3;
use mc_bamboo_data::{items, registries::attribute};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob, MobType,
    attributes::{Attributes, Modifier, Operation},
    goals::{self, Goal, GoalSelector, TargetType, WrappedGoal},
    living, neutral,
};
use crate::{
    entity::{
        Entity, EntityUid, KindPublic,
        ctx::{Command, EntityCtx},
    },
    random::RandomSource,
    shape::Aabb,
    world::World,
};

/// `ZombifiedPiglin.SPEED_MODIFIER_ATTACKING_ID`（`minecraft:attacking`），`ADD_VALUE` 0.05。
const SPEED_MODIFIER_ATTACKING: &str = "minecraft:attacking";
const SPEED_MODIFIER_ATTACKING_AMOUNT: f64 = 0.05;

/// `ZombifiedPiglin.ALERT_RANGE_Y`：叫同伴的竖直范围。
const ALERT_RANGE_Y: f64 = 10.0;

/// `ZombifiedPiglin.ANGRY` 音效。
const ANGRY_SOUND: &str = "minecraft:entity.zombified_piglin.angry";

/// 僵尸猪灵自己的两个计时（官方 `playFirstAngerSoundIn` / `ticksUntilNextAlert`）。
/// 相对刻数，不存档，随实体行搬岛。
///
/// The zombified piglin's own two timers (`playFirstAngerSoundIn` /
/// `ticksUntilNextAlert`). Relative ticks, not saved, moved with the entity row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ZombifiedPiglinState {
    /// 离第一声生气叫声还有几刻；0 表示没有排着的。
    pub play_first_anger_sound_in: i32,
    /// 离下一次 `maybeAlertOthers` 真的去叫同伴还有几刻。
    pub ticks_until_next_alert: i32,
}

/// `ZombifiedPiglin.createAttributes`：`Zombie.createAttributes` 再把增援概率设 0、
/// 移速 0.23、攻击力 5。
///
/// `ZombifiedPiglin.createAttributes`: `Zombie.createAttributes` with a zero reinforcement
/// chance, 0.23 speed and 5 attack damage.
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::zombie();
    table.set_base(attribute::SPAWN_REINFORCEMENTS, 0.0);
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.23_f32));
    table.set_base(attribute::ATTACK_DAMAGE, 5.0);
    table
}

fn wrap(priority: i32, goal: Goal) -> WrappedGoal {
    WrappedGoal {
        priority,
        running: false,
        goal,
    }
}

/// `Zombie.registerGoals` 的三个（海龟蛋、看玩家、四处看），再接
/// `ZombifiedPiglin.addBehaviourGoals`：`(1, SpearUseGoal)`、`(2, ZombieAttackGoal)`、
/// `(7, WaterAvoidingRandomStrollGoal)`。按 `addGoal` 的顺序排，不按优先级。
/// 用矛的近战没有建模，和僵尸一样只占位。
///
/// The three goals of `Zombie.registerGoals` (turtle eggs, look at player, look around),
/// then `ZombifiedPiglin.addBehaviourGoals`: `(1, SpearUseGoal)`, `(2, ZombieAttackGoal)`,
/// `(7, WaterAvoidingRandomStrollGoal)`, in `addGoal` order. Spear melee is a placeholder,
/// as for zombies.
pub(super) fn goals() -> GoalSelector {
    GoalSelector::from_goals(vec![
        wrap(4, Goal::TurtleEgg { speed: 1.0 }),
        wrap(
            8,
            Goal::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            },
        ),
        wrap(
            8,
            Goal::RandomLookAround {
                rel_x: 0.0,
                rel_z: 0.0,
                look_time: 0,
            },
        ),
        wrap(1, Goal::Unavailable("SpearUseGoal")),
        wrap(2, goals::melee_attack(1.0, false, "ZombieAttackGoal")),
        wrap(
            7,
            Goal::Stroll {
                speed: 1.0,
                interval: 120,
                probability: 0.001,
                wanted: Vec3::default(),
                force_trigger: false,
            },
        ),
    ])
}

/// `ZombifiedPiglin.addBehaviourGoals` 的 `targetSelector`：`(1, HurtByTargetGoal` 叫同类
/// `)`、`(2, NearestAttackableTargetGoal<Player>(10, true, false, isAngryAt))`、
/// `(3, ResetUniversalAngerTargetGoal)`。
///
/// The `targetSelector` of `ZombifiedPiglin.addBehaviourGoals`: `(1, HurtByTargetGoal`
/// alerting kin`)`, `(2, NearestAttackableTargetGoal<Player>(10, true, false, isAngryAt))`
/// and `(3, ResetUniversalAngerTargetGoal)`.
pub(super) fn targets() -> GoalSelector {
    GoalSelector::from_goals(vec![
        wrap(
            1,
            Goal::HurtByTarget {
                timestamp: -1,
                unseen_ticks: 0,
            },
        ),
        wrap(2, Goal::nearest_target(TargetType::AngerPlayer)),
        wrap(
            3,
            Goal::ResetUniversalAnger {
                last: 0,
                alert_others: true,
            },
        ),
    ])
}

/// `UniformInt.sample`：`nextInt(max - min + 1) + min`。
fn sample(random: &mut crate::entity::JavaRandom, min: i32, max: i32) -> i32 {
    random.next_int_bounded(max - min + 1) + min
}

/// `FIRST_ANGER_SOUND_DELAY = TimeUtil.rangeOfSeconds(0, 1)`：0–20 刻。
fn first_anger_sound_delay(random: &mut crate::entity::JavaRandom) -> i32 {
    sample(random, 0, 20)
}

/// `ALERT_INTERVAL = TimeUtil.rangeOfSeconds(4, 6)`：80–120 刻。
fn alert_interval(random: &mut crate::entity::JavaRandom) -> i32 {
    sample(random, 80, 120)
}

/// `PERSISTENT_ANGER_TIME = TimeUtil.rangeOfSeconds(20, 39)`：400–780 刻，
/// `startPersistentAngerTimer` 用。
fn anger_time(me: &mut Entity) -> i64 {
    i64::from(sample(&mut me.random, 400, 780))
}

/// `ZombifiedPiglin.setTarget` 在 `super.setTarget` 之前的那一段：原来没有目标、新目标
/// 不为空时，先抽第一声生气叫声的延迟，再抽下一次叫同伴的间隔（都是自己的随机源）。
/// `had_target` 是调用方按 `Mob.getTarget()`（过了 `asValidTarget`）算的。
///
/// The part of `ZombifiedPiglin.setTarget` before `super.setTarget`: with no current
/// target and a new one, draw the first angry-sound delay, then the alert interval (both on
/// the entity's own random). `had_target` is `Mob.getTarget()` (after `asValidTarget`) as
/// the caller computed it.
pub(super) fn before_set_target(
    me: &mut Entity,
    mob: &mut Mob,
    had_target: bool,
    target: Option<EntityUid>,
) {
    if mob.mob_type != MobType::ZombifiedPiglin || had_target || target.is_none() {
        return;
    }
    mob.zombified_piglin.play_first_anger_sound_in = first_anger_sound_delay(&mut me.random);
    mob.zombified_piglin.ticks_until_next_alert = alert_interval(&mut me.random);
}

/// `ZombifiedPiglin.customServerAiStep`：生气时给成年的加 `attacking` 移速（临时），
/// 数第一声生气叫声；不生气时撤掉加速。然后 `updatePersistentAnger(level, true)`，有目标
/// 时 `maybeAlertOthers`。`super`（`Zombie` / `Monster`）这一层是空的。
///
/// `ZombifiedPiglin.customServerAiStep`: while angry an adult gets the transient
/// `attacking` speed and counts down the first angry sound; otherwise the boost is
/// removed. Then `updatePersistentAnger(level, true)`, and `maybeAlertOthers` with a
/// target. The `super` layers (`Zombie` / `Monster`) are empty.
pub(super) fn custom_server_ai_step(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let now = ctx.blocks().game_time();
    let baby = mob.is_baby();
    let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) else {
        return;
    };
    if mob.anger.is_angry(now) {
        if !baby && speed.modifier(SPEED_MODIFIER_ATTACKING).is_none() {
            speed.modifiers.push(Modifier {
                id: SPEED_MODIFIER_ATTACKING.to_owned(),
                amount: SPEED_MODIFIER_ATTACKING_AMOUNT,
                operation: Operation::AddValue,
                permanent: false,
            });
        }
        maybe_play_first_anger_sound(me, mob);
    } else if speed.modifier(SPEED_MODIFIER_ATTACKING).is_some() {
        speed.remove_modifier(SPEED_MODIFIER_ATTACKING);
    }
    neutral::update(me, mob, ctx, true, anger_time);
    if let Some(target) = goals::combat_target(mob, ctx) {
        maybe_alert_others(me, mob, ctx, target);
    }
}

/// `ZombifiedPiglin.maybePlayFirstAngerSound`。
fn maybe_play_first_anger_sound(me: &mut Entity, mob: &mut Mob) {
    let state = &mut mob.zombified_piglin;
    if state.play_first_anger_sound_in > 0 {
        state.play_first_anger_sound_in -= 1;
        if state.play_first_anger_sound_in == 0 {
            play_anger_sound(me, mob);
        }
    }
}

/// `ZombifiedPiglin.playAngerSound`：音量是 `getSoundVolume() * 2`，音高是
/// `getVoicePitch() * 1.8`（取两次随机数）。
///
/// `ZombifiedPiglin.playAngerSound`: `getSoundVolume() * 2` volume and
/// `getVoicePitch() * 1.8` pitch (two draws).
fn play_anger_sound(me: &mut Entity, mob: &mut Mob) {
    let pitch = living::voice_pitch(me, mob) * 1.8;
    let volume = mob.mob_type.sound_volume() * 2.0;
    living::play_sound(me, mob, ANGRY_SOUND, volume, pitch);
}

/// `ZombifiedPiglin.getAmbientSound`：生气时是 `angry`，否则是普通叫声。
///
/// `ZombifiedPiglin.getAmbientSound`: `angry` while angry, the plain call otherwise.
pub(super) fn ambient_sound(mob: &Mob, now: i64) -> &'static str {
    if mob.anger.is_angry(now) {
        ANGRY_SOUND
    } else {
        "minecraft:entity.zombified_piglin.ambient"
    }
}

/// `ZombifiedPiglin.maybeAlertOthers`：间隔还没到就减一；到了看得见目标就 `alertOthers`，
/// 再重抽间隔。
///
/// `ZombifiedPiglin.maybeAlertOthers`: count the interval down; once it runs out, alert
/// others when the target is in sight and draw a new interval.
fn maybe_alert_others(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    target: goals::CombatTarget,
) {
    if mob.zombified_piglin.ticks_until_next_alert > 0 {
        mob.zombified_piglin.ticks_until_next_alert -= 1;
        return;
    }
    if living::has_line_of_sight(me, mob, ctx.blocks(), target.uid, target.eye_position()) {
        alert_kin(me, mob, ctx, target.uid, true);
    }
    mob.zombified_piglin.ticks_until_next_alert = alert_interval(&mut me.random);
}

/// `HurtByTargetGoal.alertOthers` 在僵尸一支上的那份：僵尸的 `setAlertOthers(ZombifiedPiglin)`
/// 和僵尸猪灵的 `setAlertOthers()`。敌人是 `getLastHurtByMob()`。
///
/// The zombie-branch `HurtByTargetGoal.alertOthers`: the zombie's
/// `setAlertOthers(ZombifiedPiglin)` and the zombified piglin's `setAlertOthers()`. The
/// enemy is `getLastHurtByMob()`.
pub(super) fn hurt_by_alert_others(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if let Some(enemy) = mob.last_hurt_by_mob {
        alert_kin(me, mob, ctx, enemy, false);
    }
}

/// `Level.getEntitiesOfClass(mob.getClass(), ...)` 再去掉 `toIgnoreAlert`：僵尸的类包括
/// 它所有的子类（尸壳、溺尸、僵尸村民、僵尸猪灵），但僵尸登记了不叫僵尸猪灵；别的种类
/// 只匹配自己（它们没有子类）。
///
/// `Level.getEntitiesOfClass(mob.getClass(), ...)` minus `toIgnoreAlert`: the zombie class
/// covers all its subclasses (husks, drowned, zombie villagers, zombified piglins) except
/// the zombified piglins it registered to skip; other kinds match themselves only (they
/// have no subclasses).
pub(super) const fn alerts_kind(me: MobType, other: MobType) -> bool {
    match me {
        MobType::Zombie => other.is_zombie() && !matches!(other, MobType::ZombifiedPiglin),
        _ => me as u8 == other as u8,
    }
}

/// 叫同伴的共用部分：跟随距离（竖直 10 格）的盒子里，同类、不是自己、没有目标、不和敌人
/// 结盟的，都把敌人设成目标。`own_alert` 为真是僵尸猪灵自己的 `alertOthers`（只找僵尸猪灵），
/// 否则是 `HurtByTargetGoal.alertOthers`（按 [`alerts_kind`]）。
///
/// The shared alert: inside the follow-range box (10 blocks vertically), every kin that is
/// not this mob, has no target and is not allied to the enemy takes the enemy as its
/// target. `own_alert` is the zombified piglin's own `alertOthers` (zombified piglins
/// only); otherwise it is `HurtByTargetGoal.alertOthers` (by [`alerts_kind`]).
fn alert_kin(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    enemy: EntityUid,
    own_alert: bool,
) {
    let within = mob.attributes.value(attribute::FOLLOW_RANGE);
    let corner = me.position;
    let area = Aabb::new(
        corner.x,
        corner.y,
        corner.z,
        corner.x + 1.0,
        corner.y + 1.0,
        corner.z + 1.0,
    )
    .inflate(within, ALERT_RANGE_Y, within);
    let enemy_team = enemy_team(ctx, enemy);
    let kind = mob.mob_type;
    let mut others = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        let matches = if own_alert {
            public.mob_type == MobType::ZombifiedPiglin
        } else {
            alerts_kind(kind, public.mob_type)
        };
        if !matches || other.uid == me.id || other.removed || public.has_target {
            return;
        }
        others.push((other.uid, public.uuid));
    });
    // `other.isAlliedTo(enemy)`：两边在同一个队伍里。
    // `other.isAlliedTo(enemy)`: both sides are on the same team.
    let others: Vec<EntityUid> = others
        .into_iter()
        .filter(|(_, uuid)| {
            !enemy_team.is_some_and(|team| ctx.blocks().entity_team(uuid) == Some(team))
        })
        .map(|(uid, _)| uid)
        .collect();
    if !others.is_empty() {
        ctx.emit(Command::AlertZombies { others, enemy }, me);
    }
}

/// 敌人的队伍：玩家看玩家视图，生物按 UUID 查记分板。
///
/// The enemy's team: from the player view for players, by UUID for mobs.
fn enemy_team(ctx: &dyn EntityCtx, enemy: EntityUid) -> Option<u32> {
    if let Some(player) = goals::player_by_uid(ctx.blocks(), enemy) {
        return player.team;
    }
    let other = ctx.other(enemy)?;
    let KindPublic::Mob(public) = &other.kind else {
        return None;
    };
    ctx.blocks().entity_team(&public.uuid)
}

/// 落地 [`Command::AlertZombies`]：每一个此刻 `getTarget()` 仍为空的同伴 `setTarget(enemy)`；
/// 僵尸猪灵的 `setTarget` 会先用它自己的随机源抽两个计时。
///
/// Lands [`Command::AlertZombies`]: every kin whose `getTarget()` is still empty runs
/// `setTarget(enemy)`; a zombified piglin's `setTarget` first draws its two timers on its
/// own random.
pub(crate) fn apply_alert(world: &mut World, others: &[EntityUid], enemy: EntityUid) {
    if !super::polar_bear::valid_enemy(world, enemy) {
        return;
    }
    for &other in others {
        let mut current = None;
        world.with_entity_mut(other, &mut |entity| {
            current = entity.kind.mob().and_then(|mob| mob.target);
        });
        if current.is_some_and(|target| super::polar_bear::valid_enemy(world, target)) {
            continue;
        }
        world.with_entity_mut(other, &mut |entity| {
            entity.with_mob(|me, mob| {
                before_set_target(me, mob, false, Some(enemy));
                super::enderman::set_target(me, mob, Some(enemy));
            });
        });
    }
}

/// `ZombifiedPiglin.populateDefaultEquipmentSlots`：不调 `super`，没有盔甲；主手
/// `nextInt(20) == 0` 时金矛，否则金剑。
///
/// `ZombifiedPiglin.populateDefaultEquipmentSlots`: no `super`, so no armour; the main hand
/// gets a golden spear when `nextInt(20) == 0`, else a golden sword.
pub(super) fn populate_equipment(mob: &mut Mob, random: &dyn RandomSource) {
    let item = if random.next_int(20) == 0 {
        items::GOLDEN_SPEAR
    } else {
        items::GOLDEN_SWORD
    };
    mob.equipment
        .set(EquipmentSlot::MainHand, ItemStack::new(item, 1));
}

/// `ZombifiedPiglin.checkZombifiedPiglinSpawnRules`：不是和平难度，脚下不是下界疣块。
/// 没有光照和刷怪笼的分支，也不取随机数。
///
/// `ZombifiedPiglin.checkZombifiedPiglinSpawnRules`: not peaceful and no nether wart
/// block below. There is no light or spawner branch and nothing is drawn.
pub fn check_spawn_rules(difficulty: i32, below: crate::state::BlockState) -> bool {
    difficulty != 0 && !below.is(mc_bamboo_data::blocks::NETHER_WART_BLOCK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BlockState;

    #[test]
    fn attributes_and_dimensions_match_vanilla() {
        let entity = Entity::by_mob_type(MobType::ZombifiedPiglin, Vec3::default());
        let mob = entity.kind.mob().expect("a zombified piglin is a mob");
        assert_eq!(mob.attributes.base(attribute::ATTACK_DAMAGE), 5.0);
        assert_eq!(mob.attributes.base(attribute::SPAWN_REINFORCEMENTS), 0.0);
        assert_eq!(mob.attributes.base(attribute::FOLLOW_RANGE), 35.0);
        assert_eq!(mob.attributes.base(attribute::ARMOR), 2.0);
        assert_eq!(
            mob.attributes.base(attribute::MOVEMENT_SPEED),
            f64::from(0.23_f32)
        );
        assert_eq!(entity.dimensions, (0.6, 1.95));
        assert_eq!(mob.eye_height, 1.79);
        assert_eq!(
            MobType::ZombifiedPiglin.dimensions(true),
            (0.49, 0.98, 0.78)
        );
        assert!(MobType::ZombifiedPiglin.is_zombie());
        // `Zombie extends Monster`：怪物的经验、亮处 `noActionTime`、不是 `AgeableMob`。
        // `Zombie extends Monster`: monster experience, bright-light `noActionTime`, and
        // not an `AgeableMob`.
        assert!(MobType::ZombifiedPiglin.is_monster());
        assert!(!MobType::ZombifiedPiglin.is_ageable());
        assert_eq!(MobType::ZombifiedPiglin.xp_reward(), 5);
        assert!(MobType::ZombifiedPiglin.fire_immune());
        assert_eq!(mob.pathfinding_malus(mc_bamboo_data::PathType::Lava), 8.0);
    }

    /// 目标表按 `addGoal` 的顺序：僵尸的三个在前，再是自己的三个；目标选择器三个。
    ///
    /// Goals follow `addGoal` order: the zombie's three first, then its own three; three
    /// target goals.
    #[test]
    fn goals_follow_vanilla_order() {
        let mob = Mob::new(MobType::ZombifiedPiglin);
        let names: Vec<(i32, &str)> = mob
            .goals
            .goals
            .iter()
            .map(|wrapped| (wrapped.priority, wrapped.goal.name()))
            .collect();
        assert_eq!(
            names,
            vec![
                (4, "ZombieAttackTurtleEggGoal"),
                (8, "LookAtPlayerGoal"),
                (8, "RandomLookAroundGoal"),
                (1, "SpearUseGoal"),
                (2, "ZombieAttackGoal"),
                (7, "WaterAvoidingRandomStrollGoal"),
            ]
        );
        let targets: Vec<(i32, &str)> = mob
            .target_goals
            .goals
            .iter()
            .map(|wrapped| (wrapped.priority, wrapped.goal.name()))
            .collect();
        assert_eq!(
            targets,
            vec![
                (1, "HurtByTargetGoal"),
                (2, "NearestAttackableTargetGoal"),
                (3, "ResetUniversalAngerTargetGoal"),
            ]
        );
    }

    /// `setTarget`：只有从无到有才抽两个计时，范围是 0–20 和 80–120。
    ///
    /// `setTarget` draws the two timers only when gaining a target, in 0–20 and 80–120.
    #[test]
    fn set_target_draws_the_two_timers_once() {
        let mut entity = Entity::by_mob_type(MobType::ZombifiedPiglin, Vec3::default());
        entity.random = crate::entity::JavaRandom::new(7);
        let mut reference = crate::entity::JavaRandom::new(7);
        entity.with_mob(|me, mob| {
            before_set_target(me, mob, false, Some(3));
            assert_eq!(
                mob.zombified_piglin.play_first_anger_sound_in,
                reference.next_int_bounded(21)
            );
            assert_eq!(
                mob.zombified_piglin.ticks_until_next_alert,
                reference.next_int_bounded(41) + 80
            );
            let seed = me.random.state();
            before_set_target(me, mob, true, Some(4));
            before_set_target(me, mob, false, None);
            assert_eq!(me.random.state(), seed);
        });
    }

    /// 僵尸叫同类时跳过僵尸猪灵；别的种类只叫自己。
    ///
    /// A zombie's alert skips zombified piglins; other kinds alert only themselves.
    #[test]
    fn alert_classes_follow_the_class_tree() {
        assert!(alerts_kind(MobType::Zombie, MobType::Husk));
        assert!(alerts_kind(MobType::Zombie, MobType::ZombieVillager));
        assert!(alerts_kind(MobType::Zombie, MobType::Zombie));
        assert!(!alerts_kind(MobType::Zombie, MobType::ZombifiedPiglin));
        assert!(alerts_kind(
            MobType::ZombifiedPiglin,
            MobType::ZombifiedPiglin
        ));
        assert!(!alerts_kind(MobType::ZombifiedPiglin, MobType::Zombie));
        assert!(!alerts_kind(MobType::Husk, MobType::Zombie));
        assert!(alerts_kind(MobType::Drowned, MobType::Drowned));
    }

    #[test]
    fn spawn_rules_refuse_peaceful_and_nether_wart_blocks() {
        let stone = BlockState(mc_bamboo_data::blocks::NETHERRACK);
        let wart = BlockState(mc_bamboo_data::blocks::NETHER_WART_BLOCK);
        assert!(check_spawn_rules(2, stone));
        assert!(!check_spawn_rules(0, stone));
        assert!(!check_spawn_rules(3, wart));
    }

    /// 存档写 `anger_end_time` / `angry_at`，和僵尸的键一起；读回来愤怒还在。
    ///
    /// Saves write `anger_end_time` / `angry_at` with the zombie keys; loading keeps the
    /// anger.
    #[test]
    fn nbt_round_trip_keeps_the_anger() {
        use crate::entity::mob::nbt;
        let mut entity = Entity::by_mob_type(MobType::ZombifiedPiglin, Vec3::new(0.5, 64.0, 0.5));
        entity.with_mob(|_, mob| {
            mob.anger = neutral::Anger {
                end_time: 900,
                target: Some([5; 16]),
            };
            mob.set_zombie_baby(true);
        });
        let tag = nbt::write_mob(&entity.split()).expect("write zombified piglin");
        let mut loaded = nbt::read_mob(&tag, "minecraft:zombified_piglin", 7)
            .expect("read zombified piglin")
            .expect("modelled")
            .into_entity();
        loaded.with_mob(|_, mob| {
            assert_eq!(mob.anger.end_time, 900);
            assert_eq!(mob.anger.target, Some([5; 16]));
            assert!(mob.is_baby());
        });
    }
}
