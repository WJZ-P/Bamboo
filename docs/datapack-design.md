# 数据包和函数的设计

本文定义 Bamboo 怎样发现、启用、加载数据包，怎样把 `.mcfunction` 编译成指令序列并执行，
以及 `/reload`、`/datapack`、`/function`、`/schedule`、`/return` 的语义。行为以官方 26.3
（数据包格式 `121.0`）为准；性能上以「加载时做完一切能做的事，每刻不解析、不分配」为目标。

谓词和 `/data` 由另一条分支负责，这里只定它们和数据包的接口（第 7 节）。

## 0. 结论

1. **两层数据**：内置官方表（生成器导出的 `static`，零解析）在下，数据包在上。数据包只产生
   「覆盖层」，没有数据包时不多走一步。
2. **一份不可变快照**：一次加载的全部结果是 `Arc<DataGeneration>`，权威副本在 `Global`，
   随每刻的 `GlobalView` 发给各岛。换代只在刻边界，由主控做一次指针交换。
3. **加载不占世界线程**：发现包、读文件、解析 JSON、编译函数都在后台线程；世界线程只收结果。
4. **函数编译一次**：每一行在加载时解析成 `ParsedCommand` 加动作指针，`execute ... run`
   的链尾也在这时解析好。执行时不碰字符串。宏函数按参数值缓存 8 份实例（同官方）。
5. **执行器是显式队列**（官方 `ExecutionContext` 的移植），不靠 Rust 递归，函数自己调用
   自己 65536 层也不会爆栈；队列和回调表复用，稳态不分配。
6. 有十三处要用户拍板，见第 10 节。

## 1. 官方 26.3 的事实

### 1.1 包的发现和元数据

- `ServerPacksSource.createPackRepository`：两个来源。内置 `vanilla`（`PackSource.BUILT_IN`，
  位置 `BOTTOM`）和内置 feature 包（`PackSource.FEATURE`，不自动加入）；世界目录
  `datapacks/` 下的包（`FolderRepositorySource`，`PackSource.WORLD`，位置 `TOP`，id 是
  `file/<文件名>`）。
- `PackDetector.detectPackResources`：目录要有 `pack.mcmeta` 这个普通文件；普通文件要以
  `.zip` 结尾；别的条目记一条 `Found non-pack entry` 后忽略。符号链接要过
  `DirectoryValidator`（`allowed_symlinks.txt`）。
- `Pack.readPackMetadata`：读 `pack.mcmeta` 的 `pack` 段（`PackMetadataSection`）。解析失败时
  用只有 `description` 的回退编解码器再读一次，这时兼容性是 `UNKNOWN`；`pack` 段不存在
  （或整个文件读不了）则这个包不出现在仓库里。
- `PackFormat.packCodec(SERVER_DATA)`：`min_format` / `max_format`（整数或 `[主, 次]`）、
  `pack_format`、`supported_formats`（整数、`[min, max]` 或
  `{min_inclusive, max_inclusive}`）四个键，按 `IntermediaryFormat.validate` 的规则校验，
  `lastPreMinorVersion` 是 81。当前格式 `121.0`。
- `PackCompatibility.forVersion`：`TOO_OLD` / `TOO_NEW` / `UNKNOWN` / `COMPATIBLE`。
  **服务端不因为不兼容拒绝加载**，只在 `displayPackList` 里加 ` (incompatible)`。
- `overlays` 段（`OverlayMetadataSection`）：`entries[*].directory` 要匹配
  `[-_a-zA-Z0-9.]+`，按 `min_format` / `max_format` / `formats` 选出适用当前版本的目录；
  `OverlayedPackResources` 里**后列出的覆盖层优先**，都没有才读包本体。
- `filter` 段（`ResourceFilterSection`）：`block[*]` 是 `{namespace?, path?}` 两个正则
  （`Pattern::asPredicate`，找得到就算，不要求整串匹配；命名空间和路径各查各的）。`MultiPackResourceManager` 里，一个包的过滤器屏蔽**排在它下面**的包里
  命中的资源，不屏蔽自己的。
- `features` 段：包要求的 feature flag。要求的 flag 没开的包不能启用。

### 1.2 启用列表

- `level.dat` 的 `DataPacks: {Enabled: [...], Disabled: [...]}`（`WorldDataConfiguration`），
  缺省 `Enabled = ["vanilla"]`。
- `MinecraftServer.configurePackRepository`（开服）：先按 `Enabled` 的顺序选中还存在的包
  （不存在的记 `Missing data pack`）；再遍历全部可用包（`TreeMap`，按 id 字典序），不在
  `Disabled` 里、还没选中、`shouldAddAutomatically` 的自动加入；一个都没选中时强制
  `vanilla`。`PackRepository.rebuildSelected` 再把 `required` 的包按默认位置插进去。
  `getSelectedPacks(…, true)` 把没选中的全部写进 `Disabled`。
- 顺序就是优先级：列表里靠后的包覆盖靠前的。

### 1.3 资源查找

- 路径 `data/<namespace>/<目录>/<路径>`。命名空间只认 `[a-z0-9_.-]+` 的目录。
- `listResources`（函数用）：每个资源取**最上面**那个包的版本。
- `listResourceStacks`（标签用）：同名文件按包顺序自下而上全部读出，`replace: true` 清掉
  之前攒的条目。
- 函数目录 `function/`，扩展名 `.mcfunction`；函数标签目录 `tags/function/`。

### 1.4 重载

- `ReloadCommand`：`packRepository.reload()` 重新发现；选中 = 当前选中 + 新出现且不在
  `Disabled` 里的包；**先发** `commands.reload.success`，再 `reloadPacks`。
- `MinecraftServer.reloadResources`：后台加载；全部成功后在主线程一次换掉
  （`this.resources = newResources`、`setSelected`、写回 `WorldDataConfiguration`、
  `updateComponentsAndStaticRegistryTags`、`finalizeRecipeLoading`、`saveAll`、
  `PlayerList.reloadResources`（重发标签、配方、进度）、`functionManager.replaceLibrary`、
  结构模板）。失败时什么都不换，发 `commands.reload.failure`。从主线程调用时
  `managedBlock(result::isDone)` 原地等完，所以对游戏逻辑来说是同步的。
- 单个文件的错误不让重载失败：函数编译失败记 `Failed to load function` 后丢掉这个函数；
  标签缺引用记 `Couldn't load tag` 后丢掉这个标签。

### 1.5 函数

- `CommandFunction.fromLines`：逐行 `trim`；行尾 `\` 续行（去掉反斜杠，接上下一行 `trim`
  后的内容，文件末尾续行报错）；空行和 `#` 开头跳过；`/` 开头报错；`$` 开头是宏行；
  其余用 `dispatcher.parse` 加 `Commands.validateParseResults` 解析，解析不了整个函数失败。
  单行上限 2 000 000 字符。编译来源的权限是 `function-permission-level`（缺省 2）。
- `StringTemplate.fromString`：`$(名字)`，名字只含字母、数字、下划线；一行里一个变量都
  没有报 `No variables in macro`。
- `MacroFunction.instantiate`：没给参数报 `commands.function.error.missing_arguments`；
  缺某个参数报 `missing_argument`；值按 `stringify`（`float` / `double` 用
  `DecimalFormat("#")` 最多 15 位小数，`byte` / `short` / `long` 去掉后缀，字符串取原文，
  其余用 SNBT）；按参数值列表查 LRU 缓存（8 项），没有就代入后重新解析，解析失败报
  `commands.function.error.parse`。含宏的函数里，非宏行仍然只编译一次。
