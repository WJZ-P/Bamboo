//! 投掷器，官方 `DropperBlock.dispenseFrom`。
//!
//! 方块被信号触发后隔 4 刻排一个计划刻，到期时从 9 个槽里随机挑一个物品：
//! 朝着的方向有容器就塞一个进去，没有就按 `DefaultDispenseItemBehavior.spawnItem` 生成物品实体。
//!
//! 发射器（`DispenserBlock`）走 [`crate::dispense`]，按官方 `DispenseItemBehavior` 执行；
//! 那条路也用 [`spawn_item_random`] 取速度随机数，再生成物品实体。
//!
//! A triggered dropper waits four ticks, then picks a random occupied slot. A container
//! in front receives one item. Air receives an item entity from `spawnItem`.
//! A dispenser uses the registry behaviours in [`crate::dispense`].

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::BlockAncestor;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    block_hooks::{ItemMove, MOVE, SEARCH},
    container::{copy_with_count, stack_limit},
    hopper::{
        Added, add_item, add_item_to_entity_container, apply_hopper_cooldown, query, set_changed,
    },
    state::{BlockState, FACING},
    world::World,
};

/// `DispenserBlockEntity.getRandomSlot`。
///
/// 每个非空的槽都抽一次 `nextInt(replaceOdds++)`，抽到 0 就把结果换成这一格，
/// 越靠后的槽越容易被选中。`occupied` 是 9 个槽是不是非空。
pub(crate) fn random_slot(world: &World, occupied: &[bool]) -> i32 {
    let mut replace_slot = -1;
    let mut replace_odds = 1;
    for (slot, &non_empty) in occupied.iter().enumerate() {
        if !non_empty {
            continue;
        }
        let roll = world.random().next_int(replace_odds);
        replace_odds += 1;
        if roll == 0 {
            replace_slot = slot as i32;
        }
    }
    replace_slot
}

/// `DefaultDispenseItemBehavior.spawnItem` 的精度。发射器和合成器都传 6。
///
/// The accuracy passed to `DefaultDispenseItemBehavior.spawnItem`. Dispensers and
/// crafters both use 6.
pub(crate) const SPAWN_ACCURACY: f64 = 6.0;

/// `DefaultDispenseItemBehavior.spawnItem` 的速度随机数。`accuracy` 是 [`SPAWN_ACCURACY`]。
///
/// 一个 `nextDouble` 算 `pow`。X、Z 的均值是朝向步长乘 `pow`，Y 的均值是 0.2。
/// 每个 `triangle` 再取两个 `nextDouble`。发射器的注册行为只取这几个数，
/// 生成物品实体时直接套用这个速度，不能重复取数。
///
/// The velocity draws from `DefaultDispenseItemBehavior.spawnItem`. `accuracy` is 6.
///
/// One `nextDouble` computes `pow`. The X and Z means are the facing step times `pow`, and the
/// Y mean is 0.2. Each `triangle` draws two more `nextDouble`s. A dispenser behaviour takes
/// these draws once; the item entity is created with the returned velocity.
pub(crate) fn spawn_item_random(world: &mut World, facing: Direction) -> Vec3 {
    let random = world.random();
    let speed = random.next_double() * 0.1 + 0.2;
    let spread = 0.017_227_5 * SPAWN_ACCURACY;
    let (step_x, _, step_z) = facing.normal();
    Vec3::new(
        random.triangle(f64::from(step_x) * speed, spread),
        random.triangle(0.2, spread),
        random.triangle(f64::from(step_z) * speed, spread),
    )
}

/// 从 `stack` 里拿走一个。官方 `split(1)` 之后剩下的那一堆。
pub(crate) fn without_one(stack: &ItemStack) -> ItemStack {
    if stack.count <= 1 {
        ItemStack::empty()
    } else {
        copy_with_count(stack, stack.count - 1)
    }
}

/// `BaseContainerBlockEntity.setItem` 里的 `limitSize(getMaxStackSize(itemStack))`。
pub(crate) fn limited(stack: ItemStack) -> ItemStack {
    let mut stack = stack;
    if !stack.is_empty() {
        stack.count = stack.count.min(stack_limit(&stack));
    }
    stack
}

