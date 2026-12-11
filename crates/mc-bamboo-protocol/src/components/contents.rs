//! 物品里的容器组件当槽位用，照官方 `ContainerComponentManipulators` 的三种：
//! `container`（潜影盒一类，下标就是槽位）、`bundle_contents`（收纳袋，带重量）和
//! `charged_projectiles`（弩上的弹药）。命令的 `contents` 槽位来源经这里读写。
//!
//! 读（`ComponentSlotCollection.itemCopies`）只看物品上真有的组件；写先取
//! `getOrDefault(组件, 空)` 的可变副本，改完无论如何都写回（`ItemStack.set`：等于物品默认值时
//! 从补丁里去掉），所以没有这个组件的物品写过以后会带上它。
//!
//! Item container components used as slots, after the three vanilla
//! `ContainerComponentManipulators`: `container` (shulker boxes and the like, index is the
//! slot), `bundle_contents` (bundles, weighted) and `charged_projectiles` (a crossbow's
//! ammunition). The `contents` slot source of commands reads and writes through here.
//!
//! Reading (`ComponentSlotCollection.itemCopies`) only looks at a component the item really
//! has; writing takes a mutable copy of `getOrDefault(component, empty)` and always writes it
//! back (`ItemStack.set`: dropped from the patch when equal to the item default), so an item
//! without the component carries it after a write.

use mc_bamboo_data::registries::data_component_type as kinds;

use super::{
    ComponentPatch, ComponentValue, PatchEntry, bundle::Mutable as BundleMutable, defaults,
    stack::ItemStackTemplate,
};
use crate::item::ItemStack;

/// `container` 最多多少格，官方 `ItemContainerContents.MAX_SIZE`。
const MAX_CONTAINER_SLOTS: usize = 256;
/// `charged_projectiles` 最多多少件，官方 `ChargedProjectiles.Mutable.canInsertNewSlots`。
const MAX_CHARGED_PROJECTILES: usize = 1024;

/// 三种能当槽位用的容器组件。
///
/// The three container components usable as slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentsKind {
    Container,
    BundleContents,
    ChargedProjectiles,
}

impl ContentsKind {
    /// 官方 `ContainerComponentManipulators.CODEC`：组件类型的完整注册名，只认这三种。
    ///
    /// Vanilla `ContainerComponentManipulators.CODEC`: the full registry name of the
    /// component type, only these three.
    pub fn by_registry_name(name: &str) -> Option<Self> {
        match name {
            "minecraft:container" => Some(Self::Container),
            "minecraft:bundle_contents" => Some(Self::BundleContents),
            "minecraft:charged_projectiles" => Some(Self::ChargedProjectiles),
            _ => None,
        }
    }

    fn component(self) -> i32 {
        match self {
            Self::Container => kinds::CONTAINER,
            Self::BundleContents => kinds::BUNDLE_CONTENTS,
            Self::ChargedProjectiles => kinds::CHARGED_PROJECTILES,
        }
    }
}

fn template_stack(template: &ItemStackTemplate) -> ItemStack {
    let (added, removed) = template.components.to_opaque();
    ItemStack {
        item: template.item,
        count: template.count,
        added,
        removed,
        bundle_selected: None,
    }
}

/// 官方 `ItemStackTemplate.fromNonEmptyStack`。
fn template_of(stack: &ItemStack) -> ItemStackTemplate {
    ItemStackTemplate {
        item: stack.item,
        count: stack.count,
        components: ComponentPatch::from_opaque(stack).unwrap_or_default(),
    }
}

/// 官方 `ComponentSlotCollection.itemCopies`：物品上有这个组件时是里面各格的副本（`container`
/// 连空格也算），没有时一件都没有。空物品没有组件。
///
/// Vanilla `ComponentSlotCollection.itemCopies`: copies of the component's slots when the
/// item has it (empty `container` slots included), nothing otherwise. An empty stack has no
/// components.
pub fn item_copies(stack: &ItemStack, kind: ContentsKind) -> Vec<ItemStack> {
    if stack.is_empty() {
        return Vec::new();
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return Vec::new();
    };
    let copies = match defaults::resolve(stack.item, &patch, kind.component()) {
        Some(ComponentValue::Container(slots)) => slots
            .iter()
            .map(|slot| slot.as_ref().map_or_else(ItemStack::empty, template_stack))
            .collect(),
        Some(ComponentValue::BundleContents(items) | ComponentValue::ChargedProjectiles(items)) => {
            items.iter().map(template_stack).collect()
        }
        _ => Vec::new(),
    };
    patch.release();
    copies
}