- `ServerFunctionManager.tick`（`tickChildren` 的第一件事，在时钟、时间同步、各维度之前）：
  `tickRateManager.runsNormally()` 才跑；重载后第一刻先跑 `#minecraft:load`，然后每刻跑
  `#minecraft:tick`。来源是 `getGameLoopSender()`：服务器来源、权限 `GAMEMASTER`、静默。
  `ticking` 在换库时解析成函数表，之后每刻不再查名字。
- `FunctionCommand`：`/function <name> [<arguments> | with block|entity|storage <源> [<path>]]`。
  函数来源是 `sender.withSuppressedOutput().withMaximumPermission(GAMEMASTER)`。先发
  `commands.function.scheduled.single|multiple`；函数返回时（只有执行了 `/return` 才有
  返回值）发 `commands.function.result`。没有函数（空标签）报
  `commands.function.scheduled.no_functions`。
- `ReturnCommand`：`return <value>` / `return fail` / `return run <命令>`。返回会丢弃当前
  帧里剩下的全部命令。
- `ExecuteCommand` 的 `if|unless function`：对每个来源把函数跑完，返回值非零为真；函数
  没有执行 `/return` 时算失败（`FallthroughTask`）。
- `ExecutionContext`：一条顶层命令一个上下文。队列里是 `(帧, 动作)`；新排的动作插到队首
  （所以整体是深度优先）；`commandQuota` 从 `max_command_sequence_length`（缺省 65536，
  至少 1）起，每执行一个修饰符、一条命令、一次函数调用减一，减到 0 整个队列作废并记
  `Command execution stopped due to limit`。`max_command_forks`（缺省 65536）限制一条
  `execute` 链上的来源数，超了报 `command.forkLimit`。
- `ScheduleCommand` + `TimerQueue`：`/schedule function <函数|#标签> <time> [append|replace]`、
  `/schedule clear <id>`。时间为 0 报 `commands.schedule.same_tick`；宏函数报
  `commands.schedule.macro`。事件按 `(触发时间, 序号)` 排序，存在
  `data/minecraft/scheduled_events.dat`；在 `ServerLevel.tick` 里（主世界）按游戏时间触发，
  触发时按名字重新查函数（重载后指向新版本，函数没了就什么都不做）。

## 2. 分层和所有权

```text
mc-bamboo-datapack   纯逻辑，不依赖游戏：pack.mcmeta、仓库和选中规则、资源查找（过滤器、
                     覆盖层）、函数的行处理和宏模板、标签文件的加载和依赖排序
        ↑
mc-bamboo-game       datapack/：把上面的结果编译成 DataGeneration；执行器；
                     command/ 下的 /function /return /schedule /datapack /reload
        ↑
mc-bamboo-server     开服时给出世界目录和 function-permission-level
```

依赖单向。`mc-bamboo-datapack` 不认识命令树：编译一行命令是调用方传进来的闭包。

### 2.1 `DataGeneration`

```text
DataGeneration {
    id: u64,                          // 每换一代加一，缓存用它判断失效
    packs: PackSelection,             // 可用的包、选中的顺序（/datapack list 读它）
    functions: FunctionLibrary {
        by_name: HashMap<Identifier, Arc<Function>>,
        tags:    HashMap<Identifier, Arc<[Arc<Function>]>>,
        tick:    Arc<[Arc<Function>]>,    // #minecraft:tick，换代时解析好
        load:    Arc<[Arc<Function>]>,    // #minecraft:load
    },
    tables: TableOverlay,             // 第 7 节：战利品、谓词、物品修饰器、标签、配方、进度
}
```

内置表不进 `DataGeneration`：`TableOverlay` 里某一项没有就读生成器导出的 `static`。

### 2.2 谁拥有、谁读

- 权威副本：`Global.data: Arc<DataGeneration>`。只有主控线程换。
- 岛：`GlobalView.data` 是同一个 `Arc`。岛在一刻里看到的那一代不会变。
- 换代：主控在刻首（第 5 节的函数阶段之前）收后台结果，`Arc` 交换，置 `post_reload`。
  旧的一代在最后一个岛交回以后引用计数归零，由主控线程释放（释放一代可能要几毫秒，
  放进后台线程去 `drop`）。
- 计划事件（`TimerQueue`）和 `post_reload` 标志是可变状态，放 `Global`，只有主控动。

### 2.3 加载线程

```text
世界线程（主控）                         后台线程 bamboo-datapack
/reload ──请求(世界目录, 选中表, 权限)──▶  发现包 → 读 pack.mcmeta → 定选中顺序
                                         → 列资源（过滤器、覆盖层）→ 读文件
                                         → 编译函数、建标签、编译各表
刻首 try_recv ◀──── Ok(DataGeneration) 或 Err(原因) ────┘
```

- `/reload` 在世界线程只发请求，加载在后台。`/datapack create` 的同步写盘见下文。同一时间只有一个重载在跑，
  期间再来的 `/reload` 合并成「跑完再来一次」。
- 编译函数只读 `commands()`（`OnceLock` 里的命令树，不可变），所以可以在后台线程做；
  函数很多时按文件切给计算池（官方也是每个函数一个任务）。
- 开服时的第一次加载在世界线程开始走刻之前同步做完。

## 3. 函数的编译

```text
Function {
    id: Identifier,
    body: Plain(Arc<[Entry]>) | Macro { entries: Box<[MacroEntry]>, parameters: Box<[Box<str>]>,
                                        cache: Mutex<Lru<8>> },
}
Entry {                        // 一条编译好的命令
    parsed: ParsedCommand,     // 参数已经是 Value；execute 的链尾在 parsed.run_parsed 里
    action: Action,            // 动作函数指针，不再按节点号查表
    class:  BorrowClass,       // 第 6 节：这条命令要借多大的世界，编译时算好
}
MacroEntry = Plain(Arc<Entry>) | Template { segments, parameter_indexes }
```

- 一行解析一次。`execute ... run <尾>` 的尾在解析时就递归解析好（`ParsedCommand.run_parsed`），
  执行时每个来源直接拿来用。玩家手敲的 `/execute` 也走这条路，原来「每个来源解析一次
  链尾」的开销一并去掉。
- 名字到下标：计分项名、函数名、存储名这些执行时还要查表的字符串，第一阶段保持按名查
  （哈希一次）；第二阶段在 `Entry` 里放「上次查到的代数 + 下标」的缓存，命中时不哈希。
- `function <名字>` 的目标在执行时按名查当前这一代（官方也是执行时查，重载后自然指向新
  版本）；同样用代数缓存。
- 宏实例的缓存键是参数值列表，容量 8，命中时不解析也不分配。

## 4. 执行器

官方 `ExecutionContext` 的移植，放在 `mc-bamboo-game/src/datapack/exec.rs`。

```text
ExecutionContext {
    stack:   Vec<Task>,        // 队首在 Vec 的尾部；新任务先进 pending，再倒序压栈
    pending: Vec<Task>,
    callbacks: Vec<Callback>,  // 回调用下标引用，上下文结束时清空
    quota: i32, fork_limit: i32, depth: u32,
}
Task  { frame: Frame, action: CallFunction | RunEntry | Fallthrough | Accumulated | … }
Frame { depth, on_return: CallbackId, discard_from: u32 }
```

- 线程局部存「当前上下文」（官方 `CURRENT_EXECUTION_CONTEXT` 也是 `ThreadLocal`）：顶层
  命令建上下文、排第一个任务、把队列跑空；命令动作里再遇到 `function` / `return` 时往
  当前上下文里排任务。
