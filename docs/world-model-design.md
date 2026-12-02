# 世界模型技术架构：设计稿

> **状态：已确认，按第 16 节的顺序实施。** 基于 `world-model-discussion.md`（下称“讨论稿”）里已定的三条：
> 每个维度多个 region、性能优先、region 各走各的时钟。其余部分这里给出一套完整选择，
> 并为以后的生物 AI 并行、红石热点优化留好位置。
>
> 目标：把机器用满，玩家感觉流畅。允许玩家察觉不到的原版差异，差异都列在第 13 节。

标注约定同讨论稿：`[事实]` 有来源，`[推导]` 推导写在原地，`[判断]` 可以被推翻，`UNVERIFIED` 没确认。
没标的设计选择都是 `[判断]`。文中的耗时和倍数除非写明来源，都是估算，第 16 节的第 0 步就是把它们换成测量值。

---

## 0. 摘要

1. **三个平面加一个主控。** 网络平面（连接任务）、模拟平面（region）、区块平面（Director 加后台计算池和 IO 线程）。主控只记账和路由，不在每刻的热路径上。
2. **所有游戏逻辑写成“对一个上下文接口的函数”。** 方块逻辑对 `Level`（已经如此），实体逻辑对 `EntityCtx`（新增）。同一份逻辑配不同的上下文：精确（立即生效）、并行（写操作变成命令）、录制（记下读写）、oracle（假世界）。并行和红石缓存都靠这一条，不需要把逻辑写两遍。
3. **区块束是唯一的搬运单位。** 一个区块的方块、光照、方块实体、计划刻、实体索引放在一个盒子里。加载、卸载、存盘、region 合并拆分都是搬盒子。
4. **region 不同步加载区块，隔离带比 Folia 小一半。** 视距 10 时两名玩家相距约 530–640 格就能分属两个 region。
5. **实体阶段分两步：并行算，按顺序落地。** 每个实体的感知、决策、寻路、移动并行执行，只读这一阶段开始时的世界，只写自己；对世界和别的实体的影响变成命令，之后按实体顺序串行应用。结果和线程数无关。
6. **红石热点优化可行，形式是“触发级的记录重放”。** 以一次触发（计划刻、流体计划刻、方块事件或方块实体 tick，见 9.1）为单位，把“读到的状态 → 产生的全部效果”缓存起来，状态相同就直接套用效果。不改变执行顺序，结果和解释执行相同。命中率实验、缓存引擎、活塞门重放和「只在划算的触发点生效」的门槛都已做完；`bamboo.toml` 的 `redstone_cache` 默认关，九台机器里只有红石线阵列在正式配置下真的命中（`docs/redstone-cache-design.md` §12–14、`docs/performance-optimizations.md` 7i）。

（2026-11-14 按实现更新：`docs/redstone-cache-design.md` §12 / §13 / §14、`docs/performance-optimizations.md` 7h / 7i、`crates/mc-bamboo-server/src/config_files.rs` 的 `redstone_cache`；合并提交 `afaf4bb`、`672cb97`、`fa91b84`）
7. **过载先降玩家看不见的东西**，按固定顺序，有下限。
8. **保留精确模式**：每个维度一个 region、串行、齐步走，所有 oracle 在这个模式下跑。精确和性能是同一套代码的两种配置。

---

## 1. 现状、目标、指标

### 1.1 现状 `[事实]`

- 一条世界线程：`World { global, region, inbox, host, pacer, .. }`，`World::tick` 串行跑完所有阶段（`mc-bamboo-game/src/world.rs`）。票表、Director 和剖析器也在这条线程上；主控和 region 调度还没建（`docs/profiling.md` 第 2 节、`crates/mc-bamboo-game/src/director_host.rs`）。
- 方块逻辑在 `mc-bamboo-blocks`，全部通过 `Level` trait 读写世界（`level.rs`）；计划刻、方块事件、方块实体各有一个入口函数，返回这一步产生的效果（`run_due_ticks`、`run_block_event_phase`、`run_block_entity_tick`）。`Level` 已拆成 `LevelSideState` / `LevelTables` 和 `LevelEntities` / `EntityTables` 两组「窄接口 + 整表接口」，另有一个默认空实现的 `observe` 钩子报出不经 `Level` 的事件（第 3 节）。
- 区块表是 `ChunkStore { template, edited, light, loaded, pristine }`（`mc-bamboo-world/src/store.rs`）。`template` 仍是超平坦生成器的输出；无限模式（只给测试和 oracle 用）下没改过的区块直接读它，正式入口 `loaded()` 下只有交付过的区块存在，每个已加载区块插进一份自己的 `ChunkColumn`，包体也各编一遍。`take_column` / `insert_column` 把方块、高度图、方块实体类型表、告示牌文字、`update tag` 和两层光照整柱搬走。**不给「没改过的超平坦区块」做共用模板（写时复制）**：真实地形下每个区块本来就各不相同，共用只在超平坦有用；`docs/profiling.md` 9.4 量到 `fly-20` 的 RSS 从约 135 MB 到约 622 MB（约 2.18 万个已加载区块），`docs/performance-optimizations.md` 第 9 节量到 `encode_body` 是 0.23 ms / p99 0.61 ms。
- 票表和 Director 决定谁加载、谁 tick；收回的 `Box<RegionColumn>` 整盒停放在内存里，没改过的直接丢掉重新生成（`crates/mc-bamboo-game/src/region/parking.rs`）。
- 带位置的上层状态在 region 里仍是整张表：`Region.containers`、`Region.block_ticks`、`Region.block_entities`、`Region.redstone`，另有按位置索引的四张表；它们各有按区块的取放接口，`RegionColumn` 把整批盒子（含 `ChunkEntities`）装在一起（`region/column.rs`）。存储内部仍是整张表，见 4.2。
- 实体不只有下落方块、点燃的 TNT 和掉落物：生物、箭（含三叉戟）、经验球、拴绳结、喷溅药水、鸡蛋、羊驼口水、闪电都已接入。实体存成 `EntityStore`（公开 / 私有分开、uid 索引、16³ 段的空间索引），逻辑走 `EntityCtx`，有精确和并行两个驱动，由 `bamboo.toml` 的 `entity_threads` 切换（0 = 精确，缺省；≥ 1 = 并行实验）；每个实体自带随机源（`mc-bamboo-blocks/src/entity/`）。
- 区块包体在世界线程编码，按（位置，版本号）缓存；区块帧做成 `Arc<SharedFrames>`，压缩结果用 `OnceLock` 惰性缓存，第一条需要它的连接任务压一次，其余复用（`crates/mc-bamboo-game/src/outgoing.rs`）。
- 出站是每名玩家一串片段：`PlayerSink::send(frames: Outgoing) -> bool`，`Outgoing` 区分普通帧和共享帧（`crates/mc-bamboo-game/src/inbound.rs`）。
- 落后 2 秒以内连续追赶（`MAX_CATCH_UP`）。`TCP_NODELAY` 已开。节拍只用 `thread::sleep`（原来默认的 `hybrid` 先睡再自旋和世界线程 QoS 开关，2026-11-12 按用户决定删掉了）。实体线程数、区块计算线程数、红石缓存开关、交付 / 收回上限都在服务器目录的 `bamboo.toml` 里配，官方的键在 `server.properties`（`docs/configuration.md`），剖析器仍是环境变量 `BAMBOO_PROFILE`。没有自定义全局分配器。

（2026-11-14 按实现更新：`docs/configuration.md`、`crates/mc-bamboo-server/src/config_files.rs` 的 `BAMBOO_KEYS`；合并提交 `54f5fd2`、`082a7c9`、`fa91b84`）

- 存档已经接进游戏，用**官方的 Anvil 格式**，不兼容 26.3 之前的老存档布局（读到当空世界）。`mc-bamboo-storage` 的区块 NBT、Anvil 区域文件、方块实体 / 计划刻 / 三种实体 / 整块组装的编解码已完成并与官方对拍；一条 IO 线程、Director 的读盘阶段、卸载写盘、官方节奏的匀速保存（每 6000 刻全量 + 每刻最多 20 个 + 单区块 200 刻冷却）、`level.dat` / 玩家数据 / `data/` / `chunk_tickets.dat`、三个保存命令和官方 `stopServer` 关服顺序都已接进生命周期（`docs/m3-storage.md` 第 12、14 节）。**计算池也已接上**（5.3.1）：`chunk_worker_threads ≥ 1` 时解析、生成阶段和存盘序列化在常驻后台线程上跑，`Read` 仍在 IO 线程；**terrain 纯函数已接进 Director 的 `Staged` 流水线**（`mc-bamboo-game::worldgen` 的 `OverworldGenerator`：`terrain` 一步算 quart 群系 + doFill/surface/carvers 方块并重算高度图，`biomes` 阶段透传，`gen-world` 对拍 0 不一致，见 `docs/worldgen.md`）。剩下的 M4：features / 生成时光照 / spawn 阶段透传、多阶段邻居视图（`Arc<ProtoChunk>`）和 `deltas` 合并、多条 IO 线程、预编码帧没做。

（2026-11-14 按实现更新：`docs/m3-storage.md` 第 12 / 14 节、`docs/world-model-design.md` 5.3.1、`docs/profiling.md` 第 11 节、`crates/mc-bamboo-game/src/director_host.rs` 的 `save_loaded_dirty` / `snapshot_loaded`、合并提交 `1828b8c`、`1a0dee9`、`082a7c9`、`ae76868`）

### 1.2 玩家感觉到的是什么

| 玩家感觉 | 对应的量 | 目标 |
|---|---|---|
| 操作跟手 | 所在 region 的 tick 耗时和起点抖动 | p99 < 45 ms，抖动 < 2 ms |
| 跑图不卡 | 区块从“需要”到“发出”的延迟 | 读盘 p95 < 100 ms |
| 不顿挫 | 存盘、合并拆分、大批区块到达时不突刺 | 单次 < 5 ms |
| 别人卡不拖我 | region 之间隔离 | 别的 region 超时不影响本 region |
| 怪多不卡 | 单个 region 能用上多个核 | 实体阶段随线程数加速 |

### 1.3 不做什么

- 不做多进程、不做中央复制层（讨论稿 4.2、8.9）。
- 不做回滚式的乐观并行（发给玩家的包撤不回）。
- 不引入通用 ECS 框架（理由见 8.2）。

---

## 2. 总体结构

```text
连接任务（tokio）
   │ 每名玩家一条入站队列            ▲ 每名玩家一个出站缓冲
   ▼                                │
┌──────────── 模拟平面 ─────────────┴──┐
│ Region × N：tick 线程池，按截止时间调度    │
│ 每个 region 内部再把并行阶段拆成子任务     │
└───────┬───────────────────▲──────────┘
  票的增减、离境、            │ 区块交付、到达、
  卸载交还、全局效果          │ 合并拆分、全局快照
        ▼                   │
┌──────────────── 主控 ─────────────────┐
│ Global（20 TPS）+ 每个维度一个 Director   │
│ ticket 表、区块状态、分区器、停放的 region │
└───────┬───────────────────▲──────────┘
        │ 任务（带优先级）    │ 完成
        ▼                   │
 后台计算池（解析、生成、光照、编码、压缩、序列化）+ IO 线程
```

| 部件 | 独占的数据 | 跑在哪 |
|---|---|---|
| 连接任务 | socket、加解密、解码 | tokio，现状不变 |
| Region | 自己的区块束、实体、玩家、随机源、机器缓存 | tick 线程池 |
| Global | 计分板、游戏规则、时间天气、玩家名单、管理名单 | 主控 |
| Director（每维度一个） | ticket 表、每个区块的状态、生成中的 `ProtoChunk`、分区器、停放的 region | 主控 |
| 后台计算池 | 无，只跑纯函数 | 独立线程 |
| IO 线程 | 文件句柄 | 独立线程 |

- **主控是几个 actor**：各有状态和信箱，只靠消息来往。先放在一条线程上，以后要拆不用改设计。它只在有事时醒：票变了、流水线阶段完成了、region 跑完一刻了。
- **region 之间不直接通信。** 发给 region 的消息只有两个来源：主控，和这个 region 里玩家自己的入站队列。所以不需要并发的“位置 → region”路由表，这张表只有主控读写。
- **主控不会成为瓶颈** `[推导]`：200 名玩家都在移动，每人每秒最多跨 2 次区块边界，每次约 40 条票变化，合计约 1.6 万次记账每秒；加上每个 region 每秒 20 次交还和几千次阶段完成。约束是主控里不做超过约 100 微秒的事。**这一条现在只在票的差集上成立**：`set_player` 这一部分实测 ≈ 5 µs/次，正是设计时假设的「几微秒的表操作」；但随后的等级传播每次平均让约 1053 个区块变等级，微观基准里一次移动在优化之前是 301 µs（200 名玩家）/ 289 µs（1 名玩家），`aedaa96`..`b6596f2` 之后是 141 µs / 126 µs，仍没到 80 µs 的目标，单次都超过 100 µs。差集只做到了票，没做到等级；外圈「只到某个生成阶段」的等级继续落表，原因是生成依赖图要用它，所以约一千个区块变等级是固有的。再降要改两阶段传播算法的表示，还没有做、也没有验证。现在只有一个 region、Director 用内联执行器跑在世界线程上，主控和 tick 线程池都还没建，所以这些耗时先算在世界线程的 `inbox` 阶段上（`docs/chunk-tickets.md` 第 5 节、`docs/performance-optimizations.md` 第 7f、9 节、`docs/profiling.md` 第 2 节）。

（2026-11-12 按实现更新：`docs/chunk-tickets.md` 第 5 节、`docs/performance-optimizations.md` 第 7f / 9 节、合并提交 `fabb9ba` / `2452510`）

---

## 3. 统一的逻辑接口

这是整套架构里最重要的一条约定，后面的并行、缓存、验证都建在它上面。

> 游戏逻辑不直接拿世界的 `&mut`。它只通过一个上下文接口读世界、写自己、提交对外的影响。

| 逻辑 | 上下文接口 | 现状 |
|---|---|---|
| 方块：放置、形状更新、计划刻、方块事件、方块实体 | `Level` | 已有，`mc-bamboo-blocks` 全部如此 |
| 实体：物理、AI、寻路、交互 | `EntityCtx` | 新增（第 8 节） |

同一份逻辑代码，配四种上下文实现：

| 实现 | 读 | 写 | 用途 |
|---|---|---|---|
| 精确 | 当前世界 | 立即生效 | 精确模式；和原版逐位一致 |
| 并行 | 阶段开始时的世界 | 只写自己；对外的影响进命令缓冲 | 性能模式的实体阶段 |
| 录制 | 透传，同时记下读了什么 | 透传，同时记下写了什么 | 红石机器缓存（第 9 节）、调试 |
| 假世界 | oracle 给的场景 | 记录下来和官方比 | `mc-bamboo-vanilla` 的各种 oracle |

方块逻辑这边已经完成的一件准备：方块状态装不下的世界数据（方块实体、方块事件、红石记忆）原先在 `Level` 上以整张表的引用交出去，现在收窄成 `LevelSideState` 里“一次调用一个具体读或写、位置当参数”的方法。`Level` 是 `LevelSideState` 的子 trait，方块逻辑拿到的 `&mut dyn Level` 只能走这些窄方法；用整张表存数据的实现者另实现 `LevelTables`，由 blanket impl 自动得到 `LevelSideState`。按区块存放、或者要录制读写的实现者可以直接实现 `LevelSideState`，不必交出整张表。

实体这一侧照同样的办法拆过一轮：`LevelEntities` 是带位置 / 范围 / uid 的窄方法，`EntityTables` 是整张 `EntityStore` 的接口，`Level: LevelSideState + LevelEntities`，方块逻辑拿不到整表接口。但并行驱动收尾时给 `LevelEntities` 又加了三个**必须实现**的方法（`entities_table`、`entities_table_mut`、`publish_entity_rows`），直接交出整张实体表：任何实现者都得持有一张 `EntityStore`，录制包装对这三个入口只能粗记成「碰了实体」（`docs/redstone-cache-experiment.md`「方法」一节）。把它们挪到单独的 trait 里，照 `LevelSideState` / `LevelTables` 的办法收窄，还没做。

录制也不只是「包住 `Level` 转发一遍」：世界时间、音效和世界事件、计划刻队列的读写都不经过 `Level`，包装看不见。为此 `Level` 上加了一个默认空实现的 `observe(&self, Observation<'_>)`，由方块逻辑那一侧的 `World` 在触发边界、读时间、发效果、查刻、排刻处各调一次；`Observation` 覆盖四种触发边界、时间读、效果、计划刻查询和新排的刻。默认实现为空时只有一次虚调用，实测开销 −0.5% / +1.2%，在噪声范围内（`docs/redstone-cache-experiment.md`「钩子开销」）。计划刻 `BlockTicks` 仍是单独传给驱动力循环的队列，不经过 `Level`；`observe` 让录制能精确记下它的读写。

实体逻辑从第一行起就按这个约定写。**这是对将来生物系统的硬约束：AI 和物理代码里不能出现直接改世界、直接改别的实体的调用。**

（2026-11-12 按实现更新：`crates/mc-bamboo-blocks/src/level.rs`、`crates/mc-bamboo-blocks/src/world.rs`、`docs/redstone-cache-experiment.md`「方法 / 钩子开销」；合并提交 `0442bc4`、`f918171`、`bec0707`）

---

## 4. 数据模型

### 4.1 层次

