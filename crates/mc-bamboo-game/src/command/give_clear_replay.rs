//! `/give` 和 `/clear` 的对拍重放：跑正式命令入口，读回背包、合成格、光标、新掉落物、声音包和
//! 玩家随机源。题目格式见 Java 侧 `GiveClearCases`。
//!
//! Replay of `/give` and `/clear` for the oracle: the production command entry, then the
//! inventory, craft grid, cursor, new drops, sound packets and the player's random source.
//! The case format is described by the Java side's `GiveClearCases`.

use mc_bamboo_blocks::entity::{EntityKind, JavaRandom};
use mc_bamboo_data::items;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::{
        ClientboundPacket,
        play::{GameMode, Sound, SystemChat},
    },
};
use serde_json::{Value, json};

use super::test_support::Scene;
use crate::inventory::{ARMOR_START, OFF_HAND, menu_slot};

/// 跑一题，返回和 Java 侧同形的一行。
///
/// Run one case and return a row shaped like the Java side's.
pub fn replay_give_clear(line: &str) -> Value {
    let mut parts = line.split('|');
    let (mode, setup, command) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let mut scene = Scene::new(&[("Kitten", 2)]);
    let id = scene.id(0);
    scene.region.sound_seed_generator = mc_bamboo_blocks::LevelRandom::new(1);
    {
        let crate::region::Region {
            players,
            player_grid,
            ..
        } = &mut scene.region;
        let player = players.get_mut(&id).expect("player");
        // Java 侧的玩家站在超平坦地面上（脚在 -60）。
        // The Java side's player stands on the superflat ground (feet at -60).
        player.set_position(player_grid, mc_bamboo_core::Vec3::new(8.5, -60.0, 8.5));
        player.game_mode = if mode == "creative" {
            GameMode::Creative
        } else {
            GameMode::Survival
        };
        player.yaw = 30.0;
        player.pitch = -20.0;
    }
    for step in setup.split(';').filter(|step| !step.is_empty()) {
        let words: Vec<&str> = step.split(':').collect();
        let number = |index: usize| words[index].parse::<usize>().expect("number");
        match words[0] {
            "full" => {
                let player = scene.region.players.get_mut(&id).expect("player");
                for slot in 0..36 {
                    player.inventory.slots[menu_slot(slot)] = stack(words[1], 64);
                }
            }
            "slot" => {
                let player = scene.region.players.get_mut(&id).expect("player");
                *inventory_slot(&mut player.inventory, number(1)) =
                    stack(words[2], number(3) as i32);
            }
            "craft" => {
                crate::menu::station::set_crafting_input(
                    &mut scene.region,
                    id,
                    1 + number(1),
                    stack(words[2], number(3) as i32),
                );
            }
            "cursor" => {
                let crate::region::Region { players, links, .. } = &mut scene.region;
                crate::menu::station::set_inventory_carried(
                    players.get_mut(&id).expect("player"),
                    links,
                    stack(words[1], number(2) as i32),
                );
            }
            other => panic!("unknown setup step {other}"),
        }
    }
    let before = scene.region.entities.ids();
    scene.region.players.get_mut(&id).expect("player").random = JavaRandom::new(177);
    let (_, result) = scene.run(command);

    let feedback: Vec<String> = scene
        .packets(0, SystemChat::ID)
        .filter_map(|body| {
            let mut nbt = mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
            Some(summary(&nbt.tag().ok()?))
        })
        .collect();
    let sounds: Vec<String> = scene
        .packets(0, Sound::ID)
        .map(|body| body.iter().map(|byte| format!("{byte:02x}")).collect())
        .collect();
    let player = scene.region.players.get_mut(&id).expect("player");
    let inventory: Vec<String> = (0..43)
        .map(|slot| text(inventory_slot(&mut player.inventory, slot)))
        .collect();
    let craft: Vec<String> = (1..5)
        .map(|slot| text(&player.inventory.slots[slot]))
        .collect();
    let craft_result = text(&player.inventory.slots[0]);
    let cursor = text(player.inventory_cursor.carried());
    let random = player.random.next_int();
    let items: Vec<Value> = scene
        .region
        .entities
        .ids()
        .into_iter()
        .filter(|uid| !before.contains(uid))
        .filter_map(|uid| scene.region.entities.get(uid))
        .filter_map(|entity| {
            let EntityKind::Item(item) = &entity.kind else {
                return None;
            };
            let bits = |value: f64| format!("{:x}", value.to_bits());
            Some(json!({
                "stack": text(&item.stack),
                "pickup_delay": item.pickup_delay,
                "age": item.age,
                "target": item.target.map(|uuid| uuid::Uuid::from_bytes(uuid).to_string()),
                "thrower": item.thrower.is_some(),
                "position": [bits(entity.position.x), bits(entity.position.y), bits(entity.position.z)],
                "delta": [bits(entity.delta.x), bits(entity.delta.y), bits(entity.delta.z)],
            }))
        })
        .collect();
    json!({
        "type": "give_clear",
        "line": line,
        "result": result,
        "feedback": feedback,
        "inventory": inventory,
        "craft": craft,
        "craft_result": craft_result,
        "cursor": cursor,
        "items": items,
        "sounds": sounds,
        "random": random,
    })
}