- `Vec` 只增不缩，放在线程局部里跨刻复用：稳态下每刻跑 `#tick` 不向分配器要内存。
- 来源：现有命令用「`PlayerId` 加线程局部覆盖栈」表示 `CommandSourceStack`。函数任务带着
  排它时的来源快照（位置、朝向、执行者、锚点、静默），执行每条命令前压栈。静默来源的
  `sendSuccess` / `sendFailure` 都不发。
- 配额、帧的丢弃规则、`return run` 只认第一个来源、`if function` 没返回值算失败、多函数
  结果累加，都照 1.5。
- **和官方不同的一处**：Bamboo 的 `/execute` 是一口气跑完整条链的循环，不能在链中间挂起。
  所以 `execute if|unless function` 和 `execute store ... run function` 在链上**就地嵌套
  跑完**函数再继续（共用同一个栈和配额，嵌套深度上限 64，超过按配额耗尽处理）。只有一个
  来源时和官方逐步相同；多个来源的 `execute store ... run function` 时，官方先给所有来源发
  `scheduled` 反馈、读完全部 `with` 参数，再依次跑函数体，Bamboo 是逐个来源跑完再到下一个。
  把 `/execute` 改成可挂起的状态机以后这条差异消失（第 9 节第 6 步）。

## 5. 一刻里的位置

官方顺序：`++tickCount` → `functionManager.tick()` → 时钟 → 时间同步 → 各维度
（主世界 `ServerLevel.tick` 里先跑 `scheduledEvents.tick`）。

Bamboo 在 `World::tick` 增加 `server_ticks` 之后、各阶段之前加「函数阶段」：

1. 收后台重载的结果并换代。
2. `post_reload` 时跑 `#minecraft:load`。
3. 跑 `#minecraft:tick`。
4. 计划事件在主世界时间推进之后、和官方 `ServerLevel.tick` 相同的位置触发。

`#tick` 和 `#load` 都为空、没有到期事件时，这个阶段是三次判空。

## 6. 多岛

函数里的命令可以碰任何地方，所以函数阶段在**主控**执行，和控制台命令同一条路
（`on_master`，计划 4.5.1 的按需借岛）。

- 每个 `Entry` 的 `BorrowClass`（只动全局 / 只要玩家 / 要整个世界）编译时算好；一个函数的
  类是它全部命令和它调用的函数的并（换代时做一次传递闭包；`function` 目标是宏或标签时
  取最宽）。主控对整个 `#tick` 只借一次，借多大由这个并决定。
- 只动全局的函数（纯计分板、`data storage`、`bossbar`）不用任何岛停放，主控直接跑。
- 要玩家或世界的函数：这一刻要等相应的岛停放。混合驱动下岛各走各的时钟（计划 5），
  等它们停放会把岛拉回齐步走——这是第 10 节第 2 条要拍板的事。

## 7. 数据驱动表的覆盖（第三阶段）

每一类都是「后台解析成 Bamboo 现有的内部表示 → 进 `TableOverlay` → 读的地方先查覆盖层」。
（这是当初的方案。战利品族现在归每一代所有、没有覆盖层，见 10.4；标签的读法见 10.3 和 10.5。）

| 类 | 目录 | 现有内部表示 | 接口 |
|---|---|---|---|
| 战利品表 | `loot_table/` | `mc-bamboo-loot` 的表（已能从 JSON 建） | `LootData` 按这一代解析表名和表标签，标签成员参与引用环校验 |
| 谓词 | `predicate/` | `LootCondition` | 按名引用（`execute if predicate <名字>`、`reference` 条件）查覆盖层 |
| 物品修饰器 | `item_modifier/` | `LootFunction` | `/item modify <名字>`、`reference` 函数 |
| 标签 | `tags/<注册表>/` | 生成的 `&'static [i32]` | 见下 |
| 配方 | `recipe/` | `mc-bamboo-recipes` | 换代后重发 `update_recipes` 和配方书。已打开菜单保留展示的产物，不额外发送结果格更新包；工作台首次领取拿到旧产物，随即按新配方计算。切石机在输入物品类型变化时重建列表；锻造槽位在重开时取得新属性集 |
| 进度 | `advancement/` | `mc-bamboo-advancements` | 换代后对每名玩家重发进度 |

标签是最麻烦的：方块行为的热路径直接读生成的常量切片和按方块状态预算好的事实位。数据包
改了 `#minecraft:logs` 以后，这些预算表都要跟着变，客户端也要收到新的 `update_tags`
（否则挖掘速度、预测放置两边不一致）。方案是换代时由覆盖后的标签**重算一份同样布局的
稠密表**放进 `DataGeneration`，读的一侧多一次指针间接；没有数据包改标签时指向内置表。
这是全仓库的改动，范围要拍板（第 10 节第 4 条）。

世界生成的数据（`worldgen/`、`dimension_type/`、群系、结构）和其余启动表官方只在开服时读、
不随 `/reload` 变。Bamboo 在打开世界时读一次并冻结，已接入的表按包生效。未支持的生成定义
有改动且世界用到时，写盘前拒开。加载、编号、配置帧和读者见
`docs/datapack-registry-sync.md`。

## 8. 对拍

- `mc-bamboo-datapack`：纯单元测试，用例照官方代码的分支写（格式校验的每条错误、过滤器、
  覆盖层顺序、续行、宏模板）。
- 函数执行：`tools/mc-bamboo-vanilla` 的 `execute-oracle` 假世界里装一个
  `ServerFunctionLibrary`，同一组函数两边各跑一遍，比反馈的翻译键和参数、计分板、方块表。
  用例覆盖：返回值、`return run`、宏和缓存、配额耗尽、分叉上限、`if function`、嵌套调用
  的顺序、`store`。
- 命令树：`tests/command_tree.rs` 把 `function`、`return`、`schedule`、`datapack`、`reload`
  加进和官方 `commands.json` 逐节点对比的名单。
- `level.dat` 的 `DataPacks` 和 `scheduled_events.dat`：用 `world-dir` / `saved-data` 让官方
  读 Bamboo 写的、Bamboo 读官方写的。这是存档格式，要 0 不一致。
- 分配：`#tick` 跑一组纯计分板函数，用计数分配器断言稳态下执行器本身零分配。

## 9. 分阶段

| 步 | 内容 | 对拍 |
|---|---|---|
| 1 | `mc-bamboo-datapack`：元数据、发现、选中规则、资源查找；`level.dat` 的 `DataPacks`；`/datapack list|enable|disable`、`/reload`；后台加载和刻首换代 | 单元测试；命令树；`world-dir` |
| 2 | 函数库（含宏）、执行器、`/function`（含 `with`）、`/return`、`#load` / `#tick`、`execute if function` | 函数对拍；命令树 |
| 3 | `/schedule` 和 `scheduled_events.dat` | `saved-data` |
| 4 | 多岛：`BorrowClass` 的编译期计算，只动全局的函数不借岛 | 多岛等价测试 |
| 5 | 表的覆盖：战利品表、谓词、物品修饰器；然后标签、配方、进度 | 各自现有的对拍加数据包用例 |
| 6 | `/execute` 改成可挂起（去掉第 4 节的差异）；名字的代数缓存；`#tick` 零分配的计数测试扩到常用命令 | 函数对拍；分配计数 |

## 10. 要用户拍板的点

1. **`/reload` 是不是可以晚一刻生效。** 官方在主线程原地等加载完，同一刻里 `/reload`
   后面的命令已经看到新数据。Bamboo 的世界线程不等 IO，所以设计成后台加载、之后某一刻
   的刻首换代；`commands.reload.success` 立刻发，失败消息晚到。玩家看不出差别，但函数里
   写 `reload` 后紧跟依赖新数据的命令会不一样。另一条路是世界线程原地等（大包会卡几百
   毫秒，和官方一样卡）。建议：晚生效。