```text
Server
├─ Global            全局状态（第 6.6 节）
└─ Dimension × 3
   ├─ Director        票、区块状态机、分区器
   └─ Region × N
      ├─ chunks       ChunkPos → Box<ChunkColumn>
      ├─ entities     EntityStore
      ├─ players      玩家的会话状态、入站队列、出站缓冲
      ├─ random       这个 region 的随机源
      └─ caches       机器缓存、导航缓存等，随时可以丢
```

### 4.2 区块束 `ChunkColumn`

```text
ChunkColumn
├─ sections       方块和生物群系的调色板容器
├─ light          每段的天空光和方块光（从 LevelLight 搬进来）
├─ heightmaps
├─ block_entities 这个区块里的方块实体，带内容
├─ block_ticks / fluid_ticks  这个区块里的计划刻
├─ entity_index   每段有哪些实体（实体本体在 EntityStore）
├─ poi
└─ revision、dirty、inhabited_time（2026-11-17 去掉 time_offset，见 6.3）
```

- **所有带位置的状态都进区块束**，region 级只留可以重建的索引（哪些区块有到期的计划刻、哪些方块实体要 tick）。这是 R8 的加强版。
- tick 中途才有的队列（方块事件、待广播的方块变化、实体命令）在 tick 边界一定是空的，合并拆分只在边界发生，不用搬。
- 快照就是复制：存盘时在 tick 边界 `clone` 这个区块。一个区块约 50–100 KB，复制约 10 微秒 `[推导：按内存拷贝速度]`。先不做写时复制。
- 读方块的热路径加“上次访问的区块”缓存。并行阶段里区块表是只读共享的；区块内部的惰性缓存（碰撞形状、导航类型）用原子类型或 `OnceLock`，可以在并行阶段里填。

已经做到的（第 1 步在这一层）：`mc-bamboo-world` 的 `ChunkStore` 用 `take_column` / `insert_column`
把方块、高度图、方块实体类型表、告示牌文字（含 `editor`）、`update tag` 和两层光照整柱搬走；
`mc-bamboo-blocks` 的 `BlockTicks` / `BlockEntities` / `RedstoneMemory` 各有按区块的取放接口，
计划刻按相对延迟、红石火把开关记录按相对年龄装盒；`mc-bamboo-game` 的 `RegionColumn` 把这些盒子
和 `containers`、`block_items`、`command_blocks`、讲台上的书按区块切成一份装在一起，
由 `Region::ready_to_move_columns` / `take_columns` / `insert_column` 整批取放，
`RegionColumn: Send`。`Level` trait 对外不变，方块逻辑和 oracle 不受影响。

**存储内部仍然是整张表，且第 1 步确认不再按区块分存**：region 里 `containers` 等四张表
还是 `BTreeMap<BlockPos, _>`，`BlockTicks` / `BlockEvents` / `BlockEntities` /
`RedstoneMemory` 也还是全 region 一张表，只是都加了按区块的取放接口；按位置查容器、
遍历容器重查开合人数这些路径一处没改，遍历和发包顺序也不变。按区块取时只扫
`BlockPos` 的 x 带（16 格宽），和计划刻的批量取出一样要求调用方把一批攒齐。

多区域 tick 第 1 步实测（见 `docs/multi-region-tick-design.md` 4.8 和
`docs/performance-optimizations.md` 第 13 节）否决了「按区块分存」：计划刻排入加执行
慢 19%–99%，四张游戏层表的全表遍历慢约 100 倍。改为**按单元存**——现在整 region 一个
单元，就是这些全局表；单元拆合走 `BlockTicks` / `BlockEvents` / `BlockEntities` /
`RedstoneMemory` 的 `split_off` / `absorb` 和 `Region::split_off_unit` / `absorb_unit`，
另有忙区块活动索引（`drain_touched_chunks` / `awake_chunks` / `busy_chunks`）。
方块实体的关注关系可以跨区块，划单元时按 `watchers_cross_chunks` 合并。

按区块取放已经覆盖到实体：`EntityStore::take_chunk` / `insert_chunk` 和 `ChunkEntities` 装的是这个区块的行和读盘时不认识的实体类型，`RegionColumn` 里也带上了 `ChunkEntities`，收回和交付都走它（`f918171`、`c396f2e`、`865bd3f`）。**还没做**的是把 `entity_tracking` 里的玩家配对也按区块切开：那张表仍是全 region 一张 `BTreeMap`，多 region 并行之前要跟着玩家一起搬。存储内部仍是整张表（见上一段），所以「实体表已有按区块的取放」说的是取放接口，不是分区存放。

`mc-bamboo-world` 里邻居段计数的限制已解决（`2635fe8`，现已合入 main）：柱里的 `sectionStates` 记着相邻段有没有方块，邻居柱里为它记下的计数留在原 store。现在 `take_column` / `insert_column` 会按目标世界此刻的方块重算这一柱和 8 个邻居柱的 26 个段状态（官方 `ThreadedLevelLightEngine.initializeLight` 的登记和 `updateChunkStatus` 的注销），所以单独把一柱放到一圈不同的邻居中间也正确；盒子自带的来源世界计数不跨世界沿用。已加载模式下还按 5.6 的规则给状态非 0 却没有数据层的段补建一层，状态变回 0 的段不丢数据层。

**方块实体里带绝对时刻的字段**：官方根本不存 `HopperEntity.tickedGameTime` 和 `PistonMoving.lastTicked`，读回来是构造器初值（漏斗的 `TransferCooldown` 是官方存盘的字段，照它读写）；Bamboo 的存档编解码照官方不写它们，单元测试也钉住读回来是初值。为了让**方块实体休眠**和**红石缓存**不必每刻读世界时间，这两个字段现在都改成相对量：漏斗存 `ticked_game_time_age`（`now - 上一次真跑的 gameTime`，`None` 表示官方读盘后的初值 0），读路径按当前刻还原；移动活塞的 `lastTicked` 由 `BlockTicks::ticked_entities` 按相对量记（`adc5814`、`591d0f1`）。录制层记相对值，缓存守卫用 `K_ENTITY_TIME` 等子标签重算。装盒时相对量随盒子走；region 合并时内存里的绝对时刻按 6.3 整体平移（2026-11-17 改：原文是「按 6.3 的 `time_offset` 换算」，随 6.3 改）。容器条目的 `recheck_at` 已按相对剩余刻数装盒，计划刻和红石火把记录同理。

菜单、`lecterns.views` / `pending`、链路、玩家表和其它与位置无关的字段按 4.4 留在 region，前者跟着玩家走，后者以后搬去 `Global`。跨区块双箱要两半一起搬（也就是「整片相邻区块一起搬」），玩家开着的菜单要求「玩家和他附近的区块一起搬」；`dead` 容器条目和告示牌编辑者原样装盒。

（2026-11-14 按实现更新：`crates/mc-bamboo-blocks/src/hopper.rs` 的 `ticked_game_time_age`、`crates/mc-bamboo-blocks/src/ticks.rs` 的 `ticked_entities`、`crates/mc-bamboo-blocks/src/archive/tests.rs` 的 `hopper_ticked_game_time_stays_relative_across_ticks_and_archive`、`crates/mc-bamboo-blocks/src/recording.rs` 的 `K_ENTITY_TIME`、提交 `591d0f1` / `adc5814`；原文其余依据仍见 `f918171`、`2635fe8`、`865bd3f`）

### 4.3 实体存储 `EntityStore`

```text
EntityStore（每个 region 一个）
├─ public: Vec<EntityPublic>   别人能读的部分：位置、速度、包围盒、朝向、类型、
│                              存活、生命值、常用标志、队伍、主人、载具、装备摘要
├─ state:  Vec<EntityState>    只有自己读写的部分：种类数据、AI、导航、物品栏、随机源
├─ grid                        空间索引：每个 16³ 的段里有哪些实体
└─ uid → 行号
```

- **公开和私有分开存**，为的是并行阶段不出数据竞争：每个实体的任务拿自己那一行 `state` 的 `&mut`，再拿整个 `public` 的 `&`。别的实体的数据只能从 `public` 读，读到的是实体阶段开始时的值。这个划分由借用检查器保证，不需要 `unsafe`。
- 一个字段要不要进 `public`，标准是“别的实体的逻辑会不会读它”。
- 实体之间的引用一律用 `uid`，每次重新查，查不到是正常情况（R4）。
- 实体种类用“固定的分层数据 + 种类枚举”：`Base`（所有实体）、`Living`、`Mob`，再加每种自己的数据。这和原版的继承层次对应，移植时一个类对一段数据。
- 玩家也在这张表里（种类是玩家），这样生物能感知到玩家；玩家的连接、物品栏、菜单另存在 `players` 里，用 `uid` 关联。

### 4.4 Region

region 是一个可以整个 move 的值，必须是 `Send`（R2）。它里面只有四类东西：区块束表、实体存储、玩家表、可以丢弃的缓存。现在 `Region` 里的服务器配置、管理名单、对端 IP 这些和位置无关的字段搬去 Global。

---

## 5. 区块平面（加载架构）

### 5.1 Ticket：照原版（讨论稿 D2 选 A）

- 语义照 26.3：加载票和模拟票两套，`TicketType` 的超时和标志照表，带“存盘”标志的写进 `chunk_tickets`。强制加载、传送门票、珍珠票保持一致。
- 玩家票单独优化：跨区块时只算两个方形视野的差集。其他票数量少，走通用的等级传播。
- region 不直接改票，票的变化是发给 Director 的消息。区块的生死只有 Director 一个入口（R7）。

### 5.2 Director

每个有票的区块一条记录：想要的等级、现在到了哪个阶段、在途任务、归谁（流水线 / 某个 region / 正在存盘）。Director 收到事件就推进状态，把活派出去，自己不干重活。

`ProtoChunk` 和生成依赖图归 Director（D3 选 A）。**region 只会收到完工的区块束**，所以两个 region 的生成依赖范围可以重叠。

### 5.3 流水线

```text
读盘（IO 线程）→ 解压和解析（计算池）
   → [缺什么补什么：structure_starts … terrain … features … light]（计算池）
   → 组装区块束（方块 + 方块实体 + 计划刻 + 实体 + POI）
   → 预编码并压缩区块包（计算池）
   → 交付给 region
```

- 阶段和依赖半径照 `ChunkPyramid`（讨论稿 2.4）。磁盘上 `Status = full` 的区块直接跳到组装。
- **并行规则**：任务声明自己要写的范围（`features` 半径 1，其余 0），写范围不相交的同时跑。原版是一条串行的生成队列。
- **实体和 POI 跟区块一起交付**（D8）：磁盘格式照原版分开存，读的时候并行读，凑齐了才交付。原版是区块先到、实体后到。
- 阶段函数是纯函数：`(阶段, 中心 ProtoChunk, 邻居只读视图) → 中心的新内容`。M4 接世界生成时只需要填这些函数。

#### 5.3.1 计算池 `[事实]`

已经落地的部分（`mc-bamboo-game` 的 `compute_pool`、`chunk_jobs`、`chunk_generator`，
接在 `director_host` 里）：

- **线程模型**：`bamboo.toml` 的 `chunk_worker_threads`，0..=64，默认 0。0 是内联
  执行器，任务当场跑完，行为和以前逐字节相同；≥ 1 起这么多条常驻线程。只用标准库：
  `Mutex<BinaryHeap>` + `Condvar` 做提交队列，`mpsc` 做回执信箱。池子本身是通用的
  （任务 + 回执，不认识区块），实体并行驱动另有一份启动时建好的常驻线程池，
  按刻派活；两者互不混用。
- **哪些任务进池**：`Decode`（解开容器、解析两份 NBT）、每个 `Generate` 阶段、
  `Save` 的序列化。`Read` 仍是 IO 线程（停放表命中当场返回）；`Assemble` 缺省内联做
  （只是把盒子交回）；D6 匀速保存里仍加载的区块的快照要借用活的 region 表，仍在世界线程上。
  **现状（2026-11-28，分支 `cb-d-assemble`）**：`Assemble` 的计算体已抽成纯函数
  `chunk_assemble::assemble`，新增缺省关闭的 `WorldConfig::assemble_in_pool`
  （`mc-bamboo-server` 固定 `false`）；开关开着且有计算池时，宿主一次取出这个位置在
  7 张表里的输入、派进池、下一刻收回执，世界线程不再做组装与生成期刷怪。开关关着时
  行为、盘上字节与之前逐字节相同；逐字节对照、取消 / `Forgot` / 读盘续跑测试与性能数字
  见 `docs/performance-optimizations.md` §35，刻节奏下纯 `paced` 吞吐会下降，故仍缺省关。
  **现状（2026-11-28，分支 `cb-d-thread`）**：D2 新增缺省关闭的
  `WorldConfig::director_thread`（`mc-bamboo-server` 固定 `false`）。开着且有计算池时
  `World::build` 起一条 Director 线程；世界线程在自己用不到宿主的窗口（刻间 `wait_until`
  前后、分离 / 混合驱动的等岛窗口）把 `Box<DirectorHost>` 与启动时建好的占位宿主交换指针
  借出去，收回时换回。Director 线程收 IO / 计算池回执、续派流水线，面向岛 / 分区器的
  `Deliver` / `Reclaim` / `LevelChanged` 记进宿主的外发簿，世界线程的 `poll_io` /
  `tickets` / `tick` / `accept_replies` / `shutdown` / `lose_chunks` 入口按序重放。
  开关关着时不起线程、不建外发簿、池 / IO 不装唤醒句柄，行为与盘上字节不变；开着时强制
  `assemble_in_pool`。逐字节、性能与已知限制见 `docs/performance-optimizations.md` §36。
  **现状（2026-11-28，集成分支 `cb-d-integrate`）**：上面两个开关合成一个
  `WorldConfig::director_mode = tick | thread`（服务端缺省 `thread`，2026-11-29 起；`bamboo.toml` 里可设，`tick` 留作排查）。`thread` =
  Director 线程 + 完工组装进池，没有计算池时当作 `tick`；`assemble_in_pool` 不再单独暴露。
  `tick` 下世界线程的每刻收 / 派顺序没有变。改法 A 的子刻续派原型已删除。合成负载和真实负载
  （`genload`）下 `thread` 对 `tick` 的数字见 §38，改缺省前的重测见 §39。
- **光照**：生成时的光照现在不存在（超平坦模板自带算好的光照）；运行时光照留在
  region 里（5.6）。M4 的 `initialize_light` / `light` 两个阶段作为普通 `Generate`
  阶段进池，只写中心、读半径 1 的邻居视图。
- **数据交接**：任务全是拥有的数据（`Task<C>` 本来就是），世界线程把它包成
  `ChunkJob` 交出去，回执带回盒子；存盘的序列化只借盒子读，成败都把原盒子带回来，
  编码失败的盒子由世界线程停放。存盘的记账（D6 队列、在途写、判脏）只在世界线程上改。
- **排序和确定性**：计算任务和读盘一样按离玩家的距离交给池子（近的先跑，
  同距离按 `TaskId`）。每刻开头先收 IO 回执、再收池子回执，
  池子回执按 `TaskId` 排好，一起喂给 Director 一次。所以同一批结果的处理顺序和线程
  调度无关；但哪个结果落在哪一刻取决于调度，**交付时刻可以不同，区块内容不会不同**。
  测试 `inline_and_pool_produce_identical_worlds` 用内联和 4 线程跑同一个场景
  （生成、改方块、卸载存盘、重新加载、关服），盘上字节逐个相同。
- **取消和过期**：Director 的 `Cancel` 对还没交出去的任务直接回「已取消」；已经在
  池子队列里的标记取消，出队时不跑；已经在跑的照常跑完。每个任务恰好回一次执，
  取消的生成任务把半成品带回来，Director 照旧按 `generation` 丢弃过期结果、
  非原样的盒子回停放表。
- **限流**：池子里同时最多放「线程数 × 4」个任务，其余留在宿主的待办表里；每次
  `pump` 收尾按离玩家的距离挑最近的补进池子（玩家跨了区块才整表重排，平时只从堆顶取）。
  撤票时 Director 发 `Cancel`，待办里的任务当场删掉、回「已取消」，不会在池子里排一长串
  过期的远处任务。存盘不进待办、不受上限（写盘和卸载背压都在等它）。Director 的
  `max_in_flight` 不设：它也管 IO 线程的读盘，设了会把读盘一起卡住，而且 Director 的
  待办不按距离排。宿主侧的 F6 背压（写盘队列、停放表上限）对池子回来的存盘结果照样生效。
- **崩溃和关服**：任务 panic 被 `catch_unwind` 接住，生成失败按 `BadChunk` 走，
  存盘失败按 `SaveFailed` 走（盒子停放），线程不退出。线程意外退出和 IO 线程挂掉
  一样当致命错误走关服。关服在 `Shutdown` 事件之后阻塞收池子回执、继续喂给 Director，
  直到池子空了才做最后的写盘和 `flush`；池子 drop 时通知线程退出并 join。
