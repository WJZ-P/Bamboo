//! `capture_player` / `restore_player`：玩家存档里的几部分，和 `playerdata` 用同样的键。
//! `capture_player` / `restore_player`: parts of a player's save under the same keys as `playerdata`.
use super::super::combat;
use crate::{
    inbound::PlayerId, inventory::Inventory, menu, player::Player, plugin::player_files,
    region::Region,
};
use mc_bamboo_blocks::entity::mob::{attributes::Attributes, effects::EffectMap, nbt};
use mc_bamboo_core::DimId;
use mc_bamboo_data::{registries::attribute, version::DATA_VERSION};
use mc_bamboo_nbt::Tag;
use mc_bamboo_plugin::{
    abi::{self, Status},
    fail,
};
use mc_bamboo_protocol::{
    components::archive::slots::SlottedItem, item::ItemStack, packet::play::RemoveMobEffect,
};
use mc_bamboo_storage::player_data::{PlayerData, field};

/// 每一部分写哪几个键；第一个是记号，没有它就是当初没存这一部分。
/// The keys of each part. The first marks its presence: without it the part was never captured.
const PARTS: [(u32, &[&str]); 8] = [
    (
        abi::PART_INVENTORY,
        &["Inventory", "equipment", "SelectedItemSlot"],
    ),
    (abi::PART_ENDER_CHEST, &["EnderItems"]),
    (
        abi::PART_EXPERIENCE,
        &["XpLevel", "XpP", "XpTotal", "XpSeed"],
    ),
    (
        abi::PART_HEALTH,
        &[
            "Health",
            "AbsorptionAmount",
            "foodLevel",
            "foodTickTimer",
            "foodSaturationLevel",
            "foodExhaustionLevel",
        ],
    ),
    (abi::PART_EFFECTS, &["active_effects"]),
    (abi::PART_GAME_MODE, &["playerGameType"]),
    (abi::PART_ATTRIBUTES, &["attributes"]),
    (abi::PART_LOCATION, &["Pos", "Rotation", "Dimension"]),
];
const ITEM_PARTS: u32 = abi::PART_INVENTORY | abi::PART_ENDER_CHEST;

/// 没有这个键，或者是个有限的数。玩家存档读到别的类型会悄悄换成缺省值，这里不行。
/// The key is absent or a finite number. Loading a player file silently replaces any other type with
/// a default, which would lose something here.
fn number_or_absent(tag: &Tag, key: &str) -> bool {
    match field(tag, key) {
        None | Some(Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_)) => true,
        Some(Tag::Float(value)) => value.is_finite(),
        Some(Tag::Double(value)) => value.is_finite(),
        _ => false,
    }
}

/// 物品上没有不认识的键。1.20.5 以前的数量在 `Count`、附魔这些在 `tag`，照新格式读会剩一件白板。
/// The item has no unknown key. Before 1.20.5 the amount was in `Count` and enchantments and the like
/// in `tag`; read as the current format that leaves one plain item.
fn whole_item(tag: &Tag) -> bool {
    matches!(tag, Tag::Compound(keys) if keys
        .iter()
        .all(|(key, _)| matches!(key.as_str(), "Slot" | "id" | "count" | "components")))
}

fn whole_items(list: Option<&Tag>) -> bool {
    matches!(list, Some(Tag::List(items)) if items.iter().all(whole_item))
}

fn whole_effect(mut tag: &Tag) -> bool {
    loop {
        if !number_or_absent(tag, "duration") || !number_or_absent(tag, "amplifier") {
            return false;
        }
        match field(tag, "hidden_effect") {
            Some(hidden @ Tag::Compound(_)) => tag = hidden,
            other => return other.is_none(),
        }
    }
}

/// 每一条都是玩家有的属性，修饰符也都认得。旧版本的名字（`generic.max_health`）不认。
/// Every entry is an attribute players have, with readable modifiers. Names from older versions such
/// as `generic.max_health` are not known.
fn whole_attributes(tag: &Tag) -> bool {
    fn text<'a>(tag: &'a Tag, key: &str) -> Option<&'a str> {
        match field(tag, key) {
            Some(Tag::String(text)) => Some(text),
            _ => None,
        }
    }
    let known = Attributes::player();
    let modifier = |tag: &Tag| {
        text(tag, "id").is_some()
            && matches!(
                text(tag, "operation"),
                Some("add_value" | "add_multiplied_base" | "add_multiplied_total")
            )
            && number_or_absent(tag, "amount")
    };
    let entry = |tag: &Tag| {
        text(tag, "id")
            .and_then(attribute::by_name)
            .is_some_and(|id| known.get(id).is_some())
            && number_or_absent(tag, "base")
            && match field(tag, "modifiers") {
                None => true,
                Some(Tag::List(all)) => all.iter().all(modifier),
                _ => false,
            }
    };
    matches!(tag, Tag::List(entries) if entries.iter().all(entry))
}

