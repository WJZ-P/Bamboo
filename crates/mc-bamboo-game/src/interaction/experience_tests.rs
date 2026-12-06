//! 挖方块掉经验：官方 `ServerPlayerGameMode.destroyBlock` → `Block.playerDestroy` →
//! `dropResources(..., player, tool)` → `spawnAfterBreak(level, pos, tool, true)`。
//!
//! 结果只看经验总量的范围，不依赖随机数：普通镐挖钻石矿（3..7）必定有经验球，精准采集
//! 一颗都没有，刷怪笼不过附魔那一步，精准采集照样给 15..43；工具不对、创造模式都不调
//! `playerDestroy`，冒险模式和生存走同一段。`/setblock ... destroy` 走空手的
//! `Level.destroyBlock`，也给经验。
//!
//! Block experience from mining: vanilla `ServerPlayerGameMode.destroyBlock` →
//! `Block.playerDestroy` → `dropResources(..., player, tool)` → `spawnAfterBreak(level, pos,
//! tool, true)`. Only the range of the total is checked, so nothing depends on the random
//! source: a plain pickaxe always gets orbs from a diamond ore (3..7), silk touch gets none,
//! and a spawner skips the enchantment step so silk touch still yields 15..43. The wrong tool
//! and creative mode skip `playerDestroy`; adventure mode runs the same code as survival.
//! `/setblock ... destroy` runs the bare-handed
//! `Level.destroyBlock`, which awards experience too.

use mc_bamboo_blocks::entity::EntityKind;
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{block_id_of_state, blocks, items, registries::data_component_type as kinds};
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry, cursor::HolderSet, predicate::BlockPredicate,
    },
    item::ItemStack,
    packet::play::{GameMode, PlayRequest, PlayerActionKind},
};

use crate::world::tests::{Client, Harness};

/// 玩家站在 (8.5, -60, 8.5)，这一格在它东边，够得着。
const TARGET: BlockPos = BlockPos::new(10, -60, 8);

fn settled(mode: GameMode) -> (Harness, Client) {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    let player = server
        .region()
        .players
        .get_mut(&client.id)
        .expect("玩家刚进来");
    player.game_mode = mode;
    // 离地时挖掘速度要除以 5，这里让玩家站在地上。
    // Airborne mining is five times slower; stand the player on the ground.
    player.on_ground = true;
    server.tick();
    client.take_frames();
    (server, client)
}

fn action(server: &mut Harness, client: &Client, action: PlayerActionKind, sequence: i32) {
    server.request(
        client,
        PlayRequest::PlayerAction {
            action,
            pos: TARGET,
            face: Direction::Up,
            sequence,
        },
    );
}

fn enchantment(name: &str) -> i32 {
    mc_bamboo_loot::enchantment_id(name).expect("附魔在注册表里")
}

fn tool(item: i32, enchantments: &[(&str, i32)]) -> ItemStack {
    if enchantments.is_empty() {
        return ItemStack::new(item, 1);
    }
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(
            enchantments
                .iter()
                .map(|&(name, level)| (enchantment(name), level))
                .collect(),
        )),
    );
    let (added, removed) = patch.to_opaque();
    ItemStack {
        item,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 世界上经验球的总值加上玩家已经捡走的经验。
///
/// The total value of the orbs in the world plus the experience the player already picked up.
fn experience(server: &mut Harness, client: &Client) -> i32 {
    let orbs: i32 = server
        .region()
        .entities
        .iter()
        .filter_map(|entity| match &entity.kind {
            EntityKind::ExperienceOrb(orb) if !entity.removed => Some(orb.value * orb.count),
            _ => None,
        })
        .sum();
    orbs + server.region().players[&client.id].experience.total
}

fn dropped_items(server: &mut Harness) -> Vec<i32> {
    let mut dropped: Vec<i32> = server
        .region()
        .entities
        .iter_public()
        .filter_map(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Item { stack, .. } => Some(stack.item),
            _ => None,
        })
        .collect();
    dropped.sort_unstable();
    dropped
}

/// 拿着 `held` 挖掉 `TARGET` 上的 `state`，返回（经验总量，掉落的物品）。生存模式
/// 先按住挖够 0.7 再松手；创造模式开始挖就碎。
///
/// Mines `state` at `TARGET` holding `held` and returns (experience total, dropped items).
/// Survival holds long enough to pass 0.7 before releasing; creative breaks on the first hit.
fn mine(mode: GameMode, state: u32, held: ItemStack) -> (i32, Vec<i32>) {
    let (mut server, client) = settled(mode);
    server.region().chunks.set_block(TARGET, state);
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = held;
    }
    let before = experience(&mut server, &client);
    action(&mut server, &client, PlayerActionKind::StartDestroyBlock, 1);
    server.tick();
    if mode != GameMode::Creative {
        // 铁镐挖钻石矿每刻 6/3/30，挖刷怪笼每刻 6/5/30，木镐挖钻石矿每刻 2/3/100；
        // 160 刻都够到 0.7。
        // An iron pickaxe gains 6/3/30 a tick on diamond ore and 6/5/30 on a spawner, a wooden
        // one 2/3/100 on diamond ore; 160 ticks pass 0.7 in every case.
        for _ in 0..160 {
            server.tick();
        }
        action(&mut server, &client, PlayerActionKind::StopDestroyBlock, 2);
        server.tick();
    }
    assert_eq!(server.region().chunks.block(TARGET), Some(blocks::AIR));
    (
        experience(&mut server, &client) - before,
        dropped_items(&mut server),
    )
}

