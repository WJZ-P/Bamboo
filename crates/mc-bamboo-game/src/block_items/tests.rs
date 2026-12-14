use mc_bamboo_data::{blocks, items};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{
    cursor::Holder,
    value::{BannerPattern, PartialProfile, ResolvableProfile, SkinPatch},
};

use super::*;
use crate::{inbound::PlayerId, region::Region, world::tests::Harness};

const POS: BlockPos = BlockPos::new(3, -60, 8);
/// 放下方块的那名玩家。这里不查来源，只要有一个就行。
const TEST_PLAYER: PlayerId = PlayerId(0);

/// 一个只有方块的世界，方块已经放好。
fn region_with(block: u32) -> Harness {
    let mut server = Harness::new(8);
    server.ensure_loaded(&[POS.chunk()]);
    server.region().chunks.set_block(POS, block);
    server
}

/// 把一项组件的值编成线上的字节，放进物品。
fn with_component(item: i32, component: i32, value: &ComponentValue) -> ItemStack {
    let mut bytes = Vec::new();
    value.write(&mut bytes);
    ItemStack {
        item,
        count: 1,
        added: vec![(component, bytes)],
        removed: Vec::new(),
        bundle_selected: None,
    }
}

fn banner_layers() -> ComponentValue {
    ComponentValue::BannerPatterns(vec![BannerLayer {
        // `minecraft:flower` 在同步注册表里的下标。
        pattern: Holder::Id(12),
        color: DyeColor::Red.id(),
    }])
}

/// 区块里这一格方块实体的那段 NBT。
fn stored_tag(region: &Region) -> Option<Vec<u8>> {
    region.chunks.update_tag(POS).map(<[u8]>::to_vec)
}

#[test]
fn a_banner_keeps_its_patterns_and_sends_them_to_the_client() {
    let mut server = region_with(blocks::WHITE_BANNER);
    let banner = with_component(
        items::WHITE_BANNER,
        kinds::BANNER_PATTERNS,
        &banner_layers(),
    );

    apply(server.region(), POS, TEST_PLAYER, &banner);

    assert_eq!(
        server.region().block_items[&POS].get(kinds::BANNER_PATTERNS),
        Some(&banner_layers())
    );
    // `patterns` 里是图案的注册表名和颜色名，后面跟着方块实体自己那张空组件表。
    let tag = stored_tag(server.region()).expect("旗帜要发方块实体数据");
    let text = String::from_utf8_lossy(&tag).to_string();
    assert!(text.contains("patterns"), "{text}");
    assert!(text.contains("minecraft:flower"), "{text}");
    assert!(text.contains("red"), "{text}");
    assert!(text.contains("components"), "{text}");
}

#[test]
fn a_blank_banner_still_has_an_empty_pattern_list() {
    let mut server = region_with(blocks::WHITE_BANNER);
    apply(
        server.region(),
        POS,
        TEST_PLAYER,
        &ItemStack::new(items::WHITE_BANNER, 1),
    );

    // 官方用 `getOrDefault` 读图案，所以空白旗帜也留一份空列表，中键选取时还给物品。
    assert_eq!(
        collect(server.region(), POS).get(kinds::BANNER_PATTERNS),
        Some(&ComponentValue::BannerPatterns(Vec::new()))
    );
    // 空列表不写进 `getUpdateTag`，但方块实体的组件表还是要写。
    let tag = stored_tag(server.region()).expect("旗帜要发方块实体数据");
    assert!(!String::from_utf8_lossy(&tag).contains("patterns"));
}

#[test]
fn a_named_banner_sends_its_name() {
    let mut server = region_with(blocks::WHITE_BANNER);
    let name = ComponentValue::CustomName(Component::text("Standard"));
    let banner = with_component(items::WHITE_BANNER, kinds::CUSTOM_NAME, &name);

    apply(server.region(), POS, TEST_PLAYER, &banner);

    let tag = stored_tag(server.region()).expect("旗帜要发方块实体数据");
    let text = String::from_utf8_lossy(&tag).to_string();
    assert!(text.contains("CustomName"), "{text}");
    assert!(text.contains("Standard"), "{text}");
}

