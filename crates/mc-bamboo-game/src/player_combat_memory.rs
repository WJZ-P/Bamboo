//! 玩家的战斗记忆：官方 `LivingEntity` 的 `lastHurtByMob`、`lastHurtMob` 和
//! `getLastDamageSource(100)`。被驯服的狼靠它们保护主人（`OwnerHurtByTargetGoal`、
//! `OwnerHurtTargetGoal`、`SitWhenOrderedToGoal`）。时间戳用玩家自己的 tick 数，
//! 不是岛时钟，拆岛 / 并岛不用平移。
//!
//! A player's combat memory: vanilla `lastHurtByMob`, `lastHurtMob` and
//! `getLastDamageSource(100)`, read by tamed wolves guarding their owner.
//! Timestamps are the player's own tick count, so islands need no rebasing.

use mc_bamboo_blocks::entity::{EntityUid, ctx::PlayerCombat, mob::DamageSource};

/// `LivingEntity.baseTick`：`lastHurtByMob` 超过 100 刻就清掉。
///
/// `LivingEntity.baseTick` forgets `lastHurtByMob` after 100 ticks.
const HURT_BY_MEMORY: i32 = 100;

/// `OwnerHurtByTargetGoal` 读的 `getLastDamageSource(100)`。
const DAMAGE_MEMORY: i32 = 100;

/// 一名玩家的战斗记忆。
///
/// One player's combat memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CombatMemory {
    last_hurt_by_mob: Option<EntityUid>,
    last_hurt_by_mob_timestamp: i32,
    last_hurt_mob: Option<EntityUid>,
    last_hurt_mob_timestamp: i32,
    /// 上一次受伤的 tick 数和那次伤害能不能让狼还手。
    ///
    /// The tick of the last damage and whether wolves may retaliate for it.
    last_damage: Option<(i32, bool)>,
}

impl CombatMemory {
    /// `LivingEntity.hurtServer` 受伤成立之后：`resolveMobResponsibleForDamage`
    /// （有生物造成者、不在 `#no_anger` 里）和 `lastDamageSource`。
    ///
    /// After `LivingEntity.hurtServer` accepts the damage.
    pub(crate) fn record_hurt(&mut self, source: &DamageSource, now: i32) {
        let tagged = |tag: &str| {
            source
                .kind
                .registry_id()
                .is_some_and(|id| damage_type_tagged(tag, id))
        };
        // `resolveMobResponsibleForDamage` 只认 `LivingEntity`：砸人的下落方块不算。
        // `resolveMobResponsibleForDamage` only takes a `LivingEntity`, not a falling block.
        if let Some(attacker) = source.living_attacker()
            && !tagged("minecraft:no_anger")
        {
            self.last_hurt_by_mob = Some(attacker);
            self.last_hurt_by_mob_timestamp = now;
        }
        self.last_damage = Some((now, !tagged("minecraft:no_wolf_retaliation")));
    }

    /// `Player.attack` 打中之后的 `setLastHurtMob(target)`。
    ///
    /// `setLastHurtMob(target)` after `Player.attack` lands.
    pub(crate) fn record_attack(&mut self, target: EntityUid, now: i32) {
        self.set_last_hurt_mob(Some(target), now);
    }

    /// 箭的命中先于受伤判定，命中非生物时也更新攻击时间。
    /// Arrow hits precede damage acceptance and update the timestamp even for nonliving targets.
    pub(crate) fn set_last_hurt_mob(&mut self, target: Option<EntityUid>, now: i32) {
        self.last_hurt_mob = target;
        self.last_hurt_mob_timestamp = now;
    }

