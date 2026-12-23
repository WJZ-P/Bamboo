//! 物品：手上的一份、写在代码里的一种，和能放东西的地方。
//! Items: a stack at hand, a kind described in code, and the places that hold them.
use super::{
    error::{Result, ResultExt, blame},
    server::Server,
    text::Text,
};
use crate::{ItemCopy, PersistentKey, PersistentValue, Status, Tag, abi};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, fmt};

/// 一份物品，带全部组件，是只在这次回调里有效的副本：改它不会改到背包，要写回去。
/// 存起来用 [`Self::to_bytes`]。
///
/// A stack with all its components. It is a copy valid for this callback only: changing it leaves
/// the inventory alone until you put it back. Store it through [`Self::to_bytes`].
#[derive(Clone, Copy)]
pub struct Stack<'a> {
    server: Server<'a>,
    item: ItemCopy,
}
impl fmt::Debug for Stack<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, count) = (self.id().unwrap_or_default(), self.count().unwrap_or(0));
        write!(f, "{count} x {name}")
    }
}
impl<'a> Stack<'a> {
    pub(super) fn new(server: Server<'a>, item: ItemCopy) -> Self {
        Self { server, item }
    }
    /// 空格在宿主那边是 `NOT_FOUND`。 / The host says `NOT_FOUND` for an empty slot.
    pub(super) fn found(
        server: Server<'a>,
        item: Result<ItemCopy, Status>,
    ) -> Result<Option<Self>> {
        match item {
            Ok(item) => Ok(Some(Self::new(server, item))),
            Err(Status::NOT_FOUND) => Ok(None),
            Err(status) => Err(status.into()),
        }
    }
    /// 旧接口要的副本。 / The copy the lower-level API takes.
    pub fn raw(self) -> ItemCopy {
        self.item
    }
    /// 注册名，例如 `minecraft:diamond`。 / The registry key, such as `minecraft:diamond`.
    #[track_caller]
    pub fn id(self) -> Result<String> {
        blame!({
            let api = self.server.core.api;
            let id = self.item.info(api)?.id;
            Ok(api.registry_key(abi::REGISTRY_ITEM, id)?)
        })
    }
    /// 是不是这种物品，不看组件；`minecraft:` 可以省略。认自己的物品用 [`ItemDef::is`]。
    /// Whether it is this kind, whatever its components; `minecraft:` may be left out. For your own
    /// items use [`ItemDef::is`].
    #[track_caller]
    pub fn is(self, item: &str) -> Result<bool> {
        blame!({
            let id = self.id()?;
            Ok(id == item || id.strip_prefix("minecraft:") == Some(item))
        })
    }
    /// 几件。 / How many.
    #[track_caller]
    pub fn count(self) -> Result<i32> {
        blame!(Ok(self.item.info(self.server.core.api)?.count))
    }
    /// 换个数量。 / With another count.
    #[track_caller]
    pub fn with_count(self, count: i32) -> Result<Self> {
        blame!({
            self.item.set_count(self.server.core.api, count)?;
            Ok(self)
        })
    }
    /// 起名字，没说要斜体就不是斜体。 / With a name, upright unless you say otherwise.
    #[track_caller]
    pub fn named(self, name: impl Into<Text>) -> Result<Self> {
        blame!({
            let json = name.into().settle().json();
            self.item.set_custom_name(self.server.core.api, &json)?;
            Ok(self)
        })
    }
    /// 写描述，一项一行。 / With a description, one line each.
    #[track_caller]
    pub fn lore<L: Into<Text>>(self, lines: impl IntoIterator<Item = L>) -> Result<Self> {
        blame!({
            let lines: Vec<_> = lines.into_iter().map(|line| line.into().settle()).collect();
            self.item.set_lore(self.server.core.api, &list(&lines))?;
            Ok(self)
        })
    }
    /// 换一个组件，写法和数据包里一样；没写 `minecraft:` 也认。名字和描述用 [`Self::named`]、
    /// [`Self::lore`]。
    ///
    /// With a component as data packs write it; `minecraft:` may be left out. Names and
    /// descriptions go through [`Self::named`] and [`Self::lore`].
    #[track_caller]
    pub fn with(self, component: &str, value: impl Serialize) -> Result<Self> {
        blame!({
            self.put(component, &serde_json::to_value(value)?)?;
            Ok(self)
        })
    }
    fn put(self, component: &str, value: &Value) -> Result {
        let api = self.server.core.api;
        let bad = || format!("组件 / component {component}");
        let short = component.strip_prefix("minecraft:").unwrap_or(component);
        match short {
            "custom_name" => self.item.set_custom_name(api, &value.to_string())?,
            "lore" => self.item.set_lore(api, &value.to_string())?,
            _ => {
                let tag = Tag::from_json(value)
                    .context("里面有 null / it holds a null")
                    .context(bad())?;
                self.item.set_component(api, short, &tag).context(bad())?;
            }
        }
        Ok(())
    }
    /// 去掉一个组件，连缺省的也去掉。 / Without a component, not even its default.
    #[track_caller]
    pub fn without(self, component: &str) -> Result<Self> {
        blame!({
            let short = component.strip_prefix("minecraft:").unwrap_or(component);
            self.item.remove_component(self.server.core.api, short)?;
            Ok(self)
        })
    }
    /// 读一个组件，没有就是空；名字和描述读出来是文本组件。
    /// Reads a component, if any; names and descriptions come out as text components.
    #[track_caller]
    pub fn component(self, component: &str) -> Result<Option<Tag>> {
        blame!({
            let api = self.server.core.api;
            let short = component.strip_prefix("minecraft:").unwrap_or(component);
            let text = |json: String| Tag::from_json(&serde_json::from_str(&json).ok()?);
            // 宿主把这两个按 JSON 给。 / The host hands these two out as JSON.
            let found = match short {
                "custom_name" => self.item.custom_name(api).map(text),
                "lore" => self.item.lore(api).map(text),
                _ => self.item.component(api, short).map(Some),
            };
            match found {
                Ok(tag) => Ok(Some(tag.ok_or(Status::INVALID)?)),
                Err(Status::NOT_FOUND) => Ok(None),
                Err(status) => Err(status.into()),
            }
        })
    }
    /// 加一个附魔，`level` 0 去掉它。 / With an enchantment; level 0 removes it.
    #[track_caller]
    pub fn enchanted(self, enchantment: &str, level: i32) -> Result<Self> {
        blame!({
            let api = self.server.core.api;
            let name = match enchantment.contains(':') {
                true => enchantment.to_owned(),
                false => format!("minecraft:{enchantment}"),
            };
            let mut all = match self.item.enchantments(api) {
                Err(Status::NOT_FOUND) => BTreeMap::new(),
                all => all?,
            };
            match level {
                0 => drop(all.remove(&name)),
                _ => drop(all.insert(name, level)),
            }
            self.item.set_enchantments(api, all)?;
            Ok(self)
        })
    }
    /// 读一项跟着物品走的数据，没有就是空。 / Reads data carried by the item, if any.
    #[track_caller]
    pub fn read<T: PersistentValue>(self, key: &PersistentKey<'_, T>) -> Result<Option<T>> {
        blame!(Ok(key.get(self.server.core.api, self.item.target())?))
    }
    /// 写一项跟着物品走的数据。 / With data carried by the item.
    #[track_caller]
    pub fn write<T: PersistentValue>(self, key: &PersistentKey<'_, T>, value: &T) -> Result<Self> {
        blame!({
            key.set(self.server.core.api, self.item.target(), value)?;
            Ok(self)
        })
    }
    /// 种类和组件都一样，不管数量。 / The same kind and components, whatever the count.
    #[track_caller]
    pub fn same_as(self, other: Stack<'_>) -> Result<bool> {
        blame!({
            let api = self.server.core.api;
            Ok(api.item_matches(self.item, other.item, true)?)
        })
    }
    /// 存档格式的字节，用 [`Server::item_from`] 还原。
    /// Archive bytes, read back by [`Server::item_from`].
    #[track_caller]
    pub fn to_bytes(self) -> Result<Vec<u8>> {
        blame!(Ok(self.item.encode(self.server.core.api)?))
    }
}
impl<'a> Server<'a> {
    /// 还原 [`Stack::to_bytes`] 存下的物品。 / Reads an item stored by [`Stack::to_bytes`].
    #[track_caller]
    pub fn item_from(self, bytes: &[u8]) -> Result<Stack<'a>> {
        blame!(Ok(Stack::new(self, self.core.api.decode_item(bytes)?)))
    }
    /// 照着样子造一件。 / Makes an item from its description.
    #[track_caller]
    pub fn make(self, icon: &Icon) -> Result<Stack<'a>> {
        blame!(icon.build(self))
    }
}

