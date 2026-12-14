//! 行商羊驼 `TraderLlama`：继承羊驼，随刷新器拴在流浪商人身上，
//! `despawnDelay` 到时和商人一起消失。
//!
//! Trader llama: a llama spawned leashed to a wandering trader, despawning
//! together with it when `despawnDelay` runs out.

use super::{
    Mob, MobType,
    goals::{Goal, GoalSelector, TargetType, WrappedGoal},
    leash,
    navigation::Navigation,
};
use crate::entity::{Entity, ctx::EntityCtx};

/// 新建行商羊驼时的 `DespawnDelay` 缺省值（官方 `DEFAULT_DESPAWN_DELAY`）。
///
/// The default `DespawnDelay` for a freshly created trader llama.
pub const DEFAULT_DESPAWN_DELAY: i32 = 47999;

/// `TraderLlama` 的专属状态。
///
/// The trader llama's own state.
#[derive(Debug, Clone, PartialEq)]
pub struct TraderLlama {
    /// `despawnDelay`：被拴在商人身上时跟随商人的倒计时，没有牵引者时自己递减。
    /// `despawnDelay`: follows the trader's countdown while leashed, otherwise ticks down.
    pub despawn_delay: i32,
}

impl Default for TraderLlama {
    fn default() -> Self {
        Self {
            despawn_delay: DEFAULT_DESPAWN_DELAY,
        }
    }
}

/// `TraderLlama.registerGoals`：先跑 `Llama.registerGoals()` 的公共表，
/// 再补一条官方 `PanicGoal(this, 2.0)`（priority 1）。
///
/// `TraderLlama.registerGoals` starts from the llama table, then adds the
/// official `PanicGoal(this, 2.0)` at priority 1.
pub(in crate::entity::mob) fn goals(navigation: &mut Navigation) -> GoalSelector {
    let mut selector = super::equine::goals(MobType::Llama, navigation);
    selector.goals.push(WrappedGoal {
        priority: 1,
        running: false,
        goal: Goal::Panic {
            speed: 2.0,
            target: mc_bamboo_core::Vec3::default(),
        },
    });
    selector
}

/// `TraderLlama.registerGoals` 的 `targetSelector`：羊驼表之后追加保护商人的目标、
/// 打僵尸和灾厄村民的两条 `NearestAttackableTargetGoal`。
///
/// `TraderLlama.registerGoals`'s target selector: the llama table plus the
/// defend-wandering-trader goal and the zombie / illager `NearestAttackableTargetGoal`s.
pub(in crate::entity::mob) fn targets() -> GoalSelector {
    let mut selector = super::equine::targets(MobType::Llama);
    selector.goals.push(WrappedGoal {
        priority: 1,
        running: false,
        goal: Goal::TraderLlamaDefendWanderingTrader {
            owner_last_hurt_by: None,
            timestamp: 0,
        },
    });
    selector.goals.push(WrappedGoal {
        priority: 2,
        running: false,
        goal: Goal::nearest_target(TargetType::Zombie),
    });
    selector.goals.push(WrappedGoal {
        priority: 2,
        running: false,
        goal: Goal::nearest_target(TargetType::Illager),
    });
    selector
}

/// `Entity.countPlayerPassengers` 统计整棵乘客树，包括骑在另一名乘客上的玩家。
/// Count players throughout the passenger tree, including riders of other passengers.
fn count_player_passengers(passengers: &[crate::entity::EntityUid], ctx: &dyn EntityCtx) -> usize {
    use crate::entity::FIRST_ENTITY_ID;
    if passengers.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut pending = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut visit = |riders: &[i32], pending: &mut Vec<i32>| {
        for &uid in riders {
            if uid < FIRST_ENTITY_ID {
                count += 1;
            } else if seen.insert(uid) {
                pending.push(uid);
            }
        }
    };
    visit(passengers, &mut pending);
    while let Some(uid) = pending.pop() {
        ctx.with_other(uid, &mut |row| visit(&row.passengers, &mut pending));
    }
    count
}

/// `TraderLlama.canDespawn()`：驯服了、拴在流浪商人之外的东西上、正好有一名玩家乘客
/// （`hasExactlyOnePlayerPassenger`，连间接乘客一起数）、锁龄、要求持久，任一成立都不消失。
///
/// `TraderLlama.canDespawn()`: no despawn when tamed, leashed to something other than a
/// wandering trader, carrying exactly one player among all indirect passengers
/// (`hasExactlyOnePlayerPassenger`), age-locked or persistence-required.
fn can_despawn(mob: &Mob, leashed_elsewhere: bool, player_passengers: usize) -> bool {
    let tamed = mob.equine.as_ref().is_some_and(|state| state.tame);
    !tamed
        && !leashed_elsewhere
        && player_passengers != 1
        && !mob.age_locked
        && !mob.persistence_required
}

/// `TraderLlama.maybeDespawn()`：`aiStep()` 末尾每刻跑一次。
/// 被拴在流浪商人身上时按官方 `holder.getDespawnDelay() - 1` 取牵引者的倒计时；
/// 没有牵引者时自己递减。`getLeashHolder()` 的公开行里带着商人的 `despawnDelay`。
///
/// `TraderLlama.maybeDespawn()`, run once per tick at the end of `aiStep()`.
/// While leashed to a wandering trader it follows the holder's
/// `getDespawnDelay() - 1`; an unbound llama ticks down its own counter.
pub fn maybe_despawn(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let holder = leash::leash_holder(mob);
    let mut holder_delay = None;
    if let Some(uid) = holder {
        ctx.with_other(uid, &mut |public| {
            if let crate::entity::KindPublic::Mob(trader) = &public.kind
                && trader.mob_type == MobType::WanderingTrader
            {
                holder_delay = Some(trader.trader_despawn_delay);
            }
        });
    }
    // 基础刻先断绳，余下的非商人牵引者会暂停倒计时。
    // After base tick breaks distant leads, a remaining non-trader lead pauses the timer.
    let leashed_elsewhere = holder.is_some() && holder_delay.is_none();
    if !can_despawn(
        mob,
        leashed_elsewhere,
        count_player_passengers(&me.passengers, ctx),
    ) {
        return;
    }
    if tick_despawn_delay(mob, holder_delay) {
        leash::remove_leash(mob);
        me.discard();
    }
}

