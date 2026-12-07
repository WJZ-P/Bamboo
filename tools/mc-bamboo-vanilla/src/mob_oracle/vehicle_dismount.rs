//! 载具被玩家打掉时乘客下车的对拍：每个乘客从自己发 `ENTITY_DISMOUNT`，坐标是载具的。
//! 官方侧场景见 `MobOracle.playVehicleDismount`；两侧都不滤事件。
//!
//! Oracle replays for passengers getting off a vehicle a player breaks: each passenger posts
//! `ENTITY_DISMOUNT` from itself at the vehicle's position. The reference scene is
//! `MobOracle.playVehicleDismount`; neither side filters events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleDismountCase {
    name: String,
    vehicle_alive: bool,
    nested_riding: bool,
    /// `事件:来源@x,y,z`。 / `event:source@x,y,z`.
    events: Vec<String>,
}

impl Report {
    /// 打掉载着乘客的船或矿车。
    ///
    /// Break a boat or minecart carrying passengers.
    pub(super) fn replay_vehicle_dismount(&mut self, case: &VehicleDismountCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_vehicle_dismount(name);
        let events: Vec<String> = sample
            .events
            .iter()
            .map(|(event, source, at)| {
                format!(
                    "{}:{source}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            .collect();
        self.steps += 1;
        if sample.vehicle_alive != case.vehicle_alive {
            self.mismatch(format!(
                "{name} vehicleAlive: official {}, bamboo {}",
                case.vehicle_alive, sample.vehicle_alive
            ));
        }
        self.steps += 1;
        if sample.nested_riding != case.nested_riding {
            self.mismatch(format!(
                "{name} nestedRiding: official {}, bamboo {}",
                case.nested_riding, sample.nested_riding
            ));
        }
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
    }
}
