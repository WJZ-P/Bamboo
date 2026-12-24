# 进度系统（advancements）第一期

对应官方 26.3（`protocol 777`，`DataVersion 5023`）。本文写设计和已知差异；
配方书原定第二期，后来随 `/recipe`（分支 `commands-small`）和 `recipe_book.rs` 做完了，见文末。

## 模块边界

照配方系统的先例拆成三层：

| 层 | crate | 内容 |
| --- | --- | --- |
| 纯数据 | `mc-bamboo-advancements` | 全服只读共享树（1866 个进度、4045 个判据、126 个显示节点、5 个有显示的根 + 1 个无显示的 `recipes/root`、58 种触发器注册表）、`TreeNodePosition` 排版、单个玩家的 `AdvancementProgress` 与进度档案 JSON 编解码 |
| 协议 / 文件 | `mc-bamboo-protocol`、`mc-bamboo-storage` | 三个网络包；`players/advancements/<uuid>.json` 的读写 |
| 运行时 | `mc-bamboo-game` | 每名玩家的 `PlayerAdvancements`（监听表、可见性、增量包）、触发器接入、奖励、公告、`/advancement` 命令、进服 / 存盘 / 退出 |

树用 `OnceLock`，三种岛模式（齐步、精确、并行）共用同一份只读数据。玩家状态挂在
`Player` 上，随玩家整行在岛之间搬动，触发发生在玩家所在的岛线程上。命令给别的岛上的玩家触发的
事件跟着他回到自己的岛，在他的下一刻派发；当场就判的（`/recipe`、`/give`）遇到带 `player` 谓词的
判据也留到那时再判，因为谓词要看他脚下的方块和群系；奖励里的战利品表同样留到那时再抽
（`PlayerAdvancements::owed_loot`）。中间被 `/advancement revoke` 的不再判，中间断线的在存盘前当场
算完（`advancement_triggers::settle_before_leaving`）。公告走
`chat::broadcast_system_message` 的跨岛广播：自己岛上的人当场收到，别的岛上的人在这个岛交回时收到
（`Links::tell_others`，死亡消息同此），同一刻后进服的人不收。`/advancement` 只读写玩家状态和出站链路，借岛规划器把它归到 `Players` 类，不会一律退回全拼。

## 和官方的对应

- **数据加载**：和配方、战利品表一样由 `mc-bamboo-vanilla` 的生成器导出
  `data/minecraft/advancement/**`，编进 `mc-bamboo-data::ADVANCEMENTS_JSON`；
  内部保留数据包原有的对象键序和 requirements 顺序。运行时解析父子、判据、
  requirements、显示、奖励。
- **显示排版**：官方 `TreeNodePosition` 是 Buchheim/Walker 树布局
  （`firstWalk` / `apportion` / `secondWalk` / `thirdWalk`），已按 26.3 字节码
  逐条移植到 `layout.rs`。无显示节点不下沉，把它的显示后代挂到当前层。
- **兄弟顺序**：官方 `AdvancementNode.children` 是 `ReferenceOpenHashSet`（身份哈希），
  每次启动都可能不同，所以「同样的兄弟顺序进去算出同样的坐标」才有意义。
  Bamboo 正式运行选**按进度 id 字典序**这一种确定的顺序；任何一种顺序都在官方的
  可能范围之内。`advancement-oracle` 用默认 JVM（不加 `-XX:hashCode`），至少跑 3 个
  独立 Java 进程；默认 JVM 在这台机器上的身份哈希发号序列是稳定的，连续三次进程
  会给出完全相同的顺序，所以给 Java 侧加了一个 `salt` 参数：先往一个
  `ReferenceOpenHashSet` 插 `salt` 个短命对象，再构造 `ServerAdvancementManager`。
  这仍然是不带任何 `-XX:hashCode` 参数的默认 JVM，只是扰动了发号序列，三次
  （`layout 0 / 7 / 14`）因此拿到三组不同的兄弟排列。报告打印三次的顺序摘要。
  上一位的实验（`-XX:hashCode=2` 时官方两次自己比自己 0 不一致）是这条结论的旁证，
  对拍不依赖它。

  另一个坑：官方 `AdvancementNode.children` 的身份哈希集合在两个不同时刻遍历，
  顺序未必相同（`run()` 会重新构造一棵 `TreeNodePosition` 树）。所以 Java 侧
  **从跑完三步的那棵官方排版树本身**反射导出每个显示节点的直接孩子顺序，和
  `x` / `y` 一起输出；Rust 侧拿同一份顺序当输入。之前分别导出 order 和坐标时，
  少数节点的 y 差 0.5，实际是比较了两棵不同顺序的树，不是排版算法有差异。