2. **多岛下要玩家或世界的 `#tick` 函数怎么办。** (A) 有这种函数时每刻刻首让需要的岛都停放
   （岛被拉回齐步走，这类数据包本来就要全局一致的视图）；(B) 函数跑在「最多旧一刻」的
   快照上、写操作排队下发（快，但和官方的时序不同，红石和计分板联动会错一刻）；(C) 有
   这种函数时自动退回单岛。建议 (A)，纯全局函数不受影响。
3. **zip 包。** 官方支持 `datapacks/*.zip`。仓库里没有 zip 依赖；可以用已有的 `flate2`
   手写中央目录读取（约 200 行），或者加 `zip` crate。第 1 步先只认目录，zip 记进已知限制。
4. **数据包改标签的范围。** 改方块 / 物品 / 实体类型标签要重算热路径的预算表并重发
   `update_tags`。(A) 全支持（全仓库加一层指针间接，要量热路径的损失）；(B) 只有命令、
   战利品、谓词看得到数据包标签，方块行为仍读内置标签（快，但和客户端可能不一致）；
   (C) 这一轮只支持函数标签。建议先 (C)，量过间接层的代价再定 (A)。
5. **世界生成数据的覆盖范围**见第 7 节末和[存档保护](datapack-save-validation.md)。
6. **函数里有 Bamboo 还没实现的命令。** 官方的规则是一行解析不了整个函数作废。Bamboo 的
   命令树和官方逐节点一致，但有些节点执行时报「不支持」。照官方规则走（能解析就加载，
   执行到那一行报错、后面的行继续）。要不要在加载时另记一条警告列出这些行？
7. **内置 feature 包**（`minecart_improvements`、`redstone_experiments` 等）Bamboo 没有；
   `enabled_features` 固定 `minecraft:vanilla`，要求别的 flag 的包不能启用（报
   `commands.datapack.enable.failed.no_flags`）。
8. **`execute if function` / `store ... run function` 的嵌套执行**（第 4 节的差异）先这样，
   还是先把 `/execute` 改成可挂起再做函数？建议先这样。
9. **「每刻零分配」的范围。** 执行器、函数查找、宏缓存命中可以做到零分配。但每条命令的
   动作是现有代码：选择器返回 `Vec`、反馈先建文本组件、`/execute` 每步建来源表。要整条
   `#tick` 零分配得逐个命令改。建议定一个首批名单（`scoreboard players`、
   `execute if|unless score`、`data ... storage`、`function`、`return`），用计数分配器守住，
   其余命令按剖析结果再排。
10. **符号链接。** 官方用 `allowed_symlinks.txt` 白名单。建议一律不跟随（最安全），有人
    需要再加白名单。
11. **`/datapack create`**（26.3 新增，权限 4，在 `datapacks/` 下建目录和 `pack.mcmeta`）。
    2026-12-03 已决定在主控命令动作中同步建包，见下文。

12. **`/datapack list` 不重新读盘。** 官方每次 `list` 都 `repository.reload()`（在主线程读目录和
    `pack.mcmeta`）。Bamboo 列的是上一次发现的结果，新放进去的包要 `/reload` 才看得到。要不要让
    `list` 也发一次后台发现、结果晚一刻再列？
13. **函数里每条全局类命令之后重新发布全局快照。** 现有的 `execute if score` 等读的是岛上的
    `GlobalView` 快照，所以函数里每执行一条全局类命令（`scoreboard`、`data storage`……）都要
    `Global::publish` 一次，才能让下一条命令看到刚写的值。这一次发布要克隆命令存储，是现在函数
    执行里最大的固定开销。方案：(A) 快照按脏位分块发布；(B) 主控执行的命令直接读权威的 `Global`、
    不经快照。建议 (B)，要改 `/execute` 的读路径。

## 10.1 用户的决定（2026-11-28）

新的最高原则：**性能第一，不必和原版一致**（存档格式和网络协议仍要兼容）。

- 第 2 条：`#tick` 在各岛自己的线程上并行执行；碰全局状态（计分板、存储、跨岛实体）的命令进队列，刻末统一
  落地；计划事件晚一刻触发可以接受。**已做**，见 10.2。
- 第 4 条：全部标签可改，`/reload` 时预编译成位集。**已做**，见 10.3。
- 第 13 条：全局快照写时复制，函数链跑完 / 刻末一次性发布。**已做**：命令存储改成写时复制；函数里只动
  计分板 / 命令存储的命令之后只换这两份的引用（`Global::refresh_shared`，没写过时不分配）；一刻的全部函数是
  一批（`exec::batch`），整份快照在这一批末尾发布一次，岛交回的排队命令同样（`global_port::apply_all`）。别的
  全局类命令仍当场整份发布。手写名单 `command::SHARED_ROOTS` 由 `shared_commands_touch_nothing_else` 按源码
  核对。

### 进度奖励函数的时序

26.3 在经验、战利品和配方奖励之后调用函数。来源是获奖玩家当时所在的维度、位置和朝向，权限为 GAMEMASTER，关闭命令反馈。已有命令上下文时，奖励进入同一个命令队列。单岛齐步模式按这个顺序执行。

并行多岛的一期约定是，可证明只影响本岛的奖励立即执行；其余奖励保留获奖者和触发时的数据代，在本刻首次可借齐各岛时执行一次。此边界以前的操作可能读到旧分数。如果直到刻末都无法借齐，则在以后首次实际借齐时执行，主控不为此等待。最迟就是该次借齐的边界，没有固定的游戏刻数上限。

排队记录获奖者 UUID、来源位置、朝向、维度和触发时的函数库。撤包或以同名函数复装后，嵌套函数和函数标签仍从旧库解析。玩家换维度后，来源坐标和维度保持原值，`@s` 指向同一 UUID 的在线实体。玩家下线时 `@s` 没有目标，其余指令照常执行一次。

### 建包命令的可见性与耗时

`/datapack create` 在主控解析世界中的描述组件，创建包目录和 `data/`，写完并关闭 `pack.mcmeta` 后发送成功反馈并返回 1。岛上函数提交的全局命令沿用交回时的执行顺序。创建后直接启用这个名字仍报未知包。下一次列包会公开已经创建的包，随后可显式启用。`/reload` 也能发现并自动启用新包，列包不会改变已提交的禁用列表。

两种包装各执行 270 组命令。两项分数先设为 19，再用紧随建包的记分板命令读取 `store success` 和 `store result`。合法新名读到 1 和 1，同名普通文件读到 0 和 0，300 个小写字母通过名字检查、建目录失败时读到 0 和 0。后两者的错误分别为 `already_exists` 和 `io_failure`。每种包装比对 802 个文件树条目，含带样式和动态分数的描述，元数据字节一致。

主控墙钟实测使用未优化的开发构建，在同一世界交替创建 128 对不同目录，动作计时从进入已解析的主控命令开始，到命令返回结束；整条命令计时额外包括玩家命令解析和分派。两次计时均包含写盘、关闭文件和反馈。2026-12-03 共享机器同期一分钟负载约 103。

| 已选包 | 主控动作中位数 | 主控动作最大值 | 整条命令中位数 | 整条命令最大值 |
|---|---:|---:|---:|---:|
| 目录 | 32.338666 ms | 547.972209 ms | 30.496792 ms | 304.594583 ms |
| zip | 18.155062 ms | 642.520333 ms | 18.717562 ms | 561.231666 ms |

## 10.2 多岛时函数怎么跑（已实现）

只有一个岛时不变：函数阶段在主控上、刻首、直接端口，和官方逐条相同。有好几个岛时
（`Global::functions_on_islands`，`World` 每刻开头按岛的个数定）：