/// `DispenserBlock.dispenseFrom` 在槽位是 `-1` 时的那一下。
///
/// 计划刻走 [`crate::dispense::dispense_from`]，空槽的 1001 已经包含在里面。
/// 这个函数留着 main 上的那一截：有物品时不发射，空槽发 1001。
///
/// The `-1` slot half of `DispenserBlock.dispenseFrom`.
///
/// The scheduled tick uses [`crate::dispense::dispense_from`], which already plays 1001
/// for an empty slot. This is the function main added: items present do nothing, an empty
/// slot plays 1001.
pub fn click_if_empty(world: &mut World, pos: BlockPos) {
    let Some(occupied) = occupied_slots(world, pos) else {
        return;
    };
    if random_slot(world, &occupied) < 0 {
        world.level_event(1001, pos, 0);
    }
}

/// 九个槽是不是非空。没有方块实体时是 `None`。
pub(crate) fn occupied_slots(world: &mut World, pos: BlockPos) -> Option<Vec<bool>> {
    let mut occupied = None;
    if !world.with_container(pos, &mut |container| {
        occupied = Some(
            (0..container.size())
                .map(|slot| !container.get(slot).is_empty())
                .collect::<Vec<_>>(),
        );
    }) {
        return None;
    }
    occupied
}

/// `DropperBlock.dispenseFrom`。
pub fn dispense_from(world: &mut World, pos: BlockPos, state: BlockState) {
    // 官方找不到方块实体时只打一条警告。
    let Some(occupied) = occupied_slots(world, pos) else {
        return;
    };

    let slot = random_slot(world, &occupied);
    if slot < 0 {
        // `levelEvent(1001)`：空的投掷器，客户端自己放音效。
        world.level_event(1001, pos, 0);
        return;
    }

    let slot = slot as usize;
    let Some(item) = query(world, pos, &mut |container| container.get(slot)) else {
        return;
    };
    if item.is_empty() {
        return;
    }

    let direction = state.get(FACING);
    let destination = pos.relative(direction);
    // 官方的 `getContainerAt` 先看方块里的容器，再看这个世界里有没有实体是容器。
    let mut inserted = None;
    // 世界方块事件：往方块容器里塞之前问一次（Paper 的 `InventoryMoveItemEvent`），
    // 拒绝时当成一件都塞不进去，物品留在投掷器里，不出声。
    // A vetoed insert counts as nothing fitting: the item stays, silently.
    let block = world.watches(MOVE | SEARCH)
        && (world.level().known_container(destination)
            || world.peek_container(destination, |_| ()).is_some());
    if block
        && world.watches(SEARCH)
        && crate::hopper::deny_search(
            world,
            pos,
            destination,
            crate::hopper::Search::Dropper,
            crate::hopper::Found::Block,
        )
    {
        return;
    }
    let vetoed = block
        && world.vetoes_move(|| ItemMove {
            from: pos,
            to: destination,
            from_entity: None,
            to_entity: None,
            item: item.item,
            count: 1,
            source_initiated: true,
        });
    if vetoed {
        inserted = Some(Added {
            remaining: copy_with_count(&item, 1),
            was_empty: false,
        });
    } else {
        world.with_container(destination, &mut |container| {
            inserted = Some(add_item(
                container,
                copy_with_count(&item, 1),
                Some(direction.opposite()),
            ));
        });
    }
    // 没有方块容器时找那一格里的容器实体（运输矿车、漏斗矿车、运输船）。
    // No block container: look for a container entity (chest or hopper minecart, chest boat).
    let into_block = inserted.is_some();
    if !into_block {
        let Ok(selected) = crate::hopper::dropper_target(world, pos, destination) else {
            return;
        };
        inserted = selected.map(|uid| {
            add_item_to_entity_container(
                world,
                (pos, destination),
                uid,
                copy_with_count(&item, 1),
                direction.opposite(),
            )
        });
    }

    let remaining = if let Some(inserted) = inserted {
        if inserted.remaining.is_empty() {
            if into_block {
                let destination_state = world.block_state(destination);
                if inserted.was_empty && destination_state.is_a(BlockAncestor::HopperBlock) {
                    // 来源是投掷器，不是漏斗，所以目标漏斗不会少等一刻。
                    apply_hopper_cooldown(world, destination, None);
                }
                // `tryMoveInItem` 每塞进一格都会 `setChanged`，这里统一通知一次。
                // 实体容器的 `setChanged` 什么都不做。
                // An entity container's `setChanged` does nothing.
                set_changed(world, destination);
            }
            without_one(&item)
        } else {
            // 一个都放不进去，物品原样留在投掷器里。
            item.clone()
        }
    } else if world.vetoes_dispense(pos, slot, &item, direction, true) {
        // 世界方块事件拒绝扔出：物品留着，不出声、不冒烟。
        // A vetoed throw keeps the item, without sound or smoke.
        item.clone()
    } else {
        // `DispenserBlock.getDispensePosition`：方块中心沿朝向出去 0.7 格。
        // `DefaultDispenseItemBehavior.dispense`：先 `execute`（随机数），再 1000，再 2000。
        let (step_x, step_y, step_z) = direction.normal();
        let position = Vec3::new(
            f64::from(pos.x) + 0.5 + 0.7 * f64::from(step_x),
            f64::from(pos.y) + 0.5 + 0.7 * f64::from(step_y),
            f64::from(pos.z) + 0.5 + 0.7 * f64::from(step_z),
        );
        let velocity = spawn_item_random(world, direction);
        world.spawn_dispensed_item_with_velocity(
            copy_with_count(&item, 1),
            direction,
            position,
            velocity,
        );
        world.level_event(1000, pos, 0);
        world.level_event(2000, pos, direction.id());
        without_one(&item)
    };

    // `setItem` 会 `setChanged`，比较器跟着变。
    let remaining = limited(remaining);
    world.with_container(pos, &mut |container| container.set(slot, remaining.clone()));
    set_changed(world, pos);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Direction;
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{BlockTicks, LegacyRandom, testing::TestLevel};

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn empty(count: usize) -> Vec<ItemStack> {
        vec![ItemStack::empty(); count]
    }

    fn slot(world: &mut World, pos: BlockPos, index: usize) -> ItemStack {
        query(world, pos, &mut |container| container.get(index)).expect("这一格应该是容器")
    }

    fn placed_dropper<'a>(
        level: &'a mut TestLevel,
        ticks: &'a mut BlockTicks,
        facing: Direction,
    ) -> World<'a> {
        let mut world = World::new(level, ticks);
        world.set_block(
            POS,
            BlockState(blocks::DROPPER).with(FACING, facing),
            crate::world::UPDATE_ALL,
        );
        world
    }

    #[test]
    fn a_dropper_moves_one_item_into_the_container_it_faces() {
        let below = POS.below();
        let mut level = TestLevel::new();
        level.set(below, BlockState(blocks::CHEST));
        level.set_container(below, empty(27));
        let mut dropper = empty(9);
        dropper[4] = ItemStack::new(items::STONE, 3);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Down);

        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);

        assert_eq!(slot(&mut world, below, 0), ItemStack::new(items::STONE, 1));
        assert_eq!(slot(&mut world, POS, 4), ItemStack::new(items::STONE, 2));

        // 只抽了一次 `nextInt(1)`，没有生成物品实体。
        let twin = LegacyRandom::new(0);
        twin.next_int(1);
        assert_eq!(world.random().seed(), twin.seed());
    }

    #[test]
    fn a_dropper_into_a_full_container_keeps_the_item() {
        let below = POS.below();
        let mut level = TestLevel::new();
        level.set(below, BlockState(blocks::CHEST));
        level.set_container(below, vec![ItemStack::new(items::STONE, 64); 27]);
        let mut dropper = empty(9);
        dropper[4] = ItemStack::new(items::STONE, 3);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Down);

        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);

        assert_eq!(slot(&mut world, POS, 4), ItemStack::new(items::STONE, 3));
    }

    #[test]
    fn a_dropper_without_a_container_loses_the_item_but_draws_the_same_numbers() {
        let mut level = TestLevel::new();
        let mut dropper = empty(9);
        dropper[4] = ItemStack::new(items::STONE, 3);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Up);

        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);

        assert_eq!(slot(&mut world, POS, 4), ItemStack::new(items::STONE, 2));

        // `getRandomSlot` 一次 `nextInt(1)`，`spawnItem` 一个 double 加三个 triangle。
        let twin = LegacyRandom::new(0);
        twin.next_int(1);
        twin.next_double();
        for _ in 0..3 {
            twin.triangle(0.2, 0.017_227_5 * 6.0);
        }
        assert_eq!(world.random().seed(), twin.seed());
    }

    /// 投掷器朝着一辆运输矿车：官方 `getContainerAt` 找不到方块容器就找实体容器，
    /// 物品塞进矿车，不抛出去。挑矿车抽一次 `nextInt(size)`，排在 `getRandomSlot` 之后。
    ///
    /// A dropper facing a chest minecart: vanilla `getContainerAt` falls back to entity
    /// containers when there is no block container, so the item goes into the cart instead of
    /// being thrown. Picking the cart draws one `nextInt(size)` after `getRandomSlot`.
    #[test]
    fn a_dropper_puts_the_item_into_a_chest_minecart_it_faces() {
        use mc_bamboo_core::Vec3;

        use crate::entity::{Entity, EntityKind, minecart::MinecartKind};

        let below = POS.below();
        let mut level = TestLevel::new();
        let mut dropper = empty(9);
        dropper[4] = ItemStack::new(items::STONE, 3);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Down);
        let cart = world.spawn_entity(Entity::minecart(
            MinecartKind::Chest,
            Vec3::new(0.5, f64::from(below.y) + 0.0625, 0.5),
        ));
        let seed_before = world.random().seed();

        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);

        assert_eq!(slot(&mut world, POS, 4), ItemStack::new(items::STONE, 2));
        let found = world.entity(cart).expect("运输矿车还在");
        match &found.kind {
            EntityKind::Minecart(cart) => {
                assert_eq!(cart.items[0], ItemStack::new(items::STONE, 1));
            }
            _ => panic!("还是矿车"),
        }
        let thrown = world
            .entity_ids()
            .into_iter()
            .filter_map(|id| world.entity(id))
            .filter(|entity| entity.ground().is_some())
            .count();
        assert_eq!(thrown, 0);
        let twin = LegacyRandom::from_raw_seed(seed_before);
        twin.next_int(1);
        twin.next_int(1);
        assert_eq!(world.random().seed(), twin.seed());
    }

    /// 投掷器朝空气抛出真的物品实体，位置按 `getDispensePosition` 再下移。
    #[test]
    fn a_dropper_without_a_container_spawns_a_ground_item() {
        let mut level = TestLevel::new();
        let mut dropper = empty(9);
        dropper[4] = ItemStack::new(items::STONE, 3);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Up);
        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);
        let items: Vec<_> = world
            .entity_ids()
            .into_iter()
            .filter_map(|id| world.entity(id))
            .filter_map(|entity| {
                entity
                    .ground()
                    .map(|item| (entity.position, item.stack.clone()))
            })
            .collect();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1, ItemStack::new(items::STONE, 1));
        assert!((items[0].0.x - 0.5).abs() < 1.0e-9);
        assert!((items[0].0.y - 65.2 + 0.125).abs() < 1.0e-9);
        assert!((items[0].0.z - 0.5).abs() < 1.0e-9);
    }

    #[test]
    fn the_random_slot_only_considers_non_empty_slots() {
        let below = POS.below();
        let mut level = TestLevel::new();
        level.set(below, BlockState(blocks::CHEST));
        level.set_container(below, empty(27));
        let mut dropper = empty(9);
        dropper[0] = ItemStack::new(items::STONE, 1);
        dropper[8] = ItemStack::new(items::DIRT, 1);
        level.set_container(POS, dropper);
        let mut ticks = BlockTicks::new();
        let mut world = placed_dropper(&mut level, &mut ticks, Direction::Down);

        let state = world.block_state(POS);
        dispense_from(&mut world, POS, state);

        let twin = LegacyRandom::new(0);
        twin.next_int(1);
        let second = twin.next_int(2);
        let expected = if second == 0 {
            ItemStack::new(items::DIRT, 1)
        } else {
            ItemStack::new(items::STONE, 1)
        };
        assert_eq!(slot(&mut world, below, 0), expected);
        assert_eq!(world.random().seed(), twin.seed());
    }
}
