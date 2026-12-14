//! 刷怪蛋的 `useOn` 和 `use`：`EntityType.spawn` 走 [`crate::entity::mob::spawn`]。
//!
//! 生成什么由物品堆上的 `entity_data` 组件决定（官方 `SpawnEggItem.getType`），没有补丁时
//! 取物品自己的缺省值。组件里除 `id` 以外的条目照 `TypedEntityData.loadInto` 合进新实体，
//! 物品名字照 `applyComponentsFromItemStack` 套上。非生物沿用实体存档的构造和定位。
//!
//! Spawn eggs' `useOn` and `use`; `EntityType.spawn` runs through
//! [`crate::entity::mob::spawn`]. The stack's `entity_data` component decides what spawns
//! (vanilla `SpawnEggItem.getType`), falling back to the item default. Its entries other
//! than `id` are merged in as `TypedEntityData.loadInto` does, and the item name is applied
//! as `applyComponentsFromItemStack` does. Non-mobs use the entity archive for construction and placement.

use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::{BlockAncestor, registries::data_component_type as kinds};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
};

use crate::{
    behaviour::{machines::spawner::SpawnerBlockEntity, trial_spawner::TrialSpawnerBlockEntity},
    context::{Actor, UseContext},
    entity::mob::{MobType, spawn},
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    state::{TRIAL_SPAWNER_STATE, TrialSpawnerState},
    world::{ClipFluid, World},
};

/// 一枚刷怪蛋要生成的东西：`SpawnEggItem.getType` 的实体类型、`entity_data` 去掉 `id`
/// 以后的条目，以及物品自己的组件（名字、`custom_data`、品种组件）。
///
/// What one spawn egg spawns: the entity type of `SpawnEggItem.getType`, the
/// `entity_data` entries without `id`, and the item's own components (name, `custom_data`,
/// variant components).
pub(crate) struct Egg {
    /// 实体类型的注册表 ID。
    /// The entity type registry ID.
    pub entity_type: i32,
    /// `TypedEntityData` 的条目（不含 `id`）。缺省的刷怪蛋是空的。
    /// The `TypedEntityData` entries (without `id`); empty for a default egg.
    pub data: Vec<(String, Tag)>,
    /// 刷怪蛋的物品 ID。 / The spawn egg's item id.
    pub item: i32,
    /// 物品的组件补丁，`applyComponentsFromItemStack` 从这里读。
    /// The item's component patch, read by `applyComponentsFromItemStack`.
    pub patch: mc_bamboo_protocol::components::ComponentPatch,
}

impl Egg {
    /// 这个类型对应的已建模生物。
    /// The modelled mob of this type.
    pub(crate) fn mob(&self) -> Option<MobType> {
        MobType::by_entity_type(self.entity_type)
    }

    /// `EntityType.canSpawn`：和平难度不让敌对生物生成。
    /// `EntityType.canSpawn`: hostile mobs cannot spawn on peaceful.
    fn can_spawn(kind: MobType, world: &World) -> bool {
        kind.allowed_in_peaceful() || world.difficulty_id() != 0
    }

    /// `EntityType.spawn(level, stack, user, pos, SPAWN_ITEM_USE, ...)`：带上名字和实体数据。
    /// 有实体数据时才做一次 `saveWithoutId` → 合并 → `load`（缺省的刷怪蛋没有条目）。
    ///
    /// `EntityType.spawn(level, stack, user, pos, SPAWN_ITEM_USE, ...)` with the name and
    /// entity data. The save / merge / load round trip only runs when there are entries.
    fn spawn(
        &self,
        world: &mut World,
        actor: i32,
        pos: BlockPos,
        should_offset_y: bool,
        offset_more: bool,
    ) -> bool {
        let Some(kind) = self.mob() else {
            let op = world.level().player_is_op(actor);
            return self.spawn_nonmob(world, pos, should_offset_y, offset_more, op);
        };
        spawn::spawn_item_use_egg(
            world,
            kind,
            pos,
            should_offset_y,
            offset_more,
            Some(spawn::StackComponents {
                item: self.item,
                patch: &self.patch,
            }),
            (!self.data.is_empty()).then_some(self.data.as_slice()),
        ) >= 0
    }

