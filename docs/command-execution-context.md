# 命令执行上下文：`/execute` 的设计

本文定义 `/execute` 如何改变一条命令的执行来源（官方 `CommandSourceStack`），
以及改过以后怎么执行链尾 `run` 的命令。实现放在 `crates/mc-bamboo-game/src/command`。

## 1. 为什么现有框架不够

`command::run` 现在把解析结果 `ParsedCommand` 按 `parsed.action` 查一张
`Action::Island(IslandFn)` / `Action::Global(CommandFn)` 表，直接调用一次动作。
动作拿到的「来源」只有 `PlayerId`：玩家位置/朝向/权限都从 `region.players[id]` 查，
控制台则从 `source::of` 取全局出生点。这个模型没法表达 `execute as @e at @s run ...`
里「位置和执行者是不同实体」「每一步都产生一个新来源」以及「`as` 会分叉出多个来源」。

26.3 官方 `ExecuteCommand.register` 用 Brigadier 的 `fork` / `redirect`：
`as`、`at` 是 `fork`（一个来源展开成多个），`positioned`、`rotated`、`facing`、
`align`、`anchored`、`in` 是 `SingleRedirectModifier`（一对一改来源），
`if` / `unless` 在执行时按条件过滤，`store` 在链尾命令结束以后把结果写回，
`run` 后面重定向到整棵命令树的根节点。Bamboo 的 `CommandGraph` 已经支持
`redirect` 和重定向后的多层 `Context`（`dispatcher.rs`），但没有 `fork`，
也没有把「链上每一层的参数」保留给执行期。

## 2. 解析结果：`ExecutionChain`

在 `mc-bamboo-command` 里给 `ParsedCommand` 增加一条可选的 `chain`
（默认 `None`，其它命令不受影响）：

`ParsedCommand.chain: Vec<ChainStep>`。`ChainStep` 带 `level`（重定向产生的
上下文层号）、`kind`（这一层第一个字面量：`as` / `at` / `if` / `store` / `run` ...）
和这一层自己的 `arguments: Vec<(String, Value)>`。解析仍由 `CommandGraph` 做：
`/execute` 的语法树按官方 `commands.json` 注册，链上每个修饰符节点的 redirect
指回 `execute`，`run` 的 redirect 指到根。`dispatcher::collect_execute_chain` 从
`Context::layers()` 把每层参数原样抄进 `chain`（不另写一套 Brigadier）。
链尾 `run` 后面的原文由执行器按 `parsed.cursor` 和层号从原命令行切出来。

链尾命令原文在执行期重新用同一棵 `CommandGraph::parse` 解析，权限级别沿用
**原始来源**的权限（官方 `CommandSourceStack.permissions()` 不随 `as` 变）；
这一步不做签名校验、不重复刷屏计数，和官方在 `execute` 内部执行子命令一致。

## 3. 执行来源：`Context`

```text
Context {
    source: PlayerId,        // 反馈、日志、广播用的原始来源，永不变
    position: Vec3,          // getPosition()
    yaw, pitch: f32,         // getRotation()
    anchor: EntityAnchor,    // feet | eyes
    entity: Option<Target>,  // getEntity()：as 改变它，at 不改变
    dim: DimId               // getLevel()：in 换成那个维度，at 换成目标实体所在的维度
    permission: u8,          // 原始来源的权限，链上所有解析都用它
}
```

- 玩家来源从 `source::of` 初始化；控制台来源是出生点左下角、ZERO 朝向、无实体。
- `as` **只**改 `entity`；`at` 把 `position`、`yaw`、`pitch` 改为目标实体的值和朝向，
  **不**改 `entity`。`positioned as` / `rotated as` 同理分别只改位置/朝向。
- `anchored eyes` 影响 `facing entity` 的起点（`CommandSourceStack.getPosition`
  在官方里随 anchor 变）；实现把 `anchor` 单独保存，`facing` 计算时按 anchor 加眼高。
- `in` 按官方 `CommandSourceStack.withLevel` 换维度，x、z 乘 `getTeleportationScale(旧, 新)`；
  `at` 换成目标实体所在的维度（官方 `withLevel(entity.level())`），`positioned as` / `rotated as`
  不换维度。链上每一步、链尾命令和 `store` 的写回都在这个分支的维度里做
  （`CommandWorld::with_dim`，多维度设计稿第 10 节）。
