//! 发射器的水瓶和玻璃瓶：官方 `getDispenseMethod(stack).dispense` 对 Bamboo 的
//! `dispense::dispense_at`，比剩下的物品、前方那格、世界随机源、抛出的物品、音效、世界事件、
//! 粒子和游戏事件。
//!
//! Dispensed water potions and glass bottles: vanilla `getDispenseMethod(stack).dispense`
//! against Bamboo's `dispense::dispense_at`, comparing the stack left, the block in front, the
//! level random, thrown items, sounds, level events, particles and game events.

use mc_bamboo_blocks::{BlockState, BlockTicks, Effect, World, entity::EntityKind};
use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{
    blocks, items,
    registries::{data_component_type as kinds, mob_effect, potion},
};
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry,
        value::{EffectDetails, MobEffectInstance},
    },
    item::ItemStack,
};
use serde::Deserialize;

use super::{Report, egg::EggCase, game_event_line};

/// 和 Java 一侧 `FIRST_ID` 一样。 / Same as the Java side's `FIRST_ID`.
const FIRST_ID: i32 = 1 << 24;

/// 一道发射器水瓶 / 玻璃瓶题。
///
/// One dispensed water potion / glass bottle case.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    result: Vec<i64>,
    game_events: Vec<String>,
}

/// 带基础药水和自定义效果的一瓶药水。
///
/// One potion with a base potion and custom effects.
fn potion_stack(id: i32, custom_effects: Vec<MobEffectInstance>) -> ItemStack {
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::POTION_CONTENTS,
        PatchEntry::Set(ComponentValue::PotionContents {
            potion: Some(id),
            custom_color: None,
            custom_effects,
            custom_name: None,
        }),
    );
    let mut stack = ItemStack::new(items::POTION, 1);
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

impl Case {
    fn front(&self) -> BlockState {
        if self.name.ends_with("_stone") {
            BlockState(blocks::STONE)
        } else if self.name.ends_with("_water") {
            BlockState(blocks::WATER)
        } else if self.name.ends_with("_hive") {
            BlockState(blocks::BEEHIVE).with(mc_bamboo_blocks::state::LEVEL_HONEY, 5)
        } else {
            BlockState(blocks::DIRT)
        }
    }

    fn stack(&self) -> ItemStack {
        if self.name.starts_with("dispenser_bottle_glass") {
            ItemStack::new(items::GLASS_BOTTLE, 1)
        } else if self.name.starts_with("dispenser_bottle_swiftness") {
            potion_stack(potion::SWIFTNESS, Vec::new())
        } else if self.name.starts_with("dispenser_bottle_water_effect") {
            let speed = MobEffectInstance {
                effect: mob_effect::SPEED,
                details: EffectDetails {
                    amplifier: 0,
                    duration: 20,
                    ambient: false,
                    show_particles: true,
                    show_icon: true,
                    hidden_effect: None,
                },
            };
            potion_stack(potion::WATER, vec![speed])
        } else {
            potion_stack(potion::WATER, Vec::new())
        }
    }

    /// 用生产代码的 `dispense_at` 重放一次，结果按 Java 一侧的顺序排成一列数。
    ///
    /// Replay once through the production `dispense_at`, laid out in the Java side's order.
    pub(super) fn replay(&self, report: &mut Report) {
        report.cases += 1;
        report.steps += 1;
        let mut level = EggCase::empty_level(FIRST_ID);
        level.game_event_listeners.observed = Some(Vec::new());
        let pos = BlockPos::new(0, 64, 0);
        let facing = Direction::East;
        let target = pos.relative(facing);
        level.blocks.insert(target, self.front());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (left, effects, front) = {
            let mut world = World::new(&mut level, &mut ticks);
            let left =
                mc_bamboo_blocks::dispense::dispense_at(&mut world, pos, facing, self.stack());
            let front = world.block_state(target);
            (left, world.into_effects(), front)
        };
        let mut ours = vec![
            i64::from(left.item),
            i64::from(left.count),
            i64::from(front.0),
            level.random.source().seed(),
        ];
        let drops: Vec<_> = level
            .entities
            .iter()
            .filter_map(|entity| match &entity.kind {
                EntityKind::Item(item) => Some((item.stack.item, item.stack.count)),
                _ => None,
            })
            .collect();
        ours.push(drops.len() as i64);
        for (item, count) in drops {
            ours.extend([i64::from(item), i64::from(count)]);
        }
        let sounds: Vec<_> = effects
            .iter()
            .filter_map(|effect| match *effect {
                Effect::Sound {
                    sound,
                    source,
                    x,
                    y,
                    z,
                    volume,
                    pitch,
                    ..
                } => Some([
                    i64::from(sound),
                    i64::from(source.id()),
                    x.to_bits() as i64,
                    y.to_bits() as i64,
                    z.to_bits() as i64,
                    i64::from(volume.to_bits()),
                    i64::from(pitch.to_bits()),
                ]),
                _ => None,
            })
            .collect();
        ours.push(sounds.len() as i64);
        ours.extend(sounds.into_iter().flatten());
        let level_events: Vec<_> = effects
            .iter()
            .filter_map(|effect| match *effect {
                Effect::LevelEvent {
                    event, pos, data, ..
                } => Some([event, pos.x, pos.y, pos.z, data].map(i64::from)),
                _ => None,
            })
            .collect();
        ours.push(level_events.len() as i64);
        ours.extend(level_events.into_iter().flatten());
        let particles: Vec<_> = effects
            .iter()
            .filter_map(|effect| match *effect {
                Effect::Particles {
                    particle,
                    position,
                    offset,
                    speed,
                    count,
                } => Some([
                    i64::from(particle),
                    position.x.to_bits() as i64,
                    position.y.to_bits() as i64,
                    position.z.to_bits() as i64,
                    i64::from((offset.x as f32).to_bits() as i32),
                    i64::from((offset.y as f32).to_bits() as i32),
                    i64::from((offset.z as f32).to_bits() as i32),
                    i64::from(speed.to_bits() as i32),
                    i64::from(count),
                ]),
                _ => None,
            })
            .collect();
        ours.push(particles.len() as i64);
        ours.extend(particles.into_iter().flatten());
        let game_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .iter()
            .map(|(event, at, context)| game_event_line(*event, *at, context))
            .collect();
        if ours != self.result {
            report.mismatch(format!(
                "{}: official {:?}, bamboo {ours:?}",
                self.name, self.result
            ));
        }
        if game_events != self.game_events {
            report.mismatch(format!(
                "{} game events: official {:?}, bamboo {game_events:?}",
                self.name, self.game_events
            ));
        }
    }
}