/// 一件物品的容器组件的可变副本（官方 `ContainerComponent.Mutable`）。
///
/// A mutable copy of one item's container component (vanilla `ContainerComponent.Mutable`).
pub struct Contents {
    kind: ContentsKind,
    /// `container` 和 `charged_projectiles` 的各格；收纳袋用 `bundle`。
    slots: Vec<ItemStack>,
    bundle: Option<BundleMutable>,
}

impl Contents {
    /// 官方 `getOrDefault(组件, 空).asMutable()`。
    ///
    /// Vanilla `getOrDefault(component, empty).asMutable()`.
    pub fn of(stack: &ItemStack, kind: ContentsKind) -> Self {
        if kind == ContentsKind::BundleContents {
            return Self {
                kind,
                slots: Vec::new(),
                bundle: Some(BundleMutable::of_or_empty(stack)),
            };
        }
        Self {
            kind,
            slots: item_copies(stack, kind),
            bundle: None,
        }
    }

    /// 现在有几格（官方 `SimpleMutableContainer.items.size()`）。
    ///
    /// How many slots there are now (vanilla `SimpleMutableContainer.items.size()`).
    pub fn len(&self) -> usize {
        self.items().len()
    }

    /// 一格都没有。 / No slots at all.
    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }

    fn items(&self) -> &[ItemStack] {
        match &self.bundle {
            Some(bundle) => bundle.items(),
            None => &self.slots,
        }
    }

    /// 第 `index` 格现在的物品；越界时是空物品。
    ///
    /// The item in slot `index` now; empty when out of range.
    pub fn get(&self, index: usize) -> ItemStack {
        self.items()
            .get(index)
            .cloned()
            .unwrap_or_else(ItemStack::empty)
    }

    /// 官方 `setItem`：收纳袋放不下（或不能进袋）时不改并返回 `false`。
    ///
    /// Vanilla `setItem`: a bundle that cannot take the stack leaves it and returns `false`.
    pub fn set_item(&mut self, index: usize, stack: ItemStack) -> bool {
        if let Some(bundle) = &mut self.bundle {
            return bundle.set_item(index, stack);
        }
        match self.slots.get_mut(index) {
            Some(slot) => {
                *slot = stack;
                true
            }
            None => false,
        }
    }

    /// 原地改一格，收纳袋不重算重量：官方嵌套时直接改的是这一格的物品对象。
    ///
    /// Replace a slot in place without a bundle weight update: vanilla mutates the nested
    /// item object directly.
    pub fn set_in_place(&mut self, index: usize, stack: ItemStack) {
        if let Some(bundle) = &mut self.bundle {
            bundle.set_in_place(index, stack);
        } else if let Some(slot) = self.slots.get_mut(index) {
            *slot = stack;
        }
    }

    /// 官方 `GrowableMutableContainer.canInsertNewSlots`。
    pub fn can_insert_new_slots(&self) -> bool {
        match (self.kind, &self.bundle) {
            (_, Some(bundle)) => bundle.can_insert_new_slots(),
            (ContentsKind::ChargedProjectiles, None) => self.slots.len() < MAX_CHARGED_PROJECTILES,
            _ => self.slots.len() < MAX_CONTAINER_SLOTS,
        }
    }

    /// 官方 `addSlotWithItem` 是否先要 `findNextNonEmpty`（收纳袋和弹药要，`container` 不要）。
    ///
    /// Whether vanilla `addSlotWithItem` first needs `findNextNonEmpty` (bundles and
    /// ammunition do, `container` does not).
    pub fn adds_only_non_empty(&self) -> bool {
        self.kind != ContentsKind::Container
    }

    /// 收纳袋加上 `peeked` 后的重量算不算得出、超不超（`getWeightWithAddedItems`）；别的组件
    /// 恒为真。
    ///
    /// Whether a bundle can add `peeked` (`getWeightWithAddedItems`); always true for the
    /// other components.
    pub fn accepts(&self, peeked: &ItemStack) -> bool {
        self.bundle
            .as_ref()
            .is_none_or(|bundle| bundle.weight_with_added(peeked).is_some())
    }

    /// 官方 `addSlotWithItem` 的 `items.add(provider.next())`（收纳袋顺带更新重量）。
    ///
    /// The `items.add(provider.next())` of vanilla `addSlotWithItem` (a bundle updates its
    /// weight too).
    pub fn push(&mut self, stack: ItemStack) {
        match &mut self.bundle {
            Some(bundle) => {
                bundle.push(stack);
            }
            None => self.slots.push(stack),
        }
    }

    /// 官方 `toImmutable` 再 `ItemStack.set`：写回物品。
    ///
    /// Vanilla `toImmutable` then `ItemStack.set`: write back into the item.
    pub fn write_back(self, stack: &mut ItemStack) {
        if let Some(mut bundle) = self.bundle {
            bundle.write_back(stack);
            return;
        }
        let value = match self.kind {
            // `ItemContainerContents.fromItems`：去掉末尾的空格，中间的空格留着。
            // `ItemContainerContents.fromItems`: trailing empty slots go, inner ones stay.
            ContentsKind::Container => {
                let last = self.slots.iter().rposition(|slot| !slot.is_empty());
                let used = last.map_or(0, |last| last + 1);
                ComponentValue::Container(
                    self.slots[..used]
                        .iter()
                        .map(|slot| (!slot.is_empty()).then(|| template_of(slot)))
                        .collect(),
                )
            }
            _ => ComponentValue::ChargedProjectiles(
                self.slots
                    .iter()
                    .filter(|slot| !slot.is_empty())
                    .map(template_of)
                    .collect(),
            ),
        };
        set_component(stack, self.kind.component(), value);
    }
}