- 分叉：`as` / `at` / `facing entity` / `rotated as` / `positioned as` /
  `if entity`（多目标时按官方分叉）会把一个 `Context` 展开成多个；其余步骤一对一。
  分叉的顺序就是 `EntitySelector` 解析出来的顺序，条件为假时该分支被丢弃。
- 一个 `execute` 链里所有分支**当场顺序执行**（同一 tick、同一岛）；Bamboo 没有
  命令队列的跨刻调度。官方 26.3 的分叉在 `ExecutionContext` 里排队，但结果等价。

## 4. `if` / `unless` 与 `store`

- `if/unless block`：按当前 `Context` 解 `BlockPos`，读 `region.chunks`；
  `blocks` 比较两个长方体（`all` / `masked`），超过 `MAX_TEST_AREA` 报错。
- `if/unless entity`：用 `select::targets` 按当前上下文（执行位置、执行者）解析；
  官方 `expect(...)` 只按「有没有命中」保留原上下文一次，不按命中实体数分叉。
- `if/unless score`：查权威计分板（`GlobalPort::Direct` 里的 `Global` 或岛上的
  全局快照），`matches` 和两种目标的比较都按官方字节码。
- `if/unless data`：按当前上下文解析 `block` / `entity` / `storage` 三种数据源，
  用 `NbtPath::get` 判路径有没有命中；和 `/data` 共用一套数据源。
- `if/unless biome`：位置按官方 `getLoadedBlockPos`（没加载报 `argument.pos.unloaded`，高度出界报
  `argument.pos.outofworld`），再比单个群系或 `#标签`。参数在解析期查注册表和标签表。
- `if/unless dimension`：和分支所在的维度比；三个原版维度以外的名字报 `argument.dimension.invalid`。
- `if/unless loaded`：区块已加载并且 `TickLevels::chunk_ticks_entities`（官方
  `getFullStatus() == ENTITY_TICKING`，即 `ChunkLevel.fullStatus` 里票等级 ≤ 31，加
  `areEntitiesLoaded`）。
- `if/unless predicate`：内联 SNBT 条件由 `command/predicate_view.rs` 转成 JSON 交给
  `mc-bamboo-loot::LootCondition`，上下文是官方的 `COMMAND` 参数集（`ORIGIN` = 来源位置，
  `THIS_ENTITY` = 来源实体），随机源是岛的世界随机源。按名字引用查执行时世界那一代的
  `predicate` 注册表（`predicate_view::test_named`），找不到报 `argument.resource_or_id.no_such_element`。
- `if/unless function`：对每个来源把数据包函数就地跑完，按返回值留下或丢掉这个来源；函数不存在或标签为空时
  这条链到此为止（见 README「数据包和函数」）。
- `if/unless stopwatch`：按官方 `ExecuteCommand.checkStopwatch` 读岛上全局快照里的秒表
  （`command/stopwatch.rs`），不存在报 `commands.stopwatch.does_not_exist`，否则按真实时间算秒数，
  过 `MinMaxBounds.Doubles.matches`。
- `if/unless biome`：`getLoadedBlockPos` 现在还查水平 ±3000 万边界（官方 `isInWorldBounds`），
  群系走 `BiomeManager.getBiome` 的八角插值模糊取样（读选中的 quart 角），不再直接读当前格的 quart。
- `if/unless items|slots`：照官方 `SlotRanges` / `SlotSource` 实现。范围名查生成器从官方导出的
  `mc-bamboo-data::slot_ranges::SLOT_RANGES`（不手写），内联容器范围、空来源和分组保留拼接顺序；
  `entity` 访问器按 `SlotProvider.getSlot` 读玩家、装备及已建模的实体专有槽位，`block` 对指定方块实体
  取容器槽位，双箱不合并（`command/slots.rs`）。两种条件都是 `createNumericConditionalHandler`：`items` 把命中
  `ItemPredicateArgument` 的物品数量相加，`slots` 数范围里存在的槽数；结果是数值 `Verdict::Count`，
  链中间按「大于零」判真假，链尾发 `pass_count` / `fail_count`。
- 实体子谓词 `minecraft:slots`（`SlotsPredicate`）：范围名 + `ItemPredicate`，对每个范围要求
  至少一格命中；`EntityView.slots` 是「槽位编号 → 物品」的视图。
