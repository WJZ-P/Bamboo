//! `BlockTransformer.transformBlock`：斧子、锄头、锹右键时按数据驱动的规则改方块。
//!
//! 未改动的世界直接读静态表，包覆盖时读冻结的规则。两者共用相同的掉落和写入顺序。
//! Static and pack-defined rules share the same loot and block write order.

use mc_bamboo_core::{BlockPos, Hand};
use mc_bamboo_data::{
    BlockAncestor, BlockPredicate, BlockTransformer, StateProvider, StateRule, block_transformers,
    blocks, keyed,
    registries::data_component_type::BLOCK_TRANSFORMER,
    sounds,
    transformer::{Predicate, Provider, StateTest},
    variant::SoundRef,
};
use mc_bamboo_protocol::{
    components::cursor::{Cursor, Registry},
    item::ItemStack,
};

use crate::{
    behaviour::{common::item_of, machines::chest::connected_direction},
    context::UseContext,
    interact::InteractionResult,
    state::{BlockState, CHEST_TYPE, ChestType},
    world::{UPDATE_ALL_IMMEDIATE, World},
};

/// `Item.useOn` 的补丁已经是世界 ID，物品默认值仍指向核心表。
/// Patches hold world ids, whereas item defaults still point into the core table.
pub(super) fn transform_block(
    world: &mut World,
    default: Option<&BlockTransformer>,
    ctx: &UseContext,
) -> InteractionResult {
    let mut core = default;
    let mut selected = None;
    if let Some(stack) = ctx.stack {
        if stack.removed.contains(&BLOCK_TRANSFORMER) {
            return InteractionResult::Pass;
        }
        if let Some((_, bytes)) = stack.added.iter().find(|(id, _)| *id == BLOCK_TRANSFORMER) {
            let mut cursor = Cursor::new(bytes);
            let Ok(id) = cursor.registry_id(Registry::BLOCK_TRANSFORMER) else {
                return InteractionResult::Pass;
            };
            if !cursor.remaining().is_empty() {
                return InteractionResult::Pass;
            }
            selected = Some(id);
        }
    }
    if (core.is_none() && selected.is_none()) || has_blocking_item_use_intent(ctx) {
        return InteractionResult::Pass;
    }
    let pos = ctx.clicked_pos();
    let face = ctx.clicked_face().id();
    if keyed::changed(keyed::BLOCK_TRANSFORMER) {
        let Some(id) = selected.or_else(|| keyed::id(keyed::BLOCK_TRANSFORMER, core?.name)) else {
            return InteractionResult::Pass;
        };
        return keyed::with_transformer(id, |entries| {
            for entry in entries {
                if entry.disallowed_faces & (1 << face) == 0
                    && let Some(state) = sample(&entry.provider, world, pos)
                {
                    return apply(
                        world,
                        ctx,
                        state,
                        Action {
                            update_from_neighbors: entry.update_from_neighbors,
                            consume_on_use: entry.consume_on_use,
                            item_damage_per_use: entry.item_damage_per_use,
                            particle: entry.particle,
                            copper_chest: entry.copper_chest,
                            loot: entry.loot.as_deref(),
                            clicked_face: entry.clicked_face,
                            sound: entry.sound.as_ref().map(Sound::Pack),
                        },
                    );
                }
            }
            InteractionResult::Pass
        })
        .unwrap_or(InteractionResult::Pass);
    }
    if let Some(id) = selected {
        core = [
            &block_transformers::AXE,
            &block_transformers::HOE,
            &block_transformers::SHOVEL,
        ]
        .into_iter()
        .find(|entry| {
            keyed::core_keys(keyed::BLOCK_TRANSFORMER).get(id as usize) == Some(&entry.name)
        });
    }
    let Some(transformer) = core else {
        return InteractionResult::Pass;
    };
    let found = transformer
        .transforms
        .iter()
        .filter(|transform| !transform.disallowed_faces.contains(&face))
        .find_map(|transform| Some((transform, optional_state(&transform.provider, world, pos)?)));
    let Some((entry, state)) = found else {
        return InteractionResult::Pass;
    };
    let roots = transformer.name == block_transformers::HOE.name
        && world.block_state(pos).is(blocks::ROOTED_DIRT);
    apply(
        world,
        ctx,
        state,
        Action {
            update_from_neighbors: entry.update_from_neighbors,
            consume_on_use: entry.consume_on_use,
            item_damage_per_use: entry.item_damage_per_use,
            particle: entry.particle,
            copper_chest: entry.copper_chest,
            loot: roots.then_some("minecraft:till/rooted_dirt"),
            clicked_face: roots,
            sound: entry.sound.map(Sound::Core),
        },
    )
}