/// 官方 `maybeDespawn()` 的赋值那一半：`holder.getDespawnDelay() - 1` 或
/// `despawnDelay - 1`；返回是否已经到 `<= 0`（调用方解绳并 `discard()`）。
///
/// The assignment half of official `maybeDespawn()`: either the holder's
/// `getDespawnDelay() - 1` or its own `despawnDelay - 1`.
fn tick_despawn_delay(mob: &mut Mob, holder_delay: Option<i32>) -> bool {
    mob.trader_llama.despawn_delay = match holder_delay {
        Some(delay) => delay.wrapping_sub(1),
        None => mob.trader_llama.despawn_delay.wrapping_sub(1),
    };
    mob.trader_llama.despawn_delay <= 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn llama() -> Mob {
        Mob::new(MobType::TraderLlama)
    }

    #[test]
    fn default_delay_matches_vanilla() {
        assert_eq!(TraderLlama::default().despawn_delay, 47999);
    }

    #[test]
    fn unleased_delay_counts_down_to_zero() {
        let mut mob = llama();
        mob.trader_llama.despawn_delay = 2;
        assert!(!tick_despawn_delay(&mut mob, None));
        assert_eq!(mob.trader_llama.despawn_delay, 1);
        assert!(tick_despawn_delay(&mut mob, None));
        assert_eq!(mob.trader_llama.despawn_delay, 0);
    }

    #[test]
    fn leashed_delay_follows_the_trader() {
        let mut mob = llama();
        mob.trader_llama.despawn_delay = 47999;
        // 官方 `holder.getDespawnDelay() - 1`：商人剩 123 刻，羊驼就是 122。
        assert!(!tick_despawn_delay(&mut mob, Some(123)));
        assert_eq!(mob.trader_llama.despawn_delay, 122);
        // 商人的倒计时到 0 时羊驼也一起消失。
        assert!(tick_despawn_delay(&mut mob, Some(1)));
        assert_eq!(mob.trader_llama.despawn_delay, 0);
    }

    #[test]
    fn only_a_single_player_anywhere_in_the_riding_tree_stops_the_clock() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut me = Entity::by_mob_type(MobType::TraderLlama, Default::default());
        let rider = world.spawn_entity(Entity::cow(Default::default()));
        me.passengers.push(rider);
        let mut mob = llama();
        mob.trader_llama.despawn_delay = 5;
        for (n, expected) in [(0, 4), (1, 4), (2, 3)] {
            world.with_entity_mut(rider, &mut |e| {
                e.passengers.clear();
                e.passengers.extend(1..=n);
            });
            let ctx = PreciseCtx::new(&mut world, me.id);
            maybe_despawn(&mut me, &mut mob, &ctx);
            assert_eq!(mob.trader_llama.despawn_delay, expected);
        }
        assert!(!tick_despawn_delay(&mut mob, Some(i32::MIN)));
        assert_eq!(mob.trader_llama.despawn_delay, i32::MAX);
    }

    #[test]
    fn persistence_required_blocks_despawn() {
        let mut mob = llama();
        mob.persistence_required = true;
        assert!(!can_despawn(&mob, false, 0));
    }

    /// `canDespawn` 的另外三条：驯服、拴在商人之外、正好一名玩家乘客都挡住消失；
    /// 两名玩家或只有生物乘客不挡。
    ///
    /// The other three `canDespawn` checks: tamed, leashed elsewhere and exactly one
    /// player passenger block despawning; two players or only mob passengers do not.
    #[test]
    fn tame_foreign_leash_and_one_rider_block_despawn() {
        let mob = llama();
        assert!(can_despawn(&mob, false, 0));
        assert!(!can_despawn(&mob, true, 0));
        assert!(!can_despawn(&mob, false, 1));
        assert!(can_despawn(&mob, false, 2));
        let mut tamed = llama();
        tamed.equine.as_mut().expect("llamas are equines").tame = true;
        assert!(!can_despawn(&tamed, false, 0));
    }

    /// `countPlayerPassengers` 数间接乘客里的玩家：骑在生物乘客身上的玩家也算。
    ///
    /// `countPlayerPassengers` counts players among indirect passengers, including a player
    /// riding a mob passenger.
    #[test]
    fn indirect_player_passengers_count() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut rider = Entity::by_mob_type(MobType::Zombie, mc_bamboo_core::Vec3::default());
        rider.passengers = vec![3].into();
        let rider = world.spawn_entity(rider);
        let bare = world.spawn_entity(Entity::by_mob_type(
            MobType::Zombie,
            mc_bamboo_core::Vec3::default(),
        ));
        let ctx = PreciseCtx::new(&mut world, 900);
        assert_eq!(count_player_passengers(&[rider], &ctx), 1);
        assert_eq!(count_player_passengers(&[bare], &ctx), 0);
        assert_eq!(count_player_passengers(&[2, rider], &ctx), 2);
    }
}