- **存档**：26.3 字节码 `LevelResource.PLAYER_ADVANCEMENTS_DIR` 是
  `players/advancements`，所以路径是 `<世界>/players/advancements/<uuid>.json`
  （任务书里写的 `<世界>/advancements/` 是旧版本路径）。格式照官方
  `PlayerAdvancements$Data.CODEC`：`criteria`（判据名 → `yyyy-MM-dd HH:mm:ss Z`，
  本地时区）、`done`、末尾的 `DataVersion`。登录读（连接任务读盘并解析）、存盘写、退出写。
  读到未知进度照官方打日志后跳过；未知判据按当前进度定义的 requirements 清掉。
- **网络包**：`UpdateAdvancements`（首包 `reset=true`，之后增量，`added` 带坐标、
  `removed`、`progress`、`showAdvancements=true`）、`SelectAdvancementsTab`
  （可选 id）、`SeenAdvancements`（客户端打开 / 关闭标签页）。可见性照
  `AdvancementVisibilityEvaluator`：从根压栈，完成 → SHOW、无显示或 `hidden` → HIDE，
  其余 NO_CHANGE；未完成节点向上最多看两级。
- **玩家进度**：`progress` / `visible` / `progressChanged` / `rootsToUpdate` /
  `activeTriggers` 对应官方 `PlayerAdvancements` 的同名可变状态；注册与注销时机照
  `registerListeners` / `unregisterListeners`，已完成的进度不再监听。
  没有进度的玩家听的都一样，这张表每棵进度树只建一次，进服时照抄再去掉做完的。
  `flushDirty` 首包即使三类变化都空也要走一遍，但三者全空时不发包；
  退出方法前清 `isFirstPacket`。
- **触发器**：`tick` 每刻触发（26.3 字节码的 `ServerPlayer.tick` 没有模 20，
  任务书写「每 20 刻」是旧版本行为），`location` 每 20 刻触发一次。
  第一个玩家 tick 的 `recipes/decorations/crafting_table` 的无条件
  `unlock_right_away` 判据因此会完成，首包跟着带上它。
- **奖励**：经验照官方 `giveExperiencePoints`；`recipes` 照 `ServerPlayer.awardRecipesByKey`
  记进玩家的配方书（`crate::recipe_book`，存进玩家文件的 `recipeBook`，新配方触发
  `recipe_unlocked` 并发 `recipe_book_add`）；`loot` 按世界当前那一代的表求值后
  `give_or_drop`，`function` 见已知差异。
- **公告**：`chat.type.advancement.task/goal/challenge`，受规则
  `minecraft:show_advancement_messages` 控制，走逐玩家的跨岛广播。
- **命令**：`/advancement grant|revoke <目标> only|from|through|until|everything
  [进度] [判据]`，反馈与失败消息照官方键。
- **对拍**：`mc-bamboo-vanilla advancement-oracle java [--runs N] [--show N]
  [--break-layout]`，进程内加载官方 `ServerAdvancementManager`，不启动真实服务端、
  不接受 EULA。`--break-layout` 打乱排版里第一棵根的兄弟顺序，坐标和包字节必须报出来；
  `--break-definitions`、`--break-packet`、`--break-save` 是另外三处独立改坏确认。
  `command-oracle` 另加 12 条 `/advancement` 语法题：Java 侧用官方 Brigadier
  `AdvancementCommands.register` 的 dispatcher 解析，Rust 侧用 Bamboo 命令树解析并比较
  `ok` / `trailing:<光标>` / `error`。
  `advancement-command-oracle` 在官方假世界 / 假玩家（`ExecuteOracle.java advancements`，
  不启动真实服务端、不接受 EULA）里执行整条 `/advancement`：20 组
  grant/revoke × only/from/through/until/everything × 单判据 / 连带命令，外加重复发放、
  找不到判据、挑战边框和没有显示信息的进度；Bamboo 走真正的命令入口，比较整条反馈
  （翻译键和每个参数：进度名、玩家名或人数、判据）和执行后的完成进度集合；
  `--break-self-test` 改坏一处。官方假世界的玩家表是空的，`@a` 选不到人，多玩家的
  `to.many` 只有单元测试。成功只数有改动的玩家、失败数全部目标（官方
  `CommandResponseTracker` 的 `NON_ZERO` / `ANY`）。反馈键按 26.3
  `AdvancementCommands$Action` 拼出来的 24 个键选，形如
  `commands.advancement.<grant|revoke>.<criterion|one|many>.to.<one|many>.<success|failure>`：
  第一段是动作，第二段是**进度数**，第三段是**玩家数**。

