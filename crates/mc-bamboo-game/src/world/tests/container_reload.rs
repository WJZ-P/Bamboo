//! 有内容的方块读盘之后再被碰一下，东西不能丢也不能多：放方块和物品、关服存盘、
//! 重开读盘、开界面 / 漏斗抽 / 挖掉、再关服存盘、再重开，逐种数物品。
//!
//! Blocks with contents must neither lose nor duplicate items when touched after a
//! load from disk: place the block with items, shut down (save), reopen (load),
//! open it / let a hopper pull from it / break it, shut down again, reopen again and
//! count every item, block by block.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{
    BlockState,
    behaviour::machines::{BrewingStandEntity, CampfireEntity, FurnaceEntity},
    entity_container_items,
    state::{
        HAS_BOOK, HAS_RECORD, LIT, SLOT_0_OCCUPIED, SLOT_1_OCCUPIED, SLOT_2_OCCUPIED,
        SLOT_3_OCCUPIED, SLOT_4_OCCUPIED, SLOT_5_OCCUPIED,
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand};
use mc_bamboo_data::{blocks, items, registries::data_component_type};
use mc_bamboo_nbt::{Accounter, Tag, read_named};
use mc_bamboo_protocol::{
    components::ComponentValue,
    item::ItemStack,
    packet::play::{GameMode, PlayRequest, PlayerActionKind},
};

use crate::{
    container::ContainerKind,
    region::Region,
    world::tests::{Client, D6TempDir, Harness},
};

/// 出生点所在的区块，所有方块都放在这里。
///
/// The spawn chunk; every block of the scene is in it.
const CHUNK: ChunkPos = ChunkPos::new(0, 0);
/// 被测的方块：玩家（出生在 8.5, -60, 8.5）够得着，又不和玩家重叠。
///
/// The block under test: within reach of the player (spawned at 8.5, -60, 8.5)
/// without overlapping them.
const AT: BlockPos = BlockPos::new(10, -60, 10);
/// 漏斗放在被测方块正下方（替换地面），从上面抽东西。
///
/// The hopper goes right below the block (replacing the ground) and pulls from above.
const BELOW: BlockPos = BlockPos::new(10, -61, 10);
/// 同一区块里的另一格：改它让区块一定再存一次。
///
/// Another cell of the same chunk: editing it forces the chunk to be saved again.
const ELSEWHERE: BlockPos = BlockPos::new(2, -60, 2);

/// 方块里的东西放在哪张表里。
///
/// Which table holds the block's contents.
#[derive(Clone, Copy)]
enum Store {
    /// 容器表（`Region::containers`）。
    ///
    /// The container table (`Region::containers`).
    Table(ContainerKind),
    /// 熔炉 / 烟熏炉 / 高炉的活方块实体（种类由方块实体 id 定）。
    ///
    /// The live furnace, smoker or blast furnace entity (the id picks the kind).
    Furnace,
    /// 酿造台的活方块实体。
    ///
    /// The live brewing stand entity.
    Brewing,
    /// 营火的活方块实体。
    ///
    /// The live campfire entity.
    Campfire,
    /// 讲台表里的书。
    ///
    /// The book in the lectern table.
    Lectern,
}

/// 一种被测方块。
///
/// One kind of block under test.
struct Case {
    name: &'static str,
    state: u32,
    /// 存档里的方块实体 id。
    ///
    /// The block entity id in the save.
    block_entity: &'static str,
    store: Store,
    /// 槽位、物品、数量。
    ///
    /// Slot, item and count.
    items: &'static [(usize, i32, i32)],
    /// 右键时点哪一面，哪一点（方块内的相对坐标）。
    ///
    /// The face and the point within the block a use clicks.
    face: Direction,
    cursor: (f32, f32, f32),
}

/// 被碰的方式。
///
/// How the block is touched after the load.
#[derive(Clone, Copy, Debug)]
enum Touch {
    /// 空手右键（开界面、取唱片、晃陶罐、拿书……），再关界面。
    ///
    /// Use with an empty hand (open a menu, eject a disc, wobble a pot, take a
    /// book, ...), then close the menu.
    Use,
    /// 下面放一个漏斗跑一阵（抽走一部分）。
    ///
    /// Run a hopper below for a while (it takes some items).
    Hopper,
    /// 下面放一个漏斗一直跑到抽空。
    ///
    /// Run a hopper below until the block is empty.
    Drain,
    /// 创造模式挖掉。
    ///
    /// Break it in creative mode.
    Break,
}

