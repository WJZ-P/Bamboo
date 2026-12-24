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
        disabled: [
            "file/probe",
            "file/probe.zip",
            "file/broken",
            "file/broken.zip",
        ]
        .map(String::from)
        .into(),
        ..Default::default()
    };
    global.packs =
        PackState::open(Some(folder.to_owned()), &config, 2).map_err(|e| e.to_string())?;
    // 不经 `World` 直接开的包：像世界线程那样把这一代的标签和启动表绑到当前线程。
    // Packs opened without a `World`: bind this generation's tags and startup registries to
    // the current thread the way the world thread does.
    let _bound = global.packs.data.bind();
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
    let (connection, mut inbox) = crate::inbound::channel();
    global.packs.connections = Some(inbox.publish_initial_tags(&global.packs.data.tag_frames));
    if !select_packs(
        &mut global,
        &mut region,
        id,
        vec!["vanilla".into(), pack.into()],
    )? {
        return Err("menu fixture failed to reload".into());
    }
    region.links.flush();
    let bytes = std::mem::take(&mut *sink.0.lock().unwrap());
    let mut reader = Reader::new(&bytes);
    let mut packets = Vec::new();
    let mut reload_payloads = Vec::new();
    while !reader.remaining().is_empty() {
        let len = reader.varint().map_err(|e| e.to_string())?;
        let bytes = reader.bytes(len as usize).map_err(|e| e.to_string())?;
        let mut body = Reader::new(bytes);
        let packet = body.varint().map_err(|e| e.to_string())?;
        if packet != packets::UPDATE_TAGS {
            reload_payloads.push(hex(bytes));
        }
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
    result["reloadPayloads"] = json!(reload_payloads);
    let (roster, craft, captures) = reward_recipients(&mut global, &mut region, id, sink)?;
    result["rewardRecipients"] = roster;
    result["craft"] = craft;
    result["lifecycle"] = lifecycle(&mut global, &mut region, id, pack, &connection, &captures)?;
    Ok(result)
}

fn reward_recipients(
    global: &mut Global,
    region: &mut Region,
    owner: PlayerId,
    sink: Capture,
) -> Result<(Value, Value, Vec<Capture>), String> {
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
    let roster = packet_bytes(&captures, &[packets::SET_TITLES_ANIMATION])?;
    let tree = region.global.data.advancements.clone();
    let index = tree
        .tree()
        .index("probe:craft")
        .ok_or("missing craft advancement")?;
    let flush = |region: &mut Region| {
        let player = region.players.get_mut(&owner).unwrap();
        player
            .advancements
            .flush(tree.tree(), &mut region.links, owner);
        region.links.flush();
    };
    flush(region);
    packet_bytes(&captures, &[])?;
    let pos = BlockPos::new(0, 64, 0);
    if !region
        .chunks
        .set_block(pos, mc_bamboo_data::blocks::CRAFTING_TABLE)
    {
        return Err("could not place the crafting table".into());
    }
    let mut bench = Station::create(Kind::Crafting, 5, pos);
    bench.in_world = true;
    bench.open_recipes(region.global.data.recipe_source());
    bench.set_by_player(1, ItemStack::new(items::DIRT, 1));
    let result = item(&bench.slots[0]);
    let mut menu = Menu::new(5, ContainerKind::Chest, Target::Single(pos), 0);
    menu.station = Some(bench);
    region.menus.insert(owner, menu);
    crate::advancement_rewards::with_maps(global, region, false, |region, maps| {
        crate::menu::on_click_with_maps(
            region,
            maps,
            owner,
            crate::menu::ClickPacket {
                container_id: 5,
                state_id: 0,
                slot: 0,
                button: 0,
                input: ContainerInput::Pickup,
                changed_slots: Default::default(),
                carried: mc_bamboo_protocol::packet::play::HashedStack::Empty,
            },
        );
    });
    let player = &mut region.players.get_mut(&owner).unwrap();
    let progress = std::sync::Arc::make_mut(&mut player.advancements.progress)
        .get_mut(&index)
        .ok_or("craft progress missing")?;
    if !progress.is_done() {
        return Err("craft did not award probe:craft".into());
    }
    let obtained = progress
        .criteria
        .get_mut("made")
        .and_then(Option::as_mut)
        .ok_or("criterion missing")?;
    *obtained = chrono::DateTime::from_timestamp(1_700_000_000, 0)
        .unwrap()
        .into();
    flush(region);
    let take = item(
        &region.menus[&owner]
            .station
            .as_ref()
            .ok_or("missing craft menu")?
            .carried,
    );
    let packets = packet_bytes(
        &captures,
        &[
            packets::RECIPE_BOOK_ADD,
            packets::UPDATE_ADVANCEMENTS,
            packets::SET_TITLES_ANIMATION,
        ],
    )?;
    Ok((
        roster,
        json!({"result":result, "take":take, "done":true, "packets":packets}),
        captures,
    ))
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").expect("写入字符串");
    }
    result
}

