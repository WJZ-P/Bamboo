//! 战利品表产出的一件物品，对应官方的 `ItemStack`。
//!
//! 官方的物品组件是编解码器，另一组还在做。这里只记下「要往哪个组件写什么」，
//! 组件值原样保存成 JSON，等组件编解码器做好后再转成真正的字节。
//! 判断附魔等级时只读 `minecraft:enchantments` 这一个组件的结构，不涉及编码。
//!
//! 游戏里的真实物品堆（工具、装备、槽位）换成这里的物品堆时，组件不编码，原样带着
//! 网络字节走，见 [`OpaqueComponents`]。

use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{
    ComponentPatch, ComponentValue, PatchEntry,
    archive::{components, read},
    cursor::{Cursor, Registry as WireRegistry},
    defaults,
    stack::ItemStackTemplate,
};
use mc_bamboo_protocol::item::ItemStack;
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use mc_bamboo_data::{Item, items};
use serde_json::{Map, Value};

use crate::names;

/// 组件补丁：组件名 → 官方 codec 的 JSON 表示。只保存被函数显式改过的组件。
pub type Components = BTreeMap<String, Value>;

/// 战利品函数会读写的那几个组件名，集中放在这里避免拼错。
pub(crate) const CUSTOM_DATA: &str = "minecraft:custom_data";
pub const ENCHANTMENTS: &str = "minecraft:enchantments";
pub const STORED_ENCHANTMENTS: &str = "minecraft:stored_enchantments";
pub const DAMAGE: &str = "minecraft:damage";
pub const BLOCK_STATE: &str = "minecraft:block_state";
pub const POTION_CONTENTS: &str = "minecraft:potion_contents";
pub const SUSPICIOUS_STEW_EFFECTS: &str = "minecraft:suspicious_stew_effects";
pub const ADDITIONAL_TRADE_COST: &str = "minecraft:additional_trade_cost";
pub const OMINOUS_BOTTLE_AMPLIFIER: &str = "minecraft:ominous_bottle_amplifier";
pub const INSTRUMENT: &str = "minecraft:instrument";
pub const CUSTOM_NAME: &str = "minecraft:custom_name";
pub const ITEM_NAME: &str = "minecraft:item_name";
pub const MAP_ID: &str = "minecraft:map_id";
pub const MAP_DECORATIONS: &str = "minecraft:map_decorations";

/// 附魔等级查询。真实现读物品组件，测试里可以用固定表，不必碰组件编码。
pub trait EnchantmentLevels {
    /// 这件物品上某个附魔的等级，没有就是 0。参数是附魔注册表 ID。
    fn enchantment_level(&self, enchantment: i32) -> i32;
}

/// 游戏里真实物品堆的组件补丁，还留在网络字节里没有解码。
///
/// 装备、槽位、工具每次参与谓词判断都要换成 [`LootStack`]。把每个槽位的组件都编码成
/// JSON 要 4825 ns/41 格背包，只解类型化补丁要 1530 ns，原样抄一份字节只要 784 ns，
/// 所以这里抄字节，等谓词真的问起某个组件时才解那一个。
///
/// The component patch of a real game item stack, still in its opaque network bytes.
/// Equipment, slots and tools become a [`LootStack`] on every predicate check: encoding
/// every slot's components to JSON costs 4825 ns per 41-slot inventory and decoding the
/// typed patch 1530 ns, while copying the bytes costs 784 ns, so the bytes are copied and
/// a single component is decoded when a predicate actually asks for it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OpaqueComponents {
    // 写过自定义数据时保留带类型的原文，后续函数不必从 JSON 猜数值和数组类型。
    // Keep the typed form across edits so later functions need not infer numbers or arrays from JSON.
    custom_snbt: Option<Box<str>>,
    added: Vec<(i32, Vec<u8>)>,
    removed: Vec<i32>,
}

