//! 玩家拿剪刀或小麦和生物交互（官方 `Mob.interact`）时的交互结果和游戏事件序列。
//!
//! The interaction result and game event sequence when a player uses shears or wheat on a
//! mob (vanilla `Mob.interact`).

use mc_bamboo_blocks::entity::{
    Entity, FIRST_ENTITY_ID as FIRST_ID,
    mob::{MobType, interact::MobInteractRequest, sheep},
};
use mc_bamboo_blocks::interact::InteractionResult;
use mc_bamboo_data::items;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::*;

/// 一道交互题：官方的交互结果类名和游戏事件 `名字@x,y,z`。
///
/// One interaction case: vanilla's result class name and `name@x,y,z` game events.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    result: String,
    events: Vec<String>,
}

impl Case {
    /// 用生产代码的 `World::interact_mob` 重放一次，比结果和游戏事件。
    ///
    /// Replays once through production `World::interact_mob` and compares the result and
    /// the game events.
    pub(super) fn replay(&self, report: &mut Report) {
        report.cases += 1;
        report.steps += 1;
        let kind_name = self
            .name
            .trim_start_matches("interact_event_")
            .trim_end_matches("_ticked")
            .trim_end_matches("_sheared")
            .trim_end_matches("_wheat");
        let kind = match kind_name {
            "sheep" => MobType::Sheep,
            "mooshroom" => MobType::Mooshroom,
            "snow_golem" => MobType::SnowGolem,
            "bogged" => MobType::Bogged,
            "copper_golem" => MobType::CopperGolem,
            "horse" => MobType::Horse,
            "llama" => MobType::Llama,
            _ => MobType::HappyGhast,
        };
        let mut level = egg::EggCase::empty_level(FIRST_ID);
        let mut ticks = BlockTicks::default();
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut mob =
                world.prepare_entity(Entity::by_mob_type(kind, Vec3::new(0.5, 62.0, 0.5)));
            mob.with_mob(|_, mob| {
                if self.name == "interact_event_sheep_sheared" {
                    sheep::set_sheared(mob, true);
                }
                if kind == MobType::CopperGolem {
                    mob.equipment
                        .set(EquipmentSlot::Saddle, ItemStack::new(items::POPPY, 1));
                }
                if kind == MobType::HappyGhast {
                    mob.equipment
                        .set(EquipmentSlot::Body, ItemStack::new(items::WHITE_HARNESS, 1));
                }
            });
            if self.name.ends_with("_ticked") {
                mob.first_tick = false;
            }
            world.add_prepared_entity(mob)
        };
        // 只记交互本身发出的事件。
        // Record only the events the interaction itself emits.
        level.game_event_listeners.observed = Some(Vec::new());
        let outcome = {
            let mut world = World::new(&mut level, &mut ticks);
            let request = MobInteractRequest {
                player_uid: FIRST_ID + 100,
                player_uuid: [7; 16],
                hand: mc_bamboo_core::Hand::Main,
                held: ItemStack::new(
                    if self.name.ends_with("_wheat") {
                        items::WHEAT
                    } else {
                        items::SHEARS
                    },
                    1,
                ),
                other_item: mc_bamboo_data::items::AIR,
                creative: false,
                position: Vec3::new(2.5, 62.0, 0.5),
                player_height: 1.8,
                sneaking: false,
                difficulty: 2,
                hit_pos: Some(Vec3::new(0.5, 62.0, 0.5)),
                spectator: false,
            };
            world.interact_mob(uid, &request)
        };
        let result = match outcome.result {
            InteractionResult::Pass => "Pass",
            InteractionResult::Fail => "Fail",
            _ => "Success",
        };
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z)
                )
            })
            .collect();
        if result != self.result {
            report.mismatch(format!(
                "{} result: official {}, bamboo {result}",
                self.name, self.result
            ));
        }
        if events != self.events {
            report.mismatch(format!(
                "{} events: official {:?}, bamboo {events:?}",
                self.name, self.events
            ));
        }
    }
}
