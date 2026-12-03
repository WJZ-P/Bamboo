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

- 世界线程从不等 IO（`docs/design.md`）：`/reload` 只发请求。同一时间只有一个重载在跑，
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

| 类 | 目录 | 现有内部表示 | 接口 |
|---|---|---|---|
| 战利品表 | `loot_table/` | `mc-bamboo-loot` 的表（已能从 JSON 建） | `LevelView::loot_table` 先查覆盖层；`loot_table_tag` 接上 |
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

世界生成的数据（`worldgen/`、`dimension_type/`、群系、结构）官方只在开服时读、不随
`/reload` 变。Bamboo 的世界生成全部来自生成器导出的表，这一轮不让数据包覆盖。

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
5. **世界生成数据不让数据包覆盖**（第 7 节末）。检测到包里有 `worldgen/` 时记一条警告。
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
    它在命令动作里写盘；Bamboo 要经后台线程。排在第 1 步之后做，可以吗？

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

### 待定的建包命令返回时机

26.3 的 `DataPackCommand.createPack` 在写完 `pack.mcmeta` 并关闭文件后才发成功消息、返回 1。创建本身不会重新发现或选中包。进程内用所有者权限执行 `execute store success` 和 `execute store result`，每次先将目标分数设为 19，得到以下结果。

| 目标 | 官方 success | 官方 result | 当前世界命令的 success / result |
|---|---:|---:|---:|
| 新的合法目录名 | 1 | 1 | 0 / 0，命令尚未接入写盘 |
| 已有的普通文件 | 0 | 0 | 0 / 0，命令仍报告写盘失败 |

官方对已有文件报 `already_exists`。另测 300 个小写字母通过了名字检查，文件系统拒绝创建时，`store result` 写 0 并报 `io_failure`。单独对照仓库写盘入口，目录包和归档各 16 次调用，错误类别、文件树、元数据字节和发现后的选择相同。

世界线程按第 2.3 节继续推进。命令执行器当前在动作返回时消费结果；岛交给主控的待定编号在主控执行该动作时结算。后台拿到真实文件系统结果时，原来的 `execute` 调用可能已经返回。这里需要确定哪一段命令序列应等结果。

1. **保留依赖建包结果的执行顺序。** 只在实际执行到建包时挂起该命令链，保留来源、执行帧、数据代、配额及回调，不持有岛的借用。后台完成后在可借世界的边界交付反馈和真实结果，再继续 `return run`、函数余下的条目和该来源排在后面的命令。其他来源和世界刻可以推进。此方案需要扩展当前就地执行的嵌套命令帧。
2. **允许同一来源的后续命令先运行。** 建包作业保存来源和结果回调，后台完成后交付真实反馈和写回。随后读取分数或列包的命令可能看到旧值。要求函数返回值的调用还要约定交付时点。此方案改变可观察的命令顺序，需要明确接受该差异。

倾向第一项。验收时在建包之后立即读取分数，再测普通文件占名、真实写盘错误、嵌套返回、两次同名创建和创建后发现。两种包装复用同样的输入和来源权限。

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
- **只留一份**（`exec::keeps_global`）：来源没有执行实体、岛又不是主岛（家岛）时不进队列。
- **计划事件**：主控在游戏时间加一之后把到期事件按名字解析成函数表，带批次号放进每个停放着的岛的
  `Region::due_functions`，不在手里的岛经出站队列（`FanOut::Run`）落地时收下；拆岛两边各留一份，合岛按
  批次号去重。岛在 `#tick` 之后跑（官方的先后）。
- 和官方的差异逐条写在 README「数据包和函数」的已知限制里。

## 10.3 标签覆盖（已实现）

```text
生成器                     后台加载线程                              主控（换代）
tags.rs        展开好的表   tag_overrides::build:                      PackState::apply_tags:
tag_sources.rs 原文 ───────▶ 没有包动标签 → None                        和现在生效的相同 → 不动
                            否则：原文那一层 + 各包的文件               否则 install_tags（预编译位集，
                            （tags::load_onto，replace 清掉下面的）       原子换指针）或 reset_tags
                            → tags::build 照 TagLoader 展开            → tags_changed → World 重发
                            → TagTable（内置标签保持下标）               update_tags
```

- `mc_bamboo_data::tag_set`：`TagSet { groups, bits, names, generation }`；`active_tags()` 读一个原子下标再读
  一个 `OnceLock`，不加锁；换下来的不释放。`install_tags` 先核对内置标签都在原来的下标上，不对就拒绝。
- 读的一侧：`BlockState::is_tagged`、`item_is_tagged`、`fluid_type_is_tagged`、`in_tag`、`block_tag` /
  `item_tag` / `entity_type_tag`，以及原来直接扫 `TAG_GROUPS` 的二十来处（改成 `active_tags().groups`，
  形状相同）。世界生成仍读内置的 `TAG_GROUPS`。
- 限制见 README「数据包和函数」的已知限制。

## 11. 现状

（2026-11-28）

- 第 1 步：**已做**。`mc-bamboo-datapack`（元数据、仓库、资源查找、函数行处理、标签）；`level.dat` 的
  `DataPacks` 读回和写出；`/datapack list|enable|disable`、`/reload`；后台线程加载、刻首换代。
  没做：zip 包、`/datapack create`、`function-permission-level` 的配置接线。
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
  `LootTable::from_name`、按名字引用的条件 / 函数先查它）已做；配方、进度没做，`execute if predicate <名字>` 和
  `/item modify <名字>` 的名字解析没接。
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
