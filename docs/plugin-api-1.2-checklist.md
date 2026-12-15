# 插件 ABI 1.2 冻结核对表

1.2 已冻结，见[头文件快照](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_2.h)和[当前头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。行为和取消结果见[事件说明](plugin-api.md)。

## 函数表和兼容性

对照 1.1，已有 78 个结构体中仅 `HostTable` 追加字段。其原有 94 个函数指针截至 `player_channel`，以 64 位指针计算，原表 760 字节，新表 808 字节，对齐 8。下表序号从零开始，偏移通式为 `8 + 序号 × 指针大小`。6 项均返回 `Status`，用小写下划线命名，读写入口成对，回调类型在函数表前声明。

| 序号 | 字节偏移 | 入口 | 形参（按顺序） | 可用事件 |
| --- | --- | --- | --- | --- |
| 94 | 760 | `event_blocks` | `BlockPos * out, uint32_t capacity, uint32_t * count` | 51、62、64、69 |
| 95 | 768 | `set_event_blocks` | `const BlockPos * blocks, uint32_t count` | 51、62、64、69 |
| 96 | 776 | `event_amount` | `int32_t * out` | 72、79、82、83、84、89、95、97、101、107、115 |
| 97 | 784 | `set_event_amount` | `int32_t value` | 72、79、82、83、84、89、95、97、101、107、115 |
| 98 | 792 | `event_items` | `Item * out, uint32_t capacity, uint32_t * count` | 81、87、88、92、98、99、100 |
| 99 | 800 | `set_event_items` | `const Item * items, uint32_t count` | 81、87、88、92、98、99、100 |

格列表只能保留已在列表中的不重复格。每次替换的物品列表最多与当前列表等长，每堆 1–99 件，只接受有效的非空气物品。100 仅在 `FISH_CAUGHT_FISH` 提供物品读写。读取列表容量不足时返回 `TOO_OLD` 并回报所需长度。数值范围按事件检查。只有成功的普通监听器能提交编辑。观察监听器只读。

## 事件和布局

逐行核对编号常量、运行时分发表、开发包解码、文档总表、C 字段与 Rust 布局断言。编号常量在头文件中加 `BAMBOO_` 前缀，类型加 `Bamboo` 前缀。所有事件按既有风格用大驼峰命名，字段小写下划线。大小、对齐和字段偏移均以字节计，表内为 64 位目标。

每行省略相同的首字段 `header@0 EventHeader`，占 8 字节，依次为 `size@0 u32`、`kind@4 u16`、`flags@6 u16`。新字段的偏移必须至少为原记录的完整大小，读新字段前检查新记录的完整尺寸。已有内嵌结构、数组元素和函数签名保持固定。需要改变这些布局时增加独立类型或入口。借用数据只能在本次回调内访问。

| 编号 | 常量 | 事件 | 大小 / 对齐 | 字段名@偏移 类型 | 取消和可修改内容 |
| --- | --- | --- | --- | --- | --- |
| 51 | `BLOCK_EXPLODE` | `BlockExplode` | 56 / 8 | `location@8 Location` `power@40 f32` `source_type@44 i32` `source@48 Handle` | 可取消，可缩减格列表 |
| 52 | `PISTON_MOVE` | `PistonMove` | 64 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `direction@28 u8` `extending@29 u8` `moved@32 Bytes` `destroyed@48 Bytes` | 可取消 |
| 53 | `FLUID_FLOW` | `FluidFlow` | 64 / 8 | `dimension@8 Handle` `from@16 BlockPos` `to@28 BlockPos` `direction@40 u8` `previous@48 Handle` `proposed@56 Handle` | 可取消 |
| 54 | `BLOCK_BURN` | `BlockBurn` | 56 / 8 | `dimension@8 Handle` `fire@16 BlockPos` `pos@28 BlockPos` `previous@40 Handle` `proposed@48 Handle` | 可取消 |
| 55 | `FIRE_SPREAD` | `FireSpread` | 56 / 8 | `dimension@8 Handle` `fire@16 BlockPos` `pos@28 BlockPos` `previous@40 Handle` `proposed@48 Handle` | 可取消 |
| 56 | `BLOCK_GROW` | `BlockGrow` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `previous@32 Handle` `proposed@40 Handle` | 可取消 |
| 57 | `BLOCK_SPREAD` | `BlockSpread` | 56 / 8 | `dimension@8 Handle` `source@16 BlockPos` `pos@28 BlockPos` `previous@40 Handle` `proposed@48 Handle` | 可取消 |
| 58 | `LEAVES_DECAY` | `LeavesDecay` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `state@32 Handle` | 可取消 |
| 59 | `BLOCK_FORM` | `BlockForm` | 56 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `previous@32 Handle` `proposed@40 Handle` `entity@48 Handle` | 可取消 |
| 60 | `BLOCK_FADE` | `BlockFade` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `previous@32 Handle` `proposed@40 Handle` | 可取消 |
| 61 | `ENTITY_CHANGE_BLOCK` | `EntityChangeBlock` | 56 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `previous@40 Handle` `proposed@48 Handle` | 可取消 |
| 62 | `BLOCK_FERTILIZE` | `BlockFertilize` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` | 可取消，可缩减格列表 |
| 63 | `MOISTURE_CHANGE` | `MoistureChange` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `previous@32 Handle` `proposed@40 Handle` | 可取消 |
| 64 | `SPONGE_ABSORB` | `SpongeAbsorb` | 32 / 8 | `dimension@8 Handle` `pos@16 BlockPos` | 可取消，可缩减格列表 |
| 65 | `CAULDRON_LEVEL_CHANGE` | `CauldronLevelChange` | 64 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `previous@40 Handle` `proposed@48 Handle` `reason@56 u8` | 可取消 |
| 66 | `BLOCK_TELEPORT` | `BlockTeleport` | 48 / 8 | `dimension@8 Handle` `from@16 BlockPos` `to@28 BlockPos` `state@40 Handle` | 可取消 |
| 67 | `BLOCK_IGNITE` | `BlockIgnite` | 64 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `previous@40 Handle` `proposed@48 Handle` `cause@56 u8` | 可取消 |
| 68 | `TNT_PRIME` | `TntPrime` | 40 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `cause@36 u8` | 可取消 |
| 69 | `STRUCTURE_GROW` | `StructureGrow` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `previous@40 Handle` `bonemeal@48 u8` | 可取消，可缩减格列表 |
| 70 | `FLUID_LEVEL_CHANGE` | `FluidLevelChange` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `previous@32 Handle` `proposed@40 Handle` | 可取消 |
| 71 | `BLOCK_DISPENSE` | `BlockDispense` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `item@28 i32` `count@32 i32` `slot@36 u8` `direction@37 u8` `dropper@38 u8` | 可取消 |
| 72 | `FURNACE_BURN` | `FurnaceBurn` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `fuel@28 i32` `burn_time@32 i32` `station@36 u8` | 可取消，可改燃烧刻数 |
| 73 | `BLOCK_COOK` | `BlockCook` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `source@28 i32` `result@32 i32` `count@36 i32` `station@40 u8` `slot@41 u8` | 可取消 |
| 74 | `BREW` | `Brew` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `ingredient@28 i32` `fuel@32 i32` | 可取消 |
| 75 | `INVENTORY_MOVE_ITEM` | `InventoryMoveItem` | 72 / 8 | `dimension@8 Handle` `from@16 BlockPos` `to@28 BlockPos` `from_entity@40 Handle` `to_entity@48 Handle` `item@56 i32` `count@60 i32` `source_initiated@64 u8` | 可取消 |
| 76 | `NOTE_PLAY` | `NotePlay` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `instrument@36 u8` `note@37 u8` | 可取消 |
| 77 | `BELL_RING` | `BellRing` | 40 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `direction@36 u8` | 可取消 |
| 78 | `BLOCK_RECEIVE_GAME_EVENT` | `BlockReceiveGameEvent` | 72 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `x@40 f64` `y@48 f64` `z@56 f64` `game_event@64 u8` | 可取消 |
| 79 | `BLOCK_EXP` | `BlockExp` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `state@32 Handle` `experience@40 i32` | 不可取消，可改经验 |
| 80 | `PORTAL_CREATE` | `PortalCreate` | 56 / 8 | `entity@8 Handle` `dimension@16 Handle` `min@24 BlockPos` `max@36 BlockPos` `reason@48 u8` | 可取消 |
| 81 | `BLOCK_DROP_ITEM` | `BlockDropItem` | 64 / 8 | `player@8 Handle` `entity@16 Handle` `dimension@24 Handle` `pos@32 BlockPos` `state@48 Handle` `cause@56 u8` | 不可取消，可改物品列表 |
| 82 | `COOK_START` | `CookStart` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `station@28 u8` `item@32 i32` `total@36 i32` | 不可取消，可改总刻数 |
| 83 | `FURNACE_EXTRACT` | `FurnaceExtract` | 48 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `station@36 u8` `experience@40 i32` | 不可取消，可改经验 |
| 84 | `BREWING_FUEL` | `BrewingFuel` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `fuel@28 i32` `uses@32 i32` | 可取消，可改补充次数 |
| 85 | `INVENTORY_PICKUP_ITEM` | `InventoryPickupItem` | 56 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `cart@32 Handle` `item_entity@40 Handle` `item@48 i32` `count@52 i32` | 可取消 |
| 86 | `BLOCK_DISPENSE_ARMOR` | `BlockDispenseArmor` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `entity@32 Handle` `item@40 i32` `slot@44 u8` | 可取消 |
| 87 | `BLOCK_SHEAR_ENTITY` | `BlockShearEntity` | 48 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `entity@32 Handle` `tool@40 i32` | 可取消，可改物品列表 |
| 88 | `CRAFTER_CRAFT` | `CrafterCraft` | 40 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `item@28 i32` `count@32 i32` | 可取消，可改物品列表 |
| 89 | `COMPOST_ITEM` | `CompostItem` | 48 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `item@36 i32` `layers@40 i32` | 可取消，可改堆肥层数 |
| 90 | `SPAWNER_SPAWN` | `SpawnerSpawn` | 88 / 8 | `dimension@8 Handle` `pos@16 BlockPos` `entity@32 Handle` `entity_type@40 i32` `location@48 Location` `trial@80 u8` | 可取消 |
| 91 | `BEACON_EFFECT` | `BeaconEffect` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `effect@36 i32` `amplifier@40 i32` `duration@44 i32` `primary@48 u8` | 可取消 |
| 92 | `BLOCK_DISPENSE_LOOT` | `BlockDispenseLoot` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `trial@36 u8` | 可取消，可改物品列表 |
| 93 | `VAULT_CHANGE_STATE` | `VaultChangeState` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `from@36 u8` `to@37 u8` | 可取消 |
| 94 | `ENTITY_RECEIVE_GAME_EVENT` | `EntityReceiveGameEvent` | 72 / 8 | `entity@8 Handle` `dimension@16 Handle` `source_entity@24 Handle` `event@32 u8` `location@40 Location` | 可取消 |
| 95 | `BLOCK_DAMAGE` | `BlockDamage` | 64 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `state@40 Handle` `face@48 u8` `item@52 i32` `insta_break@56 u8` | 可取消，可改瞬间挖掘标志 |
| 96 | `BLOCK_DAMAGE_ABORT` | `BlockDamageAbort` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `state@40 Handle` `item@48 i32` | 只读 |
| 97 | `BLOCK_CAN_BUILD` | `BlockCanBuild` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `state@40 Handle` `buildable@48 u8` | 不可取消，可改允许放置标志 |
| 98 | `PLAYER_HARVEST_BLOCK` | `PlayerHarvestBlock` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `state@40 Handle` `hand@48 u8` | 可取消，可改物品列表 |
| 99 | `PLAYER_SHEAR_ENTITY` | `PlayerShearEntity` | 40 / 8 | `player@8 Handle` `entity@16 Handle` `dimension@24 Handle` `tool@32 i32` `hand@36 u8` | 可取消，可改物品列表 |
| 100 | `PLAYER_FISH` | `PlayerFish` | 48 / 8 | `player@8 Handle` `hook@16 Handle` `caught@24 Handle` `dimension@32 Handle` `state@40 u8` `hand@41 u8` | 鱼跑掉只读，其余可取消，钓获时可改物品列表 |
| 101 | `PLAYER_BED_ENTER` | `PlayerBedEnter` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `result@36 u8` | 可取消，可改入睡标志 |
| 102 | `PLAYER_BED_LEAVE` | `PlayerBedLeave` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `forced@36 u8` | 只读 |
| 103 | `EXPLOSION_PRIME` | `ExplosionPrime` | 64 / 8 | `source@8 Handle` `source_type@16 i32` `location@24 Location` `power@56 f32` `fire@60 u8` | 可取消 |
| 104 | `ENTITY_PORTAL` | `EntityPortal` | 72 / 8 | `entity@8 Handle` `entity_type@16 i32` `location@24 Location` `to@56 Handle` `portal@64 u8` | 可取消 |
| 105 | `PLAYER_TOGGLE` | `PlayerToggle` | 24 / 8 | `player@8 Handle` `toggle@16 u8` `state@17 u8` | 可取消 |
| 106 | `PLAYER_SWAP_HANDS` | `PlayerSwapHands` | 32 / 8 | `player@8 Handle` `main_hand@16 i32` `main_count@20 i32` `off_hand@24 i32` `off_count@28 i32` | 可取消 |
| 107 | `PLAYER_ITEM_DAMAGE` | `PlayerItemDamage` | 32 / 8 | `player@8 Handle` `item@16 i32` `hand@20 u8` `original@24 i32` | 可取消，可改耐久扣减量 |
| 108 | `PLAYER_ITEM_BREAK` | `PlayerItemBreak` | 24 / 8 | `player@8 Handle` `item@16 i32` `hand@20 u8` | 只读 |
| 109 | `ENTITY_PICKUP_ITEM` | `EntityPickupItem` | 88 / 8 | `subject@8 EntitySubject` `item@72 Handle` `item_id@80 i32` `count@84 i32` | 可取消 |
| 110 | `ENTITY_TELEPORT` | `EntityTeleport` | 104 / 8 | `subject@8 EntitySubject` `to@72 Location` | 可取消 |
| 111 | `ENTITY_COMBUST` | `EntityCombust` | 88 / 8 | `subject@8 EntitySubject` `combuster@72 Handle` `ticks@80 i32` `cause@84 u8` | 可取消 |
| 112 | `ITEM_DESPAWN` | `ItemDespawn` | 80 / 8 | `subject@8 EntitySubject` `item_id@72 i32` `count@76 i32` | 可取消 |
| 113 | `ITEM_MERGE` | `ItemMerge` | 96 / 8 | `subject@8 EntitySubject` `target@72 Handle` `item_id@80 i32` `count@84 i32` `target_count@88 i32` | 可取消 |
| 114 | `ENTITY_RESURRECT` | `EntityResurrect` | 88 / 8 | `subject@8 EntitySubject` `player@72 Handle` `item_id@80 i32` `hand@84 u8` | 可取消，无保护时初始取消，可解除 |
| 115 | `PLAYER_ITEM_MEND` | `PlayerItemMend` | 40 / 8 | `player@8 Handle` `orb@16 Handle` `item@24 i32` `experience@28 i32` `original@32 i32` `slot@36 u8` | 可取消，可改实际修补量 |
| 116 | `INVENTORY_CREATIVE` | `InventoryCreative` | 32 / 8 | `player@8 Handle` `slot@16 i32` `item@20 i32` `count@24 i32` | 可取消 |
| 117 | `PLAYER_ANIMATION` | `PlayerAnimation` | 24 / 8 | `player@8 Handle` `item@16 i32` `hand@20 u8` | 可取消 |
| 118 | `ENCHANT_ITEM` | `EnchantItem` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `item@36 i32` `button@40 i32` `required_level@44 i32` `enchantments@48 i32` | 可取消 |
| 119 | `TRADE_SELECT` | `TradeSelect` | 40 / 8 | `player@8 Handle` `merchant@16 Handle` `index@24 i32` `item@28 i32` `count@32 i32` | 可取消 |
| 120 | `PLAYER_TRADE` | `PlayerTrade` | 56 / 8 | `player@8 Handle` `merchant@16 Handle` `index@24 i32` `item@28 i32` `count@32 i32` `cost_a@36 i32` `count_a@40 i32` `cost_b@44 i32` `count_b@48 i32` `uses@52 i32` | 可取消 |
| 121 | `STONECUTTER_SELECT` | `StonecutterSelect` | 64 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `index@36 i32` `item@40 i32` `recipe@48 Str` | 可取消 |
| 122 | `LOOM_SELECT` | `LoomSelect` | 56 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `index@36 i32` `pattern@40 i32` `banner@44 i32` `dye@48 i32` | 可取消 |
| 123 | `PREPARE_RESULT` | `PrepareResult` | 64 / 8 | `player@8 Handle` `container@16 i32` `menu_type@20 i32` `slot@24 i32` `item@28 i32` `count@32 i32` `cost@36 i32` `addition@40 i32` `map_id@44 i32` `recipe@48 Str` | 可取消 |
| 124 | `RECIPE_DISCOVER` | `RecipeDiscover` | 32 / 8 | `player@8 Handle` `recipe@16 Str` | 可取消 |
| 125 | `RECIPE_BOOK_CLICK` | `RecipeBookClick` | 48 / 8 | `player@8 Handle` `container@16 i32` `display@20 i32` `recipe@24 Str` `use_max_items@40 u8` | 可取消 |
| 126 | `PREPARE_ENCHANT` | `PrepareEnchant` | 80 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `item@36 i32` `cost_0@40 i32` `cost_1@44 i32` `cost_2@48 i32` `clue_0@52 i32` `clue_1@56 i32` `clue_2@60 i32` `level_0@64 i32` `level_1@68 i32` `level_2@72 i32` | 可取消 |
| 127 | `LECTERN_TAKE` | `LecternTake` | 48 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `item@36 i32` `page@40 i32` | 可取消 |
| 128 | `BOOK_EDIT` | `BookEdit` | 56 / 8 | `player@8 Handle` `slot@16 i32` `signing@20 u8` `title@24 Str` `pages@40 *const Str` `count@48 usize` | 可取消 |
| 129 | `PLAYER_MOVE` | `PlayerMove` | 104 / 8 | `player@8 Handle` `from@16 Location` `to@48 Location` `from_yaw@80 f32` `from_pitch@84 f32` `yaw@88 f32` `pitch@92 f32` `on_ground@96 u8` | 可取消 |
| 130 | `INVENTORY_SEARCH` | `InventorySearch` | 64 / 8 | `dimension@8 Handle` `origin@16 BlockPos` `target@28 BlockPos` `cart@40 Handle` `container@48 Handle` `found@56 u8` `pull@57 u8` `dropper@58 u8` | 可取消 |
| 131 | `CLIENT_OPTIONS` | `ClientOptions` | 48 / 8 | `player@8 Handle` `language@16 Str` `view_distance@32 i32` `chat_visibility@36 u8` `chat_colors@37 u8` `model_customisation@38 u8` `main_hand@39 u8` `text_filtering@40 u8` `allows_listing@41 u8` `particle_status@42 u8` | 只读 |
| 132 | `LOCALE_CHANGE` | `LocaleChange` | 48 / 8 | `player@8 Handle` `previous@16 Str` `language@32 Str` | 只读 |
| 133 | `RESOURCE_PACK_STATUS` | `ResourcePackStatus` | 40 / 8 | `player@8 Handle` `pack@16 Uuid` `action@32 u8` | 只读 |
| 134 | `PLAYER_INPUT` | `PlayerInput` | 24 / 8 | `player@8 Handle` `previous@16 u8` `flags@17 u8` | 只读 |
| 135 | `PLAYER_JUMP` | `PlayerJump` | 80 / 8 | `player@8 Handle` `from@16 Location` `to@48 Location` | 可取消 |
| 136 | `PLAYER_KICK` | `PlayerKick` | 32 / 8 | `player@8 Handle` `reason@16 Bytes` | 只读 |
| 137 | `ADVANCEMENT_CRITERION` | `AdvancementCriterion` | 48 / 8 | `player@8 Handle` `advancement@16 Str` `criterion@32 Str` | 可取消 |
| 138 | `ADVANCEMENT_DONE` | `AdvancementDone` | 32 / 8 | `player@8 Handle` `advancement@16 Str` | 只读 |
| 139 | `PLAYER_OPEN_SIGN` | `PlayerOpenSign` | 40 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `side@36 u8` | 可取消 |
| 140 | `PLAYER_ITEM_COOLDOWN` | `PlayerItemCooldown` | 40 / 8 | `player@8 Handle` `item@16 i32` `ticks@20 i32` `group@24 Str` | 可取消 |
| 141 | `PLAYER_LEASH_ENTITY` | `PlayerLeashEntity` | 40 / 8 | `player@8 Handle` `entity@16 Handle` `holder@24 Handle` `dimension@32 Handle` | 可取消 |
| 142 | `PLAYER_UNLEASH_ENTITY` | `PlayerUnleashEntity` | 40 / 8 | `player@8 Handle` `entity@16 Handle` `holder@24 Handle` `dimension@32 Handle` | 可取消 |
| 143 | `ENTITY_UNLEASH` | `EntityUnleash` | 88 / 8 | `subject@8 EntitySubject` `holder@72 Handle` `reason@80 u8` | 只读 |
| 144 | `ENTITY_POTION_EFFECT` | `EntityPotionEffect` | 104 / 8 | `subject@8 EntitySubject` `previous@72 MobEffect` `proposed@84 MobEffect` `action@96 u8` | 可取消 |
| 145 | `ENTITY_KNOCKBACK` | `EntityKnockback` | 104 / 8 | `subject@8 EntitySubject` `strength@72 f64` `x@80 f64` `y@88 f64` `z@96 f64` | 可取消 |
| 146 | `ENTITY_DROP_ITEM` | `EntityDropItem` | 80 / 8 | `subject@8 EntitySubject` `item_id@72 i32` `count@76 i32` | 可取消 |
| 147 | `ENTITY_TOGGLE_GLIDE` | `EntityToggleGlide` | 80 / 8 | `subject@8 EntitySubject` `enabled@72 u8` | 可取消 |
| 148 | `ENTITY_TOGGLE_SWIM` | `EntityToggleSwim` | 80 / 8 | `subject@8 EntitySubject` `enabled@72 u8` | 可取消 |
| 149 | `ENTITY_INTERACT` | `EntityInteract` | 48 / 8 | `entity@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `state@40 Handle` | 可取消 |
| 150 | `PLAYER_ITEM_FRAME_CHANGE` | `PlayerItemFrameChange` | 32 / 8 | `player@8 Handle` `frame@16 Handle` `item_id@24 i32` `action@28 u8` | 可取消 |
| 151 | `PLAYER_NAME_ENTITY` | `PlayerNameEntity` | 40 / 8 | `player@8 Handle` `entity@16 Handle` `name@24 Str` | 可取消 |
| 152 | `PLAYER_RIPTIDE` | `PlayerRiptide` | 24 / 8 | `player@8 Handle` `hand@16 u8` `strength@20 f32` | 可取消 |
| 153 | `PLAYER_ELYTRA_BOOST` | `PlayerElytraBoost` | 24 / 8 | `player@8 Handle` `hand@16 u8` `count@20 i32` | 可取消 |
| 154 | `PLAYER_ARMOR_CHANGE` | `PlayerArmorChange` | 32 / 8 | `player@8 Handle` `slot@16 u8` `previous@20 i32` `current@24 i32` | 只读 |
| 155 | `PLAYER_SET_SPAWN` | `PlayerSetSpawn` | 48 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `yaw@36 f32` `pitch@40 f32` `cause@44 u8` `forced@45 u8` | 可取消 |
| 156 | `PLAYER_STOP_USING_ITEM` | `PlayerStopUsingItem` | 32 / 8 | `player@8 Handle` `hand@16 u8` `item_id@20 i32` `ticks@24 i32` | 只读 |
| 157 | `POTION_SPLASH` | `PotionSplash` | 88 / 8 | `subject@8 EntitySubject` `owner@72 Handle` `potion@80 i32` | 可取消 |
| 158 | `LINGERING_POTION_SPLASH` | `LingeringPotionSplash` | 88 / 8 | `subject@8 EntitySubject` `owner@72 Handle` `potion@80 i32` | 可取消 |
| 159 | `AREA_EFFECT_CLOUD_APPLY` | `AreaEffectCloudApply` | 88 / 8 | `subject@8 EntitySubject` `target@72 Handle` `radius@80 f32` | 可取消 |
| 160 | `EXP_BOTTLE` | `ExpBottle` | 80 / 8 | `subject@8 EntitySubject` `experience@72 i32` | 可取消 |
| 161 | `FIREWORK_EXPLODE` | `FireworkExplode` | 80 / 8 | `subject@8 EntitySubject` `owner@72 Handle` | 可取消 |
| 162 | `ENTITY_PLACE` | `EntityPlace` | 56 / 8 | `player@8 Handle` `location@16 Location` `entity_type@48 i32` | 可取消 |
| 163 | `SHEEP_DYE_WOOL` | `SheepDyeWool` | 88 / 8 | `subject@8 EntitySubject` `player@72 Handle` `previous@80 i32` `proposed@84 i32` | 可取消 |
| 164 | `SHEEP_REGROW_WOOL` | `SheepRegrowWool` | 72 / 8 | `subject@8 EntitySubject` | 可取消 |
| 165 | `SLIME_SPLIT` | `SlimeSplit` | 80 / 8 | `subject@8 EntitySubject` `size@72 i32` `count@76 i32` | 可取消 |
| 166 | `CREEPER_POWER` | `CreeperPower` | 80 / 8 | `subject@8 EntitySubject` `bolt@72 Handle` | 可取消 |
| 167 | `PIG_ZAP` | `PigZap` | 80 / 8 | `subject@8 EntitySubject` `bolt@72 Handle` | 可取消 |
| 168 | `STRIDER_TEMPERATURE_CHANGE` | `StriderTemperatureChange` | 80 / 8 | `subject@8 EntitySubject` `cold@72 u8` | 可取消 |
| 169 | `BAT_TOGGLE_SLEEP` | `BatToggleSleep` | 80 / 8 | `subject@8 EntitySubject` `resting@72 u8` | 可取消 |
| 170 | `PIGLIN_BARTER` | `PiglinBarter` | 80 / 8 | `subject@8 EntitySubject` `stacks@72 i32` | 可取消 |
| 171 | `VILLAGER_CAREER_CHANGE` | `VillagerCareerChange` | 80 / 8 | `subject@8 EntitySubject` `previous@72 i32` `proposed@76 i32` | 可取消 |
| 172 | `VILLAGER_ACQUIRE_TRADE` | `VillagerAcquireTrade` | 96 / 8 | `subject@8 EntitySubject` `cost@72 i32` `result@76 i32` `count@80 i32` `uses@84 i32` `max_uses@88 i32` | 可取消 |
| 173 | `VILLAGER_REPLENISH_TRADE` | `VillagerReplenishTrade` | 96 / 8 | `subject@8 EntitySubject` `cost@72 i32` `result@76 i32` `count@80 i32` `uses@84 i32` `max_uses@88 i32` | 可取消 |
| 174 | `HORSE_JUMP` | `HorseJump` | 88 / 8 | `subject@8 EntitySubject` `rider@72 Handle` `scale@80 i32` | 可取消 |
| 175 | `ENTITY_ENTER_LOVE_MODE` | `EntityEnterLoveMode` | 88 / 8 | `subject@8 EntitySubject` `player@72 Handle` `ticks@80 i32` | 可取消 |
| 176 | `ENTITY_SPELL_CAST` | `EntitySpellCast` | 80 / 8 | `subject@8 EntitySubject` `spell@72 i32` | 可取消 |
| 177 | `PLAYER_CHANGED_MAIN_HAND` | `PlayerChangedMainHand` | 24 / 8 | `player@8 Handle` `previous@16 u8` `current@17 u8` | 只读 |
| 178 | `PLAYER_READY_ARROW` | `PlayerReadyArrow` | 32 / 8 | `player@8 Handle` `hand@16 u8` `weapon@20 i32` `ammo@24 i32` `count@28 i32` | 可取消 |
| 179 | `PLAYER_VELOCITY` | `PlayerVelocity` | 40 / 8 | `player@8 Handle` `x@16 f64` `y@24 f64` `z@32 f64` | 可取消 |
| 180 | `PLAYER_FLOWER_POT_MANIPULATE` | `PlayerFlowerPotManipulate` | 64 / 8 | `player@8 Handle` `dimension@16 Handle` `pos@24 BlockPos` `previous@40 Handle` `current@48 Handle` `planting@56 u8` | 可取消 |

## 监听位

事件编号仍为 `u16`。宿主低 128 位沿用原字段，高 128 位放在两个内联 64 位字中。登记结束后生成，建岛和拆岛时复制。已知编号的未监听检查只读命中的字，不分配、不加锁。动态编号按范围选字，超过 255 返回假。这些位不进入插件 ABI。精确驱动掩码分为低区和从 128 起算的高区，登记和测试空监听器均使用这两个常量。

## 冻结结果

1.2 保留核对时的布局，事件截至 180。未发现需要改名、调序或改宽度的字段。1.0、1.1、1.2 的前缀检查均通过。C 和 C++ 均可直接包含生成的头文件。

### 命名、布局和扩展边界

- 6 个新增入口的声明顺序、名称、类型、偏移及开发包方法一致。64 位宿主的下一项从偏移 808 开始。宿主表先查尺寸再查所需小版本。旧版插件可继续使用原前缀。
- 51–180 共 130 种事件。核对了常量、分发表、解码分支和文档。按 64 位目标逐项复算 711 个字段（含 130 个共同前缀）的自然对齐和偏移，均与头文件和布局断言相符。事件大小为 24–104 字节，对齐均为 8。
- 以下是末字段结束到记录末尾的填充，**可直接复用的字节数均为 0**。把新字段塞入尾部填充可能使新旧 `size` 相同，读取方无法区分。将来追加时须保留整个旧记录作为前缀，让新 `size` 严格增大，解码按最小完整尺寸检查。嵌入的值类型和数组元素不单独扩长。

| 尾部填充字节 | 记录数 | 编号 |
| ---: | ---: | --- |
| 0 | 49 | 51、52、53、54、55、56、57、58、59、60、61、63、66、70、82、85、94、106、109、110、112、120、121、123、124、128、132、135、136、137、138、140、141、142、145、146、149、151、152、153、161、163、164、165、166、167、171、178、179 |
| 1 | 1 | 71 |
| 2 | 3 | 76、93、155 |
| 3 | 16 | 68、72、77、86、92、99、101、102、103、108、111、114、115、117、139、150 |
| 4 | 31 | 62、64、74、79、83、84、87、88、89、96、107、113、116、118、119、122、126、127、154、156、157、158、159、160、162、170、172、173、174、175、176 |
| 5 | 2 | 130、131 |
| 6 | 5 | 73、100、105、134、177 |
| 7 | 23 | 65、67、69、75、78、80、81、90、91、95、97、98、104、125、129、133、143、144、147、148、168、169、180 |

52、121、123–125、128、131–132、136–138、140、151 共 13 种记录借用文本、字节或数组。借用仅在当前回调内有效。128 的 `pages` 是只读 `Str` 数组，`count` 使用指针宽度。更改计数宽度会改变跨语言声明，在部分目标上还会改变布局，建议维持原类型。

### 取消与写入口

| 权限 | 数量 | 编号和约束 |
| --- | ---: | --- |
| 只读通知 | 13 | 96、102、108、131–134、136、138、143、154、156、177。不能取消，也不提供三组编辑入口 |
| 不可取消，可改结果 | 5 | 79、82、83、97 只改数值，81 只改物品列表 |
| 按状态决定 | 1 | 100 的 `FISH_FAILED_ATTEMPT` 只读。其余状态可取消，只有 `FISH_CAUGHT_FISH` 可读写物品 |
| 可取消 | 111 | 其余编号。114 无保护时初始取消，普通监听器可解除 |

逐项核对了 4 种格列表、11 种数值、7 种物品列表的实际分发入口，范围见[可编辑的事件数据](plugin-api.md#可编辑的事件数据)。取消权限取自原记录，每个回调获得独立副本。改写副本里的状态、事件编号或普通字段不会改变权限或传给下一个监听器。观察监听器和失败回调即使暂存了修改，也不会提交。只读约束适用于本次事件，其他宿主调用仍按各自上下文授权。

### 冻结时的处理与影响

1. 已统一物品列表和数值入口说明。100 的非钓获状态不再接受空列表读写，统一返回 `UNAVAILABLE`。依赖旧空列表成功返回的插件应先检查钓鱼状态。此次修正没有改变编号、结构、函数签名或无监听路径。
2. 已用最终生成的头文件冻结 1.2。[前缀测试](../crates/mc-bamboo-plugin-abi/tests/header.rs)按各版原有字段的对齐还原旧记录的完整大小，拒绝复用尾部填充。检查只在测试中运行，未增加占位字段。
3. 181–255 还可登记 75 种事件。岛内方块监听另剩 63 位，两套位表均不跨 ABI。本轮没有需要提前扩位或调整布局的项目。