/// 关掉开着的窗口，光标和合成格里的东西退回背包，放不下的掉在脚边。
/// Close any open window; the cursor and crafting grid go back to the inventory, and what does not
/// fit drops at the player's feet.
fn close_window(r: &mut Region, id: PlayerId) {
    menu::close_menu(r, id);
    crate::lectern::close(r, id);
    let held = |r: &Region| Some(!r.players.get(&id)?.inventory_cursor.carried().is_empty());
    let holding = held(r) == Some(true);
    menu::station::return_player_grid(r, id, menu::GiveBack::Inventory);
    if holding && let Some(player) = r.players.get_mut(&id) {
        // 没开窗口时客户端自己拿着光标，要告诉他手上空了。
        // Without a window the client keeps its own cursor and has to be told it is empty.
        menu::station::set_inventory_carried(player, &mut r.links, ItemStack::empty());
    }
}

fn alive(r: &Region, id: PlayerId) -> Result<&Player, Status> {
    let player = r.players.get(&id).ok_or(Status::NOT_OWNED)?;
    if player.dead || player.health.is_dead_or_dying() {
        return Err(fail!(REFUSED, "the player is dead"));
    }
    Ok(player)
}

/// 每件物品的格子、种类和数量，用来确认一件都没少。
/// Slot, kind and count of every item, to make sure none went missing.
fn contents(data: &PlayerData, parts: u32) -> Vec<(i32, i32, i32)> {
    let worn = &data.equipment;
    let equipment = [
        &worn.head,
        &worn.chest,
        &worn.legs,
        &worn.feet,
        &worn.offhand,
        &worn.body,
        &worn.saddle,
    ];
    let inventory = data.inventory.iter().map(|item| (item.slot, &item.stack));
    let worn = equipment
        .into_iter()
        .zip(100..)
        .map(|(stack, at)| (at, stack));
    let ender = data
        .ender_items
        .iter()
        .map(|item| (200 + item.slot, &item.stack));
    let mut all: Vec<_> = inventory
        .chain(worn)
        .filter(|_| parts & abi::PART_INVENTORY != 0)
        .chain(ender.filter(|_| parts & abi::PART_ENDER_CHEST != 0))
        .filter(|(_, stack)| !stack.is_empty())
        .map(|(slot, stack)| (slot, stack.item, stack.count))
        .collect();
    all.sort_unstable();
    all
}

pub(super) fn capture(r: &mut Region, id: PlayerId, parts: u32) -> Result<Tag, Status> {
    alive(r, id)?;
    if parts & abi::PART_INVENTORY != 0 {
        close_window(r, id);
    }
    parts_of(
        &crate::player_save::snapshot_without_recipes(alive(r, id)?),
        parts,
    )
}

/// 存档里的这几部分。 / These parts of a save.
pub(in crate::plugin) fn parts_of(source: &PlayerData, parts: u32) -> Result<Tag, Status> {
    let Tag::Compound(mut entries) = source.encode() else {
        return Err(Status::REFUSED);
    };
    // 空的效果表官方不写；这里要写，还的时候才知道是「没有」而不是「没存」。
    // Vanilla omits an empty effect list. It is written here so that restoring can tell none from
    // not captured.
    if source.active_effects.is_none() {
        entries.push(("active_effects".to_owned(), Tag::List(Vec::new())));
    }
    entries.retain(|(key, _)| {
        key == "DataVersion"
            || PARTS
                .iter()
                .any(|(part, keys)| parts & part != 0 && keys.contains(&key.as_str()))
    });
    let tag = Tag::Compound(entries);
    // 编不出来的物品存盘时会跳过；这里少一件都不行。
    // Saving skips an item that cannot be encoded; here losing even one is not acceptable.
    if parts & ITEM_PARTS != 0 {
        let back = PlayerData::decode(&tag).map_err(|_| Status::REFUSED)?;
        if !back.problems.is_empty() || contents(&back, parts) != contents(source, parts) {
            return Err(fail!(REFUSED, "an item cannot be written to a save"));
        }
    }
    Ok(tag)
}

