//! 带名字的方块（旗帜、头颅、容器、熔炉一类、附魔台、信标）放下、存盘、重开读盘之后，
//! 名字和头颅的档案要还在方块实体上，挖下来的物品也要带着。
//!
//! Named blocks (banners, heads, containers, furnaces and friends, enchanting tables,
//! beacons) must keep their name, and a head its profile, after being placed, saved and
//! read back from disk, and the item dropped when they are broken must carry them too.

use mc_bamboo_blocks::{Actor, InteractionResult, destroy_block};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{
    block_id_of_state, items,
    registries::data_component_type::{CUSTOM_NAME, PROFILE},
};
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry,
        value::{PartialProfile, ResolvableProfile, SkinPatch},
    },
    item::ItemStack,
    packet::play::{GameMode, PlayRequest},
    text::Component,
};

use crate::world::tests::{D6TempDir, Harness};

/// 出生点所在的区块。
///
/// The spawn chunk.
const CHUNK: ChunkPos = ChunkPos::new(0, 0);
/// 玩家点的地面，方块放在它上面一格 [`AT`]。
///
/// The ground the player clicks; the block lands one above, at [`AT`].
const GROUND: BlockPos = BlockPos::new(10, -61, 10);
const AT: BlockPos = BlockPos::new(10, -60, 10);

/// 一种被测方块：手里的物品，挖下来的物品按官方战利品表带不带名字。
///
/// One block under test: the item placed, and whether vanilla's loot table copies the
/// name onto the dropped item.
struct Case {
    item: i32,
    drop_keeps_name: bool,
}

const CASES: &[Case] = &[
    Case {
        item: items::WHITE_BANNER,
        drop_keeps_name: true,
    },
    Case {
        item: items::PLAYER_HEAD,
        drop_keeps_name: true,
    },
    Case {
        item: items::SKELETON_SKULL,
        drop_keeps_name: true,
    },
    Case {
        item: items::CHEST,
        drop_keeps_name: true,
    },
    Case {
        item: items::SHULKER_BOX,
        drop_keeps_name: true,
    },
    Case {
        item: items::BEACON,
        drop_keeps_name: true,
    },
    Case {
        item: items::FURNACE,
        drop_keeps_name: true,
    },
    Case {
        item: items::SMOKER,
        drop_keeps_name: true,
    },
    Case {
        item: items::BLAST_FURNACE,
        drop_keeps_name: true,
    },
    Case {
        item: items::BREWING_STAND,
        drop_keeps_name: true,
    },
    Case {
        item: items::ENCHANTING_TABLE,
        drop_keeps_name: true,
    },
    // 官方 `crafter.json` 不复制名字，方块实体上还是存着。
    // Vanilla `crafter.json` does not copy the name, but the block entity keeps it.
    Case {
        item: items::CRAFTER,
        drop_keeps_name: false,
    },
];

fn item_name(item: i32) -> &'static str {
    items::ITEMS[item as usize].name
}

fn name_of(item: i32) -> Component {
    Component::text(format!("named {}", item_name(item)))
}

/// 玩家头颅带的档案：只有名字的半份档案。
///
/// The profile on a player head: a partial profile with only a name.
fn profile() -> ResolvableProfile {
    ResolvableProfile {
        profile: Err(PartialProfile {
            name: Some("Kitten".to_owned()),
            id: None,
            properties: Vec::new(),
        }),
        skin_patch: SkinPatch {
            body: None,
            cape: None,
            elytra: None,
            slim: None,
        },
    }
}

fn named_stack(case: &Case) -> ItemStack {
    let mut patch = ComponentPatch::new();
    patch.put(
        CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(name_of(case.item))),
    );
    if case.item == items::PLAYER_HEAD {
        patch.put(PROFILE, PatchEntry::Set(ComponentValue::Profile(profile())));
    }
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item: case.item,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 这一格方块实体组件表里的名字和档案。
///
/// The name and profile in this cell's block entity component table.
fn components_at(server: &mut Harness) -> (Option<Component>, Option<ResolvableProfile>) {
    let patch = server.region().block_items.get(&AT).cloned();
    let name = patch
        .as_ref()
        .and_then(|patch| match patch.get(CUSTOM_NAME) {
            Some(ComponentValue::CustomName(name)) => Some(name.clone()),
            _ => None,
        });
    let profile = patch.as_ref().and_then(|patch| match patch.get(PROFILE) {
        Some(ComponentValue::Profile(profile)) => Some(profile.clone()),
        _ => None,
    });
    (name, profile)
}