## 58 种触发器的接入表

「已接」= 有事件入口且会判定；「部分」= 有判定和一部分入口；「不做」= 没有入口，只解析。
所有 58 种的判据 JSON 都能解析；条件字段没建模时一律判为不匹配，不白送判据。
判据里的 `player` 谓词在游戏里按真实世界求值（见下文）。

| 触发器 | 状态 | 入口 / 缺失 |
| --- | --- | --- |
| `tick` | 已接 | `advancements::tick`，26.3 每刻 |
| `location` | 已接 | `advancements::tick`，每 20 刻；条件全在 `player` 谓词里（群系、结构、坐标、脚下方块、装备） |
| `inventory_changed` | 已接 | `inventory_triggers::broadcast`：物品栏哪几格和上次不一样就拿那几格触发，不管东西怎么来的，见下文「物品栏变化」 |
| `recipe_unlocked` | 已接 | `recipe_book::add_recipes`：`/recipe`、进度奖励、取出熔炉产物 |
| `recipe_crafted` | 已接 | `menu/station/crafted.rs::trigger_recipe_crafted`：工作台、锻造台取结果，熔炉的 `awardUsedRecipesAndPopExperience` |
| `placed_block` | 已接 | `interaction::on_use_item_on` 放置成功（`BlockItem.place`，放下的那一格）；打火石点火、桶倒液体的 `PLACED_BLOCK` 没接（官方进度的判据都要特定方块物品，只有数据包碰得到） |
| `item_used_on_block` | 已接 | `interaction::record_block_use_triggers`：方块 `useItemOn` 或物品 `useOn` 成功，点中的那一格、用前的物品副本、用后的状态；蜜脾、方块变换组件（斧、锹、锄）和剪刀另在改方块前按改前的状态触发一次 |
| `any_block_use` | 已接 | `interaction::record_block_use_triggers`：右键方块结果 consumesAction |
| `default_block_use` | 已接 | `interaction::record_block_use_triggers`：`used_without_item` 且主手、结果 consumesAction |
| `consume_item` | 已接 | `player_consume::complete` |
| `slept_in_bed` | 已接 | `sleep::on_sleep_in_bed` |
| `effects_changed` | 已接 | `player_effects::give` / `clear`（实际移除时） / `tick`（到期、换下层效果、600 刻补发，每次一条）和不死图腾：事件带玩家此刻的全部效果，`effects` 照 `MobEffectsPredicate`；`addEffect(effect, source)` 的来源照官方接上（生物近战命中、药水箭和光灵箭、喷溅药水、药水云、潜影贝导弹、凋灵之首、河豚、幻术师、海豚、远古守卫者、监守者，投射物和药水云按 `getEffectSource()` 先看主人），美西螈的 `applySupportingEffects` 以美西螈为来源，「美西螈的援助」能完成 |
| `player_hurt_entity` | 已接 | 受伤那一方的 `hurtServer` 末尾（官方 `LivingEntity.hurtServer`）：生物在方块层 `living::hurt_living`（`Effect::Advancement` 回传），玩家在 `player_hurt::hurt_player_damage`；近战、箭、三叉戟和其他由玩家造成的弹射物伤害都走这里。`damage` 是 `DamagePredicate`（`dealt` / `taken` / `blocked` / `source_entity` / `type` 的标签、直接实体、造成者、`is_direct`），直接实体和造成者按 uid 查完整描述（含装备），落地中的箭 / 三叉戟带自己的类型 |
| `player_killed_entity` | 已接 | `Effect::KillScore` → `player_death::award_mob_kill`（官方 `awardKillScore`），只在真打死时报；死者描述带头盔槽的整堆物品（「自愿流放」判灾厄旗帜的组件），别的装备槽算没建模 |
| `player_interacted_with_entity` | 已接 | `interaction::on_interact_entity` 交互成功 |
| `started_riding` | 已接 | `riding::mount` |
| `shot_crossbow` | 已接 | `player_weapon::shoot_crossbow`，判 `item` 物品谓词 |
| `using_item` | 已接 | 使用中的每一刻（`ServerPlayer.updateUsingItem`）：`player_consume::tick`（望远镜、食物、山羊角等）和 `player_weapon::tick`（弓、弩、三叉戟、盾），没有判据在听时不拼事件 |
| `enchanted_item` | 已接 | `menu/station.rs::record_enchanted_item`：在附魔台上附魔成功，传附好的物品（书已经变成附魔书）和花掉的等级，判 `item` 和 `levels`；`/enchant` 和铁砧官方不触发 |
| `tame_animal` | 已接 | `MobInteraction::tamed`（狼、猫、鹦鹉，带品种组件）/ `MobEvent::Tamed`（马科、鹦鹉螺） |
| `bred_animals` | 已接 | `Effect::BredAnimals`：繁殖落地时按喂食者 UUID 触发（自己没有喂食者时算伴侣的）；海龟、青蛙、嗅探兽不当场产幼崽，`child` 为空 |
| `entity_killed_player` | 已接 | `player_death::die_in`：击杀者实体类型经 `HurtParts` 回传 |
| `entity_hurt_player` | 已接 | `player_hurt::hurt_player_damage`：实际扣血时报，`damage` 和 `player_hurt_entity` 同一套 `DamagePredicate` |
| `used_totem` | 已接 | `player_totem`：不死图腾救命时 |
| `killed_by_arrow` | 已接 | `Effect::KilledByArrow`：箭击杀实体时回传射手、受击者类型与武器 |
| `item_durability_changed` | 已接 | `durability::run` 比较两只手前后的 `damage` 值 |
| `fall_from_height` | 已接 | `player_environment::on_land`：落地时按下落距离与起点 y 触发 |
| `thrown_item_picked_up_by_player` | 已接 | `drops::pickup_nearby`：玩家收下掉落物时触发 |
| `thrown_item_picked_up_by_entity` | 已接 | `LivingEntity.onItemPickup`：生物或玩家捡起玩家亲手扔出的物品，给扔出者检查掉落物和拾取实体 |
| `summoned_entity` | 已接 | `Effect::SummonedEntity`：南瓜图案生成铁 / 雪 / 铜傀儡（5 格）、凋灵头图案（50 格） |
| `target_hit` | 已接 | `Effect::TargetBlockHit`：玩家的弹射物打中标靶时带信号强度和弹射物 |
| `enter_block` | 已接 | `player_move::apply_inside_cells`：`checkInsideBlocks` 走进的每个方块都报一次，没有判据要的方块不拼事件 |
| `filled_bucket` | 已接 | `Effect::FilledBucket` / `MobInteraction::filled_bucket`：装流体与装生物桶 |
| `crafter_recipe_crafted` | 已接 | `Effect::CrafterCrafted`：合成器吐出产物时给 17³ 内玩家 |
| `construct_beacon` | 已接 | `Effect::ConstructBeacon`：信标激活时给范围内玩家带当前塔层数 |
| `used_ender_eye` | 已接 | `player_ender_eye::use_eye`：抛出末影之眼后传水平距离平方 |
| `cured_zombie_villager` | 已接 | 僵尸村民转化完成的 `MobEvent`（`entity_tracking`） |
| `villager_trade` | 已接 | `merchant`：取出交易结果 |
| `changed_dimension` | 已接 | `dimension_change::arrive`：换维度到达时带来去两个维度键 |
| `nether_travel` | 已接 | 下界 → 主世界且记着进下界的位置时，起点是那个位置，`distance` 量到到达点 |
| `fishing_rod_hooked` | 已接 | `player_fishing`：收竿钓上物品或钩住实体 |
| `ride_entity_in_lava` | 已接 | `advancement_triggers::track_lava_vehicle`：载具在岩浆里时每刻 |
| `spear_mobs` | 已接 | `player_attack`：长矛冲刺命中后带还活着的被刺实体数（官方不判数量，0 也报），判 `count` |
| `brewed_potion` | 已接 | `menu/station.rs`：从酿造台药水格取走带 `POTION_CONTENTS` 的物品（`PotionSlot.onTake`，含 Shift 快速移动） |
| `player_generates_container_loot` | 已接 | `container_loot::unpack_at_for_player` / `unpack_entity_container_for_player`：玩家打开带战利品表的箱子（双箱两半各一次）、运输船、容器矿车；`interaction::mining::destroy_block`：非创造模式挖掉还带着表的潜影盒（`ShulkerBoxBlock.playerWillDestroy`）；`player_consume::brush_tick`：考古刷子第一下解包可疑方块的考古表（`BrushableBlockEntity.unpackLootTable`） |
| `hero_of_the_village` | 已接 | `raid::give_hero_of_the_village`：袭击胜利时给非旁观的英雄 |
| `levitation` | 已接 | 新加上漂浮时 `player_effects` 记下刻数和位置，去掉时清掉；`advancements::tick` 每刻带起点和持续刻数触发 |
| `slide_down_block` | 已接 | `player_move::apply_inside_cells` 的蜂蜜块：贴着侧面往下滑、游戏时间是 20 的倍数（见已知差异） |
| `bee_nest_destroyed` | 已接 | `interaction/mining.rs`：生存挖掉蜂巢 / 蜂箱，带扣耐久前的工具和巢里剩下的蜂数 |
| `lightning_strike` | 已接 | `entity/lightning.rs`：闪电消失那一刻给 256 格内玩家，带闪电（引着的格数）和 15 格盒里没被劈的旁观者（`Effect::Advancement`） |
| `channeled_lightning` | 已接 | `entity/lightning.rs`：`cause` 是玩家的闪电每刻劈中实体后（`Effect::Advancement`） |
| `fall_after_explosion` | 已接 | 爆炸效果给被炸到的玩家记炸点和爆炸来源类型（`onExplosionHit`）；`advancements::tick` 里摔落距离刚变正时触发（`trackStartFallingPosition`） |
| `kill_mob_near_sculk_catalyst` | 已接 | `sculk_catalyst.rs`：催发体收到 `ENTITY_DIE`、经验大于 0、最后伤害它的是玩家（`Effect::Advancement`） |
| `avoid_vibration` | 已接 | `game_event/dispatch.rs`：潜行的玩家发出可忽略的振动、传到手上空闲的幽匿感测体或监守者（在挡振动判定之前） |
| `allay_drop_item_on_block` | 已接 | `allay_ai::throw_item`：悦灵扔出物品后给喜欢的玩家，带落点下面那格和物品（`Effect::Advancement`） |
| `player_sheared_equipment` | 已接 | `MobInteraction::sheared_equipment`：剪刀剪下狼铠 / 马铠 / 鞍 / 挽具、硫磺方块吐出方块 |
| `voluntary_exile` | 已接 | `raid.rs`：第一波刷出来之前吸收袭击之兆（官方 `Raid.absorbRaidOmen` 的 `CriteriaTriggers.RAID_OMEN`）；核心进度不用它（「自愿流放」用 `player_killed_entity`），判据只有 `player` 谓词 |
| `impossible` | 不做 | 永不触发 |

