# 项目结构和线程模型

crate 划分、依赖方向和线程模型的简述。本文原是 README 的「项目结构」「线程模型」两节，内容照原文保留；完整设计见 [design.md](design.md)。

## 项目结构

| 路径 | 职责 |
|---|---|
| `crates/mc-bamboo` | 命令行入口，可执行文件 `bamboo` |
| `crates/mc-bamboo-server` | 网络层：监听、连接状态机、读写队列、登录准入；另管日志、备份、卡顿诊断、大事记和世界俯视图 |
| `crates/mc-bamboo-game` | 世界线程：tick、玩家、区块跟踪、实体同步、方块交互、方块实体的物品数据、聊天，不依赖 tokio |
| `crates/mc-bamboo-protocol` | 网络协议：VarInt、帧、数据包、物品数据组件，只处理字节 |
| `crates/mc-bamboo-world` | 游戏世界：区块、调色板、光照、超平坦，不知道网络 |
| `crates/mc-bamboo-worldgen` | 世界生成的数学和区块级生成：随机源、噪声、密度函数、气候、群系源、官方群系温度、含水层、主世界 `BIOMES` / `terrain`（`doFill`+地表+雕刻器）、features 和结构件的纯函数；`terrain`、features 各 decoration step、结构件放置和生成期光照都已接进 Director 流水线（在 `mc-bamboo-game::worldgen` 里组装成 `RegionColumn`） |
| `crates/mc-bamboo-blocks` | 方块行为：放置、形状更新、破坏、右键（含工具对方块的右键）、计划刻、方块事件、会 tick 的方块实体（按事件休眠）和触发级红石缓存，纯逻辑，不知道网络和存储 |
| `crates/mc-bamboo-datapack` | 数据包的纯逻辑和读盘：`pack.mcmeta`、仓库和启用顺序、按过滤器和覆盖层查资源、`.mcfunction` 的行处理和宏模板、标签文件的展开，不认识命令树和世界 |
| `crates/mc-bamboo-command` | 命令分发和参数解析：Brigadier 风格的树、坐标、方块状态、选择器，纯逻辑，不知道网络 |
| `crates/mc-bamboo-recipes` | 配方查找和匹配：有序、无序、烧炼、切石机、锻造、酿造和特殊配方，纯逻辑，不知道网络和世界线程 |
| `crates/mc-bamboo-advancements` | 进度系统的纯数据层：共享只读树、官方显示排版、玩家进度和进度档案 JSON 编解码，不认识世界线程 |
| `crates/mc-bamboo-loot` | 战利品表：方块掉落已经接进生存和冒险挖掘、爆炸、可替换方块的破坏和 `/loot`，箱子填充接进开箱和容器读写，实体死亡掉落也已接进生物死亡流程 |
| `crates/mc-bamboo-core` | 共用的基础类型：方块坐标、区块坐标、方向、玩家档案 |
| `crates/mc-bamboo-auth` | 正版验证和协议加密：RSA 密钥对、AES/CFB8、serverId 哈希、问 session server |
| `crates/mc-bamboo-nbt` | NBT 编解码，解码带官方的配额和深度上限 |
| `crates/mc-bamboo-data` | 版本数据：由官方服务端生成的协议号、包 ID、方块、物品、配方、战利品表、注册表和标签 |
| `apps/desktop` | 桌面控制台：Tauri + React + styled-components |
| `tools/mc-bamboo-vanilla` | 开发工具：生成版本数据、用官方代码验证 Bamboo 的协议、方块行为、光照、菜单、熔炉、酿造台和营火的逐刻状态、物品组件、方块谓词、配方、进度树与包字节、战利品表、世界边界和世界生成 |
| `tools/mc-bamboo-memprof` | 堆内存分析器：用记账全局分配器按调用栈统计还活着的字节、按归属汇总，实测空载 / 一人在线 / 玩家离开后的进程内存构成（`run.sh` 起服取样；符号解析在 Windows 上用 PDB，在 macOS 上用 `atos`） |