```text
主控（刻首）                    岛 i 的线程（岛的一刻开头）                 主控（岛交回，刻末）
换代、#load（借整个世界）       datapack::tick_island(port=Queued)        hand_back_island:
advance_world_clock:             ├ #minecraft:tick                          按提交顺序重做
  游戏时间 +1                    ├ Region::due_functions 里的计划事件       GlobalEffect::Deferred /
  到期事件 → 每个岛的            └ 把计分板 / 存储换回刻首的快照            GlobalEffect::Store
  Region::due_functions                                                     （借全部玩家），发包
```

- **执行器只认端口**：`exec::in_context` / `run_in_place` / `drain` / `run_entry` 和
  `command::run_compiled` 都拿 `&mut GlobalPort`。`/function`、`/return`、`/execute` 注册成岛上的动作
  （`IslandFn`），函数名从 `region.global.data`（快照里的那一代）解析。
- **全局类命令在排队端口下**（`command::run_queued`）：只碰计分板 / 命令存储的先在岛的快照上做
  （`global::with_shadow`：线程局部的影子 `Global`，计分板和存储取自快照、写时复制、做完换回快照，包丢掉），
  再进队列（`GlobalEffect::Deferred`，带排它时的来源 `Bound` 和共享的解析结果 `SharedCommand`，不克隆）；
  目标是方块 / 实体的 `data` 只在岛上做；其余只进队列。`execute store` 同理（`GlobalEffect::Store`）。
- **只留一份**（`exec::keeps_global`）：来源没有执行实体、岛又不是主岛（家岛）时不进队列。命令自己直接选了实体
  （`select::picked::picks_entities`，`@s` 不算）而且岛上试做成功时例外：每个岛都排，各写各选中的。
- **选中了谁跟着队列走**（`select::picked`）：岛上试做时，能选到非玩家实体的选择器选中了谁就记进队列里的 `Picked`，
  主控落地、岛重放自己排着的写时照用，不重选。重选会选错人：后面的命令可能已经去掉了标签，主控那时还借着别的岛的
  玩家。只选玩家的选择器不记，主控对全服玩家重选；来源只属于一个岛（命令方块、按实体分过叉）而 `@e` 选中的里面有玩家时
  整份不记，也重选。
- **不知道结果就不写**：命令由别的岛排给主控时，这个岛上的 `execute store` 什么都不写（`feedback::mark_unknown`）。
- **计划事件**：主控在游戏时间加一之后把到期事件按名字解析成函数表，带批次号放进每个停放着的岛的
  `Region::due_functions`，不在手里的岛经出站队列（`FanOut::Run`）落地时收下；拆岛两边各留一份，合岛按
  批次号去重。岛在 `#tick` 之后跑（官方的先后）。
- 和官方的差异逐条写在 README「数据包和函数」的已知限制里。

## 10.3 标签覆盖（已实现）

```text
生成器                     加载线程（开服同步、重载在后台）            主控（换代）
tags.rs        展开好的表   tag_overrides::build:                      PackState::install:
tag_sources.rs 原文 ───────▶ 没有包动标签 → 内置的 TagSet               换进新的一代，自己的线程绑定就地
                            否则：原文那一层 + 各包的文件               换成新的（world_data::rebind），
                            （tags::load_onto，replace 清掉下面的）       发布给后台线程和连接任务
                            → tags::build 照 TagLoader 展开            → 标签变了：tags_changed → World
                            → TagTable（内置标签保持下标）               重发 update_tags
                            → TagSet::from_table（预编译位集，
                              归这一代；和上一代相同就沿用）
```

- `mc_bamboo_data::tag_set`：`TagSet { groups, bits, names, id }` 自己拥有内容，归这一代所有；
  `from_table` 先核对内置标签都在原来的下标上，不对就拒绝。读者经线程绑定拿到当前世界的那一份（10.5）。
- 读的一侧：`BlockState::is_tagged`、`item_is_tagged`、`fluid_type_is_tagged`、`in_tag`、`block_tag` /
  `item_tag` / `entity_type_tag`，以及原来直接扫 `TAG_GROUPS` 的二十来处（改成 `active_tags().groups`，
  形状相同）。世界生成读内置的标签（10.5「世界生成读的标签另算」）。
- 限制见 README「数据包和函数」的已知限制。

## 10.4 战利品族按代所有（已实现）

官方 `ReloadableServerRegistries.reload` 把 `RegistryDataLoader.RELOADABLE_REGISTRIES` 里的表整体重建，
其中六张属于战利品族：`loot_table`、`predicate`、`item_modifier`、`context_int_provider`、
`context_float_provider`、`slot_source`。Bamboo 里它们是 `mc_bamboo_loot::LootData`，每一代数据一份：

```text
后台加载线程                                             主控（换代）              读的一侧
table_overrides::build(资源, 标签快照, 六表的标签, 上一代)  DataGeneration.loot      求值：LevelView::loot_data()
  没有包动六张表和标签 → LootData::built_in()（进程里一份）  随整代一起换；旧的一代      / LootParams.data / LootContext::data()
  输入和上一代一样     → 复用上一代的 Arc                    没人拿着就释放             解析：LootData::scope（线程局部），
  否则 LootData::new + validate()                                                    DataGeneration::with_parser 包住命令解析、
    任一条目解不出、引用绑不上、绕回自己 → 整个候选作废                                  补全、函数编译和奖励
```

- **根的形状照官方各表的编解码**：`predicate` 是带 `type` 的对象；`item_modifier` 和 `slot_source` 的根只能是
  带 `type` 的对象（数组、名字都不行）；两种提供器的根是常量或带 `type` 的对象，不能是名字（`Codec.INT`
  对 `1.5` 取整数部分，照做）。表里的条件 / 函数位置是 holder：名字、内联值，或列表（可以混着写），
  `sequence` 的 `functions` 和 `all_of` / `any_of` 的 `terms` 还可以写 `#标签`。
- **三种失败分开**：解码失败（坏 JSON、缺 `type`、未知类型、多余的根形状）、引用不到（名字或标签没绑上）、
  递归引用，都让整个候选作废、世界留在原来那一代；参数集不符之类的语义诊断只记日志（官方
  `ProblemReporter` 里只有 `isFatal` 的才抛）。
- **命令参数**（官方 `ResourceOrIdArgument`）：名字在解析期按这一代查，没有报
  `argument.resource_or_id.no_such_element`；内联值在解析期按那张表的内联编解码检查一遍，里面按名字的引用也要
  绑得上，否则 `argument.resource_or_id.failed_to_parse`。函数里出现这样的行，那个函数加载不上，候选照常接受。
  `execute if|unless predicate`、`item modify`、`loot ... loot <表>`、两种提供器参数和槽位来源都走这条路，补全
  列这一代的名字。
- **熔炉和酿造台的数值**：`ResolvableInt` / `ResolvableFloat` 按名字查提供器。没有包动战利品族的代，机器走
  `mc-bamboo-recipes` 里写死的内置数值（和注册表求值逐项相等，有单测守着）；否则 `RecipeSource` 带一份
  `FuelNumbers`（`datapack/fuel_numbers.rs`）。加载阶段解析提供器，消耗燃料前按当前工作站的格中心、方块状态、
  方块实体组件和世界视图依次求时间或次数、速度，各求一次。随机数来自当前世界。
- **堆肥桶**按物品堆的 `compostable` 组件求层数，玩家、漏斗、农民共用当前方块状态和格中心。
  玩家和农民会提供交互实体，漏斗没有。无覆盖时普通物品仍用生成的抽样表。