    /// 非生物先用构造时的碰撞箱找落点，再应用物品里的数据。不能用补丁指定新实体的 UUID。
    /// Use the initial non-mob box for placement before applying item data, keeping a fresh UUID.
    pub(crate) fn spawn_nonmob(
        &self,
        world: &mut World,
        pos: BlockPos,
        should_offset_y: bool,
        offset_more: bool,
        op: bool,
    ) -> bool {
        use crate::archive::entity::{prepare_nonmob, read_entity, saved_position};
        use mc_bamboo_data::registries::entity_type as types;

        let Some(name) = types::name_of(self.entity_type) else {
            return false;
        };
        let mut fields = vec![("id".into(), Tag::String(name.into()))];
        if matches!(self.entity_type, types::ITEM_FRAME | types::GLOW_ITEM_FRAME) {
            fields.push(("Facing".into(), Tag::Byte(3)));
        }
        if crate::entity::minecart::MinecartKind::from_entity_type(self.entity_type).is_some() {
            fields.push(("HasTicked".into(), Tag::Byte(1)));
        }
        let mut tag = Tag::Compound(fields);
        let Ok(Some(row)) = read_entity(&tag, 0) else {
            return false;
        };
        let mut at = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        if should_offset_y {
            let mut initial = row.into_entity();
            initial.position = Vec3::new(at.x, at.y + 1.0, at.z);
            if let crate::entity::EntityKind::ItemFrame(frame) = &mut initial.kind {
                frame.pos = BlockPos::containing(initial.position);
            }
            at.y += spawn::spawn_y_offset(world, pos, offset_more, initial.bounding_box());
        }
        let yaw = mc_bamboo_core::mth::wrap_degrees(world.random().next_float() * 360.0);
        tag.merge_from(&Tag::Compound(vec![(
            "Rotation".into(),
            Tag::List(vec![Tag::Float(yaw), Tag::Float(0.0)]),
        )]));
        if let Some(ComponentValue::CustomName(name)) =
            defaults::resolve(self.item, &self.patch, kinds::CUSTOM_NAME)
        {
            tag.merge_from(&Tag::Compound(vec![(
                "CustomName".into(),
                name.tag().clone(),
            )]));
        }
        if op
            || !matches!(
                self.entity_type,
                types::COMMAND_BLOCK_MINECART | types::SPAWNER_MINECART | types::FALLING_BLOCK
            )
        {
            tag.merge_from(&Tag::Compound(
                self.data
                    .iter()
                    .filter(|(key, _)| !matches!(key.as_str(), "UUID" | "id" | "Passengers"))
                    .cloned()
                    .collect(),
            ));
        }
        let at = saved_position(&tag).unwrap_or(at);
        let Ok(Some(entity)) = prepare_nonmob(world, &tag, at) else {
            return false;
        };
        world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::SpawnEgg)
            >= 0
    }
}

/// 物品是刷怪蛋（官方 `SpawnEggItem` 类）时，读出它要生成什么。`entity_data` 被补丁删掉时
/// `entity_type` 为 `None`（官方 `getType` 返回 null）。
///
/// For a spawn egg (vanilla `SpawnEggItem`), what it spawns. `None` inside when the patch
/// removed `entity_data` (vanilla `getType` returns null).
pub(crate) fn egg_of(item: i32, stack: Option<&ItemStack>) -> Option<Option<Egg>> {
    if !crate::dispense::is_spawn_egg(item) {
        return None;
    }
    let patch = stack.map(ItemStack::patch).unwrap_or_default();
    let Some(ComponentValue::EntityData(data)) =
        defaults::resolve(item, &patch, kinds::ENTITY_DATA)
    else {
        return Some(None);
    };
    Some(Some(Egg {
        entity_type: data.kind,
        data: data.tag.clone(),
        item,
        patch,
    }))
}

/// `SpawnEggItem.useOn`。物品不是刷怪蛋时 `PASS`。
///
/// `SpawnEggItem.useOn`; `PASS` when the item is not a spawn egg.
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    match egg_of(ctx.item, ctx.stack) {
        None => InteractionResult::Pass,
        Some(egg) => use_egg(world, ctx, egg),
    }
}

/// `spawnMob` 成功之后：`itemStack.consume(1, user)`（生存模式减一个），再
/// `level.gameEvent(user, ENTITY_PLACE, pos)`。
///
/// After a successful `spawnMob`: `itemStack.consume(1, user)` (shrink in survival), then
/// `level.gameEvent(user, ENTITY_PLACE, pos)`.
fn spawned(world: &mut World, actor: &Actor, pos: BlockPos) -> InteractionResult {
    world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
    world.game_event(
        GameEvent::EntityPlace,
        Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ),
        EventContext::for_actor(actor, None),
    );
    InteractionResult::Success
}