依赖方向是单向的：

```text
mc-bamboo   apps/desktop
       \     /
  mc-bamboo-server ─── mc-bamboo-auth
         |
   mc-bamboo-game
    /    |     \
protocol blocks world
```

`world` 和 `recipes` 只依赖 `core` 和 `data`；`protocol` 也依赖它们，另外依赖 `nbt`；
`blocks` 也依赖 `protocol`，容器里的物品直接用 `protocol` 的 `ItemStack`。
`command` 依赖 `core`、`data`、`blocks` 和 `uuid`；只有 `game` 依赖它。它不认识网络，也不认识世界线程。
`recipes` 依赖 `data` 和 `protocol`：组装产物要写组件。它不认识数据包的帧，也不认识世界线程。
`datapack` 不依赖别的 crate（只用 `serde_json`、`regex`、`tracing`）；只有 `game` 依赖它，把它读出来的函数源文件
用命令树编译成指令序列。
`auth` 只有 `server` 依赖它，它自己只依赖 `core`：它不认识数据包，也不认识世界线程。
`worldgen` 是纯函数；`game` 现在既用它算 `Biome.getTemperature`（天气的结冰、积雪和降水
类型），也在 `game::worldgen` 里调它的 `BIOMES` / `terrain` 生成区块接进 Director 流水线
（`worldgen` 本身不认识世界线程，`RegionColumn` 的组装在 `game`）。工具里的
`chunkgen` / `worldgen` / `gen-world` oracle 用其余的数学并逐格对拍。它依赖 `data`
（官方导出的世界生成数据和群系气候表）和 `blocks`（里面有官方的 `LegacyRandomSource`）。
`loot` 算方块掉落、实体死亡和箱子填充，由 `game` 在挖掘、爆炸、`destroyBlock`、`/loot` 和容器第一次读写时调用；
它依赖 `data`（嵌入的战利品表 JSON）、`blocks`（随机源、方块状态）和 `core`（`Mth.sin` 的查找表）。

## 线程模型

连接任务处理网络 I/O 和心跳，主控推进全局状态并路由请求。主世界、下界和末地分别管理区块票和加载流水线；同一维度内相距较远的玩家群可以分到不同的岛。岛持有本地玩家、实体和区块，执行一刻后把跨岛工作交回主控。

主控等下一刻的时候，要及时回应的请求（挖、放、点容器、攻击、命令、聊天、控制台）到了就处理，并立刻把回应发给提请求的人；移动这类每刻都有的包、进服和离开仍等下一刻开头。规则见 `crates/mc-bamboo-game/src/world/between_ticks.rs` 开头。

一个岛的一刻在一条线程上推进。实体计算、实体同步、定位栏和出站多播的补齐可以各算各的，人或实体多时分给这条线程的实体工作池，结果和收到的字节与单线程相同（性能优化文档「所有人挤在一处时的一刻」一节）。

管理界面看的实况（谁在哪、各个岛忙不忙）只在有窗口正看着时才取，约每秒一次。岛在自己那一刻的末尾、在自己的线程上把玩家和区块抄一份，交回时带给主控；主控补上延迟和快慢，放进一格，JSON 和推送在界面那一侧做。不为它等任何岛，也不让岛多停一次，拼的时候还在外面跑的岛用它上一次抄的，从来没抄过的用主控自己有的：Director 记着它拿哪些区块，票记着人在哪个区块。不分岛时主控要一直等岛，等了一秒以上就趁等的时候拼。没人看时世界线程每刻只多读一个原子数。见 `crates/mc-bamboo-game/src/live.rs`。

默认配置允许岛并行推进。`island_threads=0` 切换为齐步执行，`islands=false` 关闭同维度内的拆岛。线程归属、交付顺序和刻间差异见 [世界模型设计](world-model-design.md) 和 [多区域 tick 设计](multi-region-tick-design.md)。
