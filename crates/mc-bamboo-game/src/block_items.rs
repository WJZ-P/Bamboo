//! 方块实体从物品上带来的数据，官方 `BlockEntity.applyComponents` 和 `collectComponents`。
//!
//! 官方每种方块实体用 `applyImplicitComponents` 挑自己认的几项组件，没被挑走的原样留在方块实体
//! 的组件表里。`block_entity_data` 和 `block_state` 不进入这张表。
//! Block entities keep unconsumed additions except block entity data and state.
//!
//! 挑出来的那几项存在 [`Region::block_items`] 里，就是官方 `collectComponents` 的结果，
//! 中键选取方块时原样还给物品。容器的内容不在这里，它在 [`crate::container`]。
//!
//! 客户端要渲染的那几种（旗帜、头颅、陶罐）还要把 `getUpdateTag` 编成 NBT 存进区块：
//! 区块包和 `block_entity_data` 都发它，做法和告示牌一样，见 [`crate::sign`]。

use mc_bamboo_core::{BlockPos, sign::DyeColor};
use mc_bamboo_data::{
    block_of_state,
    registries::{SYNCED_REGISTRIES, block_entity_type as entities, data_component_type as kinds},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue, PatchEntry,
        cursor::Holder,
        defaults,
        stack::ItemStackTemplate,
        validate,
        value::{BannerLayer, ResolvableProfile},
    },
    item::ItemStack,
    packet::play::GameMode,
    text::Component,
};
use tracing::debug;
use uuid::Uuid;

use crate::{
    container, container_loot,
    inbound::PlayerId,
    pos_map::PosMap,
    region::{Region, block_entity_cell},
};
use mc_bamboo_blocks::behaviour::machines::{
    BrewingStandEntity, CampfireEntity, FurnaceEntity, beehive_entity::BeehiveEntity,
};
use mc_bamboo_protocol::components::archive::components;

/// 旗帜的 `applyImplicitComponents` 和 `collectImplicitComponents` 读写的组件，按官方的顺序。
const BANNER: [i32; 2] = [kinds::BANNER_PATTERNS, kinds::CUSTOM_NAME];
/// 头颅的那几项。
const SKULL: [i32; 3] = [kinds::PROFILE, kinds::NOTE_BLOCK_SOUND, kinds::CUSTOM_NAME];
/// 饰纹陶罐：官方还读一项 `container`，见 [`apply`]。
const DECORATED_POT: [i32; 1] = [kinds::POT_DECORATIONS];
/// 容器：官方还读一项 `container`，内容进方块实体的物品栏。
const CONTAINER: [i32; 2] = [kinds::CUSTOM_NAME, kinds::LOCK];
/// 附魔台和命令方块：`EnchantingTableBlockEntity` / `CommandBlockEntity` 的
/// `applyImplicitComponents` 只读 `custom_name`。
///
/// Enchanting tables and command blocks: the `applyImplicitComponents` of
/// `EnchantingTableBlockEntity` / `CommandBlockEntity` reads only `custom_name`.
const NAME_ONLY: [i32; 1] = [kinds::CUSTOM_NAME];

/// 官方用 `getOrDefault` 读的那几项：物品上没有时也要留一份空值，`collectImplicitComponents`
/// 又会把它写回物品，所以中键选取一面空白旗帜拿到的物品带着一项空的 `banner_patterns`。
///
/// 用 `get` 读的那几项（名字、档案、音符音效、锁）没有就是没有。
fn empty_value(component: i32) -> Option<ComponentValue> {
    match component {
        kinds::BANNER_PATTERNS => Some(ComponentValue::BannerPatterns(Vec::new())),
        kinds::POT_DECORATIONS => Some(ComponentValue::PotDecorations {
            back: None,
            left: None,
            right: None,
            front: None,
        }),
        _ => None,
    }
}

/// 官方 `LockCode.NO_LOCK`：一个什么都不要求的物品谓词，NBT 里是个空的复合标签。
///
/// 官方 `collectImplicitComponents` 只在 `isLocked()` 时写 `lock`，所以这一项要当没有。
fn is_no_lock(component: i32, value: &ComponentValue) -> bool {
    matches!(
        (component, value),
        (kinds::LOCK, ComponentValue::Lock(Tag::Compound(entries))) if entries.is_empty()
    )
}

/// 这一格的方块实体类型，`minecraft:block_entity_type` 的注册表 ID。
fn block_entity_kind(region: &Region, pos: BlockPos) -> Option<i32> {
    region
        .chunks
        .block(pos)
        .and_then(block_of_state)?
        .block_entity_type
}