- `on`：来源无实体时空结果；`vehicle` / `passengers` 从真实骑乘关系查，乘客按名单顺序分叉。
  `controller` / `leasher` / `target` / `attacker` / `owner` / `origin` 从已有实体状态解析，关系不存在时不产生分支。
- `summon`：复用 `/summon` 的生物生成路径（包含 `finalizeSpawn`），设为来源实体，不发召唤成功反馈。
- `positioned over`：区块没加载报 `argument.pos.unloaded`，否则把 Y 换成该高度图在脚下
  (`floor(x)`, `floor(z)`) 的高度；四张高度图分别读取，不受原始 Y 限制。`anchored eyes`
  使用实体眼高解析 `^` 坐标；`positioned <pos>` 解析完坐标后重置为脚底。
- 条件写在链尾（没有 `run`）：走官方条件节点自己的 `executes`，对每个来源各报一次
  `commands.execute.conditional.pass` / `pass_count`，或 `conditional.fail` / `fail_count`。
- 条件失败时官方发 `command.execute.conditions.not_met*` 反馈；Bamboo 同样按
  分支数发，且不执行链尾命令。
- `store result|success`：照官方 `storeValue` / `storeData` 的 `withCallback`。走到 `store` 那一层时
  按当时每个分支的上下文把目标解出来（`score` 的持有者含选择器和 `*`、目标计分项要存在；
  `bossbar` 要存在；`block|entity|storage` 的访问器、路径、类型和倍数），挂到这个分支上，
  之后分叉出去的分支都继承它。每个分支跑完链尾命令各回调一次（官方
  `ContextChain.runExecutable`）：成功是 `(true, 返回值)`，抛错是 `(false, 0)`，所以
  分叉前的 `store` 是最后一个分支写入赢、失败分支写 0，分叉后的 `store` 每个分支写自己的目标。
  返回值由命令经 `feedback::set_result` / `set_count` 给出（每条命令的值见第 4.1 节），
  没给时按 1；链尾条件通过时返回个数（数个数的 `if`、`if blocks`）或 1。
  数据目标按 `(int|short|byte|long|float)(v * scale)` 或 `double` 构造数值标签，写不进去时照官方吞掉。
  同一分支上多层 `store` 外层先回调。
- `run execute ...`：官方 `run` 重定向回命令树根，内层和外层是同一条链。Bamboo 从外层分支（上下文、
  已挂的 `store`、是否已分叉）接着跑内层链，所以内层每个分支各回调一次外层的 `store`，内层一个分支
  都没有就不回调（`BuildContexts.execute` 的空来源），不再把整条内层命令当一次、存 1。
- 排队端口（`GlobalPort::Queued`，数据包 `#tick` 在岛上跑 `/execute` 时用）：每个分支的回调照常调用；写到本岛方块 / 实体上的
  当场真写，写到计分板、Boss 栏、命令存储的先写进岛自己的快照（同一刻后面的命令读得到），再把「链、`store`
  那一步、这个分支的 `(success, result)`」作为 `GlobalEffect::Store` 交给主控；主控以 `store` 那一层的来源重新解
  目标、在权威副本上写（`apply_queued_store`），按 `keeps_global` 只留一份。岛上看不到 Boss 栏，存不存在由主控查。
  链尾是只交给主控、岛上没跑过的全局类命令（`time`、`weather`、`gamerule`、`bossbar`、`worldborder` 等）时，岛上没有它的
  返回值：`run_queued` 给这条 `GlobalEffect::Deferred` 分一个 token，分支的 `Outcome.pending` 记下它，岛上什么都不写
  （本岛方块 / 实体数据目标也交给主控）；主控跑 `Deferred` 时记下（token, 成败, 返回值），紧跟着的 `Store` 对上 token 就用
  这份真实结果写。同岛同刻的写按 `HeldKey`（刻, 岛, 序号）连续落地，中间不会插进别的岛的写；岛自己开头重放排着的写时
  没有主控结果，待定的 `Store` 跳过。
  命令方块和命令矿车的非静默链尾如果是 `time`、`difficulty`、`gamerule`、`seed` 或 `weather`，
  可以先把试算的结果写进本岛计分板或命令存储，重放排着的写时也保留。主控收到后仍按编号用实际结果写入。
  方块、实体数据和 Boss 栏只在主控执行后写入，避免重复触发副作用。
- `run` 的结果回传：链尾每个分支的动作照常发自己的成功/失败反馈，
  执行器把它折算成 `(result, success)` 交给最近一层 `store`；没有 `store` 时丢弃。
  链上没有 `run` 时整条命令不执行（`command.unknown.command`）。