**对拍覆盖**：`advancement-trigger-oracle` 用官方 `Criterion.CODEC` 解析出的真实实例判定，
内置进度的判据之外另有一组附加判据（内置进度没用到的触发器和条件：`any_block_use`、
`default_block_use`、`used_ender_eye`、`voluntary_exile`，以及效果、交易、钓鱼、信标、
换维度、下界旅行、配方解锁的其他条件写法），58 种触发器都有题（`impossible` 官方永不触发，
题目恒为假）。方块交互类四种（`placed_block`、`item_used_on_block`、`any_block_use`、
`default_block_use`）的 `location` 在官方假世界里由 `OracleLevel.BLOCK` 给出事件那一格（方块名
加可选的 `properties`），上下文照字节码（`ADVANCEMENT_LOCATION` 带 `TOOL`，`BLOCK_USE` 不带），
内置的涂蜡、脱蜡、磁石、荧光告示牌、采蜜、重生锚、宝库、播种等判据都有判真的题。

游戏里这四种事件带位置、触发那一刻的方块状态 ID 和手里物品的副本
（`advancement_triggers::record_block_use`），`location` 在派发时用 `mc-bamboo-loot` 在真实
世界上求值（`ORIGIN` 是那一格中心、`THIS_ENTITY` 是玩家、`BLOCK_STATE` 是记下的状态、`TOOL`
是物品），那一格钉成记下的状态（`PinnedBlock`），所以先触发、后改方块的涂蜡也按改前的铜块判。

