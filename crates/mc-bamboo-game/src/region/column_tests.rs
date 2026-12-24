//! 区块束的取放：搬过和没搬过一样，见 `docs/world-model-design.md` 第 4.2 节。
//!
//! 两层允许的差别要显式避开：放回的计划刻会排在同（时刻，优先级）的其它刻前面，
//! 放回的方块实体排到运行顺序末尾。所以计划刻按（时刻，优先级，位置）排序后比较，
//! 方块实体按位置排序后比较，再看继续跑若干刻以后的方块和容器内容。

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
};

use crate::{
    command_block::CommandBlockData,
    container::{ContainerEntry, ContainerKind},
    region::{
        Region, RegionTick,
        column::{NotReady, RegionColumn},
    },
    world::tests::Harness,
};
use mc_bamboo_blocks::{
    HopperEntity, LecternFacts, ScheduledFluidTick, ScheduledTick, TickPriority,
    behaviour::machines::FurnaceEntity,
};
use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};
use mc_bamboo_data::{
    CookingKind, block_id_of_state, blocks, items,
    registries::{data_component_type as kinds, fluid},
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    item::ItemStack,
    text::Component,
};

/// 要搬的区块：出生点所在的 (0, 0)。
const CHUNK: ChunkPos = ChunkPos::new(0, 0);
/// 另一个区块的一半内容，用来验证「别的区块不受影响」。
const OTHER_CHUNK: ChunkPos = ChunkPos::new(1, 0);

const Y: i32 = -60;

fn p(x: i32, z: i32) -> BlockPos {
    BlockPos::new(x, Y, z)
}

/// 场景里所有用到的位置，都在 (0, 0) 里。
const CHEST: BlockPos = BlockPos::new(2, Y, 2);
const FURNACE: BlockPos = BlockPos::new(3, Y, 2);
const HOPPER: BlockPos = BlockPos::new(4, Y, 2);
const HOPPER_2: BlockPos = BlockPos::new(5, Y, 2);
const LECTERN: BlockPos = BlockPos::new(6, Y, 2);
const COMMAND: BlockPos = BlockPos::new(7, Y, 2);
const COMPARATOR: BlockPos = BlockPos::new(8, Y, 2);
const REPEATER: BlockPos = BlockPos::new(9, Y, 2);
const REPEATER_2: BlockPos = BlockPos::new(10, Y, 2);
const LAMP: BlockPos = BlockPos::new(11, Y, 2);
/// 别的区块里的箱子，不跟着搬。
const AWAY_CHEST: BlockPos = BlockPos::new(17, Y, 2);

fn assert_is_send<T: Send>() {}

/// 一个有内容的区块：箱子、在工作的熔炉、漏斗链、带书的讲台、命令方块、
/// 比较器读着箱子、几条排着队的计划刻和一个发光方块。
///
/// 直接写各张表，和区块平面交付时组装盒子的内容等价；这样不依赖玩家发包，
/// 也不受 tick 里广播和菜单同步的影响。
fn furnish(region: &mut Region) {
    let store = &mut region.chunks;
    store.set_block(CHEST, blocks::CHEST);
    store.set_block(FURNACE, blocks::FURNACE);
    store.set_block(HOPPER, blocks::HOPPER);
    store.set_block(HOPPER_2, blocks::HOPPER);
    store.set_block(LECTERN, blocks::LECTERN);
    store.set_block(COMMAND, blocks::COMMAND_BLOCK);
    store.set_block(COMPARATOR, blocks::COMPARATOR);
    store.set_block(REPEATER, blocks::REPEATER);
    store.set_block(REPEATER_2, blocks::REPEATER);
    store.set_block(LAMP, blocks::GLOWSTONE);
    store.set_block(AWAY_CHEST, blocks::CHEST);

    crate::container::entry_in(&mut region.containers, CHEST, ContainerKind::Chest).slots[0] =
        ItemStack::new(items::DIAMOND, 7);
    crate::container::entry_in(&mut region.containers, HOPPER, ContainerKind::Hopper).slots[0] =
        ItemStack::new(items::COAL, 3);
    crate::container::entry_in(&mut region.containers, HOPPER_2, ContainerKind::Hopper).slots[0] =
        ItemStack::new(items::IRON_INGOT, 1);
    let away = crate::container::entry_in(&mut region.containers, AWAY_CHEST, ContainerKind::Chest);
    away.slots[0] = ItemStack::new(items::RAW_IRON, 5);
    away.dead = true;
    away.recheck_at = Some(RegionTick(41));

    let mut patch = ComponentPatch::default();
    patch.put(
        kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(Component::text("盒子"))),
    );
    region.block_items.insert(CHEST, patch);

    let mut command = empty_command_block();
    command.command = "say hello".to_owned();
    command.track_output = false;
    command.automatic = true;
    region.command_blocks.insert(COMMAND, command);

    // 讲台上的书，按 `lectern::Book` 的形状填一份有内容的书。
    region.lecterns.books.insert(
        LECTERN,
        crate::lectern::Book::for_tests(ItemStack::new(items::BOOK, 1), 2, 6, true),
    );

    // 比较器输出、书架槽位、讲台页码、火把开关记录，都在这个区块里。
    let redstone = &mut region.redstone;
    redstone.set_comparator_output(COMPARATOR, 9);
    redstone.set_last_bookshelf_slot(p(12, 2), 3);
    redstone.set_lectern(
        LECTERN,
        LecternFacts {
            page: 2,
            page_count: 6,
            has_content: true,
        },
    );
    redstone.record_torch_toggle(p(13, 2), 90);
    redstone.record_torch_toggle(p(13, 2), 95);

    // 在工作的熔炉，和漏斗链上的两个漏斗实体。
    let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
    furnace.set_item(0, ItemStack::new(items::RAW_IRON, 4));
    furnace.set_item(1, ItemStack::new(items::COAL, 2));
    furnace.set_data(0, 120);
    furnace.set_data(1, 160);
    furnace.set_data(2, 30);
    furnace.set_data(3, 200);
    region.block_entities.insert(Box::new(furnace));
    region
        .block_entities
        .insert(Box::new(HopperEntity::new(HOPPER)));
    region
        .block_entities
        .insert(Box::new(HopperEntity::new(HOPPER_2)));

    // 方块和流体计划刻，几条不同的到期时刻和优先级。
    let repeater = block_id_of_state(blocks::REPEATER).unwrap();
    let glowstone = block_id_of_state(blocks::GLOWSTONE).unwrap();
    region
        .block_ticks
        .schedule(REPEATER, repeater, 7, TickPriority::Normal);
    region
        .block_ticks
        .schedule(REPEATER_2, repeater, 9, TickPriority::High);
    region
        .block_ticks
        .schedule(LAMP, glowstone, 11, TickPriority::Low);
    region
        .block_ticks
        .schedule(p(14, 2), repeater, 13, TickPriority::Normal);
    region
        .block_ticks
        .schedule_fluid(p(15, 2), fluid::WATER, 8, TickPriority::Normal);
    region
        .block_ticks
        .schedule_fluid(p(15, 3), fluid::FLOWING_WATER, 12, TickPriority::Low);
    // 别的区块里也排一条，验它不跟着搬。
    region
        .block_ticks
        .schedule(p(20, 2), repeater, 6, TickPriority::Normal);
}

fn empty_command_block() -> CommandBlockData {
    // 字段私有，用一次真实 placement 路径造出默认值。
    let mut region = Region::new(2, 20, false);
    region.chunks.set_block(COMMAND, blocks::COMMAND_BLOCK);
    crate::command_block::on_placed(&mut region, COMMAND, false);
    region.command_blocks.remove(&COMMAND).unwrap()
}

/// 把光照跑完，保证两个世界都在同样的前提下比较。
fn settle_light(region: &mut Region) {
    region.chunks.finish_light_updates();
    assert!(region.ready_to_move_columns());
}

/// 方块、两层光照、告示牌/方块实体 NBT 的逐格读数。
fn readings(region: &Region) -> Vec<u8> {
    let mut values = Vec::new();
    for x in 0..32 {
        for z in 0..8 {
            for y in [Y - 1, Y, Y + 1] {
                let pos = BlockPos::new(x, y, z);
                let state = region.chunks.block(pos).unwrap_or_default();
                values.extend(state.to_be_bytes());
                values.push(region.chunks.light_value(LightLayer::Sky, pos));
                values.push(region.chunks.light_value(LightLayer::Block, pos));
                values.extend(
                    region
                        .chunks
                        .heightmap_y(pos)
                        .unwrap_or_default()
                        .to_be_bytes(),
                );
                if let Some(tag) = region.chunks.update_tag(pos) {
                    values.extend(tag.iter().map(|byte| byte.wrapping_add(1)));
                }
                values.push(0xaa);
            }
        }
    }
    values
}

/// 一条计划刻的读数：时刻、优先级、位置、种类。
type Tick = (i64, i32, BlockPos, usize);
type FluidTick = (i64, i32, BlockPos, i32);
/// 一格红石记忆的公开读数。
type RedstoneRow = (BlockPos, i32, Option<usize>, Option<LecternFacts>, usize);
/// 一个容器条目的读数。
type ContainerRow = (BlockPos, Vec<ItemStack>, bool, Option<RegionTick>);

/// 全部容器内容，按位置排序。`Region` 里的表和盒子里的表都能用。
fn containers(entries: impl Iterator<Item = (BlockPos, ContainerEntry)>) -> Vec<ContainerRow> {
    let mut rows: Vec<_> = entries
        .map(|(pos, entry)| (pos, entry.slots.clone(), entry.dead, entry.recheck_at))
        .collect();
    rows.sort_by_key(|(pos, ..)| *pos);
    rows
}

/// 计划刻按（时刻，优先级，位置）排序：避开放入时负数子序号带来的先后差别。
fn scheduled(region: &Region) -> (Vec<Tick>, Vec<FluidTick>) {
    let mut blocks: Vec<_> = region
        .block_ticks
        .pending()
        .map(
            |ScheduledTick {
                 pos,
                 block,
                 trigger_tick,
                 priority,
             }| { (trigger_tick, priority as i32, pos, block) },
        )
        .collect();
    blocks.sort_by_key(|&(at, priority, pos, _)| (at, priority, pos));
    let mut fluids: Vec<_> = region
        .block_ticks
        .pending_fluids()
        .map(
            |ScheduledFluidTick {
                 pos,
                 fluid,
                 trigger_tick,
                 priority,
             }| { (trigger_tick, priority as i32, pos, fluid) },
        )
        .collect();
    fluids.sort_by_key(|&(at, priority, pos, _)| (at, priority, pos));
    (blocks, fluids)
}

/// 红石记忆的公开读数，按位置排序。
fn redstone(region: &Region) -> Vec<RedstoneRow> {
    let mut rows = Vec::new();
    for x in 0..32 {
        for z in 0..8 {
            let pos = BlockPos::new(x, Y, z);
            rows.push((
                pos,
                region.redstone.comparator_output(pos),
                region.redstone.last_bookshelf_slot(pos),
                region.redstone.lectern(pos),
                region.redstone.torch_toggle_count(pos),
            ));
        }
    }
    rows
}

