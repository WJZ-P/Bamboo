//! 刷怪蛋的 `useOn` 和 `use`：`EntityType.spawn` 走 [`crate::entity::mob::spawn`]。

use mc_bamboo_core::Hand;
use mc_bamboo_data::{BlockAncestor, items};

use crate::{
    behaviour::{machines::spawner::SpawnerBlockEntity, trial_spawner::TrialSpawnerBlockEntity},
    context::{Actor, UseContext},
    entity::mob::{MobType, spawn},
    interact::InteractionResult,
    state::{TRIAL_SPAWNER_STATE, TrialSpawnerState},
    world::{ClipFluid, World},
};

/// 已建模的刷怪蛋会生成哪种生物（官方 `SpawnEggItem.getType` 的默认类型；物品上的
/// `entity_data` 改类型还没接）。
///
/// Which mob a modelled spawn egg spawns (the default type of official
/// `SpawnEggItem.getType`; an `entity_data` override on the item is not wired yet).
pub(crate) fn mob_of(item: i32) -> Option<MobType> {
    Some(match item {
        items::COW_SPAWN_EGG => MobType::Cow,
        items::POLAR_BEAR_SPAWN_EGG => MobType::PolarBear,
        items::MOOSHROOM_SPAWN_EGG => MobType::Mooshroom,
        items::OCELOT_SPAWN_EGG => MobType::Ocelot,
        items::CAT_SPAWN_EGG => MobType::Cat,
        items::RABBIT_SPAWN_EGG => MobType::Rabbit,
        items::FOX_SPAWN_EGG => MobType::Fox,
        items::WOLF_SPAWN_EGG => MobType::Wolf,
        items::HORSE_SPAWN_EGG => MobType::Horse,
        items::DONKEY_SPAWN_EGG => MobType::Donkey,
        items::MULE_SPAWN_EGG => MobType::Mule,
        items::LLAMA_SPAWN_EGG => MobType::Llama,
        items::ARMADILLO_SPAWN_EGG => MobType::Armadillo,
        items::GOAT_SPAWN_EGG => MobType::Goat,
        items::FROG_SPAWN_EGG => MobType::Frog,
        items::TADPOLE_SPAWN_EGG => MobType::Tadpole,
        items::BAT_SPAWN_EGG => MobType::Bat,
        items::PHANTOM_SPAWN_EGG => MobType::Phantom,
        items::PIG_SPAWN_EGG => MobType::Pig,
        items::SHEEP_SPAWN_EGG => MobType::Sheep,
        items::CHICKEN_SPAWN_EGG => MobType::Chicken,
        items::SQUID_SPAWN_EGG => MobType::Squid,
        items::GLOW_SQUID_SPAWN_EGG => MobType::GlowSquid,
        items::COD_SPAWN_EGG => MobType::Cod,
        items::SALMON_SPAWN_EGG => MobType::Salmon,
        items::TROPICAL_FISH_SPAWN_EGG => MobType::TropicalFish,
        items::PUFFERFISH_SPAWN_EGG => MobType::Pufferfish,
        items::VILLAGER_SPAWN_EGG => MobType::Villager,
        items::WANDERING_TRADER_SPAWN_EGG => MobType::WanderingTrader,
        items::TRADER_LLAMA_SPAWN_EGG => MobType::TraderLlama,
        items::ZOMBIE_SPAWN_EGG => MobType::Zombie,
        items::SKELETON_SPAWN_EGG => MobType::Skeleton,
        items::CREEPER_SPAWN_EGG => MobType::Creeper,
        items::HUSK_SPAWN_EGG => MobType::Husk,
        items::PARCHED_SPAWN_EGG => MobType::Parched,
        items::CAMEL_HUSK_SPAWN_EGG => MobType::CamelHusk,
        items::STRAY_SPAWN_EGG => MobType::Stray,
        items::BOGGED_SPAWN_EGG => MobType::Bogged,
        items::SLIME_SPAWN_EGG => MobType::Slime,
        items::HOGLIN_SPAWN_EGG => MobType::Hoglin,
        items::ZOGLIN_SPAWN_EGG => MobType::Zoglin,
        items::MAGMA_CUBE_SPAWN_EGG => MobType::MagmaCube,
        items::WITHER_SKELETON_SPAWN_EGG => MobType::WitherSkeleton,
        items::ZOMBIFIED_PIGLIN_SPAWN_EGG => MobType::ZombifiedPiglin,
        items::DROWNED_SPAWN_EGG => MobType::Drowned,
        items::GUARDIAN_SPAWN_EGG => MobType::Guardian,
        items::ELDER_GUARDIAN_SPAWN_EGG => MobType::ElderGuardian,
        items::CREAKING_SPAWN_EGG => MobType::Creaking,
        items::SULFUR_CUBE_SPAWN_EGG => MobType::SulfurCube,
        items::NAUTILUS_SPAWN_EGG => MobType::Nautilus,
        items::ZOMBIE_NAUTILUS_SPAWN_EGG => MobType::ZombieNautilus,
        items::WITCH_SPAWN_EGG => MobType::Witch,
        items::PILLAGER_SPAWN_EGG => MobType::Pillager,
        items::VINDICATOR_SPAWN_EGG => MobType::Vindicator,
        items::RAVAGER_SPAWN_EGG => MobType::Ravager,
        items::SPIDER_SPAWN_EGG => MobType::Spider,
        items::ENDERMAN_SPAWN_EGG => MobType::Enderman,
        items::CAVE_SPIDER_SPAWN_EGG => MobType::CaveSpider,
        items::STRIDER_SPAWN_EGG => MobType::Strider,
        _ => return None,
    })
}