const TOP: (Direction, (f32, f32, f32)) = (Direction::Up, (0.5, 1.0, 0.5));
const FRONT: (Direction, (f32, f32, f32)) = (Direction::North, (0.5, 0.75, 0.0));

const BIG: &[(usize, i32, i32)] = &[
    (0, items::DIAMOND, 7),
    (13, items::IRON_INGOT, 20),
    (26, items::EMERALD, 3),
];
const NINE: &[(usize, i32, i32)] = &[(0, items::DIAMOND, 7), (8, items::EMERALD, 3)];

fn table(
    name: &'static str,
    state: u32,
    block_entity: &'static str,
    kind: ContainerKind,
    items: &'static [(usize, i32, i32)],
) -> Case {
    Case {
        name,
        state,
        block_entity,
        store: Store::Table(kind),
        items,
        face: TOP.0,
        cursor: TOP.1,
    }
}

fn furnace(name: &'static str, state: u32, block_entity: &'static str) -> Case {
    // 没有燃料，不会烧；输出格有东西，漏斗从下面抽得到。
    // No fuel, so nothing cooks; the output slot is filled so a hopper below can pull.
    Case {
        name,
        state,
        block_entity,
        store: Store::Furnace,
        items: &[(0, items::RAW_IRON, 4), (2, items::IRON_INGOT, 5)],
        face: TOP.0,
        cursor: TOP.1,
    }
}

fn bookshelf_state() -> u32 {
    BlockState(blocks::CHISELED_BOOKSHELF)
        .with(SLOT_0_OCCUPIED, true)
        .with(SLOT_1_OCCUPIED, true)
        .with(SLOT_2_OCCUPIED, false)
        .with(SLOT_3_OCCUPIED, false)
        .with(SLOT_4_OCCUPIED, true)
        .with(SLOT_5_OCCUPIED, false)
        .0
}

