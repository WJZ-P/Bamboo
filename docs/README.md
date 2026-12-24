# 文档索引

目标版本只有一个：Minecraft Java 26.3，协议 777，`DataVersion` 5023。

## 使用说明

第一次开服请从[运行指南](running.md)开始，已有世界先查[存档说明](saves.md)。

| 文件 | 内容 |
|---|---|
| [running.md](running.md) | 构建和运行、缺省的性能取舍、桌面控制台、日志和崩溃报告 |
| [saves.md](saves.md) | 存档格式、能恢复的字段、兼容边界和已知限制 |
| [features.md](features.md) | 现在能玩什么：逐项功能、对拍方法和已知限制 |
| [architecture.md](architecture.md) | crate 划分、依赖方向、线程模型简述 |
| [upgrading.md](upgrading.md) | 升级游戏版本、重新生成版本数据、各对拍命令的用法 |
| [plugin-reference.md](plugin-reference.md) | 按用途查 349 个宿主接口、原生 Rust 调用示例及错误处理 |
| [plugin-ecosystem.md](plugin-ecosystem.md) | 菜单、权限、变量和生物行为：现有能力、示例与缺口 |
| [plugin-api-comparison.md](plugin-api-comparison.md) | 对照 Spigot、Paper 26.3 的公开方法、事件和玩法缺口 |
| [plugin-guide.md](plugin-guide.md) | 插件作者入门：模板、测试、打包、WASM 组件插件 |
| [plugin-kit.md](plugin-kit.md) | 原生 Rust 插件的高层写法：类型化事件、任务和流程、命令、菜单、物品、存储 |
| [plugin-api.md](plugin-api.md) | 原生插件和 WASM 组件插件的接口说明 |
| [plugin-api-1.3.md](plugin-api-1.3.md) | C ABI 1.3 的接口约定、WIT 1.3.0 与 SDK 示例 |

## 总约定

| 文件 | 内容 |
|---|---|
| [design.md](design.md) | 当前服务端结构、主控与岛的推进顺序、Director 交接、连接、存盘、决定表和验证 |
| `folia.md` | Folia 调研和 Bamboo 的多线程设计。线程规则 R1–R12 的出处 |
| `coverage.md` | M2 完整性审查：69 个 serverbound 包的分类、合并后的进服和离开序列、tick 顺序、超时规则、验收用例。规格之间冲突时以它为准 |
| `configuration.md` | 两份配置文件（`server.properties` 官方项、`bamboo.toml` 自己的项）、命令行参数、非法值处理、APP 和命令行怎么共用 |

## 协议和行为规格

| 文件 | 内容 |
|---|---|
| `chunks-movement.md` | 移动包、`T(vd)`、`PlayerChunkSender`、传送确认 |
| `entities.md` | Tab 列表、实体可见性、`sendChanges`、元数据、挥手、装备 |
| `blocks-inventory.md` | 破坏、放置、ack、创造模式物品栏、中键、数据生成、方块实体列表 |
| `chat-join.md` | 文本组件、聊天、命令入口、进服和离开序列 |
| `placement.md` | 方块行为：放置状态、形状更新、开关类方块 |

## 设计

| 文件 | 内容 |
|---|---|
| `m3-storage.md` | M3 存档设计：Anvil 和 Linear 格式、区块 NBT、后台存档线程、崩溃安全、玩家数据和 `level.dat`、转换工具、分步实现计划 |
| `world-model-discussion.md` | **探讨稿，未定稿**：原版 26.3 世界模型的关键细节、九项决策、多 region 的切分合并和同步设计、调研出处、region 内部并行的选项 |
| `world-model-design.md` | **已确认，实施中**：世界模型的整套架构。三个平面加主控、区块束、区块加载流水线、region 的形成和调度、实体和生物 AI 的并行、红石热点优化、过载降级、实施顺序 |
| [director-thread-design.md](director-thread-design.md) | Director 独立线程的设计和实施依据。实际借出窗口和启用条件见 [design.md](design.md) |
| `unified-scheduling-design.md` | **已实测，结论是保留现状**：生物和世界生成共用线程的统一调度。「闲着的线程」和「闲着的核」的区别、用户态统一池 / 闲时帮忙 / 操作系统优先级几种方案的上限对比、同轮交替实测、为什么只把 Windows 上每刻要等的线程再提一档 |
| `multi-region-tick-design.md` | **已确认，实施中**：多区域 tick 的细化设计。外层的岛（各走各的时钟）加内层按方块活动划分的单元（齐步走、并行执行）、越界处理、差异清单、实施顺序 |
| `worldgen.md` | 世界生成的噪声阶段：26.3 的阶段划分、两条求值路径、含水层、区块级对拍、单区块耗时、还没做的 |
| `chunk-tickets.md` | 区块平面的第一块：原版 26.3 ticket 机制的事实、`TicketTable` 的接口和不变量、与官方的差异、oracle 的用法和结果、玩家移动基准 |
| `worldgen-structures-plan.md` | 世界生成的结构部分实施方案：数据导出、`StructurePlacement`、`structure_starts` / `structure_references`、结构件存档、Beardifier、features 阶段结构件放置、移植顺序与对拍方法 |
| `datapack-design.md` | 数据包和函数：官方 26.3 的发现 / 启用 / 重载 / 函数执行规则、两层数据和不可变快照、后台加载和刻首换代、函数编译成指令序列、显式队列执行器、多岛下的位置、表的覆盖、分阶段计划、要用户拍板的十三个点 |

## 测量

| 文件 | 内容 |
|---|---|
| `benchmarks.md` | 和 Paper、Folia 的同机实测：测试环境和开箱线程数、怎么量的、每个场景的结果、线程对齐的补充对比、可比性限制、复现方法；数据在 `bench/` |
| `profiling.md` | tick 剖析器各项的含义、假玩家压测工具与 `run-baseline.sh` 的用法、第一份基线数据 |
| `performance-optimizations.md` | 做过的性能优化：光照段状态重算、Director 记账、读方块热路径、计划刻冻结、实体并行、tick 节拍。每项写原来慢在哪、换成了什么、为什么快、怎么复现，以及测量方法和还没做的 |
| `redstone-cache-experiment.md` | 红石机器缓存命中率实验：录制方法、近似及其影响方向、八台机器的三种键的命中率 / 可省耗时 / 记录数增长与内存、乐观口径的时间修正、对照设计稿 9.4 的预测、结论 |


## 兼容性与维护记录

- [运行参数与游戏行为](running.md#缺省是性能优先) · [存档兼容范围](saves.md#存档已知限制) · [协议覆盖](coverage.md)
- [原版行为核对记录](known-limitations.md) · [生物行为对照](mob-behavior-coverage.md) · [实体逐刻记录](entities.md)
- [红石缓存与光照](redstone-cache-design.md) · [服务端验证工具](upgrading.md)