/// 刷怪笼改了实体之后：`level.gameEvent(player, BLOCK_CHANGE, pos)`，再
/// `itemStack.shrink(1)`（生存模式减一个）。
///
/// After a spawner took the egg: `level.gameEvent(player, BLOCK_CHANGE, pos)`, then
/// `itemStack.shrink(1)` (one fewer in survival).
fn spawner_changed(world: &mut World, actor: &Actor, pos: BlockPos) -> InteractionResult {
    world.game_event(
        GameEvent::BlockChange,
        Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ),
        EventContext::for_actor(actor, None),
    );
    world.set_item_exchange(crate::item_exchange::ItemExchange::Shrink);
    InteractionResult::Success
}

/// 官方 `SpawnEggItem.use`：对着空气用时从眼睛看出去，只停在流体源头上。没碰到方块是
/// `PASS`；`getType` 为空或者 `canSpawn` 不过是 `FAIL`；碰到的不是流体方块是 `PASS`；
/// `level.mayInteract(player, pos)`（出生点保护和世界边界）不过是 `FAIL`；否则在那一格按
/// `(false, false)` 生成（不往下找落脚处）。物品不是刷怪蛋时返回 `None`。`mayUseItemAt`
/// 和水桶一样按真处理。
///
/// Official `SpawnEggItem.use`: used in the air it looks from the eyes and stops only on
/// fluid sources. No block hit is `PASS`; a null `getType` or a failed `canSpawn` is
/// `FAIL`; a hit that is not a liquid block is `PASS`; failing
/// `level.mayInteract(player, pos)` (spawn protection and the world border) is `FAIL`;
/// otherwise the mob spawns in that cell with `(false, false)` (no search for footing).
/// `None` when the item is not a spawn egg. `mayUseItemAt` is taken as true, as for
/// buckets.
pub(crate) fn use_in_air(
    world: &mut World,
    actor: &Actor,
    hand: Hand,
    stack: Option<&ItemStack>,
) -> Option<InteractionResult> {
    let egg = egg_of(actor.item_in(hand), stack)?;
    let (from, to) = actor.view_segment();
    let Some(hit) = world.clip(from, to, ClipFluid::SourceOnly, actor.main_hand) else {
        return Some(InteractionResult::Pass);
    };
    let Some(egg) = egg else {
        return Some(InteractionResult::Fail);
    };
    if egg.mob().is_some_and(|kind| !Egg::can_spawn(kind, world)) {
        return Some(InteractionResult::Fail);
    }
    let pos = hit.pos;
    if !world.block_state(pos).is_a(BlockAncestor::LiquidBlock) {
        return Some(InteractionResult::Pass);
    }
    if !world.player_may_interact(actor.uid, pos) {
        return Some(InteractionResult::Fail);
    }
    if !egg.spawn(world, actor.uid, pos, false, false) {
        return Some(InteractionResult::Fail);
    }
    Some(spawned(world, actor, pos))
}