- **已做（第二轮，M4 的邻居视图 + features）**：`features` 阶段接进流水线，见
  `docs/worldgen.md`「第二轮」。`Task::Generate.neighbors` 按 `ChunkStep` 依赖半径带
  `(位置, 阶段)`，世界线程把每个区块的 CARVERS 半成品存成不可变 `Arc<GeneratedChunk>`
  快照（`director_host.rs` 的 `partials`），发任务时挂 `Arc` 克隆到计算任务、只读不复制；
  快照只在世界线程增删、发出后不改写。计算池跑 `Generator::features()`，把中心内容和
  写邻居的增量带回；世界线程按 `TaskId` 顺序把增量追加到目标区块的增量表，完工
  `assemble_feature_column` 按来源中心的固定先后（C 自己最先、邻居按 `(dz,dx)`）合、
  同格先写的赢（`merge_feature_writes`，`performance-optimizations.md` 18.10）。和原设计的
  差别：半成品是「CARVERS 地形 + 累计增量」而不是逐阶段推进的同一 `Arc`
  （`Arc::try_unwrap` 写时复制），增量是纯数据 `Vec` 缓冲、完工一次性按来源合并不逐条
  `Arc::make_mut`；中心还会纯函数重算 8 个邻居中心溢进来的写，保证集合与邻居任务落地
  时刻无关（调度不保证它们先到）。
  写范围排他调度（`features` 半径 1）仍由 Director 的 `write_ranges_overlap` 保证。
  `light` 也带半径 1 邻居引用，但真实光照计算（下一轮）没做。
- **还没做（M4 剩余）**：生成期 `initialize_light` / `light` 的真实计算、`spawn` 刷怪、
  结构两阶段、其余地物类型、以及把这些阶段接上后重新对拍。

### 5.4 优先级、取消、限速

- 优先级 = 离最近的请求者多远，再按用途加权：等着进服或传送的最高，模拟范围内的高于只在视野里的，移动方向前方的高于身后的。
- 玩家每跨一个区块重算；票撤了，没开始的任务直接取消。
- 三层限速：每名玩家的发送速率跟客户端的 `chunk_batch_received` 走（现有 `PlayerChunkSender`）；每名玩家的在途生成数有上限；在途和未交付的区块束有总量上限。
- 规模 `[推导]`：视距 10 的玩家往前走一个区块露出一排 21 个新区块。鞘翅加烟花约 33.5 格/秒，每秒约 44 个。读盘按每个 1.5 ms 算占 0.07 个核；新生成按每个 20 ms 算占 0.9 个核。一名在新地形上飞行的玩家约等于一个核的生成量。两个单位耗时 UNVERIFIED。

### 5.5 交付、卸载、保存

- 区块束通过信箱到达，region 在 tick 开头收，每刻有耗时上限（例如 2 ms），先插近的。
- 票没了 → Director 通知交还 → region 在 tick 边界把盒子移出来发回 → 计算池序列化压缩 → IO 线程写盘。
- **等级决定谁 tick 已经接上**：`Deliver` 带着当时的加载/模拟等级，之后任一套等级跨过
  31 / 32 / 33 边界时发 `LevelChanged`，收回时去掉记录；region 只从这三条消息记账，
  不查 Director 的票表。两套等级都 ≤32、且 3×3 都已交付的区块跑计划刻、流体刻、
  方块事件和方块实体；两套等级都 ≤31、且 5×5 都已交付的区块 tick 实体；逐区块 tick
  （随机刻等）再要求模拟等级 ≤31。两个集合在交付、换档、收回时增量重算受影响的
  半径 1 / 2 邻域，查询是常数时间。可见范围最外面一两圈因此「加载着但不 tick」，
  会 tick 的区块读不到没加载的邻居。「邻居已交付」写成显式判断，给上面的每刻
  交付上限留好位置（内联执行器下交付是当刻完成的，这一条恒成立）。
- 运行中的保存**照官方字节码的节奏**，不是 D6 原式（每刻 `ceil(脏/6000)`）：`MinecraftServer.autoSave` 每 6000 刻把改过的全量拍一遍，`ChunkMap.saveChunksEagerly` 每刻最多给 20 个改过的区块拍快照交给 IO 线程，单区块 10 秒（200 刻）冷却；卸载快照另走一条有上限的 `ceil(待写/6000)`（至少 1）匀速队列。磁盘结果和 300 秒集中保存一样，IO 是平的。同一区块有新快照时按 `(pos, seq)` 丢掉没写完的旧快照。已加载脏区块用 `BorrowedParts` 只读拍快照、不取出盒子；方块 / 光照改动看 `ChunkStore` 版本号，纯上层改动由写路径放进 `Region::dirty`。`/save-all` 立刻全部拍快照，`/save-off` 照 `noSave` 暂停。（2026-11-14 按实现更新：`docs/m3-storage.md` 第 13 / 14 节、`crates/mc-bamboo-game/src/director_host.rs` 的 `SAVE_INTERVAL_TICKS` / `EAGER_SAVES_PER_TICK` / `save_loaded_dirty`；合并提交 `32b2fb3`、`be36ac3`、`1828b8c`）
- 方块实体照官方 `saveAdditional` / `loadAdditional` 读写，不认识的键原样保留（D9 选 A）。
- 存储格式、崩溃安全见 `m3-storage.md`，这里只规定它接在流水线的哪两头。

### 5.6 光照（D7）

- 生成时的光照在流水线里（`initialize_light`、`light` 两个阶段），不占 tick。
- 运行时的光照留在 region 里，用每刻的时间预算（现状）。它是 region 独占的数据，改动通常很小。
- 已加载模式下，光照存储只为已加载的位置保存区块柱；没加载的位置没有柱、不传光，
  读那里的光照按天空光 15 / 方块光 0。一柱装进不同的邻居中间时按目标世界的方块
  重新登记/注销 26 个段状态，并给状态非 0 却没有数据层的段补建一层；
  状态变回 0 的段**不丢数据层**（邻居柱里从被收走那柱照过来的光要原样留着）。
- **已知差异**：区块不在的时候，紧挨着它的已加载区块里改方块或光源，这些变化的光
  不会传进不在的那个区块；它回来时带的还是走之前的光照。正常游戏走不到这一步：
  能改方块的区块（玩家够得着的、会 tick 的）周围一圈一定是加载好的，只有对着
  可见范围最外一圈用 `/setblock`、`/fill` 才会出现。官方靠外面那 11 圈
  「已加载但不可访问」的区块避免了这个问题，我们没有那 11 圈。见第 13 节第 9 条。

---

## 6. 模拟平面

### 6.1 Region 的形成

- 网格单位（section）是 4×4 个区块。section 里有**票想要加载的区块**（两套等级里加载等级 ≤ 33）、或者还没收回的区块（`Owner` 是 `Delivering` / `Region` / `Reclaiming`）就是非空。不用「已交付或正在交付」：合并在生成期间就完成、不卡在交付的路上；玩家的方形视野不会因为中间几个还没生成好的区块被拆成两个 region。代价是 region 比实际加载的稍大，按 4×4 网格本来就粗，可以忽略。（2026-11-17 改：原文是「section 里有已交付或正在交付的区块就是非空」；依据 `docs/island-implementation-plan.md` 3.1、8.2 第 1 条和第 9 节第 3 条的用户决定）
- 两个 region 的非空 section 切比雪夫距离 ≤ 2 就合并；一个 region 里的两块相距 ≥ 4 并持续 10 秒才拆分。三个数都是配置。
- `[推导]` 不同 region 的已加载区块之间至少隔 8 个区块。视距 10 时 `full` 级区块半径是 12（加载票等级 31，向外两圈到 33）。两名玩家的区块坐标差到 33（约 530 格）才可能不合并，到 36 一定不合并；已经在一起的要拉开到 37–40 个区块（约 590–640 格）并保持 10 秒才拆开。Folia 默认是 69–84 个区块（`folia.md` 2.3）。

**为什么能比 Folia 小** `[推导]`：Folia 的 48 个区块间隔，是因为正在 tick 的 region 可以当场创建 chunk holder、同步加载区块（`folia.md` 2.2 的不变量 2、3）。这里 region 从不当场加载：票是消息，区块是交付来的盒子，半成品不进 region。所以只需要一条不变量：

> **不同 region 的已加载区块不相邻。**

中间隔着没加载的区块，活塞、爆炸、红石、流体都到不了对面，读到的是“未加载”（R6），和原版在已加载范围边缘一样。Director 保证它：一次交付会让两个 region 靠得太近时，先合并再交付（有待合并的 region 时，落在合并区域的交付留在 Director 的邮件队列里，等合并完再发，见 `docs/island-implementation-plan.md` 3.1）。

### 6.2 调度

- region **停放**时在主控手里，**运行**时被 move 给 tick 线程，跑完一刻交回。正在跑的 region 别的线程拿不到，“正在 tick 的 region 不能被合并”由类型系统保证。
- 主控把到期的 region 按截止时间派给 tick 线程池。尽量回到上次的线程。
- 交回时主控依次：应用等着它的结构操作（合并、拆分）→ 算下一次截止时间 → 重新排队。
- 每个 region 落后 2 秒以内连续追赶（沿用现在的 `MAX_CATCH_UP`），落后超过 2 秒就放弃追赶、从现在重新计时。主控的 `GameTime` 固定 20 TPS、不追赶。（2026-11-17 改：原文是「落后时最多连续追赶 2 刻，之后 `下次开始 = max(现在, 理想时间)`」，和 1.1 的现状矛盾；依据 `docs/island-implementation-plan.md` 5.2、8.2 第 3 条和第 9 节第 5 条的用户决定）
- 没有玩家、也没有到期工作的 region 按需唤醒。

### 6.3 两种时间（R9）

| | 谁推进 | 用途 |
|---|---|---|
| 世界时间 `GameTime` | Global，固定 20 TPS | 昼夜、月相、天气显示、`/time`、存盘里的 `Time` |
| 模拟时间 `RegionTick` | 每个 region 自己 | 计划刻、冷却、方块实体计时、实体年龄、刷怪节拍 |

- 不卡时两者一比一。region 卡了，它里面的机器整体变慢、相对时序不变，太阳照常走。
- **不在区块束上存 `time_offset`。** 每个 region 一个时钟，计划刻、方块实体的休眠日程等按 region 的时钟存绝对时刻；合并时把被吸收方的这些绝对时刻整体平移 `delta = 吸收方.now − 被吸收方.now`（每类数据一个 `rebase(delta)`，清单见 `docs/island-implementation-plan.md` 5.1）。拆分时两边时钟相同，不用平移。region 建立时时钟的初值取当时的 `GameTime`，所以精确模式下两者永远相等。理由：存盘格式里的时间全是相对的，绝对时刻只出现在几类内存数据里；合并本来就要搬这些表，顺手平移是一次线性扫描；每区块一个 offset 却要在每次读计划刻 / 休眠日程时多做一次加法，计划刻热路径对这种常数很敏感。（2026-11-17 改：原文是「每个区块束带 `time_offset`，计划刻按区块自己的时间存。合并时只改被吸收方每个区块的 offset」；依据 `docs/island-implementation-plan.md` 5.1、8.2 第 2 条和第 9 节第 4 条的用户决定）
- 时钟不需要对齐。没有任何东西要比较两个 region 的模拟时间（理由见 6.5），所以不做讨论稿 8.2 的时钟差约束。

### 6.4 合并和拆分

- **合并**：两个 region 都停放着才做，正在跑的那个等它跑完这一刻。小的倒进大的：区块束、实体、玩家并过去，被吸收方的绝对时刻按 6.3 平移，信箱接上，随机源留大的那个，各种缓存直接丢。（2026-11-17 改：原文「改 offset」，随 6.3 改）
- **拆分**：只是优化，要迟滞。按 section 做连通性搜索，盒子分给新 region；实体和玩家跟着所在区块走；随机源按 section 坐标顺序从原来的派生。
- 每个 region 带代数，每次拆合加一。

### 6.5 跨 region：离境和到达

哪些东西会跨 region `[推导]`：

- **带票的东西不会“走”出 region。** 玩家和飞行中的珍珠自带票，走到哪区块加载到哪，快靠近别的 region 时先合并。
- **不带票的东西走不出已加载范围。** 生物、掉落物、矿车到了边缘，前面是没加载的区块；原版里它们停止 tick，随区块存盘。

所以跨 region 的只有：传送（`/tp`、传送门、珍珠落地、重生）、掉出已加载范围的实体、跨 region 的命令、全局效果。它们共用一条路：

1. 源 region 把对象从世界里拿掉，整个 move 进 `Depart { 对象, 目的地 }` 发给主控。
2. 主控按目的地处理：区块已在某个 region → 放进它的信箱；是传送而区块没加载 → 挂票（原版的 `portal`、`ender_pearl` 票），交付后送达；是掉出范围的普通实体 → 交给实体存储，下次区块加载时带上。
3. 目标 region 在下一刻开头把它放进世界。

票保证目的地区块一定会来，所以不需要确认和退回；在途的对象不在世界里，所以不需要缓冲对它的交互；主控手里的在途清单就是关服时要保存的东西。消息不带逻辑时钟：多 region 模式不保证跨 region 的先后可重现，按到达顺序处理。

### 6.6 全局状态

三类所有权（讨论稿 8.1）的落地方式：

- Global 每刻发布一份只读快照，region 在 tick 开头取一次。游戏规则、天气、时间、计分板从快照读，最多旧一刻。
- region 对全局的修改是效果消息，Global 下一刻按到达顺序应用。
- 实体 ID：一个共享的原子分配器，所有 region 从同一个计数器取号，不预发号段。实体 ID 不存盘，一次原子加的成本可以忽略；测试比较内容时不比较网络 ID。（2026-11-17 改：原文是「Global 给每个 region 预发号段」；依据 `docs/island-implementation-plan.md` 8.2 第 4 条和第 9 节第 6 条的用户决定）
- 天气：性能模式下由主控用自己的随机源推进，天气的随机序列和原版不同；精确模式仍用唯一那个 region 的随机源（官方 `ServerLevel.advanceWeatherCycle` 用的是世界随机源）。（2026-11-17 新增；依据同上 8.2 第 6 条和第 9 节第 8 条）
- 全局帧（Tab 列表、`SetTime`、计分板、Boss 栏等）和跨 region 的聊天由主控生成或扇出，**经各 region 的信箱**发给玩家：一名玩家的出站缓冲只有他所在的 region 写，否则同一名玩家的包会乱序。签名聊天的接收方状态（每名接收者的消息索引和签名缓存）由接收者所在的 region 维护，主控扇出、各 region 给自己的玩家逐个打包，跨 region 的接收者晚 ≤ 1 刻。（2026-11-17 新增；依据同上第 2 节第 2、3 条和 8.2 第 5 条）
- 战利品随机序列：性能模式下每个 region 按（世界种子、序列名、region 起源 section）派生。
- 命令分三类（`docs/island-implementation-plan.md` 4.4）：只动本 region 的当场执行；只动全局的（`/time`、`/weather`、`/gamerule`、名单、存盘等）和控制台命令在主控执行，反馈和帧经信箱回来；可能跨 region 的（带选择器或玩家名的 `/tp`、`/give`、`/msg` 等）先在本 region 解析，有别处的目标时由主控按 region 拆成子命令分发，各 region 下一刻执行并回报，汇总后给反馈，最多晚两刻。只有一个 region 时三类都当场执行。（2026-11-17 改：原文只写了「目标都在本 region 的当场执行；涉及别的 region 的由主控分发」，没有全局类和控制台命令；依据同上 8.2 第 7 条）
- 入站包：每名玩家一条队列，跟着玩家走；每条带全局递增的到达序号，region 在 tick 开头按序号归并。同一个 region 里两人抢同一个方块，仍然是先到的赢。

（2026-11-12 按实现更新）世界边界也按这套全局状态落了地。官方 `ServerLevel.getWorldBorder()`
按维度各有一份（存在世界的数据存储里），不是全服一份。Bamboo 现在只有主世界、只有一个 region，
权威副本放在 `Global`：它和游戏规则、天气一样是「和位置无关、整维度共用」的状态，
以后一个维度拆成多个 region 时它们必须看到同一份；`Region` 只留一份每刻发布的只读快照，
`RegionLevel` 和实体算阶段的只读视图各带一份，方块逻辑经 `Level` trait、实体碰撞经
`BlockView` 读它。渐变在 `ServerLevel.tick` 开头的 "world border" 阶段推进（天气和时间之前），
权威副本每刻推进后、以及 `/worldborder` 命令改完后重新发布快照。M3 已把边界接进存档：
`WorldBorder::export_settings` / `restore`（`restore` 传存档里的游戏时间）写进按维度存放的
`dimensions/minecraft/overworld/data/minecraft/world_border.dat`，启动时读回，字段和官方
`WorldBorder.Settings.CODEC` 一一对应、由 `saved-data` 子命令对拍。
边界外按官方 `LevelChunk.isTicking(pos)` 只停方块实体：方块实体阶段把这一刻的边界换成整数方块盒，
每个 ticker 多四次整数比较；盒子变了只查新旧盒子之间那一圈区块，睡着的机器按公式推进到上一刻并转醒，
回到界内从原进度接着走。计划刻、流体刻、方块事件、随机刻和实体官方都不看边界，Bamboo 也照常跑
（`b02ad69`、`e6f8d6e`、`docs/performance-optimizations.md` 7g.2）。

（2026-11-14 按实现更新：`docs/performance-optimizations.md` 7g.2 / 7g.6、README「现在能玩什么」；合并提交 `b02ad69`、`e6f8d6e`、`edce3ab`）

---

## 7. 一刻的结构

性能模式下一个 region 的一刻。顺序和原版 `ServerLevel.tick` 相同，只是标明了每一段怎么执行。