fn packet_bytes(captures: &[Capture], ids: &[i32]) -> Result<Value, String> {
    let mut result = Vec::new();
    for capture in captures {
        let bytes = std::mem::take(&mut *capture.0.lock().unwrap());
        let mut reader = Reader::new(&bytes);
        let mut packets = Vec::new();
        while !reader.remaining().is_empty() {
            let len = reader.varint().map_err(|e| e.to_string())?;
            let bytes = reader.bytes(len as usize).map_err(|e| e.to_string())?;
            if ids.contains(&Reader::new(bytes).varint().map_err(|e| e.to_string())?) {
                packets.push(hex(bytes));
            }
        }
        result.push(packets);
    }
    Ok(json!(result))
}

fn select_packs(
    global: &mut Global,
    region: &mut Region,
    owner: PlayerId,
    selected: Vec<String>,
) -> Result<bool, String> {
    let before = global.packs.data.id;
    global
        .packs
        .request_reload(Selection::Explicit(selected), Bound::current(region, owner));
    let deadline = Instant::now() + Duration::from_secs(60);
    while global.packs.is_loading() || datapack::has_work(global) {
        datapack::tick(global, region);
        if Instant::now() >= deadline {
            return Err("pack reload timed out".into());
        }
        std::thread::yield_now();
    }
    region.links.flush();
    Ok(global.packs.data.id != before)
}

fn earth(bytes: &[u8]) -> Result<Value, String> {
    fn read(bytes: &[u8]) -> Result<Value, mc_bamboo_protocol::codec::DecodeError> {
        let mut r = Reader::new(bytes);
        let mut result = Value::Null;
        for _ in 0..r.varint()? {
            let registry = r.string(32767)?;
            for _ in 0..r.varint()? {
                let name = r.string(32767)?;
                let len = r.varint()?;
                let collect = registry == "minecraft:item" && name == "probe:earth";
                let mut ids = Vec::new();
                for _ in 0..len {
                    let id = r.varint()?;
                    if collect {
                        ids.push(id);
                    }
                }
                if collect {
                    result = json!(ids);
                }
            }
        }
        Ok(result)
    }
    read(bytes).map_err(|e| e.to_string())
}

fn sync_packets(frames: &[u8], configuration: bool) -> Result<Vec<Value>, String> {
    let mut reader = Reader::new(frames);
    let mut out = Vec::new();
    while !reader.remaining().is_empty() {
        let len = reader.varint().map_err(|e| e.to_string())?;
        let bytes = reader.bytes(len as usize).map_err(|e| e.to_string())?;
        let mut payload = Reader::new(bytes);
        let id = payload.varint().map_err(|e| e.to_string())?;
        if configuration || id == packets::UPDATE_TAGS {
            out.push(earth(payload.remaining())?);
        } else if matches!(
            id,
            packets::UPDATE_RECIPES | packets::RECIPE_BOOK_SETTINGS | packets::RECIPE_BOOK_ADD
        ) {
            out.push(hex(bytes).into());
        }
    }
    Ok(out)
}

