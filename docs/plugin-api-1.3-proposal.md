# 插件 API 1.3 提案

> 本文保留最初的调研和签名草案。已落地部分见[1.3 开发版接口](plugin-api-1.3.md)。原始基线为 `f7cb62e38`，26.3、协议 777。本文的签名、上限、编号及工期都是草案。调研时的契约为 1.2。

## 1. 建议先让作者做成四件事

1. **做一个不会复制物品的商店。** 让作者按注册名找物品、展示只读菜单、校验成交用的完整物品、一次提交多格变更。余额与背包跨系统结算仍需作者做幂等处理。
2. **做一个能跟随玩家的副本。** 提供在线名单、本岛范围搜索、归属查询、可取消的重复任务。玩家传送就跟随 UUID，岛拆合就让作者明确知道旧任务何时失效。
3. **做一张跨岛地图。** 按需取有顺序、有时间戳的局部快照，离岛后继续读副本。地图上能分辨暂缺和过期区域，全服无需等最慢的岛。
4. **让组件也能完成同一套流程。** 补齐常用的查询和物品编解码，逐个 guest 控制资源。现有组件能听到 178 种事件，却只能调用 45 个原生表入口。

建议 1.3 **先做 A 批，单独验收后决定是否纳入 B 批**。C 批做原型，未过门槛不分配稳定编号。菜单先支持展示和按钮，地图第一步只做单岛取样。详见[分批签名](#5-分批签名与验收边界)。性能硬约束贯穿各批：空路径不建索引、不复制、不测时、不额外加锁。订阅后也不能关闭实体并行，不增全服等待、不加服务端配置、不做兼容层。

### 调研范围与证据

- 原生基准是 [1.2 头文件快照](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_2.h)、[契约](../crates/mc-bamboo-plugin-abi/src/contract.rs)、[取消规则及并行掩码](../crates/mc-bamboo-plugin-abi/src/lib.rs)、[运行时分发](../crates/mc-bamboo-plugin/src/runtime.rs)、[游戏上下文](../crates/mc-bamboo-game/src/plugin/context.rs)和 [Rust SDK](../crates/bamboo-plugin/src/lib.rs)。具体载荷见[使用说明](plugin-api.md)和[冻结核对表](plugin-api-1.2-checklist.md)。
- 组件以 [1.2.0 WIT](../plugins/wasm-host/wit/1.2.0/plugin.wit)、[生成规则](../plugins/wasm-host/wit/generate.py)、[实际登记与分发](../plugins/wasm-host/host/src/host.rs)和[导入实现](../plugins/wasm-host/host/src/imports.rs)为准。按函数名及实际映射计数，SDK 便利方法不重复计数。
- 对照用本机 26.3 源码。Paper `63e41db999`，下文类名相对 `paper-api/src/main/java`，主要在 `org.bukkit`、`io.papermc.paper`、`com.destroystokyo.paper`。Folia `7337820366`，检查 `README.md`、`folia-api/paper-patches/features/0001–0004` 及服务端区域线程补丁。它锁定的 Paper `5184e9c080` 与本机 Paper 不同，本机缺该上游对象。下文区分公共声明、Folia 明示的能力和限制，未对两个发行版逐方法运行验证。
- “独有”仅指在上述公开插件 API 中未找到**同等约束及结果**。不推论内部实现、第三方扩展或自改服务端做不到。优先级由能否独立完成常见玩法、复用面及替代路线的风险评估，无安装量统计。

## 2. 1.2 全量盘点

### 2.1 执行位置和权限

[线程设计](design.md)和[多区域推进](multi-region-tick-design.md)中的岛是状态所有者。齐步时由主控持岛，分离或混合时可以由岛线程持岛，主控也能临时借停放岛。**在岛线程上收到事件不保证能访问整个岛**。下表的字母同时标记执行位置及可借范围。

| 记号 | 线程和上下文 | 可同步操作 |
|---|---|---|
| L | 原生装载调用线程 | 日志、登记、读取插件目录。未借世界 |
| G | 主控，全局上下文 | 全局快照、提交效果、排任务。没有同步岛访问 |
| M | 主控借相关岛 | 下文 M 按完整岛处理，仍遵守借用范围 |
| I | 持岛线程，完整岛 | 本岛已加载方块、玩家、实体和容器。I 也包含 M 这种执行方式 |
| P | 处理该玩家的持岛线程，只借主体 | 本人资料，不能取完整背包或直接改世界。传送、离场等也可能在主控持岛时发生 |
| B | 持岛线程，方块逻辑内 | 只读本岛已加载方块，可用本事件列出的编辑器 |
| W | 持岛线程，放置或桶 | 方块读写、世界提供的玩家视图，无完整玩家或容器 |
| E | 持岛线程，实体桥 | 事件值及当前实体主体快照，无活行和任意世界访问。计算助手不执行插件 |
| IG | 持岛线程，使用全局上下文 | 区块通知有岛号和区块代数，权限同 G |
| X | 主控，等所有相关岛停放后独占 | 世界命令和独占任务可访问全服已加载状态。已有昂贵路径，新增能力不依赖它 |
| N / A / S | 网络检查工作线程 / 插件后台工作线程 / 该原生插件的补全线程 | N 与 A 无世界借用，可投递限定续作。S 只有传入快照和补全输出 |
| H | 有效的游戏回调，包括 G、M、I、P、B、W、E、IG、X | 表示共有能力，具体对象仍校验范围、阶段和租约。L、N、A、S 不在内 |

跨岛全局效果由主控应用，按时交回通常最晚下一刻生效，慢岛等实际交回，判死后未交回的效果丢弃。回调内读快照不保证读到刚提交的值。原生插件可被多个岛同时调用。租约撤销及回调返回使借用失效。

### 2.2 全部事件

原生 `0–180` 连续 **181** 种，1.0 有 47 种，1.1 增 4 种，1.2 增 130 种。按 `cancellable` 统计有 **149** 种允许取消（含两种按实例判断），**32** 种不可取消，其中 5 种仍可编辑。组件导出 **178** 种。以下每行按编号连续对应，同行权限相同或在末列注明例外。

- “可”表示普通监听器可设置或清除取消位，其他字段为值拷贝。取消只影响当前动作，不保证撤销其前置副作用。“否”表示忽略取消位。修改列的“无”只针对事件本身。
- `LOWEST → LOW → NORMAL → HIGH → HIGHEST → MONITOR`，同级按装载序、登记序。可跳过已取消事件。只提交成功的普通监听器的标志或专用编辑，观察者不能提交事件修改。观察者仍需遵守宿主调用本身的权限。
- WIT 每种事件有独立的 `on-事件(event, flags, user) -> s32`，取消位在返回值中，负值表示失败。“有”含列出的编辑能力，只有聊天格式另有差异。个别判定以分发表为准，例如 136、138、143、154、156、177 均只读。

| 编号 | 原生事件名（依次） | 位置 | 取消 | 可改内容或限制 | WASM |
|---|---|---|---|---|---|
| 0–1 | `PlayerJoin`、`PlayerQuit` | M | 否 | 无 | 有 |
| 2 | `PlayerChat` | M | 可 | 系统消息替换、注册或内联聊天类型装饰 | 有，仅取消 |
| 3 | `PlayerCommand` | M | 可 | 无 | 有 |
| 4 | `BlockBreak` | I | 可 | 无 | 有 |
| 5–7 | `BlockPlace`、`BucketFill`、`BucketEmpty` | W | 可 | 无 | 有 |
| 8–11 | `UseBlock`、`UseAir`、`UseEntity`、`SignEdit` | I | 可 | 无 | 有 |
| 12–15 | `MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension` | P | 可 | 无，目标不可改 | 有 |
| 16 | `PlayerRespawn` | I | 否 | 无，落地后 | 有 |
| 17 | `ChangeGameMode` | P | 可 | 无 | 有 |
| 18 | `PlayerDeath` | P | 否 | 无 | 有 |
| 19–21 | `PlayerHurt`、`FoodChange`、`ExperienceChange` | P | 可 | 无，19 的伤害量不可改 | 有 |
| 22–23 | `InventoryClick`、`ContainerOpen` | I | 可 | 无 | 有 |
| 24 | `ContainerClose` | P | 否 | 无 | 有 |
| 25–26 | `ItemDrop`、`ItemPickup` | P | 可 | 无 | 有 |
| 27 | `EntitySpawn` | E | 可 | 无 | 有 |
| 28 | `EntityRemove` | E | 否 | 无 | 有 |
| 29 | `EntityHurt` | E | 可 | 无，伤害量不可改 | 有 |
| 30 | `EntityDeath` | E | 否 | 无 | 有 |
| 31 | `PlayerAttackEntity` | I/E | 可 | 主攻击 I，横扫次目标 E，无字段编辑 | 有 |
| 32–33 | `ChunkDelivered`、`ChunkReclaimed` | IG | 否 | 无，下次开刻 | 有 |
| 34–37 | `WeatherChange`、`TimeJump`、`WorldSave`、`DatapackReload` | G | 否 | 无，36 是开始存盘，37 是成功换代 | 有 |
| 38–41 | `HeldSlotChange`、`ItemConsume`、`InventoryDrag`、`CraftResult` | P | 可 | 无 | 有 |
| 42–45 | `EntityTame`、`EntityBreed`、`ProjectileHit`、`TargetChange` | E | 可 | 无 | 有 |
| 46 | `EntityRide` | E | 条件 | 由 can_cancel 决定，强制操作只读 | 有 |
| 47 | `ConsoleCommand` | G | 可 | 无，仅本地控制台 | 有 |
| 48 | `PreLogin` | N | 可 | 认证后可给拒绝原因。队满或 2 秒未完成就放行到原有封禁和白名单检查 | 无 |
| 49 | `ServerListPing` | N | 可 | MOTD、在线数、样例名单。取消关闭状态连接，150 ms 超时用原缓存 | 无 |
| 50 | `PluginMessage` | I | 否 | 无，仅已登记通道 | 无 |
| 51 | `BlockExplode` | B | 可 | 缩减受影响格 | 有 |
| 52–56 | `PistonMove`、`FluidFlow`、`BlockBurn`、`FireSpread`、`BlockGrow` | B | 可 | 无 | 有 |
| 57–61 | `BlockSpread`、`LeavesDecay`、`BlockForm`、`BlockFade`、`EntityChangeBlock` | B | 可 | 无 | 有 |
| 62 | `BlockFertilize` | B | 可 | 缩减受影响格 | 有 |
| 63 | `MoistureChange` | B | 可 | 无 | 有 |
| 64 | `SpongeAbsorb` | B | 可 | 缩减受影响格 | 有 |
| 65–68 | `CauldronLevelChange`、`BlockTeleport`、`BlockIgnite`、`TntPrime` | B | 可 | 无 | 有 |
| 69 | `StructureGrow` | B | 可 | 缩减受影响格 | 有 |
| 70–71 | `FluidLevelChange`、`BlockDispense` | B | 可 | 无 | 有 |
| 72 | `FurnaceBurn` | B | 可 | 燃烧刻数 | 有 |
| 73–78 | `BlockCook`、`Brew`、`InventoryMoveItem`、`NotePlay`、`BellRing`、`BlockReceiveGameEvent` | B | 可 | 无 | 有 |
| 79 | `BlockExp` | B | 否 | 经验 | 有 |
| 80 | `PortalCreate` | B | 可 | 无 | 有 |
| 81 | `BlockDropItem` | B | 否 | 物品列表 | 有 |
| 82–83 | `CookStart`、`FurnaceExtract` | B | 否 | 分别为总刻数、经验 | 有 |
| 84 | `BrewingFuel` | B | 可 | 燃料补充次数 | 有 |
| 85–86 | `InventoryPickupItem`、`BlockDispenseArmor` | B | 可 | 无 | 有 |
| 87–88 | `BlockShearEntity`、`CrafterCraft` | B | 可 | 物品列表 | 有 |
| 89 | `CompostItem` | B | 可 | 堆肥层数 | 有 |
| 90–91 | `SpawnerSpawn`、`BeaconEffect` | B | 可 | 无 | 有 |
| 92 | `BlockDispenseLoot` | B | 可 | 物品列表 | 有 |
| 93–94 | `VaultChangeState`、`EntityReceiveGameEvent` | B | 可 | 无 | 有 |
| 95 | `BlockDamage` | B | 可 | 瞬间挖掘标志 | 有 |
| 96 | `BlockDamageAbort` | B | 否 | 无 | 有 |
| 97 | `BlockCanBuild` | B | 否 | 能否放置 | 有 |
| 98–99 | `PlayerHarvestBlock`、`PlayerShearEntity` | B | 可 | 物品列表 | 有 |
| 100 | `PlayerFish` | B/E | 条件 | 仅钓获可改物品列表，鱼逃脱只读，浮漂刻走 E | 有 |
| 101 | `PlayerBedEnter` | B | 可 | 入睡标志 | 有 |
| 102 | `PlayerBedLeave` | B | 否 | 无 | 有 |
| 103 | `ExplosionPrime` | B/E | 可 | 无，实体刻走 E | 有 |
| 104 | `EntityPortal` | B | 可 | 无 | 有 |
| 105–106 | `PlayerToggle`、`PlayerSwapHands` | P | 可 | 无 | 有 |
| 107 | `PlayerItemDamage` | B/P | 可 | 耐久扣减，工具 B、装备 P | 有 |
| 108 | `PlayerItemBreak` | B/P | 否 | 无，同上 | 有 |
| 109–113 | `EntityPickupItem`、`EntityTeleport`、`EntityCombust`、`ItemDespawn`、`ItemMerge` | E | 可 | 无 | 有 |
| 114 | `EntityResurrect` | E | 可 | 无，无保护物品时初始取消 | 有 |
| 115 | `PlayerItemMend` | P | 可 | 修补量 | 有 |
| 116–120 | `InventoryCreative`、`PlayerAnimation`、`EnchantItem`、`TradeSelect`、`PlayerTrade` | P | 可 | 无 | 有 |
| 121–125 | `StonecutterSelect`、`LoomSelect`、`PrepareResult`、`RecipeDiscover`、`RecipeBookClick` | P | 可 | 无 | 有 |
| 126–129 | `PrepareEnchant`、`LecternTake`、`BookEdit`、`PlayerMove` | P | 可 | 无 | 有 |
| 130 | `InventorySearch` | B | 可 | 无 | 有 |
| 131–134 | `ClientOptions`、`LocaleChange`、`ResourcePackStatus`、`PlayerInput` | P | 否 | 无 | 有 |
| 135 | `PlayerJump` | P | 可 | 无 | 有 |
| 136 | `PlayerKick` | M | 否 | 无，世界侧踢出，先于离开 | 有 |
| 137 | `AdvancementCriterion` | P | 可 | 无 | 有 |
| 138 | `AdvancementDone` | P | 否 | 无，完成后奖励前 | 有 |
| 139 | `PlayerOpenSign` | B | 可 | 无 | 有 |
| 140 | `PlayerItemCooldown` | P | 可 | 无 | 有 |
| 141–142 | `PlayerLeashEntity`、`PlayerUnleashEntity` | B | 可 | 无 | 有 |
| 143 | `EntityUnleash` | E | 否 | 无 | 有 |
| 144–148 | `EntityPotionEffect`、`EntityKnockback`、`EntityDropItem`、`EntityToggleGlide`、`EntityToggleSwim` | E | 可 | 无 | 有 |
| 149–151 | `EntityInteract`、`PlayerItemFrameChange`、`PlayerNameEntity` | B | 可 | 无 | 有 |
| 152–153 | `PlayerRiptide`、`PlayerElytraBoost` | P | 可 | 无 | 有 |
| 154 | `PlayerArmorChange` | P | 否 | 无 | 有 |
| 155 | `PlayerSetSpawn` | P | 可 | 无 | 有 |
| 156 | `PlayerStopUsingItem` | P | 否 | 无 | 有 |
| 157–161 | `PotionSplash`、`LingeringPotionSplash`、`AreaEffectCloudApply`、`ExpBottle`、`FireworkExplode` | E | 可 | 无 | 有 |
| 162 | `EntityPlace` | B | 可 | 无 | 有 |
| 163–166 | `SheepDyeWool`、`SheepRegrowWool`、`SlimeSplit`、`CreeperPower` | E | 可 | 无 | 有 |
| 167–169 | `PigZap`、`StriderTemperatureChange`、`BatToggleSleep` | E | 可 | 无 | 有 |
| 170–173 | `PiglinBarter`、`VillagerCareerChange`、`VillagerAcquireTrade`、`VillagerReplenishTrade` | E | 可 | 无 | 有 |
| 174–176 | `HorseJump`、`EntityEnterLoveMode`、`EntitySpellCast` | E | 可 | 无 | 有 |
| 177 | `PlayerChangedMainHand` | P | 否 | 无 | 有 |
| 178–180 | `PlayerReadyArrow`、`PlayerVelocity`、`PlayerFlowerPotManipulate` | E | 可 | 无，180 经实体桥分发 | 有 |

**旧路径的性能边界。** 46、163、164、166–169、176 共 8 种监听会让该岛实体阶段走精确驱动。其余包括 29、30、45、165 等，可在持岛线程同步答复或在发布、提交处处理。部分方块事件还会使红石缓存不可用。新增观察点不沿用这些回退。核查点为[实体桥](../crates/mc-bamboo-game/src/plugin/entity_events.rs)、[方块桥](../crates/mc-bamboo-game/src/plugin/block_events.rs)、[玩家](../crates/mc-bamboo-game/src/plugin/player_events.rs)、[菜单](../crates/mc-bamboo-game/src/plugin/inventory_events.rs)、[区块与全局通知](../crates/mc-bamboo-game/src/plugin/world_events.rs)和[网络回调](../crates/mc-bamboo-plugin/src/network.rs)。

### 2.3 全部宿主入口

按 `HostTable` 从零编号。1.0 为 0–76，1.1 追加 77–93，1.2 追加 94–99。WIT 共 **46 个导入**，其中 **45 个**对应表项，另一个是补全回写 `add-suggestion`。故缺 **55 个**表项。下表“读写”按函数顺序对应，调用本身没有事件取消位。执行位置指发起调用的上下文，箭头后是回调或效果去向。

| 序号 | C 表字段 | 调用与生效 | 读、写或调度范围 | WASM |
|---|---|---|---|---|
| 0 | `log` | L / H / N / A，权限回调也有日志上下文 | 写日志，五级。S 无普通上下文 | 有 |
| 1 | `listen` | L → 见事件表 | 登记种类、优先级、跳过已取消、回调和自定义值 | 有 |
| 2 | `command` | L → M | 根加可选贪婪原文，等级 0–4 | 有 |
| 3–4 | `player_info`、`player_name` | I / X / P / W | 读 UUID、维度、坐标、模式和名称，P 只限本人 | 有 |
| 5 | `message` | H → 本岛或主控转交 | 纯文本或组件，0 广播 | 有 |
| 6–7 | `read_block`、`write_block` | I / X / W，B 仅 6 | 读状态，按标准更新路径写已加载格 | 有 |
| 8–10 | `find_block`、`block_name`、`game_tick` | H | 名称查默认状态、状态查方块名、当前或快照游戏刻 | 有 |
| 11–13 | `run_global`、`run_at`、`run_on_player` | H / N / A → G / I / I | 按主控刻定时，全局、区块、玩家 UUID。N、A 经返回队列，组件只能从 H 排 | 有 |
| 14–15 | `inventory_slot`、`set_inventory_slot` | I / X | 背包 0–40 简单物品读写，同种保留组件 | 有 |
| 16 | `health` | I / X | 读玩家生命 | 有 |
| 17–22 | `set_health`、`food`、`set_food`、`experience`、`set_experience`、`set_game_mode` | I / X | 写生命、读写食物与经验、写模式 | 无 |
| 23–25 | `effect`、`add_effect`、`remove_effect` | I / X | 查、加、移除玩家效果 | 无 |
| 26 | `kick` | H → 连接所有者 | 请求踢出，136 是事后通知 | 无 |
| 27–28 | `title`、`action_bar` | I / X | 发标题、副标题和动作栏 | 有 |
| 29–30 | `sound`、`particles` | I / X | 在玩家位置播放声音、粒子 | 无 |
| 31 | `request_teleport` | I / X → I 或 G | 提交玩家传送，按连接回执。实际到达才回调，失败退役 | 有 |
| 32 | `run_on_entity` | H → I 或 G | UUID 跟随非玩家实体，移交中等待，消失退役 | 有 |
| 33–35 | `entity_by_uuid`、`entity_by_id`、`entity_subject` | I / X / E | 查非玩家句柄、身份和位置。E 只查当前主体 | 无 |
| 36–39 | `entity_velocity`、`set_entity_velocity`、`set_entity_position`、`set_entity_type` | I / X | 读写速度、写已加载范围位置、受限换型 | 无 |
| 40–45 | `entity_health`、`set_entity_health`、`entity_name`、`set_entity_name`、`entity_tags`、`set_entity_tag` | I / X | 读写活体生命、名称、标签 | 无 |
| 46–48 | `spawn_entity`、`remove_entity`、`ride_entity` | I / X | 生成、永久移除、上下坐骑 | 无 |
| 49 | `island_random` | H 中有岛桥者 | 推进本插件、本岛独立随机流 | 无 |
| 50–51 | `island_value`、`set_island_value` | H 中有岛桥者 | 读写岛内字符串槽，SDK 封装 `IslandLocal<T>` | 有 |
| 52–53 | `item_from_slot`、`item_to_slot` | I / X | 从背包或方块容器取完整副本、校验后整格写回，不比较原值。访问容器可能解包战利品 | 有 |
| 54–56 | `item_new`、`item_info`、`item_count` | H | 新建本次回调的副本、查种类数量、设数量 | 有 |
| 57–58 | `item_encode`、`item_decode` | H | 存档 NBT 编解码，不能保留所有网络临时组件 | 无 |
| 59–60 | `item_component`、`set_item_component` | H | 查、设或删副本组件，按各组件校验 | 有 |
| 61–64 | `persistent_get`、`persistent_set`、`persistent_remove`、`persistent_has` | 物品 H，其余 I / X | 本插件命名空间读、写、删、判存在 | 有 |
| 65 | `persistent_keys` | 同上 | 列本插件键，按名称排序 | 无 |
| 66–69 | `read_block_entity`、`write_block_entity`、`container_slot`、`set_container_slot` | I / X | 方块实体 NBT、单个容器简单格读写，双箱分半 | 无 |
| 70–71 | `biome`、`heightmap` | I / X | 查插值群系与四类高度图，采样可能需要邻列 | 无 |
| 72 | `command_tree` | L → M / X，补全 S | 树、逐节点等级、执行和补全 | 有 |
| 73 | `run_exclusive` | H → X | 到期借全服，阻塞其他岛的进展 | 有 |
| 74–75 | `acquire_chunk_ticket`、`release_chunk_ticket` | H → G | 增删本插件临时加载票，不保证模拟或立即交付 | 有 |
| 76 | `world_stats` | X | 读全服玩家、非玩家实体、已交付区块数 | 有 |
| 77–78 | `chat_replace`、`chat_decorate` | M，仅 2 | 系统消息替代或注册类型装饰，不能改签名正文 | 无 |
| 79–80 | `scoreboard_read`、`scoreboard_write` | H 读快照、写交 G | 目标、分数、显示位、队伍、成员、前后缀、颜色、友伤和名牌可见性 | 无 |
| 81–82 | `tab_header_footer`、`tab_display_name` | H → G | 设指定接收者页眉页脚、名单显示名 | 无 |
| 83–84 | `boss_bar_read`、`boss_bar_write` | H 读快照、写交 G | 自有栏增删、标题、进度、颜色、样式和观看者 | 无 |
| 85 | `chat_decorate_inline` | M，仅 2 | 指定本条聊天及朗读装饰 | 无 |
| 86–87 | `permission_node`、`permission_provider` | L → 查询者线程，可并发 | 登记节点及默认等级、唯一提供者。提供者按传入主体答复，不借活世界 | 无 |
| 88 | `has_permission` | H | 本地玩家或在线名单快照读权限，有提供者时同步查询 | 无 |
| 89 | `permission_tree` | L → M / X，补全 S | 登记按节点权限过滤的命令树 | 无 |
| 90 | `run_async` | H / N / A → A | 后台任务，首次启用两条工作线程，等待上限 256 | 无 |
| 91 | `register_channel` | L | 声明 Play 通道，品牌、注册和注销通道保留 | 无 |
| 92–93 | `send_payload`、`player_channel` | I / X | 发自有通道载荷、查目标玩家最近公告。入站 32767、出站 1048576 字节 | 无 |
| 94–95 | `event_blocks`、`set_event_blocks` | B，51、62、64、69 | 读格列表、仅保留不重复子集 | 有 |
| 96–97 | `event_amount`、`set_event_amount` | B / P，72、79、82–84、89、95、97、101、107、115 | 读写受该事件范围约束的整数 | 有 |
| 98–99 | `event_items`、`set_event_items` | B，81、87、88、92、98–100 | 读写简表，不得增长，每堆 1–99，100 仅限钓获 | 有 |

H 中的 G、IG 没有岛桥。X 使用上下文所绑定的岛桥，临时借岛时实体事件按位置归回原岛。新岛的槽从默认值起步，永久合并保留接收岛的值。存档对象的句柄不能代替跨重启身份，物品副本连嵌套回调也不能共享。

### 2.4 表外回调、配置、存储和测试

| 入口 | 线程、能力和时序 | 取消或修改 | WASM |
|---|---|---|---|
| `bamboo_plugin_v1`、`PluginDescriptor`、`on_load` | L，目录或压缩包装载，清单含 id、版本、描述、作者、必需和可选依赖。必需依赖在前，同层按 id 排 | 返回状态决定装载。原生可自行读写 `plugin_dir`，没有宿主配置数据库 | `manifest / load(config)`，按文件名，传同名配置文本，无文件访问。池中新实例在使用线程重放 load，登记不重复 |
| `on_enable / on_disable` | G，开世界后首刻前启用，正常关服逆序停用 | 状态报告失败。未退回回调有跳过停用的保护 | `enable / disable`，各一次，不遍历实例 |
| `save_dev_state / restore_dev_state` | 原生 SDK，开发重启的停用后、再装载成功后 | 文件交接字节，非正式热换，库留到进程结束 | 无单 guest 搬运契约 |
| `on_event / on_monitor`、原始监听函数 | 按事件表，SDK 捕获可展开的异常，原生嵌套最多 8 层 | 观察者只读事件。48、49 的回复经事件内函数指针 | 每事件一个导出，按优先级转发。嵌套最多 4 层 |
| `on_command / on_parsed_command` | M 或 X，控制台句柄 0，发送者范围借家岛或玩家岛。支持布尔、整数、长整数、浮点、双精度、单词、引号、贪婪文本、格坐标、三维坐标、玩家或实体选择器、资源名及字面量 | 执行命令，预处理取消见 3、47。限定名保留，短名先到先得 | 两个导出均有，限定名共用 `wasm_host`，guest 根名冲突拒绝 |
| `on_suggestion` 与回写函数 | S，输入副本、UTF-16 光标、已解析参数、玩家资料，250 ms 含排队，新请求取代旧请求 | 最多 1000 项，不借世界 | 有，额外导入 `add-suggestion` |
| `on_task / on_retired` | 见 11–13、31–32、73、90。普通延时最少一主控刻，全局任务先行，按目标投岛，目标消失在 G 退役 | 一次性，无通用撤销凭证。后台关服宽限共 100 ms | 五种世界任务及传送回执有，后台无 |
| `on_permission` | 查询者线程，仅主体资料、节点、自定义值，可能并发 | 回答允许或拒绝，提供者出错不能升级权限 | 无 |
| `PersistentKey<T>`、`ItemCopy` | 同 52–65。支持 i8、i32、i64、f64、字符串、字节数组、复合。玩家和非玩家实体用 `BukkitValues`，区块用 `ChunkBukkitValues`，方块实体及物品自定义数据用 `PublicBukkitValues` | 仅本插件的键。物品副本写回后持久化，原生 SDK 有名称、描述、附魔、损耗和自定义数据方法 | 组件有副本和键的子集，按 `wasm_host:<guest>/` 隔离，岛槽另分空间 |
| 随包 `datapack/` | 启动发现及重载安装，G 成功换代通知 37 | 经既有数据包层叠、选择和校验。插件停用不撤销已安装代 | 原生宿主可带，无逐 guest 安装 |
| `bamboo_plugin_stats_v1`、`Report::snapshot` | 请求报告的线程，无世界授权。插件回调次数精确，自身耗时每类 1/32 抽样，后台单列。岛每 32 刻结窗 | 插件可回报统计文本。管理侧读取，无自查表项 | 宿主汇报 guest 状态、实例、等待、跳过、任务等，无普通 guest 自查 |
| [插件测试库](../crates/bamboo-plugin-test/src/lib.rs) | 测试调用线程，`Lockstep / MultiIsland / ParallelIslands(n)`，静态登记或加载目录 | 假玩家进服、聊天、命令、移动、点方块、推进、摆方块、随机刻、爆炸、供电。读位置、岛、方块、背包、输出、插件和事件结果 | 可装宿主加组件，非线上导入 |

组件还受[现行限额](plugin-api.md#资源上限)约束。普通回调的 guest CPU 时间预算为 5 ms，生命周期与实例初始化为 50 ms，墙上时间硬上限为预算的 20 倍。宿主导入时间不计入 guest CPU 时间。单实例线性内存 64 MiB，每 guest 未执行任务 4096、票 256。可用的[系统接口](../plugins/wasm-host/host/src/wasi.rs)限时钟、非密码学随机数和空环境变量表，不能访问文件、网络或创建进程、线程。池等待超时可跳过本次回调，嵌套取不到实例直接跳过。故障可撤销事件编辑，已发生的世界写、排任务和发消息不能一起回滚。不能把可能跳过的回调当成唯一安全检查。

## 3. 按领域排缺口

排序看三件事：是否让一个完整玩法卡住、多少类插件能复用、现有替代办法会不会要求阻塞全服或自行复制游戏规则。**前十**均为高复用或高影响。后续领域按用途列出，未承诺全部进 1.3。

对照标记：**共** 指 Paper 公开声明，Folia 的 API 补丁未见删除，使用仍受区域所有权限制。**区** 表示两边都有区域式接口，Folia 明确给出并行语义。**仅核 Paper** 表示这里只据 Paper 判断，尤其是 Folia 自列受限的计分板、世界装卸、部分登录、传送门和重生路径。**增** 为 Folia 另加。此列不保证继承接口都能在 Folia 正常使用。类名和方法可在第 1 节所列版本直接定位。

| 顺位与领域 | 对照接口 | Bamboo 已到哪里，还缺什么 | 影响最大的场景 |
|---|---|---|---|
| 1 玩家与在线名单 | 共 `Server.getOnlinePlayers/getPlayerExact`、`Player.getPing/getClientOption/setAllowFlight/hideEntity`、`HumanEntity.getCooldown` | 已有单人资料、状态、显示和传送。缺按名或 UUID 找在线人、非独占枚举、延迟与选项快照、飞行速度、冷却、逐观察者显隐、出生点管理 | 大厅、组队、管理、技能。当前靠进退事件维护索引会错过装载前状态 |
| 2 库存与交互菜单 | 共 `Server.createInventory`、`HumanEntity.openInventory/getOpenInventory`、`InventoryView`、`MenuType`、`PrepareInventoryResultEvent.setResult` | 有点击、拖拽、预览否决及槽写。缺自建菜单、光标和会话视图、替换预览、批量校验提交。逐格覆盖有部分成交风险 | 商店、拍卖、传送选择、职业菜单 |
| 3 实体搜索、属性和战斗 | 共 `World.getNearbyEntities/rayTraceEntities`、`LivingEntity.getEquipment/addPotionEffect`、`Attributable.getAttribute`、`AttributeInstance.addTransientModifier`、`EntityDamageEvent.setDamage`、`PlayerDeathEvent.setKeepInventory` | 有单体查改、生成、骑乘和伤害否决。缺范围搜索、射线、装备、非玩家效果、属性修饰、伤害编辑、保留背包及死亡掉落策略。非玩家跨岛传送缺 `teleportAsync` 等价物 | 区域技能、首领、战场、掉落保护 |
| 4 物品、组件和注册表 | 共 `RegistryAccess`、`Registry.getTag/stream`、`ItemStack.getDataTypes/resetData/isSimilar` | 已有完整副本与原始组件。缺通用名称和编号互查、标签成员、组件枚举、恢复默认值、忽略数量的比较及更多类型化组件 | 自制装备、商店判价、跨版本配置 |
| 5 调度和归属 | 区 `RegionScheduler/EntityScheduler/GlobalRegionScheduler/AsyncScheduler.runAtFixedRate`、`ScheduledTask.cancel`、`Server.isOwnedByCurrentRegion`，增 `getRegionTPS` | 已能按位置和 UUID 单次投递。缺周期、取消、执行状态、归属预检、本地时钟与区域负载。递归重排难以清理已排任务 | 限时玩法、冷却、移动副本、降载 |
| 6 方块和空间查询 | 共 `Server.createBlockData`、`BlockData.getAsString/merge/rotate`、`Block.getCollisionShape/getDrops/getLightLevel/breakNaturally`、`World.rayTraceBlocks` | 现有默认态名称、状态句柄、方块实体 NBT。缺完整属性解析和格式化、碰撞与光照、自然破坏、射线、掉落预览、按条件批改 | 领地、建筑、选点、工具 |
| 7 聊天与命令 | 共 `AbstractChatEvent.viewers/renderer`、`ChatRenderer`、`Commands`、`ArgumentTypes.itemStack/blockState/component/world`、`Server.dispatchCommand` | 已有签名后取消、统一装饰、参数树、权限和补全。缺受众筛选、分受众显示、物品与状态参数、来源上下文、受权限约束的执行和结果 | 私聊、公会频道、管理和跨插件命令 |
| 8 权限与插件互操作 | 共 `Permissible.addAttachment/getEffectivePermissions`、`Permission.getChildren`、`ServicesManager.register/load` | 有节点、唯一提供者及命令过滤。缺限时授权、继承解释、刷新通知、插件间能力发现和版本化调用。清单依赖不提供调用协议 | 经济、称号、分组和跨插件互通 |
| 9 世界与区块 | 共 `World.getGameRuleValue/setGameRule/getWorldBorder/getChunkAtAsync`、`Chunk.getLoadLevel/getChunkSnapshot/getTileEntities`，仅核 Paper `Server.createWorld/unloadWorld` | 已能挂票、等交付通知、读高度群系。缺世界列表、规则与时钟读写、边界、异步就绪回执、按区域快照、状态和结构查询，未提供运行期多世界装卸 | 地图、预生成、跨岛活动、小游戏 |
| 10 持久数据、配置与离线资料 | 共 `World` 的持久容器、`OfflinePlayer.getPersistentDataContainer` 只读视图、`PersistentDataContainerView.copyTo/serializeToBytes`、`Plugin.getConfig/reloadConfig` | 已有五类对象与原生插件目录。缺世界级持久键、离线安全读、列表/数组便利类型、命名空间内复制、组件独立存储与配置更新。不能从岛直接读存档 | 经济账本、任务线、离线奖励、迁移 |
| 计分板、队伍与名单 | 仅核 Paper `ScoreboardManager.getNewScoreboard`、`Player.setScoreboard`、`Score.numberFormat/customName`、`Team.setOption`。共 `Player.setPlayerListOrder` | 已有全局记分与队伍、Tab 和 Boss 栏。缺私人侧栏、数字格式、碰撞选项、列表排序，组件连基础入口也缺 | 竞技场、个人任务栏。Folia 自列计分板受限 |
| 进度与统计 | 共 `Server.advancementIterator`、`Player.getAdvancementProgress`、`AdvancementProgress.awardCriteria/revokeCriteria`、`OfflinePlayer.getStatistic` | 已有 137、138。缺定义与完成度查询、按判据授予撤销、统计查询更新 | 任务、成就、赛季 |
| 战利品 | 共 `LootTable.populateLoot/fillInventory`、`LootContext`、`LootGenerateEvent.setLoot`、`EntityDeathEvent.getDrops` | 已能改部分物品简表。缺指定表上下文求值、容器解包前后编辑、完整死亡掉落。对照方的容器事件也不覆盖实体死亡 | 宝箱、地牢、掉落倍率 |
| 配方 | 共 `Server.addRecipe/removeRecipe/getRecipesFor/recipeIterator`、`HumanEntity.discoverRecipe/undiscoverRecipe` | 已有配方书、预览及取出事件和随包资源。缺运行时查询、匹配、解锁撤销、受控注册和客户端重同步 | 自定义合成、科技树 |
| 红石与邻格 | 共 `BlockRedstoneEvent.setNewCurrent`、`BlockPhysicsEvent`、`Block.getBlockPower` | 已有活塞、音符盒等。缺信号查询和逐次改电流。按[既有分析](plugin-api.md#邻格更新和红石电流为什么不做)，逐邻格裁决会损伤缓存和批传播，建议只做有界诊断 | 生电调试、机器保护 |
| 地形、地物和结构 | 仅核 Paper `ChunkGenerator.generateNoise/generateSurface/generateCaves`、`BiomeProvider`、`BlockPopulator.populate`、`AsyncStructureGenerateEvent` 的方块和实体转换器 | 已有随包资源、群系查询及树苗事件。缺生成器选择、生成阶段扩展、结构落点及受限区域编辑，69 并非区块生成事件 | 自定义地貌、遗迹 |
| 刷怪与生物行为 | 共 `PreCreatureSpawnEvent`、`World.setSpawnLimit/setTicksPerSpawns`、`MobGoals`、`Mob.getPathfinder`、`LivingEntity.getMemory/setMemory`、`EntityPathfindEvent` | 已有 27、45、90 和多种生物裁决。缺按种类的生成策略、刷怪预算、路径结果、目标与记忆控制 | 怪物副本、宠物和性能诊断 |
| 网络、客户端表现 | 共 `event.packet` 下的 `PlayerChunkLoadEvent/PlayerChunkUnloadEvent/ClientTickEndEvent/UncheckedSignChangeEvent`，`Player.sendBlockChange/sendEquipmentChange/stopSound/setResourcePack/storeCookie/transfer` | 已有登录、列表、插件消息及资源包状态。缺玩家实际收发区块的通知、局部视觉覆盖、资源包下发与转服。两边均未见面向任意包的稳定改写表 | 客户端联动、伪装、建造预览 |
| 地图、书和对话框 | 共 `MapRenderer/MapCanvas`、`Player.sendMap/openBook`、`Dialog`、`PlayerCustomClickEvent` | 有书编辑否决和文本组件。缺地图画布、向指定玩家开书、对话框及按钮回传 | 导航、教学、任务 |
| 生命周期与管理 | 共 `PluginManager.registerEvent`、`PluginEnableEvent`、`ServerResourcesReloadedEvent`、`LifecycleEvents`、`Server.getTPS`。仅核 Paper `PlayerRespawnEvent.setRespawnLocation` | 有冻结登记、开发重启、存盘开始和数据包换代通知。缺存盘完成或失败、服务上下线、重生落点选择、在线诊断读口 | 管理、备份、迁移、插件联动 |

**Folia 单独核对。** API 补丁 0001 禁用旧计时，0002 引导使用四种调度器，0003 要求声明支持，0004 给位置、区块和世界坐标增加区域 TPS。服务端对同步实体传送有要求改用异步的分支。其区域内部拆合机制见[线程调研](folia.md)，`RegionizedServerInitEvent` 只表明服务器初始化。两者都不能当作公开的逐区域拆合事件。对照中的“仅核 Paper”项不用于断言 Folia 一定支持或一定不支持。

## 4. 最值得利用架构差异的十项能力

这里比较的是作者能拿到什么保证。例如 `getChunkSnapshot` 可以离线程读取，`RegionScheduler` 可以定点执行。这两个接口本身都不能算新能力。排序优先考虑能复用多少已有路径、能否守住空载成本、作者能否据此决定下一步操作。

| 顺位及提案 | 作者或玩家得到什么 | 两边相近的能力和缺少的保证 | Bamboo 接入办法 |
|---|---|---|---|
| 1 拆合通知与绑定岛代的任务 A1、A4 | 副本遇到玩家群分离时可拆榜，合并时不重复结算。知道缓存何时作废 | Paper 没有同样的动态岛，Folia 能按位置或实体投递，也有 TPS。公开 API 未给出拆合已提交的前后关系、岛代和原任务失效语义 | [分区器](../crates/mc-bamboo-game/src/island_partition.rs)只提议。等[主控实际完成](../crates/mc-bamboo-game/src/world/island_runtime.rs)再发。旧代任务退役，坐标任务重新路由。排除命令临时拼岛 |
| 2 可复核的局部快照 A7 | 地图和领地检查可离开回调计算，能发现结果来自过时地形、重交付或不同刻 | 单个 `ChunkSnapshot` 可读，拼多列时没有公开的岛代、交付代、数据包代和缺列约定，跨区域同时取景又需要协调 | 利用同一 I 回调独占，按固定次序复制选区。输出采样时钟、拓扑版本、每列交付身份及缺口。跨岛由插件拼带时间的结果，绝不伪称全服原子快照 |
| 3 查询区块为什么还不能模拟 B1 | 预生成和竞技场知道该等邻列、等交付还是补自己的票，避免盲目反复加载 | `getLoadLevel`、插件票、异步拿区块均有用，但未见把票传播、在途生成、交付回执和两类模拟门槛放在同一份有时标的答复里 | 按[票机制](chunk-tickets.md)和[交接设计](director-thread-design.md)，主控在已有归还窗口取摘要，岛补本地档位和观测刻。不为插件召回宿主 |
| 4 逐插件、逐岛的回调成本与自限流 B2 | 高负载岛自动降低地图、粒子刷新率，其他岛正常运行。作者能区分自己慢和等待实例 | 区域 TPS、服务器刻统计及外部剖析不能直接给同一个插件按岛拆开的自身抽样窗、命中数和组件跳过数 | [回调槽](../crates/mc-bamboo-plugin/src/lib.rs)已有计数及抽样，[实体桥](../crates/mc-bamboo-game/src/plugin/entity_events.rs)已有结窗。只对登记者发布上一窗。组件须在宿主内分账 |
| 5 插件回归用例和原版差异定位 C1 | 作者能提交复现用例，定位第一个改变的格、槽、事件或帧，查出空监听造成的偏差 | 普通插件测试能验证预期。对照方公开契约没有把同一初态、输入、无插件、空监听和官方运算结果对齐的接口 | 复用[插件测试世界](../crates/mc-bamboo-game/src/world/plugin_test.rs)和[菜单对照入口](../tools/mc-bamboo-vanilla/src/menu.rs)等已有领域，离线读取本地生成的期望值。官方只判游戏结果，插件事件另比 |
| 6 追踪寻路请求和大脑决策落地 C2 | 解释村民为什么没走、宠物为何换目标，区分请求延期、无路径和路径已过时 | 已有 `Pathfinder`、`MobGoals`、`MemoryKey` 和寻路取消。未见按计算请求序号追到提交结果并与记忆变化关联的批记录 | 利用[寻路](../crates/mc-bamboo-blocks/src/entity/mob/pathfinding.rs)的 Pending、Outcome、Replay 与[记忆键](../crates/mc-bamboo-blocks/src/entity/mob/brain/memory.rs)。按白名单记录，持岛阶段按顺序发布，不在节点扩展时回调 |
| 7 红石区域净变化与重放诊断 C3 | 生电作者可以定位哪一刻哪一段改变了输出，缓存命中时仍能观察结果 | 电流和物理事件暴露过程中间态。监听每一步代价高，也不能直接得到缓存重放和普通执行共用的一份净结果 | 在[方块变化汇总](../crates/mc-bamboo-game/src/chunk_broadcast.rs)清空前按观察区筛选，跟上次采样比较。另取[缓存](../crates/mc-bamboo-blocks/src/cache_run.rs)岛级计数，无法归因到某一根线时明确标记 |
| 8 生成过程的密度、地物和结构取样 C4 | 地图作者能解释某处地表、洞穴、矿脉或遗迹的来源，回归种子时能定位第一个偏差阶段 | 对照方可写噪声、地表、洞穴生成器和结构转换器。要还原内置密度图中指定节点的值、结构起点与地物合并来源，通常要重做内部计算 | 在[生成器](../crates/mc-bamboo-game/src/chunk_generator.rs)的实际计算点记录抽样。结构起点和引用阶段目前透传，须跟踪地形和地物阶段的实际重算。只回传有界值，无计算池插件回调 |
| 9 保留共享编码的类型化出站规则 C5 | 听觉辅助、活动静音区可给不同玩家调整环境声音，保留其他人的同一广播 | 现有特定包事件和发送方法不能声明“只改这一类已有广播的这些字段”，也没有共享帧及分组上限保证 | 在选定声音生产处、[共享帧](../crates/mc-bamboo-game/src/outgoing.rs)形成前按预编译规则分组，同一输出只编码一次。禁用全包解码、连接线程插件回调和任意字节写 |
| 10 组件配额自查与受限换代 C6 | 活动脚本接近上限能主动降载，替换同一份脚本时维持在线玩家，失败可保留旧代 | 两边的普通进程内插件无法仅靠公开生命周期约束任意代码的指令、内存和线程。通用重载也不提供多实例安全切换 | 复用[实例池](../plugins/wasm-host/host/src/guest.rs)、[时钟](../plugins/wasm-host/host/src/clock.rs)和[限额](../plugins/wasm-host/host/src/limits.rs)。限定同 id、同登记形状、无状态或可迁移的单实例。只换 guest，原生登记表和库不动 |

### 四个会影响设计的原版边界

下列位置用 26.3 服务端类的字节码核对。偏移是方法内指令位置。设计新增的拒绝条件和配额均属于插件接口策略。

- `ServerGamePacketListenerImpl.handleContainerClick` 33–124 检查菜单号、旁观或死亡、有效性和槽。180–193 比较状态号，232 处理点击，295、312 更新远端槽和光标散列，336、349 选择全量或增量同步。**状态号不同不会直接阻止普通菜单点击**。严格拒绝过时按钮只能用于新增虚拟菜单。
- `PlayerAdvancements.award` 11–67 检查原完成态、授予判据、更新监听和变化集，仅从未完成转为完成时调用奖励。`revoke` 19 走撤销判据路径。直接覆写存档进度会绕开这些副作用。
- `ChunkStatus.<clinit>` 93、110、127 依次登记 BIOMES、TERRAIN、FEATURES。`ChunkStatusTasks.buildTerrain` 65 委托生成器。密度、地表等取样点不能凭空登记成独立的区块状态。
- `ClientboundSoundPacket.write` 51–69 依次读取音量、音高和随机种子。调整音量不需要重抽随机数，也不应改掉种子。这个核对只覆盖该包，未推及全部声音载体。

## 5. 分批签名与验收边界

### 5.1 共同约定

- C 采用函数表字段的简记法。`name(参数)` 展开为返回 `BambooStatus` 的函数指针，类型省去 `Bamboo` 前缀，`H` 在**签名中**代表 `BambooHandle`，`u32/i32/f32/f64` 等分别为对应位宽的无符号、有符号、单精度、双精度类型。`Buf*` 是调用方的 `BambooTextBuffer*`。`In<T>` 展开为 `const T*, u32 count`，`Out<T>` 为 `T*, u32 capacity, u32* count`。输出不足时返回 `TOO_OLD` 并填所需长度，不得产生半次写入。输出的文本视图最多借到当前回调结束。
- Rust 省略 `Api` 的接收者，`R<T> = Result<T, Status>`，句柄示作 `H`，拥有数据的返回值可带出回调，活句柄必须重验。WIT 独立发布 `bamboo:plugin@1.3.0`，表中按 `name: func(...) -> result<T, s32>` 写导入，错误码沿用宿主。WIT 的 `u64` 句柄经组件宿主重映射或归属校验。列表跨界复制，记录与函数避免同名。
- 新记录按下文列出的字段定义，C 独立定长记录按值冻结或经指针传递，变长内容用列表或缓冲区。新版事件 `E` 的 C 形式为 `BambooE { BambooEventHeader header, … }`，用既有 `listen(kind,priority,flags,call,user)`，回调 `BambooStatus (*)(BambooEventHeader*, uint64_t)`。Rust 加 `ExtraEvent::E(&E)` 或等价的借用视图，经 `Registrar::event/monitor`。WIT 新增 `export on-e: func(event: e, %flags: u16, user: u64) -> s32`。只读事件强制忽略取消位。定向通知还须按发起者和 guest 路由，不因同一原生身份广播给其他 guest。
- 新入口保持现有状态语义。无上下文或撤销返回 `NO_CONTEXT`，上下文缺能力用 `UNAVAILABLE`，越界所有权用 `NOT_OWNED`，缺目标用 `NOT_FOUND`，非法值用 `INVALID`，繁忙、过时或超过限额用 `REFUSED`。所有可变请求先检查指针约定、长度乘法、坐标加法、有限数、枚举、深度、物品组件与目标版本。原生调用者仍须保证指针真实有效，宿主不能隔离任意本机代码。
- **开销列均为验收目标，非测量结果。** “按需”为未调用无新循环或常驻集合。“掩码检查”为复用装载期冻结的掩码或空指针，命中才进冷路径。主动创建任务、规则、菜单、跟踪请求也算已使用，即使没有事件监听器。未安装、安装未使用、使用空观察者要分别测。
- **影响列**的“读”指不改模拟、不消耗世界随机、不发游戏包。“控制”只影响插件执行。“表现”只为目标玩家改变界面或出站包。“玩法”允许显式请求或成功裁决改变模拟。工期单位为一名熟悉相关模块的开发者的**人日**，包含三边绑定、负例和局部性能核对，不含跨批集成和发布。未接入三边的项目注明边界。

### 5.2 A 批，优先冻结的最小闭环

| 项目 | C ABI 草案 | Rust SDK 草案 | WIT 草案 |
|---|---|---|---|
| A1 视图登记 | `request_views(u32)` | `Registrar::request_views(Views) -> R<()>` | `request-views: func(mask:u32) -> result<_,s32>` |
| A1 回调范围 | `context_info(ContextInfo*)` | `context_info() -> R<ContextInfo>` | `context-info: func() -> result<context-view,s32>` |
| A1 区块预检 | `chunk_access(H,i32,i32,u8*)` | `chunk_access(H,i32,i32) -> R<Access>` | `chunk-access: func(dim:u64,x:s32,z:s32) -> result<u8,s32>` |
| A2 在线名单 | `roster_page(const RosterQuery*,Out<Online>,Page*)` | `roster_page(RosterQuery) -> R<Page<Online>>` | `roster-page: func(q:roster-query) -> result<online-page,s32>` |
| A2 附近对象 | `nearby(const Area*,u32,Out<Found>,u8*)` | `nearby(Area,u32) -> R<Hits>` | `nearby: func(area:bounds,limit:u32) -> result<hits,s32>` |
| A3 注册名正反查 | `registry_id(u8,Str,i32*)`、`registry_key(u8,i32,Buf*)` | `registry_id(Registry,&str) -> R<i32>`、`registry_key(Registry,i32) -> R<String>` | `registry-id: func(kind:u8,key:string) -> result<s32,s32>`、`registry-key: func(kind:u8,id:s32) -> result<string,s32>` |
| A3 标签成员 | `in_tag(u8,i32,Str,u8*)` | `in_tag(Registry,i32,&str) -> R<bool>` | `in-tag: func(kind:u8,id:s32,tag:string) -> result<bool,s32>` |
| A3 方块完整状态 | `parse_state(Str,H*)`、`format_state(H,Buf*)` | `parse_state(&str) -> R<H>`、`format_state(H) -> R<String>` | `parse-state: func(text:string) -> result<u64,s32>`、`format-state: func(state:u64) -> result<string,s32>` |
| A4 新式任务 | `schedule(const Plan*,Task,H*)`、`cancel_task(H,u8*)` | `schedule(Plan,u64) -> R<TaskId>`、`cancel_task(TaskId) -> R<CancelResult>` | `schedule: func(plan:task-plan,user:u64) -> result<u64,s32>`、`cancel-task: func(id:u64) -> result<u8,s32>` |
| A4 拆合通知 | `181 IslandChange{header,seq,kind,before_a,before_b,after_a,after_b}` | `ExtraEvent::IslandChange(&IslandChange)` | `on-island-change: func(event:island-change,%flags:u16,user:u64) -> s32` |
| A5 比较与提交 | `item_matches(H,H,u8,u8*)`、`commit_slots(DataTarget,In<SlotEdit>,i32*)` | `item_matches(ItemCopy,ItemCopy,MatchMode) -> R<bool>`、`commit_slots(DataTarget,&[SlotEdit]) -> R<Commit>` | `item-matches: func(a:u64,b:u64,mode:u8) -> result<bool,s32>`、`commit-slots: func(target:data-target,edits:list<slot-edit>) -> result<s32,s32>` |
| A6 菜单 | `menu_open(H,Str,u8,In<Icon>,H*)`、`menu_update(H,u64,In<Icon>,u64*)`、`menu_close(H)` | `menu_open(H,&str,u8,&[Icon]) -> R<MenuId>`、`menu_update(MenuId,u64,&[Icon]) -> R<u64>`、`menu_close(MenuId) -> R<()>` | `menu-open: func(player:u64,title:string,rows:u8,icons:list<icon>) -> result<u64,s32>`、`menu-update: func(id:u64,rev:u64,icons:list<icon>) -> result<u64,s32>`、`menu-close: func(id:u64) -> result<_,s32>` |
| A6 按钮和关闭 | `182 MenuAction{header,menu,rev,player,slot,button,action}`、`183 MenuClosed{header,menu,rev,player,reason}` | `ExtraEvent::MenuAction(&MenuAction)`、`ExtraEvent::MenuClosed(&MenuClosed)` | `on-menu-action: func(event:menu-action,%flags:u16,user:u64) -> s32`、`on-menu-closed: func(event:menu-closed,%flags:u16,user:u64) -> s32` |
| A7 本岛取样 | `snapshot_blocks(const Area*,Out<Cell>,SnapshotMeta*)` | `snapshot_blocks(Area) -> R<BlockSnapshot>` | `snapshot-blocks: func(area:bounds) -> result<block-snapshot,s32>` |

| 项目 | 执行与接入 | 未使用时开销 | 安全和失败边界 | 影响 | 人日 |
|---|---|---|---|---|---|
| A1 | L 按位登记，H 按 `Access` 和原始所有权生成，预检限 I / X | 按需。未请求不建视图，岛代仅在相关能力登记后维护 | 登记不授予额外权限。只报告本次能做什么，不泄露远岛布局。实际操作重新校验 | 控制、读 | 4–6 |
| A2 | 名单 G 读取主控，I / M 读已发布副本。附近 I，按实体空间索引和玩家位置取值 | 名单只按登记和变化发布，未使用无副本。附近按需 | 不返回地址、权限、皮肤和跨岛坐标，不隐式加载。拒绝过大选区 | 读 | 5–8 |
| A3 | H，静态数据及回调可见的只读数据代 | 按需，不重建全量映射 | 限定已支持注册表。无数据代的受限上下文只查静态表。拒绝未知属性和值 | 读 | 4–7 |
| A4 | H 提交，G 排序和取消协调，G / I 执行，G 发 181 和退役 | 旧队列不包新令牌，新队列空时走原分支。拆合提交处掩码检查 | 仅能撤自有任务，额度按未完成数计。租约撤销后不再进入插件，超时不等岛 | 控制 | 9–14 |
| A5 | I / M，复用[物品副本](../crates/mc-bamboo-plugin/src/runtime/items.rs)、背包与容器同步 | 按需，不给每格增加常驻版本号 | 单对象至多 41 项，拒绝重复槽、跨岛、未解包战利品、特殊机器、重入提交 | 比较为读，显式提交为玩法 | 6–10 |
| A6 | I / M 开关和刷新，I 处理已校验点击，关闭跟随玩家所有者。182、183 只发创建者 | 复用菜单类型分派，虚拟分支才查会话。不在每次物品变更上加检查 | 一连接一会话，后台及单体受限借用不得直接开窗。图标不能进入背包，拒绝过期更新 | 表现，按钮回调可另行提交玩法 | 9–15 |
| A7 | I / M，在一次同步借用内复制，返回值归调用者 | 按需，不做每刻全世界镜像 | 至多 4096 格、16 列、单维。无实体、容器、种子或原生指针。越岛列只标缺口 | 读 | 5–8 |

**A1 按需登记。** `request_views` 可声明需要名单、岛身份、交付代三个视图，拒绝未知位。装载成功时合并，失败不计入，登记 181 隐含需要岛身份。组件宿主在原生装载期汇总各 guest 的成功请求，重放 load 不重复登记。未声明的重型视图返回 `UNAVAILABLE`，但基础上下文和归属预检仍可查。没有新增配置项。

**A1 与 A4 共用身份。** `IslandRef = {dimension:H, id:u32, epoch:u64}`，epoch 在本次运行内唯一，0 表示无岛。借岛命令不造新身份。`ContextInfo` 含范围枚举、能力位、可选岛、全局快照刻、本地刻、数据代及各值有效位。X 或混合来源无法唯一定位时不返回岛。区块预检只区分本次已持有、不可访问、上下文不支持。预检不能替代写前查验。

- `Plan` 为带种类的定长记录，目标为全局、区块坐标、玩家 UUID、实体 UUID 或本次拥有的岛代，另有时钟、首次延时和周期（u32）。周期 0 为一次，其余最少一刻。主控刻沿用[现有任务阶段](../crates/mc-bamboo-game/src/world/plugin.rs)，本地刻只允许本岛代，从该岛下一次正常推进计。冻结不推进本地计时。未用字段清零，非法组合拒绝。
- 同一令牌最多一个在途实例。上一实例结束后按原周期跳过已错过的截止点，禁止积欠连发。成功取消区分尚未开始、执行中仅阻止下一次、已结束。取消和开始以同一令牌状态转换为准，禁止持锁进入插件。新任务借既有 `on_task / on_retired` 回调，插件以唯一的 `user` 关联令牌。主动撤销不再通知，目标消失或岛代失效在 G 最多退役一次。停用、失联和关服不承诺回调送达，宿主必须释放名额。
- `181` 是已提交的只读变更。创建、拆分、合并、销毁、判死按主控序号通知。前后各最多两项，缺项用空岛。永久拆合对所有参与方换代，包括保留原编号的一方及拆入已有家岛的情况。只有信箱迁移、源不存在、延期、无变化及命令借还均不发伪拆合。事件在本次结算完成后排入安全的 G 分发点，不在 `apply_split` 中重入。投递前及岛上开跑前重验。旧版 `IslandLocal` 和任务合并规则保持原样。
- 新任务初建议原生每插件及每 guest 各限 4096，组件与已有任务合计，按实际宿主总容量再限流。原有 1.2 入口不套新额度。所有计数、序号和截止点检查溢出，身份耗尽拒绝复用。

**A2 与 A7 的结果。** `RosterQuery` 提供可选精确名或 UUID、名单版本、游标、上限。`Page` 返回版本与下页游标，`Online` 仅含句柄、UUID、名字。每页至多 128 人，按 UUID 字节序，版本变化重开。用 [Global 的名单](../crates/mc-bamboo-game/src/global.rs)产生快照，不能假定已安装权限提供者。已登记但首份副本尚未发布时返回 `UNAVAILABLE`，下次发布后可读。跨岛发起实际动作使用 UUID 或连接句柄，按业务区分重登。

`Area` 为维度和整数半开盒，附近搜索另选玩家、非玩家及类型过滤。限 16 列、256 条，另限候选检查数，先按固定区段及区段内稳定顺序收集，再按种类和身份排序。`Found` 含类别、句柄、UUID、类型与位置。返回 `partial` 表示有未持有区域或达到任一上限，不能当作“周围没人”。不依赖实体全表扫描。若现有索引不能保证稳定顺序，超预算直接拒绝，不能返回随机子集。

`Cell` 为坐标、状态及是否可用。`SnapshotMeta` 带版本、岛代、两种刻、数据代、选区、列数以及每列的坐标、是否可用和交付代。C 的 `SnapshotMeta` 增加列记录输出指针、容量和所需列数，调用方提供至多 16 项的缓冲区。按列 x、z，列内 y、z、x 升序输出，缺列不填空气。只在登记视图后随区块安装保留交付代，不能靠已清空的 32 号通知倒推。存量列历史代未知时标缺省。版本戳不能证明方块没改过，落地仍比实际前值。相同输入快照按规范序列化得到相同内容，混合驱动不同取样时刻无此承诺。

**A3 的稳定输入。** 首批先覆盖物品、方块、实体类型、效果、声音和群系，编号为当前数据代的注册编号。方块注册编号与具体状态句柄分开。标签只对确实有标签表的种类开放。`parse_state` 接受名称和属性表，缺项取默认，不接收坐标、命令和方块实体数据。`format_state` 输出全名和规范顺序的全属性。用全部已知状态验证往返。数据换代后按名称重查。

**A5 的原子范围。** `SlotEdit = {slot:i32, expected:H, replacement:H}`，两端是本回调的完整副本，0 专指空格。`item_matches` 提供精确及忽略数量两种比较，提交固定使用精确模式，含移除标记和运行期组件。第一版只对**一个**普通玩家背包的 0–35 或一个普通箱子的单个方块实体开放。最多 41 项是防御上限，另按目标实际格数收紧。先检查所有格、组件堆叠上限、原值与写权限，再以无失败、无回调的一段操作提交，最后统一标脏和同步。返回 −1 表示成功，非负数表示冲突槽且零写入。材料不可由客户端声称持有。背包以外的计分板、数据库、不同目标和战利品首次解包均不纳入这次提交。不能通过先调用会解包的 `copy_slot` 来实现无副作用预检。

**A6 的最小交互。** `Icon = {slot:u8, item:H, action:u32}`，`item` 为本回调副本，打开和更新时深复制，0 清空。action 从服务端图标取，0 只展示，客户端不能传入动作编号。标题为经校验的文本组件，1–6 行，每行 9 格。首版仅支持已配置按钮的普通左右键，禁止真实取放、下方背包移动、数字键、快捷搬运、拖拽、收集、丢出和创造复制。保留[菜单校验和纠正](../crates/mc-bamboo-game/src/menu.rs)，核对玩家、连接、活菜单、协议状态号与宿主版本。显示版本起始为 1，每次更新递增，旧版本拒绝并同步。短菜单号及状态号会重用，服务端长令牌只保护插件调用，不宣称能识别线上完全相同的历史包。涉及付款的操作必须另验当前条件并防重复提交。

按钮只读通知，宿主没有默认取物动作。虚拟窗口专走 182、183，不向旧监听器伪装成真实容器交易。182 取到受控的完整岛上下文，刷新、关闭等菜单动作在本次点击处理完后应用，避免重入。183 仅借玩家视图，玩家已离开时只含身份值，禁止重开。关窗、踢出、迁移、重生、停用统一失效，至多一次通知，回调跳过也不得漏清理。对已有 22–24 的普通菜单路径不做修改。

**A8 组件优先补齐的十个旧入口。** 每行原生列是复用签名，增加的只有组件绑定。下列入口均为按需调用，无新监听位和模拟写入。原生 SDK 的 `ItemCopy` 方法以方法接收者代表 C 的第一项。组件导入只在运行期开放。

| 用途 | 原生 C | 原生 Rust SDK | 新 WIT | 位置、边界、影响 | 人日 |
|---|---|---|---|---|---|
| 食物与经验 | `food(H,Food*)`、`experience(H,Experience*)` | `food(H) -> R<Food>`、`experience(H) -> R<Experience>` | `food: func(player:u64) -> result<food-view,s32>`、`experience: func(player:u64) -> result<xp-view,s32>` | I / X，仅已拥有的玩家，读 | 1–2 |
| 实体跟随查询 | `entity_by_uuid(Uuid,H*)`、`entity_subject(H,EntitySubject*)` | `entity_by_uuid(Uuid) -> R<H>`、`entity_subject(H) -> R<EntitySubject>` | `entity-by-uuid: func(id:uuid) -> result<u64,s32>`、`entity-subject-of: func(id:u64) -> result<entity-subject,s32>` | I / X / E，E 只查主体。后者改名避让现有 WIT 类型，读 | 1–2 |
| 环境 | `biome(H,BlockPos,u32*)`、`heightmap(H,i32,i32,u8,i32*)` | `biome(H,BlockPos) -> R<u32>`、`heightmap(H,i32,i32,u8) -> R<i32>` | `biome: func(dim:u64,pos:block-pos) -> result<u32,s32>`、`heightmap: func(dim:u64,x:s32,z:s32,kind:u8) -> result<s32,s32>` | I / X，仍检查所需邻列与枚举，读 | 1–2 |
| 物品搬运 | `item_encode(H,Buf*)`、`item_decode(Bytes,H*)` | `ItemCopy::encode(self,Api) -> R<Vec<u8>>`、`decode_item(&[u8]) -> R<ItemCopy>` | `item-encode: func(item:u64) -> result<list<u8>,s32>`、`item-decode: func(data:list<u8>) -> result<u64,s32>` | H，仅回调私有副本。限制深度、体积和副本数，检查嵌套物品及他人持久键，读或创建副本 | 2–4 |
| 持久键 | `persistent_keys(DataTarget,Buf*)` | `persistent_keys(DataTarget) -> R<Vec<String>>` | `persistent-keys: func(target:data-target) -> result<list<string>,s32>` | 物品 H，其余 I / X。宿主解析原返回值，只给本 guest 的相对键，读 | 1–2 |
| 权限 | `has_permission(H,Str,u8*)` | `has_permission(H,&str) -> R<bool>` | `has-permission: func(player:u64,node:string) -> result<bool,s32>` | H，沿用主体和名单可见性，限每次回调查询数，禁止递归进入提供者，读 | 1–2 |

A8 的物品边界要连同现有 `custom_data`、整格覆写一起审计。只在键枚举处过滤不能为原始物品内容提供保密性。若不能保留不属于 guest 的字段或证明隔离，先不发布编解码两项。既有网络检查、任意后台任务、权限提供者、共享记分板写入继续留在原生侧。

**A 批规模。** 全部采纳时增加 18 个 C 函数指针和 3 个事件，64 位表长 952 字节。WIT 增 28 个导入（含 A8 的 10 个旧入口）、3 个事件导出。即原生 118 个入口和 184 种事件，组件 74 个导入和 181 种事件。

**A 批排期。** A1–A7 约 42–68 人日，A8 约 7–14 人日，合计 **49–82 人日**。先打通 A1–A3 与 A8（20–35），再做 A4、A7（14–22），最后做 A5、A6（15–25）。表项一次定序冻结，切片仅供开发验收。若需要缩短首发，可把A5 和 A6 一起后移，但商店玩法就只能通过命令触发。

### 5.3 B 批，按玩法单独评审

A 批可独立发布。建议优先 B1、B2、B3、B6、B7，其他项先做一条代表路径。B5 依赖并行裁决返回值扩展，B8 的战利品预览依赖无副作用的求值环境，均可独立撤出。

| 项目 | C ABI 草案 | Rust SDK 草案 | WIT 草案 |
|---|---|---|---|
| B1 自有票进度 | `watch_ticket(H,u8)`、`184 TicketProgress{header,ticket,seq,stage,load,simulation,missing,observed_at}` | `watch_ticket(Ticket,Readiness) -> R<()>`、`ExtraEvent::TicketProgress(&TicketProgress)` | `watch-ticket: func(ticket:u64,until:u8) -> result<_,s32>`、`on-ticket-progress: func(event:ticket-progress,%flags:u16,user:u64) -> s32` |
| B2 自身回调剖析 | `watch_cost(u8)`、`cost_window(u16,Cost*)` | `Registrar::watch_cost(Detail) -> R<()>`、`cost_window(CallbackKind) -> R<Cost>` | `watch-cost: func(detail:u8) -> result<_,s32>`、`cost-window: func(kind:u16) -> result<cost-view,s32>` |
| B3 玩家视图与冷却 | `player_view(H,ClientView*)`、`cooldown(H,Str,i32*)`、`set_cooldown(H,Str,i32)` | `player_view(H) -> R<ClientView>`、`cooldown(H,&str) -> R<i32>`、`set_cooldown(H,&str,i32) -> R<()>` | `player-view: func(player:u64) -> result<client-view,s32>`、`cooldown: func(player:u64,key:string) -> result<s32,s32>`、`set-cooldown: func(player:u64,key:string,ticks:s32) -> result<_,s32>` |
| B4 装备与属性 | `equipment_copy(H,u8,H*)`、`attribute(H,Str,Attribute*)`、`modify_attribute(H,Str,Str,u8,f64)` | `equipment_copy(H,Slot) -> R<ItemCopy>`、`attribute(H,&str) -> R<Attribute>`、`modify_attribute(H,&str,&str,Op,f64) -> R<()>` | `equipment-copy: func(owner:u64,slot:u8) -> result<u64,s32>`、`attribute: func(owner:u64,key:string) -> result<attribute-view,s32>`、`modify-attribute: func(owner:u64,key:string,id:string,op:u8,value:f64) -> result<_,s32>` |
| B5 独立伤害调整 | `185 DamageAdjust{header,subject,source_type,original}`、`damage_amount(f32*)`、`set_damage_amount(f32)` | `ExtraEvent::DamageAdjust(&DamageAdjust)`、`damage_amount() -> R<f32>`、`set_damage_amount(f32) -> R<()>` | `on-damage-adjust: func(event:damage-adjust,%flags:u16,user:u64) -> s32`、`damage-amount: func() -> result<f32,s32>`、`set-damage-amount: func(value:f32) -> result<_,s32>` |
| B6 聊天受众 | `retain_chat_viewers(In<H>)` | `retain_chat_viewers(&[H]) -> R<()>` | `retain-chat-viewers: func(players:list<u64>) -> result<_,s32>` |
| B7 进度判据 | `criterion_state(H,Str,Str,u8*)`、`change_criterion(H,Str,Str,u8,u8*)` | `criterion_state(H,&str,&str) -> R<bool>`、`change_criterion(H,&str,&str,bool) -> R<bool>` | `criterion-state: func(player:u64,key:string,criterion:string) -> result<bool,s32>`、`change-criterion: func(player:u64,key:string,criterion:string,grant:bool) -> result<bool,s32>` |
| B8 配方匹配与战利品预览 | `match_recipe(u8,u8,In<H>,Buf*)`、`preview_loot(Str,const LootInput*,Out<H>)` | `match_recipe(u8,u8,&[ItemCopy]) -> R<String>`、`preview_loot(&str,LootInput) -> R<Vec<ItemCopy>>` | `match-recipe: func(w:u8,h:u8,grid:list<u64>) -> result<string,s32>`、`preview-loot: func(key:string,input:loot-input) -> result<list<u64>,s32>` |
| B9 个人侧栏 | `sidebar(H,Str,In<Line>)`、`clear_sidebar(H)` | `sidebar(H,&str,&[Line]) -> R<()>`、`clear_sidebar(H) -> R<()>` | `sidebar: func(player:u64,title:string,lines:list<sidebar-line>) -> result<_,s32>`、`clear-sidebar: func(player:u64) -> result<_,s32>` |
| B10 跨插件服务 | `provide(Str,u16)`、`service_request(Str,u16,Bytes,u64)`、`service_reply(H,Bytes)`、`186 ServiceMessage{header,request,phase,service,version,peer,user,body}` | `Registrar::provide(&str,u16) -> R<()>`、`service_request(&str,u16,&[u8],u64) -> R<()>`、`service_reply(RequestId,&[u8]) -> R<()>`、`ExtraEvent::ServiceMessage(&ServiceMessage)` | `provide: func(key:string,version:u16) -> result<_,s32>`、`service-request: func(key:string,version:u16,body:list<u8>,user:u64) -> result<_,s32>`、`service-reply: func(id:u64,body:list<u8>) -> result<_,s32>`、`on-service-message: func(event:service-message,%flags:u16,user:u64) -> s32` |
| B11 世界规则只读视图 | `world_view(H,WorldView*)`、`rule_value(H,Str,RuleValue*)` | `world_view(H) -> R<WorldView>`、`rule_value(H,&str) -> R<RuleValue>` | `world-view: func(dim:u64) -> result<world-details,s32>`、`rule-value: func(dim:u64,key:string) -> result<rule-result,s32>` |

| 项目 | 线程、结果与接入办法 | 未使用时开销 | 安全边界与原版影响 | 人日 |
|---|---|---|---|---|
| B1 | H 登记，G 在正常交接处采集，I 通过已有回执补报可模拟档位，G 定向只读通知 | 未登记不建索引，不插入流水线新任务。回执批次一次空检查 | 读。只跟踪自有票，一票一观察，合并同阶段重复报告。两时钟分列，未知值有有效位。票释放、失效或达到目标就结束。回执不授权访问，需 `run_at` 复核 | 7–12 |
| B2 | L 选择明细，I 读本岛上个完整 32 刻窗，G 读全局按类累计。输出范围、起止刻、调用数、抽样数、自身抽样纳秒和跳过数 | 沿用既有 1/32 计时。未登记不增计时器、原子写或每岛明细表，抽中后才判断是否留明细 | 读。仅自身，组件不可读整个原生宿主数据。按 guest 在现有调用边界分账。估计值与原始值分列，未结窗返回空，不据此强停原生插件 | 5–9 |
| B3 | I，读延迟、语言、视距请求、惯用手、输入、飞行状态及[冷却组](../crates/mc-bamboo-game/src/item_cooldowns.rs)剩余刻。缺来源的字段标未知 | 按需，不为查询订阅输入包或每刻遍历玩家 | 读，显式设冷却为玩法。只接受有效组及 0–72000 刻。复用正常同步，启动或替换走 140，拒绝回滚该次设置，防自递归。不得返回地址或认证数据 | 4–7 |
| B4 | I，在活行安全时取装备副本、属性基值和有效值。首版只改玩家临时修饰，接入[属性重建](../crates/mc-bamboo-game/src/player_attributes.rs)和脏同步 | 查询按需，未添加修饰不建表，只在重建属性的外层检查空集合 | 读或玩法。初期只允许移动速度等已建模属性和具名加法、移除。校验有限数、属性范围及插件前缀，拒绝覆盖装备修饰。重登、停用清理，不写存档 | 7–12 |
| B5 | 19 或 29 放行后，在使用原始量前由 P / E 同步进入 185。沿[有序答复](../crates/mc-bamboo-blocks/src/entity/parallel/ordered.rs)传回数值 | 合入伤害监听位，无订阅保持原始浮点路径，不能仅因编译进扩展就分配请求或启用有序驱动 | 玩法。新事件不能解除前置否决，仅允许缩小到有限正数，不把 0 假作取消。普通监听器逐次暂存，观察、错误、超时不提交。不得改 19、29 载荷或复用整数入口 | 12–20 |
| B6 | M，仅事件 2，在[聊天编辑](../crates/mc-bamboo-game/src/plugin/chat_format.rs)成功后取交集，于实际广播前过滤 | 不调用不建受众集，不在通用包出口加检查 | 表现。最多 1024 个在线连接，只缩小，不能绕过原聊天可见性。原文、装饰和系统替代都受约束。失败不提交该次筛选，须另有保密机制 | 5–9 |
| B7 | I，读取玩家判据，变更调用[进度](../crates/mc-bamboo-game/src/advancements.rs)与既有命令、触发和奖励流程，返回是否改变 | 按需，不加每刻监听 | 读或玩法。校验当前代和判据，授予经过 137，完成经过 138，拒绝同一玩家同一判据重入，重复授予不能重复发奖。撤销不追回已发物品 | 4–7 |
| B8 | I，1–3 宽高合成格，空格 0，返回首个匹配键。箱子预览输入仅含本岛位置、显式种子、有限幸运值，返回私有副本 | 按需，无常驻缓存，无额外随机抽取 | 读。禁止借真实随机序列、调用[容器解包](../crates/mc-bamboo-game/src/container_loot.rs)、分配地图、探测未加载结构或写统计。预先拒绝不支持的表和函数，限制递归、运算步数及输出 64 堆 | 8–15 |
| B9 | I，复用现有发送、名单和记分板更新路径。标题及每行稳定键、组件、分值形成仅该玩家可见的覆盖 | 没有覆盖的接收者沿原共享发送路径，按批检查是否存在覆盖，无按刻重绘 | 表现。最多 15 行，一人一所有者，冲突拒绝。与全局目标隔离，关闭或停用时恢复最新全局显示，不能改真实分数 | 6–10 |
| B10 | L 注册名称及主版本，H 发请求，G 在后续插件阶段定向投递请求和答复，回调只读消息 | 无服务不分配邮箱，空队列不做路由，禁止同步互调 | 控制。按插件或 guest 限 64 个在途、每条 16 KiB，超时 100 主控刻。宿主填发送者，只有选定提供者可凭请求令牌回复一次，错误和超时明确通知。载荷不授予对端身份或世界权限 | 8–14 |
| B11 | G 或 I，读相应维度已发布的时钟、天气、边界、建造高度和类型化规则 | 按需，复用 `GlobalView`，缺字段标为未知，不每刻重拷规则集 | 读。按注册名校验规则，只回布尔或整数，排除种子、文件路径及未公开配置。不自动创建维度 | 3–5 |

B1 的 `stage` 至少区分排队、计算、已交付、方块可模拟、实体可模拟、撤回，`missing` 仅给缺邻列数量。插件票本身不提供模拟票。`until` 指目标阶段，0 为主动停止。建议观察满 200 主控刻仍未达到目标时发末次超时通知，停止观察但保留票。B2 的组件统计应在实例借用和调用处计入命中及跳过，不能按一份原生耗时平摊。B5 当前助手答复只有布尔值，需让精确、并行、预演及提交只询问一次并传回相同浮点位模式。若发现某条路径必须让岛内实体串行，该路径暂不发布，不以回退换覆盖率。

### 5.4 C 批，先验证再考虑冻结

这批包含离线能力与组件宿主内部扩展。它们没有理由占用线上服务端的函数表槽位，表中注明三边各自负责的部分。其余原型即使先内部实现，也不冻结未验证的事件号或记录布局。

| 项目 | C 边界草案 | Rust SDK 草案 | WIT 边界草案 |
|---|---|---|---|
| C1 离线回归 | 测试进程 `compare_case(Bytes,Bytes,Buf*)`，插件仍导出 `bamboo_plugin_v1(void)` | 测试库 `World::compare_case(&mut self,&Case,&Expected) -> Result<Diff,CaseError>` | 测试驱动世界 `compare-case: func(input:list<u8>,expected:list<u8>) -> result<diff,s32>`，真实 guest 仍用 `plugin` 世界，无线上导入 |
| C2 生物诊断 | `trace_mob(H,u32,u16,H*)`、`mob_trace(H,Out<Decision>,TraceMeta*)` | `trace_mob(H,Fields,u16) -> R<TraceId>`、`mob_trace(TraceId) -> R<Trace<Decision>>` | `trace-mob: func(mob:u64,fields:u32,ticks:u16) -> result<u64,s32>`、`mob-trace: func(id:u64) -> result<decision-trace,s32>` |
| C3 电路诊断 | `trace_power(const Area*,u16,H*)`、`power_trace(H,Out<PowerDelta>,TraceMeta*)` | `trace_power(Area,u16) -> R<TraceId>`、`power_trace(TraceId) -> R<Trace<PowerDelta>>` | `trace-power: func(area:bounds,ticks:u16) -> result<u64,s32>`、`power-trace: func(id:u64) -> result<power-report,s32>` |
| C4 世界生成 | `trace_generation(H,const GenFilter*,H*)`、`generation_trace(H,Out<GenSample>,TraceMeta*)` | `trace_generation(Ticket,GenFilter) -> R<TraceId>`、`generation_trace(TraceId) -> R<Trace<GenSample>>` | `trace-generation: func(ticket:u64,filter:gen-filter) -> result<u64,s32>`、`generation-trace: func(id:u64) -> result<generation-report,s32>` |
| C5 定向声音规则 | `sound_policy(H,In<SoundRule>)` | `sound_policy(H,&[SoundRule]) -> R<()>` | `sound-policy: func(player:u64,rules:list<sound-rule>) -> result<_,s32>` |
| C6 配额自查 | 组件宿主内部 `guest_budget(Budget*)`，不进服务端表 | 组件 SDK `budget() -> R<Budget>` | `budget: func() -> result<budget-view,s32>` |
| C6 同登记换代 | 组件绑定的导出 `save_state(Buf*)`、`restore_state(Bytes)`，原生只保留现有装载入口 | 组件 SDK `save_state(&self) -> R<Vec<u8>>`、`restore_state(&mut self,&[u8]) -> R<()>` | 独立可选迁移接口 `export save-state: func() -> result<list<u8>,s32>`、`export restore-state: func(data:list<u8>) -> result<_,s32>` |

| 项目 | 执行与返回 | 未使用时开销 | 安全边界与原版影响 | 人日 |
|---|---|---|---|---|
| C1 | 测试线程驱动模拟，录入用例版本、数据代、种子、初态、输入、期望与第一处差异。先支持普通菜单点击 | 只链接到测试进程，线上零入口 | 读。官方代码只在本地独立进程内求期望，插件无权加载任意类、访问文件或启动服务器。无对照领域标为不支持 | 6–10 |
| C2 | I 登记和读取，挂起、交付、采用或丢弃按导航所有者及序号关联。只抽取目标、活动和选定记忆的前后值 | 未激活的岛走原阶段，不在每个实体、行为和寻路节点判位。复用现有阶段边界 | 读。每插件每岛最多 16 个对象、每次 100 本地刻。禁止原始脑数据、任意玩家记忆及工作线程插件调用。无分阶段寻路时仅报告可观测部分 | 10–18 |
| C3 | I 登记与读取。最多 4096 格，记录有可解释信号属性的状态、前后功率、格与本地刻，缓存命中只报岛级摘要 | 方块变化批次一次空检查，不进每格更新、录制和重放内层 | 读。上限 100 刻，初次建立基线。同刻反复跳变可能抵消，不宣称给出完整电路因果图。不能因订阅关缓存或改传播顺序 | 7–13 |
| C4 | G 绑定自有加载票、读取回执。计算线程或内联任务只写摘要，阶段结束随结果交回 | 空请求使用原生成入口，无逐密度点、逐地物分支，不破坏批量求值 | 读。单柱、指定节点及最多 64 个已有采样点，标明阶段、位置、节点、结构或地物键及结果。已过阶段报告错过，不强制重算、不泄露世界种子，不缓存整柱 | 12–22 |
| C5 | I 给本连接装有限规则。声音创建处应用，`SoundRule` 只含声音键、类别和 0–1 音量倍率，0 表示抑制 | 在已覆盖的声音广播批次前测一次是否有规则。原共享编码和连接队列不变，无通用发包检查 | 表现。每人最多 16 条，按登记序合成，最多 8 种输出，超限保留原声并计数。保留顺序、位置、音高和种子。不碰签名、确认、压缩或已编码帧 | 7–12 |
| C6 配额 | guest 所在回调线程查看当前实例内存、任务、票、日志剩余量和上次超时计数 | 未安装宿主零成本，未调用只复用已有计数 | 读。只报告自己，标明实例级和 guest 级区别。导入侧工作量也要限额，避免通过宿主调用绕过执行预算 | 3–6 |
| C6 换代 | 人工管理操作发起，后台准备，G 在无该 guest 活跃调用的安全窗口换引用。迁移只在隔离的组件实例运行 | 不轮询文件。无换代能力的 guest 保持原分派，无新增原生事件位 | 控制。换代代码可改变后续玩法。拒绝跨 id、权限扩大、登记变化和不兼容状态。失败保留旧代。禁止暂停全服或卸载原生库 | 15–25 |

**跟踪记录的寿命。** C2–C4 返回的令牌属于发起插件和 guest 代。采用有界环形缓冲区，读操作按序号复制，不隐式消费。`TraceMeta` 给出最早、最新序号、覆盖数、时钟和结束原因。取样结束后保留至多 100 主控刻，停止插件时回收，单插件所有记录合计暂限 1 MiB。岛代失效时 C2、C3 结束，未交回的岛不阻塞查询。C4 在取消票、重载换代或 200 主控刻后结束。没有完整数据时明确报告缺失，不能补成零。

**换代的前提。** 现有 [guest 绑定](../plugins/wasm-host/host/src/host.rs)以固定索引分发，还有静态借用和回调令牌。先改为受生命周期保护的代际引用。新实例只可进行隔离的配置读取、登记演练、校验和迁移，不得在预检阶段调用有世界副作用的导入。比较登记的顺序、类型、优先级、命令树、作用域和 user。第一版要求旧代无在途任务、菜单、票、请求和迁移中的外部效果，无法确认就拒绝。新旧同时占用的内存也计入上限。迁移字节至多 256 KiB，单实例可迁移，池化仅允许显式无状态。若激活必须执行有外部副作用的生命周期，就保持开发重启。切换后的业务故障不能回滚已提交的世界写入。

**暂不公开的写能力。** C4 以后若需要生成修改，优先试验在装载期验证的纯数据规则，按种子、维度、区块和规则版本确定输出。必须解决已保存半成品续跑、结构邻列、缓存键和撤掉插件后的接缝。C5 先只覆盖明确列出的出站声音来源，入站继续在解码、校验后的现有语义事件处理。任意入站改写、每实体每刻回调、逐邻格否决、任意命令提权和跨岛同步借写均不列入 1.3。

## 6. 兼容、性能和失败处理

### 6.1 冻结规则

1. `bamboo_plugin_v1`、主版本 1、`PluginDescriptor` 和 `LoadInfo` 保持原样。新函数指针全部追加在 `set_event_items` 之后。64 位目标旧表长 808，首个新槽 100 从偏移 808 起，随后每槽 8 字节。保留 1.0 的 77、1.1 的 94 和 1.2 的 100 个原槽，禁止利用尾部填充。新回调类型先于使用它们的表声明。旧记录、内嵌值、数组步长、已发编号和错误语义都不动。
2. 1.3 插件声明需要小版本 3。读取新槽前核对实际 `size`、`abi_minor` 和函数指针。当前 SDK 装载时先检查完整表大小，再复制表。不要在旧宿主上先构造更长表引用再尝试降级。保留旧 SDK 构建的二进制在新宿主上的测试，反向只需明确拒绝需要 1.3 的插件。
3. 表中 181–186 为候选号，只在采纳时连续分配，分支并入前再次核号。新事件不扩展到 255 以上。运行时分类的 `COMMAND` 等内部下标依赖 `EVENT_COUNT`，不得把这些下标直接当作 B2 公共回调编号。非事件另定稳定类别。现有 128–255 监听字和方块监听位是两套内部结构，不用改旧 ABI。
4. 原生 Rust [EventData](../crates/bamboo-plugin/src/context.rs) 目前可以穷举匹配，直接加变体可能使旧源码重编失败。本提案把新增载荷放入单独、可扩展的 `ExtraEvent<'a>`，增加默认空实现的 `on_extra_event(&self,&ExtraEvent<'_>,u64) -> R<()>` 和 `on_extra_monitor`。普通监听器的编辑仍走专用 API。插件只为主动登记的新编号收到这组回调。组件 SDK 的事件枚举已允许扩展。
5. `wit/1.2.0`、旧组件 SDK 和旧导入语义冻结。1.3 的事件记录由同源契约生成，导入单独列准入表并校验命名、类型、列表转换和错误码。生成器必须按版本限定事件集合，避免改 `contract.rs` 后把 181 以上导出写回旧目录。组件宿主保留两套绑定，按组件声明的导入导出形状选择，**先选择绑定再运行一次清单核对**。不能要求旧 guest 导出新函数，也不能在执行过带副作用的 load 后换版本重试。
6. 组件宿主需校验自身版本、guest id、代号、令牌和调用阶段。共享原生身份下，服务、菜单、票和回调不能只看原生插件下标。回调令牌进入原生表前由宿主替换，定向事件附宿主可还原的关联值。登记演练不能重复开资源。`MONITOR` 必须在原生层拒绝提交，新编辑器同时加入组件故障撤销逻辑。

### 6.2 风险与取舍

| 失败场景 | 具体处理 |
|---|---|
| 在受限事件里想马上改世界 | 只提供有界快照、专门裁决或排下一次拥有目标的任务。不能把 `E`、`P` 或 `IG` 偷换成完整岛。主控临时拼岛也必须按原始范围查验 |
| 将快照当作交易，或把一次任务当作可靠投递 | 时间戳只做失效提示。写前比完整前值，跨岛按请求号去重和补偿。不引入跨岛锁、同步等待其他插件、两阶段全服事务 |
| 新能力迫使每个岛常驻大量状态 | 装载期冻结需要的视图，运行时只为已申请的实例或观察区分配。活动记录按字节和条数双限，明确过载时是拒绝、丢样、保留原行为还是结束 |
| 原生回调不返回、组件超时或资源不足 | 原生仍是信任边界，只能撤销后续权限，不能安全抢占。组件按现有预算中断。通知可丢，交易不可靠通知完成清理。B6 若用于保密频道，须默认阻止公开发送后单独投递，不能依赖可能跳过的筛选回调 |
| 多个插件同时改一个结果 | 列表只取子集，B5 数值只缩小，A6/B9 同时只有一个所有者。写入冲突返回失败，不静默覆盖。把成功提交的世界写与可撤销的事件编辑分开 |
| 数据包换代、玩家重连、岛判死、关服 | 明确资源归属和代号。失效即拒绝旧请求，先关入口再回收令牌。世界侧清理不依赖客体再执行一次，沿用现有停服时限 |
| 组件可调用低成本入口反复制造高成本工作 | 现有预算会扣除导入中的宿主时间。按 guest 额外计每回调请求数、扫描格数、返回字节与在途任务，计费在分配和求值之前执行，不增加服务端开关 |

### 6.3 后续实现的验收清单

本轮只审方案。以下是实现时应验证的门槛，没有把目标数字当成已跑的性能结果。

| 验收面 | 正对照 | 必须检出的负例 |
|---|---|---|
| ABI 与组件 | [三代前缀与尾部填充检查](../crates/mc-bamboo-plugin-abi/tests/header.rs)、旧二进制、1.2 组件与新组件同服，字段与事件清单反查 | 缩短表、空指针、复用尾部填充、旧组件被错误要求提供新导出、组件清单谎报版本 |
| 空路径 | 无插件、装而未用、仅监听无关事件、原生空观察、组件空观察分别对照同配置基线。复用[分配核对](../crates/mc-bamboo-game/src/world/plugin/path_tests.rs)，固定输入交替测指令、分配、刻耗时分位数与吞吐 | 无订阅新增堆分配、锁、取时、世界随机消耗、循环内包或实体分支、未使用的常驻追踪表。用重复基线确定噪声，持续可复现退化须定位，不放宽原比较 |
| 并行与次序 | 齐步、分离、混合，精确和多助手分别与各自无插件基线比。适用时复用[有序事件](../crates/mc-bamboo-game/src/world/plugin/ordered_events.rs)和[伤害](../crates/mc-bamboo-game/src/world/plugin/ordered_damage.rs)用例 | 在助手执行插件、多答一次、回调顺序颠倒、切回精确驱动、缓存失效、随机流或实际帧变化 |
| 所有权 | 延期拆分、拆入已存在的岛、永久合并、命令借还、在途传送、欠刻追赶和判死。核对主控序列及每个岛内部次序 | 临时借岛误发事件、旧代令牌重用、重复周期重叠、越岛取格、旧连接接到回执、交接时泄漏票 |
| 玩法和副作用 | 普通菜单与无插件逐槽、光标、回包核对。虚拟商店验证关闭、拖拽、换手、快速点击、重入和余额冲突。进度看奖励、公告、同步与持久化 | 错误槽、截断列表、过期菜单、重复领奖、预览消耗随机、逐格写到一半失败、编辑回滚后仍改变掉落 |
| 隔离和预算 | 两个 guest 同名键、相同 user、同槽号、嵌套、单实例繁忙、失效代和配额耗尽。确认只影响发起者 | 跨 guest 读写或取消、越权回复、错误组件被停用、坏长度或非有限输入导致 panic、导入超额后继续分配 |
| 官方对照 | 菜单、战利品、寻路、地形等各自按已有领域对照同版本初态及结果。组件与原生另测相同业务输入 | 故意取消动作、改一个槽或扰动一处随机流时，报告首个差异。混合驱动不强行比较无保证的跨岛全序 |

## 7. 待拍板

| 决定 | 可选范围和建议 | 取舍 |
|---|---|---|
| 1.3 冻结线 | 建议 A 批整体。也可先发查询、调度、快照与组件补齐，把商店两项后移 | 后移 A5、A6 可少约 15–25 人日，作者仍缺安全交易和交互菜单 |
| 岛任务失效语义 | 建议任一参与岛永久拆合都让旧代任务退役。另一方案由保留原编号的一方继承 | 退役要求重排，最容易避免重复奖励。需要连续运行的逻辑可选位置或 UUID |
| 公开名单与视图精度 | 建议默认只给已公布在线身份，精确位置仅本岛。是否为管理插件开放单独的跨岛坐标快照 | 后者要定义隐身、旁观、更新频率和访问策略，不建议混入基础名单 |
| 是否纳入伤害编辑 | 建议 B5 先做仅减伤原型，证明并行和空路径后再决定。另一选择继续只有取消 | 预计 12–20 人日，涉及预演、提交、附带效果和旧事件次序，风险高于单纯新增查询 |
| 组件换代和生成、包写入 | 建议先做配额自查、生成取样和白名单声音规则。换代须另定管理入口并证明隔离。暂不开放任意生成改写及通用包钩子 | 修改范围越大，越难保留共享编码、可重复生成、存档可续跑和现有故障边界 |