| # | 阶段 | 原版对应 | 执行方式 |
|---|---|---|---|
| 0 | 收信箱：区块交付、到达的对象；玩家入站包按到达序号处理 | 处理包 | 串行，有耗时上限 |
| 1 | 运行时光照 | 光照队列 | 串行，有预算 |
| 2 | 取全局快照，推进模拟时间 | 天气、时间 | — |
| 3 | 方块计划刻、流体计划刻 | `tickBlocks`、`tickFluids` | 串行；热点走机器缓存（第 9 节） |
| 4 | 刷怪 | `chunkSource.tick` 前半 | 候选位置并行算，提交串行 |
| 5 | 随机刻 | `chunkSource.tick` 后半 | 串行 |
| 6 | 方块事件 | `runBlockEvents` | 串行；热点走机器缓存 |
| 7 | 实体：算 | `EntityTickList.forEach` | **并行**（第 8 节） |
| 8 | 实体：落地。应用命令，发布公开状态，更新空间索引 | 同上 | 串行，按实体顺序 |
| 9 | 方块实体 | `tickBlockEntities` | 串行；没事可做的休眠（9.5，已实现）、边界外暂停 |
| 10 | 只读收尾：实体追踪、方块变化和实体数据的组包 | 广播 | **按玩家并行** |
| 11 | 区块批次、flush、把票变化和离境对象发给主控 | — | 串行 |

精确模式下 7、8 合成一段（每个实体算完立刻落地），4 和 10 串行，其余相同。

第 10 段要求把广播从“推”改成“拉”：现在是“每个变化 → 找看得见的玩家 → 写进他的缓冲”，改成“每名玩家 → 收集视野里的变化 → 写自己的缓冲”。每个任务只写一名玩家的缓冲，字节不变。

---

## 8. 实体和生物 AI 的并行

### 8.1 时间花在哪

生物多的服务器里，实体 tick 的开销主要是三块：移动和碰撞、AI（感知、目标选择、行为）、寻路；其余是物品合并、追踪同步。这是公开的性能剖析里常见的分布，UNVERIFIED，Bamboo 自己的分布要等生物做出来再测。

这三块有一个共同点：**绝大部分是读**。读方块算碰撞，读周围实体找目标，读方块做 A*。真正写世界的动作很少，而且集中在几种（攻击、捡东西、踩压力板、开门、破坏和放置方块）。

### 8.2 做法：并行算，按顺序落地

现有的三种实体已经按这个约定写好了。签名（`mc-bamboo-blocks/src/entity/mod.rs`、`entity/ctx.rs`）：

```text
fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx)
fn emit(&mut self, command: Command, me: &mut Entity)
fn apply(command: Command, me: &mut Entity, world: &mut World)
```

`me` 是发出者的完整视图，显式传给 `emit`：算阶段里驱动已经把这一行从实体表里取出来，落地函数可以直接改它，`emit` 之后 tick 函数看到的就是改完的自己。所有命令共用 `apply` 一个落地入口，两种驱动调的是同一个函数。

`EntityCtx` 现在提供：

| 能力 | 并行上下文里的实现 |
|---|---|
| 当前 uid、本刻参与 tick 的 uid（升序） | 从实体表取出阶段的行清单 |
| 读方块、流体高度、光照 | 只读的 `BlockView`（批量读有默认逐格实现；这次物理代码还没用） |
| 读别的实体、范围查询（按 uid 升序访问） | `public` 快照加空间索引，值是实体阶段开始时的 |
| 读写自己的状态 | `&mut Entity`，独占；不另设 `ctx.me()` |
| 随机数 | 实体自带 `Entity.random`（原版每个实体也有自己的随机源 `[事实]`）；世界随机源不在这里，意图命令在 `apply` 里跑完整原逻辑，取数顺序和精确模式相同 |
| 对世界和别的实体的影响 | `ctx.emit(command, me)`，进这个线程的命令缓冲 |

**第 7 段（算）**：`compute(只读方块视图, &mut EntityStore, 执行器) -> Computed` 把实体状态移出表、并行执行 `tick`，产出新状态、命令和移除标记。**还没实现**：被拴着的一串算一个单位、在同一个任务里按原版顺序跑这条规则；载具和乘客（含生物骑生物）以及拴绳已接上，见 `docs/mob-entity-design.md` 5.8 和 README「生物骑乘」「拴绳」两节。

**第 8 段（落地）**：`commit(Computed, &mut World)` 先发布新公开状态、更新空间索引，再按（uid 升序，实体内序号）串行应用命令；`apply` 有整个 region 的 `&mut`，直接改世界、别的实体和发出者，没有回写补丁。发出者已被前面的命令移除时整批跳过。游戏层在两段之间重新构造 `World`，因为 `RegionLevel` 独占借着区块表。

命令按**意图**而不是底层操作划分，现有五种（`Command`，`entity/ctx.rs`）：

| 意图 | 做什么 | 现有冲突语义 |
|---|---|---|
| `Explode` | TNT 引信归零：整段爆炸，射线、洗牌、逐格破坏、连锁点燃、掉落和伤害物品 | 按 uid 升序落地，一条命令里跑完整的原逻辑 |
| `LandFallingBlock` | 下落方块这一刻的落地判定和后果：放不放得回去、发哪种事件、要不要掉成物品、自己消不消失 | 算阶段把只读事实带进命令，落地不重算 |
| `MergeWithNeighbours` | 与附近的物品合并 | 候选按 uid 升序，落地时重新读双方当前状态，后到的看到对方已变就作废 |
| `SuckIntoHopper` | 漏斗吸取，写容器也写发出者自己 | 跑 `HopperBlock.entityInside` 的整段 |
| `DropItem` | 生成一件掉落物 | 新实体下一刻才开始 tick |

给以后生物和 AI 预留、这次没有实现的意图：`ChangeBlock`、`TriggerBlock`、`Damage`、`Push`、`Spawn`、`Remove`、`ScheduleTick`、`Depart`。「先到的生效」「推力累加」这些冲突规则要等真有这些命令时逐个对着原版定（第 17 节第 5 条）。

**活塞推实体是反方向的**：官方 `PistonMovingBlockEntity.tick` 在第 9 段（方块实体）直接改别的实体的
位置和速度，不是实体在自己的算阶段里发命令，所以它和上面的命令表接不上。三段逻辑
（`moveCollidedEntities`、`moveStuckEntities`、`fixEntityWithinPistonBase`）连同六个辅助方法共
7 个方法、约 250–350 行 Rust（官方 `javap` 约 500 行字节码指令），还要给三种实体补
`MoverType.PISTON` 的 `move`、移动记录和 `NOCLIP` 形状短路。两种接法：(A) 在方块实体 tick 里当场
改实体，只能保证精确驱动逐位一致，并行驱动要把它登记成一条新的性能模式差异；(B) 新增一条意图命令，
或者调整第 7 节的一刻顺序把活塞的推进挪到实体算阶段之前。做之前要先把接法定下来，再补官方假世界
的逐刻对拍；整项估 2–3 天。**现在没实现**：移动中的活塞只有碰撞形状会挡住实体，不推也不拖。碰撞形状这一半已经做完：移动活塞按方块实体算出的形状进碰撞收集，实体在方块内的形状默认整格，潜影盒盖、细雪（皮革靴 / 潜行）和脚手架按实体状态取形状，精确和并行两条驱动都读同一份；官方 `move-oracle` / `entity-oracle` 有对应场景（`69cd662`、`4864a49`）。

（2026-11-14 按实现更新：`crates/mc-bamboo-blocks/src/entity/ctx.rs` 的 `moving_piston_shape`、`crates/mc-bamboo-blocks/src/shape.rs` 的 `entity_inside_boxes`、README「已知限制」；合并提交 `69cd662`、`4864a49`）

性质：

- **结果和线程数无关。** 算的时候只读不变的快照和自己，落地的顺序是固定的。同样的输入一定得到同样的结果。
- **和原版的差异不止一条**：实体看到的别的实体是这一阶段开始时的样子，不是排在它前面的实体刚动完的样子；另外 `emit` 之后的语句在性能模式里先于命令落地执行。在现有三种实体上具体表现为三类，每一类都有回归测试钉住，逐条列在第 13 节第 5 条（物品合并少看一拍、爆炸的击退晚一刻体现在物理上、漏斗吸走后物品自己这一刻的 `age` 和位置仍按未被吸走算）。这些语句不依赖命令的结果，所以两种模式不会走上不同的逻辑分支。
- **精确模式用同一份代码**：精确上下文让读取看到当前世界、`emit` 当场调 `apply`，驱动按原版顺序逐个执行；语句顺序和迁移前一样，所以逐位一致是结构保证的。现有的下落方块、TNT、掉落物和它们的 oracle 走的就是这条路。
- 依赖冲突结果的自身变化（“捡到了才加进物品栏”）放在命令的处理函数里做，那时有完整访问权。tick 函数不能根据 `emit` 之后自己的状态分支。

**为什么不用通用 ECS 框架**：原版的实体逻辑是继承形的，一个实体的一刻是一段连贯的、顺序敏感的代码；精确模式要求按原版的实体顺序整段执行。通用 ECS 按组件把逻辑拆成系统、按系统遍历，和这两点都冲突。这里只取它的两个做法：公开数据连续存放，写操作走命令缓冲。

（2026-11-12 按实现更新：`crates/mc-bamboo-blocks/src/entity/ctx.rs`、`entity/parallel.rs`、`entity/mod.rs`、设计稿第 13 节第 5 条、`docs/performance-optimizations.md` 第 5 节；合并提交 `f918171`、`b99f8b5`）

### 8.3 AI 的各部分怎么落进来

| 部分 | 原版里是什么 | 在这套结构里 |
|---|---|---|
| 感知 | `Sensor`、`NearestAttackableTargetGoal` 等，查附近实体、视线检查 | 读 `public` 和空间索引，并行 |
| 决策 | `GoalSelector`、`Brain` 的行为和记忆 | 读写自己的状态，并行 |
| 寻路 | `PathFinder` 的 A*，读方块算节点类型 | 纯函数，在实体自己的任务里跑，并行 |
| 移动 | `MoveControl`、`Entity.move`，和方块碰撞 | 读方块、写自己的位置，并行 |
| 实体间挤压 | `pushEntities`，当场改双方速度 | 读快照里的位置，发“推力”命令 |
| 动手 | 各种会改世界的 Goal 和 Behavior | 发命令 |

原版的 Goal 和 Behavior 可以一对一移植：它们本来就是“读世界、改自己、偶尔动一下世界”，把“动一下世界”换成 `emit` 即可，不需要人为拆成两个函数。

### 8.4 寻路

寻路是实体 tick 里最容易出尖峰的部分，单独列出做法：

1. **节点类型缓存**：每个区块段缓存“这一格对某类生物是可走、阻挡还是危险”，惰性填充，方块变了按段失效。并行阶段可以安全地填（原子写，重复填的结果相同）。原版也有这样一层缓存（`PathTypeCache`）`[事实：官方 26.3 的类]`。
2. **同刻去重**：同一刻里起点格、终点格、生物尺寸和导航类型都相同的请求只算一次。结果和各算各的相同。
3. **每刻预算**（性能模式）：一个 region 每刻的寻路总耗时有上限。超了的请求顺延到下一刻，生物这一刻沿用旧路径或原地等待。这是降级阶梯的一级（第 10 节）。
4. **跨刻寻路**（以后）：特别长的路径拆成后台任务，算好了下一刻交给生物。原版也会在路径失效时重算，生物本来就容忍路径晚到。
5. **群体流场**（以后，开关）：很多生物追同一个目标时，从目标向外算一次距离场，每只生物沿梯度走。路径和原版 A* 不同，默认关。

### 8.5 刷怪

原版每刻对每个可刷怪的区块按类别尝试。候选位置的检查（碰撞、亮度、方块类型、上限统计）是只读的，按区块并行算；通过的候选按区块顺序串行提交，上限在提交时再查一次。每个区块用自己派生的随机源，所以随机数序列和原版不同（性能模式的差异 3）。

### 8.6 能快多少 `[事实：Bamboo 自己的基准]`

压力场景：3000 个掉落物加 300 个下落方块挤在一片平地上，release，每刻跑 10 次取总和再除以 10。
手工复现：`cargo test -p mc-bamboo-blocks --release --lib entity::parallel::tests::stress -- --ignored --nocapture`。

收尾优化之后的分段耗时（ms/刻）：

| 线程数 | 复制 | 算 | 发布 | 落地 | 整刻 |
|---|---|---|---|---|---|
| 1 | 0.061 | 3.942 | 0.218 | 0.002 | 4.22 |
| 2 | 0.056 | 2.401 | 0.210 | 0.002 | 2.67 |
| 4 | 0.056 | 1.131 | 0.207 | 0.002 | 1.39 |
| 8 | 0.056 | 0.789 | 0.206 | 0.002 | 1.05 |

单线程算占整刻约 93%；8 线程整刻比 1 线程快约 **4.0 倍**。串行部分（复制、发布、落地）
合计约 0.28 ms/刻，其中发布是主要的一项，8 线程时它占整刻约 20%，决定了上限。

收尾优化之前同一场景的分布是：单线程复制 0.03、算 3.4、发布 0.66、落地 1.28 ms/刻，
8 线程整刻只快约 1.8 倍。落地那 1.28 ms 全部是 `SuckIntoHopper`（10 刻共 30000 条命令，
即每刻 3000 条；爆炸、落地、合并、掉落命令都是 0 条；每条扫一小片格子找漏斗，
量到 1.56 ms/10 刻的处理时间）。世界里没有漏斗时两种驱动都不再发这条命令，这部分归零。
其余改动把发布从 0.66 降到 0.21 ms/刻左右（不再每刻重建空间索引和整张实体表）。

这只是「三千个掉落物挤在一起」的场景，实体逻辑全是物品和下落方块。**生物的 AI 和寻路
占比会不同，还没有量。** 8.1 里「85% 在算」的假设现在只对这一个基准成立，不能外推。

落地阶段在这个基准里已经不是瓶颈，按空间分组并行（棋盘着色，讨论稿第 10 节第 3 档）
先不做；等剖析器在有生物的负载里证明它是瓶颈再说。

### 8.6.1 两段式接口和开关 `[事实]`

`compute(只读方块视图, &mut EntityStore, 执行器) -> Computed` 算出每个实体的新状态、命令和移除标记，
`commit(Computed, &mut World)` 发布状态并按（uid 升序，实体内序号）串行应用命令。游戏层在
两段之间重新构造 `World`，因为 `RegionLevel` 独占借着区块表，没法同时借出只读视图。

`bamboo.toml` 里的 `entity_threads=<n>`（见 `configuration.md`）经 `ServerConfig` 和
`WorldConfig` 传给 `World`：0 是精确驱动（原行为），≥ 1 用并行驱动，n 是线程数
（1 表示走并行代码路径但单线程，用来对比）。算阶段用一份只读的
`ChunkStore` 视图，落地阶段照现在的办法构造 `RegionLevel`。执行器在服务端启动时
按线程数建好 `WorkerPool`（常驻线程 + 当前线程各跑一份）；`ScopedThreads` 只留给
压测做「每刻起线程」的 A/B 对照。结果仍和线程数无关。

剖析器把并行驱动的实体阶段记成 `entity_compute`（算）和 `entity_commit`（发布、落地、发效果）
两段；精确驱动仍是 `entities` 一段。

### 8.7 和 region 的关系

两层并行是叠加的：玩家分散时靠多个 region；玩家和生物扎堆在一个 region 时，靠这个 region 的实体阶段和收尾阶段吃满线程。Folia 只有前一层。

### 8.8 命令方块矿车命令的执行时机（现状：保留延迟执行）

官方 26.3 在矿车自己这一刻里执行命令。`ServerLevel.tick` 的 `EntityTickList.forEach`
按加入顺序逐个跑 `tickNonPassenger`；命令方块矿车的 `OldMinecartBehavior.tick()` 先
`moveAlongTrack(level)` 移动，遇到 `ACTIVATOR_RAIL` 就在同一刻调
`MinecartCommandBlock.activateMinecart(..., state.getValue(POWERED))`，后者只在通电且
`tickCount - lastActivated >= 4`（`ACTIVATION_DELAY = 4`）时调
`BaseCommandBlock.performCommand(ServerLevel)` 走 `Commands.performPrefixedCommand`，
随后 `lastActivated = tickCount`。`performCommand` 用矿车移动后的 `position()` /
`getRotationVector()` 建 `CommandSourceStack`，命令当场读写同一个可变的
`ServerLevel`：`setblock` / `summon` / `tp` 的改动，`EntityTickList` 里排在矿车之后
tick 的实体、`tickPassenger` 与 `tickBlockEntities` 这一刻就能看到，命令自己读到的
也是这一刻中途的世界。若 `summon` 生成的实体已具备 tick 条件，`EntityTickList.add` 会
先分离正在遍历的名单，再将新实体加入活动名单；本次外层 `forEach` 不会 tick 新实体，
但它已进入世界，后续实体仍可能读到它。

Bamboo 把这一步推迟到整个实体阶段之后，细节见 README「命令方块矿车命令的执行时机」。
`mc-bamboo-blocks` 的 `minecart::tick` 在激活处只按官方冷却生成 `CommandActivation`
并 `emit` `Command::ActivateMinecartCommand`；`ctx.rs::apply` 对这条命令只
`world.push_effect(Effect::RunMinecartCommand)`。`interaction::run_entity_ticks` 跑完
精确驱动（`run_entity_tick` → `World::tick_entities`）或并行驱动（`compute` → `commit`）
后把效果收成 `Vec<CommandActivation>` 交回主控，`world.rs` 的 tick 循环才经
`GlobalPort::submit(GlobalEffect::RunMinecartCommand)` → `minecart_command::perform` →
`command::run_prefixed` 执行。直接模式下，岛内的 `riding::tick` 和方块实体阶段仍在命令
之后；同刻排在矿车之后 tick 的实体在命令之前，命令读到的也是整个实体阶段结束后的世界。
多岛排队模式下，`GlobalPort::Queued` 此处只入队，主控收回岛后才执行，所以岛内的
`riding::tick` 和方块实体阶段也在命令之前。