/// 查过、能整个写回去的一份。 / A checked save that can be written back in full.
pub(super) struct Save {
    data: PlayerData,
    effects: EffectMap,
    attributes: Attributes,
    parts: u32,
}

impl Save {
    /// 动手之前全部查完：缺哪一部分、有读不出来的物品，都是 `INVALID`。
    /// Check everything before touching the player: a missing part or an unreadable item is
    /// `INVALID`.
    pub(super) fn read(tag: &Tag, parts: u32) -> Result<Self, Status> {
        match field(tag, "DataVersion") {
            Some(&Tag::Int(version)) if version > DATA_VERSION => {
                return Err(fail!(
                    TOO_OLD,
                    "the data is of version {version}, newer than {DATA_VERSION}"
                ));
            }
            Some(Tag::Int(_)) => {}
            _ => return Err(fail!(INVALID, "the data has no DataVersion")),
        }
        // 整份玩家存档带着 UUID，里面没有效果就是真的没有。
        // A whole player file carries the UUID; without effects there, there are none.
        let whole = field(tag, "UUID").is_some();
        for (part, keys) in PARTS {
            let missing = field(tag, keys[0]).is_none();
            if parts & part != 0 && missing && !(whole && part == abi::PART_EFFECTS) {
                return Err(fail!(INVALID, "{} was never captured", keys[0]));
            }
        }
        let data = PlayerData::decode(tag)
            .map_err(|e| fail!(INVALID, "the player data cannot be read: {e}"))?;
        let listed = |key| match field(tag, key) {
            Some(Tag::List(list)) => list.len(),
            _ => usize::MAX,
        };
        let has = |part| parts & part != 0;
        let distinct = |items: &[SlottedItem]| {
            let mut slots: Vec<_> = items.iter().map(|item| item.slot).collect();
            slots.sort_unstable();
            slots.dedup();
            slots.len()
        };
        let numbers = PARTS
            .iter()
            .filter(|(part, _)| {
                let plain = abi::PART_EXPERIENCE | abi::PART_HEALTH | abi::PART_GAME_MODE;
                parts & part & plain != 0
            })
            .flat_map(|(_, keys)| *keys)
            .all(|key| number_or_absent(tag, key));
        let items_readable = parts & ITEM_PARTS == 0 || data.problems.is_empty();
        let inventory = !has(abi::PART_INVENTORY)
            || distinct(&data.inventory) == listed("Inventory")
                && whole_items(field(tag, "Inventory"))
                && number_or_absent(tag, "SelectedItemSlot")
                && data.equipment.preserved.is_empty()
                && match field(tag, "equipment") {
                    Some(Tag::Compound(worn)) => worn.iter().all(|(_, item)| whole_item(item)),
                    other => other.is_none(),
                };
        let ender = !has(abi::PART_ENDER_CHEST)
            || distinct(&data.ender_items) == listed("EnderItems")
                && whole_items(field(tag, "EnderItems"));
        let experience = !has(abi::PART_EXPERIENCE)
            || data.xp_level >= 0 && data.xp_total >= 0 && (0.0..=1.0).contains(&data.xp_p);
        let health = !has(abi::PART_HEALTH)
            || data.health > 0.0
                && data.health.is_finite()
                && data.absorption.is_finite()
                && (0..=20).contains(&data.food_level)
                && data.food_saturation.is_finite()
                && data.food_exhaustion.is_finite();
        let mode = !has(abi::PART_GAME_MODE)
            || matches!(
                field(tag, "playerGameType"),
                Some(Tag::Byte(0..=3) | Tag::Short(0..=3) | Tag::Int(0..=3))
            );
        let location = !has(abi::PART_LOCATION)
            || !(data.unread.position || data.unread.rotation || data.unread.dimension)
                && data.rotation.iter().all(|angle| angle.is_finite())
                && DimId::from_key(&data.dimension).is_some();
        let modifiers =
            !has(abi::PART_ATTRIBUTES) || data.attributes.as_ref().is_some_and(whole_attributes);
        let effects = !has(abi::PART_EFFECTS)
            || match &data.active_effects {
                Some(Tag::List(list)) => list.iter().all(whole_effect),
                other => other.is_none(),
            };
        let checks = [
            (items_readable, "an item"),
            (inventory, "the inventory or equipment"),
            (ender, "the ender chest"),
            (modifiers, "an attribute"),
            (effects, "an effect"),
            (numbers, "a number"),
            (experience, "the experience"),
            (health, "the health or food"),
            (mode, "the game mode"),
            (location, "the location"),
        ];
        if let Some((_, what)) = checks.iter().find(|(whole, _)| !whole) {
            return Err(fail!(INVALID, "{what} could only be restored in part"));
        }
        let mut attributes = Attributes::player();
        if let Some(tag) = &data.attributes {
            nbt::read_attributes_tag(&mut attributes, tag);
        }
        let effects = data
            .active_effects
            .as_ref()
            .map(nbt::read_effects_tag)
            .unwrap_or_default();
        if has(abi::PART_EFFECTS)
            && let Some(Tag::List(list)) = &data.active_effects
            && list.len() != effects.entries().len()
        {
            return Err(fail!(INVALID, "an effect could only be restored in part"));
        }
        Ok(Self {
            data,
            effects,
            attributes,
            parts,
        })
    }