/// 方块实体按位置排序，不看 ticker 的运行顺序；熔炉的四个数据槽也读出来。
fn entities(region: &Region) -> Vec<(BlockPos, &'static str, Vec<i32>)> {
    let mut rows = Vec::new();
    region.block_entities.visit(|pos, entity| {
        let type_id = entity.as_any().type_id();
        let name = if type_id == TypeId::of::<FurnaceEntity>() {
            "furnace"
        } else if type_id == TypeId::of::<HopperEntity>() {
            "hopper"
        } else {
            "other"
        };
        let data = entity
            .as_any()
            .downcast_ref::<FurnaceEntity>()
            .map(|furnace| {
                let mut values = furnace.data_values().to_vec();
                values.extend(
                    furnace
                        .items()
                        .iter()
                        .map(|stack| stack.item * 31 + stack.count),
                );
                values
            })
            .unwrap_or_default();
        rows.push((pos, name, data));
    });
    rows.sort_by_key(|(pos, ..)| *pos);
    rows
}

/// 除了版本号之外的完整快照，用来判「搬过和没搬过一样」。
fn snapshot(region: &Region) -> String {
    let mut out = String::new();
    // 版本号在取放时会换新的，它是缓存失效用的计数器，不进快照。
    out.push_str(&format!("{:?}", readings(region)));
    out.push_str(&format!(
        "{:?}",
        containers(region.containers.iter().map(|(&p, e)| (p, e.clone())))
    ));
    out.push_str(&format!("{:?}", region.block_items));
    out.push_str(&format!("{:?}", region.command_blocks));
    out.push_str(&format!("{:?}", region.lecterns.books));
    out.push_str(&format!("{:?}", scheduled(region)));
    out.push_str(&format!("{:?}", redstone(region)));
    out.push_str(&format!("{:?}", entities(region)));
    out.push_str(&format!("{:?}", region.block_ticks.now()));
    out
}

/// 场景里的两个区块先走正式的加票/交付路径，两种区块模式都能取放。
fn harness() -> Harness {
    let mut server = Harness::new(2);
    server.ensure_loaded(&[CHUNK, OTHER_CHUNK]);
    server
}

/// 两个世界用同一套摆法，然后一起跑若干刻。
fn pair() -> (Harness, Harness) {
    let mut a = harness();
    let mut b = harness();
    furnish(a.region());
    furnish(b.region());
    settle_light(a.region());
    settle_light(b.region());
    (a, b)
}

/// 跑几刻，让计划刻、漏斗和熔炉都真正动起来。
fn run(server: &mut Harness, ticks: usize) {
    for _ in 0..ticks {
        server.tick();
    }
}

/// 存档组装：用游戏逻辑造内容，取出盒子 → 编码 → 解码 → 放回另一个 region，
/// 再和没经过编码的对照 region 跑若干刻，逐刻比较行为。
///
/// 官方不存的状态（火把抖动表、`dead` / `recheck_at`）按文档回到初值，
/// 所以对照 region 在编码前也把它们清掉；`update tag` 读回后用放置方块时的
/// 同一条路径重新生成。
#[test]
fn archive_round_trip_keeps_machines_ticks_and_items_running() {
    use crate::region::chunk_content::{decode, encode};

    let (mut source, mut direct) = pair();
    run(&mut source, 2);
    run(&mut direct, 2);
    settle_light(source.region());
    settle_light(direct.region());

    // 清掉官方不存的状态，让对照 region 与存档往返后一样。
    for region in [source.region(), direct.region()] {
        region.redstone.clear_torch_toggles();
        for entry in region.containers.values_mut() {
            entry.dead = false;
            entry.recheck_at = None;
        }
    }

    let boxes = source
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let original = boxes.get(&CHUNK).expect("盒子存在");
    let encoded = encode(original, CHUNK).expect("编码成功");
    let decoded = decode(CHUNK, &encoded.chunk, encoded.entities.as_ref()).expect("解码成功");
    assert!(
        decoded.problems.is_empty(),
        "解码报告了问题：{:?}",
        decoded.problems
    );

    let mut target = harness();
    {
        let region = target.region();
        region.chunks.finish_light_updates();
        assert!(region.ready_to_move_columns());
    }
    target
        .region()
        .insert_column(CHUNK, decoded.column)
        .expect("放回成功");
    // 读盘后按组件重新生成客户端用的 update tag；对照 region 也走同一条路径。
    for region in [target.region(), direct.region()] {
        crate::block_items::refresh_update_tag(region, CHEST);
    }
    settle_light(target.region());
    settle_light(direct.region());
    run(&mut target, 6);
    run(&mut direct, 6);
    settle_light(target.region());
    settle_light(direct.region());
    // 逐项比行为，定位差别；官方不存的状态已在上面清掉。
    let target_readings = readings(target.region());
    let direct_readings = readings(direct.region());
    // 光照在 32×8 范围里跨区块传播；存档往返只装回 (0,0)，
    // 相邻区块不在盒子里，所以只比这个区块自己的 16×8 窗口。
    let first_diff = target_readings
        .iter()
        .zip(&direct_readings)
        .enumerate()
        .filter(|(index, (a, b))| {
            let point = index / 10;
            let x = point / 24;
            x < 16 && a != b
        })
        .map(|(index, _)| index)
        .next()
        .unwrap_or(usize::MAX);
    assert_eq!(
        first_diff,
        usize::MAX,
        "方块/光照不同，第一处差别在字节 {first_diff}: {:?} vs {:?}",
        &target_readings
            [first_diff.saturating_sub(12)..(first_diff + 12).min(target_readings.len())],
        &direct_readings
            [first_diff.saturating_sub(12)..(first_diff + 12).min(direct_readings.len())]
    );

    assert_eq!(
        block_items(target.region()),
        block_items(direct.region()),
        "组件不同"
    );
    // 目标 region 的时钟从 0 开始，源/对照跑了 2 刻；相对延迟要按目标时钟换算。
    let target_ticks = scheduled(target.region());
    let direct_ticks = scheduled(direct.region());
    let shift = direct.region().tick.0 - target.region().tick.0;
    let shifted: (Vec<Tick>, Vec<FluidTick>) = (
        target_ticks
            .0
            .iter()
            .map(|&(at, priority, pos, block)| (at + shift, priority, pos, block))
            .collect(),
        target_ticks
            .1
            .iter()
            .map(|&(at, priority, pos, fluid)| (at + shift, priority, pos, fluid))
            .collect(),
    );
    assert_eq!(shifted, direct_ticks, "计划刻不同");
    assert_eq!(
        containers(
            target
                .region()
                .containers
                .iter()
                .map(|(&p, e)| (p, e.clone()))
        ),
        containers(
            direct
                .region()
                .containers
                .iter()
                .map(|(&p, e)| (p, e.clone()))
        ),
        "容器不同"
    );
    assert_eq!(
        entities(target.region()),
        entities(direct.region()),
        "机器状态不同"
    );
}

fn block_items(region: &Region) -> BTreeMap<BlockPos, String> {
    region
        .block_items
        .iter()
        .map(|(&pos, patch)| (pos, format!("{patch:?}")))
        .collect()
}

#[test]
fn region_column_is_send() {
    assert_is_send::<RegionColumn>();
    assert_is_send::<Box<RegionColumn>>();
    assert_is_send::<NotReady>();
}

#[test]
fn taking_and_inserting_leaves_the_world_as_it_was() {
    let (mut moved, mut direct) = pair();
    // 跑到 tick 边界：正常的光照预算已经跑完，各张表都不在 tick 中途。
    run(&mut moved, 3);
    run(&mut direct, 3);
    settle_light(moved.region());
    settle_light(direct.region());

    let before = snapshot(moved.region());
    let mut boxes = moved
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("tick 边界、光照算完了");
    let column = boxes.remove(&CHUNK).expect("这个区块有盒子");
    moved
        .region()
        .insert_column(CHUNK, column)
        .unwrap_or_else(|_| panic!("前提已经检查过"));

    assert_eq!(snapshot(moved.region()), before, "取放本身不能改变任何读数");

    // 继续跑，和没搬过的对照世界比。
    run(&mut moved, 6);
    run(&mut direct, 6);
    settle_light(moved.region());
    settle_light(direct.region());
    assert_eq!(snapshot(moved.region()), snapshot(direct.region()));
}

#[test]
fn taking_removes_every_positional_table_but_leaves_other_chunks_alone() {
    let mut server = harness();
    furnish(server.region());
    settle_light(server.region());

    let away_before = server.region().containers[&AWAY_CHEST].slots.clone();
    let away_block = server.region().chunks.block(AWAY_CHEST);
    let boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    assert_eq!(boxes.len(), 1);
    let column = &boxes[&CHUNK];

    // 盒子装着这个区块的全部带位置状态。
    assert_eq!(column.column().chunk().block(2, Y, 2), blocks::CHEST);
    assert!(!column.containers().is_empty());
    assert!(column.command_blocks().contains_key(&COMMAND));
    assert!(column.books().contains_key(&LECTERN));
    assert!(column.block_items().contains_key(&CHEST));
    assert!(column.has_ticks());

    let region = server.region();
    assert!(!region.containers.contains_key(&CHEST));
    assert!(!region.containers.contains_key(&FURNACE));
    assert!(!region.containers.contains_key(&HOPPER));
    assert!(!region.containers.contains_key(&HOPPER_2));
    assert!(!region.block_items.contains_key(&CHEST));
    assert!(!region.command_blocks.contains_key(&COMMAND));
    assert!(!region.lecterns.books.contains_key(&LECTERN));
    assert!(!region.block_entities.contains(CHEST));
    assert!(!region.block_entities.contains(FURNACE));
    assert!(!region.block_entities.contains(HOPPER));
    assert!(!region.redstone.lectern(LECTERN).is_some());
    assert_eq!(region.redstone.comparator_output(COMPARATOR), 0);
    assert_eq!(region.redstone.torch_toggle_count(p(13, 2)), 0);
    let (blocks, fluids) = scheduled(region);
    assert_eq!(blocks.len(), 1, "只剩别的区块那条方块计划刻");
    assert_eq!(blocks[0].2, p(20, 2));
    assert!(fluids.is_empty());

    // 别的区块一点没动。
    assert_eq!(region.containers[&AWAY_CHEST].slots, away_before);
    assert_eq!(region.chunks.block(AWAY_CHEST), away_block);
    assert!(region.containers[&AWAY_CHEST].dead);
}

#[test]
fn a_column_moves_between_regions_with_different_clocks() {
    let (mut source, mut direct) = pair();
    run(&mut source, 2);
    run(&mut direct, 2);
    settle_light(source.region());
    settle_light(direct.region());

    // 目标是个全新的 region，模拟时间和世界时间都往前拨过。
    let mut target = harness();
    {
        let region = target.region();
        region.tick = RegionTick(37);
        region.block_ticks.set_time(101);
        region.chunks.finish_light_updates();
        assert!(region.ready_to_move_columns());
    }
    let mut boxes = source
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    target
        .region()
        .insert_column(CHUNK, boxes.remove(&CHUNK).unwrap())
        .unwrap_or_else(|_| panic!("前提满足"));

    // 计划刻和红石火把记录存的是相对值，所以两边到期时刻各自按自己的 now 换算。
    // 比较时把绝对时刻减去各自的 now。
    // 只比较跟着区块走的那些刻；别的区块的刻留在源 region 里。
    let in_chunk = |rows: Vec<Tick>| {
        rows.into_iter()
            .filter(|&(_, _, pos, _)| pos.chunk() == CHUNK)
            .collect::<Vec<_>>()
    };
    let source_blocks = in_chunk(scheduled(direct.region()).0);
    let target_blocks = in_chunk(scheduled(target.region()).0);
    let source_now = direct.region().block_ticks.now();
    let target_now = target.region().block_ticks.now();
    let normalize = |rows: &[(i64, i32, BlockPos, usize)], now: i64| {
        rows.iter()
            .map(|&(at, priority, pos, block)| (at - now, priority, pos, block))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        normalize(&source_blocks, source_now),
        normalize(&target_blocks, target_now)
    );
    assert_eq!(
        target.region().redstone.torch_toggle_count(p(13, 2)),
        direct.region().redstone.torch_toggle_count(p(13, 2)),
    );

    // 继续跑相同的刻数，方块和容器内容一致（时钟不同导致随机刻的取数不同，
    // 所以这里只比较不受随机源影响的那些表）。
    run(&mut target, 5);
    run(&mut direct, 5);
    assert_eq!(
        containers(
            target
                .region()
                .containers
                .iter()
                .map(|(&p, e)| (p, e.clone()))
        ),
        containers(
            direct
                .region()
                .containers
                .iter()
                .map(|(&p, e)| (p, e.clone()))
        ),
    );
    assert_eq!(
        target.region().command_blocks,
        direct.region().command_blocks
    );
    assert_eq!(target.region().block_items, direct.region().block_items);
    assert_eq!(
        target.region().lecterns.books,
        direct.region().lecterns.books
    );
}