/// 第一局：玩家手持带名字的物品点地面放下，然后关服存盘。
///
/// First run: a player places the named item on the ground, then the server shuts down.
fn place_and_save(root: &std::path::Path, case: &Case, failures: &mut Vec<String>) {
    let mut server = Harness::new_loaded_with_save(2, root);
    place(&mut server, named_stack(case), false);
    let placed = server
        .region()
        .chunks
        .block(AT)
        .and_then(block_id_of_state)
        .map(|block| block as i32);
    if placed != items::ITEMS[case.item as usize].block {
        failures.push(format!("{}: not placed", item_name(case.item)));
    }
    if components_at(&mut server).0 != Some(name_of(case.item)) {
        failures.push(format!(
            "{}: no name on the block entity right after placing",
            item_name(case.item)
        ));
    }
    server.region().touch(AT);
    server.tick();
    server.shut_down();
}

/// 创造模式的玩家（`op` 时权限 4，能放游戏管理方块）手持 `stack` 点地面放下。
///
/// A creative player (permission level 4 when `op`, so game master blocks can be
/// placed) places `stack` on the ground.
fn place(server: &mut Harness, stack: ItemStack, op: bool) {
    server.ensure_loaded(&[CHUNK]);
    let client = server.join_and_settle("Kitten");
    let player = server
        .region()
        .players
        .get_mut(&client.id)
        .expect("the player is in the world");
    player.game_mode = GameMode::Creative;
    if op {
        player.permission_level = 4;
    }
    server.request(
        &client,
        PlayRequest::SetCreativeModeSlot { slot: 36, stack },
    );
    server.request(
        &client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
    server.tick();
}

/// 拿镐子、不挡掉落的玩家把这一格挖掉，返回掉下来的物品。和 `interaction::mining` 的
/// `destroy_block` 一样：先取方块实体，挖掉，再按战利品表掉落。
///
/// Break the cell as a player with a pickaxe whose drops are not suppressed, and return
/// the dropped items. Like `destroy_block` in `interaction::mining`: take the block
/// entity first, break the block, then drop its loot.
fn break_and_collect(server: &mut Harness) -> Vec<ItemStack> {
    let broken = mc_bamboo_blocks::BlockState(server.region().chunks.block(AT).expect("loaded"));
    let block_entity = crate::block_drops::collect_from_region(server.region(), AT);
    let actor = Actor {
        uid: 0,
        uuid: [0; 16],
        position: Vec3::new(10.5, -58.0, 8.5),
        yaw: 0.0,
        head_yaw: 0.0,
        pitch: 0.0,
        secondary_use: false,
        main_hand: items::DIAMOND_PICKAXE,
        off_hand: items::AIR,
        eye_height: 1.62,
        block_interaction_range: 5.0,
        may_build: true,
        prevents_block_drops: false,
        can_use_game_master_blocks: false,
        text_filtering: false,
        respawn: None,
    };
    let region = server.region();
    let tool = region
        .players
        .get(&crate::inbound::PlayerId(0))
        .map_or_else(ItemStack::empty, |player| {
            player.inventory.held(Hand::Main).clone()
        });
    let (mut level, ticks) = region.block_level();
    let result = destroy_block(&mut level, ticks, &actor, AT);
    assert_eq!(result.result, InteractionResult::Success);
    crate::block_drops::drop_broken_block(
        region,
        broken,
        AT,
        crate::inbound::PlayerId(0),
        &tool,
        block_entity,
    );
    region
        .entities
        .iter()
        .filter_map(|entity| entity.ground().map(|ground| ground.stack.clone()))
        .collect()
}

/// 第二局：读盘，名字和档案还在；挖掉，掉下来的物品带着它们。
///
/// Second run: after the load the name and profile are there, and the item dropped by
/// breaking the block carries them.
fn reload_and_break(root: &std::path::Path, case: &Case, failures: &mut Vec<String>) {
    let label = item_name(case.item);
    let mut server = Harness::new_loaded_with_save(2, root);
    server.ensure_loaded(&[CHUNK]);
    server.tick();
    let (name, head) = components_at(&mut server);
    if name != Some(name_of(case.item)) {
        failures.push(format!("{label}: name after the load is {name:?}"));
    }
    if case.item == items::PLAYER_HEAD && head != Some(profile()) {
        failures.push(format!("{label}: profile after the load is {head:?}"));
    }
    let drops = break_and_collect(&mut server);
    let Some(dropped) = drops.iter().find(|stack| stack.item == case.item) else {
        failures.push(format!("{label}: dropped {drops:?}"));
        server.shut_down();
        return;
    };
    let patch = dropped.patch();
    let dropped_name = match patch.get(CUSTOM_NAME) {
        Some(ComponentValue::CustomName(name)) => Some(name.clone()),
        _ => None,
    };
    let want_name = case.drop_keeps_name.then(|| name_of(case.item));
    if dropped_name != want_name {
        failures.push(format!(
            "{label}: dropped item name {dropped_name:?}, want {want_name:?}"
        ));
    }
    if case.item == items::PLAYER_HEAD {
        let dropped_profile = match patch.get(PROFILE) {
            Some(ComponentValue::Profile(profile)) => Some(profile.clone()),
            _ => None,
        };
        if dropped_profile != Some(profile()) {
            failures.push(format!("{label}: dropped item profile {dropped_profile:?}"));
        }
    }
    server.shut_down();
}

/// 放下带名字的方块、存盘、读盘，名字（头颅还有档案）留在方块实体上，挖下来的物品也带着。
///
/// Place named blocks, save, load: the name (and a head's profile) stays on the block
/// entity and comes back on the dropped item.
#[test]
fn named_blocks_keep_their_name_across_a_save_and_load() {
    let mut failures = Vec::new();
    for case in CASES {
        let tmp = D6TempDir::new(&format!("named-reload-{}", case.item));
        std::fs::create_dir_all(&tmp.0).expect("temp world dir");
        mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0)
            .create_layout()
            .expect("world layout");
        place_and_save(&tmp.0, case, &mut failures);
        reload_and_break(&tmp.0, case, &mut failures);
    }
    assert!(failures.is_empty(), "names lost:\n{}", failures.join("\n"));
}