fn cases() -> Vec<Case> {
    vec![
        table(
            "chest",
            blocks::CHEST,
            "minecraft:chest",
            ContainerKind::Chest,
            BIG,
        ),
        table(
            "trapped_chest",
            blocks::TRAPPED_CHEST,
            "minecraft:trapped_chest",
            ContainerKind::Chest,
            BIG,
        ),
        table(
            "copper_chest",
            blocks::COPPER_CHEST,
            "minecraft:chest",
            ContainerKind::Chest,
            BIG,
        ),
        table(
            "barrel",
            blocks::BARREL,
            "minecraft:barrel",
            ContainerKind::Barrel,
            BIG,
        ),
        table(
            "shulker_box",
            blocks::SHULKER_BOX,
            "minecraft:shulker_box",
            ContainerKind::ShulkerBox,
            BIG,
        ),
        table(
            "red_shulker_box",
            blocks::RED_SHULKER_BOX,
            "minecraft:shulker_box",
            ContainerKind::ShulkerBox,
            BIG,
        ),
        table(
            "hopper",
            blocks::HOPPER,
            "minecraft:hopper",
            ContainerKind::Hopper,
            &[(0, items::DIAMOND, 7), (4, items::EMERALD, 3)],
        ),
        table(
            "dispenser",
            blocks::DISPENSER,
            "minecraft:dispenser",
            ContainerKind::Dispenser,
            NINE,
        ),
        table(
            "dropper",
            blocks::DROPPER,
            "minecraft:dropper",
            ContainerKind::Dropper,
            NINE,
        ),
        table(
            "crafter",
            blocks::CRAFTER,
            "minecraft:crafter",
            ContainerKind::Crafter,
            NINE,
        ),
        Case {
            face: FRONT.0,
            cursor: FRONT.1,
            ..table(
                "chiseled_bookshelf",
                bookshelf_state(),
                "minecraft:chiseled_bookshelf",
                ContainerKind::ChiseledBookshelf,
                &[
                    (0, items::BOOK, 1),
                    (1, items::WRITABLE_BOOK, 1),
                    (4, items::BOOK, 1),
                ],
            )
        },
        table(
            "jukebox",
            BlockState(blocks::JUKEBOX).with(HAS_RECORD, true).0,
            "minecraft:jukebox",
            ContainerKind::Jukebox,
            &[(0, items::MUSIC_DISC_13, 1)],
        ),
        table(
            "decorated_pot",
            blocks::DECORATED_POT,
            "minecraft:decorated_pot",
            ContainerKind::DecoratedPot,
            &[(0, items::DIAMOND, 5)],
        ),
        Case {
            face: FRONT.0,
            cursor: (0.5, 0.5, 0.0),
            ..table(
                "shelf",
                blocks::OAK_SHELF,
                "minecraft:shelf",
                ContainerKind::Shelf,
                &[(0, items::DIAMOND, 7), (2, items::EMERALD, 3)],
            )
        },
        furnace("furnace", blocks::FURNACE, "minecraft:furnace"),
        furnace("smoker", blocks::SMOKER, "minecraft:smoker"),
        furnace(
            "blast_furnace",
            blocks::BLAST_FURNACE,
            "minecraft:blast_furnace",
        ),
        Case {
            name: "brewing_stand",
            state: blocks::BREWING_STAND,
            block_entity: "minecraft:brewing_stand",
            store: Store::Brewing,
            // 没有水瓶也没有燃料：不会酿，也不会吃掉烈焰粉。
            // No water bottles and no fuel: nothing brews and no blaze powder is used.
            items: &[(0, items::GLASS_BOTTLE, 1), (3, items::NETHER_WART, 2)],
            face: TOP.0,
            cursor: TOP.1,
        },
        Case {
            name: "campfire",
            // 熄灭的营火不烤东西，几刻之内物品不会变。
            // An unlit campfire cooks nothing, so the items stay as they are.
            state: BlockState(blocks::CAMPFIRE).with(LIT, false).0,
            block_entity: "minecraft:campfire",
            store: Store::Campfire,
            items: &[(0, items::BEEF, 1), (2, items::POTATO, 1)],
            face: TOP.0,
            cursor: TOP.1,
        },
        Case {
            name: "soul_campfire",
            state: BlockState(blocks::SOUL_CAMPFIRE).with(LIT, false).0,
            block_entity: "minecraft:campfire",
            store: Store::Campfire,
            items: &[(1, items::BEEF, 1)],
            face: TOP.0,
            cursor: TOP.1,
        },
        Case {
            name: "lectern",
            state: BlockState(blocks::LECTERN).with(HAS_BOOK, true).0,
            block_entity: "minecraft:lectern",
            store: Store::Lectern,
            items: &[(0, items::WRITABLE_BOOK, 1)],
            face: TOP.0,
            cursor: TOP.1,
        },
    ]
}

/// 物品名到总数。
///
/// Item name to total count.
type Counts = BTreeMap<&'static str, i32>;

fn item_name(item: i32) -> &'static str {
    items::ITEMS
        .get(item as usize)
        .map_or("minecraft:unknown", |item| item.name)
}

/// 数一叠，连带它 `container` 组件里的东西（挖掉的潜影盒）。方块本身的物品不算。
///
/// Count a stack and whatever its `container` component holds (a broken shulker
/// box). The block's own item is not counted.
fn add_stack(counts: &mut Counts, stack: &ItemStack, skip: &str) {
    if stack.is_empty() {
        return;
    }
    let name = item_name(stack.item);
    if name != skip {
        *counts.entry(name).or_default() += stack.count;
    }
    if let Some(ComponentValue::Container(slots)) =
        stack.patch().get(data_component_type::CONTAINER)
    {
        for held in slots.iter().flatten() {
            *counts.entry(item_name(held.item)).or_default() += held.count;
        }
    }
}

fn expected(case: &Case) -> Counts {
    let mut counts = Counts::new();
    for &(_, item, count) in case.items {
        *counts.entry(item_name(item)).or_default() += count;
    }
    counts
}