把执行挪回官方时机，必须在某只矿车逐刻的中途拿到 `&mut Region` + `&mut Global`
并当场跑完一条游戏层命令，这与本节已定的约束冲突：命令框架在 `mc-bamboo-game`，
`mc-bamboo-blocks` 对它是 dev-dependency，正式构建不能反向依赖；`run_entity_ticks`
用 `region.entity_level()` 把 `&mut Region` 拆成 `RegionLevel`（`World`）借给整个实体
阶段，`World` 存活期间拿不到 `perform` 要的整份借区；第 8 节规定算阶段只读、对外写
走缓冲 `Command` 并按 uid 顺序在落地阶段串行应用，精确驱动 `emit → apply` 也只是推
`Effect`，并行驱动算阶段连 `World` 都没有、更没有逐实体插入点。

可选方案与代价：A 把主线实体阶段改成逐实体驱动、在激活点释放借区
并用 `GlobalPort::Direct` 当场执行，代价是改 tick 顺序、第 8 节写入规则、引擎主循环，
并行驱动要禁用或另设分叉，还要核对 uid 升序与官方 `EntityTickList` 加入顺序是否一致；
B 给 `World` 注入跨层回调在 `apply` 里跑命令，代价是闭包仍与 `RegionLevel` 借区冲突、
并行算阶段仍无 `World`、跨 crate 边界要新 trait；C 保留延迟执行，代价是 `setblock` /
`summon` / `tp` 与同刻第二只移动实体交错的 `entity-oracle` 场景无法做到 0 不一致。

现状：按设计约束选 C，不改线程模型、tick 顺序或第 8 节写入规则，也不改行为；差异
保留在 README 已知限制里。**用户 2026-11-28 决定保留延迟执行（C），不做 A / B。**现有 `entity-oracle` 的
`command_minecart` 场景只比矿车自己的命令字段、输出、成功次数和比较器信号，没有同刻
交错的第二只实体，不受这条差异影响。

复核补充（2026-11-27）：延迟执行还带两条次生差异，都随「移动途中执行」一并消失，
单独修不动。`minecart_command::perform`（129 行）执行时才按 UID 取命令方块，实体已
`removed` 或不在表里就整条返回；官方 `activateMinecart` 当场执行，同刻稍后才被移除的
矿车不会取消已跑完的命令。`CommandActivation`（`minecart.rs:398`）只带 UID、位置、
朝向和 `game_time`，命令文本、`TrackOutput`、`SuccessCount`、
`UpdateLastExecution` 都在 `perform` 里读执行时的值；官方 `BaseCommandBlock.performCommand`
读的是 `activateMinecart` 那一刻矿车携带的值。

#### 8.8.1 命令方块（方块）：在计划刻阶段当场执行

方块形态的命令方块和矿车不同：官方在计划刻阶段执行（`ServerLevel.tick` 的
`blockTicks.tick` → `ServerLevel.tickBlock` → `CommandBlock.tick` → `execute` /
`executeChain` → `BaseCommandBlock.performCommand`），这一段在 Bamboo 里是一条串行的
出队循环，有天然的插入点，所以照官方时机做了，不延迟：

- 方块层（`mc_bamboo_blocks::run_due_ticks_until_command` / `resume_due_ticks`）收好这一刻
  到期的方块计划刻，按顺序跑，碰到「这一格还是排刻的那个命令方块」的那一条就停下，把它
  （已出队）交回；游戏层 `interaction::run_block_ticks` 放掉 `World`，拿整份 `Region` 和
  `GlobalPort` 当场跑 `command_block::tick`，再调 `resume_due_ticks` 接着跑剩下的，最后一段
  把流体刻也跑掉。同一刻排在后面的计划刻读得到命令的改动，和官方一致（`execute-oracle`
  的 `same_tick_removal` 题：同一刻到期的两个命令方块，前一个拆掉后一个，后一个不跑；
  `same_tick_later_tick_sees_command` 题：同一刻排在命令方块后面的仙人掌计划刻看得到命令拆掉的
  石头。把命令方块改成等这一刻的计划刻跑完再执行，后一题就报差异）。
- 通电（`neighborChanged` → `setPoweredAndUpdate`）、`markConditionMet`、排刻和比较器读数
  留在方块层，经 `Level::command_block` 读写游戏层的命令方块表；命令方块那一条不进红石缓存的
  触发（读类 `K_COMMAND_BLOCK` 不在白名单里）。
- 快路径：`resume_due_ticks` 先扫一遍取出的到期刻的方块 ID（三个整数比较），没有命令方块就
  走原来的整段（和 `run_due_ticks` 同一份 `due_ticks::<false>` 单态化代码，一个 `World`，
  不逐条检查）；有才走逐条先比方块 ID 的那一版（`STOP = true`）。多出来的只有每段一次的
  方块 ID 扫描。实测（release，`command_block::tests::scheduled_tick_benchmark`，两份一模一样的
  场景各用一条驱动齐步走、每刻各自计时，谁先跑每刻轮换；合 main `416b6b0e` 之后的最后一轮）：
  - 64×64 对侦测器（奇数刻约 8192 条方块计划刻，偶数刻没有），3×400 刻：改前 2.1643 s、改后
    2.1725 s（+0.38%），奇数刻中位数 3.147 ms 对 3.131 ms（−0.50%）。前几轮同一场景是 +0.02%、
    +0.20%、+0.31%。
  - 400 个水源每 32 刻放下 / 拿走（流体计划刻为主），640 刻：改前 39.69 s、改后 40.05 s（+0.91%）；
    前几轮是 +0.99%、+0.17%，两边对调（改后放在第一边）是 −0.07%。同一条驱动放两边的 A/A 对照是
    −0.06%、−0.04%。流体刻那段两边跑的是同一份代码，波动和机器上同时在编译的其他任务有关。
  - 每刻都有一个自动循环命令方块到期时，逐段驱动比没有它多 +0.58%（偶数刻中位数 125 ns →
    7.7 µs，大部分是那条 `scoreboard` 命令本身）。
- 多岛排队端口（`GlobalPort::Queued`，岛在自己的线程上跑计划刻）：本岛类命令当场执行；
  全局类命令走 `command::run_compiled`，和岛上跑的函数一样连同绑定的来源（方块中心、朝向、
  `island_bound`）排给主控，在岛上算成功（`SuccessCount` 加一）。主控交回时执行，那时已经不在
  这个命令方块的输出捕获里：这条命令的输出不进 `LastOutput`、不广播给 OP，执行失败也不会把
  `SuccessCount` 改回去；只碰计分板 / 命令存储的命令先在岛的快照上试做，同一刻后面的命令读得到，
  其余（`time`、`gamerule`、`weather` 等）刻末才落地，同一刻里后面的计划刻读不到。单岛
  （缺省）和精确模式（对拍、探针）走 `GlobalPort::Direct`，逐位按官方。这条差异记在 README。
- `LastExecution` 用岛的时钟（和命令方块矿车一样），精确模式下等于 `GameTime`。

---

## 9. 红石热点优化（“JIT”）

### 9.1 结论

**可行，而且和现有架构很合。** 安卓那套结构可以照搬：解释执行、统计热点、热点换成更快的执行方式、条件不满足时退回解释。

要调整的是“把每次运行结果保存下来”的粒度。按“整台机器的一次运行”存，边界难定，机器之间的先后也容易弄错。**按“一次触发”存**就没有这些问题：

> 一次触发 = 四种驱动循环里的一条边界之间的全部读写，加上它引起的全部连锁更新：
> 一条到期的方块计划刻、一条到期的流体计划刻、一个方块事件，或方块实体 ticker 的一次 tick。
> 缓存的内容 = 这次触发读到的全部状态 → 它产生的全部效果。

四种是命中率实验里实际用的口径（`docs/redstone-cache-experiment.md`「触发的边界」）。只算计划刻和方块事件的话，漏斗链、物品分类机和熔炉的工作全在方块实体 tick 里，一次触发也录不到。边界由方块逻辑那一侧的 `World` 在 `Level::observe` 上报 `TriggerBegin` / `TriggerEnd`，结果按种类分开统计。

下次同一个触发到来时，如果它会读到的状态和记录时完全相同，就不再解释执行，直接套用效果。

（2026-11-12 按实现更新：`docs/redstone-cache-experiment.md`「方法 / 触发的边界」、`crates/mc-bamboo-blocks/src/level.rs` 的 `Trigger` / `Observation`；合并提交 `bec0707`）

### 9.2 为什么结果一定相同 `[推导]`

- 方块逻辑是确定的：一次触发的连锁更新只取决于它读到的东西。读到的都相同，执行路径就相同，写出的也相同。
- **执行顺序不变**：触发仍然按原版的（时间、优先级、子序号）一个个处理，只是其中一些从“解释”换成了“套用”。所以不需要判断机器的边界，也不存在机器之间先后弄错的问题。
- 缓存只是缓存，任何时候整个丢掉都不影响正确性。区块卸载、region 拆合时直接丢。

因此它在精确模式下也成立，可以直接用现有的方块 oracle 验证：开着缓存跑，应该仍然是 0 不一致。

### 9.3 设计

**录制**：`Recording` 直接实现 `Level`、`LevelSideState` 和 `LevelEntities`（不经过 `LevelTables` / `EntityTables`），每个方法先转发再记下这次读（位置、类别、值）或写；不经过 `Level` 的状态由 `observe` 补进来，驱动循环在四种触发的开头和结尾各报一次边界。这样绕开的世界时间、对外的效果、`has_scheduled_tick` / `will_tick_this_tick` 的查询结果、新排的计划刻都被精确记下，不必用「pending 差分 + 读过的每格都算进键」的保守近似。得到：

- 读集合：读了哪些位置的方块状态、两层亮度、告示牌、方块实体（含内部物品栏和数据槽）、红石记忆、容器槽位 / 模拟信号 / 双箱位置、游戏规则、天气、高度图、掉落表、发射器目标，以及计划刻查询和上面那些 `observe` 项；按读的先后顺序进键。
- 效果：写序列（方块、红石记忆、方块事件、方块实体的增删、容器、新排的计划刻、对外效果）加不可缓存标记。写方块记最终值，不含中间的邻居更新过程。

**键**：实验比了三种键（`docs/redstone-cache-experiment.md`「三种键」）。精确键 = 触发本身 + 全部读项按调用顺序的 64 位哈希；纯段哈希键 = 触发本身 + 读集合涉及的每个 16³ 段的整段方块状态哈希（128 位，写方块时增量异或更新）+ 非方块状态读项的精确值；混合段哈希键是两者的组合，留作对照。命中还要求那次记录的效果和这次相同；九台机器、约 16.4 万次触发、54 行统计里「键相同但效果不同」为 0。

段哈希比读集合粗：同一段里无关的东西变了也会让键不同，但它把键压小了 4–330 倍（红石线阵列 9 MB/条 → 27 KB/条）。实测它在多数机器上只比精确键低 0–0.1 个百分点，遇到几条时钟在同一段里交错写的「互质时钟汇合」掉 6.5 个百分点、记录数从 98 涨到 427。第一版可以就用纯段哈希，热点段里机器互相干扰时再细化到「每台机器一个哈希域」。

**不能缓存的触发**（录制时发现就不存）：实验里的「严格」口径就是这四条规则，命中的判定见 `docs/redstone-cache-experiment.md`「两种口径」。

| 读了什么 | 实测的例子 | 原因 |
|---|---|---|
| 随机数 | 投掷器和发射器选格子、掉落物的初速度；**活塞伸出 / 收回各取一次世界随机源算音效音高**（`PistonBaseBlock.triggerEvent`，每次只取 1 个数） | 结果不由状态决定 |
| 范围里有实体 | 活塞推实体、漏斗吸掉落物、压力板；漏斗上方没有容器时每次 tick 都扫实体表找掉落物 | 实体状态不在键里 |
| 世界时间、墙上时间 | 阳光探测器；**漏斗的 `tickedGameTime` 和移动中的活塞的 `lastTicked`** | 不重复。实测这是最大的拦路虎：漏斗链、分类机 100%，熔炉阵列 66.7%，活塞门 85.7% 的触发只因为读 `game_time()` 就不能缓存 |
| 内容一直在变的方块实体 | 熔炉的烹饪进度单调增长（不是「物品在流动的漏斗链」，那一条的真正原因是上一行的时间读） | 状态不重复，存了也命中不了；熔炉严格口径 4000 刻里记录数线性涨到 16000 条、约 19 MiB，命中率 0% |

“范围里没有实体”可以进键：记录时查到是空的，套用前再确认还是空的。

活塞的那 100 次方块事件占这台机器 51.5% 的耗时，取数只决定音效参数、不决定方块状态。可以考虑把「取一个数、按公式算音高、发音效」整体记成一条效果，重放时仍从世界随机源取这个数，否则后面所有用世界随机源的逻辑都会和解释执行不同。**2026-11-12 用户定了采用这个办法**（不改成自己的随机源，结果和官方逐位一致）。**已按 `docs/redstone-cache-design.md` §14 实现**：`ReplayEffect::PistonSound` 重放时照取一个 `next_random_float()` 再按 `scale` / `base` 算音高；活塞门、方块实体 tick 本身也已接进缓存驱动，不能还原 tick 后状态的 ticker（熔炉、漏斗、活塞 `finalTick`）仍退回解释执行（`fa91b84`、`672cb97`）。

（2026-11-14 按实现更新：`docs/redstone-cache-design.md` §14、`docs/performance-optimizations.md` 7i `正确性`；合并提交 `672cb97`、`fa91b84`）

**热点判断和退出**：每个触发点记累计的解释执行耗时和每秒触发数，**耗时为主、频率兜底**，持续超过阈值才开始录制。每个触发点记命中率，长期命中不了的停止录制，冷却后再试。每个 region 的缓存有内存上限，按最近使用淘汰。这三条是第一版缓存里**必须**有的：熔炉阵列就是「命中不了还一直录」的内存反例（`docs/redstone-cache-experiment.md` 结论第 6 条）。

（2026-11-12 改热点口径：原先写的是「每个区块段数每秒执行了多少触发」，但命中率实验里红石线阵列只有约 1.7 次触发/秒、却是单机最省时的——每次触发读 1178 个位置、耗时 p50 10.8 ms、命中后可省 99.2% 的「算」的时间。只按频率会把最该缓存的那台漏掉，所以改成以「触发点累计解释耗时」为主，频率只作兜底。实现见 `docs/redstone-cache-design.md` §4.3、§10 Q6。）

**套用**：按记录写方块（走不触发邻居更新的底层写入，但照常登记“这一段变了”供广播和光照使用）、排计划刻、排方块事件、发音效（活塞音高重放时照取一次世界随机数）。写的同时更新段哈希。实验只量了「算」；`docs/performance-optimizations.md` 7i 量的是 `run_scheduled_ticks` 整个阶段，套用时省不掉的写、光照和发包仍没有单独量过。

**实现进度**：9.3 描述的录制、守卫、重放和热点退出规则已经是代码（`docs/redstone-cache-design.md` §12–14）；第二版把「累计解释耗时 + 频率」的热点口径换成**确定性的读写项数**当代理，`min_work = 65536`、128 次触发结一次净收益账、负值停录并冷却重试，所有触发点都不活跃时走不带录制包装的原路径，常驻开销为 0。第一版的 `immediate`（不设门槛）只作对照和方块对拍。数字见 `docs/performance-optimizations.md` 7i。

（2026-11-14 按实现更新：`docs/redstone-cache-design.md` §12 / §13 / §14、`docs/performance-optimizations.md` 7h / 7i；合并提交 `afaf4bb`、`672cb97`、`fa91b84`；实验结论仍依据 `docs/redstone-cache-experiment.md` 与 `bec0707`）

### 9.4 能快多少，对什么没用

`[推导]` 解释执行一次触发，每改一个方块要通知 6 个以上的邻居，每个邻居再读十几到几十个方块来算形状和信号。套用只需要一次查表加若干次底层写入。所以收益和“每次触发的连锁有多长”成正比，纯信号传递的部分可能有一个数量级，UNVERIFIED。

| 机器 | 效果 |
|---|---|
| 时钟、脉冲电路、显示屏 | 状态周期性重复，命中率高。**实测 98%–99.8%**，只要几条到几十条记录 |
| 反复开关的活塞门 | 原来预测“命中率高”，**按实验的严格口径实测一条也缓存不了**：活塞伸缩时取一次世界随机源算音效音高，移动中的活塞每刻读世界时间。把这两处处理掉之后是 96.5%；现在音效取数和 `lastTicked` 都已做成可重放（`redstone-cache-design.md` §14），但正式配置下活塞门的单次工作量低于 `min_work` 门槛，仍不触发缓存，`immediate` 下逐刻对拍 0 不一致 |
| 观察者加活塞的收割机 | 信号传递的那几刻能命中；破坏作物、产生掉落物的那一刻不能 |
| 计数器、红石计算机 | 状态很少重复，命中率低，占内存。适合 9.6 的编译方式。**还没有被真正检验**：实验里没有搭出状态单调累加的电路 |
| 漏斗链、物品分类机 | 基本无效。**实测的原因比“状态不重复”更靠前**：漏斗每次 tick 都读世界时间算冷却，按 9.3 直接不缓存。忽略时间读的话命中率 99% 以上，但只省两成多的时间 |
| 刷怪塔、村民交易所 | 开销在实体，不在红石。靠第 8 节 |

