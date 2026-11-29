//! 伤害一族的统计：受伤玩家的 `DAMAGE_RESISTED`、`DAMAGE_ABSORBED`、`DAMAGE_TAKEN`。
//!
//! The damage family of statistics for the hurt player: `DAMAGE_RESISTED`,
//! `DAMAGE_ABSORBED` and `DAMAGE_TAKEN`.

use mc_bamboo_blocks::entity::mob::damage::HurtOutcome;
use mc_bamboo_data::registries::custom_stat;

use crate::item_use_stats::ItemUseStats;

/// 官方几处共用的上界 `3.4028235E37F`：伤害比它小才记统计。
///
/// The `3.4028235E37F` bound official shares: the stat is awarded only below it.
const STAT_LIMIT: f32 = 3.402_823_5e37;

/// 官方 `Math.round(value * 10.0F)`：`floor(x + 0.5)`，超出 `int` 范围时饱和。
///
/// Official `Math.round(value * 10.0F)`: `floor(x + 0.5)`, saturating outside `int`.
pub(crate) fn tenths(value: f32) -> i32 {
    (f64::from(value * 10.0) + 0.5).floor() as i32
}

/// 官方 `getDamageAfterMagicAbsorb` 和 `Player.actuallyHurt` 给受伤玩家记的三项，
/// 顺序照原样：抗性挡掉的、吸收血量挡掉的、真正扣掉的（为 0 时不记）。
///
/// The three stats official `getDamageAfterMagicAbsorb` and `Player.actuallyHurt` award
/// the hurt player, in their order: what resistance removed, what absorption soaked up,
/// and what was actually taken (nothing when it is 0).
pub(crate) fn award_taken(stats: &mut ItemUseStats, outcome: &HurtOutcome) {
    if outcome.resisted > 0.0 && outcome.resisted < STAT_LIMIT {
        stats.award_custom(custom_stat::DAMAGE_RESISTED, tenths(outcome.resisted));
    }
    if outcome.absorbed > 0.0 && outcome.absorbed < STAT_LIMIT {
        stats.award_custom(custom_stat::DAMAGE_ABSORBED, tenths(outcome.absorbed));
    }
    if outcome.damage != 0.0 && outcome.damage < STAT_LIMIT {
        stats.award_custom(custom_stat::DAMAGE_TAKEN, tenths(outcome.damage));
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::mob::{
        DamageKind,
        damage::{ArmorValues, hurt},
    };

    use super::*;

    fn outcome(amount: f32, absorption: f32, resistance: Option<i32>) -> HurtOutcome {
        let armor = ArmorValues {
            resistance,
            ..ArmorValues::default()
        };
        hurt(
            amount,
            DamageKind::MobAttack,
            2,
            false,
            20.0,
            absorption,
            0.0,
            0,
            0.0,
            0,
            0,
            armor,
            0.0,
        )
        .expect("the hit lands")
    }

    #[test]
    fn java_round_is_half_up() {
        assert_eq!(tenths(0.25), 3);
        assert_eq!(tenths(1.0), 10);
        assert_eq!(tenths(-0.25), -2);
        assert_eq!(tenths(f32::MAX), i32::MAX);
    }

    /// 5 点伤害、抗性 I（×20/25 = 4）、吸收 1.5：抗性挡 1，吸收挡 1.5，扣 2.5。
    ///
    /// 5 damage, Resistance I (×20/25 = 4), 1.5 absorption: resistance removes 1,
    /// absorption soaks 1.5 and 2.5 is taken.
    #[test]
    fn resisted_absorbed_and_taken_are_awarded_in_tenths() {
        let mut stats = ItemUseStats::default();
        award_taken(&mut stats, &outcome(5.0, 1.5, Some(0)));
        assert_eq!(stats.custom(custom_stat::DAMAGE_RESISTED), 10);
        assert_eq!(stats.custom(custom_stat::DAMAGE_ABSORBED), 15);
        assert_eq!(stats.custom(custom_stat::DAMAGE_TAKEN), 25);
    }

    /// 吸收血量全挡住时 `dmg == 0`，官方不进 `DAMAGE_TAKEN` 那一支。
    ///
    /// When absorption takes it all, `dmg == 0` and official skips `DAMAGE_TAKEN`.
    #[test]
    fn a_fully_absorbed_hit_takes_nothing() {
        let mut stats = ItemUseStats::default();
        award_taken(&mut stats, &outcome(2.0, 4.0, None));
        assert_eq!(stats.custom(custom_stat::DAMAGE_ABSORBED), 20);
        assert_eq!(
            stats
                .counter
                .entries()
                .filter(|(stat, _)| stat.id == custom_stat::DAMAGE_TAKEN)
                .count(),
            0
        );
    }
}