/// 能放东西的地方：玩家背包、箱子这类容器。 / A place for items: an inventory or a container.
#[derive(Clone, Copy)]
pub struct Holder<'a> {
    server: Server<'a>,
    target: abi::DataTarget,
}
impl<'a> Holder<'a> {
    pub(super) fn new(server: Server<'a>, target: abi::DataTarget) -> Self {
        Self { server, target }
    }
    /// 放进去，返回放不下的件数。 / Puts it in, returning how many did not fit.
    #[track_caller]
    pub fn give(self, item: Stack<'_>) -> Result<i32> {
        blame!({
            let count = item.count()?;
            let api = self.server.core.api;
            Ok(api.give_item(self.target, item.item, count, 0)?)
        })
    }
    /// 全放得下才放，放不下一件都不动，返回 `false`。
    /// Puts all of it in, or nothing and returns `false` when it does not fit.
    #[track_caller]
    pub fn give_all(self, item: Stack<'_>) -> Result<bool> {
        blame!({
            let count = item.count()?;
            let api = self.server.core.api;
            let rest = api.give_item(self.target, item.item, count, abi::GIVE_ALL_OR_NOTHING)?;
            Ok(rest == 0)
        })
    }
    /// 正好收走这么多件同样的；不够就一件不拿，返回 `false`。
    /// Takes exactly this many of the same item, or none and returns `false`.
    #[track_caller]
    pub fn take(self, item: Stack<'_>, count: i32) -> Result<bool> {
        blame!({
            let api = self.server.core.api;
            let taken = api.take_items(self.target, item.item, count, abi::TAKE_ALL_OR_NOTHING)?;
            Ok(taken == count)
        })
    }
    /// 有几件同样的。 / How many of the same item it holds.
    #[track_caller]
    pub fn count(self, item: Stack<'_>) -> Result<i32> {
        blame!(Ok(self
            .server
            .core
            .api
            .count_items(self.target, item.item)?
            .0))
    }
    /// 还放得下几件同样的。 / How many more of the same item fit.
    #[track_caller]
    pub fn room(self, item: Stack<'_>) -> Result<i32> {
        blame!(Ok(self
            .server
            .core
            .api
            .count_items(self.target, item.item)?
            .1))
    }
    /// 一格里的东西。 / What a slot holds.
    #[track_caller]
    pub fn slot(self, slot: i32) -> Result<Option<Stack<'a>>> {
        blame!({
            match self.server.core.api.copy_slot(self.target, slot) {
                // 空格读出来是 0 件的空气。 / An empty slot reads as air with no count.
                Ok(item) if item.info(self.server.core.api)?.count <= 0 => Ok(None),
                item => Stack::found(self.server, item),
            }
        })
    }
    /// 换掉一格，`None` 清空。 / Replaces a slot; `None` empties it.
    #[track_caller]
    pub fn set_slot(self, slot: i32, item: Option<Stack<'_>>) -> Result {
        blame!({
            let api = self.server.core.api;
            let item = match item {
                Some(item) => item.item,
                None => api.new_item(0, 0)?,
            };
            Ok(api.write_slot(self.target, slot, item)?)
        })
    }
}