还有一点要清楚：**套用省掉的是“算”，省不掉“写”。** 红石灯亮灭引起的光照更新、发给客户端的方块变化，一样要做。这张表是命中率实验（离线估计）的口径；正式配置的实测见 `docs/performance-optimizations.md` 7i：红石线阵列 `run_scheduled_ticks` 阶段 39.75×，其余八台 0.99–1.01×，门槛主动放弃了小电路在 `immediate` 下的收益。

（2026-11-14 按实现更新：`docs/redstone-cache-design.md` §14、`docs/performance-optimizations.md` 7i；合并提交 `672cb97`、`fa91b84`）

### 9.5 先做这些更便宜的

它们都不改变结果，实现简单，而且对上表里“无效”的那几类机器正好有效：

1. **方块实体休眠**：**已做完**（`docs/performance-optimizations.md` 7g）。熔炉和合成器按到期时刻排日程，正在烧的熔炉算出物品烧完 / 燃料烧完哪个先到，睡到那一刻、在原来的运行顺序位置醒来；外部变化立刻叫醒重算，睡着时被读的值（界面进度条、存盘）按公式现算。营火四格、酿造台、漏斗的 8 刻冷却期、以及「不在冷却、无事可做」的闲置漏斗也都睡到外部变化：闲置漏斗按 `Watchers` 关注自己 / 朝向 / 上方格子和吸取盒的 16³ 段，实体位置变化和容器写入按关注表叫醒。逐位一致由差分测试守住（5 种子 × 3 布局 × 2000 刻，精确和并行两条驱动）。区块不能 tick 和世界边界外都按官方暂停、不补跑。400 台熔炉 15.2–16.6×、300 台营火 23.2×、300 台酿造台 146.7×、300 台闲置漏斗 93.7–93.8×（都只量方块实体阶段）。剩下两条尾巴：吸取盒里长期停着一件吸不进去的物品时那个漏斗仍每刻真跑；实体容器（矿车 / 船）还没移植。
2. **容器引用缓存**：还没做。漏斗现在每次 `tryMoveItems` 重查朝向和上方的容器。
3. **信号查询缓存**：还没做。同一刻里对同一位置的 `getSignal` 之类的查询目前每次都算。
4. **红石线算法做成选项**：原版红石线断电时的更新量很大。26.3 自带一套实验性的算法：特性开关 `FeatureFlags.REDSTONE_EXPERIMENTS`，实现是 `ExperimentalRedstoneWireEvaluator`，和默认的 `DefaultRedstoneWireEvaluator` 并列 `[事实：官方 26.3 的类]`。可以照它移植一份作为可选项，并用 oracle 在打开这个特性的条件下对比。它和默认算法的更新顺序不同，所以是开关，默认关。它具体快多少 UNVERIFIED。**已决定先不做，保持默认算法。** 要做的话不只是换一个类：开关打开后按钮、拉杆、中继器、侦测器、红石火把、活塞等十几个类发邻居更新时都要带上 `Orientation`；来向未知时它还会读世界随机源，这类触发按 9.3 不能缓存。

（2026-11-14 按实现更新：`docs/performance-optimizations.md` 7g.1–7g.6 / 第 9 节、`crates/mc-bamboo-blocks/src/block_entity/watch.rs`、`crates/mc-bamboo-blocks/src/hopper.rs` 的相对 `tickedGameTime`；合并提交 `8baec27`、`df82a78`、`e6f8d6e`、`edce3ab`）

### 9.6 以后：编译成网表

对大型纯逻辑电路（红石计算机），更合适的是把一片静态的红石编译成节点和连线的图，直接在图上跑，不再逐方块更新。这是“真正的 JIT”，收益最大，工作量也最大：每种元件都要写编译规则，还要和原版的更新顺序对齐。已有先例是 MCHPRS（一个专门跑红石的 Rust 服务端），凭印象它不支持活塞、方块一变就要重新编译，UNVERIFIED。

这一层只在有人真的在服务器上造计算机时才值得做。到时候同样用“守卫加退回”的结构，并用 9.2 的办法验证：编译执行和解释执行跑同一段，逐刻比较。

### 9.7 动手之前先做的实验

> **已做，结果在 `redstone-cache-experiment.md`。** 要点：九台机器约 16 万次触发，“键相同但效果不同”为 0；纯信号电路命中 98%–99.8%；9.3 第一版的段哈希键在多数机器上只比精确键低 0–0.1 个百分点、键小 4–330 倍；读世界时间（漏斗的冷却、移动中的活塞）是最大的拦路虎，把这些绝对时刻改成相对量后活塞门和漏斗类机器才用得上缓存；熔炉这类进度单调增长的方块实体缓存不了，要靠 9.5 的休眠。实验只量了“算”，没有量套用时省不掉的写、光照和发包。上面 9.4 的表已按实测更正。

不写缓存，只在解释器里加统计：每次触发记（触发点，读集合的哈希，耗时，读和写的数量），离线算“如果有缓存，命中率是多少，能省多少时间”。在几种典型机器上跑（时钟、活塞门、分类机、农场、一台小计算机）。命中率和可省时间都高，再做 9.3。**9.3 已经做完并接进游戏**，`redstone_cache` 默认关；正式配置下九台机器里只有红石线阵列划算（39.75×），其余八台按确定性工作量门槛不录，开 / 关都在 0.99–1.01× 内（`docs/redstone-cache-design.md` §12–14、`docs/performance-optimizations.md` 7i）。还没量的是套用时省不掉的写、光照更新和发包，以及真正单调累加的计数器式电路。

（2026-11-14 按实现更新：`docs/redstone-cache-design.md` §12 / §13 / §14、`docs/performance-optimizations.md` 7i / 第 9 节；合并提交 `afaf4bb`、`672cb97`、`fa91b84`）

---

## 10. 过载和降级

每个 region 一个控制器，盯着最近的 tick 耗时。超过预算（例如 40 ms）往下降一级，恢复后逐级升回。顺序按“玩家越看不见越先降”：

| 级 | 降什么 | 下限 |
|---|---|---|
| 1 | 这个 region 的存盘速率、运行时光照预算 | 存盘不停，只是变慢 |
| 2 | 区块发送速率、非模拟范围区块的插入预算 | 玩家脚下 3×3 不限 |
| 3 | 寻路预算（8.4 第 3 条）、远处实体的追踪更新频率 | 16 格内不降 |
| 4 | 远处生物的 AI 频率（Pufferfish DAB 的思路） | 32 格内不降 |
| 5 | 这个 region 的有效模拟距离 | 不低于配置的下限（默认 4） |

- 3–5 级会改变远处的行为（刷怪塔效率等），各自可以关。
- 都降完还超时，这一个 region 的 tick 速率自然下降，别的 region 不受影响。
- 讨论稿 8.6 的按 region 时间膨胀放在这之后做实验：先用真客户端验证 `ClientboundTickingStatePacket` 在低于 20 时是否平滑，UNVERIFIED。

---

## 11. 网络平面

1. **区块包只压缩一次。** 协议的压缩按包进行，加密在压缩之后按连接进行 `[事实：现有压缩和加密层的顺序]`，所以压好的区块包帧对所有玩家都一样。流水线交付前把帧做好，按（区块，版本号）缓存；区块改了在计算池里重做。
2. **出站缓冲分段。** `PlayerSink::send` 从一整块 `Vec<u8>` 改成一串片段，区分“原始帧，要压缩”和“已做好的帧”。共享的区块帧不再复制进每名玩家的缓冲。
3. **压缩后端和等级**：区块帧可以用更快的 zlib 实现和更低的等级，字节和原版不同，协议上等价。要用真实地形测体积和耗时再定。
4. 解码、心跳留在连接层。每名玩家仍然只有 region 一个写入者，包的先后和现在一样。

---

## 12. 任务系统

| 线程 | 数量（默认） | 跑什么 |
|---|---|---|
| 连接 | 2 | tokio |
| 主控 | 1 | Global、Director |
| tick 线程池 | 其余的一半以上 | region 的 tick，以及 region 内的并行子任务 |
| 后台计算池 | 至少四分之一 | 解析、生成、光照、编码、压缩、序列化 |
| IO | 2 | 读写文件 |

三条要求：

1. region 的 tick 按截止时间派发。
2. region 内的并行阶段（第 7、10 段）拆成子任务，空闲的 tick 线程可以拿去做。只有一个大 region 时，它能用上整个 tick 线程池。
3. **正在等自己子任务的线程，只能帮着做子任务，不能去开始另一个 region 的 tick。** 否则它自己的 region 要等那个 region 跑完才能继续。这条排除了“把 region tick 和子任务丢进同一个普通的工作窃取池”的做法。

其他：

- tick 线程空闲、并且离下一个 region 到期还有余量时，可以帮后台计算池干活；计算池的线程不跑 tick。
- tick 线程用高优先级并绑到性能核，IO 和存盘用低优先级。本机是 10 个性能核加 4 个能效核 `[事实]`。
- 精确模式和测试用内联执行器：提交的任务当场跑完，结果可重现。
- 后台计算池已经落地的部分见 5.3.1：只服务 Director 的计算任务，没有 region 调度。

---

## 13. 两种模式和差异清单

| | 精确模式 | 性能模式 |
|---|---|---|
| region | 每个维度一个 | 动态拆合 |
| tick | 所有维度齐步走，按原版顺序 | 各走各的 |
| 实体阶段 | 逐个算完立刻落地 | 并行算，按顺序落地 |
| 后台任务 | 内联执行 | 计算池 |
| 机器缓存 | 可开（结果不变） | 开 |
| 用途 | oracle、probe、单元测试、调试 | 正式运行 |
| 配置（2026-11-18） | `islands = false`、`island_threads = 0`、`entity_threads = 0` | 缺省：`islands = true`、`island_threads` = 逻辑核数的一半（2 到 8）；`entity_threads` 仍缺省 0 |

**所有 oracle 继续在精确模式下跑。** 对拍、探针、端到端测试和要求逐位一致的单元测试都
**显式**选精确模式，不靠缺省值（岛的实施计划第 9 节第 7 条）。缺省配置下探针同样全过。

中间档：`islands = false`、`island_threads ≥ 1`（一个岛、分离驱动）只有第 8 条的「区块交付
晚一刻」和第 11 条第 ⑧ 项的同一刻内先后两处差别，别的和精确模式相同。

多维度（`.deps/reviews/dimension-design-1130.md` 第 3 节，2026-12-01 起三个维度一直存在、没有开关）：
- 每个维度一个 Director 宿主，下界、末地的宿主在第一次有票时才建，之前每刻不花一点钱；空了的
  下界、末地的岛拆掉，不派空岛。岛的编号高 4 位是维度，不同维度的岛永不合并。
- 中间档的含义变成「每个维度一个岛、维度之间并行」：没有跨维度交互时和精确模式逐字节相同
  （`world/dimension_tests.rs`）。
- 下界、末地的宿主跑各自 `LevelStem` 的真生成器（`NoiseGenerator`，配置带维度），和主世界的宿主
  共用一个计算池；岛的区块表、POI 表、读盘解码都按维度的世界高度和天空光
  （`world/dimension_gen_tests.rs`）。只测主控骨架的测试用内部钩子
  `HostSetup::template_other_dimensions` 让这两个维度交付测试用的超平坦模板。
- 精确模式下有别的维度的岛时，先跑全部维度的世界段、再跑全部维度的玩家段（官方玩家的
  `doTick` 在所有维度 tick 完以后）；只有主世界有岛时和以前逐字节相同。
- 和官方的差异：下界、末地的维度前奏（边界、`emptyTime`）都在主世界前奏之后、全部岛开跑
  之前做，不是「上一个维度跑完再做下一个的前奏」；同一刻里玩家段先按维度、再按玩家编号；
  `emptyTime` 到 300 停实体只对下界、末地生效，主世界照旧一直跑。都只有跨维度交互才看得出来，
  玩家感觉不到。
- 换维度（D5，`world/transits.rs`、`dimension_change.rs`）：玩家「先订后搬」，岛上记下请求，刻尾
  （刷出之前）源岛和目标岛都停放时原子地搬，包序列照 `ServerPlayer.teleport` 的跨维度分支
  （`dimension-change` 对拍逐包比）。和官方的差异，玩家都感觉不到：旧维度的 forget 区块和
  remove 实体不发（客户端收到重生包时已经丢了）；刻速率两包和 `post_effects` 不发（进服也不发）；
  命令换维度在刻尾落地，不是命令执行的当场；跨维度 `/tp` 的位置包按绝对值发；非玩家实体换维度
  保留网络编号（官方换新编号），目的地挂传送门票等区块加载，骑在上面的玩家先下来；重生点（或者
  世界出生点）在别的维度、或者没加载在玩家所在的岛上时，玩家停在死亡界面等那个区块加载出来
  再重生（官方同步加载）；下线时在别的维度还在飞的珍珠重进时丢掉；旁观者跟随换维度的玩家
  （`teleportSpectators`）还没做。
- 末地传送门（D8，`end_portal.rs`、`world/end_landing.rs`、`mc-bamboo-blocks` 的 `end_platform.rs`）：
  和下界传送门共用计时（`PortalProcess` 记门的种类，末地门等待 0 刻）。进末地时主控给
  `END_SPAWN_POINT` 挂传送门票，平台覆盖的区块都在同一个岛上以后补平台再放人；出末地回重生点 /
  世界出生点。没看过片尾的玩家进门：岛上当场发 `WIN_GAME`，刻尾主控把他拆成只装他一个人的小岛
  放进片尾表，替他取入站队列、只认 `PERFORM_RESPAWN`，收到后照 `PlayerList.respawn(…, true, …)`
  并进目标岛（`end-portal-oracle` 对拍）。和官方的差异，玩家都感觉不到或者差得不多：片尾前
  给本人的 forget / remove 不发；`WIN_GAME` 当场发、离开岛在刻尾；片尾中收不到全服广播，回来时
  补发 Tab 名单的增减；片尾中下线、自动保存、关服按「人在世界出生点」存（官方存在末地门里，
  再进服一刻之内也会被门送回重生点）；吸收值原样保留（官方新对象从 0 起再由效果补满）。

性能模式相对原版的差异：

1. 跨 region、跨维度的传送晚一刻到达。
2. 全局状态的读取最多旧一刻；跨 region 的命令反馈最多晚两刻。
3. 每个 region 有自己的随机源和战利品随机序列；刷怪每个区块有自己的随机源。
   多岛时新岛的四个随机源（`Level.random`、音效种子源、战利品序列、实体种子源）按
   （世界种子，起源 section，建岛时的全局游戏时间）派生，所以新生成实体的种子
   （以及由它来的牛的 UUID、移动和游走）和整个世界一个岛时不同；同一组内容「分开跑」
   和「一起跑」仍逐位相同（岛的实施计划 3.3「岛的随机源」）。按名随机序列
   （`/random`、`/loot`）全世界一份，在主控上。
4. 不同 region 之间事件的先后不固定。
   多岛的混合驱动下（岛的实施计划 5.5）主控每刻只等岛到截止时间：一个岛落后时它的时钟
   比别的岛慢（落后 2 秒以内回来后追平，超过就丢刻、合并时按时钟差平移）；这期间发给
   它的玩家的聊天、Tab 名单、进出服消息和全局帧等它跑完这一刻再到，先后不变；要看得见
   全部岛的事（玩家命令、改规则包、控制台命令、`/save-all`）等它回来再做，玩家发起的
   连同他之后的入站消息一起等。别的岛不受影响。
   多岛时玩家命令和控制台命令里碰方块、容器、实体或者读方块的那几条（`setblock`、`fill`、
   `clone`、`summon`、`loot`、`gamemode`、`defaultgamemode`、`enchant`、`execute`、`kill`、
   `teleport`、`tp`；后五条是 `main` 上有了 `/execute`、`/kill` 和选中非玩家实体的 `@e`
   以后加进范围表的）在全部岛临时拼成的一个世界上执行，结果和整个世界一个岛时相同；取随机数用发起人所在岛的随机源（控制台用家岛的）。
   命令方块现在不执行命令；以后接上时要经主控按同一张范围表执行（岛的实施计划 4.5）。
