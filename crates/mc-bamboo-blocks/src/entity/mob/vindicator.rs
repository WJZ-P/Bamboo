//! 卫道士：官方 `PatrollingMonster` → `Raider` → `AbstractIllager` → `Vindicator`。
//!
//! 属性、`Johnny` 彩蛋、主手铁斧和存档键照 26.3 字节码。`Raider` 的四个袭击目标、
//! 袭击中的 `VindicatorBreakDoorGoal`（普通难度也破门）和 `RaiderOpenDoorGoal`
//! （开门后下一次检查就关上）的实现在 [`super::raider`]。
//!
//! Vindicator: vanilla `PatrollingMonster` → `Raider` → `AbstractIllager` →
//! `Vindicator`. Attributes, the `Johnny` easter egg, the iron axe and the save
//! keys follow the 26.3 bytecode. The four `Raider` raid goals, the raid-only
//! `VindicatorBreakDoorGoal` (breaking doors on normal too) and
//! `RaiderOpenDoorGoal` (closing the door again at the next check) live in
//! [`super::raider`].

use mc_bamboo_core::Vec3;
use mc_bamboo_data::{items, registries::attribute};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob,
    attributes::Attributes,
    avoid::{AvoidClass, AvoidEntity},
    goals::{Goal, GoalSelector, TargetType},
    navigation::Navigation,
    raider::RaiderGoal,
};
use crate::{entity::Entity, random::RandomSource};

/// `Vindicator` 自己的状态：Johnny 彩蛋。
///
/// Vindicator-only state: the Johnny easter egg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VindicatorState {
    pub johnny: bool,
}

/// `Vindicator.createAttributes()`：24 血、0.35 移速、12 跟随、5 攻击。
///
/// `Vindicator.createAttributes()`: 24 health, 0.35 speed, 12 follow range and
/// 5 attack damage.
pub(super) fn attributes() -> Attributes {
    let mut table = Attributes::skeleton();
    table.set_base(attribute::MAX_HEALTH, 24.0);
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.35_f32));
    table.set_base(attribute::FOLLOW_RANGE, 12.0);
    table.set_base(attribute::ATTACK_DAMAGE, 5.0);
    table
}

/// `Vindicator.registerGoals` 的注册顺序（父类链 + 自己）。
///
/// The `Vindicator.registerGoals` order (superclass chain + its own goals).
pub(super) fn goals(navigation: &mut Navigation) -> GoalSelector {
    let mut goals = vec![(4, Goal::Raider(RaiderGoal::patrol()))];
    goals.extend(super::raider::raider_goals(
        super::raider::RaiderGoal::raid_goals(),
    ));
    goals.extend([
        (0, Goal::Float),
        (
            1,
            Goal::Avoid(AvoidEntity::new(AvoidClass::Creaking, 8.0, 1.0, 1.2)),
        ),
        // `VindicatorBreakDoorGoal(2)`：只在有活跃袭击时能启动。
        (2, Goal::Raider(RaiderGoal::BreakDoor)),
        (3, Goal::Raider(RaiderGoal::OpenDoor(Default::default()))),
        (
            4,
            Goal::Raider(RaiderGoal::HoldGround {
                hostile_radius_sqr: 10.0 * 10.0,
            }),
        ),
        (5, Goal::melee(1.0, false)),
        (
            8,
            Goal::Stroll {
                speed: 0.6,
                interval: 120,
                probability: super::goals::PLAIN_STROLL,
                wanted: Vec3::default(),
                force_trigger: false,
            },
        ),
        (
            9,
            Goal::LookAtPlayer {
                look_distance: 3.0,
                probability: 1.0,
                look_at: None,
                look_time: 0,
            },
        ),
        (
            10,
            Goal::Raider(RaiderGoal::LookAtMob {
                look_distance: 8.0,
                probability: 0.02,
                look_at: None,
                look_time: 0,
            }),
        ),
    ]);
    navigation.flags.can_float = true;
    GoalSelector::from_ordered_pairs(goals)
}

