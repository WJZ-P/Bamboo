//! 菜单和容器。

use mc_bamboo_core::Hand;
use mc_bamboo_data::packets::play::clientbound;

use crate::{
    codec::{write_bool, write_i16, write_string, write_varint},
    item::ItemStack,
    merchant::MerchantOffer,
    packet::ClientboundPacket,
    text::Component,
};

/// 打开一个菜单。`menu_type` 是 `minecraft:menu` 注册表 ID，`title` 是窗口标题。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenScreen<'a> {
    /// 官方叫 `containerId`，从 1 开始，每个玩家各自计数。
    pub container_id: i32,
    pub menu_type: i32,
    pub title: &'a Component,
}

impl ClientboundPacket for OpenScreen<'_> {
    const ID: i32 = clientbound::OPEN_SCREEN;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        write_varint(out, self.menu_type);
        self.title.write(out);
    }
}

/// 打开坐骑（马、驴、骡、羊驼）的物品栏，官方 `ClientboundMountScreenOpenPacket`。
///
/// Open a mount's inventory (horse, donkey, mule, llama), vanilla
/// `ClientboundMountScreenOpenPacket`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountScreenOpen {
    pub container_id: i32,
    /// 箱子的列数，没有箱子是 0。
    ///
    /// Chest columns, zero without a chest.
    pub inventory_columns: i32,
    /// 坐骑的实体 ID，写成 int 而不是 VarInt。
    ///
    /// The mount's entity id, written as an int rather than a VarInt.
    pub entity_id: i32,
}

impl ClientboundPacket for MountScreenOpen {
    const ID: i32 = clientbound::MOUNT_SCREEN_OPEN;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        write_varint(out, self.inventory_columns);
        out.extend_from_slice(&self.entity_id.to_be_bytes());
    }
}

/// 一个菜单的全部槽位和光标上的物品。打开菜单时发一次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerSetContent<'a> {
    pub container_id: i32,
    pub state_id: i32,
    pub items: &'a [ItemStack],
    pub carried: &'a ItemStack,
}

impl ClientboundPacket for ContainerSetContent<'_> {
    const ID: i32 = clientbound::CONTAINER_SET_CONTENT;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        write_varint(out, self.state_id);
        write_varint(out, self.items.len() as i32);
        for stack in self.items {
            stack.write(out);
        }
        self.carried.write(out);
    }
}

/// 菜单的一个数据槽变了，官方 `ClientboundContainerSetDataPacket`。`id` 和 `value` 都是 short，不推进 `state_id`。
///
/// One menu data slot changed. `id` and `value` are shorts and do not advance `state_id`.
/// Furnace progress, the stonecutter selection, and the lectern page all use this packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerSetData {
    pub container_id: i32,
    pub id: i16,
    pub value: i16,
}

impl ClientboundPacket for ContainerSetData {
    const ID: i32 = clientbound::CONTAINER_SET_DATA;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        write_i16(out, self.id);
        write_i16(out, self.value);
    }
}

/// 打开手里的成书，官方 `ClientboundOpenBookPacket`。手是 varint。
///
/// Opens the written book in `hand`. The hand is a varint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenBook {
    pub hand: Hand,
}

impl ClientboundPacket for OpenBook {
    const ID: i32 = clientbound::OPEN_BOOK;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.hand as i32);
    }
}

/// 关掉一个菜单。客户端自己关的时候服务端不回这个包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerClose {
    pub container_id: i32,
}

impl ClientboundPacket for ContainerClose {
    const ID: i32 = clientbound::CONTAINER_CLOSE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
    }
}

/// 光标上的物品变了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetCursorItem<'a> {
    pub stack: &'a ItemStack,
}

impl ClientboundPacket for SetCursorItem<'_> {
    const ID: i32 = clientbound::SET_CURSOR_ITEM;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.stack.write(out);
    }
}

/// 玩家物品栏里一个槽位的内容变了，官方 `ClientboundSetPlayerInventoryPacket`。
///
/// 箱子开着时不能改用 `container_set_slot`：客户端只在 `container_id` 和当前菜单一致时应用它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetPlayerInventory<'a> {
    /// 官方 `Inventory` 的下标：0 到 8 是快捷栏，9 到 35 是背包，40 是副手。
    pub slot: i32,
    pub stack: &'a ItemStack,
}

impl ClientboundPacket for SetPlayerInventory<'_> {
    const ID: i32 = clientbound::SET_PLAYER_INVENTORY;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.slot);
        self.stack.write(out);
    }
}

/// 物品冷却开始或结束，官方 `ClientboundCooldownPacket`：冷却组（`use_cooldown` 的
/// `cooldown_group`，没有时是物品的注册名）和刻数，0 表示冷却结束。
///
/// An item cooldown started or ended (`ClientboundCooldownPacket`): the cooldown group
/// (the `use_cooldown` group, else the item's registry name) and the duration in ticks;
/// zero ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cooldown {
    pub group: String,
    pub duration: i32,
}

