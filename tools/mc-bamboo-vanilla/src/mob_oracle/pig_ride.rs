//! 猪和炽足兽的骑乘对拍：右键骑上去、胡萝卜钓竿 / 诡异菌钓竿加速（耐久、同步时长、
//! 逐刻速度和朝向）、下车落点。两种生物的行格式相同，炽足兽的加速多一个发抖开关。
//!
//! Pig and strider riding comparison: right-click mounting, carrot / warped fungus on a
//! stick boosts (durability, synced duration, per-tick speed and rotation) and the
//! dismount spot. Both share the line format; strider boosts add a shivering switch.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MountCase {
    setup: i32,
    item: i32,
    sneak: bool,
    seed: i64,
    swing: String,
    count: i32,
    vehicle: bool,
    controller: bool,
    saddle: i32,
    pig_seed: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UseCase {
    boosted: bool,
    item: i32,
    damage: i32,
    count: i32,
    boost_time: i32,
    item_used: i32,
    seed: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BoostCase {
    damage: i32,
    #[serde(default)]
    shivering: bool,
    seed: i64,
    uses: Vec<UseCase>,
    ticks: Vec<[i32; 6]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DismountCase {
    layout: i32,
    yaw: i32,
    spot: [i64; 3],
}

impl Report {
    pub(super) fn replay_pig_mount(&mut self, case: &MountCase) {
        self.replay_mount(case, false);
    }

    pub(super) fn replay_strider_mount(&mut self, case: &MountCase) {
        self.replay_mount(case, true);
    }

    fn replay_mount(&mut self, case: &MountCase, strider: bool) {
        self.cases += 1;
        let replay = if strider {
            mc_bamboo_game::pig_riding::replay_strider_mount
        } else {
            mc_bamboo_game::pig_riding::replay_pig_mount
        };
        let ours = replay(case.setup, case.item, case.sneak, case.seed);
        let name = if strider { "strider" } else { "pig" };
        let theirs = mc_bamboo_game::pig_riding::ReplayPigMount {
            swing: case.swing.clone(),
            count: case.count,
            vehicle: case.vehicle,
            controller: case.controller,
            saddle: case.saddle,
            seed: case.pig_seed,
        };
        if ours != theirs {
            self.mismatch(format!(
                "{name} mount setup {} item {} sneak {}: official {theirs:?}, bamboo {ours:?}",
                case.setup, case.item, case.sneak
            ));
        }
    }

    pub(super) fn replay_pig_boost(&mut self, case: &BoostCase) {
        self.replay_boost(case, false);
    }

    pub(super) fn replay_strider_boost(&mut self, case: &BoostCase) {
        self.replay_boost(case, true);
    }

    fn replay_boost(&mut self, case: &BoostCase, strider: bool) {
        self.cases += 1;
        let (uses, ticks) = if strider {
            mc_bamboo_game::pig_riding::replay_strider_boost(case.damage, case.shivering, case.seed)
        } else {
            mc_bamboo_game::pig_riding::replay_pig_boost(case.damage, case.seed)
        };
        let name = if strider {
            format!("strider boost shivering {}", case.shivering)
        } else {
            "pig boost".to_owned()
        };
        let theirs: Vec<_> = case
            .uses
            .iter()
            .map(|u| mc_bamboo_game::pig_riding::ReplayPigUse {
                boosted: u.boosted,
                item: u.item,
                damage: u.damage,
                count: u.count,
                boost_time: u.boost_time,
                item_used: u.item_used,
                seed: u.seed,
            })
            .collect();
        if uses != theirs {
            self.mismatch(format!(
                "{name} damage {}: official uses {theirs:?}, bamboo {uses:?}",
                case.damage
            ));
        }
        if ticks.len() != case.ticks.len() {
            self.mismatch(format!(
                "{name} damage {}: official ran {} ticks, bamboo {}",
                case.damage,
                case.ticks.len(),
                ticks.len()
            ));
            return;
        }
        for (tick, (ours, theirs)) in ticks.iter().zip(&case.ticks).enumerate() {
            if ours != theirs {
                self.mismatch(format!(
                    "{name} damage {} tick {tick}: official {theirs:?}, bamboo {ours:?}",
                    case.damage
                ));
                break;
            }
        }
    }

    pub(super) fn replay_pig_dismount(&mut self, case: &DismountCase) {
        self.replay_dismount(case, false);
    }

    pub(super) fn replay_strider_dismount(&mut self, case: &DismountCase) {
        self.replay_dismount(case, true);
    }

    fn replay_dismount(&mut self, case: &DismountCase, strider: bool) {
        self.cases += 1;
        let replay = if strider {
            mc_bamboo_game::pig_riding::replay_strider_dismount
        } else {
            mc_bamboo_game::pig_riding::replay_pig_dismount
        };
        let ours = replay(case.layout, f32::from_bits(case.yaw as u32));
        let name = if strider { "strider" } else { "pig" };
        if ours != Some(case.spot) {
            self.mismatch(format!(
                "{name} dismount layout {} yaw {}: official {:?}, bamboo {ours:?}",
                case.layout,
                f32::from_bits(case.yaw as u32),
                case.spot
            ));
        }
    }
}
