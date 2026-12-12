//! 书与笔的编辑和署名。
//!
//! 官方 `ServerGamePacketListenerImpl.handleEditBook`、`updateBookContents`、`signBook`。
//! 没有聊天过滤，`TextFilter.DUMMY` 给出的 `FilteredText` 是原文，
//! `filterableFromOutgoing` 因此没有 `filtered`。

use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, registries::data_component_type as kinds};
use mc_bamboo_protocol::{
    codec::DecodeError,
    components::{ComponentValue, cursor::Cursor, defaults, value::Filterable},
    item::ItemStack,
    packet::play::OpenBook,
    text::Component,
};

use crate::{
    inbound::PlayerId,
    inventory::{self, HOTBAR_START, OFF_HAND},
    region::Region,
};

/// 这只手现在的菜单槽。玩家不在了就是 `None`。
///
/// Menu slot of `hand`, or `None` when the player is gone.
fn held_index(region: &Region, id: PlayerId, hand: Hand) -> Option<usize> {
    let player = region.players.get(&id)?;
    Some(match hand {
        Hand::Main => HOTBAR_START + usize::from(player.inventory.selected),
        Hand::Off => OFF_HAND,
    })
}

/// 官方 `Inventory.isHotbarSlot`：快捷栏是 0 到 8。副手是另一项判断，下标 40。
fn menu_slot_for(slot: i32) -> Option<usize> {
    match slot {
        0..=8 => Some(HOTBAR_START + slot as usize),
        40 => Some(OFF_HAND),
        _ => None,
    }
}

/// `edit_book`。槽位不合法、物品没有 `writable_book_content` 时什么也不做，和官方一样。
pub(crate) fn on_edit_book(
    region: &mut Region,
    id: PlayerId,
    slot: i32,
    pages: Vec<String>,
    title: Option<String>,
) {
    let Some(menu_slot) = menu_slot_for(slot) else {
        return;
    };
    let changed = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        if !has_component(
            &player.inventory.slots[menu_slot],
            kinds::WRITABLE_BOOK_CONTENT,
        ) {
            return;
        }

        if region
            .extended_hooks
            .contains(mc_bamboo_plugin::abi::BOOK_EDIT)
            && crate::plugin::book_edit(
                &mut region.plugins,
                region.global.time.0,
                player,
                slot,
                &pages,
                title.as_deref(),
            )
        {
            inventory::send_slot(player, &mut region.links, menu_slot);
            return;
        }

        // 作者是档案名，官方 `getPlainTextName`。离线模式就是进服时的名字。
        // The author is the profile name, official `getPlainTextName`. Offline mode uses the join name.
        let author = player.name.clone();
        let stack = &mut player.inventory.slots[menu_slot];
        let before = stack.clone();
        match title {
            Some(title) => sign_book(stack, &title, &pages, &author),
            None => edit_pages(stack, &pages),
        }
        *stack != before
    };
    if changed {
        sync_edited_slot(region, id, menu_slot);
    }
}