    /// 上次攻击的活物是否已经死亡。另一个岛上的活物仍可回来。
    /// Is the last victim known dead? A live entity on another island can return.
    pub(crate) fn victim_died(&self, region: &crate::region::Region) -> bool {
        use mc_bamboo_blocks::entity::KindPublic;
        let Some(victim) = self.last_hurt_mob else {
            return false;
        };
        if let Some(target) = region.players.get(&crate::inbound::PlayerId(victim)) {
            return target.health.is_dead_or_dying();
        }
        region.entities.public_at(victim).is_some_and(|target| {
            target.removed || !matches!(&target.kind, KindPublic::Mob(mob) if mob.is_alive())
        })
    }

    /// baseTick 清空死亡受害者引用，保留上次攻击的时间戳。
    /// Base tick clears a dead victim reference while preserving the last attack timestamp.
    pub(crate) fn forget_victim(&mut self) {
        self.last_hurt_mob = None;
    }

    /// 实体逻辑读到的那一份，按玩家现在的 tick 数过期。
    ///
    /// The view seen by entity logic, expired against the player's tick count.
    pub(crate) fn view(&self, now: i32) -> PlayerCombat {
        let hurt_by_fresh = now.wrapping_sub(self.last_hurt_by_mob_timestamp) <= HURT_BY_MEMORY;
        PlayerCombat {
            known_movement: Default::default(),
            in_water: false,
            in_powder_snow: false,
            vehicle: None,
            tick_count: now,
            last_hurt_by_mob: self.last_hurt_by_mob.filter(|_| hurt_by_fresh),
            last_hurt_by_mob_timestamp: self.last_hurt_by_mob_timestamp,
            last_hurt_mob: self.last_hurt_mob,
            last_hurt_mob_timestamp: self.last_hurt_mob_timestamp,
            retaliation_damage: self.last_damage.is_some_and(|(at, retaliable)| {
                retaliable && now.wrapping_sub(at) <= DAMAGE_MEMORY
            }),
        }
    }
}

fn damage_type_tagged(tag: &str, id: i32) -> bool {
    mc_bamboo_data::in_tag("minecraft:damage_type", tag, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::entity::mob::DamageKind;

    #[test]
    fn hurt_by_memory_expires_after_a_hundred_ticks() {
        let mut memory = CombatMemory::default();
        let mut source = DamageSource::environment(DamageKind::MobAttack);
        source.attacker = Some(9);
        memory.record_hurt(&source, 10);
        assert_eq!(memory.view(110).last_hurt_by_mob, Some(9));
        assert!(memory.view(110).retaliation_damage);
        assert_eq!(memory.view(111).last_hurt_by_mob, None);
        assert!(!memory.view(111).retaliation_damage);
    }

    #[test]
    fn base_tick_forgets_a_dead_victim_without_changing_the_attack_time() {
        use crate::{inbound::PlayerId, player::Player, region::Region};
        let mut region = Region::new(2, 20, false);
        let attacker = PlayerId(10);
        let victim = PlayerId(11);
        for id in [attacker, victim] {
            region.insert_player(Player::new(
                id,
                uuid::Uuid::from_u128(id.0 as u128),
                id.0.to_string(),
                mc_bamboo_protocol::packet::play::GameMode::Survival,
                Default::default(),
                mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5),
            ));
        }
        region
            .players
            .get_mut(&attacker)
            .unwrap()
            .combat_memory
            .record_attack(victim.0, 7);
        for (health, expected) in [(20.0, Some(victim.0)), (0.0, None)] {
            region.players.get_mut(&victim).unwrap().health.health = health;
            crate::player_environment::tick_environment_players(&mut region, &[attacker]);
            let memory = &region.players[&attacker].combat_memory;
            assert_eq!(memory.last_hurt_mob, expected);
            assert_eq!(memory.last_hurt_mob_timestamp, 7);
        }
    }

    #[test]
    fn attacks_keep_their_own_timestamp() {
        let mut memory = CombatMemory::default();
        memory.record_attack(4, 7);
        let view = memory.view(500);
        assert_eq!(view.last_hurt_mob, Some(4));
        assert_eq!(view.last_hurt_mob_timestamp, 7);
    }
}