    fn has(&self, part: u32) -> bool {
        self.parts & part != 0
    }

    pub(super) fn game_mode(&self) -> Option<u8> {
        self.has(abi::PART_GAME_MODE)
            .then_some(self.data.game_type as u8)
    }

    /// 位置、偏航、俯仰。 / Location, yaw and pitch.
    pub(super) fn landing(&self) -> Option<(abi::Location, f32, f32)> {
        let dimension = DimId::from_key(&self.data.dimension)?;
        let [x, y, z] = self.data.position;
        let [yaw, pitch] = self.data.rotation;
        let at = abi::Location {
            dimension: dimension.index() as u64,
            x,
            y,
            z,
        };
        self.has(abi::PART_LOCATION).then_some((at, yaw, pitch))
    }

    /// 全部写进一份存档。 / Write all of it into a save.
    pub(super) fn apply_to_file(self, file: &mut PlayerData) -> Result<(), Status> {
        let (Tag::Compound(mut whole), Tag::Compound(new)) = (file.encode(), self.data.encode())
        else {
            return Err(Status::REFUSED);
        };
        let restored = |key: &str| {
            let mut parts = PARTS.iter().filter(|(part, _)| self.has(*part));
            parts.any(|(_, keys)| keys.contains(&key))
        };
        whole.retain(|(key, _)| !restored(key));
        whole.extend(new.into_iter().filter(|(key, _)| restored(key)));
        let mut data = PlayerData::decode(&Tag::Compound(whole))
            .map_err(|e| fail!(REFUSED, "the player data cannot be written: {e}"))?;
        data.unread = file.unread;
        if self.has(abi::PART_GAME_MODE) {
            data.unread.game_type = false;
        }
        if self.has(abi::PART_LOCATION)
            && let Some(dim) = DimId::from_key(&self.data.dimension)
        {
            let (at, angles) = (self.data.position, self.data.rotation);
            player_files::move_to(&mut data, dim, at, angles);
        }
        *file = data;
        Ok(())
    }