/// 官方 `PatchedDataComponentMap.set`：值等于物品默认值时从补丁里去掉，否则写进补丁。
fn set_component(stack: &mut ItemStack, kind: i32, value: ComponentValue) {
    let Ok(mut patch) = ComponentPatch::from_opaque(stack) else {
        return;
    };
    if defaults::of_item(stack.item).get(kind) == Some(&value) {
        patch.remove(kind);
    } else {
        patch.put(kind, PatchEntry::Set(value));
    }
    let (added, removed) = patch.to_opaque();
    patch.release();
    stack.added = added;
    stack.removed = removed;
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;

    use super::*;

    fn stack(item: i32, count: i32) -> ItemStack {
        ItemStack::new(item, count)
    }

    /// 写回 `container` 去掉末尾空格、留下中间空格；没有这个组件的物品写过以后带上它。
    ///
    /// Writing `container` back trims trailing empty slots and keeps inner ones; an item
    /// without the component carries it afterwards.
    #[test]
    fn container_write_back_trims_trailing_empties() {
        let mut stick = stack(items::STICK, 1);
        assert!(item_copies(&stick, ContentsKind::Container).is_empty());
        let mut contents = Contents::of(&stick, ContentsKind::Container);
        assert!(contents.is_empty());
        contents.push(ItemStack::empty());
        contents.push(stack(items::DIAMOND, 2));
        contents.push(ItemStack::empty());
        contents.write_back(&mut stick);
        let copies = item_copies(&stick, ContentsKind::Container);
        assert_eq!(copies.len(), 2);
        assert!(copies[0].is_empty());
        assert_eq!((copies[1].item, copies[1].count), (items::DIAMOND, 2));
    }

    /// 写回和物品默认值一样的值时从补丁里去掉（空潜影盒的 `container` 是默认值）。
    ///
    /// A write equal to the item default leaves the patch (an empty shulker box's
    /// `container` is the default).
    #[test]
    fn writing_the_default_value_clears_the_patch() {
        let mut shulker = stack(items::SHULKER_BOX, 1);
        Contents::of(&shulker, ContentsKind::Container).write_back(&mut shulker);
        assert!(shulker.added.is_empty() && shulker.removed.is_empty());
        let mut stick = stack(items::STICK, 1);
        Contents::of(&stick, ContentsKind::Container).write_back(&mut stick);
        assert!(!stick.added.is_empty());
    }

    /// 收纳袋按重量收：64 个一组的东西放满一袋就不能再加，不能进袋的（潜影盒）放不进去。
    ///
    /// Bundles go by weight: a full stack of a 64-stackable item fills the bundle, and items
    /// that may not enter (shulker boxes) are refused.
    #[test]
    fn bundle_slots_follow_the_weight() {
        let bundle = stack(items::BUNDLE, 1);
        let mut contents = Contents::of(&bundle, ContentsKind::BundleContents);
        assert!(contents.can_insert_new_slots());
        assert!(!contents.accepts(&stack(items::SHULKER_BOX, 1)));
        assert!(contents.accepts(&stack(items::DIRT, 64)));
        assert!(!contents.accepts(&stack(items::DIRT, 65)));
        contents.push(stack(items::DIRT, 32));
        assert!(contents.can_insert_new_slots());
        assert!(!contents.set_item(0, stack(items::SHULKER_BOX, 1)));
        assert!(contents.set_item(0, stack(items::DIRT, 64)));
        assert!(!contents.can_insert_new_slots());
        let mut written = bundle.clone();
        contents.write_back(&mut written);
        let copies = item_copies(&written, ContentsKind::BundleContents);
        assert_eq!(copies.len(), 1);
        assert_eq!((copies[0].item, copies[0].count), (items::DIRT, 64));
    }
}