/// 这种方块实体认哪几项组件。不认组件的方块实体返回空。
fn implicit_components(kind: i32) -> &'static [i32] {
    match kind {
        entities::BANNER => &BANNER,
        entities::SKULL => &SKULL,
        entities::DECORATED_POT => &DECORATED_POT,
        entities::BEACON => &CONTAINER,
        entities::ENCHANTING_TABLE | entities::COMMAND_BLOCK => &NAME_ONLY,
        // 熔炉一类和酿造台也是 `BaseContainerBlockEntity`，认名字和锁；
        // 它们的物品在活方块实体里，不走 `copy_into_container`。
        // Furnaces and brewing stands are `BaseContainerBlockEntity` too and take the
        // name and lock; their items live in the live block entity, so
        // `copy_into_container` does not apply.
        entities::FURNACE
        | entities::SMOKER
        | entities::BLAST_FURNACE
        | entities::BREWING_STAND => &CONTAINER,
        _ if is_container(kind) => &CONTAINER,
        _ => &[],
    }
}

/// 官方 `BaseContainerBlockEntity` 的子类：自带物品栏、认 `custom_name`、`lock` 和 `container`。
///
/// 末影箱的方块实体不是它的子类（格子在玩家身上），所以不认组件。
fn is_container(kind: i32) -> bool {
    matches!(
        kind,
        entities::CHEST
            | entities::TRAPPED_CHEST
            | entities::BARREL
            | entities::SHULKER_BOX
            | entities::HOPPER
            | entities::DISPENSER
            | entities::DROPPER
            | entities::CRAFTER
    )
}

/// 官方 `BlockItem.updateBlockEntityComponents`：把放下去的物品上的组件搬进方块实体。
///
/// 先按权限合并自定义数据，再用物品组件覆盖对应字段。
/// Merge permitted custom data first, then let item components override their fields.
pub(crate) fn apply(region: &mut Region, pos: BlockPos, placer: PlayerId, stack: &ItemStack) {
    let Some(kind) = block_entity_kind(region, pos) else {
        return;
    };
    let patch = stack.patch();
    if let Some(ComponentValue::BlockEntityData(data)) = patch.get(kinds::BLOCK_ENTITY_DATA)
        && data.kind == kind
        && (!only_op_can_set_nbt(kind) || can_use_game_master_blocks(region, placer))
    {
        merge_block_entity_data(region, pos, &data.tag);
    }

    let mut implicit = ComponentPatch::new();
    for (component, entry) in patch.entries() {
        if matches!(entry, PatchEntry::Set(_)) && !consumes(kind, *component) {
            implicit.put(*component, entry.clone());
        }
    }
    for &component in implicit_components(kind) {
        let value = defaults::resolve(stack.item, &patch, component)
            .cloned()
            .or_else(|| empty_value(component));
        // 官方 `lock` 的默认值 `NO_LOCK` 就是一个空的物品谓词，和没锁一样。
        if let Some(value) = value.filter(|value| !is_no_lock(component, value)) {
            implicit.put(component, PatchEntry::Set(value));
        }
    }

    if stores_items(kind) || machine_inventory(kind) {
        let contents = match defaults::resolve(stack.item, &patch, kinds::CONTAINER) {
            Some(ComponentValue::Container(slots)) => slots.as_slice(),
            _ => &[],
        };
        if stores_items(kind) {
            copy_into_container(region, pos, contents);
        } else {
            copy_into_machine(region, pos, contents);
        }
    }
    if kind == entities::BEEHIVE
        && (patch.get(kinds::BEES).is_some() || patch.get(kinds::BLOCK_ENTITY_DATA).is_some())
    {
        let bees = patch
            .get(kinds::BEES)
            .and_then(|value| components::encode_value(value, 0).ok())
            .map_or_else(|| Tag::List(Vec::new()), |value| value.to_tag());
        let flower = region
            .block_entities
            .get::<BeehiveEntity>(pos)
            .and_then(BeehiveEntity::saved_flower_pos);
        let mut hive = BeehiveEntity::read(pos, &Tag::Compound(vec![("bees".into(), bees)]));
        hive.set_saved_flower_pos(flower);
        region.block_entities.insert(Box::new(hive));
    }
    if matches!(kind, entities::SIGN | entities::HANGING_SIGN) {
        apply_sign(region, pos, &patch);
    }
    // `RandomizableContainerBlockEntity.applyImplicitComponents` 读 `container_loot`：
    // 物品放下后这张表就在方块实体上，等第一次读写时才解包。
    // `applyImplicitComponents` moves `container_loot` onto the block entity; the
    // table stays there until the first read or write.
    if consumes(kind, kinds::CONTAINER_LOOT)
        && let Some(container) = container::kind_at(region, pos)
    {
        let loot = defaults::resolve(stack.item, &patch, kinds::CONTAINER_LOOT)
            .and_then(|value| match value {
                ComponentValue::ContainerLoot(tag) => container_loot::ContainerLoot::from_tag(tag),
                _ => None,
            })
            .or_else(|| {
                let data = patch.get(kinds::BLOCK_ENTITY_DATA)?;
                let ComponentValue::BlockEntityData(data) = data else {
                    return None;
                };
                if data.kind != kind {
                    return None;
                }
                let tag = &data.tag.iter().find(|(name, _)| name == "LootTable")?.1;
                let mc_bamboo_nbt::Tag::String(table) = tag else {
                    return None;
                };
                let seed = data
                    .tag
                    .iter()
                    .find(|(name, _)| name == "LootTableSeed")
                    .and_then(|(_, value)| match value {
                        mc_bamboo_nbt::Tag::Long(seed) => Some(*seed),
                        mc_bamboo_nbt::Tag::Int(seed) => Some(i64::from(*seed)),
                        _ => None,
                    })
                    .unwrap_or(0);
                Some(container_loot::ContainerLoot {
                    table: table.clone(),
                    seed,
                })
            });
        container_loot::set(&mut region.containers, pos, container, loot);
    }
    if implicit.entries().is_empty() {
        region.touch(pos);
        region.block_items.remove(&pos);
    } else {
        region.touch(pos);
        region.block_items.insert(pos, implicit);
    }
    refresh_update_tag(region, pos);
}