### 4.1 各命令的返回值

照 26.3 各 `*Command` 类的字节码。成功 = `Command.run` 正常返回（回调 `(true, 返回值)`），失败 = 抛
`CommandSyntaxException`（回调 `(false, 0)`）。「tracker」= `CommandResponseTracker`：`track(e, v)` 累加 `totalValue`，
`sendFeedback` 返回 `totalValue`；`track(e)` 记 1，`track(e, bool)` 记 1 / 0；带 onZero 错误的在个数为 0 时抛。

| 命令 | 分支 → 返回值 |
|---|---|
| advancement grant/revoke | tracker：每个（玩家×进度）`Action.perform` 为真记 1（grant：没完成就补完；revoke：有进度就撤）；criterion 形式按玩家记；0 时抛 |
| ban | 新封人数，0 抛 |
| ban-ip | `getPlayersWithAddress(ip).size()`（被踢人数，可为 0） |
| banlist [ips/players] | 条目数（空名单也是 0，成功） |
| bossbar add/remove | 操作后 Boss 栏总数 |
| bossbar list | 个数 |
| bossbar get value/max/visible/players | value / max / 1或0 / 在线玩家数 |
| bossbar set value/max | 新值；set players → 改后在线玩家数；set name/color/style/visible → 0 |
| clear | tracker 和：清掉（maxCount=0 时数到）的物品数，0 抛 |
| clone | 复制的方块数，0 抛 |
| damage | 1（`hurtServer` 假时抛 invulnerable） |
| data get | 见原实现（数值 / 列表长度 / 字符串长度 / `floor(v*scale)`）；merge 1；remove 删除数；modify 改动数 |
| datapack enable/disable | 改后选中包数；list = enabled+available；list enabled/available = 各自条数；create 1（Bamboo 报错） |
| defaultgamemode | `enforceGameTypeForPlayers` 真正切换的人数（不强制时 0） |
| deop / op / pardon / whitelist add/remove | 改动人数，0 抛 |
| difficulty | 查询 → `getId()`；设置 → 0 |
| effect give / clear [effect] | tracker：真正加上 / 去掉效果的实体数，0 抛 |
| enchant | 附魔成功的实体数，0 抛 |
| execute | 由链上分支回调，见 `docs/command-execution-context.md` |
| experience add / set | 目标人数（set points 只数成功的）；query → 值 |
| fill | 改动方块数，0 抛 |
| function | 函数返回值（`TailResult`，原实现） |
| gamemode | 真正切换的人数（可为 0，不抛） |
| gamerule query / set | `getCommandResult`：布尔 1/0，整数原值 |
| give | 玩家数（每名 track 一次） |
| help | `getSmartUsage` 条数 |
| kick | 踢掉人数（专用服务器上 = 目标数） |
| kill | 目标数 |
| list | 在线人数 |
| loot | tracker：每送达一堆记 1（give 每名玩家各算、replace 每写一格、insert 每次成功分配、spawn 每堆）；single/multiple 按送达次数选 |
| me / say | 1 |
| msg / tell / w | 目标数 |
| pardon-ip | 1 |
| particle | 真正收到的玩家数，0 抛 |
| playsound | 真正发了包的玩家数，0 抛 |
| random value/roll | 抽到的数；reset 单条 1，reset * → `clear()` 清掉的条数 |
| reload | 0 |
| return | 原实现 |
| ride mount/dismount | 1 |
| save-all/save-on/save-off/stop/version | 1 |
| schedule function | `floorMod(到期刻, Integer.MAX_VALUE)`；schedule clear → 取消条数，0 抛 |
| scoreboard objectives add/remove | 操作后计分项总数；list → 个数；setdisplay → 0；modify (displayname/rendertype/displayautoupdate/numberformat) → 0 |
| scoreboard players set/add/remove | tracker 和：每个持有者写后分数相加（int 回绕） |
| scoreboard players get | 分数；不存在抛 |
| scoreboard players list [holder] | 被追踪名字数 / 该持有者分数条数 |
| scoreboard players reset / display name / display numberformat | 持有者数 |
| scoreboard players enable | 真正解锁的个数，0 抛 |
| scoreboard players operation | 每个目标算后分数之和 |
| seed | `(int) seed` |
| setblock | 1 |
| setidletimeout | 分钟数 |
| setworldspawn | 1 |
| spawnpoint | 目标数 |
| stopsound | 目标数 |
| stopwatch create/restart/remove | 1；query → `(int)(秒 * scale)` |
| summon | 1 |
| team add/remove | 操作后队伍总数；empty → 移出人数（0 抛）；join/leave → 真正变化人数（不抛）；list → 队伍数 / 成员数；modify prefix/suffix → 1；其余 modify → 0 |
| teleport/tp | 目标数 |
| tellraw | 目标数 |
| time set | 设定值；add / set 标记 → `wrapTime(总刻)`；query gametime/time/timeline/repetitions → `wrapTime(值)`；pause/resume/rate → 1；`wrapTime(t) = toIntExact(t % Integer.MAX_VALUE)` |
| title (clear/reset/times/title/subtitle/actionbar) | 目标数 |
| transfer | 目标数 |
| trigger | 原实现 |
| weather clear/rain/thunder | 写下的时长参数（没写是 -1，不是抽到的随机时长） |
| worldborder get | `floor(size + 0.5)`；set/add → `(int)(新 - 旧)`；center → 0；damage amount/buffer → `(int)` 参数；warning distance/time → 参数 |