方块层和实体层要给某名玩家报进度时发 `Effect::Advancement { player, event }`
（`mc_bamboo_blocks::AdvancementEvent`），实体带 uid 和当时的类型，游戏层
`advancement_triggers::record_block_event` 再拼事件原文；原来那几种专用效果
（`BredAnimals` / `SummonedEntity` / `KilledByArrow` / `CrafterCrafted` /
`ConstructBeacon` / `TargetBlockHit`）照旧。其余入口直接 `record` 或经
`HurtParts::pending_triggers`，统一由 `Region::pending_triggers` 的 `drain` 在玩家 tick
末尾派发；`tick`、`location`、`levitation`、`fall_after_explosion` 在玩家 tick 里当场派发，
顺序照官方 `ServerPlayer.tick`。

**物品栏变化**：官方 `AbstractContainerMenu.broadcastChanges` 拿菜单每一格和 `lastSlots` 比，不一样就
通知 `ServerPlayer` 的 `containerListener`；那一格属于玩家自己的物品栏（不算合成格和结果格）时触发一次
`INVENTORY_CHANGED(物品栏, 变化的那一堆)`。`inventory_triggers` 照做：每名玩家记着上次触发时的物品栏
（`TriggerTracking::inventory`，不存档，进服和重生时是空的，所以身上每一堆都触发一次；新开菜单时背包
36 格里的每一堆也再触发一次），在 `advancements::tick` 里 `tick` 触发器之前比一次，菜单点击、`/give`、
`/clear` 之后当场再比一次。捡起、合成、熔炼取出、开箱、交易、钓鱼、穿装备、死亡清空都从这里走，
入口不用各自去报。物品栏的可变借用会记一个标记，没有标记的刻只看一个布尔就返回。
判定照 `InventoryChangeTrigger$TriggerInstance.matches`：先比 `slots`（43 格里满的、空的、有东西的
格子数）；没有物品谓词就算过；只有一条时只看变化的那一堆，数量也算；有几条时物品栏里每条都要有
东西满足。一千九百多条判据每棵进度树编译一次，按物品编号分好，一次变化只看写着那样物品的几条。