/// 世界里这个区块能看到的全部物品：容器表、熔炉 / 酿造台 / 营火、讲台、地上的掉落物，
/// 再加上在线玩家的物品栏和光标。
///
/// Every item the world holds in the chunk: the container table, furnaces, brewing
/// stands and campfires, lecterns, item entities, plus online players' inventories
/// and cursors.
fn live_items(region: &Region, skip: &str) -> Counts {
    let mut counts = Counts::new();
    for (pos, entry) in region.containers.iter() {
        if pos.chunk() == CHUNK && !entry.dead {
            for stack in &entry.slots {
                add_stack(&mut counts, stack, skip);
            }
        }
    }
    region.block_entities.visit(|pos, entity| {
        if pos.chunk() != CHUNK {
            return;
        }
        let stacks = entity_container_items(entity).or_else(|| {
            entity
                .as_any()
                .downcast_ref::<CampfireEntity>()
                .map(|campfire| campfire.items().to_vec())
        });
        for stack in stacks.iter().flatten() {
            add_stack(&mut counts, stack, skip);
        }
    });
    for (pos, book) in region.lecterns.books.iter() {
        if pos.chunk() == CHUNK {
            add_stack(&mut counts, book.archive().0, skip);
        }
    }
    for entity in region.entities.iter() {
        if let Some(ground) = entity.ground() {
            add_stack(&mut counts, &ground.stack, skip);
        }
    }
    for (id, player) in &region.players {
        for stack in &player.inventory.slots {
            add_stack(&mut counts, stack, skip);
        }
        if let Some(menu) = region.menus.get(id) {
            add_stack(&mut counts, menu.carried(), skip);
        }
    }
    counts
}

/// 只数在线玩家身上的（关服之后这些在玩家存档里，不在区块里）。
///
/// Only what online players hold (after shutdown that lives in the player file,
/// not in the chunk).
fn player_items(region: &Region, skip: &str) -> Counts {
    let mut counts = Counts::new();
    for player in region.players.values() {
        for stack in &player.inventory.slots {
            add_stack(&mut counts, stack, skip);
        }
    }
    counts
}

/// 存档 NBT 里所有带 `id` 和 `count` 的物品叠，连带它们 `components` 里套着的。
///
/// Every item stack (a compound with `id` and `count`) in save NBT, including the
/// ones nested under its `components`.
fn nbt_items(tag: &Tag, counts: &mut BTreeMap<String, i32>, skip: &str) {
    match tag {
        Tag::Compound(entries) => {
            let id = entries
                .iter()
                .find_map(|(key, value)| match (key.as_str(), value) {
                    ("id", Tag::String(id)) => Some(id.clone()),
                    _ => None,
                });
            let count = entries
                .iter()
                .find_map(|(key, value)| match (key.as_str(), value) {
                    ("count", Tag::Int(count)) => Some(*count),
                    ("count", Tag::Byte(count)) => Some(i32::from(*count)),
                    ("count", Tag::Short(count)) => Some(i32::from(*count)),
                    _ => None,
                });
            if let (Some(id), Some(count)) = (id, count) {
                if id != skip {
                    *counts.entry(id).or_default() += count;
                }
                for (key, value) in entries {
                    if key == "components" {
                        nbt_items(value, counts, skip);
                    }
                }
            } else {
                for (_, value) in entries {
                    nbt_items(value, counts, skip);
                }
            }
        }
        Tag::List(values) => {
            for value in values {
                nbt_items(value, counts, skip);
            }
        }
        _ => {}
    }
}

/// 已加载区块的只读快照（匀速保存走的那条路）里存了什么。
///
/// What the read-only snapshot of the loaded chunk (the paced autosave path) holds.
fn snapshot_items(region: &Region, skip: &str) -> Counts {
    let packed = region
        .encode_loaded_column(CHUNK)
        .expect("the chunk is loaded")
        .expect("the snapshot encodes");
    let mut counts = BTreeMap::new();
    for bytes in [&packed.chunk, &packed.entities].into_iter().flatten() {
        let (_, entries) =
            read_named(bytes, Accounter::uncompressed_quota()).expect("the snapshot parses");
        nbt_items(&Tag::Compound(entries), &mut counts, skip);
    }
    counts
        .into_iter()
        .map(|(name, count)| {
            let name =
                mc_bamboo_data::item_by_name(&name).map_or("minecraft:unknown", |item| item.name);
            (name, count)
        })
        .collect()
}

fn add(mut left: Counts, right: &Counts) -> Counts {
    for (&name, &count) in right {
        *left.entry(name).or_default() += count;
    }
    left.retain(|_, count| *count != 0);
    left
}

