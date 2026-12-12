//! `PressurePlateBlock`、`WeightedPressurePlateBlock`，都继承 `BasePressurePlateBlock`。
//!
//! 实体踩下去走 `entityInside`（见 [`crate::behaviour::entity_inside`]），按下之后靠计划刻
//! 隔一段时间重数一次 `TOUCH_AABB` 里的实体，没人了就弹起来。

use mc_bamboo_core::{BlockPos, Direction, mth};
use mc_bamboo_data::BlockClass;

use crate::{
    behaviour::{
        Behaviour, Plain,
        common::{can_support_center, can_support_rigid_block, field_int, field_name, field_sound},
        entity_inside::{self, InsideEntity, count_entities},
    },
    game_event::{GameEvent, dispatch::EventContext},
    shape::Aabb,
    state::{BlockState, POWER, POWERED},
    world::{UPDATE_CLIENTS, World},
};

/// `BasePressurePlateBlock`。
pub(super) struct PressurePlate;

/// `getSignalForState`。普通压力板的属性是 `powered`，测重压力板的是 `power`。
fn signal_for_state(state: BlockState) -> i32 {
    match state.try_get(POWERED) {
        Some(true) => 15,
        Some(false) => 0,
        None => state.get(POWER),
    }
}

/// `setSignalForState`。
fn set_signal_for_state(state: BlockState, signal: i32) -> BlockState {
    if state.try_get(POWERED).is_some() {
        state.with(POWERED, signal > 0)
    } else {
        state.with(POWER, signal)
    }
}

fn is_pressed(state: BlockState) -> bool {
    signal_for_state(state) > 0
}

/// `TOUCH_AABB.move(pos)`：`column(14, 0, 4)`，四边各缩 1/16、高 4/16。
fn touch_aabb(pos: BlockPos) -> Aabb {
    let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    Aabb::new(
        x + 1.0 / 16.0,
        y,
        z + 1.0 / 16.0,
        x + 15.0 / 16.0,
        y + 4.0 / 16.0,
        z + 15.0 / 16.0,
    )
}

/// `getSignalStrength`。
fn signal_strength(
    world: &World,
    pos: BlockPos,
    state: BlockState,
    ticking: Option<&InsideEntity>,
) -> i32 {
    let block = state.block();
    let area = touch_aabb(pos);
    use crate::block_hooks::{BlockChange, TRIGGER};
    let watched = world.watches(TRIGGER);
    let accepts = |entity| !world.vetoes(BlockChange::Trigger { entity, pos, state });
    if state.class() == BlockClass::WeightedPressurePlateBlock {
        // `WeightedPressurePlateBlock`：数全部实体，按 `maxWeight` 折成 1..=15。
        let max_weight = field_int(block, "maxWeight");
        let found = if watched {
            count_entities(world, area, ticking, |entity, id| {
                !entity.ignores_triggers && accepts(id)
            })
        } else {
            count_entities(world, area, ticking, |entity, _| !entity.ignores_triggers)
        };
        let count = i32::try_from(found).unwrap_or(i32::MAX).min(max_weight);
        if count <= 0 {
            return 0;
        }
        let ratio = count.min(max_weight) as f32 / max_weight as f32;
        return mth::ceil(f64::from(ratio * 15.0));
    }
    // `PressurePlateBlock`：`EVERYTHING` 数 `Entity`，`MOBS` 只数 `LivingEntity`。
    let living_only = field_name(block, "type.pressurePlateSensitivity") == "mobs";
    let eligible = |entity: entity_inside::Candidate| {
        !entity.ignores_triggers && (entity.living || !living_only)
    };
    let found = if watched && ticking.is_some() {
        count_entities(world, area, ticking, |entity, id| {
            eligible(entity) && accepts(id)
        })
    } else {
        count_entities(world, area, ticking, |entity, _| eligible(entity))
    };
    if found > 0 { 15 } else { 0 }
}

/// `updateNeighbours`：先通知自己周围，再通知脚下那一格周围。
fn update_neighbours(world: &mut World, pos: BlockPos, state: BlockState) {
    world.update_neighbors_at(pos, state.block());
    world.update_neighbors_at(pos.below(), state.block());
}

