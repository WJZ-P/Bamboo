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
    /// `despawnDelay`：被拴在商人身上时跟随商人的倒计时，否则自己递减。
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

/// `Entity.countPlayerPassengers()`：沿 `getIndirectPassengersStream` 数玩家。
///
/// `Entity.countPlayerPassengers()`: count players along `getIndirectPassengersStream`.
fn count_player_passengers(passengers: &[crate::entity::EntityUid], ctx: &dyn EntityCtx) -> usize {
    let mut count = 0;
    for &uid in passengers {
        if uid < crate::entity::FIRST_ENTITY_ID {
            count += 1;
        } else if let Some(other) = ctx.other(uid) {
            count += count_player_passengers(&other.passengers, ctx);
        }
    }
    count
}

/// 牵引者是不是流浪商人（`getLeashHolder() instanceof WanderingTrader`）。
///
/// Whether the leash holder is a wandering trader.
fn holder_is_trader(holder: crate::entity::EntityUid, ctx: &dyn EntityCtx) -> bool {
    ctx.other(holder).is_some_and(|public| {
        matches!(&public.kind, crate::entity::KindPublic::Mob(mob) if mob.mob_type == MobType::WanderingTrader)
    })
}

/// `TraderLlama.maybeDespawn()`：`aiStep()` 末尾每刻跑一次。
/// 被拴在流浪商人身上时按官方 `holder.getDespawnDelay() - 1` 取牵引者的倒计时；
/// 否则自己递减。`getLeashHolder()` 的公开行里带着商人的 `despawnDelay`。
///
/// `TraderLlama.maybeDespawn()`, run once per tick at the end of `aiStep()`.
/// While leashed to a wandering trader it follows the holder's
/// `getDespawnDelay() - 1`; otherwise it ticks down its own counter.
pub fn maybe_despawn(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    let leashed_elsewhere =
        leash::leash_holder(mob).is_some_and(|holder| !holder_is_trader(holder, ctx));
    let players = if me.passengers.is_empty() {
        0
    } else {
        count_player_passengers(&me.passengers, ctx)
    };
    if !can_despawn(mob, leashed_elsewhere, players) {
        return;
    }
    let holder_delay = leash::leash_holder(mob).and_then(|uid| {
        let mut delay = None;
        ctx.with_other(uid, &mut |public| {
            if let crate::entity::KindPublic::Mob(holder) = &public.kind
                && holder.mob_type == MobType::WanderingTrader
            {
                delay = Some(holder.trader_despawn_delay);
            }
        });
        delay
    });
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
        Some(delay) => delay - 1,
        None => mob.trader_llama.despawn_delay - 1,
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