5. 实体看到的别的实体是这一刻实体阶段开始时的样子。这一条在现有三种实体上
   具体表现为下面三类，每一类都有回归测试钉住（`crates/mc-bamboo-blocks/src/entity/parallel/tests.rs`）：

   1. **物品合并少看一拍。** 精确模式下 uid 小的物品先 tick，可能当场把 uid 大的物品
      合并掉，后者这一拍不再 tick；性能模式里所有物品都先算完，落地时按 uid 升序应用
      `MergeWithNeighbours`，后者的命令看到对方已变就作废。差别是后者这一刻多跑了一次
      物理和年龄，最多晚一刻合并。
   2. **爆炸的击退晚一刻体现在物理上。** 精确模式下 TNT 爆炸当场伤害并击退排在它后面、
      还没 tick 的物品；性能模式里那些物品已经算完，击退要等下一刻才影响位置。
   3. **漏斗吸走物品后，物品自己这一刻的 `age` 和位置仍按未被吸走算。** 精确模式下
      `HopperBlock.entityInside` 在物品 tick 里同步改容器和物品自己；性能模式把它变成
      `SuckIntoHopper` 命令，物品这一刻剩下的语句已经跑完。

   `emit` 之后的语句在性能模式里先于命令落地执行，具体是这几处，逐条列出：
   - 下落方块：`LandFallingBlock` 之后的 `delta *= air_drag`、写回 `kind`（累积 `time`）、
     `set_requires_precise_position`；
   - 点燃的 TNT：`Explode` 之后的 `set_requires_precise_position`；
   - 掉落物：`SuckIntoHopper` 之后本拍的其余伤害循环；`MergeWithNeighbours` 之后的
     `age += 1`、第二次流体扫描、6000 刻超时判定。
   这些语句不依赖命令的结果（`EntityCtx` 的硬约束：tick 不能根据 `emit` 之后自己的状态分支），
   所以差别只体现在「别人何时看到」，不会让两种模式走上不同的逻辑分支。

   唯一依赖命令结果的地方是**生物打玩家**（`EntityCtx::hurt_player`，2026-11-19 新增）。
   官方 `Mob.doHurtTarget` 当场调玩家的 `hurtServer`，后面的分支看返回的 `wasHurt`：
   `Zombie.doHurtTarget` 只有打中了、空手、自己着火时才 `random.nextFloat()` 决定要不要
   把火传给玩家。精确驱动在生物自己的 tick 里当场走玩家受伤的正式入口
   （`RegionLevel::hurt_player_now`），玩家的无敌帧、血量、死亡流程和掉落当场生效，同一刻
   后面的生物看到的是改过的玩家，和官方逐位一致（`mob-oracle` 的 `zombie_fire_hit`、
   `zombie_fire_two_hit`、`zombie_kill_player`）。并行驱动在算阶段不知道结果，一律按打中算，
   命令在落地阶段按实体顺序落地。影响范围：只有着火、空手的僵尸（和尸壳）的一下落在玩家的
   无敌帧里（或玩家刚好在同一刻更早死了）时，并行驱动多取一个生物随机数，那只僵尸之后的
   随机序列和原版错开；玩家这边的状态不受影响（落地时照样走正式入口，无敌帧里不扣血）。
   缺省配置 `entity_threads = 0` 走的是精确驱动，普通玩家碰不到这一条。

   **生物装备掉耐久**（`BlockView::hurt_mob_equipment`，2026-11-19 新增）。`Mob.burnUndead`
   让头盔替僵尸挡太阳时调 `hurtAndBreak`，耐久附魔在这里取 `level.random`。精确驱动在
   生物自己的 tick 里用真正的世界随机源；并行驱动的只读视图没有世界随机源，用一个固定种子
   的临时随机源代替。没有耐久附魔的装备不取数，两种模式一样；带耐久附魔的头盔在并行驱动里
   掉耐久的次数和原版不同，世界随机源的序列也少了这几次取数。

   不属于差异的：方块状态、`Effect` 顺序、实体 ID 分配、新实体的随机源播种、
   `level.random` 的消费序列。意图命令在串行落地阶段跑完整的原逻辑（含所有世界随机数），
   所以这些和精确模式逐位相同。两种模式共用一个 `apply`，命令按（uid 升序，实体内序号）
   落地；发出者若已被前面的命令移除，它的命令整批跳过。

6. region 卡的时候，它的模拟时间比世界时间慢。
7. 过载时按第 10 节降级。
8. 区块包的压缩字节不同；实体随区块一起到达；存盘匀速进行。
9. **区块不在时的光照不跟着邻居更新。** 一个区块卸载后，紧挨着它的已加载区块里
   方块或光源变了，这些变化的光不会传进不在的那个区块；它重新加载时带的还是
   走之前的光照，边界上可能和邻居对不上。原版靠可见范围外面那 11 圈
   「已加载但不可访问」的区块避免了这个问题（那些区块仍参与光照计算），
   这里在等级 34 就把区块收走，没有那 11 圈。正常游戏走不到这一步：能改方块的
   区块（玩家够得着的、会 tick 的）周围一圈一定加载好了，只有对着最外一圈用
   `/setblock`、`/fill` 才会出现。见 5.6 节。
10. **等级 34 就装盒收走，计划刻的到期时刻是相对的。** 官方把等级 34–45 的区块
   留在内存里（那 11 圈「已加载但不可访问」的区块），计划刻按绝对 `gameTime` 存，
   区块回到能 tick 的状态时按原到期时刻一次补跑。这里等级 34 就把区块装盒收回，
   盒子里的计划刻是相对延迟，放回来时还没到期的刻整体往后挪「被收走的时长」。
   收走之前区块已在等级 33 冻结了一段时间（还有 100 刻的收回延迟），短延迟的刻
   那时都已到期，装盒时相对延迟是负数或 0，放回后立刻补跑，和官方一致；只有
   延迟超过冻结时长的刻才有差别。官方自己存盘再读回时用的也是相对延迟，所以
   这条差异只在「同一局里区块被收回又重新交付」时出现。见 5.5 节。

11. **多岛（`islands = true`，岛的实施计划第 5 节、第 6 节第 10 步）相对精确模式的差异汇总。**
   上面第 1–4、6 条里带「多岛」的段落是来历，这里按玩家看得见的东西列全：
   ① 区块交付晚一刻（≤ 50 ms，分离驱动，信件下一刻开头收）。
   ② 跨岛的传送（`/tp` 到别的岛、远距离放置）晚一刻落地，到达方脚下 3×3 也晚一刻交付。
   ③ 聊天、Tab 名单、进出服消息、全局帧、`SetTime` 给别的岛的玩家晚 ≤ 1 刻；两个岛几乎
     同时发的两条消息，不同岛的接收者看到的先后可以不同。
   ④ 一个岛落后时：它的时钟比别的岛慢，2 秒以内追平，超过就丢掉欠的刻（这个岛里的机器
     整体少跑了这些刻，和官方「Can't keep up」时整服跳刻同类，但只发生在这个岛）；
     给它的玩家的全局消息等它跑完再到；**玩家命令、控制台命令、改规则包、`/save-all`
     要等全部岛停放才执行**，所以一个落后的岛会让别处发的命令一起晚到它回来。
   ⑤ 要整个世界的那 12 条命令（第 4 条）在拼成的一个世界上执行，结果同一个岛；拼和拆让
     那一刻多花「每 1000 个已加载区块约 6.5 ms」（两万多个已加载区块时最长 125 / 248 ms，
     `docs/profiling.md` 17.3）。
   ⑥ 随机源：每个岛自己的四个随机源（第 3 条），新生成实体的种子、UUID 和一个岛时不同；
     天气由主控用自己的随机源推进，天气序列和官方不同；按名随机序列全世界一份。
   ⑦ 拆合：合并时按时钟差平移被吸收的岛（计划刻、红石记忆等相对时序不变）；拆合那一刻
     多花的时间通常是几毫秒（`islands-shuttle` 1–5 ms，`islands-roam` 的中位数 5–7 ms），
     拆两万个区块的大岛时几十到上百毫秒（最大 162 ms），和岛的总大小成正比
     （`docs/profiling.md` 第 16、17 节）。
   ⑧ 同一刻内的先后：岛里算出的计分板准则变化、每 30 秒的延迟广播排到这一刻岛写的包
     后面（一个岛时同一次刷出；多岛时晚 ≤ 1 刻）。
   ⑨ **判死**（计划 5.6）：一个岛的同一刻在 tick 线程上跑超过 `island_dead_seconds`
     （默认 30 秒）就丢掉这个岛：它的玩家被断开，它的区块从上次存盘重新加载，**上次存盘
     之后这一片的改动丢失**；服务端和别的岛照常跑。官方没有对应物（官方是看门狗在
     `max-tick-time` 60 秒后整服崩溃）。
   ⑩ 岛内的一切（方块、红石、实体、机器的相对时序、发给本岛玩家的包的内容和先后）和
     一个岛时逐位相同（「分开跑 = 一起跑」，岛的实施计划第 9 步的测试）。
   ⑪ （第 11 步补）拆分的时机：一个岛分成相距至少 4 个 section 的几块，并且每 20 刻一次的
     连通性检查都还分着、持续 200 刻才拆；岛里别处有人走动不再把计时清零（以前会，人多的
     大岛于是永远拆不开）。跨岛的玩家和落到别的岛的区块上的实体，要等两边这一刻开头收信
     的回执都交回才搬（收包阶段触发的照做里不搬，留到这一刻收尾），所以跨岛最多晚到这一刻
     结束，和第 ② 项的「晚一刻」合起来仍是一刻。长时间压测（`docs/profiling.md` 第 17 节）
     里很多人在远处之间来回跑时，大多数时候只有一个岛。

同一个 region 内部，性能模式的结果仍然是确定的：同样的输入、不同的线程数，结果相同。这让性能模式自己也能做回归测试。

---

## 14. 生命周期

**玩家进服**：连接层完成登录 → Global 准入（封禁、白名单、同名）→ Director 在出生点挂票 → 区块交付到某个 region → 玩家作为“到达”对象进入 → region 下一刻开头放进世界并发进服序列。

**玩家离开**：连接结束 → 入站队列里出现 `Leave` → region 移除玩家，把玩家数据快照发给主控存盘 → Global 更新名单。

**关服**：Global 广播停止 → 各 region 跑完当前这一刻后交还全部区块束和玩家数据 → Director 等所有写入落盘 → 在途的离境对象按目的地写回。

**出错**（R12）：任何 region 的 tick 里 panic 都是全局致命错误，停止所有 region，走关闭流程。

---

## 15. 和现有规则的关系

`folia.md` 6.3 的 R1–R12 全部保留，这里是它们的落地：

| 规则 | 在本设计里 |
|---|---|
| R1 世界状态独占、R2 `Region: Send` | region 是可以 move 的值（6.2） |
| R3 Global 和 Region 分开 | 6.6；Region 里和位置无关的字段搬去 Global |
| R4 只发 owned 消息、用 ID 引用 | 离境对象整个 move；实体之间用 `uid` |
| R5 不阻塞 | tick 线程和主控都不做 IO |
| R6 读方块不隐式加载 | 6.1 的不变量靠它 |
| R7 区块生命周期一个入口 | Director |
| R8 工作项带位置 | 加强为“带位置的状态都进区块束” |
| R9 两种时间 | 6.3 |
| R10 确定的迭代顺序 | 命令按固定顺序落地（8.2） |
| R11 全服遍历只在 Global | 跨 region 命令由主控分发 |
| R12 panic 致命 | 第 14 节 |

`folia.md` 6.7 的升级路径（先每维度一线程，有证据再做 region）被讨论稿的决定取代，定稿后要改。

---

## 16. 实施顺序

每一步都能单独合并、单独测量。前五步不改变任何可观察的行为。

| 步 | 内容 | 得到什么 | 状态 |
|---|---|---|---|
| 0 | 剖析器：每个 region、每个 tick 阶段的耗时直方图；区块从请求到发出的延迟；各队列长度；tick 起点抖动；主控处理延迟 | 后面每一步的依据 | **做了一部分**：`mc-bamboo-game` 的剖析器、假玩家压测工具和基线已落地（`a1fd1a0`、`b841143`、`docs/profiling.md`），阶段直方图、墙上时间的区块延迟、起点抖动 / 刻间隔偏差、flush 字节数、按阶段和子项拆分都有；「主控处理延迟」要等主控建起来才有，`chunk_latency_us` 只覆盖排队到写出、不含读盘，和 1.2 的「读盘 p95 < 100 ms」不是一个量 |
| 1 | 数据模型：区块束；光照和带位置的状态进区块；`Level` 的写入口收窄（第 3、4 节） | 存档、合并拆分、录制的前提。oracle 全绿是验收条件 | **按多区域 tick 第 1 步的结论收窄并做完**：按区块分存被实测否决，改成按单元存（本表 4.2、`docs/multi-region-tick-design.md` 4.8），四类状态各有 `split_off` / `absorb` 与忙区块活动索引；存储形状、遍历和发包顺序不变，oracle 全绿。以下为早期的区块束 / `Level` 收窄记录：`Level` 已收窄成 `LevelSideState` / `LevelTables` 和 `LevelEntities` / `EntityTables`（`0442bc4`、`f918171`），`ChunkStore::take_column` / `insert_column`、`RegionColumn::take_columns` / `insert_column` 和实体的按区块取放都能整盒取放（`2b2d5f5`、`a62f179`、`5c1c0d9`、`c396f2e`、`f918171`），每一步的 oracle 都全绿。**存储内部仍是整张表**：`ChunkStore` 是「模板 + 改过的表 + 四份光照表」，计划刻、方块实体、红石记忆和容器等四张表仍按全 region 存，只加了按区块的取放接口（见 4.2）；`LevelEntities` 上又开了三个交出整张实体表的入口，还没收窄到单独 trait（见第 3 节） |
| 2 | 网络：分段出站缓冲、区块帧只压缩一次、广播从推改成拉（第 11 节、第 7 节第 10 段） | 多人同屏时 CPU 下降 | **做了一部分**：`PlayerSink::send(Outgoing)` 分段出站和 `Arc<SharedFrames>` 用 `OnceLock` 只压一次已合入（`32b1a8b`）；包体缓存和帧缓存同时保留，帧仍在世界线程编码、压缩仍在连接任务里做。**广播从推改成拉没做**，多人同屏时 CPU 是否下降没有量过（第一份基线里 200 人扎堆时实体同步和追踪平均 1.3 ms，`docs/profiling.md` 第 6 节） |
| 3 | 区块平面：ticket、Director、流水线，先用内联执行器，再接计算池和 IO（第 5 节） | M3 存档和 M4 生成的挂载点 | **存档和计算池已做完，M4 多阶段生成还没接进流水线**：`TicketTable`、存档编解码、Director 状态机都接进 `World::tick`；一条 `mc-bamboo-storage::chunk_io` IO 线程读写区域 / 实体文件，带世界目录时所有区块（盘上有和没有）都走同一条异步读流水线，结果下一刻开头经信箱收回，进服第一批仍按距离交付（`docs/m3-storage.md` 第 14 节 `05d8fa1`）。非 `full` 的 `Status` 按 ProtoChunk 读回、方块光照由模板补齐，`.mcc` 外置区块也能扫到。卸载时脏区块序列化后写盘、pristine 直接丢；Parking 只留作写盘途中缓冲。世界目录、`session.lock`、`level.dat`（含 `_old`）、`data/`（游戏规则 / 世界生成设置 / 世界边界）、`chunk_tickets.dat`、玩家数据和 `save-all [flush]` / `save-on` / `save-off` 都接进生命周期，关服按官方 `stopServer` 顺序排空 IO、`sync_all`、释放锁。**计算池已接上**（5.3.1）：`chunk_worker_threads ≥ 1` 时 `Decode` / 每个 `Generate` 阶段 / `Save` 的序列化在常驻后台线程上做，`Read` 仍在 IO 线程、`Assemble` 缺省内联（2026-11-28 起 `cb-d-assemble` 加了缺省关闭的 `assemble_in_pool` 开关可让它进池，见 5.3.1 与 `docs/performance-optimizations.md` §35）；默认 0 是世界线程上的 `InlineCodec`，内联和池子跑同一场景盘上字节相同。**运行中的匀速保存照官方字节码，不是 D6 原式**：`MinecraftServer.autoSave` 每 6000 刻一次全量（只写改过的）、`ChunkMap.saveChunksEagerly` 每刻最多 20 个、单区块 200 刻冷却；卸载快照另走 `ceil(待写/6000)`（至少 1）的有上限匀速队列。`Region::encode_loaded_column` 从 `&Region` 用 `BorrowedParts` 只读组装一柱，和卸载存盘共用 `chunk_content::encode_parts`，**不取出/放回盒子、不卸载、不算完待算光照、不发任何包、不改运行态表的顺序和版本号**；写出的 NBT 与卸载逐字节一致。纯上层（容器 / 实体 / 计划刻 / 方块实体 / 红石记忆）改动也由 `Region::dirty` 标脏并参与匀速保存，不必等卸载或 `/save-all`。`/save-all` 立刻给所有已加载脏区块拍快照，`/save-off` 照 `noSave` 暂停。**terrain 生成已接进流水线**（本轮，见 `docs/worldgen.md`「接进游戏」）：`World::build` 对噪声世界及自定义或启用结构的 flat 世界用 `PipelineKind::Staged` + `OverworldGenerator`，`terrain` 阶段把 worldgen 纯函数的结果（quart 群系 + 方块）写进 `RegionColumn`，其余阶段透传；四个 `server.properties` 世界生成键生效、新世界默认 `normal`、`world_gen_settings.dat` 持久化种子与维度生成器、`gen-world` 对拍 0 不一致、默认起小计算池把生成移出世界线程。**第二轮（本轮）**：`features` 阶段接进流水线（见 `docs/worldgen.md`「第二轮」、5.3.1）：`Task::Generate.neighbors` 按 `ChunkStep` 半径带邻居引用、世界线程存不可变 `Arc` CARVERS 快照、计算池跑 `Generator::features()`、写邻居增量按 `TaskId` 合并 + 完工按来源固定先后合（先写的赢）；`gen-world --through features` 对拍 0 不一致、1/4 线程逐字节相同；`initialize_light` / `light` 已在流水线里用邻居快照算出生成期光照（`b2778a8`，`gen-light` 对拍）；真实服务端路径（`collectPossibleBiomes(region,1)` / `carverBiome` / `region.getBiomeManager()`）和六张高度图也已逐方块、逐列对拍 0 不一致。**还没做**：生成时 `initialize_light` / `light` 以外的`spawn` 刷怪、其余地物类型、结构两阶段、ProtoChunk 从非 full 状态继续生成、多条 IO 线程、预编码帧、`fly-20` 飞行压测。差异与未建模 codec 见 `docs/m3-storage.md` 第 14 节和 README「存档已知限制」。存档只做官方 Anvil 格式，不兼容 26.3 之前的老存档布局 |
| 4 | 主控和 region 调度：每个维度一个 region（6.2、6.3、6.6） | 精确模式成形；维度之间并行 | **做完（2026-11-18，按 `docs/island-implementation-plan.md` 第 6 节第 0–7 步）**：世界线程就是主控（`Global` + Director），岛在常驻的 tick 线程上跑（`island_threads`）；`island_threads = 0` 是精确模式。现在只有主世界一个维度，「维度之间并行」没有对象 |
| 5 | 分区器、合并拆分、离境和到达（6.1、6.4、6.5） | 多 region | **做完（2026-11-18，岛的实施计划第 8–10 步）**：分区器、按需拆合、跨岛离境和到达、混合驱动、判死、整个世界的命令；**缺省打开**（`islands = true`）。差异见第 13 节第 11 条，测量见 `docs/profiling.md` 第 16 节。**长时间压力和调参也做完（2026-11-18，计划第 11 步）**：一小时真实聚散轨迹 0 崩溃 / 0 不变量失败、内存不涨，修了「人多的大岛拆不开」和「跨岛搬人不等回执」两个问题，迟滞参数和线程数的缺省按数据不改（`docs/profiling.md` 第 17 节）。**判死稳定性补记（2026-11-28，分支 `cb-crash`）**：读档进服第一刻的自然刷怪曾在 tick 线程上同步构建全进程结构状态（要塞环，debug 十几秒）让岛被判死，现已把一次性状态放到开服后台预热、刷怪覆盖改读区块标签；主控两次判定间隔 ≥ 1 秒时把停摆时间从岛的已跑时长里扣掉（`World::bury_overdue`，与官方 `ServerWatchdog` 不同）；判死时邮筒里「未交付就被收回」的位置不算丢块，避免新岛加载 Director 不知道的区块。详见 README 已知限制与本分支汇报 |
| 6 | 任务系统的子任务、只读收尾并行、降级阶梯（第 7、10、12 节） | 扎堆场景 | **没做**：后台计算池已经有了（5.3.1，只跑区块的解析、生成、序列化），tick 线程池没有；实体并行已换成启动时建好的 `WorkerPool` 常驻线程池；只读收尾仍是串行，降级阶梯没有实现 |
| 7 | 实体系统：`EntityStore`、`EntityCtx`、两种驱动；现有三种实体迁过去，entity oracle 全绿（第 8 节） | 生物系统的地基 | **做完**：`f918171`、`b99f8b5`，另有 `bamboo.toml` 的 `entity_threads` 开关和两段式 `compute` / `commit`（8.6.1）；生物系统本身还没开始 |
| 8 | 生物和 AI，按 8.3、8.4 移植 | — | **没做**：只有下落方块、点燃的 TNT 和掉落物三种实体 |