#[test]
fn a_skull_sends_its_profile_and_note_block_sound() {
    let mut server = region_with(blocks::PLAYER_HEAD);
    let profile = ComponentValue::Profile(ResolvableProfile {
        profile: Err(PartialProfile {
            name: Some("Kitten".to_owned()),
            id: None,
            properties: Vec::new(),
        }),
        skin_patch: SkinPatch {
            body: None,
            cape: None,
            elytra: None,
            slim: Some(true),
        },
    });
    let mut head = with_component(items::PLAYER_HEAD, kinds::PROFILE, &profile);
    let mut sound = Vec::new();
    ComponentValue::NoteBlockSound("minecraft:custom.sound".to_owned()).write(&mut sound);
    head.added.push((kinds::NOTE_BLOCK_SOUND, sound));

    apply(server.region(), POS, TEST_PLAYER, &head);

    let tag = stored_tag(server.region()).expect("头颅要发方块实体数据");
    let text = String::from_utf8_lossy(&tag).to_string();
    assert!(text.contains("profile"), "{text}");
    assert!(text.contains("Kitten"), "{text}");
    assert!(text.contains("slim"), "{text}");
    assert!(text.contains("note_block_sound"), "{text}");
    assert!(text.contains("minecraft:custom.sound"), "{text}");
    // 头颅的 `getUpdateTag` 走 `saveCustomOnly`，没有组件表。
    assert!(!text.contains("components"), "{text}");
}

#[test]
fn a_decorated_pot_sends_its_sherds() {
    let mut server = region_with(blocks::DECORATED_POT);
    let sherd = |item| ItemStackTemplate {
        item,
        count: 1,
        components: ComponentPatch::new(),
    };
    let decorations = ComponentValue::PotDecorations {
        back: Some(sherd(items::BRICK)),
        left: None,
        right: None,
        front: Some(sherd(items::ANGLER_POTTERY_SHERD)),
    };
    let pot = with_component(items::DECORATED_POT, kinds::POT_DECORATIONS, &decorations);

    apply(server.region(), POS, TEST_PLAYER, &pot);

    let tag = stored_tag(server.region()).expect("陶罐要发方块实体数据");
    let text = String::from_utf8_lossy(&tag).to_string();
    assert!(text.contains("sherds"), "{text}");
    assert!(text.contains("minecraft:brick"), "{text}");
    assert!(text.contains("minecraft:angler_pottery_sherd"), "{text}");
    assert!(!text.contains("left"), "{text}");
}

#[test]
fn a_plain_block_entity_has_nothing_to_send() {
    let mut server = region_with(blocks::CHEST);
    apply(
        server.region(),
        POS,
        TEST_PLAYER,
        &ItemStack::new(items::CHEST, 1),
    );

    assert_eq!(stored_tag(server.region()), None);
    // 箱子认自定义名和锁，两样都没有时不留条目。
    assert!(!server.region().block_items.contains_key(&POS));
}

#[test]
fn a_named_chest_keeps_its_name_but_sends_no_data() {
    let mut server = region_with(blocks::CHEST);
    let name = ComponentValue::CustomName(Component::text("Loot"));
    let chest = with_component(items::CHEST, kinds::CUSTOM_NAME, &name);

    apply(server.region(), POS, TEST_PLAYER, &chest);

    assert_eq!(
        custom_name(server.region(), POS),
        Some(&Component::text("Loot"))
    );
    // 箱子的 `getUpdateTag` 是空的，官方在区块包里写一个 `TAG_End`。
    assert_eq!(stored_tag(server.region()), None);
}

#[test]
fn an_empty_lock_counts_as_no_lock() {
    let mut server = region_with(blocks::CHEST);
    let lock = ComponentValue::Lock(Tag::Compound(Vec::new()));
    let chest = with_component(items::CHEST, kinds::LOCK, &lock);

    apply(server.region(), POS, TEST_PLAYER, &chest);

    assert!(!server.region().block_items.contains_key(&POS));
}

/// 锁留在方块实体上，中键选取把同一把锁还给物品。
///
/// The lock stays on the block entity, and middle-click copies it back onto the item.
#[test]
fn a_real_lock_stays_on_the_block_entity_and_comes_back_on_the_item() {
    let mut server = region_with(blocks::CHEST);
    let lock = ComponentValue::Lock(Tag::Compound(vec![(
        "items".to_owned(),
        Tag::String("minecraft:tripwire_hook".to_owned()),
    )]));
    let chest = with_component(items::CHEST, kinds::LOCK, &lock);

    apply(server.region(), POS, TEST_PLAYER, &chest);

    assert_eq!(
        server.region().block_items[&POS].get(kinds::LOCK),
        Some(&lock)
    );
    assert_eq!(collect(server.region(), POS).get(kinds::LOCK), Some(&lock));
    // 容器的 `getUpdateTag` 本来就是空的，锁不进区块包。
    // A container `getUpdateTag` is empty, so the lock is not in the chunk packet.
    assert_eq!(stored_tag(server.region()), None);
}

