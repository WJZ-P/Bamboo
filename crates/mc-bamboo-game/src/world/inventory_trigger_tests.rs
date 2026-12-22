//! 物品到了玩家身上就触发 `inventory_changed`，不管怎么来的：捡、合成、熔炼、开箱、交易、
//! `/give`、带着物品进服。齐步和分离两种驱动都跑，走客户端发来的请求。
//!
//! An item reaching the player fires `inventory_changed` however it came: picked up, crafted,
//! smelted, out of a chest, traded, by `/give`, or carried on join. Both the lockstep and the
//! detached drive run, on requests as a client sends them.

use mc_bamboo_blocks::{
    behaviour::machines::FurnaceEntity,
    entity::{Entity, mob::MobType},
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{CookingKind, blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::{
    item::ItemStack,
    merchant::{ItemCost, MerchantOffer},
    packet::play::{
        ContainerInput, GameMode, HashedStack, PlayRequest, RECIPE_FLAG_HIGHLIGHT,
        RECIPE_FLAG_NOTIFICATION,
    },
};
use mc_bamboo_world::flat;

use crate::{
    container::{ContainerKind, entry_at},
    menu,
    player::Player,
    world::tests::{Client, Harness, frames_with_id},
};

struct Stage {
    server: Harness,
    client: Client,
}

impl Stage {
    /// 一名刚进服、两手空空的生存玩家。`threads` 是岛的线程数，0 是齐步。
    ///
    /// A survival player who just joined empty-handed. `threads` is the number of island
    /// threads; 0 is lockstep.
    fn new(threads: usize) -> Self {
        let mut server = Harness::new_with_island_threads(2, false, threads);
        let client = server.join_and_settle("Kitten");
        let mut stage = Self { server, client };
        stage.player().game_mode = GameMode::Survival;
        stage.server.tick();
        stage.client.take_frames();
        stage
    }

    fn player(&mut self) -> &mut Player {
        self.server
            .region()
            .players
            .get_mut(&self.client.id)
            .expect("the player is on the island")
    }

    fn done(&mut self, advancement: &str) -> bool {
        let tree = mc_bamboo_advancements::AdvancementTree::global();
        let index = tree.index(advancement).expect("a built-in advancement");
        self.player()
            .advancements
            .progress
            .get(&index)
            .is_some_and(|progress| progress.is_done())
    }

    fn knows(&mut self, recipe: &str) -> bool {
        self.player().recipe_book.contains(recipe)
    }

    /// 点当前菜单的一格；没开菜单时是物品栏菜单。
    ///
    /// Click a slot of the open menu, or of the inventory menu without one.
    fn click(&mut self, slot: i16, input: ContainerInput) {
        let id = self.client.id;
        let region = self.server.region();
        let (container_id, state_id) = region.menus.get(&id).map_or_else(
            || (0, region.players[&id].inventory.state_id()),
            |menu| (menu.container_id, menu.state_id),
        );
        self.server.request(
            &self.client,
            PlayRequest::ContainerClick {
                container_id,
                state_id,
                slot,
                button: 0,
                input,
                changed_slots: Default::default(),
                carried: HashedStack::Empty,
            },
        );
        self.server.tick();
    }

    fn open(&mut self, pos: BlockPos) {
        let id = self.client.id;
        assert!(menu::open_block(self.server.region(), id, pos));
    }

    /// 玩家脚下旁边的一格，已经放上 `state`。
    ///
    /// A cell beside the player's feet, now holding `state`.
    fn place(&mut self, state: u32) -> BlockPos {
        let feet = self.player().position();
        let pos = BlockPos::new(
            feet.x.floor() as i32 + 1,
            flat::surface_y(),
            feet.z.floor() as i32,
        );
        assert!(self.server.region().chunks.set_block(pos, state));
        pos
    }

    /// 在脚下放一堆能马上捡的掉落物，等它被捡走。
    ///
    /// Drop a stack at the player's feet that can be picked up at once, and let it be.
    fn pick_up(&mut self, item: i32, count: i32) {
        let at = self.player().position();
        self.server
            .region()
            .entities
            .spawn(Entity::ground_item(at, ItemStack::new(item, count)));
        for _ in 0..3 {
            self.server.tick();
        }
        assert!(
            self.player().inventory.slots.iter().any(|s| s.item == item),
            "picked up"
        );
    }
}

/// 两种驱动各跑一遍。
///
/// Run once under each drive.
fn both_drives(check: impl Fn(Stage)) {
    for threads in [0, 2] {
        check(Stage::new(threads));
    }
}

#[test]
fn picking_up_a_log_unlocks_the_planks_recipe() {
    both_drives(|mut stage| {
        assert!(!stage.knows("minecraft:oak_planks"));
        stage.pick_up(items::OAK_LOG, 1);
        assert!(stage.done("minecraft:recipes/building_blocks/oak_planks"));
        assert!(stage.knows("minecraft:oak_planks"));
        assert!(stage.knows("minecraft:charcoal"));
        let frames = stage.client.take_frames();
        // 每个配方末尾是标志位，最后一个字节是 `replace`：弹通知、配方书里高亮，不清空原来的。
        // Each recipe ends in its flags and the last byte is `replace`: show the toast and the
        // highlight, keep what was there.
        let unlocked = frames_with_id(&frames, clientbound::RECIPE_BOOK_ADD);
        assert!(!unlocked.is_empty());
        for body in unlocked.iter().map(|frame| &frame.body) {
            assert_eq!(
                body[body.len() - 2..],
                [RECIPE_FLAG_NOTIFICATION | RECIPE_FLAG_HIGHLIGHT, 0]
            );
        }
        assert!(!frames_with_id(&frames, clientbound::UPDATE_ADVANCEMENTS).is_empty());
    });
}

#[test]
fn picking_up_cobblestone_awards_the_stone_age() {
    both_drives(|mut stage| {
        assert!(!stage.done("minecraft:story/mine_stone"));
        stage.pick_up(items::COBBLESTONE, 1);
        assert!(stage.done("minecraft:story/mine_stone"));
        assert!(stage.knows("minecraft:furnace"));
    });
}

/// 物品栏自带的 2×2：原木换成木板，拿出来就学会木板做的东西。
///
/// The 2×2 of the inventory: a log becomes planks, and taking them teaches what planks make.
#[test]
fn crafting_planks_unlocks_what_planks_make() {
    both_drives(|mut stage| {
        stage.player().inventory.slots[36] = ItemStack::new(items::OAK_LOG, 1);
        stage.server.tick();
        assert!(!stage.done("minecraft:recipes/building_blocks/oak_slab"));
        stage.click(36, ContainerInput::Pickup);
        stage.click(1, ContainerInput::Pickup);
        stage.click(0, ContainerInput::QuickMove);
        assert!(
            stage
                .player()
                .inventory
                .slots
                .iter()
                .any(|s| s.item == items::OAK_PLANKS && s.count == 4)
        );
        assert!(stage.done("minecraft:recipes/building_blocks/oak_slab"));
    });
}

#[test]
fn taking_an_ingot_out_of_a_furnace_awards_acquire_hardware() {
    both_drives(|mut stage| {
        let pos = stage.place(blocks::FURNACE);
        let mut furnace = FurnaceEntity::new(pos, CookingKind::Smelting);
        furnace.set_item(2, ItemStack::new(items::IRON_INGOT, 1));
        stage
            .server
            .region()
            .block_entities
            .insert(Box::new(furnace));
        stage.open(pos);
        stage.server.tick();
        assert!(!stage.done("minecraft:story/smelt_iron"));
        stage.click(2, ContainerInput::QuickMove);
        assert!(stage.done("minecraft:story/smelt_iron"));
    });
}

#[test]
fn shift_clicking_a_diamond_out_of_a_chest_awards_diamonds() {
    both_drives(|mut stage| {
        let pos = stage.place(blocks::CHEST);
        entry_at(stage.server.region(), pos, ContainerKind::Chest).slots[4] =
            ItemStack::new(items::DIAMOND, 2);
        stage.open(pos);
        stage.server.tick();
        assert!(!stage.done("minecraft:story/mine_diamond"));
        stage.click(4, ContainerInput::QuickMove);
        assert!(stage.done("minecraft:story/mine_diamond"));
    });
}

/// 卡顿时好几次点击挤进同一刻，放进物品栏又拿走的也算有过。
///
/// Several clicks squeezed into one lagging tick: what was put into the inventory and taken out
/// again still counts as having been there.
#[test]
fn an_item_moved_through_the_inventory_within_one_tick_still_counts() {
    both_drives(|mut stage| {
        let pos = stage.place(blocks::CHEST);
        entry_at(stage.server.region(), pos, ContainerKind::Chest).slots[4] =
            ItemStack::new(items::DIAMOND, 1);
        stage.open(pos);
        stage.server.tick();
        let id = stage.client.id;
        let container_id = stage.server.region().menus[&id].container_id;
        // 27 + 27 + 8：快捷栏最后一格，空物品栏里 Shift 先进那里。
        // 27 + 27 + 8 is the last hotbar slot, where a shift click lands in an empty inventory.
        for slot in [4, 62] {
            stage.server.request(
                &stage.client,
                PlayRequest::ContainerClick {
                    container_id,
                    state_id: 0,
                    slot,
                    button: 0,
                    input: ContainerInput::QuickMove,
                    changed_slots: Default::default(),
                    carried: HashedStack::Empty,
                },
            );
        }
        stage.server.tick();
        assert!(
            stage
                .player()
                .inventory
                .slots
                .iter()
                .all(ItemStack::is_empty)
        );
        assert!(stage.done("minecraft:story/mine_diamond"));
    });
}

#[test]
fn buying_obsidian_from_a_villager_awards_ice_bucket_challenge() {
    both_drives(|mut stage| {
        let id = stage.client.id;
        let player = stage.player();
        player.inventory.slots[36] = ItemStack::new(items::EMERALD, 3);
        let mut vendor = Entity::by_mob_type(MobType::Villager, player.position());
        vendor.with_mob(|_, mob| {
            mob.villager.offers = Some(vec![MerchantOffer {
                base_cost_a: ItemCost::new(items::EMERALD, 1),
                cost_b: None,
                result: ItemStack::new(items::OBSIDIAN, 1),
                uses: 0,
                max_uses: 3,
                reward_exp: false,
                special_price_diff: 0,
                demand: 0,
                price_multiplier: 0.0,
                xp: 1,
            }]);
            mob.villager.set_trading_player(Some(id.0));
        });
        let region = stage.server.region();
        let uid = region.entities.spawn(vendor);
        region.menus.insert(id, menu::Menu::merchant(7, uid));
        menu::on_select_trade(region, id, 0);
        assert!(!stage.done("minecraft:story/form_obsidian"));
        stage.click(2, ContainerInput::QuickMove);
        assert!(stage.done("minecraft:story/form_obsidian"));
    });
}

/// `/give` 直接触发；带着东西进服的第一刻也触发，老存档里攒下的物品因此补上。
///
/// `/give` fires; so does the first tick after joining with items, which is how items kept in an
/// older save catch up.
#[test]
fn a_command_and_joining_with_items_both_count() {
    both_drives(|mut stage| {
        stage.player().permission_level = 4;
        stage.player().is_op = true;
        stage.server.request(
            &stage.client,
            PlayRequest::ChatCommand {
                command: "give @s minecraft:blaze_rod".to_owned(),
                signed: None,
            },
        );
        stage.server.tick();
        assert!(stage.done("minecraft:nether/obtain_blaze_rod"));

        // 新建的 `ServerPlayer` 还没看过物品栏。
        // A new `ServerPlayer` has not seen its inventory yet.
        stage.player().inventory.slots[36] = ItemStack::new(items::DIAMOND, 1);
        stage.player().trigger_tracking = Default::default();
        assert!(!stage.player().inventory.slots[36].is_empty());
        stage.server.tick();
        assert!(stage.done("minecraft:story/mine_diamond"));
    });
}

/// 站着不动的刻不会把物品栏标成动过，逐格比较也就不会跑。
///
/// Idle ticks do not mark the inventory as touched, so the slots are not compared.
#[test]
fn idle_ticks_leave_the_inventory_untouched() {
    both_drives(|mut stage| {
        stage.player().inventory.slots[36] = ItemStack::new(items::DIAMOND_PICKAXE, 1);
        stage.player().inventory.slots[5] = ItemStack::new(items::DIAMOND_HELMET, 1);
        stage.server.tick();
        let before = stage.player().inventory.slots.borrows;
        for _ in 0..40 {
            stage.server.tick();
        }
        assert_eq!(stage.player().inventory.slots.borrows, before);
    });
}

/// 在附魔台上附魔完成「附魔师」；`/enchant` 不触发（字节码里只有 `EnchantmentMenu` 触发
/// `ENCHANTED_ITEM`）。
///
/// Enchanting at a table completes Enchanter; `/enchant` does not fire it (in the bytecode
/// only `EnchantmentMenu` triggers `ENCHANTED_ITEM`).
#[test]
fn enchanting_at_a_table_completes_enchanter() {
    both_drives(|mut stage| {
        stage.player().inventory.slots[36] = ItemStack::new(items::IRON_SWORD, 1);
        stage.player().inventory.slots[37] = ItemStack::new(items::LAPIS_LAZULI, 3);
        stage.player().experience.level = 30;
        let pos = stage.place(blocks::ENCHANTING_TABLE);
        let id = stage.client.id;
        assert!(menu::station::try_open(stage.server.region(), id, pos));
        // 附魔台菜单：0 是物品、1 是青金石，快捷栏从 29 开始。
        // The table's menu: 0 is the item, 1 the lapis, the hotbar starts at 29.
        stage.click(29, ContainerInput::QuickMove);
        stage.click(30, ContainerInput::QuickMove);
        assert!(!stage.done("minecraft:story/enchant_item"));
        let container_id = stage.server.region().menus[&id].container_id;
        stage.server.request(
            &stage.client,
            PlayRequest::ContainerButtonClick {
                container_id,
                button_id: 0,
            },
        );
        stage.server.tick();
        assert!(stage.done("minecraft:story/enchant_item"));
    });
}