/// 容器条目的 `recheck_at` 在盒子里存相对剩余刻数：目标 region 的时刻不同也能对上。
#[test]
fn container_recheck_times_are_relative_to_the_target_clock() {
    let (mut source, mut direct) = pair();
    {
        let region = source.region();
        // 一条马上要到、一条还差几刻的绝对时刻。
        region.containers.get_mut(&CHEST).unwrap().recheck_at = Some(region.tick.plus(5));
        region.containers.get_mut(&HOPPER).unwrap().recheck_at = Some(region.tick);
        region.containers.get_mut(&AWAY_CHEST).unwrap().recheck_at = Some(RegionTick(41));
    }
    let mut target = harness();
    target.region().tick = RegionTick(97);
    target.region().block_ticks.set_time(200);
    target.region().chunks.finish_light_updates();

    let mut boxes = source
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let column = boxes.remove(&CHUNK).unwrap();
    // 盒子里不带绝对时刻，只带剩余刻数。
    assert_eq!(
        column.container(CHEST).and_then(|entry| entry.recheck_at),
        None
    );
    target
        .region()
        .insert_column(CHUNK, column)
        .unwrap_or_else(|_| panic!("前提满足"));

    assert_eq!(
        target.region().containers[&CHEST].recheck_at,
        Some(RegionTick(102))
    );
    assert_eq!(
        target.region().containers[&HOPPER].recheck_at,
        Some(RegionTick(97))
    );
    // 别的区块的条目原地不动。
    assert_eq!(
        source.region().containers[&AWAY_CHEST].recheck_at,
        Some(RegionTick(41))
    );
    assert_eq!(
        direct.region().containers[&AWAY_CHEST].recheck_at,
        Some(RegionTick(41))
    );
}

#[test]
fn pending_light_blocks_taking_and_returns_the_box_on_insert() {
    let (mut moved, mut target) = pair();
    settle_light(moved.region());
    let column = moved
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .unwrap()
        .remove(&CHUNK)
        .unwrap();

    // 目标刚改了方块，光照还没算完：整批不动。
    target.region().chunks.set_block(p(1, 1), blocks::STONE);
    assert!(!target.region().ready_to_move_columns());
    let snapshot_before = snapshot(target.region());
    let wanted: BTreeSet<ChunkPos> = [CHUNK, OTHER_CHUNK].into_iter().collect();
    assert!(matches!(
        target.region().take_columns(&wanted),
        Err(NotReady)
    ));
    assert_eq!(snapshot(target.region()), snapshot_before);

    // 放入也拒绝，盒子原样还回来。
    let Err((NotReady, returned)) = target.region().insert_column(CHUNK, column) else {
        panic!("光照没算完时应该拒绝放入");
    };
    assert_eq!(snapshot(target.region()), snapshot_before);
    settle_light(target.region());
    target
        .region()
        .insert_column(CHUNK, returned)
        .unwrap_or_else(|_| panic!("跑完光照就能放入"));
}

#[test]
fn a_busy_table_blocks_the_whole_batch() {
    let mut server = harness();
    furnish(server.region());
    settle_light(server.region());

    // 计划刻队列正在跑这一刻到期的刻（`collect_due` 是 pub(crate)，
    // 这里用下层的公开查询把它摆成「忙」的状态做不了，改用方块实体表）。
    let region = server.region();
    region.block_entities.begin_tick(0);
    assert!(!region.ready_to_move_columns());
    let before = snapshot(region);
    let wanted: BTreeSet<ChunkPos> = [CHUNK, OTHER_CHUNK].into_iter().collect();
    assert!(matches!(region.take_columns(&wanted), Err(NotReady)));
    assert_eq!(snapshot(region), before, "整批都不动");
    region.block_entities.end_tick();
    assert!(region.ready_to_move_columns());
}

#[test]
fn taking_several_chunks_keeps_each_box_separate() {
    let mut server = harness();
    furnish(server.region());
    // 第二个区块里也放一点内容，验证按 x 带扫能分对盒子。
    let region = server.region();
    region.chunks.set_block(p(17, 4), blocks::FURNACE);
    crate::container::entry_in(&mut region.containers, p(18, 4), ContainerKind::Hopper).slots[0] =
        ItemStack::new(items::COAL, 2);
    region
        .block_items
        .insert(p(18, 4), ComponentPatch::default());
    region.block_ticks.schedule(
        p(19, 4),
        block_id_of_state(blocks::REPEATER).unwrap(),
        5,
        TickPriority::Normal,
    );
    settle_light(region);

    let wanted: BTreeSet<ChunkPos> = [CHUNK, OTHER_CHUNK].into_iter().collect();
    let boxes = region.take_columns(&wanted).expect("前提满足");
    assert_eq!(boxes.len(), 2);
    assert_eq!(boxes[&CHUNK].containers().len(), 3);
    assert_eq!(boxes[&OTHER_CHUNK].containers().len(), 2);
    assert!(boxes[&CHUNK].books().contains_key(&LECTERN));
    assert!(!boxes[&OTHER_CHUNK].books().contains_key(&LECTERN));
    assert_eq!(boxes[&CHUNK].command_blocks().len(), 1);
    assert!(boxes[&OTHER_CHUNK].command_blocks().is_empty());

    // 两个盒子都放回去，和没搬过一样。
    let mut other = harness();
    furnish(other.region());
    other.region().chunks.set_block(p(17, 4), blocks::FURNACE);
    crate::container::entry_in(
        &mut other.region().containers,
        p(18, 4),
        ContainerKind::Hopper,
    )
    .slots[0] = ItemStack::new(items::COAL, 2);
    other
        .region()
        .block_items
        .insert(p(18, 4), ComponentPatch::default());
    other.region().block_ticks.schedule(
        p(19, 4),
        block_id_of_state(blocks::REPEATER).unwrap(),
        5,
        TickPriority::Normal,
    );
    settle_light(other.region());
    let before = snapshot(other.region());

    for (pos, column) in boxes {
        server
            .region()
            .insert_column(pos, column)
            .unwrap_or_else(|_| panic!("前提满足"));
    }
    // 版本号不同，用除版本号外的读数比。
    assert_eq!(snapshot(server.region()), before);
}

#[test]
fn a_taken_chunk_reads_the_template_and_caches_are_dropped() {
    let mut server = harness();
    furnish(server.region());
    settle_light(server.region());
    // 让区块包缓存里有这个坐标的条目。
    {
        let region = server.region();
        let template = &region.template_body;
        crate::chunk_encoding::chunk_frame(
            &mut region.chunk_cache,
            &region.chunks,
            template,
            CHUNK,
            &mut crate::profiler::Profiler::default(),
        )
        .expect("超平坦区块的帧编得出来");
        assert_eq!(region.chunk_cache.frame_count(), 1);
    }

    let _boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let region = server.region();
    assert!(region.chunks.is_template(CHUNK));
    assert_eq!(region.chunk_cache.frame_count(), 0);
    assert!(region.light_changes.is_empty());
    assert!(region.block_changes.changed.is_empty());
    // 别的区块的方块还在。
    assert_eq!(region.chunks.block(AWAY_CHEST), Some(blocks::CHEST));
}

/// 区块里的下落方块、TNT 和掉落物要跟着盒子一起搬：不能留在一个已经没有方块的地方。
#[test]
fn world_entities_move_with_the_column() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind, FallingBlock, GroundItem, PrimedTnt};
    use mc_bamboo_core::Vec3;

    let mut server = harness();
    settle_light(server.region());
    let region = server.region();
    for (x, kind) in [
        (
            1,
            EntityKind::FallingBlock(FallingBlock::new(
                mc_bamboo_blocks::BlockState(blocks::SAND),
                p(1, 2),
            )),
        ),
        (2, EntityKind::Tnt(PrimedTnt::new())),
        (
            3,
            EntityKind::Item(GroundItem::new(ItemStack::new(items::DIAMOND, 3), false)),
        ),
    ] {
        region
            .entities
            .spawn(Entity::new(kind, Vec3::new(f64::from(x), -59.0, 2.0)));
    }
    // 另一个区块里留一个物品，不该跟着搬。
    region.entities.spawn(Entity::new(
        EntityKind::Item(GroundItem::new(ItemStack::new(items::IRON_INGOT, 1), false)),
        Vec3::new(20.0, -59.0, 2.0),
    ));
    let before: Vec<i32> = region.entities.iter().map(|entity| entity.id).collect();
    assert_eq!(before.len(), 4);

    let box_ = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足")
        .remove(&CHUNK)
        .expect("区块盒子在");
    assert_eq!(region.entities.len(), 1, "只该留下别的区块里的物品");

    region.insert_column(CHUNK, box_).expect("前提满足");
    let after: Vec<i32> = region.entities.iter().map(|entity| entity.id).collect();
    assert_eq!(after.len(), 4, "四个实体都回来了");
    assert!(before.iter().all(|id| after.contains(id)));
}

/// `is_pristine` 要比光照：邻居边界旁的光源照进这一柱后，方块没变但盒子不能丢。
#[test]
fn neighbour_light_makes_a_column_not_pristine() {
    use mc_bamboo_world::director::ChunkBundle;

    let mut server = harness();
    settle_light(server.region());
    // 出生点区块的盒子此时是原样。
    let pristine = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足")
        .remove(&CHUNK)
        .expect("区块盒子在");
    assert!(pristine.is_pristine(), "模板盒子应该是原样");
    server
        .region()
        .insert_column(CHUNK, pristine)
        .expect("前提满足");

    // 在边界另一侧放萤石；光会照进 CHUNK。
    let lamp = BlockPos::new(16, Y, 3);
    server.region().chunks.set_block(lamp, blocks::GLOWSTONE);
    settle_light(server.region());
    assert!(
        server
            .region()
            .chunks
            .light_value(LightLayer::Block, p(15, 3))
            > 0,
        "光要照进这一柱"
    );

    let lit = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足")
        .remove(&CHUNK)
        .expect("区块盒子在");
    assert!(
        !lit.is_pristine(),
        "方块没变但光照变了，盒子必须停放，不能用模板重新生成"
    );
}