/// `checkPressed`。`entity` 是踩上来的实体，计划刻复查时是 `None`。
fn check_pressed(
    world: &mut World,
    pos: BlockPos,
    state: BlockState,
    old_signal: i32,
    entity: Option<&InsideEntity>,
) {
    let signal = signal_strength(world, pos, state, entity);
    let was_pressed = old_signal > 0;
    let should_be_pressed = signal > 0;
    if old_signal != signal {
        // 只发给客户端，邻居更新另外做；`setBlocksDirty` 只管客户端渲染。
        world.set_block(pos, set_signal_for_state(state, signal), UPDATE_CLIENTS);
        update_neighbours(world, pos, state);
    }
    let block = state.block();
    let context = entity.map_or_else(EventContext::default, |entity| entity.context);
    if !should_be_pressed && was_pressed {
        let sound = field_sound(block, "type.pressurePlateClickOff");
        world.play_block_sound(pos, sound, 1.0, 1.0);
        world.game_event(
            GameEvent::BlockDeactivate,
            entity_inside::center(pos),
            context,
        );
    } else if should_be_pressed && !was_pressed {
        let sound = field_sound(block, "type.pressurePlateClickOn");
        world.play_block_sound(pos, sound, 1.0, 1.0);
        world.game_event(
            GameEvent::BlockActivate,
            entity_inside::center(pos),
            context,
        );
    }
    if should_be_pressed {
        world.schedule_tick(pos, block, field_int(block, "getPressedTime()"));
    }
}

/// `entityInside`：只在没按下时数一次。按下之后由计划刻接着数。
pub(crate) fn entity_inside(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    entity: &InsideEntity,
) {
    let signal = signal_for_state(state);
    if signal == 0 {
        check_pressed(world, pos, state, signal, Some(entity));
    }
}

impl Behaviour for PressurePlate {
    fn can_survive(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        let below = pos.below();
        can_support_rigid_block(world, below) || can_support_center(world, below, Direction::Up)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        if direction == Direction::Down && !state.can_survive(world, pos) {
            return BlockState::AIR;
        }
        Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if is_pressed(state) {
            update_neighbours(world, pos, state);
        }
    }