/// 第一局：放方块，按存档里的读法造方块实体，填物品，标脏，关服。
///
/// First run: place the block, build its block entity the way a load would, fill
/// it, mark the chunk dirty and shut down.
fn place_and_save(root: &std::path::Path, case: &Case) {
    let mut server = Harness::new_loaded_with_save(2, root);
    server.ensure_loaded(&[CHUNK]);
    let region = server.region();
    assert!(
        region.chunks.set_block(AT, case.state),
        "{}: placed",
        case.name
    );
    let empty = Tag::Compound(Vec::new());
    if let Some(entity) = mc_bamboo_blocks::archive::block_entity::create_block_entity(
        case.block_entity,
        AT,
        BlockState(case.state),
        &empty,
    )
    .expect("an empty block entity reads")
    {
        region.block_entities.insert(entity);
    }
    fill(region, case);
    region.touch(AT);
    region.chunks.finish_light_updates();
    server.tick();
    server.shut_down();
}

fn fill(region: &mut Region, case: &Case) {
    for &(slot, item, count) in case.items {
        let stack = ItemStack::new(item, count);
        match case.store {
            Store::Table(kind) => {
                crate::container::entry_in(&mut region.containers, AT, kind).slots[slot] = stack;
            }
            Store::Furnace => region
                .block_entities
                .get_mut::<FurnaceEntity>(AT)
                .expect("furnace entity")
                .set_item(slot, stack),
            Store::Brewing => region
                .block_entities
                .get_mut::<BrewingStandEntity>(AT)
                .expect("brewing stand entity")
                .set_item(slot, stack),
            Store::Campfire => region
                .block_entities
                .get_mut::<CampfireEntity>(AT)
                .expect("campfire entity")
                .set_item(slot, stack),
            Store::Lectern => {
                region.lecterns.books.insert(
                    AT,
                    crate::lectern::Book::from_archive(stack, 0, Direction::North),
                );
            }
        }
    }
}

fn player_mut<'a>(server: &'a mut Harness, client: &Client) -> &'a mut crate::player::Player {
    server
        .region()
        .players
        .get_mut(&client.id)
        .expect("the player is in the world")
}

/// 第二局：读盘，检查东西都在，然后碰一下，强制再存一次，关服。返回关服前玩家身上的东西。
///
/// Second run: load, check everything is there, touch the block, force another save
/// and shut down. Returns what the player held before the shutdown.
fn touch_and_save(
    root: &std::path::Path,
    case: &Case,
    touch: Touch,
    failures: &mut Vec<String>,
) -> Counts {
    let want = expected(case);
    let skip = item_name_of_block(case.state);
    let mut server = Harness::new_loaded_with_save(2, root);
    server.ensure_loaded(&[CHUNK]);
    let loaded = live_items(server.region(), skip);
    if loaded != want {
        failures.push(format!(
            "{} {touch:?}: after the first load {loaded:?}, want {want:?}",
            case.name
        ));
    }
    let client = server.join_and_settle("Kitten");
    player_mut(&mut server, &client).game_mode = GameMode::Creative;
    match touch {
        Touch::Use => {
            server.request(
                &client,
                PlayRequest::UseItemOn {
                    hand: Hand::Main,
                    pos: AT,
                    face: case.face,
                    cursor: case.cursor,
                    inside: false,
                    world_border_hit: false,
                    sequence: 1,
                },
            );
            server.tick();
            server.tick();
            server.request(&client, PlayRequest::ContainerClose { container_id: 0 });
            server.tick();
        }
        Touch::Hopper | Touch::Drain => {
            let region = server.region();
            region.chunks.set_block(BELOW, blocks::HOPPER);
            region
                .block_entities
                .insert(Box::new(mc_bamboo_blocks::HopperEntity::new(BELOW)));
            region.touch(BELOW);
            // 漏斗每 8 刻抽一个；抽空最多的箱子（30 个）要 240 刻。
            // A hopper pulls one item per 8 ticks; draining the fullest chest
            // (30 items) takes 240 ticks.
            let ticks = if matches!(touch, Touch::Hopper) {
                40
            } else {
                300
            };
            for _ in 0..ticks {
                server.tick();
            }
        }
        Touch::Break => {
            server.request(
                &client,
                PlayRequest::PlayerAction {
                    action: PlayerActionKind::StartDestroyBlock,
                    pos: AT,
                    face: Direction::Up,
                    sequence: 1,
                },
            );
            for _ in 0..3 {
                server.tick();
            }
            if server.region().chunks.block(AT) != Some(blocks::AIR) {
                failures.push(format!("{} {touch:?}: the block was not broken", case.name));
            }
        }
    }
    // 不管碰没碰脏，改同一区块的另一格，保证再存一次。
    // Whether or not the touch dirtied the chunk, edit another cell so it saves again.
    let region = server.region();
    region.chunks.set_block(ELSEWHERE, blocks::GLOWSTONE);
    region.touch(ELSEWHERE);
    region.chunks.finish_light_updates();
    server.tick();

    let live = live_items(server.region(), skip);
    if live != want {
        failures.push(format!(
            "{} {touch:?}: after touching {live:?}, want {want:?}",
            case.name
        ));
    }
    let held = player_items(server.region(), skip);
    let snapshot = add(snapshot_items(server.region(), skip), &held);
    if snapshot != want {
        failures.push(format!(
            "{} {touch:?}: the autosave snapshot holds {snapshot:?} (with {held:?} on the player), want {want:?}",
            case.name
        ));
    }
    server.shut_down();
    held
}