enum Sound<'a> {
    Core(u16),
    Pack(&'a SoundRef),
}

struct Action<'a> {
    update_from_neighbors: bool,
    consume_on_use: bool,
    item_damage_per_use: i32,
    particle: i32,
    copper_chest: bool,
    loot: Option<&'a str>,
    clicked_face: bool,
    sound: Option<Sound<'a>>,
}

fn apply(
    world: &mut World,
    ctx: &UseContext,
    state: BlockState,
    transform: Action,
) -> InteractionResult {
    let pos = ctx.clicked_pos();
    let old = world.block_state(pos);
    let state = if transform.update_from_neighbors {
        world.update_from_neighbour_shapes(state, pos)
    } else {
        state
    };
    // 掉落条件读取变换前的方块和扣耐久前的物品。
    // Loot conditions see the old state and the tool before durability is spent.
    if let Some(table) = transform.loot {
        let default = ItemStack::new(ctx.item, 1);
        let stacks = world.level_mut().interact_loot(
            pos,
            old,
            table,
            ctx.actor.uid,
            ctx.stack.unwrap_or(&default),
        );
        for stack in stacks {
            if transform.clicked_face {
                world.pop_resource_from_face(pos, ctx.clicked_face(), stack);
            } else {
                world.pop_resource(pos, stack);
            }
        }
    }
    crate::durability::pay_for_transform(
        world,
        ctx,
        transform.consume_on_use,
        transform.item_damage_per_use,
    );
    world.set_block(pos, state, UPDATE_ALL_IMMEDIATE);
    // `transformBlock`：写方块之后按这一项配的音效和粒子出声，都跳过动手的玩家。
    match transform.sound {
        Some(Sound::Core(sound)) => world.play_block_sound_except(pos, sound, 1.0, 1.0),
        Some(Sound::Pack(SoundRef::Registered(name))) => {
            world.play_block_sound_except(pos, sounds::sound_event(name), 1.0, 1.0)
        }
        Some(Sound::Pack(SoundRef::Inline { id, range })) => {
            world.push_effect(crate::level::Effect::InlineSound {
                id: id.clone(),
                range: *range,
                position: crate::world::block_center_public(pos),
                source: sounds::BLOCKS,
                volume: 1.0,
                pitch: 1.0,
                except_initiator: true,
            })
        }
        None => {}
    }
    if transform.particle != 0 {
        world.level_event_except(transform.particle, pos, 0);
    }
    // 粒子之后 `gameEvent(BLOCK_CHANGE, pos, Context.of(player, newState))`。
    let context = crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(state));
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        context,
    );
    // `transformType == COPPER_CHEST`：涂蜡和刮削也给大箱子的另一半发 `BLOCK_CHANGE`（状态在
    // 写入后重读），再把粒子发过去。
    //
    // `transformType == COPPER_CHEST`: waxing and scraping also emit `BLOCK_CHANGE` for the
    // other half of a double chest (state read after the write), then send it the particle.
    if transform.copper_chest
        && old.is_a(BlockAncestor::CopperChestBlock)
        && old.get(CHEST_TYPE) != ChestType::Single
    {
        let neighbor = pos.relative(connected_direction(old));
        let neighbor_state = world.block_state(neighbor);
        let context =
            crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(neighbor_state));
        world.game_event(
            crate::game_event::GameEvent::BlockChange,
            crate::world::block_center_public(neighbor),
            context,
        );
        if transform.particle != 0 {
            world.level_event_except(transform.particle, neighbor, 0);
        }
    }
    InteractionResult::Success
}

/// `playerHasBlockingItemUseIntent`：副手拿着盾、没有蹲下时，主手的右键是举盾。
fn has_blocking_item_use_intent(ctx: &UseContext) -> bool {
    ctx.hand == Hand::Main
        && item_of(ctx.actor.off_hand).is_some_and(|item| item.blocks_attacks)
        && !ctx.is_secondary_use_active()
}