/// 物品是已建模的刷怪蛋时的 `SpawnEggItem.useOn`。
///
/// `SpawnEggItem.useOn` for a modelled spawn egg.
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    match mob_of(ctx.item) {
        Some(kind) => use_egg(world, ctx, kind),
        None => InteractionResult::Pass,
    }
}

/// 官方 `SpawnEggItem.use`：对着空气用时从眼睛看出去，只停在流体源头上。没碰到方块是
/// `PASS`；碰到的不是流体方块也是 `PASS`；`level.mayInteract(player, pos)`（出生点保护和
/// 世界边界）不过是 `FAIL`；否则在那一格按 `(false, false)` 生成（不往下找落脚处）。
/// 物品不是已建模的刷怪蛋时返回 `None`。`mayUseItemAt` 和水桶一样按真处理。
///
/// Official `SpawnEggItem.use`: used in the air it looks from the eyes and stops only on
/// fluid sources. No block hit is `PASS`; a hit that is not a liquid block is `PASS`
/// too; failing `level.mayInteract(player, pos)` (spawn protection and the world border)
/// is `FAIL`; otherwise the mob spawns in that cell with `(false, false)` (no search
/// for footing). `None` when the item is not a modelled spawn egg. `mayUseItemAt` is
/// taken as true, as for buckets.
pub(crate) fn use_in_air(
    world: &mut World,
    actor: &Actor,
    hand: Hand,
) -> Option<InteractionResult> {
    let kind = mob_of(actor.item_in(hand))?;
    let (from, to) = actor.view_segment();
    let Some(hit) = world.clip(from, to, ClipFluid::SourceOnly, actor.main_hand) else {
        return Some(InteractionResult::Pass);
    };
    let pos = hit.pos;
    if !world.block_state(pos).is_a(BlockAncestor::LiquidBlock) {
        return Some(InteractionResult::Pass);
    }
    if !world.player_may_interact(actor.uid, pos) {
        return Some(InteractionResult::Fail);
    }
    spawn::spawn_egg(world, kind, pos, false, false, None);
    // `SpawnEggItem.spawnMob` 的 `itemStack.consume(1, null)`：生存模式减一个。
    // `SpawnEggItem.spawnMob`'s `itemStack.consume(1, null)`: shrink in survival.
    world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
    Some(InteractionResult::Success)
}

/// 官方 `SpawnEggItem.useOn`：`mayUseItemAt` 通过之后调 `spawnMob`，成功时消耗一个物品。
///
/// Vanilla's `SpawnEggItem.useOn` calls `spawnMob` after `mayUseItemAt` passes and
/// consumes one item on success.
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
    /// 射线命中那一格的格底（入口是 [`use_in_air`]），这里验证 `spawn_egg` 的两个标志位
    /// 不会被混淆。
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