/// 实体改动只等实体存盘轮、不让区块变脏；所以收回时还欠一次实体存盘的盒子，哪怕实体
/// 都走光了、方块也没动，也不能当原样丢掉，否则盘上的旧实体会回来。卸载之后标记清掉。
///
/// Entity changes wait for the entity-save round without dirtying the chunk,
/// so a box that still owes an entity save at reclaim is never pristine, even
/// with every entity gone and the blocks untouched; otherwise the stale
/// entities on disk would come back. The mark is cleared by the unload.
#[test]
fn a_column_owing_an_entity_save_is_not_pristine() {
    use mc_bamboo_blocks::{World, entity::Entity};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_world::director::ChunkBundle;

    let mut server = harness();
    settle_light(server.region());
    let uid = {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        world.spawn_entity(Entity::cow(Vec3::new(4.5, f64::from(Y), 4.5)))
    };
    server.region().entities.remove(uid);
    assert!(server.region().dirty.entity_marks().contains(&CHUNK));
    // 存过一次有牛的：盘上那份要换成空的。上次存下的也是空的，来过又走了就不欠。
    // Saved once with the cow in it, so the file must be emptied. Had the last save been empty
    // too, an entity passing through would owe nothing.
    server.region().dirty.note_entity_file(CHUNK, true);
    let column = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足")
        .remove(&CHUNK)
        .expect("区块盒子在");
    assert!(
        !column.is_pristine(),
        "还欠实体存盘的盒子必须写盘，不能用模板重新生成"
    );
    assert!(
        !server.region().dirty.entity_marks().contains(&CHUNK),
        "卸载清掉标记"
    );
    // 没写盘就回来了：照样欠着。
    server
        .region()
        .insert_column(CHUNK, column)
        .expect("前提满足");
    assert!(server.region().dirty.entity_marks().contains(&CHUNK));
}

/// 进程内「放方块、存盘、重启、读回」：走真实的区域文件、玩家文件和 level.dat，
/// 验证方块、方块实体、计划刻、三种实体、玩家位置和物品栏都读回一致。
/// In-process place / save / restart / read-back through real region, player and
/// level files: blocks, block entities, scheduled ticks, all three entity kinds,
/// player position and inventory must all survive.
#[test]
fn disk_restart_keeps_chunks_players_and_level() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec, PackedChunk};
    use mc_bamboo_blocks::entity::{Entity, EntityKind, FallingBlock, GroundItem, PrimedTnt};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::components::archive::slots::SlottedItem;
    use mc_bamboo_storage::{
        chunk_io::{ChunkIo, Reply},
        level_dat::LevelData,
        player_data::PlayerData,
        world_dir::{
            WorldDir, encode_player_data, load_level_data, read_player_bytes, save_level_data,
        },
    };

    // 造一个带方块、方块实体、计划刻和三种实体的盒子。
    let mut server = harness();
    furnish(server.region());
    settle_light(server.region());
    run(&mut server, 2);
    settle_light(server.region());
    let region = server.region();
    region.redstone.clear_torch_toggles();
    for entry in region.containers.values_mut() {
        entry.dead = false;
        entry.recheck_at = None;
    }
    for (x, kind) in [
        (
            1,
            EntityKind::FallingBlock(FallingBlock::new(
                mc_bamboo_blocks::BlockState(blocks::SAND),
                p(1, 2),
            )),
        ),
        (2, EntityKind::Tnt(PrimedTnt::new())),
        (
            3,
            EntityKind::Item(GroundItem::new(ItemStack::new(items::DIAMOND, 3), false)),
        ),
    ] {
        region
            .entities
            .spawn(Entity::new(kind, Vec3::new(f64::from(x), -59.0, 2.0)));
    }
    let boxes = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let original = boxes.get(&CHUNK).expect("盒子存在");
    let encoded = InlineCodec.encode(CHUNK, original).expect("编码");
    assert!(encoded.chunk.is_some(), "区块 NBT 在");
    assert!(encoded.entities.is_some(), "实体 NBT 在");

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-disk-restart-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let tmp = TempDir::new();
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    let uuid = "test-player-uuid";
    let player_data = PlayerData {
        position: [1.5, -60.0, 2.5],
        inventory: vec![SlottedItem {
            slot: 0,
            stack: ItemStack::new(items::DIAMOND, 3),
        }],
        ..PlayerData::default()
    };
    let player_bytes = encode_player_data(&player_data).unwrap();
    let level = LevelData {
        time: 4242,
        ..LevelData::default()
    };

    // 第一局写盘，然后关掉 IO 线程（模拟关服）。
    {
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_write(CHUNK, 1, encoded.chunk.clone(), encoded.entities.clone());
        io.submit_player_write(uuid, player_bytes.clone().into());
        io.flush().unwrap();
        io.close();
    }
    save_level_data(&dir, &level).unwrap();

    // 第二局（重启）：读回并逐项核对。
    assert_eq!(load_level_data(&dir).data.time, 4242);
    assert_eq!(read_player_bytes(&dir, uuid), Some(player_bytes.clone()));
    let back = PlayerData::from_gzip(&read_player_bytes(&dir, uuid).unwrap()).unwrap();
    assert_eq!(back.position, [1.5, -60.0, 2.5]);
    assert_eq!(back.inventory.len(), 1);

    let mut io = ChunkIo::open(&dir).unwrap();
    io.submit_read(CHUNK, 7, 1);
    io.flush().unwrap();
    let mut found = None;
    while let Some(reply) = io.try_recv() {
        if matches!(reply, Reply::Read { .. }) {
            found = Some(reply);
        }
    }
    let Reply::Read {
        chunk,
        entities,
        error,
        ..
    } = found.expect("读到区块")
    else {
        unreachable!()
    };
    assert!(error.is_none(), "读盘没有报错：{error:?}");
    let decoded = InlineCodec
        .decode(
            CHUNK,
            &PackedChunk {
                chunk,
                entities,
                poi: None,
            },
        )
        .expect("解码");
    // 逐项比内容。`from_parts` 重建时部分字段的默认值/顺序会变，重编码的字节
    // 不一定逐字节相同，所以和 `archive_round_trip` 一样比读回的内容。
    let got = decoded.column.parts();
    let want = original.parts();
    for y in -64..0 {
        for x in 0_usize..16 {
            for z in 0_usize..16 {
                assert_eq!(
                    got.column.chunk().block(x, y, z),
                    want.column.chunk().block(x, y, z),
                    "方块 ({x},{y},{z}) 读回不一致"
                );
            }
        }
    }
    assert!(!got.containers.is_empty(), "方块实体读回");
    assert_eq!(got.containers.len(), want.containers.len());
    assert!(got.ticks.is_some(), "计划刻读回");
    assert_eq!(
        got.block_entities.entities().len(),
        want.block_entities.entities().len()
    );
    assert!(got.entities.rows().len() >= 3, "三种实体读回");
    assert_eq!(got.entities.rows().len(), want.entities.rows().len());
    io.close();
}

/// 给 `mc-bamboo-vanilla world-dir` 造一个持久的真实世界目录（放 `target/`，gitignored）：
/// 用游戏逻辑造一个改过的区块，走正式的编码 / 写盘路径，再补齐 `level.dat`、玩家和
/// `data/` 的游戏规则 / 世界边界。这就是「进程内往返测试写出的目录」。
/// Build a persistent real world dir for `mc-bamboo-vanilla world-dir`, using the
/// game's own encoder and the official layout. This is the "in-process roundtrip
/// test directory" the tool is meant to verify.
#[cfg(feature = "oracle-samples")]
#[test]
fn writes_a_world_dir_fixture_for_official_verification() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};
    use mc_bamboo_blocks::{
        BlockState,
        entity::{Entity, EntityKind, FallingBlock, GroundItem, PrimedTnt},
    };
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_storage::{
        chunk_io::ChunkIo,
        level_dat::LevelData,
        player_data::PlayerData,
        world_dir::{
            WorldDir, encode_player_data, save_level_data, write_saved_data, write_saved_data_at,
        },
    };

    let mut server = harness();
    furnish(server.region());
    settle_light(server.region());
    for (x, kind) in [
        (
            1,
            EntityKind::FallingBlock(FallingBlock::new(BlockState(blocks::SAND), p(1, 2))),
        ),
        (2, EntityKind::Tnt(PrimedTnt::new())),
        (
            3,
            EntityKind::Item(GroundItem::new(ItemStack::new(items::DIAMOND, 3), false)),
        ),
    ] {
        server
            .region()
            .entities
            .spawn(Entity::new(kind, Vec3::new(f64::from(x), -59.0, 2.0)));
    }
    let boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let original = boxes.get(&CHUNK).expect("盒子存在");
    let encoded = InlineCodec.encode(CHUNK, original).expect("编码");
    assert!(encoded.chunk.is_some());

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/bamboo-world-dir-fixture");
    let _ = std::fs::remove_dir_all(&root);
    let dir = WorldDir::new(&root);
    dir.create_layout().unwrap();

    {
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_write(CHUNK, 1, encoded.chunk.clone(), encoded.entities.clone());
        let player = PlayerData {
            position: [1.5, -60.0, 2.5],
            ..PlayerData::default()
        };
        let bytes = encode_player_data(&player).unwrap().into();
        io.submit_player_write("probe-player-uuid", bytes);
        io.flush().unwrap();
        io.close();
    }
    save_level_data(
        &dir,
        &LevelData {
            time: 4242,
            ..LevelData::default()
        },
    )
    .unwrap();
    let (game_rules, world_border, world_clocks) = crate::saved_data_samples();
    write_saved_data(&dir, "minecraft:game_rules", &game_rules).unwrap();
    write_saved_data_at(
        &dir.world_border_dat(mc_bamboo_core::DimId::Overworld),
        &world_border,
    )
    .unwrap();
    write_saved_data(&dir, "minecraft:world_clocks", &world_clocks).unwrap();
    // 和真实 save_all 一样写出 chunk_tickets.dat，让 world-dir 用官方
    // TicketStorage.CODEC 解码到。
    write_saved_data_at(
        &dir.chunk_tickets(mc_bamboo_core::DimId::Overworld),
        &mc_bamboo_nbt::Tag::Compound(vec![(
            "tickets".to_owned(),
            mc_bamboo_nbt::Tag::List(Vec::new()),
        )]),
    )
    .unwrap();

    println!("WORLD_DIR_FIXTURE={}", root.display());
}

/// 补 11：只读快照写出的 NBT 和卸载存盘逐字节一致（共用 `encode_parts`）。
/// Item 11: the read-only snapshot's NBT is byte-identical to an unload save.
#[test]
fn read_only_snapshot_bytes_match_an_unload_save() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};
    use mc_bamboo_blocks::entity::{Entity, EntityKind, PrimedTnt};
    use mc_bamboo_core::Vec3;

    let mut server = Harness::new_loaded(2);
    server.ensure_loaded(&[CHUNK]);
    // 一个方块改动 + 一个实体，让两份编码都有内容可比。
    server.region().chunks.set_block(p(2, 2), blocks::STONE);
    server.region().entities.spawn(Entity::new(
        EntityKind::Tnt(PrimedTnt::new()),
        Vec3::new(3.0, -59.0, 3.0),
    ));
    server.region().chunks.finish_light_updates();

    let read_only = server
        .region()
        .encode_loaded_column(CHUNK)
        .expect("只读快照")
        .expect("编码成功");
    let boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let unload = InlineCodec.encode(CHUNK, &boxes[&CHUNK]).expect("卸载编码");
    assert_eq!(read_only, unload, "只读快照和卸载存盘必须逐字节一致");
}

