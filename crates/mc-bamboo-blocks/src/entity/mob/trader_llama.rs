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
fn exactly_one_player(me: &Entity, ctx: &dyn EntityCtx) -> bool {
    use crate::entity::FIRST_ENTITY_ID;
    if me.passengers.is_empty() {
        return false;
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
    visit(&me.passengers, &mut pending);
    while let Some(uid) = pending.pop() {
        ctx.with_other(uid, &mut |row| visit(&row.passengers, &mut pending));
    }
    count == 1
}

fn can_despawn(mob: &Mob, one_player: bool) -> bool {
    !mob.persistence_required
        && !mob.age_locked
        && !one_player
        && !mob.equine.as_ref().is_some_and(|state| state.tame)
}

/// `TraderLlama.maybeDespawn()`：`aiStep()` 末尾每刻跑一次。
/// 被拴在流浪商人身上时按官方 `holder.getDespawnDelay() - 1` 取牵引者的倒计时；
/// 没有牵引者时自己递减。`getLeashHolder()` 的公开行里带着商人的 `despawnDelay`。
///
/// `TraderLlama.maybeDespawn()`, run once per tick at the end of `aiStep()`.
/// While leashed to a wandering trader it follows the holder's
/// `getDespawnDelay() - 1`; an unbound llama ticks down its own counter.
pub fn maybe_despawn(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    if !can_despawn(mob, exactly_one_player(me, ctx)) {
        return;
    }
    let holder_delay = if let Some(uid) = leash::leash_holder(mob) {
        let mut delay = None;
        ctx.with_other(uid, &mut |public| {
            if let crate::entity::KindPublic::Mob(holder) = &public.kind
                && holder.mob_type == MobType::WanderingTrader
            {
                delay = Some(holder.trader_despawn_delay);
            }
        });
        // baseTick 已经解开断绳；这里仍拴着但牵引者不是商人时暂停倒计时。
        // baseTick already broke distant leads. A remaining non-trader lead pauses the timer.
        let Some(delay) = delay else { return };
        Some(delay)
    } else {
        None
    };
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
        assert!(!can_despawn(&mob, false));
    }
}