**`player` 谓词**：官方每个触发器实例都先判 `player` 谓词
（`EntityPredicate.createContext(player, player)`）。游戏里 `advancement_triggers::fire`
先按事件判触发器自己的条件，过了的再用 `mc-bamboo-loot` 的 `LootItemCondition` 在
真实世界上判 `player` 谓词：玩家视角是 `command::predicate_view::advancement_player_view`
（和 `/execute if predicate` 同一份，补上载具，不建 NBT 和槽位），世界是 `CommandLevel`。
群系、结构、坐标、脚下方块、装备、视线（望远镜）、载具和乘客（山羊坐船）都看得到。
每条判据的 `player` 谓词在整棵树第一次用到时解析好缓存。

`advancement-trigger-oracle java` 用官方 `ServerAdvancementManager` 里
`Criterion.CODEC` 解析出的**真实触发器实例**，在 JVM 内的假世界、假物品栏和
`LootContext` 上反射调用实例自己的 `matches`，对固定事件输入判定，导出 58 种触发器共
20934 条判定（内置判据加 36 条附加判据），并按触发器打印官方判真 / 判假的条数；Rust 侧
`advancement_triggers::matches_trigger` 复用正式判定规则逐条复放，0 不一致；`inventory_changed` 的
题里物品栏有好几堆、指明哪一堆刚变，格子数照官方 `trigger` 的数法数；
`--break-self-test` 改坏一处能报出来。新接的 13 种和 `spear_mobs` 每种至少一条判真，
除了四种官方判据没有条件的（`brewed_potion`、`hero_of_the_village`、`avoid_vibration`、
`kill_mob_near_sculk_catalyst`，没有能判假的输入）每种至少一条判假。对拍里的 `player`
谓词仍按事件里的玩家描述判（`matches`）；真实世界那一路由端到端测试和谓词对拍覆盖。
`loot` 奖励接了现有的 `LootTable::get_random_items_with_seed` +
`inventory::give_or_drop`。