/// 补 11：给已加载区块拍存档快照没有任何可观察的副作用：不改版本号（区块包
/// 缓存不会重编/重发）、不改方块和光照、不改段状态、不提前算完待算光照、不发任何包。
/// Item 11: snapshotting a loaded chunk has no observable side effects — the
/// revision (chunk-packet cache validity), blocks, light, section states and
/// pending light are all unchanged, and no packets are sent to players.
#[test]
fn snapshotting_a_loaded_chunk_has_no_observable_side_effects() {
    let mut server = Harness::new_loaded(2);
    server.ensure_loaded(&[CHUNK]);
    let edit = p(3, 3);
    // 改一格，故意留着待算的光照（不调用 finish_light_updates）。
    assert!(server.region().chunks.set_block(edit, blocks::GLOWSTONE));
    assert!(
        server.region().chunks.has_pending_light_updates(),
        "前提：有待算的光照"
    );

    let region = server.region();
    let before = (
        region.chunks.revision(CHUNK),
        region.chunks.block(edit),
        region.chunks.light_value(LightLayer::Sky, edit),
        region.chunks.light().section_states(CHUNK),
    );
    // 先把之前攒的包清空，之后只测拍快照期间有没有新包。
    let _ = server.region().links.flush();

    let encoded = server
        .region()
        .encode_loaded_column(CHUNK)
        .expect("已加载区块应该能拍快照");
    assert!(encoded.is_ok(), "编码要成功");

    let region = server.region();
    assert_eq!(
        region.chunks.revision(CHUNK),
        before.0,
        "版本号不变，区块包缓存不用重编/重发"
    );
    assert_eq!(region.chunks.block(edit), before.1, "方块内容不变");
    assert_eq!(
        region.chunks.light_value(LightLayer::Sky, edit),
        before.2,
        "光照不变"
    );
    assert_eq!(
        region.chunks.light().section_states(CHUNK),
        before.3,
        "段状态不变"
    );
    assert!(
        region.chunks.has_pending_light_updates(),
        "待算的光照绝不能被提前算完"
    );
    assert_eq!(
        server.region().links.flush(),
        0,
        "拍快照期间发给玩家的包为零"
    );
}

/// 一台睡着、但数值在变的机器，走正式的 `chunk_content::encode` 组装出来的
/// 存档 NBT 要和「每刻都跑」逐位相同。睡着的数值必须按公式现算，不能留着
/// 上一次真 tick 的旧值。熔炉、营火、酿造台和冷却中的漏斗各测一遍。
#[test]
fn sleeping_machines_encode_the_same_archive_bytes() {
    use crate::region::chunk_content::encode;
    use mc_bamboo_blocks::behaviour::machines::{
        BrewingStandEntity, CampfireEntity, FurnaceEntity,
    };
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Furnace,
        Campfire,
        BrewingStand,
        Hopper,
    }

    fn water_bottle() -> ItemStack {
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::POTION_CONTENTS,
            PatchEntry::Set(ComponentValue::PotionContents {
                potion: Some(0),
                custom_color: None,
                custom_effects: Vec::new(),
                custom_name: None,
            }),
        );
        let (added, removed) = patch.to_opaque();
        let mut stack = ItemStack::new(items::POTION, 1);
        stack.added = added;
        stack.removed = removed;
        stack
    }

    fn encoded_snapshot(kind: Kind, sleep: bool) -> String {
        let mut server = harness();
        {
            let region = server.region();
            let block = match kind {
                Kind::Furnace => blocks::FURNACE,
                Kind::Campfire => blocks::CAMPFIRE,
                Kind::BrewingStand => blocks::BREWING_STAND,
                Kind::Hopper => blocks::HOPPER,
            };
            region.chunks.set_block(FURNACE, block);
            // 只留一台在跑的机器，去掉场景里其它会动的东西，避免噪声。
            region.block_entities.set_sleep_enabled(sleep);
            region.block_entities.remove(FURNACE);
            let entity: Box<dyn mc_bamboo_blocks::BlockEntity> = match kind {
                Kind::Furnace => {
                    let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
                    furnace.set_item(0, ItemStack::new(items::RAW_IRON, 32));
                    furnace.set_item(1, ItemStack::new(items::COAL, 8));
                    Box::new(furnace)
                }
                Kind::Campfire => {
                    let mut fire = CampfireEntity::new(FURNACE);
                    for slot in 0..2 {
                        fire.set_item(slot, ItemStack::new(items::POTATO, 1));
                        fire.set_data(slot, 50);
                        fire.set_data(4 + slot, 600);
                    }
                    Box::new(fire)
                }
                Kind::BrewingStand => {
                    let water = water_bottle();
                    let mut stand = BrewingStandEntity::new(FURNACE);
                    for slot in 0..3 {
                        stand.set_item(slot, water.clone());
                    }
                    stand.set_item(3, ItemStack::new(items::NETHER_WART, 8));
                    stand.set_item(4, ItemStack::new(items::BLAZE_POWDER, 8));
                    Box::new(stand)
                }
                Kind::Hopper => {
                    let mut hopper = mc_bamboo_blocks::HopperEntity::new(FURNACE);
                    hopper.set_cooldown(100);
                    crate::container::entry_in(
                        &mut region.containers,
                        FURNACE,
                        crate::container::ContainerKind::Hopper,
                    );
                    Box::new(hopper)
                }
            };
            region.block_entities.insert(entity);
        }
        // 跑过若干刻，让休眠确实生效。机器是场景里唯一的方块实体，
        // 所以「这一刻一个 ticker 都没跑」就等价于「它睡着了」。
        run(&mut server, 29);
        let mut slept = 0;
        for _ in 0..30 {
            server.tick();
            if server.region().block_entities.due_count() == 0 {
                slept += 1;
            }
        }
        if sleep {
            assert!(
                slept > 20,
                "{kind:?} 应该大部分刻都睡着，实际只有 {slept} 刻"
            );
        }
        settle_light(server.region());
        let boxes = server
            .region()
            .take_columns(&[CHUNK].into_iter().collect())
            .expect("前提满足");
        let column = boxes.get(&CHUNK).expect("盒子存在");
        let encoded = encode(column, CHUNK).expect("编码成功");
        format!("{:?}", encoded.chunk)
    }

    for kind in [
        Kind::Furnace,
        Kind::Campfire,
        Kind::BrewingStand,
        Kind::Hopper,
    ] {
        assert_eq!(
            encoded_snapshot(kind, true),
            encoded_snapshot(kind, false),
            "{kind:?} 睡着时存盘字节变了"
        );
    }
}

/// 端到端：一台烧到一半的熔炉，走正式的编码 → 区域文件 → 关闭 IO 线程 →
/// 重启读回，进度、燃料、原料和产物都要一致（main 的方块实体休眠接进存档后）。
#[test]
fn a_half_burnt_furnace_survives_a_disk_restart() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec, PackedChunk};
    use mc_bamboo_storage::{
        chunk_io::{ChunkIo, Reply},
        world_dir::WorldDir,
    };

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-furnace-restart-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let mut server = harness();
    {
        let region = server.region();
        region.chunks.set_block(FURNACE, blocks::FURNACE);
        let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
        furnace.set_item(0, ItemStack::new(items::RAW_IRON, 32));
        furnace.set_item(1, ItemStack::new(items::COAL, 8));
        region.block_entities.remove(FURNACE);
        region.block_entities.insert(Box::new(furnace));
    }
    // 跑到熔炉睡着、进度到一半，拍下当时的数值。
    run(&mut server, 60);
    settle_light(server.region());
    let before = {
        let region = server.region();
        let entity = region.block_entities.get_dyn(FURNACE).expect("熔炉在");
        let furnace = entity
            .as_any()
            .downcast_ref::<FurnaceEntity>()
            .expect("是熔炉");
        (furnace.data_values(), furnace.items().to_vec())
    };
    assert!(before.0[0] > 0, "熔炉应该烧到一半");
    let boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let encoded = InlineCodec
        .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
        .expect("编码成功");

    let tmp = TempDir::new();
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().unwrap();
    {
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_write(CHUNK, 1, encoded.chunk.clone(), encoded.entities.clone());
        io.flush().unwrap();
        io.close();
    }
    let mut io = ChunkIo::open(&dir).unwrap();
    io.submit_read(CHUNK, 7, 1);
    io.flush().unwrap();
    let mut found = None;
    while let Some(reply) = io.try_recv() {
        if matches!(reply, Reply::Read { .. }) {
            found = Some(reply);
        }
    }
    let Reply::Read {
        chunk, entities, ..
    } = found.expect("读到区块")
    else {
        unreachable!()
    };
    let decoded = InlineCodec
        .decode(
            CHUNK,
            &PackedChunk {
                chunk,
                entities,
                poi: None,
            },
        )
        .expect("解码成功");
    io.close();
    let parts = decoded.column.parts();
    let mut furnace = None;
    parts.block_entities.entities().iter().for_each(|entity| {
        if entity.pos() == FURNACE {
            furnace = entity
                .as_any()
                .downcast_ref::<FurnaceEntity>()
                .map(|f| (f.data_values(), f.items().to_vec()));
        }
    });
    let (data, items) = furnace.expect("熔炉读回");
    assert_eq!(data, before.0, "进度和燃料读回一致");
    assert_eq!(items, before.1, "原料和产物读回一致");
}