#[test]
fn a_plain_pickaxe_always_gets_diamond_ore_experience() {
    let (xp, dropped) = mine(
        GameMode::Survival,
        blocks::DIAMOND_ORE,
        tool(items::IRON_PICKAXE, &[]),
    );
    assert!((3..=7).contains(&xp), "diamond ore experience {xp}");
    assert_eq!(dropped, [items::DIAMOND]);
}

#[test]
fn silk_touch_mines_diamond_ore_without_experience() {
    let (xp, dropped) = mine(
        GameMode::Survival,
        blocks::DIAMOND_ORE,
        tool(items::IRON_PICKAXE, &[("minecraft:silk_touch", 1)]),
    );
    assert_eq!(xp, 0);
    assert_eq!(dropped, [items::DIAMOND_ORE]);
}

#[test]
fn a_spawner_still_gives_experience_with_silk_touch() {
    let (xp, dropped) = mine(
        GameMode::Survival,
        blocks::SPAWNER,
        tool(items::IRON_PICKAXE, &[("minecraft:silk_touch", 1)]),
    );
    assert!((15..=43).contains(&xp), "spawner experience {xp}");
    assert!(dropped.is_empty(), "{dropped:?}");
}

#[test]
fn redstone_ore_and_sculk_give_experience_and_silk_touch_zeroes_it() {
    let (xp, _) = mine(
        GameMode::Survival,
        blocks::REDSTONE_ORE,
        tool(items::IRON_PICKAXE, &[("minecraft:fortune", 3)]),
    );
    assert!((1..=5).contains(&xp), "redstone ore experience {xp}");
    let (xp, _) = mine(
        GameMode::Survival,
        blocks::SCULK_SHRIEKER,
        tool(items::WOODEN_HOE, &[]),
    );
    assert_eq!(xp, 5);
    let (xp, dropped) = mine(
        GameMode::Survival,
        blocks::SCULK_CATALYST,
        tool(items::WOODEN_HOE, &[("minecraft:silk_touch", 1)]),
    );
    assert_eq!(xp, 0);
    assert_eq!(dropped, [items::SCULK_CATALYST]);
}

#[test]
fn the_wrong_tool_and_creative_mode_give_no_experience() {
    let (xp, dropped) = mine(
        GameMode::Survival,
        blocks::DIAMOND_ORE,
        tool(items::WOODEN_PICKAXE, &[]),
    );
    assert_eq!((xp, dropped), (0, Vec::new()));
    let (xp, dropped) = mine(
        GameMode::Creative,
        blocks::DIAMOND_ORE,
        tool(items::IRON_PICKAXE, &[]),
    );
    assert_eq!((xp, dropped), (0, Vec::new()));
}

/// 冒险模式走同一段 `destroyBlock`：`can_break` 允许挖的矿石照样给经验。
///
/// Adventure mode runs the same `destroyBlock`: an ore that `can_break` allows still awards
/// experience.
#[test]
fn adventure_mode_mining_what_can_break_allows_gets_experience() {
    let predicate = BlockPredicate {
        blocks: Some(HolderSet::Ids(vec![
            block_id_of_state(blocks::DIAMOND_ORE).unwrap() as i32,
        ])),
        properties: None,
        nbt: None,
        components: Default::default(),
    };
    let mut value = Vec::new();
    ComponentValue::CanBreak(vec![predicate]).write(&mut value);
    let held = ItemStack {
        item: items::IRON_PICKAXE,
        count: 1,
        bundle_selected: None,
        added: vec![(kinds::CAN_BREAK, value)],
        removed: Vec::new(),
    };
    let (xp, dropped) = mine(GameMode::Adventure, blocks::DIAMOND_ORE, held);
    assert!((3..=7).contains(&xp), "diamond ore experience {xp}");
    assert_eq!(dropped, [items::DIAMOND]);
}

/// `SetBlockCommand` 的 `destroy` 模式是 `level.destroyBlock(pos, true)`：空手的
/// `dropResources`，照样给矿石经验。
///
/// `SetBlockCommand`'s `destroy` mode is `level.destroyBlock(pos, true)`: a bare-handed
/// `dropResources` that still awards ore experience.
#[test]
fn setblock_destroy_awards_ore_experience() {
    let (mut server, client) = settled(GameMode::Creative);
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .permission_level = 4;
    server
        .region()
        .chunks
        .set_block(TARGET, blocks::DIAMOND_ORE);
    let before = experience(&mut server, &client);
    server.request(
        &client,
        PlayRequest::ChatCommand {
            command: format!(
                "setblock {} {} {} air destroy",
                TARGET.x, TARGET.y, TARGET.z
            ),
            signed: None,
        },
    );
    server.tick();
    assert_eq!(server.region().chunks.block(TARGET), Some(blocks::AIR));
    let xp = experience(&mut server, &client) - before;
    assert!((3..=7).contains(&xp), "diamond ore experience {xp}");
    assert_eq!(dropped_items(&mut server), [items::DIAMOND]);
}