#[test]
fn a_shulker_box_keeps_the_items_from_its_container_component() {
    let mut server = region_with(blocks::SHULKER_BOX);
    let contents = ComponentValue::Container(vec![
        None,
        Some(ItemStackTemplate {
            item: items::DIAMOND,
            count: 5,
            components: ComponentPatch::new(),
        }),
    ]);
    let box_item = with_component(items::SHULKER_BOX, kinds::CONTAINER, &contents);

    apply(server.region(), POS, TEST_PLAYER, &box_item);

    let entry = &server.region().containers[&POS];
    assert!(entry.slots[0].is_empty());
    assert_eq!(entry.slots[1], ItemStack::new(items::DIAMOND, 5));
    assert!(entry.slots[2].is_empty());

    // `collectComponents` 把内容原样还出来，末尾的空格子不写。
    assert_eq!(
        collect(server.region(), POS).get(kinds::CONTAINER),
        Some(&contents)
    );
}

#[test]
fn a_container_slot_with_too_many_items_becomes_empty() {
    let mut server = region_with(blocks::CHEST);
    // 一组 99 个的钻石剑过不了 `validateStrict`，官方 `create` 这时返回空物品堆。
    let contents = ComponentValue::Container(vec![Some(ItemStackTemplate {
        item: items::DIAMOND_SWORD,
        count: 99,
        components: ComponentPatch::new(),
    })]);
    let chest = with_component(items::CHEST, kinds::CONTAINER, &contents);

    apply(server.region(), POS, TEST_PLAYER, &chest);

    assert!(server.region().containers[&POS].slots[0].is_empty());
}

#[test]
fn an_unknown_banner_pattern_id_is_left_out() {
    let mut server = region_with(blocks::WHITE_BANNER);
    let layers = ComponentValue::BannerPatterns(vec![BannerLayer {
        pattern: Holder::Inline(BannerPattern {
            asset_id: "minecraft:flower".to_owned(),
            translation_key: "block.minecraft.banner.flower".to_owned(),
        }),
        color: DyeColor::Blue.id(),
    }]);
    let banner = with_component(items::WHITE_BANNER, kinds::BANNER_PATTERNS, &layers);

    apply(server.region(), POS, TEST_PLAYER, &banner);

    // 内联的图案定义也写得出来。
    let tag = stored_tag(server.region()).expect("旗帜要发方块实体数据");
    let text = String::from_utf8_lossy(&tag).to_string();
    assert!(text.contains("asset_id"), "{text}");
    assert!(text.contains("translation_key"), "{text}");
}

#[test]
fn the_data_goes_away_with_the_block() {
    let mut server = region_with(blocks::WHITE_BANNER);
    let banner = with_component(
        items::WHITE_BANNER,
        kinds::BANNER_PATTERNS,
        &banner_layers(),
    );
    apply(server.region(), POS, TEST_PLAYER, &banner);
    assert!(stored_tag(server.region()).is_some());

    server.region().chunks.set_block(POS, blocks::STONE);
    assert_eq!(stored_tag(server.region()), None);

    forget(server.region(), POS);
    assert!(!server.region().block_items.contains_key(&POS));
}

#[test]
fn pick_data_keeps_campfire_timers_separate_from_sparse_food() {
    use mc_bamboo_blocks::CampfireEntity;
    let mut server = region_with(blocks::CAMPFIRE);
    let mut fire = CampfireEntity::new(POS);
    fire.set_item(2, ItemStack::new(items::POTATO, 1));
    fire.set_data(2, 37);
    fire.set_data(6, 600);
    server.region().block_entities.insert(Box::new(fire));
    let mut picked = ItemStack::new(items::CAMPFIRE, 1);
    add_block_data(server.region(), POS, &mut picked);
    let patch = picked.patch();
    let Some(ComponentValue::BlockEntityData(data)) = patch.get(kinds::BLOCK_ENTITY_DATA) else {
        panic!("missing cooking data")
    };
    assert_eq!(data.kind, entities::CAMPFIRE);
    assert_eq!(data.tag.len(), 2);
    assert_eq!(
        field(&data.tag, "CookingTimes"),
        Some(&Tag::IntArray(vec![0, 0, 37, 0]))
    );
    assert_eq!(
        field(&data.tag, "CookingTotalTimes"),
        Some(&Tag::IntArray(vec![0, 0, 600, 0]))
    );
    let Some(ComponentValue::Container(slots)) = patch.get(kinds::CONTAINER) else {
        panic!("missing food")
    };
    assert_eq!(slots.len(), 3);
    assert_eq!(slots[2].as_ref().unwrap().item, items::POTATO);
    let mut target = region_with(blocks::CAMPFIRE);
    target
        .region()
        .block_entities
        .insert(Box::new(CampfireEntity::new(POS)));
    apply(target.region(), POS, TEST_PLAYER, &picked);
    let fire = target
        .region()
        .block_entities
        .get::<CampfireEntity>(POS)
        .unwrap();
    assert_eq!(fire.items()[2], ItemStack::new(items::POTATO, 1));
    assert_eq!(fire.data_values(), [0, 0, 37, 0, 0, 0, 600, 0]);
}

