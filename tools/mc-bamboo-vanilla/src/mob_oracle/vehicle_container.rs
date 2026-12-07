//! 箱船、运输矿车、漏斗矿车开关菜单的容器事件对拍：箱船和运输矿车开时从玩家发
//! `CONTAINER_OPEN`、关时 `stopOpen` 发 `CONTAINER_CLOSE`，漏斗矿车都没有。官方侧场景见
//! `MobOracle.playVehicleContainer`；两侧都不滤事件。
//!
//! Oracle replays for the container events of chest boats, chest minecarts and hopper
//! minecarts. The reference scene is `MobOracle.playVehicleContainer`; neither side filters
//! events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleContainerCase {
    name: String,
    opened: bool,
    /// `事件:来源@x,y,z`，来源是 `player` / `none` / `other`。
    /// `event:source@x,y,z`, the source being `player`, `none` or `other`.
    events: Vec<String>,
}

impl Report {
    /// 打开再关上载具上的容器。
    ///
    /// Open and close a vehicle's container.
    pub(super) fn replay_vehicle_container(&mut self, case: &VehicleContainerCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_vehicle_container(name);
        let events: Vec<String> = sample
            .events
            .iter()
            .map(|(event, source, at)| {
                let source = match source {
                    None => "none",
                    Some(1) => "player",
                    Some(_) => "other",
                };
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
        if sample.opened != case.opened {
            self.mismatch(format!(
                "{name} opened: official {}, bamboo {}",
                case.opened, sample.opened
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