- **`furnace_smelt`** 经 `LevelView::recipes()` 读这一代的配方，产物带组件，数量照 `use_input_count`。
- **服务端标签**（`tags/loot_table`、`tags/predicate` 等不发给客户端的标签）在 `ReloadableTags` 里按代保存，
  六张表自己的标签同时放进 `LootData` 供解析期展开。
- 对拍：`pack-loot`（表、命名谓词 / 修饰器 / 提供器的求值和工作站数值）、`pack-registry-tags`、
  `pack-registry-elements`（49 个变体的接受 / 作废、名字和能编译的函数）、`pack-commands`（同一组命令在官方
  命令分派器和 Bamboo 里各跑一遍，比每条命令的反馈和写回的分数：按名字和内联写的谓词、战利品表，编译时绑定
  名字的函数、进度的函数奖励，以及直接跑的 `advancement grant|revoke` 的反馈）都是目录包和 zip 各跑一遍。
- 内联参数解不出来时，翻译键和官方一样；后面的说明文字只对齐了两种：引用绑不上
  （`Failed to get element <名字> from registry <注册表>`）和按 `type` 分派的值缺 `type`
  （`No key type in MapLike[<值>]`）。别的解码失败的说明文字是 Bamboo 自己的。

2026-12-04 的记录（共享机器，一分钟负载 30–80）：

- 无包热路径，改前（主线 `0e51c93b4`）和改后各编一份发布版，交替各跑 15 次 `menu/hot_loops.rs`，取每次里
  最快一轮的中位数：方块标签查询 1.57 → 1.56 ns，方块掉落 212.32 → 210.67 ns，附魔台选附魔
  281.65 → 274.58 ns，差别在噪声里。方块标签查询和附魔菜单这两条的代码这一期没有动。
- 反复换代：`repeated_swaps_free_old_generations_and_reuse_tag_sets` 来回停用、启用一个动了标签、六张表和函数的
  包 12 轮，每换一代上一代的 `DataGeneration` 和它的 `LootData` 都已释放，装过的数字标签集份数不变。
- 改坏确认：去掉内联值的引用检查，`pack-commands` 每种包装 2 条命令不一致、`pack-registry-elements` 30 个候选的
  函数表不一致；让未知条件类型不算解码失败，`pack-registry-elements` 有 2 个候选「Bamboo 接受、官方作废」；
  关掉工作站数值的按代求值，`pack-loot` 58 项里 10 项不一致；让标签集不按内容复用，
  `reinstalling_the_same_content_reuses_the_installed_set` 失败。

已知和官方不一样的地方：

- 脱离世界的配方查询仍用工作站缺省状态、原点和独立随机流。实际工作站支持方块组件，尚不支持原始 NBT 谓词。
- 堆肥时农民只提供类型、位置和生物标记，并行模式下随机数用该实体的并行随机源。
- 内联参数在解析期检查一次、执行时再解码一次。
- 交易集、`villager_trade` 是世界注册表（第三期），这里只让它们解析时看这一代的标签。

## 10.5 数字标签的读者按世界绑定（已实现）

**决定（2026-12-04）。** 用线程绑定，和第三期的进程级绑定（`mc_bamboo_data::world_registries::Binding`，
启动注册表的画和聊天类型两张表）一起收拢成同一套「线程入口绑定当前世界」的机制。同一天做完，下面先记
改之前的样子和选型，再记做成的样子。

**改之前。** `BlockState::is_tagged`（324 处）、`item_is_tagged`（81 处）、`in_tag`（59 处）、`block_tag` /
`item_tag` / `entity_type_tag`（约 70 处，返回 `&'static [i32]`）、直接拿 `active_tags()` 的约 30 处和附魔菜单的
`TagCache` 都读 10.3 的进程级指针。后果有两条：同一个进程里的几个世界共用最后装上的那一份；换下来的不释放
（按内容复用，上限 4096 份）。按名字的读者（命令、配方、进度、发包、战利品族）已经读各自那一代的
`TagSnapshot`，不受影响。第三期的 `world_registries` 是同一类过渡安装点：进程里一个 `ACTIVE` 指针加持有者
计数，第二个内容不同的世界直接拒绝打开。

**为什么是线程绑定。** 调用点近 600 处，不用改签名。代价是每次查询多读一次线程局部：Linux 上应该是一条
相对线程寄存器的读（没在 Linux 上测过），macOS arm64 上要经过一次 `tlv_get_addr` 间接调用，比原来的三次原子读（当前代号、`INSTALLED`
的槽、内置表的 `LazyLock`）还慢一点。所以另加一条近路：进程里没有任何一份包编译出来的标签集活着时，每条
线程绑着的只可能是内置的那一份，查询直接读一个进程级指针（`tag_set::EVERYONE`，一次原子读），不碰线程局部。
`TagSet::from_table` 每编译出一份就把这个指针清空，最后一份释放时再指回内置的；两头都在同一把锁里做。调试构建
不走近路（没绑定的线程才抓得到），改成每次查询核对「近路不空时，线程绑着的就是内置的那一份」。

发布构建三条热循环的改前改后对照（`menu/hot_loops.rs`，改前 = 主线 `79fb9bf3a` 单独编一份；改前、改后交替各跑
四次，每格是 15 轮里最快一轮的每次调用纳秒数；共享机器，一分钟负载 50–58）：

| 热循环 | 改前（四次） | 改后，无包（走近路） | 改后，进程里有包编译的标签集（读线程局部） |
|---|---|---|---|
| 方块标签查询 | 1.60 / 1.58 / 1.58 / 1.54 | 1.41 / 1.41 / 1.39 / 1.42（约 −11%） | 1.75 / 1.75 / 1.75 / 1.83（同批改前 1.66 / 1.61 / 1.62 / 1.66，约 +7%） |
| 方块掉落 | 216.04 / 214.68 / 215.49 / 212.87 | 209.69 / 215.69 / 212.32 / 218.02（噪声内） | 222.30 / 229.49 / 233.28 / 227.22（同批改前 220.42 / 228.52 / 229.20 / 219.71，约 +1.5%） |
| 附魔台选附魔 | 289.83 / 289.56 / 283.08 / 288.86 | 256.67 / 265.57 / 254.69 / 265.11（约 −9%） | 268.61 / 277.26 / 267.90 / 262.43（同批改前 307.67 / 303.10 / 309.44 / 293.33，约 −12%） |

最右一列是加近路之前的同一份代码跑出来的，也就是进程里有世界装了动标签的包时每次查询走的路径：macOS 上每次
标签查询比改前多约 0.1 ns。附魔台变快是因为选一次附魔只取一次定义表（原来每个候选附魔取一次）。

合进主线 `6c625f7e4` 以后和那个主线提交再对照一遍（同样交替四次，一分钟负载 10–11），无包：方块标签查询
1.53 / 1.52 / 1.52 / 1.55 → 1.39 / 1.39 / 1.41 / 1.39 ns，方块掉落 210.21 / 211.31 / 209.60 / 211.86 →
205.77 / 209.08 / 207.43 / 205.45 ns，附魔台选附魔 282.28 / 277.56 / 281.35 / 276.68 →
248.24 / 251.50 / 244.44 / 245.47 ns。

**做成的样子。**

1. 所有权：`TagSet` 自己拥有内容，归 `DataGeneration`（`bound.tags: Arc<TagSet>`）：没有包动标签时是进程共用
   的内置那一份（`TagSet::built_in()`），标签和上一代相同时沿用上一代的，否则这一代自己用
   `TagSet::from_table` 编译一份（先核对内置标签都在原来的下标上）。随这一代一起释放。`INSTALLED` 泄漏表、
   `install_tags` / `reset_tags`、按内容复用和 4096 份上限、`tag_test_lock` 都删了。启动表的视图
   （`WorldRegistries`，画和聊天类型）开世界时冻结一次，各代共享（`bound.registries`）；`ACTIVE` / `HOLDERS` /
   `Binding` 和「内容不同就拒绝」都删了，同一个进程里第二个启动表不同的世界照常打开。