## 5. 多岛

`SCOPES` 的 `execute` 必须是 `World`：链上任一步都可能按坐标读别的岛的方块、
按 `@e` 选中别的岛的非玩家实体，或者 `run` 出一条方块命令。主控让全部岛坐着执行
（岛的实施计划 4.5.1 第 11 节）：链的每一步只看不动，直接看那个岛；链尾要动哪个岛再站过去，
每个分叉各站各的。`CLASSES` 里 `execute` 归 `CrossIsland`：入口是岛上动作，但 `run` 重定向到
整棵树，`class.rs` 的动作核对因此允许岛上/全局两类动作同时可达。
`store score` 经 `GlobalPort` 写权威计分板，`store block|entity` 站到目标所在的岛上写。

## 6. 对拍

`tools/mc-bamboo-vanilla execute-oracle` 用官方 `Commands.performCommand`
在假世界里跑 283 条命令（`/execute`、`/data`、`/effect`、`/trigger`、`if predicate` 乘客题，以及 65 道把 22 条命令的
返回值经 `execute store result|success` 写进计分板的题，含失败分支）；假世界补全了 `ServerLevel` 的实体 getter、
`ChunkMap` 和真正的牛实体，所以 `as @e[type=cow]`、`at @e`、`if entity @e[...]`
真的会选出牛并分叉；`execute summon` / `location_check.structures` 需要的实体管理器和
`structureManager()` 也在假世界里补了桩；返回值题要的空玩家名单、Boss 栏表、每题一份新的游戏规则、计划刻、伤害来源、
游戏事件派发器、通知管理器、玩家的装备和方块坐标也补上了。记录：

- 每条反馈的 `TranslatableContents` 翻译键和参数，递归展开子组件；
- 方块表、玩家位置、计分板分数这些**副作用**；
- `as @e`/`at @e` 的分叉次数和顺序。

Rust 侧在同一串命令上重放并逐项比较；`--break-self-test` 改坏一处副作用，
`--break-group run|conditions|as|at|positioned|rotated|facing|align|anchored|blocks|store`
按类别改坏一个字段，确认每类都能被抓到。

## 7. 已知差异

- 命令看得到三个维度（`command/command_world.rs` 的 `CommandWorld`）：主控上执行时每个维度
  各借一份，岛上只有这个岛的维度。岛线程上的函数碰到没借到的维度时，整条链尾交给主控，
  交回时落地（晚 ≤ 1 刻）；没有岛的维度在主控上是一份空的 `Region`（区块都没加载）。
- `on` 的关系照官方各实体的 `getLastAttacker` / `getOwner` / `getLeashHolder` 等（`execute/relations.rs`，玩家的
  `attacker` 是 100 刻内的 `lastHurtByMob`），在这个维度里命令看得到的岛上找（岛上的函数和命令方块只有自己的岛），
  不会加载命令上下文以外的实体。
  非生物实体的眼高读生成器导出的 `EntityDimensions.eyeHeight`（官方 `EntityType.Builder.eyeHeight`）。未建模实体不能召唤，部分非生物仍从存档模型构造。