    /// 写回位置和模式以外的部分。只有人死了才拒绝，那时一样都没写。
    /// Write everything but the location and game mode. Refused only for the dead, with nothing
    /// written.
    pub(super) fn apply(mut self, r: &mut Region, id: PlayerId) -> Result<(), Status> {
        alive(r, id)?;
        if self.has(abi::PART_INVENTORY) {
            crate::player_consume::stop_using_item(r, id);
        }
        if self.has(abi::PART_INVENTORY) {
            // 反正都要换掉：先清空，光标和工作台里的东西落进空背包、跟着一起被换掉。背包满着去关
            // 窗，它们会掉到地上多出一份。
            // All of it is being replaced: empty it first, so that what the cursor and station hold
            // lands in it and is replaced too. With a full one it would drop as an extra copy.
            if let Some(player) = r.players.get_mut(&id) {
                for slot in player.inventory.slots.iter_mut().skip(5) {
                    *slot = ItemStack::empty();
                }
            }
        }
        if self.parts & ITEM_PARTS != 0 {
            close_window(r, id);
        }
        let mut old_effects = Vec::new();
        let player = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        if self.has(abi::PART_INVENTORY) {
            fill_inventory(&mut player.inventory, &self.data);
        }
        if self.has(abi::PART_ENDER_CHEST) {
            for slot in player.ender_chest.slots.iter_mut() {
                *slot = ItemStack::empty();
            }
            for item in &self.data.ender_items {
                if let Ok(slot) = usize::try_from(item.slot)
                    && let Some(slot) = player.ender_chest.slots.get_mut(slot)
                {
                    slot.clone_from(&item.stack);
                }
            }
        }
        if self.has(abi::PART_ATTRIBUTES) {
            // 各插件自己加的修饰符不归存档管，留着。
            // Modifiers other plugins added are not part of the save and stay.
            for old in &player.attributes.entries {
                for modifier in &old.modifiers {
                    if !modifier.permanent
                        && combat::is_plugin_id(&modifier.id)
                        && let Some(instance) = self.attributes.instance(old.id)
                    {
                        instance.modifiers.push(modifier.clone());
                    }
                }
            }
            // 代数接着旧的往上，客户端那边才会当成变了。
            // Continue the generations so that the client is told about every change.
            for new in &mut self.attributes.entries {
                let old = player
                    .attributes
                    .entries
                    .iter()
                    .find(|old| old.id == new.id);
                new.sync_version = old.map_or(0, |old| old.sync_version) + 1;
            }
            player.attributes = self.attributes;
        }
        if self.parts & abi::PART_EFFECTS != 0 {
            old_effects = player.effects.entries();
            old_effects.retain(|old| !self.effects.has(old.effect));
            player.effects = self.effects;
            player.sync.metadata_dirty = true;
        }
        crate::player_effects::refresh_limits(r, id);
        let player = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let data = &self.data;
        if self.parts & abi::PART_HEALTH != 0 {
            let health = &mut player.health;
            health.food.food_level = data.food_level;
            health.food.saturation = data.food_saturation;
            health.food.exhaustion = data.food_exhaustion;
            health.food.tick_timer = data.food_tick_timer;
            let max = crate::player_effects::max_health(player);
            player.health.health = data.health.min(max);
            // 和 `setAbsorptionAmount` 一样夹住：效果没跟着还回来就没有黄心。
            // Clamped as `setAbsorptionAmount`: without the effect there are no golden hearts.
            let max = crate::player_effects::max_absorption(player);
            player.health.absorption = data.absorption.clamp(0.0, max.max(0.0));
        }
        if self.parts & abi::PART_EXPERIENCE != 0 {
            player.experience = crate::experience::Experience {
                level: data.xp_level,
                total: data.xp_total,
                progress: data.xp_p,
            };
            if data.xp_seed != 0 {
                player.enchantment_seed = data.xp_seed;
            }
            player.last_sent_exp = -1;
        }
        if self.parts & abi::PART_INVENTORY != 0 {
            crate::player_respawn::send_all_player_info(r, id);
        }
        if self.parts & abi::PART_EFFECTS != 0 {
            for old in old_effects {
                r.links.send(
                    id,
                    &RemoveMobEffect {
                        entity_id: id.0,
                        effect: old.effect,
                    },
                );
            }
            crate::player_effects::send_active(r, id);
            crate::player_effects::record_effects_changed(r, id);
        }
        Ok(())
    }
}

pub(in crate::plugin) fn fill_inventory(inventory: &mut Inventory, data: &PlayerData) {
    for slot in inventory.slots.iter_mut() {
        *slot = ItemStack::empty();
    }
    let worn = &data.equipment;
    let items = data
        .inventory
        .iter()
        .filter_map(|item| Some((crate::player_save::disk_to_menu(item.slot)?, &item.stack)));
    let equipment = [
        (5, &worn.head),
        (6, &worn.chest),
        (7, &worn.legs),
        (8, &worn.feet),
        (45, &worn.offhand),
    ];
    for (menu, stack) in items.chain(equipment) {
        if let Some(slot) = inventory.slots.get_mut(menu) {
            slot.clone_from(stack);
        }
    }
    inventory.body.clone_from(&worn.body);
    inventory.saddle.clone_from(&worn.saddle);
    inventory.selected = data.selected_item_slot.clamp(0, 8) as u8;
}