/// 把 `container` 组件里的物品放进这一格的容器，官方 `copyInto`：每一格都写，多出来的格清空。
///
/// 官方 `ItemContainerContents.copyInto`。
///
/// Official `ItemContainerContents.copyInto`.
fn copy_into_container(region: &mut Region, pos: BlockPos, contents: &[Option<ItemStackTemplate>]) {
    let Some(container) = container::kind_at(region, pos) else {
        return;
    };
    if contents.is_empty() && !region.containers.contains_key(&pos) {
        return;
    }
    let entry = container::entry_at(region, pos, container);
    for slot in 0..entry.slots.len() {
        entry.slots[slot] = contents
            .get(slot)
            .and_then(Option::as_ref)
            .map_or_else(ItemStack::empty, create_stack);
    }
}

/// 熔炉一类和酿造台的 `ItemContainerContents.copyInto`：每一格都写，多出来的格清空。
/// 官方直接写物品列表，不走 `setItem`，所以熔炉的烹饪时间不重算。别的方块什么都不做。
///
/// `ItemContainerContents.copyInto` for furnaces and brewing stands: every slot is
/// written and the rest cleared. Vanilla writes the item list directly, not through
/// `setItem`, so a furnace's cook time is not recomputed. Other blocks are untouched.
fn copy_into_machine(region: &mut Region, pos: BlockPos, contents: &[Option<ItemStackTemplate>]) {
    let stack_at = |slot: usize| {
        contents
            .get(slot)
            .and_then(Option::as_ref)
            .map_or_else(ItemStack::empty, create_stack)
    };
    if let Some(furnace) = region.block_entities.get_mut::<FurnaceEntity>(pos) {
        for slot in 0..furnace.items().len() {
            furnace.write_item(slot, stack_at(slot));
        }
    } else if let Some(fire) = region.block_entities.get_mut::<CampfireEntity>(pos) {
        for slot in 0..fire.items().len() {
            fire.set_item(slot, stack_at(slot));
        }
    } else if let Some(stand) = region.block_entities.get_mut::<BrewingStandEntity>(pos) {
        for slot in 0..stand.items().len() {
            stand.set_item(slot, stack_at(slot));
        }
    }
}

/// 官方 `ItemStackTemplate.create`：组件不合法时是空物品堆。
pub(crate) fn create_stack(template: &ItemStackTemplate) -> ItemStack {
    let (added, removed) = template.components.to_opaque();
    let stack = ItemStack {
        item: template.item,
        count: template.count,
        bundle_selected: None,
        added,
        removed,
    };
    if validate::validate_stack(&stack).is_err() {
        return ItemStack::empty();
    }
    stack
}

/// 官方 `ItemContainerContents.fromItems`：末尾的空格子不写。
pub(crate) fn container_contents_value(slots: &[ItemStack]) -> ComponentValue {
    let last = slots.iter().rposition(|stack| !stack.is_empty());
    let items = last.map_or_else(Vec::new, |last| {
        slots[..=last]
            .iter()
            .map(|stack| {
                (!stack.is_empty()).then(|| ItemStackTemplate {
                    item: stack.item,
                    count: stack.count,
                    components: stack.patch(),
                })
            })
            .collect()
    });
    ComponentValue::Container(items)
}

/// 官方 `BlockEntity.collectComponents`：方块实体身上的组件，中键选取时还给物品。
///
/// 方块实体是共享的，组件原样还给物品，和官方 `collectComponents` 一样。
///
/// The block entity is shared. Components go back onto the item as `collectComponents` writes them.
pub(crate) fn collect(region: &Region, pos: BlockPos) -> ComponentPatch {
    collect_components_at(
        &region.block_items,
        &region.containers,
        &region.block_entities,
        pos,
    )
}