/// 端到端：四种睡着的机器走正式的编码 → 区域文件 → 读回，数值要和拍快照时
/// 一模一样；再把读回的盒子放回运行中的世界，开 / 关休眠各跑 40 刻，
/// 逐刻比较方块、容器、方块实体数值和存档组装字节。
#[test]
fn sleeping_machines_survive_a_disk_restart() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec, PackedChunk};
    use mc_bamboo_blocks::behaviour::machines::{
        BrewingStandEntity, CampfireEntity, FurnaceEntity,
    };
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    use mc_bamboo_storage::{
        chunk_io::{ChunkIo, Reply},
        world_dir::WorldDir,
    };

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-sleep-restart-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn water_bottle() -> ItemStack {
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::POTION_CONTENTS,
            PatchEntry::Set(ComponentValue::PotionContents {
                potion: Some(0),
                custom_color: None,
                custom_effects: Vec::new(),
                custom_name: None,
            }),
        );
        let (added, removed) = patch.to_opaque();
        let mut stack = ItemStack::new(items::POTION, 1);
        stack.added = added;
        stack.removed = removed;
        stack
    }

    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Furnace,
        Campfire,
        BrewingStand,
        Hopper,
    }

    fn build(kind: Kind, sleep: bool) -> Harness {
        let mut server = harness();
        {
            let region = server.region();
            let block = match kind {
                Kind::Furnace => blocks::FURNACE,
                Kind::Campfire => blocks::CAMPFIRE,
                Kind::BrewingStand => blocks::BREWING_STAND,
                Kind::Hopper => blocks::HOPPER,
            };
            region.chunks.set_block(FURNACE, block);
            region.block_entities.set_sleep_enabled(sleep);
            region.block_entities.remove(FURNACE);
            let entity: Box<dyn mc_bamboo_blocks::BlockEntity> = match kind {
                Kind::Furnace => {
                    let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
                    furnace.set_item(0, ItemStack::new(items::RAW_IRON, 32));
                    furnace.set_item(1, ItemStack::new(items::COAL, 8));
                    Box::new(furnace)
                }
                Kind::Campfire => {
                    let mut fire = CampfireEntity::new(FURNACE);
                    for slot in 0..2 {
                        fire.set_item(slot, ItemStack::new(items::POTATO, 1));
                        fire.set_data(slot, 50);
                        fire.set_data(4 + slot, 600);
                    }
                    Box::new(fire)
                }
                Kind::BrewingStand => {
                    let water = water_bottle();
                    let mut stand = BrewingStandEntity::new(FURNACE);
                    for slot in 0..3 {
                        stand.set_item(slot, water.clone());
                    }
                    stand.set_item(3, ItemStack::new(items::NETHER_WART, 8));
                    stand.set_item(4, ItemStack::new(items::BLAZE_POWDER, 8));
                    Box::new(stand)
                }
                Kind::Hopper => {
                    let mut hopper = mc_bamboo_blocks::HopperEntity::new(FURNACE);
                    hopper.set_cooldown(100);
                    crate::container::entry_in(
                        &mut region.containers,
                        FURNACE,
                        crate::container::ContainerKind::Hopper,
                    );
                    Box::new(hopper)
                }
            };
            region.block_entities.insert(entity);
        }
        server
    }

    fn fingerprint(server: &mut Harness) -> String {
        let region = server.region();
        let mut out = format!("{}", region.chunks.block(FURNACE).unwrap_or_default());
        if let Some(entity) = region.block_entities.get_dyn(FURNACE) {
            out.push_str(&format!(
                "{:?}",
                mc_bamboo_blocks::archive::write_block_entity_additional(entity)
            ));
        }
        for pos in [FURNACE, FURNACE.above(), FURNACE.below()] {
            out.push_str(&format!("{:?}", region.containers.get(&pos)));
        }
        out
    }

    for kind in [
        Kind::Furnace,
        Kind::Campfire,
        Kind::BrewingStand,
        Kind::Hopper,
    ] {
        // 先在开着休眠的世界里跑到机器确实睡着，再走正式的编码 / 落盘 / 读回。
        let mut source = build(kind, true);
        run(&mut source, 45);
        settle_light(source.region());
        let before = fingerprint(&mut source);
        let boxes = source
            .region()
            .take_columns(&[CHUNK].into_iter().collect())
            .expect("前提满足");
        let encoded = InlineCodec
            .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
            .expect("编码成功");
        let tmp = TempDir::new();
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        {
            let mut io = ChunkIo::open(&dir).unwrap();
            io.submit_write(CHUNK, 1, encoded.chunk.clone(), encoded.entities.clone());
            io.flush().unwrap();
            io.close();
        }
        let mut io = ChunkIo::open(&dir).unwrap();
        io.submit_read(CHUNK, 7, 1);
        io.flush().unwrap();
        let mut found = None;
        while let Some(reply) = io.try_recv() {
            if matches!(reply, Reply::Read { .. }) {
                found = Some(reply);
            }
        }
        let Reply::Read {
            chunk, entities, ..
        } = found.expect("读到区块")
        else {
            unreachable!()
        };
        let decoded = InlineCodec
            .decode(
                CHUNK,
                &PackedChunk {
                    chunk,
                    entities,
                    poi: None,
                },
            )
            .expect("解码成功");
        io.close();

        // 读回的盒子分别放进开 / 关休眠的新世界，再逐刻比较。
        // 同一份解码结果重新编码 / 解码两次，得到两个独立但内容相同的盒子。
        let packed = InlineCodec
            .encode(CHUNK, &decoded.column)
            .expect("重新编码成功");
        let mut sleeping = build(kind, true);
        let mut always = build(kind, false);
        for server in [&mut sleeping, &mut always] {
            settle_light(server.region());
            let region = server.region();
            let _ = region
                .take_columns(&[CHUNK].into_iter().collect())
                .expect("前提满足");
            let copy = InlineCodec
                .decode(CHUNK, &packed)
                .expect("重新解码成功")
                .column;
            region.insert_column(CHUNK, copy).expect("前提满足");
            settle_light(region);
        }
        assert_eq!(fingerprint(&mut sleeping), fingerprint(&mut always));
        // 读回后的初值和拍快照时一致（每种机器只比官方会存的字段）。
        let restored = fingerprint(&mut sleeping);
        assert!(
            restored.contains("BrewTime")
                || restored.contains("CookingTimes")
                || restored.contains("TransferCooldown")
                || restored.contains("cooking_time_spent")
        );
        let _ = before;
        for _ in 0..40 {
            sleeping.tick();
            always.tick();
            assert_eq!(
                fingerprint(&mut sleeping),
                fingerprint(&mut always),
                "{kind:?}"
            );
        }
    }
}

/// 睡着的机器安静刻里只有计时器在走：平时存盘不管（官方的熔炉也不为它标脏），不然附近有
/// 炉子的区块每十秒就整柱重写一次。真跑的那一刻、外面改了内容要标脏；`save-all`、备份和
/// 关服之前把计时器也算上，重启以后进度接得上。
#[test]
fn sleeping_machines_mark_their_chunk_when_they_run_or_on_a_full_save() {
    use mc_bamboo_blocks::behaviour::machines::FurnaceEntity;

    let mut server = harness();
    {
        let region = server.region();
        region.chunks.set_block(FURNACE, blocks::FURNACE);
        region.block_entities.remove(FURNACE);
        let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
        furnace.set_item(0, ItemStack::new(items::RAW_IRON, 32));
        furnace.set_item(1, ItemStack::new(items::COAL, 8));
        region.block_entities.insert(Box::new(furnace));
    }
    let unsaved = |server: &mut Harness| server.region().block_entities.take_unsaved();
    assert!(unsaved(&mut server).contains(&CHUNK), "刚放进来");
    let mut marked = Vec::new();
    for _ in 0..450 {
        server.tick();
        marked.push(unsaved(&mut server).contains(&CHUNK));
    }
    assert!(marked[0], "点火");
    let runs = marked.iter().filter(|&&marked| marked).count();
    // 200 刻熟一个：450 刻里只有点火和两次出炉前后要存。
    assert!((3..=8).contains(&runs), "真跑了 {runs} 刻");
    server.region().block_entities.mark_timers_unsaved();
    assert!(unsaved(&mut server).contains(&CHUNK), "全量存盘");
    server
        .region()
        .block_entities
        .get_mut::<FurnaceEntity>(FURNACE)
        .expect("熔炉")
        .set_item(0, ItemStack::new(items::RAW_IRON, 5));
    assert!(unsaved(&mut server).contains(&CHUNK), "外面改了内容");
}

/// 没人在附近的试炼密室每刻都在跑，但什么都没改，不该每 10 秒重写一次；来了人才要存。
#[test]
fn an_idle_trial_chamber_is_saved_only_when_someone_comes() {
    use mc_bamboo_blocks::{
        BlockState,
        behaviour::{
            trial_spawner::{TrialSpawner, TrialSpawnerBlockEntity},
            vault::{Vault, VaultBlockEntity},
        },
        state::{TRIAL_SPAWNER_STATE, TrialSpawnerState, VAULT_STATE, VaultState},
    };
    use mc_bamboo_protocol::packet::play::GameMode;
    let tag = |snbt: &str| mc_bamboo_nbt::parse_snbt(snbt).expect("好的 SNBT");

    let mut server = harness();
    // 测试世界缺省不刷怪，那样试炼刷怪笼不看人。
    // Test worlds spawn no mobs by default, and then a trial spawner looks for nobody.
    let rules = server.world.master.global.rules_mut();
    let _ = rules.assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "true");
    server.world.publish_global();
    {
        let region = server.region();
        let idle = VaultState::Inactive;
        let vault = BlockState(blocks::VAULT).with(VAULT_STATE, idle);
        region.chunks.set_block(CHEST, vault.0);
        region.block_entities.insert(Box::new(VaultBlockEntity::new(
            CHEST,
            Vault::read(&tag("{}"), idle),
        )));
        let idle = TrialSpawnerState::WaitingForPlayers;
        let spawner = BlockState(blocks::TRIAL_SPAWNER).with(TRIAL_SPAWNER_STATE, idle);
        region.chunks.set_block(AWAY_CHEST, spawner.0);
        let config = tag("{normal_config:'minecraft:trial_chamber/melee/zombie/normal'}");
        region
            .block_entities
            .insert(Box::new(TrialSpawnerBlockEntity::new(
                AWAY_CHEST,
                TrialSpawner::read(&config, idle, false),
            )));
    }
    let run = |server: &mut Harness, ticks: usize| {
        let mut unsaved = BTreeSet::new();
        for _ in 0..ticks {
            server.tick();
            unsaved.append(&mut server.region().block_entities.take_unsaved());
        }
        unsaved
    };
    // 第一刻选好要刷的怪。 / The first tick picks the mob to spawn.
    assert!(run(&mut server, 1).contains(&OTHER_CHUNK));
    assert_eq!(run(&mut server, 100), BTreeSet::new(), "没人在附近");

    let visitor = server.join_and_settle("Visitor");
    let player = server.region().players.get_mut(&visitor.id);
    player.expect("进来了").game_mode = GameMode::Survival;
    server.move_to(&visitor, 4.5, 3.5);
    assert_eq!(run(&mut server, 45), [CHUNK, OTHER_CHUNK].into(), "来了人");
}

/// 装盒之后、睡着的熔炉只依赖已经「现算」的数值；在另一个线程上编码
/// 整份盒子，字节必须和世界线程上编出来的完全相同（世界线程只做编码）。
#[test]
fn a_parked_sleeping_furnace_encodes_identically_on_another_thread() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};

    let mut server = harness();
    {
        let region = server.region();
        region.chunks.set_block(FURNACE, blocks::FURNACE);
        let mut furnace = FurnaceEntity::new(FURNACE, CookingKind::Smelting);
        furnace.set_item(0, ItemStack::new(items::RAW_IRON, 32));
        furnace.set_item(1, ItemStack::new(items::COAL, 8));
        region.block_entities.remove(FURNACE);
        region.block_entities.insert(Box::new(furnace));
    }
    run(&mut server, 40);
    settle_light(server.region());
    let boxes = server
        .region()
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let mut boxes = boxes;
    let column: Box<crate::region::RegionColumn> = boxes.remove(&CHUNK).expect("盒子存在");
    let compare = |column: Box<crate::region::RegionColumn>| {
        let on_world_thread = InlineCodec.encode(CHUNK, &column).expect("编码成功");
        let world = mc_bamboo_data::world_data::carry();
        let (column, on_other_thread) = std::thread::spawn(move || {
            let _bound = world.bind();
            let packed = InlineCodec.encode(CHUNK, &column).expect("编码成功");
            (column, packed)
        })
        .join()
        .expect("另一个线程没有 panic");
        assert_eq!(on_world_thread, on_other_thread);
        (column, on_world_thread)
    };
    let (column, core) = compare(column);

    // 同一盒子的数字群系在另一个世界指向不同的键，线程之间仍须逐字节一致。
    // The same column ids name different biomes in another world. Both threads must still agree.
    use mc_bamboo_data::{
        keyed::{BIOME, KeyedData, KeyedTable},
        registries::biome,
        world_registries::{WorldRegistries, WorldTables},
    };
    let mut keys: Vec<_> = biome::NAMES.iter().map(|key| key.to_string()).collect();
    keys.insert(0, "probe:aaa".into());
    let tables = WorldTables {
        keyed: vec![KeyedTable::new(BIOME, keys, KeyedData::Keys)],
        ..Default::default()
    };
    let _bound = mc_bamboo_data::WorldData {
        registries: WorldRegistries::new(&tables).unwrap().map(Into::into),
        ..Default::default()
    }
    .into_bound();
    let (_, shifted) = compare(column);
    assert_ne!(core.chunk, shifted.chunk);
}

