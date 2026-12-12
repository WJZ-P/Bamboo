# 插件 ABI 1.2 冻结前核对表

本表记录本分支交回时的 1.2，尚未冻结。以[生成的头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)为准，行为和取消结果见[事件说明](plugin-api.md)。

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

格列表只能保留已在列表中的不重复格。物品列表不能超过原有长度，每堆 1–99 件，有效物品且排除空气。读取列表容量不足时返回 `TOO_OLD` 并回报所需长度。数值范围按事件检查。只有成功的普通监听器能提交编辑。观察监听器只读。

## 事件和布局

逐行核对编号常量、运行时分发表、开发包解码、文档总表、C 字段与 Rust 布局断言。编号常量在头文件中加 `BAMBOO_` 前缀，类型加 `Bamboo` 前缀。所有事件按既有风格用大驼峰命名，字段小写下划线。大小、对齐和字段偏移均以字节计，表内为 64 位目标。

每行省略相同的首字段 `header@0 EventHeader`，占 8 字节，依次为 `size@0 u32`、`kind@4 u16`、`flags@6 u16`。扩展限于记录尾部，读新字段前检查完整尺寸。已有内嵌结构、数组元素和函数签名保持固定。需要改变这些布局时增加独立类型或入口。借用数据只能在本次回调内访问。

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