/// 官方 `Inventory.getItem` 的下标：0 到 35 是物品，36 到 39 是脚、腿、胸、头，40 副手，
/// 41 身体，42 鞍。
///
/// The index of official `Inventory.getItem`: 0 to 35 are items, 36 to 39 feet, legs, chest
/// and head, 40 the off hand, 41 the body and 42 the saddle.
fn inventory_slot(inventory: &mut crate::inventory::Inventory, slot: usize) -> &mut ItemStack {
    match slot {
        0..36 => &mut inventory.slots[menu_slot(slot)],
        36..40 => &mut inventory.slots[ARMOR_START + 39 - slot],
        40 => &mut inventory.slots[OFF_HAND],
        41 => &mut inventory.body,
        _ => &mut inventory.saddle,
    }
}

fn stack(name: &str, count: i32) -> ItemStack {
    if name == "air" {
        return ItemStack::empty();
    }
    let name = format!("minecraft:{name}");
    let item = items::ITEMS
        .iter()
        .position(|item| item.name == name)
        .expect("known item");
    ItemStack::new(item as i32, count)
}

/// `minecraft:stone*64`，带耐久损耗的再加 `/损耗`，空堆是空串。
///
/// `minecraft:stone*64`, plus `/damage` for a damaged stack; an empty stack is empty text.
fn text(stack: &ItemStack) -> String {
    if stack.is_empty() {
        return String::new();
    }
    let name = items::ITEMS[stack.item as usize].name;
    match mc_bamboo_blocks::durability::damage_of(stack) {
        Some(damage) if damage != 0 => format!("{name}*{}/{damage}", stack.count),
        _ => format!("{name}*{}", stack.count),
    }
}

/// 反馈只留翻译键和数字参数，别的参数记成 `*`。
///
/// Keep the translation key and numeric arguments of a feedback line; other arguments
/// become `*`.
fn summary(tag: &Tag) -> String {
    let Tag::Compound(entries) = tag else {
        return String::new();
    };
    let field = |name: &str| entries.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    if let Some(Tag::String(key)) = field("translate") {
        let args: Vec<String> = match field("with") {
            Some(Tag::List(args)) => args.iter().map(argument).collect(),
            _ => Vec::new(),
        };
        return format!("{key}({})", args.join(","));
    }
    if let Some(Tag::List(extra)) = field("extra") {
        for child in extra {
            let found = summary(child);
            if !found.is_empty() {
                return found;
            }
        }
    }
    String::new()
}

/// 混着文本的参数列表里数字被写成 `{text:"n"}`，这里认回来。
///
/// A number in a mixed argument list is written as `{text:"n"}`; read it back.
fn argument(tag: &Tag) -> String {
    match tag {
        Tag::Int(value) => value.to_string(),
        Tag::Long(value) => value.to_string(),
        Tag::Compound(entries) => match entries.as_slice() {
            [(key, Tag::String(text))] if key == "text" && text.parse::<i64>().is_ok() => {
                text.clone()
            }
            _ => "*".to_owned(),
        },
        _ => "*".to_owned(),
    }
}