/// `Vindicator` 的目标选择器：受伤反击、玩家、村民、铁傀儡、Johnny 彩蛋。
///
/// The vindicator's target selector: hurt by, players, villagers, iron golems
/// and the Johnny easter egg.
pub(super) fn targets() -> GoalSelector {
    GoalSelector::from_ordered_pairs(vec![
        (
            1,
            Goal::HurtByTarget {
                timestamp: -1,
                unseen_ticks: 0,
            },
        ),
        (2, Goal::nearest_target(TargetType::Player)),
        // `NearestAttackableTargetGoal(AbstractVillager.class, true)`：村民目标记视线丢失。
        // `NearestAttackableTargetGoal(AbstractVillager.class, true)`: villagers keep the
        // sight memory.
        (3, Goal::nearest_target(TargetType::Villager)),
        (3, Goal::nearest_target(TargetType::IronGolem)),
        (
            4,
            Goal::Raider(RaiderGoal::Johnny {
                interval: 0,
                unseen_ticks: 0,
                found: None,
            }),
        ),
    ])
}

/// `Vindicator.populateDefaultEquipmentSlots`：主手铁斧；PatrollingMonster 的
/// 队长 / 巡逻状态和 Mob 的初始化按官方顺序各取随机数。
///
/// `Vindicator.populateDefaultEquipmentSlots` puts an iron axe in the main hand;
/// the patrol and Mob initialization draw their numbers in the official order.
pub(super) fn finalize_spawn(
    entity: &mut Entity,
    random: &dyn RandomSource,
    reason: super::spawn::SpawnReason,
) {
    entity.with_mob(|_, mob| {
        mob.raider.can_join_raid = true;
        // `Vindicator` 继承 `PatrollingMonster.canBeLeader() == true`（6% 当巡逻队长）。
        // `Vindicator` inherits `PatrollingMonster.canBeLeader() == true` (6% patrol leader).
        super::raider::finalize_patrol(mob, random, reason, true);
        super::spawn::finalize_mob(random, mob);
        mob.equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(items::IRON_AXE, 1));
    });
}

/// `Vindicator.addAdditionalSaveData` 的 `Johnny` 键：只在为真时写。
///
/// The `Johnny` key of `Vindicator.addAdditionalSaveData`: written only when true.
pub(super) fn save(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    if mob.vindicator.johnny {
        out.push(("Johnny".to_owned(), Tag::Byte(1)));
    }
}

/// `Vindicator.applyRaidBuffs`：先抽一次 `nextFloat` 和 `Raid.getEnchantOdds()` 比，
/// 中了就按波次给新铁斧套锋利（`wave > 5` 用 post_wave_5 的 II，否则 I）；无论
/// 中不中，主手都换成这把新铁斧（覆盖旧的）。
///
/// `Vindicator.applyRaidBuffs`: draw `nextFloat` once and compare it to
/// `Raid.getEnchantOdds()`; a hit enchants a fresh iron axe with Sharpness
/// (`wave > 5` gives post-wave-5 II, otherwise I). The main hand is always
/// replaced with this axe.
pub(crate) fn apply_raid_buffs(
    me: &mut Entity,
    mob: &mut Mob,
    enchant_odds: f32,
    wave: i32,
    providers: Option<(&dyn crate::enchantment::EnchantmentProviders, f32)>,
) {
    let enchant = me.random.next_float() <= enchant_odds;
    let mut axe = ItemStack::new(items::IRON_AXE, 1);
    if enchant {
        if let Some((providers, special)) = providers {
            let key = if wave > 5 {
                "minecraft:raid/vindicator_post_wave_5"
            } else {
                "minecraft:raid/vindicator"
            };
            crate::enchantment::apply_for_entity(providers, key, &mut axe, special, me);
        } else {
            let level = if wave > 5 { 2 } else { 1 };
            super::raider::add_enchantment(&mut axe, "minecraft:sharpness", level);
        }
    }
    mob.equipment.set(EquipmentSlot::MainHand, axe);
}