（2026-11-16）第 4、5 步是下一步要做的。`docs/multi-region-tick-design.md` 把 region 叫「岛」，它的第 3 步（岛内单元并行）和第 4 步（随机刻着色）按 `docs/profiling.md` 13.7 的实测（普通世界约 1.00 倍）由用户决定跳过，直接做这里的第 4、5 步；实施计划和拆分的小步见 `docs/island-implementation-plan.md`。

和主线独立、可以随时插进来的：

- 方块实体休眠（9.5 第 1 条）：**做完**（`docs/performance-optimizations.md` 7g.1–7g.6）。熔炉 / 合成器、营火 / 酿造台 / 漏斗冷却、闲置漏斗、边界外暂停共四轮；容器引用缓存和信号查询缓存（第 2、3 条）**没做**，红石线实验性算法（第 4 条）已决定先不做。
- 红石触发的命中率实验（9.7）和机器缓存（9.3）：**都做完**（`bec0707`、`docs/redstone-cache-design.md` §12–14）。第一版引擎、第二版确定性工作量门槛、第三版活塞门和方块实体 tick 重放已合入；`bamboo.toml` 的 `redstone_cache` 默认关，正式配置下九台机器只有红石线阵列划算。数字见 `docs/performance-optimizations.md` 7h / 7i。
- 换全局分配器、换压缩后端，实测后决定：**没做**。
- 世界生成的噪声阶段（`ae76868`）：纯函数和区块级 `chunkgen` oracle 做完，群系 quart 格和 `doFill` 的方块逐位对拍。地表规则、雕刻器（`docs/worldgen.md`）和接进 Director 流水线（本轮，`docs/worldgen.md`「接进游戏」）都已做完，`gen-world` 对拍 0 不一致；第二轮已把多阶段邻居视图 + `features`（矿石）接进 Director（`docs/worldgen.md`「第二轮」，`gen-world --through features` 0 不一致）；结构、生成时光照、其余地物类型还没接。
- 命令方块（方块）的执行时机（8.8.1）：**照官方在计划刻阶段当场执行**，游戏层分段驱动计划刻；
  多岛排队端口下全局类命令排给主控、岛上算成功，是已知差异。
- 命令方块矿车命令的执行时机（8.8）：**没做，按设计约束保留延迟执行**。本轮对照 26.3 复核后确认挪回官方时机要改 tick 顺序、第 8 节写入规则和并行线程模型；**用户 2026-11-28 决定保留延迟执行**；复核又确认「矿车被移除则整条跳过命令」「执行时重读命令文本」两条次生差异，细节见 8.8，已知差异记在 README。
- S4 调度粒度（5.3.1 的派活节奏）：**原型量完后已删除（2026-11-28 集成，用户决定）**，下面是当时的记录。
  **设计 + 默认关闭的原型实测做完（2026-11-28，分支 `cx-s4`）**，
  见 `docs/performance-optimizations.md` §34。S0 量到 5.3.1「每刻开头收一次回执、一次派活」让
  50 ms 节拍下池子空等；原型在整刻之间的空闲窗口里收计算回执并续派下一波依赖任务，正式模拟
  仍按 tick 落地。开关 `WorldConfig::s4_subtick_dispatch` 缺省关、只给基准用，`World::run` 节拍
  循环未接入；1/4/8/12 线程、reply / paced、开 / 关的交付方块、光照和实体 NBT 逐字节一致。**没有改默认
  行为、没有合入主流程**；交付落在整刻之外、正式节拍循环是否接入都改动 5.3.1 的每刻收 / 派
  顺序与线程模型，按第 16 节「前五步不改变任何可观察的行为」的约束停下来，待用户拍板（§34.7）。
- D1 / D2 的 Director 流水线（`director-thread-design.md` 第 7 节）：**D1、D2 都做完且缺省关**
  （2026-11-28，分支 `cb-d-assemble` / `cb-d-thread`）。D1 把完工组装抽成纯函数进计算池
  （§35）；D2 起一条 Director 线程，在世界线程用不到宿主的窗口里用「`Box` 交换指针」独占
  接手宿主、收回执续派，面向岛 / 分区器的产出记进外发簿由世界线程按序重放（§36、5.3.1）。
  `WorldConfig::director_thread` / `assemble_in_pool` 缺省关，`World::run` 只在 `wait_until`
  前后各加一行借出 / 收回，分离 / 混合驱动的等岛窗口加了借出；`mc-bamboo-server` 固定
  `false`。开关关着时不起线程、行为与盘上字节不变，逐字节 8 组对照 0 差异。续作二修了
  W2 借出窗口里判死跑在占位宿主上的问题（`bury` 开头先收回真宿主），占位检查改成正式构建
  也生效的 `assert!` 并扩到全部 `pub(crate)` 入口，逐个窗口函数的核对表见
  `director_thread.rs` 模块文档。**仍缺省关、未合入默认节拍**；收回等待 p99 在本机负载下
  未达到设计稿的 < 1 ms 目标（§36.5），待用户拍板是否设为计算池模式的缺省。
- D 方案集成（2026-11-28，分支 `cb-d-integrate`）：D0（真实负载基准）、D1、D2 合成一个分支，
  开关统一成 `WorldConfig::director_mode = tick | thread`（缺省 `tick`，与 main 逐字节相同），
  改法 A 的原型删除。借出窗口的可达函数表、占位宿主检查（正式构建也生效，源码扫描测试守着
  每个入口）和「真实一刻里在借出窗口判死 / 关服」的测试都在；`thread` 在真实负载下的第一份
  数字、收回等待表和已知限制见 `docs/performance-optimizations.md` §38。2026-11-29 合进 cb-crash
  （自然刷怪不再在岛线程上现算结构索引）后重测，三档真实负载吞吐都高于 `tick` 和 A、35 ms 合成档
  不超期，**服务端缺省改成 `thread`**（没有计算池时按 `tick`），见 §39；D3、D4 没做。

（2026-11-14 按实现更新：第 16 节第 3 步、`docs/m3-storage.md` 第 14 节、`docs/performance-optimizations.md` 7g / 7i / 第 9 节、`docs/redstone-cache-design.md` §12–14、`docs/worldgen.md`「还没做」、`crates/mc-bamboo-game/src/director_host.rs` 的 `save_loaded_dirty` / `snapshot_loaded`、`crates/mc-bamboo-game/src/region/content_snapshot.rs`；合并提交 `1828b8c`、`1a0dee9`、`082a7c9`、`afaf4bb`、`672cb97`、`fa91b84`、`8baec27`、`df82a78`、`e6f8d6e`、`edce3ab`、`ae76868`）

---

## 17. 风险和要先测的东西

1. **“不同 region 的已加载区块不相邻”是多 region 的地基。** 第 5 步要有专门的随机测试：随机移动玩家，每刻断言不变量。
2. **小网格带来更多合并拆分。** 每次合并要等两边都停下，快的一方最多白等慢的一方一刻。第 5 步要测合并频率和等待时间，不行就调大网格。

   （2026-11-18 按实测更新，岛的实施计划第 11 步、`docs/profiling.md` 第 17 节）4×4 网格、合并距离 2、拆分距离 4 加 200 刻迟滞下，40 人在 6 处之间飞来飞去的一小时里合并、拆分每小时各 50–150 次，照做前最多等 3 刻（均值约 0.4 刻），单次大多几毫秒、拆大岛时最多上百毫秒；迟滞缩到 60 刻、拆分距离改成 3 都没有改善，网格和参数不改。真正限制并行的是这种来回跑的场景里路上的人一直把几处连成一个岛。
3. **实体并行的收益取决于“算”的占比**。第 7 步已经做完，3000 个掉落物加 300 个下落方块的压力场景里，收尾优化之后单线程算占整刻约 93%、8 线程整刻快约 4.0 倍，上限由「发布」那 0.21 ms 决定（8.6）。优化之前串行部分占三分之一以上（复制 0.03、发布 0.66、落地 1.28 ms/刻）、8 线程只快 1.8 倍，原因不在设计而在实现：每个掉落物每刻都发一条「被漏斗吸」的命令、空间索引每刻重建，两处都改掉了。**落地阶段不用着色并行**：在这个基准里它只占 0.002 ms/刻，等剖析器在有生物的负载里证明它是瓶颈再说。还没量的是生物的 AI 和寻路；常驻线程池见 8.6.1 和 `docs/performance-optimizations.md` 第 26 节。

   （2026-11-12 按实现更新：设计稿 8.6 / 8.6.1、`docs/performance-optimizations.md` 第 5 节；合并提交 `f918171`、`b99f8b5`）

4. **`public` 里放什么会不断被追加。** 每加一个字段都增加每刻的拷贝量。要有评审规则：只有被别的实体的逻辑读到的才能进。
5. **命令落地的语义要逐个对着原版定。** “后到的看到状态已变就作废”在大多数情况下合理，但每种命令都要想一遍原版里两个实体同刻抢同一个东西会怎样。
6. **机器缓存的收益已有命中率实验，缓存本身也已实现。** 9.7 的实验做完（`docs/redstone-cache-experiment.md`）：九台机器约 16.4 万次触发、严格和乐观两种口径、三种键，「键相同但效果不同」为 0；纯信号电路精确键命中率 98.1%–99.8%、可省 96.0%–99.7% 的「算」的时间，只要 3–98 条记录（6 KiB–4.3 MiB）。实现进度见 `docs/redstone-cache-design.md` §12–14：写方块时维护 128 位段哈希（`+6.4 ns/写`，7h），活塞音效重放照样取世界随机数，方块实体 tick 也接进缓存驱动；第二版按确定性工作量门槛只在划算的触发点录制，正式配置下红石线阵列 39.75×，其余八台 0.99–1.01×（7i）。活塞门在正式配置下因工作量低于门槛而不触发缓存，`immediate` 下逐刻对拍 0 不一致；漏斗链、分类机、熔炉这类机器靠 9.5 的休眠，不靠缓存。还要测的：**套用时省不掉的写、光照更新和发包**（7i 量的是 `run_scheduled_ticks` 整个阶段，实验只量了「算」），以及真正单调累加的计数器式电路。

   （2026-11-14 按实现更新：`docs/redstone-cache-experiment.md` 结论、`docs/redstone-cache-design.md` §12 / §13 / §14、`docs/performance-optimizations.md` 7h / 7i / 第 9 节；合并提交 `bec0707`、`afaf4bb`、`672cb97`、`fa91b84`）

7. **主控是单点。** 它卡住，所有 region 的重新排队都会晚。
8. **广播从推改成拉**在“变化很多、玩家很少”时可能更慢，第 2 步两种都测。
9. **各平台的睡眠精度**影响 tick 起点抖动（**2026-11-12 用户决定不追求精确节拍**：`hybrid` 和 QoS 开关废弃，下面是当时的实测记录），剖析器直接显示，也已经有实测：原来的 `thread::sleep`（现在叫 `plain`）每刻起点稳定晚 3–5 ms、刻间隔偏差 p50 1.3–1.5 ms / p99 4.5–7.3 ms（`docs/profiling.md` 第 5b 节）；默认的 `hybrid`（先睡再自旋）把 p50 降到 0.01–1.5 ms、p99 降到 3.9 ms，**仍没到 1.2 的 2 ms**，原因是 `thread::sleep` 有时睡过头 9 ms 以上、超过 6 ms 的自旋上限。代价是每刻自旋 0.5–2.4 ms，占一个核的 1%–5%（`docs/profiling.md` 第 5c、7 节、`docs/performance-optimizations.md` 第 6 节）。把上限调大能不能解决、要多付多少自旋，没有测；Linux 和 Windows 上两种睡法的表现也没有测。把世界线程设成用户交互级 QoS 对睡过头的幅度没有可测影响，默认不开；绑核没有做。

   （2026-11-12 按实现更新：`docs/profiling.md` 第 5b / 5c / 7 节、`docs/performance-optimizations.md` 第 6 节；提交 `3cfb30c`、`e9a555d`）

10. 文中提到的外部实现（Moonrise 的区块调度、MCHPRS、Pufferfish DAB）都是凭印象写的，没有在这次核对源码。原版的类名（`Sensor`、`GoalSelector`、`Brain`、`PathFinder`、`MoveControl`、`pushEntities` 等）对着官方 26.3 的 jar 确认过存在，具体行为要在移植时逐个读。用到它们的那一步开始前，照 `folia.md` 的方式读一遍，只取思路。

---

## 附：对讨论稿待定项的答复

| 讨论稿 | 建议 | 本文 |
|---|---|---|
| 单 region 精确模式 | 保留 | 第 13 节 |
| region 内部放宽 | 默认做到“只读并行”和“实体并行算、顺序落地”；着色并行等证据；改玩法的做成开关 | 第 7、8、10 节 |
| D2 区块加载 | A，照原版 ticket | 5.1 |
| D3 生成在哪跑 | A，并且按写范围并行 | 5.2、5.3 |
| D6 保存 | 匀速增量 | 5.5 |
| D7 光照 | 生成时在流水线，运行时留在 region | 5.6 |
| D8 实体存储 | 磁盘照原版，读的时候和区块一起交付 | 5.3 |
| D9 方块实体存盘 | A，不认识的原样保留 | 5.5 |
| 8.1 三类所有权 | 采用 | 6.6 |
| 8.2 时钟差约束 | 不做 | 6.3 |
| 8.3 跨 region 消息 | 按稳定的键寻址、只走一条路、有界队列；不要逻辑时钟和目标刻 | 6.5 |
| 8.4 托管式交接 | 简化成离境和到达，用票保证目的地 | 6.5 |
| 8.5 合并拆分 | 采用，含迟滞和代数 | 6.4 |
| 8.6 时间膨胀 | 排在降级阶梯之后做实验 | 第 10 节 |
| 8.7 幽灵格、亲和调度 | 幽灵格不做；亲和做成“回到上次的线程” | 6.2 |
| 战利品随机序列 | 按 region 派生 | 6.6 |
| 跨 region 命令反馈晚一两刻 | 接受 | 6.6 |
| section 大小 | 4×4 区块，合并距离 2，拆分距离 4 加 10 秒，可配置 | 6.1 |
| 剖析器先行 | 是，第 0 步 | 第 16 节 |