/// 有权限的玩家放下带名字的命令方块：名字进方块实体（官方
/// `CommandBlockEntity.applyImplicitComponents`），存盘读盘后还在。
///
/// An operator places a named command block: the name goes onto the block entity
/// (vanilla `CommandBlockEntity.applyImplicitComponents`) and survives a save and load.
#[test]
fn a_placed_command_block_keeps_its_name_across_a_save_and_load() {
    let case = Case {
        item: items::COMMAND_BLOCK,
        drop_keeps_name: false,
    };
    let tmp = D6TempDir::new("named-command-block");
    std::fs::create_dir_all(&tmp.0).expect("temp world dir");
    mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0)
        .create_layout()
        .expect("world layout");
    {
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        place(&mut server, named_stack(&case), true);
        assert_eq!(
            server.region().chunks.block(AT).and_then(block_id_of_state),
            items::ITEMS[case.item as usize]
                .block
                .map(|block| block as usize),
            "the command block is placed"
        );
        assert_eq!(
            components_at(&mut server).0,
            Some(name_of(case.item)),
            "the name is on the block entity right after placing"
        );
        server.region().touch(AT);
        server.tick();
        server.shut_down();
    }
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    server.ensure_loaded(&[CHUNK]);
    server.tick();
    assert_eq!(
        components_at(&mut server).0,
        Some(name_of(case.item)),
        "the name is back after the load"
    );
    server.shut_down();
}