/// 读盘时的 `Johnny` 是布尔；名字叫 "Johnny" 时官方 `setCustomName` 也会置位。
///
/// On load, `Johnny` is a boolean; `setCustomName("Johnny")` also sets it.
pub(super) fn load_johnny(tag: &Tag) -> bool {
    crate::archive::tag::bool_or(tag, "Johnny", false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_follow_vanilla() {
        let table = attributes();
        assert_eq!(table.value(attribute::MAX_HEALTH), 24.0);
        assert_eq!(table.value(attribute::MOVEMENT_SPEED) as f32, 0.35);
        assert_eq!(table.value(attribute::FOLLOW_RANGE), 12.0);
        assert_eq!(table.value(attribute::ATTACK_DAMAGE), 5.0);
    }

    #[test]
    fn goal_order_matches_vanilla() {
        let mut navigation = Navigation::new(12.0);
        let selector = goals(&mut navigation);
        let names: Vec<&str> = selector
            .goals
            .iter()
            .map(|wrapped| wrapped.goal.name())
            .collect();
        assert_eq!(names[0], "LongDistancePatrolGoal");
        assert_eq!(names[6], "AvoidEntityGoal");
        assert_eq!(names[7], "VindicatorBreakDoorGoal");
        assert_eq!(names[9], "HoldGroundAttackGoal");
        assert_eq!(names[10], "MeleeAttackGoal");
    }

    /// 三个 `NearestAttackableTargetGoal` 的 `mustSee` 照字节码：玩家、村民、铁傀儡全真。
    ///
    /// The three `NearestAttackableTargetGoal` `mustSee` values match the bytecode:
    /// player, villager and golem are all true.
    #[test]
    fn target_must_see_matches_vanilla() {
        let entries: Vec<_> = targets()
            .goals
            .iter()
            .filter_map(|wrapped| match &wrapped.goal {
                Goal::NearestAttackableTarget { kind, must_see, .. } => {
                    Some((wrapped.priority, *kind, *must_see))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            entries,
            vec![
                (2, TargetType::Player, true),
                (3, TargetType::Villager, true),
                (3, TargetType::IronGolem, true),
            ]
        );
    }

    /// `applyRaidBuffs`：命中给新铁斧套锋利（`wave > 5` 用 II），没命中主手仍是
    /// 一把新铁斧。
    #[test]
    fn raid_buffs_enchant_the_axe() {
        let mut entity = Entity::by_mob_type(super::super::MobType::Vindicator, Vec3::default());
        entity.with_mob(|me, mob| {
            // 命中率 1：wave 2 → 锋利 I。
            super::apply_raid_buffs(me, mob, 1.0, 2, None);
            let axe = mob.equipment.get(EquipmentSlot::MainHand);
            assert_eq!(axe.item, items::IRON_AXE);
            assert_eq!(
                crate::entity::arrow::enchantment_level(axe, "minecraft:sharpness"),
                1
            );
            // 命中率 1：wave 7 → 锋利 II。
            super::apply_raid_buffs(me, mob, 1.0, 7, None);
            let axe = mob.equipment.get(EquipmentSlot::MainHand);
            assert_eq!(
                crate::entity::arrow::enchantment_level(axe, "minecraft:sharpness"),
                2
            );
            // 命中率 0：主手换成无附魔的新铁斧。
            super::apply_raid_buffs(me, mob, 0.0, 7, None);
            let axe = mob.equipment.get(EquipmentSlot::MainHand);
            assert_eq!(
                crate::entity::arrow::enchantment_level(axe, "minecraft:sharpness"),
                0
            );
        });
    }

    /// 卫道士继承 `PatrollingMonster.canBeLeader() == true`：非巡逻 / 事件 / 结构生成有
    /// 6% 概率当巡逻队长并戴上灾厄旗帜（掉落率 2.0）；结构生成不抽队长。
    ///
    /// Vindicators inherit `PatrollingMonster.canBeLeader() == true`: non-patrol,
    /// non-event, non-structure spawns roll the 6% patrol-leader chance and wear
    /// an ominous banner (drop chance 2.0); structure spawns skip the roll.
    #[test]
    fn vindicator_can_spawn_as_patrol_leader() {
        let mut leaders = 0;
        let random = crate::random::LegacyRandom::new(12345);
        for _ in 0..500 {
            let mut entity =
                Entity::by_mob_type(super::super::MobType::Vindicator, Vec3::default());
            finalize_spawn(
                &mut entity,
                &random,
                super::super::spawn::SpawnReason::Natural,
            );
            entity.with_mob(|_, mob| {
                if mob.raider.patrol_leader {
                    leaders += 1;
                    assert!(super::super::raider::is_captain(mob));
                    assert_eq!(mob.equipment.drop_chance(EquipmentSlot::Head), 2.0);
                }
            });
        }
        assert!(
            leaders > 0 && leaders < 100,
            "6% 附近应有队长：{leaders}/500"
        );

        // 结构生成不抽巡逻队长。 / Structure spawns never roll patrol leader.
        let random = crate::random::LegacyRandom::new(12345);
        for _ in 0..200 {
            let mut entity =
                Entity::by_mob_type(super::super::MobType::Vindicator, Vec3::default());
            finalize_spawn(
                &mut entity,
                &random,
                super::super::spawn::SpawnReason::Structure,
            );
            entity.with_mob(|_, mob| {
                assert!(!mob.raider.patrol_leader);
            });
        }
    }
}