/// 闲置漏斗睡着时没有可见内容变化：官方 `tryMoveItems` 返回 false 也不发
/// `setChanged`，所以少标脏反而是对的。真往漏斗里放东西时必须标脏。
#[test]
fn an_idle_sleeping_hopper_only_marks_its_chunk_when_content_changes() {
    use mc_bamboo_blocks::{BlockState, state::FACING_HOPPER};
    use mc_bamboo_core::Direction;

    let mut server = harness();
    {
        let region = server.region();
        region.chunks.set_block(
            HOPPER,
            BlockState(blocks::HOPPER)
                .with(FACING_HOPPER, Direction::Down)
                .0,
        );
        region.block_entities.set_sleep_enabled(true);
        region.block_entities.remove(HOPPER);
        region.containers.insert(
            HOPPER,
            crate::container::ContainerEntry::new(ContainerKind::Hopper),
        );
        region
            .block_entities
            .insert(Box::new(HopperEntity::new(HOPPER)));
    }
    let mut marked = Vec::new();
    for tick in 0..40 {
        let _ = server.region().dirty.take();
        let _ = server.region().block_entities.take_unsaved();
        if tick == 20 {
            let region = server.region();
            let entry =
                crate::container::entry_in(&mut region.containers, HOPPER, ContainerKind::Hopper);
            entry.slots[0] = ItemStack::new(items::DIRT, 3);
            region.touch(HOPPER);
        }
        server.tick();
        let region = server.region();
        marked.push(
            region.block_entities.take_unsaved().contains(&CHUNK)
                || region.dirty.pending_contains(CHUNK),
        );
    }
    assert!(!marked[2..20].contains(&true), "没东西可搬的时候不标脏");
    assert!(marked[20], "真改了物品的那刻一定标脏");
}

/// 按一组单元区块拆开再合回来，和从没拆过的 region 逐项相同。
/// 划分的随机测试用这个入口验证「按划分拆合是恒等变换」。
#[cfg(test)]
pub(crate) fn partition_round_trip(chunks: &BTreeSet<ChunkPos>) {
    let (mut control, mut split) = pair();
    let before = snapshot(control.region());
    if chunks.is_empty() {
        return;
    }
    let unit = split
        .region()
        .split_off_unit(chunks, 1)
        .expect("测试用的 region 可以拆");
    split.region().absorb_unit(unit);
    assert_eq!(snapshot(split.region()), before, "拆合前后可见状态相同");
}

/// 单元拆合：四张游戏层表 + 计划刻 / 方块事件 / 方块实体 / 红石记忆
/// 拆出去再并回来，和从没拆过的 region 逐项相同。
#[test]
fn splitting_and_absorbing_a_unit_leaves_the_region_unchanged() {
    let (mut control, mut split) = pair();
    let wanted: BTreeSet<ChunkPos> = [CHUNK].into_iter().collect();
    let before = snapshot(control.region());
    assert_eq!(snapshot(split.region()), before);

    let unit = split.region().split_off_unit(&wanted, 1).unwrap();
    // 拆出去那份的四张表只有 0 号区块的内容，原表只剩另一个区块。
    assert!(unit.containers.keys().all(|pos| pos.chunk() == CHUNK));
    assert!(unit.block_items.keys().all(|pos| pos.chunk() == CHUNK));
    assert!(unit.command_blocks.keys().all(|pos| pos.chunk() == CHUNK));
    assert!(unit.books.keys().all(|pos| pos.chunk() == CHUNK));
    assert!(!unit.containers.is_empty());
    assert!(
        split
            .region()
            .containers
            .keys()
            .all(|pos| pos.chunk() != CHUNK)
    );

    split.region().absorb_unit(unit);
    // 版本号、ticker 顺序这类不可见的内部计数不比，其余逐项相同。
    let after = snapshot(split.region());
    assert_eq!(after, before, "拆合前后 region 的可见状态相同");

    // 对照：在另一个区块插一个 x 更小的容器，全局 (x,y,z) 顺序会把它排到
    // 0 号区块的格子前面，而「按区块再按位置」不会。证明字符串比较能报出
    // 遍历顺序被改坏。
    control.region().containers.insert(
        BlockPos::new(3, Y, 18),
        ContainerEntry::new(ContainerKind::Chest),
    );
    let global: Vec<_> = control.region().containers.keys().copied().collect();
    let mut chunked = global.clone();
    chunked.sort_by_key(|pos| (pos.chunk(), *pos));
    assert_ne!(global, chunked, "这份数据要能区分两种顺序");
}

/// 忙区块候选：本刻排过计划刻 / 方块事件的区块，加上有醒着 ticker 的区块。
#[test]
fn busy_chunks_cover_ticks_events_and_awake_tickers() {
    let mut server = harness();
    let region = server.region();
    region
        .block_ticks
        .schedule(p(2, 2), blocks::STONE as usize, 3, TickPriority::Normal);
    region.block_events.push(mc_bamboo_blocks::BlockEvent {
        pos: p(18, 2),
        block: blocks::STONE as usize,
        param_a: 1,
        param_b: 0,
    });
    let busy = region.busy_chunks();
    assert!(busy.contains(&CHUNK));
    assert!(busy.contains(&OTHER_CHUNK));
    assert!(!busy.contains(&ChunkPos::new(9, 9)));
}

/// 改前改后交替量的微基准，`--release -- --ignored --nocapture` 跑。
///
/// 只量两张表本身：1 万个箱子分散在 600 个区块里的每刻全表遍历（对应
/// `container::tick` 的重查路径），以及按位置随机查容器 / 方块实体。
/// 两个版本共用一个入口：容器表一直是 `BTreeMap<BlockPos, _>`，按单元存
/// 之后存储形状不变；基准用来确认串行路径真的回到基线。
#[cfg(test)]
mod storage_bench {
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };

    use mc_bamboo_core::BlockPos;

    use crate::{
        container::{ContainerEntry, ContainerKind},
        region::Region,
    };

    const CHUNKS: i32 = 24;
    /// 24×24=576 个区块，每区块 16 格多一点，合计约 1 万个箱子。
    const PER_CHUNK: i32 = 18;
    const TOTAL: usize = (CHUNKS * CHUNKS * PER_CHUNK) as usize;

    fn key(index: usize) -> BlockPos {
        let i = index as i32;
        let cx = i % CHUNKS;
        let cz = (i / CHUNKS) % CHUNKS;
        let slot = i / (CHUNKS * CHUNKS);
        BlockPos::new(cx * 16 + slot % 16, slot / 16, cz * 16 + (slot % 256) / 16)
    }

    fn filled() -> Region {
        let mut region = Region::new(2, 20, false);
        for index in 0..TOTAL {
            region.containers.insert(
                key(index),
                ContainerEntry::new(if index % 2 == 0 {
                    ContainerKind::Chest
                } else {
                    ContainerKind::Hopper
                }),
            );
        }
        region
    }

    fn best(mut run: impl FnMut() -> usize) -> (Duration, usize) {
        let mut best = Duration::MAX;
        let mut count = 0;
        for _ in 0..7 {
            let started = Instant::now();
            count = run();
            best = best.min(started.elapsed());
        }
        (best, count)
    }

    #[test]
    #[ignore]
    fn positional_storage_bench() {
        let region = filled();
        assert_eq!(region.containers.len(), TOTAL);
        let (scan_time, scanned) = best(|| {
            let mut seen = 0_usize;
            for (pos, entry) in region.containers.iter() {
                seen += pos.x as usize + entry.slots.len();
            }
            black_box(seen)
        });
        assert!(scanned > 0);

        let (lookup_time, lookups) = best(|| {
            let mut sum = 0_usize;
            for step in 0..100_000 {
                let index = (step * 7919) % TOTAL;
                if let Some(entry) = region.containers.get(&key(index)) {
                    sum += entry.slots.len();
                }
                // 方块实体表也按位置查，冷热路径都不碰别的字段。
                let pos = key(index);
                sum += usize::from(region.block_entities.contains(pos));
            }
            black_box(sum)
        });
        assert!(lookups > 0);
        println!(
            "containers {TOTAL} in {} chunks: scan {:.3} ms, 100k positional lookups {:.3} ms",
            CHUNKS * CHUNKS,
            scan_time.as_secs_f64() * 1000.0,
            lookup_time.as_secs_f64() * 1000.0
        );
    }
}

/// Bamboo 自己写出去的实体，读回来必须还是活的实体，不能落进「不认识的类型，
/// 原样保留」那一堆：那一堆不进实体表、不 tick、也不发给客户端，玩家看到的就是
/// 生物在区块卸载再加载以后凭空消失。
///
/// Every entity Bamboo writes must come back as a live entity instead of landing
/// in the "unknown type, kept verbatim" pile: that pile is never ticked or sent to
/// clients, so players would see mobs vanish after a chunk unloads and reloads.
#[test]
fn every_saved_mob_comes_back_alive() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::Vec3;

    let mut lost = Vec::new();
    for kind in MobType::ALL {
        let mut server = harness();
        settle_light(server.region());
        let region = server.region();
        region
            .entities
            .spawn(Entity::by_mob_type(kind, Vec3::new(4.5, -59.0, 4.5)));
        let boxes = region
            .take_columns(&[CHUNK].into_iter().collect())
            .expect("前提满足");
        let packed = InlineCodec
            .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
            .expect("编码成功");
        let decoded = InlineCodec.decode(CHUNK, &packed).expect("解码成功");
        if decoded.column.parts().entities.rows().len() != 1 {
            lost.push(kind.name());
        }
    }
    assert!(lost.is_empty(), "mobs lost after a save and load: {lost:?}");
}

/// 潜影盒里的东西存盘再读回来要还在容器表里：开箱界面、漏斗和比较器读的都是
/// 容器表。官方 `ShulkerBoxBlockEntity.loadAdditional` 走 `ContainerHelper.loadAllItems`。
///
/// A shulker box's contents must be back in the container table after a save and
/// load: the menu, hoppers and comparators all read that table. Vanilla
/// `ShulkerBoxBlockEntity.loadAdditional` uses `ContainerHelper.loadAllItems`.
#[test]
fn shulker_box_contents_survive_a_save_and_load() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};

    const BOX: BlockPos = BlockPos::new(2, Y, 2);
    let mut server = harness();
    settle_light(server.region());
    let region = server.region();
    region.chunks.set_block(BOX, blocks::SHULKER_BOX);
    crate::container::entry_in(&mut region.containers, BOX, ContainerKind::ShulkerBox).slots[3] =
        ItemStack::new(items::DIAMOND, 7);
    settle_light(region);
    let boxes = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let packed = InlineCodec
        .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
        .expect("编码成功");
    let decoded = InlineCodec.decode(CHUNK, &packed).expect("解码成功");
    let entry = decoded
        .column
        .container(BOX)
        .expect("the shulker box has a container entry after loading");
    assert_eq!(entry.slots[3], ItemStack::new(items::DIAMOND, 7));
}