/// 带 `block_entity_data` 的物品：官方 `BlockItem.updateCustomBlockEntityTag` 对
/// `onlyOpCanSetNbt` 的方块实体只在放置者 `canUseGameMasterBlocks` 时读进来。管理员放下的
/// 命令方块拿到命令和 `auto`；普通玩家放下的告示牌不吃这段 NBT，管理员放的吃。
///
/// An item with `block_entity_data`: vanilla `BlockItem.updateCustomBlockEntityTag` loads it
/// into an `onlyOpCanSetNbt` block entity only when the placer `canUseGameMasterBlocks`. An
/// operator's command block takes the command and `auto`; a plain player's sign ignores the
/// tag, an operator's sign takes it.
#[test]
fn op_only_block_entity_data_needs_a_game_master() {
    use mc_bamboo_data::registries::{block_entity_type, data_component_type::BLOCK_ENTITY_DATA};
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::components::value::TypedEntityData;

    let stack = |item: i32, kind: i32, tag: Vec<(String, Tag)>| {
        let mut patch = ComponentPatch::new();
        patch.put(
            BLOCK_ENTITY_DATA,
            PatchEntry::Set(ComponentValue::BlockEntityData(TypedEntityData {
                kind,
                tag,
            })),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    };
    let command = || {
        stack(
            items::COMMAND_BLOCK,
            block_entity_type::COMMAND_BLOCK,
            vec![
                ("Command".to_owned(), Tag::String("seed".to_owned())),
                ("auto".to_owned(), Tag::Byte(1)),
            ],
        )
    };
    let mut server = Harness::new(2);
    place(&mut server, command(), true);
    let record = server
        .region()
        .command_blocks
        .get(&AT)
        .expect("the operator's command block has a record");
    assert_eq!(record.command, "seed");
    assert!(record.automatic, "auto came from block_entity_data");
    server.shut_down();

    // 告示牌先按权限读自定义数据，再由 WAXED 组件覆盖 is_waxed。
    // Sign data is permission-gated, then the WAXED component overwrites is_waxed.
    for op in [false, true] {
        for waxed in [false, true] {
            let mut sign = stack(
                items::OAK_SIGN,
                block_entity_type::SIGN,
                vec![
                    ("allow_op_features".to_owned(), Tag::Byte(1)),
                    ("is_waxed".to_owned(), Tag::Byte(1)),
                ],
            );
            if waxed {
                let mut patch = sign.patch();
                patch.put(
                    mc_bamboo_data::registries::data_component_type::WAXED,
                    PatchEntry::Set(ComponentValue::Waxed),
                );
                (sign.added, sign.removed) = patch.to_opaque();
            }
            let mut server = Harness::new(2);
            place(&mut server, sign, op);
            let Ok(Tag::Compound(entries)) =
                crate::region::block_entity_cell::read(server.region(), AT)
            else {
                panic!("the sign has a block entity");
            };
            let field = |key: &str| entries.iter().find(|(name, _)| name == key).map(|(_, v)| v);
            assert_eq!(field("allow_op_features"), op.then_some(&Tag::Byte(1)));
            assert_eq!(field("is_waxed"), Some(&Tag::Byte(i8::from(waxed))));
            server.shut_down();
        }
    }
}

/// 熔炉一类和酿造台放下时把物品 `container` 组件里的东西抄进格子（官方
/// `BaseContainerBlockEntity.applyImplicitComponents` 的 `copyInto`），存盘读盘后还在。
///
/// Furnaces and brewing stands copy the item's `container` component into their slots
/// when placed (the `copyInto` in vanilla `BaseContainerBlockEntity.applyImplicitComponents`)
/// and keep them across a save and load.
#[test]
fn placed_furnaces_and_brewing_stands_take_the_item_contents() {
    use mc_bamboo_protocol::components::stack::ItemStackTemplate;

    let template = |item: i32, count: i32| {
        Some(ItemStackTemplate {
            item,
            count,
            components: ComponentPatch::new(),
        })
    };
    let cases = [
        (
            items::FURNACE,
            vec![
                template(items::RAW_IRON, 4),
                None,
                template(items::IRON_INGOT, 5),
            ],
        ),
        (
            items::SMOKER,
            vec![
                template(items::RAW_IRON, 4),
                None,
                template(items::IRON_INGOT, 5),
            ],
        ),
        (
            items::BLAST_FURNACE,
            vec![
                template(items::RAW_IRON, 4),
                None,
                template(items::IRON_INGOT, 5),
            ],
        ),
        (
            items::BREWING_STAND,
            vec![
                template(items::GLASS_BOTTLE, 1),
                None,
                None,
                template(items::NETHER_WART, 2),
            ],
        ),
    ];
    let mut failures = Vec::new();
    for (item, contents) in cases {
        let label = item_name(item);
        let want: Vec<ItemStack> = contents
            .iter()
            .map(|slot| {
                slot.as_ref()
                    .map_or_else(ItemStack::empty, |t| ItemStack::new(t.item, t.count))
            })
            .collect();
        let mut patch = ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::CONTAINER,
            PatchEntry::Set(ComponentValue::Container(contents)),
        );
        let (added, removed) = patch.to_opaque();
        let stack = ItemStack {
            item,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        };
        let tmp = D6TempDir::new(&format!("contents-{item}"));
        std::fs::create_dir_all(&tmp.0).expect("temp world dir");
        mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0)
            .create_layout()
            .expect("world layout");
        let slots_at = |server: &mut Harness| {
            let mut found = None;
            server.region().block_entities.visit(|pos, entity| {
                if pos == AT {
                    found = mc_bamboo_blocks::entity_container_items(entity);
                }
            });
            found.map(|slots| slots.into_iter().take(want.len()).collect::<Vec<_>>())
        };
        {
            let mut server = Harness::new_loaded_with_save(2, &tmp.0);
            place(&mut server, stack, false);
            let placed = slots_at(&mut server);
            if placed.as_ref() != Some(&want) {
                failures.push(format!("{label}: after placing {placed:?}, want {want:?}"));
            }
            server.region().touch(AT);
            server.tick();
            server.shut_down();
        }
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        server.ensure_loaded(&[CHUNK]);
        server.tick();
        let back = slots_at(&mut server);
        if back.as_ref() != Some(&want) {
            failures.push(format!("{label}: after the load {back:?}, want {want:?}"));
        }
        server.shut_down();
    }
    assert!(
        failures.is_empty(),
        "contents lost:\n{}",
        failures.join("\n")
    );
}
