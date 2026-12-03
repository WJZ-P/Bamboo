//! 同一个工作台跨越一次真实的后台重载，记录结果格、网络包和首次领取。
//! Record one open crafting table across a background reload and the first take.

use super::*;
use crate::{
    datapack::{self, PackState, Selection, exec::Bound},
    global::Global,
    inbound::PlayerSink,
};
use mc_bamboo_data::packets::play::clientbound as packets;
use mc_bamboo_protocol::{codec::Reader, packet::play::ClientInformation};
use serde_json::{Value, json};
use std::fmt::Write;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Capture {
    fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }
    fn close(&mut self) {}
}

fn item(stack: &ItemStack) -> Value {
    json!([stack.item, stack.count])
}

/// 读取一次重载的玩家可见结果，供目录和归档与官方逐项比较。
/// Player-visible results of a reload for directory and archive comparison.
pub fn replay_pack_menu(folder: &Path, pack: &str) -> Result<Value, String> {
    let mut region = Region::new(2, 20, false);
    let mut global = Global::default();
    let config = mc_bamboo_datapack::PackConfig {
        disabled: vec!["file/probe".into(), "file/probe.zip".into()],
        ..Default::default()
    };
    global.packs =
        PackState::open(Some(folder.to_owned()), &config, 2).map_err(|e| e.to_string())?;
    global.publish(&mut region);
    let id = PlayerId(1);
    region.insert_player(Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Menu".into(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, 64.0, 0.5),
    ));
    let sink = Capture::default();
    region.links.add(id, Box::new(sink.clone()));
    let pos = BlockPos::new(0, 64, 0);
    let mut station = Station::create(Kind::Crafting, 1, pos);
    station.open_recipes(region.global.data.recipe_source());
    for slot in [1, 4] {
        station.set_by_player(slot, ItemStack::new(items::OAK_PLANKS, 3));
    }
    station.broadcast();
    station.packets.clear();
    let initial = item(&station.slots[0]);
    let mut menu = Menu::new(1, ContainerKind::Chest, Target::Single(pos), 0);
    menu.station = Some(station);
    region.menus.insert(id, menu);
    let mut smith = Station::create(Kind::Smithing, 2, pos);
    smith.open_recipes(region.global.data.recipe_source());
    let smith_inputs = |menu: &Station| {
        (0..3)
            .map(|i| menu.may_place(i, &ItemStack::new(items::DIRT, 1)))
            .collect::<Vec<_>>()
    };
    let smith_before = smith_inputs(&smith);
    let mut stone = Station::create(Kind::Stonecutter, 3, pos);
    let select = |menu: &mut Station, item| {
        (0..menu.stone_recipes.len()).any(|i| {
            menu.click_button(i as i32);
            menu.slots[1].item == item
        })
    };
    stone.open_recipes(region.global.data.recipe_source());
    stone.set_by_player(0, ItemStack::new(items::STONE, 4));
    if !select(&mut stone, items::STONE_BRICKS) {
        return Err("missing stone bricks".into());
    }
    let old = global.packs.data.id;
    global.packs.request_reload(
        Selection::Explicit(vec!["vanilla".into(), pack.into()]),
        Bound::current(&region, id),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while global.packs.data.id == old {
        datapack::tick(&mut global, &mut region);
        if !datapack::has_work(&global) && global.packs.data.id == old {
            return Err("menu fixture failed to reload".into());
        }
        if Instant::now() >= deadline {
            return Err("menu fixture reload timed out".into());
        }
        std::thread::yield_now();
    }
    region.links.flush();
    let bytes = std::mem::take(&mut *sink.0.lock().unwrap());
    let mut reader = Reader::new(&bytes);
    let mut packets = Vec::new();
    while !reader.remaining().is_empty() {
        let len = reader.varint().map_err(|e| e.to_string())?;
        let mut body = Reader::new(reader.bytes(len as usize).map_err(|e| e.to_string())?);
        let packet = body.varint().map_err(|e| e.to_string())?;
        packets.push(match packet {
            packets::UPDATE_TAGS => "tags",
            packets::UPDATE_RECIPES => "recipes",
            packets::RECIPE_BOOK_SETTINGS => "settings",
            packets::RECIPE_BOOK_ADD => "book",
            other => return Err(format!("unexpected reload packet {other}")),
        });
    }
    let station = region
        .menus
        .get_mut(&id)
        .and_then(|m| m.station.as_mut())
        .ok_or("menu disappeared")?;
    let after_reload = item(&station.slots[0]);
    station.broadcast();
    let after_broadcast = item(&station.slots[0]);
    if !station.packets.is_empty() {
        return Err("unexpected menu update after reload".into());
    }
    station.click(0, 0, ContainerInput::Pickup);
    let source = region.global.data.recipe_source();
    smith.reload_recipes(source.clone());
    let smith_after = smith_inputs(&smith);
    let mut reopened = Station::create(Kind::Smithing, 4, pos);
    reopened.open_recipes(source.clone());
    stone.reload_recipes(source);
    let mut stone_facts = vec![item(&stone.slots[1])];
    for _ in 0..2 {
        stone.carried = ItemStack::empty();
        stone.click(1, 0, ContainerInput::Pickup);
        stone_facts.extend([item(&stone.carried), item(&stone.slots[1])]);
    }
    stone.set_by_player(0, ItemStack::empty());
    stone.set_by_player(0, ItemStack::new(items::STONE, 2));
    stone_facts.push(json!(select(&mut stone, items::DIAMOND)));
    let mut result = json!({"smithBefore":smith_before,"smithAfter":smith_after,"smithReopened":smith_inputs(&reopened),"stone":stone_facts,"initial":initial,"packets":packets,"afterReload":after_reload,"afterBroadcast":after_broadcast,
        "take":item(&station.carried),"next":item(&station.slots[0]),"inputs":[station.slots[1].count,station.slots[4].count]});
    result["rewardRecipients"] = reward_recipients(&mut global, &mut region, id, sink)?;
    Ok(result)
}

fn reward_recipients(
    global: &mut Global,
    region: &mut Region,
    owner: PlayerId,
    sink: Capture,
) -> Result<Value, String> {
    let mut captures = vec![sink];
    for index in [2, 3] {
        let id = PlayerId(index);
        region.insert_player(Player::new(
            id,
            uuid::Uuid::from_u128(index as u128),
            format!("Member{index}"),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        ));
        let sink = Capture::default();
        region.links.add(id, Box::new(sink.clone()));
        captures.push(sink);
    }
    let index = region
        .global
        .data
        .advancements
        .tree()
        .index("probe:roster")
        .ok_or("missing roster advancement")?;
    crate::advancement_rewards::grant_in(
        &mut crate::global_port::GlobalPort::Direct(global),
        &mut crate::command::CommandWorld::single(region),
        owner,
        index,
    );
    region.links.flush();
    let mut result = Vec::new();
    for sink in captures {
        let bytes = sink.0.lock().unwrap();
        let mut reader = Reader::new(&bytes);
        let mut packets = Vec::new();
        while !reader.remaining().is_empty() {
            let len = reader.varint().map_err(|e| e.to_string())?;
            let bytes = reader.bytes(len as usize).map_err(|e| e.to_string())?;
            if Reader::new(bytes).varint().map_err(|e| e.to_string())?
                == packets::SET_TITLES_ANIMATION
            {
                let mut hex = String::new();
                for byte in bytes {
                    write!(hex, "{byte:02x}").expect("写入字符串");
                }
                packets.push(hex);
            }
        }
        result.push(packets);
    }
    Ok(json!(result))
}