fn item_name_of_block(state: u32) -> &'static str {
    mc_bamboo_data::block_id_of_state(state)
        .and_then(|block| {
            items::ITEMS
                .iter()
                .find(|item| item.block == Some(block as _))
        })
        .map_or("minecraft:unknown", |item| item.name)
}

/// 第三局：再读盘，区块里的东西加上第二局玩家拿走的，要正好等于放进去的。
///
/// Third run: load again; the chunk's items plus what the player took in the second
/// run must be exactly what was put in.
fn reload_and_count(
    root: &std::path::Path,
    case: &Case,
    touch: Touch,
    held: &Counts,
    failures: &mut Vec<String>,
) {
    let want = expected(case);
    let skip = item_name_of_block(case.state);
    let mut server = Harness::new_loaded_with_save(2, root);
    server.ensure_loaded(&[CHUNK]);
    server.tick();
    let back = add(live_items(server.region(), skip), held);
    if back != want {
        failures.push(format!(
            "{} {touch:?}: after the second load {back:?} (with {held:?} taken by the player), want {want:?}",
            case.name
        ));
    }
    server.shut_down();
}

fn run(touch: Touch) {
    let mut failures = Vec::new();
    for case in cases() {
        let tmp = D6TempDir::new(&format!("container-reload-{}-{touch:?}", case.name));
        std::fs::create_dir_all(&tmp.0).expect("temp world dir");
        mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0)
            .create_layout()
            .expect("world layout");
        place_and_save(&tmp.0, &case);
        let held = touch_and_save(&tmp.0, &case, touch, &mut failures);
        reload_and_count(&tmp.0, &case, touch, &held, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "items lost or duplicated:\n{}",
        failures.join("\n")
    );
}

/// 读盘后空手右键（开界面、取唱片、晃陶罐、从书架拿书……）再关界面，东西不丢不多。
///
/// After a load, using the block with an empty hand (open a menu, eject a disc,
/// wobble a pot, take a book, ...) and closing loses and duplicates nothing.
#[test]
fn using_a_loaded_block_keeps_its_items() {
    run(Touch::Use);
}

/// 读盘后下面的漏斗抽东西，东西不丢不多。
///
/// After a load, a hopper pulling from below loses and duplicates nothing.
#[test]
fn a_hopper_pulling_from_a_loaded_block_keeps_its_items() {
    run(Touch::Hopper);
}

/// 读盘后下面的漏斗把它抽空，读回来不能又冒出盘上的旧物品。
///
/// After a load, a hopper drains the block; the old disk items must not come back.
#[test]
fn draining_a_loaded_block_does_not_bring_its_items_back() {
    run(Touch::Drain);
}

/// 读盘后创造模式挖掉，掉出来的正好是里面的东西。
///
/// After a load, breaking the block in creative drops exactly what it held.
#[test]
fn breaking_a_loaded_block_drops_its_items() {
    run(Touch::Break);
}
