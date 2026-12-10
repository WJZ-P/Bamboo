//! 头颅对目标选择的影响：每刻把观察者移回起点，维持两者距离。
//! Skull disguises in target selection: reset the observer each tick to keep the distance fixed.

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct MobVisibilityCase {
    name: String,
    observer: i32,
    item: i32,
    slot: usize,
    distance: f64,
    targeted: bool,
}

impl Report {
    pub(super) fn replay_mob_visibility(&mut self, case: &MobVisibilityCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{
                Entity, JavaRandom,
                mob::{MobType, brain::memory::MemoryType, equipment::SLOTS},
            },
        };
        use mc_bamboo_data::{blocks, registries::attribute};

        self.cases += 1;
        let Some(kind) = MobType::by_entity_type(case.observer) else {
            self.mismatch(format!("{}: unknown observer {}", case.name, case.observer));
            return;
        };
        let Some(&slot) = SLOTS.get(case.slot) else {
            self.mismatch(format!("{}: unknown slot {}", case.name, case.slot));
            return;
        };
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        for x in -4..=17 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        let player = 1025;
        let mut game = mc_bamboo_game::ReplayPlayers::new(
            2,
            &[mc_bamboo_game::ReplayPlayerSetup {
                id: player,
                uuid: (1_u128 << 64) | 2,
                name: "VisibilityOracle".into(),
                position: Vec3::new(0.5 + case.distance, 64.0, 0.5),
                health: 20.0,
                seed: 7,
                creative: false,
            }],
        );
        let keeps_target = case.name.ends_with("_keeps_target");
        if !keeps_target {
            game.equip(player, slot, ItemStack::new(case.item, 1));
        }
        level.game = Some(game);
        let mut ticks = BlockTicks::default();
        let start = Vec3::new(0.5, 64.0, 0.5);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(Entity::by_mob_type(kind, start));
            world.with_entity_mut(uid, &mut |e| {
                e.random = JavaRandom::new(7);
                if let Some(mob) = e.kind.mob_mut() {
                    mob.attributes
                        .set_base_for_oracle(attribute::FOLLOW_RANGE, 16.0);
                }
            });
            uid
        };
        let mut targeted = false;
        for tick in 1..=if keeps_target { 120 } else { 80 } {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            world.with_entity_mut(uid, &mut |e| {
                e.position = start;
                e.delta = Vec3::default();
            });
            let Some(entity) = world.tick_one_entity_kept(uid) else {
                break;
            };
            let current_target = entity.kind.mob().is_some_and(|mob| {
                let target = mob
                    .brain
                    .as_ref()
                    .and_then(|brain| brain.memories.entity(MemoryType::AttackTarget));
                target.or(mob.target) == Some(player)
            });
            if keeps_target && targeted && !current_target {
                targeted = false;
                break;
            }
            if current_target && !targeted {
                targeted = true;
                if !keeps_target {
                    break;
                }
                if let Some(game) = &mut level.game {
                    game.equip(player, slot, ItemStack::new(case.item, 1));
                }
            }
        }
        self.steps += 1;
        if targeted != case.targeted {
            self.mismatch(format!(
                "{} targeted: official {}, bamboo {targeted}",
                case.name, case.targeted
            ));
        }
    }
}