/// `BlockEntity.collectComponents`，只借容器表、方块实体组件表和方块实体表，供方块逻辑用。
///
/// `BlockEntity.collectComponents` with only the three tables block logic can borrow.
pub(crate) fn collect_components_at(
    block_items: &std::collections::BTreeMap<BlockPos, ComponentPatch>,
    containers: &std::collections::BTreeMap<BlockPos, crate::container::ContainerEntry>,
    block_entities: &mc_bamboo_blocks::BlockEntities,
    pos: BlockPos,
) -> ComponentPatch {
    let mut patch = block_items.get(&pos).cloned().unwrap_or_default();
    // `BeehiveBlockEntity.collectImplicitComponents`：巢里的蜂（空巢也写）记成 `bees`。
    // `BeehiveBlockEntity.collectImplicitComponents`: the stored bees (even none) become
    // `bees`.
    if let Some(hive) =
        block_entities
            .get::<mc_bamboo_blocks::behaviour::machines::beehive_entity::BeehiveEntity>(pos)
        && let Some((_, bees)) = hive.additional().into_iter().find(|(key, _)| key == "bees")
    {
        match mc_bamboo_protocol::components::archive::components::decode_value(
            kinds::BEES,
            &bees,
            0,
        ) {
            Ok(value) => patch.put(kinds::BEES, PatchEntry::Set(value)),
            Err(error) => debug!(%error, "skipping the bees of a hive"),
        }
    }
    if let Some(entry) = containers.get(&pos)
        && !matches!(
            entry.kind,
            container::ContainerKind::Jukebox | container::ContainerKind::EnderChest
        )
    {
        patch.put(
            kinds::CONTAINER,
            PatchEntry::Set(container_contents_value(&entry.slots)),
        );
        if let Some(loot) = container_loot::pending(entry) {
            patch.put(
                kinds::CONTAINER_LOOT,
                PatchEntry::Set(ComponentValue::ContainerLoot(loot.to_tag())),
            );
        }
    }
    patch
}

/// 这一格的锁。空谓词和没有锁一样，返回 `None`。
///
/// This block's lock. An empty predicate is the same as no lock, so it returns `None`.
pub(crate) fn lock_tag(region: &Region, pos: BlockPos) -> Option<Tag> {
    lock_in(&region.block_items, pos).cloned()
}

/// 官方 `BaseContainerBlockEntity.isLocked`。
///
/// `BaseContainerBlockEntity.isLocked`.
pub(crate) fn is_locked(block_items: &PosMap<ComponentPatch>, pos: BlockPos) -> bool {
    lock_in(block_items, pos).is_some()
}

fn lock_in(block_items: &PosMap<ComponentPatch>, pos: BlockPos) -> Option<&Tag> {
    match block_items.get(&pos)?.get(kinds::LOCK) {
        Some(value @ ComponentValue::Lock(tag)) if !is_no_lock(kinds::LOCK, value) => Some(tag),
        _ => None,
    }
}

/// 这一格方块实体的自定义名，官方 `Nameable.getCustomName`。
pub(crate) fn custom_name(region: &Region, pos: BlockPos) -> Option<&Component> {
    match region.block_items.get(&pos)?.get(kinds::CUSTOM_NAME) {
        Some(ComponentValue::CustomName(name)) => Some(name),
        _ => None,
    }
}

/// 方块换了以后忘掉这一格的数据。区块里那份 NBT 由 `Chunk::set_block` 自己丢。
pub(crate) fn forget(region: &mut Region, pos: BlockPos) {
    region.touch(pos);
    region.block_items.remove(&pos);
}

/// 重算这一格要发给客户端的 NBT 并写进区块。
pub(crate) fn refresh_update_tag(region: &mut Region, pos: BlockPos) {
    let tag = update_tag(region, pos).map(|tag| {
        let mut out = Vec::new();
        tag.write_network(&mut out);
        out
    });
    region.chunks.set_update_tag(pos, tag);
}

/// 编码折跃门此刻的年龄和出口。区块包和方块实体更新包共用。
///
/// Encode the gateway's current age and exit for chunk and block entity packets.
pub(crate) fn gateway_update_tag(
    entities: &mc_bamboo_blocks::block_entity::BlockEntities,
    pos: BlockPos,
) -> Vec<u8> {
    use mc_bamboo_blocks::behaviour::misc::end_gateway::EndGatewayBlockEntity;

    let tag = entities.get::<EndGatewayBlockEntity>(pos).map_or_else(
        || EndGatewayBlockEntity::new(pos).additional(),
        |gateway| gateway.additional(),
    );
    let mut bytes = Vec::new();
    Tag::Compound(tag).write_network(&mut bytes);
    bytes
}