游戏内端到端测试走真实事件来源、跑一次进度 tick，检查官方进度完成并且
`update_advancements` 里带着它：`advancement_trigger_tests.rs`（取药水、开堡垒箱子、
漂浮 50 格、风弹炸起后下落、潜行过幽匿感测体、悦灵送蛋糕、蜂蜜块滑落、平原群系、
穿皮革靴站细雪）、`world/inventory_trigger_tests.rs`（捡原木学会木板、捡圆石得石器时代、合成、
熔炉取出、箱子 Shift 拿出、交易、`/give`、带着东西进服、附魔台，齐步和分离两种驱动各跑一遍）、`interaction/advancement_tests.rs`（精准采集蜂巢、闪电与村民、
引雷劈村民、催发体旁杀僵尸、剪狼铠、挖带堡垒表的潜影盒（创造模式不给）、打死戴灾厄旗帜的
掠夺者（白旗帜不给）、满弓射中僵尸、扔三叉戟打中僵尸，驯服鹦鹉，海龟、青蛙、嗅探兽繁殖，以及原有的驯服 / 繁殖 / 装桶）、
`raid.rs`（袭击胜利）。

## 已知差异

- **触发器覆盖**：58 种全部能解析并建监听；57 种（除 `impossible`）在 `CONNECTED_TRIGGERS` 里，其中
  生物捡东西都经 `pickup::take_ground` 落地，`thrown_item_picked_up_by_entity` 覆盖官方调 `onItemPickup` 的各条捡法（通用、狐狸、熊猫、袭击者、海豚、硫磺方块怪、村民 / 悦灵 / 猪灵）。条件字段没建模时一律判为不匹配，不白送判据。
- **事件描述里的实体谓词**（`matches` 判 `player` 以外的实体条件）：建模了
  `minecraft:entity_type`（名字、`#标签`、列表）、`distance`、`vehicle`、`location` 的维度、
  `flags`、`equipment`（生物描述带各槽物品堆，能判狼铠的耐久；玩家描述带物品名；击杀事件带死者头盔与击杀时的距离）、`components` 里猫 / 狼 / 青蛙的品种、
  `type_specific/lightning` 的 `blocks_set_on_fire`。没建模的：`lightning_strike` 的
  `entity_struck`（官方判据不用）。官方 26.3 全部判据里 `player` 以外用到的实体子谓词
  （含伤害来源的 `direct_entity` / `source_entity`）就是上面这些，没有卡在「没建模」上的官方进度；
  `advancement_triggers::tests::official_entity_predicates_are_all_modelled` 逐条检查，官方以后
  用到新的子谓词（比如别的品种组件）会报出来。`player` 谓词走 `mc-bamboo-loot`，官方用到的是
  `location`（群系、结构、坐标、维度）、`stepping_on`、`equipment`、`vehicle` / `passenger` 和
  `type_specific/player` 的 `looking_at`，都能求值。
- **伤害谓词**：`DamagePredicate` / `DamageSourcePredicate` 按 26.3 字节码建模（`dealt` /
  `taken` 先转 `double` 再比；`source_entity` 和 `type` 里的实体为空不匹配）。生物不举盾，
  `blocked` 恒假。已经死掉 / 被移走的受伤生物只剩类型和维度。
- **蜂蜜块滑落**：Bamboo 不在服务端跑玩家的 `travel`（`deltaMovement` 没有重力），
  `isSlidingDown` 的 `getOldDeltaY(dy) < -0.08` 改用这一刻客户端报的竖直位移判断，
  滑落时两者都是上一段真正用来移动的竖直速度。
- **只有数据包碰得到、没接的触发点**：打火石点火和桶倒液体的 `placed_block`；玻璃瓶装龙息时对龙息云的
  `player_interacted_with_entity`。核心进度的判据都不看这几处。