/// 改过的格子交给当前打开的菜单去同步。
///
/// 官方 `updateBookContents` 和 `signBook` 写完物品就返回。发包是之后
/// `ServerPlayer.tick` 里的 `containerMenu.broadcastChanges()`，不一定是背包菜单。
/// 没开容器时这个菜单就是背包，容器 ID 是 0，槽位是背包菜单的下标。
/// 开着箱子时用箱子菜单的容器 ID 和槽位，由这一 tick 后面的 `menu::tick` 发出。
/// 副手不在箱子菜单里，官方那时也不会同步副手。
///
/// Official `updateBookContents` and `signBook` do not send packets. `ServerPlayer.tick`
/// later calls `containerMenu.broadcastChanges()`, which is whichever menu is open.
/// With nothing else open that is the inventory menu, container id 0. An open chest
/// uses the chest menu's id and slot; `menu::tick` sends it later in this tick.
/// The offhand is not a chest slot, so vanilla does not sync it then either.
pub(crate) fn sync_edited_slot(region: &mut Region, id: PlayerId, inventory_slot: usize) {
    if region.menus.contains_key(&id) {
        return;
    }
    // 讲台菜单不含玩家格子。官方这时背包菜单也不广播，等讲台关上再发。
    // A lectern menu has no player slots. Vanilla does not broadcast the inventory
    // menu either, so the slot waits until the lectern closes.
    if crate::lectern::menu_open(region, id) {
        crate::lectern::defer_slot(region, id, inventory_slot);
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    inventory::send_slot(player, &mut region.links, inventory_slot);
}

/// 讲台和成书右键用的页数。有成书或书与笔组件就是 `hasBook()`。
///
/// Page count for a lectern. `has_content` is `LecternBlockEntity.hasBook()`.
pub(crate) struct PlacedBook {
    pub(crate) page_count: i32,
    pub(crate) has_content: bool,
}

/// `LecternBlockEntity.getPageCount` 和 `hasBook`。
///
/// `getPageCount` prefers written pages, then writable pages, otherwise 0.
pub(crate) fn placed_book(stack: &ItemStack) -> PlacedBook {
    let patch = stack.patch();
    // `ItemStack.get` 先看补丁，没有再看物品默认组件。书与笔的空内容在默认组件里。
    // `ItemStack.get` checks the patch, then the item prototype. A book and quill's
    // empty content lives on the prototype.
    if let Some(ComponentValue::WrittenBookContent { pages, .. }) =
        defaults::resolve(stack.item, &patch, kinds::WRITTEN_BOOK_CONTENT)
    {
        return PlacedBook {
            page_count: pages.len() as i32,
            has_content: true,
        };
    }
    if let Some(ComponentValue::WritableBookContent(pages)) =
        defaults::resolve(stack.item, &patch, kinds::WRITABLE_BOOK_CONTENT)
    {
        return PlacedBook {
            page_count: pages.len() as i32,
            has_content: true,
        };
    }
    PlacedBook {
        page_count: 0,
        has_content: false,
    }
}

/// `WrittenBookContent.resolveForItem`。
///
/// 没有命令和记分板，选择器、计分板、NBT 都走官方 `resolvePage` 的异常分支：留下原文。
/// 页面解析之后 JSON 超过 32767 的失败路径这里做不到，所以未解析的书一律写成 `resolved`。
/// 已经解析过的不改物品，返回 `false`（调用方仍然可以发 `open_book`）。
///
/// Selectors, scores, and NBT take the `resolvePage` catch path and keep the original
/// component. The failure path where the resolved JSON exceeds 32767 characters is not
/// implemented, so an unresolved book is always stored with `resolved` set.
/// An already resolved book is left untouched and this returns `false`.
pub(crate) fn resolve_for_item(stack: &mut ItemStack) -> bool {
    let Some(ComponentValue::WrittenBookContent {
        title,
        author,
        generation,
        pages,
        resolved: false,
    }) = stack.patch().get(kinds::WRITTEN_BOOK_CONTENT).cloned()
    else {
        return false;
    };
    set_component(
        stack,
        kinds::WRITTEN_BOOK_CONTENT,
        &ComponentValue::WrittenBookContent {
            title,
            author,
            generation,
            pages,
            resolved: true,
        },
    );
    true
}

/// `WrittenBookItem.use` 和 `WritableBookItem.use`：都返回 `SUCCESS`。
///
/// 只有成书带 `written_book_content` 时才发 `open_book`。`resolveForItem` 改了物品才广播格子。
/// 不记 `Stats.ITEM_USED`。
///
/// Both items return `SUCCESS`. `open_book` is sent only when the stack has
/// `written_book_content`. The slot is broadcast only when `resolveForItem` changes it.
/// `Stats.ITEM_USED` is not awarded.
pub(crate) fn use_in_hand(region: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let Some(index) = held_index(region, id, hand) else {
        return false;
    };
    let item = region
        .players
        .get(&id)
        .map(|player| player.inventory.slots[index].item);
    if item != Some(items::WRITTEN_BOOK) && item != Some(items::WRITABLE_BOOK) {
        return false;
    }
    let changed = region
        .players
        .get_mut(&id)
        .is_some_and(|player| resolve_for_item(&mut player.inventory.slots[index]));
    let open = region.players.get(&id).is_some_and(|player| {
        let stack = &player.inventory.slots[index];
        defaults::resolve(stack.item, &stack.patch(), kinds::WRITTEN_BOOK_CONTENT)
            .is_some_and(|value| matches!(value, ComponentValue::WrittenBookContent { .. }))
    });
    if changed {
        sync_edited_slot(region, id, index);
    }
    if open {
        region.links.send(id, &OpenBook { hand });
    }
    true
}

/// 官方 `updateBookContents`：整份换成新的页面，物品种类不变。
fn edit_pages(stack: &mut ItemStack, pages: &[String]) {
    let content =
        ComponentValue::WritableBookContent(pages.iter().map(|page| plain(page.clone())).collect());
    set_component(stack, kinds::WRITABLE_BOOK_CONTENT, &content);
}

/// 官方 `signBook`：`transmuteCopy(WRITTEN_BOOK)`，去掉书与笔的内容，写上成书。
fn sign_book(stack: &mut ItemStack, title: &str, pages: &[String], author: &str) {
    *stack = transmute_copy(stack, items::WRITTEN_BOOK);
    remove_component(stack, kinds::WRITABLE_BOOK_CONTENT);
    set_component(
        stack,
        kinds::WRITTEN_BOOK_CONTENT,
        &written_content(title, pages, author),
    );
}

/// 代数 0、`resolved` 为真。页面是 `Component.literal`，没有过滤文本。
fn written_content(title: &str, pages: &[String], author: &str) -> ComponentValue {
    ComponentValue::WrittenBookContent {
        title: plain(title.to_owned()),
        author: author.to_owned(),
        generation: 0,
        pages: pages
            .iter()
            .map(|page| plain(Component::text(page.as_str())))
            .collect(),
        resolved: true,
    }
}

/// 没有过滤时的 `Filterable`：只有原文。
fn plain<T>(raw: T) -> Filterable<T> {
    Filterable {
        raw,
        filtered: None,
    }
}

/// 官方 `ItemStack.has`：空物品没有组件；补丁标了移除就没有；否则补丁或默认组件里有就算有。
fn has_component(stack: &ItemStack, kind: i32) -> bool {
    if stack.is_empty() {
        return false;
    }
    if stack.removed.contains(&kind) {
        return false;
    }
    stack.added.iter().any(|(id, _)| *id == kind)
        || defaults::of_item(stack.item).get(kind).is_some()
}

/// 官方 `PatchedDataComponentMap.set`：值和默认组件相同就从补丁里拿掉。
pub(crate) fn set_component(stack: &mut ItemStack, kind: i32, value: &ComponentValue) {
    let equals_default = defaults::of_item(stack.item).get(kind) == Some(value);
    stack.removed.retain(|id| *id != kind);
    if equals_default {
        stack.added.retain(|(id, _)| *id != kind);
        return;
    }
    let mut bytes = Vec::new();
    value.write(&mut bytes);
    if let Some(index) = stack.added.iter().position(|(id, _)| *id == kind) {
        stack.added[index].1 = bytes;
        let mut kept = false;
        stack.added.retain(|(id, _)| {
            if *id != kind {
                return true;
            }
            if kept {
                return false;
            }
            kept = true;
            true
        });
    } else {
        stack.added.push((kind, bytes));
    }
}

/// 官方 `PatchedDataComponentMap.remove`。默认组件里有的话，补丁记一笔移除。
fn remove_component(stack: &mut ItemStack, kind: i32) {
    stack.added.retain(|(id, _)| *id != kind);
    let in_prototype = defaults::of_item(stack.item).get(kind).is_some();
    stack.removed.retain(|id| *id != kind);
    if in_prototype {
        stack.removed.push(kind);
    }
}

/// 官方 `ItemStack.transmuteCopy`：换成另一种物品，数量和补丁留下，再按新物品的默认组件整理。
fn transmute_copy(stack: &ItemStack, new_item: i32) -> ItemStack {
    if stack.is_empty() {
        return ItemStack::empty();
    }
    let mut copy = ItemStack {
        item: new_item,
        count: stack.count,
        added: stack.added.clone(),
        removed: stack.removed.clone(),
        bundle_selected: None,
    };
    sanitize_patch(&mut copy);
    copy
}

/// 官方 `PatchedDataComponentMap.fromPatch`：和默认值相同的覆盖、默认里没有的移除，都丢掉。
fn sanitize_patch(stack: &mut ItemStack) {
    let prototype = defaults::of_item(stack.item);
    stack
        .added
        .retain(|(kind, bytes)| match read_component(*kind, bytes) {
            Ok(value) => prototype.get(*kind) != Some(&value),
            // 解不开的字节留着，避免把玩家自己的组件丢掉。
            Err(_) => true,
        });
    stack.removed.retain(|kind| prototype.get(*kind).is_some());
}

fn read_component(kind: i32, bytes: &[u8]) -> Result<ComponentValue, DecodeError> {
    let mut cursor = Cursor::new(bytes);
    let value = ComponentValue::read(&mut cursor, kind)?;
    cursor.finish()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::packets::play::clientbound;
    use mc_bamboo_protocol::{
        components::{ComponentPatch, defaults},
        packet::{ClientboundPacket, play::ContainerSetSlot},
    };

    use super::*;
    use crate::{
        links::encode_frames,
        world::tests::{Client, Frame, Harness, body_of, frames_with_id},
    };

    fn settled() -> (Harness, Client) {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        client.take_frames();
        (server, client)
    }

    fn give(server: &mut Harness, client: &Client, menu_slot: usize, stack: ItemStack) {
        server
            .region()
            .players
            .get_mut(&client.id)
            .unwrap()
            .inventory
            .slots[menu_slot] = stack;
    }

    fn slot_of<'a>(server: &'a Harness, client: &Client, menu_slot: usize) -> &'a ItemStack {
        &server.player(client).inventory.slots[menu_slot]
    }

    fn edit(server: &Harness, client: &Client, slot: i32, pages: &[&str], title: Option<&str>) {
        server.request(
            client,
            mc_bamboo_protocol::packet::play::PlayRequest::EditBook {
                slot,
                pages: pages.iter().map(|page| (*page).to_owned()).collect(),
                title: title.map(str::to_owned),
            },
        );
    }

    fn resolved(stack: &ItemStack, kind: i32) -> Option<ComponentValue> {
        let patch = ComponentPatch::from_opaque(stack).unwrap();
        defaults::resolve(stack.item, &patch, kind).cloned()
    }

    fn slot_frame(container_id: i32, state_id: i32, slot: usize, stack: &ItemStack) -> Frame {
        let packet = ContainerSetSlot {
            container_id,
            state_id,
            slot: slot as i16,
            stack,
        };
        Frame {
            id: ContainerSetSlot::ID,
            body: body_of(encode_frames(&packet)),
        }
    }

    fn slot_echoes(client: &Client) -> Vec<Frame> {
        frames_with_id(&client.take_frames(), clientbound::CONTAINER_SET_SLOT)
            .into_iter()
            .cloned()
            .collect()
    }

    fn book() -> ItemStack {
        ItemStack::new(items::WRITABLE_BOOK, 1)
    }

    #[test]
    fn slots_outside_the_hotbar_and_offhand_are_ignored() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START + 1;
        give(&mut server, &client, menu_slot, book());

        for slot in [-1, 9, 36, 39, 41, 45, i32::MAX] {
            edit(&server, &client, slot, &["no"], None);
        }
        server.tick();

        assert_eq!(slot_of(&server, &client, menu_slot), &book());
        assert!(slot_echoes(&client).is_empty());
    }

    #[test]
    fn only_a_stack_with_writable_content_can_be_edited() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START + 1;
        give(
            &mut server,
            &client,
            menu_slot,
            ItemStack::new(items::STONE, 1),
        );
        edit(&server, &client, 1, &["no"], None);
        server.tick();
        assert_eq!(
            slot_of(&server, &client, menu_slot),
            &ItemStack::new(items::STONE, 1)
        );

        let mut stripped = book();
        stripped.removed.push(kinds::WRITABLE_BOOK_CONTENT);
        give(&mut server, &client, menu_slot, stripped.clone());
        edit(&server, &client, 1, &["no"], Some("title"));
        server.tick();
        assert_eq!(slot_of(&server, &client, menu_slot), &stripped);
        assert!(slot_echoes(&client).is_empty());
    }

    #[test]
    fn editing_writes_the_pages_and_echoes_the_slot() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START + 1;
        give(&mut server, &client, menu_slot, book());

        edit(&server, &client, 1, &["Hello", "第二页"], None);
        server.tick();

        let stack = slot_of(&server, &client, menu_slot).clone();
        assert_eq!(stack.item, items::WRITABLE_BOOK);
        assert_eq!(stack.count, 1);
        assert_eq!(
            resolved(&stack, kinds::WRITABLE_BOOK_CONTENT),
            Some(ComponentValue::WritableBookContent(vec![
                plain("Hello".to_owned()),
                plain("第二页".to_owned()),
            ]))
        );
        assert_eq!(
            slot_echoes(&client),
            vec![slot_frame(0, 1, menu_slot, &stack)]
        );

        // 内容没变就不再发，官方 `broadcastChanges` 也是比过才发。
        edit(&server, &client, 1, &["Hello", "第二页"], None);
        server.tick();
        assert!(slot_echoes(&client).is_empty());
    }

    #[test]
    fn clearing_the_pages_drops_the_component_back_to_the_default() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START;
        give(&mut server, &client, menu_slot, book());
        edit(&server, &client, 0, &["a"], None);
        server.tick();
        client.take_frames();

        edit(&server, &client, 0, &[], None);
        server.tick();

        let stack = slot_of(&server, &client, menu_slot).clone();
        assert!(
            stack
                .added
                .iter()
                .all(|(kind, _)| *kind != kinds::WRITABLE_BOOK_CONTENT)
        );
        assert_eq!(
            resolved(&stack, kinds::WRITABLE_BOOK_CONTENT),
            Some(ComponentValue::WritableBookContent(vec![]))
        );
        assert_eq!(
            slot_echoes(&client),
            vec![slot_frame(0, 2, menu_slot, &stack)]
        );
    }

    #[test]
    fn signing_replaces_the_book_and_keeps_other_components() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START + 2;
        let mut stack = book();
        stack.count = 2;
        let name = ComponentValue::CustomName(Component::text("Nick"));
        let mut name_bytes = Vec::new();
        name.write(&mut name_bytes);
        stack.added.push((kinds::CUSTOM_NAME, name_bytes.clone()));
        // 成书的默认值就是发光，整理补丁时要丢掉。关掉发光则要留下。
        stack
            .added
            .push((kinds::ENCHANTMENT_GLINT_OVERRIDE, vec![1]));
        give(&mut server, &client, menu_slot, stack);

        edit(&server, &client, 2, &["page"], Some("My Title"));
        server.tick();

        let stack = slot_of(&server, &client, menu_slot).clone();
        assert_eq!(stack.item, items::WRITTEN_BOOK);
        assert_eq!(stack.count, 2);
        assert!(
            stack
                .added
                .iter()
                .all(|(kind, _)| *kind != kinds::ENCHANTMENT_GLINT_OVERRIDE)
        );
        assert_eq!(
            stack
                .added
                .iter()
                .find(|(kind, _)| *kind == kinds::CUSTOM_NAME)
                .map(|(_, bytes)| bytes.as_slice()),
            Some(name_bytes.as_slice())
        );
        assert!(resolved(&stack, kinds::WRITABLE_BOOK_CONTENT).is_none());
        assert_eq!(
            resolved(&stack, kinds::WRITTEN_BOOK_CONTENT),
            Some(ComponentValue::WrittenBookContent {
                title: plain("My Title".to_owned()),
                author: "Kitten".to_owned(),
                generation: 0,
                pages: vec![plain(Component::text("page"))],
                resolved: true,
            })
        );
        assert_eq!(
            defaults::of_item(items::WRITTEN_BOOK).get(kinds::ENCHANTMENT_GLINT_OVERRIDE),
            Some(&ComponentValue::EnchantmentGlintOverride(true))
        );
        assert_eq!(
            slot_echoes(&client),
            vec![slot_frame(0, 1, menu_slot, &stack)]
        );
    }

    #[test]
    fn an_empty_title_still_signs_and_the_offhand_is_slot_40() {
        let (mut server, client) = settled();
        let mut stack = book();
        stack
            .added
            .push((kinds::ENCHANTMENT_GLINT_OVERRIDE, vec![0]));
        give(&mut server, &client, OFF_HAND, stack);

        edit(&server, &client, 40, &["only"], Some(""));
        server.tick();

        let stack = slot_of(&server, &client, OFF_HAND).clone();
        assert_eq!(stack.item, items::WRITTEN_BOOK);
        assert_eq!(
            stack
                .added
                .iter()
                .find(|(kind, _)| *kind == kinds::ENCHANTMENT_GLINT_OVERRIDE)
                .map(|(_, bytes)| bytes.as_slice()),
            Some([0].as_slice())
        );
        assert_eq!(
            resolved(&stack, kinds::WRITTEN_BOOK_CONTENT),
            Some(ComponentValue::WrittenBookContent {
                title: plain(String::new()),
                author: "Kitten".to_owned(),
                generation: 0,
                pages: vec![plain(Component::text("only"))],
                resolved: true,
            })
        );
        assert_eq!(
            slot_echoes(&client),
            vec![slot_frame(0, 1, OFF_HAND, &stack)]
        );
    }

    /// 单箱 27 格，后面是背包 27 格，再是快捷栏。快捷栏第 2 格是菜单槽 55。
    ///
    /// A single chest has 27 slots, then 27 inventory slots, then the hotbar.
    /// Hotbar slot 1 is menu slot 55.
    const CHEST_HOTBAR_SLOT: usize = 27 + 27 + 1;

    fn open_chest(server: &mut Harness, client: &Client) {
        let pos = mc_bamboo_core::BlockPos::new(8, mc_bamboo_world::flat::surface_y(), 8);
        assert!(
            server
                .region()
                .chunks
                .set_block(pos, mc_bamboo_data::blocks::CHEST),
            "the spawn chunk should already be loaded"
        );
        assert!(crate::menu::open_block(server.region(), client.id, pos));
        server.tick();
        client.take_frames();
    }

    #[test]
    fn signing_while_a_chest_is_open_syncs_the_chest_menu() {
        let (mut server, client) = settled();
        let menu_slot = HOTBAR_START + 1;
        give(&mut server, &client, menu_slot, book());
        open_chest(&mut server, &client);
        let container_id = server.region().menus[&client.id].container_id;

        edit(&server, &client, 1, &["page"], Some("My Title"));
        server.tick();

        let stack = slot_of(&server, &client, menu_slot).clone();
        assert_eq!(stack.item, items::WRITTEN_BOOK);
        assert_eq!(
            slot_echoes(&client),
            vec![slot_frame(container_id, 2, CHEST_HOTBAR_SLOT, &stack)]
        );
    }

    #[test]
    fn signing_the_offhand_while_a_chest_is_open_sends_nothing() {
        let (mut server, client) = settled();
        give(&mut server, &client, OFF_HAND, book());
        open_chest(&mut server, &client);

        edit(&server, &client, 40, &["page"], Some("Off"));
        server.tick();

        assert_eq!(
            slot_of(&server, &client, OFF_HAND).item,
            items::WRITTEN_BOOK
        );
        assert!(slot_echoes(&client).is_empty());
    }
}