/// 一件东西的样子，写在代码里或菜单里，造多少件都行：
/// `Icon::new("diamond_sword").name("红宝石剑").line("很锋利")`。
///
/// An item's description, kept in code or a menu to make any number from:
/// `Icon::new("diamond_sword").name("Ruby Sword").line("Very sharp")`.
#[derive(Clone, Debug)]
pub struct Icon {
    item: String,
    count: i32,
    name: Option<Text>,
    lore: Vec<Text>,
    parts: Vec<(String, Value)>,
    attributes: Vec<Value>,
}
fn full(name: &str) -> String {
    match name.contains(':') {
        true => name.into(),
        false => format!("minecraft:{name}"),
    }
}
impl Icon {
    /// 物品的注册名，`minecraft:` 可以省略。 / From a registry key; `minecraft:` may be left out.
    pub fn new(item: impl AsRef<str>) -> Self {
        Self {
            item: full(item.as_ref()),
            count: 1,
            name: None,
            lore: Vec::new(),
            parts: Vec::new(),
            attributes: Vec::new(),
        }
    }
    /// 几件。 / How many.
    #[must_use]
    pub fn count(mut self, count: i32) -> Self {
        self.count = count;
        self
    }
    /// 名字，没说要斜体就不是斜体。 / Its name, upright unless you say otherwise.
    #[must_use]
    pub fn name(mut self, name: impl Into<Text>) -> Self {
        self.name = Some(name.into().settle());
        self
    }
    /// 加一行描述。 / Adds a line of description.
    #[must_use]
    pub fn line(mut self, line: impl Into<Text>) -> Self {
        self.lore.push(line.into().settle());
        self
    }
    /// 一个组件，写法和数据包里一样，例如 `.with("max_stack_size", 1)`。
    /// A component as data packs write it, such as `.with("max_stack_size", 1)`.
    ///
    /// # Panics
    /// 值写不成 JSON 时，例如键不是文字的表。
    /// When the value has no JSON form, such as a map without text keys.
    #[must_use]
    pub fn with(mut self, component: &str, value: impl Serialize) -> Self {
        let value = serde_json::to_value(value).expect("组件要能写成 JSON / a JSON component");
        self.parts.push((full(component), value));
        self
    }
    /// 发光，没有附魔也发。 / Glints, even without enchantments.
    #[must_use]
    pub fn glint(self) -> Self {
        self.with("enchantment_glint_override", true)
    }
    /// 加一条属性修饰，例如 `("attack_damage", 6.0, "add_value", "mainhand")`。写了一条就不再有物品
    /// 自带的那些。
    ///
    /// Adds an attribute modifier, such as `("attack_damage", 6.0, "add_value", "mainhand")`. With
    /// one present the item loses its built-in ones.
    #[must_use]
    pub fn attribute(mut self, attribute: &str, amount: f64, operation: &str, slot: &str) -> Self {
        // 同一属性可以有好几条，编号不能一样。 / Several may change one attribute, under distinct ids.
        let id = format!("bamboo:{}", self.attributes.len());
        self.attributes.push(json!({
            "type": full(attribute), "id": id, "amount": amount,
            "operation": operation, "slot": slot,
        }));
        self
    }
    /// 名字和描述以外的，后面的盖住前面的。 / All but name and lore; later ones win.
    fn parts(&self) -> impl Iterator<Item = (&str, Value)> {
        let attributes = (!self.attributes.is_empty()).then(|| {
            let all = self.attributes.clone().into();
            ("minecraft:attribute_modifiers", all)
        });
        let parts = self.parts.iter();
        attributes
            .into_iter()
            .chain(parts.map(|(key, value)| (key.as_str(), value.clone())))
    }
    pub(super) fn build<'a>(&self, server: Server<'a>) -> Result<Stack<'a>> {
        let what = || format!("物品 / item {} x {}", self.item, self.count);
        let stack = server.item(&self.item, self.count).context(what())?;
        let api = server.core.api;
        if let Some(name) = &self.name {
            stack
                .item
                .set_custom_name(api, &name.json())
                .context(what())?;
        }
        if !self.lore.is_empty() {
            stack
                .item
                .set_lore(api, &list(&self.lore))
                .context(what())?;
        }
        for (component, value) in self.parts() {
            stack.put(component, &value).context(what())?;
        }
        Ok(stack)
    }
}
/// 描述的 JSON 数组。 / Lore as a JSON array.
fn list(lines: &[Text]) -> String {
    let lines: Vec<_> = lines.iter().map(Text::json).collect();
    format!("[{}]", lines.join(","))
}