/// 官方 `SpawnEggItem.useOn`：`getType` 为空或者 `canSpawn` 不过是 `FAIL`；点到刷怪笼改它
/// 的实体；否则 `spawnMob`，成功时消耗一个物品并发 `ENTITY_PLACE`。
///
/// Vanilla's `SpawnEggItem.useOn`: a null `getType` or a failed `canSpawn` is `FAIL`; a
/// spawner gets its entity rewritten; otherwise `spawnMob` consumes one item and posts
/// `ENTITY_PLACE` on success.
pub(super) fn use_egg(world: &mut World, ctx: &UseContext, egg: Option<Egg>) -> InteractionResult {
    let Some(egg) = egg else {
        return InteractionResult::Fail;
    };
    let kind = egg.mob();
    if kind.is_some_and(|kind| !Egg::can_spawn(kind, world)) {
        return InteractionResult::Fail;
    }
    let clicked = ctx.clicked_pos();
    let face = ctx.clicked_face();
    let state = world.block_state(clicked);
    let trial = state.is(mc_bamboo_data::blocks::TRIAL_SPAWNER);
    if trial || world.block_entity::<SpawnerBlockEntity>(clicked).is_some() {
        let Some(name) = mc_bamboo_data::registries::entity_type::name_of(egg.entity_type) else {
            return InteractionResult::Fail;
        };
        if !world.block_game_rules().spawner_blocks_work {
            world.push_effect(crate::level::Effect::SpawnerDisabled);
            return InteractionResult::Fail;
        }
        let patch = (!egg.data.is_empty() && world.level().player_is_op(ctx.actor.uid))
            .then_some(Tag::Compound(egg.data));
        if trial {
            let _ = world.with_block_entity::<TrialSpawnerBlockEntity, _>(clicked, |spawner, _| {
                spawner.override_entity_data(name, patch.as_ref());
            });
            let inactive = state.with(TRIAL_SPAWNER_STATE, TrialSpawnerState::Inactive);
            world.set_block_and_update(clicked, inactive);
        } else {
            let _ = world.with_block_entity::<SpawnerBlockEntity, _>(clicked, |spawner, world| {
                if let Some(data) = patch {
                    spawner.set_entity_data(name, &data, world);
                } else {
                    spawner.set_entity_name(name, world);
                }
            });
        }
        return spawner_changed(world, ctx.actor, clicked);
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
    if !egg.spawn(world, ctx.actor.uid, spawn_pos, true, offset_more) {
        return InteractionResult::Fail;
    }
    spawned(world, ctx.actor, spawn_pos)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::{
        BlockState, BlockTicks,
        context::BlockHit,
        testing::{TestLevel, actor_holding, top_hit},
    };

    fn cow_egg() -> Option<Egg> {
        egg_of(items::COW_SPAWN_EGG, None).expect("牛的刷怪蛋")
    }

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
            let result = use_egg(&mut world, &ctx, cow_egg());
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
                use_egg(&mut world, &ctx, cow_egg()),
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
            use_egg(&mut world, &ctx, cow_egg()),
            InteractionResult::Success
        );
        let ids = level.entities().ids();
        assert_eq!(ids.len(), 1, "水方块上生成一头牛");
        assert_eq!(
            level.entities().public_at(ids[0]).unwrap().position,
            Vec3::new(0.5, 64.0, 0.5)
        );
    }

    /// 物品堆补上 `entity_data` / `custom_name` 后的刷怪蛋。
    fn egg_stack(
        item: i32,
        data: Option<(i32, Vec<(String, mc_bamboo_nbt::Tag)>)>,
        name: Option<&str>,
    ) -> ItemStack {
        use mc_bamboo_protocol::components::{ComponentPatch, PatchEntry, TypedEntityData};
        let mut patch = ComponentPatch::new();
        match data {
            Some((kind, tag)) => patch.put(
                kinds::ENTITY_DATA,
                PatchEntry::Set(ComponentValue::EntityData(TypedEntityData { kind, tag })),
            ),
            None => patch.put(kinds::ENTITY_DATA, PatchEntry::Removed),
        }
        if let Some(name) = name {
            patch.put(
                kinds::CUSTOM_NAME,
                PatchEntry::Set(ComponentValue::CustomName(
                    mc_bamboo_protocol::text::Component::text(name),
                )),
            );
        }
        let mut stack = ItemStack::new(item, 3);
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
        stack
    }

    #[test]
    fn spawner_egg_only_merges_operator_data_and_preserves_the_current_spawn() {
        use crate::archive::tag::{field, string_or};
        use mc_bamboo_data::registries::entity_type;
        use mc_bamboo_nbt::{parse_snbt, parse_snbt_compound};

        let pos = BlockPos::new(3, 64, 5);
        let stack = egg_stack(
            items::PIG_SPAWN_EGG,
            Some((
                entity_type::COW,
                parse_snbt_compound("{Age:-42,Brain:{memories:{new:3,update:2}}}").unwrap(),
            )),
            Some("egg"),
        );
        let old = parse_snbt("{Delay:17s,SpawnData:{entity:{id:pig,Brain:{memories:{old:1,update:1}}},equipment:{slot_drop_chances:0.5f}}}").unwrap();
        for op in [false, true] {
            let mut actor = actor_holding(stack.item);
            actor.prevents_block_drops = !op;
            let mut level = TestLevel::new();
            level.operator = op.then_some(actor.uid);
            level.set(pos, BlockState(blocks::SPAWNER));
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_entity(Box::new(SpawnerBlockEntity::read(pos, &old)));
            let mut ctx = UseContext::new(&actor, Hand::Main, top_hit(pos));
            ctx.stack = Some(&stack);
            assert_eq!(use_on(&mut world, &ctx), InteractionResult::Success);
            let saved = Tag::Compound(
                world
                    .block_entity::<SpawnerBlockEntity>(pos)
                    .unwrap()
                    .additional(),
            );
            assert_eq!(field(&saved, "Delay"), Some(&Tag::Short(17)));
            let spawn = field(&saved, "SpawnData").unwrap();
            assert_eq!(
                field(spawn, "equipment"),
                field(field(&old, "SpawnData").unwrap(), "equipment")
            );
            let entity = field(spawn, "entity").unwrap();
            assert_eq!(string_or(entity, "id"), Some("minecraft:cow"));
            assert_eq!(field(entity, "CustomName"), None);
            assert_eq!(field(entity, "Age"), op.then_some(&Tag::Int(-42)));
            let expected = if op {
                "{memories:{old:1,update:2,new:3}}"
            } else {
                "{memories:{old:1,update:1}}"
            };
            assert_eq!(field(entity, "Brain"), Some(&parse_snbt(expected).unwrap()));
        }
    }

    #[test]
    fn spawner_egg_operator_data_replaces_both_trial_configs() {
        use crate::behaviour::trial_spawner::TrialSpawner;
        use mc_bamboo_data::registries::entity_type;

        let pos = BlockPos::new(3, 64, 5);
        let stack = egg_stack(
            items::PIG_SPAWN_EGG,
            Some((
                entity_type::OAK_BOAT,
                vec![("Invulnerable".into(), Tag::Byte(1))],
            )),
            None,
        );
        let actor = actor_holding(stack.item);
        let mut level = TestLevel::new();
        level.operator = Some(actor.uid);
        level.set(pos, BlockState(blocks::TRIAL_SPAWNER).default_state());
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block_entity(Box::new(TrialSpawnerBlockEntity::new(
            pos,
            TrialSpawner::default(),
        )));
        let mut ctx = UseContext::new(&actor, Hand::Main, top_hit(pos));
        ctx.stack = Some(&stack);
        assert_eq!(use_on(&mut world, &ctx), InteractionResult::Success);
        let config = &world
            .block_entity::<TrialSpawnerBlockEntity>(pos)
            .unwrap()
            .trial_spawner()
            .config;
        for mode in [&config.normal, &config.ominous] {
            assert_eq!(mode.spawn_potentials.len(), 1);
            assert_eq!(
                mode.spawn_potentials[0].data,
                mc_bamboo_nbt::parse_snbt("{entity:{id:'minecraft:oak_boat',Invulnerable:1b}}")
                    .unwrap()
            );
        }
    }

    /// 点石头顶面用一枚刷怪蛋，返回结果、生成的实体、感测体收到的事件和用掉的世界随机数。
    fn use_stack_on_stone(
        stack: &ItemStack,
    ) -> (
        InteractionResult,
        Vec<crate::entity::Entity>,
        Option<(crate::game_event::GameEvent, Vec3)>,
        bool,
    ) {
        let stone = BlockPos::new(0, 63, 0);
        let sensor = BlockPos::new(0, 64, 3);
        let mut level = TestLevel::new();
        level.set(stone, BlockState(blocks::STONE));
        level.set(sensor, BlockState(blocks::SCULK_SENSOR).default_state());
        let actor = actor_holding(stack.item);
        let mut ticks = BlockTicks::default();
        let (result, event, one_draw) = {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_entity(crate::behaviour::misc::sculk_entity::create_block_entity(
                sensor, false,
            ));
            world.tick_block_entities();
            // 只取朝向那一次 `nextFloat`：和单独取一次的副本对得上。
            // Only the yaw `nextFloat` is drawn: matches a copy that draws once.
            let expected = world.random().clone();
            let _ = expected.next_float();
            let mut ctx = UseContext::new(&actor, Hand::Main, top_hit(stone));
            ctx.stack = Some(stack);
            let result = use_on(&mut world, &ctx);
            let one_draw = world.random().next_long() == expected.next_long();
            let event = world
                .with_block_entity::<crate::behaviour::misc::sculk_entity::SculkSensorEntity, _>(
                    sensor,
                    |entity, _| entity.candidate(),
                )
                .flatten()
                .map(|(kind, position, _)| (kind, position));
            let _ = world.into_effects();
            (result, event, one_draw)
        };
        let entities = level.entities().iter().collect();
        (result, entities, event, one_draw)
    }

    /// 猪刷怪蛋的 `entity_data` 改成盔甲架：照组件生成盔甲架，载入组件里的 `Small`，
    /// 套上物品名字。盔甲架不是 `Mob`，不跑 `finalizeSpawn`，只取朝向那一次世界随机数；
    /// 成功后在落点发 `ENTITY_PLACE`。
    ///
    /// A pig egg whose `entity_data` names an armour stand spawns that stand, loads `Small`
    /// and takes the item name. Armour stands are not `Mob`s: no `finalizeSpawn`, only the
    /// yaw draw from the level random; `ENTITY_PLACE` fires at the spawn cell.
    #[test]
    fn an_egg_spawns_the_type_in_its_entity_data() {
        let stack = egg_stack(
            items::PIG_SPAWN_EGG,
            Some((
                mc_bamboo_data::registries::entity_type::ARMOR_STAND,
                vec![("Small".to_owned(), mc_bamboo_nbt::Tag::Byte(1))],
            )),
            Some("Statue"),
        );
        let (result, entities, event, one_draw) = use_stack_on_stone(&stack);
        assert_eq!(result, InteractionResult::Success);
        assert_eq!(entities.len(), 1, "只生成一个盔甲架");
        let mob = entities[0].kind.mob().expect("盔甲架");
        assert_eq!(mob.mob_type, MobType::ArmorStand);
        assert!(mob.armor_stand.is_small(), "Small 被载入");
        assert!(mob.custom_name.is_some(), "物品名字套上");
        assert_eq!(entities[0].position, Vec3::new(0.5, 64.0, 0.5));
        assert!(one_draw, "盔甲架不跑 finalizeSpawn");
        assert_eq!(
            event,
            Some((
                crate::game_event::GameEvent::EntityPlace,
                Vec3::new(0.5, 64.5, 0.5)
            ))
        );
    }

    /// `EntityType.spawn` 在 `finalizeSpawn` 之后跑 `appendComponentsConfig` →
    /// `applyComponentsFromItemStack`：羊蛋上的 `sheep/color` 盖过 `finalizeSpawn` 抽的颜色，
    /// 青蛙蛋上的 `frog/variant` 盖过群系给的品种，`custom_data` 进实体的 `data`。
    ///
    /// `EntityType.spawn` runs `appendComponentsConfig` → `applyComponentsFromItemStack` after
    /// `finalizeSpawn`: a sheep egg's `sheep/color` overrides the rolled colour, a frog egg's
    /// `frog/variant` overrides the biome's, and `custom_data` lands in the entity's `data`.
    #[test]
    fn an_egg_applies_its_variant_components() {
        use mc_bamboo_protocol::components::{ComponentPatch, PatchEntry};
        let with = |item: i32, extra: &[(i32, ComponentValue)]| {
            let mut stack = egg_stack(item, None, None);
            let mut patch = ComponentPatch::new();
            for (kind, value) in extra {
                patch.put(*kind, PatchEntry::Set(value.clone()));
            }
            let (added, removed) = patch.to_opaque();
            stack.added = added;
            stack.removed = removed;
            stack
        };
        let red = 14;
        let sheep = with(
            items::SHEEP_SPAWN_EGG,
            &[(kinds::SHEEP_COLOR, ComponentValue::SheepColor(red))],
        );
        let (result, entities, _, _) = use_stack_on_stone(&sheep);
        assert_eq!(result, InteractionResult::Success);
        let mob = entities[0].kind.mob().expect("羊");
        assert_eq!(mob.mob_type, MobType::Sheep);
        assert_eq!(
            crate::entity::mob::sheep::color(mob),
            mc_bamboo_core::sign::DyeColor::from_id(red)
        );
        let cold = crate::entity::mob::frog::variant_id("cold").expect("cold");
        let data = vec![(
            "marker".to_owned(),
            mc_bamboo_nbt::Tag::String("from the egg".to_owned()),
        )];
        let frog = with(
            items::FROG_SPAWN_EGG,
            &[
                (kinds::FROG_VARIANT, ComponentValue::FrogVariant(cold)),
                (kinds::CUSTOM_DATA, ComponentValue::CustomData(data)),
            ],
        );
        let (result, entities, _, _) = use_stack_on_stone(&frog);
        assert_eq!(result, InteractionResult::Success);
        let mob = entities[0].kind.mob().expect("青蛙");
        assert_eq!(mob.frog.variant, cold);
        assert!(
            mob.passthrough.iter().any(|(key, _)| key == "data"),
            "custom_data 进实体的 data"
        );
    }

    /// `entity_data` 被补丁删掉时 `getType` 为空，`useOn` 直接 `FAIL`，什么都不生成。
    ///
    /// With `entity_data` removed by the patch `getType` is null: `useOn` fails outright.
    #[test]
    fn an_egg_without_entity_data_fails() {
        let stack = egg_stack(items::COW_SPAWN_EGG, None, None);
        let (result, entities, event, _) = use_stack_on_stone(&stack);
        assert_eq!(result, InteractionResult::Fail);
        assert!(entities.is_empty());
        assert_eq!(event, None);
    }

    /// 不在旧白名单里的海豚刷怪蛋：对着水面用，按缺省的 `entity_data` 在水里生成海豚。
    ///
    /// The dolphin egg, missing from the old whitelist, spawns a dolphin in water through
    /// its default `entity_data`.
    #[test]
    fn a_dolphin_egg_spawns_at_the_water_surface() {
        let mut level = TestLevel::new();
        for y in 60..=64 {
            level.set(
                BlockPos::new(0, y, 0),
                BlockState(blocks::WATER).default_state(),
            );
        }
        let mut actor = actor_holding(items::DOLPHIN_SPAWN_EGG);
        actor.position = Vec3::new(0.5, 65.0, 0.5);
        actor.pitch = 90.0;
        let stack = ItemStack::new(items::DOLPHIN_SPAWN_EGG, 1);
        let mut ticks = BlockTicks::default();
        let outcome =
            crate::use_item_with_stack(&mut level, &mut ticks, &actor, Hand::Main, &stack);
        assert_eq!(outcome.result, InteractionResult::Success);
        let entities: Vec<_> = level.entities().iter().collect();
        assert_eq!(entities.len(), 1);
        assert_eq!(
            entities[0].kind.mob().map(|mob| mob.mob_type),
            Some(MobType::Dolphin)
        );
        assert_eq!(entities[0].position, Vec3::new(0.5, 64.0, 0.5));
    }

    /// 铜傀儡刷怪蛋：`CopperGolem.finalizeSpawn` 先在实体位置报一声
    /// `entity.copper_golem.spawn`（中性、音量音高 1），只报这一次。
    ///
    /// A copper golem egg: `CopperGolem.finalizeSpawn` plays `entity.copper_golem.spawn`
    /// once at the entity position (neutral, volume and pitch 1).
    #[test]
    fn a_copper_golem_egg_announces_the_golem() {
        use mc_bamboo_data::sounds::{self, sound_event};

        use crate::level::Effect;
        let stone = BlockPos::new(0, 63, 0);
        let mut level = TestLevel::new();
        level.set(stone, BlockState(blocks::STONE));
        let actor = actor_holding(items::COPPER_GOLEM_SPAWN_EGG);
        let stack = ItemStack::new(items::COPPER_GOLEM_SPAWN_EGG, 1);
        let mut ticks = BlockTicks::default();
        let effects = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut ctx = UseContext::new(&actor, Hand::Main, top_hit(stone));
            ctx.stack = Some(&stack);
            assert_eq!(use_on(&mut world, &ctx), InteractionResult::Success);
            world.into_effects()
        };
        let spawn = i32::from(sound_event("minecraft:entity.copper_golem.spawn"));
        let played: Vec<_> = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Sound { sound, .. } if *sound == spawn))
            .collect();
        assert_eq!(
            played,
            [&Effect::Sound {
                sound: spawn,
                source: sounds::NEUTRAL,
                x: 0.5,
                y: 64.0,
                z: 0.5,
                volume: 1.0,
                pitch: 1.0,
                except_initiator: false,
                seed: None,
            }]
        );
        let entities: Vec<_> = level.entities().iter().collect();
        assert_eq!(
            entities[0].kind.mob().map(|mob| mob.mob_type),
            Some(MobType::CopperGolem)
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