- `/execute if items` 可按组件值或子谓词筛选物品。槽位来源的 `filtered` 对范围或分组里的槽逐个应用存档 `item_filter`，`limit_slots` 按里层在前的顺序截前几格（`SlotCollection.Limited.itemCopies`），保留重复槽和顺序；具名槽位来源按命令所属那一代展开。`contents` 解成来源树（`SlotNode`，`mc-bamboo-command/src/value.rs`），物品里的容器组件经 `mc_bamboo_protocol::components::contents` 读写，`/item` 的 `modify` 在顶层槽位的快照上改完再写回；`slot_range` 的 `source:"this"` 读写执行者（`COMMAND_SLOT_SOURCE` 的 `THIS_ENTITY`，`SlotHolder::This`），别的上下文名字一格都没有（`SlotHolder::Absent`）。只有用到 `contents` 或非 `container` 范围的来源走树，其余照旧平铺。
  熔炉一类和酿造台按方块认作 `Container`（`command/slots.rs::BlockContainer`）；实体槽位覆盖官方全部 `getSlot` 覆写
  （鹦鹉螺的坐骑物品栏是 0 格）。运输船和容器矿车的格被读写前先解开战利品表（`ContainerEntity.getChestVehicleItem`，
  `slots::unpack_vehicle`），`if slots` 只数格不解开。
- 结构标签（`#minecraft:...`）没从官方导出，`location_check.structures` 遇到标签报不支持；
  `command/predicate_view.rs::CommandLevel` 的天空可见 / 亮度 / 世界时钟 / 积分板 /
  `structures`（名字）从已交付区块的结构引用和起点查逐件包围盒，未交付起点不会同步读取；
  营火烟雾、会话内已记录的全部统计（清单见 README 计分板一节）和配方解锁已接，未接统计见该节。
  群系取样跨到未交付邻列时暂不回退到生成器。
- `/data` 的 `modify ... string|compute` 和 int/float provider 变体都可执行：`string` 照官方截取，`compute`
  在 `default` / `block` / `entity` 上下文里对提供器求一次值（`command/data.rs`）。
- `if predicate` 接受内联条件和世界当前这一代注册的命名谓词。选择器的 `predicate=` 在候选实体所在世界的这一代查名字，查不到时取反也不命中；条件里引用的其他谓词同样按这一代解析。
- 选择器的 `nbt=` 可检查玩家的 `SelectedItem` 及载具的乘客树。`advancements=` 支持整条进度和逐判据的布尔值。
- `if block` 的方块或方块标签可带 SNBT 后缀，比对完整方块实体存档，复合标签只要求指定字段匹配。
- `if blocks` 在源格有方块实体时比类型、组件和 `saveCustomOnly`（`execute.rs::same_block_entity`：完整存档去掉坐标后按 `Tag.equals` 比）。
- 常见的方块实体类型（箱子、木桶、告示牌、讲台、熔炉类、漏斗、发射器、投掷器等）
  已接游戏层运行时表和 `archive::create_block_entity` 工厂；未建模的存档键仍报
  `command.failed`，不静默丢掉。完整清单见 `docs/data-block-entities.md`。
- 文本组件 `nbt` 已按官方 `NbtContents` 接上 `block` / `entity` / `storage` 三种数据源、
  `NbtPath` 求值和 `interpret` / `plain` / `separator`（`command/nbt_visitor.rs` 是
  `TextComponentTagVisitor("")` 的等价实现）。`entity` 来源指向玩家时读玩家存档的根标签
  （去掉 `DataVersion`、补上 `SelectedItem`，没有 `RootVehicle`）。已知差异：复合标签键序按 Bamboo 插入顺序，官方 `CompoundTag`
  是 HashMap 哈希序，多键复合标签的显示顺序可能不同。
- 实体谓词按官方 `PREDICATE_TYPE_ORDER` 排，同档内按 JSON 键序（内联 SNBT 按书写顺序，
  官方是 `CompoundTag` 的哈希序），只影响「先判假还是先报不支持」；乘客谓词已遍历
  `Entity.getPassengers()` 全部乘客；玩家 NBT 已给，掉落路径的玩家视角和命令共用。
  来源玩家的 `looking_at` 按官方实体射线 + `hasLineOfSight` 算（`command/looking_at.rs`）。
  `on_pos` / `movement_affected_by_pos` / `is_in_water`、掉落路径上的 `looking_at` 和
  非玩家实体的 NBT 仍未给。