- **爆炸摔落**：`currentExplosionImpactPos` / `Cause` 不存档（官方存）；开始下落的位置
  在摔落距离归零时清掉，代替官方的 `resetFallDistance`；创造模式飞着、旁观者被炸到时
  官方也记炸点，Bamboo 只给爆炸包里有击退的玩家记。
- **触发器 oracle 覆盖**：`advancement-trigger-oracle` 的 20934 条判定覆盖全部 58 种触发器；
  方块交互类的 `location` 只在事件那一格上出题（假世界别的格子也答这个方块，带偏移的
  `location_check` 没有题）；`effects_changed` 的
  `source` 在游戏里的来源由单元测试覆盖（`advancement_trigger_tests`）。
- **`function` 奖励**：照官方 `AdvancementRewards.grant` 的顺序最后执行，用拿到进度那一刻的
  数据代和玩家的位置、维度、朝向（`advancement_rewards.rs`）；内置 26.3 定义里没有 function 奖励，
  这条路径由数据包触发。
- **配方书**：奖励的配方和 `/recipe` 共用玩家的服务器端配方书，存进玩家 NBT 的
  `recipeBook`（官方 `ServerRecipeBook.Packed.CODEC`）；新解锁的配方照官方
  `ServerRecipeBook.addRecipes` 发 `recipe_book_add`（带通知和高亮标志）。
- **统计、遥测事件**：`sends_telemetry_event` 照官方编码进包，但服务端不上报遥测。
- **命令执行对拍的范围**：假玩家的物品栏 / 实体数据只初始化到能跑
  `/advancement` 的程度，`grant @s everything` 会走到配方奖励里更深的字段，
  所以执行对拍用 `revoke everything` 预置状态 + `only/from/through/until`
  组题；`everything` 的语法题仍在 `command-oracle` 里覆盖。
- **群系**：`location` 的群系从 `CommandLevel` 查真实群系，但超平坦世界里区块的群系表
  固定是 plains，其它群系只由已生成的噪声世界区块给出；结构判定用已交付区块里的结构引用，
  结构标签（`#`）没导出，问到就判不匹配（官方判据没用）。

## 第二期（配方书）

已做：配方书的网络包（`recipe_book_settings` / `add` / `remove`，客户端的
`recipe_book_change_settings` / `recipe_book_seen_recipe`，见 `recipe_book.rs`）、奖励配方写进玩家 NBT 的
`recipeBook`、`/recipe`、`place_recipe`，以及工作台、锻造台和熔炉一类的 `recipe_crafted`。

### 26.3 实体谓词核对

逐份检查 1866 个官方进度文件的判据条件。以下 8 个进度用到实体组件或装备，包括玩家和伤害直接来源。它们的这些条件都能判定。

| 进度 | 判定依据 |
|---|---|
| `husbandry/complete_catalogue` | 驯服猫的 `cat/variant`，11 个品种各一条 |
| `husbandry/whole_pack` | 驯服狼的 `wolf/variant`，9 个品种各一条 |
| `husbandry/leash_all_frog_variants` | 交互前手持拴绳，目标为青蛙，按 `frog/variant` 分 3 种 |
| `husbandry/repair_wolf_armor` | 交互后身体槽为狼铠，`damage` 等于 0 |
| `adventure/voluntary_exile` | 死者头槽是白旗，八层 `banner_patterns` 和 `item_name` 都相等 |
| `adventure/overoverkill` | 伤害直接来源的主手持重锤 |
| `adventure/walk_on_powder_snow_with_leather_boots` | 玩家脚槽穿皮革靴，另查脚下方块 |
| `nether/distract_piglin` | 两种触发方式都排除四个护甲槽任一个穿着 `#piglin_safe_armor` 的玩家 |

前三项的交互回归逐个核对 23 条判据和最终完成时机。实体组件按组件值相等判定，装备先取槽位，再对物品堆求值。猫、狼和青蛙的叫声、项圈颜色及其他生物的花色都不在官方进度的组件条件里。

其余实体子条件包括实体类型（含标签、列表）、位置、距离，以及下列组合。`feed_snifflet`、`uh_oh` 和 `distract_piglin` 查幼年状态，`ride_a_boat_with_a_goat` 查载具和乘客，两条骑炽足兽进度查载具。三条望远镜进度查玩家视线，`lightning_rod_with_villager_no_fire` 查闪电引火数。以上核对范围限于官方判据。
