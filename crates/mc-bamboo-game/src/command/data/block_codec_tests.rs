//! `/data ... block` 走区块存档编解码：读出来的就是存盘写的那一份，写回按读盘规则解码。
//!
//! `/data ... block` goes through the chunk save codec: reads return what a save
//! writes and writes decode with the disk-load rules.

use std::sync::{Arc, Mutex};

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    packet::{ClientboundPacket, play::SystemChat},
};
use mc_bamboo_storage::chunk_nbt::field;

use crate::{
    command::{
        data_source::{self, Kind, Source},
        on_command,
        tests::world_with,
    },
    global::Global,
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
    region::Region,
};

#[derive(Default, Clone)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Sink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

/// 链路里攒下的系统消息的翻译键。
/// Translation keys of the system messages sent so far.
fn feedback_keys(sink: &Sink) -> Vec<String> {
    let bytes = sink
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let mut out = Vec::new();
    let mut rest = bytes.as_slice();
    while let Ok(Some(bounds)) = find_frame(rest, MAX_FRAME_LEN) {
        let end = bounds.header_len + bounds.payload_len;
        let mut reader = Reader::new(&rest[bounds.header_len..end]);
        rest = &rest[end..];
        if reader.varint().ok() != Some(SystemChat::ID) {
            continue;
        }
        let mut nbt =
            mc_bamboo_nbt::Reader::new(reader.remaining(), mc_bamboo_nbt::Accounter::unlimited());
        if let Ok(entries) = nbt.compound()
            && let Some((_, Tag::String(key))) = entries.iter().find(|(key, _)| key == "translate")
        {
            out.push(key.clone());
        }
    }
    out
}

const AT: BlockPos = BlockPos::new(4, -60, 6);

fn world(state: u32) -> (Global, Region, PlayerId) {
    let (global, mut region, id) = world_with("Kitten", 2);
    region.chunks.set_block(AT, state);
    (global, region, id)
}

fn chest() -> (Global, Region, PlayerId) {
    let (global, mut region, id) = world_with("Kitten", 2);
    data_source::put_test_chest(&mut region, AT);
    (global, region, id)
}

fn read(global: &Global, region: &Region) -> Tag {
    data_source::read(
        global,
        region,
        &Source {
            kind: Kind::Block,
            block: Some(AT),
            entity: None,
            storage: None,
        },
    )
    .expect("block entity data")
}

fn run(global: &mut Global, region: &mut Region, id: PlayerId, command: &str) -> Vec<String> {
    let sink = Sink::default();
    region.links.add(id, Box::new(sink.clone()));
    region.global.send_command_feedback = true;
    on_command(global, region, id, command, None);
    region.links.flush();
    feedback_keys(&sink)
}

#[test]
fn get_returns_the_full_metadata_save_without_keep_packed() {
    let (global, region, _) = chest();
    let tag = read(&global, &region);
    // 官方 `saveWithFullMetadata`：`saveWithoutMetadata` 写 `components`，再写 id 和坐标。
    // Vanilla `saveWithFullMetadata` writes `components`, then the id and position.
    assert_eq!(field(&tag, "components"), Some(&Tag::Compound(Vec::new())));
    assert_eq!(
        field(&tag, "id"),
        Some(&Tag::String("minecraft:chest".to_owned()))
    );
    assert_eq!(field(&tag, "x"), Some(&Tag::Int(4)));
    assert!(
        field(&tag, "keepPacked").is_none(),
        "keepPacked is save-only"
    );
}