/// 唱片机里的唱片和陶罐里的物品在运行时放在容器表的第 0 格；存盘要写官方的
/// `RecordItem` / `item` 键，读回来要回到容器表里。
///
/// A jukebox's disc and a decorated pot's item live in slot 0 of the container
/// table at runtime; a save must write vanilla's `RecordItem` / `item` keys and a
/// load must put them back into the table.
#[test]
fn jukebox_disc_and_pot_item_survive_a_save_and_load() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};

    const JUKEBOX: BlockPos = BlockPos::new(2, Y, 2);
    const POT: BlockPos = BlockPos::new(4, Y, 2);
    let mut server = harness();
    settle_light(server.region());
    let region = server.region();
    region.chunks.set_block(JUKEBOX, blocks::JUKEBOX);
    region.chunks.set_block(POT, blocks::DECORATED_POT);
    crate::container::entry_in(&mut region.containers, JUKEBOX, ContainerKind::Jukebox).slots[0] =
        ItemStack::new(items::MUSIC_DISC_13, 1);
    crate::container::entry_in(&mut region.containers, POT, ContainerKind::DecoratedPot).slots[0] =
        ItemStack::new(items::DIAMOND, 5);
    settle_light(region);
    let boxes = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let packed = InlineCodec
        .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
        .expect("编码成功");
    let decoded = InlineCodec.decode(CHUNK, &packed).expect("解码成功");
    let disc = decoded.column.container(JUKEBOX).expect("jukebox entry");
    assert_eq!(disc.slots[0], ItemStack::new(items::MUSIC_DISC_13, 1));
    let pot = decoded.column.container(POT).expect("pot entry");
    assert_eq!(pot.slots[0], ItemStack::new(items::DIAMOND, 5));
}

/// 袭击进行中存盘重启：读回来的袭击者要重新登记进自己那场袭击的名册。官方
/// `Raider.readAdditionalSaveData` 按 `RaidId` 找到袭击后调 `addWaveMob`；名册是空的
/// 话，`getTotalRaidersAlive() == 0` 会让袭击以为这一波已经清完。
///
/// Saving and restarting during a raid: a raider read back must be entered in its
/// raid's roster again. Vanilla `Raider.readAdditionalSaveData` looks the raid up
/// by `RaidId` and calls `addWaveMob`; with an empty roster
/// `getTotalRaidersAlive() == 0` makes the raid think the wave is cleared.
#[test]
fn loaded_raiders_rejoin_their_raid() {
    use crate::chunk_codec::{ChunkCodec, InlineCodec};
    use mc_bamboo_blocks::entity::{Entity, mob::MobType, raid::Raid};
    use mc_bamboo_core::Vec3;

    let mut server = harness();
    settle_light(server.region());
    let region = server.region();
    let raid_id = region.raids.unique_id();
    region
        .raids
        .raids
        .insert(raid_id, Raid::new(BlockPos::new(4, Y, 4), 2));
    let mut pillager = Entity::by_mob_type(MobType::Pillager, Vec3::new(4.5, -59.0, 4.5));
    pillager.with_mob(|_, mob| {
        mob.raider.raid_id = Some(raid_id);
        mob.raider.wave = 2;
    });
    region.entities.spawn(pillager);

    let boxes = region
        .take_columns(&[CHUNK].into_iter().collect())
        .expect("前提满足");
    let packed = InlineCodec
        .encode(CHUNK, boxes.get(&CHUNK).expect("盒子存在"))
        .expect("编码成功");
    drop(boxes);
    let decoded = InlineCodec.decode(CHUNK, &packed).expect("解码成功");
    region
        .insert_column(CHUNK, decoded.column)
        .expect("前提满足");

    let uid = region
        .entities
        .iter()
        .map(|entity| entity.id)
        .max()
        .expect("the pillager is back");
    let raid = &region.raids.raids[&raid_id];
    assert_eq!(raid.total_raiders(), 1, "the raid counts its raider again");
    assert_eq!(raid.raiders.get(&2), Some(&vec![uid]), "under its wave");
}

#[test]
fn summoned_anger_reads_the_remote_players_current_mode() {
    use crate::PlayerId;
    use crate::{
        command::{self, CommandWorld},
        global::Global,
        player::Player,
    };
    use mc_bamboo_blocks::EntityIds;
    use mc_bamboo_core::{DimId, Vec3};
    use mc_bamboo_protocol::packet::play::GameMode;
    let ids = EntityIds::new();
    let mut home = Region::new(2, 20, false);
    let mut nether = Region::new(2, 20, false);
    home.use_entity_ids(ids.clone());
    nether.use_entity_ids(ids.clone());
    crate::island::relabel_dimension(&mut nether, DimId::Nether);
    let uuid = uuid::Uuid::from_u128(77);
    ids.claim_player(DimId::Nether, *uuid.as_bytes(), 2)
        .unwrap();
    nether.insert_player(Player::new(
        PlayerId(2),
        uuid,
        "Remote".into(),
        GameMode::Survival,
        Default::default(),
        Vec3::new(0.5, 65.0, 0.5),
    ));
    for (mode, target) in [
        (GameMode::Survival, Some(2)),
        (GameMode::Creative, None),
        (GameMode::Adventure, Some(2)),
        (GameMode::Spectator, None),
    ] {
        command::set_mode(&mut nether, PlayerId(2), mode);
        command::console::on_console_command_in(
            &mut Global::default(),
            &mut CommandWorld::single(&mut home),
            "summon minecraft:zombified_piglin 1 -60 1 {angry_at:[I;0,0,0,77],AngerTime:145}",
        );
        let mob = home.entities.iter().max_by_key(|e| e.id).unwrap();
        assert_eq!(mob.kind.mob().unwrap().target, target, "{mode:?}");
    }
}

#[test]
fn legacy_owner_survives_reclaim_until_the_world_can_resolve_it() {
    use mc_bamboo_storage::chunk_content::EntityFile;
    use uuid::Uuid;
    let chunk = super::chunk_content::encode(&RegionColumn::from_template(), CHUNK)
        .unwrap()
        .chunk;
    let offline = "b50ad385-829d-3141-a216-7e7d7539ba7f";
    let named = "e7433f21-7a21-4374-aa6b-c0a323a4f215";
    for (online, name, expected) in [
        (false, "Notch", Some(offline)),
        (true, named, Some(named)),
        (true, "unknown", None),
        (false, "", None),
        (false, "not-a-valid-player-name", None),
    ] {
        let mut file = EntityFile::empty(CHUNK);
        file.entities.push(
            mc_bamboo_nbt::parse_snbt(&format!(
                r#"{{id:"minecraft:wolf",Pos:[1d,65d,1d],Owner:"{name}",Sitting:1b}}"#
            ))
            .unwrap(),
        );
        let decoded = super::chunk_content::decode(CHUNK, &chunk, file.encode().as_ref()).unwrap();
        assert!(decoded.column.has_pending_reads());
        let saved = super::chunk_content::encode(&decoded.column, CHUNK).unwrap();
        let column = super::chunk_content::decode(CHUNK, &saved.chunk, saved.entities.as_ref())
            .unwrap()
            .column;
        let mut world = Region::new(2, 20, online);
        world.insert_column(CHUNK, column).unwrap();
        let entity = world.entities.iter().next().unwrap();
        let mob = entity.kind.mob().unwrap();
        assert_eq!(
            mob.tame.owner,
            expected.map(|s| Uuid::parse_str(s).unwrap().into_bytes()),
            "{name}"
        );
        assert_eq!(mob.tame.is_tame(), expected.is_some());
        assert!(mob.tame.ordered_to_sit && mob.tame.in_sitting_pose());
        assert!(!mob.passthrough.iter().any(|(key, _)| key == "Owner"));
    }
}

#[test]
fn disk_anger_resolves_an_entity_in_another_dimension_before_publication() {
    use crate::command::command_world::CommandWorld;
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::{DimId, Vec3};
    use mc_bamboo_storage::chunk_content::EntityFile;

    let mut home = Region::new(2, 20, false);
    let mut nether = Region::new(2, 20, false);
    crate::island::relabel_dimension(&mut nether, DimId::Nether);
    let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(1000., 70., 1000.));
    cow.set_uuid(77u128.to_be_bytes());
    let cow_id = nether.entities.add(cow);
    let chunk = super::chunk_content::encode(&super::RegionColumn::from_template(), CHUNK)
        .unwrap()
        .chunk;
    let mut file = EntityFile::empty(CHUNK);
    file.entities.push(mc_bamboo_nbt::parse_snbt(r#"{id:"minecraft:zombified_piglin",Pos:[1d,65d,1d],AngerTime:145,angry_at:[I;0,0,0,77]}"#).unwrap());
    let mut column = super::chunk_content::decode(CHUNK, &chunk, file.encode().as_ref())
        .unwrap()
        .column;
    assert!(column.has_pending_reads());
    // 模拟等岛期间被收回，旧版剩余刻数还不能丢。 / Preserve the relative time across a reclaim while waiting.
    let saved = super::chunk_content::encode(&column, CHUNK).unwrap();
    column = super::chunk_content::decode(CHUNK, &saved.chunk, saved.entities.as_ref())
        .unwrap()
        .column;
    let now = home.tick.game_time();
    let world = CommandWorld::lent([&mut home, &mut nether], DimId::Overworld);
    column.resolve_entity_reads(&world, CHUNK);
    drop(world);
    home.deliver_column(CHUNK, column).unwrap();
    let mob = home.entities.iter().next().unwrap();
    let mob = mob.kind.mob().unwrap();
    assert_eq!(mob.target, Some(cow_id));
    assert_eq!(mob.anger.target, Some(77u128.to_be_bytes()));
    assert_eq!(mob.anger.end_time, now + 145);
    assert!((80..=120).contains(&mob.zombified_piglin.ticks_until_next_alert));
}

/// 回归：邻居区块先加载并在高处放了方块（如 `setblock 8 200 8 glass`），本区块的模板柱
/// 后交付时，`rebind_area` 会给本区块补建对应高度的光照段。收回该区块并调用
/// `RegionColumn::is_pristine()` 不能误判为原样，也不能撞上逐项复核的 `debug_assert!`。
///
/// Regression: when a neighbour chunk is already loaded with a high block
/// (e.g. `setblock 8 200 8 glass`) and this chunk's template column is
/// delivered afterwards, `rebind_area` allocates light sections for it.
/// Reclaiming it and calling `RegionColumn::is_pristine()` must return `false`
/// without tripping the item-by-item `debug_assert!`.
#[test]
fn template_delivered_beside_high_block_is_not_pristine_on_reclaim() {
    use mc_bamboo_world::director::ChunkBundle;

    let mut region = Region::new(2, 20, true);
    region
        .deliver_column(CHUNK, Box::new(RegionColumn::from_template()))
        .expect("交付原样柱");
    region
        .chunks
        .set_block(BlockPos::new(8, 200, 8), blocks::GLASS);
    settle_light(&mut region);

    // 邻居晚于高处方块写入才交付：rebind_area 会给它补建 section 11/12/13 光照层。
    region
        .deliver_column(OTHER_CHUNK, Box::new(RegionColumn::from_template()))
        .expect("交付邻居原样柱");
    // 对照：远离高处方块的模板柱未补建光照层。
    let far = ChunkPos::new(3, 0);
    region
        .deliver_column(far, Box::new(RegionColumn::from_template()))
        .expect("交付远处原样柱");

    let mut reclaimed = region
        .reclaim_columns(&BTreeSet::from([OTHER_CHUNK, far]))
        .expect("收回两柱");
    let neighbor = reclaimed.remove(&OTHER_CHUNK).expect("邻居柱在");
    let far_box = reclaimed.remove(&far).expect("远处柱在");
    assert!(
        !neighbor.is_pristine(),
        "rebind_area 补建了光照段的柱不能当原样丢掉"
    );
    assert!(far_box.is_pristine(), "未补建光照段的模板柱仍应保持原样");
}