2. 绑定：`mc_bamboo_data::world_data`。`WorldData { tags, registries }` 是一代里随线程走的那部分；线程局部
   存两个裸指针（热路径只读它们）和一个拥有 `Arc` 的所有者槽。`data.bind()` 返回守卫，析构时恢复进来之前的
   绑定，可以嵌套；守卫不是 `Send`，不能留过 `.await`。另外三个入口：`rebind()` 就地换（主控刻中途换代，
   外层守卫照样恢复）、`ensure()`（已经绑着同一份就不再套一层，世界的各个入口用）、`carry()`（把当前线程的
   绑定带到它起的线程）。`world_data::Shared` 是一个世界「现在这一代」的单元格：世界换代时发布，后台线程和
   连接任务每干一件活绑一次、干完就放，所以空着等活的线程不拿着哪一代。
3. 读：`mc_bamboo_data::tagged(group, tag, id)` 是热路径（无包时一次原子读、否则再加一次线程局部读，然后
   两次下标、一次位测试），`BlockState::is_tagged` 等都走它。`active_tags()`、`world_registries::active()` 返回读句柄
   （`ActiveTags` / `ActiveRegistries`，解引用成表），`block_tag` / `item_tag` / `entity_type_tag` 返回
   `Option<TagIds>`（解引用成 `[i32]`）。句柄不该留过绑定变化：调试构建在换绑定时断言没有活着的句柄；发布
   构建里真发生了，换下来的那份留到句柄都放掉才释放，不会悬空。
4. 没绑定就读：调试构建 panic，带上线程名；发布构建读内置表接着跑。只有两种线程放行（第一次读时自动绑
   内置表）：进程的主线程，和 libtest 给用例起的线程（线程名是用例路径，只有标识符和 `::`）。项目自己起的
   线程要么没名字、要么名字里带 `-`，都得绑；新起的线程照这个规矩起名。`world_data` 的单元测试
   `an_unbound_thread_is_caught_in_debug_builds` 守着这条。
5. 按标签算好的缓存归标签集：`TagSet::derived(槽, 构造)` 每份标签集第一次用到时算一次（现在只有附魔台和
   铁砧的附魔定义表一个槽），随标签集释放，取代 `TagCache`。附魔台选附魔整次只取一次表。
6. 跟着改了返回类型的接口：`painting::name`、组件存档的 `id_name` 返回 `Cow<'static, str>`（包加的条目名字
   归这一代，不再泄漏成 `&'static`），`painting::placeable_ids` 返回 `Vec<i32>`，协议里的
   `world_keys` 换成闭包 `with_world_keys`。

**线程入口**（2026-12-04 在合了第三期的树上按 `thread::Builder` / `thread::spawn` / `thread::scope` 数的清单，
逐处的处理）：

| crate | 入口 | 处理 |
|---|---|---|
| game | 主控：`World::build`、`World::run`、`World::tick`、不经刻的 `*_unpaced` / `lend_director` / `recall_director` | `bind_data()`（`ensure`）；换代时 `PackState::install` 就地 `rebind`，并发布到 `Shared` |
| game | `island_pool.rs` 的 `run_worker` | 每个岛的一刻绑它带来的那一代（`region.global.data`），跑完就放 |
| game | `compute_pool.rs` 的工作线程 | 每个任务绑一次 `Shared`；`ChunkJob` 的生成任务里再套一层内置表（见下） |
| game | `director_thread.rs` 的 Director 线程 | 每推进一小批绑一次宿主带的 `Shared` |
| game | `chunk_tracking.rs` 的临时编码线程 | `carry()` |
| game | `structure_template.rs`、`exploration_map/trade.rs`、`exploration_map/chest.rs` 的后台线程 | 每份活带着提交方的 `carry()`，干一件绑一次 |
| game | `datapack.rs`：加载线程、析构旧代的线程 | 加载线程在 `load()` 里绑正在建的新一代；析构线程不读，入口有注释 |
| game | `advancements.rs`、`worldgen_structures.rs` 的预热线程 | 预热进程共用的状态，绑内置表 |
| game | `world/watchdog.rs`（2 处） | 不读，入口有注释 |
| game | `outgoing.rs`、`worldgen.rs`、`worldgen_features.rs`、`secure_chat/mod.rs`、`command/parse_fuzz.rs`、`worldgen_structures.rs` 其余 3 处 | 只在测试模块里 |
| blocks | `entity/parallel.rs`（常驻池和每刻起线程的执行器） | 一批任务带着派活线程的 `carry()`，后台线程跑这一批时绑；`entity/store.rs` 的两处只在测试里 |
| protocol | `stack_hop.rs` 的换栈线程 | `carry()`；`deep_stack.rs` 只在测试里，绑内置表 |
| server | 连接任务（tokio） | `play.rs` 每解码并处理一帧绑一次（`InboundSender::bind_world_data`）；握手、状态、登录、配置阶段不读这两类表 |
| server | `server.rs` 的世界线程、名单写盘线程，`logging.rs`、`console.rs` | 世界线程由 `World::build` / `run` 自己绑；其余不读，入口有注释 |
| world / storage / worldgen | `light/storage.rs`、`world_dir.rs`、`climate.rs` | 只在测试模块里 |
| storage | `chunk_io.rs` 的 IO 线程和压缩线程 | 只读写编好的字节，不读，入口有注释 |
| examples、tools | 两个世界生成基准、`mc-bamboo-vanilla` 的重放 / 对拍线程、`wg_perf`、`entity_churn` | 绑内置表；不经 `World` 直接开包的重放入口（`loot_world_samples`、`pack_replay`、`pack_create_replay`）绑自己开的那一代 |

**换代的那一刻。** 主控线程在 `PackState::install` 里就地换成新的一代；后台线程和连接任务从下一件活起读新的；
岛在下一次派出时带上新的一代，一刻之内每个岛从头到尾读同一代（改之前，已经派出去的岛线程会在一刻的中途
看到新标签）。旧的一代在世界换走、主控换了绑定以后没人拿着，连同它自己编译的标签集一起释放
（`repeated_swaps_free_old_generations_and_reuse_tag_sets`）。

**世界生成读的标签另算。** 无包改动的生成器共享核心缓存，有生成定义改动的世界各自持有地形、地物和结构起点缓存。
两条路径的缓存都没有标签代，因此生成任务、预热线程仍绑定内置标签，解析期展开方块标签也查内置表。
运行时在岛上长树使用当时绑定的世界标签。若要让生成任务读取重载后的标签，还需要区分缓存依赖的标签代，
处理尚未交付的旧任务。

**验收。** 调试构建跑全套测试和探针时没绑定的读会直接 panic。另外有四条测试守着「绑的是自己世界的那一代」：

- `world/datapack_tests.rs` 的 `two_worlds_in_one_process_read_their_own_tags`：同一个进程两个世界各装各的包，
  计算线程、Director 线程都开着。函数里的 `#标签`、掉落（正确工具判定）、附魔台各读各的，没开世界的线程读内置
  的；岛线程上跑的方块刻也是：玻璃上的沙子只在把玻璃放进 `#fire` 的那个世界里掉下去。
- 同一个文件的 `a_saved_painting_item_keeps_the_key_of_its_world`：箱子里一幅包加的画，区块卸载时由计算线程
  编码存盘，盘上写的是这个世界的键；再加载回来（计算线程解码）还是这幅画。