    /// 按下时到期复查，没按下的刻什么也不做。
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let signal = signal_for_state(state);
        if signal > 0 {
            check_pressed(world, pos, state, signal, None);
        }
    }

    fn own_signal(&self, state: BlockState, _world: &World, _pos: BlockPos) -> i32 {
        signal_for_state(state)
    }

    /// 只强充能脚下那一格。
    fn direct_signal(
        &self,
        state: BlockState,
        _world: &World,
        _pos: BlockPos,
        direction: Direction,
    ) -> i32 {
        if direction == Direction::Up {
            signal_for_state(state)
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, items, sounds::sound_event};
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::{
        BlockTicks, Effect,
        entity::{Entity, ctx::PlayerView, mob::MobType},
        interact::run_scheduled_ticks,
        testing::TestLevel,
    };

    const PLATE: BlockPos = BlockPos::new(0, 64, 0);

    fn level_with(plate: u32) -> TestLevel {
        let mut level = TestLevel::new();
        level.set(PLATE.below(), BlockState(blocks::STONE));
        level.set(PLATE, BlockState(plate));
        level
    }

    fn no_ai(mut entity: Entity) -> Entity {
        if let Some(mob) = entity.kind.mob_mut() {
            mob.no_ai = true;
        }
        entity
    }

    fn standing_player(uid: i32, spectator: bool) -> PlayerView {
        PlayerView {
            main_arm_right: true,
            fall_flying: false,
            shoulder_left: None,
            shoulder_right: None,
            uid,
            uuid: Some([1; 16]),
            position: Vec3::new(0.5, 64.0, 0.5),
            delta: Vec3::default(),
            width: 0.6,
            height: 1.8,
            eye_height: 1.62,
            health: 20.0,
            look_direction: Vec3::default(),
            gaze_disguise: false,
            piglin_safe_armor: false,
            alive: true,
            spectator,
            game_mode: if spectator { 3 } else { 0 },
            mining_fatigue: None,
            creative: false,
            flying: false,
            explosion_knockback_resistance: 0.0,
            sneaking: false,
            sprinting: false,
            swimming: false,
            invisible: false,
            armor_cover: 0.0,
            main_hand: 0,
            off_hand: 0,
            team: None,
            combat: Default::default(),
            effects: Default::default(),
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    fn sounds(effects: &[Effect]) -> Vec<i32> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Sound { sound, .. } => Some(*sound),
                _ => None,
            })
            .collect()
    }

    /// 生成这些实体，跑一刻实体 tick，返回这一刻的效果。
    fn tick_with(level: &mut TestLevel, ticks: &mut BlockTicks, spawned: Vec<Entity>) -> Vec<i32> {
        let mut world = World::new(level, ticks);
        for entity in spawned {
            world.spawn_entity(entity);
        }
        world.tick_entities();
        let effects = world.into_effects();
        sounds(&effects)
    }

    #[test]
    fn trigger_veto_excludes_each_eligible_plate_candidate() {
        use crate::block_hooks::{
            TRIGGER,
            tests::{listen, seen},
        };
        for plate in [
            blocks::STONE_PRESSURE_PLATE,
            blocks::LIGHT_WEIGHTED_PRESSURE_PLATE,
        ] {
            let mut level = level_with(plate);
            let sink = listen(&mut level, TRIGGER, None);
            let mut ticks = BlockTicks::new();
            let pig = no_ai(Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64., 0.5)));
            let played = tick_with(&mut level, &mut ticks, vec![pig]);
            assert_eq!(seen(&sink), [TRIGGER]);
            assert_eq!(super::signal_for_state(level.get(PLATE)), 0);
            assert!(played.is_empty());
            assert!(!ticks.has_scheduled_tick(PLATE, level.get(PLATE).block_id()));
        }
    }

    #[test]
    fn a_pig_presses_a_stone_plate_and_the_recheck_releases_it_after_it_leaves() {
        let mut level = level_with(blocks::STONE_PRESSURE_PLATE);
        let mut ticks = BlockTicks::new();
        let pig = no_ai(Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64.0, 0.5)));
        let played = tick_with(&mut level, &mut ticks, vec![pig]);
        assert!(level.get(PLATE).get(POWERED));
        assert_eq!(
            played,
            [i32::from(sound_event(
                "minecraft:block.stone_pressure_plate.click_on"
            ))]
        );
        let block = level.get(PLATE).block();
        assert!(ticks.has_scheduled_tick(PLATE, BlockState(block.default_state).block_id()));

        // 猪还在：20 刻的复查照样按着，再排一次。
        run_scheduled_ticks(&mut level, &mut ticks, 20);
        assert!(level.get(PLATE).get(POWERED));

        for id in level.entities().ids() {
            level.entities_mut_for_test().remove(id);
        }
        let outcome = run_scheduled_ticks(&mut level, &mut ticks, 40);
        assert!(!level.get(PLATE).get(POWERED));
        assert_eq!(
            sounds(&outcome.effects),
            [i32::from(sound_event(
                "minecraft:block.stone_pressure_plate.click_off"
            ))]
        );
    }

    #[test]
    fn stone_plates_ignore_items_but_wooden_plates_count_them() {
        let item = || {
            Entity::ground_item_with_delta(
                Vec3::new(0.5, 64.0, 0.5),
                ItemStack::new(items::STICK, 1),
                Vec3::default(),
            )
        };
        let mut stone = level_with(blocks::STONE_PRESSURE_PLATE);
        tick_with(&mut stone, &mut BlockTicks::new(), vec![item()]);
        assert!(!stone.get(PLATE).get(POWERED));

        let mut oak = level_with(blocks::OAK_PRESSURE_PLATE);
        tick_with(&mut oak, &mut BlockTicks::new(), vec![item()]);
        assert!(oak.get(PLATE).get(POWERED));
    }

    #[test]
    fn weighted_plates_scale_the_entity_count_by_their_max_weight() {
        // 不能合并的物品（各不相同）：每个都是一个实体。
        let kinds = [items::STICK, items::STONE, items::DIRT, items::BONE];
        let spawn = |count: usize| {
            kinds[..count]
                .iter()
                .map(|&item| {
                    Entity::ground_item_with_delta(
                        Vec3::new(0.5, 64.0, 0.5),
                        ItemStack::new(item, 1),
                        Vec3::default(),
                    )
                })
                .collect::<Vec<_>>()
        };
        for (plate, count, signal) in [
            (blocks::LIGHT_WEIGHTED_PRESSURE_PLATE, 1, 1),
            (blocks::LIGHT_WEIGHTED_PRESSURE_PLATE, 3, 3),
            (blocks::HEAVY_WEIGHTED_PRESSURE_PLATE, 1, 1),
            (blocks::HEAVY_WEIGHTED_PRESSURE_PLATE, 4, 1),
        ] {
            let mut level = level_with(plate);
            tick_with(&mut level, &mut BlockTicks::new(), spawn(count));
            assert_eq!(level.get(PLATE).get(POWER), signal, "{plate} with {count}");
        }
    }

    #[test]
    fn bats_and_spectators_do_not_count_but_players_do() {
        let mut level = level_with(blocks::OAK_PRESSURE_PLATE);
        let bat = no_ai(Entity::by_mob_type(MobType::Bat, Vec3::new(0.5, 64.0, 0.5)));
        tick_with(&mut level, &mut BlockTicks::new(), vec![bat]);
        assert!(!level.get(PLATE).get(POWERED));

        let mut level = level_with(blocks::STONE_PRESSURE_PLATE);
        level.players.push(standing_player(900, true));
        let state = level.get(PLATE);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        // 计划刻复查数的是世界里的玩家：旁观者不算。
        check_pressed(&mut world, PLATE, state.with(POWERED, true), 15, None);
        assert!(!world.block_state(PLATE).get(POWERED));
        drop(world);
        level.players.push(standing_player(901, false));
        let mut world = World::new(&mut level, &mut ticks);
        check_pressed(&mut world, PLATE, state, 0, None);
        assert!(world.block_state(PLATE).get(POWERED));
    }
}