impl OpaqueComponents {
    /// 一个组件：补丁里设过的解出来，移除过的是 `Some(None)`，没碰过的是 `None`。
    /// 解不开的组件当成没设过，和 `ItemStack::patch` 解不开时退回空补丁一致。
    ///
    /// One component: a value that was set, `Some(None)` for a removal and `None` when
    /// the patch does not mention it. A value that will not decode counts as unset, like
    /// `ItemStack::patch` falling back to an empty patch.
    fn get(&self, kind: i32) -> Option<Option<ComponentValue>> {
        if let Some((_, bytes)) = self.added.iter().find(|(id, _)| *id == kind) {
            let mut cursor = Cursor::new(bytes);
            return Some(ComponentValue::read(&mut cursor, kind).ok());
        }
        self.removed.contains(&kind).then_some(None)
    }

    /// 整张组件表的 JSON 形式，和战利品表里的补丁同一种表示。只有真要整张表的地方
    /// （`copy_components` 的工具、序列化、装回物品堆）才付这份编码的代价。
    ///
    /// The whole patch in the JSON form loot tables use. Only the places that really need
    /// the whole map (the `copy_components` tool source, serialisation, turning a loot
    /// stack back into an item) pay for the encoding.
    fn to_json(&self) -> Components {
        let mut out = Components::new();
        for (kind, bytes) in &self.added {
            let Ok(name) = read::id_name(WireRegistry::DATA_COMPONENT_TYPE, *kind) else {
                continue;
            };
            let mut cursor = Cursor::new(bytes);
            let Ok(value) = ComponentValue::read(&mut cursor, *kind) else {
                continue;
            };
            if let ComponentValue::CustomData(entries) = value {
                out.insert(
                    name.into_owned(),
                    Value::String(Tag::Compound(entries).to_snbt()),
                );
            } else if let Ok(encoded) = components::encode_value(&value, 0) {
                out.insert(name.into_owned(), dyn_to_json(&encoded));
            }
        }
        for kind in &self.removed {
            if let Ok(name) = read::id_name(WireRegistry::DATA_COMPONENT_TYPE, *kind) {
                out.insert(format!("!{name}"), Value::Null);
            }
        }
        out
    }
}

/// 一件战利品。`item` 是物品注册表 ID，`count` 和官方一样允许超出最大堆叠数，
/// 由 `LootTable` 最后的拆分器决定怎么拆。
#[derive(Debug, Clone, PartialEq)]
pub struct LootStack {
    pub item: i32,
    pub count: i32,
    pub components: Components,
    /// 游戏物品堆带过来、还没解码的组件。[`components`](Self::components) 里战利品函数
    /// 写过的项盖在它上面，它再盖在物品的默认组件上。
    opaque: Option<Arc<OpaqueComponents>>,
}

pub use mc_bamboo_protocol::components::archive::dynamic::dyn_to_json;

impl LootStack {
    pub fn new(item: i32, count: i32) -> Self {
        Self {
            item,
            count,
            components: Components::new(),
            opaque: None,
        }
    }

    /// 从已组装的物品保留数量和完整组件补丁。
    /// Preserve the count and component patch of an assembled item.
    pub fn from_item_stack(stack: &ItemStack) -> crate::Result<Self> {
        Self::from_patch(stack.item, stack.count, &stack.patch())
    }

    /// 游戏里的物品堆变成战利品视角：组件一个都不解码，原样带着走。
    ///
    /// A game item stack as a loot view: the components are carried over without
    /// decoding any of them.
    pub fn from_game_stack(stack: &ItemStack) -> Self {
        let mut out = Self::new(stack.item, stack.count);
        if !stack.added.is_empty() || !stack.removed.is_empty() {
            out.opaque = Some(Arc::new(OpaqueComponents {
                added: stack.added.clone(),
                removed: stack.removed.clone(),
                custom_snbt: None,
            }));
        }
        out
    }

    /// `ItemStackTemplate.create()`：模板的物品、数量和组件补丁。
    ///
    /// `ItemStackTemplate.create()`: the template's item, count and component patch.
    pub fn from_template(template: &ItemStackTemplate) -> crate::Result<Self> {
        Self::from_patch(template.item, template.count, &template.components)
    }