fn sample(provider: &Provider, world: &World, pos: BlockPos) -> Option<BlockState> {
    match provider {
        Provider::Simple(id) => Some(BlockState(*id)),
        Provider::Named(source) => sample(source, world, pos),
        Provider::Noise(noise) => {
            let (state, seed) = noise.0.sample(pos, world.random().seed());
            world.random().set_seed_raw(seed);
            state.map(BlockState)
        }
        Provider::RandomizedInt {
            source,
            property,
            min,
            max,
            uniform,
        } => {
            let state = sample(source, world, pos)?;
            let value = if *uniform {
                world.random().next_int_between_inclusive(*min, *max)
            } else {
                *min
            };
            let def = state
                .block()
                .properties
                .iter()
                .find(|def| def.name == property)?;
            let text = def.values.iter().find(|s| s.parse::<i32>() == Ok(value))?;
            state.try_with_text(property, text)
        }
        Provider::Rotated(source, direction) => {
            use mc_bamboo_core::{Axis, Direction};
            let direction =
                direction.unwrap_or_else(|| Direction::ALL[world.random().next_int(6) as usize]);
            let mut state = sample(source, world, pos)?;
            let axis = match direction.axis() {
                Axis::X => "x",
                Axis::Y => "y",
                Axis::Z => "z",
            };
            state = state.try_with_text("axis", axis).unwrap_or(state);
            Some(
                state
                    .try_with_text("facing", direction.name())
                    .unwrap_or(state),
            )
        }
        Provider::CopyProperties(source) => {
            let old = world.block_state(pos);
            Some(
                sample(source, world, pos)
                    .unwrap_or(old)
                    .with_properties_of(old),
            )
        }
        Provider::RuleBased { rules, fallback } => rules
            .iter()
            .filter(|(predicate, _)| matches_rule(predicate, world, pos))
            .find_map(|(_, provider)| sample(provider, world, pos))
            .or_else(|| sample(fallback.as_deref()?, world, pos)),
        Provider::Weighted { entries, total } => {
            let mut selection = world.random().next_int(*total);
            for &(weight, state) in entries {
                selection -= weight;
                if selection < 0 {
                    return Some(BlockState(state));
                }
            }
            None
        }
        Provider::RandomBlock(set) => {
            let id =
                set.random_element("minecraft:block", |bound| world.random().next_int(bound))?;
            Some(BlockState(blocks::BLOCKS.get(id as usize)?.default_state))
        }
    }
}

fn matches_rule(predicate: &Predicate, world: &World, pos: BlockPos) -> bool {
    match predicate {
        Predicate::All(parts) => parts.iter().all(|part| matches_rule(part, world, pos)),
        Predicate::Any(parts) => parts.iter().any(|part| matches_rule(part, world, pos)),
        Predicate::Not(part) => !matches_rule(part, world, pos),
        Predicate::At(offset, test) => {
            let target = offset_of(pos, *offset);
            match test {
                StateTest::InsideWorldBounds => world.is_in_world_bounds(target),
                StateTest::Blocks(set) => set.contains(
                    "minecraft:block",
                    world.block_state(target).block_id() as i32,
                ),
                StateTest::Fluids(set) => {
                    set.contains("minecraft:fluid", world.block_state(target).fluid().fluid())
                }
                StateTest::Solid => world.block_state(target).is_solid(),
                StateTest::Replaceable => world.block_state(target).is_replaceable(),
                StateTest::Unobstructed => world.is_unobstructed(
                    world.block_state(target),
                    target,
                    crate::shape::CollisionContext::Empty,
                ),
            }
        }
    }
}

/// `BlockStateProvider.getOptionalState`：只有按规则选的提供器会什么也不给。
fn optional_state(provider: &StateProvider, world: &World, pos: BlockPos) -> Option<BlockState> {
    match provider {
        StateProvider::RuleBased { rules, fallback } => rule_based(rules, *fallback, world, pos),
        _ => Some(state_of(provider, world, pos)),
    }
}

/// `BlockStateProvider.getState`。
fn state_of(provider: &StateProvider, world: &World, pos: BlockPos) -> BlockState {
    match provider {
        StateProvider::Simple(state) => BlockState(*state),
        StateProvider::CopyProperties(source) => {
            state_of(source, world, pos).with_properties_of(world.block_state(pos))
        }
        StateProvider::RuleBased { .. } => {
            optional_state(provider, world, pos).unwrap_or_else(|| world.block_state(pos))
        }
    }
}

/// `RuleBasedStateProvider.getOptionalState`：成立的规则给不出状态时接着试下一条。
fn rule_based(
    rules: &[StateRule],
    fallback: Option<&StateProvider>,
    world: &World,
    pos: BlockPos,
) -> Option<BlockState> {
    rules
        .iter()
        .filter(|rule| test(&rule.if_true, world, pos))
        .find_map(|rule| optional_state(&rule.then, world, pos))
        .or_else(|| optional_state(fallback?, world, pos))
}

/// `BlockPredicate.test`。
fn test(predicate: &BlockPredicate, world: &World, pos: BlockPos) -> bool {
    match predicate {
        BlockPredicate::MatchingBlocks { offset, blocks } => {
            let id = world.block_state(offset_of(pos, *offset)).block_id();
            blocks.iter().any(|&block| block as usize == id)
        }
        BlockPredicate::MatchingBlockTag { offset, tag } => {
            world.block_state(offset_of(pos, *offset)).is_tagged(*tag)
        }
        BlockPredicate::AllOf(predicates) => predicates.iter().all(|part| test(part, world, pos)),
    }
}