impl ClientboundPacket for Cooldown {
    const ID: i32 = clientbound::COOLDOWN;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, &self.group);
        write_varint(out, self.duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{body, hex};

    /// 冷却组是 Identifier（字符串），刻数是 VarInt。
    ///
    /// The group is an identifier string; the duration is a VarInt.
    #[test]
    fn cooldown_matches_the_packet_layout() {
        let packet = Cooldown {
            group: "minecraft:shield".to_owned(),
            duration: 100,
        };
        assert_eq!(
            body(&packet),
            hex("10 6d 69 6e 65 63 72 61 66 74 3a 73 68 69 65 6c 64 64")
        );
    }

    #[test]
    fn open_screen_matches_the_packet_layout() {
        let title = Component::translate("container.chest", []);
        let packet = OpenScreen {
            container_id: 1,
            menu_type: 2,
            title: &title,
        };
        // 容器 ID、菜单类型、标题（一个只有 translate 的 NBT 复合标签）。
        assert_eq!(
            body(&packet),
            hex("01 02
                 0a
                 08 00 09 74 72 61 6e 73 6c 61 74 65
                 00 0f 63 6f 6e 74 61 69 6e 65 72 2e 63 68 65 73 74
                 00")
        );
    }

    /// 容器 ID 和列数是 VarInt，实体 ID 是四字节 int。
    ///
    /// The container id and columns are VarInts; the entity id is a four-byte int.
    #[test]
    fn mount_screen_open_matches_the_packet_layout() {
        let packet = MountScreenOpen {
            container_id: 3,
            inventory_columns: 5,
            entity_id: 300,
        };
        assert_eq!(MountScreenOpen::ID, 42);
        assert_eq!(body(&packet), hex("03 05 00 00 01 2c"));
    }

    #[test]
    fn container_set_content_writes_a_list_and_the_carried_stack() {
        let items = [ItemStack::new(1, 2), ItemStack::empty()];
        let carried = ItemStack::new(3, 4);
        let packet = ContainerSetContent {
            container_id: 7,
            state_id: 300,
            items: &items,
            carried: &carried,
        };
        assert_eq!(body(&packet), hex("07 ac 02 02 02 01 00 00 00 04 03 00 00"));
    }

    #[test]
    fn container_set_data_writes_two_big_endian_shorts() {
        assert_eq!(
            body(&ContainerSetData {
                container_id: 3,
                id: 1,
                value: 200
            }),
            hex("03 00 01 00 c8")
        );
        assert_eq!(
            body(&ContainerSetData {
                container_id: 1,
                id: 0,
                value: -1,
            }),
            hex("01 00 00 ff ff")
        );
    }

    #[test]
    fn open_book_writes_the_hand() {
        assert_eq!(body(&OpenBook { hand: Hand::Main }), hex("00"));
        assert_eq!(body(&OpenBook { hand: Hand::Off }), hex("01"));
    }

    #[test]
    fn container_close_is_a_var_int() {
        assert_eq!(body(&ContainerClose { container_id: 300 }), hex("ac 02"));
    }

    #[test]
    fn set_cursor_item_is_an_optional_stack() {
        assert_eq!(
            body(&SetCursorItem {
                stack: &ItemStack::new(1, 2)
            }),
            hex("02 01 00 00")
        );
        assert_eq!(
            body(&SetCursorItem {
                stack: &ItemStack::empty()
            }),
            hex("00")
        );
    }

    #[test]
    fn set_player_inventory_writes_the_official_slot_index() {
        assert_eq!(
            body(&SetPlayerInventory {
                slot: 36,
                stack: &ItemStack::new(1, 2)
            }),
            hex("24 02 01 00 00")
        );
        assert_eq!(
            body(&SetPlayerInventory {
                slot: 40,
                stack: &ItemStack::empty()
            }),
            hex("28 00")
        );
    }
}

/// `ClientboundMerchantOffersPacket`：交易列表加村民的等级、经验和两个界面开关。
#[derive(Debug, Clone, PartialEq)]
pub struct MerchantOffersPacket<'a> {
    pub container_id: i32,
    pub offers: &'a [MerchantOffer],
    pub villager_level: i32,
    pub villager_xp: i32,
    pub show_progress: bool,
    pub can_restock: bool,
}

impl ClientboundPacket for MerchantOffersPacket<'_> {
    const ID: i32 = clientbound::MERCHANT_OFFERS;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        crate::merchant::write_offers(out, self.offers);
        write_varint(out, self.villager_level);
        write_varint(out, self.villager_xp);
        write_bool(out, self.show_progress);
        write_bool(out, self.can_restock);
    }
}