const MARK: PersistentKey<'static, String> = PersistentKey::new("item");
/// 自己的一种物品：一处写清样子，造、认、写配方都靠它。认的是藏在物品里的记号，玩家用铁砧改名骗不过。
/// 用 [`App::item`](super::App::item) 登记。
///
/// An item kind of your own, described once and used to make, recognise and craft it. Recognition
/// goes by a mark inside the item, so renaming on an anvil fools nobody. Declare it with
/// [`App::item`](super::App::item).
#[derive(Clone, Debug)]
pub struct ItemDef {
    /// `插件:名字`。 / `plugin:name`.
    owner: String,
    name: String,
    icon: Icon,
}
impl ItemDef {
    pub(super) fn new(owner: String, name: String, icon: Icon) -> Self {
        Self { owner, name, icon }
    }
    /// 名字。 / Its name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// 造几件。 / Makes this many.
    #[track_caller]
    pub fn make<'a>(&self, server: Server<'a>, count: i32) -> Result<Stack<'a>> {
        blame!({
            let stack = self.icon.build(server)?.with_count(count)?;
            stack.write(&MARK, &self.name)
        })
    }
    /// 是不是这种物品。 / Whether a stack is this kind.
    #[track_caller]
    pub fn is(&self, item: Stack<'_>) -> Result<bool> {
        blame!(Ok(item.read(&MARK)?.as_deref() == Some(&self.name)))
    }
    /// 写出数据包配方的 JSON，合成出来的就是这种物品，带同样的记号。存成
    /// `data/<命名空间>/recipe/<名字>.json` 放进数据包，`/reload` 后生效。
    ///
    /// The data pack recipe that crafts this very item, mark included. Save it as
    /// `data/<namespace>/recipe/<name>.json` in a data pack and `/reload`.
    pub fn recipe(&self, recipe: Recipe, count: i32) -> String {
        let icon = &self.icon;
        let mut parts = Map::new();
        if let Some(name) = &icon.name {
            parts.insert("minecraft:custom_name".into(), name.value());
        }
        if !icon.lore.is_empty() {
            let lore = icon.lore.iter().map(Text::value).collect();
            parts.insert("minecraft:lore".into(), lore);
        }
        parts.extend(icon.parts().map(|(key, value)| (key.to_owned(), value)));
        // 和宿主存持久键的位置一样。 / Where the host keeps persistent keys.
        let data = parts.entry("minecraft:custom_data").or_insert(json!({}));
        data["PublicBukkitValues"][format!("{}:item", self.owner)] = json!(self.name);
        let result = json!({ "id": self.icon.item, "count": count, "components": parts });
        let mut all = recipe.0;
        all.insert("result".into(), result);
        serde_json::to_string_pretty(&all).unwrap_or_default()
    }
}