fn offset_of(pos: BlockPos, [dx, dy, dz]: [i32; 3]) -> BlockPos {
    pos.offset(dx, dy, dz)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{Axis, BlockPos, Direction};
    use mc_bamboo_data::{blocks, items};

    use crate::{
        BlockHit, InteractionResult,
        state::{AXIS, BlockState, DOUBLE_BLOCK_HALF, DoubleBlockHalf, MOISTURE, WATERLOGGED},
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn side_hit(pos: BlockPos, face: Direction) -> BlockHit {
        BlockHit {
            face,
            ..top_hit(pos)
        }
    }

    #[test]
    fn an_axe_strips_a_log_and_keeps_its_axis() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::OAK_LOG).with(AXIS, Axis::X));
        let outcome = use_item(&mut level, &actor_holding(items::IRON_AXE), top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(
            level.get(POS),
            BlockState(blocks::STRIPPED_OAK_LOG).with(AXIS, Axis::X)
        );
    }

    #[test]
    fn an_axe_scrapes_and_unwaxes_copper() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::EXPOSED_COPPER));
        use_item(&mut level, &actor_holding(items::STONE_AXE), top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::COPPER_BLOCK));

        level.set(
            POS,
            BlockState(blocks::WAXED_CUT_COPPER_SLAB).with(WATERLOGGED, true),
        );
        use_item(&mut level, &actor_holding(items::STONE_AXE), top_hit(POS));
        assert_eq!(
            level.get(POS),
            BlockState(blocks::CUT_COPPER_SLAB).with(WATERLOGGED, true)
        );
    }

    #[test]
    fn scraping_one_half_of_a_door_changes_the_other_half_too() {
        let mut level = TestLevel::new();
        let lower = BlockState(blocks::WEATHERED_COPPER_DOOR);
        level.set(POS.below(), BlockState(blocks::STONE));
        level.set(POS, lower);
        level.set(
            POS.above(),
            lower.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
        );
        // 不蹲着时铜门自己接住右键，开门。
        let mut actor = actor_holding(items::GOLDEN_AXE);
        actor.secondary_use = true;
        use_item(&mut level, &actor, top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::EXPOSED_COPPER_DOOR));
        assert_eq!(
            level.get(POS.above()),
            BlockState(blocks::EXPOSED_COPPER_DOOR).with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper)
        );
    }

    #[test]
    fn a_shovel_makes_a_path_only_from_above_with_air_on_top() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::GRASS_BLOCK));
        let below = use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            side_hit(POS, Direction::Down),
        );
        assert_eq!(below.result, InteractionResult::Pass);
        level.set(POS.above(), BlockState(blocks::STONE));
        use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            top_hit(POS),
        );
        assert!(level.get(POS).is(blocks::GRASS_BLOCK));

        level.set(POS.above(), BlockState::AIR);
        let side = use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            side_hit(POS, Direction::North),
        );
        assert_eq!(side.result, InteractionResult::Success);
        assert_eq!(level.get(POS), BlockState(blocks::DIRT_PATH));
    }

    #[test]
    fn a_hoe_tills_dirt_and_turns_coarse_and_rooted_dirt_into_dirt() {
        let mut level = TestLevel::new();
        let hoe = actor_holding(items::DIAMOND_HOE);
        level.set(POS, BlockState(blocks::DIRT));
        use_item(&mut level, &hoe, top_hit(POS));
        assert_eq!(
            level.get(POS),
            BlockState(blocks::FARMLAND).with(MOISTURE, 0)
        );

        level.set(POS, BlockState(blocks::COARSE_DIRT));
        use_item(&mut level, &hoe, top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::DIRT));

        // 生根泥土不看上面是不是空气，也不挑面。
        level.set(POS, BlockState(blocks::ROOTED_DIRT));
        level.set(POS.above(), BlockState(blocks::STONE));
        use_item(&mut level, &hoe, side_hit(POS, Direction::Down));
        assert_eq!(level.get(POS), BlockState(blocks::DIRT));
    }

    #[test]
    fn a_shield_in_the_off_hand_keeps_the_axe_from_stripping() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::BIRCH_WOOD));
        let mut actor = actor_holding(items::IRON_AXE);
        actor.off_hand = items::SHIELD;
        let outcome = use_item(&mut level, &actor, top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert!(level.get(POS).is(blocks::BIRCH_WOOD));

        // 蹲着的时候不举盾，斧子照常去皮。
        actor.secondary_use = true;
        use_item(&mut level, &actor, top_hit(POS));
        assert!(level.get(POS).is(blocks::STRIPPED_BIRCH_WOOD));
    }
}
