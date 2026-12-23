//! 熔炉一类、酿造台、合成器和附魔台的菜单：锁（官方 `BaseContainerBlockEntity.canOpen`）
//! 和标题（官方 `Nameable.getDisplayName`）。
//!
//! Menus of furnaces, brewing stands, crafters and enchanting tables: the lock
//! (vanilla `BaseContainerBlockEntity.canOpen`) and the title (vanilla
//! `Nameable.getDisplayName`).

use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{ComponentValue, PatchEntry};

use super::*;

/// 方块和它在存档里的方块实体 id。
///
/// A block and its block entity id in the save.
const LOCKABLE: &[(u32, &str)] = &[
    (blocks::FURNACE, "minecraft:furnace"),
    (blocks::SMOKER, "minecraft:smoker"),
    (blocks::BLAST_FURNACE, "minecraft:blast_furnace"),
    (blocks::BREWING_STAND, "minecraft:brewing_stand"),
    (blocks::CRAFTER, "minecraft:crafter"),
];

/// 放方块，再按读盘的办法造它的方块实体（熔炉、酿造台要有活实例菜单才读得到格子）。
///
/// Place the block and build its block entity the way a load would (furnaces and
/// brewing stands need a live entity for the menu to read their slots).
fn place_station(fixture: &mut Fixture, state: u32, id: &str) -> BlockPos {
    let pos = Fixture::chest_pos();
    fixture.place(pos, state);
    if let Some(entity) = mc_bamboo_blocks::archive::block_entity::create_block_entity(
        id,
        pos,
        BlockState(state),
        &Tag::Compound(Vec::new()),
    )
    .expect("an empty block entity reads")
    {
        fixture.region.block_entities.insert(entity);
    }
    pos
}

fn set_component(fixture: &mut Fixture, pos: BlockPos, kind: i32, value: ComponentValue) {
    let mut patch = fixture.region.block_items.remove(&pos).unwrap_or_default();
    patch.put(kind, PatchEntry::Set(value));
    fixture.region.block_items.insert(pos, patch);
}

fn tripwire_lock() -> ComponentValue {
    ComponentValue::Lock(Tag::Compound(vec![(
        "items".to_owned(),
        Tag::String("minecraft:tripwire_hook".to_owned()),
    )]))
}

/// 带锁的熔炉一类、酿造台和合成器：空手打不开，发 `container.isLocked`；拿着钥匙能开。
///
/// Locked furnaces, brewing stands and crafters: an empty hand cannot open them and
/// gets `container.isLocked`; the key opens them.
#[test]
fn locked_furnaces_brewing_stands_and_crafters_need_the_key() {
    for &(state, id) in LOCKABLE {
        let mut fixture = Fixture::new();
        let pos = place_station(&mut fixture, state, id);
        set_component(&mut fixture, pos, kinds::LOCK, tripwire_lock());
        if let Some(player) = fixture.region.players.get_mut(&fixture.id) {
            player.game_mode = GameMode::Survival;
        }
        fixture.take_frames();
        assert!(
            !open_block(&mut fixture.region, fixture.id, pos),
            "{id}: opened without the key"
        );
        assert!(!fixture.region.menus.contains_key(&fixture.id), "{id}");
        let frames = fixture.take_frames();
        const LOCKED: &[u8] = b"container.isLocked";
        assert!(
            frames
                .iter()
                .any(|frame| frame.id == clientbound::SYSTEM_CHAT
                    && frame.body.windows(LOCKED.len()).any(|w| w == LOCKED)),
            "{id}: no locked message"
        );

        *fixture.inventory_slot(HOTBAR_START) = ItemStack::new(items::TRIPWIRE_HOOK, 1);
        assert!(
            open_block(&mut fixture.region, fixture.id, pos),
            "{id}: the key does not open it"
        );
        assert!(fixture.region.menus.contains_key(&fixture.id), "{id}");
    }
}

/// 改了名的熔炉一类、酿造台、合成器和附魔台，打开时标题就是那个名字。
///
/// A named furnace, brewing stand, crafter or enchanting table opens with its name as
/// the title.
#[test]
fn named_stations_open_with_their_name_as_the_title() {
    let mut stations = LOCKABLE.to_vec();
    stations.push((blocks::ENCHANTING_TABLE, "minecraft:enchanting_table"));
    for (state, id) in stations {
        let mut fixture = Fixture::new();
        let pos = place_station(&mut fixture, state, id);
        let name = Component::text(format!("named {id}"));
        set_component(
            &mut fixture,
            pos,
            kinds::CUSTOM_NAME,
            ComponentValue::CustomName(name.clone()),
        );
        fixture.take_frames();
        assert!(open_block(&mut fixture.region, fixture.id, pos), "{id}");
        let frames = fixture.take_frames();
        let open = frames
            .iter()
            .find(|frame| frame.id == clientbound::OPEN_SCREEN)
            .expect("open screen");
        let mut reader = open.reader();
        reader.varint().expect("container id");
        reader.varint().expect("menu type");
        let mut title = Vec::new();
        name.write(&mut title);
        assert_eq!(reader.rest(), title, "{id}: title");
    }
}

/// `GrindstoneBlock` 的标题键带 `_title`。
///
/// The title key of `GrindstoneBlock` ends in `_title`.
#[test]
fn a_grindstone_opens_with_its_own_title() {
    let mut fixture = Fixture::new();
    let pos = Fixture::chest_pos();
    fixture.place(pos, blocks::GRINDSTONE);
    fixture.take_frames();
    assert!(open_block(&mut fixture.region, fixture.id, pos));
    let frames = fixture.take_frames();
    let open = frames
        .iter()
        .find(|frame| frame.id == clientbound::OPEN_SCREEN)
        .expect("open screen");
    let mut reader = open.reader();
    reader.varint().expect("container id");
    reader.varint().expect("menu type");
    let mut title = Vec::new();
    Component::translate("container.grindstone_title", []).write(&mut title);
    assert_eq!(reader.rest(), title);
}