/// 官方 `BlockEntity.getUpdateTag`：客户端要渲染的那几种方块实体发这段 NBT。
///
/// 别的方块实体官方发的是空标签，区块包里写一个 `TAG_End`，所以返回 `None`。
///
/// Other block entities send an empty tag, which the chunk packet writes as `TAG_End`, so this returns `None`.
fn update_tag(region: &Region, pos: BlockPos) -> Option<Tag> {
    let kind = block_entity_kind(region, pos)?;
    if kind == entities::SHELF {
        use mc_bamboo_protocol::components::archive::slots::{SlottedItem, encode_slotted};
        let items = region
            .containers
            .get(&pos)
            .into_iter()
            .flat_map(|entry| entry.slots.iter().enumerate())
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(slot, stack)| {
                encode_slotted(&SlottedItem {
                    slot: slot as i32,
                    stack: stack.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let align = crate::region::block_entity_cell::preserved(
            region.chunks.chunk(pos.chunk()),
            pos,
            "minecraft:shelf",
        )
        .and_then(|tag| mc_bamboo_storage::chunk_nbt::field(tag, "align_items_to_bottom"))
        .is_some_and(|tag| matches!(tag, Tag::Byte(value) if *value != 0));
        return Some(Tag::Compound(vec![
            ("Items".into(), Tag::List(items)),
            ("align_items_to_bottom".into(), Tag::Byte(i8::from(align))),
        ]));
    }
    if kind == entities::BRUSHABLE_BLOCK {
        return region
            .block_entities
            .get::<mc_bamboo_blocks::brush::BrushableBlockEntity>(pos)
            .map(mc_bamboo_blocks::brush::BrushableBlockEntity::update_tag);
    }
    if kind == entities::DECORATED_POT {
        let patch = region.block_items.get(&pos).cloned().unwrap_or_default();
        return pot_tag(region, pos, &patch);
    }
    if kind == entities::BEACON {
        return Some(beacon_tag(region, pos));
    }
    if kind == entities::CONDUIT {
        // `ConduitBlockEntity.getUpdateTag` = `saveCustomOnly`：只有 `Target`。
        return Some(
            region
                .block_entities
                .get::<mc_bamboo_blocks::behaviour::misc::conduit_entity::ConduitBlockEntity>(pos)
                .map(|entity| Tag::Compound(entity.additional()))
                .unwrap_or_else(|| Tag::Compound(Vec::new())),
        );
    }
    let patch = region.block_items.get(&pos)?.clone();
    match kind {
        entities::BANNER => Some(banner_tag(&patch)),
        entities::SKULL => skull_tag(&patch),
        _ => None,
    }
}

/// 信标的 `getUpdateTag` 走 `saveCustomOnly`（即 `saveAdditional`）：
/// `primary_effect`、`secondary_effect`、`Levels`、`CustomName`、`lock`。
///
/// Official `BeaconBlockEntity.getUpdateTag()` delegates to `saveCustomOnly` (`saveAdditional`).
fn beacon_tag(region: &Region, pos: BlockPos) -> Tag {
    let mut entries = region
        .block_entities
        .get::<mc_bamboo_blocks::behaviour::misc::beacon::BeaconBlockEntity>(pos)
        .map(|entity| entity.additional())
        .unwrap_or_else(|| vec![("Levels".to_owned(), Tag::Int(0))]);
    if let Some(patch) = region.block_items.get(&pos)
        && let Some(name) = custom_name_tag(patch)
    {
        entries.push(("CustomName".to_owned(), name));
    }
    if let Some(lock) = lock_tag(region, pos) {
        entries.push(("lock".to_owned(), lock));
    }
    Tag::Compound(entries)
}

/// 旗帜的 `getUpdateTag` 走 `saveWithoutMetadata`，所以末尾还有方块实体自己的组件表。
fn banner_tag(patch: &ComponentPatch) -> Tag {
    let mut entries = Vec::new();
    if let Some(ComponentValue::BannerPatterns(layers)) = patch.get(kinds::BANNER_PATTERNS)
        && !layers.is_empty()
    {
        match banner_patterns_tag(layers) {
            Some(tag) => entries.push(("patterns".to_owned(), tag)),
            None => debug!("skipping banner patterns: an unknown pattern cannot be written"),
        }
    }
    if let Some(name) = custom_name_tag(patch) {
        entries.push(("CustomName".to_owned(), name));
    }
    entries.push((
        "components".to_owned(),
        extra_components(entities::BANNER, patch),
    ));
    Tag::Compound(entries)
}

/// 官方 `BannerPatternLayers.CODEC`：一串 `{pattern, color}`。
fn banner_patterns_tag(layers: &[BannerLayer]) -> Option<Tag> {
    let mut list = Vec::with_capacity(layers.len());
    for layer in layers {
        let pattern = match &layer.pattern {
            Holder::Id(id) => Tag::String(registry_entry("minecraft:banner_pattern", *id)?),
            Holder::Inline(pattern) => Tag::Compound(vec![
                ("asset_id".to_owned(), Tag::String(pattern.asset_id.clone())),
                (
                    "translation_key".to_owned(),
                    Tag::String(pattern.translation_key.clone()),
                ),
            ]),
        };
        list.push(Tag::Compound(vec![
            ("pattern".to_owned(), pattern),
            (
                "color".to_owned(),
                Tag::String(DyeColor::from_id(layer.color).name().to_owned()),
            ),
        ]));
    }
    Some(Tag::List(list))
}

/// 头颅的 `getUpdateTag` 走 `saveCustomOnly`，没有组件表。三项都没有时官方发的是空标签。
fn skull_tag(patch: &ComponentPatch) -> Option<Tag> {
    let mut entries = Vec::new();
    if let Some(ComponentValue::Profile(profile)) = patch.get(kinds::PROFILE) {
        entries.push(("profile".to_owned(), profile_tag(profile)));
    }
    if let Some(ComponentValue::NoteBlockSound(sound)) = patch.get(kinds::NOTE_BLOCK_SOUND) {
        entries.push(("note_block_sound".to_owned(), Tag::String(sound.clone())));
    }
    if let Some(name) = custom_name_tag(patch) {
        entries.push(("custom_name".to_owned(), name));
    }
    (!entries.is_empty()).then_some(Tag::Compound(entries))
}

/// 官方 `ResolvableProfile.CODEC`：档案和皮肤补丁写在同一个复合标签里。
fn profile_tag(profile: &ResolvableProfile) -> Tag {
    let mut entries = Vec::new();
    match &profile.profile {
        // `ExtraCodecs.STORED_GAME_PROFILE`：UUID 和名字都是必填的。
        Ok(full) => entries = resolved_profile_fields(full.id, &full.name, &full.properties),
        // `ResolvableProfile.Partial.MAP_CODEC`：名字和 UUID 都是可选的。
        Err(partial) => {
            if let Some(name) = &partial.name {
                entries.push(("name".to_owned(), Tag::String(name.clone())));
            }
            if let Some(id) = partial.id {
                entries.push(("id".to_owned(), uuid_tag(id)));
            }
            if !partial.properties.is_empty() {
                entries.push(("properties".to_owned(), properties_tag(&partial.properties)));
            }
        }
    }

    // `PlayerSkin.Patch.MAP_CODEC`，字段名和组件里的顺序不同：`body` 存的键是 `texture`。
    let skin = &profile.skin_patch;
    for (key, asset) in [
        ("texture", &skin.body),
        ("cape", &skin.cape),
        ("elytra", &skin.elytra),
    ] {
        if let Some(asset) = asset {
            entries.push((key.to_owned(), Tag::String(asset.clone())));
        }
    }
    if let Some(slim) = skin.slim {
        let model = if slim { "slim" } else { "wide" };
        entries.push(("model".to_owned(), Tag::String(model.to_owned())));
    }
    Tag::Compound(entries)
}

pub(crate) fn resolved_profile_fields(
    id: Uuid,
    name: &str,
    properties: &[mc_bamboo_core::profile::Property],
) -> Vec<(String, Tag)> {
    let mut fields = vec![
        ("id".into(), uuid_tag(id)),
        ("name".into(), Tag::String(name.to_owned())),
    ];
    if !properties.is_empty() {
        fields.push(("properties".into(), properties_tag(properties)));
    }
    fields
}

/// 官方 `ExtraCodecs.PROPERTY_MAP` 写出来的那一份：一串 `{name, value, signature?}`。
fn properties_tag(properties: &[mc_bamboo_protocol::components::value::Property]) -> Tag {
    Tag::List(
        properties
            .iter()
            .map(|property| {
                let mut entries = vec![
                    ("name".to_owned(), Tag::String(property.name.clone())),
                    ("value".to_owned(), Tag::String(property.value.clone())),
                ];
                if let Some(signature) = &property.signature {
                    entries.push(("signature".to_owned(), Tag::String(signature.clone())));
                }
                Tag::Compound(entries)
            })
            .collect(),
    )
}

/// 官方 `UUIDUtil.CODEC`：四个 int，从高位开始。
fn uuid_tag(uuid: Uuid) -> Tag {
    let (high, low) = uuid.as_u64_pair();
    Tag::IntArray(vec![
        (high >> 32) as i32,
        high as i32,
        (low >> 32) as i32,
        low as i32,
    ])
}

/// 饰纹陶罐的 `getUpdateTag`：`sherds` 之后是罐子里那一格的 `item`。
///
/// A decorated pot's `getUpdateTag`: `sherds`, then the stored slot as `item`.
fn pot_tag(region: &Region, pos: BlockPos, patch: &ComponentPatch) -> Option<Tag> {
    let mut entries = Vec::new();
    if let Some(ComponentValue::PotDecorations {
        back,
        left,
        right,
        front,
    }) = patch.get(kinds::POT_DECORATIONS)
    {
        let sides = [
            ("back", back),
            ("left", left),
            ("right", right),
            ("front", front),
        ];
        for (key, side) in sides {
            let Some(side) = side else { continue };
            let Some(tag) = template_tag(side) else {
                debug!("skipping pot sherds: a sherd carries components we cannot write");
                return None;
            };
            entries.push((key.to_owned(), tag));
        }
    }
    let mut tag = Vec::new();
    if !entries.is_empty() {
        tag.push(("sherds".to_owned(), Tag::Compound(entries)));
    }
    if let Some(item) = pot_item_tag(region, pos) {
        tag.push(("item".to_owned(), item));
    }
    (!tag.is_empty()).then_some(Tag::Compound(tag))
}

fn pot_item_tag(region: &Region, pos: BlockPos) -> Option<Tag> {
    let stack = region.containers.get(&pos)?.slots.first()?;
    if stack.is_empty() {
        return None;
    }
    let encoded = mc_bamboo_protocol::components::archive::stack::encode_stack(
        stack.item,
        stack.count,
        &stack.patch(),
    )
    .ok()?;
    Some(encoded.to_tag())
}

/// 官方 `ItemStackTemplate.MAP_CODEC`：`count` 是 1、组件是空的时候都不写。
///
/// 组件不是空的时候返回 `None`：组件的 NBT 形式要整套 DFU 的 `Codec`，我们不写。
fn template_tag(template: &ItemStackTemplate) -> Option<Tag> {
    if !template.components.entries().is_empty() {
        return None;
    }
    let name = mc_bamboo_data::items::ITEMS
        .get(usize::try_from(template.item).ok()?)?
        .name;
    let mut entries = vec![("id".to_owned(), Tag::String(name.to_owned()))];
    if template.count != 1 {
        entries.push(("count".to_owned(), Tag::Int(template.count)));
    }
    Some(Tag::Compound(entries))
}

fn custom_name_tag(patch: &ComponentPatch) -> Option<Tag> {
    match patch.get(kinds::CUSTOM_NAME) {
        Some(ComponentValue::CustomName(name)) => Some(name.tag().clone()),
        _ => None,
    }
}

/// 同步给客户端的注册表里第 `id` 个条目的名字。
fn registry_entry(registry: &str, id: i32) -> Option<String> {
    SYNCED_REGISTRIES
        .iter()
        .find(|synced| synced.name == registry)?
        .entries
        .get(usize::try_from(id).ok()?)
        .map(|&name| name.to_owned())
}

/// 官方 `ServerGamePacketListenerImpl.addBlockDataToItem`：中键选取带上方块实体的数据。
///
/// 先是 `saveCustomOnly` 去掉 `removeComponentsFromTag` 丢掉的键，剩下的进 `block_entity_data`；
/// 再把 `collectComponents` 盖到物品上。活机器的格子以当前时刻为准。
/// Apply collected components last, using live machine inventories.
pub(crate) fn add_block_data(region: &Region, pos: BlockPos, stack: &mut ItemStack) {
    let Some(kind) = block_entity_kind(region, pos) else {
        return;
    };
    let mut patch = stack.patch();
    if let Ok(Tag::Compound(mut tag)) = block_entity_cell::read(region, pos) {
        if matches!(kind, entities::SIGN | entities::HANGING_SIGN) {
            for (key, id) in [
                ("front_text", kinds::SIGN_TEXT_FRONT),
                ("back_text", kinds::SIGN_TEXT_BACK),
            ] {
                if let Some(value) = field(&tag, key)
                    && let Ok(text) = components::decode_value(id, value, 0)
                {
                    patch.put(id, PatchEntry::Set(text));
                }
            }
            if matches!(field(&tag, "is_waxed"), Some(Tag::Byte(1))) {
                patch.put(kinds::WAXED, PatchEntry::Set(ComponentValue::Waxed));
            }
        }
        tag.retain(|(key, _)| !removed_from_tag(kind, key));
        if !tag.is_empty() {
            let data = mc_bamboo_protocol::components::value::TypedEntityData { kind, tag };
            patch.put(
                kinds::BLOCK_ENTITY_DATA,
                PatchEntry::Set(ComponentValue::BlockEntityData(data)),
            );
        }
    }
    for (component, entry) in collect(region, pos).entries() {
        patch.put(*component, entry.clone());
    }
    if machine_inventory(kind) || (stores_items(kind) && patch.get(kinds::CONTAINER).is_none()) {
        let slots: &[ItemStack] =
            if let Some(fire) = region.block_entities.get::<CampfireEntity>(pos) {
                fire.items()
            } else if let Some(furnace) = region.block_entities.get::<FurnaceEntity>(pos) {
                furnace.items()
            } else if let Some(stand) = region.block_entities.get::<BrewingStandEntity>(pos) {
                stand.items()
            } else {
                &[]
            };
        patch.put(
            kinds::CONTAINER,
            PatchEntry::Set(container_contents_value(slots)),
        );
    }
    (stack.added, stack.removed) = patch.to_opaque();
}

fn apply_sign(region: &mut Region, pos: BlockPos, patch: &ComponentPatch) {
    use mc_bamboo_core::sign::{LINES, SignText};

    let side = |id| {
        let Some(ComponentValue::SignTextFront(text) | ComponentValue::SignTextBack(text)) =
            patch.get(id)
        else {
            return SignText::EMPTY;
        };
        let lines = |values: &[Component]| {
            let array: &[Component; LINES] = values.try_into().ok()?;
            Some(array.each_ref().map(|line| line.tag().clone()))
        };
        let Some(messages) = lines(&text.messages) else {
            return SignText::EMPTY;
        };
        let raw = SignText {
            messages,
            filtered: None,
            color: DyeColor::from_id(text.color),
            glowing: text.has_glowing_text,
        };
        match text.filtered_messages.as_deref().and_then(lines) {
            Some(filtered) => raw.with_filtered(filtered),
            None => raw,
        }
    };
    // 自定义数据已经按权限加载。组件只替换两面文字和蜡封，保留权限和编辑者。
    // Custom data has passed the permission check. Components replace only the two faces and wax.
    if let Some(mut content) = region.chunks.sign(pos) {
        content.front = side(kinds::SIGN_TEXT_FRONT);
        content.back = side(kinds::SIGN_TEXT_BACK);
        content.waxed = patch.get(kinds::WAXED).is_some();
        region.chunks.set_sign(pos, content);
    }
}

fn machine_inventory(kind: i32) -> bool {
    matches!(
        kind,
        entities::CAMPFIRE
            | entities::FURNACE
            | entities::BLAST_FURNACE
            | entities::SMOKER
            | entities::BREWING_STAND
    )
}

fn stores_items(kind: i32) -> bool {
    is_container(kind)
        || matches!(
            kind,
            entities::DECORATED_POT | entities::CHISELED_BOOKSHELF | entities::SHELF
        )
}

/// `Player.canUseGameMasterBlocks`：`instabuild`（创造模式）且权限至少游戏管理员。找不到
/// 放置者（官方 `player == null`）时为假。
///
/// `Player.canUseGameMasterBlocks`: `instabuild` (creative) and at least gamemaster. False
/// without a placer (vanilla `player == null`).
fn can_use_game_master_blocks(region: &Region, placer: PlayerId) -> bool {
    region.players.get(&placer).is_some_and(|player| {
        matches!(player.game_mode, GameMode::Creative)
            && player.permission_level >= mc_bamboo_command::permission::GAMEMASTERS
    })
}

/// `BlockEntity.applyComponents` 里被读走的组件不进入剩余组件表。
/// Components read during application are excluded from the residual map.
pub(crate) fn consumes(kind: i32, component: i32) -> bool {
    match component {
        kinds::BLOCK_ENTITY_DATA | kinds::BLOCK_STATE => true,
        kinds::CONTAINER => stores_items(kind) || machine_inventory(kind),
        kinds::CONTAINER_LOOT => is_container(kind) || kind == entities::DECORATED_POT,
        kinds::BEES => kind == entities::BEEHIVE,
        kinds::SIGN_TEXT_FRONT | kinds::SIGN_TEXT_BACK | kinds::WAXED => {
            matches!(kind, entities::SIGN | entities::HANGING_SIGN)
        }
        _ => implicit_components(kind).contains(&component),
    }
}

/// 方块实体保存未被隐式字段消费的物品组件。
/// Save the item's remaining additions in the block entity component map.
pub(crate) fn extra_components(kind: i32, patch: &ComponentPatch) -> Tag {
    let mut entries = Vec::new();
    for (component, entry) in patch.entries() {
        if !consumes(kind, *component)
            && !mc_bamboo_protocol::components::archive::stack::is_transient(*component)
            && let PatchEntry::Set(value) = entry
            && let Some(key) = kinds::name_of(*component)
            && let Ok(value) = components::encode_value(value, 0)
        {
            entries.push((key.to_owned(), value.to_tag()));
        }
    }
    Tag::Compound(entries)
}

fn removed_from_tag(kind: i32, key: &str) -> bool {
    if block_entity_cell::METADATA.contains(&key) || key == "components" {
        return true;
    }
    match kind {
        entities::SIGN | entities::HANGING_SIGN => {
            matches!(key, "front_text" | "back_text" | "is_waxed")
        }
        entities::BANNER => matches!(key, "patterns" | "CustomName"),
        entities::SKULL => matches!(key, "profile" | "note_block_sound" | "custom_name"),
        entities::DECORATED_POT => matches!(key, "sherds" | "item" | "LootTable" | "LootTableSeed"),
        entities::BEEHIVE => key == "bees",
        entities::CAMPFIRE | entities::CHISELED_BOOKSHELF | entities::SHELF => key == "Items",
        entities::COMMAND_BLOCK => matches!(key, "CustomName" | "conditionMet" | "powered"),
        entities::ENCHANTING_TABLE => key == "CustomName",
        entities::BEACON => matches!(key, "CustomName" | "lock"),
        _ if is_container(kind) || machine_inventory(kind) => matches!(
            key,
            "CustomName" | "lock" | "Items" | "LootTable" | "LootTableSeed"
        ),
        _ => false,
    }
}

/// `BlockEntityType.onlyOpCanSetNbt` 限制方块实体自定义数据，物品组件另行应用。
/// The permission check applies to block entity data independently of item components.
fn only_op_can_set_nbt(kind: i32) -> bool {
    matches!(
        kind,
        entities::COMMAND_BLOCK
            | entities::LECTERN
            | entities::SIGN
            | entities::HANGING_SIGN
            | entities::MOB_SPAWNER
            | entities::TRIAL_SPAWNER
    )
}

fn merge_block_entity_data(region: &mut Region, pos: BlockPos, fields: &[(String, Tag)]) {
    let Ok(mut saved) = block_entity_cell::read(region, pos) else {
        return;
    };
    let mut merged = saved.clone();
    merged.merge_from(&Tag::Compound(fields.to_vec()));
    if let (Tag::Compound(before), Tag::Compound(after)) = (&mut saved, &mut merged) {
        for entries in [before, after] {
            entries.retain(|(key, _)| {
                key != "components" && !block_entity_cell::METADATA.contains(&key.as_str())
            });
        }
    }
    if saved != merged && block_entity_cell::set_data(region, pos, &merged).is_err() {
        debug!(?pos, "block_entity_data could not be loaded");
    }
}

fn field<'a>(entries: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests;