/// 工作台配方的材料部分。 / The ingredients of a crafting recipe.
#[derive(Clone, Debug)]
pub struct Recipe(Map<String, Value>);
impl Recipe {
    /// 有形状的：几行图案，和每个字母是什么。材料是注册名，`#` 开头是标签。
    /// Shaped: rows of a pattern and what each letter is. Ingredients are registry keys, or tags
    /// with a leading `#`.
    pub fn shaped<'k>(rows: &[&str], keys: impl IntoIterator<Item = (char, &'k str)>) -> Self {
        let keys: Map<_, _> = keys
            .into_iter()
            .map(|(letter, item)| (letter.to_string(), json!(ingredient(item))))
            .collect();
        Self::of(
            "minecraft:crafting_shaped",
            [("pattern", json!(rows)), ("key", keys.into())],
        )
    }
    /// 不分形状的：只要这些材料都在。 / Shapeless: just these ingredients.
    pub fn shapeless<'k>(items: impl IntoIterator<Item = &'k str>) -> Self {
        let items: Vec<_> = items.into_iter().map(ingredient).collect();
        Self::of(
            "minecraft:crafting_shapeless",
            [("ingredients", json!(items))],
        )
    }
    fn of(kind: &str, parts: impl IntoIterator<Item = (&'static str, Value)>) -> Self {
        let mut all = Map::from_iter([("type".to_owned(), json!(kind))]);
        all.extend(
            parts
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value)),
        );
        Self(all)
    }
}
fn ingredient(item: &str) -> String {
    match item.strip_prefix('#') {
        Some(tag) => format!("#{}", full(tag)),
        None => full(item),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipes_carry_the_same_item_and_mark() {
        let icon = Icon::new("diamond_sword")
            .name("红宝石剑")
            .line("很锋利")
            .attribute("attack_damage", 9., "add_value", "mainhand")
            .with("custom_data", json!({ "tier": 3 }));
        let ruby = ItemDef::new("arms".into(), "ruby".into(), icon);
        let recipe = Recipe::shaped(&["r", "r", "s"], [('r', "redstone"), ('s', "#planks")]);
        let made: Value = serde_json::from_str(&ruby.recipe(recipe, 1)).unwrap();
        assert_eq!(made["type"], "minecraft:crafting_shaped");
        assert_eq!(
            made["key"],
            json!({ "r": "minecraft:redstone", "s": "#minecraft:planks" })
        );
        let parts = &made["result"]["components"];
        assert_eq!(
            parts["minecraft:custom_name"],
            json!({ "text": "红宝石剑", "italic": false })
        );
        assert_eq!(
            parts["minecraft:custom_data"],
            json!({ "tier": 3, "PublicBukkitValues": { "arms:item": "ruby" } })
        );
        assert_eq!(
            parts["minecraft:attribute_modifiers"][0]["type"],
            "minecraft:attack_damage"
        );
    }
}