- server 的 `tests/registry_packs.rs`：`two_worlds_with_different_startup_tables_open_side_by_side`（两个启动表
  不同的世界同时开着，聊天类型和画的编号各按各的表）和 `a_client_item_is_decoded_against_the_tables_of_its_world`
  （客户端发来的物品在连接任务上解码，只在这个世界的表里有的画编号收得下）。
- `datapack/tests.rs` 的 `repeated_swaps_free_old_generations_and_reuse_tag_sets`：换代以后旧代和它的标签集都
  已释放，当前线程读到的是新的一代。

改坏确认（2026-12-04，每处改完跑测试再还原）：

| 改坏 | 抓到它的测试 |
|---|---|
| 岛线程入口不绑定 | 6 条：`island_pool_tests` 的 5 条和两个世界那条，都是 `bamboo-island-0` 没绑定就读的 panic |
| 岛线程绑成内置表 | 两个世界那条：沙子没掉下去 |
| 计算线程每件活不绑定 | `a_saved_painting_item_keeps_the_key_of_its_world`：`bamboo-chunk-worker-0` 没绑定就读，这次存盘失败 |
| 连接任务解码一帧时不绑定 | `a_client_item_is_decoded_against_the_tables_of_its_world`：`tokio-rt-worker` 没绑定就读 |
| 换代时主控线程不就地换绑定 | `data_packs_override_tags_and_a_reload_recompiles_them`、`repeated_swaps_free_old_generations_and_reuse_tag_sets` |
| 换代时多留一份旧代的标签集 | `repeated_swaps_free_old_generations_and_reuse_tag_sets` |
| 有包编译的标签集活着时近路不关 | `world_data` 的 4 条单元测试，调试构建（近路和绑定不一致的断言）和发布构建都失败 |

**没选的两条路。** 显式把标签集传到每个调用点：最干净，没有漏绑线程的问题，但方块行为、生物 AI 的 trait 签名
要改几百处。保持进程级指针、只做回收（按岛借还的边界找静默期释放）：解决不了多世界隔离，`&'static` 的接口
照样要换。

## 11. 现状

（2026-11-28）

- 第 1 步：**已做**。`mc-bamboo-datapack`（元数据、仓库、资源查找、函数行处理、标签）；`level.dat` 的
  `DataPacks` 读回和写出；`/datapack list|enable|disable`、`/reload`；后台线程加载、刻首换代。
  此阶段之后补上了 zip 包和 `/datapack create`。
- 第 2 步：**已做**。函数库和宏、执行器（队列、帧、配额、分叉上限）、`/function`（含 `with`）、
  `/return`、`#load` / `#tick`、`execute if|unless function`、`execute store ... run function`。
  和第 4 节写的一样，后两个是就地嵌套执行。`ParsedCommand.run_parsed` 让 `/execute` 的链尾在解析
  这一行时就解析好。
- 第 3 步：**已做**。`/schedule` 和 `data/minecraft/scheduled_events.dat`（官方 `TimerQueue.CODEC`
  的形状）。`mc-bamboo-vanilla saved-data` 已让官方 codec 解码 Bamboo 写出的文件、让 Bamboo `from_tag`
  读回官方写出的文件并原样写回，双向 0 不一致；官方 `CompoundTag` 的键物理顺序和 Bamboo `to_tag` 不同，
  但 NBT 复合标签无序，对拍按键名比较（见第 8 节）。
- 第 4 步：**换了做法**（10.2）。多岛时 `#tick` 和计划事件在各岛线程上跑，主控不再为它们借世界；只有
  一个岛时仍在主控上跑。`BorrowClass` 的编译期计算不再需要。
- 第 5 步：**部分**。标签（10.3）和战利品表 / 谓词 / 物品修饰器（`mc_bamboo_loot::overlay`，原文覆盖层，
  `LootTable::from_name`、按名字引用的条件 / 函数先查它）已做；配方、进度没做。`execute if predicate <名字>` 和
  `/item modify <名字>` 按执行时世界那一代解析名字。
- 第 6 步：分配计数测试见 README；`/execute` 可挂起和名字的代数缓存没做。
- 对拍：第 8 节的函数进程内对拍（官方 `ServerFunctionLibrary` 跑同一组函数）没做；`level.dat` 的 `DataPacks`
  和各份 saved data 有 `saved-data` 官方 codec 对拍（含 `scheduled_events.dat` 双向，见第 3 步），函数部分仍只有单元测试。
- 本期收尾（在 1–4 步之上）：函数名、计划事件 id、包名的参数节点补上官方 `minecraft:ask_server`
  标记（`suggest_nothing` 暂返回空表）；`/datapack enable|disable` 连发时用一个 `target` 选中表让
  后一条在前一条的结果上改（官方同步，天然如此）；`execute if|unless function` 解析不到函数或标签为空时
  整条链终止、`return run` 下排 `FallthroughTask`（官方 `scheduleFunctionConditionsAndTest` 的
  `functionCount == 0` 分支）；`TimerQueue` 只在排过事件（或从存档读过）时才写
  `scheduled_events.dat`，每刻用 `has_due` 判空、没到期事件不借世界。这些都补了单元测试。
  **注意**：分离驱动下岛已派出、刻首函数阶段借不到世界时，到期的计划事件留到下一刻刻首补跑，这与第 5 节
  写的「时间推进之后触发」在分离驱动下有一刻之差，是待核实的多岛适配，见分支汇报的疑点清单。
- 续做（接手）：`scheduled_events.dat` 的官方 `TimerQueue.CODEC` 双向对拍已补进 `mc-bamboo-vanilla saved-data`
  （`SavedDataOracle` 的 `scheduled` 模式 + `mc-bamboo-game` 的两份 `oracle-samples` 样例），存档关键路径 0 不一致；
  没有改动线程模型、tick 顺序或生产代码的行为。第 5、6 步和第 10 节的拍板点仍未动。
- （2026-12-04）第二期：`/datapack create`（同步写盘，见 10.1「建包命令的可见性与耗时」）；战利品族按代所有
  （10.4），`mc_bamboo_loot::overlay` 和按名字的进程级缓存已删；`execute if|unless predicate`、`item modify`、
  `loot` 的名字参数、内联参数和补全读当前这一代；熔炉 / 酿造台数值按代求值；服务端标签按代保存。数字标签的
  读者还读进程级指针，只先做了按内容复用；按世界读定了用线程绑定，另开任务和第三期的进程级绑定一起做
  （10.5）。
- （2026-12-04）合了第三期。顺手对齐两处命令反馈：`scoreboard players set` 只数值不是 0 的持有者
  （官方 `CommandResponseTracker` 的 `NON_ZERO`），所以置 0 报 multiple、数量 0；`/advancement grant|revoke`
  的反馈参数照官方填（进度名 `Advancement.name`、恰好一个玩家时的玩家名、否则玩家数；成功只数有改动的玩家，
  失败数全部目标），找不到判据和找不到进度各有自己的失败，完成公告里的进度名也用同一个组件。
  `advancement-command-oracle` 改成走真正的命令入口、比较整条反馈；`pack-commands` 加回三条置 0 命令和直接跑的
  进度命令。两处各做了改坏确认。没有调用方的 `tag_set::with_pending_tags` 已删。
- （2026-12-04）数字标签和启动表的读者按世界绑定（10.5）：标签集和启动表的视图归每一代所有，干活的线程在
  入口绑当前世界的那一代；进程级的标签指针、泄漏表和启动表的进程级绑定都删了，同一个进程里几个世界各读
  各的，旧的一代连同它的标签集一起释放。世界生成仍读内置标签。