    fn from_patch(item: i32, count: i32, patch: &ComponentPatch) -> crate::Result<Self> {
        let mut out = Self::new(item, count);
        for (kind, entry) in patch.entries() {
            let name = read::id_name(WireRegistry::DATA_COMPONENT_TYPE, *kind)
                .map_err(|error| crate::LootError::Invalid(error.to_string()))?;
            match entry {
                PatchEntry::Set(ComponentValue::CustomData(entries)) => {
                    out.set_custom_data(&Tag::Compound(entries.clone()));
                }
                PatchEntry::Set(value) => {
                    let encoded = components::encode_value(value, 0)
                        .map_err(|error| crate::LootError::Invalid(error.to_string()))?;
                    out.set_component(&name, dyn_to_json(&encoded));
                }
                PatchEntry::Removed => out.set_component(&format!("!{name}"), Value::Null),
            }
        }
        Ok(out)
    }

    pub fn empty() -> Self {
        Self::new(items::AIR, 0)
    }

    pub fn is_empty(&self) -> bool {
        self.count <= 0 || self.item == items::AIR
    }

    pub fn item(&self) -> &'static Item {
        &items::ITEMS[self.item as usize]
    }

    pub fn name(&self) -> &'static str {
        self.item().name
    }

    /// `ItemStack.getMaxStackSize`。
    pub fn max_stack_size(&self) -> i32 {
        self.item().max_stack_size
    }

    /// `ItemStack.copyWithCount`：数量不大于 0 时得到空栈。
    pub fn copy_with_count(&self, count: i32) -> Self {
        if count <= 0 {
            Self::empty()
        } else {
            let mut copy = self.clone();
            copy.count = count;
            copy
        }
    }

    /// `ItemStack.copy`。
    pub fn copy(&self) -> Self {
        self.clone()
    }

    /// 按最大堆叠数拆成若干份，对应 `createStackSplitter` 的循环。
    pub fn split_by_max_stack(&self) -> Vec<Self> {
        let max = self.max_stack_size();
        if self.count < max {
            return vec![self.copy()];
        }
        let mut parts = Vec::new();
        let mut left = self.count;
        while left > 0 {
            let part = self.copy_with_count(max.min(left));
            left -= part.count;
            parts.push(part);
        }
        parts
    }

    pub fn component(&self, name: &str) -> Option<&Value> {
        self.components.get(name)
    }

    /// 游戏物品堆带来的那一个组件，只解这一个。见 [`OpaqueComponents::get`]。
    ///
    /// The one component the game stack carried over, decoding only that one.
    fn opaque_component(&self, kind: i32) -> Option<Option<ComponentValue>> {
        self.opaque.as_ref()?.get(kind)
    }

    /// 官方 `DataComponentGetter.get`：战利品函数写过的 JSON 补丁优先，其次是游戏物品堆
    /// 带来的组件，最后是物品的默认组件。`!名字` 和 `null` 是移除。
    ///
    /// The official `DataComponentGetter.get`: the JSON patch loot functions wrote first,
    /// then what the game stack carried over, then the item's prototype. `!name` and
    /// `null` remove.
    pub(crate) fn resolve_component(&self, kind: i32) -> Option<Cow<'_, ComponentValue>> {
        let name = crate::item_parts::component_name(kind)?;
        if self.components.contains_key(&format!("!{name}")) {
            return None;
        }
        if let Some(value) = self.typed_custom_data(&name) {
            return crate::item_parts::decode(kind, &value).map(Cow::Owned);
        }
        match self.components.get(&*name) {
            Some(Value::Null) => None,
            Some(value) => crate::item_parts::decode(kind, value).map(Cow::Owned),
            None => match self.opaque_component(kind) {
                Some(value) => value.map(Cow::Owned),
                None => defaults::default_in_world(self.item, kind),
            },
        }
    }

    /// 读改写用物品的有效值，输出仍只保存补丁。
    ///
    /// Read the effective value for updates, keeping the output a patch.
    pub(crate) fn effective(&self, name: &str) -> Option<Cow<'_, Value>> {
        if let Some(value) = self.typed_custom_data(name) {
            return Some(Cow::Owned(value));
        }
        if let Some(value) = self.component(name) {
            return (!value.is_null()).then_some(Cow::Borrowed(value));
        }
        let value = self.resolve_component(crate::item_parts::component_kind(name)?)?;
        if let ComponentValue::CustomData(entries) = value.as_ref() {
            return Some(Cow::Owned(Value::String(
                Tag::Compound(entries.clone()).to_snbt(),
            )));
        }
        let encoded = components::encode_value(&value, 0).ok()?;
        Some(Cow::Owned(dyn_to_json(&encoded)))
    }

    pub(crate) fn effective_components(&self) -> Components {
        let mut entries = self.all_components().into_owned();
        for &(kind, _) in defaults::of_item(self.item).entries() {
            if let Some(name) = crate::item_parts::component_name(kind)
                && !entries.contains_key(name.as_ref())
                && let Some(value) = self.effective(&name)
            {
                entries.insert(name.into_owned(), value.into_owned());
            }
        }
        entries.retain(|name, value| !name.starts_with('!') && !value.is_null());
        entries
    }

    /// 全部组件的 JSON 形式：战利品函数写过的，盖在游戏物品堆带来的那些上面。
    /// 没有游戏物品堆时就是函数写过的那张表，不花代价。
    ///
    /// Every component in its JSON form: what loot functions wrote on top of what the
    /// game stack carried over. Without a game stack this is the written map itself and
    /// costs nothing.
    pub fn all_components(&self) -> Cow<'_, Components> {
        match &self.opaque {
            None => Cow::Borrowed(&self.components),
            Some(opaque) => {
                let mut out = opaque.to_json();
                for (name, value) in &self.components {
                    if !name.starts_with('!') {
                        out.remove(&format!("!{name}"));
                    } else {
                        out.remove(&name[1..]);
                    }
                    out.insert(
                        name.clone(),
                        self.typed_custom_data(name)
                            .unwrap_or_else(|| value.clone()),
                    );
                }
                Cow::Owned(out)
            }
        }
    }

    fn typed_custom_data(&self, name: &str) -> Option<Value> {
        if name != CUSTOM_DATA {
            return None;
        }
        let text = self.opaque.as_ref()?.custom_snbt.as_deref()?;
        Some(Value::String(text.to_owned()))
    }

    fn forget_custom_data(&mut self, name: &str) {
        if matches!(name, CUSTOM_DATA | "!minecraft:custom_data")
            && let Some(opaque) = &mut self.opaque
            && opaque.custom_snbt.is_some()
        {
            Arc::make_mut(opaque).custom_snbt = None;
            if opaque.added.is_empty() && opaque.removed.is_empty() {
                self.opaque = None;
            }
        }
    }

    pub(crate) fn set_custom_data(&mut self, tag: &Tag) {
        let json = crate::tag_to_json(tag);
        self.set_component(CUSTOM_DATA, json);
        let opaque = self.opaque.get_or_insert_with(Arc::default);
        Arc::make_mut(opaque).custom_snbt = Some(tag.to_snbt().into_boxed_str());
    }

    pub fn set_component(&mut self, name: &str, value: Value) {
        self.forget_custom_data(name);
        if name == CUSTOM_DATA
            && let Some(text) = value.as_str()
            && let Ok(tag @ Tag::Compound(_)) = mc_bamboo_nbt::parse_snbt(text)
        {
            self.set_custom_data(&tag);
            return;
        }
        if self
            .components
            .first_key_value()
            .is_some_and(|(key, _)| key.starts_with('!'))
        {
            self.components.remove(&format!("!{name}"));
        }
        self.components.insert(name.to_owned(), value);
    }

    pub(crate) fn set_contents(&mut self, name: &str, value: Value) {
        // 清空时若得到的就是物品原型，原来的覆盖和移除项都要消失。
        // Empty contents equal to the prototype cancel both overrides and removals.
        if value.as_array().is_some_and(Vec::is_empty)
            && let Some(kind) = crate::item_parts::component_kind(name)
            && let Some(default) = defaults::default_in_world(self.item, kind)
            && crate::item_parts::decode(kind, &value).as_ref() == Some(default.as_ref())
        {
            self.components.remove(name);
            self.components.remove(&format!("!{name}"));
            if let Some(opaque) = self.opaque.as_mut() {
                let opaque = Arc::make_mut(opaque);
                opaque.added.retain(|(id, _)| *id != kind);
                opaque.removed.retain(|id| *id != kind);
            }
        } else {
            self.set_component(name, value);
        }
    }

    pub(crate) fn clear_component(&mut self, name: &str) {
        self.forget_custom_data(name);
        self.components.remove(name);
        if let Some(kind) = crate::item_parts::component_kind(name)
            && (defaults::default_in_world(self.item, kind).is_some()
                || self.opaque_component(kind).is_some())
        {
            self.components.insert(format!("!{name}"), Value::Null);
        }
    }

    pub fn remove_component(&mut self, name: &str) {
        self.forget_custom_data(name);
        self.components.remove(name);
    }

    /// `ItemStack.setCount`：官方原样赋值，数量可以是 0 或负数，`isEmpty` 再判断。
    pub fn set_count(&mut self, count: i32) {
        self.count = count;
    }

    /// `ItemStack.grow`。
    pub fn grow(&mut self, amount: i32) {
        self.count = self.count.wrapping_add(amount);
    }

    /// `ItemStack.limitSize`：空栈不动，超过上限才截断。
    pub fn limit_size(&mut self, max: i32) {
        if !self.is_empty() && self.count > max {
            self.count = max;
        }
    }

    /// `ItemStack.split`：先截出 `amount` 份，再把这边的数量减掉。
    pub fn split(&mut self, amount: i32) -> Self {
        let real_amount = amount.min(self.count);
        let result = self.copy_with_count(real_amount);
        self.grow(-real_amount);
        result
    }

    /// `ItemStack.transmuteCopy`：空栈还是空栈，否则保留数量和组件换物品。
    pub fn transmute_copy(&self, item: i32) -> Self {
        if self.is_empty() {
            return Self::empty();
        }
        let mut copy = self.clone();
        copy.item = item;
        copy
    }

    /// 附魔书的附魔写在 `stored_enchantments`，其他物品写在 `enchantments`。
    pub fn enchantment_component(&self) -> &'static str {
        if self.item == items::ENCHANTED_BOOK {
            STORED_ENCHANTMENTS
        } else {
            ENCHANTMENTS
        }
    }

    /// 组件里的附魔等级表，组件缺失或格式不对时当成空。游戏物品堆带来的附魔在这里
    /// 才解，所以工具的附魔也算得上。
    ///
    /// The enchantment levels of a component, empty when it is missing or malformed. The
    /// enchantments a game stack carried over are decoded here, so a tool's count too.
    pub fn enchantment_levels(&self, component: &str) -> BTreeMap<String, i32> {
        if let Some(value) = self.components.get(component) {
            return value
                .as_object()
                .map(|map| {
                    map.iter()
                        .filter_map(|(name, level)| {
                            let level = i32::try_from(level.as_i64()?).ok()?;
                            Some((name.clone(), level))
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        let Some(kind) = self
            .opaque
            .as_ref()
            .and_then(|_| crate::item_parts::component_kind(component))
        else {
            return BTreeMap::new();
        };
        match self.resolve_component(kind).as_deref() {
            Some(
                ComponentValue::Enchantments(levels) | ComponentValue::StoredEnchantments(levels),
            ) => levels
                .iter()
                .filter_map(|&(enchantment, level)| {
                    Some((names::enchantment_name(enchantment)?.into_owned(), level))
                })
                .collect(),
            _ => BTreeMap::new(),
        }
    }

    /// 写回附魔等级表，空表等同于默认组件，直接删掉。
    pub fn set_enchantment_levels(&mut self, component: &str, levels: BTreeMap<String, i32>) {
        if levels.is_empty() {
            self.remove_component(component);
            return;
        }
        let map = levels
            .into_iter()
            .map(|(name, level)| (name, Value::from(level)))
            .collect::<Map<_, _>>();
        self.set_component(component, Value::Object(map));
    }

    /// `ItemStack.enchant`：已有等级取较大者，最后截到 255。
    pub fn enchant(&mut self, enchantment: i32, level: i32) {
        let Some(name) = names::enchantment_name(enchantment) else {
            return;
        };
        let component = self.enchantment_component();
        let mut levels = self.enchantment_levels(component);
        let current = levels.get(&*name).copied().unwrap_or(0);
        let level = current.max(level).min(255);
        if level <= 0 {
            levels.remove(&*name);
        } else {
            levels.insert(name.into_owned(), level);
        }
        self.set_enchantment_levels(component, levels);
    }

    /// `ItemStack.isDamageableItem`：战利品里的物品不会带 `unbreakable`，
    /// 所以有 `max_damage` 就按可损坏处理。
    pub fn is_damageable(&self) -> bool {
        self.item().max_damage.is_some()
    }

    /// `ItemStack.getMaxDamage`。
    pub fn max_damage(&self) -> i32 {
        self.item().max_damage.unwrap_or(0)
    }

    /// `ItemStack.getDamageValue`：缺省 0，并截到 [0, max_damage]。
    pub fn damage_value(&self) -> i32 {
        let written = self
            .components
            .get(DAMAGE)
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok());
        let value = match written {
            Some(value) => value,
            // 游戏物品堆带来的磨损：只解这一个组件。
            // The wear a game stack carried over: only that one component is decoded.
            None => match crate::item_parts::component_kind(DAMAGE)
                .filter(|_| self.opaque.is_some())
                .and_then(|kind| self.resolve_component(kind))
                .as_deref()
            {
                Some(ComponentValue::Damage(value)) => *value,
                _ => 0,
            },
        };
        value.clamp(0, self.max_damage())
    }

    /// `ItemStack.setDamageValue`：截到 [0, max_damage]，0 是默认值不写进补丁。
    pub fn set_damage_value(&mut self, value: i32) {
        let value = value.clamp(0, self.max_damage());
        if value == 0 {
            self.remove_component(DAMAGE);
        } else {
            self.set_component(DAMAGE, Value::from(value));
        }
    }

    /// `EnchantmentHelper.getItemEnchantmentLevel`：只读 `minecraft:enchantments`，
    /// 附魔书也一样。名字从注册表 ID 反查。
    pub fn item_enchantment_level(&self, enchantment: i32) -> i32 {
        let Some(name) = names::enchantment_name(enchantment) else {
            return 0;
        };
        self.enchantment_levels(ENCHANTMENTS)
            .get(&*name)
            .copied()
            .unwrap_or(0)
    }
}

impl EnchantmentLevels for LootStack {
    fn enchantment_level(&self, enchantment: i32) -> i32 {
        self.item_enchantment_level(enchantment)
    }
}

/// 没有附魔的固定实现，测试和空手时用。
pub struct NoEnchantments;

impl EnchantmentLevels for NoEnchantments {
    fn enchantment_level(&self, _enchantment: i32) -> i32 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_uses_the_max_stack_size() {
        let stack = LootStack::new(items::STONE, 130);
        let parts = stack.split_by_max_stack();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].count, 64);
        assert_eq!(parts[1].count, 64);
        assert_eq!(parts[2].count, 2);
    }

    #[test]
    fn small_counts_are_not_split() {
        let stack = LootStack::new(items::STONE, 64);
        assert_eq!(stack.split_by_max_stack(), vec![stack]);
    }

    #[test]
    fn enchantment_levels_come_from_the_component() {
        let mut stack = LootStack::new(items::DIAMOND_PICKAXE, 1);
        stack.set_component(
            "minecraft:enchantments",
            serde_json::json!({"minecraft:fortune": 3}),
        );
        let fortune = names::enchantment_id("minecraft:fortune").unwrap();
        assert_eq!(stack.enchantment_level(fortune), 3);
        let looting = names::enchantment_id("minecraft:looting").unwrap();
        assert_eq!(stack.enchantment_level(looting), 0);
    }
}