#[test]
fn pick_data_keeps_the_jukebox_timer_only_while_playing() {
    let mut server = region_with(blocks::JUKEBOX);
    let region = server.region();
    container::entry_at(region, POS, container::ContainerKind::Jukebox).slots[0] =
        ItemStack::new(items::MUSIC_DISC_CAT, 1);
    region.redstone.set_jukebox_ticks(POS, 51);
    for expected in [Some(Tag::Long(51)), None] {
        let mut picked = ItemStack::new(items::JUKEBOX, 1);
        add_block_data(region, POS, &mut picked);
        let patch = picked.patch();
        let Some(ComponentValue::BlockEntityData(data)) = patch.get(kinds::BLOCK_ENTITY_DATA)
        else {
            panic!("missing record")
        };
        assert_eq!(data.kind, entities::JUKEBOX);
        assert_eq!(
            field(&data.tag, "ticks_since_song_started"),
            expected.as_ref()
        );
        assert!(field(&data.tag, "RecordItem").is_some());
        assert!(patch.get(kinds::CONTAINER).is_none());
        let mut target = region_with(blocks::JUKEBOX);
        apply(target.region(), POS, TEST_PLAYER, &picked);
        assert_eq!(
            target.region().redstone.is_jukebox_playing(POS),
            expected.is_some()
        );
        region.redstone.set_jukebox_playing(POS, false);
    }
}

#[test]
fn pick_data_returns_hive_occupants_and_their_flower() {
    use mc_bamboo_blocks::behaviour::machines::beehive_entity::{BeehiveEntity, Occupant};
    let mut server = region_with(blocks::BEEHIVE);
    let mut hive = BeehiveEntity::new(POS);
    hive.store(Occupant::generated(77));
    hive.set_saved_flower_pos(Some(POS.east()));
    let before = hive.additional();
    server.region().block_entities.insert(Box::new(hive));
    let mut picked = ItemStack::new(items::BEEHIVE, 1);
    add_block_data(server.region(), POS, &mut picked);
    let patch = picked.patch();
    assert!(patch.get(kinds::BEES).is_some());
    let Some(ComponentValue::BlockEntityData(data)) = patch.get(kinds::BLOCK_ENTITY_DATA) else {
        panic!("missing flower")
    };
    assert_eq!(data.tag.len(), 1);
    assert_eq!(
        field(&data.tag, "flower_pos"),
        Some(&Tag::IntArray(vec![4, -60, 8]))
    );
    let mut target = region_with(blocks::BEEHIVE);
    apply(target.region(), POS, TEST_PLAYER, &picked);
    let back = target
        .region()
        .block_entities
        .get::<BeehiveEntity>(POS)
        .unwrap();
    assert_eq!(back.additional(), before);
}

#[test]
fn pick_data_preserves_unconsumed_components_through_save_and_reload() {
    use crate::region::block_entity_cell;
    for (block, item) in [
        (blocks::COPPER_GOLEM_STATUE, items::COPPER_GOLEM_STATUE),
        (blocks::WHITE_BANNER, items::WHITE_BANNER),
    ] {
        let mut server = region_with(block);
        let lore = ComponentValue::Lore(vec![Component::text("lore")]);
        let mut stack = with_component(item, kinds::LORE, &lore);
        let mut patch = stack.patch();
        let name = ComponentValue::CustomName(Component::text("Ada"));
        patch.put(kinds::CUSTOM_NAME, PatchEntry::Set(name.clone()));
        patch.put(
            kinds::BLOCK_STATE,
            PatchEntry::Set(ComponentValue::BlockState(vec![(
                "unused".into(),
                "1".into(),
            )])),
        );
        (stack.added, stack.removed) = patch.to_opaque();
        apply(server.region(), POS, TEST_PLAYER, &stack);
        let saved = block_entity_cell::read(server.region(), POS).unwrap();
        let mut target = region_with(block);
        block_entity_cell::write(target.region(), POS, &saved).unwrap();
        let mut picked = ItemStack::new(item, 1);
        add_block_data(target.region(), POS, &mut picked);
        let patch = picked.patch();
        assert_eq!(patch.get(kinds::CUSTOM_NAME), Some(&name));
        assert_eq!(patch.get(kinds::LORE), Some(&lore));
        assert!(patch.get(kinds::BLOCK_ENTITY_DATA).is_none());
        assert!(patch.get(kinds::BLOCK_STATE).is_none());
    }
}
