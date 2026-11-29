//! 刷怪蛋的 `useOn`：`EntityType.spawn` 走 [`crate::entity::mob::spawn`]。

use crate::{
    behaviour::{machines::spawner::SpawnerBlockEntity, trial_spawner::TrialSpawnerBlockEntity},
    context::UseContext,
    entity::mob::{MobType, spawn},
    interact::InteractionResult,
    state::{TRIAL_SPAWNER_STATE, TrialSpawnerState},
    world::World,
};

/// 牛的刷怪蛋。官方 `SpawnEggItem.useOn` 在 `mayUseItemAt` 通过之后调
/// `spawnMob`，成功时消耗一个物品。
///
/// A cow spawn egg. Vanilla's `SpawnEggItem.useOn` calls `spawnMob` after
/// `mayUseItemAt` passes and consumes one item on success.
pub(super) fn cow(world: &mut World, ctx: &UseContext) -> InteractionResult {
    use_egg(world, ctx, MobType::Cow)
}

/// 僵尸 / 尸壳刷怪蛋走同一个 `useOn` 入口。
pub(super) fn monster(world: &mut World, ctx: &UseContext, kind: MobType) -> InteractionResult {
    use_egg(world, ctx, kind)
}

pub(super) fn use_egg(world: &mut World, ctx: &UseContext, kind: MobType) -> InteractionResult {
    let clicked = ctx.clicked_pos();
    let face = ctx.clicked_face();
    let state = world.block_state(clicked);
    // `SpawnEggItem.useOn` 先看被点格的方块实体是不是 `Spawner`：是就改刷怪笼的实体，
    // 不生成生物。`isSpawnerBlockEnabled` 关着时直接失败（官方还给 op 玩家发一条消息）。
    // `SpawnEggItem.useOn` checks whether the clicked cell holds a `Spawner` first and
    // rewrites its entity instead of spawning. A disabled spawner fails outright.
    if world.block_entity::<SpawnerBlockEntity>(clicked).is_some() {
        if !world.block_game_rules().spawner_blocks_work {
            return InteractionResult::Fail;
        }
        let _ = world.with_block_entity::<SpawnerBlockEntity, _>(clicked, |spawner, world| {
            spawner.set_entity_id(kind, world);
        });
        // `SpawnEggItem.useOn` 的 `itemStack.shrink(1)`：生存模式减一个。
        world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
        return InteractionResult::Success;
    }
    // 试炼刷怪笼的方块实体也是 `Spawner`：`TrialSpawnerBlockEntity.setEntityId` 走
    // `overrideEntityToSpawn`，清掉这一轮、只刷这种生物，再 `setState(INACTIVE)`
    // （`setBlockAndUpdate`）。这种方块在世界里总带着方块实体，没登记实体时照样换状态。
    //
    // A trial spawner's block entity is a `Spawner` too: `TrialSpawnerBlockEntity.setEntityId`
    // runs `overrideEntityToSpawn`, resets the round, spawns only this mob, then
    // `setState(INACTIVE)` (`setBlockAndUpdate`). The block always carries its block entity in
    // a real world; without a registered one the state still changes.
    if state.is(mc_bamboo_data::blocks::TRIAL_SPAWNER) {
        if !world.block_game_rules().spawner_blocks_work {
            return InteractionResult::Fail;
        }
        let _ = world.with_block_entity::<TrialSpawnerBlockEntity, _>(clicked, |spawner, _| {
            spawner.override_entity_to_spawn(kind.name());
        });
        let inactive = state.with(TRIAL_SPAWNER_STATE, TrialSpawnerState::Inactive);
        world.set_block_and_update(clicked, inactive);
        world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
        return InteractionResult::Success;
    }
    // 官方 `SpawnEggItem.useOn` 不检查流体：`spawnEggItem.useOn` 只看被点格的
    // 碰撞形状（水方块为空），所以水方块上照样生成。
    // Vanilla `SpawnEggItem.useOn` does not check fluids: it only looks at the
    // clicked cell's collision shape (empty for water), so a water block spawns too.
    // `getCollisionShape(level, clickedPos).isEmpty()`：碰撞形状为空才在被点格生成，
    // 否则沿点击面挪一格。`offsetMore` 只在真的挪了、而且点的是顶面时为真，
    // 让 `getYOffset` 往下多扫一格（点在实心方块顶面时给实体留出落脚的地方）。
    //
    // Vanilla generates in the clicked cell only when its collision shape is empty;
    // otherwise it shifts one cell along the clicked face. `shouldOffsetYMore` is true
    // only for a shift off an `UP` face, making `getYOffset` scan one cell further down.
    let empty = crate::shape::block_collision_boxes(
        state,
        clicked,
        crate::CollisionContext::Empty,
        world.moving_piston_shape(clicked).as_deref(),
        world.shulker_box_shape(clicked),
    )
    .is_empty();
    let spawn_pos = if empty {
        clicked
    } else {
        clicked.relative(face)
    };
    let offset_more = spawn_pos != clicked && face == mc_bamboo_core::Direction::Up;
    spawn::spawn_egg(world, kind, spawn_pos, true, offset_more, None);
    // `SpawnEggItem.spawnMob` 的 `itemStack.consume(1, null)`：生存模式减一个。
    // `SpawnEggItem.spawnMob`'s `itemStack.consume(1, null)`: shrink in survival.
    world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
    InteractionResult::Success
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        BlockState, BlockTicks,
        context::BlockHit,
        testing::{TestLevel, actor_holding, top_hit},
    };

    /// 点中 `pos` 的某一面，返回新生成实体的位置。
    fn spawn_at(
        pos: BlockPos,
        face: Direction,
        state: BlockState,
        extra: &[(BlockPos, BlockState)],
    ) -> Vec3 {
        let mut level = TestLevel::new();
        level.set(pos, state);
        for &(at, what) in extra {
            level.set(at, what);
        }
        let actor = actor_holding(items::COW_SPAWN_EGG);
        let mut ticks = BlockTicks::default();
        let outcome = {
            let mut world = World::new(&mut level, &mut ticks);
            let hit = BlockHit {
                pos,
                face,
                location: Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 0.5,
                    f64::from(pos.z) + 0.5,
                ),
                inside: false,
            };
            let ctx = UseContext::new(&actor, Hand::Main, hit);
            let result = use_egg(&mut world, &ctx, MobType::Cow);
            assert_eq!(result, InteractionResult::Success);
            let _ = world.into_effects();
            result
        };
        assert_eq!(outcome, InteractionResult::Success);
        let ids = level.entities().ids();
        assert_eq!(ids.len(), 1, "只生成一头牛");
        level.entities().public_at(ids[0]).unwrap().position
    }

    /// 试炼刷怪笼也是 `Spawner`：刷怪蛋改它要刷的实体（`overrideEntityToSpawn`），
    /// 状态换成 `inactive`，不生成生物。
    ///
    /// A trial spawner is a `Spawner` too: the egg overrides the entity it spawns
    /// (`overrideEntityToSpawn`), the state becomes `inactive`, and no mob spawns.
    #[test]
    fn an_egg_on_a_trial_spawner_overrides_it_instead_of_spawning() {
        use crate::{
            behaviour::trial_spawner::{TrialSpawner, TrialSpawnerBlockEntity},
            state::{TRIAL_SPAWNER_STATE, TrialSpawnerState},
        };

        let pos = BlockPos::new(3, 64, 5);
        let mut level = TestLevel::new();
        let spawner = BlockState(blocks::TRIAL_SPAWNER)
            .with(TRIAL_SPAWNER_STATE, TrialSpawnerState::EjectingReward);
        level.set(pos, spawner);
        let actor = actor_holding(items::COW_SPAWN_EGG);
        let mut ticks = BlockTicks::default();
        {
            let mut world = World::new(&mut level, &mut ticks);
            let mut trial = TrialSpawner::default();
            trial.data.total_mobs_spawned = 3;
            world.set_block_entity(Box::new(TrialSpawnerBlockEntity::new(pos, trial)));
            let ctx = UseContext::new(&actor, Hand::Main, top_hit(pos));
            assert_eq!(
                use_egg(&mut world, &ctx, MobType::Cow),
                InteractionResult::Success
            );
            let trial = world
                .block_entity::<TrialSpawnerBlockEntity>(pos)
                .expect("试炼刷怪笼的实体还在")
                .trial_spawner()
                .clone();
            assert_eq!(trial.data.total_mobs_spawned, 0);
            let potentials = &trial.config.normal.spawn_potentials;
            assert_eq!(potentials.len(), 1);
            assert_eq!(
                potentials[0].data,
                mc_bamboo_nbt::Tag::Compound(vec![(
                    "entity".to_owned(),
                    mc_bamboo_nbt::Tag::Compound(vec![(
                        "id".to_owned(),
                        mc_bamboo_nbt::Tag::String("minecraft:cow".to_owned()),
                    )]),
                )])
            );
            assert_eq!(trial.config.ominous.spawn_potentials, *potentials);
            let _ = world.into_effects();
        }
        assert_eq!(
            level.get(pos).get(TRIAL_SPAWNER_STATE),
            TrialSpawnerState::Inactive
        );
        assert!(level.entities().ids().is_empty(), "不该生成牛");
    }

    /// 被点方块有碰撞形状时沿点击面挪一格。相邻格是空气，`getYOffset` 让牛落到格底。
    #[test]
    fn clicking_a_solid_side_spawns_in_the_adjacent_cell() {
        let clicked = BlockPos::new(3, 64, 5);
        let position = spawn_at(clicked, Direction::West, BlockState(blocks::STONE), &[]);
        assert_eq!(position, Vec3::new(2.5, 64.0, 5.5));
    }

    /// 点实心方块顶面并挪一格时 `shouldOffsetYMore` 为真：被点格是半砖时，
    /// 往下多扫的一格让牛落在半砖顶面（纵坐标比生成格还低半格）。
    #[test]
    fn clicking_a_solid_top_spawns_above_with_the_extra_drop() {
        let clicked = BlockPos::new(3, 64, 5);
        let slab = BlockState(blocks::STONE_SLAB).default_state();
        let position = spawn_at(clicked, Direction::Up, slab, &[]);
        assert_eq!(position, Vec3::new(3.5, 64.5, 5.5));
    }

    /// 碰撞形状为空的方块：生成在被点格自己。
    #[test]
    fn clicking_a_block_without_collision_shape_spawns_in_that_cell() {
        let clicked = BlockPos::new(3, 64, 5);
        let grass = BlockState(blocks::SHORT_GRASS).default_state();
        assert!(mc_bamboo_data::collision_shape(grass.0).is_empty());
        let position = spawn_at(clicked, Direction::Up, grass, &[]);
        assert_eq!(position, Vec3::new(3.5, 64.0, 5.5));
    }

    /// 台阶不满一格：挪过去的那一格是台阶时，牛落在台阶顶面而不是格底。
    #[test]
    fn a_slab_in_the_spawn_cell_holds_the_mob_at_its_height() {
        let clicked = BlockPos::new(3, 64, 5);
        let spawn_pos = clicked.relative(Direction::West);
        let slab = BlockState(blocks::STONE_SLAB).default_state();
        let position = spawn_at(
            clicked,
            Direction::West,
            BlockState(blocks::STONE),
            &[(spawn_pos, slab)],
        );
        assert_eq!(position, Vec3::new(2.5, 64.5, 5.5));
    }

    /// 官方 `SpawnEggItem.useOn` 不检查流体：水方块碰撞形状为空，点它照样生成，
    /// 实体落在被点格的格底。
    ///
    /// Vanilla `SpawnEggItem.useOn` does not check fluids: a water block has an
    /// empty collision shape, so clicking it spawns in the clicked cell.
    #[test]
    fn a_fluid_click_spawns() {
        let pos = BlockPos::new(0, 64, 0);
        let mut level = TestLevel::new();
        level.set(pos, BlockState(blocks::WATER).default_state());
        let actor = actor_holding(items::COW_SPAWN_EGG);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let ctx = UseContext::new(&actor, Hand::Main, top_hit(pos));
        assert_eq!(
            use_egg(&mut world, &ctx, MobType::Cow),
            InteractionResult::Success
        );
        let ids = level.entities().ids();
        assert_eq!(ids.len(), 1, "水方块上生成一头牛");
        assert_eq!(
            level.entities().public_at(ids[0]).unwrap().position,
            Vec3::new(0.5, 64.0, 0.5)
        );
    }

    /// `SpawnEggItem.use` 对着水面用 `(false, false)`：不做下落扫描，实体直接落在
    /// 射线命中那一格的格底。Bamboo 目前还没接这条 `Item.use` 路径，这里验证
    /// `spawn_egg` 的两个标志位不会被混淆。
    #[test]
    fn the_water_surface_pair_places_at_the_cell_bottom() {
        let pos = BlockPos::new(3, 64, 5);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let uid = spawn::spawn_egg(&mut world, MobType::Cow, pos, false, false, None);
        let entity = world.entity(uid).unwrap();
        assert_eq!(entity.position, Vec3::new(3.5, 64.0, 5.5));
    }
}