#[test]
fn lock_and_components_are_written_through_the_codec() {
    let (mut global, mut region, id) = chest();
    let feedback = run(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {lock:{items:\"minecraft:stone\"},components:{\"minecraft:custom_data\":{a:1b}}}",
    );
    assert!(
        feedback
            .iter()
            .any(|line| line.contains("commands.data.block.modified")),
        "{feedback:?}"
    );
    let tag = read(&global, &region);
    assert!(field(&tag, "lock").is_some(), "lock survives: {tag:?}");
    assert!(
        field(&tag, "components")
            .and_then(|map| field(map, "minecraft:custom_data"))
            .is_some(),
        "components survive: {tag:?}"
    );
}

#[test]
fn unknown_keys_are_kept_under_d9_and_the_command_still_succeeds() {
    let (mut global, mut region, id) = chest();
    let feedback = run(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {bamboo_unknown:1b}",
    );
    // 官方 `loadAdditional` 不读这个键，`setData` 仍然成功。
    // Vanilla `loadAdditional` ignores the key and `setData` still succeeds.
    assert!(
        feedback
            .iter()
            .any(|line| line.contains("commands.data.block.modified")),
        "{feedback:?}"
    );
    // 官方丢掉这个键；Bamboo 分不清它和只靠原样保留落盘的官方键，按 D9 留着
    // （已知限制，见模块文档）。
    // Vanilla drops the key; Bamboo cannot tell it from official keys saved only through
    // the preserved entry and keeps it under D9 (a known limitation, see the module docs).
    assert_eq!(
        field(&read(&global, &region), "bamboo_unknown"),
        Some(&Tag::Byte(1))
    );
}

#[test]
fn remove_resets_the_key_like_a_fresh_load() {
    let (mut global, mut region, id) = chest();
    on_command(
        &mut global,
        &mut region,
        id,
        "data modify block 4 -60 6 Items set value [{Slot:0b,id:\"minecraft:stone\",count:2}]",
        None,
    );
    assert_eq!(region.containers[&AT].slots[0].count, 2);
    on_command(
        &mut global,
        &mut region,
        id,
        "data remove block 4 -60 6 Items",
        None,
    );
    // 官方 `ChestBlockEntity.loadAdditional` 先清空物品再按 `Items` 读。
    // Vanilla `ChestBlockEntity.loadAdditional` clears the items before reading `Items`.
    assert!(region.containers[&AT].slots[0].is_empty());
}

#[test]
fn state_only_block_entities_round_trip_through_resave() {
    let (mut global, mut region, id) = world(blocks::JIGSAW);
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {name:\"minecraft:bamboo_name\",pool:\"minecraft:bamboo_pool\",placement_priority:3}",
        None,
    );
    let tag = read(&global, &region);
    assert_eq!(
        field(&tag, "name"),
        Some(&Tag::String("minecraft:bamboo_name".to_owned()))
    );
    assert_eq!(field(&tag, "placement_priority"), Some(&Tag::Int(3)));
}

#[test]
fn banner_patterns_reach_the_client_update_tag() {
    let (mut global, mut region, id) = world(blocks::WHITE_BANNER);
    region.block_changes.changed.clear();
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {patterns:[{pattern:\"minecraft:stripe_top\",color:\"red\"}]}",
        None,
    );
    let tag = read(&global, &region);
    assert!(field(&tag, "patterns").is_some(), "{tag:?}");
    // 官方 `sendBlockUpdated`：方块更新后面跟着带新图案的 `block_entity_data`。
    // Vanilla `sendBlockUpdated`: the block update carries `block_entity_data` with the patterns.
    assert!(region.block_changes.changed.contains(&AT));
    assert!(region.chunks.update_tag(AT).is_some());
}

#[test]
fn placed_chests_resolve_named_loot_in_their_world_at_first_read() {
    for (item, expected) in [
        ("diamond", mc_bamboo_data::items::DIAMOND),
        ("stick", mc_bamboo_data::items::STICK),
    ] {
        let (mut global, mut region, id) = chest();
        on_command(
            &mut global,
            &mut region,
            id,
            "setblock 4 -60 6 chest{LootTable:'example:outer',LootTableSeed:42L} strict",
            None,
        );
        assert_eq!(
            region.containers.get(&AT).unwrap().loot_table.as_deref(),
            Some("example:outer")
        );

        let mut layers = mc_bamboo_loot::data::Layers::default();
        for (name, entry) in [
            (
                "example:outer",
                serde_json::json!({"type":"minecraft:loot_table","value":"scoped_world_inner"}),
            ),
            (
                "minecraft:scoped_world_inner",
                serde_json::json!({"type":"minecraft:item","name":format!("minecraft:{item}")}),
            ),
        ] {
            layers.layer_mut(mc_bamboo_loot::data::Kind::Table).insert(
                name.into(),
                serde_json::json!({"pools":[{"rolls":1,"entries":[entry]}]}).to_string(),
            );
        }
        let loot =
            mc_bamboo_loot::LootData::new(Arc::clone(&region.global.data.tag_snapshot), layers);
        region.global.data = Arc::new(crate::datapack::DataGeneration {
            loot: Arc::new(loot),
            ..Default::default()
        });
        crate::container_loot::unpack_at(&mut region, AT);
        let chest = region.containers.get(&AT).unwrap();
        assert!(chest.loot_table.is_none());
        let contents: Vec<_> = chest
            .slots
            .iter()
            .filter(|item| !item.is_empty())
            .map(|item| (item.item, item.count))
            .collect();
        assert_eq!(contents, [(expected, 1)]);
    }
}

#[test]
fn a_write_marks_the_chunk_for_saving() {
    let (mut global, mut region, id) = chest();
    let _ = region.dirty.take();
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {LootTable:\"minecraft:chests/simple_dungeon\"}",
        None,
    );
    assert!(region.dirty.pending_contains(AT.chunk()));
}

/// 一个列表标签的长度，不是列表时是 `None`。
/// The length of a list tag, `None` for anything else.
fn list_len(tag: Option<&Tag>) -> Option<usize> {
    match tag {
        Some(Tag::List(items)) => Some(items.len()),
        _ => None,
    }
}

#[test]
fn a_conditional_key_new_to_the_cell_survives_a_merge() {
    // 新放下的潜影盒没有读盘条目、也没打开过：`Items` 只在非空时才写，官方
    // `loadAdditional` 照样读进来，`/data get` 和存盘都要看得到。
    // A fresh shulker box has no disk entry and was never opened: `Items` is written
    // only when non-empty, yet vanilla `loadAdditional` reads it, so reads and saves
    // must see it.
    let (mut global, mut region, id) = world(blocks::SHULKER_BOX);
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {Items:[{Slot:0b,id:\"minecraft:stone\",count:3}]}",
        None,
    );
    let tag = read(&global, &region);
    assert_eq!(list_len(field(&tag, "Items")), Some(1), "{tag:?}");

    // 末地折跃门的出口同理：`exit_portal` 只在有值时写。
    // The same for an end gateway exit, written only when present.
    let (mut global, mut region, id) = world(blocks::END_GATEWAY);
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {exit_portal:[I;10,70,-3]}",
        None,
    );
    let tag = read(&global, &region);
    assert_eq!(
        field(&tag, "exit_portal"),
        Some(&Tag::IntArray(vec![10, 70, -3])),
        "{tag:?}"
    );
}

#[test]
fn official_keys_carried_only_by_the_preserved_entry_survive_a_merge() {
    // 可疑沙子的 `item` 只靠原样保留的条目落盘；熔炉的 `CustomName`、唱片机的 `RecordItem`
    // 由存盘编码器从运行时表写。官方 `loadAdditional` 都读，`/data merge` 写进去都不能丢。
    // Suspicious sand `item` is saved only through the preserved entry; a furnace
    // `CustomName` and a jukebox `RecordItem` are written from the runtime tables.
    // Vanilla `loadAdditional` reads all of them, so none may be lost by `/data merge`.
    for (state, snbt, key) in [
        (
            blocks::SUSPICIOUS_SAND,
            "{item:{id:\"minecraft:diamond\",count:1}}",
            "item",
        ),
        (blocks::FURNACE, "{CustomName:\"Oven\"}", "CustomName"),
        (
            blocks::JUKEBOX,
            "{RecordItem:{id:\"minecraft:music_disc_cat\",count:1}}",
            "RecordItem",
        ),
    ] {
        let (mut global, mut region, id) = world(state);
        on_command(
            &mut global,
            &mut region,
            id,
            &format!("data merge block 4 -60 6 {snbt}"),
            None,
        );
        let tag = read(&global, &region);
        assert!(field(&tag, key).is_some(), "{key} dropped: {tag:?}");
    }
}

#[test]
fn a_bad_value_never_drops_the_live_block_entity() {
    // `RecipesUsed` 的值不是数字：Bamboo 的读盘工厂整条报错。官方 `loadAdditional` 按
    // `orElse(Map.of())` 只丢这一项，熔炉照常工作、物品还在。活方块实体被拿掉的话，
    // 物品跟着消失，存盘再按默认值写成 `Items:[]`。
    // A non-numeric `RecipesUsed` value fails Bamboo's whole disk factory. Vanilla
    // `loadAdditional` drops only that map (`orElse(Map.of())`) and the furnace keeps
    // working with its items. Losing the live entity would lose the items, and the save
    // would then write the default `Items:[]`.
    let (mut global, mut region, id) = world(blocks::FURNACE);
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {Items:[{Slot:0b,id:\"minecraft:coal_ore\",count:2}]}",
        None,
    );
    assert!(region.block_entities.find_dyn(AT).is_some());
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {RecipesUsed:{\"minecraft:coal_from_smelting_coal_ore\":\"x\"}}",
        None,
    );
    assert!(
        region.block_entities.find_dyn(AT).is_some(),
        "the furnace must stay live"
    );
    let tag = read(&global, &region);
    assert_eq!(list_len(field(&tag, "Items")), Some(1), "{tag:?}");
}

#[test]
fn a_merge_on_a_named_banner_keeps_the_name() {
    // 放下时从物品带来的名字在组件补丁里；`/data merge` 读出整条再写回，名字不能丢，
    // 也要按 `BannerBlockEntity.saveAdditional` 写成 `CustomName`。
    // The name carried from the item lives in the component patch; a `/data merge`
    // reads the whole tag and writes it back, so the name must survive under the
    // `CustomName` key of `BannerBlockEntity.saveAdditional`.
    use mc_bamboo_data::registries::data_component_type as component_kinds;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    use mc_bamboo_protocol::text::Component;
    let (mut global, mut region, id) = world(blocks::WHITE_BANNER);
    let mut patch = ComponentPatch::default();
    patch.put(
        component_kinds::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(Component::text("Flag"))),
    );
    region.block_items.insert(AT, patch);
    assert!(field(&read(&global, &region), "CustomName").is_some());
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {patterns:[{pattern:\"minecraft:stripe_top\",color:\"red\"}]}",
        None,
    );
    let tag = read(&global, &region);
    assert!(field(&tag, "CustomName").is_some(), "{tag:?}");
    assert!(field(&tag, "patterns").is_some(), "{tag:?}");
    assert!(crate::block_items::custom_name(&region, AT).is_some());
}

#[test]
fn a_merge_on_an_emptied_chest_does_not_bring_old_items_back() {
    // 读盘时箱子里有东西，之后被拿空（容器表里没有条目）。`/data merge` 写回的整条标签
    // 是现在的空箱子，存盘也不能让读盘时的旧 `Items` 回来。
    // The chest had items when loaded and was emptied since (no table entry). The tag
    // a `/data merge` writes back is the empty chest now, and a save must not bring
    // the old `Items` read from disk back.
    let (mut global, mut region, id) = world(blocks::CHEST);
    region.chunks.set_preserved_block_entity(
        AT,
        Tag::Compound(vec![
            ("id".to_owned(), Tag::String("minecraft:chest".to_owned())),
            ("x".to_owned(), Tag::Int(AT.x)),
            ("y".to_owned(), Tag::Int(AT.y)),
            ("z".to_owned(), Tag::Int(AT.z)),
            (
                "Items".to_owned(),
                Tag::List(vec![Tag::Compound(vec![
                    ("Slot".to_owned(), Tag::Byte(0)),
                    ("id".to_owned(), Tag::String("minecraft:diamond".to_owned())),
                    ("count".to_owned(), Tag::Int(5)),
                ])]),
            ),
        ]),
    );
    assert_eq!(list_len(field(&read(&global, &region), "Items")), Some(0));
    on_command(
        &mut global,
        &mut region,
        id,
        "data merge block 4 -60 6 {CustomName:\"Box\"}",
        None,
    );
    let tag = read(&global, &region);
    assert_eq!(list_len(field(&tag, "Items")), Some(0), "{tag:?}");
    assert!(field(&tag, "CustomName").is_some(), "{tag:?}");
    assert!(
        region
            .containers
            .get(&AT)
            .is_none_or(|entry| entry.slots.iter().all(|stack| stack.is_empty()))
    );
}

/// `/summon falling_block` 带 `TileEntityData`：落地放下箱子之后，物品和名字进了新箱子，
/// 默认的 `Items` 被顶层覆盖掉，命令反馈照常成功。
///
/// `/summon falling_block` with `TileEntityData`: once the chest lands, the items and
/// the name are in the new chest, the default `Items` is overwritten at the top level,
/// and the command reports success.
#[test]
fn a_summoned_falling_chest_lands_with_its_tile_entity_data() {
    let (mut global, mut region, id) = world_with("Kitten", 2);
    let feedback = run(
        &mut global,
        &mut region,
        id,
        "summon minecraft:falling_block 4.5 -55 6.5 {BlockState:{id:\"minecraft:chest\",\
         properties:{facing:\"east\"}},TileEntityData:{CustomName:\"Loot\",\
         Items:[{Slot:3b,id:\"minecraft:diamond\",count:2}]}}",
    );
    assert_eq!(feedback, ["commands.summon.success"]);
    for tick in 1..=30 {
        region.start_clock(crate::global::GameTime(tick));
        crate::interaction::run_entity_ticks(0, &mut region, None);
    }
    assert!(
        region
            .chunks
            .block(AT)
            .is_some_and(|state| { mc_bamboo_blocks::BlockState(state).is(blocks::CHEST) }),
        "the chest landed at {AT:?}"
    );
    let tag = read(&global, &region);
    assert_eq!(
        field(&tag, "CustomName"),
        Some(&Tag::String("Loot".to_owned()))
    );
    assert_eq!(list_len(field(&tag, "Items")), Some(1));
}

/// 官方 `BlockDataAccessor.setData` 在 `loadWithComponents` 之后 `setChanged`：比较器收到
/// `updateNeighbourForOutputSignal`，两刻后改读新内容。不只命令方块，箱子也一样。
///
/// Vanilla `BlockDataAccessor.setData` calls `setChanged` after `loadWithComponents`: the
/// comparator gets `updateNeighbourForOutputSignal` and re-reads two ticks later. Chests
/// too, not just command blocks.
#[test]
fn a_merge_on_a_chest_updates_the_comparator() {
    use crate::command::test_support::Scene;
    let mut scene = Scene::new(&[("Op", 2)]);
    let tick = |scene: &mut Scene| {
        scene.region.advance_tick();
        let mut port = crate::global_port::GlobalPort::Direct(&mut scene.global);
        crate::interaction::run_block_ticks(&mut port, &mut scene.region);
    };
    scene.run("setblock 2 -60 2 chest");
    scene.run("setblock 1 -60 2 comparator[facing=east]");
    for _ in 0..4 {
        tick(&mut scene);
    }
    let comparator = BlockPos::new(1, -60, 2);
    assert_eq!(scene.region.redstone.comparator_output(comparator), 0);
    let (feedback, _) =
        scene.run("data merge block 2 -60 2 {Items:[{Slot:0b,id:\"minecraft:stone\",count:64}]}");
    assert_eq!(feedback, ["commands.data.block.modified(2, -60, 2)"]);
    for _ in 0..4 {
        tick(&mut scene);
    }
    // 27 格里一整组：`1 + 1/27 * 14` 取整是 1。
    // One full stack in 27 slots: `1 + 1/27 * 14` floors to 1.
    assert_eq!(scene.region.redstone.comparator_output(comparator), 1);
}

/// 没有比较器看着时不通知：官方的输出信号通知没人读，带战利品表的箱子不会被解包。
///
/// Without a comparator watching nothing is notified: vanilla's output-signal update has
/// no reader, so a chest with a loot table stays packed.
#[test]
fn a_merge_without_a_comparator_keeps_the_loot_table_packed() {
    use crate::command::test_support::Scene;
    let mut scene = Scene::new(&[("Op", 2)]);
    scene.run("setblock 2 -60 2 chest");
    let (feedback, _) = scene.run(
        "data merge block 2 -60 2 {LootTable:\"minecraft:chests/simple_dungeon\",CustomName:\"Loot\"}",
    );
    assert_eq!(feedback, ["commands.data.block.modified(2, -60, 2)"]);
    let tag = super::super::super::region::block_entity_cell::read(
        &scene.region,
        BlockPos::new(2, -60, 2),
    )
    .expect("the chest reads");
    assert_eq!(
        field(&tag, "LootTable"),
        Some(&Tag::String("minecraft:chests/simple_dungeon".to_owned()))
    );
}
