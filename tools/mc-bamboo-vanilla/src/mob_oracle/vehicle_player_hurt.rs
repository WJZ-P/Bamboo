//! 玩家攻击运输船、运输矿车、TNT 矿车的对拍：都走 `VehicleEntity.hurtServer`，和爆炸、
//! 投射物、矛共用一条路。官方侧场景见 `MobOracle.playVehiclePlayerHurt`；两侧都不滤事件。
//!
//! Oracle replays for a player hitting chest boats, chest minecarts and TNT minecarts, all
//! through `VehicleEntity.hurtServer`. The reference scene is `MobOracle.playVehiclePlayerHurt`;
//! neither side filters events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehiclePlayerHurtCase {
    name: String,
    target_alive: bool,
    damage_bits: i32,
    fuse: i32,
    /// 按生成顺序的 `[物品, 数量]`。 / `[item, count]` in spawn order.
    drops: Vec<[i32; 2]>,
    sounds: Vec<i32>,
    entity_events: Vec<i32>,
    /// `事件:有无来源`。 / `event:has-source`.
    events: Vec<String>,
}

impl Report {
    /// 玩家攻击容器载具和 TNT 矿车。
    ///
    /// Replay a player hitting container vehicles and TNT minecarts.
    pub(super) fn replay_vehicle_player_hurt(&mut self, case: &VehiclePlayerHurtCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_vehicle_player_hurt(name);
        let events: Vec<String> = sample
            .events
            .iter()
            .map(|(event, source)| format!("minecraft:{}:{}", event.name(), u8::from(*source)))
            .collect();
        let checks: [(&str, String, String); 7] = [
            (
                "targetAlive",
                case.target_alive.to_string(),
                sample.target_alive.to_string(),
            ),
            (
                "damage",
                f32::from_bits(case.damage_bits as u32).to_string(),
                if sample.target_alive {
                    sample.damage.to_string()
                } else {
                    f32::from_bits(case.damage_bits as u32).to_string()
                },
            ),
            ("fuse", case.fuse.to_string(), sample.fuse.to_string()),
            (
                "drops",
                format!("{:?}", case.drops),
                format!("{:?}", sample.drops),
            ),
            (
                "sounds",
                format!("{:?}", case.sounds),
                format!("{:?}", sample.sounds),
            ),
            (
                "entityEvents",
                format!("{:?}", case.entity_events),
                format!("{:?}", sample.entity_events),
            ),
            (
                "events",
                format!("{:?}", case.events),
                format!("{events:?}"),
            ),
        ];
        for (what, official, ours) in checks {
            self.steps += 1;
            if official != ours {
                self.mismatch(format!("{name} {what}: official {official}, bamboo {ours}"));
            }
        }
    }
}