fn join(
    region: &mut Region,
    id: PlayerId,
    sent: Arc<crate::NetworkTags>,
) -> Result<Vec<Value>, String> {
    let sink = Capture::default();
    let mut book = crate::recipe_book::RecipeBook::default();
    book.migrate(region.global.data.recipe_source());
    let request = crate::inbound::JoinRequest {
        id,
        uuid: uuid::Uuid::from_u128(id.0 as u128),
        name: format!("Join{}", id.0),
        properties: vec![],
        client: ClientInformation::default(),
        configuration_tags: Some(sent),
        transferred: false,
        origin: Default::default(),
        permission_level: 0,
        is_op: false,
        admitted: false,
        peer_ip: String::new(),
        address: String::new(),
        online_at_login: 0,
        saves: Default::default(),
        sink: Box::new(sink.clone()),
        inbox: Default::default(),
    };
    region.add_player(
        request,
        crate::region::JoinSettings {
            game_mode: GameMode::Survival,
            flying: false,
            difficulty_frames: &[],
            spawn: Default::default(),
            bed_exit: None,
            restored: Some(&Default::default()),
            permission_level: 0,
            is_op: false,
            experience: Default::default(),
            selected_slot: 0,
            recipe_book: book,
        },
    );
    region.links.flush();
    sync_packets(&sink.0.lock().unwrap(), false)
}

fn lifecycle(
    global: &mut Global,
    region: &mut Region,
    owner: PlayerId,
    pack: &str,
    connection: &crate::inbound::InboundSender,
    captures: &[Capture],
) -> Result<Value, String> {
    let mut switches = Vec::new();
    let mut stale = None;
    for install in [false, true] {
        let mut selected = vec!["vanilla".into()];
        if install {
            stale = Some(connection.configuration_tags());
            selected.push(pack.into());
        }
        if !select_packs(global, region, owner, selected)? {
            return Err("could not change selection".into());
        }
        let sync = sync_packets(&std::mem::take(&mut *captures[0].0.lock().unwrap()), false)?;
        let tree = global.packs.data.advancements.tree();
        let index = tree.index("probe:craft");
        let player = &region.players[&owner];
        let done = index
            .and_then(|i| player.advancements.progress.get(&i))
            .is_some_and(|p| p.is_done());
        switches.push(json!({"definition":index.is_some(),"done":done,"known":player.recipe_book.contains("probe:prize"),"sync":sync}));
    }
    let sent = connection.configuration_tags();
    let mut joining = sync_packets(sent.configuration().raw(), true)?;
    joining.extend(join(region, PlayerId(4), sent)?);
    let repaired = join(
        region,
        PlayerId(5),
        stale.ok_or("missing old configuration")?,
    )?;
    if repaired != joining {
        return Err("stale configuration was not repaired before recipes".into());
    }
    for capture in captures {
        capture.0.lock().unwrap().clear();
    }
    let old = Arc::clone(&global.packs.data);
    let broken = if pack.ends_with(".zip") {
        "file/broken.zip"
    } else {
        "file/broken"
    };
    let changed = select_packs(
        global,
        region,
        owner,
        vec!["vanilla".into(), pack.into(), broken.into()],
    )?;
    let retained = !changed && Arc::ptr_eq(&old, &global.packs.data);
    for capture in captures {
        if !sync_packets(&capture.0.lock().unwrap(), false)?.is_empty() {
            return Err("failed reload sent synchronization packets".into());
        }
    }
    let failures = packet_bytes(captures, &[packets::SYSTEM_CHAT])?;
    Ok(json!({"switches":switches,"join":joining,"failures":failures,"retained":retained}))
}
